# Lasercraft development architecture

Status: proposed architecture and research plan, 9 October 2026. This document does not describe implemented functionality or a verified M1 Ultra protocol. No device access, vendor binaries, other research documents, or public reverse-engineered vendor implementations informed this architecture. Linked sources are general upstream Rust projects; architectural choices below are proposals.

## Current dependency direction — 13 October 2026

The owner's current instruction is to prefer established crates that deliver substantial needed functionality and replace large amounts of custom code. Evaluate feature fit, integration/maintenance cost, build impact and platform support before choosing a dependency. Existing dependency capabilities should be considered first. Tokio and Rayon are preferred foundations for applicable async I/O and CPU parallelism; GPUI's executor remains appropriate for work it already supports. Custom general-purpose runtimes, schedulers, parsers and worker pools need a concrete reason. Apply this during new work and relevant refactoring, with coherent verification rather than a bulk rewrite. The working policy is recorded in [coding standards](coding-standards.md), linked from [AGENTS.md](../../AGENTS.md).

## Objective and boundaries

Build an independent native Rust application for Linux that lets its owner design vector and raster jobs and, when independently approved behavioral specifications support it, control their xTool M1 Ultra. The initial product release targets Studio feature-for-feature and UI-for-UI parity; original product features follow that baseline. Smaller internal prototypes are development milestones, not parity releases. This target does not establish file, protocol, or output compatibility without tests. Maintain a feature matrix with evidence, acceptance examples, and explicit unsupported states rather than a single parity percentage.

The application must be useful offline. Editing, document persistence, geometry, raster processing, preview, and abstract simulation must not depend on device access. All device wire details remain unknown until approved specifications establish them: transport, discovery, identity, authentication, framing, schemas, units, bounds, job format, lifecycle, telemetry, tool identity, interlocks, retry behavior, and recovery. Do not assume G-code, HTTP, USB serial, a particular port, or shared behavior with another xTool product.

This architecture does not authorize experimentation on a device. Future physical operations require a separate, explicit owner-approved test scope and execution gate. Firmware modification and updates are outside the initial scope.

## Command-driven core

Keep durable document state separate from ephemeral editor state and device state. Every document mutation is a typed command, such as adding an object, changing a transform, editing a path, or assigning a processing operation. A pure application layer validates a command and returns a new revision, undo information, and domain events. The GUI renders state and dispatches commands; it never writes a document structure or transport directly.

Represent a drag as temporary editor state followed by one committed transaction. Group related edits into atomic transactions with undo/redo; retain bounded history and periodic recovery checkpoints. Selection, hovered handles, viewport, open panels, and in-progress gestures belong to editor state, not the manufacturing document. Undo applies to document edits only: it never replays, reverses, or cancels a physical action.

Use distinct command families for document editing, local computation, and device execution. A common dispatch interface may route them, but they must not share implicit authorization. Scripts and a future CLI use the same validation paths as the GUI. No generic “send bytes” command is exposed to a user-facing automation interface.

Proposed dependency direction:

```text
GUI / CLI ──> application commands ──> document + geometry
                    │                         │
                    ├──> import/export        └──> processing ──> job IR
                    │                                            │
                    └──> execution controller <── preflight + preview
                                   │
                          device contract
                         /               \
             abstract simulator    approved adapter ──> transport
```

An initial Cargo workspace can use the following boundaries. Start with modules where separate crates would add friction; enforce the same dependency rules.

| Component | Owns | Must not own |
| --- | --- | --- |
| `document` | Stable IDs, objects, layers, assets, operations, schema migrations | GUI widgets, network connections |
| `geometry` | Curves, transforms, bounds, hit tests, tolerances | Device units or wire encoding |
| `application` | Commands, transactions, history, revisions, effect requests | Rendering or protocol bytes |
| `io` | Project persistence, import/export, resource limits | Arbitrary external resource fetching |
| `processing` | Raster transforms, vector preparation, job compilation | Transport or device control |
| `job` | Typed intermediate representation, validation reports, fingerprints | Unverified machine commands |
| `device-contract` | Capabilities, logical requests/events, errors, adapter contract | Vendor payload assumptions |
| `execution` | Preflight, permissions, lifecycle, reconciliation, audit | Document mutation or arbitrary wire passthrough |
| `simulator` | Deterministic abstract behavior, virtual clock, injected faults | Claims of device fidelity without evidence |
| `adapter-*` | Approved spec-specific codec and semantic mappings | Inferred compatibility across firmware |
| `transport-*` | Bounded I/O and connection lifecycle after transport selection | Job policy or automatic operation retries |
| `desktop` | Linux shell, canvas, interaction, accessibility, presentation | Direct device writes |

