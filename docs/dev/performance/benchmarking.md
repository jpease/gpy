# Performance Benchmarking Methodology

This document defines the standard benchmark workflow so results are repeatable and comparable over time.

These runs compare GPY against itself over time, catch regressions, and validate improvements under controlled conditions. Absolute timings vary by machine, filesystem, thermal state, OS background activity, and toolchain details.

For day-to-day development, the repository also provides `just perf-canary`.
This runs a small same-machine comparison between `HEAD` and the last pushed
commit so relative regressions are easier to spot while they are still easy to
attribute. It is a diagnostic early warning, not a replacement for the full
benchmark workflow below.

To compare GPY against Starship on pinned repositories and tool versions, use `just bench-compare`; its method and fairness rules are in [`benchmarks/compare-starship/README.md`](../../../benchmarks/compare-starship/README.md), and the published results are in [GPY vs Starship performance](../../user/performance-vs-starship.md).

## Prompt footprint

`just prompt-footprint` reports the release `gpy` file size and Linux
Cachegrind instructions for `gpy prompt bash --status 0 --pid 1` outside a repository.
The normal release profile has `strip = false`; this measures that file, not
the stripped `release-dist` artifact. Supply `--binary PATH` to reuse a build;
otherwise the script builds with `cargo build --release --locked --bin gpy`.

The sandbox uses a fixed `env -i` environment, temporary HOME and XDG paths,
agent disabled, and bundled plugins installed by `gpy setup`. Cache simulation
is disabled; the script reads `Ir` from the Cachegrind output's summary, takes
the minimum of three runs and rejects measurements whose spread exceeds 2%.
Observed counts varied by up to about 0.5% between runs; the cause has not
been established.
`prompt_binary_size.max_bytes` and `prompt_instructions.max_instructions` in
`benchmarks/perf-budgets.json` are hard ceilings without the shared-runner
`measurement_variance_percent` headroom. Targets record the baseline measured
on the `ubuntu-latest` runner (an emulated amd64 container on an arm64 Mac
counted about 10% more instructions, so local Docker figures are not
comparable). The size maximum is the baseline plus 32 KiB: making language
detection reachable from `gpy prompt` again adds about 47 KB and fails it,
while adding no instructions outside a repository. A change that needs more
room raises the maximum in the same pull request. The instruction maximum is
the baseline plus 5%, rounded up to 10,000.

`--ci` enforces the maxima in the PR performance job and `just bench-ci`.
Install `valgrind` and `jq` on Linux; missing Valgrind fails Linux CI.
Without Valgrind on macOS, only size is checked and instructions are reported
as skipped. The compact report is also appended to `GITHUB_STEP_SUMMARY`.

## Worst-Case Policy

The cached prompt budget (`prompt_render` in `benchmarks/perf-budgets.json`:
20 ms target, 50 ms max) applies to the user-visible cached/instant-response
path, not to fresh full computation in all cases. Fresh git or language recomputation on large or noisy repositories may
take longer and must be communicated separately.

## Environment Requirements

- Close heavy background workloads (IDE indexing, large downloads).
- Run on AC power, not on battery saver.
- Ensure `jq` and `hyperfine` are installed (for shell and CI benchmarks).
- If your configured compiler cache (`rustc-wrapper`) causes errors, disable it for benchmarks with:
  - `RUSTC_WRAPPER=`

## Repeatable Run Protocol

Use this protocol whenever you want numbers that are defensible and comparable across reruns:

1. Start from a clean repo state.
```bash
git status --short
```

2. Confirm the benchmark host is quiet.
- No Time Machine backup
- No Spotlight or IDE indexing spike
- No large downloads, package installs, or other benchmark/test jobs

3. Run benchmarks sequentially, never in parallel.
- Do not overlap `just check`, `cargo bench`, `./scripts/bench.sh`, repo cloning, or `hyperfine` runs.
- Treat any run that overlapped other heavy work as invalid for comparison.

4. Use fresh, known-clean benchmark fixtures for the real-world suite.
```bash
BENCH_DIR=/tmp/gpy-benchmarks ./benchmarks/real-repos/setup-repos.sh
```

5. Disable repo-local fsmonitor for benchmark fixtures before timing them.
```bash
for repo in /tmp/gpy-benchmarks/*/; do
  git -C "$repo" config core.fsmonitor false
done
```

6. Record the machine context with every saved result.
- machine model / CPU
- OS and kernel version
- filesystem type if relevant
- whether backup/indexing activity was confirmed idle
- benchmark scope (`benchmark-mode` or `user-config`)

7. Re-run suspicious results before treating them as meaningful.
- If `System` time is unexpectedly large
- If variance is wide
- If a repo emits fsmonitor or filesystem errors
- If results disagree with targeted A/B measurements

## Standard Benchmark Workflow

GPY uses three different performance layers:

- **Microbenchmarks**: Criterion-based measurements of internal hot paths (`just bench-rust`).
- **Budget checks**: Conservative regression gates used for CI and local verification (`just bench-ci`).
- **Real-world oneshot benchmarks**: Pinned repository runs of `gpy-agent oneshot git --format json` (`just bench-repos` or `benchmarks/real-repos/run.sh`).

Keep their claims separate when communicating performance.

Run benchmarks in this order and record the outputs:

