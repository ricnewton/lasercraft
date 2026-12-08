#!/usr/bin/env bash
# Install the system packages needed to build, test and run Lasercraft on
# Ubuntu 26.04 or 24.04 (or Debian 13). Rust itself comes from rustup; the
# toolchain is pinned in rust-toolchain.toml and installs on first cargo use.
set -euo pipefail
sudo=""
[ "$(id -u)" -eq 0 ] || sudo=sudo
packages=(
    # Build
    build-essential pkg-config
    libxkbcommon-dev libxkbcommon-x11-0 libxcb1-dev libfontconfig-dev
    libfreetype-dev libwayland-dev libvulkan1
    # The `camera` feature's V4L2 bindings (bindgen)
    libclang-dev
    # Isolated tests (scripts/isolated.sh, ./check.sh)
    util-linux iproute2
    # File dialogs
    xdg-desktop-portal xdg-desktop-portal-gtk
    # Headless native journeys (Xvfb display with a software Vulkan driver)
    xvfb xdotool mesa-vulkan-drivers
)
$sudo apt-get update
$sudo env DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends "${packages[@]}"
if ! command -v rustup >/dev/null; then
    echo "Install rustup from https://rustup.rs, then run this script again." >&2
    exit 1
fi
# ./check.sh runs every test in its own process with cargo-nextest.
cargo nextest --version >/dev/null 2>&1 || cargo install --locked cargo-nextest
