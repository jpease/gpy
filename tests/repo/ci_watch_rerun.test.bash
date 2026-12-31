#!/usr/bin/env bash
# tests/repo/ci_watch_rerun.test.bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# scripts/ci-watch.sh re-runs a run only when every unsuccessful job was never
# assigned a runner (aggregate jobs aside), and at most GPY_CI_WATCH_RERUNS
# times. Given only a pull request, it watches a run of the PR's head commit.
# Driven by a stub `gh` that serves one JSON file per run attempt.

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT" || exit 1

# shellcheck source=tests/lib/shell_e2e.sh
. "$ROOT/tests/lib/shell_e2e.sh"

test_require_command jq

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

mkdir -p "$tmp/bin"
cat >"$tmp/bin/gh" <<'EOF'
#!/usr/bin/env bash
# Stub gh: `pr view`, `run list`, `run view`, `run rerun`, and `api` for jobs
# and annotations.
state="$GH_STUB_STATE"
query=""
prev=""
for arg in "$@"; do
    if [[ "$prev" == -q ]]; then query="$arg"; fi
    prev="$arg"
done
emit() { if [[ -n "$query" ]]; then jq -r "$query"; else cat; fi; }
attempt="$(cat "$state/attempt")"
case "$1 $2" in
"pr view")
    echo "pr view" >>"$state/lookups"
    echo '{"headRefName":"fix/x","headRefOid":"NEW"}' | emit
    ;;
"run list")
    # The branch's newest run without --commit; the head commit's run from
    # call number `appears` on; `[]` otherwise.
    echo "run list" >>"$state/lookups"
    calls="$(grep -cx 'run list' "$state/lookups")"
    if [[ " $* " != *" --commit "* ]]; then
        emit <"$state/list.branch.json"
    elif [[ " $* " == *" --commit NEW "* && "$calls" -ge "$(cat "$state/appears")" ]]; then
        emit <"$state/list.commit.json"
    else
        echo '[]' | emit
    fi
    ;;
"run view")
    # A watcher that never reaches a verdict must not hang the suite.
    echo . >>"$state/views"
    if [[ "$(wc -l <"$state/views")" -ge 50 ]]; then
        echo '{"status":"completed","conclusion":"timed_out","attempt":1}' | emit
    else
        emit <"$state/run.$attempt.json"
    fi
    ;;
"run rerun")
    echo "$((attempt + 1))" >"$state/attempt"
    echo rerun >>"$state/reruns"
    ;;
"api "*/jobs) emit <"$state/jobs.$attempt.json" ;;
"api "*/annotations)
    id="${2%/annotations}"
    emit <"$state/annotations.${id##*/}.json"
    ;;
*)
    echo "stub gh: unexpected call: $*" >&2
    exit 1
    ;;
esac
EOF
chmod +x "$tmp/bin/gh"

NOT_ACQUIRED='The job was not acquired by Runner of type hosted even after multiple attempts'

# new_state NAME: an empty scenario directory with the annotations every
# scenario shares. Job 11 is a macOS leg, 12 the aggregate, 13 a Rust leg.
new_state() {
    state="$tmp/$1"
    mkdir -p "$state"
    echo 1 >"$state/attempt"
    : >"$state/reruns"
    printf '[{"annotation_level":"failure","message":"%s"}]' "$NOT_ACQUIRED" >"$state/annotations.11.json"
    echo '[{"annotation_level":"failure","message":"gating leg(s) did not succeed: gate-legs"}]' >"$state/annotations.12.json"
    echo '[{"annotation_level":"failure","message":"Process completed with exit code 1."}]' >"$state/annotations.13.json"
}

