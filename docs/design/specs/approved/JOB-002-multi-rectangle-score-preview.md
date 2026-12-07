# JOB-002: whole-design offline Score preview

**Approved bounded contract, 10 October 2026.** Coordinator `/root` and Astra `/root/astra_planner` agreed this next assembly slice after the researcher extracted two-object native motion facts. This extends JOB-001's independent rectangle compiler and UI-009's stored settings. It does not implement a native optimizer, a full machine-job serializer or physical execution. Raw native evidence remains private; the two-object research note and normalized [far→near](../../../../tests/fixtures/specs/draft/fixtures/JOB-002/far-then-near-input.json) / [near→far](../../../../tests/fixtures/specs/draft/fixtures/JOB-002/near-then-far-input.json) fixtures record the extracted facts.

## Evidence and boundary

Both controlled offline cases used the same retained UI-012 rectangles and effective settings. Input/source/manifest order changed B→A to A→B. Each retained1061-byte G-code file has SHA-256 `db3841e1e52a64c21fec32db4b651d9a36403ae9cb5898989e70729eace20054`. Researcher-reported motion facts:

- A near/custom2%/30mm/s: rapid21.371/50.032, then72.202/50.032 with S20/F1800,72.202/80.530,21.371/80.530,and closure21.371/50.032.
- B farther/baseline1%/20mm/s: rapid119.645/109.335, then160.310/109.335 with S10/F1200,160.310/129.667,119.645/129.667,and closure119.645/109.335.
- Both outlines use the JOB-001 top-left/right/down/left/up pattern and explicit factor1 X-offset29/Y-offset0 for these offline fixtures. The first G1 of each object writes its own S/F; subsequent outline moves omit them. B's rapid contains no S/F. Do not infer device-side laser behavior from those omissions.
- Both retained outputs place A before B. Reversed input with identical output alone does not exclude cached/reused output; The bounded installed-source check found no conditional cache/short-circuit in M1 `processGcode`: it calls manifest preparation and `invokeGcodeAlgo`, which calls the algorithm client. Backend/native caching or file reuse is not excluded by that JavaScript trace. Even with freshness established, two cases cannot establish a general planner algorithm. No nearest-neighbor, settings sort or source-order parity is inferred.

Precision correction after extraction: B's full-precision source left X148.64449699999994 produces119.644 under the independent `source−29`/three-decimal policy, while native text contains119.645. This affects B's rapid, left-bottom and closing endpoints (indices0,3,4): native-minus-independent X is+0.001mm there and0 elsewhere; all Y deltas are0. The native quantization/preprocessing reason is unresolved. Preserve the independent compiler's declared rounding policy; do not insert a guessed correction. For these fixtures its aggregate outline length is284.654mm versus native284.652mm. This is a documented residual, not exact native coordinate/perimeter parity.

These facts support independently compiling each object's outline/settings. They do not require or justify concatenating vendor setup blocks. Compare object geometry/settings separately from native sequence. The independent output's order below is explicitly local document order.

## Pure assembly API

In the existing Score module, add:

`compile_score_document(&Document, PlanarTranslation) -> Result<ScoreDocumentPreview, ScoreDocumentError>`

Reuse `compile_score_rectangle` for each item; do not duplicate its rounding, validation, normalization or provenance logic. No new dependency or generic planner framework.

Result fields:

- `mode`: fixed `offline_score_document`.
- `ordering`: fixed `document_order`.
- `machine_sequence_verified`: false.
- `translation`: the required explicit PlanarTranslation, shared by every item.
- `items`: nonempty list of existing ScorePreview objects in document shape-list order, each including source ID, effective stored settings, emitted points and its bounded diagnostic motion body.
- `total_path_length_mm`: sum of the four emitted outline edges per item; exclude origin travel and travel between objects. It is a geometric length, not processing time.

Validate the complete Document first. Reject an empty document, unsupported Path/other shapes, invalid/dangling settings or any item compilation error; return no partial preview and skip nothing. All model caps still apply. Errors should identify the failed public object ID where applicable with a typed/static cause, without dumping the input document. Reject nonfinite aggregate arithmetic. One pass per rectangle remains fixed. Caller-specified diagnostic settings are not accepted by this whole-document API; resolve stored effective assignments.

No concatenated motion body, between-object rapid segment, machine header/tail/accessory command, timing estimate, optimizer or network I/O. Do not label the item list a machine execution sequence. Existing selected-rectangle diagnostic API remains unchanged, including its optional explicit settings override.

