#!/usr/bin/env bash
# tests/bash/completions.test.bash
#
# Bash completions for the `gpy` CLI.
#
# `gpy completions bash` (clap_complete) generates the STRUCTURAL surface
# (subcommand/flag names) into a function named `_gpy`, registered via
# `complete -F _gpy ... gpy`. It has no way to know the live set of themes,
# palettes, or segments installed on this machine -- those come from the
# hidden `gpy __complete <kind>` command.
#
# bash/completions/gpy-dynamic.bash is the checked-in, hand-authored glue
# that supplies those dynamic value lists. It must:
#   1. Fill in the six dynamic value positions (theme/palette use+validate,
#      enable/disable segment) from `gpy __complete <kind>`.
#   2. Delegate to the structural `_gpy` function for every other position
#      (subcommand/flag completion), since only one `complete -F` can win
#      per command in bash.
#
# This test sources the *generated* structural completion (built fresh from
# the debug `gpy` binary, since `cargo test` does not rebuild bin targets)
# followed by the checked-in dynamic glue, then drives `_gpy_dynamic`
# directly the same way
# bash's programmable completion would: $1=command, $2=cur, $3=prev, with
# COMP_WORDS/COMP_CWORD set as globals.

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT" || exit 1

GPY_BIN="$ROOT/gpy-agent/target/debug/gpy"

if [[ ! -x "$GPY_BIN" ]]; then
    echo "Building debug gpy CLI binary..."
    (cd "$ROOT/gpy-agent" && cargo build --bin gpy) || {
        echo "FAIL: could not build gpy CLI binary"
        exit 1
    }
fi

export PATH="$ROOT/gpy-agent/target/debug:$PATH"

GENERATED_COMPLETIONS="$(mktemp -t gpy-completions-bash.XXXXXX)"
trap 'rm -f "$GENERATED_COMPLETIONS"' EXIT

if ! gpy completions bash >"$GENERATED_COMPLETIONS"; then
    echo "FAIL: gpy completions bash failed to generate structural completions"
    exit 1
fi

echo "Sourcing generated structural completions..."
# shellcheck source=/dev/null
source "$GENERATED_COMPLETIONS"

if ! declare -F _gpy &>/dev/null; then
    echo "FAIL: structural _gpy function not defined after sourcing generated completions"
    exit 1
fi

echo "Sourcing checked-in dynamic completions glue..."
source "$ROOT/bash/completions/gpy-dynamic.bash"

if ! declare -F _gpy_dynamic &>/dev/null; then
    echo "FAIL: _gpy_dynamic function not defined"
    exit 1
fi

# contains NEEDLE ARRAY_ELEMENTS...
contains() {
    local needle="$1"
    shift
    local item
    for item in "$@"; do
        if [[ "$item" == "$needle" ]]; then
            return 0
        fi
    done
    return 1
}

failures=0

check_dynamic() {
    local label="$1"
    shift
    local expected="$1"
    shift
    # Remaining args: COMP_WORDS to set, then invocation args after "--".
    local -a words=()
    while [[ "$1" != "--" ]]; do
        words+=("$1")
        shift
    done
    shift # drop the --
    local cword="$1"
    shift

    COMP_WORDS=("${words[@]}")
    COMP_CWORD="$cword"
    COMPREPLY=()
    _gpy_dynamic "$@"

    if contains "$expected" "${COMPREPLY[@]}"; then
        echo "PASS: $label completes '$expected'"
    else
        echo "FAIL: $label did not complete '$expected'; got: ${COMPREPLY[*]}"
        failures=$((failures + 1))
    fi
}

echo "Checking theme use..."
check_dynamic "gpy theme use" "default" gpy theme use "" -- 3 gpy "" use
check_dynamic "gpy theme use" "starship" gpy theme use "" -- 3 gpy "" use
check_dynamic "gpy theme use" "text" gpy theme use "" -- 3 gpy "" use

echo "Checking theme validate..."
check_dynamic "gpy theme validate" "default" gpy theme validate "" -- 3 gpy "" validate

echo "Checking theme diff, reset, migrate and rebase..."
check_dynamic "gpy theme diff" "starship" gpy theme diff "" -- 3 gpy "" diff
check_dynamic "gpy theme reset" "starship" gpy theme reset "" -- 3 gpy "" reset
check_dynamic "gpy theme migrate" "starship" gpy theme migrate "" -- 3 gpy "" migrate
check_dynamic "gpy theme rebase" "starship" gpy theme rebase "" -- 3 gpy "" rebase

