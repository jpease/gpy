# Security Model

Design record behind [SECURITY.md](../../SECURITY.md); the policy there wins on conflict.

## Trust boundaries in detail

GPY is three cooperating pieces: a shell integration written for Fish, Bash and
Zsh; a long-running local agent (`gpy-agent`); and a Unix domain socket between
them.

**Your shell trusts the `gpy` binary completely.** Every prompt is the output
of `gpy prompt <shell>`, which the shell assigns to `PS1`/`PROMPT` (Bash and
Zsh expand it with `promptvars`/`prompt_subst`) or prints from `fish_prompt`.
`gpy prompt` escapes every piece of data it places there (paths, branch
names, script output) for the shell's prompt expansion. The `gpy` and
`gpy-agent` binaries are therefore as trusted as your shell startup files.

Anyone who can replace either binary on your `PATH` runs code in every shell you
open from then on. The only check is SHA-256 verification at install time: the
installers check every downloaded binary (and, for the one-line installer, the
shell-script archive) and abort on a mismatch or a missing checksum. The digests
ship in the same release, so this catches corruption and cannot catch a
compromised release. See
[Release Integrity and Supply Chain](../../SECURITY.md#release-integrity-and-supply-chain).
The install and cache directories are ordinary user-owned paths, and nothing
checks the binaries or cached segment files at load time.

**Script segments run as you, in all three shells.** Bash, Zsh and Fish
execute script plugins (`entry_type = "script"`) as you, once per command; see
[Script Segment Trust Model](../../SECURITY.md#script-segment-trust-model).
Installing a plugin means trusting its code like a shell startup file.

**The agent trusts whoever can open its socket.** The socket is chmod'ed to
`0600` immediately after bind. That mode does not stop anyone who can write the
socket's directory from replacing the socket, so the directory is checked for
every socket path, the default `$XDG_RUNTIME_DIR/gpy` (or its cache or home
fallback; there is no `/tmp/gpy` fallback) and an explicit `GPY_AGENT_SOCKET_PATH` or `--socket`
alike. The agent refuses to use a directory that is a symlink, is not a
directory, or is owned by another user, so a socket directly in `/tmp` is
refused. A directory owned by you that is group- or world-writable is treated
by where the path came from: GPY's own default runtime directory is set to
`0700` and checked again before use, while the directory of an explicit socket
path is refused, never chmod'ed (`chmod 700` it, or choose a private
directory). `gpy-agent start` applies the check before it creates the start
lock, removes a stale socket or pings a running agent there, and the daemon
applies it again immediately before bind (`secure_socket_dir` in
`gpy-agent/src/ipc/server/socket_dir.rs`). Only the directory itself is checked,
not its parents. The owner-only socket in that directory is the access
control. There is no handshake and no peer-credential check: any process
running as you can talk to the agent, which is the same authority it already
has to read your files and rewrite your shell config.

Requests carry a PID. `validate_pid_liveness` (`gpy-agent/src/security.rs`) checks that
the PID is well-formed and that the process is alive via `kill(pid, 0)`; it does
not authenticate the caller, and a local process may claim any live PID. Treat
it as a liveness and hygiene check, not as an authentication mechanism.

The wrappers keep a command counter and the last duration in shell variables.
`gpy prompt` keeps its per-shell state, script-segment state included, in
`<runtime root>/refresh-throttle/<pid>.*`, never in `/tmp` or `$TMPDIR`. The
directory is `0700` (restricted again by a shell's first prompt) and its files
are created `0600`.

## Script segment mechanism

### Which file runs

`gpy prompt` resolves `command` and `require_command` on every prompt
(`ScriptPath::resolve` and `check_owned_and_not_shared` in
`gpy-agent/src/plugin/script.rs`), skips a segment that fails any rule below,
and runs the canonical absolute path:

- The path is relative, has no `..`, canonicalizes (symlinks resolved) to a
  regular file inside the canonical plugin root, and is UTF-8 without control
  characters.
- The script and every directory from it up to the plugin root are owned by you
  or root and are not group- or world-writable.
- On macOS, no extended ACL on the script, its directories or any ancestor
  allows another principal to write, append, delete, delete-child,
  write-security or change-owner. Deny entries are ignored; `chmod -N` removes
  an ACL.
- No canonical ancestor of the plugin root, up to `/`, lets another user replace
  the root, since renaming a directory needs write permission on its parent.
  Each ancestor is owned by you or root and not group- or world-writable, or is
  writable but sticky (as `/tmp`), or is group-writable (not world-writable)
  through your user-private group (named like you, no other member), as `$HOME`
  is with umask 002 on such systems.

These rules keep other local users from running code as you on every command.
There is no second check at run time: swapping the file afterwards needs write
access that the rules show only you or root have, and code already running as
you is outside this design (see
[Not Covered](../../SECURITY.md#not-covered-by-this-design)).

The interpreter is `/bin/sh` by absolute path (on macOS, the target of
`/private/var/select/sh` when it passes the same ownership and mode checks),
never a bare `sh` from `PATH`.

### Time and processes

- Triggers run in order: `require_env`, the
  `require_files`/`require_folders`/`require_extensions` scan, the cache, then
  `require_command`.
- `require_command` and the script share one process group under the script's
  `timeout_ms` (at most 500 ms). Due segments start together, so a prompt waits
  at most 500 ms plus the grace. At most 40 segments run per prompt.
- On timeout or Ctrl-C the group gets TERM, CONT, then KILL after 50 ms.
  Members left after a normal exit are killed the same way, and the runner never
  waits for a grandchild holding the output pipe.
- The scan child has 30 ms, then SIGKILL, and walks up through physical parents.
- Two consecutive scan timeouts, or two consecutive run timeouts or over-cap
  outputs (counted separately), disable the segment for that shell.
- `gpy prompt` runs the runner in one Bash child for every shell: the first Bash
  4 or later, else `/bin/bash`, found once per shell. Without any Bash, script
  segments are disabled. With Bash 3.2 (stock macOS), Ctrl-C during a slow
  script returns only when the script's timeout expires; the group is still
  killed.

## Hardening

### IPC

- Unix domain socket only, no network listener; mode and directory rules above
- Both ends verify from the kernel (`getpeereid`/`SO_PEERCRED`) that the peer
  runs as their own effective user, root included, so the socket and directory
  permissions are not the only protection (`gpy-agent/src/ipc/peer.rs`)
- Path validation against directory traversal
- Messages validated against the protocol schema
  (`gpy-agent/src/ipc/protocol/mod.rs`, `gpy-agent/schemas/`)
- Connection rate limiting: an over-limit connection is closed without a reply,
  and `gpy-agent start` treats that as a busy agent
- Message size limits
- Operation timeouts, so a slow or hostile request cannot pin the agent

### File system access

The agent's one repository write and the watcher's probe files
(`gpy-agent/src/watcher/filesystem/probe.rs`) are described in
[SECURITY.md](../../SECURITY.md#file-system-access).

Before watching a git directory named by a `.git` file, `.git` symlink or
`commondir`, the agent requires it to look like a git directory and refuses
`/`, the home directory and its ancestors, and ancestors of the worktree
(except the bare repository a linked worktree is nested in).

### Subprocesses

- Commands are built as argument vectors through `std::process::Command`, so
  repository, branch and path names are passed as arguments and never spliced
  into a shell string.
- `git` is the first one in an absolute entry of your `PATH`. Relative and
  empty entries are skipped, and removed from the `PATH` git itself receives,
  because they are searched from a directory a repository can fill. GPY trusts
  that `git` as it trusts `gpy` itself: whoever can put a `git` earlier on
  your `PATH` runs code at every prompt in a repository.
  There is one shortcut, on macOS. When the search ends at Apple's
  `/usr/bin/git`, a shim that looks up the real binary on every call, GPY runs
  that binary directly: `usr/bin/git` in the developer directory that the
  root-owned `/var/db/xcode_select_link` points at
  (`gpy-agent/src/git/native/program.rs`). What the search finds is run instead
  when:
  - `DEVELOPER_DIR`, `TOOLCHAINS` or `SDKROOT` is set, since each changes what
    the shim picks;
  - the link is missing or relative, or its target lacks
    `usr/lib/libxcrun.dylib`, which the shim loads, or an executable
    `usr/bin/git`;
  - the developer directory has a `git` where `xcrun` looks first (the default
    toolchain's or the macOS platform's `usr/bin`);
  - anything named `git` is in an absolute `PATH` entry before `/usr/bin`.

  This is a guess at what the shim would run, not a reimplementation of it.
  Git does not receive the `SDKROOT`, `CPATH`, `LIBRARY_PATH` and `MANPATH`
  the shim sets, which matters only to a `filter` driver that calls a
  compiler. The shim's checks of the Xcode installation and licence are
  skipped, so git runs where the shim would refuse to.
- On macOS, when none of `LANG`, `LC_ALL` and `LANGUAGE` is set to a
  non-empty value, GPY runs `git` with `LANG=C`. A git built with GNU
  gettext, such as Homebrew's, starts about 1.5 ms slower without a locale in
  the environment; Apple's git is unaffected. `LANG` is used rather than
  `LC_ALL` because it ranks lowest, so `LC_MESSAGES` and the other category
  variables still take effect. The output GPY parses does not depend on
  locale. You can see two effects in that case: git's error text, which GPY
  shows in warnings, is English rather than the macOS system language, and
  programs git itself starts (a `filter` driver, for example) inherit
  `LANG=C`.
- Every agent `git` command runs with `-c core.fsmonitor=false`, so a
  repository's `core.fsmonitor` command is never run (the agent gets no
  fsmonitor speed-up; an `update-index` may drop the fsmonitor extension from
  the index, which your next `git` command rebuilds). Every command also sets
  `core.hooksPath=/dev/null` and `log.showSignature=false`, so no hook
  (`post-index-change` on the agent's index write included) or `gpg.program`
  runs.
- Filter drivers that repository or worktree config mentions (includes among
  them, submodules too) are redefined for each command that reads content with
  the system or global definition, or with nothing
  (`gpy-agent/src/git/native/filters.rs`). A local `lfs.extension.*` also
  switches off the global LFS filter. This needs git 2.31.
- With `git.ci_enabled` (off by default) the agent runs `gh` and `glab`, the
  only programs it starts to reach the network. The remote URL is the
  repository's, so it is untrusted (`gpy-agent/src/ci/cli/mod.rs`):
  - Only `github.com`, `gitlab.com` and the hosts you list in `git.ci_hosts`
    are asked, and only when the client holds a login for the host. That is
    looked up without contacting it (`gh auth token --no-refresh`,
    `glab config get token`). GPY discards the output of the first and checks
    that of the second only for being empty.
  - `GITLAB_TOKEN`, `GITLAB_ACCESS_TOKEN` and `OAUTH_TOKEN` are passed to
    `glab` only for the server `GITLAB_HOST` (or `GITLAB_URI`, `GL_HOST`)
    names, or `gitlab.com` when none is set. `gh` sends
    `GH_ENTERPRISE_TOKEN` to any host you list as GitHub.
  - Host, repository path and commit are parsed into types that accept only
    letters, digits, `.`, `_` and `-`, with no leading `-`, and are passed as
    arguments.
  - The client runs in `/`, outside the repository, so it reads no
    repository-local configuration. It is found on absolute `PATH` entries
    only and gets a `PATH` without the relative ones.
  - The server learns which repository and commit you have checked out, and
    how often it is asked, as it would from running the client yourself.
- Language version probes run in the repository directory, so a toolchain
  shim (`rustup`, `go`, and so on) picks what the repository selects. They
  never run a program the repository ships
  (`gpy-agent/src/language/probe_env.rs`):
  - Programs are found on absolute `PATH` entries only.
  - mise is asked for its environment (`mise env --json`) and never to run
    anything; `mise exec` would trust the directory's config by itself. mise
    gets an allowlist of variables and `MISE_YES=0`, so no `CI`-style variable
    or setting makes it trust one. A directory whose config mise does not
    trust is probed without mise; `mise trust` there is your decision.
  - Of mise's answer only `PATH`, `RUSTUP_TOOLCHAIN` (a name, not a path),
    `RUSTUP_HOME` and `CARGO_HOME` are used, and nothing that lies inside the
    project.

  The probe child gets `RUSTUP_AUTO_INSTALL=0`, `GOPROXY=off`,
  `GONOPROXY=none`, `MISE_AUTO_INSTALL=0`, `MISE_EXEC_AUTO_INSTALL=0` and
  `MISE_NOT_FOUND_AUTO_INSTALL=0`, so a repository cannot trigger a toolchain
  download; an uninstalled toolchain shows no version
  (`gpy-agent/src/language/version.rs`).
  - `GOTOOLCHAIN` stays as the user set it, so a `go.mod` or `go.work` can
    make the probe run another Go toolchain that is already on the agent's
    `PATH` or in the user's module cache, as `go version` does in a shell.
  - `GONOPROXY=none` is needed beside `GOPROXY=off`: a user's `GOPRIVATE` or
    `GONOPROXY` that matches `golang.org` would otherwise fetch the toolchain
    directly.
- Python version detection reads a project-local `.venv`/`venv` only through
  its `pyvenv.cfg`. A venv's interpreter is run to read its version only for
  the environment your shell activated and forwarded (`VIRTUAL_ENV`, or a
  non-base conda env); a project venv without a usable `pyvenv.cfg` version
  shows no version.

### Dependencies

- `cargo audit` and `cargo deny` run in the local quality gate, not only in CI
- Minimal direct dependency footprint
- The current warning set is whatever `cargo audit` prints against
  `gpy-agent/Cargo.lock` — that is the source of truth, not a count copied into
  this file. Any suppressed ID would be listed with its rationale in
  `gpy-agent/deny.toml`.

For the per-advisory assessment and audit history, see [Security Audit Notes](security-audit.md).

### CI and repository policy

- **Workflow permissions:** every workflow declares a read-only top-level
  `permissions: contents: read`. Two jobs get write access: the release's
  `create-release` (`contents: write` to publish, `id-token: write` and
  `attestations: write` for build provenance) and the one in
  `rerun-unacquired.yml` (`actions: write` to re-run jobs). `actions/checkout`
  uses `persist-credentials: false` everywhere because no job pushes.
- **Pinned actions:** every `uses:` is a full 40-character commit SHA with a
  `# vX.Y.Z` comment. Dependabot (`.github/dependabot.yml`) opens weekly GitHub
  Actions update PRs. Cargo version-update PRs are off, since `cargo audit` and
  `cargo deny` already gate every push.
- **Secret scanning:** GitHub secret scanning with push protection is the
  authoritative control. If `gitleaks` is installed, the pre-commit hook
  (`.pre-commit-config.yaml`) also runs it on staged changes. There is no
  Gitleaks CI job: it would only report after a secret reached a pushed branch.
- **Untrusted input:** workflow `run:` steps never interpolate `${{ ... }}`
  expressions from event data; values are passed through `env:`.
