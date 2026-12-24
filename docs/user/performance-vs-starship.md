# GPY vs Starship: prompt latency

Measured on an M4 Max in December 2026, GPY 0.15 against
[Starship](https://starship.rs) 1.28:

- **A whole prompt** takes GPY 3 to 6 ms on macOS, in every shell and at every
  repository size, because the agent has the git status ready. Starship takes 12 to
  15 ms on a small repository and about 148 ms on kubernetes, where it runs git status
  for each prompt.
- **On Linux** (November 2026), GPY takes about 1.5 ms, and Starship about 4 ms on the
  small repository and 45 to 58 ms on kubernetes.
- **A saved file** shows in GPY's prompt about 140 ms later on macOS and 110 ms on Linux.
  Starship's prompt is always current when drawn.
- **Without the agent**, Starship is 1.1 to 1.5 times faster on small repositories and
  GPY 1.6 to 2.5 times faster on large ones. The large-repository lead comes mostly from
  [git's untracked cache](#why-the-untracked-cache-matters).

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

macOS (Apple M4 Max, macOS 27.2.0; Bash 5.3, Zsh 5.9, Fish 4.9):

| Repository | Shell | Scenario | GPY | Starship |
|---|---|---|---:|---:|
| tiny-express | Bash | steady | 3.77 [3.73-4.05] | 14.24 [14.01-14.59] |
| tiny-express | Bash | cd | 4.09 [3.96-4.30] | 14.33 [14.12-14.54] |
| tiny-express | Bash | edit | 3.99 [3.89-4.29] | 14.63 [14.37-15.30] |
| tiny-express | Zsh | steady | 3.40 [3.33-3.52] | 13.22 [13.01-13.49] |
| tiny-express | Zsh | cd | 3.79 [3.64-3.91] | 13.34 [13.09-13.65] |
| tiny-express | Zsh | edit | 3.58 [3.52-3.65] | 13.54 [13.21-13.84] |
| tiny-express | Fish | steady | 2.99 [2.89-3.05] | 12.33 [12.22-12.64] |
| tiny-express | Fish | cd | 3.21 [3.15-3.31] | 12.38 [12.26-12.59] |
| tiny-express | Fish | edit | 3.10 [3.04-3.22] | 12.53 [12.41-12.97] |
| medium-kubernetes | Bash | steady | 3.87 [3.83-5.20] | 148.68 [147.78-149.97] |
| medium-kubernetes | Bash | cd | 5.58 [4.88-5.82] | 148.69 [147.71-149.89] |
| medium-kubernetes | Bash | edit | 4.11 [3.86-4.39] | 148.80 [148.04-149.42] |
| medium-kubernetes | Zsh | steady | 3.58 [3.43-3.76] | 147.25 [147.11-148.91] |
| medium-kubernetes | Zsh | cd | 3.77 [3.54-4.69] | 147.68 [147.08-148.24] |
| medium-kubernetes | Zsh | edit | 3.77 [3.65-4.14] | 148.01 [147.25-148.74] |
| medium-kubernetes | Fish | steady | 3.32 [3.25-3.45] | 146.86 [146.62-147.70] |
| medium-kubernetes | Fish | cd | 3.38 [3.29-3.52] | 147.50 [146.44-148.90] |
| medium-kubernetes | Fish | edit | 3.26 [3.18-3.71] | 147.96 [147.09-149.69] |

Linux (Debian 13 in Docker Desktop's VM on the same machine, 8 CPUs; Bash
5.2, Zsh 5.9, Fish 4.0). Not re-run for this release: these figures are from
2026-11-19, with the 0.12 code at commit `58adc132` against Starship 1.27.0:

| Repository | Shell | Scenario | GPY | Starship |
|---|---|---|---:|---:|
| tiny-express | Bash | steady | 1.14 [1.13-1.16] | 3.91 [3.89-3.97] |
| tiny-express | Bash | cd | 1.28 [1.26-1.28] | 3.94 [3.88-3.97] |
| tiny-express | Bash | edit | 1.18 [1.18-1.22] | 3.91 [3.83-4.00] |
| tiny-express | Zsh | steady | 1.29 [1.28-1.30] | 3.70 [3.53-3.78] |
| tiny-express | Zsh | cd | 1.42 [1.38-1.45] | 3.73 [3.70-3.86] |
| tiny-express | Zsh | edit | 1.33 [1.32-1.36] | 3.76 [3.69-3.81] |
| tiny-express | Fish | steady | 1.31 [1.29-1.34] | 3.83 [3.73-3.88] |
| tiny-express | Fish | cd | 1.47 [1.45-1.50] | 3.91 [3.87-3.94] |
| tiny-express | Fish | edit | 1.37 [1.34-1.38] | 3.89 [3.84-3.94] |
| medium-kubernetes | Bash | steady | 1.18 [1.12-1.20] | 57.72 [44.72-60.23] |
| medium-kubernetes | Bash | cd | 1.28 [1.27-1.71] | 57.53 [45.00-58.25] |
| medium-kubernetes | Bash | edit | 1.19 [1.17-1.45] | 51.52 [45.05-58.37] |
| medium-kubernetes | Zsh | steady | 1.31 [1.27-1.77] | 44.97 [44.55-57.72] |
| medium-kubernetes | Zsh | cd | 1.43 [1.34-1.95] | 44.72 [44.47-57.90] |
| medium-kubernetes | Zsh | edit | 1.39 [1.25-1.56] | 44.78 [44.61-45.03] |
| medium-kubernetes | Fish | steady | 1.52 [1.49-1.56] | 57.71 [57.54-57.91] |
| medium-kubernetes | Fish | cd | 1.45 [1.41-1.47] | 57.62 [45.04-58.05] |
| medium-kubernetes | Fish | edit | 1.36 [1.34-1.37] | 58.18 [57.77-58.56] |

The macOS numbers are GPY 0.15.0 plus 11 commits (`5b0750f`, `release-dist`) against
Starship 1.28.0, on 2026-12-08.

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
| macOS | tiny-express | 133 / 138 / 146 | 139 / 144 / 146 |
| macOS | medium-kubernetes | 138 / 146 / 149 | 141 / 148 / 150 |
| Linux | tiny-express | 107 / 108 / 109 | 107 / 108 / 109 |
| Linux | medium-kubernetes | 112 / 114 / 115 | 111 / 114 / 114 |

A prompt drawn inside that window shows the previous state, then repaints.

### Why Linux is faster

Both platforms ran on the same M4 Max (these figures and the Linux rows above
are from 2026-11-19; not re-run). Starting a process and walking a file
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
carry its overhead; treat them as indicative. GPY ran without its bundled
`hostname` and `username` plugins, which are off by default.

## Git status, one process

Median wall-clock time of one process invocation, in milliseconds. Lower is
better; a ratio below 1.00 means GPY is faster. "GPY prompt" is `gpy prompt bash`
run in the repository with the agent off and only the git segment: what your
shell runs when no agent is reachable. "GPY oneshot" is `gpy-agent oneshot git`,
the tooling command, kept for comparison with earlier runs. The ratio is
GPY prompt / Starship.

| Repository (tracked files) | Scenario | GPY prompt | GPY oneshot | Starship | Ratio |
|---|---|---:|---:|---:|---:|
| tiny-express (225) | clean | 7.71 | 8.30 | 5.33 | 1.45 |
| tiny-express (225) | dirty | 7.78 | 8.37 | 5.42 | 1.44 |
| small-redis (1,680) | clean | 8.46 | 9.15 | 7.42 | 1.14 |
| small-redis (1,680) | dirty | 8.56 | 9.27 | 7.54 | 1.14 |
| medium-kubernetes (27,597) | clean | 50.36 | 50.89 | 127.80 | 0.39 |
| medium-kubernetes (27,597) | dirty | 51.34 | 51.62 | 128.90 | 0.40 |
| large-tensorflow (34,570) | clean | 49.80 | 50.30 | 83.38 | 0.60 |
| large-tensorflow (34,570) | dirty | 50.47 | 51.13 | 83.23 | 0.61 |

Each cell is 6 rounds of 100 runs per tool (600 samples), with the order of the
tools rotating every round. "GPY faster" (or "Starship faster") is only claimed
when that tool has the lower median in every round; that held in every cell
except small-redis, where macOS Spotlight indexing kept the machine busy and the
harness marked both GPY rows inconclusive (Starship led in every round, and its
7.4 to 7.5 ms matches the previous run). The tiny-express dirty cell is flagged
noisy for the same reason.

The small-repository gap is tracked in
[#199](https://github.com/jpease/gpy/issues/199).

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
| Date | 2026-12-08 |
| GPY | 0.15.0 plus 11 commits (`5b0750f`), `release-dist` build, `gpy-agent` sha256 `92b4759b…cc375`, `gpy` sha256 `71017366…481c7` |
| Starship | 1.28.0, official release binary (sha256 `fa8dca84…c2175`) |
| Machine | Apple M4 Max (12 performance + 4 efficiency cores, 64 GiB), macOS 27.2.0, internal SSD, on AC power |
| git | 2.56.1 |
| hyperfine | 2.0.0 |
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
| unset (the default here, and typical) | the fixture primes the cache, as your own git commands would; GPY's one-shot path does not add it, the agent does | 51.8 / 128.4 ms |
| `true`, for both tools | same | 51.4 / 140.9 ms |
| `false` | GPY respects it and loses its fast path | 142.5 / 129.6 ms |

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
