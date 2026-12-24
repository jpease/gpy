#!/usr/bin/env bash
# Release CLI bytes and Cachegrind instructions; deterministic maxima have no headroom.
set -euo pipefail
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
# shellcheck source=scripts/lib/bench-common.sh
. "$SCRIPT_DIR/lib/bench-common.sh"
ci=false
binary=""
while (($#)); do
  case "$1" in
    --ci) ci=true; shift ;;
    --binary) [[ $# -ge 2 ]] || bench_die '--binary requires a path'; binary="$2"; shift 2 ;;
    *) bench_die "Unknown argument: $1 (usage: $0 [--ci] [--binary PATH])" ;;
  esac
done
bench_load_budgets SIZE_MAX=.budgets.prompt_binary_size.max_bytes INSTRUCTIONS_MAX=.budgets.prompt_instructions.max_instructions
if [[ -z "$binary" ]]; then
  (cd "$PROJECT_ROOT/gpy-agent" && cargo build --release --locked --bin gpy)
  binary="$(bench_target_dir "$PROJECT_ROOT/gpy-agent")/release/gpy"
fi
[[ -x "$binary" ]] || bench_die "Not an executable: $binary"
binary="$(cd "$(dirname "$binary")" && pwd)/$(basename "$binary")"
size="$(wc -c <"$binary" | tr -d '[:space:]')"
failed=0
hard_failed=0
rows=('| Metric | Measured | Hard maximum | Status |' '|---|---:|---:|---|')
check() {
  local label="$1" measured="$2" maximum="$3" status=pass
  if ! awk -v m="$measured" -v b="$maximum" 'BEGIN {exit !(m <= b)}'; then
    status='over budget'
    failed=1
  fi
  rows+=("| $label | $measured | $maximum | $status |")
}
check 'Release binary bytes' "$size" "$SIZE_MAX"
if ! command -v valgrind >/dev/null 2>&1; then
  if [[ "$(uname -s)" == Linux && "$ci" == true ]]; then
    bench_fail 'valgrind is required on Linux in --ci mode'
    failed=1
  else
    bench_warn 'Skipping instruction count: valgrind is not installed'
  fi
  rows+=("| Prompt instructions | skipped (missing valgrind) | $INSTRUCTIONS_MAX | skipped |")
else
  sandbox="$(mktemp -d /tmp/gpy-footprint.XXXXXXXX)"
  trap 'rm -rf "$sandbox"' EXIT
  mkdir -p "$sandbox"/{home,config,cache,data,state,run,tmp,work}
  # No inherited environment or repository; setup installs the bundled plugins.
  clean=(env -i "HOME=$sandbox/home" "XDG_CONFIG_HOME=$sandbox/config"
    "XDG_CACHE_HOME=$sandbox/cache" "XDG_DATA_HOME=$sandbox/data"
    "XDG_STATE_HOME=$sandbox/state" "XDG_RUNTIME_DIR=$sandbox/run"
    "TMPDIR=$sandbox/tmp" PATH=/usr/bin:/bin LANG=C.UTF-8 USER=footprint
    GPY_AGENT_ENABLED=0)
  cd "$sandbox/work"
  "${clean[@]}" "$binary" setup --shell bash --non-interactive --from "$PROJECT_ROOT" >/dev/null
  minimum=0 maximum=0
  for run in 1 2 3; do
    "${clean[@]}" valgrind --tool=cachegrind --cache-sim=no --branch-sim=no \
      --cachegrind-out-file="$sandbox/count-$run" --log-file="$sandbox/log-$run" \
      "$binary" prompt bash --status 0 --pid 1 >"$sandbox/prompt-$run"
    [[ -s "$sandbox/prompt-$run" ]] || bench_die 'Prompt produced no output'
    count="$(awk '/^events:/ {if (NF != 2 || $2 != "Ir") exit 1; events++} /^summary:/ {if (NF != 2 || $2 !~ /^[0-9]+$/) exit 1; value=$2; summaries++} END {if (events != 1 || summaries != 1 || value <= 0) exit 1; print value}' "$sandbox/count-$run")" || bench_die 'Invalid Cachegrind instruction summary'
    if ((minimum == 0 || count < minimum)); then minimum="$count"; fi
    if ((count > maximum)); then maximum="$count"; fi
  done
  spread="$(awk -v lo="$minimum" -v hi="$maximum" 'BEGIN {printf "%.4f", 100 * (hi - lo) / lo}')"
  bench_info "Instruction spread: $minimum..$maximum ($spread%; allowed 2%)"
  if ! awk -v lo="$minimum" -v hi="$maximum" 'BEGIN {exit !(hi <= lo * 1.02)}'; then
    bench_fail 'Instruction samples disagree by more than 2%'
    hard_failed=1
  fi
  check 'Prompt instructions (minimum of 3)' "$minimum" "$INSTRUCTIONS_MAX"
fi
printf '%s\n' "${rows[@]}"
if [[ -n "${GITHUB_STEP_SUMMARY:-}" ]]; then
  printf '%s\n' '### Prompt footprint' '' "${rows[@]}" >>"$GITHUB_STEP_SUMMARY"
fi
if ((hard_failed)); then exit 1; fi
if ((failed)); then
  if [[ "$ci" == true ]]; then exit 1; fi
  bench_warn 'Footprint check failed (report mode only)'
fi
