#!/usr/bin/env fish
# SPDX-License-Identifier: GPL-3.0-or-later
# E2E Test: CI state in an idle Fish prompt (#236), with a fake `gh`
#
# Nothing in the repository changes when CI finishes, so only the agent's own
# poll can tell. This drives a real `fish -i` on a pseudo-terminal against a
# real agent and asserts, with no keystroke sent, that the running icon
# appears and then becomes the passed icon within the 20 s poll of a running
# commit.
#
# Skips (via test_skip) when python3 is missing: exit 0 locally, exit 1 under CI.
#
# Expected runtime: ~30 seconds

source (dirname (status -f))/../lib/test_helpers.fish

set -g __pty $__gpy_root/tests/lib/pty_session.py

# The fake prints whatever ci-reply holds.
function ci_reports --argument-names state
    printf '{"data":{"repository":{"object":{"statusCheckRollup":{"contexts":{"checkRunCountsByState":[{"state":"%s","count":1}],"statusContextCountsByState":[]}}}}}}' $state >$__gpy_test_tmp_dir/ci-reply.new
    mv $__gpy_test_tmp_dir/ci-reply.new $__gpy_test_tmp_dir/ci-reply
end

# Predicate for poll_until: the session's transcript contains $needle.
function __session_shows --argument-names dir needle
    string match -q "*$needle*" -- (cat $dir/transcript | string collect)
end

function test_ci_state_repaint
    print_test_header "E2E Test: CI state repaints an idle prompt"
    init_test_env
    set -gx XDG_CACHE_HOME $__gpy_test_tmp_dir/cache
    mkdir -p $XDG_CACHE_HOME $XDG_CONFIG_HOME/gpy $__gpy_test_tmp_dir/fake-bin
    printf '%s\n' '[ui]' 'theme = "text"' 'enabled_segments = ["directory", "git"]' \
        '[git]' 'ci_enabled = true' >$XDG_CONFIG_HOME/gpy/config.toml

    printf '#!/bin/sh\n[ "$1" = auth ] && exit 0\ncat "%s"\n' $__gpy_test_tmp_dir/ci-reply >$__gpy_test_tmp_dir/fake-bin/gh
    chmod +x $__gpy_test_tmp_dir/fake-bin/gh
    set -gx PATH $__gpy_test_tmp_dir/fake-bin $PATH
    ci_reports QUEUED

    set -l repo $__gpy_test_tmp_dir/repo
    mkdir -p $repo
    git -C $repo init -q -b main
    git -C $repo config core.fsmonitor false
    git -C $repo -c user.name=Test -c user.email=test@example.com -c commit.gpgsign=false \
        commit -q --allow-empty -m init
    git -C $repo remote add origin https://github.com/owner/name.git

    if not start_test_agent
        fail "Agent Start" "gpy-agent failed to start"
        cleanup_test_files
        return 1
    end

    set -l session $__gpy_test_tmp_dir/session
    env GPY_E2E_ROOT=$__gpy_root GPY_E2E_CWD=$repo \
        python3 $__pty start $session -- fish --no-config -i -C '
        source $GPY_E2E_ROOT/fish/conf.d/gpy_init.fish
        source $GPY_E2E_ROOT/fish/functions/fish_prompt.fish
        cd $GPY_E2E_CWD
    '

    set -l failed 0
    if poll_until 15 __session_shows $session '●'
        pass "the idle prompt shows the running icon"
        ci_reports SUCCESS
        if poll_until 40 __session_shows $session '✓'
            pass "Running to Passed repainted the idle prompt, no keystroke sent"
        else
            fail "Running to Passed repainted the idle prompt" "no passed icon within 40 s"
            set failed 1
        end
    else
        fail "the idle prompt shows the running icon" "none within 15 s"
        set failed 1
    end
    test $failed -eq 1; and tail -c 1500 $session/transcript

    python3 $__pty stop $session >/dev/null 2>&1
    cleanup_test_files
    return $failed
end

if not command -q python3
    test_skip "python3 is missing"
end

test_ci_state_repaint; or exit 1
test_finish "CI state repaint"
