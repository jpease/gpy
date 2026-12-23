#!/usr/bin/env bash
# tests/repo/gpy_dev_isolation.test.bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# scripts/gpy-dev.sh and demo/setup.fish isolate themselves with XDG_* roots.
# GPY_AGENT_SOCKET_PATH, GPY_CONFIG_PATH and GPY_BUNDLED_PLUGIN_DIR outrank
# those, so an inherited one must not reach their `gpy` and `fish`: it would
# replace the contributor's agent or edit their config. Stubs stand in for
# every program, and nothing outside a temporary directory is used.

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
# shellcheck source=tests/lib/shell_e2e.sh
. "$ROOT/tests/lib/shell_e2e.sh"

test_require_command fish
test_require_command git

TMP="$(cd "$(mktemp -d)" && pwd -P)"
dev_user="gpy-dev-test-$$"
trap 'rm -rf "$TMP" "/tmp/gpy-dev-gpy-dev-test-$$"' EXIT
mkdir -p "$TMP/stub" "$TMP/home" "$TMP/decoy" "$TMP/tree/demo"

# Each stub appends one line per call: its name, arguments and environment.
cat >"$TMP/stub/record" <<'EOF'
#!/bin/sh
printf '%s %s|socket=%s|config=%s|plugins=%s|xdg=%s,%s,%s,%s|profile=%s\n' "${0##*/}" "$*" \
    "$GPY_AGENT_SOCKET_PATH" "$GPY_CONFIG_PATH" "$GPY_BUNDLED_PLUGIN_DIR" \
    "$XDG_CONFIG_HOME" "$XDG_DATA_HOME" "$XDG_CACHE_HOME" "$XDG_RUNTIME_DIR" \
    "$GPY_PROFILE" >>"$STUB_LOG"
[ "$*" != --version ] || echo "gpy 0.0.0"
EOF
chmod +x "$TMP/stub/record"
for name in gpy gpy-agent fish vhs tmux; do
    cp "$TMP/stub/record" "$TMP/stub/$name"
done

fish_bin="$(type -P fish)"
inherited=("GPY_AGENT_SOCKET_PATH=$TMP/decoy/gpy.sock" "GPY_CONFIG_PATH=$TMP/decoy/config.toml"
    "GPY_BUNDLED_PLUGIN_DIR=$TMP/decoy/plugins" GPY_PROFILE=1
    "XDG_CONFIG_HOME=$TMP/decoy/config" "XDG_DATA_HOME=$TMP/decoy/data"
    "XDG_CACHE_HOME=$TMP/decoy/cache" "XDG_RUNTIME_DIR=$TMP/decoy/run")

env "${inherited[@]}" HOME="$TMP/home" USER="$dev_user" STUB_LOG="$TMP/dev.log" PATH="$TMP/stub:$PATH" \
    bash "$ROOT/scripts/gpy-dev.sh" --bin "$TMP/stub" >"$TMP/dev.out" 2>&1
check "gpy-dev.sh reaches its shell" 0 "$?"

calls="$(grep -E '^(gpy|fish) ' "$TMP/dev.log")"
if grep -q '^gpy setup' <<<"$calls" && grep -q '^gpy restart' <<<"$calls" && grep -q '^fish ' <<<"$calls"; then
    pass "gpy setup, gpy restart and fish were all reached"
else
    fail "gpy-dev.sh did not reach setup, restart and fish: $calls"
fi
check "no call of gpy-dev.sh inherits a path override" "" \
    "$(grep -vF '|socket=|config=|plugins=|' <<<"$calls")"
check "no call of gpy-dev.sh keeps an XDG root outside the sandbox" "" \
    "$(sed 's/.*|xdg=//; s/|profile=.*//' <<<"$calls" | grep -F "$TMP/decoy")"
check "other GPY_* variables still reach the dev shell" "" "$(grep -v '|profile=1$' <<<"$calls")"

# demo/setup.fish, stopped at its install step.
cp "$ROOT/demo/setup.fish" "$TMP/tree/demo/"
cat >"$TMP/tree/install-dev.fish" <<'EOF'
#!/bin/sh
"$STUB_DIR/record" "$@"
exit 1
EOF
chmod +x "$TMP/tree/install-dev.fish"
env "${inherited[@]}" HOME="$TMP/home" STUB_DIR="$TMP/stub" STUB_LOG="$TMP/demo.log" \
    PATH="$TMP/stub:$(dirname "$fish_bin"):/usr/bin:/bin" \
    "$fish_bin" --no-config "$TMP/tree/demo/setup.fish" >"$TMP/demo.out" 2>&1
if grep -qF '|socket=|config=|plugins=|' "$TMP/demo.log" 2>/dev/null; then
    pass "demo/setup.fish clears the path overrides before installing"
else
    fail "demo/setup.fish installs with an inherited path: $(cat "$TMP/demo.log" "$TMP/demo.out" 2>&1)"
fi

test_finish "gpy-dev.sh and demo/setup.fish ignore inherited path overrides"
