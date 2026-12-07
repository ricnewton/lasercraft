# UI-018: retained editable text and compound outline processing

Approved 10 October 2026 by the coordinator and Astra for the implementation below. The target remains full Studio/M1 Ultra feature and UI parity. This packet delivers ordinary single-line editable text through design, composition, persistence and local Score/Cut preparation; it does not establish general typography or native motion parity.

## Evidence and explicit limits

UI-018 observes editable TEXT, Lato Regular built-in72, content `AV O8 i`, size36, coincident editable Duplicate, clone-only content/font change, numeric placement and normal save/reopen. The effective second font was Consolas, regardless of an intermediate filename. The observed center-aligned advance-box center and baseline survive content/font/size edits; the ink center does not. Size36 reuses the 72-point local glyph basis with scale0.5. The pinned Score inline/selected Text captures show thin blue closed glyph outlines. Serialized nonzero fill metadata describes retained geometry and does not alone establish final canvas paint. Reopen preserves editable source/path strings but normalizes some numbers to six decimal places.

Font static research pins Lato Regular SHA-256 `e82542aed8293f49fc83c4aaea566b1f6b4fc7a9ab5da11e6fb9bc0973b5324b`, HarfBuzz12.3.0, default shaping features, `(1 / units_per_em) * 25.4` glyph scaling, Y inversion and `Math.round(value * 100) / 100` SVG command rounding before object scaling. Advances/metrics are not rounded to two decimals. The exact bundled parser revision is not established.

JOB-012 and its [normalized fixture](../../../../tests/fixtures/specs/draft/fixtures/JOB-012/text-score-native.json) observe ten closed contours, each repeated twice before the next contour, identical repeated XY and first-pass first-cut S/F per contour. Contour starts/order can change; the two 8 holes are reordered. Native sampling is not uniform256: the measured approximately0.026003mm source-to-motion deviation for the 8 outline exceeds coordinate rounding alone. Keep source contour order and independently bounded tessellation as local policies; qualification flags remain false. No new hardware, upload or native generation is needed for implementation.

Initial accepted content is printable ASCII U+0020–U+007E, single line. This is an explicit coverage limit, not pretending Unicode bytes are correctly shaped. Reject unsupported characters, line breaks, tabs and missing glyphs with a bounded diagnostic. Preserve the retained string design so later bidi, multiline and script coverage can extend it. Font fallback, text-on-path, weld, letter-spacing controls, rich spans, variable/color/bitmap fonts, permanent Convert to path and raster/fill Engrave remain outside this packet.

## Modules and frozen font API

`text.rs` owns typography and shaping; `compound.rs` owns reusable contour geometry. Promote the existing locked `harfrust=0.12.0`, `skrifa=0.44.0` and required `read-fonts=0.41.0` APIs to direct pinned dependencies. HarfRust's reference version differs from the pinned Studio binary: acceptance compares actual glyph/layout fixtures, not library-name equivalence. Use unhinted outlines, never GUI raster font measurements for production geometry.

All wire types use strict serde unknown-field rejection. SHA-256 is lowercase64hex; IDs/indexes are integers. Public types:

```rust
// text.rs
pub struct FontRef { pub sha256: String, pub face_index: u32 }
pub struct FontDescriptor {
    pub font: FontRef,
    pub family: String,
    pub subfamily: String,
    pub postscript_name: String,
}
pub struct TextSpec {
    pub text: String,
    pub font: FontRef,
    pub font_size_pt: f64,
}
pub struct TextPlacement { pub center_x_mm: f64, pub baseline_y_mm: f64 }
pub struct TextError { pub code: &'static str, pub message: String }
pub struct ShapedGlyph {
    pub glyph_id: u32, pub cluster: u32,
    pub advance_x_mm: f64, pub offset_x_mm: f64, pub offset_y_mm: f64,
}
pub struct TextLayout {
    pub advance_width_mm: f64, // at72pt, before object transform
    pub ascent_mm: f64,
    pub descent_mm: f64,
    pub glyphs: Vec<ShapedGlyph>,
    pub outline: CompoundOutline, // positioned local72pt contours
    pub ink_bounds: CurveBounds,
}
pub struct FontFaceInput { pub bytes: Vec<u8>, pub face_index: u32 }
impl FontRegistry {
    pub fn from_faces(faces: Vec<FontFaceInput>) -> Result<Self, TextError>;
    pub fn list(&self) -> Vec<FontDescriptor>;
    pub fn shape(&self, spec: &TextSpec) -> Result<TextLayout, TextError>;
}
```

