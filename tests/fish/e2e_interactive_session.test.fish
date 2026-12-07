#!/usr/bin/env fish
# SPDX-License-Identifier: GPL-3.0-or-later
# E2E Test: real interactive Fish sessions repaint by themselves
#
# The product's defining behaviour is that the prompt updates with no
# keystroke when the repository changes: watcher -> SIGURG ->
# __gpy_on_doorbell -> __gpy_repaint_trigger -> `commandline -f
# force-repaint` -> fish_prompt -> `gpy prompt fish`. `commandline -f
# force-repaint` is a no-op outside interactive mode, so every `fish -c`
# based test only ever counted a signal. These scenarios drive a real `fish
# -i` on a pseudo-terminal
# (tests/lib/pty_session.py), loading fish/conf.d/gpy_init.fish and
# fish/functions/fish_prompt.fish, against a real agent and real repository and
# read what the terminal would show:
#
#   1. idle repaint: a tracked-file edit made from outside the shell yields a
#      new prompt render carrying the dirty marker, then `touch` yields the
#      untracked marker, then `exit` unregisters the client;
#   2. two shells, one agent: a commit typed in shell A repaints shell B, the
#      agent reports two registered clients, and both renders agree;
#   3. config reload on a Fish client: a config.toml edit (theme switch, a new
#      segment, icons off) repaints with the new theme and segments with no
#      keypress (.reload flag + SIGURG doorbell);
#   4. `exec fish` survives agent notifications: the exec'd shell keeps
#      the registered PID and receives the agent's ring before it has
#      installed any handler; it must stay alive and answer a command;
#   5. idle-to-idle repaint across subdirectories: two idle sessions, one in
#      the repo root and one in a subdirectory, both repaint on outside
#      changes (edit, untracked file, commit, new branch, and a config.toml
#      rewrite picked up by the watcher with no `config reload`).
#
# All waits are bounded polls on the transcript; the transcript tail is
# printed on failure. Skips (via test_skip) when python3 is missing: exit 0
# locally, exit 1 under CI.
#
# Expected runtime: ~30 seconds

source (dirname (status -f))/../lib/test_helpers.fish

# The git branch glyph (U+E0A0), built from bytes so no editor or transport
# can silently drop the private-use character from this file.
set -g BRANCH_GLYPH (printf '\xee\x82\xa0')

set -g __pty $__gpy_root/tests/lib/pty_session.py
set -g __sessions

# Every terminal escape (SGR, cursor movement, mode toggles, OSC titles) and
# the default theme's powerline chevrons (U+E0B0..U+E0BF), so comparisons
# see the text a person reads.
function strip_escapes
    cat | string replace -ra "[\x{e0b0}-\x{e0bf}]" '' | string replace -ra '\e\][^\a\e]*(\a|\e\\\\)' '' | string replace -ra '\eP[^\e]*\e\\\\' '' | string replace -ra '\e\[[0-9;?>=<]*[A-Za-z]' '' | string replace -ra '\e[()=>][A-Za-z0-9]?' '' | string replace -a \r ''
end

# Transcript bytes written after $offset, escapes stripped.
function transcript_after --argument-names dir offset
    # The driver's offsets are bytes (`string sub` counts characters), so
    # take the byte tail with tail(1).
    tail -c +(math $offset + 1) $dir/transcript | strip_escapes | string collect
end

function session_start --argument-names name cwd
    set -l dir $__gpy_test_tmp_dir/session-$name
    # The init command is constant code; the paths reach it through the
    # environment (a checkout path may contain spaces or quotes).
    env GPY_E2E_ROOT=$__gpy_root GPY_E2E_CWD=$cwd GPY_E2E_GATE=$__gpy_test_tmp_dir/exec-gate \
        python3 $__pty start $dir -- fish --no-config -i -C '
        source $GPY_E2E_ROOT/fish/conf.d/gpy_init.fish
        source $GPY_E2E_ROOT/fish/functions/fish_prompt.fish
        cd $GPY_E2E_CWD
    '
    set -ga __sessions $dir
    echo $dir
