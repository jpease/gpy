#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Watch a pull request's PR Quality Gate run on jpease/gpy, or any run by ID,
# until it has a verdict, then print every job that did not succeed with its
# check-run annotations. The verdict is the first of: a gating job failing,
# `gate-result` succeeding, or the run finishing. Jobs named "(non-gating)"
# are not waited for. For a pull request it is a run of the head commit at
# start, awaited for about a minute.
# The annotations carry the reason: a test failure, a timeout, or GitHub
# never assigning a runner ("not acquired by Runner of type hosted").
#
# A run whose only unsuccessful jobs were never assigned a runner (plus the
# aggregate jobs that report on them) is re-run with `--failed` and watched
# again, up to GPY_CI_WATCH_RERUNS times (default 3; 0 never re-runs). A run
# with any other failure is never re-run.
#
# rerun-unacquired.yml runs this for Cross-Platform Test runs on main.
#
# Usage: scripts/ci-watch.sh <pr-number> [run-id]
#        scripts/ci-watch.sh --run <run-id>
# Environment: GPY_CI_WATCH_RERUNS (see above), GPY_CI_WATCH_POLL (seconds
# between status polls, default 60).
# Exit status: 0 when gate-result or the run succeeded, 1 otherwise, 2 on usage error.
set -euo pipefail

repo=jpease/gpy
poll="${GPY_CI_WATCH_POLL:-60}"
max_reruns="${GPY_CI_WATCH_RERUNS:-3}"
unacquired='not acquired by Runner'
# Jobs that only report on the jobs they need: their failure is not a cause.
aggregates=$'gate-result\nRelease gate'

pr="${1:-}"
run="${2:-}"
if [ -z "$pr" ] || { [ "$pr" = --run ] && [ -z "$run" ]; }; then
    echo "usage: $0 <pr-number> [run-id] | --run <run-id>" >&2
    exit 2
fi
if [ "$pr" = --run ]; then
    pr=""
fi

if [ -z "$run" ]; then
    # Only a run of the head commit counts: right after a push the branch's
    # newest run is still the previous commit's, until GitHub creates the new one.
    sha="$(gh pr view "$pr" -R "$repo" --json headRefOid -q .headRefOid)"
    for _ in 1 2 3 4 5 6 7 8 9 10 11 12; do
        run="$(gh run list -R "$repo" --workflow pr-gate.yml --commit "$sha" \
            --limit 1 --json databaseId -q '.[0].databaseId // empty')"
        [ -z "$run" ] || break
        sleep "$((poll < 5 ? poll : 5))"
    done
    if [ -z "$run" ]; then
        echo "no PR Quality Gate run found for PR $pr at $sha" >&2
        exit 1
    fi
fi

run_field() {
    gh run view "$run" -R "$repo" --json "$1" -q ".$1"
}

# The latest attempt's jobs that did not succeed: id, conclusion, name, runner.
unsuccessful_jobs() {
    gh api "repos/$repo/actions/runs/$run/jobs" --paginate \
        -q '.jobs[] | select(.conclusion != "success" and .conclusion != "skipped")
            | "\(.id)\t\(.conclusion // "-")\t\(.name)\trunner=\(.runner_name // "")"'
}

annotations() {
    gh api "repos/$repo/check-runs/$1/annotations" \
        -q '.[] | "  \(.annotation_level): \(.message | gsub("\n"; " "))"' |
        sort -u
}

# Whether at least one job was never assigned a runner and every other
# unsuccessful job is an aggregate.
only_unacquired() {
    local job conclusion name runner notes found=1
    while IFS=$'\t' read -r job conclusion name runner; do
        if grep -qxF -- "$name" <<<"$aggregates"; then
            continue
        fi
        notes="$(annotations "$job")"
        if [ "$conclusion" = cancelled ] && [[ "$notes" == *"$unacquired"* ]]; then
            found=0
            continue
        fi
        return 1
    done < <(unsuccessful_jobs)
    return "$found"
}

# Prints the verdict the latest attempt's jobs already give, if any: `failed`
# once a gating job has failed, `passed` once gate-result has succeeded.
early_verdict() {
    local job conclusion name verdict=""
    while IFS=$'\t' read -r job conclusion name; do
        [[ "$name" != *"(non-gating)"* ]] || continue
        if grep -qxF -- "$name" <<<"$aggregates"; then
            [[ "$name" != gate-result || "$conclusion" != success ]] || verdict="${verdict:-passed}"
        elif [ "$conclusion" = failure ]; then
            verdict=failed
        fi
    done < <(gh api "repos/$repo/actions/runs/$run/jobs" --paginate \
        -q '.jobs[] | "\(.id)\t\(.conclusion // "-")\t\(.name)"')
    printf '%s' "$verdict"
}

# The unsuccessful jobs that gate, each with its annotations.
report() {
    unsuccessful_jobs |
        while IFS=$'\t' read -r job conclusion name runner; do
            # A job still running has no conclusion and nothing to report.
            [ "$conclusion" != - ] || continue
            printf '\n%s [%s] %s (job %s)\n' "$name" "$conclusion" "$runner" "$job"
            annotations "$job"
        done
}

echo "watching run $run${pr:+ (PR $pr)}"
reruns=0
while :; do
    # Poll the run itself: `gh run watch` can exit non-zero while jobs still run.
    while [ "$(run_field status)" != completed ]; do
        case "$(early_verdict)" in
        passed)
            echo "run $run: gate-result succeeded"
            exit 0
            ;;
        failed)
            echo "run $run: a gating job failed; the run is still going:"
            report
            exit 1
            ;;
        esac
        sleep "$poll"
    done
    conclusion="$(run_field conclusion)"
    if [ "$conclusion" = success ]; then
        echo "run $run succeeded"
        exit 0
    fi
    if [ "$reruns" -ge "$max_reruns" ] || ! only_unacquired; then
        break
    fi
    reruns=$((reruns + 1))
    echo "run $run: only never-acquired jobs did not succeed; re-running them ($reruns/$max_reruns)"
    attempt="$(run_field attempt)"
    gh run rerun "$run" -R "$repo" --failed
    # The run reads as completed until GitHub starts the new attempt.
    for _ in 1 2 3 4 5 6 7 8 9 10 11 12; do
        if [ "$(run_field attempt)" -gt "$attempt" ]; then
            break
        fi
        sleep "$((poll < 5 ? poll : 5))"
    done
done

echo "run $run concluded $conclusion:"
report
exit 1