Use an application-owned runtime and bounded channels for effects and results. A single device-session owner serializes requests and lifecycle transitions; CPU-heavy raster/geometry work runs in a bounded worker pool. Associate results with document revision, asset hashes, configuration, and cancellation token. Drop stale results instead of replacing a newer preview. Do not block the GUI on device I/O or expensive compilation. Tokio's channel-based resource ownership is one applicable pattern; runtime selection can wait until the actual transport is specified. [Tokio channels](https://tokio.rs/tokio/tutorial/channels)

## Document and manufacturing pipeline

Use canonical physical units in the domain model, proposed as millimetres and seconds, with explicit typed conversions at boundaries. Keep document, viewport, bed, camera, and device coordinate spaces distinct. Use finite `f64` geometry internally; reject NaN/infinity and invalid dimensions. Select numerical tolerances explicitly by operation and validate them against manufacturing requirements. Rendering tessellation tolerance must not determine manufacturing accuracy.

The document stores editable source geometry, text with font provenance, embedded raster assets, transforms, layers, and ordered processing operations. Keep processing intent separate from appearance: a red stroke does not automatically mean “cut.” Preserve original assets and nondestructive raster settings. Store material presets with provenance and version; never imply that a preset is safe or calibrated for the connected machine merely because its name matches.

Define a versioned native project container with a manifest and content-addressed assets. Apply decompression, size, path, and recursion limits; do not resolve network references while opening a project. Save atomically with a previous recovery copy and verify interrupted-save recovery. Unknown major schema versions fail without modifying the source. Migrations run on a copy, and imported unsupported content produces a visible report rather than silent loss. Do not use a vendor project format as the internal schema.

The processing pipeline is:

1. Resolve a document revision and immutable assets.
2. Validate objects, operations, dimensions, coordinate transforms, fonts, and supported features.
3. Prepare geometry and raster data with explicit parameters and recorded algorithm versions.
4. Produce a device-neutral job intermediate representation (IR).
5. Validate the IR against a selected, approved capability profile when available.
6. Preview that exact prepared IR and retain its fingerprint.
7. Only after execution approval, encode it with an approved adapter and submit through the execution controller.

The IR describes operation ordering, paths, raster work, tool requirements, placement, and physical parameter intent. It does not require that a device accept low-level motion commands: an adapter may need to lower the IR into a higher-level job artifact. Model unsupported process types explicitly; do not silently convert print or blade work into laser work. Quantization and unit conversion happen in approved lowering, followed by bounds and parameter validation of the lowered result. Show any meaningful change from the preview before approval.

