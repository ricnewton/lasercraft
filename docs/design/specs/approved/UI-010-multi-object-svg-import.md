# UI-010: multi-object straight-vector SVG import

**Groundwork approved for implementation by Astra review, 10 October 2026; GUI integration reviewed by coordinator. Closed-contour compilation remains provisional and is not enabled by this contract.** This revision freezes the parser, grouping, persistence and controller interfaces for the observed ordinary import workflow. Root owns dispatch and commits. No new VM, native-generator or device operation is authorized by this document.

## Evidence and approved boundary

UI-013 establishes the original three-object SVG import as three leaves (Rectangle, open L, closed triangle) sharing a saved group. Combined bounds x112.5..187.5/y115..185 match one translation(+102.5,+105)mm of source geometry. Studio shows Multi-selected and Ungroup. One Undo removes all three; Redo restores the same IDs, group and topology. After Ungroup and deselection, the rectangle is individually selectable at30×20mm with its Score1%/20mm/s/two-pass settings retained. Undo restores the group. Saving before Ungroup and reopening that saved project restores the same group, geometry and leaf IDs, within1.14e-13mm reconstruction residual.

The saved Studio profile graph binds all three leaves to one Score patch with repeat2. Lasercraft may represent the same effective settings per leaf; this does not claim equivalent internal profile-sharing semantics. Future per-member edits and mixed-value group display require an explicit policy below rather than invented linked-profile behavior.

The static trace independently establishes ancestor tags, persisted group state, world-transform preservation, aggregate placement and one history record. It supports broader grouping research, but translated/nested group UI behavior is not yet observed. This first executable profile accepts ordinary sibling rectangles and straight paths in one SVG root, preserving one common import group when there are multiple leaves. Explicit nested groups/transforms remain unsupported until the bounded follow-up; do not flatten them silently. This is not restricted to one fixture's dimensions or three objects.

The [UI-008 root/unit/viewBox and placement contract](UI-008-svg-rectangle-import.md) remains applicable. Current compiler diagnostics for rectangles and open Paths remain unchanged. Closed contours can be imported, rendered, selected, persisted and assigned settings; normal processing preview must still reject them clearly until the independent closed-contour oracle is reviewed. This is an intermediate integration boundary, not completion of the intended import-to-preview workflow.

## Pure parser, owned by the core worker

Add these public types/functions in `svg_import.rs`:

```text
SvgDesignCandidate { leaves: Vec<SvgGeometry> }
SvgGeometry = Rectangle { x_mm:f64, y_mm:f64, width_mm:f64, height_mm:f64 }
            | Path { points_mm:Vec<Point> }
parse_svg_design(&[u8]) -> Result<SvgDesignCandidate,SvgImportError>
```

All geometry shares one physical coordinate system before document placement. Retain original x/y and relative geometry; do not center candidates. Root viewBox and physical scale apply uniformly. Closed Z adds the exact subpath starting point once, unless it is already the terminal point. No repeated closing segment or implicit close of an open path. A candidate closed contour has at least three distinct vertices plus its repeated first point. Reject malformed/degenerate paths and consecutive duplicate vertices. Do not apply the installed near-endpoint tolerance to imported or legacy documents without a separate approved policy.

Support ordinary absolute/relative M/L/Z and repeated coordinate pairs, including implicit line pairs after M. H/V may be supported as straight-command normalization with focused tests; otherwise return explicit Unsupported. Accept one contour per path; reject a second M subpath, curves, arcs, nonfinite arithmetic, and unsupported geometry. Reject the whole file if any semantic child/attribute is unsupported. Do not ignore unrecognized content as the vendor parser may do.

Retain UI-008 root requirements: explicit positive same-unit mm or px dimensions, mandatory positive viewBox, matching physical aspect ratio and the established scale/72DPI policy. Rectangle and path fill/stroke validation share the existing supported profile; admitted root inherited presentation values must be resolved before child overrides rather than silently ignored. Nonsemantic comments/XML whitespace/declaration remain supported. A simple title may be ignored as documented metadata; no general unknown-element fallback, entities, DTDs or linked resources. Explicit g/transform is currently Unsupported; the ordinary root still creates the observed import group in the controller.

Limits:1MiB UTF-8 input;500 candidates;1024 points per Path including a repeated closing endpoint. Preserve full-document XML validation, finite arithmetic and static redacted errors. Controller adds existing document capacity, extent and2MB serialization limits. Resource-limit wording must not falsely describe all limits as the byte cap.

Keep `parse_svg_rectangle` and `SvgRectangleCandidate` compatible, including old rejection behavior. Reuse lexical/unit helpers where useful; the compatibility parser must not newly accept a path or multi-object file merely because its union is rectangular.

## V6 model: flat leaves and persisted groups

Keep `Shape` and its Rectangle/Path JSON unchanged. Exact repeated endpoint geometry represents the admitted closed contour; no global reinterpretation of old Paths is needed. Add required `groups:Vec<ShapeGroup>` to Document v6:

```text
ShapeGroup { id:u64, shape_ids:Vec<u64> }
```

Group IDs have their own typed namespace: nonzero, unique among groups, checked allocation. Members refer to existing shape IDs, appear in deterministic document order, are unique within a group, and cannot belong to two groups. Each group has at least two members. At most250 groups under the500-leaf limit. No nested groups in this revision. Reject null/missing/unknown group fields, dangling members, duplicates, singleton/empty groups and unknown document fields.

Strictly decode v1–v5 against their previous schemas before migrating to v6 with groups empty. Preserve geometry, IDs, extents and every effective process profile exactly; do not let old versions accept a groups field. V6 requires processing_settings and groups and rejects obsolete settings stores. New/save output uses v6. Failed load remains atomic under the existing controller/session contract.

