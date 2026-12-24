<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

# Environment Variables

Most settings belong in [`config.toml`](configuration-reference.md). Use these variables to override a setting for one shell or machine, to move GPY's files, or to diagnose a problem. The installer also reads `GPY_VERSION` (see [Installation](../INSTALL.md#environment-variables)).

These rules apply to every `GPY_*` variable:

- A flag accepts `1`, `true`, `yes`, `on` and `0`, `false`, `no`, `off`, in any case, with surrounding whitespace ignored.
- An empty value counts as unset. An unrecognized value is ignored and logged once.
- A variable that needs a positive integer ignores `0`.
- Where a config key does the same thing, the environment variable wins, then `config.toml`, then the built-in default.

`gpy doctor` lists each variable that is set, with its effective value and where it came from: the agent's under "Agent tuning", the prompt's under "Prompt environment". It only counts variables at their default; `gpy doctor --verbose` lists them all.

## Locations

| Variable | Default | Effect |
|---|---|---|
| `GPY_CONFIG_PATH` | unset | The only `config.toml` GPY reads and creates, even if the file does not exist yet and a global config does. Must be [absolute](#absolute-paths-only). |
| `XDG_CONFIG_HOME` | `~/.config` | Config root `$XDG_CONFIG_HOME/gpy`, also where user themes, palettes and plugins live. Only an absolute value counts. |
| `XDG_CACHE_HOME` | `~/.cache` | Cache root `$XDG_CACHE_HOME/gpy`: instant-prompt cache, the agent log. Also the runtime root when `XDG_RUNTIME_DIR` is unset. |
| `XDG_DATA_HOME` | `~/.local/share` | Data root `$XDG_DATA_HOME/gpy`: the installed `fish/`, `zsh/`, `bash/` trees and bundled `plugins/`. Only an absolute value counts. |
| `XDG_RUNTIME_DIR` | unset | Runtime root `$XDG_RUNTIME_DIR/gpy`: the socket and the shell registry. |
| `HOME` | passwd entry | Used for the config, cache and data roots when the XDG variables are unset or not absolute. An empty `HOME` counts as unset. |
| `GPY_AGENT_SOCKET_PATH` | under the runtime root | The agent's socket path. Must be [absolute](#absolute-paths-only) and the same in every shell. See [below](#gpy_agent_socket_path). |
| `GPY_BUNDLED_PLUGIN_DIR` | `$XDG_DATA_HOME/gpy/plugins` | Directory holding the [bundled plugins](../dev/plugins.md#bundled-plugins) `username` and `hostname`. Must be [absolute](#absolute-paths-only) and already hold them: `gpy setup` installs only into the default location. |
| `VISUAL`, `EDITOR` | platform editor | The editor `gpy config open` launches, in that order. |

`gpy debug paths` prints what these resolve to on your machine. Without a usable home directory GPY does not fall back to `/tmp/gpy` or a relative path; see [Troubleshooting](troubleshooting.md#no-usable-home-directory).

### GPY_AGENT_SOCKET_PATH

This moves only the socket; the runtime root is unchanged. Every command and every shell must see the same value, so export it before the shell integration loads.

The socket's directory must be a real directory you own (see [`gpy start`](cli-reference.md#gpy-start)). Every socket, default or not, also gets a `<socket>.lock` start lock next to it.

### Absolute paths only

`GPY_CONFIG_PATH`, `GPY_AGENT_SOCKET_PATH`, `GPY_BUNDLED_PLUGIN_DIR` and `GPY_DEBUG_LOG` must be absolute paths. A relative one would mean a different file in each directory, and the agent runs in `/`.

A relative value is ignored as if unset, and `gpy doctor` flags the variable. A command that reads it prints a one-line `Warning: [env] ignoring GPY_…` on stderr, once per process, and adds it to the warning log unless it is already the newest entry there. The prompt prints each such warning once per shell session, as it does for any other warning, such as an unrecognized flag value.

A relative `--socket` on the command line does work: it is resolved against the directory the command runs in.

## Prompt

`gpy prompt` reads these on every prompt, in all three shells. Export them in `config.fish`, `.zshrc` or `.bashrc`. A number that is not a non-negative integer falls back to the default.

| Variable | Default | Effect |
|---|---|---|
| `GPY_IPC_TIMEOUT_MS` | `150` | How long a prompt waits for the agent's reply, in milliseconds. A late reply omits that segment for the prompt. |
| `GPY_IPC_COLD_TIMEOUT_MS` | `500` | The same wait when the prompt has nothing to show yet for a segment. Never shorter than `GPY_IPC_TIMEOUT_MS`. |
| `GPY_GIT_INSTANT_CACHE_TTL_SECONDS` | `5` | Seconds a cached git segment counts as fresh. See [Prompt freshness](#prompt-freshness). |
| `GPY_LANGUAGE_CACHE_TTL_SECONDS` | `30` | The same for the cached language segment. |
| `GPY_SHOW_STATUS` | on | `0` hides the standalone `✔`/`✖` exit-status indicator before the prompt symbol. See [below](#gpy_show_status). |
| `GPY_AGENT_ENABLED` | on | Overrides `agent.enabled`. Off stops `gpy prompt` from starting, registering with or supervising an agent. |
| `GPY_AGENT_SUPERVISOR_ENABLED` | on | Overrides `agent.supervisor.enabled`. |
| `GPY_AGENT_SUPERVISOR_CHECK_INTERVAL_SECONDS` | from config | Overrides `agent.supervisor.check_interval_seconds`; `0` checks on every prompt. Not range-checked. |
| `GPY_AGENT_SUPERVISOR_MAX_RESTART_ATTEMPTS` | from config | Overrides `agent.supervisor.max_restart_attempts`; `0` never restarts. Not range-checked. |
| `GPY_DEBUG` | off | A true value turns on debug output on stderr. |

`gpy prompt` also reads [`GPY_COLOR_DEPTH`](#gpy_color_depth).

### GPY_SHOW_STATUS

This matters mainly when the agent is unavailable. While the agent renders the prompt symbol, the symbol's color already shows the exit status and the separate indicator is never drawn.

### Agent variables

`GPY_AGENT_ENABLED` and the three `GPY_AGENT_SUPERVISOR_*` variables beat the matching keys in `[agent]` and `[agent.supervisor]`. The keys, their defaults and ranges are in the [Configuration Reference](configuration-reference.md#agent). `gpy-agent start` reads `GPY_AGENT_ENABLED` the same way the prompt does. GPY never exports these variables itself.

## Agent tuning and diagnostics

The agent reads these when it starts, so run `gpy restart` from a shell that has the new value. You rarely need them.

| Variable | Default | Effect |
|---|---|---|
| `GPY_PROFILE` | off | A true value logs timings to `profile.log` in the cache directory (`~/.cache/gpy`). The prompt reads it too, on every prompt. See [below](#gpy_profile). |
| `GPY_DEBUG_LOG` | unset | File path of the agent's trace log; must be [absolute](#absolute-paths-only). Warnings go to it too; without it they go to `~/.cache/gpy/agent.log`. |
| `GPY_DISABLE_WATCHER` | off | A true value skips the git/language file watcher at agent startup. See [below](#gpy_disable_watcher). |
| `GPY_THEME_WATCH_POLL_MS` | off | Also polls the active theme's files at this interval in milliseconds. `0` means file notifications only. See [below](#theme-and-config-polling). |
| `GPY_CONFIG_WATCH_POLL_MS` | off | The same for `config.toml`, at most once per second. Set it when edits to the file never apply until `gpy restart`. |
| `GPY_RECONCILE_INTERVAL_SECS` | `45` | Seconds between rescans of all watched repositories; capped at `86400`. While unset, quiet repositories are scanned less often. See [Prompt freshness](#prompt-freshness). |
| `GPY_WATCH_FORCE_POLL` | off | A true value makes the watchers poll from the start, with no check for native events. See [below](#watcher-backends). |
| `GPY_WATCH_PROBE_MS` | `2000` | Milliseconds the native watcher gets to deliver a test event before polling replaces it. `0` disables the test. |
| `GPY_WATCH_POLL_MS` | `2000` | Milliseconds between polls when the watchers poll. See [below](#watcher-backends). |
| `GPY_DEBOUNCE_MS` | `100` | Milliseconds the git/language watcher waits to combine a burst of events into one update. |
| `GPY_WATCH_WORKTREE` | on | Overrides `git.watch_worktree`. See [below](#gpy_watch_worktree). |

### GPY_PROFILE

Each timed operation, such as a git scan, adds a line `pid=… timer=<operation> elapsed_us=…`. For a git command the line also splits the time into git's own (`git_main_us`) and the rest of its startup (`git_startup_us`), and names the program run (`git_program`). GPY sets `GIT_TRACE2` on its git commands to get these.

Each `gpy prompt` adds one line of `key=value` fields, with times in microseconds:

- One field per phase: `config_load_us`, `theme_load_us`, `palette_us`, `fs_probe_us`, `git_cache_us`, `ipc_wait_us`, `oneshot_us`, `refresh_us`, `scripts_us`, `compose_us`, `session_finish_us` and others.
- `theme_resolve_us` and `theme_parse_us` (the parts of `theme_load_us`) and `plugin_discovery_us`, each with a matching `_calls` count.
- `total_us`, and `git=hit|stale|variant|miss` for the git cache result.
- `startup_us`, the time from the shell launching `gpy` to the process starting its work. It splits into `spawn_us` (up to the start of `main`) and `args_us` (argument parsing). Bash 5+ and Zsh report it with no setup; Fish needs `perl`.

The log rotates at 256 KiB. See [Benchmarking](../dev/performance/benchmarking.md).

### GPY_DISABLE_WATCHER

Set this to find out whether the watcher causes a hang or high CPU use. It turns off only the git/language repository watcher; theme and config changes still apply live. See [How live updates work](../dev/live-updates.md#how-live-updates-work).

### Theme and config polling

With `GPY_THEME_WATCH_POLL_MS` set, the agent looks the theme up again only when a directory listing or plugin manifest has changed. `GPY_CONFIG_WATCH_POLL_MS` checks `config.toml` only, so palette edits still need file notifications.

### Watcher backends

The agent starts with the system's native file events (`FSEvents` or `inotify`) and switches to polling only if its test event never arrives. Set `GPY_WATCH_FORCE_POLL` on a machine known to deliver no events, such as for a repository on a WSL `/mnt/<drive>` or a network mount.

Each poll reads the metadata of every file under the watched roots, except in ignored directories. After an edit to a `.gitignore` or `info/exclude`, or a change of the excludes file or case setting, the polled set follows the new rules.

Polling never compares file contents. Git metadata is compared by size, nanosecond modification time, inode and ctime, and `objects`, `logs`, `hooks`, `refs` and `tags` are not polled. A working-tree file rewritten within the same second at the same size shows at the next prompt.

### GPY_WATCH_WORKTREE

Turn this off on working trees that are very large or slow to read. A change that touches nothing under `.git` then shows only on the next write to `.git` or the next rescan; lower `GPY_RECONCILE_INTERVAL_SECS` to shorten that wait.

A recognized value always wins over `git.watch_worktree`. An unrecognized one is ignored with a warning, and the config key decides. The setting applies to newly registered repositories; an existing watch keeps its setting until the repository is registered again (a `cd` or an agent restart).

## Setup

Read by `gpy setup`.

| Variable | Default | Effect |
|---|---|---|
| `GPY_NERD_FONT` | detect | What to assume about icons instead of asking. See [below](#gpy_nerd_font). |
| `GPY_SHELL` | `$SHELL` | Which shell `gpy setup` wires when `--shell` is absent: `fish`, `zsh` or `bash`. The installers read it too ([Installation](../INSTALL.md#environment-variables)). |
| `ZDOTDIR` | `~` | Directory of the Zsh `.zshrc` that `gpy setup --shell zsh` writes the GPY block to. |
| `GPY_SHARE_DIR` | beside the binary | Where `gpy setup` finds the `fish/`, `zsh/` and `bash/` trees, after `--from`. |

### GPY_NERD_FONT

- `1`, `true`, `yes`, `on` and `nerd` mean you have a Nerd Font.
- `0`, `false`, `no`, `off`, `none` and `ascii` mean you have none.
- `unknown` says fonts cannot be detected, which gives ASCII icons.
- `auto` detects.

Any value except `auto` skips the confirmation prompt. An unrecognized value is ignored with one warning, and GPY detects.

Under WSL, detection always reports `unknown` because the terminal's fonts are on the Windows side, so set this variable there. `gpy doctor` lists the effective value under "Agent tuning".

## Output and terminal

| Variable | Default | Effect |
|---|---|---|
| `GPY_COLOR_DEPTH` | detect | `truecolor` (or `24bit`), `256`, `16` or `none`, case-insensitive; anything else is ignored. See [below](#gpy_color_depth). |
| `NO_COLOR` | unset | A non-empty value makes `gpy` commands print without color and with ASCII status markers in place of emoji. Prompt colors are not affected. |
| `TERM` | from the terminal | `dumb` turns off color and emoji in `gpy` command output. `linux` makes the prompt use 256 colors. |

### GPY_COLOR_DEPTH

If prompt colors look wrong, your terminal may lack 24-bit color: set `GPY_COLOR_DEPTH=256` or `16`. `none` drops color codes and keeps text attributes such as bold.

Without this variable the prompt uses 24-bit color, except when `TERM_PROGRAM=Apple_Terminal` or `TERM=linux`, where it uses 256 colors.

`gpy prompt` reads it on every prompt, so a change applies at the next prompt without restarting the agent. It covers the whole prompt, including the git and language segments the agent renders, and each terminal gets its own depth whichever terminal started the agent. `gpy-agent oneshot` reads it too.

## Prompt freshness

The shell, the agent and a periodic rescan each decide how old a segment can be.

The shell shows a git segment the agent confirmed within the last 5 seconds (`GPY_GIT_INSTANT_CACHE_TTL_SECONDS`) at once. An older one is refreshed in the background. The language segment uses 30 seconds (`GPY_LANGUAGE_CACHE_TTL_SECONDS`). An entry dated in the future, which happens when the system clock steps back, counts as stale.

The agent reuses its git status for 30 seconds from its last full scan, and never recomputes it within 150 ms of its previous update of any kind. If the repository was unwatched when it was scanned (no live watch, `agent.live_updates = false`, or the watcher failed to start), the status is reused for up to 2 seconds. A detected change ends that reuse at once. Reusing a status does not make the shell's copy any newer: its 5 seconds run from the scan. You cannot change these three values.

In an unwatched repository only a prompt can find a change. The first prompt drawn 5 seconds or more after the last scan still shows the old git segment and starts a new scan, and the first prompt after that scan shows the change. Prompts drawn sooner can miss a change made just after a scan.

The language segment works the same way where nothing is watched, which includes every directory outside git: its 30 seconds run from the last detection. The first prompt after that still shows the old languages and starts a new detection. The result repaints the prompt when it is ready, or shows at the next prompt with `agent.live_updates = false`.

The agent also rescans watched repositories to catch events the watcher missed. It rescans every 45 seconds until a rescan finds nothing new. Then, while the working tree is watched and nothing is reported, it waits 90 seconds, 3 minutes, and 4.5 minutes from there on. A reported change, or a rescan that finds one, returns it to 45 seconds.

Setting `GPY_RECONCILE_INTERVAL_SECS` rescans every watched repository at that interval, with no slowing down. A prompt still refreshes its own git segment as described above, whatever this interval is.
