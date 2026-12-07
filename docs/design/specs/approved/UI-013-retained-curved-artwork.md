# UI-013 / JOB-006: retained curved artwork

10 October 2026. Approved by coordinator after Astra review and JOB-006 evidence verification. This is one complete SVG import → layout → stored Score/Cut settings → save/reopen → independent processing Preview slice. Full Studio UI/feature parity remains the project target. No reference/native/device execution is part of implementation or its tests.

## Evidence and precise limits

UI-015, its [normalized fixture](../../../../tests/fixtures/specs/draft/fixtures/UI-015/import-expected.json), and the installed-source trace establish retained local Q/C commands, transform-based width editing, sampled ordinary layout bounds, and reconstruction on reopen. Q has local layout height19.98046875 rather than analytic20; C has29.970703125 rather than analytic30. Q width40→80 changes its X scale to2 while local commands and layout height remain unchanged. Undo restores the prior transform. Therefore recomputing layout bounds by sampling transformed world controls is incorrect for this workflow.

The coordinator's one JOB-006 native call succeeded after exact prepared SVG comparison. Its original pinned input is SHA256 `1551c4f71852b6c3a8e8f9b92eac8823acc6e06776d99adce3dfa7af5e900a8a`. The first parse completed but a host guard rejected rounded source XY; read-only recovery pinned the existing result without repeating parsing. Prepared inputs were unchanged after generation. Q Score2/30/pass1 and C Cut3/16/pass1 each produce one G0 start and256 forward G1 segments, with no closing edge. Source/manifest XY rounding is distinct from retained world commands. The JOB-006 report and [independent normalized fixture](../../../../tests/fixtures/specs/draft/fixtures/JOB-006/mixed-curved-score-cut.json) retain all514 vector records, source controls and hashes; do not regenerate the oracle from our compiler.

The observed native points follow uniform parameter values k/256. The reference analysis finds nearest-even Q correspondence using its ideal integral-X-origin polynomial and two C X milliunit discrepancies (k98 and158), while all other C coordinates match the independently rounded analytic samples. The actual prepared Q controls also contain approximately9e-14 X residuals; evaluating those exact floats with the existing Rust quantizer can change half-grid tie outcomes. Preserve and distinguish this arithmetic issue rather than erasing residuals. This does not prove a universal native sampling algorithm or its floating arithmetic. The implementation policy below intentionally names a local approximation. Renderer sampling and processing sampling are separate algorithms.

## Retained model and v7 persistence

Add a `curves` module with these public types (all serde structs/enums reject unknown fields):

```rust
pub struct CurveGeometry {
    pub start: Point,
    pub segments: Vec<CurveSegment>,
}
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CurveSegment {
    Line { to: Point },
    Quadratic { control: Point, to: Point },
    Cubic { control1: Point, control2: Point, to: Point },
}
pub struct CurveTransform {
    pub scale_x: f64,
    pub scale_y: f64,
    pub translate_x: f64,
    pub translate_y: f64,
}
pub struct CurveBounds { pub x: f64, pub y: f64, pub width: f64, pub height: f64 }
```

Add `Shape::CurvePath { id: u64, geometry: CurveGeometry, transform: CurveTransform }`, serialized with `kind:"curve_path"`. Local geometry uses physical millimetres after the existing SVG unit/viewBox mapping. A point maps as `(scale_x*x+translate_x, scale_y*y+translate_y)`. Positive diagonal scale plus translation covers the implemented layout operations; this is deliberately not an unused rotation/shear framework. Retain original Q/C type and controls; never replace geometry with tessellation or fit controls into the sampled box. Do not round persisted values to Studio's observed six decimals. Our JSON retains round-trip f64 precision.

A CurvePath has1..1024 segments, contains at least one Q/C, finite coordinates, and finite positive scales. Lines may accompany curves in the same contour. For this first evidence-backed packet it is open: reject Z on a curved contour and a final endpoint equal to its start as unsupported import/invalid serialized curve. Existing closed straight Paths remain supported. Multiple subpaths, arcs, smooth S/T shorthand, SVG transforms, fill and stroke styles outside the current parser profile remain visibly unsupported. This restriction is a backlog item, not a new definition of parity.

Default/save version becomes7. Preserve every v1–6 restriction before migration, including v3 rectangle-only settings and v6 strict groups. Old-version JSON containing `curve_path` must reject; merely deserializing old `shapes` through the expanded enum would weaken the old contracts. v6 documents otherwise migrate losslessly to7. v7 retains existing rectangle/path/group/settings representation without rewriting them. Invalid load leaves document/history/selection/placement unchanged.

Controls may lie outside the page: validation uses finite analytic world-curve bounds, not the control polygon or sampled box. All actual geometry must remain within the existing document extent policy. Reject nonfinite arithmetic, wholly degenerate geometry, collapsed previously nonzero layout axes, or an unrepresentable nonzero transform. Existing no-op/error/history policies remain. Local control magnitude is not equated with device bounds.