1) CI budget enforcement (authoritative)
```bash
RUSTC_WRAPPER= just bench-ci
```

2) Rust micro-benchmarks (agent internals)
```bash
RUSTC_WRAPPER= just bench-rust
```

3) Plugin discovery overhead (0/10/50 plugins; part of step 2, alone when
   checking the [plugin budgets](plugin-budgets.md))
```bash
(cd gpy-agent && RUSTC_WRAPPER= cargo bench --bench plugin_bench)
```

Optional:
- Real-world repository benchmarks: `just bench-repos` (see [`benchmarks/README.md`](../../../benchmarks/README.md) and [`benchmarks/real-repos/README.md`](../../../benchmarks/real-repos/README.md)).
- Same-machine canary against the last pushed commit: `just perf-canary` (CI runs it against the PR base in `pr-gate.yml`'s non-gating `perf-advisory` job; the budgets in `benchmarks/perf-budgets.json` gate in the `Performance budgets` job).

## Benchmark suites

### Formatter Benchmarks (Rust)

The formatter benchmarks measure the performance of the code paths executed on every prompt render:

```bash
# Run all formatter benchmarks
cd gpy-agent
cargo bench --bench formatter_bench

# Run specific benchmark
cargo bench --bench formatter_bench -- git_status_ansi_short_branch

# Generate HTML report (saved to target/criterion/)
cargo bench --bench formatter_bench
open target/criterion/report/index.html
```

**Key metrics to track:**
- `git_status_ansi_short_branch` - Baseline git rendering (<500μs)
- `git_status_ansi_long_branch` - Long branch name rendering (<1ms)
- `git_status_ansi_truncated_branch` - Branch truncation overhead (should be minimal, <1ms)
- `language_ansi_single` - Single language rendering (<500μs)
- `language_ansi_multiple` - Multiple languages rendering (<1ms)

### Agent Cold-Start Benchmarks (Rust)

`Agent::new()` (`gpy-agent/src/agent/mod.rs`) registers global file watchers and
binds a Unix socket, which makes benchmarking the full constructor
impractical and non-hermetic in a Criterion harness. `agent_startup_bench.rs`
instead benches its dominant sub-steps individually, plus the
version-detection subprocess spawn path that also runs on the first prompt
render (via language detection) but is not itself part of `Agent::new`:

```bash
cd gpy-agent
cargo bench --bench agent_startup_bench
```

**Key metrics to track (baseline, Apple Silicon dev machine, 2026-11-26):**
- `config_load_from_file` - config parsing (`ConfigManager::new`'s
  `load_config_from_file` step) against a representative fixture in a tempdir
  — **18.8µs** mean
- `theme_manager_load` - `ThemeManager::new`, the exact call
  `Agent::init_theme_manager` makes — **35.6µs** mean
- `version_command_spawn` - `execute_version_command`'s spawn +
  own-process-group placement + reader thread + timeout wait + parse, using a
  stub `VersionSource` (`true` / `cmd /C exit 0`) so no real toolchain is
  shelled out to — **1.215ms** mean

These absolute numbers are machine-specific engineering diagnostics, not
promises about any user's host. `version_command_spawn` in particular is dominated by OS process-creation
cost (fork/exec or `CreateProcess`), which varies significantly across
machines and CI runners; its budget carries much larger headroom than the
in-process benchmarks for that reason.

### IPC and Integration Benchmarks

`./scripts/bench.sh --ci` rebuilds the release agent, runs `cargo bench` for the budgeted benchmarks only and enforces the budgets below.
It prints the time of the build, list and measure phases. `just bench-rust` runs every benchmark.
`./scripts/ci-bench.sh` measures the end-to-end shell path (see below).

```bash
./scripts/bench.sh --ci
```

**Key metrics to track:**
- IPC latency (full roundtrip to agent)
- Git status cold start (uncached)
- Language detection (with/without cache)

## End-to-End Prompt & Memory Benchmark

`scripts/ci-bench.sh` measures the *user-visible* path: the real Fish
`fish_prompt`, Bash `PS1` and Zsh `PROMPT` renders, plugin script segments
through the real adapters, and the live `gpy-agent` daemon. It complements the
Rust micro-benchmarks in `scripts/bench.sh` and is run automatically as part of
`just bench-ci`. `scripts/ci-bench.sh --integrity` runs every scenario once with
the least work and enforces no budget; the PR gate's `Performance budgets` job
runs it, so a change that breaks the benchmark fails the PR instead of the
release. A broken measurement is still a hard failure.

### What it measures

| Scenario            | What it exercises                                  | Budget key (`benchmarks/perf-budgets.json`) |
| ------------------- | -------------------------------------------------- | ----------------------------------------------- |
| warm prompt         | Agent up, instant cache fresh (steady-state hit)   | `prompt_render`                                 |
| cold cache          | Instant cache cleared before every render          | `prompt_render_cold`                            |
| stale cache         | Instant cache aged (serve-stale path)              | `prompt_render_stale`                           |
| agent unavailable   | Daemon stopped (graceful fallback)                 | `prompt_render_degraded`                        |
| bash prompt | Agent up; bash/gpy.bash sourced once, __gpy_precmd + ${PS1@P} per render | `prompt_render_bash` |
| zsh prompt | Agent up; zsh/gpy.zsh sourced once, precmd_functions + ${(%)PROMPT} per render | `prompt_render_zsh` |
| script segments | What plugin script segments add to a prompt in each shell (see below) | `script_segments_bash`, `script_segments_zsh`, `script_segments_fish`, `script_segments_shared`, `script_segment_scan` |
| large repository    | Cold git scan on a 1,500-file synthetic repo       | `git_status_cold`                               |
| startup RSS         | Daemon RSS right after it becomes responsive       | `memory_usage`                                  |
| long-running RSS    | Peak daemon RSS under sustained prompt load        | `memory_long_running`                           |
| project RSS growth  | Daemon RSS added from the 5th to the 35th project visited, each scanned for languages | `memory_project_growth` |
| idle CPU            | Agent CPU time over a window with one live shell in a quiet watched repo, as a share of one core | `agent_idle_cpu` |

### Measurement safeguards

- The prompt scenarios call the real `fish_prompt`, `__gpy_precmd` and Zsh
  `precmd`, with the checkout's `fish/functions` forced to the front of
  `fish_function_path` and its `gpy` first on `PATH`, so a globally installed
  GPY can never be measured by mistake.
- Latency is reported as the **amortized per-render** cost: an in-process loop of
  renders is timed and divided by the render count, isolating render work from
  one-time Fish startup and GPY init. (macOS `date` has no `%N`, so amortization
  is the portable way to get per-render resolution.)
- The memory scenario starts a live daemon, confirms its PID and that its socket
  reports `state: running`, samples RSS, then shuts it down cleanly. It fails
  unless that daemon served the prompts (`cache_entries` in `gpy-agent status`).
- Every Fish prompt names the bench daemon's socket, and "agent unavailable"
  runs with `GPY_AGENT_ENABLED=0`, so no other agent is used or started.
- The idle CPU scenario first checks that `gpy-agent status` reports one watched
  repository and one registered shell, so it never measures an agent that has
  nothing to wake for. CPU time comes from `/proc/<pid>/stat` on Linux and
  `ps -o time=` elsewhere, both in 10 ms steps: over the default 20 s window one
  step is 0.05%.
- A broken measurement — non-zero exit, empty prompt output, unparseable timing,
  zero/empty RSS, or an unresponsive daemon — is a **hard failure in every mode**
  and can never be silently reported as a passing zero. Only a *valid* result
  that exceeds its budget is downgraded to a warning in local mode.
- All work happens in an isolated sandbox (`XDG_CACHE_HOME`,
  `XDG_RUNTIME_DIR`, socket, and repositories under a temp dir), so it never
  touches your real cache or agent.

### Script segments

The scenario renders a fixture plugin (`gpy-bench`, written into the sandbox)
through each shell's real wrapper and `gpy prompt`, which runs the scripts
through its embedded runner (`gpy-agent/src/prompt/g_runner.bash`). Its
segments are `bench-user`, a username-like segment cached for the session
(`ttl_secs = 3600`); `bench-cwd`, which runs on every command
(`ttl_secs = 0`, input `pwd`); and `bench-scan`, whose `require_files` never
matches. A sandboxed agent of its own renders the only built-in segment,
`directory`, in every config. Each variant is paired with `base`, the same
prompt without plugin segments:

| Variant | Enabled after `directory` | What a due prompt pays | Budget key |
|---|---|---|---|
| `hit` | `bench-user` | a cache hit and its pill | per shell |
| `g` | `bench-user`, `bench-cwd` | a hit plus one uncached run | per shell |
| `idle` (Zsh, Fish) | as `g`, no command | an empty Enter: nothing runs (a Fish repaint calls only the `fish_prompt` function, a subset of this) | per shell |
| `expiry` | as `g`, `[plugin.bench-user] ttl_secs = 0` | every plugin segment due at once: two runs in one batch | `script_segments_shared` |
| `scan` | `bench-scan` | one scan child that misses, no run | `script_segment_scan` |

`g` against `hit` is also reported, without a budget: that is the cost of one
uncached run. Shells: the first Bash 4.4 or later (`find_bench_bash`), `bash3`
(`/bin/bash` when it is older than 4.4, i.e. macOS 3.2, or
`GPY_BENCH_BASH3`), Zsh and Fish. Every shell runs the scripts in the same
Bash 4+ child from `gpy prompt`; the `bash3` rows measure the wrapper on the
oldest Bash GPY supports, where its DEBUG trap counts commands (Bash 4.4 and
later count them from `PS0`). Linux CI has no
Bash older than 4.4, so `bash3` runs on macOS only.

Method, after the spike #1006 harness `bench`:

- Every round visits every config in rotated order (round *r* starts at
  config *r* mod *k*) and takes `GPY_BENCH_G_PER_ROUND` samples of each
  (default 3). Round 0 is a warmup and is discarded; `GPY_BENCH_G_ROUNDS`
  rounds follow (default 5).
- A sample is a fresh shell with a clean environment (`env -i`). It sources
  the integration, draws the first prompt, then draws `GPY_BENCH_G_ITERS`
  more (default 20), each after a simulated command. Per prompt =
  (median of those samples − median of 0-prompt samples) / ITERS, so startup
  and the first prompt cancel out. A script expands no `PS0` itself, so the
  Bash body expands it before each simulated command (Bash 4.4+); older Bash
  counts in its DEBUG trap, which sees only a script's top-level commands, so
  the body is unrolled one line per prompt.
- A variant's result is the median, and IQR, over the rounds of its
  difference to `base` in the same round. The budget check uses that median
  (plus `measurement_variance_percent`).
- Load1 is recorded before and after every round.
  `bench-results/script-segments.tsv` keeps the per-round values.
- Preflight: before timing, each config draws three prompts. The scripts
  print their PID, so the run hard-fails unless every segment ran or hit
  exactly as its variant claims. A skipped script can never pass as cheap.

Canary check: `GPY_BENCH_G_DELAY=0.05 ./scripts/ci-bench.sh --ci` makes
`bench-cwd` sleep 50 ms per run, still under its 500 ms timeout. Every
variant that runs it then exceeds its budget, and the script exits 1.

The deadline itself (T + 50 ms grace + 30 ms at p99, with a hung and a
TERM-ignoring script) is a test, not a benchmark:
`tests/bash/script_segment_deadline.test.bash`. That p99 bound is the
quiet-host acceptance of ADR-0011 Spike 2; shared CI runners miss it on load
alone (macOS runners at load1 ~3: Bash 5 p50 206 ms, p99 286 ms). So the test
has two modes, set by `GPY_STRICT_DEADLINE`:

- `1` (the default outside CI): the strict p99 bound fails the test.
- `0` (the default when `CI` is set, so in the gating shell suite): the test
  prints the p99 as a `NOTE` and fails only on a real hang, any prompt over
  T + 500 ms. The hard checks hold in both modes: no prompt before T, the fast
  segment shown, both hung ones hidden, no script process left.

The `perf-advisory` job in `.github/workflows/pr-gate.yml` runs the
test with `GPY_STRICT_DEADLINE=1` on ubuntu, writes the output to the step
summary and uploads it as `deadline-strict.txt` in the `perf-advisory-results`
artifact; the job is non-gating and cannot fail the gate. Locally, on a quiet machine,
`bash tests/bash/script_segment_deadline.test.bash` runs strict.

Numbers and their sources:

- **Re-measured here** (`ci-bench.sh` defaults, 2026-11-26, 0.12.1 with the
  dependency updates for the next release, macOS 27.2 arm64 M4 Max, load1
  median 2.6). Values are ms per due prompt, the median paired difference
  (IQR):

  | | Bash 5.3 | Bash 3.2 | Zsh 5.9 | Fish 4.9 |
  |---|---|---|---|---|
  | `hit` | +1.08 (0.87–1.09) | +0.94 (0.92–1.00) | +1.04 (1.04–1.09) | +0.95 (0.93–1.01) |
  | `g` | +11.14 (11.10–11.14) | +11.00 (10.80–11.09) | +11.32 (11.31–11.41) | +11.02 (10.99–11.10) |
  | `g` vs `hit` (one uncached run) | +10.06 | +9.97 | +10.33 | +10.01 |
  | `expiry` | +11.89 | +12.01 | +12.10 | +11.99 |
  | `scan` | +7.70 | +7.56 | +7.64 | +7.65 |
  | `idle` | – | – | +0.90 | +0.68 |

  Interpreter: `/bin/bash` (the macOS choice). Every shell now pays the same
  cost: `gpy prompt` runs the scan and the scripts in one Bash child per due
  prompt, about 5 ms on this host. The same run's built-in prompt renders:
  Fish 5.55 ms, Bash 6.95 ms, Zsh 7.35 ms per prompt.
- **Reused from the PoC and spike #1006, not re-run:** the PoC built-in
  renders (35.88 / 13.13 / 20.67 ms) and the PoC G hit (1.5 to 2.8 ms) and
  one-process run (5.8 to 8.7 ms). Also: the runner's cost over
  `$(/bin/sh script)` (+0.67 to +2.41 ms on macOS, +0.4 to +0.9 ms on Linux),
  the clean environment (+0.07 to +0.30 ms), the scan child on Linux (+0.6 to
  +0.9 ms), and the Bash 3.2 DEBUG trap (+5.94 µs per command, P4; only Bash
  older than 4.4 installs it). The
  benchmark measures the whole path, not the runner against a bare `$( )`,
  so those figures are not re-derived here.
- **Linux and WSL:** not measured locally. The Linux figures come from CI:
  `release.yml`'s `perf` job (ubuntu-latest; `/bin/sh` is dash) runs
  `just bench-ci`, and with it this scenario. No workflow runs `ci-bench.sh`
  under WSL (`wsl-smoke.yml` runs the smoke checks and the golden prompts
  only), so there are no WSL figures yet.

The budgets are set from the macOS run: `target_ms` ≈ the measured value,
`max_ms` ≈ 2.5× the target. That leaves room for shared runners, yet a
plugin that adds more than `max_ms` fails. Target change for review: a
`ttl_secs = 0` segment adds about 10 to 16 ms per command on macOS, more than
the Zsh render target (`prompt_render_zsh`, 13 ms). It stays a separate,
additive budget and does not raise the prompt targets.

### Reproducible local commands

```bash
# Full run (budget overages are warnings locally; broken measurements still fail)
./scripts/ci-bench.sh

# Exactly what CI runs (budget overages fail; equivalent to the ci-bench step of
# `just bench-ci`)
CI=true ./scripts/ci-bench.sh --ci

# Faster smoke run while iterating on the harness itself
GPY_BENCH_RENDER_ITERS=20 GPY_BENCH_RUNS=3 GPY_BENCH_WARMUP=1 \
  GPY_BENCH_LONG_ITERS=8 ./scripts/ci-bench.sh
```

Tunable knobs (all optional): `GPY_BENCH_RENDER_ITERS` (renders per timed run,
default 100), `GPY_BENCH_RUNS` / `GPY_BENCH_WARMUP` (hyperfine runs/warmups),
`GPY_BENCH_LONG_ITERS` (long-running RSS iterations), `GPY_BENCH_IDLE_SECS`
(idle CPU window, default 20), and for script segments
`GPY_BENCH_G_ROUNDS` (5), `GPY_BENCH_G_PER_ROUND` (3), `GPY_BENCH_G_ITERS`
(20), `GPY_BENCH_BASH3` (a Bash older than 4.4) and `GPY_BENCH_G_DELAY` (the
canary check above). A markdown summary is written to
`bench-results/prompt-memory-report.md`; the script-segment rounds go to
`bench-results/script-segments.tsv`.

## Benchmark Scopes

GPY uses multiple benchmark classes. Keep their claims separate:

- `just bench-ci`
  Measures budget compliance for internal hot paths and shell integration,
  including the end-to-end prompt-latency and agent-memory budgets from
  `scripts/ci-bench.sh`. Use this to answer "did we violate our prompt-performance budgets?"
- `just bench-rust`
  Measures isolated agent internals (formatter, cache, IPC, git, language detection). Use this to localize regressions inside the Rust code.
- `benchmarks/real-repos/run.sh`
  Measures the real-world `gpy-agent oneshot git --format json` path on pinned repositories.
  Default scope is `BENCH_SCOPE=benchmark-mode`, which adds `--benchmark-mode` and skips config/theme file I/O so results remain comparable to prior git-path baselines.
  Use `BENCH_SCOPE=user-config` only when you explicitly want full CLI/config behavior included.

Competitive or public-facing performance claims should cite the real-world suite, name the scope used, and describe the host conditions. Do not present a single local run as a universal user expectation.

## Recording Results

- Attach raw outputs to the pull request that changes performance.
- Update `benchmarks/perf-budgets.json` only when the change is intentional and verified.
- When recording the real-world suite, also capture:
  - `BENCH_SCOPE`
  - OS/kernel version
  - whether backup/indexing workloads were active
- If a budget exceeds, open a GitHub issue with:
  - benchmark name
  - measured value vs budget
  - reproduction command and environment

## Mechanisms Behind the Cached Prompt Budget

The `prompt_render` budget is met by the following architectural mechanisms, not by raw computation speed:

1. **Instant cache** — On every prompt render, the agent first reads a stale filesystem-backed cache
   entry. If valid, it returns the cached result (`cache_read` budget: 1 ms target) while scheduling a background refresh.
   This is the primary path that keeps large repositories inside the budget.

2. **Background refresh** — After returning the cached result, the agent runs the real git/language
   computation asynchronously. The updated value is stored for the next prompt.

3. **IPC hot path** — For prompts that hit the live in-memory cache, roundtrip IPC latency stays within the
   `ipc_latency` budget (1 ms target, 1.5 ms max; 0.032 ms measured on a dev machine, 2026-11-26).

If any of these mechanisms are bypassed (e.g. cold agent start, cache miss with no stale entry,
or an instant-cache miss), the user-visible latency is bounded by fresh git/language computation time,
which can be `>50ms` on large or noisy repositories.

## Budgets

These baselines and budgets are engineering diagnostics. They are meant to help us compare GPY to earlier GPY revisions, detect regressions, and validate improvements. They are not promises about the exact latency any user will see on their own machine.

The agent and shell integration run on every prompt render. Budgets live in
`benchmarks/perf-budgets.json`; baselines cover:

1. **Formatter hot paths** - Git status and language formatting
2. **IPC roundtrip** - Agent communication latency (`ipc_latency`: 1 ms target, 1.5 ms max)
3. **Git operations** - Repository status (`git_status_cold`: 500 ms target)

### Performance Budgets

`scripts/bench.sh --ci` enforces these budgets (plus tolerance), each against the matching Criterion benchmark:

| Metric | Budget key | Benchmark |
|--------|------------|-----------|
| IPC Latency | `ipc_latency` | `ipc_roundtrip` |
| Git Status (cold) | `git_status_cold` | `git_status_cold` |
| Cache Write | `cache_write` | `cache_write_new_entry` |
| Cache Read | `cache_read` | `cache_read_hit` |
| Config Load | `config_load` | `config_load_from_file` |
| Theme Manager Load | `theme_manager_load` | `theme_manager_load` |
| Version Command Spawn | `version_command_spawn` | `version_command_spawn`, stub command |
| Language Detection | `language_detection` | `lang_detect_5k` |
| Bounded Language Detection | `language_detection_bounded` | `lang_bounded_5k`, at most `max_percent_of_unbounded` of `lang_detect_5k` in the same run |

`scripts/ci-bench.sh` enforces the prompt-render budgets (`prompt_render*`),
the script-segment budgets (`script_segments_bash`, `script_segments_zsh`,
`script_segments_fish`, the shared `script_segments_shared` for every plugin
segment of a prompt due at once, and `script_segment_scan`), `git_status_cold`
on a synthetic repository, and the agent's resident memory (`memory_usage`,
`memory_long_running`) and idle CPU time (`agent_idle_cpu`, `max_percent` of one core). The script-segment budgets are what plugin segments *add* to a prompt (paired differences), not a whole render.

