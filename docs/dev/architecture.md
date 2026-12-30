# GPY Architecture Overview

For new contributors and maintainers. Invariants and edge cases live in the
module docs of `gpy-agent/src/`.

## What is GPY?

GPY is a two-process system for fast, live-updating prompts in Fish, Zsh and
Bash:

```
┌──────────────────┐  gpy prompt <shell>  ┌───────────────┐                  ┌─────────────────┐
│  Shell Process   │ ── one exec per ────→│  gpy (binary) │ ←── IPC (JSON) ─→│   Rust Agent    │
│  Fish/Zsh/Bash   │       prompt         │  draws prompt │                  │ (heavy lifting) │
│  (thin wrapper)  │ ←── prompt text ─────│               │                  │                 │
└──────────────────┘                      └───────────────┘                  └─────────────────┘
       ↑                                                                             │
       └──────────────────────────── SIGURG doorbell ───────────────────────────────┘
                                    (live updates; ADR-0007)
```

The shell does as little as possible. Each prompt is one `gpy prompt <shell>`
process that draws the whole prompt from the agent's rendered caches. A
background agent keeps those caches fresh and signals the shell when they change.

## Core concepts

### The shell, `gpy prompt` and the agent

**Shell wrappers** (`bash/gpy.bash`, `zsh/gpy.zsh`,
`fish/conf.d/gpy_init.fish` with `fish/functions/fish_prompt.fish`):

- time and count commands (Bash: an expansion in `PS0`, so the user's `DEBUG`
  trap is never touched; Zsh: `preexec`/`precmd`; Fish: `fish_postexec` and
  `$CMD_DURATION`);
- call `gpy prompt <shell> --status N --pid $$ --cmd COUNT [--duration-ms MS]
  --shell-version V` and use its output as the prompt;
- repaint on SIGURG, swap in the transient line on Enter, and run
  `gpy prompt <shell> --exit --pid $$` at exit;
- show a bare `❯ ` when the binary is missing or fails.

**`gpy prompt`** (`gpy-agent/src/prompt/`):

- reads `config.toml` and the theme on every prompt, so an edit shows at the
  next one;
- draws every built-in segment, the prompt character and the transient line;
- serves git and language segments from the instant prompt cache, asks the agent
  on a miss (`prompt/link.rs`), and does the `gpy-agent oneshot` work in process
  when the agent is disabled or unreachable;
- runs script segments through the embedded runner `prompt/g_runner.bash`, in
  one Bash 4+ child per due prompt (`prompt/script.rs`);
- keeps the shell's lifecycle (`prompt/session.rs`): starts the agent,
  registers the shell, reports a changed directory or repository, restarts a
  dead agent (capped by `[agent.supervisor]`), consumes the agent's flag files
  and unregisters on exit. Its state is in
  `<runtime root>/refresh-throttle/<pid>.*`.

