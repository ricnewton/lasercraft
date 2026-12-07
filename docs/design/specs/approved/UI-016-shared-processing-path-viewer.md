# UI-016: shared detailed processing-path viewer

Approved bounded implementation contract, 10 October 2026, root coordinator and Astra. Extends completed UI-015. The next packet is **Process → Preview Processing Path → Play/Pause/seek/speed/trajectory → Back**, controlled through the same GUI-owned controller and attached CLI/MCP. It does not enable device operations. The retained static engine trace and isolated parser oracle settle the functional timeline. No further native generation is needed.

## Evidence and supported timeline

Installed viewer bindings establish Play/Pause (initially stopped), distance-based progress, seek pausing, speed choices 0.1/0.2/0.5/1/2/5/10/20/40x (default1), trajectory initially shown, zoom/Fit, and play-at-end resetting progress to zero. The only-current-task checkbox is absent for one laser task. The path button sends the existing generated laser file through the viewer bridge; it is not Framing.

The current `ProcessingDocumentPreview` contains per-object **cut outlines**, repeated-pass counts and their cutting lengths. It deliberately omits approach/return rapids, manual Z and general setup/tail movement. Therefore its total processing length must not be relabeled as the reference viewer's `motions.totalDistance`.

The full installed parser and render-engine trace now resolves the functional dependency. The initial implementation uses the **default planar LINE** path produced by our own supported job builder. No new native generation or reference UI replay is required to implement the characterized behavior. Exact visual comparison of the detailed path screen remains a later screenshot check; it is not a blocker to the shared controller.

### Timeline construction

Follow the actual prepared job command sequence, not just cutting outlines. A narrow typed emission helper shared with `job.rs` is preferred. A bounded private reader of **only our freshly generated text** is also acceptable if it is smaller and guarantees identical command sequencing; it must not add a public arbitrary-G-code/file/URL loading API.

For the supported builder grammar:

- Absolute XY begins undefined. General head feed and Z-only words cannot establish a point until both X and Y have been supplied. The first accepted XY point has distance zero: do not invent a machine-origin approach segment.
- Apply current `blockConfig` offset only to explicitly supplied axes when `useOffset:true`. Thus an emitted X minus29 with block offset29 is displayed back in source coordinates. Retain the last displayed axis when a command omits it. `useOffset:false` disables additions for subsequent explicit axes; the final explicit XY0/0 is a genuine displayed return to origin.
- Preserve accepted G0/G1 positions after initialization, including repeated-pass approaches and final tail motion. Comments such as `# motion_end` do not terminate this viewer; the supported builder contains no `# END`. Unrelated M/G configuration words add no path geometry.
- Default planar point Z is0 regardless of manual Z words. The manual Z preamble can produce a stationary point, but adds no visual Z distance. Do not claim physical three-dimensional focus simulation.
- Mirror the characterized parser acceptance/dedup rule if retaining its point stream: compare incoming double coordinates with the previous stored Float32 point, then store Float32 coordinates. **The visible LINE timeline recomputes segment length between these stored Float32 endpoints**; do not use the parser's incoming-double cumulative distance. Retained stationary points contribute zero distance. Reject nonfinite Float32 conversion rather than corrupt the view.
- Each segment inherits the destination command's work/travel classification and power; do not color the segment using its preceding command. G0 is travel; G1 is work for this builder. The work grayscale is `1-clamp(style_token,0,1000)/1000`; normalized full-power tokens1000 render black. Zero-power work is invisible but still belongs to the timeline. G0 travel is hidden entirely when trajectory is off, with its distance unchanged. Exact light-theme idle color remains uncharacterized: use a visibly distinct subdued travel color as local presentation policy, not a claim of pixel parity. Unsupported explicit style/3D/arc/remapping modes cannot be silently treated as this supported neutral builder profile.

The retained JOB-010 comparison has27 accepted parser vertices, independently predicted and subsequently reproduced by root's isolated installed-parser-class oracle (no full module or device calls). Its parser total792.431147238598 and rendered LINE total792.4311244550873 are distinct quantities; the viewer must use the latter corresponding layer. The parser records are execution evidence; the rendered total is independently reconstructed from static `ObjectsGroup.addLine` behavior, not a live renderer measurement. These constants are fixture assertions, never hardcoded output geometry.

Evidence: isolated parser observation, [27-record parser fixture](../../../../tests/fixtures/specs/draft/fixtures/JOB-011/parser-observation.json), and [render-distance static reference](../../../../tests/fixtures/specs/draft/fixtures/JOB-011/render-distance-reference.json). The two fixture types must retain their different evidence labels in tests and verification reports.

No native planner order is inferred: the timeline shows our actual document-order prepared file. Retained curve paths remain the compiler's reported approximation. Parsing is a viewer operation only and cannot cause transmission, file reads, macro evaluation, external resource loading or device commands.

## Shared transient owner and API

