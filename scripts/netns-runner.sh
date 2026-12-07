#!/usr/bin/env bash
# Cargo target runner: start each test process in its own user and network
# namespace with only loopback up. Tests that bind the fixed device port
# (28900) or discovery ports then never collide, so nextest can run them all
# in parallel. CI sets CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUNNER to this.
exec unshare --user --map-root-user --net bash -c 'ip link set lo up && exec "$@"' netns "$@"
