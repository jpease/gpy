#!/usr/bin/env bash
# tests/bash/hostile_env.test.bash
#
# Hostile-shell-environment harness. Every scenario starts a FRESH interactive
# child bash whose rc file first builds a hostile pre-existing environment
# (traps, PROMPT_COMMAND, ...), then sources gpy.bash the way the installer rc
# block does, then feeds the child a few command lines (each one a prompt
# cycle) and asserts the user's environment survived. New hostile-environment
# issues add a scenario: a `scenario_<name>` function plus one `run_scenario`
# line below.
#
# Children never start a gpy-agent: the supervisor is disabled and the socket
# path points at a file that does not exist. Paths reach the child only as
# environment/argv, never interpolated into code.

# shellcheck disable=SC2016
# Single quotes are load-bearing: the rc preludes are literal child code.

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SANDBOX="$(mktemp -d "${TMPDIR:-/tmp}/gpy-hostile.XXXXXX")"
cleanup() { rm -rf "$SANDBOX"; }
trap cleanup EXIT
# The child's XDG_CONFIG_HOME ($SANDBOX/config) and env flags disable the
# agent and its supervisor.
source "$ROOT/tests/lib/supervisor_off.bash" "$SANDBOX"
mkdir -p "$SANDBOX/run"

# shellcheck source=tests/lib/shell_e2e.sh
. "$ROOT/tests/lib/shell_e2e.sh"

# Every scenario runs once per way gpy.bash notices a command: PS0 on Bash
# 4.4+, and the DEBUG trap of older Bash, which PREEXEC=debug selects on any
# Bash (Linux CI has no Bash older than 4.4).
PREEXEC=""
ps0_path() {
    [[ -z $PREEXEC ]] && ((BASH_VERSINFO[0] > 4 || (BASH_VERSINFO[0] == 4 && BASH_VERSINFO[1] >= 4)))
}

# run_child <prelude> <input> [<trailer>]: sets CHILD_OUT to the child's merged
# output. <prelude> is child rc code run before gpy.bash is sourced; the rc
# then sources gpy.bash from $GPY_TEST_ROOT at top level, like the installer's
# rc block, and runs <trailer>. <input> is piped to the interactive child, one
# prompt cycle per line. <input> must be ASCII: the child runs in the C locale,
# where Bash 3.2's readline takes each byte of any other character as a Meta
# key. Put such text in <prelude>, which is read from a file.
run_child() {
    local rc="$SANDBOX/rc.bash"
    {
        printf '%s\n' "${PREEXEC:+__gpy_test_preexec=$PREEXEC}" "$1"
        printf '%s\n' 'source "$GPY_TEST_ROOT/bash/gpy.bash"' "${3-}"
    } >"$rc"
    CHILD_OUT="$(printf '%s\n' "$2" | env -i \
        PATH=/usr/bin:/bin TERM=dumb HOME="$SANDBOX" \
        XDG_CONFIG_HOME="$SANDBOX/config" XDG_CACHE_HOME="$SANDBOX/cache" \
        XDG_RUNTIME_DIR="$SANDBOX/run" TMPDIR="$SANDBOX" \
        GPY_AGENT_SUPERVISOR_ENABLED=0 \
        GPY_AGENT_SOCKET_PATH="$SANDBOX/missing.sock" \
        GPY_TEST_ROOT="$ROOT" GPY_TEST_BIN="$ROOT/gpy-agent/target/debug" \
        "$BASH" --noprofile --rcfile "$rc" -i 2>&1)"
}

# field <name>: value printed by the child as `name=[value]`.
field() { printf '%s\n' "$CHILD_OUT" | sed -n "s/^$1=\[\(.*\)\]\$/\1/p" | sed -n 1p; }

run_scenario() {
    echo "=== Scenario: $1${PREEXEC:+ (DEBUG-trap path)} ==="
    "scenario_$1"
}

