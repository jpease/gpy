#!/usr/bin/env bash
# tests/repo/gates_fail_when_empty.test.bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# A gate that found nothing to test, check or compare fails: quality-check.sh,
# test-fish.sh behind it and perf-canary.sh --mode strict. Each runs in a copy of
# scripts/ with stub cargo and rustc, so nothing is built.

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
# shellcheck source=tests/lib/shell_e2e.sh
. "$ROOT/tests/lib/shell_e2e.sh"

test_require_command git
test_require_command fish
test_require_command zsh

TMP="$(cd "$(mktemp -d)" && pwd -P)"
trap 'rm -rf "$TMP"' EXIT
tree="$TMP/tree"
mkdir -p "$tree/gpy-agent/target/debug" "$TMP/stub"
cp -R "$ROOT/scripts" "$tree/"
cp "$ROOT/gpy-agent/rust-toolchain.toml" "$tree/gpy-agent/"
printf '#!/bin/sh\n' >"$tree/gpy-agent/target/debug/gpy-agent"

version="$(sed -n 's/^channel *= *"\(.*\)".*/\1/p' "$ROOT/gpy-agent/rust-toolchain.toml")"
printf '#!/bin/sh\necho "rustc %s (stub)"\n' "$version" >"$TMP/stub/rustc"
# `cargo bench` exits STUB_BENCH_STATUS and prints no result.
# shellcheck disable=SC2016 # expands in the stub
printf '#!/bin/sh\n[ "$1" != bench ] || exit "${STUB_BENCH_STATUS:-0}"\n' >"$TMP/stub/cargo"
chmod +x "$TMP/stub/"* "$tree/gpy-agent/target/debug/gpy-agent"

export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_SYSTEM=/dev/null
export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@t GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@t
git init -q "$tree"

# in_tree CMD...: run CMD in the copy; sets `out` and `rc`.
in_tree() {
    out="$(cd "$tree" && env -u CARGO_TARGET_DIR TMPDIR="$TMP" CI=true GPY_GATE_STRICT=1 \
        PATH="$TMP/stub:$PATH" "$@" 2>&1)"
    rc=$?
}

# fails LABEL TEXT CMD...: CMD exits 1 and its output says TEXT.
fails() {
    local label="$1" text="$2"
    shift 2
    in_tree "$@"
    if [[ "$rc" -eq 1 && "$out" == *"$text"* ]]; then
        pass "$label"
    else
        fail "$label: rc=$rc: $out"
    fi
}

# succeeds LABEL CMD...
succeeds() {
    local label="$1"
    shift
    in_tree "$@"
    if [[ "$rc" -eq 0 ]]; then
        pass "$label"
    else
        fail "$label: rc=$rc: $out"
    fi
}

gate=./scripts/quality-check.sh
canary=./scripts/perf-canary.sh

for suite in 'repo:Repo:tests/repo/*.test.bash' 'bash:Bash:tests/bash/*.test.bash' \
    'zsh:Zsh:tests/zsh/*.test.zsh' 'fish:Fish:tests/fish/*.test.fish'; do
    IFS=: read -r part label pattern <<<"$suite"
    fails "an empty $label suite fails the gate" "no test file matches $pattern" "$gate" --shell-only "$part"
done
fails "a part list naming no part fails" "checks,repo,fish,bash1,bash2,zsh" "$gate" --shell-only ,
fails "a tree without .fish files fails the Fish lint" "found no .fish files" "$gate" --fish-only
in_tree "$gate" --fish-only
check "the syntax and the formatting check each say so" 2 "$(grep -c 'found no .fish files' <<<"$out")"
fails "a strict canary with a missing base fails" "base ref 'no-such-ref' not found; nothing was compared" \
    "$canary" --mode strict --base no-such-ref
succeeds "a warn canary with a missing base passes" "$canary" --mode warn --base no-such-ref

git -C "$tree" add -A
git -C "$tree" commit -qm no-canary
no_canary="$(git -C "$tree" rev-parse HEAD)"
mkdir -p "$tree/gpy-agent/benches"
: >"$tree/gpy-agent/benches/perf_canary_bench.rs"
git -C "$tree" add -A
git -C "$tree" commit -qm canary
with_canary="$(git -C "$tree" rev-parse HEAD)"
git -C "$tree" commit -qm head --allow-empty

fails "a strict canary with a base that has no canary fails" "nothing was compared" \
    "$canary" --mode strict --base "$no_canary"
fails "a strict canary whose baseline benchmark fails does" "baseline canary bench failed; nothing was compared" \
    env STUB_BENCH_STATUS=1 "$canary" --mode strict --base "$with_canary"
fails "a strict canary that cannot read a result fails" \
    "cannot read the result of canary_ipc_roundtrip canary_git_status_cold; nothing was compared" \
    "$canary" --mode strict --base "$with_canary"
for base in "$no_canary" "$with_canary"; do
    succeeds "a warn canary that compares nothing passes" "$canary" --mode warn --base "$base"
done
succeeds "a strict canary at the base passes" "$canary" --mode strict --base HEAD

mkdir -p "$tree/tests/repo" "$tree/tests/bash" "$tree/tests/zsh" "$tree/tests/fish"
printf 'exit 0\n' >"$tree/tests/repo/a.test.bash"
printf 'exit 0\n' >"$tree/tests/bash/a.test.bash"
printf 'exit 0\n' >"$tree/tests/zsh/a.test.zsh"
printf 'true\n' >"$tree/tests/fish/a.test.fish"
succeeds "one passing file per suite passes the gate" "$gate" --shell-only repo,bash1,zsh,fish
succeeds "a shard that got none of a suite's files passes" "$gate" --shell-only bash2

test_finish "gates fail when they found nothing to check"
