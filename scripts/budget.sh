#!/usr/bin/env bash
# Checks a build-time or size budget and reports it in the CI job summary.
# Budgets are listed in AGENTS.md ("Build budgets").
#
#   scripts/budget.sh time <name> <max-seconds> -- <command...>
#       Runs the command; warns when it takes longer than the budget.
#   scripts/budget.sh since <name> <max-seconds> <start-epoch-seconds>
#       Warns when more time has passed since the start than the budget.
#   scripts/budget.sh size <name> <max-MB> <file>
#       Fails when the file is larger than the budget.
#
# Time budgets warn rather than fail, because shared runners are noisy.
set -euo pipefail

kind=$1 name=$2 max=$3
shift 3

report() { # value unit status
  echo "$name: $1 $2 (budget $max $2) $3"
  if [ -n "${GITHUB_STEP_SUMMARY:-}" ]; then
    grep -q '^| Budget |' "$GITHUB_STEP_SUMMARY" 2>/dev/null ||
      printf '| Budget | Actual | Limit | |\n| --- | --- | --- | --- |\n' >>"$GITHUB_STEP_SUMMARY"
    echo "| $name | $1 $2 | $max $2 | $3 |" >>"$GITHUB_STEP_SUMMARY"
  fi
}

case $kind in
time | since)
  if [ "$kind" = time ]; then
    [ "${1:-}" = -- ] && shift
    start=$(date +%s)
    "$@"
  else
    start=$1
  fi
  took=$(($(date +%s) - start))
  if [ "$took" -gt "$max" ]; then
    report "$took" s "over"
    echo "::warning title=Build budget::$name took ${took}s, budget ${max}s"
  else
    report "$took" s "ok"
  fi
  ;;
size)
  bytes=$(stat -c %s "$1")
  mb=$(((bytes + 999999) / 1000000))
  if [ "$mb" -gt "$max" ]; then
    report "$mb" MB "over"
    echo "::error title=Build budget::$name is ${mb} MB, budget ${max} MB"
    exit 1
  fi
  report "$mb" MB "ok"
  ;;
*)
  echo "unknown budget kind: $kind" >&2
  exit 2
  ;;
esac
