# UI-006 r1 — limited outward bottom-right rectangle resize

**Status: approved by coordinator after Astra review, 9 October 2026.** Astra reviewed UI-006/UI-007 and supports the limited behavior below for implementation. This spec ID covers both observations; it does not expand to other handles or a general Studio transform contract. No device operation is included.

## Evidence and confidence

UI-006 showed top-left anchoring, proportional versus independent resizing, and one-Undo restoration. Its immediate-release pointer delivery was ambiguous. UI-007 repeated the experiment with a 700 ms final-pointer hold and 700 ms post-release settling. Studio 1.9.11, English, 1920×1080 display, 295% zoom, offline M1 Ultra project; guest network was disconnected before launch. Each case used the same initial displayed X/Y=50.03/50.03 and W/H=99.97/49.81:

| Lock | Bottom-right pointer delta (screen px) | Displayed final W/H | Result |
| --- | --- | --- | --- |
| Off | +90 / +60 | 130.47 / 70.15 | Both dimensions follow the final point independently |
| On | +90 / +60 | 140.77 / 70.15 | Larger relative height increase controls proportional scale |
| On | +90 / +15 | 130.47 / 65.01 | Larger relative width increase controls proportional scale |

X/Y remained unchanged. Held and released toolbar pixels were identical in each case. One bottom Undo restored the selected baseline. These samples support `max(candidate_width/original_width, candidate_height/original_height)` for the observed outward quadrant; they do not prove every transform or exact stored values. Do not calculate exact rounding behavior from displayed two-decimal geometry.

Reviewer independently verified all three released screenshot hashes against UI-007 and visually inspected the horizontal-dominant released screenshot. Other held/released equality and interaction facts are the coordinator's recorded observations. Private images remain reference evidence; no image or vendor production asset is distributed by this specification.

## Shared geometry contract

Add one typed action equivalent to `resize_rectangle_corner(id, delta_x, delta_y, lock_aspect)` to the existing controller. The deltas are document-space displacement from the original bottom-right, in millimetres, not screen coordinates or absolute dimensions. Only a rectangle is accepted; a path or missing ID is an error. Keep ID, order, X/Y and unrelated objects unchanged.

Let original dimensions be `w > 0`, `h > 0`. Both deltas must be finite and nonnegative:

- Unlocked: `new_w = w + delta_x`, `new_h = h + delta_y`.
- Locked: `s = max((w + delta_x) / w, (h + delta_y) / h)`; `new_w = w * s`, `new_h = h * s`.

Compute from original unrounded geometry; never feed displayed text or a prior drag-preview result into the next calculation. Reuse a small pure geometry helper for controller validation and GUI preview so adapters cannot diverge. Validate all intermediate/final values as finite and final geometry against the active document extent and existing serialization/resource limits before committing. This remains a local drawing edit, not a cutter-limit calculation.

**Explicit local policies for unobserved cases:** zero on either axis is permitted by continuity; zero on both axes is a successful no-op with no history/revision/dirty-state change. Any negative delta, nonfinite/overflowing result, or out-of-document result is rejected atomically. Do not clamp to the sheet, flip the rectangle, apply a minimum scale or silently switch to inward resizing. These limits are not claims about Studio. Inward/crossed corners, other handles, modifiers, snapping and rotation remain unsupported.

One accepted nonzero change is one undoable controller transaction; one Undo restores exact pre-gesture geometry. Repeated redraw/preview events create no history. Failure leaves document, revision, dirty state, history and simulation state unchanged. Existing redo semantics are local consistency policy, not newly observed Studio behavior.

## GUI gesture and concurrency

Activate only the selected rectangle's existing bottom-right bounding-box handle in the design view. The inset circular corner control, other selection handles and rotation handle stay inactive. Hit testing this handle takes priority over rectangle creation/path-point insertion/ordinary canvas selection, so one press cannot perform two actions. Use the existing visual handle placement and original assets; an ordinary fixed hit-target tolerance may improve usability but is a local policy.

At pointer-down record the selected ID, document identity, revision, original bounds, lock state, actual pointer position and current uniform pixels-per-millimetre scale. Use pointer displacement from that press position divided by the captured scale. This preserves the initial handle grab offset instead of jumping when pressed off-centre; grab-offset handling is a local UX policy beyond the exact-centre samples. Freeze that gesture's lock/scale; cancel if a viewport/layout change prevents consistent mapping rather than altering geometry midway.

