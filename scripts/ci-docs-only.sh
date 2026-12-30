#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Decide whether a pull request changes only documentation, so pr-gate.yml can
# skip the jobs documentation cannot affect.
#
# Run it on GitHub's test merge of the pull request (`refs/pull/N/merge`), checked
# out with a depth of at least 2: the diff against the first parent is exactly
# what the pull request changes on its base.
#
# Documentation is Markdown in the repository root and under docs/ and assets/,
# and images under docs/ and assets/. Markdown elsewhere can be a fixture or sit
# beside a tool, and docs/ also holds example plugins, so both count as code. So
# does a page the Bash, Fish or Zsh tests read: a docs-only run skips them.
#
# stdout (and nothing else): `docs-only=true|false`, ready for $GITHUB_OUTPUT.
# Any doubt (not a merge commit, a git error, an empty diff) is `false`: the full
# gate runs.

set -uo pipefail

emit() {
    printf 'docs-only=%s\n' "$1"
    printf 'docs-only: %s (%s)\n' "$1" "$2" >&2
    exit 0
}

git rev-parse --verify --quiet 'HEAD^2' >/dev/null || emit false "HEAD is not a merge commit"
# --no-renames lists both sides, so code moved into docs/ still counts as code.
# quotePath stays on: a quoted, unusual name matches no pattern below.
files="$(git -c core.quotePath=true diff --name-only --no-renames 'HEAD^1' HEAD)" || emit false "git diff failed"
[ -n "$files" ] || emit false "no changed files"

while IFS= read -r file; do
    case "$file" in
        docs/user/cli-reference.md) emit false "$file is read by the shell tests" ;;
        docs/*.md | assets/*.md) ;;
        docs/*.png | docs/*.gif | docs/*.jpg | docs/*.svg) ;;
        assets/*.png | assets/*.gif | assets/*.jpg | assets/*.svg) ;;
        */*) emit false "$file is not documentation" ;;
        *.md) ;;
        *) emit false "$file is not documentation" ;;
    esac
done <<<"$files"

emit true "$(wc -l <<<"$files" | tr -d ' ') documentation file(s)"
