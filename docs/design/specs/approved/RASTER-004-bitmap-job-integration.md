# RASTER-004: Shared grayscale bitmap job preparation

Approved implementation contract, 10 October 2026. This joins retained artwork, the two pure raster kernels and the characterized raster envelope into the existing **Process → prepared artwork/path playback → Back**, preparation and file-export workflow. It does not complete raster or Studio parity, qualify device execution, or add upload/Start/Framing effects.

## Evidence and limits

Use [RASTER-001](RASTER-001-retained-bitmap.md), [RASTER-002](RASTER-002-grayscale-scan.md), [RASTER-003](RASTER-003-grayscale-preprocess.md), JOB-013, JOB-015, JOB-016, and JOB-017. Exact native matches remain fixture-specific. Mixed object document order, arbitrary admitted distances, resize tie behavior and fixed DPI-derived scan pitch retain their explicit local-policy status. Native automatic ordering and physical accessory effects are not inferred.

JOB-017 qualifies the remaining ordinary manual-distance boundary: one opaque 16×12 equal-RGB image, physical 10×7.5 mm, Engrave 1%/80 mm/s/pass2/density60, manual distance10, produces two identical raster passes. Each has its own bitmap head/tail and `G0Z10.000` immediately after its first overscan XY rapid. Removing the two Z lines gives byte-exact null-distance JOB-014. Existing vector manual-distance placement remains different and unchanged.

## Ownership and frozen API

Backend worker owns `prepared_processing.rs`, necessary private vector-item factoring in `processing.rs`, `job.rs`, `playback.rs`, delegated module export, and affected backend tests. Root owns controller, automation/session/MCP, GUI and real-process/native GUI verification. The pure preprocess/scan kernels change only for a separately reviewed defect. No model version or asset/project format change.

```rust
pub struct PreparedDocument {
    pub items: Vec<PreparedItem>,
    pub translation: PlanarTranslation,
    pub ordering: ProcessingDocumentOrdering,
    pub repeat_order: ProcessingRepeatOrder,
    pub total_outline_length_mm: f64,
    pub total_processing_length_mm: f64,
}
pub enum PreparedItem {
    Vector(ProcessingItem),
    Raster(PreparedRasterItem),
}
impl PreparedItem {
    pub fn id(&self) -> u64;
    pub fn passes(&self) -> u8;
    pub fn is_raster(&self) -> bool;
    pub fn max_curve_deviation(&self) -> Option<f64>;
    pub fn processing_length_mm(&self) -> f64;
}
pub struct PreparedRasterItem {
    pub source_id: u64,
    pub settings: EngraveSettings,
    pub scan: RasterScanPlan,
    pub processed: PreparedRasterMetadata,
    pub processing_length_mm: f64,
}
pub struct PreparedRasterMetadata {
    pub width: u32,
    pub height: u32,
    pub source_asset_sha256: String,
    pub source_rgba_sha256: String,
    pub pixel_sha256: String,
    pub preprocess_policy: RasterPreprocessPolicy,
}
pub fn compile_prepared_document(document: &Document, translation: PlanarTranslation)
    -> Result<PreparedDocument, PreparedProcessingError>;
```

`PreparedPlanarJob.processing` changes to `PreparedDocument`. This is local typed state, not an IPC document payload or persistence format. It need not support deserialization; do not add arbitrary scan constructors or make validated kernel internals writable to preserve an unnecessary derive. `PreparedItem` common accessors are the canonical summary boundary. Raster reports no curve-deviation bound; it must not report zero as if a continuous-tone approximation bound were proven.

Keep existing public vector `ProcessingDocumentPreview`, Score diagnostics and their serialized field sets unchanged. They still reject Bitmap as an unsupported diagnostic source. Do not force Engrave into `ProcessingMode::Score/Cut` or `ScoreSource`, omit raster items, or clone/filter a document to trick vector validation. Factor a private validated vector-item compiler and dispatch in source document order after whole-document validation. Existing vector-only job bytes, Text contour/pass behavior and playback semantics remain exact.

## Admission and independent compilation

For each Bitmap, resolve its immutable validated asset and effective Engrave settings. Only current positive diagonal axis-aligned transforms, fixed60 density, opaque equal-RGB grayscale, and identity/upscale in each pixel axis are admitted. Preserve editable unsupported artwork; return a typed whole-request error for color, downscale, invalid/unrepresentable transform, missing asset, blank raster or resource failure. No implicit conversion, rotation rasterization, lower density, skipped object or partial success.

