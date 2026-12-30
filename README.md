# GPY

> Guppy Prompt, Yay!

<p align="center">
  <img src="./assets/gpy.jpg" alt="GPY: a guppy in sunglasses and a suit" width="320">
</p>

GPY is a prompt for Fish, Zsh and Bash on macOS, Linux and WSL. A background
agent watches your repositories, so the prompt has git status ready and does
not run `git status` each time you press Enter.

<p align="center">
  <img src="./assets/prompt.png" alt="A GPY prompt showing the time, the last command's duration, the Rust version, the directory and a modified git branch" width="70%">
</p>

[Install](#install) · [Themes and palettes](docs/user/gallery.md) · [Configure](docs/user/configuration-examples.md) · [Troubleshoot](docs/user/troubleshooting.md) · [All docs](docs/user/README.md)

## Install

With Homebrew:

```bash
brew install jpease/tap/gpy
gpy setup
exec "$SHELL"
```

Or with the install script, which runs `gpy setup` for you:

```bash
curl -fsSL https://github.com/jpease/gpy/releases/latest/download/install-oneline.sh | sh
exec "$SHELL"
```

`gpy setup` adds a marked block to your shell's startup file. The prompt then
starts the agent in the background. `gpy uninstall` stops the agent and takes
the block out again.

The icons need a [Nerd Font](https://www.nerdfonts.com). If setup finds none, it
switches to plain characters. The [installation guide](docs/INSTALL.md) covers
[checking the download](docs/INSTALL.md#verifying-your-download),
[building from source](docs/INSTALL.md#building-from-source) and
[supported versions](docs/user/compatibility.md).

## What it shows

- Git branch, commits ahead and behind, staged, unstaged, untracked and
  conflicted files, stashes, and a rebase or merge in progress
- The project's languages and their versions
- How long the last command took
- The directory and the time
- If you turn them on: exit status, user name, and host name over SSH

Save a file in your editor, and Fish and Zsh prompts that are sitting idle
update by themselves. Bash catches up at the next prompt.

<p align="center">
  <img src="./assets/demo.gif" alt="A file is changed and committed in one pane; idle Fish and Zsh prompts in two other panes change color each time" width="90%">
</p>

## Make it yours

```bash
gpy theme use starship                      # or default, text
gpy palette use nord                        # or catppuccin-mocha, gruvbox-dark-medium, ...
gpy config set ui.directory.display full    # show the whole path
gpy disable clock                           # drop a segment
```

The [gallery](docs/user/gallery.md) has a picture of each theme and palette. You
can also import any [base16 or base24 scheme](docs/user/palettes.md#importing-a-scheme).

## Coming from Starship

```bash
gpy theme import ~/.config/starship.toml --name my-prompt --apply-layout
gpy palette use my-prompt
gpy theme use my-prompt
```

The import lists whatever it could not translate; see
[Migrating from Starship](docs/user/migrating-from-starship.md).

Stay with Starship if you need a right-hand prompt, a shell other than Fish, Zsh
or Bash, or its Kubernetes, AWS or Docker modules. GPY has none of these built in.

## Speed

Median time to draw a whole prompt in Zsh on an M4 Max, with the language
segment off:

| Repository | GPY 0.17 | Starship 1.28 |
|---|---:|---:|
| express (225 files) | 3.4 ms | 13.8 ms |
| kubernetes (27,597 files) | 3.6 ms | 151 ms |

GPY is fast here because the agent has already done the git work. A saved file
shows up about 135 ms later. Without the agent, Starship is faster on small
repositories and GPY on large ones.

The agent adds git's untracked cache to a repository's index unless you have set
`core.untrackedCache` yourself. It never writes your git config.
[Full results, method and how to run it](docs/user/performance-vs-starship.md).

## Help and contributing

Run `gpy doctor` first, then see [Troubleshooting](docs/user/troubleshooting.md)
or [open an issue](https://github.com/jpease/gpy/issues). To work on GPY, start
with [CONTRIBUTING.md](CONTRIBUTING.md) and the [developer docs](docs/dev/README.md).

GPL-3.0-or-later. See [LICENSE](LICENSE).
