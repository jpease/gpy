#!/usr/bin/env fish
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Builds an isolated fixture $HOME, installs the current build into it, seeds
# small Rust and Python repos, and records with VHS: demo/demo.tape into
# assets/demo.gif, or with --gallery demo/gallery.tape and demo/palette.tape into
# the PNG screenshots under assets/.
#
# Never touches the real ~/.config/gpy, ~/.local/bin or default tmux server:
# HOME/XDG_*/PATH point at a new directory under /tmp, outside the checkout
# (`gpy setup` refuses to install into its own source tree), which is removed
# with its agent when the script ends; tmux runs on its own `-L gpydemo` socket.
#
# Usage:
#   just demo                     # from the repo root
#   ./demo/setup.fish             # equivalent; builds a fresh release binary
#   ./demo/setup.fish --no-build  # reuse an existing target/release binary
#   ./demo/setup.fish --gallery   # the screenshots instead of the clip

set -l tape demo
if set -l index (contains -i -- --gallery $argv)
    set tape gallery
    set -e argv[$index]
end

set -l repo_root (path resolve (path dirname (status --current-filename))/..)

for cmd in vhs tmux fish git
    command -q $cmd; or begin
        echo "Error: $cmd not found; see demo/README.md for prerequisites." >&2
        exit 1
    end
end

cd $repo_root

# mise shims resolve the OS-level home, not $HOME, and prompt for config trust
# once HOME changes; resolve the real toolchain directories before overriding it.
set -l real_toolchain_dirs
if command -q mise
    for tool in cargo rustc node python3
        set -l resolved (mise which $tool 2>/dev/null)
        test -n "$resolved"; and set -a real_toolchain_dirs (path dirname $resolved)
    end
end

# /tmp, not $TMPDIR: the agent's socket path is limited to 103 bytes. Resolved,
# so that $HOME matches the physical working directory on macOS.
set -g fixture_home (path resolve (mktemp -d /tmp/gpy-demo.XXXXXX)); or exit 1
set -l workspace "$fixture_home/src"

function __gpy_demo_cleanup --on-event fish_exit
    set -l agent "$fixture_home/.local/bin/gpy-agent"
    tmux -L gpydemo kill-server 2>/dev/null
    test -x $agent; and $agent stop >/dev/null 2>&1
    rm -rf $fixture_home
end

echo "Preparing isolated demo fixture at $fixture_home"

set -gx HOME $fixture_home
set -gx XDG_CONFIG_HOME "$fixture_home/.config"
set -gx XDG_CACHE_HOME "$fixture_home/.cache"
set -gx XDG_DATA_HOME "$fixture_home/.local/share"
set -gx XDG_RUNTIME_DIR "$fixture_home/.run"
# Each of these outranks the XDG_* roots above; GPY reads empty as unset.
# Set, not erased: erasing can remove the user's universal variable.
set -gx GPY_AGENT_SOCKET_PATH ""
set -gx GPY_CONFIG_PATH ""
set -gx GPY_BUNDLED_PLUGIN_DIR ""
set -gx SHELL (command -v fish)
mkdir -p $XDG_RUNTIME_DIR

# Homebrew's mise ships a vendor conf.d snippet that runs `mise activate fish`
# outside $XDG_CONFIG_HOME; its prompt hooks fight with GPY's, so opt out.
set -gx MISE_FISH_AUTO_ACTIVATE 0

# Fixture binaries first, then the real toolchain dirs, then the rest of PATH.
set -gx PATH "$fixture_home/.local/bin" $real_toolchain_dirs $PATH

# --allow-shadow: the real PATH tail may hold a packaged gpy, which the
# fixture's ~/.local/bin already precedes.
./install-dev.fish --allow-shadow $argv; or exit 1

# The default `all` puts up to three language pills on every prompt; show only
# the primary one so the frame stays uncrowded.
gpy config set language.filter primary >/dev/null; or exit 1

# A login file, so the Zsh pane loads GPY the way a user's shell does.
gpy setup --shell zsh >/dev/null; or exit 1
echo 'set -g fish_greeting' >>$XDG_CONFIG_HOME/fish/config.fish