scenario_prior_debug_trap_fires() {
    run_child '
__prior_n=0
__prior_hook() { __prior_n=$((__prior_n + 1)); }
trap "__prior_hook" DEBUG' '__prior_n=0
echo hi
echo "after=[$__prior_n]"
echo "prev=[$__gpy_prev_debug_trap]"
echo "trap=[$(trap -p DEBUG)]"
exit'
    if ps0_path; then
        check "the user's DEBUG trap is the one installed" "trap -- '__prior_hook' DEBUG" "$(field trap)"
    else
        [[ "$(field prev)" == "__prior_hook" ]] ||
            fail "captured DEBUG body is [$(field prev)], want [__prior_hook]"
    fi
    local after
    after="$(field after)"
    if [[ -n "$after" && "$after" -ge 1 ]]; then
        pass "pre-existing DEBUG trap still fires after gpy init"
    else
        fail "pre-existing DEBUG trap did not fire after gpy init (after=[$after])"
        printf '%s\n' "$CHILD_OUT"
    fi
}

scenario_exit_trap_with_quotes() {
    run_child 'trap "echo '"'"'bye bye'"'"'" EXIT' 'echo hi
exit'
    local n
    n="$(printf '%s\n' "$CHILD_OUT" | grep -c '^bye bye$')"
    if [[ "$CHILD_OUT" == *"unexpected EOF"* ]]; then
        fail "EXIT trap with quotes broke at exit:"
        printf '%s\n' "$CHILD_OUT"
    elif [[ "$n" -ne 1 ]]; then
        fail "EXIT trap with quotes ran $n times, want 1"
        printf '%s\n' "$CHILD_OUT"
    else
        pass "EXIT trap containing single quotes chains and runs once"
    fi
}

scenario_resource_keeps_chain() {
    run_child '
trap "__prior_hook() { :; }; echo '"'"'bye'"'"'" EXIT
__prior_hook() { :; }
trap "__prior_hook" DEBUG' 'before_exit=[$__gpy_prev_exit_trap]
echo "before_exit=[$__gpy_prev_exit_trap]"
echo "before_dbg=[$__gpy_prev_debug_trap]"
source "$GPY_TEST_ROOT/bash/gpy.bash"
echo "after_exit=[$__gpy_prev_exit_trap]"
echo "after_dbg=[$__gpy_prev_debug_trap]"
echo "trap=[$(trap -p DEBUG)]"
exit'
    local ok=1
    [[ -n "$(field before_exit)" && "$(field before_exit)" == "$(field after_exit)" ]] || ok=0
    [[ "$(field before_dbg)" == "$(field after_dbg)" ]] || ok=0
    if ps0_path; then
        [[ "$(field trap)" == "trap -- '__prior_hook' DEBUG" ]] || ok=0
    else
        [[ -n "$(field after_dbg)" ]] || ok=0
    fi
    if ((ok)); then
        pass "re-sourcing gpy.bash keeps the captured traps"
    else
        fail "re-source changed the chain"
        printf '%s\n' "$CHILD_OUT"
    fi
}

scenario_never_chains_to_itself() {
    run_child '' 'source "$GPY_TEST_ROOT/bash/gpy.bash"
source "$GPY_TEST_ROOT/bash/gpy.bash"
echo "dbg=[$__gpy_prev_debug_trap]"
echo "exit=[$__gpy_prev_exit_trap]"
exit'
    if [[ "$(field dbg)$(field exit)" == *__gpy_* ]]; then
        fail "gpy chained to itself: dbg=[$(field dbg)] exit=[$(field exit)]"
    else
        pass "gpy never chains to itself"
    fi
}

# nounset_scenario <label> <unset-vars>: shared body for the `set -u` scenarios.
# The real gpy is on PATH, so every prompt runs it (the agent stays off).
nounset_scenario() {
    local label="$1" unsets="$2" repo="$SANDBOX/nu-repo"
    mkdir -p "$repo"
    git -C "$repo" init -q
    run_child "
set -u
__bare_prompt='❯ '
PATH=\$GPY_TEST_BIN:\$PATH
unset GPY_AGENT_SOCKET_PATH $unsets" 'cd "$HOME/nu-repo"
true
false
cd /
cd "$HOME/nu-repo"
echo "bare=[$([[ $PS1 == "$__bare_prompt" ]] && echo 1 || echo 0)]"
exit'
    if [[ "$CHILD_OUT" == *"unbound variable"* ]]; then
        fail "$label: set -u produced unbound-variable errors:"
        printf '%s\n' "$CHILD_OUT" | grep 'unbound variable' | sort | uniq -c
        return
    fi
    if [[ "$(field bare)" == 0 ]]; then
        pass "$label: no unbound-variable errors and gpy drew the prompt"
    else
        fail "$label: the prompt fell back to the bare symbol (bare=[$(field bare)])"
        printf '%s\n' "$CHILD_OUT"
    fi
}

