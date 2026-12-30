# GPY vs Starship: prompt latency

Measured on an M4 Max on 2026-12-30, GPY 0.17 against
[Starship](https://starship.rs) 1.28:

- **A whole prompt** takes GPY 3 to 4 ms on macOS, in every shell and at both
  repository sizes, because the agent has the git status ready. Starship takes 13 to
  15 ms on a small repository and about 151 ms on kubernetes, where it runs git status
  for each prompt.
- **On Linux**, GPY takes 0.9 to 1.5 ms, and Starship about 4 ms on the small
  repository and 50 to 65 ms on kubernetes.
- **A saved file** shows in GPY's prompt about 135 ms later on macOS and 110 ms on Linux.
  Starship's prompt is always current when drawn.
- **Without the agent**, Starship is 1.1 to 1.4 times faster on small repositories and
  GPY 1.7 to 2.5 times faster on large ones. The large-repository lead comes mostly from
  [git's untracked cache](#why-the-untracked-cache-matters).

Figures published before this run were measured without GPY's bundled `hostname`
and `username` plugins, which `gpy setup` installs; these include them.

Absolute numbers depend on the machine. You can [run it yourself](#run-it-yourself).

## Whole prompt, per shell

The time you wait at each prompt for the clock, last command duration, directory,
git branch, state and status, drawn through each tool's own shell integration: GPY's `bash/gpy.bash`,
`zsh/gpy.zsh` and `fish_prompt.fish` with its agent running, against
`starship init <shell>`. Language detection is off in both. Median
milliseconds per prompt (min-max of the round medians); lower is better.

`steady` draws every prompt in the repository root; `cd` changes directory
before each prompt; `edit` modifies a tracked file before every other prompt
and restores it before the next, so git status changes between prompts.

macOS (Apple M4 Max, macOS 27.3.1; Bash 5.3, Zsh 5.9, Fish 4.10):

| Repository | Shell | Scenario | GPY | Starship |
|---|---|---|---:|---:|
| tiny-express | Bash | steady | 2.97 [2.91-3.04] | 14.79 [14.28-15.00] |
| tiny-express | Bash | cd | 3.27 [3.25-3.35] | 14.91 [14.50-15.10] |
| tiny-express | Bash | edit | 3.17 [3.13-3.24] | 15.02 [14.86-15.18] |
| tiny-express | Zsh | steady | 3.44 [3.36-3.52] | 13.81 [13.38-13.93] |
| tiny-express | Zsh | cd | 3.81 [3.70-3.91] | 13.92 [13.71-14.10] |
| tiny-express | Zsh | edit | 3.74 [3.67-3.95] | 13.81 [13.69-13.88] |
| tiny-express | Fish | steady | 3.07 [3.00-3.10] | 12.98 [12.82-13.06] |
| tiny-express | Fish | cd | 3.27 [3.23-3.40] | 12.99 [12.87-13.32] |
| tiny-express | Fish | edit | 3.16 [2.88-3.52] | 13.10 [12.86-13.43] |
| medium-kubernetes | Bash | steady | 3.09 [2.94-4.40] | 151.91 [151.03-152.22] |
| medium-kubernetes | Bash | cd | 3.40 [3.38-3.47] | 150.83 [150.55-152.29] |
| medium-kubernetes | Bash | edit | 3.34 [3.29-3.43] | 151.55 [150.75-153.01] |
| medium-kubernetes | Zsh | steady | 3.63 [3.52-3.72] | 151.43 [149.87-153.91] |
| medium-kubernetes | Zsh | cd | 4.03 [3.80-5.11] | 150.27 [149.98-151.72] |
| medium-kubernetes | Zsh | edit | 3.80 [3.75-3.83] | 150.84 [149.93-151.78] |
| medium-kubernetes | Fish | steady | 3.33 [3.22-4.33] | 150.82 [149.44-151.25] |
| medium-kubernetes | Fish | cd | 3.41 [3.33-3.51] | 150.13 [149.11-151.03] |
| medium-kubernetes | Fish | edit | 3.30 [3.22-3.38] | 151.06 [149.64-152.43] |

Linux (Debian 13 in Docker Desktop's VM on the same machine, 8 CPUs; Bash
5.2, Zsh 5.9, Fish 4.0):

| Repository | Shell | Scenario | GPY | Starship |
|---|---|---|---:|---:|
| tiny-express | Bash | steady | 0.90 [0.88-0.91] | 4.29 [4.20-4.31] |
| tiny-express | Bash | cd | 1.06 [1.00-1.08] | 4.25 [4.20-4.29] |
| tiny-express | Bash | edit | 0.94 [0.93-0.98] | 4.29 [4.25-4.35] |
| tiny-express | Zsh | steady | 1.21 [1.20-1.23] | 3.93 [3.90-4.05] |
| tiny-express | Zsh | cd | 1.37 [1.33-1.51] | 3.98 [3.89-4.02] |
| tiny-express | Zsh | edit | 1.28 [1.22-1.30] | 4.02 [3.97-4.07] |
| tiny-express | Fish | steady | 1.31 [1.29-1.32] | 4.16 [4.09-4.18] |
| tiny-express | Fish | cd | 1.48 [1.47-1.49] | 4.18 [4.10-4.21] |
| tiny-express | Fish | edit | 1.37 [1.32-1.48] | 4.15 [4.12-4.25] |
| medium-kubernetes | Bash | steady | 0.92 [0.90-0.98] | 65.04 [49.91-65.31] |
| medium-kubernetes | Bash | cd | 1.02 [1.01-1.18] | 65.09 [49.82-65.96] |
| medium-kubernetes | Bash | edit | 0.99 [0.84-1.20] | 56.74 [49.76-65.18] |
| medium-kubernetes | Zsh | steady | 1.25 [1.10-1.50] | 50.24 [49.98-65.21] |
| medium-kubernetes | Zsh | cd | 1.35 [1.32-1.50] | 50.02 [49.60-65.86] |
| medium-kubernetes | Zsh | edit | 1.30 [1.27-1.37] | 49.95 [49.62-50.14] |
| medium-kubernetes | Fish | steady | 1.48 [1.45-1.50] | 64.91 [64.76-65.27] |
| medium-kubernetes | Fish | cd | 1.46 [1.44-1.51] | 65.23 [49.68-65.78] |
| medium-kubernetes | Fish | edit | 1.35 [1.32-1.37] | 64.83 [64.46-65.27] |

Both sets are from 2026-12-30: GPY at commit `0ae55770`, the 0.17.0 candidate
(its binaries still report 0.16.1), against Starship 1.28.1.

### How fresh is a GPY prompt?

Starship computes git status while it draws, so its prompt is always current
and pays for it in the tables above. GPY draws from the agent's cache: after
a file is saved, the agent's watcher waits 100 ms for related changes, rescans
the changed paths and rewrites the cache, and idle Zsh and Fish prompts
repaint then (Bash shows it at its next prompt). Milliseconds from writing a
tracked file until `gpy prompt` shows the change, and from restoring it until
the clean prompt is back (median / p90 / max of 20 edits):

| Platform | Repository | Edit shown | Restore shown |
|---|---|---:|---:|
| macOS | tiny-express | 130 / 133 / 135 | 131 / 138 / 138 |
| macOS | medium-kubernetes | 134 / 138 / 142 | 138 / 144 / 146 |
| Linux | tiny-express | 106 / 107 / 108 | 107 / 108 / 109 |
| Linux | medium-kubernetes | 113 / 114 / 116 | 114 / 117 / 119 |

A prompt drawn inside that window shows the previous state, then repaints.

### Why Linux is faster

Both platforms ran on the same M4 Max (the figures in this section are from
2026-11-19 and were not re-run). Starting a process and walking a file
tree both cost several times more on macOS:

| | macOS | Linux VM |
|---|---:|---:|
| `/usr/bin/true` | 0.72 ms | 0.16 ms |
| `gpy --version` | 1.65 ms | 0.40 ms |
| `git status`, medium-kubernetes, no untracked cache | 145 ms | 37 ms |
| Starship git-only prompt, same repository | 117 ms | 44 ms |

A GPY prompt is mostly process start-up, so it follows the first two rows;
Starship on a large repository is mostly the tree walk, so it follows the
last two.

### Method

Method (`benchmarks/compare-starship/prompts.sh`): a sample is one fresh
shell that loads the integration, draws one prompt, then 20 more; per prompt
= (median of the 21-prompt samples - median of the 1-prompt samples) / 20, so
shell start-up and loading the integration cancel out. 6 rounds (plus a
warmup) x 5 samples per configuration, in rotated order. Both tools run in a
sandbox: an empty `HOME`, the machine's git configuration off, and a private
copy of each fixture whose index is refreshed once before timing, as a
user's own git commands keep it fresh. The Linux numbers come from a VM and
carry its overhead; treat them as indicative. GPY has its bundled
`hostname` and `username` plugins installed, as `gpy setup` leaves them.

## Git status, one process

Median wall-clock time of one process invocation, in milliseconds. Lower is
better; a ratio below 1.00 means GPY is faster. "GPY prompt" is `gpy prompt bash`
run in the repository with the agent off and only the git segment: what your
shell runs when no agent is reachable. "GPY oneshot" is `gpy-agent oneshot git`,
the tooling command, kept for comparison with earlier runs. The ratio is
GPY prompt / Starship.

| Repository (tracked files) | Scenario | GPY prompt | GPY oneshot | Starship | Ratio |
|---|---|---:|---:|---:|---:|
| tiny-express (225) | clean | 7.37 | 8.05 | 5.25 | 1.40 |
| tiny-express (225) | dirty | 7.38 | 7.89 | 5.19 | 1.42 |
| small-redis (1,680) | clean | 8.33 | 9.05 | 7.44 | 1.12 |
| small-redis (1,680) | dirty | 8.41 | 9.16 | 7.45 | 1.13 |
| medium-kubernetes (27,597) | clean | 51.16 | 52.07 | 129.50 | 0.40 |
| medium-kubernetes (27,597) | dirty | 52.39 | 53.03 | 130.54 | 0.40 |
| large-tensorflow (34,570) | clean | 50.00 | 50.78 | 83.53 | 0.60 |
| large-tensorflow (34,570) | dirty | 50.68 | 51.29 | 83.85 | 0.60 |

Each cell is 6 rounds of 100 runs per tool (600 samples), with the order of the
tools rotating every round. "GPY faster" (or "Starship faster") is only claimed
when that tool has the lower median in every round, which held in every cell.
The medium-kubernetes rows come from a second run of that repository: other
activity on the machine overlapped the first.

[#199](https://github.com/jpease/gpy/issues/199) records the investigation of the
small-repository gap.

### What changed in Starship 1.28.0

The 2026-11-26 run measured Starship 1.27.0 at about 12 ms on tiny-express; 1.28.0
takes about 5.3 to 5.7 ms. Timing the release binaries directly (same fixture,
config and environment) put 1.24 to 1.27 at 8.9 to 9.1 ms and 1.28.0 at 5.95 ms.
The cause is [starship#7870](https://github.com/starship/starship/pull/7870):
1.27 ran `git for-each-ref` as a subprocess on every prompt to read ahead/behind
counts, even with no upstream, which costs about 3 ms on macOS; 1.28 computes
them in-process with gix. With ahead/behind switched off in the config, 1.27
measures 6.1 ms, the same as 1.28.

The same release dropped the 3-thread cap on macOS git status. On
medium-kubernetes that raised Starship's CPU time from about 190 to 510 ms and
its wall time from about 105 to 119 ms in a direct timing; setting
`STARSHIP_NUM_THREADS=3` restored 103 ms.

### What was measured

| | |
|---|---|
| Date | 2026-12-30 |
| GPY | commit `0ae55770` (reports 0.16.1), `release-dist` build. macOS: built with Rust 1.101.0, `gpy-agent` sha256 `aca4d5b1…54424`, `gpy` sha256 `46356afd…b041e`. Linux: built in `rust:1.101.0-slim-trixie`, `gpy-agent` sha256 `032b00dd…72e41`, `gpy` sha256 `fc705da8…1fafd` |
| Starship | 1.28.1, official release binary (macOS sha256 `db49e86b…b23d`) |
| Machine | Apple M4 Max (12 performance + 4 efficiency cores, 64 GiB), macOS 27.3.1, internal SSD, on AC power. Containers stopped. `fseventsd` was restarted before the run |
| git | 2.98.0 (one process), 2.54.0 Apple (whole prompt, macOS), 2.47.3 (Linux) |
| hyperfine | 2.0.0 (macOS), 1.19.0 (Linux) |
| Fixtures | `expressjs/express` v5.1.0, `redis/redis` 8.0.0, `kubernetes/kubernetes` v1.34.0, `tensorflow/tensorflow` v2.20.0, each pinned to an exact commit ([`repos.lock`](../../benchmarks/compare-starship/repos.lock)) |
| `core.untrackedCache` | unset in the fixtures (see below) |

The raw report, including per-round medians, p95s, the commands timed and the
machine-activity record for each block, is what produced this table. Every
run writes one to `bench-results/compare-starship/<timestamp>/report.md`.

Both tools are asked for the same thing: branch, repository state (rebase,
merge, ...) and working-tree status. Starship is restricted to
`$git_branch$git_state$git_status` so it does no language detection or directory
truncation. Each runs with an empty `HOME` and with the machine's git
configuration switched off. Before timing, the harness checks that both tools
report the expected clean or dirty state and aborts if either does not.

- **clean**: the pinned commit, nothing modified.
- **dirty**: one unstaged edit, one staged edit and one untracked file.

### Why the untracked cache matters

The GPY agent adds git's untracked cache (`core.untrackedCache`) to a
repository's index where you have not set it either way, and your own git
commands can add it too. Starship never uses it. That is most of GPY's lead on
large repositories, so the results depend on this setting:

| Fixture setting | What happens | medium-kubernetes (GPY / Starship) |
|---|---|---|
| unset (the default here, and typical) | the fixture primes the cache, as your own git commands would; GPY's one-shot path does not add it, the agent does | 51.2 / 129.5 ms |
| `true`, for both tools | same | 51.1 / 129.7 ms |
| `false` | GPY respects it and loses its fast path | 141.1 / 129.7 ms |

If you have set `core.untrackedCache = false` yourself, GPY honours that, as
git and other tools do, and large repositories take about 2.8 times longer. The
benchmark can measure all three; see the options below.

### What this does not show

- **It is not the latency you see at your prompt.** That is the
  [whole-prompt table](#whole-prompt-per-shell) above: in a shell, GPY answers
  from a long-running agent. This benchmark times `gpy prompt` with the agent
  off, the no-agent fallback that, like Starship, starts a new process for every
  call and scans git in it, plus `gpy-agent oneshot git`. It is the
  like-for-like process comparison.
- Powerlevel10k and other prompts, which use a different architecture.
- A fixed point in time. The versions above are the ones this run measured; the
  harness's default pins move with later releases, so name those versions to
  repeat it.

Absolute numbers depend on the machine. Treat the ratios as the result and the
milliseconds as context.

## Run it yourself

You need `git`, `curl`, `tar`, `jq` and [`hyperfine`](https://github.com/sharkdp/hyperfine)
(1.x or 2.x), on macOS or Linux. From a clone of the repository:

```sh
just bench-compare
# or, without just:
./benchmarks/compare-starship/run.sh
```

That downloads the pinned GPY and Starship releases (checking each against its
published SHA-256), fetches the four fixture repositories (about 900 MB in
total, once, cached in `~/.cache/gpy-bench`), and runs everything. A
full run takes about 10 to 45 minutes depending on how busy the machine is.

Close other work first and stay on AC power. The harness watches system-wide CPU
use for the whole run, subtracts what the benchmark itself uses, re-runs any
block that overlapped with other activity, and says so in the report if it could
not get a quiet window. Do not touch the machine while it runs.

Useful variations:

```sh
# The Starship on your PATH, or the newest releases of both
./benchmarks/compare-starship/run.sh --starship system
# Your installed GPY (an existing gpy-agent binary) against the pinned Starship
./benchmarks/compare-starship/run.sh --gpy "$(command -v gpy-agent)"
./benchmarks/compare-starship/run.sh --gpy latest --starship latest

# One repository, a quick check of the setup
./benchmarks/compare-starship/run.sh --repos tiny-express --scenarios clean \
    --rounds 5 --runs 20 --force

# The untracked-cache variants: unset (default), on, off
./benchmarks/compare-starship/run.sh --untracked-cache off
```

Compare release binaries, not a local `cargo build --release`: local release
builds keep symbols, while shipped binaries use the stripped `release-dist`
profile. Reading the report, the full method, every option and the fairness rules
are in [`benchmarks/compare-starship/README.md`](../../benchmarks/compare-starship/README.md).
If you share a result, include the report's machine and version lines with it.

The whole-prompt comparison needs a `gpy` and `gpy-agent` build, the fixtures
above and the shells you name:

```sh
(cd gpy-agent && cargo build --profile release-dist --bins)
./benchmarks/compare-starship/prompts.sh --gpy-dir "$PWD/gpy-agent/target/release-dist"
```

It copies the fixtures with the `core.untrackedCache` setting the last `run.sh`
left in them, so after a run with `--untracked-cache on` or `off`, run
`./benchmarks/compare-starship/run.sh fixtures` first. Without `--starship` it
uses the Starship on your `PATH`. It does not detect a busy machine: check the
"Load1 per round" line of its report.

### On Linux, in a container

With Docker, from a clone that has the release tags (`git fetch --tags`):

```sh
./benchmarks/compare-starship/linux.sh
```

It builds a Debian 13 image ([`Dockerfile`](../../benchmarks/compare-starship/Dockerfile),
base image pinned by digest) holding Bash, Zsh, Fish, the `tiny-express` and
`medium-kubernetes` fixtures, and the GPY and Starship releases pinned in
`versions.lock`, each checked against its SHA-256. It then runs `prompts.sh` in
it, limited to 8 CPUs, and copies the results to `bench-results/`. The image is
built for the architecture of your Docker daemon, because emulation would make
the timings meaningless. Fixtures and binaries are inside the image, not on a
mounted directory, which is slow on Docker Desktop.

Stop other containers first: they share the same CPUs. `--build-only` builds the
image ahead of time, `--cpus N` changes the limit (it must come first), and other
options go to `prompts.sh`:

```sh
./benchmarks/compare-starship/linux.sh --build-only
# A quick check of the setup; its figures mean nothing
./benchmarks/compare-starship/linux.sh --cpus 2 --repos tiny-express --shells bash \
    --scenarios steady --rounds 1 --runs 2 --iters 2 --fresh-trials 0
```
