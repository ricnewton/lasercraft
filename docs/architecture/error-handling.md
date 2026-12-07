# Error handling and recovery

Expected failures are values, not panics. The controller remains authoritative:
GUI, CLI and MCP preserve its guards and stable error codes. A failed operation
must never be presented as successful or retried merely because its reply was
lost.

## Boundaries

- Domain validation uses typed `thiserror` enums (`DocumentError`, `TextError`,
  `ProjectError`, `CompositionError`, `FileError`, `StorageError`,
  SVG/raster/processing/transport error types). Device refusals use
  `DeviceError`; an unknown outcome is an attempt phase, never a
  `DeviceError`. `SessionClientError` keeps the session failure kind. Each one that
  reaches an adapter implements `lasercraft_model::ErrorCode`, whose stable
  `code()` goes on the wire; `?` turns it into an `ActionError`. Match
  variants/codes rather than message text. Preserve sources where their types
  implement `std::error::Error`.
- Application startup and orchestration use `anyhow::Result` and operation
  context. Convert existing String-returning APIs at that boundary; do not erase
  domain distinctions throughout the core merely to use one error crate.
- Render caches are optional observations. A later observation may invalidate
  an earlier one. Bind cached data to document/revision, discard incompatible
  observations, and render an unavailable/empty state until a coherent refresh.
  Missing focus handles or closed dialogs must not terminate the application.
- Expected absence uses `Option`; failed work uses `Result`. Do not silently
  replace an unreadable document, material, or safety state with defaults.

## Outcomes and recovery

Busy means admission failed and nothing was queued. Bounded retries are allowed
only where the existing controller contract expressly preserves the original
identity, revision, selection and user intent. Refusal is terminal. After a
request has been queued, a missing reply is an **unknown outcome**, never an
invitation to retry. Inspect current state before deciding on another action.

Keep invalid user drafts for correction. Show actionable failures beside the
operation; log contextual diagnostics at application/service boundaries without
credentials or raw private payloads. Startup failures produce a readable error
and unsuccessful exit instead of an unwrap backtrace. A view destroyed before a
background reply is normal cancellation; ignoring that entity-update error is
intentional. Cleanup errors must not replace the original failure, and cleanup
success must be verified before claiming it.

## Invariants and panic policy

`unwrap`, `expect`, indexing and assertions require a local, documented proof
that survives all callers and asynchronous transitions. Prefer destructuring,
checked access and `?` where they make that proof unnecessary. Tests may assert
fixture assumptions. An earlier `is_some` check in another callback or snapshot
is not proof. A cache maintained by another refresh is not proof.

Do not catch panics to resume a potentially partially-mutated document or device
session. Engine locks are `parking_lot` mutexes and never poison; a caught worker
panic closes that service's admission and is reported, never turned into Busy
or empty data, and the engine does not try to repair the state it left.

Restriction lints for unwrap/expect are enabled in repaired cache/error modules;
expand enforcement as modules are audited. Existing proved parser fixed-length
conversions and controller invariants are reviewed separately from fallible I/O.
A global mechanical replacement of unwrap with expect does not improve safety.

## Verification

Regressions exercise the actual failure boundary: closure between snapshots,
missing UI resources, malformed documents, rejected startup resources, refused
admission and lost replies after enqueue. Use private native pointer/keyboard
journeys for UI lifecycle claims. Scope audit results honestly: a repository-wide
pattern census plus targeted semantic review does not prove every execution
path free from panics.

References checked 25 October 2026: [anyhow context and application errors](https://docs.rs/anyhow/latest/anyhow/),
[Rust Clippy restriction lint configuration](https://doc.rust-lang.org/clippy/lint_configuration.html).

## Device report versus geometry validation

Signed and out-of-bed marking coordinates are valid passive display geometry.
The pinned M1 capture callback accepts them, rounds to one decimal and replaces
the last fixed-shape point when another arrives. Do not discard a first corner
or backwards movement merely for crossing zero. Capture and passive recovery
share a numerical display bound of ±1,000,000 mm, independent of motion bounds;
extreme reports retain a recoverable warning. Malformed/nonfinite reports still
follow the terminal error path.

This supersedes the earlier assumption that the nominal 300 mm bed bounds
applied to marking capture. Motion and Distance probe targets keep separate
bounds: finite out-of-range observations cause a no-motion refusal, not a
malformed-frame disconnect.

Passive head-position getters follow the same report/geometry distinction:
accept finite signed and out-of-bed observations without clamping. They remain
unqualified for placement; drawing skips nonfinite transformed coordinates and
offscreen crosshairs. Missing, nonnumeric and nonfinite values remain errors.

Connection failures retain the operation phase (including hardware_position
and idle) and precise transport failure kind. Emit a sanitized console line
with phase, cause and optional device code, without endpoints or wire payloads.
Startup-only console output is insufficient for diagnosing a retired owner.

### Framing position refusal (25 October follow-up)

A fully consumed five-read placement bundle can contain a position that cannot
be used as a framing return target. This is a `frame_position` semantic refusal,
not a broken transport. Clear the observation/placement authority and show the
specific refusal; retain the exact healthy owner and connection epoch for retry.
Return positions remain bounded to 0–300 mm. Do not clamp or expand movement bounds.
Malformed protocol frames, partial exchanges, transport cancellation and I/O
failures still use terminal owner retirement. Tests must prove both the retained
same-socket recovery path and its terminal counterexamples.
