# JOB-004: retained Score/Cut profiles and passes

**Approved bounded implementation contract, 10 October 2026.** Astra reviewed the retained JOB-004 input, manifest, SVGs and native motion from the coordinator's single offline call, independently checking all sixteen endpoints. This specifies retained process settings and an offline process preview. It authorizes no additional VM, generator, device or network action.

## Evidence and scope

The Score/Cut boundary note, committed in `a436745`, combines installed-source analysis with the coordinator's disconnected Studio observation:

- Score defaults are 1% power, 20 mm/s, one pass; Cut defaults are 1%, 16 mm/s, one pass. The pass control uses minimum1, maximum10 and step1.
- The synthetic L retained Score2%/30/two passes across a switch to Cut and back. Cut began at1%/16/one pass. Cut3%/16/two passes remained active after save/reopen; switching to Score restored2%/30/two passes.
- A committed Cut pass edit from1 to2 was undone independently of power3 and redone. The static profile graph preserves per-process bindings. Lasercraft can represent their effective values directly without copying that graph.
- Repeat reaches the native manifest unchanged. Cut sets `InsideFirst`; neutral defaults disable kerf, overcut, focus descent and tab generation in the observed UI. The subsequent native fixture below establishes the sampled repeat direction and modal settings; general native ordering and modified geometry remain outside this contract.

The slice applies to existing Rectangle and completed Path objects. It provides per-object mode selection, retained power/speed/pass profiles, shared history and save/open, and an active-process preview using the bounded motion contract below. It does not add layers, presets, multi-selection editing, material libraries, nonneutral modifiers, calibrated output, full job serialization or physical execution.

## V5 document and types

Keep geometry and extents unchanged. Replace the v4 top-level `score_settings` field with required `processing_settings` in v5; do not maintain two competing authoritative settings stores.

Use concrete types rather than a general profile graph:

- `ProcessingMode`: serde enum `score | cut`.
- `ProcessSettings { power_percent:f64, speed_mm_s:f64, passes:u8 }`.
- `ProcessingAssignment { shape_id:u64, active_mode:ProcessingMode, score:Option<ProcessSettings>, cut:Option<ProcessSettings> }`.
- `ResolvedProcessing { active_mode:ProcessingMode, score:ProcessSettings, cut:ProcessSettings }`, with an `active_settings()` helper.

Example v5 assignment:

```json
{
  "shape_id": 7,
  "active_mode": "cut",
  "score": {"power_percent": 2, "speed_mm_s": 30, "passes": 2},
  "cut": {"power_percent": 3, "speed_mm_s": 16, "passes": 2}
}
```

The assignment array is sparse: a missing shape entry resolves to active Score and both mode defaults. An omitted `score` or `cut` field resolves that mode's defaults. All explicitly present profiles must be complete. Reject explicit null profiles, unknown fields, unknown modes, duplicate assignment IDs, missing/nonexistent shape targets, invalid numbers and noninteger passes. `active_mode` and `shape_id` are required in a present entry. Omit default profiles on ordinary controller writes; omit the whole entry only when active Score and both profiles are default. A valid redundant default entry may remain unchanged on an effective no-op; loading is not a user edit.

Local validation preserves current power/speed compatibility: power is finite in0..100; speed is finite and positive; normalized power×10 and speed×60 must be finite. Passes must be an integer1..10. The installed1–300 mm/s UI range is recorded evidence, but this revision does not silently clamp previously valid Lasercraft speeds. The distinction is an explicit compatibility policy, not a claim of identical validation. Retain current shape, point, extent and file-size limits.

## Strict migration and invalid-load atomicity

New documents and saves use v5. Decode each old version against its original wire contract before conversion:

| Input | Required behavior |
| --- | --- |
| v1 | Only legacy version/shapes; preserve300×200 extent, geometry and IDs. Resolve default profiles, active Score. |
| v2 | Preserve explicit extent/geometry; no settings field accepted. Resolve default profiles, active Score. |
| v3 | Require old `score_settings`; validate rectangle-only assignment targets plus all former value/uniqueness constraints. Reject a Path assignment before migration. |
| v4 | Require old `score_settings`; validate existing Rectangle/Path targets and former constraints. Preserve every effective Score power/speed, add pass1, active Score and default Cut. |
| v5 | Require `processing_settings`; reject legacy `score_settings` or a mixture of both stores. Validate the full new schema. |

Every decoder rejects unknown fields, malformed values and dangling assignments. Preserve old extents, geometry and effective values exactly. Validate and serialize the candidate before replacement. Failed loads leave document identity, revision, history, selection, active Vector, import placement and existing device caches unchanged under the established controller/session rules.

## Concrete controller and adapter interface

