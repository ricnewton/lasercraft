# UI-007: straight open Vector lifecycle

Status: **approved for the bounded interaction below**, 9 October 2026. Reviewed by Astra at root's request against the team's direct offline observations UI-009 and UI-010, Studio 1.9.11 / extension 1.9.36. Approval covers behavior and explicitly declared Lasercraft policies; it is not a claim of complete Vector, persistence or history parity. Reference screenshots remain evidence, not product assets.

## Observed states and transitions

Tool name **Vector**, shortcut **P**. The click-only open straight subset enters node editing with Insert active and **Done** visible. Fixed nodes/segments remain visible while a light-blue provisional straight segment follows the pointer, ending at a hollow cursor endpoint. The last inserted node is solid blue; previous nodes are hollow.

| Action | Result required by observed sequence |
| --- | --- |
| Click three non-collinear points | Three ordered nodes, two straight segments, no closing edge; third node active. |
| Done | One selected Vector, bounding handles/center, ordinary object toolbar/sidebar; node editor disappears. |
| Blank-canvas click, then sampled horizontal segment click | Deselect, then reselect the same visible object. A single missed vertical click does not define hit testing. |
| Undo once after Done (with or without deselect/reselect) | Same three nodes/two segments in node-edit mode, all nodes hollow, Done visible. |
| Undo again | Third node/second segment disappear; two-node first segment remains with second node active. |
| Redo once | Three nodes/two segments return; third node active. |
| Redo again | Selected completed Vector returns, same visible bounds; Done disappears. |
| Escape once on a fresh two-point draft with active endpoint | Geometry retained, both nodes hollow, coordinate fields zero, Done remains. |
| Escape a second time | Finishes/selects that two-point open Vector, ordinary toolbar/sidebar returns. Neither Escape discards it. |

The L sample used screen `(529,225) → (706,225) → (706,343)` at 295% zoom. Rounded selected X/Y `39.87/39.87`, W/H `59.98/39.99` mm. The horizontal Escape sample finished at displayed X/Y `139.83/120.18`, W `39.99`, H `0`. Preserve zero-height/zero-width valid paths; do not apply rectangle minimum-height rules. Displayed values are not exact stored-coordinate evidence.

Selected presentation includes Vector identity, X/Y/W/H, rotation, a displayed zero parameter and Arrange/Align/Reflect/Edit/Offset; sidebar includes Vector and output/processing settings. Implement supported fields/presentation with original rendering; other controls remain unavailable. This packet does not enable curves, node motion/deletion, path closing, processing or device actions.

## Shared controller contract

Interactive Vector state and its history transitions belong to the shared controller/session, not a GUI-only Undo interceptor. Keep existing `Shape::Path` and document v2 JSON. Preserve **atomic `add_path(points)`** as the established command that creates a completed path in one history step; interactive point insertion is a distinct action sequence with different observed history.

Add these narrow actions, using existing argument validation, CLI/MCP dispatch and attached mutation guards:

- `vector_state {}`: local snapshot of optional active vector `{points, active_node}` and current completion/selection information needed by GUI. No network.
- `vector_begin {}`: enter empty Vector editor; reject a second active editor. Local policy: empty entry alone is not a geometry/history change.
- `vector_add_point {point:{x,y}}`: validate existing finite coordinate/extent and MAX_POINTS limits; append one point, make it active, and add one interactive history transition.
- `vector_finish {}`: require at least two valid points; finish once into one completed Path and ordinary selected presentation. One separate completion history transition. Repeated finish with no active vector returns a structured no-active-edit error and never duplicates an object.
- `vector_escape {}`: if a node is active, clear that indication without deleting points; if none is active, finish a valid draft. For fewer than two points, remain in edit mode with a structured incomplete-path error rather than discard (unobserved edge policy).
- `vector_discard {}`: explicit local recovery that abandons the active uncommitted interaction; it is **not** Escape and is not claimed as a Studio gesture.

