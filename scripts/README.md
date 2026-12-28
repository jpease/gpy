# GPY Scripts

Development, release and quality scripts. Most are wrapped by a `just` recipe
(`just --list`).

## quality-check.sh

The local quality gate.

```bash
./scripts/quality-check.sh               # full gate
./scripts/quality-check.sh --fast        # repo checks, Fish syntax, shellcheck, actionlint, parity tests, Rust lint and tests
./scripts/quality-check.sh --rust-only   # fmt, clippy, tests, doc tests, audit, deny, machete, release build
./scripts/quality-check.sh --clippy      # clippy only, exactly as the gate runs it (`just lint`)
./scripts/quality-check.sh --shell-only  # Fish lint, shellcheck, actionlint, repo invariants, Fish/Bash/Zsh suites
./scripts/quality-check.sh --shell-only bash,zsh  # a subset of checks,repo,fish,bash,zsh; bash1 and bash2 are its halves (CI shards by them)
./scripts/quality-check.sh --fish-only   # Fish syntax and formatting
./scripts/quality-check.sh --fix         # fish_indent, cargo fmt, clippy --fix, then the full gate
```

It checks:

- **Repository:** license metadata, privacy patterns, documentation links,
  Rust file size (`check-file-size.py`).
- **Fish:** syntax of every `.fish` file; formatting with `fish_indent`.
- **Shell scripts:** `shellcheck -x` over the installers, `scripts/*.sh`, `scripts/lib/*.sh`,
  `tests/bash/*.test.bash`, `tests/repo/*.test.bash`, `benchmarks/*/*.sh`, the shipped `bash/` tree and
  the bundled `plugins/*/bin/*.sh`, discovered by glob. `install-oneline.sh` and the plugin scripts are
  checked as POSIX `sh`. An inline `# shellcheck disable=` needs a reason.
- **Repo invariants:** `tests/repo/*.test.bash` (CI, release, toolchain and
  documentation invariants), run in the `repo` part.
- **Shell suites:** Fish, Bash and Zsh tests against this checkout's debug
  agent, each Bash/Zsh file in its own XDG root. The run fails if a suite
  changes this repository's HEAD or worktrees.
- **Rust:** `cargo fmt`, clippy (policy in `gpy-agent/Cargo.toml` `[lints]`;
  `cargo clippy --all-targets --all-features` then `cargo clippy --lib --bins`,
  the second without the `test-support` and `heap-profile` features),
  nextest, doc tests, `cargo audit`, `cargo deny`, `cargo machete` and a release
  build (always with `--rust-only`; with the full gate only under CI or
  `GPY_GATE_RELEASE=1`). The build covers `gpy` and `gpy-agent` with
  `--locked`, in the Cargo profile `GPY_GATE_RELEASE_PROFILE` names (default
  `release`; the CI macOS leg sets `release-dist` and checks that build's
  `gpy` with `check-macos-dylibs.sh`).

`--rust-only` runs no repository checks, so `just check-rust` alone does not
check licenses, privacy patterns, links or file size; `just check` and
`just check-fast` do. In CI the `checks` part (repository checks, Fish lint,
`shellcheck`, `actionlint`) runs once per PR, on Linux; every other shell part,
including `repo`, runs on Linux and macOS.

