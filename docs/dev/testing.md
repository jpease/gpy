# Testing Tiers

What each tier proves, how it proves it, and the one command that runs it.
`./scripts/quality-check.sh` runs every tier marked **gate**; the others run
on demand or in a workflow. Every skip goes through the shared skip contract
(`SKIP: reason`, a pass locally, a failure under `CI` or `GPY_GATE_STRICT`), and each run
ends with `<name> summary: N passed, M failed`, then `Skipped: <names>` when
anything skipped.

## The tiers

| Tier | What it proves | How | Run it | In the gate? |
|---|---|---|---|---|
| Rust unit + integration | The agent and CLI logic, IPC, watcher, config, theme values | nextest over the library and the `gpy-agent/tests/*.rs` and `gpy-agent/tests/<name>/main.rs` targets | `(cd gpy-agent && cargo nextest run)` | gate |
| CLI lifecycle and surface | `gpy start/stop/restart/status` and `gpy doctor` against a live and a stopped agent; error messages; palette; `--help` snapshots; `init` on a pty | Real binaries in an isolated HOME/XDG sandbox (`CliTestEnv`), a real agent, `portable-pty` for the interactive flows, insta snapshots for `--help` | `(cd gpy-agent && cargo nextest run --test agent_lifecycle_cli_tests --test agent_detach_tests --test agent_start_cli_tests --test cli_error_messages_tests --test palette_cli_e2e_tests --test cli_help_snapshot_tests --test init_pty_tests)` | gate |
| Fish prompt content | The rendered `fish_prompt` carries the exact git (branch, ahead, dirty, untracked, stash, detached, rebase), language and directory tokens, plus the frame | A real repository, a real agent, escapes stripped, content asserted (never mere presence) | `fish tests/fish/e2e_prompt_content.test.fish` | gate |
| Fish interactive sessions | An idle prompt repaints with no keystroke after a file change; two shells share one agent; a `config.toml` edit reaches a Fish client via the reload flag and SIGURG | A real `fish -i` on a pseudo-terminal driven by `tests/lib/pty_session.py` | `fish tests/fish/e2e_interactive_session.test.fish` | gate |
| Bash/Zsh live daemon | Autostart to first prompt; live git content (Zsh repaints idle, Bash at the next prompt, by measurement); re-registration after an agent restart; stale git recovery with the agent down; config reload via the reload flag and SIGURG; nc fallback bounded; path parity with `gpy debug paths` | `tests/lib/shell_e2e.sh`: a sandbox, a real agent, a real `bash -i` / `zsh -i` on a pty | `bash tests/bash/e2e_*.test.bash` and `zsh tests/zsh/e2e_*.test.zsh` (one file at a time) | gate |
| Installer, real binaries | `install.sh`: install, first `fish -i` prompt through config.fish, upgrade over a stub old agent instead of a real old daemon (config preserved, binary backed up, the old agent asked to shut down and replaced), `gpy uninstall` leaving nothing behind. `install-oneline.sh`: the same for fish, zsh and bash behind a fake `curl` | The debug binaries packaged like the release archive, installed into a sandboxed `~/.local/bin` | `bash tests/bash/install_e2e_real_binary.test.bash` and `bash tests/bash/install_oneline_e2e_real_binary.test.bash` | gate |
| Release smoke | The packaged binaries install, report the tag's version, render a oneshot, answer `status`, and print one prompt per shell; a binary that answers `--version` but nothing else fails it | `scripts/smoke-release.sh` on the payload `scripts/package-release.sh` produced; the `smoke` job in `release.yml` blocks `create-release` | `bash tests/repo/release_smoke.test.bash` locally; `scripts/smoke-release.sh --package dist --version vX.Y.Z` on a payload | gate (the local test) |
| Container fresh install and upgrade scenarios | A stock `ubuntu:24.04` image with an empty `$HOME` installs from an archive built from the checkout and renders one prompt in fish, zsh and bash. Then, one fresh container each: the published v0.10.5 with its agent running and a Bash session open, upgraded through the new `install-oneline.sh`, leaves one agent of the new version and a clean `gpy doctor`; the published v0.8.0 (pre-0.9 Fish layout, plus the `conf.d` loader the checkout scripts of that era copied) has its loader retired and old directories listed by `gpy setup`, and `gpy uninstall` returns the user's own `fish_prompt.fish` and `config.fish` byte for byte and names the moved-aside loader backup it leaves in place (`Left in place:`); a second `gpy setup` per shell changes nothing and a block missing its end marker is reported incomplete, with `gpy setup` exiting 5 (the installers treat 5 as a warning: the install finishes and ends with a line saying GPY is not active); a repository's `core.fsmonitor` hook never runs from oneshot, IPC, a Bash prompt or `gpy doctor` (and does run under plain `git status`); pinned Rust, Go and mise toolchains are probed only with the auto-install suppression variables and never asked to install | `tests/docker/Dockerfile.fresh-install` (release build inside the image), `smoke-release.sh` and `tests/docker/scenarios/*.sh` as an unprivileged user; the old releases are downloaded from GitHub and checked against their `.sha256` sidecars, and a failed download is reported as such, apart from a failed assertion; the `fresh-install` job in `pr-gate.yml` | `scripts/test-fresh-install.sh` (needs a docker daemon and access to github.com) | workflow |
| Fish, Bash, Zsh function-level suites | Segment rendering, IPC encoding, cache keys, completions, per-prompt restart check | Sourced functions, stub listeners, text pins | `just test-shell`; `./scripts/test-fish.sh`; `./scripts/quality-check.sh --shell-only` | gate |
| Repository invariants | CI gate shape, workflow hardening, release contract and packaging, MSRV and toolchain pins, privacy patterns, doc links, the file-size gate | `tests/repo/*.test.bash`; YAML and TOML read with mikefarah `yq` (≥ 4.52.4; skipped locally when missing, a failure under `CI` or `GPY_GATE_STRICT`) | `./scripts/quality-check.sh --shell-only repo`; `bash tests/repo/<file>.test.bash` | gate |
| Windows | The CLI-only claim: build, library unit tests, and the six hermetic CLI integration targets | `.github/workflows/windows-gate.yml`, called by `pr-gate.yml` and `cross-platform-test.yml`; compile reproduced locally in a Linux container with mingw | `gh -R jpease/gpy workflow run windows-gate.yml --ref <branch>` | workflow (every PR, part of `gate-result`) |
| WSL | The WSL claim: the agent builds and runs under a real WSL 2 kernel, `gpy setup` reports fonts as undetectable there, `oneshot git` works against a repository on the Linux filesystem and on a Windows drive, and Fish, Bash and Zsh agree under the contract suite | `.github/workflows/wsl-smoke.yml` (`Vampire/setup-wsl`, Ubuntu 24.04 on `windows-latest`) running `scripts/wsl-smoke.sh --contract` | Inside a WSL distribution with the agent built: `scripts/wsl-smoke.sh [--contract]` | workflow (own-files pull requests, weekly, manual; not in `gate-result`) |
| Coverage | A line-coverage figure for `gpy-agent` | `cargo llvm-cov nextest` over the same suite as the Rust tier; non-gating; `lcov.info` uploaded by the ubuntu pr-gate | `just coverage` | workflow (non-gating) |