### Updating Budgets

When adding new features or making significant changes, measure first, then
update the budget file.

#### 1. Run benchmarks in clean state

```bash
# Ensure clean build
cd gpy-agent
cargo clean
cargo build --release

# Run formatter benchmarks
cargo bench --bench formatter_bench
```

#### 2. Record the budget

`benchmarks/perf-budgets.json` holds only what a script reads:

```json
{
  "budgets": {
    "ipc_latency": {
      "target_ms": 1.0,
      "max_ms": 1.5,
      "description": "IPC roundtrip latency budget"
    },
    "memory_usage": {
      "target_mb": 15.0,
      "max_mb": 50.0,
      "description": "Agent memory usage budget (RSS)"
    }
  },
  "regression_thresholds": {
    "measurement_variance_percent": 15.0
  }
}
```

`max_ms` (or `max_mb`) is the budget the gates enforce; `target_ms` is the goal
and is never enforced. `measurement_variance_percent` is shared-runner headroom
both scripts add on top of every `max_*`, so the effective ceiling is
`max_*` × (1 + 15 %). `scripts/bench.sh --ci` and
`scripts/ci-bench.sh` read every key they use in one `jq` call
(`scripts/lib/bench-common.sh`) and exit 2, naming the problem, when `jq`, the
file or a key is missing; they never substitute a default. Set `PERF_BUDGETS_FILE`
to point either script at another file. Add a budget only together with the
benchmark that measures it.

