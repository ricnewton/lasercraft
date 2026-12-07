# UI-017: shared multi-selection, Duplicate and nested groups

Approved 10 October 2026 by the coordinator and Astra for the bounded implementation below. Full Studio/M1 Ultra feature/UI parity remains the project target; this is one ordinary composition workflow, not full clipboard, layer or selection parity.

## Evidence and scope

UI-017 observation establishes Shift add/remove, insertion-ordered loose selection, repeated in-place Ctrl+D of two leaves, new clone IDs in document order, one-step duplicate Undo/Redo, ordinary Group, nested Group, outer-only Ungroup/Undo, deep Ctrl-click selection, clone-only active Cut power independence and saved nested reopen. Partial rectangular marquee selects the rectangle in both drag directions. Reference clone reconstruction has tiny floating-point residuals; our independent copy preserves its own geometry exactly.

Composition static trace supports keyboard routes, group-aware selection, independent clone/group ID remapping, contiguous stacking on Group, nested membership, and contour-based marquee. Source offsets/hashes and the distinction between observed and source-derived behavior remain in that note. Existing UI-013 and UI-014 supply group transforms/settings and persistence behavior. No new job-generation or device operation is required.

Implement the complete workflow for existing Rectangle, Path and CurvePath artwork: select multiple, Duplicate, Group/Ungroup, move/size and edit processing settings, Delete, Undo/Redo, save/reopen, then existing Process. Retain all current geometry restrictions. OS clipboard, cross-document Paste, visibility/locking/layers, attach/parametric/sticker groups, node editing and rotation are outside this packet. Their eventual parity remains required.

## v8 document forest

Keep `shapes` as authoritative document paint/processing order and keep world geometry and processing profiles on leaves. Introduce immediate children:

```rust
// model.rs; strict tagged serde, kind = shape | group
pub enum GroupMember { Shape { id: u64 }, Group { id: u64 } }
pub struct ShapeGroup { pub id: u64, pub members: Vec<GroupMember> }
```

The v8 wire format replaces each group's `shape_ids` with `members`; all other v7 fields remain. Validate unique nonzero IDs within each namespace, existing references, unique immediate children, at most one parent per leaf/group, no cycles and at least two immediate members per group. No parent field or redundant descendant list. Preserve immediate child order by their first descendant's document order. A group may contain other groups and loose leaves. Plain selection expands to the outermost containing group; explicit deep selection addresses the leaf without changing membership.

Retain existing shape/group/point/JSON caps. Add a checked maximum nesting depth of 32, total immediate membership cap `MAX_SHAPES + MAX_GROUPS`, and bounded iterative traversal or equivalent prevalidated depth handling. Reject malformed documents before controller replacement. v1–v7 retain their exact old admission rules; migrate each old flat `shape_ids` group to immediate Shape members. Old versions must not admit nested/v8 fields. Save normalizes to v8. This is Lasercraft persistence, not Studio `.xs` compatibility.

One shared resolver expands targets to unique descendant leaves in document order. Bounds, transforms, settings, export, deletion and duplication use it; nested membership never causes double movement, duplicate job inclusion or extra processing. Existing job preparation continues over `shapes` once.

## Selection and compatibility

Keep public `controller::SelectionTarget::{Shape,Group}`. Add authoritative ordered `selection_targets: Vec<SelectionTarget>` to `VectorState` and editor history snapshots. Existing `selection` is `Some(target)` only for one target, otherwise `None`; `selected_id` is populated only for a single Shape target. These compatibility fields must never drive new multi-selection behavior.

Selection targets form an antichain: deduplicate repeated targets and remove descendants covered by a selected ancestor. Preserve surviving target insertion order; do not sort transient selection globally. The observed Shift remove/re-add yields `[RECT,L]`, whereas Duplicate selects clones in source/document order. Derived `selected_shape_ids` may be exposed in document order but is not another authority.

Selection changes advance checked `selection_epoch`; no change is a no-op. They do not change document revision, dirty state, Undo history or prepared playback. New/load clears selection. An unfinished Vector rejects nonempty composition selection/edit requests using the existing finish/discard rule. Undo/Redo restores the full selection snapshot and advances the current monotonic epoch; never restore an old epoch.

## Frozen shared APIs

Use existing `TargetBounds`, `PositionAxis`, `SizeAxis` and `ProcessSettings`. New error type `CompositionError { code: &'static str, message: String }` uses bounded messages and existing validation/stale conventions. Exact Rust signatures:

