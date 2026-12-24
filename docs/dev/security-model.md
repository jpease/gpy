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
names, script output) for the shell's prompt expansion. This is what a prompt
generator is — something has to emit prompt code — but it puts the `gpy` and
`gpy-agent` binaries on the same footing as your shell startup files.

Anyone who can replace `gpy` or `gpy-agent` on your
`PATH` gets arbitrary code execution in
every shell you open from then on. Three things stand in the way, and only
these three:

- The installers verify every downloaded binary (and, for the one-line
  installer, the shell-script archive) against its published SHA-256 and abort
  on a mismatch or a missing checksum. The digests ship in the same release,
  so this catches corruption, not a compromised release. See
  [Release Integrity and Supply Chain](../../SECURITY.md#release-integrity-and-supply-chain).
- Both the cache directory and the install directory are ordinary user-owned
  paths. Anything already running as you can write to them.
- Nothing else. There is no signature check at load time and no integrity check
  on the cache file.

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

**The shells write no memo files.** The wrappers keep a command counter and
the last duration in shell variables; `gpy prompt` keeps its per-shell state
in `<runtime root>/refresh-throttle/<pid>.*`, under the user-private runtime
directory, never `/tmp` or `$TMPDIR`; the directory is owner-only (`0700`,
restricted again by a shell's first prompt) and its files are created
owner-only (`0600`). Script-segment state is in the same
place (see
[Script Segment Trust Model](../../SECURITY.md#script-segment-trust-model)).

**Downloaded release artifacts are trusted only after verification.** What the
installers enforce, and how to check a download by hand, is in
[Release Integrity and Supply Chain](../../SECURITY.md#release-integrity-and-supply-chain).

## Script segment mechanism

*Which file runs (containment and ownership).* `gpy prompt` re-resolves
`command` and `require_command` on every prompt (`ScriptPath::resolve` and
`check_owned_and_not_shared` in `gpy-agent/src/plugin/script.rs`). Each must be
a relative path without `..`, canonicalize (all symlinks resolved) to a regular
file inside the canonical plugin root, and sit at a UTF-8 path without control
characters. The script, and every directory from it up to the plugin root,
must be owned by you or by root and must not be group- or world-writable.
On macOS the same applies to extended ACLs, for the script, its directories
and every ancestor: an allow entry for another principal granting write,
append, delete, delete-child, write-security or change-owner is refused
(deny entries are ignored; `chmod -N` removes an ACL).
Every canonical ancestor of the plugin root, up to `/`, must also be unable
to let another user replace the root: owned by you or root and not group- or
world-writable, or writable only with the sticky bit set (as in `/tmp`) and
owned by you or root, or group-writable (not world-writable) through your own
user-private group (named like you, no other member), as `$HOME` is with
umask 002 on user-private-group systems. Renaming or replacing a directory needs write
permission on its parent, not on the directory itself, so without the
ancestor rule another user with write access to a parent could swap the root
after export. A segment failing any check is not exported, so no shell runs
it. The export writes the canonical absolute path, and the shells run exactly
that path without resolving it again. Re-resolving at run time would add no
protection: after export, replacing the script or a directory on its path
needs write access to a file or directory (or its parent) that the rules have
just shown only you (or root) can change. Anyone able to do that already
runs code as you, which is outside this design (see "No defence against a
compromised account" below). These rules are what keep other local users out:
without them, a user who could write the plugin directory or its parent could
run code as you on every command. The interpreter is `/bin/sh` by an absolute
path the agent resolves at export time (on macOS, the target of
`/private/var/select/sh` when it passes the same ownership and mode checks),
never a bare `sh` looked up on `PATH`.

*Time and processes.* Triggers run in a fixed order: `require_env`, then the
`require_files`/`require_folders`/`require_extensions` scan, then the cache,
then `require_command`. `require_command` and the script run in one process
group under the script's `timeout_ms` deadline (at most 500 ms); all due
segments of one prompt start together, so one prompt waits at most 500 ms
plus the grace, and at most 40 segments run per prompt. On timeout or Ctrl-C
the group gets TERM, CONT,
then KILL after a 50 ms grace; members left behind after a normal exit are
killed the same way, and the runner never waits for a grandchild that holds
the output pipe open. The scan runs in a child with a 30 ms deadline and is
killed with SIGKILL when it overruns; it walks up through physical parents.
Two consecutive scan timeouts, or two consecutive run timeouts or over-cap
outputs (separate counters), disable the segment for that shell. Bash runs
the runner in a subshell of itself; Fish and Zsh run it in a Bash child, the
first Bash 4 or later found once at shell start, else `/bin/bash`. Without
any Bash, script segments are disabled. With Bash 3.2 (stock macOS) Ctrl-C
during a slow script returns to the prompt only when the script's timeout
expires, and the group is still killed.

## Hardening

### IPC

- **Unix domain sockets** — local only, no network listener
- **Socket mode `0600`** in a directory the agent refuses to use when it is a
  symlink or owned by another user; when it is yours but group- or
  world-writable, the default runtime directory is set to `0700` and an
  explicit socket path's directory is refused
- **Path validation** to prevent directory traversal
- **Message content validated against the protocol schema**
  (`gpy-agent/src/ipc/protocol/mod.rs`, `gpy-agent/schemas/`)
- **Connection rate limiting** to prevent abuse; an over-limit connection is
  closed without a reply, and `gpy-agent start` treats that as a busy agent,
  not a wedged one
- **Message size limits** to prevent DoS
- **Operation timeouts** so a slow or hostile request cannot pin the agent

### File system access

The agent does write to repositories: `git update-index --untracked-cache` on
setup and repair (skipped while a merge, rebase, cherry-pick, revert, sequencer
or `index.lock` is present). The file watcher's liveness probe writes a sentinel file into a private
directory: under the system temp dir at startup, and, once per further
filesystem a repository lives on, a short-lived `gpy-watch-probe-<pid>-<nanos>/`
inside that repository's git directory
(`gpy-agent/src/watcher/filesystem/probe.rs`). The other file-system promises are
in [SECURITY.md](../../SECURITY.md#file-system-access).

### Subprocesses

- Commands are built as argument vectors through `std::process::Command`, so
  repository, branch and path names are passed as arguments and never spliced
  into a shell string.
- `git` is the program your `PATH` finds, searched by the operating system as
  for a command you type. GPY trusts it as it trusts `gpy` itself: whoever can
  put a `git` earlier on your `PATH` runs code at every prompt in a repository.
  There is one exception, on macOS. When the search ends at Apple's
  `/usr/bin/git`, a shim that looks up the real binary on every call, GPY runs
  that binary directly: `usr/bin/git` in the developer directory that the
  root-owned `/var/db/xcode_select_link` points at
  (`gpy-agent/src/git/native/program.rs`). Plain `git` is run instead when:
  - `DEVELOPER_DIR`, `TOOLCHAINS` or `SDKROOT` is set, since each changes what
    the shim picks;
  - the link is missing or relative, or its target lacks
    `usr/lib/libxcrun.dylib`, which the shim loads, or an executable
    `usr/bin/git`;
  - the developer directory has a `git` where `xcrun` looks first (the default
    toolchain's or the macOS platform's `usr/bin`);
  - a relative or empty `PATH` entry, or anything named `git`, comes before
    `/usr/bin`.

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
  the index, which your next `git` command rebuilds). Hooks are not run by
  the read commands the agent uses.
- That flag does not stop every command a repository's config can name: a
  repository-local `filter.<driver>.clean` or `filter.<driver>.process`
  that `.gitattributes` assigns to a path still runs when `git status`
  compares that path's content with the index, as it does for any `git
  status` in that checkout. The agent does not detect or disable filter
  drivers, so a prompt in an untrusted checkout can run them.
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
- Language version probes run the repository-selected toolchain shim
  (`rustup`, `mise`, `go`, and so on), which can execute repo-chosen code.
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
  `permissions: contents: read`. Only the release's `create-release` job widens
  it (`contents: write` to publish, `id-token: write` and `attestations: write`
  for build provenance), and `actions/checkout` uses
  `persist-credentials: false` everywhere because no job pushes.
- **Pinned actions:** every `uses:` is a full 40-character commit SHA with a
  `# vX.Y.Z` comment. Dependabot (`.github/dependabot.yml`) opens weekly
  GitHub Actions update PRs; Cargo version-update PRs are deliberately not
  enabled, since `cargo audit` and `cargo deny` already gate every push.
- **Secret scanning:** GitHub secret scanning with push protection is enabled
  on the repository and is the authoritative control. Contributors who
  have `gitleaks` installed also get it run on staged changes by the
  repository's pre-commit hook (`.pre-commit-config.yaml`). A separate
  Gitleaks CI job is deliberately not
  added: it would duplicate push protection, add one more pinned action or
  binary download to maintain, and only report after a secret is already in a
  pushed branch.
- **Untrusted input:** workflow `run:` steps never interpolate `${{ ... }}`
  expressions from event data; values are passed through `env:`.