end

function session_send --argument-names dir text
    python3 $__pty send $dir "$text"
end

function session_size --argument-names dir
    python3 $__pty size $dir
end

# Predicate for poll_until: the transcript after $offset contains $needle as
# literal text (escaped, so a `?` or `*` in the needle is not a glob).
function __session_has --argument-names dir needle offset
    string match -qr -- (string escape --style=regex -- $needle) (transcript_after $dir $offset)
end

# Wait until the transcript after $offset contains $needle (plain text,
# escapes stripped). Returns 0 and echoes the new transcript size on success.
function session_wait --argument-names dir needle timeout offset
    if poll_until $timeout __session_has $dir $needle $offset
        session_size $dir
        return 0
    end
    echo "--- transcript tail ($dir) ---" >&2
    tail -c 1500 $dir/transcript | strip_escapes >&2
    echo >&2
    return 1
end

# Whether the raw transcript after $offset carries any powerline chevron
# (U+E0B0..U+E0BF): the default theme's signature, absent from `text`.
function transcript_has_chevrons --argument-names dir offset
    tail -c +(math $offset + 1) $dir/transcript | cat | string match -qr "[\x{e0b0}-\x{e0bf}]"
end

# The most recent prompt segment line (the line carrying the branch name)
# in a session's transcript, trimmed.
function latest_segment_line --argument-names dir
    transcript_after $dir 0 | string split \n | string match -e ' main' | tail -1 | string trim
end

function session_stop_all
    for dir in $__sessions
        python3 $__pty stop $dir >/dev/null 2>&1
    end
    set -g __sessions
end

# Call after sending `exit` to every session: the agent must drop them all.
# A client left behind fails the scenario that left it (it would otherwise
# surface as a wrong count in a later one). The pty driver writes `exit` once
# the shell is gone, which tells a lost unregister from a shell still running.
function expect_no_clients --argument-names scenario
    poll_until 5 __clients_are 0; and return 0
    fail "$scenario: exit unregistered every session" "still "(registered_clients)" client(s)"
    for dir in $__sessions
        if test -e $dir/exit
            echo "--- "(path basename $dir)": the shell exited"
        else
            echo "--- "(path basename $dir)": the shell is still running; transcript tail:"
            transcript_after $dir 0 | tail -5
        end
    end
    echo "--- agent log, client lines:"
    string match -- '*[client]*' <$GPY_DEBUG_LOG | tail -12
end

function registered_clients
    gpy-agent status 2>/dev/null | string match -r 'registered_clients: (\d+)' | tail -1
end

function __clients_are --argument-names n
    test (registered_clients) = $n
end

# Write the config and, with the agent up, have it reload synchronously:
# `gpy-agent config reload` answers once the agent has applied the config.
# The reload is what a running agent does on its own after the watcher's
# debounce; asking for it directly keeps the test deterministic without
# changing what the shells then see.
function write_config
    mkdir -p $XDG_CONFIG_HOME/gpy
    printf '%s\n' '[ui]' $argv >$XDG_CONFIG_HOME/gpy/config.toml
    if test -S "$GPY_AGENT_SOCKET_PATH"
        gpy-agent config reload >/dev/null 2>&1
    end
end

function setup_repo
    set -l repo $__gpy_test_tmp_dir/repo
    mkdir -p $repo
    git -C $repo init -q -b main
    git -C $repo config user.email test@example.com
    git -C $repo config user.name Test
    git -C $repo config core.fsmonitor false
    # Commits typed into a pty must never block on the developer's own
    # signing or hook setup.
    git -C $repo config commit.gpgsign false
    git -C $repo config core.hooksPath /dev/null
    echo hello >$repo/tracked.txt
    git -C $repo add tracked.txt
    git -C $repo commit -qm init
    echo $repo
end

