#!/usr/bin/env bash
# tests/bash/script_scan_late_pid.test.bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# The require_files scan of gpy-agent/src/prompt/g_runner.bash reads the PID
# of its child, then the records, each against its own time limit. A child
# scheduled late on a loaded host prints its PID after the first read gave
# up: the PID line must not become part of the first record, which would hide
# that segment.

# shellcheck disable=SC2016  # the child shell expands its own program

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
# shellcheck source=tests/lib/shell_e2e.sh
. "$ROOT/tests/lib/shell_e2e.sh"

((BASH_VERSINFO[0] >= 4)) || test_skip "Bash 3.2 reads no PID"
RUNNER="$ROOT/gpy-agent/src/prompt/g_runner.bash"

T="$(mktemp -d "${TMPDIR:-/tmp}/gpy-g-scan.XXXXXX")"
trap 'rm -rf "$T"' EXIT
touch "$T/wanted.txt"

# scan DELAY: two segments, one hit and one miss; the child prints its PID
# DELAY seconds late, against reads of 1 s each.
scan() {
    (cd "$T" && "$BASH" --noprofile --norc -c '
        delay=$2
        printf() {
            [[ $1 == "%s\\n" ]] && /bin/sleep "$delay"
            builtin printf "$@"
        }
        source "$1"
        __gpy_g_scan_t=1
        __gpy_g_scan first 1 0 0 wanted.txt second 1 0 0 absent.txt
    ' gpy "$RUNNER" "$1") | tr '\036\037' ';='
}

want="first=hit;second=miss;"
check "a prompt child: both records" "$want" "$(scan 0)"
check "a PID after its read gave up: the same records" "$want" "$(scan 1.3)"
check "a child later than both reads: both time out" "first=timeout;second=timeout;" "$(scan 2.5)"

test_finish "a scan child whose PID comes late"