```rust
pub enum SelectionChange { Replace, Toggle } // snake_case serde
pub struct DuplicateResult {
    pub shape_ids: Vec<u64>, // all newly created leaves, document order
    pub group_ids: Vec<u64>, // all newly created groups
    pub selection_targets: Vec<SelectionTarget>,
}
pub struct GroupResult { pub group_id: u64, pub selection_targets: Vec<SelectionTarget> }
pub struct UngroupResult {
    pub removed_group_ids: Vec<u64>,
    pub selection_targets: Vec<SelectionTarget>,
}

Controller::select_targets(&mut self, targets: Vec<SelectionTarget>, change: SelectionChange)
    -> Result<VectorState, CompositionError>
Controller::duplicate_targets(&mut self, targets: &[SelectionTarget])
    -> Result<DuplicateResult, CompositionError>
Controller::group_targets(&mut self, targets: &[SelectionTarget])
    -> Result<GroupResult, CompositionError>
Controller::ungroup_targets(&mut self, targets: &[SelectionTarget])
    -> Result<UngroupResult, CompositionError>
Controller::delete_targets(&mut self, targets: &[SelectionTarget]) -> Result<bool, CompositionError>
Controller::targets_bounds(&self, targets: &[SelectionTarget]) -> Result<TargetBounds, CompositionError>
Controller::translate_targets(&mut self, targets: &[SelectionTarget], dx: f64, dy: f64)
    -> Result<bool, CompositionError>
Controller::set_targets_position(&mut self, targets: &[SelectionTarget], axis: PositionAxis, value: f64)
    -> Result<bool, CompositionError>
Controller::resize_targets(&mut self, targets: &[SelectionTarget], axis: SizeAxis, value: f64, lock_aspect: bool)
    -> Result<bool, CompositionError>
Controller::targets_processing_settings(&self, targets: &[SelectionTarget])
    -> Result<Option<ResolvedProcessing>, CompositionError>
Controller::set_targets_processing_mode(&mut self, targets: &[SelectionTarget], mode: ProcessingMode)
    -> Result<bool, CompositionError>
Controller::set_targets_process_settings(&mut self, targets: &[SelectionTarget], mode: ProcessingMode, settings: ProcessSettings)
    -> Result<bool, CompositionError>

// Pure helpers exported from controller.rs for frozen GUI documents.
resolve_target_leaf_ids(document: &Document, targets: &[SelectionTarget])
    -> Result<Vec<u64>, CompositionError>
selection_target_for_shape(document: &Document, shape_id: u64, deep: bool)
    -> Result<SelectionTarget, CompositionError>
targets_bounds_in(document: &Document, targets: &[SelectionTarget])
    -> Result<TargetBounds, CompositionError>
pub struct MarqueeArea { pub min: Point, pub max: Point }
marquee_targets(document: &Document, area: MarqueeArea, deep: bool)
    -> Result<Vec<SelectionTarget>, CompositionError>
preview_targets_translation(document: &Document, targets: &[SelectionTarget], dx: f64, dy: f64)
    -> Result<Document, CompositionError>
```

Existing single-target/shape/group methods delegate to shared resolution and preserve their request/response shapes. Existing `ungroup(group_id)` returns the affected descendant leaf IDs as before, while shared selection now follows the new result. `targets_processing_settings` returns `None` for mixed full profiles; the GUI shows the observed different-parameters message, never a fabricated common value. Uniform writes affect each resolved leaf once and retain the other mode's profile. Preserving inactive local profiles across Duplicate is an explicit lossless local policy; only active Cut edit independence was directly observed.

Automation actions use the method names in snake_case, arguments `targets`, `change`, and existing axis/value/settings fields as applicable. Translation arguments remain `delta_x`/`delta_y`. Explicit targets do not silently read GUI selection. Attached effects require document ID/revision. GUI operations also supply `expected_selection_epoch`; under the same session lock require both the epoch and normalized targets to match the current selection before mutation. Omitted epoch allows explicit-target automation independent of selection. Present null/fraction/negative epochs and unknown fields reject. Standalone dispatch applies the same optional selection guard. Getters stay read-only. Bound target arrays before expansion.

## Operation semantics

**Duplicate:** reject empty input; normalize overlapping targets, copy each selected leaf exactly once in document order and append clones above existing artwork. Clone selected group subtrees with fresh IDs; a deep-selected individual leaf does not copy its ancestors. Preserve exact local geometry/affine values, both processing profiles, active mode and passes. Do not copy vendor `sourceId` into the document or alias mutable settings. Return/select copied root targets in document order. Copies are coincident, including repeated Duplicate; no import-centre update, search for space or +4 mm shift. One history entry; Undo removes the copies and clears selection as observed, while Redo restores their same IDs and selected state.

**Group:** require at least two normalized targets. Preserve selected inner groups. Remove those roots from existing parents, create one enclosing group and place it at the common document root; for a selection entirely within one immediate parent, retain that parent. Mixed-parent reparenting is a local structural policy outside the observed root fixture. Move selected leaves into a contiguous document-order interval at the former highest selected position, preserving selected and unselected relative order, as supported by the static trace. Select the new group. No geometry/settings changes. One history step.

