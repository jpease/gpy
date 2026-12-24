#!/usr/bin/env fish
# tests/fish/install_dev_verify_no_debug_log.test.fish
# SPDX-License-Identifier: GPL-3.0-or-later
#
# install-dev.fish's _verify_installation probes config hot-reload by
# starting the agent with a GPY_DEBUG_LOG. That log must live in a private
# temp dir, never a predictable /tmp/gpy-verify-<pid>.log (the agent reopens
# the path on every line, so rm -f cannot stop a long-lived daemon tracing
# into it), and the agent left running afterwards must start without
# GPY_DEBUG_LOG.
#
# A stub gpy-agent records "<subcommand> GPY_DEBUG_LOG=<value|<unset>>" per
# call, and like the real one refuses to start when disabled: the probe must
# not inherit the GPY_AGENT_ENABLED=0 the script exports. No real agent is
# started or stopped.

source (dirname (status --filename))/../lib/test_helpers.fish

set -l script_dir (dirname (status --filename))
set -l repo_root (cd "$script_dir/../.." && pwd)
cd "$repo_root"

set -l home_dir (mktemp -d)
mkdir -p "$home_dir/.local/bin"
printf '#!/bin/sh\nexit 0\n' >"$home_dir/.local/bin/gpy"
chmod +x "$home_dir/.local/bin/gpy"
set -l stub_dir (mktemp -d)
set -l fish_dir (path dirname (command -v fish))
set -l safe_path /usr/bin:/bin:$fish_dir
set -l calls "$stub_dir/calls"
set -l marker "$home_dir/marker"
touch "$calls"

printf '%s\n' \
    '#!/bin/sh' \
    'echo "$1 GPY_DEBUG_LOG=${GPY_DEBUG_LOG:-<unset>}" >> "'"$calls"'"' \
    'case "$1" in' \
    '--version) echo "gpy-agent 0.0.0" ;;' \
    'start) [ "$GPY_AGENT_ENABLED" = 0 ] || [ -n "$STUB_DISABLED_IN_CONFIG" ] && exit 6' \
    '  [ -n "$GPY_DEBUG_LOG" ] && echo "Config hot-reload enabled" >> "$GPY_DEBUG_LOG" ;;' \
    esac \
    'exit 0' >"$stub_dir/gpy-agent"
chmod +x "$stub_dir/gpy-agent"

mkdir -p "$home_dir/.local/share/gpy/fish/conf.d"
touch "$home_dir/.local/share/gpy/fish/conf.d/gpy_init.fish"
set -l driver "$home_dir/driver.fish"
printf '%s\n' \
    "cd '$repo_root'" \
    "set -gx PATH '$stub_dir' '$safe_path'" \
    "source install-dev.fish --files-only --allow-shadow >/dev/null 2>&1" \
    _verify_installation >$driver

touch "$marker"
# `find -newer` compares mtimes at one-second granularity on some
# filesystems; wait out the marker's second so a probe file created during
# the run is strictly newer.
sleep 1
set -l out (env -i HOME=$home_dir XDG_CONFIG_HOME="$home_dir/.config" XDG_DATA_HOME="$home_dir/.local/share" XDG_CACHE_HOME="$home_dir/.cache" \
    PATH="$stub_dir:$safe_path" fish --no-config $driver 2>&1)

set -l last_start (string match -e 'start ' <$calls)[-1]
if test "$last_start" = "start GPY_DEBUG_LOG=<unset>"
    pass "the last agent start carries no GPY_DEBUG_LOG"
else
    fail "last start was '$last_start' (calls: "(string join '; ' <$calls)")"
end

if string match -q '*Config hot-reload: ENABLED*' -- $out
    pass "hot-reload verification line still prints"
else
    fail "no 'Config hot-reload: ENABLED' in: $out"
end

# agent.enabled = false in the config: the start exits 6.
set -l disabled (env -i HOME=$home_dir XDG_CONFIG_HOME="$home_dir/.config" XDG_DATA_HOME="$home_dir/.local/share" XDG_CACHE_HOME="$home_dir/.cache" \
    STUB_DISABLED_IN_CONFIG=1 PATH="$stub_dir:$safe_path" fish --no-config $driver 2>&1)
if string match -q '*disabled in the config*' -- $disabled; and not string match -q '*may not have started*' -- $disabled
    pass "a config-disabled agent is reported as such"
else
    fail "config-disabled agent: $disabled"
end

set -l stale (find /tmp -maxdepth 1 -name 'gpy-verify-*' -newer "$marker" 2>/dev/null)
if test -z "$stale"
    pass "no /tmp/gpy-verify-* file created"
else
    fail "stray probe file: $stale"
    rm -f $stale
end

rm -rf "$home_dir" "$stub_dir"

test_finish "install-dev.fish's _verify_installation leaves no GPY_DEBUG_LOG on the running agent"