scenario_nounset_no_xdg() {
    nounset_scenario "set -u, no XDG vars" "XDG_RUNTIME_DIR XDG_CACHE_HOME"
}

scenario_nounset_runtime_only() {
    nounset_scenario "set -u, only XDG_RUNTIME_DIR" "XDG_CACHE_HOME"
}

scenario_prompt_command_sees_status() {
    run_child '__pre() { local s=$?; echo "pre=[$s]"; return "$s"; }
PROMPT_COMMAND=__pre' 'PROMPT_COMMAND="${PROMPT_COMMAND}; "'"'"'echo "post=[$?]"'"'"'
false
(exit 42)
exit'
    local got
    got="$(printf '%s,%s' "$(printf '%s\n' "$CHILD_OUT" | sed -n 's/^pre=\[\(.*\)\]$/\1/p' | tail -n 2 | tr '\n' ' ')" \
        "$(printf '%s\n' "$CHILD_OUT" | sed -n 's/^post=\[\(.*\)\]$/\1/p' | tail -n 2 | tr '\n' ' ')")"
    if [[ "$got" == "1 42 ,1 42 " ]]; then
        pass "PROMPT_COMMAND entries before and after gpy see the command's status"
    else
        fail "PROMPT_COMMAND entries saw [$got], want [1 42 ,1 42 ] (pre,post)"
        printf '%s\n' "$CHILD_OUT"
    fi
}

# failglob makes an unmatched glob an error that aborts the EXIT handler; the
# shell exits without a refresh stamp, so gpy's sweep matches nothing.
scenario_failglob_exit_keeps_chain() {
    run_child 'shopt -s failglob
trap "echo chained-bye" EXIT' 'echo hi
exit'
    if [[ "$CHILD_OUT" == *"no match"* ]]; then
        fail "failglob: the EXIT handler hit an unmatched glob:"
        printf '%s\n' "$CHILD_OUT"
    elif [[ "$(printf '%s\n' "$CHILD_OUT" | grep -c '^chained-bye$')" -ne 1 ]]; then
        fail "failglob: the chained EXIT trap did not run exactly once:"
        printf '%s\n' "$CHILD_OUT"
    else
        pass "under failglob the EXIT handler still runs the chained trap"
    fi
}

# A printing `cd` wrapper and a CDPATH must not leak into the root gpy.bash
# resolves for itself (where it finds its completions).
scenario_cd_wrapper_keeps_root() {
    run_child 'cd() { builtin cd "$@" && echo CDNOISE; }
CDPATH=/tmp:/' 'echo "precmd=[$(declare -F __gpy_precmd)]"
echo "comp=[$(complete -p gpy 2>/dev/null)]"
exit'
    if [[ "$(field precmd)" != __gpy_precmd || "$(field comp)" != *_gpy* ]]; then
        fail "a cd wrapper or CDPATH broke the gpy.bash root:"
        printf '%s\n' "$CHILD_OUT"
    else
        pass "a printing cd wrapper and CDPATH leave the gpy.bash root intact"
    fi
}

# Real bash-preexec ignores a shell whose stdout is not a terminal, so this
# stand-in follows its rules: its own lines first and last in PROMPT_COMMAND,
# and a DEBUG trap that reports the first command after the last line unless
# that command is a PROMPT_COMMAND entry.
PREEXEC_STANDIN='__pe_on=""
__pe_debug() {
    [[ -n $__pe_on ]] || return 0
    __pe_on=""
    local IFS=$'"'"'\n;'"'"' entry
    for entry in ${PROMPT_COMMAND[*]-}; do
        [[ "${entry# }" == "$BASH_COMMAND" ]] && return 0
    done
    echo "PRE=[$BASH_COMMAND]"
}
__bp_precmd_invoke_cmd() { return $?; }
__bp_interactive_mode() { __pe_on=1; }
trap __pe_debug DEBUG
PROMPT_COMMAND=$'"'"'__bp_precmd_invoke_cmd\n'"'"'"${PROMPT_COMMAND:+$PROMPT_COMMAND$'"'"'\n'"'"'}__bp_interactive_mode"'

