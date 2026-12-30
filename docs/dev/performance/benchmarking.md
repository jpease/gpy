# Performance Benchmarking

How to measure GPY so that two runs can be compared. The runs compare GPY with
itself. Absolute timings vary with machine, filesystem, thermal state and
background load, so they promise nothing about a user's machine.

## Commands

| Command | Use it for |
|---|---|
| `just bench-ci` | Budget gate: Rust micro-benchmarks, end-to-end prompt latency, agent memory and CPU, prompt footprint |
| `just bench-rust` | Every Criterion benchmark, to localize a regression inside the Rust code |
| `just bench-repos` | `gpy-agent oneshot git --format json` on pinned real repositories ([real-repos README](../../../benchmarks/real-repos/README.md)) |
| `just bench-compare` | GPY against Starship ([method](../../../benchmarks/compare-starship/README.md), [results](../../user/performance-vs-starship.md)) |
| `just perf-canary` | `HEAD` against the last pushed commit on the same machine; an early warning, gates nothing |
| `just prompt-footprint` | Release `gpy` size and instructions per prompt |
| `just profile-prompt`, `just profile-agent` | Flamegraphs and heap profile (macOS) |

Public performance claims should cite the real-repository suite, name its scope
and describe the host. The scope is `BENCH_SCOPE`:

- `benchmark-mode` (default) passes `--benchmark-mode`, which skips config and
  theme file I/O, so results compare with earlier git-path baselines.
- `user-config` includes the full CLI and config behaviour.

## Repeatable run protocol

Requirements: `jq` and `hyperfine`, AC power, and no heavy background work
(Time Machine, Spotlight or IDE indexing, downloads). If your `rustc-wrapper`
compiler cache causes errors, set `RUSTC_WRAPPER=`.

1. Start from a clean tree (`git status --short`).
2. Run benchmarks one at a time. Do not overlap `just check`, `cargo bench`,
   `./scripts/bench.sh`, repository cloning or `hyperfine`; discard a run that
   overlapped other heavy work.
3. For the real-repository suite, create the repositories and turn off
   fsmonitor in them (default location `~/.cache/gpy-benchmarks`; if you set
   `BENCH_DIR`, set it for every command):

   ```bash
   ./benchmarks/real-repos/setup-repos.sh
   for repo in ~/.cache/gpy-benchmarks/*/; do
     git -C "$repo" config core.fsmonitor false
   done
   just bench-repos
   ```

4. Record with each saved result: machine and CPU, OS and kernel, filesystem if
   relevant, whether indexing and backups were idle, and `BENCH_SCOPE`.
5. Re-run before trusting a result with high `System` time, wide variance,
   fsmonitor or filesystem errors, or disagreement with a targeted A/B.

## Budgets

`benchmarks/perf-budgets.json` holds the budgets:

- `max_*` is enforced. `target_*` is the goal and is never enforced.
- `regression_thresholds.measurement_variance_percent` (15) is shared-runner
  headroom added to every `max_*` time, memory and CPU budget: a 1.5 ms maximum
  fails above 1.725 ms. The two footprint ceilings get no headroom.
- The scripts exit 2, naming the problem, when `jq`, the file or a key is
  missing. They never substitute a default.
- `PERF_BUDGETS_FILE` points a script at another file.

Change a budget only for an intentional, measured change, and add one only
together with the benchmark that measures it.

### Micro-benchmark budgets (`scripts/bench.sh --ci`)

| Budget key | Criterion benchmark |
|---|---|
| `ipc_latency` | `ipc_roundtrip` |
| `git_status_cold` | `git_status_cold` |
| `cache_write` | `cache_write_new_entry` |
| `cache_read` | `cache_read_hit` |
| `config_load` | `config_load_from_file` |
| `theme_manager_load` | `theme_manager_load` |
| `version_command_spawn` | `version_command_spawn` (stub command) |
| `language_detection` | `lang_detect_5k` |
| `language_detection_bounded` | `lang_bounded_5k`, at most `max_percent_of_unbounded` of `lang_detect_5k` in the same run |

