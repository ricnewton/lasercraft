# UI-015: Process, prepared view and Back

Approved bounded contract, 10 October 2026, root coordinator and Astra. Implements the next ordinary preparation workflow using [JOB-010](JOB-010-manual-processing-distance.md), the observed Process entrance and prepared view, and static preview layout. Reference feature/UI parity remains the release target; the explicit local limitations below are not replacements for missing reference features.

## Shared preparation boundary

Use the canonical local typed helper:

```rust
SessionHandle::prepare_job_snapshot(
    &self,
    expected_document_id: &str,
    expected_revision: u64,
    context: PlanarJobContext,
) -> Result<PreparedJobSnapshot, ActionError>
```

`PreparedJobSnapshot` fields are `job: PreparedPlanarJob`, `summary: JobPreparationSummary`, `session: SessionMetadata`, and `document: Document`. Under one existing session lock, validate both guards, reject unfinished Vector editing, prepare once with the existing controller, build the summary using the same helper as CLI/MCP, and capture the source document/metadata. Errors use existing stale/validation/unfinished-Vector conventions. No document mutation, history, dirty flag, saved path, selection or revision change.

The GUI takes `job.processing` and source document for drawing, summary for accepted context and result identity, and session for invalidation; it may immediately drop raw G-code. Do not compile a second differently configured preview. This helper is in-process only: existing `prepare_job` and `export_job_file` IPC remain bounded summary interfaces, with no new payload allowance or raw job API.

## Explicit local setup

Replace the inert Process footer with a functional **Process** button. Keep ordinary **Preview** separate. In the design sidebar expose a compact **Offline setup** section:

- **Distance (mm)** starts empty. Require a finite number in 0–33; it becomes `manual_distance_mm:Some(value)`. Automatic measurement is not offered.
- **Material category** starts unselected; choose **Wood** or **Plastic** for the builder's characterized accessory deduction category. This is an explicit local category, not a claim of Studio material preset or measured material identity.
- **Coordinates** visibly selects **Document coordinates (0, 0)** by default or **Explicit offline offsets**. The first uses `PlanarTranslation::document_coordinates()`; the second shows X/Y offset fields, initially zero, accepts finite values and uses the existing explicit-offline provenance. Never supply 29 implicitly or call either choice calibrated.

The profile remains the named neutral offline M1 Ultra20W profile. Briefly identify setup as manual/offline; no confirmation modal or device connection requirement is needed. Inputs are local session UI state, not additions to the editable document schema. Retain them on Back and same-document edits; reset on document replacement. The prepared snapshot retains its accepted immutable context. A changed setup requires another Process action.

An empty design stays in Design with the observed no-design-elements message. A missing/invalid distance or category stays in Design and identifies the field. Invalid geometry, unfinished Vector or stale document guard also stays in Design without a partial prepared result. Cancel local incomplete pointer gestures before preparation; do not silently finish/discard a shared Vector or apply stale inspector text. The actual guarded controller decides validity.

## Prepared page

Process success enters a page distinct from the existing diagnostic Preview tab. At the observed sizes, use a 48px header with **Back** left and **Check before processing** centered; the content has a flexible pale center and a 288px right pane. At 1100px width retain that right width. Pane sections scroll above a fixed footer, so Start/Framing cannot be clipped by a tall section.

Initial center rendering is fitted **cyan source artwork outlines**, with separate contours and no artificial joins/travel lines. Use the frozen source document and established shared geometry helpers, including retained-curve layout contours. It is the initial artwork view, not a claim of exact native G-code simulation. Support visible zoom in/out and fit with bounded finite local view state; fitting handles zero-width/height straight paths. Do not copy vendor bitmap assets.

The centered bottom toolbar contains the reference **Preview Processing Path** affordance plus zoom/fit. This packet may leave the path affordance visibly disabled with a short unavailable explanation: the observed initial image mode does not justify inventing a playback implementation. Existing diagnostic Preview remains available from Design. Playback, travel-line semantics, speed controls and detailed path-mode fidelity remain explicit follow-up work, not a fake animation here.

Right pane organization:

1. **Basic Information**, including **Estimated time: Unavailable**. Do not display the fixture's31 seconds, a perpetual spinner, or derive a time estimate from cutting length/feed while presenting it as Studio's estimate. A compact offline-context description may show accepted distance/category/coordinate mode; detailed hashes/raw text do not belong in the ordinary page.
2. **Check before processing**, with **Baseplate / Riser base** and **Module** rows. Status is **Unknown — not checked** unless supported by a separately characterized current status source. Do not copy the reference's disconnected mismatch warnings as real findings about this cutter. Cached identity/runtime alone does not establish accessory or head readiness.
3. **Precautions**, with a small Safety disclosure stating this local preparation has not verified machine setup. Use normal expandable behavior; do not assert account training status, certification or completed safety checks.

Footer has separate **Framing** and **Start** controls, visible and disabled, with their unimplemented hardware meaning clear. No handler may call a device, upload, automatically frame or issue measurement. Do not substitute Export for Start or add a reference-looking Export button without evidence. Existing CLI/MCP file export stays available through its established explicit action.

## Lifecycle and concurrency

Back returns to Design, retaining selection and setup inputs without document/history changes. This is local UI policy consistent with the observed return; no native cache/reuse claim is made. Re-entering Process prepares afresh through the same helper.

Prepared mode must not process Design shortcuts, drawing/drag gestures, import completion or selection edits against the hidden canvas. Cancel a pending chooser before entering, or keep Process unavailable while it is pending; do not allow a delayed import to silently replace the prepared document. Normal application close still works with existing dirty-document handling.

Before drawing a prepared frame, compare current document identity/revision with the snapshot. Any document edit, Undo/Redo or replacement from attached CLI/MCP discards the prepared view and returns to Design with a concise “Design changed; Process again” message. Document replacement also resets local setup. Selection-only changes need not invalidate preparation because they do not change job geometry/settings. No stale result may survive a same-ID/revision race: the helper checks the expected guards atomically, and the GUI checks the returned snapshot before display. No automatic re-preparation or hardware polling.

## Ownership and acceptance

Root owns the typed session helper and shared-summary visibility only. Sol owns `main.rs` controls, lifecycle and focused GUI tests. A separate verification worker owns actual GUI journey evidence. Astra reviews the atomic snapshot/context and prepared-view lifecycle.

Acceptance must demonstrate:

- Native pointer input on a mixed artwork document: missing Distance/category rejects, explicit setup succeeds, source outlines render, Back returns, settings edit plus another Process produces a changed digest/plan.
- The GUI snapshot summary equals attached CLI and MCP `prepare_job` for the exact context/document, including distance and coordinate provenance. Preparation/Back leave metadata, dirty state, selection and history unchanged.
- At 1920×984 and 1100×740, header/right pane/footer/toolbar remain usable, fitted contours are independent, and no fake31-second/readiness result appears.
- Attached geometry/settings edit and document replacement invalidate the page; setup reset on replacement; unfinished Vector and stale helper guards reject. Design shortcuts/pending chooser cannot mutate a hidden prepared document.
- Distance0/33 and invalid/nonfinite/out-of-range input follow JOB-010; visible offsets are the actual context, with no hidden29. Explicit-offset processing changes the typed plan while initial artwork remains identified as the source image view.
- Framing/Start cannot activate and no network/device/VM/native generation is involved in implementation tests. All accepted job qualification flags remain false.