#### 3. Validate baselines

Run benchmarks multiple times to ensure consistency:

```bash
# Run 5 times and compare results
for i in {1..5}; do
  echo "Run $i"
  cargo bench --bench formatter_bench -- git_status_ansi_short_branch
done
```

Results should be within ±15% variance. If not, investigate:
- Background processes consuming CPU
- Thermal throttling
- Disk I/O contention
- Backup/indexing activity (for example Time Machine or Spotlight)
- Repo-local features such as broken `fsmonitor`
- Host-specific filesystem behavior on large fixtures

### Detecting Regressions

#### CI Integration

`pr-gate.yml`'s `perf` job (`Performance budgets`) runs `./scripts/bench.sh --ci`
and is part of `gate-result`, so a Rust micro-benchmark over its budget blocks
the merge; `bench.sh --ci` also fails when two bench targets register the same
benchmark ID. The base-vs-head canary (`scripts/perf-canary.sh`, benchmarks
`canary_ipc_roundtrip` and `canary_git_status_cold`) and the strict
script-segment deadline run in the separate `perf-advisory` job, which
`gate-result` neither needs nor waits for; a failure turns that job red and
shows in its step summary. `release.yml`'s
`perf` job runs `just bench-ci` on every release, including when the PR gate
is accepted as proof of the tree: it adds the end-to-end budgets
(`ci-bench.sh`), which no PR job runs, so an exceeded budget blocks a release.

