# Development and verification tools

`lasercraft-verification` is a non-published Cargo workspace package. It owns
the private native runner, UI journeys, independent protocol checks, fixture
generators, diagnostics and qualification programs.
User-facing example projects live separately in [`examples/`](../examples/README.md).

```sh
cargo build -p lasercraft-verification --bins
cargo run -p lasercraft-verification --bin generate_examples -- --check
# Run another tool with its documented arguments:
cargo run -p lasercraft-verification --bin <tool> -- <arguments>
```

Binaries are built under `target/debug/<tool>` (or `target/release/<tool>`), not
`target/debug/examples/`. Run from any directory using `--manifest-path` when
needed. `src/support/` contains private-profile/evidence helpers shared by the
qualification programs. This package uses the application library; it does not
replace or share protocol implementations with the independent simulator.

## Layout

| Directory | Responsibility |
| --- | --- |
| `src/runner/` | `native-runner`: isolated display/network, process ownership, receipts and cleanup. |
| `src/journeys/` | The nightly native smoke journeys (portal file choosers, X11 pointer, restart with discovery). |
| `src/checks/` | Independent archive/toolpath checks and controller/adapter workflows. |
| `src/fixtures/` | Fixture hosts and sample-project generators. |
| `src/materials/` | Catalogue inspection, acquisition and cache checks. |
| `src/qualification/` | Legacy, explicitly configured device qualification tools. |
| `src/studio/` | Isolated reference-VM tooling. |
| `src/support/` | Shared observers, models, codecs and private-profile helpers. |
| `tests/` | Executable integration tests and runner lifecycle checks. |

The explicit binary list in `Cargo.toml` keeps executable names stable while
sources are grouped by responsibility. The runner is now named `native-runner`;
the former `lasercraft-xtask` package and executable are removed.
See [native-runner instructions](NATIVE-RUNNER.md) for the smoke journeys.

## Utility tools

| Group | Binaries | Purpose |
| --- | --- | --- |
| Examples | `generate_examples` | Generate and check the example projects in `examples/`. |
| Fixtures | `hexagon-bubbles-fixture` | Generate and check the hexagon bubbles test projects in `tests/fixtures/projects/`. |
| Simulator integration | `simulator_marking_server`, `simulator_workflow` | Fixture host for lab scripts; bounded processing/adapter lifecycle runner. |
| Geometry fixtures | `native_canonical_fixture`, `inspect_frame_plan` | Generate canonical geometry evidence; inspect a prepared framing plan offline. |
| Materials utilities | `browse_materials`, `download_materials`, `material_startup_check` | Inspect/download the public catalogue; verify initial acquisition and cached restart. These explicitly use network access when run. |
| Legacy device qualification | `identity_qualification`, `parity_identity_qualification`, `guest_connection_qualification`, `retained_connection_qualification`, `runtime_qualification`, `accessory_settings_qualification`, `placement_reads_qualification`, `attended_frame_qualification` | Retained tools for earlier device-protocol research. The hardware qualification work is paused; moving these files does not authorize new device trials. |

Each program's source header and argument validation describe its inputs. Legacy
tools require explicit private profiles and retain their existing guards. Normal
builds/tests do not supply owner profiles or execute physical-device trials.

## Checks and ownership

The root [`check.sh`](../check.sh) builds workspace binaries, tests all targets in
an isolated loopback-only namespace and runs strict Clippy. This includes the
qualification unit tests (synthetic local peers), the framing CLI integration
test and deterministic sample-project validation. Use that isolation for tests;
never use the owner's network/display as a test fallback.

`lab/` retains Python orchestration and research scripts. All Rust verification
executables now belong to this package; there are no compatibility wrappers or
duplicate programs under `examples/` or a separate `xtask/` package. Historical
receipts in the evidence archive ([index](../docs/evidence-index.md)) keep the original paths and hashes they
recorded; they are not current execution instructions.