**Ungroup:** selected groups lose one wrapper only; promote their immediate children into the former parent/root and select those children together with any selected loose leaves. Keep inner groups and all leaf IDs, geometry and settings. If no selected group exists, reject rather than inventing geometry. One history step for the entire operation. Undo restores wrappers and selection.

**Delete/reparent cleanup:** remove selected descendant leaves, their processing assignments and selected group wrappers. After removal/reparenting, recursively remove empty groups and promote a singleton group's sole child to its parent/root. This is an explicit local structural cleanup policy preserving existing minimum-member validation, not a claim about unobserved Studio child-deletion behavior. Preserve unaffected groups and never leave dangling references. Undo restores the complete document/selection.

All document operations build and validate a candidate before one commit. Check ID/count/depth/epoch capacity first. Failures and genuine no-ops preserve document, allocation/placement state, selection, history and playback. Successful document changes invalidate playback once. In-place clones need no new numeric quantization or coordinate reconstruction.

## Pointer and marquee

Ordinary click resolves the hit leaf to its outer selectable group. Shift toggles that logical target; Ctrl deep-click addresses only the hit leaf, as observed. Ctrl+A selects root groups and ungrouped leaves in document order. Empty ordinary click clears selection. Ctrl+D, Ctrl+G and Ctrl+Shift+G invoke shared Duplicate/Group/Ungroup, outside text-field focus and active Vector editing.

Use the pure bounded `marquee_targets` helper for GUI and tests, with finite, strictly ordered area min/max. It returns targets in document order without changing selection. Add the corresponding read-only automation action with `area` and `deep` fields; GUI applies the returned targets through guarded `select_targets`. Normalize drag endpoints; selection is not direction-dependent. The source area selector requires both screen spans greater than 5 pixels before area selection; use this threshold for GUI admission, with ordinary click handling below it. For supported artwork use strict broadphase inequalities on each axis: leaf minimum < area maximum and leaf maximum > area minimum. A zero-span leaf inside an area still passes these inequalities; do not require positive intersection width/height. Full layout-bounds containment selects a leaf. Otherwise test its actual rectangle outline, Path segments or shared sampled CurvePath contour against the rectangle, not only its bounding box. A marquee wholly inside an unfilled rectangle without touching its contour does not select it. Use no click-distance/stroke-width expansion. Degenerate horizontal/vertical leaf bounds must still reach segment testing when the segment lies within the area.

Use inclusive segment endpoints/rectangle boundaries after the strict broadphase and handle collinear segments deterministically. This last boundary convention, plus the use of shared sampled layout contours for curves, is explicit local policy: the source's imported point-containment details and curved/grouped edge cases have not all been executed. It is not a general exact intersection-parity claim. Existing UI-017 partial RECT cases must match in both directions. Expand hit leaves to outer group targets unless deep-selection mode applies; deduplicate before Shift toggle so a group touched by several leaves toggles once.

Held marquee/move stores frozen source document, document ID/revision, ordered selection/epoch and canvas transform. Release applies once through the shared controller; remote edits/selection changes, replacement, tool/mode changes, Escape, focus loss and accepted close cancel stale work. Overlay controls retain pointer ownership. Existing frozen translation preview/math extends to multiple targets; toolbar bounds follow the same candidate geometry. Do not create temporary persisted groups to implement a selection.

## Acceptance and ownership

Core owner: model v8 forest/migration, resolver, controller composition/history/settings and pure marquee/translation helpers. Root/adapters owner: strict automation/session/MCP schemas, guards, actual attached-process tests and integration. GUI owner: observed modifiers/shortcuts/toolbar/mixed-state presentation, marquee and multi-target layout, native verification. Astra reviews model, numerics, resource caps, evidence claims and stale lifecycles. Root owns commits and any future reference operation.

Required tests include v1–v7 migration and old-schema rejection; v8 cycles/shared parents/dangling/duplicate IDs/depth/membership limits; ancestor-plus-descendant dedup; insertion selection order versus clone order; exact geometry and independent active/inactive profiles; nested clone/remap, outer-only Ungroup, Group stacking and cleanup; one-step Undo/Redo including stable clone IDs and observed cleared duplicate-Undo selection; all-or-nothing ID/count/extent errors; no-op selection; stale epoch with unchanged document revision; no double processing of nested leaves; rectangle-interior versus contour marquee and zero-span paths.

The actual GUI journey must create/select mixed artwork, duplicate twice, edit only a copied leaf, group/nest/ungroup/Undo, move/resize the selected collection, save/reopen and Process. Attached CLI/MCP must share those selection/document changes and the GUI must display them. Include a curve among original-code regression inputs to ensure exact retained controls survive composition; the reference fixture itself is the observed L/RECT pair. Compare screenshots at matched viewport dimensions. All existing processing/job/viewer tests remain valid; no hardware operation or new native generator invocation is part of acceptance.