The registry is shared through `Arc<FontRegistry>` in the controller; font bytes and paths never enter IPC responses. Supply `Controller::with_fonts(Arc<FontRegistry>)`; keep `Controller::new()` using the app's standard registry. A font is selected by exact hash/index, not an arbitrary family string. Normal GUI font selection lists family/subfamily metadata; two same-named files remain distinguishable identities. Host discovery/load is a small font registry adapter, not part of geometry validation. It may inspect fontconfig's installed font inventory with a bounded fixed command/structured output or an equivalent platform API. No shell interpolation, font download or network access. Discovery failures retain the bundled test/default font and report the unavailable inventory; a requested missing face never silently falls back.

Ship the pinned Lato test/default font with its applicable license and attribution. Keep a deterministic `from_faces` path for tests/CLI. Before copying the extracted face into the repository, verify the matching face's redistributable license and include it; this is an implementation deliverable, not a request for another user approval. Use the exact pinned face for reference fixture comparisons. Ordinary selection of other local supported outline faces works with explicit local compatibility status; do not restrict all use to the oracle font.

## v9 model and resolution on load

Add `Shape::Text { id, spec: TextSpec, transform: CurveTransform, layout: TextLayout }`. The layout is independently generated in memory and **omitted from serialized JSON**. Do not store vendor glyph data, a vendor preview, or user-supplied path data as authoritative text geometry. Wire fields are `kind:"text"`, `id`, `spec`, `transform`. All variants/fields retain strict validation.

`Document::from_json_with_fonts(bytes, &FontRegistry)` regenerates every Text layout before document validation; existing `from_json` uses the standard registry. The controller's load path uses its own registry. Missing/mismatched face or shaping/extent failure rejects the candidate atomically, preserving the existing document/history/selection. The source file stays untouched and recoverable; the error identifies the required full font hash/face index so installing or selecting the exact face permits a later retry. There is no silent substitution or conversion-to-path. An error names the missing family when known plus required hash/face, without dumping file paths/font contents. Existing `Document::validate` remains deterministic and filesystem-free over an already resolved document; deserializing an unresolved Text directly must not yield a valid document. Shape layout storage may use a private optional cache internally, but public helpers must return errors for unresolved text rather than fabricated zero bounds.

v1–v8 retain their exact admission rules and must reject Text; migration normalizes successful loads to v9. The v8 group forest and per-leaf processing assignments are unchanged. Save stores source/font identity and transform at full float-roundtrip precision; it does not imitate Studio's destructive six-decimal normalization. On reopening, the same bytes and shaping policy reproduce geometry. A fixture verifies text content, font identity and local contours after actual Save/Open.

## Placement, shaping and transforms

Use the observed local72pt basis for all font sizes. Shape with default features, LTR Latin script and explicit language `und` for this initial supported set, retaining actual glyph IDs, clusters, advances and offsets. Map spaces to advances without contours. Zero-ink strings (empty or spaces-only) reject commit as local policy; the edit buffer can temporarily contain them. Reject `.notdef`/missing outline glyphs except advance-only spaces. Extract glyph contour controls, apply `(1/upem)*25.4` and Y inversion, round every local glyph command argument with JavaScript-compatible two-decimal rounding, then apply shaped glyph offsets/advances. Preserve contour order, closure and winding. Do not round advances, offsets or font metrics with the outline quantizer. Verify the operation order against UI-018 before claiming metric parity.