Use retained physical bounds for `target_dimensions`; retain full extents rather than reproducing incidental saved/export six-decimal rounding. Normalize origin X/Y to the existing compiler three-decimal quantizer before calling the scan kernel, reflecting the characterized parser boundary. Tie behavior is local policy, not a claim about every Studio floating tie. Never quantize or replace retained document geometry. Pass the explicit `PlanarTranslation` unchanged; no automatic X−29 calibration default.

Normalize GUI power to command units by `power_percent * 10.0` and speed by `speed_mm_s * 60.0`, with settings validation and finite arithmetic checks. The ordinary 1→10 and 80→4800 mapping is observed; JOB-015's command power37 must not be described as GUI37%. Use the existing kernels' checked dimensions, selected resize arithmetic, classified-gray run rules, weak zero-power rows and scan serialization without alternate GUI implementations.

Preprocess one asset at a time; build its scan and metadata, then release processed pixels. Retain no second processed image cache in the document or prepared plan. Original encoded PNG/RGBA and history remain unchanged. Two instances sharing one asset can have different physical dimensions/settings and therefore different processed results.

Raster `processing_length_mm` is the sum of emitted segment lengths whose destination record phase is `GrayRun`, including zero-S runs, multiplied by passes. It excludes approach, entry, departure and row connectors. This is scan geometry, not powered distance, energy, duration or machining time. Add it to existing vector processing length; raster contributes zero to `total_outline_length_mm`. Check every sum/product for finite arithmetic. Playback's all-motion distance remains a separate metric.

## Raster envelopes and typed attribution

Generate setup independently from explicit neutral context. General blocks occur once. For each Raster item in local document order, serialize each pass as:

```text
bitmap_head + LF + LF + one_pass_body + bitmap_tail + LF
```

Block strings already contain their own terminal newlines; the additional separators above are required by JOB-014/015/017. Keep the existing general-block joins. Bitmap head/tail are distinct from vector head/tail; generate them from pinned static setup semantics and explicit context, never captured fixture text. The accessory table includes an explicit Engrave case: Wood `[1,1,1,1,1,1]`, Plastic `[1,1,1,194,1,1]`. Whole-document componentwise maximum includes vector modes; mixed behavior is statically supported and local order is explicit, not a native optimizer match.

Each raster pass starts with the kernel's feed/power initializer and first overscan `G0 X/Y`. If `manual_distance_mm` is present, insert exactly one fixed-three-decimal `G0Z…` immediately after that first XY rapid, before entry G1. Repeat it inside every raster pass. Do not duplicate the first XY as vector preparation does. Existing finite0..33 context validation and negative-zero normalization apply. Null and10 are reference-qualified; other admitted values use the existing local formatting policy.

Serialize typed scan records directly, preserving axes, modal power changes, initializer, zero-power rows and all record order. Never parse a diagnostic motion string or regenerate motion from GUI contours. G-code remains bounded at16MiB, and archive builder behavior stays unchanged.

Extend generated line attribution with optional `row_index: Option<u32>` and `raster_phase: Option<RasterScanPhase>`; vector values are None. Initialize and manual-Z lines have row/phase None; every kernel Move carries its row/phase. All lines carry object and zero-based pass ownership, and raster contour_index is None. Forward these optional fields into playback vertices/snapshots with skip-if-None serialization, preserving vector wire fields. No pass inference from counting G0 commands. The planar viewer may discard stationary XY vertices as before, but modal S changes must occur before deduplication so following segments retain correct style. Manual Z contributes no planar distance. Kernel zero-S G1 is not reclassified as G0 travel.

## Bounds and shared error behavior

Keep kernel source/target caps, current bounded vector internal compilation and the16MiB G-code writer. Add a checked **whole-document sum of expanded raster record counts ≤262,144**, not merely a per-bitmap limit. One-pass records remain stored once; repeats are emitted under the checked budget. Processed grayscale temporary storage is at most4MiB per object. Each candidate is bounded before retention; fail immediately when adding it would exceed the aggregate. The existing262,144 playback vertex cap is independently enforced before allocation growth. A valid export may still exceed viewer limits; report that truthfully rather than reducing sampling.

