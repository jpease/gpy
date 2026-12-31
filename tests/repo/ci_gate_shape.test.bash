#!/usr/bin/env bash
# tests/repo/ci_gate_shape.test.bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# pr-gate.yml cannot silently stop gating:
#   (a) it runs on pull_request, never pull_request_target, and uses no secrets
#   (b) `gate-result` always runs and `needs` every gating job (every job
#       except itself and the continue-on-error ones), so a red leg fails the
#       one required check; it `needs` no continue-on-error job, which it
#       would only wait for
#   (c) the shell job's shards (in gate-legs.yml, which pr-gate.yml calls as
#       its `gate-legs` job) run every `quality-check.sh --shell-only` part
#       exactly once on Linux, and every part but `checks` (platform
#       independent) exactly once on macOS, so sharding cannot drop a suite;
#       with skip-macos-shell the Linux shards are the same and macOS has none
#   (d) release.yml's build, package, smoke and create-release jobs carry
#       `!cancelled()`, so a proven gate (skipped legs) still builds and publishes
#   (e) rerun-unacquired.yml watches exactly the cross-platform run on main,
#       once per run, and names it as that workflow does
#   (f) only cross-platform-test.yml sets skip-macos-shell, and only to true for
#       a push whose tree release-gate-proven.sh proved; the Rust and shell
#       jobs run for every caller
#   (g) a docs-only pull request keeps the Linux Rust leg and the checks and repo
#       parts; only pr-gate.yml asks for that, and gate-result accepts a skipped
#       leg only then

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT" || exit 1

PR_GATE=".github/workflows/pr-gate.yml"
GATE_LEGS=".github/workflows/gate-legs.yml"

# shellcheck source=tests/lib/shell_e2e.sh
. "$ROOT/tests/lib/shell_e2e.sh"

require_yq

echo "--- (a) fork-safe trigger, no secrets ---"
if [[ "$(yq '.on | has("pull_request")' "$PR_GATE")" == true ]]; then
    pass "pr-gate runs on pull_request"
else
    fail "pr-gate has no pull_request trigger"
fi
if [[ "$(yq '.on | has("pull_request_target")' "$PR_GATE")" == true ]]; then
    fail "pr-gate uses pull_request_target, which hands an untrusted PR the repository's trust"
else
    pass "pr-gate has no pull_request_target trigger"
fi
if grep -qE '\$\{\{\s*secrets\.' "$PR_GATE"; then
    fail "pr-gate references secrets; a fork PR must run with none"
else
    pass "pr-gate references no secrets"
fi

echo "--- (b) gate-result needs every gating job ---"
gate_if="$(yq '.jobs.gate-result.if // ""' "$PR_GATE")"
if [[ "$(yq '.jobs | has("gate-result")' "$PR_GATE")" != true ]]; then
    fail "pr-gate.yml has no gate-result job"
    test_finish
fi
# shellcheck disable=SC2016 # a literal GitHub expression, not a shell expansion
if [[ "$gate_if" == '${{ always() }}' ]]; then
    pass "gate-result runs even when a leg failed or was cancelled"
else
    fail "gate-result needs 'if: \${{ always() }}', or a failed leg leaves it skipped (not red)"
