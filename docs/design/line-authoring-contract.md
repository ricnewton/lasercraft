# Retained Line authoring contract

Approved bounded implementation contract,12 October2026. This extends the retained Rectangle/Ellipse editor through the existing shared controllers. It does not complete the parent Studio-parity goal or qualify device output.

## Evidence and scope

The independent [15-case corpus](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/studio-discovery/line-authoring-corpus/corpus.json) is authoritative for the qualified Line cases. Its expected cases are unchanged from the retained independently authored candidate;22 proof links point to byte-identical durable evidence. Independent review verified the corpus manifest and all proof hashes, plus44 round-trip packet pins. Historical failed observations remain retained.

Reference Line is distinct from Path/Vector, directed and open. Reverse-drag `json.x/y` is the bounding-box minimum; transform translation/offset is the directed start and `endPoint` is a signed delta. Zero endpoint components are real zeroes; serialized`.001` graphic bounds must not become geometry. Native creation visibly selects the Line with Score1%/20mm/s/pass1. Undo/Redo preserves object identity and geometry although Studio regenerates groupTag. Actual XS Save/Close/Open preserves ID/open type/signed endpoints; saved coordinates have six decimals and reconstructed derived values differ by at most the recorded2.842170943040401e−14. Generated vendor UUIDs/groupTags are evidence identity roles, not required Lasercraft values.

Studio reopened this fixture visibly unselected. Existing Lasercraft native document/selection round-trip behavior must remain compatible; do not silently change all project workflows to match this one observation. Record the selection-on-reopen parity gap separately. Native `.lasercraft` support is not XS interchange.

## Independent model and shared API

Add a distinct tagged `Shape::Line` retaining an application ID, `start` point and signed `end_point` delta. Reuse the existing finite point representation if suitable; define serialized meaning explicitly. The second endpoint is `start+end_point`. Bounds are componentwise minima and absolute extents, admitting zero width or height for nonzero axis-aligned segments. No implicit closure, artificial thickness or endpoint clamp is allowed.

Validate finite inputs and endpoint addition, nonzero segment, document bounds and existing resource limits. Tiny positive segments may exist through the public API; the5-unit drawing discard is an input-admission rule, not a model-space minimum length. Maintain finite checks before allocation and existing object limits. Native format becomes version15: genuine older documents migrate normally, but every pre15 branch must reject a newly introduced Line tag before decoding it into the new enum. Preserve existing Ellipse old-version protections and current version14 fixtures.

Use strict `create_line` arguments shaped as `start:{x,y}`, `end_point:{x,y}`, and required `expected_selection_epoch:u64`, matching `create_rectangle`'s checked-create convention. Reject unknown fields at both nested point and outer levels, null/missing epoch, malformed/nonfinite coordinates and degenerate segments. Attached requests additionally require existing document ID/revision guards; standalone commands use their own current document/selection epoch without fabricated attached authority. Return the created application ID through the usual action envelope.

Implement one Controller checked composition transaction: validate expected epoch and pending composition rules; create Line with default Score1/20/1; select its identity; commit one history entry and revision. Do not implement create followed by a second unguarded Select. Preserve legacy `add_rectangle`, `add_ellipse`, Path/Vector and imported SVG behavior. Inventory/help, CLI and MCP all route through the shared action; no caller-supplied gesture token or private finish override.

## Private gesture and GUI

Extend the existing private `ShapeDrawKind` with Line. Keep nonce/document/revision/selection authority in `ShapeDrawToken`, under the existing Session lock. Add a signed-endpoint `finish_line_draw` or equivalently typed finisher; the existing bounds-only `finish_shape_draw` must reject Line before consuming it. Likewise a Line finisher must reject Rectangle/Ellipse/resize tokens before consumption. Matching completion validates source and commits under one lock; cancellation, replay, duplicate release and stale layout/doc/selection cannot create an object or consume another gesture's token. Retain pending Save/Process/replacement/marking/first-write exclusion and read-only observations.

Enable the grouped-menu Line item and canvas-focused L shortcut. Freeze measured layout origin/scale/size/generation for the drag. Pointer release recomputes signed delta from the release position. Release-time Shift snaps horizontal iff `abs(dx)>abs(dy)`, otherwise vertical, preserving sign. Equal magnitude chooses vertical. Releasing without Shift after a snapped move must restore the release-derived diagonal.

Apply the source-derived graphics-bounds discard `width<5 && height<5` in the independent GUI's logical input coordinate system, documenting this mapping as local implementation of the source rule. At the observed294%/DPR1 scale,4×4 rejects and5×4/6×4 admit. Do not claim universal other-DPI Studio validation. Zero-length discards; zero-axis nonzero segments retain exact zero geometry.

