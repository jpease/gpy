#!/usr/bin/env bash
# tests/repo/ci_docs_only.test.bash
# SPDX-License-Identifier: GPL-3.0-or-later
# scripts/ci-docs-only.sh answers true only for a pull request that changes
# nothing but documentation, and false whenever it cannot tell.

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
# shellcheck source=tests/lib/shell_e2e.sh
. "$ROOT/tests/lib/shell_e2e.sh"

test_require_command git

work="$(mktemp -d "${TMPDIR:-/tmp}/ci-docs-only.XXXXXX")"
trap 'rm -rf "$work"' EXIT
unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE

g() {
    git -C "$work/repo" -c user.name=t -c user.email=t@example.com -c commit.gpgsign=false \
        -c merge.directoryRenames=false "$@"
}

# GitHub's test merge: BRANCH merged into main, checked out.
merge_into_main() {
    if ! { g checkout -q -B merge main && g merge -q --no-ff -m merge "$1"; }; then
        fail "could not merge the $1 fixture"
        test_finish
    fi
}

# A base commit with one code file, and `main` one commit further on, so the
# pull request's merge has a base that moved.
git init -q -b main "$work/repo"
mkdir -p "$work/repo/src"
echo 'fn main() {}' >"$work/repo/src/main.rs"
g add -A && g commit -q -m base
g branch base
echo 'fn moved() {}' >"$work/repo/src/moved.rs"
g add -A && g commit -q -m "main moves on"

answer() {
    (cd "$work/repo" && bash "$ROOT/scripts/ci-docs-only.sh" 2>/dev/null)
}

# classify WANT FILE...: a pull request that writes FILEs, merged into main.
classify() {
    local want="$1" got file
    shift
    g checkout -q -B pr base
    for file in "$@"; do
        mkdir -p "$work/repo/$(dirname "$file")"
        echo change >>"$work/repo/$file"
    done
    g add -A && g commit -q -m change
    merge_into_main pr
    got="$(answer)"
    if [[ "$got" == "docs-only=$want" ]]; then
        pass "$*: $want"
    else
        fail "$*: got '$got', expected docs-only=$want"
    fi
}

echo "--- documentation ---"
classify true README.md
classify true docs/INSTALL.md docs/dev/adr/adr-0001.md assets/README.md
classify true docs/user/gallery.md assets/gallery/theme-text.png assets/demo.gif

echo "--- pages the shell tests read ---"
# A docs-only run skips tests/bash, tests/fish and tests/zsh.
mapfile -t read_by_shells < <(grep -rhoE '\$\{?ROOT\}?/(docs|assets)/[A-Za-z0-9_./-]+\.md' \
    "$ROOT/tests/bash" "$ROOT/tests/fish" "$ROOT/tests/zsh" | sed 's|^[^/]*/||' | sort -u)
if ((${#read_by_shells[@]} == 0)); then
    fail "found no page read by the shell tests; the search no longer matches them"
fi
for page in "${read_by_shells[@]}"; do
    classify false "$page"
done

echo "--- anything else ---"
classify false README.md src/main.rs
classify false demo/README.md
classify false demo/gallery.tape
classify false justfile
classify false scripts/check-doc-links.sh
classify false .github/workflows/pr-gate.yml
classify false tests/fixtures/sample.md
classify false docs/dev/examples/plugins/example/bin/run.sh
classify false docs/dev/examples/plugins/example/plugin.toml
classify false "docs/café.md"

g checkout -q -B pr base
mkdir -p "$work/repo/docs"
g mv src/main.rs docs/main.md && g commit -q -m "move code into docs"
merge_into_main pr
if [[ "$(answer)" == docs-only=false ]]; then
    pass "code renamed to documentation: false"
else
    fail "code renamed to documentation must run the full gate"
fi

echo "--- doubt runs the full gate ---"
g checkout -q pr
if [[ "$(answer)" == docs-only=false ]]; then
    pass "not a merge commit: false"
else
    fail "a commit that is not a merge must run the full gate"
fi
g checkout -q -B empty base
g commit -q --allow-empty -m empty
merge_into_main empty
if [[ "$(answer)" == docs-only=false ]]; then
    pass "no changed files: false"
else
    fail "an empty diff must run the full gate"
fi

test_finish "only documentation skips gate jobs"