Exact snapshot field names can follow existing project conventions, but publish the final schema before splitting GUI/adapters work. Mutating actions need current document identity/revision when attached, including mode-only changes. Both CLI/MCP and GUI Undo/Redo act on the same editor state. A successful no-op must not manufacture revisions/history; meaningful active-node/editor-mode changes must refresh attached state even if serialized document geometry is unchanged. Device identity state stays separate.

## Concrete bounded storage policy (local, not vendor internals)

Represent unfinished points outside the serializable Document until finish; reserve/preserve a path ID through finish Undo/Redo so reopening does not create duplicate identities. Shared editor history stores **before and after editor snapshots**, including document and vector mode/points, rather than only previous Documents. Paired snapshots are necessary here: Undo Done restores hollow nodes, while Redo the third-point action restores its active endpoint. A naive reversible swap of the current state would incorrectly replay hollow nodes after that Redo. Record the completion transition's undo view with no active node; record each insertion's redo view with its inserted node active.

Maintain the existing bounded history capacity. Use one small concrete editor snapshot/history type, not a generic command framework. Existing rectangle/atomic-path mutations continue to have their existing undo behavior. Draft/editor state is not added to document JSON or SVG.

Explicit local policies for unobserved edges:

- Each point insertion, including first/second, is one history transition. Only third-point and completion transitions are reference-qualified; do not claim earlier Undo parity.
- First Escape only changes active-node/UI state and adds no history entry. Second Escape delegates to the same finish transition as Done. Reopening via Undo leaves no active node. Following insertion resumes the click-only sequence; behavior after that unobserved continuation is local policy.
- Unrelated successful document edits invalidate any active Vector interaction, preserving the existing protection against appending old draft points into a newer document. Remove that abandoned interaction's uncommitted history/redo entries so they cannot later resurrect stale points. Validate the unrelated action first: failed/stale actions must not destroy the draft. An active interaction has a bounded history-group marker/checkpoint for this cleanup, not a separate document copy owned by every client.
- Document replacement clears draft/history as today; dirty/discard checks must count nonempty unfinished geometry. Save/export/preview while a nonempty Vector draft is active return a clear finish-or-discard requirement, rather than silently omit visible points. This is local data-preservation behavior; Studio draft persistence is unobserved.
- Tool switching away and loss of editing context explicitly discard/invalidate transient points under the existing local policy; do not map Escape to that path. Focus loss alone must not finish or create geometry.
- Keep a single shared Vector draft. GUI may retain a local rendered revision for hit conversion and stale checks, but no independent authoritative points/history. Remote point/finish/Undo results update the actual GUI; stale local clicks cannot write into a replaced or newer document.

## Implementation packet and acceptance

One Sol owner first implements model/controller history plus these actions and session revision/dirty semantics, including schemas and tests; retain current original geometry/serialization code. Publish the snapshot API before GUI integration. Then adapt main.rs: Vector label/P, node editor with Done, active/hollow nodes and provisional segment, explicit Escape lifecycle, controller-backed points and Undo/Redo. Existing rectangle and device identity behavior remain intact.

Required regression journey through both direct controller and attached CLI/MCP: begin → three points → finish → Undo (three hollow) → Undo (two, second active) → Redo (three, third active) → Redo (completed selected). Assert exact point order/segments, stable ID, no duplication and history availability. A second two-point journey must produce Escape1 editable/hollow and Escape2 completed/selected with zero height accepted. Test atomic add_path separately to preserve its one-step history contract.

Cover invalid/out-of-extent/too-many points; one-point finish; double finish; redo branching; bounded-history cleanup; explicit discard; failed external mutation preserving draft; successful external mutation invalidating it; remote replacement and stale pointer/finish; save/export/preview guards and dirty discard acknowledgment. After reload there is no restored draft because this packet does not persist one.

Root then compares actual GUI pointer states against UI-009/010: insertion/rubber band, Done-selected, Undo1/Undo2/Redo1/Redo2, Escape1/Escape2. Record visual differences, particularly unsupported node-toolbar controls. Run applicable controller/session/adapter/GUI tests, fmt and strict all-target/all-feature Clippy. No VM/device interaction is needed during implementation. Full path editing and complete Studio UI parity remain backlog.