While dragging, calculate a temporary candidate from the initial snapshot and latest pointer, show its outline/handles and geometry values, but do not mutate the shared document/controller or advance revision/history. Do not reuse the canvas's page-clamped point conversion: it would conceal an out-of-extent drag. Show an invalid candidate as unavailable or retain the original outline with a concise error; in either case an invalid release commits nothing. The user may return to a valid outward candidate before releasing. No artificial final hold is required by Lasercraft.

On release recompute from the **final available release pointer**, not merely the last preview frame, and dispatch exactly once through the guarded shared action with the original expected document ID/revision. A stale revision, missing/replaced shape, document replacement, Escape, lost interaction/focus or abandoned drag cancels the gesture; no overwrite or automatic retry. Refresh selection/inspector from the current shared document afterward. Successful resize retains selection and lock, and refreshes the expected revision for subsequent numeric edits. Undo uses the already-fixed shared GUI history handler. Do not claim a zero-flicker preview under concurrent changes without testing it.

## CLI, MCP and live session

Expose the same action name and required arguments `id`, `delta_x`, `delta_y`, `lock_aspect` through CLI dispatch and MCP tool discovery/schema. Deltas are finite numbers with schema minimum 0; actual extent/overflow validation remains shared. Reject unknown/missing arguments and document the outward-only policy. No generic pointer automation or separate geometry math belongs in an adapter.

Include this action in the live session's effect/mutation classification so expected document/revision checks apply before execution. GUI release must supply both captured guards. Attached CLI/MCP retain the existing guard contract and return the normal document/session result; standalone operations use the same controller validation. These operations have no file, network or physical effect beyond existing local adapter transport.

## Acceptance and implementation packet

One implementation owner may edit `app/src/controller.rs`, the minimal shared geometry helper, `main.rs`, `automation.rs`, live-session action classification, MCP schema and their existing tests/docs. Preserve persistence format, identity/parity/network modules and unrelated feature behavior. Root owns commits; Astra reviews geometry/concurrency and adapter coverage.

1. Independent synthetic math: rectangle X=10,Y=20,W=100,H=50. Unlocked delta30/20 → W130/H70; locked delta30/20 → W140/H70; locked delta30/5 → W130/H65. X/Y and ID remain exact. Cover equal relative changes and zero-axis/both-zero local policies. Do not use UI-007 rounded samples as exact internal fixtures.
2. Controller failures: negative, nonfinite, overflow, missing/path ID and out-of-bounds on new square and legacy rectangular extents preserve all state. One valid call adds one history action; Undo restores exact geometry; no-op adds none.
3. GUI: many intermediate moves change only transient rendering; final release commits the final pointer result exactly once. Immediate release and held release to the same endpoint agree. Bottom Undo retains selection and restores original inspector values; the lock remains as selected. Other handles/inset controls must not start resize.
4. Concurrency/cancellation: mutate the selected object remotely between press/release; replace the document; delete the object; cancel with Escape or lost interaction. Verify no stale geometry overwrites the newer document and no canceled gesture enters history. Include a late release after cancellation.
5. CLI and real MCP subprocesses discover/invoke the action, agree on the three synthetic results, reject invalid inputs, and undo through shared history. Attached-session tests prove stale/missing guards reject this new mutation action. Preserve all existing width/history/dirty-state tests.
6. Actual GUI smoke at a documented scale: select rectangle, outward bottom-right drag unlocked and locked, inspect held and released states, then bottom Undo. Record a screenshot and discrepancy list; distinguish new geometry fidelity from remaining whole-window differences. Include a drag beyond the local extent to demonstrate the chosen rejection policy.
7. Run applicable unit/integration tests, full formatting and strict all-target/all-feature Clippy. Ordinary tests never contact a device. Physical controls remain unavailable; this packet creates no authentication/connection path.

Completion claims are limited to this outward bottom-right gesture and its explicit local edge policies. Additional observations are needed before supporting inward/crossed movement, edge/corner variants, modifier keys, snapping, multiselection or exact Studio rounding.
