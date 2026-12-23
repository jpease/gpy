#!/usr/bin/env bash
# tests/bash/prompt_command_preserves_status.test.bash
# __gpy_precmd must hand gpy the command's `$?` and preserve it for later
# PROMPT_COMMAND hooks, without that status counting as a failure of its own:
# the user's ERR trap runs once per failed command and `set -e` keeps the
# shell. Each case runs a fresh interactive child bash (3.2, current, and
# current on the DEBUG-trap path of Bash older than 4.4) that never starts an
# agent.

# shellcheck disable=SC2016
# Single quotes are load-bearing: rc preludes and hooks are literal child code.

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SANDBOX="$(mktemp -d "${TMPDIR:-/tmp}/gpy-pcstatus.XXXXXX")"
cleanup() { rm -rf "$SANDBOX"; }
trap cleanup EXIT
# The child's config dir and env flags disable the agent and its supervisor.
source "$ROOT/tests/lib/supervisor_off.bash" "$SANDBOX"
mkdir -p "$SANDBOX/run" "$SANDBOX/bin"
# A stub gpy records the --status each prompt hands it in $GPY_STATUS_LOG.
cat >"$SANDBOX/bin/gpy" <<'STUB'
#!/bin/sh
[ "$3" = --exit ] && exit 0
[ "$3" = --status ] && echo "$4" >>"$GPY_STATUS_LOG"
printf '> '
STUB
chmod +x "$SANDBOX/bin/gpy"

# shellcheck source=tests/lib/shell_e2e.sh
. "$ROOT/tests/lib/shell_e2e.sh"

# run_child <bash> <prelude> <trailer> <input>: sets CHILD_OUT; one prompt cycle
# per input line; `env -i` scrubs GPY_*. PREEXEC=debug selects the DEBUG-trap
# path.
PREEXEC=""
run_child() {
    local bin="$1" rc="$SANDBOX/rc.bash"
    {
        printf '%s\n' "${PREEXEC:+__gpy_test_preexec=$PREEXEC}" "$2"
        printf '%s\n' 'source "$GPY_TEST_ROOT/bash/gpy.bash"'
        printf '%s\n' "$3"
    } >"$rc"
    CHILD_OUT="$(printf '%s\n' "$4" | env -i \
        PATH="$SANDBOX/bin:/usr/bin:/bin" TERM=dumb GPY_STATUS_LOG="$SANDBOX/status.log" HOME="$SANDBOX" \
        XDG_CONFIG_HOME="$SANDBOX/config" XDG_CACHE_HOME="$SANDBOX/cache" \
        XDG_RUNTIME_DIR="$SANDBOX/run" TMPDIR="$SANDBOX" \
        GPY_AGENT_SUPERVISOR_ENABLED=0 \
        GPY_AGENT_SOCKET_PATH="$SANDBOX/missing.sock" \
        GPY_TEST_ROOT="$ROOT" \
        "$bin" --noprofile --rcfile "$rc" -i 2>&1)"
}

# seen <label> [n]: last n (default 2) values; the startup prompt cycle precedes any command.
seen() {
    printf '%s\n' "$CHILD_OUT" | sed -n "s/^$1=//p" | tail -n "${2:-2}" | tr '\n' ' ' | sed 's/ $//'
}

expect() {
    local what="$1" label="$2" want="$3" got
    got="$(seen "$label" "${4:-2}")"
    if [[ "$got" == "$want" ]]; then
        pass "$what: $label saw [$got]"
    else
        fail "$what: $label saw [$got], want [$want]"
        printf '%s\n' "$CHILD_OUT"
    fi
}

array_supported() {
    "$1" -c '(( BASH_VERSINFO[0] > 5 || (BASH_VERSINFO[0] == 5 && BASH_VERSINFO[1] >= 1) ))'
}

version_of() { "$1" -c 'printf "%s" "$BASH_VERSION"'; }

bins=(/bin/bash "$BASH")
modes=("" "")
if ((BASH_VERSINFO[0] > 4 || (BASH_VERSINFO[0] == 4 && BASH_VERSINFO[1] >= 4))); then
    bins+=("$BASH")
    modes+=(debug)
fi
for i in "${!bins[@]}"; do
    bin="${bins[i]}"
    PREEXEC="${modes[i]}"
    [[ -x "$bin" ]] || continue
    label="$bin ($(version_of "$bin")${PREEXEC:+, DEBUG-trap path})"
    echo "=== $label ==="

    # (`false`, not a failing subshell: bash 3.2 runs no ERR trap for one.)
    run_child "$bin" 'trap '"'"'echo "ERR=$?"'"'"' ERR' '' 'false

