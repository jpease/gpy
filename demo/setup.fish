#!/usr/bin/env fish
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Builds an isolated fixture $HOME, installs the current build into it, seeds
# a small tour repo, and records demo/demo.tape with VHS into assets/demo.gif.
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
set -l workspace "$fixture_home/workspace/gpy-tour"

function __gpy_demo_cleanup --on-event fish_exit
    set -l agent "$fixture_home/.local/bin/gpy-agent"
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

# node-app/python-app/rust-app are independent git repos: language detection
# scans from the repo root down, so nesting them in one repo would show every
# language everywhere instead of changing as you move around.
echo "Seeding tour workspace at $workspace"
mkdir -p $workspace/node-app $workspace/python-app $workspace/rust-app/src

printf '%s\n' \
    '{' \
    '  "name": "gpy-tour-node-app",' \
    '  "version": "0.1.0",' \
    '  "engines": { "node": ">=18" }' \
    '}' >$workspace/node-app/package.json
printf '%s\n' 'console.log("gpy tour node-app");' >$workspace/node-app/index.js

printf '%s\n' \
    '[project]' \
    'name = "gpy-tour-python-app"' \
    'version = "0.1.0"' \
    'requires-python = ">=3.11"' >$workspace/python-app/pyproject.toml
printf '%s\n' 'print("gpy tour python-app")' >$workspace/python-app/main.py

printf '%s\n' \
    '[package]' \
    'name = "gpy-tour-rust-app"' \
    'version = "0.1.0"' \
    'edition = "2021"' >$workspace/rust-app/Cargo.toml
printf '%s\n' 'fn main() { println!("gpy tour rust-app"); }' >$workspace/rust-app/src/main.rs
printf '%s\n' \
    '# Notes' \
    '' \
    'Tracked so demo/demo.tape can append to it and show a live, ' \
    'no-keypress prompt update across both tmux panes.' >$workspace/rust-app/NOTES.md

for dir in node-app python-app rust-app
    git -C $workspace/$dir init -q
    git -C $workspace/$dir add -A
    git -C $workspace/$dir \
        -c user.name="GPY Tour" -c user.email="tour@example.invalid" \
        commit -q -m "Initial $dir project"
end

cp gpy-agent/tests/fixtures/starship/preset_gruvbox_rainbow.toml \
    $workspace/starship-preset.toml
cp gpy-agent/tests/fixtures/base16/tokyo-night-dark.yaml \
    $workspace/tokyo-night.yaml

# The tape shows a Git segment at the workspace root, so it is a repo of its
# own. The three app repos are ignored rather than tracked as gitlinks.
printf '%s\n' node-app/ python-app/ rust-app/ >$workspace/.gitignore
git -C $workspace init -q
git -C $workspace add -A
git -C $workspace \
    -c user.name="GPY Tour" -c user.email="tour@example.invalid" \
    commit -q -m "Tour workspace root"

echo "Fixture ready"
echo "Recording demo/demo.tape → assets/demo.gif"
vhs demo/demo.tape