fi
needs="$(yq '.jobs.gate-result.needs[]' "$PR_GATE")"
gating=0
advisory=0
while IFS= read -r job; do
    [[ "$job" == gate-result ]] && continue
    if [[ "$(yq ".jobs.\"$job\".continue-on-error" "$PR_GATE")" == true ]]; then
        advisory=$((advisory + 1))
        if grep -qxF -- "$job" <<<"$needs"; then
            fail "gate-result needs the non-gating job $job, so the required check waits for it"
        else
            pass "gate-result does not wait for $job"
        fi
        continue
    fi
    gating=$((gating + 1))
    if grep -qxF -- "$job" <<<"$needs"; then
        pass "gate-result needs $job"
    else
        fail "gate-result does not need $job, so a red $job would not fail the required check: $(tr '\n' ' ' <<<"$needs")"
    fi
done < <(yq '.jobs | keys | .[]' "$PR_GATE")
[[ "$gating" -gt 0 ]] || fail "found no gating jobs in $PR_GATE"
[[ "$advisory" -gt 0 ]] || fail "found no non-gating jobs in $PR_GATE"
if [[ "$(yq '.jobs."gate-legs".uses' "$PR_GATE")" == ./.github/workflows/gate-legs.yml ]]; then
    pass "pr-gate calls gate-legs.yml"
else
    fail "pr-gate's gate-legs job does not call ./.github/workflows/gate-legs.yml"
fi

echo "--- (c) the shell shards cover every --shell-only part once per OS ---"
all_parts="$(sed -n 's/^SHELL_PARTS_ALL="\(.*\)"$/\1/p' scripts/quality-check.sh)"
# The matrix is a bare `include` of three JSON job lists picked by docs-only
# and skip-macos-shell. Another key or shape would add or remove jobs in a way not
# computed here.
matrix_keys="$(yq '.jobs.shell.strategy.matrix | keys | join(",")' "$GATE_LEGS")"
include="$(yq '.jobs.shell.strategy.matrix.include' "$GATE_LEGS")"
read -r shape <<'EOF'
^\$\{\{ fromJSON\(inputs\.docs-only && '([^']*)' \|\| inputs\.skip-macos-shell && '([^']*)' \|\| '([^']*)'\) \}\}$
EOF
if [[ -z "$all_parts" ]]; then
    fail "could not read SHELL_PARTS_ALL from quality-check.sh"
elif [[ "$matrix_keys" != include || ! "$include" =~ $shape ]]; then
    fail "the shell matrix in gate-legs.yml must be one include: fromJSON(inputs.docs-only && '...' || inputs.skip-macos-shell && '...' || '...'): keys [$matrix_keys], include $include"
else
    docs_list="${BASH_REMATCH[1]}"
    skipped_list="${BASH_REMATCH[2]}"
    full_list="${BASH_REMATCH[3]}"
    docs_jobs="$(yq -p=json -o=yaml '.[] | .os + " " + .parts' <<<"$docs_list")"
    if [[ "$docs_jobs" == "ubuntu-latest checks,repo" ]]; then
        pass "docs-only: one Linux shard runs checks and repo"
    else
        fail "docs-only must run exactly [ubuntu-latest checks,repo], runs [$docs_jobs]"
    fi
    for skip in false true; do
        list="$full_list"
        oses="macos-latest ubuntu-latest "
        if [[ "$skip" == true ]]; then
            list="$skipped_list"
            oses="ubuntu-latest "
        fi
        shard_oses="$(yq -p=json -o=yaml '.[].os' <<<"$list" | LC_ALL=C sort -u | tr '\n' ' ')"
        if [[ "$shard_oses" != "$oses" ]]; then
            fail "skip-macos-shell=$skip must run shards on [$oses], runs them on [$shard_oses]"
            continue
        fi
        for os in $oses; do
            want="$(tr ',' '\n' <<<"$all_parts" | LC_ALL=C sort)"
            [[ "$os" != macos-latest ]] || want="$(grep -vx checks <<<"$want")"
            have="$(os="$os" yq -p=json -o=yaml '.[] | select(.os == strenv(os)) | .parts' <<<"$list" |
                tr ',' '\n' | LC_ALL=C sort)"
            if [[ "$have" == "$want" ]]; then
                pass "skip-macos-shell=$skip: the $os shards run each of $(tr '\n' ' ' <<<"$want")exactly once"
            else
                fail "skip-macos-shell=$skip: the $os shards run [$(tr '\n' ' ' <<<"$have")] but must run each of [$(tr '\n' ' ' <<<"$want")] exactly once"
            fi
        done
    done
fi

echo "--- (d) release jobs run when the gate was proven (its legs skipped) ---"
# release-gate runs on always() so skipped gate legs pass; every job after it
# needs a status function, or the implicit success() skips it because an
# ancestor was skipped and a proven release would never build or publish.
RELEASE=".github/workflows/release.yml"
for job in build package smoke create-release; do
    if [[ "$(yq ".jobs.\"$job\".if" "$RELEASE")" == *'!cancelled()'* ]]; then
        pass "release job $job uses !cancelled()"
    else
        fail "release job $job has no !cancelled() in its if: a skipped gate leg would skip it"
    fi
done

echo "--- (e) never-acquired jobs on main are re-run ---"
RERUN=".github/workflows/rerun-unacquired.yml"
if [[ ! -f "$RERUN" ]]; then
    fail "$RERUN is missing"
else
    # workflow_run matches by display name, so a rename would stop it silently.
    watched="$(yq '.on.workflow_run.workflows | join(",")' "$RERUN")"
    name="$(yq '.name' .github/workflows/cross-platform-test.yml)"
    if [[ -n "$name" && "$watched" == "$name" ]]; then
        pass "it watches exactly '$name'"
    else
        fail "it watches [$watched], but cross-platform-test.yml is named '$name'"
    fi
    if [[ "$(yq '.on.workflow_run.branches | join(",")' "$RERUN")" == main ]]; then
        pass "it watches main only"
    else
        fail "it is not limited to branches: [main]"
    fi
    rerun_if="$(yq '.jobs.rerun.if' "$RERUN")"
    if [[ "$rerun_if" == *"workflow_run.run_attempt == 1"* && "$rerun_if" == *"workflow_run.conclusion == 'failure'"* ]]; then
        pass "it starts one watcher, on the failed first attempt"
    else
        fail "the rerun job must be limited to a failed first attempt: $rerun_if"
    fi
fi

echo "--- (f) only a proven push to main drops the macOS shell shards ---"
XPLAT=".github/workflows/cross-platform-test.yml"

# expect LABEL WANT WORKFLOW YQ_EXPRESSION
expect() {
    local got
    got="$(yq "$4" "$3")"
    if [[ "$got" == "$2" ]]; then
        pass "$1"
    else
        fail "$1: $3 $4 is '$got', not '$2'"
    fi
}

expect "skip-macos-shell defaults to running every shard" false "$GATE_LEGS" \
    '.on.workflow_call.inputs."skip-macos-shell".default'
# shellcheck disable=SC2016 # a literal GitHub expression, not a shell expansion
expect "the Rust job runs on both systems, and on Linux for docs-only" \
    '${{ fromJSON(inputs.docs-only && '\''["ubuntu-latest"]'\'' || '\''["ubuntu-latest", "macos-latest"]'\'') }}' \
    "$GATE_LEGS" '.jobs.rust.strategy.matrix.os'
