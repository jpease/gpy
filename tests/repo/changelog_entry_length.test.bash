#!/usr/bin/env bash
# tests/repo/changelog_entry_length.test.bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# docs/dev/releasing.md limits a CHANGELOG entry to 400 bytes (a **Breaking:**
# entry keeps its migration step even if longer). Checked where entries are
# being written: `## [Unreleased]`, or the newest released section when
# Unreleased is empty, as it is in a release pull request. Older sections are
# history and are left alone.

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT" || exit 1

# shellcheck source=tests/lib/shell_e2e.sh
. "$ROOT/tests/lib/shell_e2e.sh"

LIMIT=400

# over_limit FILE: `line: bytes` for each entry over the limit in the section
# being written. An entry is a `- ` line plus its indented continuation lines.
over_limit() {
    LC_ALL=C awk -v limit="$LIMIT" '
        function flush() {
            if (entry != "") {
                entries++
                if (length(entry) > limit && entry !~ /^- \*\*Breaking:\*\*/) {
                    print start ": " length(entry)
                }
            }
            entry = ""
        }
        /^## \[/ {
            flush()
            sections++
            # Past Unreleased: stop unless it held no entry.
            if (sections > 2 || (sections == 2 && entries > 0)) { exit }
            next
        }
        sections == 0 { next }
        /^- / { flush(); entry = $0; start = NR; next }
        /^  / && entry != "" { entry = entry "\n" $0; next }
        { flush() }
        END { flush() }
    ' "$1"
}

long="$(over_limit CHANGELOG.md)"
if [[ -z "$long" ]]; then
    pass "CHANGELOG.md: every entry being written is at most $LIMIT bytes"
else
    while IFS= read -r hit; do
        fail "CHANGELOG.md:${hit%%:*} is${hit#*:} bytes (limit $LIMIT; see docs/dev/releasing.md)"
    done <<<"$long"
fi

# The check itself: what it flags and what it leaves alone.
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
filler="$(printf 'x%.0s' $(seq 1 "$LIMIT"))"

expect() {
    local label="$1" want="$2" got
    got="$(over_limit "$tmp/CHANGELOG.md" | tr '\n' ' ')"
    if [[ "${got% }" == "$want" ]]; then pass "$label"; else fail "$label: expected '$want', got '${got% }'"; fi
}

printf '%s\n' '# Changelog' '' '## [Unreleased]' '' '### Fixed' "- $filler" '- short' \
    "- **Breaking:** $filler" '' '## [1.0.0] - 2026-01-01' '' "- $filler" >"$tmp/CHANGELOG.md"
expect "an Unreleased entry over the limit is flagged; Breaking and released ones are not" "6: $((LIMIT + 2))"

printf '%s\n' '# Changelog' '' '## [Unreleased]' '' '## [1.1.0] - YYYY-MM-DD' '' "- $filler" \
    '' '## [1.0.0] - 2026-01-01' '' "- $filler" >"$tmp/CHANGELOG.md"
expect "with Unreleased empty, the newest section is checked and older ones are not" "7: $((LIMIT + 2))"

half="$(printf 'x%.0s' $(seq 1 $((LIMIT / 2))))"
printf '%s\n' '## [Unreleased]' "- $half" "  $half" '- short' >"$tmp/CHANGELOG.md"
expect "an entry's continuation lines count toward its length" "2: $((LIMIT + 5))"

test_finish "CHANGELOG entries being written stay within $LIMIT bytes"
