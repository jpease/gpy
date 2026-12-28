# shellcheck shell=bash
# SPDX-License-Identifier: GPL-3.0-or-later
# gpy.bash - GPY for Bash 3.2+.
#
# `gpy prompt bash` draws PS1, runs the script segments and keeps this
# shell's lifecycle (agent start, registration, supervisor). This file only
# times commands, counts them and hands the binary what it cannot see: the
# exit status, the duration, the command count and the PID.

# Sourcing it again (after an upgrade) redefines the functions and leaves
# the hooks in place.

__gpy_bash_root="${BASH_SOURCE[0]}"
if [[ $__gpy_bash_root == */* ]]; then
    __gpy_bash_root="${__gpy_bash_root%/*}"
else
    __gpy_bash_root=.
fi

# For "${...}" in double quotes: Bash 5 in POSIX mode keeps `$'\n'` literal
# there. In a `for` list an unquoted `$__gpy_nl` would vanish, so those lists
# and the other unquoted places keep `$'\n'`.
__gpy_nl=$'\n'

# Duration clock: EPOCHREALTIME on Bash 5+; on 4, `date +%s%N` only when
# date is GNU (BSD date prints a literal `N`), else whole seconds; 3: none.
if ((BASH_VERSINFO[0] >= 5)); then
    __gpy_clock="epochrealtime"
elif ((BASH_VERSINFO[0] == 4)); then
    if [[ "$(date +%s%N 2>/dev/null)" =~ ^[0-9]{12,}$ ]]; then
        __gpy_clock="date"
    else
        __gpy_clock="seconds"
    fi
else
    __gpy_clock="none"
fi

# How a command line is noticed. Bash 4.4+ expands PS0 in this shell once per
# line it is about to run, so nothing else is needed there: `__gpy_ps0`
# expands to nothing, counts the line and takes the start time, without a fork
# except where the clock is `date`. Older Bash has only the DEBUG trap.
# `__gpy_test_preexec=debug` (tests) selects the trap on any Bash.
__gpy_ps0=""
if [[ ${__gpy_test_preexec-} != debug ]] &&
    ((BASH_VERSINFO[0] > 4 || (BASH_VERSINFO[0] == 4 && BASH_VERSINFO[1] >= 4))); then
    # shellcheck disable=SC2016
    case $__gpy_clock in
        epochrealtime) __gpy_ps0='${EPOCHREALTIME/[.,]/}' ;;
        date) __gpy_ps0='$(date +%s%N)' ;;
        *) __gpy_ps0='$SECONDS' ;;
    esac
    # A zero-length substring: only the arithmetic's assignments matter.
    # shellcheck disable=SC2016
    __gpy_ps0='${__gpy_instance:$((__gpy_cmd_count+=1,__gpy_ps0_start='"$__gpy_ps0"',0)):0}'
fi

# GPY's PROMPT_COMMAND entries. Each passes `$?` on to the next entry, and a
# bare command with a nonzero status would run the user's ERR trap and end a
# `set -e` shell: before `&&` it does neither, and `:` is skipped then, so
# `$?` still gets through. A PROMPT_COMMAND the user exported carries them
# into every child bash, where these functions do not exist: there the
# never-exported `__gpy_instance` is unset and the name expands to nothing.
# The name is quoted, or an IFS holding one of its characters would split it.
# shellcheck disable=SC2016
__gpy_hook='${__gpy_instance:+"__gpy_precmd"} && :'
# shellcheck disable=SC2016
__gpy_arm_hook='${__gpy_instance:+"__gpy_arm"} && :'

__gpy_cmd_start=""
__gpy_ps0_start=""
__gpy_cmd_count=0
__gpy_armed=""
# This shell, as `gpy prompt` tells it from an earlier one at the same PID
# (`exec bash`, a recycled PID): drawn once per load, never inherited.
__gpy_instance="$RANDOM$RANDOM${EPOCHREALTIME-}"

# The `gpy` command into variable $1: PATH first, then ~/.local/bin. Bash 4+
# reads it from the command hash table, which `hash gpy` fills from a new
# PATH search without a fork; `$(type -P gpy)` forks, on every prompt. That
# is left for Bash 3.2 (no BASH_CMDS), `set +h` (no table) and a BASH_CMDS
# the user unset.
__gpy_bin_into() {
    local __gpy_b=""
    if ((BASH_VERSINFO[0] < 4)) || [[ $- != *h* ]]; then
        __gpy_b="$(type -P gpy 2>/dev/null)"
    elif hash gpy 2>/dev/null; then
        __gpy_b=${BASH_CMDS[gpy]-}
        [[ -n $__gpy_b ]] || __gpy_b="$(type -P gpy 2>/dev/null)"
    fi
    [[ -n $__gpy_b ]] ||
        { [[ -n ${HOME-} && -x $HOME/.local/bin/gpy ]] && __gpy_b="$HOME/.local/bin/gpy"; }
    [[ -n $__gpy_b ]] || return 1
    printf -v "$1" '%s' "$__gpy_b"
}

__gpy_now_into() {
    case $__gpy_clock in
        epochrealtime) printf -v "$1" '%s' "$EPOCHREALTIME" ;;
        date) printf -v "$1" '%s' "$(date +%s%N)" ;;
        seconds) printf -v "$1" '%s' "$SECONDS" ;;
    esac
}

# Milliseconds from $1 to $2 (as __gpy_now_into wrote them) into variable $3.
# EPOCHREALTIME's separator is locale-dependent and a leading-zero fraction
# would parse as octal, so every operand is forced with `10#`. Status 1, and
# no duration, when the clock stepped back: `--duration-ms` is a u64.
__gpy_elapsed_into() {
    local __gpy_e
    case $__gpy_clock in
        epochrealtime)
            local s_frac="${1##*[.,]}" e_frac="${2##*[.,]}"
            [[ ${#s_frac} -eq 6 && ${#e_frac} -eq 6 ]] || return 1
            __gpy_e=$(((10#${2%%[.,]*} * 1000000 + 10#$e_frac - 10#${1%%[.,]*} * 1000000 - 10#$s_frac) / 1000))
            ;;
        date) __gpy_e=$((($2 - $1) / 1000000)) ;;
        seconds) __gpy_e=$((($2 - $1) * 1000)) ;;
        *) return 1 ;;
    esac
    ((__gpy_e >= 0)) || return 1
    printf -v "$3" '%s' "$__gpy_e"
}

# Locals are __gpy_pc_*: a script segment's declared env names are read by
# the binary from the environment, never from here.
__gpy_precmd() {
    local __gpy_pc_status=$? __gpy_pc_bin __gpy_pc_end __gpy_pc_ms=""
    # Drop the dynamic-completion caches (completions/gpy-dynamic.bash).
    unset __gpy_complete_cache_theme __gpy_complete_cache_palette __gpy_complete_cache_segment
    if [[ -n $__gpy_ps0 ]]; then
        if [[ -n $__gpy_ps0_start ]]; then
            __gpy_cmd_start=$__gpy_ps0_start
            # Microseconds back to EPOCHREALTIME's form, for __gpy_elapsed_into.
            [[ $__gpy_clock != epochrealtime ]] ||
                __gpy_cmd_start="${__gpy_cmd_start:0:${#__gpy_cmd_start}-6}.${__gpy_cmd_start:${#__gpy_cmd_start}-6}"
            __gpy_ps0_start=""
        fi
        # The user's own PS0 is kept, and one assigned later gets ours back.
        [[ ${PS0-} == *"$__gpy_ps0"* ]] || PS0="$__gpy_ps0${PS0-}"
    elif [[ -n $__gpy_armed ]]; then
        # The DEBUG trap saw nothing since the last prompt (another tool owns
        # the trap): count the prompt, so script segments never go stale.
        __gpy_armed=""
        ((__gpy_cmd_count += 1))
    fi
    # PS0 and the PS1 the binary escapes both need promptvars; re-assert it
    # every prompt.
    shopt -s promptvars
    if [[ -n $__gpy_cmd_start ]]; then
        __gpy_now_into __gpy_pc_end
        __gpy_elapsed_into "$__gpy_cmd_start" "$__gpy_pc_end" __gpy_pc_ms || __gpy_pc_ms=""
        __gpy_cmd_start=""
    fi
    if __gpy_bin_into __gpy_pc_bin; then
        local -a __gpy_pc_args=(prompt bash --status "$__gpy_pc_status" --pid "$$"
            --cmd "$__gpy_cmd_count" --instance "$__gpy_instance" --shell-version "$BASH_VERSION")
        [[ -n $__gpy_pc_ms ]] && __gpy_pc_args+=(--duration-ms "$__gpy_pc_ms")
        # Under GPY_PROFILE, the clock at the moment `gpy` is launched (epoch
        # microseconds), so it can time its own startup.
        case ${GPY_PROFILE-} in
            1 | [Tt][Rr][Uu][Ee] | [Yy][Ee][Ss] | [Oo][Nn])
                [[ $__gpy_clock == epochrealtime ]] &&
                    __gpy_pc_args+=(--hook-start-us "${EPOCHREALTIME%%[.,]*}${EPOCHREALTIME##*[.,]}")
                ;;
        esac
        # stderr stays the terminal: a tripped script segment says so there.
        local __gpy_pc_out
        if __gpy_pc_out="$("$__gpy_pc_bin" "${__gpy_pc_args[@]}")" && [[ -n $__gpy_pc_out ]]; then
            # POSIX mode, which the user can switch at any prompt, expands
            # `!` in PS1 to the history number and `!!` to `!`. Unquoted
            # replacement: bash 3.2 keeps the quotes of a quoted one.
            [[ ! -o posix ]] || __gpy_pc_out=${__gpy_pc_out//\!/!!}
            PS1="$__gpy_pc_out"
        else
            PS1='❯ '
        fi
    else
        PS1='❯ '
    fi
    __gpy_keep_precmd_first
    # Not when a wrapper runs a copy of PROMPT_COMMAND (VS Code): the live
    # variable is the wrapper's.
    [[ -n $__gpy_ps0 || ${PROMPT_COMMAND-} != *__gpy_precmd* ]] || __gpy_keep_arm_last
    return "$__gpy_pc_status"
}

# DEBUG-trap path only. Armed last in PROMPT_COMMAND (the bash-preexec
# technique), so the first DEBUG firing after it is the user's command.
# Preserves `$?`. After a zero status the `:` of its PROMPT_COMMAND entry
# still runs and fires the trap: 2 tells the trap to let that one pass.
__gpy_arm() {
    local s=$?
    if ((s == 0)); then
        __gpy_armed=2
    else
        __gpy_armed=1
    fi
    return "$s"
}

# Installed as `__gpy_debug_trap "$_"`: the trap's own command resets `$_`,
# so it must end on the user's `$_` (passed as $1) to leave it unchanged.
__gpy_debug_trap() {
    [[ -n ${COMP_LINE-} ]] && return
    # A `bind -x` key binding (READLINE_POINT is set only while one runs) is
    # not the user's command.
    [[ -n ${READLINE_POINT+x} ]] && return
    # Under functrace the trap also fires inside our own functions.
    [[ ${FUNCNAME[1]-} == __gpy_* ]] && return
    # Never on the PS0 path, where a shell that loaded an older gpy.bash still
    # runs this trap. bash-preexec's closing PROMPT_COMMAND lines run after
    # the arm and are not the user's command either.
    if [[ -z $__gpy_ps0 && -n $__gpy_armed && $BASH_COMMAND != __bp_* &&
        ! ($BASH_COMMAND == 'trap - DEBUG' && ${PROMPT_COMMAND-} == *__bp_trap_string=*) ]]; then
        if [[ $__gpy_armed == 2 && $BASH_COMMAND == : ]]; then
            __gpy_armed=1
        else
            __gpy_armed=""
            # The first DEBUG after arming is the user's command or, on an
            # empty Enter or Ctrl-C, the first PROMPT_COMMAND command (up to
            # `;`, the newline the arm hook joins with, or the ` && :` of
            # our own entry).
            local pc="${PROMPT_COMMAND-}"
            pc="${pc%%;*}"
            pc="${pc%%"$__gpy_nl"*}"
            if [[ $BASH_COMMAND != "${pc% && :}" ]]; then
                ((__gpy_cmd_count += 1))
                __gpy_now_into __gpy_cmd_start
            fi
        fi
    fi
    # `if`, not `&&`, so a missing prior trap does not leak status 1.
    if [[ -n $__gpy_prev_debug_trap ]]; then
        : "${1-}"
        eval "$__gpy_prev_debug_trap"
    fi
}

# Prints the body of `trap -p` output; eval undoes its quoting. Bash 5 in
# POSIX mode prints `trap -- - SIG` for a trap that is not set.
__gpy_trap_body() {
    [[ -n $1 ]] || return 0
    eval "set -- $1"
    [[ ${3-} != - ]] || return 0
    printf '%s' "${3-}"
}

# bash hides the DEBUG trap from functions and sourced files (no functrace),
# so a prior DEBUG trap is captured from a PROMPT_COMMAND string, at top
# level, on the first prompt. Passes `$?` through.
: "${__gpy_prev_debug_trap=}"
# shellcheck disable=SC2016
__gpy_debug_oneshot='__gpy_dbg_s=$?; __gpy_dbg_seen="$(trap -p DEBUG)"; __gpy_install_debug_trap "$__gpy_dbg_s" && :'
__gpy_install_debug_trap() {
    # Run by another tool's wrapper around PROMPT_COMMAND (VS Code): a DEBUG
    # trap that tool owns is invisible from inside a function, so installing
    # ours would replace it.
    [[ ${FUNCNAME[1]-main} == main ]] || return "${1:-0}"
    if [[ -n $__gpy_dbg_seen && $__gpy_dbg_seen != *__gpy_debug_trap* ]]; then
        __gpy_prev_debug_trap="$(__gpy_trap_body "$__gpy_dbg_seen")"
    fi
    trap '__gpy_debug_trap "$_"' DEBUG
    __gpy_pc_remove "$__gpy_debug_oneshot; "
    __gpy_pc_remove "$__gpy_debug_oneshot"
    __gpy_keep_arm_last
    return "${1:-0}"
}

# PROMPT_COMMAND is an array of commands on Bash >= 5.1 when the user made it
# one.
__gpy_pc_is_array() {
    ((BASH_VERSINFO[0] > 5 || (BASH_VERSINFO[0] == 5 && BASH_VERSINFO[1] >= 1))) &&
        [[ ${PROMPT_COMMAND@a} == *a* ]]
}

# Whether a PROMPT_COMMAND entry that bash runs contains $1: every element on
# Bash >= 5.1, only the first one before. Not `${PROMPT_COMMAND@a}`: under
# `set -u` that is an error while the variable is unset.
__gpy_pc_has() {
    if ((BASH_VERSINFO[0] > 5 || (BASH_VERSINFO[0] == 5 && BASH_VERSINFO[1] >= 1))); then
        [[ ${PROMPT_COMMAND[*]-} == *"$1"* ]]
    else
        [[ ${PROMPT_COMMAND-} == *"$1"* ]]
    fi
}

# Command string $1 with the hooks as an earlier gpy.bash, sourced in this
# shell before, spelled them (the unquoted expansion, or the bare name)
# respelled as $__gpy_hook and $__gpy_arm_hook, into variable $2.
__gpy_respelled_into() {
    local __gpy_rs_s="$1" __gpy_rs_n __gpy_rs_h __gpy_rs_o
    for __gpy_rs_n in __gpy_precmd __gpy_arm; do
        __gpy_rs_h="\${__gpy_instance:+\"$__gpy_rs_n\"} && :"
        [[ $__gpy_rs_s != *"$__gpy_rs_h"* ]] || continue
        for __gpy_rs_o in "\${__gpy_instance:+$__gpy_rs_n} && :" "$__gpy_rs_n"; do
            [[ $__gpy_rs_s == *"$__gpy_rs_o"* ]] || continue
            __gpy_rs_s="${__gpy_rs_s%%"$__gpy_rs_o"*}$__gpy_rs_h${__gpy_rs_s#*"$__gpy_rs_o"}"
            break
        done
    done
    printf -v "$2" '%s' "$__gpy_rs_s"
}

# Respell the hooks in a PROMPT_COMMAND that holds them: the functions below
# find them by their current text.
__gpy_pc_respell() {
    local fixed i
    if __gpy_pc_is_array; then
        for i in "${!PROMPT_COMMAND[@]}"; do
            __gpy_respelled_into "${PROMPT_COMMAND[i]}" fixed
            [[ $fixed == "${PROMPT_COMMAND[i]}" ]] || PROMPT_COMMAND[i]="$fixed"
        done
        return 0
    fi
    # shellcheck disable=SC2128
    __gpy_respelled_into "$PROMPT_COMMAND" fixed
    # shellcheck disable=SC2128,SC2178
    [[ $fixed == "$PROMPT_COMMAND" ]] || PROMPT_COMMAND="$fixed"
}

# The DEBUG-trap path treats PROMPT_COMMAND as a string: the Bash it serves
# (older than 5.1) runs only element 0 of an array.

# Remove every occurrence of $1 from PROMPT_COMMAND.
__gpy_pc_remove() {
    # shellcheck disable=SC2178
    PROMPT_COMMAND="${PROMPT_COMMAND//"$1"/}"
}

# Keep __gpy_arm the last PROMPT_COMMAND entry, else idle time before the
# prompt is timed. Only bash-preexec's closing lines stay behind it: a command
# after them would be taken for the user's, whose own command would then get
# no preexec. Idempotent and fork-free.
__gpy_keep_arm_last() {
    local hook=$__gpy_arm_hook pc="${PROMPT_COMMAND:-}" tail="" mark
    while [[ $pc == *[\;[:space:]] ]]; do pc="${pc%?}"; done
    [[ $pc != "$hook" ]] || pc=""
    pc="${pc//"; $hook"/}"
    pc="${pc//$__gpy_nl"$hook"/}"
    while [[ $pc == *[\;[:space:]] ]]; do pc="${pc%?}"; done
    # __bp_trap_string= and __bp_install close the string until bash-preexec
    # has installed itself, __bp_interactive_mode from then on.
    for mark in __bp_trap_string= __bp_install __bp_interactive_mode; do
        if [[ $pc == *$'\n'"$mark"* ]]; then
            tail="$mark${pc##*"$__gpy_nl$mark"}"
            pc="${pc%"$__gpy_nl$tail"}"
            break
        elif [[ $pc == *"; $mark"* ]]; then
            tail="$mark${pc##*"; $mark"}"
            pc="${pc%"; $tail"}"
            break
        fi
    done
    # Newline, not ';': the user's string may end in '&'.
    pc="${pc:+$pc$__gpy_nl}$hook${tail:+$__gpy_nl$tail}"
    # shellcheck disable=SC2128,SC2178
    [[ $pc == "${PROMPT_COMMAND:-}" ]] || PROMPT_COMMAND="$pc"
}

# Command string $1 with GPY's precmd entry moved to its front, into variable
# $2. Two leads may stay ahead of it, as both pass `$?` through:
# bash-preexec's first line, which that tool puts back at every prompt, and
# the DEBUG-trap oneshot. The rest keeps its order and separators. Status 1
# when $1 does not hold the entry.
__gpy_precmd_first_into() {
    local __gpy_pf_s="$1" __gpy_pf_h=$__gpy_hook __gpy_pf_lead="" __gpy_pf_t __gpy_pf_l __gpy_pf_r
    if [[ $__gpy_pf_s == __bp_precmd_invoke_cmd*$'\n'* ]]; then
        __gpy_pf_lead="${__gpy_pf_s%%"$__gpy_nl"*}$__gpy_nl"
        __gpy_pf_s="${__gpy_pf_s#*"$__gpy_nl"}"
    fi
    if [[ $__gpy_pf_s == "$__gpy_debug_oneshot; "* ]]; then
        __gpy_pf_lead="$__gpy_pf_lead$__gpy_debug_oneshot; "
        __gpy_pf_s="${__gpy_pf_s#"$__gpy_debug_oneshot; "}"
    fi
    case "$__gpy_pf_s" in
        "$__gpy_pf_h" | "$__gpy_pf_h;"* | "$__gpy_pf_h"$'\n'*)
            printf -v "$2" '%s' "$1"
            return 0
            ;;
    esac
    # Padded with `;` so the hook always has a separator on both sides; the
    # left one stays, so `cmd &` before it never becomes `cmd &;`.
    __gpy_pf_t=";$__gpy_pf_s;"
    for __gpy_pf_l in ';' '; ' $'\n'; do
        for __gpy_pf_r in ';' $'\n'; do
            # Unquoted RHS: bash 3.2 keeps the quotes of a quoted replacement.
            __gpy_pf_t=${__gpy_pf_t/"$__gpy_pf_l$__gpy_pf_h$__gpy_pf_r"/"$__gpy_pf_l"}
        done
    done
    [[ $__gpy_pf_t != ";$__gpy_pf_s;" ]] || return 1
    __gpy_pf_t="${__gpy_pf_t#;}"
    while [[ $__gpy_pf_t == *[\;[:space:]] ]]; do __gpy_pf_t="${__gpy_pf_t%?}"; done
    __gpy_pf_t="${__gpy_pf_t#"${__gpy_pf_t%%[![:space:]]*}"}"
    printf -v "$2" '%s' "$__gpy_pf_lead$__gpy_pf_h${__gpy_pf_t:+; $__gpy_pf_t}"
}

# Keep __gpy_precmd the first command of its PROMPT_COMMAND entry: a command
# before it, e.g. a later `PROMPT_COMMAND="history -a; $PROMPT_COMMAND"`,
# would replace the `$?` it reads. bash restores `$?` between array elements,
# so only the hook's own element matters. Fork-free.
__gpy_keep_precmd_first() {
    local fixed i
    if __gpy_pc_is_array; then
        for i in "${!PROMPT_COMMAND[@]}"; do
            __gpy_precmd_first_into "${PROMPT_COMMAND[i]}" fixed || continue
            [[ $fixed == "${PROMPT_COMMAND[i]}" ]] || PROMPT_COMMAND[i]="$fixed"
            return 0
        done
        return 0
    fi
    __gpy_precmd_first_into "${PROMPT_COMMAND:-}" fixed || return 0
    # shellcheck disable=SC2128,SC2178
    [[ $fixed == "${PROMPT_COMMAND:-}" ]] || PROMPT_COMMAND="$fixed"
    return 0
}

# Unregister on exit so a restarted agent never signals a recycled PID. A
# pre-existing EXIT trap is chained, never clobbered.
: "${__gpy_prev_exit_trap=}"
# Return "$1" so the saved trap's eval starts with `$?` = "$1".
__gpy_replay_status() {
    return "$1"
}
__gpy_handle_exit() {
    local status=$? bin
    __gpy_bin_into bin && "$bin" prompt bash --exit --pid "$$" &>/dev/null
    if [[ -n $__gpy_prev_exit_trap ]]; then
        __gpy_replay_status "$status"
        eval "$__gpy_prev_exit_trap"
    fi
}

__gpy_existing_exit="$(trap -p EXIT)"
if [[ -n $__gpy_existing_exit && $__gpy_existing_exit != *__gpy_handle_exit* ]]; then
    __gpy_prev_exit_trap="$(__gpy_trap_body "$__gpy_existing_exit")"
fi
trap '__gpy_handle_exit' EXIT
unset __gpy_existing_exit

if __gpy_pc_has __gpy_precmd; then
    __gpy_pc_respell
else
    # Bash >= 5.1 array form: the hook is prepended to element 0.
    # shellcheck disable=SC2128,SC2178
    PROMPT_COMMAND="$__gpy_hook${PROMPT_COMMAND:+; $PROMPT_COMMAND}"
fi
if [[ -z $__gpy_ps0 ]]; then
    # Once: the oneshot removes itself when it has installed the trap.
    # shellcheck disable=SC2128
    if ! __gpy_pc_has "$__gpy_debug_oneshot" && [[ "$(trap -p DEBUG)" != *__gpy_debug_trap* ]]; then
        # shellcheck disable=SC2178
        PROMPT_COMMAND="$__gpy_debug_oneshot; $PROMPT_COMMAND"
    fi
    __gpy_keep_arm_last
fi

# Bash honours only the last `complete -F`, and the dynamic file must win (it
# delegates to `_gpy`), so the generated structural completion loads first.
# shellcheck source=/dev/null
[[ -f $__gpy_bash_root/completions/gpy.bash ]] && source "$__gpy_bash_root/completions/gpy.bash"
# shellcheck source=/dev/null
[[ -f $__gpy_bash_root/completions/gpy-dynamic.bash ]] && source "$__gpy_bash_root/completions/gpy-dynamic.bash"
unset __gpy_bash_root
