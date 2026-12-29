#!/usr/bin/env bash
# scripts/check-binary-paths.sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Fail when a binary holds a path below a home directory: panic locations and
# debug info name the sources by their path on the building machine, so a
# build from source would carry the user name of whoever built it.
# `trim-paths` in gpy-agent/Cargo.toml's release profile removes them.
#
#   scripts/check-binary-paths.sh gpy-agent/target/release-dist/gpy...
#
# Not on a machine whose `rustc-wrapper` rewrites paths itself (some build
# caches do): there the check passes with or without the setting.

set -euo pipefail

[[ $# -ge 1 ]] || {
    echo "usage: $0 <binary>..." >&2
    exit 2
}

found=0
for binary in "$@"; do
    [[ -s "$binary" ]] || {
        echo "Error: no such binary, or an empty one: $binary" >&2
        exit 1
    }
    status=0
    paths="$(LC_ALL=C grep -aoE '(/Users/|/home/|[A-Za-z]:[\\/]+Users[\\/]+)[A-Za-z0-9_.-]+[\\/][A-Za-z0-9_./\\-]*' "$binary")" || status=$?
    case "$status" in
        0)
            found=1
            echo "Error: $binary holds $(wc -l <<<"$paths" | tr -d ' ') paths below a home directory, such as:" >&2
            sort -u <<<"$paths" | sed -n '1,3s/^/  /p' >&2
            ;;
        1) echo "ok: $binary holds no path below a home directory" ;;
        *)
            echo "Error: could not read $binary" >&2
            exit 1
            ;;
    esac
done
exit "$found"
