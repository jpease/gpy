#!/usr/bin/env bash
# tests/repo/ci_bench_socket.test.bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# scripts/ci-bench.sh measures the agent it starts: its Fish prompts carry the
# bench socket, the "agent unavailable" run has the agent disabled, and the
# memory scenario can tell a daemon that served no prompt. The script's own
# functions are sourced from a copy; a stub gpy-agent stands in for the daemon.

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
# shellcheck source=tests/lib/shell_e2e.sh
. "$ROOT/tests/lib/shell_e2e.sh"

test_require_command jq

TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

mkdir -p "$TMP/tree/scripts/lib" "$TMP/tree/benchmarks" "$TMP/tree/gpy-agent/target/release"
cp "$ROOT/scripts/lib/bench-common.sh" "$TMP/tree/scripts/lib/"
cp "$ROOT/benchmarks/perf-budgets.json" "$TMP/tree/benchmarks/"
# Everything but the final `main "$@"`.
sed '$d' "$ROOT/scripts/ci-bench.sh" >"$TMP/tree/scripts/ci-bench.sh"
cat >"$TMP/tree/gpy-agent/target/release/gpy-agent" <<'EOF'
#!/bin/sh
[ "$1" = status ] && printf 'state: running\ncache_entries: %s\n' "${STUB_CACHE_ENTRIES:-0}"
exit 0
EOF
printf '#!/bin/sh\n' >"$TMP/tree/gpy-agent/target/release/gpy"
chmod +x "$TMP/tree/gpy-agent/target/release/gpy-agent" "$TMP/tree/gpy-agent/target/release/gpy"

# probe SNIPPET: run SNIPPET with the script sourced, in a child of its own so
# the script's traps and sandbox end with it.
probe() {
    # shellcheck disable=SC2016 # expands in the child
    env -u CARGO_TARGET_DIR -u GPY_AGENT_ENABLED TMPDIR="$TMP" bash -c \
        '. "$1"; eval "$2"' probe "$TMP/tree/scripts/ci-bench.sh" "$1" 2>&1
}

# shellcheck disable=SC2016 # the snippets expand in the probe
for call in 'prompt_command /x' 'prompt_loop_command /x 5'; do
    out="$(probe "$call"'; printf "\nSOCKET=%s\n" "$BENCH_SOCKET"')"
    socket="$(sed -n 's/^SOCKET=//p' <<<"$out")"
    if [[ -n "$socket" && "$out" == *"GPY_AGENT_SOCKET_PATH \"$socket\""* ]]; then
        pass "$call points Fish at the bench daemon"
    else
        fail "$call does not set the bench socket: $out"
    fi
done

for entries in 0 1; do
    served=no
    STUB_CACHE_ENTRIES="$entries" probe bench_daemon_served >/dev/null && served=yes
    expected=no
    [[ "$entries" == 0 ]] || expected=yes
    check "bench_daemon_served with cache_entries: $entries" "$expected" "$served"
done

# shellcheck disable=SC2016
labels="$(probe '
    run_latency() { printf "RUN %s=%s\n" "$1" "${GPY_AGENT_ENABLED-unset}"; }
    start_daemon() { :; }
    stop_daemon() { :; }
    daemon_pid() { :; }
    scenario_shell_prompts() { :; }
    load_budgets
    scenario_prompt_latency')"
check "agent unavailable runs with the agent disabled" "RUN agent unavailable=0" \
    "$(grep '^RUN agent unavailable=' <<<"$labels")"
check "the warm prompt keeps the agent enabled" "RUN warm prompt=unset" \
    "$(grep '^RUN warm prompt=' <<<"$labels")"

# shellcheck disable=SC2016
runtime="$(XDG_RUNTIME_DIR="$TMP/developer" probe '
    setup_sandbox >/dev/null
    printf "DIR=%s MODE=%s\n" "${XDG_RUNTIME_DIR#"$BENCH_TMP"/}" "$(ls -ld "$XDG_RUNTIME_DIR" | cut -c1-10)"')"
check "setup_sandbox replaces XDG_RUNTIME_DIR with a private one" "DIR=run MODE=drwx------" \
    "$(grep '^DIR=' <<<"$runtime")"

# The script-segment Bash driver raises `--cmd` once per simulated command, on
# the PS0 path (Bash 4.4+) and on the DEBUG-trap path (older Bash).
mkdir -p "$TMP/g/stub" "$TMP/g/home"
cat >"$TMP/g/stub/gpy" <<'EOF'
#!/bin/sh
while [ $# -gt 1 ]; do
    [ "$1" != --cmd ] || echo "$2" >>"$STUB_CMD_LOG"
    shift
done
echo '> '
EOF
chmod +x "$TMP/g/stub/gpy"
# shellcheck disable=SC2016
probe 'G_DIR="$TMPDIR/g"; g_write_bodies' >/dev/null
for shell in "$(probe find_bench_bash)" "$(probe find_bench_bash3)"; do
    [[ -n "$shell" ]] || continue
    rm -f "$TMP/g/cmd.log"
    env -i HOME="$TMP/g/home" PATH="$TMP/g/stub:$PATH" STUB_CMD_LOG="$TMP/g/cmd.log" \
        "$shell" --noprofile --norc "$TMP/g/body-2.bash" "$ROOT" "$TMP/g/home" 2 due >/dev/null 2>&1
    # shellcheck disable=SC2016
    version="$("$shell" -c 'echo "$BASH_VERSION"')"
    check "bash $version: --cmd rises with each simulated command" "0 1 2" \
        "$(tr '\n' ' ' <"$TMP/g/cmd.log" | sed 's/ $//')"
done

test_finish "ci-bench.sh measures its own agent"
