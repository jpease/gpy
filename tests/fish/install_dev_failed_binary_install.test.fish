#!/usr/bin/env fish
# tests/fish/install_dev_failed_binary_install.test.fish
# SPDX-License-Identifier: GPL-3.0-or-later
#
# install-dev.fish exits non-zero, with no success line, when it cannot write a
# binary or `gpy setup` leaves no Fish files.
#
# Runs the real script against a sandboxed HOME and XDG_*, with stub binaries as
# the release build and a PATH that holds no gpy-agent.

source (dirname (status --filename))/../lib/test_helpers.fish

set -l repo_root (cd (dirname (status --filename))/../.. && pwd)
cd "$repo_root"

set -l safe_path (mktemp -d)
for tool in fish mkdir cp cmp rm readlink grep date mv ln cat install chmod touch
    set -l executable (command -s $tool)
    if test -z "$executable"
        fail "sandbox: required tool $tool is unavailable"
        rm -rf "$safe_path"
        exit 1
    end
    ln -s "$executable" "$safe_path/$tool"
end

set -l sandbox (mktemp -d)
function __gpy_cleanup_sandbox --on-event fish_exit --inherit-variable safe_path --inherit-variable sandbox
    chmod -R u+w "$sandbox"
    rm -rf "$sandbox" "$safe_path"
end

# The release build: `gpy setup` installs the init file unless told not to.
mkdir -p "$sandbox/target/release"
printf '%s\n' '#!/bin/sh' \
    '[ -n "$STUB_NO_FISH_FILES" ] && exit 0' \
    'mkdir -p "$XDG_DATA_HOME/gpy/fish/conf.d"' \
    'touch "$XDG_DATA_HOME/gpy/fish/conf.d/gpy_init.fish"' >"$sandbox/target/release/gpy"
printf '#!/bin/sh\necho "gpy-agent new"\n' >"$sandbox/target/release/gpy-agent"
chmod +x "$sandbox/target/release/gpy" "$sandbox/target/release/gpy-agent"

# run_install NAME [ENV...]: install into $sandbox/NAME; sets `out` and `rc`.
function run_install --no-scope-shadowing --argument-names name
    set -l home "$sandbox/$name"
    set out (env HOME=$home XDG_CONFIG_HOME="$home/.config" XDG_DATA_HOME="$home/.local/share" \
        XDG_CACHE_HOME="$home/.cache" CARGO_TARGET_DIR="$sandbox/target" PATH=$safe_path $argv[2..] \
        fish --no-config install-dev.fish --no-build --allow-shadow 2>&1 | string collect)
    set rc $pipestatus[1]
end

set -l out
set -l rc

run_install writable
if test $rc -eq 0; and test (string match -r -a 'ok: installed' -- $out | count) -eq 2
    pass "a writable install directory gets both binaries"
else
    fail "install into a writable directory exited $rc: $out"
end

run_install no-fish-files STUB_NO_FISH_FILES=1
if test $rc -ne 0; and string match -q '*Fish files not found*' -- $out
    and not string match -q '*installation complete*' -- $out
    pass "missing Fish files after setup fail the install"
else
    fail "install with no Fish files exited $rc: $out"
end

if test (id -u) -eq 0
    test_skip "root writes into a mode 0555 directory"
end
set -l bin "$sandbox/readonly/.local/bin"
mkdir -p $bin
printf 'old\n' >$bin/gpy
printf 'old\n' >$bin/gpy-agent
chmod 555 $bin
run_install readonly
if test $rc -ne 0; and string match -q '*error: could not install*' -- $out
    pass "a failed copy exits non-zero and names the binary"
else
    fail "a failed copy exited $rc: $out"
end
if string match -q '*ok: installed*' -- $out; or string match -q '*installation complete*' -- $out
    fail "a failed copy reported success: $out"
else
    pass "a failed copy prints no success line"
end
if test (cat $bin/gpy) = old; and test (cat $bin/gpy-agent) = old
    pass "the old binaries are unchanged"
else
    fail "a failed install changed the old binaries"
end

test_finish "install-dev.fish reports a failed install as a failure"
