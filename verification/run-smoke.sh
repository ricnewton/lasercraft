#!/usr/bin/env bash
# Nightly native smoke journeys: the real app and simulator on a private Xvfb
# display, driven with xdotool, for what in-process GPUI tests cannot reach
# (portal file choosers, real X11 pointer and modifiers, process restart with
# discovery). Evidence stays under target/native-e2e/runs.
set -euo pipefail
repo_root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$repo_root"
journeys=(file-dialogs canvas-selection restart-workspace)
cargo build --locked -p lasercraft --bin lasercraft -p lasercraft-simulator \
    --bin lasercraft-simulator -p lasercraft-verification --bin native-runner \
    "${journeys[@]/#/--bin=}"
target="${CARGO_TARGET_DIR:-$repo_root/target}/debug"
stamp="$(date -u +%Y%m%dT%H%M%SZ)"
pins="$repo_root/target/native-e2e/pins/$stamp"
mkdir -p "$pins"
for binary in lasercraft lasercraft-simulator "${journeys[@]}"; do
    # The runner copies at most 64 MiB per driver; debug info is not needed.
    strip --strip-debug -o "$pins/$binary" "$target/$binary"
done
# Mesa's software Vulkan driver; some releases add an architecture suffix.
vulkan="$(ls /usr/share/vulkan/icd.d/lvp_icd*.json | head -n 1)"
run() {
    local name="$1"
    shift
    printf 'Smoke journey %s\n' "$name"
    "$target/native-runner" --output "target/native-e2e/runs/$stamp-$name" \
        --binary "$pins/lasercraft" --simulator "$pins/lasercraft-simulator" \
        --driver "$pins/$name" --software-vulkan "$vulkan" --max-seconds 300 "$@"
}
run file-dialogs
run canvas-selection
run restart-workspace --discoverable-simulator --restart-between-stages
printf 'Smoke journeys passed. Evidence: target/native-e2e/runs/%s-*\n' "$stamp"
