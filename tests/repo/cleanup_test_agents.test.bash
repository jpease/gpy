#!/usr/bin/env bash
# tests/repo/cleanup_test_agents.test.bash
#
# scripts/cleanup-test-agents.sh must only touch sockets and processes under
# the GPY test root; a decoy same-named socket outside the sandbox root must survive.
# An agent that exits while the script inspects it is skipped, not a failure.

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
# shellcheck source=tests/lib/shell_e2e.sh
. "$ROOT/tests/lib/shell_e2e.sh"
cd "$ROOT" || exit 1

assert_true() {
    if eval "$2"; then
        pass "$1"
    else
        fail "$1"
    fi
}

test_require_command python3 "python3 not available to bind AF_UNIX sockets for this test"

# Hermetic TMPDIR so the GPY test root never overlaps a real socket.
# Rooted under /tmp, not ${TMPDIR}: macOS caps AF_UNIX paths at ~104 bytes.
SANDBOX_TMPDIR="$(mktemp -d /tmp/gpy-cleanup.XXXXXX)"
TEST_USER="${USER:-$(id -un)}"
GPY_ROOT="${SANDBOX_TMPDIR%/}/gpy-test-$TEST_USER"
mkdir -p "$GPY_ROOT"

# Decoy socket OUTSIDE the sandboxed root (also /tmp for path length).
DECOY_DIR="$(mktemp -d /tmp/gpy-cleanup-decoy.XXXXXX)"
DECOY_SOCK="$DECOY_DIR/gpy-test-decoy.sock"
IN_ROOT_SOCK="$GPY_ROOT/gpy-test.sock"

# Physical path: lsof reports one, and the script compares prefixes.
RACE_TMPDIR="$(cd "$(mktemp -d /tmp/gpy-cleanup-race.XXXXXX)" && pwd -P)"
RACE_SOCK="$RACE_TMPDIR/gpy-test-$TEST_USER/a.sock"
CHECKOUT="$RACE_TMPDIR/checkout"
AGENT="$CHECKOUT/gpy-agent/target/debug/gpy-agent"
# fixture_agent ARGS...: the temporary checkout's agent, in a sandbox of its own.
fixture_agent() {
    env -i HOME="$RACE_TMPDIR" XDG_CONFIG_HOME="$RACE_TMPDIR/config" XDG_CACHE_HOME="$RACE_TMPDIR/cache" \
        XDG_DATA_HOME="$RACE_TMPDIR/data" PATH=/usr/bin:/bin GPY_AGENT_SOCKET_PATH="$RACE_SOCK" \
        "$AGENT" "$@"
}

cleanup_sandbox() {
    [[ ! -S "$RACE_SOCK" ]] || fixture_agent stop >/dev/null 2>&1 || true
    rm -rf "$SANDBOX_TMPDIR" "$DECOY_DIR" "$RACE_TMPDIR" 2>/dev/null || true
}
trap cleanup_sandbox EXIT

shell_e2e_stub_listener "$DECOY_SOCK" bind-only
shell_e2e_stub_listener "$IN_ROOT_SOCK" bind-only

assert_true "decoy socket exists before cleanup" "[[ -S '$DECOY_SOCK' ]]"
assert_true "in-root socket exists before cleanup" "[[ -S '$IN_ROOT_SOCK' ]]"

SECONDS=0
CLEANUP_OUT="$(TMPDIR="$SANDBOX_TMPDIR" "$ROOT/scripts/cleanup-test-agents.sh" 2>&1)"
CLEANUP_STATUS=$?
ELAPSED_S=$SECONDS

echo "--- cleanup-test-agents.sh output ---"
echo "$CLEANUP_OUT"
echo "--------------------------------------"