Add one `PreparedPlayback` state owned by the existing shared Controller, independent of its old `simulate_next` state. Retain immutable source document, accepted context, compact prepared summary and typed timeline/geometry, plus mutable view/playback state. Do not retain a second unbounded G-code string or expand identical pass geometry unnecessarily. Existing `prepare_job` stays a read-only summary action; it must not change an already-open viewer.

Canonical new actions:

```text
begin_prepared_preview {context}
get_prepared_preview {}
control_prepared_preview {
  expected_generation,
  expected_control_revision,
  command
}
```

Frozen implementation interface (root and core worker, 10 October):

```rust
Controller::begin_prepared_preview(context) -> Result<PlaybackSnapshot, PlaybackError>
Controller::get_prepared_preview(&mut self) -> Option<PlaybackSnapshot>
Controller::control_prepared_preview(
    &mut self, generation: &str, control_revision: u64, command: PlaybackCommand,
) -> Result<Option<PlaybackSnapshot>, PlaybackError>
Controller::prepared_preview_local(&mut self) -> Option<LocalPlaybackView>
Controller::invalidate_prepared_preview(&mut self)
```

The action result envelope is `{"prepared_preview": SNAPSHOT_OR_NULL}` for all three actions. The local view carries `source: Arc<Document>`, `timeline: Arc<PlaybackTimeline>`, `snapshot`, and the exact existing `JobPreparationSummary`. Session's `prepared_preview_data` acquires its mutable state lock once for this view. Getters may settle the single clock; this does not make them document edits. Object/pass/motion IDs are optional when the current position is outside an object. Pass indices and destination-record motion indices are zero-based. Automatic progress/end transitions do not increment control revision; otherwise polling itself would invalidate controls. Explicit changed commands do increment it.

`command` is a closed tagged enum:

```text
{kind:"show_artwork"}
{kind:"show_path"}
{kind:"play"}
{kind:"pause"}
{kind:"seek", distance_mm:NUMBER}
{kind:"set_speed", multiplier:NUMBER}
{kind:"set_trajectory", visible:BOOLEAN}
{kind:"close"}
```

Mode transitions are explicit: artwork→path resets progress0, paused, speed1 and trajectorytrue, matching path-load defaults. Repeating show_path while already in path is a no-op. `show_artwork` pauses/resets those fields and returns to the original frozen image (a local API convenience, not an additional observed reference button). Play/pause/seek/speed/trajectory commands require path mode; reject them in artwork mode without changing controls. Close works in either mode. GUI need not add a show-artwork button absent reference evidence; Back closes the whole prepared view.

Use strict serde types and MCP one-of schemas; reject extra fields, nonfinite values and unsupported speeds. `begin` calls the existing controller job preparation once, builds the timeline, installs only on complete success, and returns a bounded snapshot. It requires `manual_distance_mm:Some` for this ordinary viewer workflow; existing preparation diagnostics retain their optional distance behavior. Default mode is artwork, paused, progress0, speed1, trajectorytrue. A successful begin creates a new opaque generation and control revision0; context changes require another begin. Failed begin preserves the previous viewer.

The snapshot and shared owner also carry `full_path_visible: bool`. The retained renderer shader hides future fragments by clip distance, but the initial `resetToStart(true)` explicitly shows the full path. Therefore begin/reset-to-path sets this flag true; explicit seek sets false even at distance0; the first positive-elapsed playing update sets false. Pause, speed and trajectory preserve it; show-artwork resets it true. Natural clock updates do not change control revision, while an explicit seek0 that changes this flag does. The GUI draws the full timeline only when true; otherwise it draws completed segments and the active partial segment ending at the shared `position`, using `motion_index` as the destination record. There is no GUI-owned “has played” flag or second distance interpolation. Static anchors are reset11732575, seek11732284, updateProgress11755128 and the line-fragment shader in the pinned full viewer member; the ordinary renderer itself has not been executed in this research slice.

The return snapshot is at most16KiB and includes generation/control revision, accepted context, job digest, mode, play state, current/total distance, speed, trajectory visibility, current object/pass/motion identifiers and current typed position when applicable, plus the existing false qualification flags. No per-object arrays, raw job text, ZIP or base64 go through IPC. Expose `distance_mm`/`total_distance_mm` for this planar model and `position: {x,y,z}` with z0; explicitly identify `planar_xy` projection in the snapshot.

A local typed session getter supplies frozen source and timeline geometry from the same owner for drawing; it is not exposed as another public bulk tool. GUI Process uses `begin`; clicking Preview Processing Path uses `show_path`; GUI Back uses `close`. Attached CLI/MCP controls therefore visibly affect the same GUI viewer. Standalone CLI stream can begin/control/query its own controller; one-command invocations retain the existing independent-process semantics.