Group membership is separate from per-leaf process settings. A group setting action copies the requested effective update to its members atomically; members retain both profiles independently. Ungroup never discards profiles or geometry. This is an explicit local representation policy matching the observed effective values, not Studio archive/profile-graph compatibility.

## Controller interface and paired history

Add:

```text
ImportResult { shape_ids:Vec<u64>, group_id:Option<u64> }
SelectionTarget = Shape { id:u64 } | Group { id:u64 }
Controller::import_svg_design(&[u8]) -> Result<ImportResult,String>
Controller::group_bounds(group_id) -> Result<(f64,f64,f64,f64),String>
Controller::group_for_shape(shape_id) -> Option<u64>
Controller::ungroup(group_id) -> Result<Vec<u64>,String>
Controller::group_processing_settings(group_id)
    -> Result<Option<ResolvedProcessing>,String>
Controller::set_group_processing_mode(group_id,mode) -> Result<bool,String>
Controller::set_group_process_settings(group_id,mode,settings) -> Result<bool,String>
```

`group_processing_settings` returns Some only when all members' full resolved profiles/mode agree; None means mixed, not defaults. Group mode changes preserve each member's retained values. Named-profile updates preserve each member's other profile and active mode, like existing setters. Validate every member before committing; an effective no-op creates no history/revision. Group setters and Ungroup reject unfinished Vector editing. None of these operations changes import placement.

Import reserves all IDs, computes the union of geometric bounds, translates every leaf together to the current import center, adds one group if leaf count>1, then validates and serializes the complete candidate. A single leaf stays ungrouped. Success commits one history entry and advances the existing nonhistorical import point once. Failure leaves all state untouched. Undo/Redo restores stable leaf/group IDs and selection without advancing or rewinding placement. Preserve the existing capacity/overflow/stale-document rules.

Selection becomes typed in the shared controller and paired EditorSnapshot. Add `selection:Option<SelectionTarget>` to the serialized editor state; retain legacy `selected_id` as Some only for a single Shape selection and None for a group. Never expose a group ID as selected_id. Keep existing selection_epoch behavior and add increments for imported/ungrouped/restored selection changes. A guarded controller selection method is needed for GUI hit-testing to select group_for_shape(id) when grouped; its final name may follow current session conventions. Selection changes are transient: no document revision, dirty state or history entry by themselves.

Ungroup removes the group in one history transaction, preserving all leaves/settings. The ungrouped post-action selection is cleared as a declared temporary local policy; the observed journey explicitly deselects before selecting a member. Undo restores the prior group selection. Do not claim the immediate post-Ungroup highlight matches Studio until separately captured. After deselection, clicking a grouped leaf selects the group; after Ungroup, it selects that leaf. Direct API edits by leaf ID remain available for existing automation compatibility and update only that leaf; mixed group state then becomes explicit.

Existing delete(id) removes the leaf, its processing assignment and membership. Dissolve a group if fewer than two members remain; paired Undo restores all of these. A dangling selection is cleared. This consistency rule is local policy; no new group-delete/transform/arrange gesture is introduced by this packet. Unsupported group geometry controls must remain disabled rather than editing an arbitrary member.

## Adapter and GUI boundary, owned by root

Keep old `import_svg`/`import_svg_file` actions and `{id}` result unchanged. Add `import_svg_design {svg}` and `import_design_file {path}` returning ImportResult. GUI ordinary Import uses the new action. Add corresponding group read/mutation actions using the concrete controller interfaces above. All document mutations use attached document-ID/revision guards, strict schemas and existing bounded file/chooser handling. Selection requests also validate their rendered document origin before changing ephemeral state.

Show aggregate bounds and Multi-selected for a group and enable the real Ungroup action. Group processing controls read the common value or clearly show mixed state; never display defaults as though they were common values. Captured input buffers include typed target, document ID/revision and mode so a stale group edit cannot affect replacement objects or an ungrouped selection. Shared CLI/MCP and GUI return the same transaction/result.

Maintain per-leaf rendering and source order; group boundaries do not connect toolpath contours or produce extra machine objects. Normal Preview rejects the pending closed contour with a bounded clear message until the compiler contract is extended; it must not silently omit the triangle or display a cached vendor preview.

## Acceptance and remaining compiler packet

Core tests cover exact fixture relative geometry, Z closure, general admitted root scaling, open zero-height segments, limits/malformed XML, one aggregate placement, one Undo/Redo, stable IDs, groups after save/reopen, ungroup/Undo, atomic group settings and mixed state, no-op history, deletion cleanup and strict v1–v6 migration. Existing single-rectangle import and JOB-001–004 APIs remain covered. Root adds native chooser → Multi-selected → group pass edit → Ungroup → rectangle select → Undo → save/reopen verification, plus attached CLI/MCP and stale-buffer/chooser cases.

Core worker ownership: `svg_import.rs`, `model.rs`, `controller.rs`, associated pure/core tests and necessary library exports. Do not edit processing/score compilers yet. Root owns `main.rs`, session/automation/MCP schemas, integration tests, reference actions and commits. Coordinate constructor changes in tests before touching another owner's file. Astra reviews core/API compatibility before final GUI integration.

The closed-contour oracle will authorize a separate bounded processing change: explicit traversal/closure, per-pass restart/settings, quantized-edge validation and independent endpoint/residual tests. No speculative optimizer, full serializer or physical execution is implied. Completing that packet is required before claiming the entire imported design can be processed in preview.
