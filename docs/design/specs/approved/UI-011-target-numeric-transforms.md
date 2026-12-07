# UI-011: numeric position and size for Shape and Group targets

10 October 2026. Approved for the bounded numeric implementation by Astra, under root's requested UI-014 packet. The product target remains full Studio feature/UI parity. This contract adds working X/Y/W/H controls to the imported-design workflow; it does not approve pointer translation, other resize handles, rotation, snapping or arbitrary multi-selection. Root is observing drag/persistence separately.

## Reference and supported behavior

UI-014 numeric observation records ordinary edits to the existing UI-013 rectangle/open-L/closed-triangle group in Studio 1.9.11/M1 Ultra plug-in1.9.36. The installed-source trace independently establishes selected-aggregate position/size dispatch and the common top-left anchor. The observed group retains leaf IDs, order, membership and closure; Studio internally changes transforms/world geometry while retaining local PATH data. Lasercraft continues storing equivalent world coordinates in v6, without claiming Studio project-format compatibility.

Independent acceptance geometry, in mm:

| Operation | Aggregate x,y,w,h | Rectangle x,y,w,h | L x,y,w,h | Triangle x,y,w,h |
| --- | --- | --- | --- | --- |
| Baseline |112.5,115,75,70|112.5,115,30,20|157.5,115,30,20|122.5,160,30,25|
| X=100 |100,115,75,70|100,115,30,20|145,115,30,20|110,160,30,25|
| Y=100 after X |100,100,75,70|100,100,30,20|145,100,30,20|110,145,30,25|
| W=90 unlocked from XY100 |100,100,90,70|100,100,36,20|154,100,36,20|112,145,36,25|
| W=90 locked from XY100 |100,100,90,84|100,100,36,24|154,100,36,24|112,154,36,30|
| H=105 unlocked from XY100 |100,100,75,105|100,100,30,30|145,100,30,30|110,167.5,30,37.5|

Each sampled numeric edit is undone as one aggregate geometry step. Redo Y restores the edited geometry. The lock state remains off/on respectively after undoing unlocked/locked width, so geometry Undo must not undo the UI's current lock choice. Post-transform settings-graph state and saved transform persistence were not captured in this numeric observation; preserving those in Lasercraft is a compatibility policy tested locally. Locked H uses the symmetric installed handler and existing single-rectangle ratio behavior; the table above is not a claim of a separately captured locked-H UI sample.

## Exact core interface

Expose these types and methods from `controller`, using the existing `SelectionTarget`:

```rust
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct TargetBounds {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PositionAxis { X, Y }

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SizeAxis { Width, Height }

impl Controller {
    pub fn target_bounds(&self, target: SelectionTarget)
        -> Result<TargetBounds, String>;
    pub fn set_target_position(&mut self, target: SelectionTarget,
        axis: PositionAxis, value: f64) -> Result<bool, String>;
    pub fn resize_target(&mut self, target: SelectionTarget,
        axis: SizeAxis, value: f64, lock_aspect: bool) -> Result<bool, String>;
}
```

`bool` reports whether document geometry changed. Shape targets transform exactly that leaf, including an explicitly addressed grouped leaf, preserving existing automation compatibility. Group targets resolve the current group's member IDs and transform all those leaves together. GUI hit-testing continues to resolve grouped members to their group. Do not infer a target from another client's current selection. Keep existing `group_bounds`, `set_bounds(id,...)`, rectangle width/corner APIs and result formats compatible; no persistence version bump or general affine-transform framework is needed.

## Geometry and transactions

For position, compute target aggregate bounds `(x0,y0,w0,h0)` once. Setting X translates all target world coordinates by `value−x0`, leaves Y untouched and preserves all sizes; setting Y is symmetric. For size, keep aggregate `(x0,y0)` fixed. Width changes use `sx=value/w0`, `sy=1` unlocked or `sy=sx` locked. Height changes use `sy=value/h0`, `sx=1` unlocked or `sx=sy` locked. Every vertex uses the **same** anchor: `x'=x0+(x−x0)*sx`, `y'=y0+(y−y0)*sy`. Rectangle origins and dimensions follow the same mapping. Do not scale each member independently about its own origin, which would lose the observed spacing change.

