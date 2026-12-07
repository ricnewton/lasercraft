# Test ownership and reproducible execution

This is the maintained test/tool layout as of 18 October 2026. Historical
verification records describe their original source and environment; they do not
qualify current binaries. The full Studio parity inventory remains the product
scope, including incomplete workflows.

## Layout

| Material | Maintained home |
| --- | --- |
| Product controllers, protocols and adapters | `src/`, independent `simulator/src/` |
| Unit and process integration tests | Rust module tests, `tests/`, `simulator/tests/`, `verification/tests/` |
| Immutable input fixtures and licenses | `tests/fixtures/`; copies of pinned historical evidence under `tests/fixtures/evidence/` keep their original relative paths |
| Executable developer verification tools | `verification/src/` |
| Requirements and acceptance contracts | `docs/design/specs/` (fixtures in `tests/fixtures/specs/`) |
| Historical results and screenshots (archived; no new files) | private [lasercraft-evidence](https://github.com/ricnewton/lasercraft-evidence) repository, listed in the [evidence index](../evidence-index.md) |
| Build output, run evidence and private recovery data | ignored `target/` on SSD; CI artefacts (30 days) |
| Migration inventory and temporary plans | ignored `docs/working-documents/` |

New run evidence stays in `target/` (or `$CARGO_TARGET_DIR`) and, in CI, in
workflow artefacts; it never enters git. It should reference Git source and
content hashes instead of copying executable source trees. The repository is Rust only: tests, tooling and test
orchestration are Rust (or a few lines of shell), never Python. Historical
results stay labelled with the tool that produced them.

## Required checks

`./check.sh` runs formatting, the workspace binary build, all-target/all-feature
tests, and strict Clippy. Linux `unshare` and `ip` must be available. Tests run in
a private user/network namespace with loopback only, isolated HOME/XDG paths,
and a short Unix-socket runtime. Owner display and D-Bus variables are removed.
Unavailable isolation is a failed prerequisite, never permission to use the
owner's running simulator or display. Failed runs retain private files under
`target/check-*`; successful runs remove their temporary homes and runtimes.

Tests needing an exact font must construct an explicit `FontRegistry` from
licensed, pinned repository fixtures and inject it into their controller/session.
Do not assume a user's installed font, silently substitute another face, derive
a literal geometry oracle from the implementation under test, or skip a missing
fixture assertion. Ordinary application sessions continue normal font discovery.

GUI behaviour is tested in process: `src/ui_tests.rs` opens the real `Studio`
in a GPUI test window and drives it with simulated pointer, keyboard and resize
input against the real engine and the in-memory simulator, inside `cargo test`.
Only what that cannot reach runs natively: three smoke journeys
(`verification/run-smoke.sh`: portal file choosers, real X11 pointer and
modifiers, restart with device discovery) on a private Xvfb display with a
loopback-only simulator, every night. See the
[runner instructions](../../verification/NATIVE-RUNNER.md).

## Retired tool mappings

`lab/`, `device-service/` and the Studio VM tooling (`studio-vm`, `studio-guest`) now live in the private
[lasercraft-research](https://github.com/ricnewton/lasercraft-research) repository.

| Former tool | Replacement and retained proof |
| --- | --- |
| `lab/test-simulator-repeat-jobs.py` | `simulator/tests/repeat_jobs.rs`; three default real-process cases plus explicitly run pinned Studio guard/consumer test. Its temporary native upload adapter is now retired by the large-toolpath migration above. [Migration evidence](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/repeat-jobs-rust-20261018/README.md) |
| `lab/test-simulator-workflow-example.py` | `simulator-workflow-check`; eight isolated real-controller/CLI/MCP scenarios,66-second prepared dwell, terminal equality, fault recovery and adapter guards. [Migration evidence](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/simulator-workflow-rust-20261018/README.md) |
| `lab/test-simulator-multi-adapter.py` | `simulator/tests/multi_adapter.rs`; self-isolated two-adapter/loopback discovery and TLS regression, all 22 original checks with distinct endpoint reply sockets. [Migration evidence](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/multi-adapter-rust-20261018/README.md) |
| `lab/test-simulator-realtime.py` | `simulator/tests/realtime_adapter.rs`; independent ZIP transfer, real-clock movement, pause/resume and log filtering with original timing bounds. [Migration evidence](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/realtime-rust-20261018/README.md) |
| `lab/check-clipboard-process-output.py` | `clipboard-transfer-check`; fixed copied Score rectangle, independently pinned setup,16 corruption cases, cyclic/reversed acceptance and CLI boundary tests. [Migration evidence](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/clipboard-transfer-rust-20261018/README.md) |
| `lab/verify-planned-process-transfer.py` | `planned-transfer-check`; exact pinned Studio square with declared X-offset mapping, original five mutations, shared independent bounded archive reader with physical duplicate-entry checks. [Migration evidence](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/planned-transfer-rust-20261018/README.md) |
| `verification/job-archive-independent-reader.py` | `verification`'s `job-archive-check`, `archive-fixture`, and `archive_adapter` process test; original binary-task archive SHA and metadata/CRC/byte checks retained, malformed cases added |
| `tests/fixtures/specs/draft/fixtures/JOB-008/verify_setup.py` | `verification`'s `setup-fixture-check`; three normalized cases/five elements, optional retained manifest hashes and exact strings/assembly checks; positive optional mode tested with synthetic manifests, original private manifests unavailable |
| Embedded Python in `tests/raster_core.rs` | Rust ZIP/JSON/SHA reader independent of the project decoder; same entry count, schema version, asset digest and length checks |
| `lab/verify-ordinary-vector-output.py` and its Rust-test subprocess | `verification`'s independent `vector_output` module and `vector-output-check` CLI; native edge fixtures, six original corruption cases, modal/source/order/multiplicity checks, and CLI process acceptance/rejection |
| `lab/verify-canonical-process-transfer.py` | `canonical-transfer-check`; independent conic/spaced/Arc models, four retained document/archive pairs, original negative checks, line-separator and ZIP size corruption tests; fixed Cut 1%/16 mm/s contract retained. [Migration evidence](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/canonical-transfer-rust-20261018/README.md) |
| `lab/native-{arc,conic,spaced}-original-fixture.py` and their three scalar Python models | `original-fixture-check` and independent Rust models; complete frozen numeric hypotheses, strict original-output checks and corruption cases. Historical source pins have fixed validation and Git custody. Completed one-shot `prepare` is retired explicitly. [Migration evidence](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/original-fixture-rust-20261018/README.md) |
| `verification/src/runner/request_window_close.py` | `native-runner`'s `window_close` module sends WM_DELETE_WINDOW through x11rb |
| `verification/tests/startup_errors.py` | `tests/startup_errors.rs`; insecure runtime, overlong runtime and invalid simulator profile refuse cleanly with no control socket |
| `lab/verify-device-userspace.py` | `device-service/tests/stdio_peer.rs` in [lasercraft-research](https://github.com/ricnewton/lasercraft-research); independent framing oracle over the frozen F0F7 and supervision corpora through the real process |
| `packaging/install-desktop.py`, `assets/templates/render-previews.py` | `cargo xtask install-desktop` and `cargo xtask render-previews` |
| `lab/guest-exec.py`, `lab/guest-file.py`, `lab/vm-click.py` | `studio-guest exec/push/pull` for the supervised Studio VM and `lab/vm-click.sh` for console clicks, both in [lasercraft-research](https://github.com/ricnewton/lasercraft-research) |

The archive reader uses general-purpose ZIP/JSON libraries and its own expected
contract; it does not call the production builder or decoder. Process tests run
the builder twice and then invoke the reader. Missing repeat input is reported as
unknown determinism. Archive validation never implies machine-sequence or device
acceptance. Simulator protocol/state independence remains a separate invariant.