echo "Checking palette use..."
check_dynamic "gpy palette use" "default" gpy palette use "" -- 3 gpy "" use
check_dynamic "gpy palette use" "nord" gpy palette use "" -- 3 gpy "" use

echo "Checking palette validate..."
check_dynamic "gpy palette validate" "nord" gpy palette validate "" -- 3 gpy "" validate

echo "Checking enable..."
check_dynamic "gpy enable" "git" gpy enable "" -- 2 gpy "" enable
check_dynamic "gpy enable" "status" gpy enable "" -- 2 gpy "" enable

echo "Checking disable..."
check_dynamic "gpy disable" "git" gpy disable "" -- 2 gpy "" disable
check_dynamic "gpy disable" "status" gpy disable "" -- 2 gpy "" disable

echo "Checking dynamic values under set -u..."
# The caches are unset on the first Tab of every line (__gpy_precmd drops
# them); each subshell ends with its own failure count.
(
    set -u
    unset __gpy_complete_cache_theme
    check_dynamic "nounset gpy theme use" default gpy theme use "" -- 3 gpy "" use
    exit "$failures"
) || failures=$((failures + 1))
(
    set -u
    unset __gpy_complete_cache_palette
    check_dynamic "nounset gpy palette use" nord gpy palette use "" -- 3 gpy "" use
    exit "$failures"
) || failures=$((failures + 1))
(
    set -u
    unset __gpy_complete_cache_segment
    check_dynamic "nounset gpy enable" git gpy enable "" -- 2 gpy "" enable
    exit "$failures"
) || failures=$((failures + 1))
(
    gpy() { :; }
    set -u
    unset __gpy_complete_cache_theme
    COMP_WORDS=(gpy theme use "")
    COMP_CWORD=3
    _gpy_dynamic gpy "" use
    if [[ ${#COMPREPLY[@]} -eq 0 ]]; then
        echo "PASS: nounset: an empty answer from gpy gives no candidates"
    else
        echo "FAIL: nounset: expected no candidates for an empty answer; got ${#COMPREPLY[@]}"
        exit 1
    fi
) || failures=$((failures + 1))

echo "Checking top-level delegation to structural completions..."
COMP_WORDS=(gpy "")
COMP_CWORD=1
COMPREPLY=()
_gpy_dynamic gpy "" gpy

if contains "theme" "${COMPREPLY[@]}" && contains "enable" "${COMPREPLY[@]}"; then
    echo "PASS: top-level completion delegates to structural _gpy (theme, enable present)"
else
    echo "FAIL: top-level completion did not delegate to structural _gpy; got: ${COMPREPLY[*]}"
    failures=$((failures + 1))
fi

echo "Checking delegation degrades gracefully when _gpy is undefined..."
(
    unset -f _gpy
    COMP_WORDS=(gpy "")
    COMP_CWORD=1
    COMPREPLY=()
    _gpy_dynamic gpy "" gpy
    if [[ ${#COMPREPLY[@]} -eq 0 ]]; then
        echo "PASS: missing structural _gpy degrades to empty COMPREPLY"
    else
        echo "FAIL: expected empty COMPREPLY when _gpy is undefined; got: ${COMPREPLY[*]}"
        exit 1
    fi
) || failures=$((failures + 1))

# Per-session caching: __gpy_complete_cached must fork `gpy` at most
# once per kind per session, and must never cache an empty/failed result.
# A `gpy` shell function shadows the real binary for the rest of this
# subshell (same stub approach as the checks above). The call counter can't
# be a plain shell variable incremented from inside the stub: production code
# invokes `gpy` via `$(gpy ...)` inside `__gpy_complete_cached`, and command
# substitution always forks a subshell, so a variable increment made there
# would vanish when that subshell exits. Instead the stub appends a byte to
# a temp file on every call; the file's size (not a variable) is the call
# count, since file writes are a real OS-level side effect that survives the
# subshell. Runs in `(...)` subshells so the stub/counter/cache-var resets
# never leak into the checks above or below.
gpy_calls_file="$(mktemp -t gpy-cache-test-calls.XXXXXX)"
trap 'rm -f "$gpy_calls_file"' EXIT

gpy_call_count() {
    wc -l <"$gpy_calls_file" | tr -d ' '
}

echo "Checking warm cache does not re-fork gpy..."
(
    unset __gpy_complete_cache_theme __gpy_complete_cache_segment
    : >"$gpy_calls_file"
    gpy() {
        echo call >>"$gpy_calls_file"
        if [[ "$1" == "__complete" ]]; then
            case "$2" in
                theme) printf 'default\nstarship\ntext\n' ;;
                segment) printf 'clock\ngit\n' ;;
            esac
        fi
    }

    COMP_WORDS=(gpy theme use "")
    COMP_CWORD=3
    COMPREPLY=()
    _gpy_dynamic gpy "" use
    first_reply=("${COMPREPLY[@]}")

    COMPREPLY=()
    _gpy_dynamic gpy "" use
    second_reply=("${COMPREPLY[@]}")

    count="$(gpy_call_count)"
    if [[ "$count" -ne 1 ]]; then
        echo "FAIL: expected exactly 1 gpy invocation after a warm second lookup, got $count"
        exit 1
    fi
    if ! contains "default" "${first_reply[@]}" || ! contains "default" "${second_reply[@]}"; then
        echo "FAIL: cached candidates missing 'default'; first=${first_reply[*]} second=${second_reply[*]}"
        exit 1
    fi
    echo "PASS: second warm completion reuses the cache instead of re-forking gpy"
) || failures=$((failures + 1))

echo "Checking a different kind's cache miss does not disturb an already-warm kind..."
(
    unset __gpy_complete_cache_theme __gpy_complete_cache_segment
    : >"$gpy_calls_file"
    gpy() {
        echo call >>"$gpy_calls_file"
        if [[ "$1" == "__complete" ]]; then
            case "$2" in
                theme) printf 'default\n' ;;
                segment) printf 'clock\ngit\n' ;;
            esac
        fi
    }

    COMP_WORDS=(gpy theme use "")
    COMP_CWORD=3
    COMPREPLY=()
    _gpy_dynamic gpy "" use # warms theme cache (1st fork)

    COMP_WORDS=(gpy enable "")
    COMP_CWORD=2
    COMPREPLY=()
    _gpy_dynamic gpy "" enable # segment cache miss (2nd fork)
    segment_reply=("${COMPREPLY[@]}")

    COMP_WORDS=(gpy theme use "")
    COMP_CWORD=3
    COMPREPLY=()
    _gpy_dynamic gpy "" use # must stay a theme cache hit -- no 3rd fork

    count="$(gpy_call_count)"
    if [[ "$count" -ne 2 ]]; then
        echo "FAIL: expected exactly 2 gpy invocations (1 per kind), got $count"
        exit 1
    fi
    if ! contains "git" "${segment_reply[@]}"; then
        echo "FAIL: segment candidates missing 'git'; got: ${segment_reply[*]}"
        exit 1
    fi
    echo "PASS: independent per-kind caches don't force extra forks"
) || failures=$((failures + 1))

echo "Checking an empty/failed gpy __complete is never cached..."
(
    unset __gpy_complete_cache_theme
    : >"$gpy_calls_file"
    gpy() {
        echo call >>"$gpy_calls_file"
        return 1
    }

    COMP_WORDS=(gpy theme use "")
    COMP_CWORD=3
    COMPREPLY=()
    _gpy_dynamic gpy "" use
    first_reply=("${COMPREPLY[@]}")

    COMPREPLY=()
    _gpy_dynamic gpy "" use
    second_reply=("${COMPREPLY[@]}")

    count="$(gpy_call_count)"
    if [[ "$count" -ne 2 ]]; then
        echo "FAIL: expected 2 gpy invocations (failure must never be cached), got $count"
        exit 1
    fi
    if [[ ${#first_reply[@]} -ne 0 || ${#second_reply[@]} -ne 0 ]]; then
        echo "FAIL: expected empty COMPREPLY on repeated failure; first=${first_reply[*]} second=${second_reply[*]}"
        exit 1
    fi
    echo "PASS: failed/empty gpy __complete retries instead of caching the failure"
) || failures=$((failures + 1))

echo "Checking the next prompt refreshes the cache and keeps the exit status..."
(
    sandbox="$(mktemp -d -t gpy-cache-refresh.XXXXXX)"
    trap 'rm -rf "$sandbox"' EXIT
    export HOME="$sandbox" GPY_AGENT_ENABLED=0
    export XDG_CONFIG_HOME="$sandbox/config" XDG_DATA_HOME="$sandbox/data"
    export XDG_STATE_HOME="$sandbox/state" XDG_CACHE_HOME="$sandbox/cache"
    export XDG_RUNTIME_DIR="$sandbox/runtime" GPY_AGENT_SOCKET_PATH="$sandbox/missing.sock"
    unset PROMPT_COMMAND
    # shellcheck source=/dev/null
    source "$ROOT/bash/gpy.bash"
    unset __gpy_complete_cache_theme __gpy_complete_cache_palette __gpy_complete_cache_segment

    : >"$gpy_calls_file"
    gpy() {
        echo call >>"$gpy_calls_file"
        if [[ "$1" == "__complete" && "$2" == "theme" ]]; then
            if [[ "$(wc -l <"$gpy_calls_file" | tr -d ' ')" -le 1 ]]; then
                printf 'default\n'
            else
                printf 'default\nmine\n'
            fi
        fi
    }

    __gpy_complete_cached theme
    __gpy_complete_cached theme
    if [[ "$(gpy_call_count)" -ne 1 ]]; then
        echo "FAIL: two lookups before a prompt must fork gpy once, got $(gpy_call_count)"
        exit 1
    fi

    false
    __gpy_precmd >/dev/null 2>&1
    precmd_status=$?
    if [[ "$precmd_status" -ne 1 ]]; then
        echo "FAIL: __gpy_precmd must keep the previous exit status 1, got $precmd_status"
        exit 1
    fi

    __gpy_complete_cached theme
    if [[ "$(gpy_call_count)" -ne 2 ]]; then
        echo "FAIL: lookup after the prompt must fork gpy again, got $(gpy_call_count) calls"
        exit 1
    fi
    if [[ "$__gpy_complete_result" != *mine* ]]; then
        echo "FAIL: refreshed candidates missing 'mine'; got: $__gpy_complete_result"
        exit 1
    fi
    echo "PASS: the prompt clears the cache without changing the exit status"
) || failures=$((failures + 1))

# Names are file stems a theme or plugin directory controls: TAB must never
# expand one, must keep a name with a space whole, must filter on the typed
# prefix, and must insert each candidate quoted.
echo "Checking hostile theme names are neither expanded nor split..."
(
    unset __gpy_complete_cache_theme
    pwned="$(mktemp -t gpy-complete-pwned.XXXXXX)"
    rm -f "$pwned"
    trap 'rm -f "$pwned"' EXIT
    gpy() {
        if [[ "$1" == "__complete" && "$2" == "theme" ]]; then
            # shellcheck disable=SC2016 # the stems are literal
            printf '%s\n' 'a$(touch "$pwned")b' 'a`touch "$pwned"`c' 'two words' 'plain'
        fi
    }
    COMP_WORDS=(gpy theme use "")
    COMP_CWORD=3
    COMPREPLY=()
    _gpy_dynamic gpy "" use
    if [[ -e "$pwned" ]]; then
        echo "FAIL: completing a hostile theme name ran its command substitution"
        exit 1
    fi
    # shellcheck disable=SC2016 # the expected candidates are literal
    for want in 'a\$\(touch\ \"\$pwned\"\)b' 'a\`touch\ \"\$pwned\"\`c' 'two\ words' plain; do
        if ! contains "$want" "${COMPREPLY[@]}"; then
            echo "FAIL: expected the quoted candidate [$want]; got: ${COMPREPLY[*]}"
            exit 1
        fi
    done
    if [[ ${#COMPREPLY[@]} -ne 4 ]]; then
        echo "FAIL: expected 4 candidates, got ${#COMPREPLY[@]}: ${COMPREPLY[*]}"
        exit 1
    fi
    COMP_WORDS=(gpy theme use pl)
    COMPREPLY=()
    _gpy_dynamic gpy "pl" use
    if [[ ${#COMPREPLY[@]} -ne 1 || "${COMPREPLY[0]}" != plain ]]; then
        echo "FAIL: prefix 'pl' should complete only 'plain'; got: ${COMPREPLY[*]}"
        exit 1
    fi
    echo "PASS: hostile names are filtered without expansion and inserted quoted"
) || failures=$((failures + 1))

if [[ "$failures" -ne 0 ]]; then
    echo "FAIL: $failures completion check(s) failed"
    exit 1
fi

echo "PASS"
