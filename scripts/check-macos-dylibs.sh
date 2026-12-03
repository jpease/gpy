#!/usr/bin/env bash
# scripts/check-macos-dylibs.sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Fail unless a macOS binary links only libSystem. dyld loads every linked
# framework at exec, used or not: IOKit and CoreFoundation alone cost `gpy`
# about 0.8 ms of every start (`gpy --version` 3.6 -> 2.9 ms, `gpy prompt`
# 4.3 -> 3.5 ms), which each prompt and tab completion pays. `gpy` is meant to
# link none (`-dead_strip_dylibs` in .cargo/config.toml, fat LTO in the
# release-dist profile); `gpy-agent` keeps the frameworks its watcher uses and
# is not checked. A dependency that names a framework `gpy` calls (sysinfo's
# default features did) brings it back, which only this check sees.
#
#   scripts/check-macos-dylibs.sh gpy-agent/target/release-dist/gpy
#
# Only meaningful on a build with fat LTO (release-dist); a dev build keeps
# dead references and always fails.

set -euo pipefail

[[ $# -eq 1 ]] || {
    echo "usage: $0 <binary>" >&2
    exit 2
}
binary="$1"
[[ -f "$binary" ]] || {
    echo "Error: no such binary: $binary" >&2
    exit 1
}
command -v otool >/dev/null 2>&1 || {
    echo "Error: otool not found (macOS only)" >&2
    exit 1
}

libs="$(otool -L "$binary")" || {
    echo "Error: otool -L failed on $binary" >&2
    exit 1
}

# Drop the header line (the binary's own path), then keep what is not libSystem.
extra="$(printf '%s\n' "$libs" | tail -n +2 | awk '{print $1}' | grep -vx '/usr/lib/libSystem.B.dylib' || true)"
if [[ -n "$extra" ]]; then
    echo "Error: $binary links more than libSystem; dyld loads these at every start:" >&2
    printf '%s\n' "$extra" | sed 's/^/  /' >&2
    exit 1
fi
echo "ok: $binary links only libSystem"
