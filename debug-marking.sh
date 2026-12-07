#!/usr/bin/env bash
# Attended diagnostic launch. Does not issue device commands or automate input.
set -euo pipefail
project_root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
cd -- "$project_root"
command -v gdb >/dev/null
umask 077
mkdir -p target/marking-debug
run_dir=$(mktemp -d "$project_root/target/marking-debug/run-XXXXXXXX")
cargo build --locked --bin lasercraft
cp target/debug/lasercraft "$run_dir/lasercraft"
git rev-parse HEAD > "$run_dir/revision.txt"
git diff -- src > "$run_dir/source.diff"
sha256sum "$run_dir/lasercraft" > "$run_dir/binary.sha256"
printf 'Debug evidence: %s\n' "$run_dir"
export LASERCRAFT_DEVICE_TRACE=1
export RUST_BACKTRACE=1
gdb --batch -x scripts/debug/marking.gdb --args "$run_dir/lasercraft" "$@" 2>&1 | tee "$run_dir/console.log"
