#!/usr/bin/env bash
# tests/bash/duration_measures_command_line.test.bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# A command line is timed from Enter to the next prompt and counted once: by
# PS0 on Bash 4.4+, and by the DEBUG trap of older Bash, which the cases
# marked "DEBUG-trap path" select here with `__gpy_test_preexec=debug`. A stub
# `gpy` on PATH records what each prompt receives: --duration-ms (`-` when
# none) in $GPY_DUR_LOG, --cmd in $GPY_DUR_LOG.cmd and --status in
# $GPY_DUR_LOG.status.

# shellcheck disable=SC2016
# Single quotes are load-bearing: the child shell expands them.

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT" || exit 1
# shellcheck source=tests/lib/shell_e2e.sh
. "$ROOT/tests/lib/shell_e2e.sh"

if (( BASH_VERSINFO[0] < 5 )); then
    test_skip "bash $BASH_VERSION has no EPOCHREALTIME duration method"
fi

T="$(mktemp -d "${TMPDIR:-/tmp}/gpy-duration.XXXXXX")"
cleanup() { rm -rf "$T"; }
trap cleanup EXIT
# Child's config and env flags disable the agent and its supervisor.
source "$ROOT/tests/lib/supervisor_off.bash" "$T"

# Scrub every GPY_* variable inherited from the developer's shell.
gpy_scrub=()
while IFS='=' read -r env_name _; do
    case "$env_name" in
        GPY_*) gpy_scrub+=(-u "$env_name") ;;
    esac
done < <(env)

mkdir -p "$T/bin"
cat >"$T/bin/gpy" <<'STUB'
#!/bin/sh
[ "$3" = --exit ] && exit 0
dur=-
while [ $# -gt 0 ]; do
    case $1 in
        --duration-ms) dur="$2" ;;
        --cmd) echo "$2" >>"$GPY_DUR_LOG.cmd" ;;
        --status) echo "$2" >>"$GPY_DUR_LOG.status" ;;
    esac
    shift
done
echo "$dur" >>"$GPY_DUR_LOG"
printf '> '
STUB
chmod +x "$T/bin/gpy"

# make_rc NAME BEFORE AFTER: rc that runs BEFORE, sources gpy.bash, writes $T/NAME.pid, runs AFTER.
make_rc() {
    printf '%s\nsource "%s/bash/gpy.bash"\necho "$$" >"%s/%s.pid"\n%s\n' \
        "$2" "$ROOT" "$T" "$1" "$3" >"$T/$1.rc"
}

# run_session NAME FEEDER: interactive bash on rc NAME fed FEEDER's stdout.
run_session() {
    "$2" | env "${gpy_scrub[@]}" \
        GPY_AGENT_SUPERVISOR_ENABLED=0 \
        GPY_AGENT_SOCKET_PATH="$T/missing.sock" \
        HOME="$T" XDG_CACHE_HOME="$T/cache" XDG_CONFIG_HOME="$T/config" \
        XDG_RUNTIME_DIR="$T/run" TMPDIR="$T" \
        GPY_DUR_LOG="$T/$1.dur" \
        PATH="$T/bin:/usr/bin:/bin" TERM=dumb GPY_TEST_ENTRY="$ROOT/bash/gpy.bash" \
        "$BASH" --noprofile --rcfile "$T/$1.rc" -i 2>&1
}

# `report OUTPUT KEY` -- the value the session printed as KEY=<n>.
report() {
    printf '%s\n' "$1" | grep -oE "$2=[0-9-]+" | tail -n 1 | cut -d= -f2
}

# `expect_at_least|expect_below OUTPUT KEY LIMIT LABEL`
expect_at_least() {
    local value
    value="$(report "$1" "$2")"
    if [[ -n "$value" && "$value" -ge "$3" ]]; then
        pass "$4: ${value} ms"
    else
        fail "$4: ${value:-no value} ms, expected >= $3"
    fi
}
expect_below() {
    local value
    value="$(report "$1" "$2")"
    if [[ -n "$value" && "$value" -lt "$3" ]]; then
        pass "$4: ${value} ms"
    else
        fail "$4: ${value:-no value} ms, expected < $3"
    fi
}
# `expect_report OUTPUT KEY WANT LABEL`
expect_report() {
    check "$4" "$3" "$(report "$1" "$2")"
}

echo "=== another PROMPT_COMMAND entry does not reset the start time ==="
make_rc preset "PROMPT_COMMAND='true'" ""
feed_preset() {
    printf '%s\n' 'sleep 1.2' 'echo "D_sleep=$(tail -n 1 "$GPY_DUR_LOG")"' 'exit'
}
out="$(run_session preset feed_preset)"
expect_at_least "$out" D_sleep 1100 "sleep 1.2 with PROMPT_COMMAND='true' preset"

