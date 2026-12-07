# Mark area

Lasercraft follows Studio’s flag beside Distance, four-shape chooser and crosshair capture workflow. Marked regions describe material placement; they do not become artwork or cutting paths. The offline workflow is implemented and verified through actual GPUI input and attached CLI/MCP against the independent simulator; see the [delivery evidence](https://github.com/ricnewton/lasercraft-evidence/tree/main/verification/mark-area-20261016). Trusted real-device admission is described below; physical capture qualification and remaining visual fidelity are separate work. Existing model-only marking tests do not qualify this workflow.

## Shared controller contract

GUI, attached CLI and MCP use `mark_area_open`, `mark_area_start`, `mark_area_select_mode`, `mark_area_status`, `mark_area_undo`, `mark_area_end`, `mark_area_done`, `mark_area_cancel`, `mark_area_select_region`, `mark_area_delete_region`, `mark_area_preview` and `mark_area_delete`. Existing `marking_*` model-only APIs retain their contracts.

Opening requires the current document/revision and connection epoch. Draft actions require `marking_id` and `expected_marking_revision`; region actions also require `region_id`. Committed overlay actions require an overlay ID and expected overlay revision. Adapters cannot inject capture points or select a transport through an arbitrary JSON flag. Admission comes from the supported typed device profile, observed identity and retained instruction ownership.

The normal M1 lifecycle is exit → enter → Guide. Shape selection and Start are local; captured points arrive from the retained instruction session. Undo removes a temporary point. End creates a reviewed region without releasing the reservation. Several regions may be captured in the same modal. Done publishes the replacement overlay set only after exit acknowledgement. Cancel discards the draft after acknowledged exit and preserves earlier committed overlays. Uncertain exit retains an explicit failure and retires the affected instruction generation.

Start and End remain pending until the worker publishes their capture barriers; queue admission is not completion. After failed ownership has actually retired, an explicit local discard may clear the failed draft without sending or replaying an exit. It must preserve the failed wire result and earlier committed overlays, and report local retirement separately from acknowledged cancellation.

Publishing after acknowledgement is an intentional local recovery rule. It is not a claim that Studio stores its data at that same boundary.

## Geometry and presentation

Rectangle captures two opposite corners. Polygon captures discrete points and closes on End. Line captures two points and remains open. Points use the source-derived one-decimal normalization. Coordinate/resource budgets remain enforced; source descriptor admission and finite projection are distinct.

The ordinary entry is the flag next to Distance with a “Mark area” tooltip and keyboard focus. The modal uses “Mark processing area”, a shape chooser and a separate “Start marking” action. Capture guidance and points sit beside the bed preview. Undo and End stay available near capture; Cancel and Done remain reachable when the point list scrolls. Closing unfinished capture asks for discard confirmation. Protocol details stay outside the ordinary journey.

## Remaining capture-view fidelity

Studio's [rectangle capture reference](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/simulator-studio-marking-trial-01/rect-start01.png)
uses a **Marking mode** dropdown. The capture view now uses that control;
the initial four-shape chooser remains separate. Actual pointer/keyboard and
attached CLI/MCP verification are in [the mode delivery evidence](https://github.com/ricnewton/lasercraft-evidence/tree/main/verification/mark-area-mode-20261017).

Studio disables selection while temporary points exist. Zero-point Collecting can
change mode without clearing regions or restarting ownership; Undo to empty
restores selection. The typed action takes `marking_id`,
`expected_marking_revision` and `shape`; authoritative `can_select_mode` is
separate from `can_start`. Queued points reconcile under the same Session lock
as mutation, with live owner validation held through commit.

The exact first-point/Undo interaction still needs a native Studio reference
observation; source-derived behavior is not that observation. Simulator-backed
native tests cover selection, one activation, dismissal/focus, next-region
transition and persistent actions at 1100×740 and 1400×900. Ordered point/arrow
instructions and guide arrangement are implemented in the capture-guide
increment: independent point/arrow diagrams, fixed or growing Point rows,
valid temporary outlines, a fitted bed, help interaction and persistent footer.
Its [verification record](https://github.com/ricnewton/lasercraft-evidence/tree/main/verification/mark-area-guide-20261017) distinguishes
software checks from native acceptance. The original device-button illustration
remains a visual gap; the current panel uses explanatory text.

## Continuous capture

The [continuous-capture contract](mark-area-continuity.md) defines the retained
reservation and sequence boundaries. Start is offered once in Guide; successful
End appends a region and resumes capture without another Start.

The owner-reported empty-result failure on 25 October 2026 supersedes the older
source-parity rules for destructive validation and empty confirmation. End now
requires enough accepted points (two for Rectangle/Line, three for Circle/Polygon).
A refused or invalid End retains the points for correction; boundary warnings
return `retained_warning`. The view shows the accepted point count.

Done requires zero temporary points and at least one completed finite region.
The shared store checks this at admission, at the exact sequenced boundary, and
before publishing an acknowledged exit. Empty or nonfinite-only confirmation
cannot replace earlier overlays. A late accepted point still blocks exit and
remains available. Cancel preserves earlier overlays; explicit Delete marked area
remains the way to clear them. Reopening preloads prior completed regions, so Done
can retain those even when no new region has been captured.

Existing zero-area path descriptors and nonfinite Circle descriptors remain
separate from finite projection; this change does not claim a full geometry-policy
revision. Original source execution and older delivery records remain historical
evidence for their versions. Current recovery evidence is in
[the incomplete-marking repair](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/marking-incomplete-recovery-20261025/README.md).

## Evidence and limits

The independent source corpus is [vendor marking contract](https://github.com/ricnewton/lasercraft-evidence/tree/main/verification/simulator-vendor-marking-contract-01). The simulator’s request, ownership and operator behavior is specified in [Studio vendor marking adapter](../protocol/simulator/studio-vendor-marking.md). It runs separately and does not share production codecs or geometry reducers.

Guide ignores point notifications. End/Done pause consumption at a tagged boundary and resume without draining post-boundary frames. Local barriers preserve already accepted point ordering. The vendor notification has no capture token, so an externally delayed old notification released after Start can be indistinguishable from a new point; arbitrary replay discrimination is not promised.

Simulator acceptance must cover all four shapes, region selection/deletion, Undo, End, Done, cancellation, stale guards and failed ownership. Native acceptance additionally requires actual pointer/keyboard entry through the flag, matched Studio states, minimum and larger viewports, tooltips, focus, scrolling and persistent actions. Attached CLI and MCP are tested as real processes against the same live state.

These tests do not establish physical point coordinates, calibration or firmware acknowledgement schemas. The initial implementation admits the supported, explicitly authorized simulator profile; private physical Mark area dispatch remains refused until its attended authorization and device contract are qualified. This is an outstanding delivery limit, not a completed hardware feature. Real-cutter qualification remains separate and attended.

## Flag and passive retention correction — 21 October 2026

Committed material-region overlays survive connection retirement in the current
session. They remain passive guides: retirement still invalidates automatic
Distance and prepared authority, and fails any active capture. Existing document
replacement invalidation remains. This corrects the owner-reported disappearing
region after processing.

The flag replaces the extra sidebar Marking panel. With regions present it
opens Mark area, Preview marked area and Delete marked area; deletion confirms
and clears the complete set through `mark_area_clear` with the confirmation's
captured overlay revision, refusing active drafts or stale/exhausted revisions.
Preview enters the guarded vendor reservation and shows retained regions.
Offline local deletion remains available. See the source scope and pending
native checks in [the repair packet](https://github.com/ricnewton/lasercraft-evidence/tree/main/verification/mark-area-flag-retention-20261021).

## Trusted real-device admission — 24 October 2026

Explicit Mark Area now admits an already authenticated, connected Guest M1 Ultra
20 W owner bound to its configured endpoint and certificate pin. It does not
require or grant simulator authority. Before the vendor exit/enter lifecycle,
fresh runtime and reset-interrupt reads must establish idle and completed homing.
A correlated readiness refusal keeps the healthy connection and permits local
failed-draft discard; malformed or ambiguous replies retain failure handling.
Epoch, source revision, owner and operation exclusion remain enforced. Physical
capture qualification is separate from this source-backed implementation; see
[the real-device readiness audit](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/real-device-readiness-20261024/README.md).

## Post-exit regression gate — 25 October 2026

Changes to marking or retained connection polling must keep these ordinary
`cargo test` regressions passing: the engine-harness marking journeys against the
in-memory simulator (`verification/src/engine_harness/marking_tests.rs` and
`marking_sequences.rs`: negative and backward points, Done, Cancel and reopen,
held points, host abort and reconnect, sheet retention), the transport's
`vendor_marking_outside_points_keep_owner_for_end_done_cancel_and_reopen`, the
simulator's `reported_edge_point_preserves_model_position_and_marking_owner`,
`marking_ui::tests` and the in-process Mark area panel test in `src/ui_tests.rs`.

Checking only immediately after Cancel is insufficient: background polling
resumes after ownership is released. Finite out-of-bed passive telemetry must
not retire that owner or grant geometry authority. Simulator acceptance is
regression evidence, not a claim that all physical firmware timing is covered.

## Signed capture and shared bed — 25 October 2026

Original M1 capture accepts signed coordinates without a bed-range filter.
Retain the first signed point and apply the source rounding/deduplication/last
point replacement rules. Source-executed evidence is in
[the attended diagnosis](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/marking-attended-debug-20261025/sleep-contract.md).
P_SLEEP is admitted by marking/measurement readiness; other guards remain and
P_ERROR stays refused. Generic process/framing idle admission is unchanged.

One confirmed set of regions belongs to the design's physical bed and is shown
on every sheet. Sheet activation advances stale-action guards but preserves
region IDs and geometry. Workspace restart saves one whole-design-bound passive
snapshot; historical per-sheet snapshots are not merged.

Distance is session-only and reused across sheets for the same material
identity, thickness and software target while observed device setup is unchanged.
The cache is bounded to 64 material keys. Unknown materials never share Distance
across sheets. Measuring before selecting the first material on the same sheet
remains supported. Material Undo/Redo participates in the same transition.
Connection/setup change clears cached reuse; existing active-sheet admission
remains independently guarded. New/replaced projects reset the cache.

## Completion and explicit addition — 25 October 2026

Mark area begins a replacement draft by default. The previous confirmed bed
markings remain intact until successful Done/exit; cancellation or failure never
clears them. Add another marked area in the flag dropdown explicitly preloads
the current regions for addition. Preview also preloads without replacement.
Multiple End operations within an explicitly chosen capture remain supported.

Done is available whenever the current points can form a valid region, as well
as when a completed region exists with no partial points. It completes the
current region and exits in one operation using the final drained sequence
boundary. Incomplete/invalid points remain editable and cannot confirm an empty
area. The shared mark_area_open API defaults include_existing to false; true
is the explicit additive/preview choice.
