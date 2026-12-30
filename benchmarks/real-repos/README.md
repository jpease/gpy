# GPY Agent Real-Repository Benchmarks

Reproducible performance benchmarks using real-world repositories.

Use them to compare GPY revisions and catch regressions. They do not predict prompt latency on another machine.

## Quick Start

```bash
# 1. Setup benchmark repositories in a clean local path
BENCH_DIR=/tmp/gpy-benchmarks ./benchmarks/real-repos/setup-repos.sh

# 2. Disable fsmonitor in benchmark fixtures
for repo in /tmp/gpy-benchmarks/*/; do
  git -C "$repo" config core.fsmonitor false
done

# 3. Build the agent (run from the repo root; `just bench-repos` runs run.sh)
(cd gpy-agent && cargo build --release)

# 4. Run benchmarks (benchmark scope by default)
BENCH_DIR=/tmp/gpy-benchmarks ./benchmarks/real-repos/run.sh

# 5. Save baseline for regression testing
BENCH_DIR=/tmp/gpy-benchmarks ./benchmarks/real-repos/run.sh --baseline

# 6. Compare against baseline (after making changes)
BENCH_DIR=/tmp/gpy-benchmarks ./benchmarks/real-repos/run.sh --compare

# Optional: measure full user-configured oneshot behavior instead
BENCH_DIR=/tmp/gpy-benchmarks BENCH_SCOPE=user-config ./benchmarks/real-repos/run.sh
```

Every command runs from the repository root (or from any directory, by path). `just bench-repos [--baseline|--compare]` runs `run.sh`.

Run this suite on a quiet machine and never in parallel with other heavy tests or benchmarks.

## Benchmark Repositories

Shallow clones of real projects, for their directory depth, file variety and `.gitignore` patterns:

| Repository | Pinned to | Files | Index size |
|------------|-----------|-------|------------|
| **tiny-express** (Express.js) | 4.21.1 | ~234 | ~0.02 MB |
| **small-redis** | 7.0.0 | ~1.4k | ~0.13 MB |
| **medium-kubernetes** | v1.28.0 | ~24k | ~3.27 MB |
| **large-tensorflow** | `82da392` | ~36k | ~4.50 MB |

## Configuration

Environment variables:

- `BENCH_DIR` - Where to store benchmark repos (default: `~/.cache/gpy-benchmarks`)
- `BENCH_RUNS` - Number of runs per benchmark (default: 5)
- `BENCH_SCOPE` - `benchmark-mode` (default, skips config/theme I/O) or `user-config`
- `BASELINE_FILE` - Where `--baseline` saves and `--compare` reads the timings (default: `$BENCH_DIR/baseline.json`)
- `CARGO_TARGET_DIR` - Cargo target directory holding `release/gpy-agent` (default: `gpy-agent/target`; a relative path is resolved against `gpy-agent/`)

## Scope

The real-world suite measures the `gpy-agent oneshot git --format json` path on real repositories.

- `BENCH_SCOPE=benchmark-mode`: adds `--benchmark-mode` and bypasses config/theme file I/O so the numbers reflect the git-status request path more directly.
- `BENCH_SCOPE=user-config`: measures full user-configured oneshot behavior, including config loading.

Use `benchmark-mode` for comparative performance claims and baseline tracking. Use `user-config` for troubleshooting or end-to-end CLI investigations.

## Repeatability Checklist

Before treating a run as comparison-grade:

- Confirm the machine is idle: no backups, indexing, package installs, or other benchmark/test jobs.
- Use freshly reset fixtures via `./benchmarks/real-repos/setup-repos.sh`.
- Disable `core.fsmonitor` in the benchmark repos.
- Run the suite by itself.
- Record machine, OS/kernel, filesystem, and scope details with the result.

If a run shows unusually large `System` time or host warnings, rerun after fixing the environment before drawing conclusions.

## Baseline Format

The baseline file (`$BENCH_DIR/baseline.json`, next to the cloned repositories and not tracked by git) stores the saved timings:

```json
{
  "timestamp": "2025-12-02T12:00:00Z",
  "git_commit": "<full commit sha>",
  "scope": "benchmark-mode",
  "kernel": "Darwin 24.1.0",
  "benchmarks": {
    "tiny-express":      { "mean": 0.0089, "stddev": 0.0002 },
    "small-redis":       { "mean": 0.0101, "stddev": 0.0003 },
    "medium-kubernetes": { "mean": 0.0245, "stddev": 0.0004 },
    "large-tensorflow":  { "mean": 0.0302, "stddev": 0.0005 }
  }
}
```

`mean` and `stddev` are in seconds and are written for all four repositories listed above. `--baseline` writes the file; `--compare` prints every repository and exits non-zero if the baseline has no entry for one of them (regenerate with `--baseline`). The values above are illustrative.

## Regression Testing

```bash
# Before making changes
./benchmarks/real-repos/run.sh --baseline

# Make your changes
git checkout feature-branch
(cd gpy-agent && cargo build --release)

# Check for regressions
./benchmarks/real-repos/run.sh --compare
```

Output shows:
- `REGRESSION` - Performance degraded >10%
- `IMPROVEMENT` - Performance improved >10%
- `no change` - Within ±10%
- `MISSING from baseline` - No baseline entry for that repository (exit status 1)

## Maintenance

Benchmark repos are stored in `~/.cache/gpy-benchmarks` by default.

`rm -rf ~/.cache/gpy-benchmarks` also deletes the saved `baseline.json`; `--baseline` recreates it.

To update:
```bash
rm -rf ~/.cache/gpy-benchmarks   # also deletes the saved baseline
./benchmarks/real-repos/setup-repos.sh
./benchmarks/real-repos/run.sh --baseline  # Update baseline
```

The setup script is also safe to rerun without deleting the directory first. It will:
- fetch the pinned revision or branch head,
- hard-reset the working tree,
- remove untracked files,
- restore each benchmark repo to a clean state before measurement.

On case-insensitive filesystems, a repository with filenames that differ only in case stays dirty after a reset. Verify cleanliness with `git -c core.fsmonitor=false status --short` before using any fixture for published comparisons.

## What Is Measured

The git segment runs a single `git status --porcelain=v2 --branch` subprocess
(branch, ahead/behind and file status in one call), so git's own fsmonitor,
untracked-cache and sparse-checkout support apply. The daemon adds the untracked
cache to the index unless the user has set `core.untrackedCache`;
`gpy-agent oneshot`, which this suite runs, never does.
