#!/bin/sh
# Run only after no other native run owns the simulator/display build lease.
# Usage: check-cancellation.sh RUNNER GUI SIMULATOR NEW_OUTPUT
set -eu
runner=$1
gui=$2
simulator=$3
output=$4

"$runner" --output "$output" --binary "$gui" --simulator "$simulator" \
  --driver "$(dirname "$0")/hold-driver.sh" --max-seconds 150 &
runner_pid=$!
trap 'kill -TERM "$runner_pid" 2>/dev/null || true; wait "$runner_pid" 2>/dev/null || true' EXIT

ready=0
for attempt in $(seq 1 900); do
  if [ -f "$output/state.json" ] && [ -f "$output/driver.log" ]; then
    ready=1
    break
  fi
  if ! kill -0 "$runner_pid" 2>/dev/null; then
    break
  fi
  sleep 0.1
done
if [ "$ready" -ne 1 ]; then
  echo "Runner did not reach the owned GUI/driver; inspect $output" >&2
  exit 1
fi

kill -TERM "$runner_pid"
if wait "$runner_pid"; then
  echo "Cancelled runner unexpectedly exited successfully" >&2
  exit 1
fi
trap - EXIT

jq -e '.status == "cancelled" and .cleanup.all_groups_absent == true and .cleanup.runtime_removed == true' \
  "$output/receipt.json" >/dev/null
echo "Cancellation cleanup passed: $output/receipt.json"
