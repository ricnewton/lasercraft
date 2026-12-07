# UI-012: selected-target pointer translation

10 October 2026. Approved bounded implementation contract, reviewed by Astra under root's UI-014 follow-up. Extend the numeric layout workflow to an ordinary primary-button move of a selected Shape or Group. Full Studio feature/UI parity remains the target; snapping, modifiers, rotation, resize handles and arbitrary multi-selection remain separate work.

## Evidence and limits

The UI-014 follow-up observes the imported rectangle/L/triangle group dragged from screen(707,430) to(767,460). Held and released screenshots show all leaves moving together. The released aggregate changes from `(100,100,75,70)` to approximately `(120.33255015362384,110.1662750768119,75,70)`: every leaf moves by the same delta, dimensions/topology/membership remain, and one Undo restores XY100. Redo/save/close/reopen retains the group and coordinates to the observed six-decimal serialization. This does not establish a universal pixels-per-mm factor, snapping rule or pointer behavior outside that sample. Lasercraft uses its actual rendered document transform, never a hardcoded295% label.

The [numeric contract](UI-011-target-numeric-transforms.md) and installed aggregate-translation trace establish the reusable world-coordinate operation. Preserve v6 world geometry and processing settings. Pointer lifecycle guards, invalid-boundary behavior and no-op policies below are explicit local correctness policies where not separately observed.

## Exact core interface

In the existing `controller` module expose:

```rust
pub fn preview_target_translation(
    document: &Document,
    target: SelectionTarget,
    delta_x: f64,
    delta_y: f64,
) -> Result<Document, String>;

impl Controller {
    pub fn translate_target(
        &mut self,
        target: SelectionTarget,
        delta_x: f64,
        delta_y: f64,
    ) -> Result<bool, String>;
}
```

The pure function reads only the supplied document, resolves the target there, and returns a fully validated candidate document. It never allocates IDs, selects objects, changes history, reads current controller state or performs I/O. It uses the same translation math/representability checks as numeric transforms, including preserved nonzero Path extents and representable rectangle far corners. Both deltas may be signed but must be finite. All target world vertices/origins receive the same delta; dimensions, relative geometry, exact closing endpoints, group/shape IDs, order and processing assignments are retained. Target Shape addresses exactly that leaf; Group addresses its complete membership. Flat Paths can translate.

A valid zero delta returns an unchanged clone. Missing targets and invalid source/candidate documents are rejected even for zero delta. Reject an out-of-page result, nonfinite/overflow coordinate or collapsed geometry atomically; page limits remain local editing policy. A nonzero delta that rounds entirely to unchanged geometry is an unrepresentable edit and returns an error, consistently with numeric transforms. Do not clamp individual leaves or drop invalid members.

Controller `translate_target` rejects an active Vector draft, calls the same pure function against its current document, returns false for the valid zero-delta no-op, and otherwise makes one normal history commit preserving typed selection and legacy selected_id. Prevalidate/serialize before assigning state. No failure/no-op changes document, selection, history, import placement, IDs, dirty state or revision. Undo/Redo restores exact paired snapshots. Reuse a small shared internal affine helper rather than duplicating math or building a general transform framework.

## Automation and atomic selection guard

Add `translate_target` arguments:

```json
{"target":{"kind":"group","id":1},"delta_x":20,"delta_y":10,
 "expected_selection_epoch":7}
```

`target`, `delta_x` and `delta_y` are required. `expected_selection_epoch` is optional, but when present must be a nonnegative integer fitting u64; reject null, fractional/negative values and unknown fields. Omission means an explicit-target edit independent of current selection, matching ordinary CLI/MCP APIs. Return `{changed:bool,document:Document}`, consistent with current geometry mutation responses.

When the epoch is supplied, compare both `controller.vector_state().selection_epoch` to it and `selection` to `Some(target)` **inside the same exclusive controller dispatch that applies the mutation**. A mismatch returns `selection_changed` without any mutation. Apply this guard in shared automation dispatch so both attached and standalone controllers have identical semantics; the local standalone editor state can also satisfy it. Attached mutation still requires existing document-ID/revision guards. Do not extend every LiveRequest or add another guarded action. Checking selection in GUI and then sending an unguarded mutation does not satisfy this contract.

## Gesture lifecycle

Only Select mode without active Vector/Preview admits this move gesture. Primary press on a rendered leaf resolves the existing group target when grouped; an ungrouped leaf resolves to Shape. If selection must change, use the existing guarded selection operation, then obtain one atomic document/editor/metadata snapshot and verify its document/revision still matches the rendered press geometry. Freeze that document, typed target, selection epoch, document ID/revision, pointer origin, canvas/page transform and view extents for the gesture. A stale rendered press cancels.

After the normal drag threshold, derive signed millimetre deltas from pointer displacement through the frozen transform. Every held preview calls `preview_target_translation` on the **frozen starting document**, never the preceding preview or live document. Render the returned candidate without updating shared state, revision, history or processing caches. The target's selection bounds follow the candidate. A simple click retains normal selection semantics and creates no geometry edit.

Cancel on Escape, focus/lost interaction, tool/preview change, selection or selection-epoch change, document replacement/revision change, or rendered transform change. A remote selection change is significant even when document revision remains unchanged. Returning to the same target after another selection must still invalidate the old epoch. Cancellation clears preview and never commits.

Primary release recomputes/validates the final candidate and submits exactly one `translate_target` action with frozen document ID/revision and expected_selection_epoch. Secondary release must not commit. The atomic adapter guard handles a change between the GUI's check and dispatch. Invalid final geometry leaves the original document intact and reports the bounded error; do not commit an earlier valid sample. During an invalid preview, show the original document plus error/invalid indication rather than a clipped or silently repaired design. Zero displacement produces no history. On success sync the shared document and retain target selection; numeric fields and processing Preview update through existing revision handling.

## Ownership and acceptance

- live_session: controller helper/method and focused core tests; coordinate refactoring of the existing private affine helper.
- automation_adapters: shared dispatch, optional epoch validation, session facade, MCP schemas and actual CLI/MCP tests.
- Root/assigned GUI worker: gesture/rendering integration and native GUI journey. Root owns commits and serializes VM/device work.
- Astra: independent final review of math, atomic guards, preview state and history.

Core tests compare every UI-013 member under the observed UI-014 delta, not just union bounds; verify candidate/source independence, repeated calls from one baseline (no accumulated motion), same result from pure preview/commit, one Undo/Redo, unchanged processing/group state/import placement, flat paths, signed deltas, no-op, invalid/collapsed/out-of-page atomicity. Existing numeric tests remain green.

Adapters test omitted versus matching/stale selection epoch, a selection-only transition with unchanged document revision, switching away/back, stale document/revision, unknown/null fields and no-op. Native GUI verification must show held preview leaves the attached document/revision unchanged; primary release changes all members once; Undo/Redo and save/reopen preserve results; Ungroup then moving one leaf leaves others fixed. Exercise remote geometry/selection/replacement during a drag, Escape, secondary release and invalid boundary release. Settings and independent closed/open processing Preview must remain correct. No new native job generation or hardware action is required for this editor packet.
