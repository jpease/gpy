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
#       independent) exactly once on macOS, so sharding cannot drop a suite
#   (d) release.yml's build, package, smoke and create-release jobs carry
#       `!cancelled()`, so a proven gate (skipped legs) still builds and publishes
#   (e) rerun-unacquired.yml watches exactly the cross-platform run on main,
#       once per run, and names it as that workflow does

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
# The matrix is a bare `include` list, one entry per job. Another key would add
# or remove jobs in a way not computed here.
matrix_keys="$(yq '.jobs.shell.strategy.matrix | keys | join(",")' "$GATE_LEGS")"
shard_oses="$(yq '.jobs.shell.strategy.matrix.include[].os' "$GATE_LEGS" | LC_ALL=C sort -u | tr '\n' ' ')"
if [[ -z "$all_parts" ]]; then
    fail "could not read SHELL_PARTS_ALL from quality-check.sh"
elif [[ "$matrix_keys" != include || "$shard_oses" != "macos-latest ubuntu-latest " ]]; then
    fail "the shell matrix in gate-legs.yml must be an include list for ubuntu-latest and macos-latest: keys [$matrix_keys], systems [$shard_oses]"
else
    for os in ubuntu-latest macos-latest; do
        want="$(tr ',' '\n' <<<"$all_parts" | LC_ALL=C sort)"
        [[ "$os" != macos-latest ]] || want="$(grep -vx checks <<<"$want")"
        have="$(os="$os" yq '.jobs.shell.strategy.matrix.include[] | select(.os == strenv(os)) | .parts' "$GATE_LEGS" |
            tr ',' '\n' | LC_ALL=C sort)"
        if [[ "$have" == "$want" ]]; then
            pass "the $os shards run each of $(tr '\n' ' ' <<<"$want")exactly once"
        else
            fail "the $os shards run [$(tr '\n' ' ' <<<"$have")] but must run each of [$(tr '\n' ' ' <<<"$want")] exactly once"
        fi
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

test_finish "the CI gate keeps its shape"
