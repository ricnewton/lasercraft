# UI-005 — square editor extent and document compatibility

Status: bounded implementation proposal, 9 October 2026. Coordinator approved the migration direction; schema and acceptance below were agreed with the implementation worker. Final implementation/reference review remains pending. Host development follows the current team workflow.

## Evidence and local policy

[UI-001](../approved/UI-001-editor-shell.md) and [UI-004](../approved/UI-004-rectangle-workflow.md) describe an approximately square Studio work area with ruler extent 300 mm. UI-004 reports a grid from approximately (411,107) to (1296,993), at a displayed zoom of 295%. This is evidence about the observed editor viewport. It does not establish machine travel, usable material area, process limits or behavior outside that viewport.

LaserCraft currently uses global 300 × 200 mm constants for validation, drawing, pointer coordinates and SVG output. The proposed change makes dimensions part of each document and gives new documents a **300 × 300 mm local editing extent**, matching the observed square structure. Allowing geometry within that extent is an explicit application policy; it is not a discovered device capability. Hardware controls remain unavailable. Show dimensions as an editing extent and keep the existing truthful offline indication.

## Exact document contract

New documents and canonical saves use this JSON structure:

```json
{"version":2,"width_mm":300,"height_mm":300,"shapes":[]}
```

All four fields are required. Shape variants, IDs, point representation, shape/point limits and millimetre units retain their current meanings. Reject unknown document fields and unsupported versions. Dimensions must be finite and each within **0.001 through 300 mm inclusive**. This range is a local resource/editing policy, not a Studio or hardware finding. The packet adds no dimension-changing action or size-selection UI; explicit dimensions in an imported v2 file are honored within this policy.

Strict legacy input remains `{"version":1,"shapes":[...]}` with an implicit **300 × 200 mm** extent. Validate it against that legacy extent before converting to an in-memory v2 document with `width_mm=300` and `height_mm=200`. Preserve coordinates, sizes, IDs and shape order exactly. Do not rescale shapes or enlarge the imported extent. Save it canonically as v2 on the next successful save; merely opening it does not rewrite the source file. A v1 object with extra dimension fields is invalid.

New/Clear uses the new square default. Open/load uses the existing atomic replacement semantics: successful replacement creates a document identity, advances the session revision once, clears undo/redo and resets simulation. Use the normalized document serialization as the replacement baseline so opening a legacy file does not falsely mark it dirty. Existing path and discard-confirmation rules remain unchanged. Rejected loads leave document, identity, revision, dirty state, history and preview unchanged.

## Bounded implementation

The document owns its dimensions. Geometry validation and controller edits enforce the active document extent; remove global page assumptions from rectangle/path creation, bounds changes and locked rectangle resizing. Intrinsic shape validation can stay on the shape, while document validation enforces placement within the active extent. Validate serialization size before committing, preserving the existing atomicity fix.

SVG width/height in millimetres and `viewBox` use document dimensions. Both canvas axes use the same pixel-per-millimetre scale. Grid, rulers, hit testing, pointer-to-document conversion and clipping use the active extent. New square documents render square; legacy documents retain their rectangular editing extent. View fitting and zoom are presentation state and must not rewrite document dimensions. Do not fabricate a 295% zoom value to imply a scale calibration that has not been reproduced.

GUI, CLI and MCP continue using shared controller behavior. `document`, `json`, load/save and SVG results expose the canonical v2 dimensions. MCP load schemas accept the strict v1 and v2 alternatives; general coordinate schemas may advertise the 300 mm application ceiling, with actual fit enforced against the active document. Describe those active-document constraints. Remove obsolete fixed-200 descriptions. Do not add hardware profiles, a generic page-layout subsystem or protocol changes.

## Acceptance

- A new document is v2, 300 × 300 mm. A rectangle/path wholly between y=200 and y=300 can be created through the shared controller and actual CLI/MCP adapters; geometry extending beyond the active extent is rejected.
- Valid v1 files load as v2, 300 × 200 mm with unchanged geometry and IDs. A v1 shape at y=250 is still rejected. Saving/reloading preserves the legacy extent; SVG still has a 300 × 200 mm viewBox. New square SVG uses 300 × 300 mm.
- Reject missing v2 dimensions, unknown fields/versions, nonfinite dimensions and dimensions outside the stated range. Test exact range endpoints and an ordinary explicit rectangular v2 extent. Preserve all existing shape and byte limits.
- For rectangle/path movement and locked width resizing, test fit and out-of-bounds rejection on both legacy and new extents. Failed loads and edits preserve document, session metadata, history and preview; successful undo restores exact prior geometry. Existing stale-revision and discard guards continue to pass.
- At 1100-wide and 1920-wide test windows, render an empty new square and the selected UI-004 rectangle. Confirm equal axis scaling, both rulers extending to 300, a correctly placed origin, usable toolbar and unclipped essential controls. Verify pointer/document coordinate mapping near the lower edge and a legacy rectangular document. Record screenshots and discrepancies; this increment does not itself prove full Studio pixel fidelity.
- Run full applicable unit/integration tests, formatting and Clippy across all targets/features with warnings denied. Retain the PROTO-001/002 fixture results unchanged. The prior reported baseline is 40 tests; record the actual new result rather than carrying forward an assumed count.

No new capture or hardware operation is required for this bounded migration. Additional evidence is required before interpreting editor dimensions as physical processing limits or claiming exact Studio zoom/viewport behavior.