echo "=== a list and a loop count from their first command ==="
make_rc plain "" ""
feed_lists() {
    printf '%s\n' 'sleep 1.2; true' 'echo "D_list=$(tail -n 1 "$GPY_DUR_LOG")"' \
        'for i in 1 2 3; do sleep 0.4; done' 'echo "D_loop=$(tail -n 1 "$GPY_DUR_LOG")"' 'exit'
}
out="$(run_session plain feed_lists)"
expect_at_least "$out" D_list 1100 "sleep 1.2; true"
expect_at_least "$out" D_loop 1100 "for i in 1 2 3; do sleep 0.4; done"

echo "=== a SIGURG during the command does not reset the start time ==="
feed_urg() {
    # This session's rc writes the PID file once gpy is loaded.
    shell_e2e_poll 10 test -s "$T/plain.pid" || return
    printf '%s\n' 'sleep 1.5'
    # Doorbell lands 0.5 s into the 1.5 s command; report typed after it ends.
    sleep 0.5
    kill -URG "$(cat "$T/plain.pid")"
    sleep 1.5
    printf '%s\n' 'echo "D_urg=$(tail -n 1 "$GPY_DUR_LOG")"' 'exit'
}
rm -f "$T/plain.pid"
out="$(run_session plain feed_urg)"
expect_at_least "$out" D_urg 1400 "SIGURG 0.5 s into sleep 1.5"

echo "=== idle time at the prompt is never counted ==="
feed_idle() {
    printf '%s\n' 'true'
    # Idle at the prompt for 1.5 s; none of it may be counted.
    sleep 1.5
    printf '%s\n' 'true' 'echo "D_idle=$(tail -n 1 "$GPY_DUR_LOG")"' 'exit'
}
out="$(run_session plain feed_idle)"
expect_below "$out" D_idle 200 "true after 1.5 s idle"

make_rc appended "" "PROMPT_COMMAND+='; :'"
out="$(run_session appended feed_idle)"
expect_below "$out" D_idle 200 "true after 1.5 s idle, '; :' appended to PROMPT_COMMAND after gpy"

echo "=== an empty Enter after idle time reports no duration ==="
feed_idle_empty() {
    printf '%s\n' 'true'
    sleep 1.5
    printf '%s\n' '' 'echo "D_empty=$(tail -n 1 "$GPY_DUR_LOG")"' 'exit'
}
out="$(run_session plain feed_idle_empty)"
expect_report "$out" D_empty - "empty Enter after 1.5 s idle"
out="$(run_session appended feed_idle_empty)"
expect_report "$out" D_empty - "empty Enter after 1.5 s idle, '; :' appended to PROMPT_COMMAND after gpy"
make_rc functrace "" "set -T"
out="$(run_session functrace feed_idle_empty)"
expect_report "$out" D_empty - "empty Enter after 1.5 s idle under set -T"
make_rc user_ps0 "PS0='user-ps0:'" ""
out="$(run_session user_ps0 feed_idle_empty)"
expect_report "$out" D_empty - "empty Enter after 1.5 s idle with the user's own PS0"
if [[ "$out" == *user-ps0:* ]]; then
    pass "the user's own PS0 is still printed"
else
    fail "the user's own PS0 is no longer printed"
fi

feed_idle_empty_failed() {
    printf '%s\n' 'false'
    sleep 1.5
    printf '%s\n' '' 'echo "D_empty=$(tail -n 1 "$GPY_DUR_LOG")"' 'exit'
}
make_rc err_trap "trap 'echo err-trap' ERR" ""
out="$(run_session err_trap feed_idle_empty_failed)"
expect_report "$out" D_empty - "empty Enter 1.5 s after a failed command, with an ERR trap"

echo "=== a line that is only a subshell is counted once and timed ==="
feed_subshell() {
    printf '%s\n' 'true' 'echo "C_base=$(tail -n 1 "$GPY_DUR_LOG.cmd")"' \
        '(sleep 1.2)' \
        'echo "D_sub=$(tail -n 1 "$GPY_DUR_LOG") C_sub=$(tail -n 1 "$GPY_DUR_LOG.cmd")"' \
        '(sleep 1.2) && true' \
        'echo "D_and=$(tail -n 1 "$GPY_DUR_LOG") C_and=$(tail -n 1 "$GPY_DUR_LOG.cmd")"' \
        '(sleep 1.2; exit 3)' \
        'echo "D_fail=$(tail -n 1 "$GPY_DUR_LOG") C_fail=$(tail -n 1 "$GPY_DUR_LOG.cmd") S_fail=$(tail -n 1 "$GPY_DUR_LOG.status")"' \
        'exit'
}
out="$(run_session plain feed_subshell)"
# Each report line above is a command line of its own.
c_base="$(report "$out" C_base)"
expect_at_least "$out" D_sub 1100 "(sleep 1.2)"
expect_report "$out" C_sub "$((c_base + 2))" "(sleep 1.2) advances --cmd once"
expect_at_least "$out" D_and 1100 "(sleep 1.2) && true"
expect_report "$out" C_and "$((c_base + 4))" "(sleep 1.2) && true advances --cmd once"
expect_at_least "$out" D_fail 1100 "(sleep 1.2; exit 3)"
expect_report "$out" C_fail "$((c_base + 6))" "(sleep 1.2; exit 3) advances --cmd once"
expect_report "$out" S_fail 3 "(sleep 1.2; exit 3) keeps its status"