assert_true "cleanup script exits 0" "[[ $CLEANUP_STATUS -eq 0 ]]"
assert_true "status line is printed once with a single number" "[[ \"\$(printf '%s\\n' \"\$CLEANUP_OUT\" | grep -c '^Running gpy-agent processes: [0-9][0-9]*\$')\" -eq 1 && \"\$(printf '%s\\n' \"\$CLEANUP_OUT\" | tail -n 1)\" != 0 ]]"
assert_true "cleanup completes in under 5s (took ${ELAPSED_S}s)" "[[ $ELAPSED_S -lt 5 ]]"

assert_true "unrelated decoy socket survives cleanup" "[[ -S '$DECOY_SOCK' ]]"
assert_true "in-root socket was removed by cleanup" "[[ ! -e '$IN_ROOT_SOCK' ]]"

assert_true "cleanup script contains no whole-/tmp find traversal" \
    "! grep -qE 'find[[:space:]]+/tmp([[:space:]]|\$)' '$ROOT/scripts/cleanup-test-agents.sh'"
assert_true "cleanup script contains no whole-/var/folders find traversal" \
    "! grep -qE 'find[[:space:]]+/var/folders([[:space:]]|\$)' '$ROOT/scripts/cleanup-test-agents.sh'"

# The race: the test that owns an agent stops it between the script's two
# probes, after `ps` read its environment and before lsof looks for its binary.
# With /proc there is no lsof call to fail.
if [[ -d /proc ]]; then
    # Not a skip, which fails under CI: there is nothing to check here.
    echo "NOTE: the lsof race is checked on hosts without /proc"
else
    target="${CARGO_TARGET_DIR:-$ROOT/gpy-agent/target}"
    [[ "$target" == /* ]] || target="$ROOT/gpy-agent/$target"
    (cd "$ROOT/gpy-agent" && cargo build --quiet --bin gpy-agent) || fail "could not build gpy-agent"
    mkdir -p "$CHECKOUT/scripts" "${AGENT%/*}" "$RACE_TMPDIR/stub" "${RACE_SOCK%/*}"
    chmod 700 "${RACE_SOCK%/*}"
    cp "$ROOT/scripts/cleanup-test-agents.sh" "$CHECKOUT/scripts/"
    cp "$target/debug/gpy-agent" "$AGENT"
    real_lsof="$(type -P lsof)"

    # scan WRAPPER_BODY: start the agent and run the script with that lsof; sets
    # `agent_pid`, `scan_out` and `scan_status`.
    scan() {
        printf '#!/bin/sh\n%s\nexec "%s" "$@"\n' "$1" "$real_lsof" >"$RACE_TMPDIR/stub/lsof"
        chmod +x "$RACE_TMPDIR/stub/lsof"
        fixture_agent start >/dev/null
        agent_pid="$(fixture_agent status | sed -n 's/^pid: //p')"
        scan_out="$(env -u CARGO_TARGET_DIR TMPDIR="$RACE_TMPDIR" PATH="$RACE_TMPDIR/stub:$PATH" \
            "$CHECKOUT/scripts/cleanup-test-agents.sh" 2>&1)"
        scan_status=$?
    }

    scan ':'
    if [[ -n "$agent_pid" && "$scan_out" == *"Stopping test agent: PID $agent_pid "* ]]; then
        pass "an agent from this checkout under the test root is stopped"
    else
        fail "the fixture agent [$agent_pid] was not stopped: $scan_out"
    fi

    # $3 of `lsof -a -p PID -d txt -Fn` is the PID; wait until it is gone.
    scan "case \" \$* \" in *' -d txt '*) kill \"\$3\"; while kill -0 \"\$3\" 2>/dev/null; do sleep 0.1; done ;; esac"
    check "a vanished agent does not end the script" 0 "$scan_status"
    if [[ "$scan_out" == *"Running gpy-agent processes:"* ]]; then
        pass "the script reaches its status after a vanished agent"
    else
        fail "no status after a vanished agent: $scan_out"
    fi
fi

test_finish "cleanup-test-agents scoping"
