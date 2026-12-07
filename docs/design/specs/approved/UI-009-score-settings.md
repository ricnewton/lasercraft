# UI-009: persisted selected-rectangle Score settings

**Approved bounded behavior contract, 10 October 2026.** Coordinator `/root` requested implementation from its UI-012 offline observation; Astra `/root/astra_planner` reviewed the reported behavior and researcher `/root/studio_transport_re`'s before/reopen graph findings. Approval is limited to individual unfilled rectangles in Score with one pass. It does not establish full layer, preset, multi-selection, process-mode or Studio project-format equivalence. Implementation and verification accepted below.

## Observed behavior

The coordinator observed two original same-cyan rectangles in Studio1.9.11/M1 Ultra plug-in1.9.36, initially Score1%,20mm/s,one pass. Changing A's power to2 persisted across selecting B and reselecting A; B remained1%. Changing A speed to30 was verified in the final painted state; one Ctrl+Z restored20 and Ctrl+Y restored30. UI repaint was asynchronous, so intermediate screenshots were not treated as final values. Saving the synthetic `.xs` project, closing its tab and reopening from recent projects preserved A2/30 and B1/20.

The researcher inspected private before/reopen object graphs: both rectangles had equal baseline profile values1/20/repeat1. A had a per-object `source:custom` patch with a **full parameter record**, including2/30/repeat1 and other defaults; B had no patch. This establishes effective per-object settings for this case, not shared profile identity or a general layer inheritance algorithm. Lasercraft's sparse power/speed-only storage below is an original local representation, not a copy of the vendor schema.

Ordinary Preview opened onto a flat gray material view without visible paths. UI-012 does **not** prove multiple-object preview inclusion or traversal order. This revision retains the independently computed selected-rectangle JOB-001 preview; it does not add whole-design ordering. The durable UI-012 observation records the workflow and private artifact hashes; the static settings derivation supplies storage/update provenance, including the independently inspected synthetic `.xs` archive.

## Document and compatibility contract

Use document version3 with existing extent/geometry unchanged and required `score_settings` array. Each entry is `{shape_id, settings:{power_percent,speed_mm_s}}`, a complete override for one existing rectangle. Absent entry resolves to the fixed local baseline1%/20mm/s. Score and one pass remain fixed by this slice; no editable repeat field or alternative process mode. Future full settings/presets can replace this local representation with an explicit migration.

- IDs must be nonzero, unique across assignments and refer to an existing Rectangle; reject dangling/Path assignments. At most one entry per rectangle and no more entries than shapes. Nested unknown fields fail.
- Reuse the JOB-001 finite/range policy: power0..100 and speed>0 with finite normalized output. These are local numeric limits, not an inference about every Studio input constraint. Validate all assignments before accepting or serializing the document.
- Version1 imports retain300×200 extent; version2 imports retain their exact extent and geometry. Both normalize to v3 with an empty settings array and baseline effective settings. Keep strict legacy wire structures so v1/v2 files cannot smuggle v3 fields. New saves use v3. Unrecognized versions reject.
- New/cleared documents use v3/empty assignments. Existing rectangle creation and SVG import use baseline effective settings. Geometry edits retain an object's assignment. Delete removes its assignment atomically; Undo/Redo restores/removes geometry and settings together. Save/open roundtrips assignments. Clear/load cannot retain assignments from the prior document.
- A changed setting back to baseline removes that override as a deterministic local policy. An effective no-op must not add Undo history, dirty state or revision. Valid redundant baseline entries loaded from v3 may remain; an effective no-op need not rewrite their representation. Avoid changing unrelated assignments during normalization.
- SVG geometry export does not preserve process metadata; state this existing format limit. Lasercraft JSON is not `.xs` compatibility.

## Controller and automation

Core interfaces are `effective_score_settings(id) -> Result<ScoreSettings,String>`, `set_score_settings(id, ScoreSettings) -> Result<bool,String>` (changed flag), and `preview_score_rectangle(id, Option<ScoreSettings>, translation)`. One shared controller mutation `set_score_settings {id,settings}` resolves the rectangle, validates a complete next document, and commits both settings as one logical transaction. No geometry/selection/placement/device-cache changes. An unfinished Vector edit rejects rather than being discarded. Attached requests require the document identity/revision, reject stale before mutation, and reject unknown fields. Invalid/no-op updates preserve document/history/revision. Successful changes invalidate any cached compiled preview through normal document revision changes.

