# ADR-0013: CI Status Through the Forge CLIs

## Status

Accepted (2026-12). Released in 0.17.0.

## Context

The git segment shows everything about the checked-out commit except whether its CI passed. Answering that needs the network, which GPY did not use: `design-decisions.md` said it had no network communication beyond its local socket.

A query is slow for a prompt: 0.5 to 0.9 s through `gh` or `glab`. The answer also changes while nothing on the local machine does, so an idle prompt has to repaint.

The remote URL that says where to ask is written by whoever wrote the repository. A cloned repository must not be able to choose a host that then receives a request or a token.

## Decision

The agent asks GitHub through `gh` and GitLab through `glab`, in the background, when `git.ci_enabled` is on. It is off by default.

### Provider boundary

A provider takes a host, a repository and a commit and returns one of four states (passed, warnings, running, failed) or nothing. `gpy-agent/src/ci/cli/mod.rs` runs the client, `ci/reply.rs` holds the queries and the state mapping. Neither knows about polling, caching or drawing.

GitHub is asked for the number of checks and commit statuses in each state, so one request covers a commit with any number of checks. GitLab is asked for the latest pipeline of the commit. Failed wins over running, then warnings, then passed. A state GPY does not know makes the reply unreadable, and nothing is drawn.

### Storage and drawing

Results live in `ci/board.rs`, keyed by repository and commit, bounded to 1024 entries and apart from the git status cache. Every full git scan tells the board which commit it saw before the scan's status is stored, and a result is looked up by that commit, so an earlier commit's result is not drawn beside a later status.

The instant-prompt cache reads the board when it renders a git entry, and writes a file only while the board still shows the state rendered. This is the rule git status already follows (`cache/instant_prompt/epoch.rs`): a result that lands during a scan or a reload is in whichever write is last. A changed result republishes the entries and rings the shells. `$ci` is a variable of the git format; the IPC messages and replies are unchanged.

### Polling

Only commits checked out in a repository with a registered shell are asked about. A 5 s timer in the agent's event loop looks for due queries. A query is due at once when a git scan finds a new commit, branch or upstream position, or when a remote-tracking ref changes. A prompt that asks the agent about a finished result older than 60 s makes it due too.

| Last answer | Next query |
|---|---|
| Running | 20 s |
| Passed, warnings, failed | 20 s, doubling to 5 min while unchanged |
| No result, unknown host, client missing or logged out | 10 s, doubling to 5 min |
| Query failed (offline, rate-limited, timed out) | 30 s, doubling to 30 min |

At 20 s, one repository costs 180 requests an hour of GitHub's 5000 points. A pipeline appears a few seconds after a push, hence the short first wait after "no result"; some of its checks can appear later, hence the short first waits after a finished one. One failed query keeps the last result, so a hiccup does not blink the icon. A second draws nothing, because an old answer may no longer be true.

At most 4 queries run at once, each on a thread of its own rather than on the blocking pool that serves requests.

### Which remote

The remote the branch tracks is asked first, then one named `upstream` if the first gave no result: a fork's pull request may have its checks on the base repository. A branch that tracks nothing, or a detached `HEAD`, uses `origin` or the only remote.

### Untrusted repositories

- Only `github.com`, `gitlab.com` and hosts listed in `git.ci_hosts` are asked. A name such as `gitlab.example.com` is not taken as a hint: with `GH_ENTERPRISE_TOKEN` set, `gh` counts itself logged in to any host it is given and would send that token there.
- The client must hold a login for the host, which a lookup that stays on this machine answers (`gh auth token --no-refresh`, `glab config get token`). The token is not kept.
- `GITLAB_TOKEN` is passed on only for the server `GITLAB_HOST` names, `gitlab.com` by default.
- Host, repository and commit are parsed into types that accept only the characters a forge allows and nothing starting with `-`, and are passed as arguments, never through a shell.
- The client runs in `/`, so it reads no repository's configuration. It is searched for on absolute `PATH` entries, and gets a `PATH` of only those.

### Stopping a client

Both clients can renew an expiring login during any request. The old login is spent as soon as the server answers, so a client killed before it stores the new one is logged out. `gh` holds `SIGTERM` off meanwhile, for up to 2 minutes; `glab` does not. A query therefore gets 60 s, then `SIGTERM`, then 150 s before `SIGKILL`, and each client runs one query at a time. The login lookup never renews and gets 10 s.

## Alternatives Considered

1. **A script segment.** Rejected: it is killed at 500 ms, two timeouts in a row disable it for that shell, and it cannot repaint an idle prompt.
2. **HTTP requests from the agent.** Rejected: it needs an HTTP and TLS dependency and makes GPY read or store credentials. The clients already handle login, proxies, certificates and self-hosted servers.
3. **A short query timeout.** Rejected: nothing waits for a query, and a timeout of a few seconds could cut a login renewal short.
4. **CI in `RepositoryStatus`.** Rejected: each git scan would overwrite it, and the IPC reply would change.

## Consequences

### Positive

- No prompt or IPC request waits for a query, and GPY gains no dependency and stores no credential.
- With the feature off, no client is started and prompts are unchanged.

### Negative

- GPY can now cause network traffic, although only through programs the user installed and logged in to.
- The state can be up to 20 s old while CI runs and up to 5 min old after a re-run of a finished pipeline.
- The agent keeps the environment it was started with. A `GH_TOKEN` or `GITLAB_TOKEN` exported later is not seen until the agent restarts.
- A `glab` OAuth login could still be lost if a renewal hangs for the full 60 s.
- A hung client holds up other queries through the same client for up to 210 s. If queries for 4 repositories wait on it, no other starts meanwhile. Prompts are not affected.
- GitLab merged-results pipelines run on a merge commit that is not the local one, so they are not found. The commit's own branch pipeline is.
- GitHub has no warnings state; that column of the mapping is GPY's own. A failed optional check counts as failed.
- An SSH host alias (`git@work:owner/name`) is not resolved, so such a remote is asked about only when the alias is the server's real name.

## References

- [ADR-0007](adr-0007-sigurg-doorbell-notifications.md): the repaint path
- [ADR-0009](adr-0009-deferred-language-version-probes.md): background work that no prompt waits for
- [Security model](../security-model.md#subprocesses)
- `gpy-agent/src/ci/`, `gpy-agent/src/config/ci_hosts.rs`