Attached begin and controls require current document ID/revision under the session lock. Controls additionally require current viewer generation/control revision so a delayed seek/play cannot affect a newly prepared job. Queries need no mutation guard. There is no upload permission token or prior-export requirement. Changed controls increment only control revision; true no-ops leave it unchanged. Closing removes the viewer; controls issued with no active viewer return `no_prepared_preview`, and mismatched active generations/revisions return a stale-view error. `get` returns an explicit null/absent viewer when closed. Do not recycle generation values.

## Clock and concurrency

Use one controller-owned monotonic clock anchor. GUI repaints and CLI/MCP queries evaluate the same elapsed time; GUI frames do not each submit an additive advance. This prevents double advancement from multiple clients and makes Play useful through automation without an open GUI. Tests use an injected time or private explicit-time methods, not sleeps or a second production clock API.

Before pause/speed/seek controls, settle elapsed progress once. Seek validates its finite inclusive0..total range, pauses, and positions exactly at that distance. Play from the end seeks to zero then runs; reaching the end stops. Speed applies only to visualization, not physical feed settings. Use nominal advancement `60.0 * multiplier * elapsed_seconds` in displayed model-distance units, independent of F/feed words. The reference scheduler runs30fps (10 while hidden) and may skip late frames; reproducing scheduler-dependent dropped elapsed time is not required. Our single monotonic continuous evaluation is an explicit local scheduling policy around the characterized base rate. Do not pretend that elapsed preview time is machine execution time or a qualified processing estimate.

Passes remain object-contiguous and local document order remains declared; no native optimizer claim. Build a bounded prefix-length index and interpolate within the active segment rather than scanning all geometry on every repaint. Check count and cumulative-length overflow before allocation. Set an explicit local cap of262,144 accepted point/event records; retain current document/compiler limits. A prefix entry may refer to immutable unique outline geometry and a pass index, so repeated passes need not duplicate full geometry. Prefix scalars/indices may expand across passes within that cap. Reject over-limit preparation atomically, preserving the previous viewer. Zero-length records remain classifiable but seeking skips equal-distance runs deterministically to the outgoing nonzero segment; at total use the final endpoint. For a zero-total viewer, play remains stopped and seek0 is valid. Never divide by zero or spin while skipping stationary records.

Document-changing Controller operations must invalidate the owner even in standalone CLI mode, including Undo/Redo; do not rely only on GUI polling. Viewer state never enters document JSON, undo snapshots, dirty comparison or document revision. Session revision changes (including the existing save-path policy) invalidate the viewer; document replacement also closes it. Selection-only changes do not. Invalidation occurs under the shared session lock so an attached query cannot return a still-current viewer for changed geometry. GUI observes closure and returns to Design. A new active Vector likewise invalidates if it changes the current revision. No stale background completion or secondary playback worker is needed.

## GUI scope

Reuse UI-015 header, information pane and disabled physical footer. Artwork mode remains the current source image. Path mode draws the shared typed timeline, shows Play/Pause, distance slider, exact speed list and trajectory toggle; no task checkbox for one task. Zoom/Fit are local camera state and do not affect playback progress, geometry or document revision. Shared view mode and playback controls are not duplicated in `main.rs` math.

Do not label rapid connectors as cuts. Retained curves use the existing bounded processing polylines, and preserve the reported approximation limits. Manual Z is represented only as the resolved timeline supports; an XY canvas cannot claim it displays a full physical three-dimensional tool trajectory. Do not parse displayed pixels or cached vendor previews.

## Implementation ownership and acceptance

- Sol core: new bounded playback module plus Controller state/methods and deterministic time/seek tests. Reuse typed compiler values; if exact serializer motion order must be shared, factor a narrow typed emission helper in `job.rs` rather than parse arbitrary text or duplicate independent command sequencing.
- Root: session locking/invalidation, strict automation/MCP actions, bounded snapshots and real attached-process parity tests.
- Sol GUI: replace disabled path affordance, render local typed geometry, wire shared controls and actual GUI journey. No controller clock or distance calculations in `main.rs`.
- Astra: review timeline semantics/numerics, stale controls and evidence limits before release.

Acceptance covers two objects, repeated open and closed paths, retained curves, nonzero offsets and manual distance; deterministic start/end/seek/speed transitions; no extra closure/cutting connectors; invalid/stale commands atomic; document/history unchanged by all controls; edit/replacement invalidation; same viewer generation/progress/control changes through actual GUI+CLI+MCP; bounded snapshots and maximum supported input behavior. No native regeneration, device connection, framing or upload in tests. Add exact JOB-011 accepted-point/line/command matching and independently reconstructed rendered total; compare paused GUI/CLI/MCP snapshots (running snapshots naturally differ with elapsed time). Test10pass indexing and stationary manual-Z/tail records, travel-toggle total invariance, play-at-end reset, all speed choices, malformed/stale controls and rejected over-cap input.

This packet approves functional planar playback and shared automation. It does not qualify vendor-renderer pixel parity, dropped-frame timing parity, machining duration, arbitrary G-code import, rotary/3D/arc display, multi-task filters or device execution. Those remain explicit full-parity follow-ups.