**Manual CI-mode benchmarks:**
You can also run benchmarks with budget enforcement locally:
```bash
./scripts/bench.sh --ci
# Exit code 0: All benchmarks within budget
# Exit code 1: One or more budgets exceeded, or cargo bench failed
# Exit code 2: jq, the baseline file or a budget key is missing
```

#### Manual Comparison

Compare current results to baseline for deeper analysis:

```bash
# Run current benchmarks
cargo bench --bench formatter_bench > current-results.txt

# Or read the budgets
jq '.budgets' benchmarks/perf-budgets.json
```

**Red flags:**
- Mean time increase >50% (major regression)
- Standard deviation increase >100% (unstable performance)
- New allocations in hot paths (use `cargo flamegraph` or `heaptrack`)
- Metrics exceeding their defined budgets

## Per-prompt phase timing

`GPY_PROFILE=1` makes each `gpy prompt` append one line to `<cache dir>/profile.log` (`gpy-agent/src/prompt/phases.rs`). Fields are microseconds, summed by name; `compose_us` contains `git_cache_us`, `ipc_wait_us`, `oneshot_us`, `refresh_us`, `segment_bg_us` and `lang_*_us`; `palette_us` is the palette and shell-variable setup between theme load and the compose step. The user-visible time of a prompt is `startup_us + total_us` (plus the shell's own work and the output write), where `startup_us` is the interval from the shell wrapper's `--hook-start-us` stamp to the process entering `render` (fork, exec, dynamic loading, argument parsing). It splits at the start of `main` into `spawn_us` (fork, exec, dynamic loading, runtime init: everything before our code) and `args_us` (argument parsing up to `render`). The output write after `render` is outside every phase. Fish stamps through `perl`, so its `startup_us` includes perl's exit.

Three spans are summed over the whole `gpy prompt` process and follow the phases as `<name>_us` (time) and `<name>_calls` (runs; both 0 when the span did not run): `theme_resolve` (finding the file the configured theme name names: user theme, plugin theme or builtin) and `theme_parse` (reading and parsing that file and its `extends` chain, and merging it) are the parts of `theme_load_us`; `plugin_discovery` (`discover_plugins()`: every plugin root listed and every manifest read) is inside whichever phase ran it, `plugins_us`, `theme_resolve_us` or `theme_parse_us`. A `_calls` of 2 for the theme spans means the configured theme failed and `default` was loaded in its place.

Each git command GPY runs, from `gpy prompt` scanning without an agent and from the agent, writes `pid=… timer=git_subprocess elapsed_us=… git_main_us=… git_startup_us=… git_program=…`. `elapsed_us` is spawn to exit as GPY sees it, including its own spawn and output-collection overhead. `git_main_us` is git's own time from its `main` to exit: the `elapsed:` of the last `atexit` event in a trace2 trace that GPY asks for with `GIT_TRACE2` (brief normal format) in a file `git-trace2-<pid>-<n>.log` in the cache directory, read and deleted after git exits. `git_startup_us` is the difference: fork, exec and dynamic loading of git, any wrapper in front of the real binary (Apple's `/usr/bin/git` shim), and GPY's overhead. `git_program` is the program GPY executed, the path it was given or the first runnable `git` on `PATH`; it is last because a path may contain spaces. `git_main_us` and `git_startup_us` are absent when the trace has no `atexit` (git older than 2.22, which has no trace2, or a command that timed out). Only under profiling does GPY set `GIT_TRACE2` and `GIT_TRACE2_BRIEF` on its git commands; for those commands this replaces a `GIT_TRACE2` of your own, and writing the trace adds to git's time. With profiling off git's environment is unchanged.