Add model/controller `processing_settings(id) -> Result<ResolvedProcessing,String>`. Add `set_processing_mode(id,mode) -> Result<bool,String>` and `set_process_settings(id,mode,settings) -> Result<bool,String>`. The mode-aware setter edits the named retained profile **without activating it**; the mode setter activates the retained values without changing either profile. Explicit mode avoids ambiguous stale-panel interpretation and makes CLI/MCP behavior predictable.

Expose shared actions:

- `processing_settings {id}` returns resolved active mode and both effective profiles. This is a local read; it has no history or device effect.
- `set_processing_mode {id,mode}` returns `{changed,document}`.
- `set_process_settings {id,mode,settings:{power_percent,speed_mm_s,passes}}` returns `{changed,document}`.

Both mutations require the usual attached document ID/revision guards, reject unfinished Vector editing, and validate all arguments before changing state. An effective no-op returns false without history/revision/dirty changes. A changed operation makes one history entry, preserves selection and import placement, and invalidates a source-tagged preview through the existing revision mechanism. Geometry edits retain profiles; deletion removes the whole assignment; Undo restores it. Clear/new/load retain their established document-replacement behavior. Device snapshots and worker state are unrelated and unchanged.

The GUI uses these controllers. Score/Cut buttons select active mode; power/speed/pass fields display that profile. Committing a field by Enter performs one named-profile setter with the other displayed values. Buffers carry shape ID, document ID, revision and mode. Mode switching refreshes them from one shared snapshot, and a stale edit cannot overwrite another mode or document. Display the reference pass label and range; unsupported modifiers remain unavailable. Save/reopen preserves active mode and both profiles.

## Existing API compatibility

Keep `ScoreSettings {power_percent,speed_mm_s}`, `compile_score_rectangle`, `compile_score_path`, `ScorePreview` and `ScorePathPreview` unchanged as one-pass pure Score diagnostics. Their behavior does not acquire hidden dependence on a document's active mode or pass count.

Keep `effective_score_settings(id)` as the retained Score profile's power/speed projection. Existing `set_score_settings {id,settings}` changes only those two Score values, preserving that profile's passes, retained Cut values and active mode. Existing selected-rectangle preview with omitted settings uses this Score projection, and an explicit settings override remains readonly. Documentation must say that this diagnostic is one-pass Score even when the document's active profile is Cut or has multiple passes.

The current whole-document Score preview describes the effective supported document, so it must not silently ignore active Cut or extra passes. Compatibility rule: retain its existing result shape for all-Score/pass1 documents and reject other active profiles with a clear instruction to use the `preview_processing_document`. The GUI's normal Preview will use the process-aware result under the contract below. Do not enable a misleading one-pass fallback while the new compiler is unfinished.

## Observed two-pass motion and precision

The retained G-code is1,254 bytes, SHA-256 `2cb2f6b72fda22020dae73e7bc922b1b0ea86ca5734ee3aab5504ce62833896a`; the manifest SHA-256 is `3270d9164b7c11c9d122102460aa298514a0cb047472a93a62d2776dd4663cf6`. The coordinator reports one successful local invocation with unchanged prepared/post-call inputs. Astra independently parsed the retained SVG coordinates and all sixteen vector G-code records, confirming three-decimal X−29/Y0 at every endpoint and one explicit S/F cut per object. This is the fixture's offline transform, not a calibrated device default.

Score L lines27–29 emit G0start, G1 withS20/F1800, G1end. Lines30–32 repeat the same G0/G1/G1 points in the same direction, with no repeated S/F. Cut rectangle lines55–59 emit G0top-left then four G1 edges, first cutS30/F960; lines60–64 repeat the same G0/four cuts without another S/F. Each object's passes are contiguous. Setup/tail text surrounds the object, not each pass; the separate final origin move is excluded. The prepared Cut element is `InsideFirst` with neutral modifiers. This single rectangle does not establish nested-contour ordering or general Cut planning.

The normalized [JOB-004 fixture](../../../../tests/fixtures/specs/draft/fixtures/JOB-004/score-cut-repeat.json) and native note preserve source geometry, mode/settings, exact move records and signed residuals. The normalized fixture SHA-256 is `b795a7d5e36a552385e89932520e8f3f91d783c2e451738fd0572e8182722356`. Every native-minus-round3(SVG X−29,Y0) delta is zero in this fixture. Native textual single-pass lengths are L99.969mm and rectangle139.616mm; outline total239.585mm and repeated processing total479.170mm exclude all G0 travel. Preserve existing JOB-002 nonzero named residuals rather than changing rounding to fit this new case.

## Exact pure compiler and process-preview interface

Implement the new pure compiler in `app/src/processing.rs`, exported by the library. Keep settings types in model.rs and existing one-pass Score types/functions in score.rs. Reuse those validated geometry/quantization outputs; do not duplicate geometric formulas or alter existing rectangle/Path diagnostic output.