function scenario_idle_repaint --argument-names repo
    print_test_header "Scenario 1: idle repaint on a working-tree edit"

    set -l a (session_start a $repo)
    set -l off (session_wait $a "❯" 10 0)
    if test -z "$off"
        fail "first prompt rendered" "no prompt character within 10 s"
        return 1
    end
    pass "first prompt rendered"
    set -l first (transcript_after $a 0)
    if string match -q "*$BRANCH_GLYPH main*" -- "$first"; and string match -q "* repo *" -- "$first"
        pass "first prompt shows the branch (with its glyph) and the directory"
    else
        fail "first prompt shows the branch (with its glyph) and the directory" "$first"
    end

    if not poll_until 5 __clients_are 1
        fail "session registered with the agent" (registered_clients)
        return 1
    end
    pass "session registered with the agent"
    # No keystroke from here on: the edit comes from this test process.
    echo dirty >>$repo/tracked.txt
    set -l off2 (session_wait $a "✱1" 5 $off)
    if test -n "$off2"
        pass "prompt repainted with the dirty marker, no keystroke sent"
    else
        fail "prompt repainted with the dirty marker, no keystroke sent" "no ✱1 render within 5 s"
        return 1
    end

    session_send $a 'touch untracked.txt\r'
    set -l off3 (session_wait $a "?1" 5 $off2)
    if test -n "$off3"
        pass "next prompt after touch shows the untracked marker"
    else
        fail "next prompt after touch shows the untracked marker" "no ?1 render within 5 s"
    end

    session_send $a 'exit\r'
    if poll_until 5 __clients_are 0
        pass "exit unregisters the client"
    else
        fail "exit unregisters the client" "still (registered_clients) clients"
    end
    session_stop_all
    return 0
end

function scenario_two_shells --argument-names repo
    print_test_header "Scenario 2: two shells, one agent"

    set -l a (session_start a $repo)
    set -l b (session_start b $repo)
    set -l off_a (session_wait $a "❯" 10 0)
    set -l off_b (session_wait $b "❯" 10 0)
    if test -z "$off_a" -o -z "$off_b"
        fail "both sessions rendered a prompt"
        return 1
    end
    pass "both sessions rendered a prompt"
    if poll_until 5 __clients_are 2
        pass "agent reports two registered clients"
    else
        fail "agent reports two registered clients" (registered_clients)
    end

    # The tree is dirty from scenario 1; commit it from shell A only. A's
    # own next prompt is the clean render; B typed nothing and must repaint
    # to the same clean state within 5 s of A's prompt.
    session_send $a 'git add -A; git commit -qm x\r'
    function __a_clean --inherit-variable a
        string match -qr 'main\s*$' -- (latest_segment_line $a)
    end
    if not poll_until 10 __a_clean
        fail "shell A renders a clean prompt after its commit" (latest_segment_line $a)
        return 1
    end
    pass "shell A renders a clean prompt after its commit"
    function __b_clean --inherit-variable b
        string match -qr 'main\s*$' -- (latest_segment_line $b)
    end
    if poll_until 5 __b_clean
        pass "shell B repainted clean after A's commit, no keystroke sent"
    else
        fail "shell B repainted clean after A's commit, no keystroke sent" (latest_segment_line $b)
    end

    # Both shells' latest segment line (the one naming the branch) is the
    # same text.
    set -l line_a (latest_segment_line $a)
    set -l line_b (latest_segment_line $b)
    if test -n "$line_a"; and test "$line_a" = "$line_b"
        pass "both shells render the same prompt"
    else
        fail "both shells render the same prompt" "A: '$line_a' B: '$line_b'"
        echo "--- A tail:"
        transcript_after $a 0 | tail -8
        echo "--- B tail:"
        transcript_after $b 0 | tail -8
    end

    session_send $a 'exit\r'
    session_send $b 'exit\r'
    expect_no_clients "Scenario 2"
    session_stop_all
    return 0
end

