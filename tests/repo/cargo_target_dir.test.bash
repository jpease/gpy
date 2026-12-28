#!/usr/bin/env bash
# tests/repo/cargo_target_dir.test.bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# With CARGO_TARGET_DIR set, cargo builds there, so prompt-footprint.sh,
# build-release-binaries.sh and ci-bench.sh read there too, never a file an
# older build left in gpy-agent/target. A stub cargo stands in for the real one.

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
# shellcheck source=tests/lib/shell_e2e.sh
. "$ROOT/tests/lib/shell_e2e.sh"

test_require_command jq

TMP="$(cd "$(mktemp -d)" && pwd -P)"
trap 'rm -rf "$TMP"' EXIT
tree="$TMP/tree"
mkdir -p "$tree/scripts/lib" "$tree/benchmarks" "$tree/.github/workflows" \
    "$tree/gpy-agent/target/release" "$TMP/stub" "$TMP/tools"
cp "$ROOT/scripts/prompt-footprint.sh" "$ROOT/scripts/build-release-binaries.sh" \
    "$ROOT/scripts/check-macos-dylibs.sh" "$ROOT/scripts/check-binary-paths.sh" "$tree/scripts/"
sed '$d' "$ROOT/scripts/ci-bench.sh" >"$tree/scripts/ci-bench.sh"
cp "$ROOT/scripts/lib/bench-common.sh" "$tree/scripts/lib/"
cp "$ROOT/benchmarks/perf-budgets.json" "$tree/benchmarks/"
cp "$ROOT/.github/workflows/release.yml" "$tree/.github/workflows/"

# The decoys: what an older build left in the default target directory.
for dir in release aarch64-apple-darwin/release-dist x86_64-apple-darwin/release-dist; do
    mkdir -p "$tree/gpy-agent/target/$dir"
    for bin in gpy gpy-agent; do
        printf '#!/bin/sh\necho stale\n' >"$tree/gpy-agent/target/$dir/$bin"
        chmod +x "$tree/gpy-agent/target/$dir/$bin"
    done
done
decoy_size="$(wc -c <"$tree/gpy-agent/target/release/gpy" | tr -d ' ')"
fresh_size=50000000

# Writes where cargo would: a 50 MB (sparse) release gpy, over the size budget,
# and fresh release-dist scripts.
cat >"$TMP/stub/cargo" <<'EOF'
#!/bin/sh
target="${CARGO_TARGET_DIR:-target}"
for last in "$@"; do :; done
case "$*" in
*release-dist*apple-darwin*)
    dir="$target/$last/release-dist"
    mkdir -p "$dir"
    for bin in gpy gpy-agent; do printf '#!/bin/sh\necho fresh\n' >"$dir/$bin"; done
    ;;
*release-dist*) exit 1 ;;
*)
    mkdir -p "$target/release"
    dd if=/dev/zero of="$target/release/gpy" bs=1 count=0 seek=50000000 2>/dev/null
    chmod +x "$target/release/gpy"
    ;;
esac
EOF
printf '#!/bin/sh\necho aarch64-apple-darwin\necho x86_64-apple-darwin\n' >"$TMP/stub/rustup"
# shellcheck disable=SC2016 # expands in the stub
printf '#!/bin/sh\necho "$2:"\n' >"$TMP/stub/otool"
chmod +x "$TMP/stub/"*

# Only what the footprint script needs, so no valgrind is found anywhere.
for tool in bash sh jq awk wc tr dirname basename mktemp uname rm mkdir dd chmod; do
    ln -s "$(type -P "$tool")" "$TMP/tools/$tool"
done

# footprint CARGO_TARGET_DIR [ARGS...]: the measured "Release binary bytes".
footprint() {
    local target="$1"
    shift
    env -u CI CARGO_TARGET_DIR="$target" PATH="$TMP/stub:$TMP/tools" TMPDIR="$TMP" \
        bash "$tree/scripts/prompt-footprint.sh" "$@" 2>&1 |
        awk -F'|' '/Release binary bytes/ { gsub(/ /, "", $3); print $3 }'
}

check "footprint, CARGO_TARGET_DIR unset or empty, measures gpy-agent/target" "$fresh_size" "$(footprint "")"
# The build above wrote over the decoy; put it back.
printf '#!/bin/sh\necho stale\n' >"$tree/gpy-agent/target/release/gpy"
check "footprint follows an absolute CARGO_TARGET_DIR" "$fresh_size" "$(footprint "$TMP/abs target")"
check "footprint follows a relative CARGO_TARGET_DIR" "$fresh_size" "$(footprint rel-target)"
check "footprint --binary measures that file" "$decoy_size" \
    "$(footprint "$TMP/abs target" --binary "$tree/gpy-agent/target/release/gpy")"

# shellcheck disable=SC2016 # expands in the child
lib='PROJECT_ROOT=/p; . "$1"; bench_target_dir /a'
for case in ':/a/target' '/x:/x' 'rel:/a/rel'; do
    check "bench_target_dir with CARGO_TARGET_DIR='${case%%:*}'" "${case#*:}" \
        "$(CARGO_TARGET_DIR="${case%%:*}" bash -c "$lib" lib "$tree/scripts/lib/bench-common.sh")"
done
# shellcheck disable=SC2016
check "bench_target_dir with CARGO_TARGET_DIR unset" /a/target \
    "$(env -u CARGO_TARGET_DIR bash -c "$lib" lib "$tree/scripts/lib/bench-common.sh")"

# ci-bench.sh, sourced: the daemon it starts and the gpy its prompts find.
# shellcheck disable=SC2016
paths="$(CARGO_TARGET_DIR="$TMP/abs target" TMPDIR="$TMP" bash -c '. "$1"
    echo "AGENT=$AGENT_BIN"
    echo "FISH=$(prompt_setup /x)"
    echo "SHELL=$(bench_shell_command true bash)"' probe "$tree/scripts/ci-bench.sh" 2>&1)"
check "ci-bench starts the freshly built agent" "AGENT=$TMP/abs target/release/gpy-agent" \
    "$(grep '^AGENT=' <<<"$paths")"
if [[ "$paths" == *"FISH=set -gx PATH \"$TMP/abs target/release\" \$PATH;"* &&
    "$paths" == *"SHELL=env PATH=$(printf '%q' "$TMP/abs target/release:$PATH") "* ]]; then
    pass "ci-bench's Fish, Bash and Zsh prompts find the freshly built gpy"
else
    fail "ci-bench prompts do not use CARGO_TARGET_DIR: $paths"
fi

if [[ "$(uname -s)" == Darwin ]]; then
    for target in "$TMP/release target" rel-target ""; do
        env CARGO_TARGET_DIR="$target" PATH="$TMP/stub:$PATH" \
            bash "$tree/scripts/build-release-binaries.sh" >"$TMP/build.log" 2>&1
        arch=aarch64
        [[ "$(uname -m)" == arm64 ]] || arch=x86_64
        for name in "gpy-macos-$arch" "gpy-agent-macos-$arch"; do
            check "build-release-binaries copies the built $name (CARGO_TARGET_DIR='$target')" fresh \
                "$(sh "$tree/bin/$name" 2>&1)"
            rm -f "$tree/bin/$name"
        done
    done
else
    # Not a skip, which fails under CI: the script builds on macOS only.
    echo "NOTE: build-release-binaries.sh is checked on macOS"
fi

test_finish "scripts read what cargo built"