Use `compile_processing_document(&Document, PlanarTranslation) -> Result<ProcessingDocumentPreview, ProcessingError>`. A private per-shape helper is sufficient; no extra public wrapper is required. The output has:

- `mode`: a typed enum serialized `offline_processing_document`.
- `ordering`: typed `document_order`.
- `repeat_order`: typed `object_contiguous_same_direction`.
- `machine_sequence_verified:false`, `translation`, `items:Vec<ProcessingItem>`.
- `total_outline_length_mm` and `total_processing_length_mm`.

Each `ProcessingItem` contains `source:ScoreSource` (existing tagged Rectangle/Path source with id()), `mode:ProcessingMode`, `settings:ProcessSettings`, `translation`, `normalized_power_s`, `normalized_feed_f`, `emitted_points:Vec<Point>`, `motion_body:String`, `outline_length_mm` and `processing_length_mm`. `emitted_points` contains exactly one quantized outline; `settings.passes` states how often it is replayed. It is not a flattened list whose adjacent pairs accidentally create reset or inter-object cuts. The all-pass body makes pass boundaries explicit through G0 at each replay start; separate repeated point arrays are unnecessary.

Validate the document and every active profile before producing success. Resolve active settings per shape. Rectangles reuse their existing TL→TR→BR→BL→TL outline; supported open Paths retain input order and no implicit closure. Both modes use these literal outlines in this neutral-modifier slice. Cut on an open Path and arbitrary pass counts1–10 are declared local extensions of the sampled geometry/replay policy, not additional independently measured native cases. Explicitly closed Paths, collapsed quantized segments and other existing unsupported geometry still fail the whole result. No simplification, reversal, kerf, overcut, focus movement or planner optimization is inferred.

For each object, emit its entire pass sequence before the next local document object. Each pass emits G0 at the first point and G1 for each remaining point. Only the first G1 of the first pass explicitly sets normalized S/F; subsequent passes inherit within this self-contained object's motion body. Reset explicit S/F at the first cut of the next object even when numeric settings match. Preserve current spaced G0/G1, three-decimal XY, plain S/F, negative-zero and final-LF formatting. This is independently authored motion-body formatting, not byte-identical vendor file formatting. Emit no setup, accessory, machine-tail, Z, dwell or transport commands.

Outline length sums consecutive quantized G1 edges once per object; processing length is that length times its validated pass count. Sum each separately across items. Reject nonfinite arithmetic or oversized result with an explicit typed error; never truncate a body, drop an item or return partial success. Retain existing session reply bounds, and test a large valid document's bounded failure where needed. Recommended error variants: invalid document, empty document, item{id,cause}, arithmetic overflow and output too large; keep messages deterministic and useful.

Expose `Controller::preview_processing_document(translation)` and shared guarded action `preview_processing_document {translation}` returning `{processing_preview:...}`. Like the existing whole Score preview, it is readonly but requires attached document ID/revision, rejects an active unfinished Vector, and changes no history/dirty/selection/device state. CLI and MCP call the same controller. Mark the tool readonly, local and idempotent; reject unknown arguments. Existing `preview_score_document` remains a one-pass Score document diagnostic and fails if any object's active mode is Cut or active passes is not1, rather than silently presenting a different document.

Normal GUI Preview uses the new action and renders each item's one-pass outline independently. Display object count, active per-object mode/passes as appropriate, and both outline and processing lengths with their meanings. Do not draw reset/inter-object connector cuts or imply native machine order. Overlapping repeated passes can share pixels, but visible pass metadata and processing-length accounting must represent the work. Keep source document ID/revision invalidation and fresh recompile behavior. This remains an offline preview with physical processing unavailable.

## Ownership and acceptance

Sol core owns model/controller migration, retained profiles, compatible Score wrappers, and focused persistence/history tests; processing.rs implements the pure preview above. Root owns session/automation/MCP/GUI integration and actual pointer verification. Researcher owns normalized reference evidence; Astra reviews the contract and implementation. Root owns commits and all VM/native operations.

Required tests cover all legacy migrations and rejection cases; defaults; independent mode retention; pass bounds/fractional rejection; unknown/null/incomplete profiles; inactive-profile edits; no-op and stale guards; mode/pass Undo/Redo; save/reopen active Cut; delete/Undo; Vector Done/settings/discard history; and unchanged legacy Score diagnostics. GUI verification must edit both modes, switch back, undo/redo a pass edit, save/reopen, and use shared CLI/MCP state. Test exact fixture pass topology, mixed preview, invalidation/recompile and no unsupported fallback. Full tests, fmt, strict Clippy and inspected actual GUI captures complete acceptance; this remains a bounded preparation feature rather than full Studio parity.