Profiling off costs one branch per phase: no clock read, no allocation. `.github/workflows/prompt-overhead-ab.yml` measures the cost of both settings on Linux and macOS runners: `scripts/prompt_overhead_ab.py` times the base revision's `gpy`, this revision's with profiling off and with it on, round robin, in an agent-free non-repository directory, an agent-free repository (in-process git scan) and a repository with a warm agent, and prints the paired difference against base to the job summary. It is advisory. It runs on a pull request that changes the script or workflow, and by dispatch for any other revision.

## Agent live-update timers

Start the agent with `GPY_PROFILE=1` and it appends the live-update path's timings to the same `profile.log` as `timer=<name> elapsed_us=<n>`, `counter=<name>` and `gauge=<name> value=<n>` lines (all tagged with the agent's `pid=`). Off, each costs one branch. Stages, in order for one file change:

| Line | Measures |
|---|---|
| `timer=live_debounce` | first raw event of a burst to its release by the debouncer (not the OS-to-`notify` latency before it) |
| `timer=live_event` | the watcher callback: subscriber gate, then `handle_file_event` |
| `counter=live_coalesced` / `live_follow_up` | an event folded into a refresh already running / an extra pass it owes |
| `timer=live_refresh_pass` | one refresh pass: scan, cache write, notify |
| `timer=live_scan` | the git scan of that pass (`native_get_*` lines are its inner timings) |
| `timer=live_notify` | the notify step of a pass that changed output |
| `timer=doorbell_broadcast`, `gauge=doorbell_rung` | one broadcast to clients (`SIGURG` loop) and how many were rung |
| `timer=git_job_wait` | a request waiting on the single-flight git job |
| `timer=git_job_run` | the single-flight git job, rescans included; `counter=git_rescan` per rescan |
| `timer=blocking_queue`, `gauge=blocking_inflight` | a detached job's wait in the `spawn_blocking` queue, and detached jobs outstanding at submit |

