#!/usr/bin/env bash
# Run a command without access to the owner's HOME, display, session bus or
# network. Tests that bind fixed discovery ports rely on the private network
# namespace. Usage: scripts/isolated.sh cargo test --workspace
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."
command -v unshare >/dev/null || { echo "isolated.sh needs unshare (util-linux)" >&2; exit 1; }
command -v ip >/dev/null || { echo "isolated.sh needs ip (iproute2)" >&2; exit 1; }
mkdir -p target/isolated
run_root=$(mktemp -d "$PWD/target/isolated/run-XXXXXX")
# Session sockets live under XDG_RUNTIME_DIR; keep the path short enough for
# the 108-byte sun_path limit.
run_runtime=$(mktemp -d "$PWD/.rtXXXXXX")
if (( ${#run_runtime} + 64 > 107 )); then
    # Deep checkouts (CI runners) need a short socket directory elsewhere.
    rmdir -- "$run_runtime"
    run_runtime=$(mktemp -d /tmp/lc-rt.XXXXXX)
fi
chmod 700 "$run_runtime"
cleanup() {
    result=$?
    rm -rf -- "$run_runtime"
    if [ "$result" -eq 0 ]; then
        rm -rf -- "$run_root"
    else
        echo "Isolated run failed; private files kept at $run_root" >&2
    fi
}
trap cleanup EXIT
mkdir -p "$run_root"/{home,tmp,config,data,cache}
env -u DISPLAY -u WAYLAND_DISPLAY -u DBUS_SESSION_BUS_ADDRESS \
    HOME="$run_root/home" TMPDIR="$run_root/tmp" \
    XDG_CONFIG_HOME="$run_root/config" XDG_DATA_HOME="$run_root/data" \
    XDG_CACHE_HOME="$run_root/cache" XDG_RUNTIME_DIR="$run_runtime" \
    CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}" RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}" \
    unshare --user --map-root-user --net bash -c \
    'set -e; ip link set lo up; exec "$@"' isolated "$@"
