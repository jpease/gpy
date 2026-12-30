# Live updates

How the agent notices a change and gets it onto an idle prompt. For fixing a prompt
that does not update, see
[Troubleshooting](../user/troubleshooting.md#git-status-is-out-of-date).

## How live updates work

The agent watches, through FSEvents on macOS and inotify on Linux (the `notify`
crate):

- the repositories shells are in
- `config.toml`, the active palette and the user themes directory
- the active theme's files, including every theme an overlay extends

After a change it updates its cache and sends `SIGURG` to the registered shells.
Fish and Zsh repaint; Bash ignores the signal and reads the new state at its next
prompt.

A plain `SIGURG` means "repaint". To ask for a config or theme reload, or for the
shell to register again, the agent first writes an empty `<pid>.reload` or
`<pid>.reregister` file in the runtime `shells/` directory. The default action for
`SIGURG` is to ignore it, so a shell that has not installed its handler yet, for
example just after `exec fish`, is not killed.

A shell registers after drawing its first prompt, so updates reach it from then on.
[ADR-0007](adr/adr-0007-sigurg-doorbell-notifications.md) has the protocol;
[ADR-0004](adr/adr-0004-sigusr1-live-updates.md) and
[ADR-0005](adr/adr-0005-theme-hot-reload.md) have the earlier design.

## Which changes count

**Ignore rules.** Changes to files git ignores do not refresh the prompt. That
includes global excludes (`core.excludesFile`), nested `.gitignore` files, and
case-insensitive matching under `core.ignorecase`. Editing those two settings in the
repository's config applies at once; in `~/.gitconfig` or a file it includes, within a
minute. A tracked file still refreshes the prompt when a rule matches it, because git
still reports its changes.

**Nested repositories.** A change repaints only the shells whose own repository, the
nearest one around their directory, it is in.

**Submodules.** An edit in a submodule refreshes the prompts in the submodule and in
its superproject. A change to only the submodule's refs or index, such as
`git reset --soft`, refreshes the superproject's prompt too, even with no shell in the
submodule. The agent reads the relation from the superproject's index: when
either is first watched, when that index changes, and after dropped file events. A
submodule of a submodule reaches the outermost prompt only while a shell is also open
in the one between them. The exception is a change to the refs or index of one whose
git directory lies in the `.git/modules` of a repository above it, as
`git submodule add` puts it.

A submodule whose git directory is somewhere else, made with
`git clone --separate-git-dir` or checked out as a linked worktree, needs a shell open
in it for a change to its refs or index to count. Without one the agent does not watch
that directory, and the superproject shows the change at its next rescan.

**Recreated repositories.** A repository deleted and created again at the same path is
watched as soon as a shell enters it, and within about a minute for shells already
there.

## When the system reports no events

Network mounts, some Docker and VM mounts, and Windows drives under WSL do not
reliably deliver file events. FSEvents on macOS has also been seen to deliver none to a
sandboxed session while its daemon was running.

At startup the agent tests event delivery in `$TMPDIR`. It then tests each further
filesystem a repository is on, once, by briefly creating
`gpy-watch-probe-<pid>-<nanos>/` in that repository's git directory. If no event
arrives, the whole agent switches to polling and logs a warning. The test cannot
detect changes made only on the other side of a mount, such as from Windows.

Two things work without events: every new prompt asks for current state, and the agent
rescans watched repositories every 45 seconds, backing off to 4.5 minutes for quiet ones.

`GPY_WATCH_FORCE_POLL=1` starts with polling, every 2 seconds unless
`GPY_WATCH_POLL_MS` says otherwise. `GPY_DISABLE_WATCHER=1` turns watching off. All
the settings are in
[Environment Variables](../user/environment-variables.md#agent-tuning-and-diagnostics).

## Log messages

These appear in `agent.log`:

| Message | Meaning |
|---|---|
| `the OS file watch limit is reached` | New directories are not watched until the next rescan |
| `could not watch the working tree of <repo> (<reason>); watching its .git only` | Edits show at the next rescan or git command |
| `watching the working tree of <repo> again` | The problem above is over |
| `file watching delivered no events on the filesystem of <dir>; switching to polling` | The whole agent now polls |

## Restarting the agent

No separate process supervises the agent. While drawing a prompt, `gpy prompt` checks it
at most once per `agent.supervisor.check_interval_seconds` and, if it does not answer,
runs `gpy-agent start` in the background. A crashed agent therefore comes back at the
next checked prompt, and an idle shell does not restart it. This stops when
`agent.supervisor.enabled` is false, or after `max_restart_attempts` consecutive
restarts.

An agent that accepts the connection but stays silent counts as down, and costs that
prompt up to `GPY_IPC_TIMEOUT_MS` (150 ms). `gpy-agent start` replaces an agent with
another protocol, and one that is stuck but still honors `shutdown`. A prompt never kills
an agent that ignores `gpy-agent stop`.
