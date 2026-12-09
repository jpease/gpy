#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Profile the running agent: where its CPU time goes, and what it allocates.

Builds `gpy` and `gpy-agent` in release with line tables (into the output
directory, so the normal release build is untouched), starts the agent in a
sandbox (HOME, XDG dirs and a small git repository under the output directory)
and registers one shell in the repository. Then, for `--seconds`:

  --mode idle   leaves the agent alone: anything it does is waste
  --mode load   changes a tracked file and draws a prompt, in a loop
  --mode heap   the load loop, against a `--features heap-profile` build

idle and load attach `samply` to the agent and write:

  agent-<mode>.json.gz     the raw samply profile (load it at https://profiler.firefox.com)
  agent-<mode>.collapsed   folded stacks, `frame;frame;... microseconds`
  agent-<mode>-flame.svg   a flamegraph of the folded stacks
  and, on stdout, the agent's CPU time and the frames with the most self time.

Stacks are weighted by the CPU time each thread used, over every thread of the
agent, so parked threads add nothing. The git subprocesses the agent starts
are separate processes and are not in the profile: `GPY_PROFILE=1` times them
(`timer=git_subprocess`, docs/dev/performance/benchmarking.md).

heap writes `agent-heap.json`, a DHAT profile (load it in DHAT's viewer,
https://nnethercote.github.io/dh_view/dh_view.html), and prints the allocation
sites holding the most bytes at the heap's peak and allocating the most in total.

macOS only (`atos` symbolicates, and the load address is the arm64 default).
Needs `samply` (`cargo install samply`) and Xcode command line tools. Attaching
to a running process needs `samply setup` once, which code-signs samply.

Usage: profile_agent.py [--mode idle|load|heap] [--out DIR] [--seconds N]
                        [--rate HZ] [--skip-build] [--samply PATH]
"""

import argparse
import collections
import json
import os
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import time
from pathlib import Path

import profile_prompt as base


class Sandbox:
    """An agent of this build with its own HOME, cache, socket and repository."""

    def __init__(self, out: Path, bin_dir: Path):
        self.bin_dir = bin_dir
        root = out / "sandbox"
        shutil.rmtree(root, ignore_errors=True)
        for sub in ("home", "cache", "config", "data", "run", "repo"):
            (root / sub).mkdir(parents=True)
        self.repo = root / "repo"
        self.cache = root / "cache" / "gpy"
        # A Unix socket path is capped near 100 bytes; the output directory may be longer.
        self.socket_dir = Path(tempfile.mkdtemp(prefix="gpy-pa-", dir="/tmp"))
        self.socket = self.socket_dir / "agent.sock"
        self.env = {k: v for k, v in os.environ.items() if not k.startswith("GPY_")}
        self.env.update(
            HOME=str(root / "home"),
            XDG_CACHE_HOME=str(root / "cache"),
            XDG_CONFIG_HOME=str(root / "config"),
            XDG_DATA_HOME=str(root / "data"),
            XDG_RUNTIME_DIR=str(root / "run"),
            GPY_AGENT_SOCKET_PATH=str(self.socket),
        )
        self.run(
            [bin_dir / "gpy", "setup", "--shell", "bash", "--non-interactive", "--from", base.REPO],
            check=True,
        )
        self.pid = None
        self.started = False

    def run(self, argv: list, **kwargs) -> subprocess.CompletedProcess:
        return subprocess.run(argv, env=self.env, capture_output=True, text=True, **kwargs)

    def git(self, *args: str) -> None:
        identity = ["-c", "user.name=profile", "-c", "user.email=profile@gpy.local"]
        self.run(["git", *identity, *args], cwd=self.repo, check=True)

    def status(self) -> dict:
        result = self.run([self.bin_dir / "gpy-agent", "status", "--socket", self.socket])
        return dict(line.split(": ", 1) for line in result.stdout.splitlines() if ": " in line)

    def prompt(self) -> None:
        # This script is the shell: its PID stays alive, so the agent keeps the registration.
        self.run(
            [self.bin_dir / "gpy", "prompt", "bash", "--status", "0", "--pid", str(os.getpid())],
            cwd=self.repo,
            check=True,
        )

    def start(self) -> None:
        """Start the agent and leave it watching the repository for one shell."""
        (self.repo / "tracked.txt").write_text("0\n")
        self.git("init", "-q")
        self.git("add", "tracked.txt")
        self.git("commit", "-qm", "initial")
        started = self.run([self.bin_dir / "gpy-agent", "start", "--socket", self.socket])
        if started.returncode != 0:
            sys.exit(f"gpy-agent start failed:\n{started.stdout}{started.stderr}")
        self.started = True
        self.pid = int(self.status()["pid"])
        self.prompt()
        # Let the scan that prompt asked for finish before anything is measured.
        time.sleep(2)
        state = self.status()
        if (state.get("watched_repos"), state.get("registered_clients")) != ("1", "1"):
            sys.exit(f"the agent is not watching one repository for one shell: {state}")

    def stop(self) -> None:
        if self.started:
            self.run([self.bin_dir / "gpy-agent", "stop", "--socket", self.socket])
            self.started = False
            self.pid = None
        shutil.rmtree(self.socket_dir, ignore_errors=True)

    def cpu_ms(self) -> int:
        """CPU time (user + system) the agent has used, from `ps` ([[DD-]HH:]MM:SS.hh)."""
        text = subprocess.run(
            ["/bin/ps", "-o", "time=", "-p", str(self.pid)], capture_output=True, text=True
        ).stdout.strip()
        if not text:
            sys.exit("the agent died during the run")
        days, _, clock = text.rpartition("-")
        seconds = 0.0
        for part in clock.split(":"):
            seconds = seconds * 60 + float(part)
        return round((int(days or 0) * 86400 + seconds) * 1000)

    def work(self, mode: str, seconds: float) -> int:
        """Idle or drive the agent for `seconds`; the prompts drawn."""
        deadline = time.monotonic() + seconds
        if mode == "idle":
            time.sleep(seconds)
            return 0
        prompts = 0
        while time.monotonic() < deadline:
            with (self.repo / "tracked.txt").open("a") as handle:
                handle.write(f"{prompts}\n")
            self.prompt()
            prompts += 1
            time.sleep(0.05)
        return prompts


def record(samply: str, sandbox: Sandbox, mode: str, seconds: float, rate: int, profile: Path):
    """Attach samply to the agent while it works; (CPU ms the agent used, prompts drawn)."""
    recorder = subprocess.Popen(
        [samply, "record", "--pid", str(sandbox.pid), "--rate", str(rate),
         "--save-only", "--no-open", "--output", str(profile)],
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
    )
    try:
        time.sleep(1)  # attached, or exited with the reason
        if recorder.poll() is not None:
            output = recorder.communicate()[0]
            hint = (
                "\nRun `samply setup` once: it code-signs samply so it may attach to a running process."
                if "samply setup" in output
                else ""
            )
            raise RuntimeError(f"samply could not attach to the agent:\n{output.strip()}{hint}")
        before = sandbox.cpu_ms()
        prompts = sandbox.work(mode, seconds)
        used = sandbox.cpu_ms() - before
        recorder.send_signal(signal.SIGINT)
        try:
            output = recorder.communicate(timeout=120)[0]
        except subprocess.TimeoutExpired:
            recorder.kill()
            raise RuntimeError("samply did not write its profile within 120 s of being interrupted")
        if recorder.returncode != 0 or not profile.exists():
            raise RuntimeError(f"samply failed:\n{output[-2000:]}")
        return used, prompts
    finally:
        # Still running only when something above raised: do not leave it attached.
        if recorder.poll() is None:
            recorder.send_signal(signal.SIGINT)
            try:
                recorder.communicate(timeout=5)
            except subprocess.TimeoutExpired:
                recorder.kill()
                recorder.communicate()


def print_cpu_by_frame(folded: collections.Counter, top: int = 15) -> None:
    """CPU time by the innermost frame in the agent's own binary.

    A daemon's leaf frames are nearly all system calls, so self time by leaf
    says only "the kernel". Stacks with no frame of the binary (dispatch and
    FSEvents worker threads) go under their outermost library.
    """
    total = sum(folded.values())
    owners = collections.Counter()
    for stack, micros in folded.items():
        frames = stack.split(";")
        own = [frame for frame in frames if not frame.startswith("[")]
        owners[base.short(own[-1]) if own else f"{frames[0]} (no agent frame)"] += micros
    print(f"\nCPU time by innermost agent frame ({total} µs):")
    for name, micros in owners.most_common(top):
        print(f"  {micros:>9} µs  {100 * micros / total:5.1f}%  {name}")


def profile_cpu(args, out: Path, bin_dir: Path) -> None:
    sandbox = Sandbox(out, bin_dir)
    profile = out / f"agent-{args.mode}.json.gz"
    profile.unlink(missing_ok=True)
    try:
        sandbox.start()
        used, prompts = record(args.samply, sandbox, args.mode, args.seconds, args.rate, profile)
    except RuntimeError as error:
        sys.exit(str(error))
    finally:
        sandbox.stop()
    did = f"{prompts} prompts after a file change" if args.mode == "load" else "idle"
    print(
        f"\nAgent CPU time over {args.seconds:g} s ({did}): {used} ms, "
        f"{used / (args.seconds * 10):.2f}% of one core"
    )
    folded = base.fold(base.load_profile(profile), bin_dir / "gpy-agent", whole_process=True)
    if not folded:
        print(f"No CPU time was sampled.\nWrote {profile}")
        return
    with (out / f"agent-{args.mode}.collapsed").open("w") as handle:
        for stack, micros in folded.most_common():
            handle.write(f"{stack} {micros}\n")
    title = f"gpy-agent ({did}), {args.seconds:g} s, samply {args.rate} Hz, every thread"
    base.flamegraph(folded, title, out / f"agent-{args.mode}-flame.svg", unit="µs of CPU")
    print_cpu_by_frame(folded)
    print(f"\nWrote {out}/agent-{args.mode}.json.gz, .collapsed and -flame.svg")


def crate_files() -> set:
    """This crate's source files as DHAT prints a path: its last three components."""
    source = base.REPO / "gpy-agent" / "src"
    return {"/".join(p.relative_to(base.REPO).parts[-3:]) for p in source.rglob("*.rs")}


def own_frame(frames: list, files: set) -> str:
    """The innermost frame in one of this crate's `files`, else the innermost frame.

    A DHAT frame reads `0xADDR: function<generics> (path:line:column)`; the
    innermost ones are the allocator and the standard library's collections.
    """
    named = [frame.split(": ", 1)[-1] for frame in frames if frame != "[root]"]
    for frame in named:
        location = re.search(r" \((.+?):\d+:\d+\)$", frame)
        if location and location.group(1) in files:
            return frame
    return named[0] if named else "?"


def summarize_heap(path: Path, top: int = 12) -> None:
    data = json.loads(path.read_text())
    table = data["ftbl"]
    # tb/tbk: bytes and blocks allocated in total; gb: bytes live at the heap's peak; eb: at exit.
    sites = collections.defaultdict(collections.Counter)
    files = crate_files()
    for point in data["pps"]:
        frame = own_frame([table[index] for index in point["fs"]], files)
        for key in ("tb", "tbk", "gb", "eb"):
            sites[frame][key] += point.get(key, 0)
    total = collections.Counter()
    for counts in sites.values():
        total.update(counts)
    print(
        f"\nHeap: {total['tb']:,} bytes in {total['tbk']:,} blocks allocated in total; "
        f"{total['gb']:,} bytes live at the peak, {total['eb']:,} when the agent stopped"
    )
    for key, heading in (("gb", "Live at the peak"), ("tb", "Allocated in total")):
        print(f"\n{heading}, by the innermost frame in this crate (bytes, share):")
        ranked = sorted(sites.items(), key=lambda item: -item[1][key])[:top]
        for frame, counts in ranked:
            if counts[key]:
                share = 100 * counts[key] / max(total[key], 1)
                print(f"  {counts[key]:>12,}  {share:5.1f}%  {frame}")


def profile_heap(args, out: Path, bin_dir: Path) -> None:
    sandbox = Sandbox(out, bin_dir)
    try:
        sandbox.start()
        pid = sandbox.pid
        prompts = sandbox.work("load", args.seconds)
    finally:
        sandbox.stop()
    written = sandbox.cache / f"dhat-heap-{pid}.json"
    for _ in range(100):  # the agent writes it as it exits, after `stop` returns
        if written.exists():
            break
        time.sleep(0.1)
    else:
        sys.exit(f"the agent wrote no heap profile at {written}")
    time.sleep(0.5)
    target = out / "agent-heap.json"
    shutil.copyfile(written, target)
    print(f"\n{prompts} prompts after a file change in {args.seconds:g} s")
    summarize_heap(target)
    print(f"\nWrote {target}")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("--mode", choices=("idle", "load", "heap"), default="idle")
    parser.add_argument("--out", type=Path, help="output directory (default: a new temp dir)")
    parser.add_argument("--seconds", type=float, default=30, help="how long to observe the agent")
    parser.add_argument("--rate", type=int, default=4000, help="samply sampling rate, Hz")
    parser.add_argument("--skip-build", action="store_true", help="reuse OUT's binaries")
    parser.add_argument("--samply", default="samply", help="the samply to run (default: on PATH)")
    args = parser.parse_args()
    if args.seconds <= 0:
        parser.error("--seconds must be greater than 0")
    if sys.platform != "darwin":
        sys.exit("profile_agent.py needs macOS (atos symbolication)")
    tools = ["cargo", "git"] + ([] if args.mode == "heap" else [args.samply, "atos"])
    for tool in tools:
        if not shutil.which(tool):
            sys.exit(f"{tool} not found on PATH")

    out = (args.out or Path(tempfile.mkdtemp(prefix="gpy-profile-"))).resolve()
    out.mkdir(parents=True, exist_ok=True)
    heap = args.mode == "heap"
    target = "target-heap" if heap else "target"
    if args.skip_build:
        bin_dir = out / target / "release"
    else:
        features = "heap-profile" if heap else ""
        bin_dir = base.build(out, ("gpy", "gpy-agent"), features, target)
    (profile_heap if heap else profile_cpu)(args, out, bin_dir)


if __name__ == "__main__":
    main()