Candidate foundations are `kurbo` for curve/path geometry, `lyon` for display tessellation, `image` for raster decoding/processing, and `usvg`/`resvg` for SVG normalization/rendering evaluation. These are not a complete CAD or CAM stack. Robust boolean operations, offsets, nesting, raster traversal, text shaping, color handling, and machining semantics require separate evaluation and test corpora. In particular, a rendered SVG is not an editable or manufacturing-equivalent SVG import. [Kurbo](https://docs.rs/kurbo/latest/kurbo/), [Lyon tessellation](https://docs.rs/lyon_tessellation/latest/lyon_tessellation/struct.FillTessellator.html), [Image](https://docs.rs/image/latest/image/), [resvg](https://github.com/linebender/resvg)

Preview must distinguish actual prepared geometry from estimates. Duration, material effects, and physical accuracy remain unvalidated until measured with approved hardware procedures. A simulator can validate software ordering and bounds without predicting heat, kerf, colour, or successful fabrication.

## Device contract and separate physical-operation gate

Version the logical device contract independently from each adapter and each approved behavioral specification. An adapter declares its spec revision, supported identity/firmware combinations, capabilities, permitted operations, and conformance fixtures. Unknown identity, firmware, capability, units, tool, required status, or response semantics disables the affected operation. No “closest model” fallback or permissive default limits.

Treat these as distinct authorization classes:

- Offline work and simulator use.
- Approved observation/discovery with specified transport and scope. Even observation may transmit requests, so it requires an approved definition of non-actuating behavior.
- Device data/configuration writes or job transfer, separately approved; an upload must not be assumed inert.
- Physical actions such as movement, homing, framing, tool activation, or job start, separately and explicitly authorized.

These are policy classes, not statements that the M1 Ultra exposes corresponding protocol operations. Each actual request must have an approved classification before implementation.

Bind a physical authorization to the device/session identity, exact job or action fingerprint, current capability/spec revision, relevant placement/calibration, and a limited lifetime. A changed job, reconnect, changed tool/profile, stale preflight, or ambiguous lifecycle state invalidates it. The execution controller checks the gate immediately before the write; hiding a GUI button is insufficient. Opening a document, restoring a session, clicking Connect, or replaying undo must never trigger motion or manufacturing.

Proposed logical lifecycle: `Disconnected → Identified → Ready → Prepared → Authorized → Submitting → Running → Completed`, with explicit `Faulted` and `UnknownOutcome` states. This is the application's model, not a claim about device states. Approved specs must define the mapping, prerequisites, acknowledgements, and any supported pause/stop behavior before those transitions are enabled.

Timeout after a physical write means the outcome may be unknown, not that the action failed. Never automatically retry or resume a non-idempotent action without specification-backed reconciliation. Application restart or reconnect enters observation/reconciliation and cannot resurrect authorization. Distinguish requested stop, acknowledged stop, and verified stopped; do not claim that closing a connection stops the machine. A supported stop request needs a dedicated priority path that is not delayed by CPU work or job transfer, with its exact gating and allowed states defined by the approved specification. Software controls never replace the device's physical interlocks or emergency procedures.

Persist an audit trail of logical requests, authorization scope, fingerprints, spec/adapter versions, observations, and uncertain outcomes. Redact secrets and minimize image/job content in diagnostics. Raw approved fixtures require their own provenance and access policy. No telemetry is a prerequisite for offline editing.

## Simulator and testing strategy

The workflow reset extends this strategy with a standalone wire-level simulator and mandatory private GPUI journeys. Abstract simulation remains a unit-test layer, not the full device oracle.

Build the abstract simulator before a real adapter. Give it a virtual clock and deterministic scripts for normal completion, refusal, missing capability, dropped connection, delayed acknowledgement, duplicate/out-of-order events, stale status, changed identity, and unknown outcome. Display “Simulator” persistently and use a synthetic identity that cannot match hardware.

Keep two distinct test layers: abstract contract tests exercise the application state machine; future spec-derived codec fixtures test adapter bytes and responses. Passing the simulator is not evidence of protocol compatibility or physical safety.

| Area | Required evidence |
| --- | --- |
| Commands | Invalid commands leave state unchanged; transaction undo/redo preserves objects and asset references; gestures commit once |
| Geometry | Degenerate/self-intersecting paths, tiny/large coordinates, transforms and inverses, finite results, documented error bounds |
| Raster | Alpha, orientation, colour assumptions, DPI/physical size, deterministic seeded processing, bounded memory |
| Persistence/import | Migration fixtures, interrupted writes, malformed/truncated inputs, archive traversal and decompression limits, unsupported-feature reports |
| Job compilation | Fingerprints cover all manufacturing inputs; changed inputs invalidate approval; preview and submitted lowering stay associated |
| Execution | Unauthorized writes impossible through all entry points; stale/unknown state fails closed; no automatic non-idempotent replay |
| Adapter | Approved positive/negative fixtures, bounded parsing, unknown versions and malformed responses rejected, specification traceability |
| Desktop | Keyboard flows, focus, IME, clipboard, drag/drop, scaling, Wayland/X11, GPU fallback feasibility, accessible controls |

Use unit, property, fuzz, and integration tests according to risk. Keep pure-core tests headless. Use deterministic fixtures for algorithms and tolerant visual comparisons for canvas output; do not substitute screenshots for geometry assertions. Hardware tests are opt-in, excluded from ordinary CI, and require an owner-approved per-operation procedure with observations and stop conditions. No discovery scans or physical tests run as incidental build steps.

## GUI decision: GPUI implementation direction

After the three native prototype trials on 10 October 2026, the owner confirmed
all launch and ranked **GPUI, Iced, egui**. Proceed with GPUI qualification and
migration. The styled GPUI prototype uses a local model; the shared controller,
CLI/MCP session, native input and representative SVG performance remain required
integration gates. Retain the existing GUI until supported workflows pass regression
checks. See [the decision record](../adr/0001-gpui-gui-framework.md) and
prototype evidence.

## Milestones with exit evidence

1. **Contracts and scope:** agree document/IR invariants, operation classifications, test corpus, and feature matrix. Record every device field as unknown unless backed by an approved spec. Exit: reviewed architecture and clear acceptance cases; no hardware dependency.
2. **Headless editing foundation:** implement commands, geometry, assets, native save/recovery, and minimal SVG/raster import. Exit: representative projects round-trip; undo/recovery and malformed-input tests pass.
3. **GUI choice and editor slice:** run the comparison above, choose one shell, implement reliable selection/transform/layers and keyboard flows. Exit: measured spike report and end-to-end editable/saveable fixture projects.
4. **Offline job preparation:** implement a narrow vector/raster operation subset, IR, preflight, preview, and simulator. Exit: reproducible prepared jobs and tested refusal/unknown-outcome paths; export remains explicitly abstract where no machine format is approved.
5. **Specification-driven adapter:** only after approved behavioral specs exist, implement versioned codecs and fixtures, then explicitly approved observation. Exit: conformance evidence and identified unsupported combinations. If specs remain incomplete, continue offline work without guessing.
6. **Controlled physical vertical slice:** only after separate owner authorization, validate one supported operation with exact bounds, parameters, prerequisites, stop behavior, and recovery observations. Exit: documented repeatability for that device/firmware/operation; no broader compatibility claim.
7. **Incremental feature coverage and distribution:** expand one capability at a time, including advanced editing, process types, positioning/calibration, and material workflows only as requirements and specs support them. Add Linux packaging, permission handling, update strategy, dependency/license inventory, and reproducible build documentation. Exit per feature: user workflow, offline tests, relevant adapter evidence, and declared limitations.

There are no timeline commitments. The largest unknowns are protocol/spec availability, Linux interaction/accessibility quality, robust geometry, import fidelity, and the amount of device-specific preprocessing needed. Cloud services, proprietary assets, licensed fonts, and vendor-only workflows may require alternative user experiences or explicit exclusions. Maintain useful offline releases while device work is blocked.

## Desktop verification scheduling

Keep daytime development headless while the owner uses this PC. Do not open,
activate or capture visible test windows on the active desktop during autonomous
daytime work. Use unit/integration tests and isolated offscreen rendering where
supported. Necessary native desktop checks run in a short agreed session or the
scheduled overnight window (02:00–05:00 Europe/London), using only the test's own
windows and closing them afterward. Overnight UI verification does not authorize
cutter uploads, configuration, motion, framing, measurement or firing. Record
capture timing limitations; screenshots must show the intended state before they
count as evidence.

## Git workflow

Commit completed, reviewable increments regularly. Keep research evidence/specification changes, lab tooling, and application behavior in focused commits with concrete titles and relevant validation in the body. Do not leave an entire working session only in the staging area. Check staged diffs before every commit; exclude raw vendor artifacts, captures, credentials, VM images and build output.

Use local checkpoint commits during larger changes, then squash/fix up those checkpoints into well-factored commits before sharing the branch. Preserve useful independent changes and their validation history. Do not rewrite already-shared history or force-push without authorization. The coordinator owns commits in this shared checkout; workers report their file ownership and checks rather than concurrently changing the index.
