#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Run the git-version-sensitive tests against the oldest supported git and the
# newest stable release, in an Ubuntu 22.04 container:
#
#   - the untracked-cache guard (git::native::untracked_guard_tests);
#   - the promisor-remote lazy-fetch test (GIT_NO_LAZY_FETCH);
#   - the repository filter-driver tests (GIT_CONFIG_COUNT).
#
# The floor is the oldest git shipped by an OS release still in free vendor
# support: 2.34, Ubuntu 22.04's own package (docs/dev/testing.md). The newest
# release is the highest non-rc v* tag of git/git when the script runs, built
# from source. CI=1 turns a skipped test into a failure.
#
# Only these tests: cargo test shares process-global statics across tests,
# which the nextest runs used elsewhere isolate.
#
# Usage: scripts/test-old-git.sh
# Exit codes: 0 pass, 1 a leg failed, 2 Docker unreachable.
#
# The repository is mounted read-only; the named volume gpy-old-git-jammy
# keeps the toolchain (rust-toolchain.toml), the target dir and the built git.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
IMAGE="ubuntu:22.04"
FLOOR="2.34"

if ! command -v docker >/dev/null 2>&1 || ! docker info >/dev/null 2>&1; then
    echo "test-old-git: docker is not available (install it or start the daemon)" >&2
    exit 2
fi

docker run --rm -i \
    -v "$ROOT":/src:ro \
    -v gpy-old-git-jammy:/cache \
    -e RUSTUP_HOME=/cache/rustup -e CARGO_HOME=/cache/cargo \
    -e CARGO_TARGET_DIR=/cache/target -e CI=1 -e FLOOR="$FLOOR" \
    -w /src/gpy-agent "$IMAGE" bash -s <<'CONTAINER' || exit 1
set -euo pipefail

export DEBIAN_FRONTEND=noninteractive
apt-get update -qq
apt-get install -y -qq --no-install-recommends \
    ca-certificates curl gcc git libc6-dev make zlib1g-dev >/dev/null

export PATH="$CARGO_HOME/bin:$PATH"
if [ ! -x "$CARGO_HOME/bin/rustup" ]; then
    url="https://static.rust-lang.org/rustup/dist/$(uname -m)-unknown-linux-gnu/rustup-init"
    curl -fsSL -o /tmp/rustup-init "$url"
    echo "$(curl -fsSL "$url.sha256" | cut -d' ' -f1)  /tmp/rustup-init" | sha256sum -c --quiet
    chmod +x /tmp/rustup-init
    /tmp/rustup-init -y -q --no-modify-path --profile minimal --default-toolchain none
fi

# Exported so that the git build, which runs cargo outside this checkout, uses it too.
RUSTUP_TOOLCHAIN="$(sed -n 's/^channel = "\(.*\)"$/\1/p' rust-toolchain.toml)"
if [ -z "$RUSTUP_TOOLCHAIN" ]; then
    echo "test-old-git: no channel in gpy-agent/rust-toolchain.toml" >&2
    exit 1
fi
export RUSTUP_TOOLCHAIN
rustup toolchain install --profile minimal "$RUSTUP_TOOLCHAIN"

floor_version="$(git --version | awk '{print $3}')"
case "$floor_version" in
    "$FLOOR".*) ;;
    *) echo "test-old-git: expected git $FLOOR.x from the distro, got $floor_version" >&2; exit 1 ;;
esac

latest="$(git -C / ls-remote --tags --refs https://github.com/git/git 'v*' |
    sed -n 's|.*refs/tags/v\([0-9]*\.[0-9]*\.[0-9]*\)$|\1|p' | sort -V | tail -n 1)"
if [ -z "$latest" ]; then
    echo "test-old-git: found no release tag in git/git" >&2
    exit 1
fi

prefix="/cache/git-$latest"
if [ ! -e "$prefix/.complete" ]; then
    echo "test-old-git: building git $latest"
    mkdir -p /tmp/git-src
    curl -fsSL "https://github.com/git/git/archive/refs/tags/v$latest.tar.gz" |
        tar -xz -C /tmp/git-src --strip-components=1
    # git's own cargo build expects its default target directory.
    env -u CARGO_TARGET_DIR make -C /tmp/git-src -j4 -s prefix="$prefix" \
        NO_CURL=1 NO_EXPAT=1 NO_GETTEXT=1 NO_OPENSSL=1 NO_PERL=1 \
        NO_PYTHON=1 NO_TCLTK=1 install >/dev/null
    touch "$prefix/.complete"
fi
if [ "$("$prefix/bin/git" --version)" != "git version $latest" ]; then
    echo "test-old-git: built git does not report version $latest" >&2
    exit 1
fi

guard=git::native::untracked_guard_tests
lazy=git::native::repo_config_tests::agent_git_commands_never_lazy_fetch_from_a_promisor_remote
filters=git::native::filter_tests

# A renamed test would make the filter match nothing and pass.
listed="$(cargo test --locked --lib -- --list "$guard" "$lazy" "$filters")"
for name in "$guard::" "$lazy: test" "$filters::"; do
    if ! grep -qF -- "$name" <<<"$listed"; then
        echo "test-old-git: no test matches $name" >&2
        exit 1
    fi
done

status=0
for path in "$PATH" "$prefix/bin:$PATH"; do
    version="$(PATH="$path" git --version)"
    echo "test-old-git: testing with $version"
    if ! PATH="$path" cargo test --locked --lib -- "$guard" "$lazy" "$filters"; then
        echo "test-old-git: FAILED with $version" >&2
        status=1
    fi
done
exit "$status"
CONTAINER