# reported_once <label> <tag>: the child printed `<tag>=[...]` for each typed
# command, once and in order, and for nothing else.
reported_once() {
    local got
    got="$(printf '%s\n' "$CHILD_OUT" | sed -n "s/^$2=\[\(.*\)\]\$/\1/p" | tr '\n' ',')"
    if [[ "$got" == "echo 1,echo 2,echo 3,exit," ]]; then
        pass "$1: every command is reported exactly once"
    else
        fail "$1: reported [$got], want [echo 1,echo 2,echo 3,exit,]"
        printf '%s\n' "$CHILD_OUT"
    fi
}

scenario_preexec_hook_before_gpy() {
    run_child "$PREEXEC_STANDIN" 'echo 1
echo 2
echo 3
exit'
    reported_once "a preexec hook loaded before gpy" PRE
}

scenario_preexec_hook_after_gpy() {
    run_child '' 'echo 1
echo 2
echo 3
exit' "$PREEXEC_STANDIN"
    reported_once "a preexec hook loaded after gpy" PRE
}

# As VS Code's shell integration does: PROMPT_COMMAND is copied once and the
# copy is evaluated inside a function at every prompt.
scenario_prompt_command_wrapper() {
    run_child '' 'echo 1
echo 2
echo 3
exit' '__vs_idle=0
__vs_debug() { [[ $__vs_idle == 1 ]] || return 0; __vs_idle=0; echo "START=[$BASH_COMMAND]"; }
trap __vs_debug DEBUG
__vs_saved=$PROMPT_COMMAND
__vs_wrap() { eval "$__vs_saved"; __vs_idle=1; }
PROMPT_COMMAND=__vs_wrap'
    reported_once "a wrapper that evaluates a copy of PROMPT_COMMAND" START
}