Debounce to ring is `live_debounce` plus `live_event`; a gap between `live_event` and the sum of its parts is lock or queue wait.

Saturation: `gauge=git_inflight` is the number of git subprocesses running when one starts (itself included), `timer=git_subprocess` the time from spawn to exit of each (the part of `git_job_run` spent waiting on git rather than parsing; its other fields are described under [Per-prompt phase timing](#per-prompt-phase-timing)), and `gauge=live_pass_cpu_us` the CPU time (user + system, whole process, so every thread) the agent used during one refresh pass: close to `live_refresh_pass` means CPU-bound, far below it means waiting. `live_pass_cpu_us` is Unix only.

The shell's wake from `SIGURG` to repaint is measured by the test harness, not shipped in the shells: Scenario 5 of `tests/fish/e2e_interactive_session.test.fish` starts the agent with `GPY_PROFILE=1`, prints the end-to-end `latency <step>` (file change to the repaint reaching the pseudo-terminal) and the agent stages for that change. Latency minus the stages before `doorbell_broadcast` is ring to repaint. Not measured: a request ID joining a prompt to agent work (an IPC change, needs approval).

## Profiling `gpy prompt` startup

Startup (spawn, exec, dynamic loading, runtime init) is most of a prompt's wall time, so profile it before changing anything. On macOS:

```bash
just profile-prompt                              # new temp dir, 1500 runs
just profile-prompt --out DIR --runs 3000 --rate 8000
just profile-prompt --out DIR --skip-build       # reuse DIR/target's gpy
```

Needs `samply` (`cargo install samply`) and the Xcode command line tools (`atos`). `scripts/profile_prompt.py` builds `gpy` in release with line tables into `DIR/target` (the normal release build is untouched), runs `gpy prompt bash` `--runs` times under `samply record --iteration-count` in a sandbox (HOME and XDG directories under `DIR`, agent off, a directory outside any repository), symbolicates with `atos`, and writes `prompt.json.gz` (open it at <https://profiler.firefox.com>), `prompt.collapsed` (folded stacks) and `prompt-flame.svg`, then prints the frames with the most self time. Keep `DIR` outside the repository; a disk with slow writes overstates file I/O.

What it cannot see: samply samples user-space CPU only, so fork, exec and dyld time are absent (the `[libsystem_kernel]` share is syscalls made by `gpy` itself). Time those with `GPY_PROFILE=1` (`spawn_us`, above), or by interleaving `gpy --version`, `gpy prompt` and a hello-world binary in a spawn A/B and comparing medians. `atos` does not demangle Rust v0 symbols, so some frame names are shortened mangled names.

## Profiling the agent

`gpy prompt` runs flat out and exits; the agent mostly waits. `scripts/profile_agent.py` (macOS) starts an agent in a sandbox (HOME, XDG directories and a small git repository under `DIR`), registers one shell in the repository, checks that `gpy-agent status` reports one watched repository and one client, and then observes the agent for `--seconds` (default 30):

```bash
just profile-agent                          # idle: anything the agent does is waste
just profile-agent --mode load              # a file change and a prompt, in a loop
just profile-agent --mode heap              # the same loop, recording every allocation
just profile-agent --mode load --out DIR --seconds 60 --skip-build
```

`idle` and `load` attach `samply` to the running agent and write `agent-<mode>.json.gz` (load it at <https://profiler.firefox.com>), `agent-<mode>.collapsed` and `agent-<mode>-flame.svg`. Each sample is weighted by the CPU time its thread used since the sample before, over every thread of the agent, so the flamegraph is in microseconds of CPU and a parked thread adds nothing. The script prints the agent's CPU time for the window and the top frames by *innermost agent frame*: a daemon's leaf frames are nearly all system calls, so the time is charged to the agent code that made the call. Attaching to a running process needs `samply setup` once (it code-signs samply); the script says so when the attach is refused.

What it cannot see: the git subprocesses the agent starts are separate processes (only the cost of spawning them is in the profile; `timer=git_subprocess` above times them), and time a thread spends blocked is absent by construction. For a wait, read the `GPY_PROFILE=1` timers, or open the `.json.gz` in the Firefox Profiler, which shows every thread's wake-ups on a timeline.

`heap` builds with `--features heap-profile` into `DIR/target-heap`. That feature routes every allocation through [DHAT](https://docs.rs/dhat)'s allocator (`gpy-agent/src/heap_profile.rs`), and the daemon writes `dhat-heap-<pid>.json` to its cache root when it stops; no shipped binary is built with it. The script copies the profile to `agent-heap.json` (load it in [DHAT's viewer](https://nnethercote.github.io/dh_view/dh_view.html)) and prints two rankings by the innermost frame in this crate: bytes live at the heap's peak (what the agent holds) and bytes allocated in total (what it churns through). Heap bytes are not RSS: the peak heap of an agent under this load is a few hundred KiB, and the rest of its resident memory is thread stacks, the binary and the system libraries it maps.

## Troubleshooting

### Benchmarks are noisy (>20% variance)

**Causes:**
- Background processes
- Thermal throttling
- Swap activity

**Fix:**
```bash
# Close unnecessary applications
# Disable CPU frequency scaling (Linux)
echo performance | sudo tee /sys/devices/system/cpu/cpu*/cpufreq/scaling_governor

# Re-run benchmarks
cargo bench --bench formatter_bench
```

### CI benchmarks fail but local passes

**Causes:**
- Different hardware (slower CI runners)
- Concurrent CI jobs
- Cold caches

**Fix:**
- Increase budget tolerance in `benchmarks/perf-budgets.json`
- Add warmup iterations
- Consider hardware-specific baselines

### Benchmarks take too long

**Causes:**
- Too many iterations
- Large sample sizes

**Fix:**
```rust
// In benchmark code, reduce sample size
c.bench_function("my_bench", |b| {
    b.iter(|| expensive_operation())
}).sample_size(10);  // Default is 100
```

## Guidelines and Resources

- `just bench-ci` writes `bench-results.json` in the repo root.
- **When to benchmark**: Always benchmark when adding new formatters or segments, changing IPC protocols, modifying cache strategies, or updating hot-path dependencies (`serde`, `tokio`). Optional for docs, tests, and non-performance config additions.
- **Optimization guidelines**: Profile before optimizing (`cargo flamegraph`), measure impact before and after, avoid premature optimization, and test on target hardware.
- **Benchmark hygiene**: Use release builds only, account for variance (±15% is normal), don't commit `target/criterion/`, and update baselines after major architectural changes.
- **Resources**:
  - [Criterion.rs documentation](https://bheisler.github.io/criterion.rs/book/)
  - [Rust Performance Book](https://nnethercote.github.io/perf-book/)
  - [hyperfine](https://github.com/sharkdp/hyperfine) - Shell benchmark tool used by `scripts/ci-bench.sh`
  - `gpy-agent/benches/` - Rust microbenchmarks
  - [Architecture](../architecture.md) - System design and performance considerations