The Fish, Bash and Zsh suite READMEs (`tests/fish/README.md`,
`tests/bash/README.md`, `tests/repo/README.md`, `tests/zsh/README.md`) explain how to run and write
each suite; shared shell E2E helpers (`fail`, `pass`, `test_finish`) live in
`tests/lib/shell_e2e.sh`;
`gpy-agent/tests/README.md` covers the Rust harnesses and the `test-support`
surface the integration targets use.

## Rules every tier follows

- Assert content, not presence: strip escapes first, then look for the exact
  token (glyphs are looked up in `git_resolver.rs`, never typed).
- No fixed sleeps for synchronisation: bounded polls (`poll_until` in
  `tests/lib/test_helpers.fish`, `shell_e2e_poll` in `tests/lib/shell_e2e.sh`),
  and the transcript or agent log dumped on failure. A sleep stays only where
  elapsed time is the behaviour under test (a throttle, a TTL, a measured
  duration) or a window in which something must *not* happen, and says so in
  a comment.
- No test mutates the checkout; every spawned agent is owned by a teardown
  guard that runs on success, failure, `exit`, SIGINT, SIGTERM and SIGHUP and
  kills only the PIDs and sockets that test started (never by process name):
  `test_guard_arm` / `test_track_pid` / `test_track_dir` in
  `tests/lib/test_helpers.fish`, the `shell_e2e_init` EXIT trap in
  `tests/lib/shell_e2e.sh`, and a per-file sandbox root in
  `scripts/quality-check.sh`. `scripts/cleanup-test-agents.sh` is only the
  reaper for daemons a killed Rust test run orphans under the GPY-owned test
  root.
- A new test is run once against a deliberately broken tree before it lands,
  and the commit says so.

## Supported git versions

GPY tests against the oldest git shipped by any OS release still in free vendor
support. Paid extended support does not count. The rule has a date anyone can
check, and it names the oldest git a user on a supported OS is likely to have.

The floor is **git 2.34**, the package in Ubuntu 22.04. Review it when that
release leaves standard support on 2027-05-31. Stock git as of 2026-12-25:

