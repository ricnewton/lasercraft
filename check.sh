#!/usr/bin/env bash
# The full local gate: fmt, strict Clippy and every test.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")"
cargo nextest --version >/dev/null 2>&1 || {
    echo "check.sh needs cargo-nextest: cargo install --locked cargo-nextest" >&2
    exit 1
}
cargo fmt --all -- --check
cargo clippy --workspace --locked --all-targets --all-features -- -D warnings
# Layering (#45): the engine library, CLI and MCP build without GPUI.
cargo check -p lasercraft --locked --lib --bins --no-default-features
# Every test in its own process and private network: fully parallel.
CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUNNER="$PWD/scripts/netns-runner.sh" \
    scripts/isolated.sh cargo nextest run --workspace --locked --all-features