## Shared geometry, layout and rendering interfaces

```rust
impl CurveTransform {
    pub fn apply(self, point: Point) -> Result<Point, CurveError>;
}
pub fn layout_polyline(geometry: &CurveGeometry) -> Result<Vec<Point>, CurveError>;
pub fn layout_bounds(geometry: &CurveGeometry) -> Result<CurveBounds, CurveError>;
pub fn world_layout_bounds(geometry: &CurveGeometry, transform: CurveTransform)
    -> Result<CurveBounds, CurveError>;
pub fn analytic_bounds(geometry: &CurveGeometry, transform: CurveTransform)
    -> Result<CurveBounds, CurveError>;
pub fn world_layout_polyline(geometry: &CurveGeometry, transform: CurveTransform)
    -> Result<Vec<Point>, CurveError>;
```

Implement the independently described ordinary local midpoint sampler from the source-backed report and arithmetic reproduction with fixed initial scale1, adaptive span-derived tolerance clamped to[0.0001,1], bounded recursion, and characterized point-acceptance rules. Preserve the full mathematical start/end in rendered contours. The characterized graphics contour skips the first accepted subdivision midpoint while retaining the original move point and endpoint. Apply that rule per Q/C segment; do not omit segment junctions. If the bounded recursion cannot produce a usable contour, reject rather than silently delete unresolved geometry. General degenerate/collinear cases beyond the two fixtures are independently tested local policies, not additional observed parity. The Q/C fixture extrema must match exactly; an ordinary endpoint-only flatness tessellator that includes t1/2 instead is not a substitute. The fixed scale1 choice is a local policy beyond the observed cases: no claim about Studio's zoom-dependent sampling or editable-node analytic-bounds branch. Cache derived local sampling only by immutable geometry; do not persist redundant authoritative bounds or sample arrays.

`Shape::bounds()` uses transformed local layout bounds for CurvePath. Existing selected-target X/Y/W/H, aspect lock and group AABB use those bounds. Numeric resizing and pointer translation compose the affine with each curve transform; local commands remain byte-for-byte/equality unchanged. For affine anchor a, scale s and shift d, new scale is `old_scale*s`, and new translation is `a+(old_translation-a)*s+d`. Keep existing anchored arithmetic/representability checks. Pure held preview and final commit use the same operation. Groups may mix rectangles, straight Paths and curves.

Import adds `SvgGeometry::CurvePath { geometry: CurveGeometry }` to the existing candidate enum. The existing parser and import APIs keep their signatures. Parse absolute/relative Q/C alongside existing M/L/H/V within one contour; normalize relative commands to absolute local coordinates. A wholly straight contour still becomes existing Path. Consume and validate the complete SVG before allocation/commit. Unit/viewBox mapping and grouped aggregate placement remain unchanged; placement uses the sampled local bounds and sets the curve translation. Imports remain one history transaction and one placement advancement.

Canvas paint and stroke hit testing both use the shared world layout contour, matching the characterized ordinary renderer contour. Selection bounds derive from that same local contour and transform. Retained commands remain the exact geometry; this paint policy does not claim analytic GPU Bezier rendering. Do not replace curve artwork with native fixture polylines or render only a bounding rectangle. Existing selection/group/numeric/drag/settings controls must work on curves through the same shared controller. No new editing tool or node/control-handle editing is claimed.

Resource policy: cap derived layout points at65,537 per curve and262,144 per document; fail import/load atomically if exceeded. Keep existing1MiB SVG,500 shapes,2MB document/reply caps. These are local bounded-input policies, not observed Studio limits.

## Independent processing preview

Use uniform256 subdivisions per Q/C segment in **world geometry**, evaluated independently from retained controls, with one point per Line endpoint. Include the contour start, share consecutive segment junctions once, and preserve forward order. No automatic closure. This policy is named `uniform_256_v1`; it is not a claim about native general subdivision. Settings, passes, per-object ordering, translation provenance, S/F normalization and motion formatting retain the current JOB-004 rules. `machine_sequence_verified` remains false. No accessory/setup/tail, upload, framing or execution command is added.

```rust
pub enum CurveSamplingPolicy { Uniform256V1 }
pub struct CurveProcessingPolyline {
    pub points_mm: Vec<Point>, // world coordinates before external job translation/quantization
    pub policy: CurveSamplingPolicy,
    pub max_chord_error_mm: f64,
}
pub fn processing_polyline(geometry: &CurveGeometry, transform: CurveTransform)
    -> Result<CurveProcessingPolyline, CurveError>;
```

