<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

# Environment Variables

Every environment variable GPY reads (`GPY_*`, the XDG roots, `HOME`, `ZDOTDIR`, `NO_COLOR`, `TERM`), except installer-only `GPY_VERSION` (see [Installation](../INSTALL.md#environment-variables)). Config keys live in the [Configuration Reference](configuration-reference.md).

Every `GPY_*` flag accepts `1`/`true`/`yes`/`on` and `0`/`false`/`no`/`off`, case-insensitive, with surrounding whitespace ignored. An unrecognised value is ignored and logged once, a positive-integer variable ignores `0` and garbage, and an empty value counts as unset. Where a variable has a matching config key, the precedence is the environment variable, then `config.toml`, then the built-in default.

`gpy doctor` lists each variable that is set, with its effective value and where it came from: the agent's in its "Agent tuning" section, the prompt's in "Prompt environment". Variables at their default are counted; `gpy doctor --verbose` lists them all.

---

## Locations

| Variable | Default | Effect |
|---|---|---|
| `GPY_CONFIG_PATH` | unset | The only `config.toml` GPY reads and creates, even if the file does not exist yet and a global config does. Must be absolute (see [below](#absolute-paths-only)). An empty value is ignored. |
| `XDG_CONFIG_HOME` | `~/.config` | Config root `$XDG_CONFIG_HOME/gpy`, also where user themes, palettes and plugins live. Only an absolute value counts. |
| `XDG_CACHE_HOME` | `~/.cache` | Cache root `$XDG_CACHE_HOME/gpy`: instant-prompt cache, the agent log. Also the runtime root when `XDG_RUNTIME_DIR` is unset. |
| `XDG_DATA_HOME` | `~/.local/share` | Data root `$XDG_DATA_HOME/gpy`: the installed `fish/`, `zsh/`, `bash/` trees and bundled `plugins/`. Only an absolute value counts. |
| `XDG_RUNTIME_DIR` | unset | Runtime root `$XDG_RUNTIME_DIR/gpy`: the socket and the shell registry. |
| `HOME` | passwd entry | Fallback for the config, cache and data roots when the XDG variables are unset or not absolute. An empty `HOME` counts as unset. With no usable home there is no `/tmp/gpy` or relative fallback: GPY fails closed (see [Troubleshooting](troubleshooting.md#no-usable-home-directory)). |
| `GPY_AGENT_SOCKET_PATH` | under the runtime root | Overrides the socket path alone. Every command and shell must see the same value. Must be absolute. See [below](#gpy_agent_socket_path). |
| `GPY_BUNDLED_PLUGIN_DIR` | `$XDG_DATA_HOME/gpy/plugins` | Directory holding the bundled plugins (`username`, `hostname`). `gpy setup` installs them only into the default location, so a directory set here must already hold them. Must be absolute. See [Plugin Framework](../dev/plugins.md#bundled-plugins). |
| `VISUAL`, `EDITOR` | platform editor | The editor `gpy config open` launches, in that order. |

### GPY_AGENT_SOCKET_PATH

Overrides the socket path alone; the runtime root is unchanged. Every command and every shell must see the same value, so export it before the shell integration loads. Every socket, default or override, also gets a `<socket>.lock` start lock next to it. Its directory must be a real directory you own (see [`gpy start`](cli-reference.md#gpy-start)).

### Absolute paths only

`GPY_CONFIG_PATH`, `GPY_AGENT_SOCKET_PATH`, `GPY_BUNDLED_PLUGIN_DIR` and `GPY_DEBUG_LOG` must be absolute paths. Each command, each prompt and the agent (which runs in `/`) would resolve a relative one against its own directory, so a shell that changes directory would reach a different socket or config file each time. A relative value is ignored as if unset: a command that reads it prints a one-line `Warning: [env] ignoring GPY_…` on stderr and appends it to the warning log, once per process and not again while it is the newest entry of that log, and `gpy doctor` flags the variable. The prompt prints each such warning (and any other, such as an unrecognised flag value) once per shell session, while the warning log keeps recording it. A relative `--socket` on the command line is still made absolute against the directory the command runs in.

`gpy debug paths` prints what the path variables resolve to on the current machine.

---

## Prompt

Read by `gpy prompt` on every prompt, in all three shells. Export them in `config.fish`, `.zshrc` or `.bashrc`. A number that is not a non-negative integer falls back to the default.

| Variable | Default | Effect |
|---|---|---|
| `GPY_IPC_TIMEOUT_MS` | `150` | How long a prompt waits for the agent's reply, in milliseconds. A late reply omits that segment for the prompt. |
| `GPY_IPC_COLD_TIMEOUT_MS` | `500` | The same wait when the prompt has nothing to show yet for a segment. Never shorter than `GPY_IPC_TIMEOUT_MS`. |
| `GPY_GIT_INSTANT_CACHE_TTL_SECONDS` | `5` | Seconds the git instant-cache entry counts as fresh. See [Prompt freshness](#prompt-freshness). |
| `GPY_LANGUAGE_CACHE_TTL_SECONDS` | `30` | The same for the language instant-cache entry. |
| `GPY_SHOW_STATUS` | on | `0` hides the standalone `✔`/`✖` exit-status indicator before the prompt symbol. See [below](#gpy_show_status). |
| `GPY_AGENT_ENABLED` | on | Overrides `agent.enabled`. Off stops `gpy prompt` from starting, registering with or supervising an agent. |
| `GPY_AGENT_SUPERVISOR_ENABLED` | on | Overrides `agent.supervisor.enabled`. |
| `GPY_AGENT_SUPERVISOR_CHECK_INTERVAL_SECONDS` | from config | Overrides `agent.supervisor.check_interval_seconds`; `0` checks on every prompt. Not range-checked. |
| `GPY_AGENT_SUPERVISOR_MAX_RESTART_ATTEMPTS` | from config | Overrides `agent.supervisor.max_restart_attempts`; `0` never restarts. Not range-checked. |
| `GPY_DEBUG` | off | A true value turns on debug output on stderr. |

### GPY_SHOW_STATUS

The indicator is never shown while the agent renders the prompt symbol (that symbol is already coloured by the exit status), so this matters mainly when the agent is unavailable.

### Agent variables

A value you export for `GPY_AGENT_ENABLED`, `GPY_AGENT_SUPERVISOR_ENABLED`, `GPY_AGENT_SUPERVISOR_CHECK_INTERVAL_SECONDS` or `GPY_AGENT_SUPERVISOR_MAX_RESTART_ATTEMPTS` beats the matching key in `[agent]` or `[agent.supervisor]` of `config.toml`. The keys, their defaults and ranges are in the [Configuration Reference](configuration-reference.md#agent).

---

## Agent tuning and diagnostics

Read by the agent. Each is off, or at the default shown, unless set.

| Variable | Default | Effect |
|---|---|---|
| `GPY_PROFILE` | off | A true value appends to `profile.log` in the cache directory (`~/.cache/gpy`) a `pid=… timer=<operation> elapsed_us=…` line per timed operation (git scans; a git command's line also gives git's own time `git_main_us`, the start-up rest `git_startup_us` and the program run `git_program`, for which GPY sets `GIT_TRACE2` on its git commands), and one line per `gpy prompt`: `key=value` fields in microseconds for each phase (`config_load_us`, `theme_load_us`, `palette_us`, `fs_probe_us`, `git_cache_us`, `ipc_wait_us`, `oneshot_us`, `refresh_us`, `scripts_us`, `compose_us`, `session_finish_us`, …), `theme_resolve_us` and `theme_parse_us` (the parts of `theme_load_us`) and `plugin_discovery_us`, each with a `_calls` count, `total_us`, `git=hit\|stale\|variant\|miss`, and `startup_us`, the time from the shell launching `gpy` to the process starting its work, split into `spawn_us` (to the start of `main`) and `args_us` (argument parsing up to the prompt work) (Bash 5+ and Zsh with no setup; Fish needs `perl`). The shell reads the variable at each prompt. The log rotates at 256 KiB. See `docs/dev/performance/benchmarking.md`. |
| `GPY_DEBUG_LOG` | unset | File path of the agent's trace log; must be absolute (see [above](#absolute-paths-only)). Warnings go to it too; without it they go to `~/.cache/gpy/agent.log`. |
| `GPY_DISABLE_WATCHER` | off | A true value skips the git/language file watcher at agent startup. See [below](#gpy_disable_watcher). |
| `GPY_THEME_WATCH_POLL_MS` | off | Positive integer: also poll the active theme's files on this interval; the theme is re-resolved only when a directory listing or plugin manifest changes. `0` or unset: notifications only. |
| `GPY_CONFIG_WATCH_POLL_MS` | off | The same for `config.toml`, floored at the 1-second config debounce. It checks `config.toml` only, so palette edits still need file notifications. The fix when editing the file never applies until `gpy restart`. |
| `GPY_RECONCILE_INTERVAL_SECS` | `45` | Seconds between reconcile scans of all watched repositories; capped at `86400`. While unset, quiet repositories are scanned less often. See [Prompt freshness](#prompt-freshness). |
| `GPY_WATCH_FORCE_POLL` | off | A true value starts the watchers on the polling backend with no health probe. See [below](#watcher-backends). |
| `GPY_WATCH_PROBE_MS` | `2000` | Milliseconds the native watcher gets to deliver its probe event before polling replaces it. `0` disables the probe. |
| `GPY_WATCH_POLL_MS` | `2000` | Interval of the polling backend, once armed or forced. See [below](#watcher-backends). |
| `GPY_DEBOUNCE_MS` | `100` | Debounce window for the git/language watcher; coalesces bursts of events into one reconcile. |
| `GPY_WATCH_WORKTREE` | on | Overrides `git.watch_worktree`. See [below](#gpy_watch_worktree). |

### GPY_DISABLE_WATCHER

Skips only the git/language repository watcher. It does not affect the theme and config hot-reload watchers. Use it to rule the watcher in or out as the cause of a hang or high CPU. See [Troubleshooting](troubleshooting.md#how-live-updates-work).

### Watcher backends

The agent starts native (`FSEvents` or `inotify`) and swaps to polling only if the probe sees nothing. Use `GPY_WATCH_FORCE_POLL` for a machine known to deliver no events, such as a repository on a WSL `/mnt/<drive>` or a network mount. Each poll tick stat-walks every watched root. Poll mode never compares file contents: git metadata is compared by size, nanosecond mtime, inode and ctime, and `objects`, `logs`, `hooks`, `refs` and `tags` are not polled, so a working-tree file rewritten within the same second at the same size shows at the next prompt instead of live. Ignored directories are not polled. The polled set follows your ignore rules: after an edit to a `.gitignore` or `info/exclude`, or a change of the excludes file or case setting, a directory that is no longer ignored is polled and one that became ignored is dropped.

### GPY_WATCH_WORKTREE

An explicit recognised value always wins over `git.watch_worktree`; an unrecognised one is ignored with a warning and the config key decides. Newly registered repositories pick up the change; existing watches keep their setting until re-registration (a `cd` or an agent restart). Turn it off on very large or slow-to-stat working trees. With it off, pure working-tree changes touch nothing under `.git`, so dirty and untracked state shows up only on the next `.git` write or the reconcile scan; lower `GPY_RECONCILE_INTERVAL_SECS` to bound that lag.

---

## Setup

Read by `gpy setup`.

| Variable | Default | Effect |
|---|---|---|
| `GPY_NERD_FONT` | detect | What to assume about icons instead of asking. See [below](#gpy_nerd_font). |
| `GPY_SHELL` | `$SHELL` | Which shell `gpy setup` wires when `--shell` is absent: `fish`, `zsh` or `bash`. The installers read it too ([Installation](../INSTALL.md#environment-variables)). |
| `ZDOTDIR` | `~` | Directory of the Zsh `.zshrc` that `gpy setup --shell zsh` writes the GPY block to. |
| `GPY_SHARE_DIR` | beside the binary | Where `gpy setup` finds the `fish/`, `zsh/` and `bash/` trees, after `--from`. |

### GPY_NERD_FONT

- `1`, `true`, `yes`, `on` force a Nerd Font; `0`, `false`, `no`, `off` force none.
- `nerd` is a Nerd Font; `none` and `ascii` are none.
- `unknown` says fonts cannot be detected, which forces ASCII icons.
- `auto` detects.

Anything else is ignored with one warning and falls through to detection. A recognised value other than `auto` skips the confirmation prompt. Under WSL detection always reports `unknown` (the terminal's fonts are on the Windows side), so set this to answer for it. `gpy doctor` lists the effective value in its "Agent tuning" section.

---

## Output and terminal

| Variable | Default | Effect |
|---|---|---|
| `GPY_COLOR_DEPTH` | detect | `truecolor` (or `24bit`), `256`, `16` or `none`, case-insensitive; anything else is ignored. See [below](#gpy_color_depth). |
| `NO_COLOR` | unset | A non-empty value makes `gpy` command output (and `gpy doctor`) use ASCII status markers instead of emoji. Prompt colours are not affected. |
| `TERM` | from the terminal | `dumb` turns off emoji in `gpy` command output. `TERM=linux` makes the prompt use 256 colours. |

### GPY_COLOR_DEPTH

The prompt is drawn in 24-bit colour. Without this variable `gpy prompt` drops to 256 colours only when `TERM_PROGRAM=Apple_Terminal` or `TERM=linux`; every other terminal gets truecolor, so a terminal without 24-bit support needs `GPY_COLOR_DEPTH=256` or `16`. `none` drops colour codes and keeps text attributes such as bold. `gpy prompt` reads it on every prompt and fits the whole prompt to it, the git and language segments the agent renders included: the agent always renders 24-bit colour, so each terminal gets its own depth whichever terminal started the agent, and a change applies at the next prompt without restarting the agent. `gpy-agent oneshot` reads it too.

---

## Prompt freshness

Three timers decide how stale a segment can be:

- **Shell, 5 s.** The shell shows a git entry the agent confirmed within `GPY_GIT_INSTANT_CACHE_TTL_SECONDS` (5 s) at once, and refreshes it in the background after that. The language entry uses `GPY_LANGUAGE_CACHE_TTL_SECONDS` (30 s). An entry stamped in the future, which is what the system clock stepping back leaves, counts as stale.
- **Agent, 30 s, 2 s and 150 ms.** The agent reuses its git status for 30 s from its last full scan, and never recomputes it within 150 ms of its previous update of any kind. A status scanned while the repository was unwatched (no live watch, `agent.live_updates = false`, or the watcher failed to start) is reused for up to 2 s instead of being rescanned every prompt; an invalidation or a full-scan change event ends that reuse at once. Reusing it does not confirm the shell's entry, whose 5 s run from the scan. None of these values is tunable.
- **Reconcile, 45 s to 4.5 min.** The agent rescans watched repositories to catch events the watcher missed. A repository is rescanned every 45 s until a rescan finds nothing new; then, while its working tree is watched and nothing is reported, after 90 s, 3 min and every 4.5 min from there. A reported change, or a rescan that finds one, returns it to 45 s. A prompt still refreshes its git entry as described above, whatever the reconcile interval. Setting `GPY_RECONCILE_INTERVAL_SECS` rescans every watched repository at that interval, with no backoff.

In an unwatched repository only a prompt can find a change. The first prompt drawn 5 s or more after the last scan still shows the old git entry and starts a new scan; the first prompt after that scan shows the change. Prompts drawn sooner can miss a change made just after a scan.