function scenario_config_reload --argument-names repo
    print_test_header "Scenario 3: config reload on a Fish client"

    write_config 'show_icons = true' 'theme = "text"' 'enabled_segments = ["directory", "git"]'
    # Instant-cache entries are keyed by path, not theme; drop the renders
    # the earlier scenarios left so this session's first prompt is a fresh
    # text-theme render rather than a stale default-theme one.
    # (Only the entries: the agent creates the directory once at startup and
    # every later write fails if it is gone.)
    rm -f $XDG_CACHE_HOME/gpy/instant-prompts/*
    set -l a (session_start a $repo)
    set -l off (session_wait $a "❯" 10 0)
    if test -z "$off"
        fail "first prompt rendered (text theme)"
        return 1
    end
    if transcript_has_chevrons $a 0
        fail "text theme renders without powerline chevrons" (latest_segment_line $a)
    else
        pass "text theme renders without powerline chevrons"
    end
    poll_until 5 __clients_are 1

    # Theme switch + a new segment, no keypress: the agent's .reload doorbell
    # makes the shell repaint, `gpy prompt fish` reads the new config, and the
    # default theme frames segments in powerline chevrons the text theme
    # never emits.
    write_config 'show_icons = true' 'theme = "default"' 'enabled_segments = ["directory", "git", "duration"]'
    function __default_theme_line --inherit-variable a --inherit-variable off
        transcript_has_chevrons $a $off
    end
    if poll_until 10 __default_theme_line
        pass "repaint after the theme switch uses the default theme, no keypress"
    else
        fail "repaint after the theme switch uses the default theme, no keypress" (latest_segment_line $a)
        return 1
    end
    set -l off2 (session_size $a)

    session_send $a 'sleep 0.3\r'
    set -l off3 (session_wait $a "s" 10 $off2)
    function __duration_shown --inherit-variable a
        string match -qr '0\.[0-9]+s' -- (latest_segment_line $a)
    end
    if poll_until 10 __duration_shown
        pass "duration segment appears after a slow command"
    else
        fail "duration segment appears after a slow command" (latest_segment_line $a)
    end
    set off3 (session_size $a)

    # An empty Enter runs no command, so the next prompt must not show the
    # previous command's duration again. Settle on that idle prompt, then
    # toggle icons off: the git branch glyph disappears from the next
    # repaint, with no keypress after the toggle.
    session_send $a '\r'
    function __idle_prompt --inherit-variable a
        set -l line (latest_segment_line $a)
        test -n "$line"; and not string match -qr '[0-9]s$' -- "$line"
    end
    if poll_until 10 __idle_prompt
        pass "an empty Enter after a slow command hides the duration segment"
    else
        fail "an empty Enter after a slow command hides the duration segment" (latest_segment_line $a)
        return 1
    end
    write_config 'show_icons = false' 'theme = "default"' 'enabled_segments = ["directory", "git", "duration"]'
    function __no_branch_glyph --inherit-variable a
        set -l line (latest_segment_line $a)
        string match -q "*main*" -- "$line"; and not string match -q "*$BRANCH_GLYPH*" -- "$line"
    end
    if poll_until 10 __no_branch_glyph
        pass "show_icons = false drops the branch glyph on the next repaint"
    else
        fail "show_icons = false drops the branch glyph on the next repaint" (latest_segment_line $a)
    end

    session_send $a 'exit\r'
    expect_no_clients "Scenario 3"
    session_stop_all
    return 0
end

# `exec fish` keeps the PID, and fish_exit does not fire on exec, so the
# agent still counts the new process as a registered client and rings it
# while it starts up, before any gpy handler exists. The exec'd shell waits on
# a gate file before sourcing gpy, so the agent's reload (and the watcher's
# git notification) deterministically land in that handler-less window. With
# a terminating notification signal the pane dies there; with the SIGURG
# doorbell (default disposition: ignore) it must live on and answer.
function scenario_exec_survives_notifications --argument-names repo
    print_test_header "Scenario 4: exec fish survives agent notifications during startup"

    write_config 'show_icons = true' 'theme = "default"' 'enabled_segments = ["directory", "git"]'
    set -l a (session_start a $repo)
    set -l off (session_wait $a "❯" 10 0)
    if test -z "$off"
        fail "first prompt rendered before exec" "no prompt character within 10 s"
        return 1
    end
    if not poll_until 5 __clients_are 1
        fail "session registered before exec" (registered_clients)
        return 1
    end
    pass "session registered before exec"
    # The session environment already carries the gate path (session_start).
    set -l gate $__gpy_test_tmp_dir/exec-gate
    rm -f $gate
    # The exec'd shell announces that it is spinning on the gate with no gpy
    # handlers loaded (the split quotes keep the typed command line from
    # matching the announcement).
    set -l off_exec (session_size $a)
    session_send $a "exec fish --no-config -i -C 'echo gate\"\"spinning; while not test -e \$GPY_E2E_GATE; sleep 0.1; end; source \$GPY_E2E_ROOT/fish/conf.d/gpy_init.fish; source \$GPY_E2E_ROOT/fish/functions/fish_prompt.fish'\r"
    if not session_wait $a gatespinning 10 $off_exec >/dev/null
        fail "exec'd shell is waiting on the gate" "no gatespinning output within 10 s"
        return 1
    end

    # Notifications while handler-less: a config reload rings every
    # registered client, and a working-tree edit makes the watcher ring too.
    write_config 'show_icons = true' 'theme = "text"' 'enabled_segments = ["directory", "git"]'
    echo exec-dirty >>$repo/tracked.txt
    # Wait out the window in which the reload and watcher rings land on the
    # handler-less shell; a dead pane leaves no event to poll for.
    sleep 1.5

    set -l off2 (session_size $a)
    touch $gate
    session_send $a 'echo gpy""alive\r'
    set -l answered (session_wait $a gpyalive 10 $off2)
    if test -n "$answered"
        pass "exec'd shell survived notifications during startup and answers"
    else
        fail "exec'd shell survived notifications during startup and answers" "no gpyalive output within 10 s"
        git -C $repo checkout -q -- tracked.txt
        return 1
    end

    git -C $repo checkout -q -- tracked.txt
    session_send $a 'exit\r'
    expect_no_clients "Scenario 4"
    session_stop_all
    return 0
end

# The most recent render (text between prompt characters) after $offset in
# a session's stripped transcript that contains the literal $needle.
function __s5_latest_render --argument-names dir offset needle
    transcript_after $dir $offset | string split ❯ | string match -er -- (string escape --style=regex -- $needle) | tail -1
end

function __s5_both_show --argument-names a off_a b off_b needle
    test -n "$(__s5_latest_render $a $off_a $needle)"
    and test -n "$(__s5_latest_render $b $off_b $needle)"
end

function __s5_both_match_raw --argument-names a off_a b off_b regex
    python3 $__pty first-match-time $a $regex $off_a >/dev/null 2>&1
    and python3 $__pty first-match-time $b $regex $off_b >/dev/null 2>&1
end

# Record each session's latency for $step: stamp to the chunk that completed
# the first match of the raw $regex after that session's offset.
function __s5_record --argument-names step regex stamp a off_a b off_b
    for pair in "s5a $a $off_a" "s5b $b $off_b"
        set -l f (string split ' ' -- $pair)
        set -l t (python3 $__pty first-match-time $f[2] $regex $f[3])
        if test -z "$t"
            fail "$step latency recorded for $f[1]" "no timestamp for the $step repaint"
            continue
        end
        set -l ms (math --scale=0 "floor(($t - $stamp) / 1000000)")
        echo "latency $step $f[1]: $ms ms"
    end
end

# Lines in the agent's profile log, 0 when it does not exist yet.
function __profile_lines
    set -l log $XDG_CACHE_HOME/gpy/profile.log
    test -f $log; and wc -l <$log | string trim; or echo 0
end

# The agent's own stages (debounce, scan, doorbell, git subprocesses, CPU)
# for the change made since line $before of the profile log. Latency minus
# the sum of the stages before the doorbell is the ring-to-repaint time (the
# shell's wake from SIGURG, `gpy prompt`, and the transcript write), within
# the agent clock's own overhead.
function __s5_agent_phases --argument-names step before
    set -l log $XDG_CACHE_HOME/gpy/profile.log
    test -f $log; or return 0
    echo "agent $step stages:"
    tail -n +(math $before + 1) $log | string match -r '.*(?:live_|doorbell_|git_|blocking_).*' | string replace -r '^' '  '
end

# What the first Scenario 5 change left behind, for a failed "dirty marker"
# wait (#157: one ubuntu failure with no repaint at all; the next change
# repainted in ~150 ms, so the cause is a lost or unarmed event, not slowness).
# Tells a test-side race (the edit landed before the watch was armed, or never
# dirtied the repository) from an agent-side one (watch armed, no scan after
# the edit).
function __s5_diagnose --argument-names repo status_before
    echo "--- #157 diagnostics ---" >&2
    echo "agent status before the edit:" >&2
    string split \n -- $status_before | string replace -r '^' '  ' >&2
    echo "agent status now:" >&2
    gpy-agent status 2>&1 | string replace -r '^' '  ' >&2
    echo "git status --porcelain:" >&2
    git -C $repo status --porcelain 2>&1 | string replace -r '^' '  ' >&2
    echo "agent debug log, watch and git lines (last 60):" >&2
    grep -iE 'watch|git|scan|notify|event' $__gpy_test_debug_log 2>/dev/null | tail -n 60 | string replace -r '^' '  ' >&2
    for dir in $__sessions
        echo "--- transcript tail ($dir) ---" >&2
        tail -c 1500 $dir/transcript | strip_escapes >&2
        echo >&2
    end
end

# Wait until the agent has finished the work that registering the second
# client sets off (attach, watch re-arm, first scan), so the edit below lands
# on armed watches (#157: the failing runs saw no repaint at all, the passing
# ones ~150 ms, which fits an edit racing a re-arm). Settled = the profile log
# gained no line for 1 s; bounded, so a chatty agent only costs the wait.
function __s5_wait_settled
    set -l last (__profile_lines)
    for i in (seq 20)
        sleep 1
        set -l now (__profile_lines)
        test "$now" = "$last"; and return 0
        set last $now
    end
    return 1
end

function scenario_cross_dir_idle_repaint --argument-names repo
    print_test_header "Scenario 5: idle-to-idle repaint across subdirectories"

    write_config 'show_icons = false' 'theme = "text"' 'enabled_segments = ["directory", "git"]'
    rm -f $XDG_CACHE_HOME/gpy/instant-prompts/*
    mkdir -p $repo/sub
    touch $repo/sub/.keep
    git -C $repo add -A
    git -C $repo commit -qm sub
    set -l a (session_start s5a $repo)
    set -l b (session_start s5b $repo/sub)
    set -l ready_a (session_wait $a "❯" 10 0)
    set -l ready_b (session_wait $b "❯" 10 0)
    if test -z "$ready_a" -o -z "$ready_b"
        fail "both sessions rendered a prompt"
        session_stop_all
        return 1
    end
    pass "both sessions rendered a prompt"
    if poll_until 5 __clients_are 2
        pass "agent reports two registered clients"
    else
        fail "agent reports two registered clients" (registered_clients)
    end

    # No keystroke from here on: every change comes from this test process.
    __s5_wait_settled; or echo "note: agent still logging after 20 s; editing anyway" >&2
    set -l status_before (gpy-agent status 2>&1 | string collect)
    set -l stamp (python3 $__pty now)
    set -l profile_before (__profile_lines)
    set -l off_a (session_size $a)
    set -l off_b (session_size $b)
    echo x >>$repo/tracked.txt
    if poll_until 15 __s5_both_show $a $off_a $b $off_b "✱1"
        pass "both idle sessions show the dirty marker"
        __s5_record dirty "✱1" $stamp $a $off_a $b $off_b
        __s5_agent_phases dirty $profile_before
    else
        fail "both idle sessions show the dirty marker" "no ✱1 render in both within 15 s"
        __s5_diagnose $repo "$status_before"
    end

    set stamp (python3 $__pty now)
    set off_a (session_size $a)
    set off_b (session_size $b)
    touch $repo/new_untracked
    if poll_until 15 __s5_both_show $a $off_a $b $off_b "?1"
        pass "both idle sessions show the untracked marker"
        __s5_record untracked '(?<!\[)\?1' $stamp $a $off_a $b $off_b
    else
        fail "both idle sessions show the untracked marker" "no ?1 render in both within 15 s"
    end

    # Correctness only: an absence has no positive match to time.
    git -C $repo commit -qam m
    function __s5_clean --inherit-variable a --inherit-variable b
        set -l la (latest_segment_line $a)
        set -l lb (latest_segment_line $b)
        test -n "$la" -a -n "$lb"
        and not string match -q -- "*✱1*" "$la"
        and not string match -q -- "*✱1*" "$lb"
    end
    if poll_until 15 __s5_clean
        pass "after the commit neither session shows the dirty marker"
    else
        fail "after the commit neither session shows the dirty marker" "A: '$(latest_segment_line $a)' B: '$(latest_segment_line $b)'"
    end

    set stamp (python3 $__pty now)
    set off_a (session_size $a)
    set off_b (session_size $b)
    git -C $repo checkout -q -b n2-latency
    if poll_until 15 __s5_both_show $a $off_a $b $off_b n2-latency
        pass "both idle sessions show the new branch"
        __s5_record branch n2-latency $stamp $a $off_a $b $off_b
    else
        fail "both idle sessions show the new branch" "no n2-latency render in both within 15 s"
    end
    set -l seg_a (__s5_latest_render $a $off_a n2-latency | string match -r 'n2-latency.*' | string trim)
    set -l seg_b (__s5_latest_render $b $off_b n2-latency | string match -r 'n2-latency.*' | string trim)
    if test -n "$seg_a"; and test "$seg_a" = "$seg_b"
        pass "both sessions show the same git segment"
    else
        fail "both sessions show the same git segment" "A: '$seg_a' B: '$seg_b'"
    end

    # The watcher path: config.toml rewritten directly, no `config reload`.
    set stamp (python3 $__pty now)
    set off_a (session_size $a)
    set off_b (session_size $b)
    printf '%s\n' '[ui]' 'show_icons = true' 'theme = "default"' 'enabled_segments = ["directory", "git"]' >$XDG_CONFIG_HOME/gpy/config.toml
    function __s5_chevrons --inherit-variable a --inherit-variable b --inherit-variable off_a --inherit-variable off_b
        transcript_has_chevrons $a $off_a; and transcript_has_chevrons $b $off_b
    end
    if poll_until 15 __s5_chevrons
        pass "both idle sessions repainted with powerline glyphs"
        __s5_record theme '\xee\x82[\xb0-\xbf]' $stamp $a $off_a $b $off_b
    else
        fail "both idle sessions repainted with powerline glyphs" "no chevron in both within 15 s"
    end

    git -C $repo checkout -q main
    session_send $a 'exit\r'
    session_send $b 'exit\r'
    expect_no_clients "Scenario 5"
    session_stop_all
    return 0
end

if not command -q python3
    test_skip "python3 is required to drive a pseudo-terminal"
end

init_test_env
set -gx GPY_AGENT_ENABLED 1
write_config 'show_icons = true' 'theme = "default"' 'enabled_segments = ["directory", "git"]'
set -l repo (setup_repo)

# The agent (and only the agent: the variable is gone before any session
# starts) profiles the live-update path, so Scenario 5 can print its stages
# beside the end-to-end latency.
set -gx GPY_PROFILE 1
set -l agent_started 1
start_test_agent; and set agent_started 0
set -e GPY_PROFILE
if test $agent_started -ne 0
    fail "Agent Start" "gpy-agent failed to start"
    cleanup_test_files
    exit 1
end
pass "Agent Start"

scenario_idle_repaint $repo
scenario_two_shells $repo
scenario_config_reload $repo
scenario_exec_survives_notifications $repo
scenario_cross_dir_idle_repaint $repo

session_stop_all
cleanup_test_files

test_finish "E2E interactive session"