For each Q/C full parameterization B(t), a rigorous corresponding-chord error bound is `max ||B''(t)|| / (8*256²)`. Q has constant second derivative. C's second derivative is linear, so its norm is bounded by the larger endpoint norm. Compute in world millimetres after the affine; Line contributes zero. Report the maximum across segments. After existing coordinate quantization, add the conservative Euclidean rounding bound sqrt(2)*0.0005 mm plus a documented floating arithmetic allowance. Do not substitute a smaller data-specific measured residual for this general guarantee. Use stable de Casteljau evaluation; the arithmetic allowance must cover its bounded operations and the affine/translation/quantization steps, and reject inputs whose arithmetic bound is nonfinite rather than claiming an unconditional guarantee. Report `max_deviation_mm` on the processing item's approximation metadata; it is a bound relative to our retained analytic curve, not an error bound against vendor output. Reject nonfinite bound computation. Fixed256 is not adaptively changed in this packet; report its bound honestly at arbitrary accepted scales.

Use a separate generated-point limit65,537 and existing2MB aggregate output limit. Adjacent generated vertices that quantize identically may be coalesced as an explicit local output policy; retain order/endpoints and reject if the whole contour becomes degenerate. The approximation bound still covers coalescing identical emitted vertices. Do not apply the existing straight-input `MAX_POINTS` cap to this derived polyline or silently discard nonduplicate segments.

Extend tagged `ScoreSource` with `CurvePath { id, geometry, transform }` for ProcessingItem source provenance. Existing Rectangle/Path JSON and the rectangle/path diagnostic APIs remain unchanged; legacy Score-only document diagnostic continues to reject curves explicitly. General `preview_processing_document` accepts mixed curves and existing shapes. Existing ProcessingItem fields retain their meaning; add optional `curve_approximation` metadata, omitted for existing kinds, containing policy and reported bound. Do not relabel polyline length as exact Bezier arc length.

## Shared controller, adapters and ownership

Existing SVG export must emit retained transformed M/L/Q/C commands and unfilled styling using the normal document coordinate/viewBox conventions. Preserve Q/C rather than silently omitting curves or exporting the layout/processing polyline; use round-trip numeric formatting for controls. Export/reimport must retain world geometry within documented floating arithmetic, though resampling normalized exported world coordinates is not claimed to preserve the original local layout bounds after nonuniform scaling. Add a regression for both default and resized curves.

No new curve-specific mutation action is necessary. Existing import, select, target bounds/position/resize/translate, group/ungroup/delete, processing modes/settings, save/load and whole-document Preview actions extend to the new shape. Preserve document/revision/selection-epoch guards and one-gesture history. Update CLI/MCP schema descriptions to v7 and advertise supported curve import; keep strict unknown-field validation. Existing public controller signatures remain stable.

- Curve/core worker: `curves.rs`, model.rs, svg_import.rs, controller.rs and focused core tests; first publish types above so other workers can compile against them. Root controls lib.rs export to avoid simultaneous ownership.
- Processing worker or root after the core interface is frozen: processing.rs, score.rs source enum extension and JOB-006 independent comparison tests. No model/controller edits in that lane.
- Root/adapter worker: automation/session/MCP schema and real-process integration coverage. Existing actions extend rather than fork a second curve controller.
- Root/GUI worker: main.rs paint/hit test/selection integration and actual GUI journey, after core interfaces compile. Root serializes commits; Astra independently reviews numeric bounds, migration, history, output error claims and final workflow.

## Acceptance and remaining evidence

1. Independent import fixtures preserve Q/C commands and reproduce sampled layout boxes; analytic bounds are separately correct. Q width40→80 retains exact local commands and height19.98046875; Undo restores exact prior document. Include mixed-group scaling/translation as local supported composition tests, without claiming an additional observed Studio workflow.
2. v7 save/reopen preserves controls/transforms/settings/groups exactly at f64 round-trip precision. v1–6 migration and illegal old-version curve rejection are explicit tests. Nonfinite/oversized/collapsed/out-of-page cases are atomic. Controls outside the page with the actual curve inside remain accepted.
3. JOB-006 compares every emitted native coordinate to independent polynomial evaluation. Assert the published ideal-grid residual pattern, including the two named C milliunit differences, separately from native-versus-our-implementation differences. Preserve exact prepared controls and the existing Rust quantizer: record all additional half-grid float/tie discrepancies explicitly instead of normalizing controls or using a blanket tolerance. Assert count/order/open endpoints and S/F. Verify approximation bound independently at dense parameter samples and include nonuniform scale/translated multi-segment cases.
4. Real CLI/MCP attached tests import curves, modify stored processing settings and geometry, observe the same GUI document/Undo, save/reopen and get mixed-document Preview with approximation metadata. Stale mutation/read guards still work.
5. Actual GUI journey: native file import Q then C, select their strokes, inspect X/Y/W/H, unlock width and change40→80/Undo, drag, set Q Score2/30 and C Cut3/16, save/reopen, Preview both curved trajectories, remote transform invalidates Preview, recompile and Undo restore geometry. Test one mixed group import and selection. Curves must paint as curves in Design and independent emitted polylines in Preview.

Pending follow-up is bounded: trace native subdivision/rounding if exact general motion parity is needed, and observe closed curved contours/node editing separately. Do not repeat JOB-006 or wait for the entire native optimizer before implementing this useful workflow.
