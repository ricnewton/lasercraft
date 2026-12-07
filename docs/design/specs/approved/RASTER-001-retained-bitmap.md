# RASTER-001: Retained bitmap artwork

Approved by coordinator after Astra review, 10 October 2026. This is the first complete artwork slice: PNG import → layout/composition → Engrave settings → Undo/Redo → durable Save/Open through one GUI/CLI/MCP controller. Local Engrave preparation/playback follows separately; this draft does not authorize a guessed raster compiler. The full Studio feature/UI target, including other image formats, alpha, effects, dithering and actual engraving, remains open.

Evidence: UI-019, JOB-013, and static raster boundaries. The original metadata-free opaque16×12 image imports at25.4/72 mm per pixel. Layout changes preserve source pixels; default20W Engrave is1%/80mm/s/pass1/density60/grayscale/zMode. JOB013 characterizes one preprocessing output, not an interchangeable resize algorithm or motion plan.

## Representation and exact module boundary

Add `raster.rs` using cached `png = "=0.18.1"` directly, with its bounded decoder API. No image/network subprocess and no general codec framework. Admit one nonanimated8-bit PNG: grayscale, RGB, indexed or alpha forms that expand losslessly to RGBA8 with every alpha byte255. Reject16-bit, animation, actual transparency, embedded color-profile/gamma/sRGB or physical-resolution metadata in this first profile; do not silently ignore unsupported color/size semantics. Ordinary textual metadata may be retained unchanged without influencing pixels. Verify CRC/truncation through complete decoding. PNG expansion, header limits and ancillary allocation limits must be set before decoding; reject unsupported data rather than substitute a preview.

Canonical types:

```rust
pub struct RasterAssetInfo {
    pub sha256: String,          // lowercase SHA256 of original encoded PNG
    pub encoded_bytes: usize,
    pub pixel_width: u32,
    pub pixel_height: u32,
    pub rgba_sha256: String,     // row-major top-to-bottom RGBA8
}
pub struct RasterAsset { /* private immutable info, Arc<[u8]> PNG and RGBA */ }
pub struct RasterAssetRef { /* strict serialized info; skipped Option<Arc<RasterAsset>> */ }
pub struct BitmapImportOptions { pub width_mm: Option<f64> }
pub struct EngraveSettings { pub power_percent: f64, pub speed_mm_s: f64,
    pub passes: u8, pub density_lines_cm: u16 }
pub enum RasterError { Invalid, Unsupported, ResourceLimit, MissingAsset, AssetMismatch }

pub fn decode_png(bytes: &[u8]) -> Result<Arc<RasterAsset>, RasterError>;
```

`RasterAssetInfo` and `RasterAssetRef` expose only bounded metadata in Serialize/Debug; source/RGBA bytes never appear in default diagnostics. Accessors on the immutable asset provide borrowed bytes/info to trusted local rendering and project I/O. `RasterAssetRef` clones its Arc; equality uses its verified metadata, not cache residency. Deserialized unresolved refs are never valid model objects. Loading must verify metadata against decoded source and attach the payload; direct serde cannot fabricate a valid bitmap. Reject attempts to supply skipped payload/cache fields explicitly, as with retained Text.

Add v10 `Shape::Bitmap { id, asset: RasterAssetRef, transform: CurveTransform, engrave: EngraveSettings }`. Keep dimensions in asset metadata so existing `Shape::bounds()` remains self-contained; no second document-wide asset table/resolver is needed. Physical bounds are pixel rectangle `[0,width]×[0,height]` under the existing positive diagonal affine transform. Require finite, positive, representable extents and current canvas containment. Preserve source bytes through every transform; no resampling, cumulative export rounding or imitation of Studio cache floats. Current curve/text/group resource limits still apply.

Engrave settings live on each bitmap as an explicit local representation, independent of vector Score/Cut profiles. Defaults are1/80/1/60. Power is finite0..100, speed finite>0 with finite speed×60, passes1..10; density must be60 in this slice. Grayscale/normal/zMode and neutral effects are fixed supported behavior, not invented selectable modes. These bounds are local admission policy except where directly observed. Duplicate copies values independently. Existing vector processing-assignment records referring to a Bitmap are invalid; do not fall back to Score or manufacture inactive Cut/Score profiles. v1–9 must reject Bitmap/bitmap-only fields before migration. Existing documents migrate to v10 without changing geometry, settings or assets.

## Limits and lifetime accounting

All limits below are local resource policies, checked with overflow-safe arithmetic:

