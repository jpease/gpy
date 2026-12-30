#!/usr/bin/env bash
# tests/bash/old_bash.test.bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# A Bash older than 4.4 that sources gpy.bash is told so and keeps its own
# prompt, traps and options, even under `set -eu`.
#
# Needs such a Bash: GPY_TEST_OLD_BASH, else macOS's /bin/bash (3.2).

# shellcheck disable=SC2016
# Single quotes are load-bearing: the child shell expands them.

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
# shellcheck source=tests/lib/shell_e2e.sh
. "$ROOT/tests/lib/shell_e2e.sh"

old="${GPY_TEST_OLD_BASH:-/bin/bash}"
if "$old" -c '((BASH_VERSINFO[0] > 4 || (BASH_VERSINFO[0] == 4 && BASH_VERSINFO[1] >= 4)))' 2>/dev/null; then
    # Not a skip: Linux has no such Bash, and the macOS legs run the checks.
    echo "NOTE: no Bash older than 4.4 ($old is newer): the version guard is not exercised"
    test_finish "old Bash guard"
    exit 0
fi

version="$("$old" -c 'printf "%s" "$BASH_VERSION"')"
errfile="$(mktemp "${TMPDIR:-/tmp}/gpy-old-bash.XXXXXX")"
trap 'rm -f "$errfile"' EXIT
out="$("$old" --noprofile --norc -c '
    set -eu
    PS1=mine
    source "$1/bash/gpy.bash"
    echo "status=$?"
    echo "ps1=$PS1"
    echo "pc=${PROMPT_COMMAND-unset}"
    echo "exit=[$(trap -p EXIT)]"
    echo "funcs=[$(declare -F | grep -c __gpy_ || :)]"
' _ "$ROOT" 2>"$errfile")"
err="$(<"$errfile")"

check "$old ($version): the notice names the version needed and the one running" \
    "gpy: the Bash prompt needs Bash 4.4 or later; this is $version" "$err"
check "$old ($version): the shell keeps its prompt, hooks and traps" \
    $'status=0\nps1=mine\npc=unset\nexit=[]\nfuncs=[0]' "$out"

test_finish "old Bash guard"