`bench.sh --ci` rebuilds the release agent, runs only these benchmarks, prints
the time of its build, list and measure phases, and writes `bench-results.json`
in the repository root. It fails when two bench targets register the same
benchmark ID. It exits 1 on an exceeded budget or a failed `cargo bench`.

To run one suite (the HTML report is in `target/criterion/report/index.html`):

```bash
cd gpy-agent
cargo bench --bench formatter_bench   # git and language rendering; no budget
cargo bench --bench plugin_bench      # discovery with 0/10/50 plugins, see plugin-budgets.md
cargo bench --bench agent_startup_bench
```

[Plugin budgets](plugin-budgets.md) describes the plugin limits.
`agent_startup_bench` times the steps of agent cold start, because `Agent::new`
registers watchers and binds a socket and cannot run hermetically under
Criterion. `version_command_spawn` also runs on a first prompt; it is dominated
by process creation, which varies widely between machines, so its budget has
more headroom.

## Prompt footprint

`just prompt-footprint` reports the release `gpy` file size and the Linux
Cachegrind instruction count for `gpy prompt bash --status 0 --pid 1` outside a
repository. It builds with `cargo build --release --locked --bin gpy` unless you
pass `--binary PATH`. The release profile has `strip = false`, so this is not the
size of the stripped `release-dist` artifact.

The run uses a fixed `env -i` environment, temporary HOME and XDG directories,
the agent off and the bundled plugins installed by `gpy setup`. Cache simulation
is off. The script takes the minimum of three instruction counts (they vary by
up to about 0.5%) and rejects a spread above 2%.

`prompt_binary_size.max_bytes` and `prompt_instructions.max_instructions` are
hard ceilings. The targets are the baselines measured on the `ubuntu-latest`
runner; local Docker figures are not comparable. The size maximum is the
baseline plus 32 KiB, and the instruction maximum is the baseline plus 5%,
rounded up to 10,000. A change that needs more room raises the maximum in the
same pull request.

`--ci` enforces the maxima. Linux needs `valgrind` and `jq`, and a missing
Valgrind fails CI. On macOS without Valgrind, only the size is checked.

## End-to-end benchmark (`scripts/ci-bench.sh`)

This measures what a user sees: real Fish, Bash and Zsh renders, script
segments through the shell wrappers, and a live agent.

```bash
./scripts/ci-bench.sh                  # local: an exceeded budget is a warning
CI=true ./scripts/ci-bench.sh --ci     # an exceeded budget fails
./scripts/ci-bench.sh --integrity      # every scenario once, no budgets (PR gate)
```

| Scenario | What it measures | Budget key |
|---|---|---|
| warm prompt | Agent up, instant cache fresh | `prompt_render` |
| cold cache | Instant cache cleared before every render | `prompt_render_cold` |
| stale cache | Instant cache aged | `prompt_render_stale` |
| agent unavailable | Agent stopped | `prompt_render_degraded` |
| bash prompt | `__gpy_precmd` and `${PS1@P}` per render, agent up | `prompt_render_bash` |
| zsh prompt | `precmd_functions` and `${(%)PROMPT}` per render, agent up | `prompt_render_zsh` |
| script segments | What script segments add to a prompt (below) | `script_segments_bash`, `script_segments_zsh`, `script_segments_fish`, `script_segments_shared`, `script_segment_scan` |
| large repository | Cold git scan of a 1,500-file synthetic repository | `git_status_cold` |
| startup RSS | Agent RSS once it responds | `memory_usage` |
| long-running RSS | Peak agent RSS under repeated prompts | `memory_long_running` |
| project RSS growth | Agent RSS added from the 5th to the 35th project visited, each scanned for languages | `memory_project_growth` |
| idle CPU | Agent CPU with one live shell in a quiet watched repository, percent of one core | `agent_idle_cpu` |