| Resource | Limit |
|---|---:|
| Original PNG per distinct asset |8MiB|
| Width or height |8192pixels|
| Decoded pixels per asset |4,194,304 (16MiB RGBA)|
| Distinct assets in current document |64|
| Current-document encoded sources / decoded RGBA |32MiB /64MiB|
| Retained asset payloads across controller/history |128MiB encoded+RGBA combined|
| ZIP project file |36MiB|
| Canonical document metadata |existing2,000,000bytes|

Use a bounded scan of current document, undo/redo snapshots and candidate, deduplicated by encoded hash; existing history is capped at100 entries. Intern candidate refs against existing immutable payloads with matching verified metadata so a repeated import does not allocate persistent duplicate copies. No global/immortal asset cache or weak registry is required. Check header-derived decoded size and projected post-commit retained totals before expensive decode, then exact sizes before commit. Imports count the history they retain; replacement loads count their candidate document because success clears prior history. Load admits its complete candidate set atomically and clears history only on success; failure changes no document/history/selection/IDs/import placement. Reject resource exhaustion with an actionable bounded error, never silently evict undo entries or lower resolution. A load may temporarily hold the previous retained set plus one bounded candidate document; encoded file/project input buffers have their separate caps above. GUI snapshots/held previews share those Arcs and are replaced/cancelled on document changes; they must not accumulate an independent history. GUI texture cache is independently bounded to64MiB with eviction and cleared on document replacement; no unbounded per-shape texture copies.

## Persistence without expanding automation payloads

Use existing ZIP dependency for a small self-contained file codec: exactly `document.json` plus `assets/<64-lowercase-sha>.png` for each distinct referenced asset. This is our local project container, not Studio XS compatibility. No sidecar directory, external asset path, network resolver, vendor resource ID, thumbnail database or new generic storage service.

Metadata is strict v10 JSON and contains Bitmap refs only; the same asset may be referenced by many shapes. Deduplicate by hash and require identical descriptors. Reader rejects missing, duplicate, extra/unreferenced, encrypted, directory, symlink, traversal or noncanonical entries; verifies declared and actually read lengths, hashes and decoded descriptors before document admission. Bound archive entry count to65, metadata2MB, total encoded32MiB and source decode limits. Stream bounded entry reads; compressed size is not a decompressed-size guarantee. Writer uses stored entries for already-compressed PNGs, fixed timestamp/order as local deterministic policy, and checked36MiB output. Existing `write_atomic` replaces the complete file only after serialization succeeds.

Canonical APIs:

```rust
// project.rs: pure codecs; no filesystem ownership
pub fn encode_project(document: &Document) -> Result<Vec<u8>, ProjectError>;
pub fn decode_project(bytes: &[u8], fonts: &FontRegistry)
    -> Result<Document, ProjectError>;
// controller
pub fn metadata_for_comparison(&self) -> Result<Vec<u8>, String>;
pub fn project_bytes(&self) -> Result<Vec<u8>, ProjectError>;
pub fn load_project_bytes(&mut self, bytes: &[u8]) -> Result<(), ProjectError>;
```

`project_bytes` emits ordinary canonical JSON for asset-free documents and the ZIP container for asset-bearing ones. Open sniffs bounded bytes rather than trusting the extension and admits either format. Save/Open retain existing path/dirty/history behavior. Replace every *internal* `Document::to_json`/`Controller::json` admission or change-comparison use with an explicit validate/canonical-metadata route where needed. In particular SessionState's current `saved_json`, before/after comparison and dirty check must use `metadata_for_comparison`, never a public export that can reject Bitmap. Hash refs include immutable source identity, so metadata comparison detects every image/source/layout/settings edit without serializing pixels each frame. Do not mask serialization failure as clean.

Public `document` remains bounded inspection metadata, including asset descriptors and an explicit indication that file assets are required. Public `json`/`load_json` remain self-contained JSON exchange: reject asset-bearing documents with `raster_requires_project_file`, directing callers to Save/Open. No fake metadata-only round trip. Existing SVG export rejects a document containing Bitmap with `unsupported_raster_export`; it must not silently omit it or export an outline. Existing vector/Text JSON/SVG behavior remains intact. Full raster-aware SVG export can follow independently.

Keep limits distinct: JSON document2,000,000; automation input line2,100,000; attached response4,200,000; processing reply2,000,000; private job plan16MiB. No limit increases or inline base64 APIs in this packet. Project file reads use the separate36MiB cap while JSON admission still enforces2MB. Raster decode/project errors remain typed through automation, with no source bytes or arbitrary metadata in error strings.

## Shared controller and adapters

