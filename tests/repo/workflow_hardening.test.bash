#!/usr/bin/env bash
# tests/repo/workflow_hardening.test.bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# The hardening of .github/ cannot regress silently.
#   (a) every non-local `uses:` is pinned to a full commit SHA plus `# vX.Y.Z`
#   (b) every workflow declares top-level `permissions:` with no write grant
#   (c) only release.yml's create-release job and rerun-unacquired.yml's rerun
#       job hold write grants, and the latter only `actions: write`
#   (d) every actions/checkout sets `persist-credentials: false`
#   (e) no `run:` script interpolates `${{ github.event.* }}` (pass it via env)
#   (f) dependabot.yml covers github-actions weekly and no cargo ecosystem
#   (g) nothing downloads a script and pipes it into a shell
#   (h) a `workflow_run` workflow checks out the default branch only

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT" || exit 1

# shellcheck source=tests/lib/shell_e2e.sh
. "$ROOT/tests/lib/shell_e2e.sh"

require_yq

shopt -s nullglob
workflows=(.github/workflows/*.yml)
actions=(.github/actions/*/action.yml)
if [[ ${#workflows[@]} -eq 0 ]]; then
    fail "no workflows found under .github/workflows"
fi

# Every step of a workflow or composite action, as one yq expression.
STEPS='(.jobs[].steps[]?, .runs.steps[]?)'
# Every string that contains "write" under a `permissions:` key.
WRITES='[.. | select(tag == "!!map" and has("permissions")) | .permissions | .. | select(tag == "!!str" and test("write"))] | length'

echo "--- (a) every uses: is a full commit SHA with a version comment ---"
for wf in "${workflows[@]}" "${actions[@]}"; do
    while IFS= read -r ref; do
        [[ -n "$ref" ]] || continue
        case "$ref" in ./*) continue ;; esac
        if [[ "$ref" =~ ^[A-Za-z0-9._-]+/[A-Za-z0-9._/-]+@[0-9a-f]{40}\ \#\ v[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
            pass "$wf: pinned: ${ref%% *}"
        else
            fail "$wf: not pinned to <sha> # vX.Y.Z: $ref"
        fi
    done < <(yq '.. | select(tag == "!!map" and has("uses")) | .uses + " # " + (.uses | line_comment)' "$wf" | sed -E 's/ +$//')
done

echo "--- (b) top-level permissions are declared and read-only ---"
for wf in "${workflows[@]}"; do
    if [[ "$(yq 'has("permissions")' "$wf")" != true ]]; then
        fail "$wf declares no top-level permissions:"
        continue
    fi
    top_writes="$(yq '[.permissions | .. | select(tag == "!!str" and test("write"))] | length' "$wf")"
    if [[ "$top_writes" -ne 0 ]]; then
        fail "$wf grants write at the top level"
    else
        pass "$wf: top-level permissions declared, no write"
    fi
done

echo "--- (c) write grants exist only in the two jobs allowed them ---"
RERUN=".github/workflows/rerun-unacquired.yml"
for wf in "${workflows[@]}"; do
    writes="$(yq "$WRITES" "$wf")"
    case "$wf" in
    .github/workflows/release.yml) job=create-release ;;
    "$RERUN") job=rerun ;;
    *) job="" ;;
    esac
    if [[ -n "$job" ]]; then
        inblock="$(yq ".jobs.\"$job\" | $WRITES" "$wf")"
        if [[ "$writes" -eq "$inblock" && "$inblock" -gt 0 ]]; then
            pass "$wf: all $writes write grants sit in $job"
        else
            fail "$wf: write grants outside $job ($writes total, $inblock inside)"
        fi
    elif [[ "$writes" -ne 0 ]]; then
        fail "$wf: unexpected write permission"
    else
        pass "$wf: no write permissions"
    fi
done
if [[ ! -f "$RERUN" ]]; then
    fail "$RERUN is missing"
else
    grants="$(yq '.jobs.rerun.permissions | to_entries | map(select(.value == "write") | .key) | join(",")' "$RERUN")"
    if [[ "$grants" == actions ]]; then
        pass "$RERUN: rerun may write actions only"
    else
        fail "$RERUN: rerun must hold exactly actions: write, has write on [$grants]"
    fi
fi

echo "--- (d) checkout never persists credentials ---"
for wf in "${workflows[@]}"; do
    total="$(yq "[$STEPS | select(has(\"uses\")) | select(.uses | test(\"^actions/checkout@\"))] | length" "$wf")"
    safe="$(yq "[$STEPS | select(has(\"uses\")) | select(.uses | test(\"^actions/checkout@\")) | select(.with.\"persist-credentials\" == false)] | length" "$wf")"
    if [[ "$total" -eq "$safe" ]]; then
        pass "$wf: $total checkout(s), all persist-credentials: false"
    else
        fail "$wf: $total checkout(s) but $safe persist-credentials: false"
    fi
done

echo "--- (e) no github.event.* inside run: scripts ---"
for wf in "${workflows[@]}" "${actions[@]}"; do
    hits="$(yq "$STEPS | select(has(\"run\")) | .run" "$wf" | grep -nE '\$\{\{[^}]*github\.event\.')"
    if [[ -n "$hits" ]]; then
        fail "$wf interpolates github.event.* into a run: script: $hits"
    else
        pass "$wf: no github.event.* in run: scripts"
    fi
done

echo "--- (f) dependabot covers github-actions weekly, not cargo ---"
dep=".github/dependabot.yml"
if [[ ! -f "$dep" ]]; then
    fail "$dep is missing"
else
    ecosystems="$(yq '.updates[]."package-ecosystem"' "$dep")"
    if grep -qxF github-actions <<<"$ecosystems"; then pass "$dep: github-actions"; else fail "$dep lacks github-actions"; fi
    if yq '.updates[].schedule.interval' "$dep" | grep -qxF weekly; then pass "$dep: weekly"; else fail "$dep lacks a weekly interval"; fi
    if grep -qxF cargo <<<"$ecosystems"; then
        fail "$dep configures cargo version updates"
    else
        pass "$dep: no cargo ecosystem"
    fi
fi

echo "--- (g) no download piped into a shell ---"
for wf in "${workflows[@]}" "${actions[@]}"; do
    # Join backslash-continued lines so a split `curl ... \ | sh` is caught.
    hits="$(yq "$STEPS | select(has(\"run\")) | .run" "$wf" | perl -0pe 's/\\\n//g' |
        grep -E '(curl|wget)[^|]*\|[[:space:]]*(sudo[[:space:]]+)?(env[[:space:]]+[^|]*)?(ba|z|da|k)?sh\b')"
    if [[ -n "$hits" ]]; then
        fail "$wf pipes a download into a shell: $hits"
    else
        pass "$wf: no curl/wget piped into a shell"
    fi
done

echo "--- (h) workflow_run workflows run default-branch code ---"
# A workflow_run job holds the repository's trust, so it must not check out the
# commit that triggered it. Without `ref` or `repository`, checkout takes the
# default branch.
triggered=0
for wf in "${workflows[@]}"; do
    [[ "$(yq '.on | has("workflow_run")' "$wf")" == true ]] || continue
    triggered=$((triggered + 1))
    chosen="$(yq "[$STEPS | select(has(\"uses\")) | select(.uses | test(\"^actions/checkout@\")) | select((.with | has(\"ref\")) or (.with | has(\"repository\")))] | length" "$wf")"
    if [[ "$chosen" == 0 ]]; then
        pass "$wf: checks out the default branch"
    else
        fail "$wf: a checkout names a ref or repository"
    fi
done
[[ "$triggered" -gt 0 ]] || fail "found no workflow_run workflow to check"

test_finish "workflows keep their hardening"