Escape or focused tool switch finalizes the last accepted move through the same one-shot completion, before mouseup. A later mouseup at a different position neither changes the endpoint nor adds history. Keep focused numeric/Text input handling; do not capture their L/Escape. Reuse explicitly local outside/focus-loss cancellation with fresh-gesture recovery; do not label that policy observed Studio parity.

Render an open segment and use distance-to-segment point hit testing with a documented screen-space tolerance. A point inside its bbox but far from the line must not select it. Handle zero axes without division by zero. Keep correct shared group/selection/duplicate/translation semantics and signed direction. Explicitly refuse unsupported numeric expansion of a flat axis; do not invent direction. General Line rotation, endpoint editing, all handles and zero-axis numeric transforms are not required by this slice.

## SVG, preview and processing boundary

Export semantic open SVG `<line>` endpoints in absolute world coordinates or equivalent local endpoints plus transform. Relative syntax is not required for parity. Never append closure or relabel Line as Vector in previews/source attribution. Existing geometry, score, processing, framing and alternate-shell exhaustive matches must handle Line deliberately without widening device authority.

Ordinary Studio UI permits selecting Cut1/16/1 and Engrave1/80/1 with density60, then returning to Score1/20/1. This is settings eligibility evidence, not compiled output evidence. Preserve applicable shared settings architecture; do not silently substitute Score for another chosen mode or imply implemented Engrave fill. For this authoring packet, explicitly refuse unsupported Line processing paths with a useful explanation. Reusing an already-supported open-segment Score/Cut compiler requires independent direction/quantization/provenance tests and must remain labelled local compiler support, not observed Studio compiled equivalence. No new fill-engine work or device operation is authorized by this contract.

## Implementation handoff and acceptance

One coordinator owns Git. Assign one source writer a coherent core packet first: model/migrations, Controller/composition, automation/Session and strict adapters, plus mechanical exhaustive geometry/output handling. Preserve independent corpus literals; production-generated expected results cannot replace them. Review frozen source and relevant unit/integration tests, formatting and strict Clippy before GUI integration. Then assign the GPUI helper/main/menu/geometry packet against that frozen API, with final joint quality and receipts.

Required proof:

1. Literal signed forward/reverse, zero axes, release snap/tie/toggle, strict migration and overflow/resource cases. JSON and SVG preserve direction; one create/select/history transaction; wrong-kind/stale/replay zero-write cases; legacy fixtures and outputs unchanged.
2. Independent standalone and attached CLI/MCP real-process calls: strict schemas including nested fields, default settings, live shared identity/history, stale document/revision/epoch refusal, Save/New/Open and native format round-trip. No private tokens in schemas.
3. Actual private GPUI pointer/keyboard journeys at1100×740 and1400×900: menu/L, visible pending segment without document mutation, reverse/snap/threshold/zero-axis, true held Escape/switch before mouseup, changed late-up endpoint, next-tool creation, one-click Undo/Redo, segment/bbox hit discrimination, numeric/Text focus, cancellation/recovery and shared adapter observation. Bound waits to observed UI/controller state, not repeated-click workarounds.
4. Native Save/New/Open/fresh-process Open preserves the full document/identity/settings. Require both shared-document equality and visible restored filename/artwork before final capture. Compare matching-state Studio reference where qualified, and identify any deliberate local behavior and visual gaps.
5. Pin shell, source/binary/dependency/corpus/helper/map hashes, viewport, actual actions, failures and cleanup. Pure editor runs require empty simulator trace and no device writes. Keep all owned processes/runtime clean on both success and failure.

Open limits remain other-DPI threshold observation, zero-axis numeric transform rules, all Studio format/interchange behavior, reopened-selection workflow parity, compiled Engrave/Cut equivalence, broader Line/Vector/shape editing and physical accuracy. Acceptance of this packet is bounded Line authoring, not full application completion.

## Pure translation precision

Moving retained Line artwork changes its origin, preserving the stored relative
end vector bit-for-bit. Unit-scale translations preserve untouched coordinate
bits, including signed zero. Do not reconstruct a Line vector by subtracting
rounded world endpoints. Keep existing nonfinite, canvas and collapsed-component
rejections and whole-candidate atomic publication. Nonunit scaling remains a
separate operation. Undo restores the exact prior payload; an inverse floating
translation is not a replacement for Undo. The [precision verification](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/translation-precision-20261017/README.md)
covers previews, shared edits, group moves, persistence and real adapters.