Required: the pinned Rust toolchain with clippy and rustfmt, `cargo-nextest`,
`fish`, `zsh` (for the `zsh` part), `cargo-audit`, `cargo-deny` and, for the
`repo` part, mikefarah `yq` ≥ 4.52.4
(`brew install yq`, or the release binary from github.com/mikefarah/yq; not
Debian's `apt install yq`). Optional: `fish_indent`, `shellcheck`,
`cargo-machete`. A missing optional tool prints `SKIP:` and passes
locally (the end-of-run summary lists it); under CI or with `GPY_GATE_STRICT=1`
a skip is a failure. `just check` sets `GPY_GATE_STRICT=1`, so it is the one
pre-push command; `just check-fast` stays lenient. `--rust-only` also skips a
missing `cargo-audit` or `cargo-deny` that way.

## Languages

Scripts and tests are Bash or POSIX `sh` (Fish and Zsh for their own suites).
Python 3, standard library only, is used where Bash cannot do the job: PTY
driving, Unix-socket stubs and line-accurate source scanning. Every Python file
runs in the gate, so there is no separate Python lint.

Exit status is 0 when every check passed, 1 otherwise. A suite or Fish lint that
finds no file fails, as does a `--shell-only` list that names no part.

The prompt benchmark and profiling sandboxes run `gpy setup --shell bash
--non-interactive --from <checkout>` before measurement, installing the bundled
`hostname` and `username` plugins under their isolated `XDG_DATA_HOME`.
Setup clears group/world write bits on the installed plugins, as discovery
requires; the script-segment benchmark keeps the same bundled plugins in every
variant so its paired differences still isolate the fixture segments.

## Other scripts

| Script | Purpose |
|---|---|
| `gpy-dev.sh [--release] [--ref REV \| --pr N \| --bin DIR] [--reset] [--sync-config]` | Run an unreleased build in an isolated fish shell (own config, fish scripts and caches under `~/.local/share/gpy-dev`, agent socket under `/tmp/gpy-dev-$USER`) and leave your installed release untouched; `exit` returns to it. The prompt shows `[gpy-dev <version> <ref>]`. `just dev`. |
| `test-fish.sh` | Build the debug binaries and run `tests/fish/*.test.fish`; `just test-shell` and `just check-shell fish` run it. |
| `check-active-toolchain.sh` | Fail unless the `rustc` active in `gpy-agent/` is the `rust-toolchain.toml` pin; names the override on a mismatch. |
| `check-license-metadata.sh` | `Cargo.toml`, `LICENSE` and every other license declaration agree on GPL-3.0-or-later. |
| `check-privacy-patterns.sh` | No workstation paths, private identifiers or hardcoded sockets in tracked files. The user allowlist matches a whole path component, so a dotted user such as `me.smith` is not the example user `me`. A failing `git grep` (exit above 1) fails the check instead of reading as clean. |
| `check-doc-links.sh` | Every repository-relative Markdown link resolves. |
| `check-platforms.sh [--worktree \| <rev>]` | Compile `<rev>` (default `HEAD`; `--worktree` adds uncommitted changes) in a Docker container: Linux `cargo clippy` (the same two passes as `just lint`) and Windows (mingw) `cargo check` for `--lib`, `--locked`, `--profile test --tests`. Exit 1 on a failure, 2 when Docker is unreachable. `just check-platforms`. |
| `test-old-git.sh` | In an Ubuntu 22.04 container, run the untracked-cache guard tests and the lazy-fetch test with `CI=1` twice: on the distro's git 2.34 (the [supported floor](../docs/dev/testing.md#supported-git-versions)) and on the newest stable release, built from source. Exit 1 when a leg fails, 2 when Docker is unreachable. `just test-old-git`. |
| `check-new-allows.py [--staged \| <base-rev>]` | Fail when a change adds an `allow` attribute without `reason = "..."`; existing allows are not checked. Run at pre-commit (`--staged`) and by the `new-allows` job in `pr-gate.yml`. |
| `check-file-size.py [--update \| --init]` | Fail when a tracked Rust file (top-level inline test modules excluded) exceeds 800 lines, or a file listed in `file-size-allowlist.txt` grew or shrank without its entry being lowered (`--update`). Test files (`tests/` targets, `tests.rs`, `*_tests.rs`) are held to the same cap; those over it are listed in `file-size-allowlist.txt` until split, and no new test may be added to a listed file. Run by the `file-size` hook and `quality-check.sh`. |
| `cleanup-test-agents.sh [--dry-run]` | Reap agents and sockets left by killed Rust test runs. The test root is per user, so it stops only agents whose executable is under this checkout (or `CARGO_TARGET_DIR`) and removes only sockets no process holds; another checkout's live run is left alone. A test agent is recognised by `GPY_AGENT_SOCKET_PATH` in its environment, since sandbox daemons carry no `--socket` argument; `--dry-run` only lists. |
| `bench.sh --ci` | Rebuild the release agent, run `cargo bench` filtered to the budgeted benchmarks and enforce the Rust micro-benchmark budgets from `benchmarks/perf-budgets.json` (part of `just bench-ci`; the PR gate's `perf` job runs it). Lists every benchmark ID first and fails when two bench targets register the same one. Prints the build, list and measure times. Exit 1 on an exceeded budget, a duplicate ID or a failed bench; exit 2 before benchmarking when `jq`, the budget file or a budget key is missing. `PERF_BUDGETS_FILE` points it at another budget file. |
| `ci-bench.sh` | End-to-end prompt-latency, agent-memory and idle-CPU budgets (`just bench-ci`); same exit 2 and `PERF_BUDGETS_FILE` rules as `bench.sh`. |
| `lib/bench-common.sh` | Sourced by both bench scripts: reads every budget in one `jq` call, rebuilds the release agent, finds Cargo's target directory (`CARGO_TARGET_DIR`, as Cargo resolves it) and prints the `info:`/`PASS:`/`warn:`/`FAIL:` log lines. |
| `perf-canary.sh` | Compare the `canary_ipc_roundtrip` and `canary_git_status_cold` benchmarks against an upstream commit on the same machine. With `--mode strict` it also fails when nothing was compared: no base, no canary there, a failed benchmark or an unreadable result. |
| `prompt_overhead_ab.py` | Paired base-vs-head timing of `gpy prompt` with `GPY_PROFILE` off and on; run by `prompt-overhead-ab.yml`. |
| `prompt-footprint.sh [--ci] [--binary PATH]` | Build the release CLI with `--locked` (or measure the supplied binary), report its bytes and the minimum of three Linux Cachegrind prompt instruction counts. Hard maxima have no variance headroom; `--ci` gates overages and requires Valgrind on Linux. `just prompt-footprint`; also runs in `just bench-ci`. Uses `PERF_BUDGETS_FILE` and appends its table to `GITHUB_STEP_SUMMARY` when set. |
| `build-release-binaries.sh` | Build release binaries for every supported platform into `bin/`. |
| `check-glibc-floor.sh <binary> <floor>` | Fail when a Linux binary needs a `GLIBC_` version above `<floor>`. |
| `check-macos-dylibs.sh <binary>` | Fail when a macOS binary (the `gpy` CLI, from a fat-LTO `release-dist` build) links anything but libSystem; dyld loads every linked framework at each start. |
| `check-binary-paths.sh <binary>...` | Fail when a binary holds a path below a home directory (`trim-paths` in the release profile removes them). |
| `generate-sbom.sh` | CycloneDX SBOM from `Cargo.lock` (needs `jq`). |
| `package-release.sh` | Build the release archives and checksums; fails closed on any missing file. |
| `release-notes.sh` | Release notes from the CHANGELOG section and the built assets. |
| `ci-docs-only.sh` | Decide whether a pull request changes only documentation, so `pr-gate.yml` can skip the jobs that documentation cannot affect. Any doubt means the full gate. |
| `release-gate-proven.sh --sha SHA --repo OWNER/REPO` | Decide whether the full PR gate already passed on exactly the tree of a commit on main. `release.yml` then skips its gate legs (the `perf` job runs regardless), and `cross-platform-test.yml` skips the macOS shell shards on a push. |
| `smoke-release.sh` | Install and run the binaries a release is about to publish, in a sandboxed `HOME`. |
| `test-fresh-install.sh` | Install into a stock `ubuntu:24.04` container and render a prompt per shell, then run each `tests/docker/scenarios/*.sh` in a fresh container (upgrades from the published v0.11.0 with Bash, Zsh and Fish sessions held open, v0.10.5 and v0.8.0, `gpy setup` idempotency, `core.fsmonitor` and toolchain-install suppression); PASS/FAIL per check, a failed download named apart from a failed assertion. |
| `wsl-smoke.sh [--prompts \| --prompts-only]` | Inside WSL: font detection via `gpy setup`, `gpy-agent oneshot git` on Linux and Windows-drive repos, and optionally the golden prompts for Bash, Zsh and Fish. `GPY_AGENT_BIN` and `GPY_WSL_DRVFS_DIR` override paths. |
| `install-hooks.sh [--uninstall]` | Install (or remove, failing without `prek`) the prek hook shims from `.pre-commit-config.yaml`. |
