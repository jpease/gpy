#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Profile `gpy prompt` startup with samply and fold it into a flamegraph.

Builds `gpy` in release with line tables (into its own target directory, so the
normal release build is untouched), runs `gpy prompt bash` many times in a
sandbox (HOME and XDG dirs under the output directory, agent off, a directory
outside any repository) under `samply`, symbolicates the samples with `atos`,
and writes:

  prompt.json.gz     the raw samply profile (load it at https://profiler.firefox.com)
  prompt.collapsed   folded stacks, `frame;frame;... count`
  prompt-flame.svg   a flamegraph of the folded stacks
  and, on stdout, the frames with the most self time.

samply sees user-space CPU only. Process spawn, exec and dyld are not in the
profile: time them with `GPY_PROFILE=1` (`spawn_us`, `args_us` in profile.log,
docs/dev/performance/benchmarking.md) or with a spawn A/B against a hello-world.

macOS only (`atos` symbolicates, and the load address is the arm64 default).
Needs `samply` (`cargo install samply`) and Xcode command line tools.

Usage: profile_prompt.py [--out DIR] [--runs N] [--rate HZ] [--skip-build]
"""

import argparse
import collections
import html
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import zlib
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
LOAD_BASE = 0x100000000  # default arm64 macOS executable load address


def build(out: Path, bins: tuple = ("gpy",), features: str = "", target: str = "target") -> Path:
    """Build `bins` in release with line tables; the directory that holds them."""
    env = dict(os.environ)
    env.pop("CI", None)
    env.update(
        CARGO_TARGET_DIR=str(out / target),
        CARGO_PROFILE_RELEASE_DEBUG="line-tables-only",
        CARGO_PROFILE_RELEASE_STRIP="none",
    )
    command = ["cargo", "build", "--release"]
    for name in bins:
        command += ["--bin", name]
    if features:
        command += ["--features", features]
    subprocess.run(command, cwd=REPO / "gpy-agent", env=env, check=True)
    return out / target / "release"


def setup_sandbox(binary: Path, out: Path) -> tuple:
    """Create an isolated prompt environment with the bundled plugins installed."""
    sandbox = out / "sandbox"
    shutil.rmtree(sandbox, ignore_errors=True)
    for sub in ("home", "cache", "config", "data", "run", "work"):
        (sandbox / sub).mkdir(parents=True)
    env = {k: v for k, v in os.environ.items() if not k.startswith("GPY_")}
    env.update(
        HOME=str(sandbox / "home"),
        XDG_CACHE_HOME=str(sandbox / "cache"),
        XDG_CONFIG_HOME=str(sandbox / "config"),
        XDG_DATA_HOME=str(sandbox / "data"),
        XDG_RUNTIME_DIR=str(sandbox / "run"),
        GPY_AGENT_ENABLED="0",
        PWD=str(sandbox / "work"),
    )
    subprocess.run(
        [str(binary), "setup", "--shell", "bash", "--non-interactive", "--from", str(REPO)],
        env=env, check=True,
    )
    return sandbox, env


def record(binary: Path, out: Path, runs: int, rate: int) -> Path:
    sandbox, env = setup_sandbox(binary, out)
    # samply must launch a non-system executable (system binaries block its
    # injection), so it runs gpy itself, `--iteration-count` times, into one profile.
    profile = out / "prompt.json.gz"
    result = subprocess.run(
        ["samply", "record", "--save-only", "--no-open", "--rate", str(rate),
         "--iteration-count", str(runs), "--output", str(profile), "--",
         str(binary), "prompt", "bash", "--pid", "4242", "--instance", "prof",
         "--cmd", "1"],
        cwd=sandbox / "work",
        env=env,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.PIPE,
        text=True,
    )
    if result.returncode != 0:
        sys.exit(f"samply failed:\n{result.stderr[-2000:]}")
    return profile


def load_profile(path: Path) -> dict:
    import gzip

    opener = gzip.open if path.suffix == ".gz" else open
    with opener(path, "rt") as handle:
        return json.load(handle)


def stacks_of(thread: dict, strings: list) -> list:
    """Each sample as a root-first list of (library, function) pairs."""
    stack_table, frame_table = thread["stackTable"], thread["frameTable"]
    funcs, resources = thread["funcTable"], thread["resourceTable"]
    out = []
    for stack in thread["samples"]["stack"]:
        frames = []
        while stack is not None:
            func = frame_table["func"][stack_table["frame"][stack]]
            resource = funcs["resource"][func]
            lib = (
                strings[resources["name"][resource]]
                if resource is not None and resource >= 0
                else "?"
            )
            frames.append((lib, strings[funcs["name"][func]]))
            stack = stack_table["prefix"][stack]
        out.append(frames[::-1])
    return out


def fold(profile: dict, binary: Path, whole_process: bool = False) -> collections.Counter:
    """Folded stacks of `binary`'s samples.

    By default the thread named after the binary, one count per sample (a
    process that runs flat out and exits). With `whole_process`, every thread
    of the process, each sample weighted by the CPU time (microseconds) its
    thread used since the sample before, so a thread parked in the kernel
    adds nothing.
    """
    own_lib = binary.name
    # Newer samply keeps strings in a shared table, older per thread.
    shared = profile.get("shared", {}).get("stringArray")
    threads = [
        t
        for t in profile["threads"]
        if (t.get("processName") if whole_process else t["name"]) == own_lib
    ]
    per_thread = [
        (t, stacks_of(t, shared if shared is not None else t["stringArray"]))
        for t in threads
    ]
    addrs = sorted(
        {
            name
            for _, stacks in per_thread
            for stack in stacks
            for lib, name in stack
            if lib == own_lib and name.startswith("0x")
        },
        key=lambda a: int(a, 16),
    )
    symbols = {}
    if addrs:
        resolved = subprocess.run(
            ["atos", "-o", str(binary), "-arch", "arm64", "-l", hex(LOAD_BASE)]
            + [hex(int(a, 16) + LOAD_BASE) for a in addrs],
            capture_output=True,
            text=True,
            check=True,
        ).stdout.splitlines()
        symbols = {a: line.split(" (in ")[0].strip() for a, line in zip(addrs, resolved)}

    def label(lib: str, name: str) -> str:
        if lib == own_lib:
            return symbols.get(name, name)
        return f"[{lib}]" if name.startswith("0x") else f"[{lib}] {name}"

    folded = collections.Counter()
    for thread, stacks in per_thread:
        if whole_process:
            # The first delta is the thread's CPU time before the recording.
            weights = [0] + [d or 0 for d in thread["samples"]["threadCPUDelta"][1:]]
        else:
            weights = [1] * len(stacks)
        for stack, weight in zip(stacks, weights):
            if weight:
                folded[";".join(label(lib, name) for lib, name in stack)] += weight
    return folded


def short(frame: str) -> str:
    """The last path segments of a mangled Rust symbol, or the frame as is."""
    if frame.startswith("["):
        return frame
    idents = []
    i = 0
    while i < len(frame):
        match = re.match(r"(\d+)", frame[i:])
        if match:
            size = int(match.group(1))
            start = i + len(match.group(1))
            ident = frame[start : start + size]
            if len(ident) == size and re.match(r"[A-Za-z_]", ident):
                idents.append(ident)
                i = start + size
                continue
        i += 1
    return "::".join(idents[-3:]) if idents else frame


def flamegraph(folded: collections.Counter, title: str, path: Path, unit: str = "samples") -> None:
    root = {"name": "all", "value": 0, "children": {}}
    for stack, count in folded.items():
        node = root
        node["value"] += count
        for frame in stack.split(";"):
            node = node["children"].setdefault(
                frame, {"name": short(frame), "value": 0, "children": {}}
            )
            node["value"] += count
    width, row = 1400, 17
    rects, max_depth = [], [0]

    def layout(node, x, depth, scale):
        max_depth[0] = max(max_depth[0], depth)
        rects.append((x, depth, node["value"] * scale, node["name"], node["value"]))
        child_x = x
        for child in sorted(node["children"].values(), key=lambda c: -c["value"]):
            layout(child, child_x, depth + 1, scale)
            child_x += child["value"] * scale

    total = root["value"]
    if not total:
        sys.exit("no samples; nothing to draw")
    layout(root, 0, 0, width / total)
    svg = [
        f'<svg xmlns="http://www.w3.org/2000/svg" width="{width}" '
        f'height="{(max_depth[0] + 2) * row}" font-family="monospace" font-size="11">',
        f'<text x="4" y="12">{html.escape(title)}, {total} {unit}; user-space on-CPU only</text>',
    ]
    for x, depth, w, name, value in rects:
        if w < 1.0:
            continue
        y = (max_depth[0] - depth + 1) * row
        hue = zlib.crc32(name.encode()) % 50 + (0 if name.startswith("[") else 10)
        light = 72 if name.startswith("[") else 62
        label = html.escape(name)
        text = label[: int(w / 6.5)] if w > 40 else ""
        svg.append(
            f"<g><title>{label} ({value} {unit}, {100 * value / total:.1f}%)</title>"
            f'<rect x="{x:.1f}" y="{y}" width="{w:.1f}" height="{row - 1}" '
            f'fill="hsl({hue},80%,{light}%)"/>'
            f'<text x="{x + 2:.1f}" y="{y + 12}">{text}</text></g>'
        )
    svg.append("</svg>")
    path.write_text("\n".join(svg))


def print_self_time(folded: collections.Counter, top: int = 15) -> None:
    total = sum(folded.values())
    own = collections.Counter()
    for stack, count in folded.items():
        own[short(stack.rsplit(";", 1)[-1])] += count
    print(f"\nTop self time ({total} samples):")
    for name, count in own.most_common(top):
        print(f"  {100 * count / total:5.1f}%  {name}")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("--out", type=Path, help="output directory (default: a new temp dir)")
    parser.add_argument("--runs", type=int, default=1500, help="prompt runs to sample")
    parser.add_argument("--rate", type=int, default=8000, help="samply sampling rate, Hz")
    parser.add_argument("--skip-build", action="store_true", help="reuse OUT/target's gpy")
    args = parser.parse_args()
    if args.runs < 1:
        parser.error("--runs must be at least 1")
    if sys.platform != "darwin":
        sys.exit("profile_prompt.py needs macOS (atos symbolication)")
    for tool in ("samply", "atos", "cargo"):
        if not shutil.which(tool):
            sys.exit(f"{tool} not found on PATH")

    out = (args.out or Path(tempfile.mkdtemp(prefix="gpy-profile-"))).resolve()
    out.mkdir(parents=True, exist_ok=True)
    binary = (out / "target" / "release" if args.skip_build else build(out)) / "gpy"
    profile_path = record(binary, out, args.runs, args.rate)
    folded = fold(load_profile(profile_path), binary)
    with (out / "prompt.collapsed").open("w") as handle:
        for stack, count in folded.most_common():
            handle.write(f"{stack} {count}\n")
    title = f"gpy prompt (plain directory, agent off), {args.runs} runs, samply {args.rate} Hz"
    flamegraph(folded, title, out / "prompt-flame.svg")
    print_self_time(folded)
    print(f"\nWrote {out}/prompt.json.gz, prompt.collapsed, prompt-flame.svg")


if __name__ == "__main__":
    main()
