#!/usr/bin/env bash
set -euo pipefail

# Rust micro-benchmark budgets.
# Usage: ./scripts/bench.sh --ci  (cargo bench, enforcing benchmarks/perf-budgets.json)
#
# PERF_BUDGETS_FILE overrides the budget file. A missing jq, file or budget key
# exits 2 before anything is benchmarked.

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
AGENT_DIR="$PROJECT_ROOT/gpy-agent"
# shellcheck source=scripts/lib/bench-common.sh
. "$SCRIPT_DIR/lib/bench-common.sh"

# The budgeted benchmarks, "ID BUDGET_VAR LABEL", in the order they are checked.
# This is what cargo bench is filtered to and what is checked afterwards, so
# every ID is a full Criterion ID. A BUDGET_VAR of "ratio" bounds the benchmark
# against lang_detect_5k instead of an absolute budget.
BUDGETED=(
  "ipc_roundtrip BUDGET_IPC_RTT IPC Roundtrip"
  "git_status_cold BUDGET_GIT_COLD Git Status (cold)"
  "cache_write_new_entry BUDGET_CACHE_WRITE Cache Write"
  "cache_read_hit BUDGET_CACHE_READ Cache Read"
  # Cold-start canaries (gpy-agent/benches/agent_startup_bench.rs).
  "config_load_from_file BUDGET_CONFIG_LOAD Config Load"
  "theme_manager_load BUDGET_THEME_LOAD Theme Manager Load"
  "version_command_spawn BUDGET_VERSION_SPAWN Version Command Spawn"
  # 5k-file corpus (gpy-agent/benches/language_bench.rs).
  "lang_detect_5k BUDGET_LANG_DETECT Language Detection (5k-file corpus)"
  # The bounded path the agent calls must cost one walk, not two (#1325).
  "lang_bounded_5k ratio Bounded Language Detection (5k-file corpus)"
)

# check_budget OUTPUT BENCH_NAME BUDGET_NS METRIC_NAME
check_budget() {
  local output="$1"
  local bench_name="$2"
  local budget_ns="$3"
  local metric_name="$4"

  echo "--- Checking budget for: $metric_name ---"

  local result_line
  result_line=$(echo "$output" | grep "^$bench_name " | grep "time:" | head -n 1 || true)

  if [ -z "$result_line" ]; then
    echo "Warning: Could not find result for benchmark '$bench_name'."
    echo "Available benchmarks:"
    echo "$output" | grep -E "^test result:" || echo "No benchmark results found"
    return 1
  fi

  # "[low unit mid unit high unit]" -> mid and unit
  local time_and_unit time_val_float time_unit
  time_and_unit=$(echo "$result_line" | awk -F'time: *' '{print $2}' | awk -F'[][]' '{print $2}' | awk '{print $3, $4}')
  time_val_float=$(echo "$time_and_unit" | awk '{print $1}')
  time_unit=$(echo "$time_and_unit" | awk '{print $2}')

  local measured_ns
  if ! measured_ns=$(bench_to_ns "$time_val_float" "$time_unit"); then
    echo "Error: Unknown time unit '$time_unit' for metric '$metric_name'."; return 1
  fi

  local tolerance_multiplier=$((100 + TOLERANCE_PCT))
  local budget_with_tolerance=$((budget_ns * tolerance_multiplier / 100))

  echo "  - Budget: ${budget_ns} ns (~$((budget_ns / 1000000)) ms)"
  echo "  - Measured: ${measured_ns} ns (~$((measured_ns / 1000000)) ms)"
  echo "  - Budget with ${TOLERANCE_PCT}% tolerance: ${budget_with_tolerance} ns (~$((budget_with_tolerance / 1000000)) ms)"

  if [ "$measured_ns" -gt "$budget_with_tolerance" ]; then
    echo "Error: Performance budget for '$metric_name' exceeded!"
    return 1
  else
    echo "OK: '$metric_name' is within budget."
    return 0
  fi
}

# check_ratio OUTPUT BENCH_NAME BASE_NAME MAX_PERCENT METRIC_NAME
#
# BENCH_NAME's mean time must stay within MAX_PERCENT of BASE_NAME's, in the
# same run. A machine-independent guard for a path that must cost one walk
# where an absolute budget would have to be loose enough for a slow runner.
check_ratio() {
  local output="$1" bench_name="$2" base_name="$3" max_percent="$4" metric_name="$5"
  local name line tv tu ns bench_ns="" base_ns=""

  echo "--- Checking ratio for: $metric_name ---"
  for name in "$bench_name" "$base_name"; do
    line=$(echo "$output" | grep "^$name " | grep "time:" | head -n 1 || true)
    if [ -z "$line" ]; then
      echo "Warning: Could not find result for benchmark '$name'."; return 1
    fi
    # "[low unit mid unit high unit]" -> mid and unit
    tv=$(echo "$line" | awk -F'time: *' '{print $2}' | awk -F'[][]' '{print $2}' | awk '{print $3}')
    tu=$(echo "$line" | awk -F'time: *' '{print $2}' | awk -F'[][]' '{print $2}' | awk '{print $4}')
    ns=$(bench_to_ns "$tv" "$tu") || { echo "Error: Unknown time unit '$tu' for '$name'."; return 1; }
    if [ "$name" = "$bench_name" ]; then bench_ns=$ns; else base_ns=$ns; fi
  done

  local limit_ns=$((base_ns * max_percent / 100))
  echo "  - $bench_name: ${bench_ns} ns; $base_name: ${base_ns} ns; limit ${max_percent}%: ${limit_ns} ns"
  if [ "$bench_ns" -gt "$limit_ns" ]; then
    echo "Error: '$metric_name' exceeds ${max_percent}% of '$base_name'!"
    return 1
  fi
  echo "OK: '$metric_name' is within ${max_percent}% of '$base_name'."
}

