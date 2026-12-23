# benchmarks/compare-starship/Dockerfile
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Linux environment for prompts.sh: Debian 13 with Bash, Zsh and Fish, the
# fixtures, and the pinned GPY and Starship binaries, all in the image so that
# no timed file sits on a bind mount. Built and run by linux.sh, which stages
# the build context: this directory's files, and `src/`, the tree of the
# GPY_PINNED tag.

FROM debian:trixie-20261218-slim@sha256:faa19aad47c2bab02ff384beff2e98af8a452d6a089015a639b502e123d48979

RUN apt-get update -qq \
    && apt-get install -y -qq --no-install-recommends \
        bash ca-certificates curl fish git hyperfine jq procps zsh \
    && rm -rf /var/lib/apt/lists/*
RUN useradd --create-home --shell /bin/bash bench \
    && install -d -o bench -g bench /bench /tools
USER bench
ENV USER=bench LANG=C.UTF-8

# Before the binaries: a version bump does not fetch the fixtures again.
COPY --chown=bench:bench run.sh repos.lock /tmp/fixtures/benchmarks/compare-starship/
RUN /tmp/fixtures/benchmarks/compare-starship/run.sh fixtures --repos tiny-express,medium-kubernetes

# GPY is checked against the release's .sha256 assets, Starship against the
# digest pinned in versions.lock.
COPY versions.lock /tmp/
RUN set -eu; \
    lock_get() { sed -n "s/^$1=//p" /tmp/versions.lock; }; \
    fetch() { curl --proto '=https' --tlsv1.2 -fsSL --retry 3 -O "$1"; }; \
    arch="$(uname -m)"; gpy="$(lock_get GPY_PINNED)"; star="$(lock_get STARSHIP_PINNED)"; \
    sha="$(lock_get "STARSHIP_SHA256_$(echo "$arch" | tr '[:lower:]' '[:upper:]')_UNKNOWN_LINUX_MUSL")"; \
    [ -n "$gpy" ] && [ -n "$star" ] && [ -n "$sha" ] || { echo "versions.lock: a pin for $arch is missing" >&2; exit 1; }; \
    cd /tools; \
    for asset in "gpy-linux-$arch" "gpy-agent-linux-$arch"; do \
        fetch "https://github.com/jpease/gpy/releases/download/$gpy/$asset"; \
        fetch "https://github.com/jpease/gpy/releases/download/$gpy/$asset.sha256"; \
        sha256sum -c "$asset.sha256"; \
    done; \
    mv "gpy-linux-$arch" gpy; mv "gpy-agent-linux-$arch" gpy-agent; chmod 755 gpy gpy-agent; \
    fetch "https://github.com/starship/starship/releases/download/v$star/starship-$arch-unknown-linux-musl.tar.gz"; \
    echo "$sha  starship-$arch-unknown-linux-musl.tar.gz" | sha256sum -c -; \
    tar -xzf "starship-$arch-unknown-linux-musl.tar.gz" starship; \
    ./gpy --version; ./starship --version

COPY --chown=bench:bench src/ /bench/
COPY --chown=bench:bench prompts.sh /bench/benchmarks/compare-starship/
WORKDIR /bench
ENTRYPOINT ["benchmarks/compare-starship/prompts.sh", "--gpy-dir", "/tools", "--starship", "/tools/starship"]