Validation and atomicity below are explicit local policy where not observed:

- Reject an active Vector draft, missing target, nonfinite input/result, negative position, nonpositive requested size, model-limit/page-bound violation, or unrepresentable/collapsed transformed geometry. The page is the document's editing extent, not an asserted hardware bed or Studio clipping rule.
- Translation supports zero-width or zero-height Paths. New collective resizing of a target whose aggregate width or height is zero returns a bounded unsupported/validation error; the static size path skips degenerate boxes and no corresponding numeric reference sample was observed. Existing legacy leaf `set_bounds` behavior is unchanged.
- Compare the requested axis to its current value before applying arithmetic. Exact unchanged requests return false, do not dirty the document, add history or advance revision; do not use a loose tolerance that discards meaningful small edits.
- Resolve members, build a complete candidate and validate/serialize it before assigning state. Any failure leaves geometry, groups, processing profiles, selection, IDs, import placement, dirty state and history unchanged. Check finite/representable rectangle far corners and every transformed distinct path edge; preserve an exact repeated closing endpoint and do not silently add/remove closure.
- On success preserve all IDs, group membership/order, per-mode settings/passes and typed selection. Commit one normal paired history entry. Undo/Redo restores exact document snapshots, selection and geometry; no new object allocation or import-placement advance occurs. Existing preview invalidation follows the document revision.

Use a small pure geometry helper if it improves shared validation, but do not add unused pointer-preview APIs or a transform stack. Root can extend the same operation after drag evidence is available.

## Shared adapters and GUI

Add actions `target_bounds {target}`, `set_target_position {target,axis,value}` and `resize_target {target,axis,value,lock_aspect}`. Targets use existing `{kind:"shape"|"group",id}` JSON. Position axes are `x|y`; size axes are `width|height`. Mutation results are `{changed:bool}`. All fields are required, schemas reject unknown fields, and mutations use existing attached document-ID/revision guards. The read action validates its target and has no document/history effect. GUI, CLI and MCP use these same operations.

Enable numeric X/Y/W/H on selected supported Shape and Group targets in the existing floating toolbar. Use actual aggregate values and current typed target; group controls must not modify an arbitrary member. Apply on the normal committed field event, one edit at a time. The GUI's aspect-lock choice is an explicit resize argument and remains unchanged by geometry Undo. This packet does not claim per-leaf or saved ratio-lock metadata parity; retain the existing UI lock policy rather than introducing an unobserved v7 field.

Input buffers capture typed target, document ID and revision from one rendered snapshot. Selection changes, remote edits, Ungroup or document replacement invalidate/reload them. A stale Enter must never edit replacement IDs or reinterpret a group value as a leaf value. Clear validation errors and refresh displayed values consistently with existing processing-input behavior. Unsupported degenerate size controls should be visibly unavailable or return the same bounded validation error; translation remains available.

## Ownership and acceptance

Sol core owns `model.rs` only if a shared geometry helper is needed, `controller.rs`, and focused core tests. Root owns session/automation/MCP/GUI integration, attached process tests, native GUI verification and commits. Astra reviews geometry, atomicity and stale-state handling. No worker uses the device or VM for implementation.

Core tests reproduce every row above from the original UI-013 synthetic geometry and inspect all member vertices, not just union bounds. Cover independent H and locked-H formula, Shape compatibility, zero-height translation, degenerate size rejection, nonfinite/overflow/page errors, exact no-op, one Undo/Redo, preserved IDs/groups/settings/closure, and unchanged import placement. Compare the observation's floating reconstructions with a stated tight numerical tolerance; history round-trips restore snapshots exactly.

Attached CLI/MCP tests must observe the same target bounds/result and shared history, including stale group after Ungroup/replacement. The actual GUI journey is Import → numeric X/Y → unlocked/locked W and H → Undo/Redo → save/reopen → Preview, using local settings and compiler output. Save/reopen and preserved process settings are regression acceptance, not new reference claims until root's separate observation is recorded. Keep existing grouped-import, processing and rectangle gesture regressions green. Pointer movement is a subsequent evidence-backed extension, not an excuse to delay this useful numeric workflow.