if [[ " $* " == *" --ci "* ]]; then
  echo "--- Running benchmarks in CI mode ---"

  bench_load_budgets \
    BUDGET_IPC_RTT=.budgets.ipc_latency.max_ms*1000000 \
    BUDGET_GIT_COLD=.budgets.git_status_cold.max_ms*1000000 \
    BUDGET_CACHE_WRITE=.budgets.cache_write.max_ms*1000000 \
    BUDGET_CACHE_READ=.budgets.cache_read.max_ms*1000000 \
    BUDGET_CONFIG_LOAD=.budgets.config_load.max_ms*1000000 \
    BUDGET_THEME_LOAD=.budgets.theme_manager_load.max_ms*1000000 \
    BUDGET_VERSION_SPAWN=.budgets.version_command_spawn.max_ms*1000000 \
    BUDGET_LANG_DETECT=.budgets.language_detection.max_ms*1000000 \
    BOUNDED_PERCENT=.budgets.language_detection_bounded.max_percent_of_unbounded \
    TOLERANCE_PCT=.regression_thresholds.measurement_variance_percent*1
  echo "Loaded performance budgets from $PERF_BUDGETS_FILE"

  PHASE_START=$SECONDS
  bench_build_release_agent "$AGENT_DIR"
  echo "Time: build $((SECONDS - PHASE_START))s"

  # FAILURES=$((…)), not ((FAILURES++)): the latter returns 1 when FAILURES is
  # 0, and set -e would end the run before the other budgets and the summary.
  FAILURES=0

  cd "$AGENT_DIR"
  # Budgets are read by benchmark ID, so an ID registered by two bench targets
  # would make the result depend on target order. Ask criterion what it
  # registers before measuring anything.
  PHASE_START=$SECONDS
  LIST_STATUS=0
  LIST_OUTPUT=$(cargo bench --quiet -- --list 2>/dev/null) || LIST_STATUS=$?
  if [[ $LIST_STATUS -ne 0 ]]; then
    echo "Error: cargo bench -- --list exited with status $LIST_STATUS"
    FAILURES=$((FAILURES + 1))
  else
    DUPLICATE_IDS=$(echo "$LIST_OUTPUT" | sed -n 's/: benchmark$//p' | sort | uniq -d | tr '\n' ' ')
    if [[ -n "$DUPLICATE_IDS" ]]; then
      echo "Error: benchmark id(s) registered by more than one bench target: ${DUPLICATE_IDS% }"
      FAILURES=$((FAILURES + 1))
    fi
  fi

  echo "Time: list $((SECONDS - PHASE_START))s"

  # Measure only what is budgeted: an anchored alternation of the IDs above.
  BENCH_IDS=("${BUDGETED[@]%% *}")
  BENCH_FILTER="^($(IFS='|'; echo "${BENCH_IDS[*]}"))\$"

  # A bench that fails to build or panics must fail --ci, even when the
  # benches that did run printed results within budget.
  BENCH_STATUS=0
  PHASE_START=$SECONDS
  BENCH_OUTPUT=$(cargo bench --quiet -- "$BENCH_FILTER" 2>&1) || BENCH_STATUS=$?
  echo "Time: measure $((SECONDS - PHASE_START))s"
  cd "$PROJECT_ROOT"

  echo -e "\n--- Benchmark Results ---"
  echo "$BENCH_OUTPUT"
  echo "-------------------------"

  if [[ $BENCH_STATUS -ne 0 ]]; then
    echo "Error: cargo bench exited with status $BENCH_STATUS"
    FAILURES=$((FAILURES + 1))
  fi

  for entry in "${BUDGETED[@]}"; do
    read -r bench_id budget_var label <<<"$entry"
    if [[ "$budget_var" == ratio ]]; then
      check_ratio "$BENCH_OUTPUT" "$bench_id" "lang_detect_5k" "$BOUNDED_PERCENT" "$label" || FAILURES=$((FAILURES + 1))
    else
      check_budget "$BENCH_OUTPUT" "$bench_id" "${!budget_var}" "$label" || FAILURES=$((FAILURES + 1))
    fi
  done

  if grep -q "budget exceeded" <<<"$BENCH_OUTPUT"; then
    echo "Error: Performance budget exceeded in benchmark output"
    FAILURES=$((FAILURES + 1))
  fi

  cat > "$PROJECT_ROOT/bench-results.json" << EOF
{
  "timestamp": "$(date -u +%Y-%m-%dT%H:%M:%SZ)",
  "mode": "ci",
  "budgets": {
    "ipc_latency_ns": $BUDGET_IPC_RTT,
    "git_status_ns": $BUDGET_GIT_COLD,
    "cache_write_ns": $BUDGET_CACHE_WRITE,
    "cache_read_ns": $BUDGET_CACHE_READ,
    "config_load_ns": $BUDGET_CONFIG_LOAD,
    "theme_manager_load_ns": $BUDGET_THEME_LOAD,
    "version_command_spawn_ns": $BUDGET_VERSION_SPAWN,
    "language_detection_ns": $BUDGET_LANG_DETECT
  },
  "measurement_tolerance_percent": $TOLERANCE_PCT,
  "failures": $FAILURES,
  "output": $(echo "$BENCH_OUTPUT" | jq -R -s .)
}
EOF

  echo -e "\nBenchmark summary written to bench-results.json"

  if [[ $FAILURES -gt 0 ]]; then
    echo -e "\nError: $FAILURES benchmark(s) exceeded performance budget"
    exit 1
  else
    echo -e "\nAll benchmarks are within budget"
    exit 0
  fi
fi

echo "Usage: ./scripts/bench.sh --ci" >&2
exit 2