```rust
pub fn import_bitmap(&mut self, png: &[u8], options: BitmapImportOptions)
    -> Result<BitmapImportResult, RasterError>;
pub fn set_engrave_settings(&mut self, targets: &[SelectionTarget],
    settings: EngraveSettings) -> Result<bool, RasterError>;
pub fn common_engrave_settings(&self, targets: &[SelectionTarget])
    -> Result<Option<EngraveSettings>, RasterError>;
```

`BitmapImportResult` is `{id, asset:RasterAssetInfo, bounds:TargetBounds}`. Decode/admit, reserve one ID/selection epoch, validate candidate, select the imported shape and commit one undo entry; only success advances the existing shared import-placement state. Default uniform scale is25.4/72 mm/pixel. Optional explicit width uses width/source-width uniformly; it is a local import-size policy, not a new DPI interpretation. Existing aggregate-center/+4/viewport-wrap placement policy applies once. Out-of-page imports reject atomically; GUI may request an explicit width before committing, without silently fitting or modifying source pixels.

Existing numeric X/Y/W/H/aspect lock, pure gesture preview/release, duplicate/delete/Group/Ungroup/nested groups, marquee and selection resolve Bitmap as a normal shared shape. Numeric/group transforms update only affine geometry. Opaque image click/marquee use its physical rectangle as explicit local hit policy; pixel transparency/silhouette is not inferred. Group Engrave setter resolves leaves once and requires all leaves Bitmap; mixed vector/raster targets reject all-or-nothing. No-op preserves history/revision/playback. Existing Score/Cut setters reject Bitmap explicitly. `common_engrave_settings` validates and resolves a nonempty all-Bitmap target set; it returns Some only when every leaf has equal settings, None for mixed settings, and a typed error for empty/invalid/mixed-shape targets. It never manufactures defaults.

Actions: `import_bitmap_file {path,width_mm?}` and `set_engrave_settings {targets,settings,expected_selection_epoch?}`; file path bounded4096UTF8bytes, file bytes bounded8MiB before decoder. Existing attached docID/revision and optional selection-epoch guards apply under the same session lock; pending Vector/Text edits block import/settings consistently. `save_file/open_file` use project codecs; public `json/load_json/svg/export_svg_file` enforce the rules above. CLI/MCP schemas are strict and return only metadata. No new controller filesystem ownership. Imported filenames are not identifiers or paths stored in the asset model. Any optional GUI basename label is untrusted display-only text, bounded and escaped by the UI; it cannot influence ZIP entries, asset identity, decoding or later filesystem access.

## GUI and first-slice completion

Extend the asynchronous Import chooser to PNG and use the same guarded action; preserve origin docID/revision and cancel stale completion. Render validated original RGBA textures keyed by asset hash in Design, including held transform previews; no checkerboard/alpha policy is needed for admitted opaque pixels. Numeric controls and composition use existing shared geometry. Show Bitmap/Engrave, editable power/speed/passes and the actual fixed60lines/cm grayscale profile; unsupported modes/effects stay visibly unavailable. Font/Text/Vector controls must not be applied accidentally to an image. PNG placement fallback width entry is clearly a local supported input, not a claimed observed Studio dialog.

Any current job/processing/legacy preview that encounters Bitmap must return a typed `raster_processing_not_implemented` error for the whole request, before generating a partial vector-only job. Do not treat image perimeter as Score or present fake scan rows. Retained artwork acceptance is complete only after actual GUI Import→width10/aspect resize→pass2→Undo/Redo→Duplicate/group/drag→Save/Open and attached CLI/MCP edits share the same state. The full local Engrave Process/artwork/path journey remains the next compiler packet, informed by the separately bounded motion oracle.

## Acceptance and ownership

Core worker: raster.rs, project.rs, model/controller/composition, pure codec and history/resource tests. Root: Cargo/lib, I/O/session/automation/MCP and attached process tests. GUI worker after API freeze: main.rs chooser/texture/settings and real native GUI journey. Implementation may proceed against this approved contract.

Tests must include exact UI019 source/RGBA/default bounds/profile, source-preserving resize/save/open, independent ZIP reader, duplicate shared asset/independent settings, nested groups/delete/Undo, historical-version rejection, missing/corrupt/duplicate/traversal/bomb assets, source/header/allocation/live-history caps, stale chooser/selection guards, write failure atomicity, dirty transitions after save/Undo/reopen, and whole-job rejection with mixed vector/Bitmap. Preserve all existing vector/Text job hashes and legacy JSON tests. Do not claim CV or Engrave algorithm parity from these artwork tests.
