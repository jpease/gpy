#!/usr/bin/env bash
# shellcheck disable=SC2016
# tests/bash/pty_session_caller_death.test.bash
# SPDX-License-Identifier: GPL-3.0-or-later
# tests/lib/pty_session.py must not keep a test's output open, and a session
# whose test is SIGKILLed before it can `stop` must end by itself: whatever
# reads the test's output gets EOF, and the driver and its shell exit.

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
# shellcheck source=tests/lib/shell_e2e.sh
. "$ROOT/tests/lib/shell_e2e.sh"

test_require_command python3

pty="$ROOT/tests/lib/pty_session.py"
scratch="$(mktemp -d "${TMPDIR:-/tmp}/gpy-pty.XXXXXX")" || exit 1
caller_pid=""

# session_pids NAME...: each session's driver PID and, when its shell has
# announced one, the shell's.
session_pids() {
    local name
    for name; do
        [[ -s "$scratch/$name/pid" ]] && printf '%s\n' "$(cat "$scratch/$name/pid")"
        sed -n 's/.*SHELL_PID=\([0-9][0-9]*\).*/\1/p' "$scratch/$name/transcript" 2>/dev/null |
            head -n 1
    done
}
cleanup() {
    local pid
    for pid in $caller_pid $(session_pids live plain deaf); do
        kill -9 "$pid" 2>/dev/null
    done
    rm -rf "$scratch"
}
trap cleanup EXIT

# While the caller lives: `cat` ends only once nothing holds its pipe, here the
# caller's stdout, stderr and a further copy such as a test harness keeps.
{
    python3 "$pty" start "$scratch/live" -- sleep 30 2>&1 3>&1 | cat >/dev/null
    : >"$scratch/released"
} &
if shell_e2e_poll 5 test -e "$scratch/released"; then
    pass "a running session holds none of its caller's output"
else
    fail "a running session keeps its caller's output open"
fi

# A killed caller. The `deaf` shell ignores the hang-up, as a stuck one would.
printf 'echo "SHELL_PID=$$"\n' >"$scratch/plain.rc"
printf 'trap "" HUP\necho "SHELL_PID=$$"\n' >"$scratch/deaf.rc"
cat >"$scratch/caller" <<'EOF'
pty="$1" dir="$2"
exec 3>&1
for name in plain deaf; do
    python3 "$pty" start "$dir/$name" -- "$BASH" --noprofile --rcfile "$dir/$name.rc" -i
    python3 "$pty" wait-for "$dir/$name" 'SHELL_PID=[0-9]+' 30 >/dev/null || exit 1
done
echo "$$" >"$dir/ready"
exec sleep 30
EOF
"$BASH" "$scratch/caller" "$pty" "$scratch" 2>&1 |
    { cat >"$scratch/log"; : >"$scratch/eof"; } &

if ! shell_e2e_poll 20 test -s "$scratch/ready"; then
    fail "the caller never started its sessions: $(cat "$scratch/log")"
    test_finish
fi
caller_pid="$(cat "$scratch/ready")"
pids="$(session_pids plain deaf | tr '\n' ' ')"
all_gone() {
    local pid
    for pid in $pids; do
        ! kill -0 "$pid" 2>/dev/null || return 1
    done
}
running=0
for pid in $pids; do
    kill -0 "$pid" 2>/dev/null && running=$((running + 1))
done
check "both drivers and both shells run before the kill" 4 "$running"

kill -9 "$caller_pid"
if shell_e2e_poll 5 test -e "$scratch/eof"; then
    pass "the reader of a killed test's output gets EOF"
else
    fail "the reader of a killed test's output is still waiting"
fi
if shell_e2e_poll 5 all_gone; then
    pass "no driver or shell outlives a killed test"
else
    fail "still running after the caller was killed: $(ps -o pid=,command= -p "$(printf '%s' "$pids" | tr ' ' ',')" 2>/dev/null)"
fi

test_finish "a killed test leaves no reader waiting and no pty session behind"