git config --global user.name "GPY Demo"
git config --global user.email "demo@example.invalid"
git config --global init.defaultBranch main

# Separate repos: languages are detected from the repo root, so one repo would
# show both languages everywhere.
echo "Seeding demo repos at $workspace"
mkdir -p $workspace/rust-app/src $workspace/python-app

printf '%s\n' \
    '[package]' \
    'name = "rust-app"' \
    'version = "0.1.0"' \
    'edition = "2024"' >$workspace/rust-app/Cargo.toml
printf '%s\n' 'fn main() { println!("hello"); }' >$workspace/rust-app/src/main.rs
echo '# Notes' >$workspace/rust-app/notes.md

printf '%s\n' \
    '[project]' \
    'name = "python-app"' \
    'version = "0.1.0"' >$workspace/python-app/pyproject.toml
printf '%s\n' 'print("hello")' >$workspace/python-app/main.py

for dir in rust-app python-app
    git -C $workspace/$dir init -q
    git -C $workspace/$dir add -A
    git -C $workspace/$dir commit -q -m "Initial commit"
end

if test $tape = gallery
    # Ahead of upstream, with staged, unstaged and untracked files.
    set -l repo $workspace/rust-app
    git init -q --bare $workspace/rust-app.git
    git -C $repo remote add origin $workspace/rust-app.git
    git -C $repo push -q -u origin main
    git -C $repo commit -q --allow-empty -m "Second commit"
    echo '// staged' >>$repo/src/main.rs
    git -C $repo add src/main.rs
    echo unstaged >>$repo/notes.md
    echo untracked >$repo/todo.txt

    # Keep the first prompt of each screenshot whole after Enter.
    gpy config set ui.transient_prompt false >/dev/null; or exit 1

    mkdir -p assets/gallery
    echo "Recording demo/gallery.tape → assets/prompt.png, assets/gallery/"
    vhs -o $fixture_home/unused.gif demo/gallery.tape; or exit 1

    # Each palette on the terminal theme it was made for.
    for pair in \
        "nord:nord" \
        "gruvbox-dark-medium:GruvboxDark" \
        "catppuccin-latte:Catppuccin Latte" \
        "catppuccin-frappe:Catppuccin Frappe" \
        "catppuccin-macchiato:Catppuccin Macchiato" \
        "catppuccin-mocha:Catppuccin Mocha"
        set -l parts (string split : $pair)
        string replace -a @PALETTE@ $parts[1] <demo/palette.tape \
            | string replace -a @TERMINAL@ $parts[2] >$fixture_home/palette.tape
        vhs -o $fixture_home/unused.gif $fixture_home/palette.tape; or exit 1
    end
    exit 0
end

# Three panes in one repo: commands are typed in the top one; the Fish and Zsh
# prompts below are left idle.
set -l tmux_demo tmux -f /dev/null -L gpydemo
$tmux_demo new-session -d -s demo -x 114 -y 18 -c $workspace/rust-app fish
$tmux_demo split-window -v -l 7 -t demo -c $workspace/rust-app fish
$tmux_demo split-window -h -t demo -c $workspace/rust-app zsh
$tmux_demo set -g status off
$tmux_demo set -g default-terminal tmux-256color
$tmux_demo set -ga terminal-features ",*:RGB"
$tmux_demo set -g pane-border-status top
$tmux_demo set -g pane-border-style "fg=#6c7086"
$tmux_demo set -g pane-active-border-style "fg=#6c7086"
$tmux_demo select-pane -t demo:0.0 -T "you type here"
$tmux_demo select-pane -t demo:0.1 -T "fish, idle"
$tmux_demo select-pane -t demo:0.2 -T "zsh, idle"
$tmux_demo set -g pane-border-format " #{pane_title} "
$tmux_demo set -g allow-set-title off
$tmux_demo select-pane -t demo:0.0

echo "Recording demo/demo.tape → assets/demo.gif"
vhs demo/demo.tape
