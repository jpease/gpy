<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

# Advanced configuration

- [Run without the agent](#run-without-the-agent)
- [Turn off live updates](#turn-off-live-updates)
- [Set a variable for the agent](#set-a-variable-for-the-agent)
- [Show seconds in the clock](#show-seconds-in-the-clock)
- [Socket location](#socket-location)
- [Security limits](#security-limits)

For everyday settings see [Common changes](configuration-examples.md); for logs and
resetting, [Troubleshooting](troubleshooting.md#logs).

## Run without the agent

```bash
gpy config set agent.enabled false
gpy stop
```

Each prompt then does its own git and language work, which is slower, and idle prompts do
not update. No shell starts the agent or connects to it.

To keep the agent but stop shells from restarting it after a crash, set
`agent.supervisor.enabled` to `false`. A new shell still starts it once.

## Turn off live updates

```bash
gpy config set agent.live_updates false
```

The agent stops watching repositories, and a git change can take two prompts to show: the first starts the scan that finds it.

To keep live updates but watch only each repository's `.git` directory, set
`git.watch_worktree` to `false`. A commit or `git add` then still updates the prompt at
once, while an edited file shows at the agent's next rescan, within about 45 seconds.

## Set a variable for the agent

Some settings exist only as [environment variables](environment-variables.md), and some
of those override `config.toml`. The agent keeps the environment it was started with, so
export the variable above the GPY block in your startup file, open a new shell, and run
`gpy restart`:

```bash
export GPY_WATCH_FORCE_POLL=1   # Zsh: ~/.zshrc, Bash: ~/.bashrc
set -gx GPY_WATCH_FORCE_POLL 1  # Fish: ~/.config/fish/config.fish
```

`gpy doctor` lists the variables that are set, with their effective values.

## Show seconds in the clock

In a theme of your own (`gpy theme new mytheme`, then `gpy theme use mytheme`):

```toml
# ~/.config/gpy/themes/mytheme.toml
[segments.clock]
show_seconds = true
```

Idle Fish and Zsh prompts then repaint every second instead of every minute. Bash cannot
repaint an idle prompt.

## Socket location

Shells talk to the agent through a Unix socket. GPY uses the first of these that applies:

1. `$GPY_AGENT_SOCKET_PATH`, or `--socket <path>` on `gpy-agent start`, `stop`, `status`
   and `config reload`
2. `$XDG_RUNTIME_DIR/gpy/gpy.sock`
3. `$XDG_CACHE_HOME/gpy/gpy.sock`
4. `~/.cache/gpy/gpy.sock`

Only absolute paths count. Every shell and command must see the same
`GPY_AGENT_SOCKET_PATH`. The directory must be a real one that you own; see
[The agent will not start](troubleshooting.md#the-agent-will-not-start) for errors about
it.

`gpy status` prints the socket in use.

The agent and its clients talk only to processes running as the same user; anything else on
the socket counts as no agent. This includes root: a `sudo` shell that keeps your
environment does not use your agent.

## Security limits

The agent accepts messages up to 64 KiB and up to 1000 connections per second. These
limits, and its checks on process IDs and paths, cannot be changed in `config.toml`.
[SECURITY.md](../../SECURITY.md#trust-boundaries) explains what they protect.
