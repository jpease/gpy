#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""A/B the cost of `GPY_PROFILE` phase timing in `gpy prompt`.

Runs three variants of the prompt command round-robin, so drift and noise hit
all of them alike:

  base      the base revision's `gpy`, GPY_PROFILE unset
  head_off  this revision's `gpy`, GPY_PROFILE unset (what every user pays)
  head_on   this revision's `gpy`, GPY_PROFILE=1 plus a hook stamp (opt-in cost)

in three scenarios, each in its own sandbox (HOME and XDG dirs under a temp
dir, so nothing of the host's is read or written):

  plain         a directory outside any repository, agent off
  git_oneshot   a small repository, agent off (the in-process git scan)
  warm_agent    the same repository, agent running, instant cache fresh

Per scenario it prints, for head_off and head_on, the paired per-round
difference against base (mean with a 95% interval, and the median), then the
median of every phase `profile.log` recorded for head_on. Wall time here is
the whole process, spawn to exit, as a shell waits for it.

Usage: prompt_overhead_ab.py --base BIN --head BIN --head-agent BIN [--rounds N]
Exit 0 on a completed run; it asserts nothing about the numbers (advisory).
Standard library only.
"""

import argparse
import math
import os
import random
import shutil
import statistics
import subprocess
import tempfile
import time
from pathlib import Path

WARMUP_ROUNDS = 20


def sandbox_env(root: Path) -> dict:
    env = {k: v for k, v in os.environ.items() if not k.startswith("GPY_")}
    env.update(
        HOME=str(root / "home"),
        XDG_CACHE_HOME=str(root / "cache"),
        XDG_CONFIG_HOME=str(root / "config"),
        XDG_DATA_HOME=str(root / "data"),
        XDG_RUNTIME_DIR=str(root / "run"),
        GIT_CONFIG_GLOBAL=os.devnull,
        GIT_CONFIG_SYSTEM=os.devnull,
        # A fresh entry stays fresh for the whole run.
        GPY_GIT_INSTANT_CACHE_TTL_SECONDS="3600",
        GPY_LANGUAGE_CACHE_TTL_SECONDS="3600",
    )
    for sub in ("home", "cache", "config", "data", "run"):
        (root / sub).mkdir(parents=True, exist_ok=True)
    return env


def make_repo(path: Path, env: dict) -> None:
    path.mkdir(parents=True, exist_ok=True)
    git = ["git", "-C", str(path)]
    run = lambda *a: subprocess.run([*git, *a], env=env, check=True, capture_output=True)
    run("init", "-q", "-b", "main")
    run("config", "user.email", "bench@example.invalid")
    run("config", "user.name", "bench")
    for i in range(50):
        (path / f"f{i}.txt").write_text(f"{i}\n")
    run("add", "-A")
    run("commit", "-q", "-m", "init")
    (path / "f0.txt").write_text("dirty\n")


def prompt_argv(binary: str, hook_stamp: bool) -> list:
    argv = [binary, "prompt", "bash", "--pid", str(os.getpid()), "--instance", "ab", "--cmd", "1"]
    if hook_stamp:
        argv += ["--hook-start-us", str(time.time_ns() // 1000)]
    return argv


def time_once(binary: str, env: dict, cwd: Path, hook_stamp: bool) -> float:
    env = {**env, "PWD": str(cwd)}
    argv = prompt_argv(binary, hook_stamp)
    began = time.perf_counter_ns()
    done = subprocess.run(argv, cwd=cwd, env=env, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
    elapsed = time.perf_counter_ns() - began
    if done.returncode != 0 or not done.stdout:
        raise SystemExit(f"{binary} prompt failed ({done.returncode}) in {cwd}")
    return elapsed / 1e6


def summarize(label: str, diffs: list) -> str:
    mean = statistics.fmean(diffs)
    half = 1.96 * statistics.stdev(diffs) / math.sqrt(len(diffs))
    median = statistics.median(diffs)
    return f"| {label} | {mean:+.3f} ms ± {half:.3f} | {median:+.3f} ms |"


def phase_medians(log: Path) -> dict:
    values: dict = {}
    for line in log.read_text().splitlines():
        for part in line.split(" "):
            key, _, raw = part.partition("=")
            if key.endswith("_us") and key != "ts_us" and raw.isdigit():
                values.setdefault(key, []).append(int(raw))
    return {k: statistics.median(v) for k, v in values.items()}


def scenario(name: str, args, cwd_of, agent: bool) -> list:
    out = [f"### {name}", ""]
    root = Path(tempfile.mkdtemp(prefix=f"gpy-ab-{name}-"))
    try:
        env = sandbox_env(root)
        cwd = cwd_of(root, env)
        socket = root / "run" / "agent.sock"
        agent_proc = None
        if agent:
            env["GPY_AGENT_SOCKET_PATH"] = str(socket)
            agent_proc = subprocess.Popen(
                [args.head_agent, "start", "--socket", str(socket)],
                env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
            )
            for _ in range(100):
                if socket.exists():
                    break
                time.sleep(0.1)
            else:
                raise SystemExit("agent socket never appeared")
        else:
            env["GPY_AGENT_ENABLED"] = "0"
        try:
            # Populate the instant cache (the first prompt is a miss).
            for _ in range(5):
                time_once(args.head, env, cwd, False)
                time.sleep(0.3)
            variants = {
                "base": (args.base, {}, False),
                "head_off": (args.head, {}, False),
                "head_on": (args.head, {"GPY_PROFILE": "1"}, True),
            }
            samples = {k: [] for k in variants}
            for round_no in range(args.rounds + WARMUP_ROUNDS):
                order = list(variants)
                random.shuffle(order)
                round_ms = {}
                for key in order:
                    binary, extra, stamp = variants[key]
                    round_ms[key] = time_once(binary, {**env, **extra}, cwd, stamp)
                if round_no >= WARMUP_ROUNDS:
                    for key, ms in round_ms.items():
                        samples[key].append(ms)
        finally:
            if agent_proc:
                subprocess.run([args.head_agent, "stop", "--socket", str(socket)],
                               env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
                agent_proc.wait(timeout=10)
        out += [
            f"{args.rounds} rounds, variants interleaved in random order. "
            f"base median {statistics.median(samples['base']):.3f} ms.",
            "",
            "| paired vs base | mean ± 95% | median |",
            "|---|---|---|",
        ]
        for key in ("head_off", "head_on"):
            diffs = [h - b for h, b in zip(samples[key], samples["base"])]
            out.append(summarize(key, diffs))
        profile = root / "cache" / "gpy" / "profile.log"
        if profile.exists():
            medians = phase_medians(profile)
            out += ["", "head_on phase medians (µs, from profile.log):", "",
                    "| phase | median µs |", "|---|---|"]
            out += [f"| {k} | {v:.0f} |" for k, v in sorted(medians.items(), key=lambda kv: -kv[1])]
        else:
            out += ["", "head_on wrote no profile.log: the instrumentation did not run."]
        out.append("")
    finally:
        shutil.rmtree(root, ignore_errors=True)
    return out


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--base", required=True, help="base revision's gpy binary")
    ap.add_argument("--head", required=True, help="this revision's gpy binary")
    ap.add_argument("--head-agent", required=True, help="this revision's gpy-agent binary")
    ap.add_argument("--rounds", type=int, default=300)
    args = ap.parse_args()

    def plain(root, env):
        path = root / "plain"
        path.mkdir()
        return path

    def repo(root, env):
        path = root / "repo"
        make_repo(path, env)
        return path

    lines = ["## Prompt phase-timing overhead (`GPY_PROFILE`)", ""]
    lines += scenario("plain", args, plain, agent=False)
    lines += scenario("git_oneshot", args, repo, agent=False)
    lines += scenario("warm_agent", args, repo, agent=True)
    print("\n".join(lines))


if __name__ == "__main__":
    main()