| OS | Oldest release in free support | git | Support ends |
|---|---|---|---|
| Ubuntu | 22.04 LTS | 2.34.1 | [2027-05-31](https://ubuntu.com/22-04) |
| macOS | Sonoma 14 | 2.39.5 (Command Line Tools; not confirmed on a Sonoma machine) | not published |
| RHEL | 8.10 | [2.43.7](https://access.redhat.com/errata/RHSA-2026:104818) | [2029-05-31](https://access.redhat.com/support/policy/updates/errata) |
| Windows | any | git is not included | n/a |

`just test-old-git` (needs Docker; not run in CI) runs the untracked-cache guard
tests and the promisor-remote lazy-fetch test on Ubuntu 22.04's git and on the
newest stable release, built from source. No other test is run against a chosen
git version.

## Coverage

`just coverage` writes `gpy-agent/lcov.info` and prints the summary table.
The ubuntu pr-gate runs the same command as a non-gating step and uploads the
file as the `coverage-lcov` artifact. There is no threshold yet.

First recorded figure (2026-09-07, macOS, `cargo llvm-cov nextest
--features test-support` over the full Rust suite): see the table below.

| Date | Lines | Functions | Regions | Notes |
|---|---|---|---|---|
| 2026-09-07 | 91.92% (37402 lines, 3021 missed) | 89.59% (4208 functions, 438 missed) | 91.96% | first measurement, local macOS run, 2109 tests |

## CI coverage by platform

The support limits are stated in
[Compatibility](../user/compatibility.md#operating-systems); this section lists what CI runs
behind them. The Windows and WSL workflows are in the tiers table above.

`pr-gate.yml` runs on every pull request to `main` (and on manual dispatch).
`cross-platform-test.yml` runs after every push to `main`, weekly, and on
manual dispatch. When it fails on `main` only because GitHub never assigned a
runner to some jobs, `rerun-unacquired.yml` re-runs those jobs, up to three
times. The PR gate runs, each as its own job so one failure never hides
another's verdict:

- the Rust gate (format, strict clippy, nextest, doc tests, `cargo audit`,
  `cargo deny`, a release build; on macOS that build is `release-dist`, and
  its `gpy` must link only libSystem);
- the Fish, Bash and Zsh integration suites and the repository invariant
  tests on `ubuntu-latest` and `macos-latest`;
- the repository checks (licenses, privacy patterns, links, file size), Fish
  lint, `shellcheck` and `actionlint`, on `ubuntu-latest` only, since their
  result does not depend on the platform;
- the absolute performance budgets (`scripts/bench.sh --ci`);
- a clean-container fresh install on `ubuntu:24.04`, with the upgrade,
  idempotency and repository-code scenarios in `tests/docker/scenarios/`;
- the reasons-on-new-allows check (`scripts/check-new-allows.py`);
- the Windows leg.

A pull request that changes only documentation runs less: the Linux Rust gate, since
some of its tests compare the reference pages with the code, the `checks` and `repo`
shell parts on Linux, and the new-allows check. `scripts/ci-docs-only.sh` decides, and
counts as documentation only Markdown in the root, `docs/` and `assets/`, and images in
the last two. `gate-result` accepts a skipped job only in such a run.

Two further jobs are non-gating, and `gate-result` does not wait for them:
coverage, and `perf-advisory` (the base-vs-head canary and the strict p99
script-segment deadline test).

The Rust and shell legs run through the reusable `gate-legs.yml`, so their
checks are named `gate-legs / …`, and `cross-platform-test.yml` calls the same
workflow after a merge. There, a push to `main` skips the three macOS shell
shards when `scripts/release-gate-proven.sh` proves that the PR gate passed on
the same tree; if it cannot, they run. The macOS Rust leg, the Linux legs and
the Windows leg always run, and so does every leg of the weekly and manual
runs. The one check to require in the branch ruleset is
`gate-result`, which fails unless every one of those jobs succeeded, apart from the documentation-only case above. The PR
gate runs on pull requests from forks with a read-only token and no secrets.

`release.yml` reuses the same legs (`gate-legs.yml`, `windows-gate.yml`, and
the fresh-install job) when `scripts/release-gate-proven.sh` cannot prove that
the PR gate already passed on the tagged tree, and always runs
`just bench-ci`. `tests/repo/release_gate_proven.test.bash` pins that shape.

| Platform | What CI runs |
|---|---|
| Linux x86_64 | Every tier on every pull request on `ubuntu-latest` (Fish 4, zsh, bash), including the shell end-to-end suites against a real agent on a pseudo-terminal; `scripts/test-fresh-install.sh` in a stock `ubuntu:24.04` container renders a first prompt in fish, zsh and bash and runs the upgrade and security scenarios |
| Linux aarch64 | Built and checked against the glibc floor (`GPY_GLIBC_FLOOR` in `.github/workflows/release.yml`); not run |
| Linux release binaries | The release job rejects a binary that references a newer glibc than the floor and runs the x86_64 binaries in `ubuntu:20.04` |
| macOS Apple Silicon | Every tier, including the shell end-to-end suites, on every pull request on `macos-latest` |
| macOS Intel | Built and checksummed in the release; not run |
| Windows native | `windows-gate.yml` builds the agent with `cargo build --locked`, runs the library unit tests with `cargo nextest run --locked --profile ci-windows --lib`, and runs six CLI integration targets through nextest (same profile): `gpy_cli_tests`, `cli_config_mutation_tests`, `config_concurrent_save_tests`, `theme_import_tests`, `init_command_tests`, `cli_integration_tests`. It runs no Fish, Bash or Zsh suites, because the prompt talks to the agent over a Unix domain socket, which native Windows does not provide; end-to-end behaviour there is unmeasured |
| WSL | `wsl-smoke.yml` builds the agent in Ubuntu 24.04 under WSL 2 on a Windows runner and runs `scripts/wsl-smoke.sh` and the cross-shell contract suite, when its own files change, weekly and on demand; it is not part of the PR gate |