exit'
    check "$label, ERR trap runs once for a failed command and never for an empty Enter" \
        "ERR=1" "$(printf '%s\n' "$CHILD_OUT" | grep '^ERR=' | tr '\n' ' ' | sed 's/ $//')"

    run_child "$bin" '' '' 'set -e
! true
echo "alive=$((1 + 1))"
exit'
    if [[ "$CHILD_OUT" == *alive=2* ]]; then
        pass "$label, set -e: a harmless nonzero status keeps the shell"
    else
        fail "$label, set -e: a harmless nonzero status closed the shell"
        printf '%s\n' "$CHILD_OUT"
    fi

    run_child "$bin" 'PROMPT_COMMAND='"'"'echo "DS=$?"'"'" '' 'false
(exit 42)
exit'
    expect "$label, entry before gpy" DS "1 42"

    run_child "$bin" '' 'PROMPT_COMMAND="${PROMPT_COMMAND:+$PROMPT_COMMAND; }"'"'"'echo "AFT=$?"'"'" 'false
(exit 42)
exit'
    expect "$label, entry after gpy" AFT "1 42"

    # (BEF preserves `$?` itself: a bare `echo` would reset it for AFT.)
    run_child "$bin" '__bef() { local s=$?; echo "BEF=$s"; return "$s"; }
PROMPT_COMMAND=__bef' \
        'PROMPT_COMMAND="${PROMPT_COMMAND:+$PROMPT_COMMAND; }"'"'"'echo "AFT=$?"'"'" 'false
(exit 42)
exit'
    expect "$label, both sides" BEF "1 42"
    expect "$label, both sides" AFT "1 42"

    # An entry ending in `&` must not turn the joined PROMPT_COMMAND into `&;`.
    run_child "$bin" 'PROMPT_COMMAND='"'"'echo "AMP=$?"; : &'"'" '' 'false
(exit 42)
exit'
    expect "$label, entry ending in &" AMP "1 42"
    if [[ "$CHILD_OUT" == *"syntax error"* ]]; then
        fail "$label, entry ending in &: syntax error"
        printf '%s\n' "$CHILD_OUT"
    fi

    # An rc line after gpy that prepends a status-clobbering command (the
    # `history -a; $PROMPT_COMMAND` idiom): gpy moves its hook back to the
    # front after the first prompt, so gpy is handed each command's status.
    run_child "$bin" '' 'PROMPT_COMMAND="true; $PROMPT_COMMAND"' 'false
echo "LS=$(tail -n 1 "$GPY_STATUS_LOG")"
(exit 42)
echo "LS=$(tail -n 1 "$GPY_STATUS_LOG")"
exit'
    expect "$label, command prepended after gpy" LS "1 42"

    # An rc file that prepends its own hook to an array, sourced again: bash
    # older than 5.1 runs only element 0, so gpy must be there again.
    if [[ -z $PREEXEC ]]; then
        run_child "$bin" 'first() { :; }
PROMPT_COMMAND=(first "${PROMPT_COMMAND[@]}")' '' 'source "$HOME/rc.bash"
false
echo "LS=$(tail -n 1 "$GPY_STATUS_LOG")"
exit'
        expect "$label, rc with an array PROMPT_COMMAND sourced again" LS "1" 1
    fi

    # The first prompt cycle also carries the status of the last rc command.
    run_child "$bin" 'PROMPT_COMMAND='"'"'echo "DS=$?"'"'" '(exit 7)' 'exit'
    expect "$label, first prompt" DS "7" 1

    # __gpy_arm runs last in PROMPT_COMMAND and must pass `$?` through.
    run_child "$bin" '' '' '(exit 5); __gpy_arm; echo "AP=$?"
exit'
    expect "$label, __gpy_arm" AP "5" 1

    if array_supported "$bin"; then
        run_child "$bin" 'PROMPT_COMMAND=('"'"'echo "A1=$?"'"'"' '"'"'echo "A2=$?"'"'"')' '' 'false
(exit 42)
exit'
        # bash restores `$?` between array elements; A1 carries gpy's precmd.
        expect "$label, array element 0" A1 "1 42"
        expect "$label, array element 1" A2 "1 42"
    else
        echo "N/A: array PROMPT_COMMAND needs bash >= 5.1 ($label)"
    fi
done

test_finish