Do not encode the new local plan into an unbounded temporary JSON Vec to count it. Preserve the current16MiB logical vector-plan admission with the bounded counting writer; the raster allocation is bounded by its aggregate record cap and metadata/document object limits. Compact IPC summaries remain≤16KiB and session reply limit remains4,200,000bytes. No raw pixel, G-code, complete scan or base64 payload is added to replies.

`PreparedProcessingError` retains typed vector/raster causes plus source ID. `PlanarJobError::code() -> &'static str` forwards stable raster categories: `raster_unsupported_color`, `raster_unsupported_downscale`, `raster_invalid_geometry`, `raster_resource_limit`, `raster_empty`, and `raster_arithmetic_error`; existing non-raster codes remain compatible. Asset errors preserve their existing typed code. Bounded messages may identify object ID and corrective action, never source bytes. Root may add `Controller::prepare_job_typed` while retaining its String wrapper; both automation preparation and prepared-view creation must use typed mapping rather than guess prefixes or collapse raster causes to generic validation.

Compilation is pure. A later unsupported bitmap rejects the entire mixed plan. Failure leaves document, selection, history, revision, saved path and any existing prepared generation unchanged. Export finishes complete preparation/summary/archive validation before atomic file writing; a failed replacement leaves the existing destination intact. Begin prepared playback commits a new generation only after complete compilation and timeline validation. Pending Text/Vector edits and stale document/revision guards keep their existing behavior.

## Shared UI, CLI and MCP

Remove the blanket Bitmap guard only from `prepare_job`, `export_job_file` and `begin_prepared_preview`, including the local typed SessionHandle path. Keep explicit vector/legacy diagnostic rejection. All three surfaces use the same controller/compiler and typed failures.

Extend JobPreparationSummary with optional skipped-when-absent `raster` aggregate metadata: object_count, processed_pixel_count, expanded_record_count, processing_length_mm, preprocess_policy, scan_policy, pitch_mm and overscan_mm. Existing overall object/pass counts include raster. Avoid per-object hash lists in bounded IPC summaries; hashes are available locally in prepared metadata. Both verification flags remain false. No new processing mode is silently written into vector summaries.

Existing GUI Process opens frozen original artwork including Bitmap textures. Reuse the immutable source texture cache and frozen source bounds; do not paint a fake cyan perimeter or substitute processed pixels for the original document. Path view/play/pause/seek/speed/trajectory use the shared generated timeline, with row/pass attribution exposed consistently to attached CLI/MCP. Back closes the view; remote asset-transform/settings edits invalidate it. Unsupported artwork remains editable and reports an actionable preparation error. No invented duration, material match, calibration readiness or enabled physical Start is added.

## Acceptance before milestone completion

1. Original retained UI-019 asset→production preprocessing→scan→independent envelope assembly matches complete JOB-014 and JOB-017 byte hashes under their explicit fixture contexts; public numeric body comparisons cover every791/792 record per pass. JOB-015 independently tests command-power37 at the scan/envelope boundary. Expected pixels/bodies/headers may be comparators only, not generation inputs.
2. Existing vector, retained-curve and Text full-job hash tests and public vector serialized results remain unchanged. Mixed Rectangle/Text/Bitmap sources retain local document order; two bitmap sizes sharing one asset compile independently. Verify Engrave/Cut deduction cases and per-pass raster envelopes/manualZ.
3. Test row/pass/phase attribution, initializer/modal zero-S handling, weak-only row, manual Z planar duplicate handling, and shared timeline distances. Include stationary power-transition coverage with an authored local fixture, without calling it additional native evidence.
4. Test source immutability, target/record/byte caps, blank/color/downscale/unrepresentable geometry, and a later invalid mixed item. Failed prepare/begin/export must preserve old generation/history/document and existing file. No-op reads and preparation do not dirty the document.
5. Real attached CLI/MCP prepare/export/begin/get/control agree on summary, job hashes and playback. Stale request and edit invalidation remain atomic. Project save/reopen preserves original pixels and settings while regenerating preparation independently.
6. Native GUI at the established two sizes exercises original bitmap import/settings→Process artwork→path/playback→Back and mixed sources, with attached CLI/MCP agreement and an unsupported-color/downscale error. Verify screenshots and shared metadata/history; do not replace the ordinary GUI action with only a library test.

This milestone closes the bounded grayscale local Engrave workflow. RGB conversion, alpha, downscaling, alternate filters/dither/density, rotated/sheared bitmaps, native ordering/calibration and hardware job acceptance remain explicit parity work; ongoing discriminating fixtures do not silently broaden this contract.
