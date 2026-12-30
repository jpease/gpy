# Background Agent Behavior

How clients find `gpy-agent`, what wakes it, and what it costs while idle.

## Socket

The `gpy` CLI (including `gpy prompt`, which all three shells call) and `gpy-agent` subcommands talk to the agent over a Unix domain socket. `gpy status` shows its path, chosen in this order:

1. `--socket`
2. `$GPY_AGENT_SOCKET_PATH`
3. `$XDG_RUNTIME_DIR/gpy/gpy.sock`
4. `$XDG_CACHE_HOME/gpy/gpy.sock`
5. `~/.cache/gpy/gpy.sock`

There is no `/tmp/gpy` fallback: with none of these usable, `gpy-agent start` exits 1 and `status` exits 4.

`gpy-agent start` holds an exclusive lock on `<socket>.lock` until the new daemon has bound the socket, so concurrent starts on one socket run one at a time.

## What wakes the agent

Besides client requests and shutdown signals, the agent wakes for these timers:

| Timer | Period | Runs when | Does |
|---|---|---|---|
| Clock | each second | `agent.live_updates` is on and the clock segment is enabled | Signals registered shells every second if the clock shows seconds, else once a minute |
| CI poll | 5 s | `agent.live_updates` and `git.ci_enabled` are on | Runs the CI queries that are due |
| Client pruning | 60 s | Always | Drops shells whose process has exited, releases idle repository watches and re-signals live shells missing from the registry |
| Cache sweep | 1 h | Always | Removes old instant-prompt cache files |
| Reconcile | 45 s | `agent.live_updates` is on | Rescans watched repositories for changes the OS watcher dropped, and signals shells only on a real diff |

A config reload that turns the clock or CI polling on or off takes effect at once.

The reconcile scan backs off a repository whose working tree has a live watch and whose last scan found nothing new: scans come 90 s, 3 min, then 4.5 min apart. A watcher event or a found change restores the 45 s pace. `GPY_RECONCILE_INTERVAL_SECS` changes the interval and turns the backoff off.

## Idle cost

The agent blocks until a request, file event or timer arrives, so idle CPU use is near zero. The file watcher uses FSEvents on macOS and inotify on Linux, on its own threads. It polls only as a fallback: `GPY_WATCH_FORCE_POLL`, a failed event-delivery test (see [Live Updates](live-updates.md)), or `GPY_CONFIG_WATCH_POLL_MS`/`GPY_THEME_WATCH_POLL_MS`.

Memory use grows mainly with the number of cached Git repositories.

All coordination between subsystems (file change, cache invalidation, client signal) is in `gpy-agent/src/agent/`.