Power and speed are exposed through the same effective-settings resolver to GUI, CLI and MCP. The versioned `document` response exposes assignments and baseline policy is documented; a getter may be used if needed for a clear adapter contract, but do not implement parallel GUI-only settings state.

Preserve `preview_score_rectangle` compatibility: an explicit `settings` object remains a read-only diagnostic override. When omitted, resolve stored effective settings for the requested rectangle within the same atomic controller snapshot. Translation remains explicit, with existing provenance rules. GUI Preview omits settings, so it compiles persisted document settings. Returned ScorePreview already includes the actual used settings, with session identity/revision around the result. Explicit preview settings never persist or mutate the document. MCP schema/documentation must distinguish these cases.

## GUI behavior

Show power/speed for the selected rectangle in the processing sidebar under fixed Score/one-pass context, using the reference labels and percent/mm/s units. Selecting A/B loads each object's effective values; attached edits and Undo/Redo refresh the visible values. Do not reuse the old editor-global power/speed as authoritative state. Unselected or unsupported geometry cannot edit another object's settings.

Use a local input buffer tied to object ID, document identity and revision. Commit a completed numeric edit through the shared controller under those guards; reject stale buffered edits after remote changes/replacement/selection changes. One accepted numeric edit is one Undo step, consistent with the observed speed edit; grouping of continuous drags is not established. Prefer a deliberate numeric commit (Enter or completed field edit) over creating history for every repaint/keystroke.

This implementation edits settings in the design sidebar; the offline preview displays a read-only summary of its compiled stored settings. A future editable preview would have to use `set_score_settings` first and then compile the updated stored settings, preserving the normal history/revision semantics. Settings must not remain private transient preview overrides. The preview must be invalidated/recomputed on any relevant document change. Geometry stays unchanged and no processing/network effect occurs.

## Acceptance and ownership

Sol owns model/persistence/controller core and focused tests. Root owns GUI/adapters/integration and actual pointer verification; Astra reviews evidence/schema/migration/history/guards. Root owns commits. Coordinate the optional-settings signature before adapters are edited; avoid parallel writes to the same module.

Required tests and workflow:

1. A2/30 and B1/20 survive A→B→A selection and save/reopen; a later B change leaves A untouched. One A speed edit Undo/Redo restores20/30 while geometry stays fixed.
2. Strict v1/v2 migration preserves geometry/extents; valid v3 roundtrip; duplicate/dangling/Path/unknown/invalid/overflow assignments fail atomically. Deletion/Undo, new, clear, load and SVG import obey assignment defaults/lifetime.
3. No-op and invalid updates change no metadata/history; valid update changes one revision/history item. CLI/MCP and GUI share effective values. Stale selection/revision/replacement and buffered-field commits reject without overwriting another object.
4. Omitted-settings preview uses persisted assignments; explicit diagnostic settings override only the returned preview. Both are read-only and match the pure compiler. Setting edits invalidate old cached previews.
5. Actual GUI journey creates/imports A+B, enters distinct values, switches selections, Undo/Redo edits, saves/reopens, verifies both and previews the selected object's stored settings. No inferred multi-object order/inclusion or hardware readiness.
6. Targeted tests, fmt, strict all-target/all-feature Clippy and integrated suite pass. Record reference parity facts separately from local storage and validation policies.

Review checkpoint: Astra independently passed the four focused model/controller Score tests, the stored-input/history GUI test and the same-ID document-replacement selection regression. Core migration, strict assignment validation, effective no-op handling, stored/diagnostic preview resolution and snapshot-bound input guards have no remaining review blocker. Actual native GUI settings/save/reopen evidence and coordinator final integrated checks remain implementation acceptance gates.

Implementation acceptance, 10 October: coordinator reports the final191-test suite, fmt and strict Clippy passing. Astra reviewed `verification/score-settings-gui-smoke.py`, its result record and the rendered stored-settings preview: native import/draw, numeric field edits, selection and Undo/Redo; attached CLI save/reopen through the same owner; GUI field values rechecked after reopening; omitted-settings preview compiled S20/F1800 without metadata changes. Save/open in this smoke used attached CLI actions, not GUI file buttons. These checks satisfy the bounded slice; no remaining review blocker or new machine operation is implied.