Create with `scale_x=scale_y=font_size_pt/72`, `translate_x=center_x_mm - advance_width_mm*scale_x/2`, `translate_y=baseline_y_mm`. Local Y0 is the baseline. For edits derive the old world advance center from this expression and preserve it and the baseline. Content/font edits retain both existing scales; size edits multiply both by new_size/old_size, preserving anisotropy. Recompute translation X using the new advance. Do not apply size a second time during rendering/processing. Numeric X/Y refer to transformed **ink** bounds; ordinary resize/translation uses the existing shared positive affine layout transforms, preserving text/font/size. Thus a width edit is artwork scaling, not a hidden font-size edit.

`Shape::bounds()` for resolved text returns transformed glyph ink bounds. Selection controls use those bounds; hit testing for a text object uses its bounded text/ink box for ordinary selection as supported by the static route, rather than requiring a click exactly on a glyph stroke. Marquee uses actual filled glyph contours where applicable, preserving counters; any edge convention follows existing local selection policy. Analytic geometry governs page extent/finite validation. Baseline and advance metadata remain separate from ink bounds and must not be inferred from a rectangular character count.

Validate finite size in local policy range1..1000pt, finite positive transform, font identity and retained geometry before admission. Final world ink must satisfy the existing document extent. No implicit clamping. Font/content/size changes that no longer fit fail without partial mutation.

## Compound geometry and resource limits

```rust
// compound.rs; reuse existing CurveSegment and CurveTransform
pub struct OutlineContour {
    pub start: Point,
    pub segments: Vec<CurveSegment>,
    pub closed: bool,
}
pub struct CompoundOutline { pub contours: Vec<OutlineContour> }
pub struct CompiledContour {
    pub contour_index: u32,
    pub emitted_points: Vec<Point>, // quantized; explicit closing endpoint
    pub outline_length_mm: f64,
    pub curve_approximation: Option<CurveApproximation>,
}
```

Factor internal curve math for closed/all-line contours without relaxing the public existing open `CurveGeometry` contract. A closing edge exists exactly once; if the final command already ends at the start, do not append another nonzero traversal. Preserve Q/C controls and nonzero fill winding. All existing Rectangle/Path/CurvePath behavior and fixture bytes stay unchanged.

Bound before expansion/allocation: text4096UTF-8bytes;1024 shaped glyphs/text;2048 contours/text;32768 retained segment commands/text;8MiB/font face;64MiB resident font bytes;2048 listed faces. Keep the existing 2,000,000-byte document input/result and public processing-preview limits,500shapes,262144 layout points and262144 playback vertices. Processing uses at most65537 emitted points across all contours of one Text. Limits are local resource policies. A bounded outline sink aborts extraction immediately on overflow. Check arithmetic/length sums and repeated byte counts with checked operations.

Implementation review amendment, 10 October 2026: the actual LaserCraft GUI journey with two retained Text objects and repeated processing exceeded the public preview JSON limit even though the prepared job could fit its separate budget. Internal job preparation must therefore use a crate-private compilation entry point sharing the same geometry and validation, with a fixed16MiB aggregate diagnostic-body and serialized-plan budget. The public `compile_processing_document` retains its 2,000,000-byte response cap; callers cannot select arbitrary budgets. Preserve the final16MiB G-code cap,16KiB preparation summary cap and all point/glyph/contour/playback caps. Measure serialized size with a bounded writer rather than allocating a second unbounded JSON buffer. Process and summary/export actions use the internal path; public preview still fails atomically when its reply is too large. Acceptance covers the unchanged two-text/pass-count workflow plus a public-preview-too-large/internal-job-success regression, with no change to sampling, passes or native-parity claims.

Use the independent curve approximation policy `adaptive_v1` for each Q/C parameter interval (the fewest uniform steps, at most 256, that keep chord error within 0.005 mm), with derivative chord bound plus quantization/arithmetic allowance, and exact line edges. Coalesce zero-length quantized edges within one contour only; reject a collapsed whole contour atomically. Retain contour boundaries even when endpoints coincide. Explicitly report the resulting geometric error bounds and local policy; never label these samples as the native JOB-012 sequence. Text fixture shapes may require fewer or more local points than native. Accepting them does not require native segment-count equality.

