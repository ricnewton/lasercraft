# Native smoke journeys and the private runner

Most GUI behaviour is tested in process: `src/ui_tests.rs` opens the real
`Studio` in a GPUI test window against the real engine and the in-memory
simulator, and runs in `cargo test` (see AGENTS.md). The native journeys here
cover only what that cannot reach: the desktop portal's file choosers, real X11
pointer and modifier input, and a real process restart with device discovery.
They run every night (`.github/workflows/nightly.yml`):

```sh
verification/run-smoke.sh
```

The script builds the app, the simulator, `native-runner` and the journeys,
copies debug-stripped binaries under `target/native-e2e/pins`, and runs each
journey once. Evidence (receipts, logs, screenshots) goes to a new
`target/native-e2e/runs/<time>-<journey>` directory; CI keeps it as a workflow
artefact.

| Journey | What it checks |
| --- | --- |
| `file-dialogs` | Ctrl+S and Ctrl+O open the GTK portal choosers with plain titles, start in XDG Documents and append `.lcraft` to a bare name. |
| `canvas-selection` | Real pointer drags and Ctrl/Shift/Alt clicks on the canvas: click-drag of an unselected path, contour drag near a handle, Ctrl toggle, enclosing selection in both directions, Shift-add, Escape cancelling a drag, Group, dragging a group by its gap, explicit corner resize and Undo. |
| `restart-workspace` | Opens two saved projects through the portal, closes the app, and checks that a fresh process restores both tabs unchanged and reconnects to the device found by normal discovery (`--discoverable-simulator --restart-between-stages`). |

Journeys find their fixture through the session's read-only API and the
window's pixels, never by OCR. Fixture projects are written by the current
engine at run time, so they always match the project format.

## Runner

`native-runner --output target/native-e2e/runs/NEW --binary APP --simulator SIM
[--driver JOURNEY]` starts a private user and network namespace with only
loopback, an Xvfb display (software Vulkan), a private D-Bus with
`xdg-desktop-portal` and `xdg-desktop-portal-gtk`, private HOME/XDG paths and
owned process groups. It fails closed when `unshare`, the display, the
simulator or memory prerequisites are missing. It copies and hashes the
executables into the run directory before launching them, and writes
`receipt.json` with the actions, process cleanup and outcome. SIGINT and SIGTERM
cancel through owned cleanup and leave a `cancelled` receipt;
`tests/check-cancellation.sh RUNNER GUI SIMULATOR NEW_OUTPUT` exercises that.

The driver receives `state.json` (window, session socket, simulator ports) as
its first argument and must exit zero on success. It drives the window with
`xdotool` and observes state only through read-only session actions.
`--restart-between-stages` calls it with `save`, asks the window to close (`WM_DELETE_WINDOW`),
requires a clean exit, relaunches the same binary and calls it again with `reopen`.
`--discoverable-simulator` binds the simulator to loopback port 28900 with UDP
discovery and no injected profile, so the app must find it as it normally
would. `--max-seconds` bounds the run. Never pass a device endpoint or run on the
owner's display.

## Independent archive checks

`archive-fixture` is the explicit stdin/stdout adapter for the production archive
builder. `job-archive-check` is a separate reader with its own expected entry,
metadata, CRC and byte-preservation checks. It accepts `--archive`, optional
`--task` and optional `--repeat-archive`. Missing repeat input reports determinism
as unknown; it never claims machine or device qualification.

`cargo test -p lasercraft-verification --test it archive_adapter` runs the builder in two
separate processes using a binary task fixture, then invokes the independent
reader and checks its report and rejection of mismatched task bytes.

`setup-fixture-check` independently reconstructs the JOB-008 normalized setup
blocks. Its default run checks the three pinned cases and five elements;
`--manifest-dir PATH` additionally verifies retained manifest/G-code hashes,
exact setup strings and assembly boundaries. It does not regenerate or qualify
motion. The optional branch has synthetic positive and corruption tests; actual
private manifest acceptance requires the retained files and is not inferred from
the default run.

## Independent vector checks

`vector-output-check MOTION EXPECTED_JSON` checks compact G0/G1 XYZSF motion
against separately authored native edge fixtures. `--self-test` exercises the
retained valid case and six corruptions. It checks direction, modal settings,
edge multiplicity, total length, order and attribution when the motion includes
recognized source/contour/pass comments. Unsupported motion/header forms are
rejected. Production tests separately check serializer sidecar attribution.

The checker module imports no production planner or parser. The production
serializer tests consume it directly; `vector_adapter` tests its process/JSON
boundary and bridge rejection. This replaces the maintained Python vector
checker without treating the fixture as physical-machine qualification.

## Other checks

`clipboard-transfer-check ARCHIVE [--output NEW_PATH]` independently checks the
fixed copied Score rectangle transfer; `--self-test` exercises alternate contour
orientation and all16 corruption cases. It uses pinned JOB008 source-derived
setup expectations and no production planner. See
[`clipboard-transfer-rust-20261018`](https://github.com/ricnewton/lasercraft-evidence/tree/main/verification/clipboard-transfer-rust-20261018)
in the evidence archive for retained receipt evidence.

`simulator-workflow-check --simulator PATH --workflow PATH --cli PATH --mcp PATH
--output REPO/target/NEW` runs all eight controller/CLI/MCP scenarios without a
display. Build `cargo build -p lasercraft-verification --bin simulator_workflow` and the adapter binaries explicitly;
the runner never invokes Cargo. `--scenario NAME` selects one named scenario.
Every scenario starts a fresh loopback-only user/network/PID namespace with a
private HOME/runtime and independent simulator. The default complete run retains
the real 66-second prepared dwell and more than 32 live CLI reads. It records
binary hashes, adapter responses, workflow events and per-scenario results; the
output directory must be new. Namespace permission is required. A short temporary
`.w*` runtime directory in the repository avoids Unix socket path limits and is
removed on normal success/failure. This is controller/adapter acceptance, not a
native GUI usability result.

The workflow operator-Stop case deliberately uses `--no-studio-events`: it
qualifies uncorroborated idle as interrupted, matching WR-04. Other cases use
Studio events, including the task-bound completion needed by the finish case.
The receipt records the selected dialect. Task-bound operator Stop is a distinct
case; do not change the legacy interruption assertion to conceal that difference.

