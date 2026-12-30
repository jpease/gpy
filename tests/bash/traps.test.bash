#!/usr/bin/env bash
# tests/bash/traps.test.bash
#
# Loading gpy.bash keeps the user's traps: an EXIT trap already installed still
# runs, with the shell's real exit status, and the DEBUG trap (bash-preexec, a
# user framework) stays exactly as it was.

# shellcheck disable=SC2016
# Single quotes are load-bearing: the child shells expand them.

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT" || exit 1

# shellcheck source=tests/lib/shell_e2e.sh
. "$ROOT/tests/lib/shell_e2e.sh"

# Hermetic XDG config disables the agent and its supervisor.
T=$(mktemp -d "${TMPDIR:-/tmp}/gpy-traps.XXXXXX")
trap 'rm -rf "$T"' EXIT
# shellcheck source=tests/lib/supervisor_off.bash
source tests/lib/supervisor_off.bash "$T"
export GPY_AGENT_SOCKET_PATH="$T/missing.sock"

out="$("$BASH" --noprofile --norc -c 'trap "echo '"'"'bye'"'"'" EXIT; source "$1/bash/gpy.bash"; exit' _ "$ROOT" 2>&1)"
check "an EXIT trap containing quotes runs at exit" bye "$out"

out="$("$BASH" --noprofile --norc -c 'trap '"'"'printf "status=%s" "$?"'"'"' EXIT; source "$1/bash/gpy.bash"; exit 7' _ "$ROOT" 2>/dev/null)"
code=$?
check "a chained EXIT trap sees the real exit status" "status=7, exit 7" "$out, exit $code"

printf '%s\n' 'prior_trap() { :; }' "trap 'prior_trap' DEBUG" "source '$ROOT/bash/gpy.bash'" >"$T/rc.bash"
out=$(printf '%s\n' 'true' 'echo "trap=[$(trap -p DEBUG)]"' 'exit' |
    HOME="$T" "$BASH" --noprofile --rcfile "$T/rc.bash" -i 2>&1)
if [[ "$out" == *"trap=[trap -- 'prior_trap' DEBUG]"* ]]; then
    pass "the user's DEBUG trap is still the one installed"
else
    fail "the user's DEBUG trap changed after gpy init and a command: $out"
fi

test_finish "gpy.bash keeps the user's traps"
