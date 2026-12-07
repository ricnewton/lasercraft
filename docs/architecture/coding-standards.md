# Coding standards and practices

These are the current project practices. AGENTS.md adds the execution and acceptance rules; historical plans do not override either document.

## Reuse and dependencies

Before implementing a general-purpose parser, runtime, scheduler, worker pool, geometry operation, file format or similar mechanism, inspect existing project dependencies and established crates. Prefer mature, widely used, well-supported crates when they deliver substantial needed functionality and eliminate custom implementation. Use the standard library for small operations it already handles well.

Balance useful features and code removed against integration complexity, ongoing maintenance, build cost and platform support. Enable the features needed by the product. Record consequential choices and their observable compatibility requirements. Avoid adding frameworks preemptively or rebuilding equivalent infrastructure without a concrete unmet requirement.

Use Tokio for substantial async I/O/runtime needs and Rayon for CPU parallelism when they fit the workload. Reuse GPUI's executor for background work it already supports. A bounded OS thread with a specific synchronous ownership contract is not automatically a reason to introduce another runtime; assess a replacement against cancellation, resource budgets, ordering and shutdown before changing it.

Reconsider existing custom infrastructure when extending it. Migrate in coherent, verified increments. Preserve independent simulator codecs/state and fixtures; shared general-purpose libraries are permitted.

## Structure and simplicity

Keep the standard root package layout: src/main.rs desktop, src/lib.rs shared core, src/bin adapters, tests, examples, assets and vendor. Keep runnable product source out of documentation folders. Generated output belongs in ignored target/ on SSD; durable contracts and verification belong in docs.

Prefer clear names and straightforward control flow. Remove dead code and duplicate mechanisms. Extract a helper when multiple real callers share the same behavior; keep domain-specific rules explicit. Avoid speculative factories, configuration layers and generic frameworks. Keep modules focused when splitting them reduces the context needed to understand a change.

GUI, CLI and MCP dispatch through the same typed controllers. Adapters handle input/output and presentation. They must preserve document, revision, selection, attempt and connection guards. Do not infer guards or bypass validation to make a test pass. CLI arguments use Clap; normal MCP stdout remains JSON-RPC only.

## Correctness and resources

Validate untrusted inputs at the boundary and domain invariants in the controller. Preserve size/decompression/path/depth limits, bounded queues, cancellation, stale-result rejection and atomic file saves. Explicitly distinguish unknown, refused, pending and completed outcomes. Handle malformed input without losing the next valid request where the protocol permits recovery.

Avoid blocking the GUI event loop. Run expensive work through the established executor and associate results with the originating document/state. Make process/task ownership and shutdown explicit. Use Result and contextual errors for expected failures; keep credentials and private evidence out of ordinary errors and logs.

Generic library behavior is not a substitute for Studio compatibility evidence. Geometry, raster, unit conversions and process semantics must still match the pinned corpus. Test numeric limits and failure paths that affect document or device state.

## Verification and review

For Rust changes, run formatting, strict Clippy and relevant unit/integration tests, plus a build when linking or startup changes. Prefer tests of observable behavior, boundaries and failures over tests that merely copy implementation details. Repeat or broaden checks when changes or unresolved concerns justify it.

When wiring a native edit, test its actual SessionHandle entry point: controller or CLI availability does not prove the native nonblocking route admits the action. Test invalid draft recovery as well as rejection.

Use real processes for adapter/transport behavior and private native pointer/keyboard journeys for GUI acceptance. A core test or CLI-created state is not GUI usability evidence. Keep original failed checks and clearly state verification limits. Commit coherent verified increments and retain unfinished work.

## Simplification pass — 13 October 2026

- Reused the existing Clap dependency for MCP startup arguments, replacing its custom parser and gaining help/version/duplicate-option handling. Normal stdio protocol behavior stays unchanged.
- Consolidated the duplicated bounded JSON-line readers for automation input and live-session replies. Kept their distinct byte budgets and error labels, and added exact-boundary/EOF/oversize recovery checks. This small framing rule needs no extra crate.
- Reviewed background work: GPUI already uses its executor. Device transport/session workers have synchronous lifecycle and shutdown contracts. A Tokio conversion should be a focused transport task with retained fault/cancellation tests.
- Reviewed raster preprocessing: byte-exact output is part of the current corpus. Library resize/grayscale or Rayon changes need differential output checks and a measured workload benefit.
- MCP SDK/schema generation is a useful future evaluation when extending the protocol catalogue. Preserve strict schemas, negotiated protocol behavior, guards and current adapter tests during any migration.

## Error handling — 25 October 2026

Follow [error handling and recovery](error-handling.md): typed domain refusals,
contextual executable-boundary errors, coherent optional render snapshots, and
explicit distinction between not-admitted Busy and unknown outcomes after
admission. Never resume work after a panic or blindly retry a command with a
lost reply. An unwrap requires a local invariant that survives every caller and
asynchronous transition; a prior cache refresh is not such a proof.