It works in a temporary sandbox (its own XDG directories, socket and
repositories), so it touches neither your cache nor your agent. Latency is the
time of an in-process loop of renders divided by the render count, which leaves
out shell startup. A broken measurement (non-zero exit, empty prompt,
unparseable timing, zero RSS, unresponsive agent) is a hard failure in every
mode. The long-running RSS, project growth and idle CPU scenarios also fail
unless the agent they sample served the prompts. CPU time has 10 ms resolution,
or 0.05% over the default 20 s window.

### Script segments

A fixture plugin has `bench-user` (`ttl_secs = 3600`), `bench-cwd`
(`ttl_secs = 0`, input `pwd`) and `bench-scan` (its `require_files` never
matches). Each variant is paired with `base`, the same prompt with only
`directory`:

| Variant | Enabled after `directory` | What a due prompt pays | Budget key |
|---|---|---|---|
| `hit` | `bench-user` | a cache hit | per shell |
| `g` | `bench-user`, `bench-cwd` | a hit and one uncached run | per shell |
| `idle` (Zsh, Fish) | as `g`, no command | an empty Enter: nothing runs | per shell |
| `expiry` | as `g`, `[plugin.bench-user] ttl_secs = 0` | two runs in one batch | `script_segments_shared` |
| `scan` | `bench-scan` | one scan child that misses, no run | `script_segment_scan` |

`g` against `hit` is also reported, without a budget: the cost of one uncached
run. Shells are Bash 4.4 or later, Zsh and Fish; all three run the scripts in the
same Bash child of `gpy prompt`.

Method:

- Round 0 is a discarded warmup, then `GPY_BENCH_G_ROUNDS` (5) rounds follow.
  Each round visits every config in rotated order and takes
  `GPY_BENCH_G_PER_ROUND` (3) samples of each.
- A sample is a fresh shell under `env -i` that draws a first prompt and then
  `GPY_BENCH_G_ITERS` (20) more. Per prompt = (median of those samples − median
  of 0-prompt samples) / ITERS, so startup cancels out.
- A variant's result is the median and IQR of its per-round difference to
  `base`; the budget is checked against the median.
- Before timing, every config draws prompts and fails unless each script ran or
  hit its cache as the variant says.
- Per-round values and load averages go to `bench-results/script-segments.tsv`.

The budgets came from a macOS arm64 run: the target is about the measured value
and the maximum about 2.5 times the target. They are additive to the prompt
render budgets. No WSL figures exist; CI's Linux figures come from the
`release.yml` `perf` job.

To check that the gate can fail, run
`GPY_BENCH_G_DELAY=0.05 ./scripts/ci-bench.sh --ci`: `bench-cwd` then sleeps
50 ms per run and every variant that runs it exceeds its budget.

The segment deadline T is checked by a test,
`tests/bash/script_segment_deadline.test.bash`. `GPY_STRICT_DEADLINE=1` (default
outside CI) enforces a p99 of T + 80 ms (50 ms grace plus 30 ms), which shared
runners miss on load alone. `0` (default when `CI` is set) only reports the p99
and fails on a hang: a prompt over T + 500 ms.

### Other settings

`GPY_BENCH_RENDER_ITERS` (renders per timed run, 100), `GPY_BENCH_RUNS` and
`GPY_BENCH_WARMUP` (hyperfine), `GPY_BENCH_LONG_ITERS` (long-running RSS),
`GPY_BENCH_IDLE_SECS` (idle CPU window, 20). A faster run while working on the
harness:

```bash
GPY_BENCH_RENDER_ITERS=20 GPY_BENCH_RUNS=3 GPY_BENCH_WARMUP=1 \
  GPY_BENCH_LONG_ITERS=8 ./scripts/ci-bench.sh
```

The summary is written to `bench-results/prompt-memory-report.md`.

## What gates in CI

| Workflow job | Runs | Blocks |
|---|---|---|
| `pr-gate.yml` `perf` (`Performance budgets`) | `prompt-footprint.sh --ci`, `bench.sh --ci`, `ci-bench.sh --integrity` | the merge |
| `pr-gate.yml` `perf-advisory` | `perf-canary.sh` against the PR base, strict segment deadline (`deadline-strict.txt` in `perf-advisory-results`) | nothing; a failure turns the job red |
| `release.yml` `perf` | `just bench-ci`, on every release | the release |