## Controller and edit lifecycle

```rust
// Controller, shared by GUI/CLI/MCP
pub fn list_fonts(&self) -> Vec<FontDescriptor>;
pub fn add_text(&mut self, spec: TextSpec, placement: TextPlacement)
    -> Result<u64, TextError>;
pub fn set_text(&mut self, id: u64, spec: TextSpec)
    -> Result<bool, TextError>; // false exact no-op
```

Build a fully shaped/resolved candidate, validate file/geometry/ID/selection-epoch capacity, then commit once. New text selects its leaf. `set_text` preserves object ID, groups, both processing profiles, current selection and import placement; update content/size/font together atomically. Exact no-ops leave history/revision/dirty/playback unchanged. Failed requests leave every controller state unchanged. Successful mutations invalidate prepared views once. Active Vector editing rejects these mutations through the existing unfinished-edit rule.

Add strict `list_fonts`, `add_text {spec,placement}`, `set_text {id,spec}` actions. Attached mutations require document ID/revision; GUI commits also guard the originating selection epoch/target, under the same lock. Errors use `font_unavailable`, `unsupported_text`, `text_resource_limit`, or existing validation/stale conventions. Font listing is bounded/read-only. Return IDs/change metadata rather than glyph/font payloads; ordinary document retrieval still returns the v9 wire document, not derived layout.

GUI Text tool creates an inline draft initialized to HELLO in the default font at72pt; placement is user chosen and must fit. Draft text/IME composition remains a local input buffer, not a second committed document. For existing text, double-click or explicit edit enters a buffer tagged by object/document/revision/selection epoch. Escape or Ctrl+Enter accepts valid content and exits; outside click accepts before changing selection. Empty/invalid commit stays in edit with a visible error. A separate Cancel or focus-loss/remote-change cancellation discards the buffer; no stale overwrite. Creation/edit typing makes no document history until acceptance; commit is exactly one Undo step, including initial creation. This is an explicit local history policy, because observed Studio text history includes extra content-preserving entries whose operation identities are unproven. GUI Undo outside editing uses shared history; inside editing it operates only on the buffer. Pending inline editing blocks Process/save/document replacement until accepted or explicitly cancelled, matching existing unfinished-work handling.

Duplicate remains editable and independent; Group/Ungroup, collective transforms, deletion and processing settings operate on Text as one leaf. Use the shared closed glyph contours for Score outline display, preserving inner boundaries and disconnected components without joining them. Cut outline display is a local mode-consistent policy pending a corresponding Studio capture. Preserve nonzero-winding filled rendering where locally required so counters remain holes; a bounding box is never a substitute for glyph artwork. The pinned Score captures do not establish ordinary unselected Text or Engrave appearance. Resolve the effective processing mode per object, rather than borrowing the selected object’s tab for other labels. Use the shared derived geometry, not egui's separate font fallback for artwork. A small tessellator dependency is allowed only if existing egui facilities cannot reliably preserve holes; root pins it after an independent hole test. Font/size controls use readable labels and the same `set_text` operation; no GUI-only typography mutations.

## Processing, jobs, export and playback compatibility

Extend `ScoreSource` with Text identity/source fields. Add `ProcessingItem.contours: Option<Vec<CompiledContour>>`, omitted for every existing shape. For Text this is `Some(nonempty)`, while legacy `emitted_points` is empty and `curve_approximation` is absent; consumers must branch explicitly rather than flattening contours. Keep one ProcessingItem/settings record per Text. Sum contour lengths once for outline length, multiply by passes for processing length. The legacy single-rectangle and single-Path diagnostics continue to reject unsupported shape kinds and preserve exact responses.

