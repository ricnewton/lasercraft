#!/usr/bin/env bash
# Fuzz every target for a fixed time. Corpora live in fuzz/corpus/<target>
# (kept between nightly runs by the Actions cache) and are seeded from the
# repository fixtures and fuzz/seeds. Crashes are written to
# fuzz/artifacts/<target>; the script fails if any target fails.
# Usage: fuzz/run.sh [seconds-per-target] [target...]
# Needs a nightly toolchain and cargo-fuzz (cargo install cargo-fuzz).
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."
seconds=${1:-60}
shift || true
targets=("$@")
[ ${#targets[@]} -gt 0 ] || targets=(svg_import project_load envelope_decode upload_protocol mcp_line)

seed() {
    local target=$1
    shift
    mkdir -p "fuzz/corpus/$target"
    if [ -d "fuzz/seeds/$target" ]; then
        cp -n fuzz/seeds/"$target"/* "fuzz/corpus/$target/"
    fi
    [ $# -gt 0 ] || return 0
    local file
    while IFS= read -r -d '' file; do
        cp -n "$file" "fuzz/corpus/$target/$(sha256sum "$file" | cut -c1-16)"
    done < <(find "$@" -type f -print0)
}
seed svg_import tests examples -name '*.svg' -size -256k
seed project_load tests examples \( -name '*.lcraft' -o -name '*.lasercraft' -o -name 'initial-document.json' \) -size -512k
seed envelope_decode
seed upload_protocol
seed mcp_line

toolchain=${FUZZ_TOOLCHAIN:-nightly}
# Prebuilt cargo-fuzz binaries are musl builds and default to a musl target,
# where the address sanitizer cannot link; build for the toolchain's host.
host=$(rustc "+$toolchain" -vV | sed -n 's/^host: //p')
cargo "+$toolchain" fuzz build --release --debug-assertions --target "$host"
failed=()
for target in "${targets[@]}"; do
    echo "== $target (${seconds}s)"
    mkdir -p "fuzz/artifacts/$target"
    if ! cargo "+$toolchain" fuzz run --release --debug-assertions --target "$host" "$target" "fuzz/corpus/$target" -- \
        -max_total_time="$seconds" -timeout=25 -rss_limit_mb=2048 -print_final_stats=1; then
        failed+=("$target")
    fi
done
if [ ${#failed[@]} -gt 0 ]; then
    echo "Fuzz targets failed: ${failed[*]} (inputs in fuzz/artifacts/)" >&2
    exit 1
fi
