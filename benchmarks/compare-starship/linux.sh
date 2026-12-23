#!/usr/bin/env bash
# benchmarks/compare-starship/linux.sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# prompts.sh in a local Debian 13 container (Dockerfile), for the Linux
# whole-prompt and freshness figures. The binaries are the releases pinned in
# versions.lock and the shell files come from the GPY_PINNED tag, so the two
# match whatever is checked out. The image is built for the Docker daemon's own
# architecture (x86_64 or arm64), never emulated.
#
# Usage: linux.sh [--cpus N] [--build-only] [prompts.sh options]
#   --cpus N      CPU limit of the container (default 8)
#   --build-only  build the image and stop
# prompts.sh options are passed on; the image holds the fixtures tiny-express
# and medium-kubernetes (the prompts.sh default).
#
# Results: bench-results/compare-starship/prompts-<timestamp>/, as for
# prompts.sh. The container is removed on exit, the image is kept.

set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$HERE/../.." && pwd)"

CPUS=8 BUILD_ONLY=0
while (($#)); do
    case "$1" in
        --cpus) CPUS="${2:?--cpus needs a value}"; shift 2 ;;
        --build-only) BUILD_ONLY=1; shift ;;
        -h | --help) sed -n '2,/^$/p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
        *) break ;;
    esac
done

tag="$(sed -n 's/^GPY_PINNED=//p' "$HERE/versions.lock")"
git -C "$ROOT" rev-parse --verify --quiet "refs/tags/$tag^{commit}" >/dev/null ||
    { echo "no tag '$tag' (GPY_PINNED) in this clone; run: git fetch --tags" >&2; exit 2; }
arch="$(docker version --format '{{.Server.Arch}}')" || { echo "Docker is not reachable" >&2; exit 2; }

image="gpy-bench-linux:$tag"
name="gpy-bench-linux-$$"
context="$(mktemp -d "${TMPDIR:-/tmp}/gpy-bench-linux.XXXXXX")"
# shellcheck disable=SC2329 # called by the EXIT trap
cleanup() {
    docker rm -f "$name" >/dev/null 2>&1 || true
    rm -rf "$context"
}
trap cleanup EXIT
trap 'exit 130' INT TERM

mkdir "$context/src"
git -C "$ROOT" archive "refs/tags/$tag" | tar -x -C "$context/src"
cp "$HERE"/{Dockerfile,run.sh,prompts.sh,repos.lock,versions.lock} "$context/"
docker build --platform "linux/$arch" -t "$image" "$context"
((BUILD_ONLY == 0)) || exit 0

# They share the VM's CPUs, and prompts.sh does not detect a busy machine.
others="$(docker ps -q | wc -l | tr -d ' ')"
((others == 0)) || echo "warning: $others other container(s) running; stop them for a run whose figures count" >&2

mkdir -p "$ROOT/bench-results/compare-starship"
status=0
docker run --name "$name" --init --cpus "$CPUS" --platform "linux/$arch" "$image" "$@" || status=$?
# Also after a failure: the finished rounds are worth keeping.
docker cp "$name:/bench/bench-results/compare-starship/." "$ROOT/bench-results/compare-starship/" || status=1
echo "results: $ROOT/bench-results/compare-starship/ (Docker VM, --cpus $CPUS, linux/$arch)" >&2
exit "$status"