## Shared action and GUI

Controller `preview_score_document(translation)` rejects unfinished Vector editing and compiles its single current immutable document snapshot. Automation `preview_score_document {translation}` uses it across standalone/attached CLI/MCP. Attached calls require document identity/revision, reject stale before compile, and return session metadata with the result. Unknown fields fail. Mark MCP read-only/local/idempotent. Compilation changes no revision, dirty state, history, selection, import placement or device caches.

The GUI's existing Preview entry compiles the complete document using zero translation with document-coordinate provenance. Selection must not filter the preview. Draw each item's emitted closed outline independently using the same page transform; **do not draw connecting lines between objects**. Remove global execution-number implications: outline corner/start annotations are optional but must not suggest verified native job order. A compact summary shows object count, one pass each, total outline length and no-device-calibration context; each object's stored power/speed is available in the shared result and design inspector. Do not invent a mixed-settings single scalar. Existing selected diagnostic preview remains available through its API; no new debug console is needed.

On an empty/unsupported/mixed design, show the specific bounded failure rather than silently compiling only supported rectangles or switching to an abstract simulation. Existing abstract simulation API remains distinct. This preview UI is an original bounded offline implementation; complete Studio Preview modal fidelity remains a separate target.

Tag the aggregate preview with source document identity/revision. Use the last displayed snapshot's guards for entering Preview, invalidate on settings/geometry changes, replacement and Undo/Redo, and compare against the atomic canvas snapshot before painting. Returning to Design restores normal editing. No automatic device activity or changed physical-control availability.

## Tests and ownership

Sol owns `score.rs` assembly and focused tests; keep existing rectangle API behavior unchanged. Root owns controller/automation/session/MCP/main and live integration tests. Astra reviews the pure assembly before integration signoff; researcher owns normalized two-object oracles and freshness note. Root owns commits and any VM operations; no further native/hardware call is required to implement this contract.

Acceptance:

1. Both normalized two-object fixtures establish per-ID S/F exactly and closed outlines with the specific precision residual above. Assert every native-minus-independent endpoint delta against the recorded pattern (only Bindices0,3,4 have X+0.001mm; all other X/Y deltas0), with floating comparison epsilon1e-9. Do not apply a blanket0.001 tolerance that hides new discrepancies. Keep native records authoritative and separate from locally rounded outputs. Do not require local result order to equal native output order. Verify local result follows document order, and reversing only the shape list reverses items without changing each item's settings/geometry.
2. Different settings stay attached to the right IDs; baseline assignments resolve correctly. Sum emitted perimeter only; no rapid connector is included. Explicit nonzero translation and document-coordinate zero mode remain distinct; no embedded29.
3. Empty, mixed Path/rectangle, unfinished edit, invalid assignments and item-error cases fail wholly without mutating state. Test failure on a later item to catch partial-result leakage.
4. Attached CLI/MCP produce identical aggregates and read-only metadata; stale guards reject. Selected diagnostic API regressions remain green.
5. Actual GUI journey opens the two-rectangle saved design with distinct stored settings, previews both with either object selected, edits one via attached CLI, verifies stale preview invalidation/recompile, Undo restores that item, and checks settings/geometry for both. Screenshots show two disconnected outlines and no implied inter-object travel.
6. Targeted tests, fmt, strict Clippy and integrated suite pass. Native ordering/freshness conclusions stay in research, independent of this local-order implementation acceptance.

Code/oracle review checkpoint: Astra independently passed four assembly tests, including exact assertion of the recorded per-point native-minus-local discrepancy rather than blanket tolerance, and the GUI selection-independence/mixed-design test. Source review found no remaining blocker in typed whole-result errors, stored-setting resolution, local ordering, finite outline-only length or shared/stale-view guards. Live adapter/native GUI workflow and coordinator final integrated checks remain implementation acceptance; exact native quantization and planner order remain unresolved research.

GUI review completion: Astra reviewed the actual Xvfb workflow script and [verification record](https://github.com/ricnewton/lasercraft-evidence/blob/main/verification/score-document/README.md), including the rendered two-outline screenshot. Attached CLI opens the synthetic v3 design; actual GUI selections and Preview render both disconnected outlines; an attached settings change invalidates/recompiles the preview; actual GUI Undo restores both items. The independent assembly/oracle and selection-independence tests passed. No remaining review blocker was found; coordinator final suite/fmt/strict Clippy remains the commit gate.