# attempt N CONCLUSION JOB...: what attempt N of the run reports. A JOB is
# `id:conclusion:name`.
attempt() {
    local n="$1" conclusion="$2" jobs="" job id rest
    shift 2
    printf '{"status":"completed","conclusion":"%s","attempt":%s}' "$conclusion" "$n" >"$state/run.$n.json"
    for job in "$@"; do
        id="${job%%:*}"
        rest="${job#*:}"
        jobs+="${jobs:+,}{\"id\":$id,\"conclusion\":$(c="${rest%%:*}"; [[ -n "$c" ]] && printf '"%s"' "$c" || echo null),\"name\":\"${rest#*:}\",\"runner_name\":null}"
    done
    printf '{"jobs":[%s]}' "$jobs" >"$state/jobs.$n.json"
}

# watch: run ci-watch.sh on the current scenario; sets `out`, `rc`, `reruns`.
watch() {
    out="$(PATH="$tmp/bin:$PATH" GH_STUB_STATE="$state" GPY_CI_WATCH_POLL=0 \
        "$ROOT/scripts/ci-watch.sh" 1 4242 2>&1)"
    rc=$?
    reruns="$(wc -l <"$state/reruns" | tr -d ' ')"
}

MACOS='11:cancelled:gate-legs / Shell gate (macos-latest, bash1)'
AGGREGATE='12:failure:gate-result'
RUST='13:failure:gate-legs / Rust gate (ubuntu-latest)'

new_state unacquired_then_green
attempt 1 failure "$MACOS" "$AGGREGATE"
attempt 2 success
watch
if [[ "$rc" -eq 0 && "$reruns" -eq 1 ]]; then
    pass "a run that failed only on a never-acquired job is re-run and then succeeds"
else
    fail "never-acquired run: rc=$rc reruns=$reruns: $out"
fi

new_state real_failure
attempt 1 failure "$MACOS" "$RUST" "$AGGREGATE"
watch
if [[ "$rc" -eq 1 && "$reruns" -eq 0 && "$out" == *"Rust gate (ubuntu-latest)"* ]]; then
    pass "a run with a real failure beside a never-acquired job is not re-run"
else
    fail "real failure: rc=$rc reruns=$reruns: $out"
fi

new_state superseded
attempt 1 cancelled "$MACOS"
echo '[{"annotation_level":"failure","message":"Canceling since a higher priority waiting request for pr-gate-1 exists"}]' >"$state/annotations.11.json"
watch
if [[ "$rc" -eq 1 && "$reruns" -eq 0 ]]; then
    pass "a job cancelled for another reason is not re-run"
else
    fail "superseded run: rc=$rc reruns=$reruns: $out"
fi

new_state never_acquired
for n in 1 2 3 4; do
    attempt "$n" failure "$MACOS" "$AGGREGATE"
done
watch
if [[ "$rc" -eq 1 && "$reruns" -eq 3 && "$out" == *"not acquired by Runner"* ]]; then
    pass "re-runs stop after three and the last attempt is reported"
else
    fail "rerun cap: rc=$rc reruns=$reruns: $out"
fi

new_state reruns_disabled
attempt 1 failure "$MACOS" "$AGGREGATE"
out="$(PATH="$tmp/bin:$PATH" GH_STUB_STATE="$state" GPY_CI_WATCH_POLL=0 GPY_CI_WATCH_RERUNS=0 \
    "$ROOT/scripts/ci-watch.sh" 1 4242 2>&1)"
rc=$?
if [[ "$rc" -eq 1 && ! -s "$state/reruns" ]]; then
    pass "GPY_CI_WATCH_RERUNS=0 never re-runs"
else
    fail "reruns disabled: rc=$rc: $out"
fi

new_state run_without_pr
attempt 1 failure "$MACOS"
attempt 2 success
out="$(PATH="$tmp/bin:$PATH" GH_STUB_STATE="$state" GPY_CI_WATCH_POLL=0 \
    "$ROOT/scripts/ci-watch.sh" --run 4242 2>&1)"
rc=$?
if [[ "$rc" -eq 0 && "$(wc -l <"$state/reruns")" -eq 1 && "$out" == *"watching run 4242"* && "$out" != *PR* ]]; then
    pass "--run watches a run that has no pull request"
