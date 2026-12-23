#!/usr/bin/env bash
# tests/repo/demo_setup.test.bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# demo/setup.fish reaches VHS with a running agent in a fixture home outside the
# checkout, exits with VHS's status and removes the home and agent afterwards.
# It runs on a copy of the tree, with this checkout's debug binaries as the
# release build, stubs for vhs and tmux, and a HOME, XDG roots and agent of its
# own.

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
# shellcheck source=tests/lib/shell_e2e.sh
. "$ROOT/tests/lib/shell_e2e.sh"

test_require_command fish
test_require_command git

target="${CARGO_TARGET_DIR:-$ROOT/gpy-agent/target}"
[[ "$target" == /* ]] || target="$ROOT/gpy-agent/$target"
(cd "$ROOT/gpy-agent" && cargo build --quiet --bins) || {
    fail "could not build gpy and gpy-agent"
    test_finish
}

TMP="$(cd "$(mktemp -d)" && pwd -P)"
trap 'rm -rf "$TMP"' EXIT
tree="$TMP/tree"
mkdir -p "$tree/gpy-agent/target/release" "$tree/gpy-agent/tests/fixtures" \
    "$TMP/stub" "$TMP/home" "$TMP/run"
chmod 700 "$TMP/run"
cp -R "$ROOT/demo" "$ROOT/install-dev.fish" "$ROOT/config" "$ROOT/fish" "$ROOT/bash" \
    "$ROOT/zsh" "$ROOT/plugins" "$tree/"
cp -R "$ROOT/gpy-agent/tests/fixtures/starship" "$ROOT/gpy-agent/tests/fixtures/base16" \
    "$tree/gpy-agent/tests/fixtures/"
cp "$target/debug/gpy" "$target/debug/gpy-agent" "$tree/gpy-agent/target/release/"
ln -s "$(type -P fish)" "$TMP/stub/fish"

cat >"$TMP/stub/vhs" <<'EOF'
#!/bin/sh
{
    printf 'args=%s\nhome=%s\npwd=%s\n' "$*" "$HOME" "$(pwd -P)"
    gpy-agent status
} >"$VHS_LOG" 2>&1
exit "${VHS_STATUS:-0}"
EOF
printf '#!/bin/sh\n' >"$TMP/stub/tmux"
chmod +x "$TMP/stub/vhs" "$TMP/stub/tmux"

# demo VHS_STATUS: run the copied script; sets `rc`, `home` and `agent_pid`.
demo() {
    rm -f "$TMP/vhs.log"
    env -i HOME="$TMP/home" XDG_CONFIG_HOME="$TMP/home/config" XDG_CACHE_HOME="$TMP/home/cache" \
        XDG_DATA_HOME="$TMP/home/data" XDG_RUNTIME_DIR="$TMP/run" TERM=xterm-256color \
        PATH="$TMP/stub:/usr/bin:/bin:/usr/sbin:/sbin" VHS_LOG="$TMP/vhs.log" VHS_STATUS="$1" \
        fish --no-config "$tree/demo/setup.fish" --no-build >"$TMP/demo.out" 2>&1
    rc=$?
    home="$(sed -n 's/^home=//p' "$TMP/vhs.log" 2>/dev/null)"
    agent_pid="$(sed -n 's/^pid: //p' "$TMP/vhs.log" 2>/dev/null)"
}

# gone PID: true once the process has exited.
gone() {
    ! kill -0 "$1" 2>/dev/null
}

check_removed() {
    if [[ -n "$home" && ! -e "$home" ]]; then
        pass "$1: the fixture home is removed"
    else
        fail "$1: fixture home [$home] still exists"
    fi
    if [[ -n "$agent_pid" ]] && shell_e2e_poll 3 gone "$agent_pid"; then
        pass "$1: the fixture agent is stopped"
    else
        fail "$1: fixture agent [$agent_pid] still runs"
    fi
}

demo 0
check "the script exits 0" 0 "$rc"
check "VHS records demo/demo.tape" "args=demo/demo.tape" "$(grep '^args=' "$TMP/vhs.log" 2>/dev/null)"
[[ "$rc" -eq 0 ]] || tail -n 15 "$TMP/demo.out"
if [[ -n "$home" && "$home" != "$tree"/* ]]; then
    pass "the fixture home is outside the checkout"
else
    fail "fixture home [$home] is missing or inside the checkout"
fi
check "VHS starts in the checkout root" "pwd=$tree" "$(grep '^pwd=' "$TMP/vhs.log" 2>/dev/null)"
check "the fixture agent runs while VHS does" "state: running" \
    "$(grep '^state:' "$TMP/vhs.log" 2>/dev/null)"
check_removed "after a recording"
check "nothing is left under demo/" "" "$(find "$tree/demo" -name '.fixture-home')"

demo 1
check "a failed recording's status is the script's" 1 "$rc"
check_removed "after a failed recording"

test_finish "demo/setup.fish records from a throwaway home outside the checkout"