**Agent** (`gpy-agent start`): a daemon that serves IPC over a Unix socket,
watches repositories, keeps the instant prompt cache fresh and sends SIGURG to
[the shells a change concerns](#live-updates-across-shells).

### Request/response flow

```
1. gpy prompt reads <cache dir>/instant-prompts/<key>.<variant>.<token>.<ext>
     hit, fresh: use the file; no IPC
     hit, stale: use the file and send a throttled background refresh
     miss:       continue, with the cold reply budget
2. {"op":"git","cwd":…,"format":"bash-prompt"}\n over the Unix socket → agent
3. the agent validates the path, reuses a fresh GitStatusCache entry or runs
   git status --porcelain=v2, renders with the theme and writes the cache file
4. one line of rendered text comes back; gpy prompt places it in the prompt
```

With the agent disabled, or after a `{"error"…}` reply, `gpy prompt` does the
oneshot work in process, at most once per prompt. The `directory`, `duration`,
`character`, `clock` and `status` segments are always drawn in process.

### Instant prompt cache

`InstantPromptCache` (`gpy-agent/src/cache/instant_prompt/`) holds the rendered
git and language segments. Files are
`<cache dir>/instant-prompts/{key}.{variant}.{token}.{ext}` (default cache dir
`~/.cache/gpy`):

| Part | Meaning |
|---|---|
| `key` | the project root escaped to lowercase ASCII, so roots differing in case or Unicode form never share a file; long keys are split into directories (`key.rs`) |
| `variant` | segment and position (`git`, `git_first`, `git_last`, `git_first_last`, same for `lang`); `git_bg` and `lang_bg` hold the background colour the next pill's chevron needs |
| `token` | the previous segment's background colour (`none` if none). Language files for a shell with a virtualenv add a hash of its path |
| `ext` | dialect: `ansi`, `zsh`, `bash` |

A `{key}.lang.any-entry.{ext}` marker records whether the language segment draws
anything, so the prompt does not scan the directory to find out.

- The agent writes files on a request, a background refresh, a watcher event and
  a theme or config change (before it rings the shells).
- A git file is stale after 5 s (`GPY_GIT_INSTANT_CACHE_TTL_SECONDS`), a
  language file after 30 s (`GPY_LANGUAGE_CACHE_TTL_SECONDS`). A stale file is
  still served and triggers a refresh.
- With no agent listening, a stale git file is replaced by an in-process scan.
  Missing or stale language entries are detected in process; with
  `language.show_versions` on, version probes included, the wait is capped at
  `GPY_IPC_COLD_TIMEOUT_MS`, past which the segment is left out. A connected
  agent that is late is never replaced by a scan.
- Files unused for 14 days are removed at agent start and hourly. Files the
  agent cannot refresh are cleared at start.

Its latency budget is described in
[benchmarking.md](performance/benchmarking.md#mechanisms-behind-the-cached-prompt-budget).

## Multi-shell architecture

### One prompt path

All three shells share one renderer. The dialect decides escaping and output
shape:

| Dialect | Output | Escaping |
|---|---|---|
| `bash` | `PS1` | SGR inside `\[ \]`; `promptvars` escaping; the clock is a live `\D{…}` |
| `zsh` | `PROMPT`, 0x1F, the transient line | SGR inside `%{ %}`; `%%`; the clock is a live `%D{…}`; the wrapper doubles `!` under `prompt_bang` |
| `fish` | the prompt, 0x1F, the transient line | plain SGR; the binary draws the clock time |

The transient line stays in scrollback once a command is submitted. With
`ui.transient_prompt` on it is the clock time (if the clock is enabled) and the
prompt symbol. With it off and the clock enabled, it is the whole prompt; with
both off the shell leaves the prompt alone.

Every data request names a `format`
(`gpy-agent/src/formatter/mod.rs`):

| Format | Used by | Reply |
|---|---|---|
| `ansi` | `gpy prompt fish` | one line with ANSI SGR escapes |
| `zsh-prompt` | `gpy prompt zsh` | SGR inside `%{ %}` |
| `bash-prompt` | `gpy prompt bash` | SGR inside `\[ \]` |
| `json` | `gpy-agent oneshot` default and tooling | an object per `gpy-agent/schemas/response.json` |

### Shell-specific constraints

| Topic | Bash | Zsh | Fish |
|---|---|---|---|
| Shell options touched | `shopt -s promptvars` on every prompt | `setopt prompt_subst prompt_percent` at load; hooks use `emulate -L zsh`; `prompt_bang` left as set | none |
| Interactive guard | none: sourcing `gpy.bash` loads it | none: sourcing `gpy.zsh` loads it | `conf.d/gpy_init.fish` returns unless `status is-interactive` |
| Duration | `EPOCHREALTIME` (Bash 5+); on 4.4, GNU `date +%s%N`, else whole seconds | `EPOCHREALTIME` | `$CMD_DURATION` |
| Idle repaint | none: the next prompt shows fresh data | `TRAPURG` re-runs `gpy prompt`, then `zle reset-prompt` | SIGURG handler bumps `$__gpy_repaint_trigger`; a variable handler runs `commandline -f force-repaint` |
| Transient line | none | `zle-line-finish` | `fish_prompt --final-rendering` (Fish 4.2+) |

Script segments run the same way in all three: in a Bash 4+ child from `PATH`
(else `/bin/bash`), seeing only exported variables. See
[bash-limitations.md](../user/bash-limitations.md) and the
[shell feature matrix](../user/compatibility.md#shell-feature-matrix).

### Live updates across shells

The agent sends only SIGURG
([ADR-0007](adr/adr-0007-sigurg-doorbell-notifications.md)), which is ignored by
default, so a shell without a handler is never killed. Meaning travels in empty
flag files in `<runtime root>/shells/`, written before the signal:
`<pid>.reregister` (the agent restarted) and `<pid>.reload` (theme or config
changed). The next `gpy prompt` for that shell consumes them; a reload also
re-runs script segments with their circuit breakers reset.

The agent rings only when rendered cache output changed. With
`agent.live_updates = false`, requests never ring; reload and re-register rings
still do.

After `git commit` in terminal A: the watcher sees `.git` change, the agent
waits out the debounce, runs `git status`, updates the cache and signals the
shells in that repository, and they repaint. A shell in terminal A may first draw
the old status and repaint shortly after.

A repository change rings the shells whose *nearest enclosing worktree* it is,
and only those shells count as subscribers (the same rule decides whether an
event is scanned and whether CI is asked). Nested repositories, linked worktrees
and parent directories are not rung. A superproject is rung when a submodule
changes. Outside a worktree a shell rings for changes at or above its directory,
and a shell registered without a directory rings for everything.

### Shared configuration

```
~/.config/gpy/
  ├── config.toml    # shared by all shells
  └── themes/        # optional user themes (<name>.toml), selected by ui.theme
~/.local/share/gpy/  # installed by gpy setup ($XDG_DATA_HOME/gpy)
  ├── fish/ zsh/ bash/   # one tree per shell
  └── plugins/           # bundled script plugins (username, hostname)
```

## System architecture

### Components

```
Shell: prompt hook → gpy prompt <shell> → cache files / socket
                            ▲                     │
                     SIGURG │                     │ JSON
                            │                     ▼
Agent: IPC server ─┐
       watcher ────┼─ tokio::select! loop ─ git, detection and instant caches,
       timers  ────┘                        client directory, CI board
```

| Module (`gpy-agent/src/`) | Contents |
|---|---|
| `bin/gpy.rs`, `main.rs` | the `gpy` and `gpy-agent` binaries |
| `commands/` | CLI commands |
| `prompt/` | `gpy prompt`: the renderer, agent link, shell session, script runner |
| `agent/` | the daemon: event loop, event handlers, lifecycle, oneshot |
| `ipc/` | wire protocol, server, handlers, single-flight jobs, client registry and doorbell |
| `watcher/` | `notify` integration, debouncer, multi-repository watches, hot reload |
| `git/` | status cache and the git subprocess backend |
| `language/` | detection (with linguist tables), version probes and their caches |
| `ci/` | CI status through `gh` and `glab` |
| `cache/` | bounded maps, cache policy, instant prompt cache |
| `formatter/` | turns segment data into JSON or prompt text |
| `template/` | Starship-compatible prompt template engine |
| `config/`, `theme/`, `palette/` | TOML loading, validation and reload |
| `plugin/` | plugin manifests, discovery and trust |
| `import/` | theme importers |
| `security.rs`, `paths.rs`, `env_config.rs`, `error.rs` | path validation, directories and socket path, environment variables, errors |

## Threading model

The agent runs a multi-threaded tokio runtime. `Agent::start_background`
(`agent/mod.rs`) is one `tokio::select!` loop with these arms:

| Arm | Fires |
|---|---|
| IPC server task | the server stopped; the agent exits |
| shutdown signal | SIGINT or SIGTERM |
| `rearm_timers` | a reload changed whether the clock or CI timers are needed |
| clock tick | each second; armed only with `agent.live_updates` on and the clock segment enabled |
| CI tick | every 5 s; armed only with `agent.live_updates` and `git.ci_enabled` on |
| pruning timer | 60 s: drop dead shells, re-signal live ones missing from the registry |
| cache sweep timer | 1 h: remove old instant-prompt files |
| reconcile timer | 45 s (`GPY_RECONCILE_INTERVAL_SECS`): rescan to catch events the watcher dropped; quiet repositories are checked as rarely as every 6th tick; does nothing with live updates off |

Git and language work runs in `spawn_blocking`. Outside the runtime are plain
threads: the `notify` event thread; a debounce flush thread, which sleeps until
the next deadline or event and hands expired events to a fixed pool of 4
dispatch workers (`watcher/coordinator/mod.rs`); the config and theme
hot-reload watcher (`watcher/hot_reload.rs`); polling fallbacks for filesystems
without native events; and up to 4 CI query threads.

### Shared state

Shared state is behind `Arc` with internal locks or atomics. Change it only
through its owner's methods; `agent/` coordinates between modules.

| State | Owner | Rule |
|---|---|---|
| Git status cache | `git::cache::GitStatusCache` | publish scans with `apply_full_scan` or `update_paths_canonical` |
| Client registry | `ipc::registry::ClientDirectory` | `register`, `unregister`, `notify_*` |
| Repository watcher | `watcher::multi_repo::MultiRepoWatcher` | only the agent creates it (`agent/events/reload.rs`); handlers register repositories through the shared slot |
| Configuration | `config::manager::ConfigManager` | call `get()` for a snapshot; never store a `Config` |
| Theme | `theme::manager::ThemeManager` | call `get()`; never cache theme values |
| Version cache | `language::version` (global) | use `lookup_version_at`; the IPC request path never probes (`ProbePolicy::CachedOnly`, [ADR-0009](adr/adr-0009-deferred-language-version-probes.md)) |
| Instant prompt cache | `cache::instant_prompt` | write git and language entries through `publish_git` and `publish_language` |

## Key data flows

### Git status after a file change

```
notify event
  ↓ filtered: in .git, only files that can change the status (HEAD, index, refs/…)
debouncer: coalesces per repository until quiet for 100 ms (GPY_DEBOUNCE_MS),
           at most 1 s
  ↓ a dispatch worker
agent::events::handle_file_event
  ↓ git status, merged into the cache
SIGURG to the repository's shells, only if rendered output changed
```

A change to named files runs a pathspec `git status` and merges it into the
cached status. A change that can affect other files (`.gitignore`,
`.gitattributes`, `.gitmodules`, anything in `.git`), or a result that may hold
half a rename, gets a full scan (`git/incremental.rs`). More than 32 paths in
one event also mean a full scan.

### Clock

`handle_clock_tick` signals every registered shell, each second when
`show_seconds` is set and once a minute otherwise.

### CI status

With `git.ci_enabled` (off by default) and `agent.live_updates` on, the agent
asks GitHub through `gh` or GitLab through `glab` about the checked-out commit of
repositories that have a shell in them
([ADR-0013](adr/adr-0013-ci-status-through-forge-clis.md)). Only `github.com`,
`gitlab.com` and hosts in `git.ci_hosts` are asked. Results are cached per
repository and commit (`ci/board.rs`), and the git entry is rendered with them
as `$ci`. No prompt or IPC request waits for a query.

## IPC Protocol Specification

JSON requests over a Unix stream socket, one per line. Any client that can write
JSON to a socket can use it.

### Transport Layer

**Socket path** (`paths::SocketPath`, `paths::runtime_root_for`):

- Override: `--socket <path>` on `gpy-agent start`/`stop`/`status`/`config reload`,
  or `$GPY_AGENT_SOCKET_PATH` (empty counts as unset). There is no `config.toml`
  key. `gpy debug paths` prints the path in use.
- Default: `<runtime root>/gpy.sock`, the root being the first of
  `$XDG_RUNTIME_DIR/gpy`, `$XDG_CACHE_HOME/gpy` and `$HOME/.cache/gpy`;
  relative `XDG_*` values are ignored. There is no `/tmp` fallback: with none
  usable, `start` exits 1 and `status` exits 4, though an explicit socket path
  still works. Only `start` creates the default directory.
- The path must fit the socket limit (103 bytes on macOS, 107 on Linux).

**Replies** are one line: rendered text for the prompt formats, a JSON object for
`json` requests and control ops. A connection may carry several requests.

**Refusals** (bad JSON, unknown op, missing field, denylisted or invalid path)
get `{"error":"Parse error: ..."}` in every format. `gpy prompt` treats that as
permanent and does the work in process. An empty line means the agent is alive
but late: the segment is left out and no oneshot work is done.

**Security:** the socket is `0600`. Its directory must be a real directory owned
by the user; a group- or world-writable one is set to `0700` if it is the default
runtime root and refused if it came from `--socket` or the variable
(`ipc/server/socket_dir.rs`). There is no handshake or peer-credential check, so
any process running as the user can connect.

### Operations

`git` `lang` `directory` `clock` `duration` `character` `exit_status` `ping`
`status` `shutdown` `config_reload` `register` `unregister` `workspace`

`exit_status` renders the status segment; `status` is the health check. The
pill-drawing ops (`git`, `lang`, `directory`, `clock`, `duration`,
`exit_status`) take `is_first`, `is_last` and `prev_bg`, so the agent can shape
the caps. Fields, formats and replies are in
[`gpy-agent/schemas/README.md`](../../gpy-agent/schemas/README.md).

`PROTOCOL_VERSION` (`ipc/protocol/mod.rs`) has no negotiation: `gpy-agent start`
replaces a running agent that reports another protocol.

## Design decisions

**Unix domain sockets**: bidirectional, stream-based, protected by filesystem
permissions and in the standard library. Named pipes are awkward for
request/response, shared memory needs its own synchronization, and HTTP needs a
server.

**The git CLI**: GPY began on `gix` and moved to `git status --porcelain=v2
--branch` because `gix` lacked sparse checkout and submodule support that real
repositories need ([ADR-0003](adr/adr-0003-gix-for-git-operations.md),
[design-decisions.md](design-decisions.md)). The CLI brings git's own
optimizations such as `core.untrackedCache`. Every command runs with
`core.fsmonitor`, hooks and signature checks off, and repository-local filter
drivers are redefined for the commands that read file content
([security model](security-model.md#subprocesses)).

**Debouncing and cooldown**: the 100 ms debounce turns the several writes of one
`git commit` into one scan and one signal. The 150 ms cache cooldown skips a
second git query when a file event and an IPC request arrive together.

**tokio**: the IPC server, timers and signals are async. File watching uses
threads.

## Security Model

See [security-model.md](security-model.md) for trust boundaries, threats and
defenses.

## Caching and performance

Every path-keyed cache is bounded by entry count, and git file detail by bytes.

| Cache | Bound | Freshness |
|---|---|---|
| Git status (`git/cache.rs`) | 512 repositories; 10 MiB of per-file detail | 30 s from the last full scan. Without a live watch, a scan is reused for 2 s |
| Language detection (`language/detection_cache.rs`) | 512 directories | re-detected after 30 s when git status or `HEAD` changed; unchanged, after 5 min if the tree changed or is not watched, else 1 h |
| Version and mise | 1024 versions, as many failures | `language.cache_ttl_hours` (24); failures 1 min. Keyed also on version files (`.python-version`, `go.mod`, mise config, …) up to `$HOME`, so an edit is probed again at the next language refresh |
| Instant prompt files | 14-day age sweep | [above](#instant-prompt-cache) |

Latency, memory and idle CPU budgets are in `benchmarks/perf-budgets.json`; how
they are measured and enforced is in
[benchmarking.md](performance/benchmarking.md).

## Configuration and hot reload

### Loading Hierarchy

1. `$GPY_CONFIG_PATH`, when set and absolute: the only config file, created
   there if absent. A relative value is ignored with a warning.
2. `$XDG_CONFIG_HOME/gpy/config.toml`
3. `~/.config/gpy/config.toml`
4. built-in defaults

Of 2 and 3, the first existing file wins (`config/location.rs`). `ui.theme`
names a theme, looked up in `~/.config/gpy/themes/`, then plugins, then the
built-ins (`default`, `text`, `starship`). Keys are in the
[Configuration Reference](../user/configuration-reference.md).

### Hot reload

A running agent applies theme, palette and config changes without a restart. A
config file that does not load keeps the last good one.

A reload is a SIGURG preceded by a `<pid>.reload` flag. Rules for changes here:

- Send it for every config change that affects rendering, including one that
  only disables a segment. `gpy prompt` rereads the config anyway; the ring
  repaints idle prompts and resets script circuit breakers. Settings that render
  nothing (`agent.timeout_seconds`, `agent.supervisor`) ring nothing. A missed
  ring leaves stale segment lists and delimiters.
- Do not detect config changes from a shell hook such as `--on-event
  fish_prompt`; it races the agent's watcher.
- In Fish, repaint through the variable handler, not with `commandline -f` in
  the signal handler, and never with `commandline -f execute` (blank prompt
  lines). Register one signal handler, or the prompt repaints twice.

Reload delivery is covered by `gpy-agent/tests/config_hot_reload_tests.rs`.

## Testing

Unit tests are in Rust beside the code, golden prompts in
`tests/bash/prompt_golden.test.bash` pin every dialect and built-in theme,
wrapper tests cover each shell's hooks, and end-to-end tests run real shells on a
pseudo-terminal against a real agent. `just test` runs the Rust and shell suites
and `just lint` the lints. See [Testing Tiers](testing.md),
[`tests/fish/README.md`](../../tests/fish/README.md) and
[`gpy-agent/tests/README.md`](../../gpy-agent/tests/README.md).

## Common changes

### Adding a segment

Follow [add-new-segment.md](add-new-segment.md). A bundled script plugin under
`plugins/<id>/` is the default and needs no Rust. An agent-rendered segment needs
an issue and maintainer approval first; it is rendered in `ipc/` and
`formatter/`, drawn in `prompt/mod.rs` (`would_render`, `segment`), listed in
`ui.enabled_segments`, covered by golden cases (`GPY_UPDATE_GOLDEN=1`
regenerates them; review the diff) and tested with and without the agent.

### Modifying the IPC protocol

1. Add the op to `Op::ALL` in `ipc/wire.rs` (the only list of op names) and to
   the `Message` enum in `ipc/mod.rs`.
2. Handle it in `into_message` (`ipc/protocol/mod.rs`) and route it in
   `HandlerRegistry::route` (`ipc/handlers/mod.rs`).
3. Update `gpy-agent/schemas/` (`message.json`, `response.json`);
   `schema_validation_tests.rs` checks them against the code.
4. Update `prompt/link.rs` if `gpy prompt` sends the op.
5. Bump `PROTOCOL_VERSION` if the change is incompatible.

### Debugging cache and watcher problems

```bash
GPY_DEBUG_LOG=/tmp/gpy-debug.log gpy start
tail -f /tmp/gpy-debug.log    # cache hits and misses, cooldowns, watcher events, signals

gpy status
gpy doctor
# ping the socket (path from `gpy debug paths`)
socat -T 1 - UNIX-CONNECT:"$XDG_RUNTIME_DIR/gpy/gpy.sock" <<< '{"op":"ping"}'
```

For timings, use the profiling sections of
[benchmarking.md](performance/benchmarking.md#per-prompt-phase-timing).