echo "=== re-sourcing adds no second hook ==="
# count NEEDLE TEXT, as child code: how often NEEDLE occurs in TEXT.
count_fn='__count() { local c="$2" n=0; while [[ "$c" == *"$1"* ]]; do c="${c#*"$1"}"; n=$((n + 1)); done; echo "$n"; }'
feed_resource() {
    printf '%s\n' 'source "$GPY_TEST_ENTRY"' 'source "$GPY_TEST_ENTRY"' "$count_fn" \
        'echo "PRECMDS=$(__count __gpy_precmd "${PROMPT_COMMAND[*]}") ARMS=$(__count __gpy_arm "${PROMPT_COMMAND[*]}") PS0S=$(__count __gpy_ps0_start= "${PS0-}")"' \
        'exit'
}
# expect_hooks OUTPUT PRECMDS ARMS PS0S LABEL
expect_hooks() {
    check "$5 holds one of each hook after re-sourcing" "$2 $3 $4" \
        "$(report "$1" PRECMDS) $(report "$1" ARMS) $(report "$1" PS0S)"
}
out="$(run_session plain feed_resource)"
expect_hooks "$out" 1 0 1 "string PROMPT_COMMAND"

if (( BASH_VERSINFO[0] > 5 || (BASH_VERSINFO[0] == 5 && BASH_VERSINFO[1] >= 1) )); then
    echo "=== array PROMPT_COMMAND (bash >= 5.1) ==="
    make_rc array "PROMPT_COMMAND=(true)" ""
    out="$(run_session array feed_preset)"
    expect_at_least "$out" D_sleep 1100 "sleep 1.2 with PROMPT_COMMAND=(true) preset"
    out="$(run_session array feed_resource)"
    expect_hooks "$out" 1 0 1 "array PROMPT_COMMAND"

    make_rc array_appended "PROMPT_COMMAND=(true)" "PROMPT_COMMAND+=(':')"
    out="$(run_session array_appended feed_idle)"
    expect_below "$out" D_idle 200 "true after 1.5 s idle, ':' element appended after gpy"
    out="$(run_session array_appended feed_idle_empty)"
    expect_report "$out" D_empty - "empty Enter after 1.5 s idle, ':' element appended after gpy"
    # An rc file that puts its own hook first, as direnv's does: sourced
    # again, it leaves gpy's hook in a later element.
    make_rc array_first "first() { :; }; PROMPT_COMMAND=(first \"\${PROMPT_COMMAND[@]}\")" ""
    feed_resource_rc() {
        printf '%s\n' 'source "$HOME/array_first.rc"' 'source "$HOME/array_first.rc"' 'sleep 1.2' \
            'echo "D_sleep=$(tail -n 1 "$GPY_DUR_LOG")"' "$count_fn" \
            'echo "PRECMDS=$(__count __gpy_precmd "${PROMPT_COMMAND[*]}")"' 'exit'
    }
    out="$(run_session array_first feed_resource_rc)"
    expect_at_least "$out" D_sleep 1100 "sleep 1.2 after re-sourcing an rc that prepends to the array"
    expect_report "$out" PRECMDS 1 "one precmd hook after re-sourcing an rc that prepends to the array"

    make_rc array_late "" "PROMPT_COMMAND+=(':')"
    out="$(run_session array_late feed_idle_empty)"
    expect_report "$out" D_empty - "empty Enter after 1.5 s idle, PROMPT_COMMAND made an array after gpy"
fi

echo "=== DEBUG-trap path (Bash older than 4.4) ==="
make_rc debug_preset "__gpy_test_preexec=debug; PROMPT_COMMAND='true'" ""
out="$(run_session debug_preset feed_preset)"
expect_at_least "$out" D_sleep 1100 "sleep 1.2 with PROMPT_COMMAND='true' preset"
make_rc debug_plain "__gpy_test_preexec=debug" ""
out="$(run_session debug_plain feed_lists)"
expect_at_least "$out" D_list 1100 "sleep 1.2; true"
expect_at_least "$out" D_loop 1100 "for i in 1 2 3; do sleep 0.4; done"
out="$(run_session debug_plain feed_idle)"
expect_below "$out" D_idle 200 "true after 1.5 s idle"
out="$(run_session debug_plain feed_idle_empty)"
expect_report "$out" D_empty - "empty Enter after 1.5 s idle"
make_rc debug_functrace "__gpy_test_preexec=debug" "set -T"
out="$(run_session debug_functrace feed_idle_empty)"
expect_report "$out" D_empty - "empty Enter after 1.5 s idle under set -T"
make_rc debug_err_trap "__gpy_test_preexec=debug; trap 'echo err-trap' ERR" ""
out="$(run_session debug_err_trap feed_idle_empty_failed)"
expect_report "$out" D_empty - "empty Enter 1.5 s after a failed command, with an ERR trap"
out="$(run_session debug_plain feed_resource)"
expect_hooks "$out" 1 1 0 "string PROMPT_COMMAND"

test_finish