No PR job enforces the end-to-end budgets; only the release does.

If a budget is exceeded, open a GitHub issue with the benchmark name, measured
value against budget, command and environment. Attach raw output to a pull
request that changes performance. Benchmark changes to formatters or segments,
the IPC protocol, cache strategy or hot-path dependencies (`serde`, `tokio`).

## Mechanisms behind the cached prompt budget

`prompt_render` (20 ms target, 50 ms max) covers the cached path only:

1. `gpy prompt` reads git and language segments from instant-prompt cache files.
   A fresh file costs one read: no IPC, no refresh.
2. A stale file is served as it is, and a throttled background refresh is sent to
   the agent, which repaints the shell if the output changed.
3. A miss goes to the agent over IPC (`ipc_latency`). The agent answers from its
   in-memory cache or computes the value.

A cold start or a miss that needs a fresh git or language computation takes as
long as that computation, which can exceed 50 ms on large or noisy
repositories. Report that separately from the cached figure. See
[Instant prompt cache](../architecture.md#instant-prompt-cache).

## Per-prompt phase timing

`GPY_PROFILE=1` makes each `gpy prompt` append one `key=value` line to
`<cache dir>/profile.log` (`gpy-agent/src/prompt/phases.rs`). Times are
microseconds, summed by name. Profiling off costs one branch per phase.

| Field | Meaning |
|---|---|
| `total_us` | entry into `render` to its end; the output write is outside it |
| `startup_us` | shell wrapper's `--hook-start-us` stamp to entry into `render`. Fish stamps through `perl`, so this includes perl's exit |
| `spawn_us` | stamp to `main`: fork, exec, dynamic loading, runtime init |
| `args_us` | `main` to `render`: argument parsing |
| `compose_us` | contains `git_cache_us`, `ipc_wait_us`, `oneshot_us`, `refresh_us`, `segment_bg_us` and `lang_*_us` |
| `theme_load_us`, `palette_us` | theme loading; palette and shell-variable setup |
| `theme_resolve_us`, `_calls` | finding the file for the theme name (inside `theme_load`) |
| `theme_parse_us`, `_calls` | reading and merging the theme and its `extends` chain (inside `theme_load`) |
| `plugin_discovery_us`, `_calls` | reading every plugin manifest (inside `plugins`, `theme_resolve` or `theme_parse`) |

A prompt takes `startup_us + total_us`, plus the shell's own work and the output
write. Two theme `_calls` mean the configured theme failed and `default` was
loaded instead.

Each git command, from `gpy prompt` or the agent, also writes a line:

| Field | Meaning |
|---|---|
| `timer=git_subprocess elapsed_us` | spawn to exit as GPY sees it, its own overhead included |
| `git_main_us` | git's time from `main` to exit, from a temporary `GIT_TRACE2` file |
| `git_startup_us` | `elapsed_us` minus `git_main_us`: fork, exec, loading, any wrapper (Apple's `/usr/bin/git` shim) |
| `git_program` | the program run; last on the line because a path may contain spaces |

The two split fields are absent when a command timed out. Under profiling GPY
sets `GIT_TRACE2` and `GIT_TRACE2_BRIEF` on its own git commands, replacing a
`GIT_TRACE2` of yours and adding to git's time.

`.github/workflows/prompt-overhead-ab.yml` measures what profiling costs, off and
on, against the base revision (`scripts/prompt_overhead_ab.py`). It is advisory
and runs on pull requests that change the script or workflow, or by dispatch.

## Agent live-update timers

An agent started with `GPY_PROFILE=1` appends `timer=<name> elapsed_us=<n>`,
`counter=<name>` and `gauge=<name> value=<n>` lines, with its `pid=`, to the same
log. In order for one file change:

| Line | Measures |
|---|---|
| `timer=live_debounce` | first raw event of a burst to its release by the debouncer (excludes OS-to-`notify` latency) |
| `timer=live_event` | the watcher callback: subscriber gate, then `handle_file_event` |
| `counter=live_coalesced` / `live_follow_up` | an event folded into a running refresh / an extra pass it owes |
| `timer=live_refresh_pass` | one refresh pass: scan, cache write, notify |
| `timer=live_scan` | the git scan of that pass (`native_get_*` lines are inside it) |
| `timer=live_notify` | the notify step of a pass that changed output |
| `timer=doorbell_broadcast`, `gauge=doorbell_rung` | one `SIGURG` broadcast and how many clients it rang |
| `timer=git_job_wait` | a request waiting on the shared git job |
| `timer=git_job_run` | that job, rescans included; `counter=git_rescan` per rescan |
| `timer=blocking_queue`, `gauge=blocking_inflight` | a detached job's wait in the `spawn_blocking` queue; detached jobs outstanding at submit |
| `gauge=git_inflight` | git subprocesses running as one starts, itself included |
| `gauge=live_pass_cpu_us` | process CPU time during a refresh pass (Unix only). Near `live_refresh_pass`: CPU-bound; far below: waiting |

Debounce to ring is `live_debounce` plus `live_event`; a gap between
`live_event` and the sum of its parts is lock or queue wait.

The shell's time from `SIGURG` to repaint is measured by Scenario 5 of
`tests/fish/e2e_interactive_session.test.fish`, which prints the end-to-end
`latency <step>` and the agent stages for the same change. Latency minus the
stages before `doorbell_broadcast` is ring to repaint. No request ID joins a
prompt to agent work.

## Profiling `gpy prompt` startup

Startup is most of a prompt's wall time, so profile it first. On macOS:

```bash
just profile-prompt                              # new temp dir, 1500 runs
just profile-prompt --out DIR --runs 3000 --rate 8000
just profile-prompt --out DIR --skip-build       # reuse DIR/target's gpy
```

This needs `samply` (`cargo install samply`) and the Xcode command line tools
(`atos`). `scripts/profile_prompt.py` builds `gpy` with line tables into
`DIR/target`, runs `gpy prompt bash` under `samply` in a sandbox (agent off,
outside any repository), and writes `prompt.json.gz` (open at
<https://profiler.firefox.com>), `prompt.collapsed` and `prompt-flame.svg`. Keep
`DIR` outside the repository; slow disk writes overstate file I/O.

`samply` sees user-space CPU only, so fork, exec and dyld time are missing. Time
them with `GPY_PROFILE=1` (`spawn_us`), or compare medians of interleaved
`gpy --version`, `gpy prompt` and a hello-world binary. `atos` does not demangle
Rust v0 symbols, so some frame names are shortened mangled names.

## Profiling the agent

On macOS, `scripts/profile_agent.py` starts a sandboxed agent with one
registered shell in a small repository and observes it for `--seconds` (30):

```bash
just profile-agent                          # idle: anything the agent does is waste
just profile-agent --mode load              # a file change and a prompt, in a loop
just profile-agent --mode heap              # the same loop, recording every allocation
just profile-agent --mode load --out DIR --seconds 60 --skip-build
```

`idle` and `load` attach `samply` (run `samply setup` once; it code-signs
samply) and write `agent-<mode>.json.gz`, `agent-<mode>.collapsed` and
`agent-<mode>-flame.svg`. The flamegraph is in microseconds of CPU over all
threads, so parked threads add nothing. Top frames are ranked by innermost agent
frame, which charges system calls to the code that made them. Git subprocesses
are not in the profile (`timer=git_subprocess` times them), and blocked time is
absent: use the `GPY_PROFILE=1` timers, or the thread timeline in the Firefox
Profiler.

`heap` builds with `--features heap-profile` (a
[DHAT](https://docs.rs/dhat) allocator; no shipped binary has it) into
`DIR/target-heap`, copies the result to `agent-heap.json` (load it in
[DHAT's viewer](https://nnethercote.github.io/dh_view/dh_view.html)) and ranks
allocations by bytes live at the peak and bytes allocated in total. Heap bytes
are not RSS: the peak heap is a few hundred KiB, and the rest of resident memory
is thread stacks, the binary and mapped system libraries.