# An exported PROMPT_COMMAND reaches every child bash, gpy's entries included,
# but gpy's functions do not. `nested.rc` is a child that loads gpy itself.
scenario_exported_prompt_command() {
    printf '%s\n' "${PREEXEC:+__gpy_test_preexec=$PREEXEC}" 'source "$GPY_TEST_ROOT/bash/gpy.bash"' \
        >"$SANDBOX/nested.rc"
    run_child 'export PROMPT_COMMAND='"'"'echo "user=[hook]"'"'" 'echo "decl=[$(declare -p PROMPT_COMMAND | sed -n 1p | cut -c 1-10)]"
echo "child=[start]"; "$BASH" --noprofile --norc -i <<<exit; echo "child=[end]"
"$BASH" --noprofile --rcfile "$HOME/nested.rc" -i <<<'"'"'__rest=${PROMPT_COMMAND//__gpy_precmd/}; echo "nested=[$(((${#PROMPT_COMMAND} - ${#__rest}) / 12))]"'"'"'
exit'
    local child
    child="$(printf '%s\n' "$CHILD_OUT" | sed -n '/^child=\[start\]$/,/^child=\[end\]$/p')"
    if [[ "$CHILD_OUT" == *"command not found"* ]]; then
        fail "an exported PROMPT_COMMAND made a child bash run gpy's hooks:"
        printf '%s\n' "$CHILD_OUT"
    elif [[ "$child" != *"user=[hook]"* ]]; then
        fail "a child bash did not run the user's exported PROMPT_COMMAND:"
        printf '%s\n' "$CHILD_OUT"
    else
        pass "a child bash without gpy runs only the user's exported PROMPT_COMMAND"
    fi
    check "PROMPT_COMMAND keeps its export attribute" "declare -x" "$(field decl)"
    check "a nested bash that loads gpy holds one precmd hook" 1 "$(field nested)"
}

# POSIX mode on before gpy.bash loads: `$'\n'` inside "${...}" stays literal
# there, and `trap -p` prints `trap -- - EXIT` for a trap that is not set.
scenario_posix_mode() {
    run_child 'set -o posix' 'true
exit'
    if [[ "$CHILD_OUT" == *"command not found"* ]]; then
        fail "POSIX mode: gpy's hooks or traps ran a command that does not exist:"
        printf '%s\n' "$CHILD_OUT" | grep 'command not found' | sort | uniq -c
    else
        pass "POSIX mode: no command-not-found error at the prompt or at exit"
    fi
    run_child 'set -o posix
trap "echo posix-bye" EXIT' 'true
exit'
    check "POSIX mode: the user's EXIT trap runs once" 1 \
        "$(printf '%s\n' "$CHILD_OUT" | grep -c '^posix-bye$')"
}

# An IFS holding characters of the hooks' function names must not split them.
scenario_ifs_splits_no_hook() {
    run_child '' 'PROMPT_COMMAND="$PROMPT_COMMAND; "'"'"'echo "post=[$?]"'"'"'
IFS=_
(exit 42)
PS1=stale
echo "ps1=[$([[ $PS1 == stale ]] && echo stale || echo drawn)]"
IFS=0123456789
(exit 42)
exit'
    if [[ "$CHILD_OUT" == *"command not found"* || "$CHILD_OUT" == *"numeric argument"* ]]; then
        fail "IFS split one of gpy's hooks or its status:"
        printf '%s\n' "$CHILD_OUT"
    else
        pass "IFS=_ splits no gpy hook"
    fi
    check "the prompt is still drawn under IFS=_" drawn "$(field ps1)"
    check "a PROMPT_COMMAND entry after gpy sees the status under IFS=_" "0 0 42 0 0 0 42 " \
        "$(printf '%s\n' "$CHILD_OUT" | sed -n 's/^post=\[\(.*\)\]$/\1/p' | tr '\n' ' ')"
}

# gpy.bash sourced over the hooks an earlier version left: the unquoted
# expansion, and the bare name of 0.16. Each is respelled in place, so none is
# doubled or split, and the precmd hook still moves back to the front.
scenario_resource_respells_hooks() {
    # One line: a prompt between the two would run the new functions on the
    # old spelling, which no real shell does.
    local form
    for form in 'PROMPT_COMMAND=${PROMPT_COMMAND//\"/}' \
        'PROMPT_COMMAND=${PROMPT_COMMAND//[\"$\{\}]/}; PROMPT_COMMAND=${PROMPT_COMMAND//__gpy_instance:+/}; PROMPT_COMMAND=${PROMPT_COMMAND// && :/}'; do
        run_child '' "fresh=\$PROMPT_COMMAND
$form; [[ \$PROMPT_COMMAND != \"\$fresh\" ]] && echo 'old=[yes]'; source \"\$GPY_TEST_ROOT/bash/gpy.bash\"
[[ \$PROMPT_COMMAND == \"\$fresh\" ]] && echo 'same=[yes]'
PROMPT_COMMAND=\"true; \$PROMPT_COMMAND\"
[[ \$PROMPT_COMMAND == \"\$__gpy_hook; true\"* ]] && echo 'front=[yes]'
IFS=_
exit"
        check "the hooks were in an earlier spelling" yes "$(field old)"
        check "re-sourcing restores the current hooks" yes "$(field same)"
        check "the respelled hook moves back to the front" yes "$(field front)"
        [[ "$CHILD_OUT" != *"command not found"* ]] || {
            fail "a respelled hook was split:"
            printf '%s\n' "$CHILD_OUT"
        }
    done
}

modes=("")
ps0_path && modes+=(debug)
for PREEXEC in "${modes[@]}"; do
    run_scenario prior_debug_trap_fires
    run_scenario exit_trap_with_quotes
    run_scenario resource_keeps_chain
    run_scenario never_chains_to_itself
    run_scenario nounset_no_xdg
    run_scenario nounset_runtime_only
    run_scenario prompt_command_sees_status
    run_scenario failglob_exit_keeps_chain
    run_scenario cd_wrapper_keeps_root
    run_scenario preexec_hook_before_gpy
    run_scenario preexec_hook_after_gpy
    run_scenario prompt_command_wrapper
    run_scenario exported_prompt_command
    run_scenario posix_mode
    run_scenario ifs_splits_no_hook
    run_scenario resource_respells_hooks
done

test_finish