For Text only: iterate source contour order; for each contour replay all passes before advancing to the next contour. Each traversal begins G0, then follows its closed G1 sequence. First-cut S/F is emitted once per contour; later passes retain modal settings. No cutting edge connects contours/glyphs. One element head/tail remains associated with the Text item, and optional manual-distance approach remains once per object. Do not split text into several processing objects just to reuse the old loop. Native contour rotation/reordering remains unimplemented and explicit. Existing shapes retain their current one-outline repeat policy and exact full-job bytes.

Add typed generated line attribution alongside the prepared job, skipped from public summaries: `MotionLineMetadata { line_number:u32, object_id:u64, contour_index:Option<u32>, pass_index:u8 }`. Generate it during serialization, not by counting G0 moves. The current viewer still parses actual generated commands for Float32 distance, travel/power classification and motion positions; attach metadata by line number. Add optional `contour_index` to viewer vertices/snapshots where applicable. Existing public `pass_index` remains zero-based and old fixtures unchanged. Unattributed setup/tail moves have no object/contour/pass. Manual approach belongs to the object's first contour/pass where the existing convention requires attribution.

SVG export writes retained text as independently generated compound outline paths with separate M/.../Z subpaths, preserving the visual result without destination font substitution. Native JSON remains editable. The current SVG importer need not accept every exported compound path in this packet; record that interoperability gap explicitly rather than silently flattening it.

## Acceptance and file ownership

Before integration, compare the pinned Lato output with UI-018: glyph IDs/clusters, kerning advances,72pt metrics, rounded local contour commands, counters, advance-center/baseline invariance and size36 scaling. Document any HarfRust/version discrepancy rather than modifying coordinates to fit the fixture. A mismatch that materially moves glyphs or breaks holes is a blocker for this reference case. Verify another available outline face can be selected through the ordinary UI without affecting the source clone.

Test closed Q/C and disconnected contours, spaces without outlines, unsupported Unicode, missing face on atomic load, malformed font/resource failure, text-only v9 admission, strict v1–v8 rejection, same-font save/reopen and no-op edits. Test compound per-contour pass order/SF/rapid separation and line metadata. JOB-012 acceptance checks topology/settings/repeat behavior and explicitly reports native geometric/order discrepancies; exact native bytes/counts are not a requirement. Existing independent job hashes remain exact.

Actual GUI journey: Text creation, content/size/font edit, Duplicate/edit only clone, Undo/Redo, group/move/resize, save/open, Score/Cut Process and path playback with holes/disconnected contours. Attached CLI/MCP create/edit/font selection must update that same live document; stale edits fail atomically. No cached vendor glyph geometry may stand in for shaping.

Core owner: `text.rs`, `compound.rs`, model v9/geometry and controller font/text integration plus focused tests (one owner for model/controller). Processing owner: `processing.rs`, `score.rs`, `job.rs`, playback attribution and oracle tests. GUI owner: `main.rs` input/rendering/controls and native verification after the APIs compile. Root owns dependency/font-license assets, module exports, session/automation/MCP, integration and commits. Astra reviews numerical/contour correctness, migration, stale lifecycle and evidence claims. Freeze any necessary API adjustment with root before parallel files consume it.

## Canvas display amendment — 12 October 2026

Root and Astra independently inspected the original UI-018 Score captures: `ui018-default-hello.png` SHA-256 `bc4be8bb7f6aa3670891083a3cb3b7569ddd0813c43368a111b907312eca863c` and `ui018-edit-focus.png` SHA-256 `83cb1e7dabc79854b8e0c4eb878dd67787e47b832c2ba7360c880af5fe0da1a2`, retained under `/var/lib/lasercraft-re/observations/UI-018/`. Their thin blue glyph boundaries and separate selection highlight correct the previous unconditional filled-canvas assertion. Serialized fillRule/fill-visible metadata remains a model observation; raw data, contours, shaping, geometry/export and processing contracts are unchanged. A per-object presentation branch must preserve contour closure, counters and disconnected components, with mixed-mode tests and fresh native evidence before delivery. This amendment does not grant new Engrave, Cut-reference or full Studio visual acceptance.