else
    fail "--run: rc=$rc: $out"
fi

for args in "" "--run"; do
    # shellcheck disable=SC2086 # an empty `args` must pass no argument
    out="$(PATH="$tmp/bin:$PATH" GH_STUB_STATE="$state" "$ROOT/scripts/ci-watch.sh" $args 2>&1)"
    rc=$?
    if [[ "$rc" -eq 2 && "$out" == usage:* ]]; then
        pass "'ci-watch.sh $args' is a usage error"
    else
        fail "'ci-watch.sh $args': rc=$rc: $out"
    fi
done

# running N JOB...: attempt N is still going; a job's conclusion may be empty.
running() {
    local n="$1"
    shift
    attempt "$n" "" "$@"
    printf '{"status":"in_progress","conclusion":null,"attempt":%s}' "$n" >"$state/run.$n.json"
}
PENDING='14::gate-legs / Shell gate (ubuntu-latest, bash2)'

new_state early_failure
running 1 "$RUST" "$PENDING"
watch
if [[ "$rc" -eq 1 && "$out" == *"Rust gate (ubuntu-latest) [failure]"* && "$out" != *bash2* ]]; then
    pass "a gating failure is reported while the run is still going"
else
    fail "early failure: rc=$rc: $out"
fi

new_state early_success
running 1 '12:success:gate-result' '15::Coverage (non-gating)'
watch
if [[ "$rc" -eq 0 && "$out" == *"gate-result succeeded"* ]]; then
    pass "a green gate-result ends the watch before the non-gating jobs do"
else
    fail "early success: rc=$rc: $out"
fi

new_state non_gating_failure
running 1 '16:failure:Advisory benchmarks (non-gating)' "$PENDING"
watch
if [[ "$out" != *"a gating job failed"* && "$(wc -l <"$state/views")" -ge 49 ]]; then
    pass "a failed non-gating job does not end the watch"
else
    fail "non-gating failure: rc=$rc: $out"
fi

# head_state NAME APPEARS: the branch already has a green run of an older
# commit; the head commit's run shows up on lookup number APPEARS.
head_state() {
    new_state "$1"
    attempt 1 success
    : >"$state/lookups"
    echo '[{"databaseId":111}]' >"$state/list.branch.json"
    echo '[{"databaseId":222}]' >"$state/list.commit.json"
    echo "$2" >"$state/appears"
}

# watch_pr ARGS...: run ci-watch.sh on the current scenario; sets `out`, `rc`.
watch_pr() {
    out="$(PATH="$tmp/bin:$PATH" GH_STUB_STATE="$state" GPY_CI_WATCH_POLL=0 \
        "$ROOT/scripts/ci-watch.sh" "$@" 2>&1)"
    rc=$?
}

head_state late_run 2
watch_pr 1
if [[ "$rc" -eq 0 && "$out" == *"watching run 222 (PR 1)"* ]]; then
    pass "the run of the PR's head commit is watched once it appears"
else
    fail "late head run: rc=$rc: $out"
fi

head_state no_run 99
watch_pr 1
if [[ "$rc" -eq 1 && "$out" == *"PR 1 at NEW"* && "$out" != *succeeded* &&
    "$(grep -cx 'run list' "$state/lookups")" -eq 12 ]]; then
    pass "a head commit that never gets a run fails after 12 lookups, naming the commit"
else
    fail "no head run: rc=$rc lookups=$(grep -cx 'run list' "$state/lookups"): $out"
fi

head_state explicit_run 1
watch_pr 1 4242
if [[ "$rc" -eq 0 && ! -s "$state/lookups" ]]; then
    pass "an explicit run ID looks nothing up"
else
    fail "explicit run ID: rc=$rc lookups=$(cat "$state/lookups"): $out"
fi

test_finish "ci-watch.sh watches the head commit's run and re-runs only never-acquired jobs, at most three times"
