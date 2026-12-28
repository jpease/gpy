#!/usr/bin/env bash
# tests/repo/binary_paths.test.bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# scripts/check-binary-paths.sh rejects a binary holding a home directory
# path of any release platform, and one that is not there; the release profile
# trims paths, and the workflows run the check on what they ship.

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
# shellcheck source=tests/lib/shell_e2e.sh
. "$ROOT/tests/lib/shell_e2e.sh"

CHECK="$ROOT/scripts/check-binary-paths.sh"
T="$(mktemp -d "${TMPDIR:-/tmp}/gpy-paths.XXXXXX")"
trap 'rm -rf "$T"' EXIT

verdict() { "$CHECK" "$@" >/dev/null 2>&1; echo $?; }

printf 'x\0/cargo/registry/25cd/regex/src/lib.rs\0/rustc/ab/library/core\0' >"$T/clean"
check "trimmed paths pass" 0 "$(verdict "$T/clean")"
n=0
for path in /Users/runner/.cargo/registry/a.rs /home/me/src/a.rs 'C:\Users\me\.cargo\a.rs'; do
    n=$((n + 1))
    printf 'x\0%s\0y' "$path" >"$T/bad$n"
    check "$path is rejected" 1 "$(verdict "$T/bad$n")"
    check "$path is rejected after a clean binary" 1 "$(verdict "$T/clean" "$T/bad$n")"
done
check "a missing binary is a failure" 1 "$(verdict "$T/absent")"
: >"$T/empty"
check "an empty binary is a failure" 1 "$(verdict "$T/empty")"
check "no binary at all is a failure" 2 "$(verdict)"

check "the release profile trims paths" 1 \
    "$(sed -n '/^\[profile.release\]/,/^\[/p' "$ROOT/gpy-agent/Cargo.toml" | grep -c '^trim-paths = "object"')"
for workflow in gate-legs release; do
    grep -q 'check-binary-paths.sh' "$ROOT/.github/workflows/$workflow.yml" ||
        fail "$workflow.yml never runs check-binary-paths.sh"
done

test_finish "binary paths"