# shellcheck disable=SC2016 # a literal GitHub expression, not a shell expansion
expect "the release build runs where the Rust job does" \
    '${{ fromJSON(inputs.docs-only && '\''["ubuntu-latest"]'\'' || '\''["ubuntu-latest", "macos-latest"]'\'') }}' \
    "$GATE_LEGS" '.jobs."release-build".strategy.matrix.os'
expect "no caller input can skip the Rust, release or shell job" "" "$GATE_LEGS" \
    '[.jobs.rust.if, .jobs."release-build".if, .jobs.shell.if] | map(select(. != null)) | join(",")'

callers=0
for wf in .github/workflows/*.yml; do
    while IFS=' ' read -r job sets docs; do
        [[ -n "$job" ]] || continue
        callers=$((callers + 1))
        if [[ "$docs" == true && "$wf" != "$PR_GATE" ]]; then
            fail "$wf job $job sets docs-only; only $PR_GATE may"
        fi
        if [[ "$sets" == true && "$wf" != "$XPLAT" ]]; then
            fail "$wf job $job sets skip-macos-shell; only $XPLAT may"
        else
            pass "$wf job $job may call gate-legs.yml with skip-macos-shell set: $sets"
        fi
    done < <(yq '.jobs | to_entries | .[] | select((.value.uses // "") | test("/gate-legs\.yml")) |
        .key + " " + ((.value.with // {}) | has("skip-macos-shell") | tostring) +
        " " + ((.value.with // {}) | has("docs-only") | tostring)' "$wf")
done
[[ "$callers" -ge 3 ]] || fail "found $callers callers of gate-legs.yml, expected pr-gate, release and cross-platform-test"

# shellcheck disable=SC2016 # literal GitHub expressions, not shell expansions
{
    expect "it skips them only for a proven tree" \
        '${{ needs.proof.result == '\''success'\'' && needs.proof.outputs.proven == '\''true'\'' }}' \
        "$XPLAT" '.jobs."gate-legs".with."skip-macos-shell"'
    expect "it runs the legs even when the proof job failed" '${{ !cancelled() }}' \
        "$XPLAT" '.jobs."gate-legs".if'
    expect "it waits for the proof" proof "$XPLAT" '.jobs."gate-legs".needs | join(",")'
    expect "the proof is the proven step's answer" '${{ steps.proven.outputs.proven }}' \
        "$XPLAT" '.jobs.proof.outputs.proven'
}
expect "only a push is ever proven" "github.event_name == 'push'" \
    "$XPLAT" '.jobs.proof.steps[] | select(.id == "proven") | .if'

# Run the proven step with a stand-in proof script.
step="$(yq '.jobs.proof.steps[] | select(.id == "proven") | .run' "$XPLAT")"
sandbox="$(mktemp -d "${TMPDIR:-/tmp}/ci-gate-shape.XXXXXX")"
trap 'rm -rf "$sandbox"' EXIT
mkdir "$sandbox/scripts"
# proof_case LABEL WANT STUB_BODY: the step's `proven` output is WANT.
proof_case() {
    local label="$1" want="$2" got rc
    printf '#!/bin/sh\n%s\n' "$3" >"$sandbox/scripts/release-gate-proven.sh"
    chmod +x "$sandbox/scripts/release-gate-proven.sh"
    : >"$sandbox/output"
    (cd "$sandbox" && GITHUB_SHA=abc REPO=o/r GITHUB_OUTPUT="$sandbox/output" bash -e -c "$step") >/dev/null 2>&1
    rc=$?
    got="$(sed -n 's/^proven=//p' "$sandbox/output")"
    if [[ "$rc" -eq 0 && "$got" == "$want" ]]; then
        pass "$label: proven=$want"
    else
        fail "$label: rc=$rc proven='$got', expected proven=$want"
    fi
}
# shellcheck disable=SC2016 # expands in the stub
proof_case "a proven commit, asked about by SHA and repository" true \
    '[ "$*" = "--sha abc --repo o/r" ] && echo proven=true || echo proven=false'
proof_case "an unproven commit" false 'echo proven=false'
proof_case "a script that fails after claiming proof" false 'echo proven=true; exit 1'

echo "--- (g) a docs-only pull request runs less, and nothing else may ---"
expect "docs-only defaults to the full legs" false "$GATE_LEGS" '.on.workflow_call.inputs."docs-only".default'
# shellcheck disable=SC2016 # literal GitHub expressions, not shell expansions
{
    expect "pr-gate passes the classification on" '${{ needs.changes.outputs.docs-only == '\''true'\'' }}' \
        "$PR_GATE" '.jobs."gate-legs".with."docs-only"'
    expect "the classification is the classify step's answer" '${{ steps.classify.outputs.docs-only }}' \
        "$PR_GATE" '.jobs.changes.outputs."docs-only"'
    for job in perf fresh-install windows-gate; do
        expect "$job is skipped only for docs-only" '${{ needs.changes.outputs.docs-only != '\''true'\'' }}' \
            "$PR_GATE" ".jobs.\"$job\".if"
    done
}
expect "no other gating job has a condition" "" "$PR_GATE" \
    '[.jobs.changes.if, .jobs."gate-legs".if, .jobs."new-allows".if] | map(select(. != null)) | join(",")'

verdict="$(yq '.jobs."gate-result".steps[] | select(.id == "verdict") | .run' "$PR_GATE")"
# verdict_case LABEL pass|red DOCS_ONLY [JOB=RESULT...]: other jobs succeeded.
verdict_case() {
    local label="$1" want="$2" json got=pass pair
    json="$(jq -n --arg d "$3" --arg jobs "$needs" \
        '($jobs | split("\n") | map({key: ., value: {result: "success", outputs: {}}}) | from_entries)
            | .changes.outputs["docs-only"] = $d')"
    shift 3
    for pair in "$@"; do
        json="$(jq --arg k "${pair%%=*}" --arg v "${pair#*=}" '.[$k].result = $v' <<<"$json")"
    done
    NEEDS="$json" bash -c "$verdict" >/dev/null 2>&1 || got=red
    if [[ "$got" == "$want" ]]; then
        pass "gate-result, $label: $want"
    else
        fail "gate-result, $label: $got, expected $want"
    fi
}
if [[ -z "$verdict" ]]; then
    fail "gate-result has no step with id 'verdict'"
else
    skips=(perf=skipped fresh-install=skipped windows-gate=skipped)
    verdict_case "full run, all green" pass false
    verdict_case "docs-only run" pass true "${skips[@]}"
    verdict_case "legs skipped on a full run" red false "${skips[@]}"
    verdict_case "legs skipped with no classification" red "" "${skips[@]}"
    verdict_case "docs-only run without the gate legs" red true "${skips[@]}" gate-legs=skipped
    verdict_case "docs-only run with a red leg" red true "${skips[@]}" gate-legs=failure
    verdict_case "docs-only run with a red performance job" red true perf=failure
    verdict_case "a failed classification" red "" changes=failure gate-legs=skipped "${skips[@]}"
fi

test_finish "the CI gate keeps its shape"
