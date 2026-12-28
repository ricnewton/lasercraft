//! Pure offline processing preview for retained Score/Cut profiles and passes.
//!
//! Each object supplies an independent motion body. These bodies are not a
//! runnable machine job and imply no inter-object cut or physical behavior.

use crate::ErrorCode;
use crate::curves::{
    CurveApproximation, CurveGeometry, CurveSegment, CurveTransform, curve_arithmetic_allowance,
    processing_polyline,
};
use crate::model::{
    Document, Point, ProcessSettings, ProcessingDocumentOrdering, ProcessingMode, Shape,
};
use crate::score::{
    PlanarTranslation, ScoreError, ScoreItem, ScoreSource, compile_processing_line,
    compile_processing_path, compile_processing_primitive, compile_score_rectangle,
    normalize_parameters, push_motion_line, quantize,
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProcessingDocumentMode {
    OfflineProcessingDocument,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProcessingRepeatOrder {
    ObjectContiguousSameDirection,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProcessingItem {
    pub source: ScoreSource,
    pub mode: ProcessingMode,
    pub settings: ProcessSettings,
    pub translation: PlanarTranslation,
    pub normalized_power_s: f64,
    pub normalized_feed_f: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contours: Option<Vec<crate::compound::CompiledContour>>,
    /// Legacy single outline; empty for compound Text.
    pub emitted_points: Vec<Point>,
    /// Object-local all-pass body, without setup, connectors or tail commands.
    pub motion_body: String,
    pub outline_length_mm: f64,
    pub processing_length_mm: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub curve_approximation: Option<CurveApproximation>,
}

fn compile_curve(
    id: u64,
    geometry: &CurveGeometry,
    transform: CurveTransform,
    settings: crate::score::ScoreSettings,
    translation: PlanarTranslation,
) -> Result<(ScoreItem, CurveApproximation), ScoreError> {
    let (normalized_power_s, normalized_feed_f) = normalize_parameters(settings, translation)?;
    let sampled = processing_polyline(geometry, transform).map_err(|error| match error {
        crate::curves::CurveError::Arithmetic => ScoreError::ArithmeticOverflow,
        crate::curves::CurveError::ResourceLimit => ScoreError::CurveSamplingLimit,
        crate::curves::CurveError::InvalidGeometry => ScoreError::InvalidPathGeometry,
    })?;
    let max_arithmetic_error_mm = curve_arithmetic_allowance(geometry, transform, translation)?;
    let max_quantization_error_mm = 2.0_f64.sqrt() * 0.0005;
    let max_deviation_mm =
        sampled.max_chord_error_mm + max_quantization_error_mm + max_arithmetic_error_mm;
    if !max_deviation_mm.is_finite() {
        return Err(ScoreError::ArithmeticOverflow);
    }
    let mut emitted_points = Vec::with_capacity(sampled.points_mm.len());
    for point in sampled.points_mm {
        let emitted = Point {
            x: quantize(point.x - translation.x_offset_mm)?,
            y: quantize(point.y - translation.y_offset_mm)?,
        };
        // Identical quantized neighbours describe a zero-length chord. Removing
        // them changes neither the polyline's image nor its approximation bound.
        if emitted_points.last() != Some(&emitted) {
            emitted_points.push(emitted);
        }
    }
    if emitted_points.len() < 2 {
        return Err(ScoreError::QuantizedSegmentCollapse);
    }
    if geometry
        .segments
        .last()
        .is_some_and(|segment| segment.to() == geometry.start)
    {
        if emitted_points.first() != emitted_points.last() {
            return Err(ScoreError::QuantizedSegmentCollapse);
        }
        let mut distinct = Vec::with_capacity(3);
        for point in &emitted_points[..emitted_points.len() - 1] {
            if !distinct.contains(point) {
                distinct.push(*point);
                if distinct.len() == 3 {
                    break;
                }
            }
        }
        if distinct.len() < 3 {
            return Err(ScoreError::QuantizedSegmentCollapse);
        }
    }
    Ok((
        ScoreItem {
            source: ScoreSource::CurvePath {
                id,
                geometry: geometry.clone(),
                transform,
            },
            settings,
            translation,
            normalized_power_s,
            normalized_feed_f,
            emitted_points,
            // The common processing loop below produces the all-pass body.
            motion_body: String::new(),
        },
        CurveApproximation {
            policy: sampled.policy,
            max_chord_error_mm: sampled.max_chord_error_mm,
            max_quantization_error_mm,
            max_arithmetic_error_mm,
            max_deviation_mm,
        },
    ))
}

/// Cut an item's outlines at the bed edge. `None` when every outline is on
/// the bed; otherwise the on-bed pieces, each keeping its source contour index.
/// `CutOptionsOffBed` when the edge would open a closed outline whose kerf,
/// overcut or tabs (`cut_options`) only apply to closed outlines.
fn clip_outlines(
    id: u64,
    contours: &Option<Vec<crate::compound::CompiledContour>>,
    emitted_points: &[Point],
    curve_approximation: Option<CurveApproximation>,
    bed: crate::bed_clip::BedRect,
    cut_options: bool,
) -> Result<Option<Vec<crate::compound::CompiledContour>>, ProcessingError> {
    let sources: Vec<(u32, &[Point], Option<CurveApproximation>)> = match contours {
        Some(contours) => contours
            .iter()
            .map(|c| {
                (
                    c.contour_index,
                    c.emitted_points.as_slice(),
                    c.curve_approximation,
                )
            })
            .collect(),
        None => vec![(0, emitted_points, curve_approximation)],
    };
    let clipped: Vec<_> = sources
        .iter()
        .map(|(_, points, _)| crate::bed_clip::clip_polyline(points, bed))
        .collect();
    if clipped.iter().all(Option::is_none) {
        return Ok(None);
    }
    let opened_closed = |(&(_, points, _), clipped): (&(u32, &[Point], _), &Option<Vec<_>>)| {
        crate::cut_path::closed(points) && clipped.as_ref().is_some_and(|p| !p.is_empty())
    };
    if cut_options && sources.iter().zip(&clipped).any(opened_closed) {
        return Err(ProcessingError::CutOptionsOffBed { id });
    }
    // Record each source contour's nesting before clipping opens any of them:
    // Cut kerf offsets a hole inward.
    let holes: Vec<bool> = sources
        .iter()
        .map(|&(index, points, _)| {
            crate::cut_path::is_hole_among(
                sources.iter().map(|&(i, p, _)| (i, p)),
                Some(index),
                points[0],
            )
        })
        .collect();
    let mut pieces = Vec::new();
    for (((contour_index, points, approximation), clipped), hole) in
        sources.iter().zip(clipped).zip(holes)
    {
        for emitted_points in clipped.unwrap_or_else(|| vec![points.to_vec()]) {
            pieces.push(crate::compound::CompiledContour {
                contour_index: *contour_index,
                outline_length_mm: crate::bed_clip::polyline_length(&emitted_points),
                emitted_points,
                curve_approximation: *approximation,
                source_hole: Some(hole),
            });
        }
    }
    Ok(Some(pieces))
}

/// Independently tessellate and quantize contours without introducing bridges.
pub fn compile_compound(
    outline: &crate::compound::CompoundOutline,
    transform: CurveTransform,
    translation: PlanarTranslation,
) -> Result<Vec<crate::compound::CompiledContour>, ScoreError> {
    // Reuse the shared parameter admission path for translation provenance.
    normalize_parameters(
        crate::score::ScoreSettings {
            power_percent: 0.0,
            speed_mm_s: 1.0,
        },
        translation,
    )?;
    let sampled =
        crate::compound::processing_polylines(outline, transform).map_err(|error| match error {
            crate::curves::CurveError::Arithmetic => ScoreError::ArithmeticOverflow,
            crate::curves::CurveError::ResourceLimit => ScoreError::CurveSamplingLimit,
            crate::curves::CurveError::InvalidGeometry => ScoreError::InvalidPathGeometry,
        })?;
    let mut result = Vec::with_capacity(sampled.len());
    for (index, (source, sampled)) in outline.contours.iter().zip(sampled).enumerate() {
        let mut points = Vec::with_capacity(sampled.points_mm.len());
        for p in sampled.points_mm {
            let p = Point {
                x: quantize(p.x - translation.x_offset_mm)?,
                y: quantize(p.y - translation.y_offset_mm)?,
            };
            if points.last() != Some(&p) {
                points.push(p);
            }
        }
        let distinct = points
            .first()
            .zip(points.iter().find(|point| Some(*point) != points.first()))
            .is_some_and(|(first, second)| {
                points.iter().any(|point| point != first && point != second)
            });
        let geometry = CurveGeometry {
            start: source.start,
            segments: source.segments.clone(),
        };
        let bounds =
            crate::curves::analytic_bounds_contour(&geometry, transform).map_err(|error| {
                match error {
                    crate::curves::CurveError::Arithmetic => ScoreError::ArithmeticOverflow,
                    crate::curves::CurveError::ResourceLimit => ScoreError::CurveSamplingLimit,
                    crate::curves::CurveError::InvalidGeometry => ScoreError::InvalidPathGeometry,
                }
            })?;
        let spans = points.iter().fold(
            [
                f64::INFINITY,
                f64::NEG_INFINITY,
                f64::INFINITY,
                f64::NEG_INFINITY,
            ],
            |[min_x, max_x, min_y, max_y], p| {
                [
                    min_x.min(p.x),
                    max_x.max(p.x),
                    min_y.min(p.y),
                    max_y.max(p.y),
                ]
            },
        );
        // A closed contour needs an area; an open stroke only a length.
        if (source.closed && (!distinct || points.first() != points.last()))
            || points.len() < 2
            || (bounds.width > 0.0 && spans[0] == spans[1])
            || (bounds.height > 0.0 && spans[2] == spans[3])
        {
            return Err(ScoreError::QuantizedSegmentCollapse);
        }
        let mut length = 0.0;
        for edge in points.windows(2) {
            length += (edge[1].x - edge[0].x).hypot(edge[1].y - edge[0].y);
        }
        if !length.is_finite() {
            return Err(ScoreError::ArithmeticOverflow);
        }
        if length == 0.0 {
            return Err(ScoreError::QuantizedSegmentCollapse);
        }
        let curved = source
            .segments
            .iter()
            .any(|s| !matches!(s, CurveSegment::Line { .. }));
        let approximation = if curved {
            let geometry = CurveGeometry {
                start: source.start,
                segments: source.segments.clone(),
            };
            let arithmetic = curve_arithmetic_allowance(&geometry, transform, translation)?;
            let quantization = 2.0_f64.sqrt() * 0.0005;
            let deviation = sampled.max_chord_error_mm + quantization + arithmetic;
            if !deviation.is_finite() {
                return Err(ScoreError::ArithmeticOverflow);
            }
            Some(CurveApproximation {
                policy: sampled.policy,
                max_chord_error_mm: sampled.max_chord_error_mm,
                max_quantization_error_mm: quantization,
                max_arithmetic_error_mm: arithmetic,
                max_deviation_mm: deviation,
            })
        } else {
            None
        };
        result.push(crate::compound::CompiledContour {
            source_hole: None,
            contour_index: index as u32,
            emitted_points: points,
            outline_length_mm: length,
            curve_approximation: approximation,
        });
    }
    Ok(result)
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProcessingDocumentPreview {
    pub mode: ProcessingDocumentMode,
    pub ordering: ProcessingDocumentOrdering,
    pub repeat_order: ProcessingRepeatOrder,
    pub machine_sequence_verified: bool,
    pub translation: PlanarTranslation,
    pub items: Vec<ProcessingItem>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fill_items: Vec<crate::vector_fill::FillItem>,
    /// Output objects left out because none of their output is on the bed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub off_bed_ids: Vec<u64>,
    pub total_outline_length_mm: f64,
    pub total_processing_length_mm: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ProcessingError {
    #[error("automatic_routing_start_required")]
    AutomaticRoutingStartRequired,
    #[error("unsupported_active_fill_processing: shape #{id}")]
    ActiveFillUnsupported { id: u64 },
    #[error("{cause}: shape #{id}")]
    Fill {
        id: u64,
        cause: crate::vector_fill::FillError,
    },
    #[error(
        "Automatic ordering works on one layer at a time; turn Output off for the other layers or use document order"
    )]
    AutomaticOrderingSpansLayers,
    #[error("stable_grouping_requires_explicit_layer_priority")]
    InvalidPlanningKeys,
    #[error("stable_grouping_requires_vector_outlines")]
    UnsupportedGroupingShape,
    #[error("raster_processing_not_implemented")]
    RasterUnsupported,
    #[error("Processing document is invalid")]
    InvalidDocument,
    #[error("A clipping mask's shape is open or clips something it can't; release the mask")]
    ClipMask,
    #[error("No design elements are available on the canvas.")]
    EmptyDocument,
    #[error("Nothing to process is on the bed. Move the design onto the bed and try again.")]
    NothingOnBed,
    #[error(
        "Object #{id} hangs off the bed, so its kerf, overcut and tabs can't be cut. Move it onto the bed or turn those Cut options off."
    )]
    CutOptionsOffBed { id: u64 },
    #[error("Processing object #{id}: {cause}")]
    Item { id: u64, cause: ScoreError },
    #[error("Processing outline length exceeds finite numeric range")]
    ArithmeticOverflow,
    #[error("Processing preview exceeds 2 MB reply limit")]
    OutputTooLarge,
    #[error("Internal processing plan exceeds 256 MiB limit")]
    JobPlanTooLarge,
}

impl ErrorCode for ProcessingError {
    fn code(&self) -> &'static str {
        match self {
            Self::AutomaticRoutingStartRequired => "automatic_routing_start_required",
            Self::ActiveFillUnsupported { .. } => "unsupported_active_fill_processing",
            Self::Fill { cause, .. } => cause.code(),
            Self::RasterUnsupported => "raster_processing_not_implemented",
            _ => "validation_error",
        }
    }
}

/// Validate the opt-in grouping contract without coercing absent keys or geometry.
pub fn validate_processing_ordering(document: &Document) -> Result<(), ProcessingError> {
    if document.processing_ordering == ProcessingDocumentOrdering::AutoContainedNearby {
        // Automatic ordering routes all output as one set, so it cannot keep
        // the cut list's layer order.
        let layers = document.shape_layers();
        let used: std::collections::HashSet<_> = document
            .output_shapes(crate::output::OutputScope::PRIMARY)
            .filter_map(|shape| layers.get(&shape.id()))
            .collect();
        if used.len() > 1 {
            return Err(ProcessingError::AutomaticOrderingSpansLayers);
        }
    }
    if document.processing_ordering != ProcessingDocumentOrdering::StableLayerPriority {
        return Ok(());
    }
    for shape in document.output_shapes(crate::output::OutputScope::PRIMARY) {
        if !matches!(
            shape,
            Shape::Rectangle { .. }
                | Shape::Path { .. }
                | Shape::Line { .. }
                | Shape::RegularPolygon { .. }
                | Shape::Star { .. }
                | Shape::CurvePath { .. }
                | Shape::Ellipse { .. }
                | Shape::Text { .. }
                | Shape::Outline { .. }
                | Shape::Code { .. }
        ) {
            return Err(ProcessingError::UnsupportedGroupingShape);
        }
        if !document
            .planning_assignments
            .iter()
            .any(|a| a.shape_id == shape.id())
        {
            return Err(ProcessingError::InvalidPlanningKeys);
        }
    }
    Ok(())
}

/// Sort completed source-bound objects only. Ties retain original encounter order.
pub(crate) fn order_processing_items<T>(
    document: &Document,
    items: &mut [T],
    id: impl Fn(&T) -> u64,
) -> Result<(), ProcessingError> {
    validate_processing_ordering(document)?;
    if document.processing_ordering == ProcessingDocumentOrdering::StableLayerPriority {
        // Validate every completed item's association before any mutation.
        if items.iter().any(|v| {
            !document
                .planning_assignments
                .iter()
                .any(|a| a.shape_id == id(v))
        }) {
            return Err(ProcessingError::InvalidPlanningKeys);
        }
        let rank = document.output_rank();
        items.sort_by_key(|v| {
            let key = document
                .planning_assignments
                .iter()
                .find(|a| a.shape_id == id(v))
                .expect("validated source ID");
            (rank(id(v)), key.layer_id, key.priority_id)
        });
    }
    Ok(())
}

/// Compile one independently authored body per object in local document order.
/// Neutral Cut and Score use the same literal outline in this bounded slice.
pub fn compile_processing_document(
    document: &Document,
    translation: PlanarTranslation,
) -> Result<ProcessingDocumentPreview, ProcessingError> {
    compile_whole_document(document, translation, ProcessingBudget::Job)
}

/// The same, refused when it is too large to send in one reply.
pub fn compile_processing_reply(
    document: &Document,
    translation: PlanarTranslation,
) -> Result<ProcessingDocumentPreview, ProcessingError> {
    compile_whole_document(document, translation, ProcessingBudget::Reply)
}

fn compile_whole_document(
    document: &Document,
    translation: PlanarTranslation,
    budget: ProcessingBudget,
) -> Result<ProcessingDocumentPreview, ProcessingError> {
    let masked = document.masked().map_err(|_| ProcessingError::ClipMask)?;
    let document = &*masked;
    if document.processing_ordering == ProcessingDocumentOrdering::AutoContainedNearby {
        return Err(ProcessingError::AutomaticRoutingStartRequired);
    }
    compile_document(document, translation, budget, false)
}

pub(crate) fn compile_vectors_for_prepared(
    document: &Document,
    translation: PlanarTranslation,
) -> Result<ProcessingDocumentPreview, ProcessingError> {
    compile_document(document, translation, ProcessingBudget::Job, true)
}
/// A processing preview sent as a reply stays small enough for one.
pub const MAX_REPLY_BYTES: usize = 2_000_000;
#[derive(Clone, Copy)]
enum ProcessingBudget {
    Reply,
    Job,
}
impl ProcessingBudget {
    fn limit(self) -> usize {
        match self {
            Self::Reply => MAX_REPLY_BYTES,
            Self::Job => crate::job::MAX_PLANAR_JOB_BYTES,
        }
    }
    fn error(self) -> ProcessingError {
        match self {
            Self::Reply => ProcessingError::OutputTooLarge,
            Self::Job => ProcessingError::JobPlanTooLarge,
        }
    }
}
struct BoundedPlanCounter {
    remaining: usize,
}
impl std::io::Write for BoundedPlanCounter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.remaining = self
            .remaining
            .checked_sub(bytes.len())
            .ok_or_else(|| std::io::Error::other("Processing plan limit reached"))?;
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
fn compile_document(
    document: &Document,
    translation: PlanarTranslation,
    budget: ProcessingBudget,
    skip_raster: bool,
) -> Result<ProcessingDocumentPreview, ProcessingError> {
    document
        .validate_for_processing()
        .map_err(|_| ProcessingError::InvalidDocument)?;
    validate_processing_ordering(document)?;
    if !skip_raster
        && document
            .output_shapes(crate::output::OutputScope::PRIMARY)
            .any(|shape| matches!(shape, Shape::Bitmap { .. }))
    {
        return Err(ProcessingError::RasterUnsupported);
    }
    if document
        .output_shapes(crate::output::OutputScope::PRIMARY)
        .next()
        .is_none()
    {
        return Err(ProcessingError::EmptyDocument);
    }
    let bed = crate::bed_clip::BedRect::for_document(document, translation);
    let mut off_bed_ids = Vec::new();
    let mut fill_items = Vec::new();
    let mut fill_records = 0usize;
    let mut items = Vec::with_capacity(document.shapes.len());
    let mut total_outline_length_mm = 0.0;
    let mut total_processing_length_mm = 0.0;
    let mut body_bytes = 0usize;
    let bindings: std::collections::HashMap<u64, _> = document
        .processing_settings
        .iter()
        .map(|binding| (binding.shape_id, binding))
        .collect();
    for shape in document.output_shapes(crate::output::OutputScope::PRIMARY) {
        if skip_raster && matches!(shape, Shape::Bitmap { .. }) {
            continue;
        }
        let id = shape.id();
        let binding = bindings.get(&id).ok_or(ProcessingError::InvalidDocument);
        if let Ok(binding) = binding
            && binding.active_operation == crate::material_context::VectorOperation::Fill
        {
            let settings = &binding.fill.settings;
            let mut fill = if settings.fill_type == crate::material_context::FillType::Offset {
                crate::cut_path::offset_fill(shape, settings, translation)
            } else {
                crate::vector_fill::compile_rectangle(shape, settings, translation)
            }
            .map_err(|cause| ProcessingError::Fill { id, cause })?;
            if !crate::bed_clip::clip_fill_rows(&mut fill, bed) {
                off_bed_ids.push(id);
                continue;
            }
            fill_records += fill.moves.len();
            if fill_records > 262_144 {
                return Err(ProcessingError::Fill {
                    id,
                    cause: crate::vector_fill::FillError::Resource,
                });
            }
            total_processing_length_mm += fill.processing_length_mm;
            fill_items.push(fill);
            continue;
        }
        let resolved = binding?
            .resolved()
            .map_err(|_| ProcessingError::InvalidDocument)?;
        let settings = resolved.active_settings();
        let mut curve_approximation = None;
        let mut contours = None;
        let one_pass: ScoreItem = match shape {
            Shape::Bitmap { .. } => return Err(ProcessingError::RasterUnsupported),
            Shape::Text { .. } | Shape::Outline { .. } | Shape::Code { .. } => {
                let (outline, transform) =
                    shape.compound().ok_or(ProcessingError::InvalidDocument)?;
                let (normalized_power_s, normalized_feed_f) =
                    normalize_parameters(settings.score_projection(), translation)
                        .map_err(|cause| ProcessingError::Item { id, cause })?;
                contours = Some(
                    compile_compound(outline, transform, translation)
                        .map_err(|cause| ProcessingError::Item { id, cause })?,
                );
                Ok(ScoreItem {
                    source: match shape {
                        Shape::Text { spec, .. } => ScoreSource::Text {
                            id,
                            spec: Box::new(spec.clone()),
                            transform,
                        },
                        _ => ScoreSource::Outline {
                            id,
                            outline: outline.clone(),
                            transform,
                        },
                    },
                    settings: settings.score_projection(),
                    translation,
                    normalized_power_s,
                    normalized_feed_f,
                    emitted_points: Vec::new(),
                    motion_body: String::new(),
                })
            }
            Shape::Rectangle { id, .. } if shape.has_curve_outline() => {
                let (geometry, transform) = shape
                    .curve_outline()
                    .expect("curve outline")
                    .map_err(|_| ProcessingError::InvalidDocument)?;
                compile_curve(
                    *id,
                    &geometry,
                    transform,
                    settings.score_projection(),
                    translation,
                )
                .map(|(item, approximation)| {
                    curve_approximation = Some(approximation);
                    item
                })
            }
            Shape::Rectangle { .. } => {
                compile_score_rectangle(shape, settings.score_projection(), translation)
                    .map(ScoreItem::from)
            }
            Shape::Path { .. } => {
                compile_processing_path(shape, settings.score_projection(), translation)
                    .map(ScoreItem::from)
            }
            Shape::Line { .. } => {
                compile_processing_line(shape, settings.score_projection(), translation)
            }
            Shape::RegularPolygon { .. } | Shape::Star { .. } => {
                compile_processing_primitive(shape, settings.score_projection(), translation)
            }
            Shape::CurvePath {
                id,
                geometry,
                transform,
            } => compile_curve(
                *id,
                geometry,
                *transform,
                settings.score_projection(),
                translation,
            )
            .map(|(item, approximation)| {
                curve_approximation = Some(approximation);
                item
            }),
            Shape::Ellipse {
                id,
                radius_x,
                radius_y,
                transform,
            } => {
                let geometry = crate::curves::ellipse_geometry(*radius_x, *radius_y)
                    .map_err(|_| ProcessingError::InvalidDocument)?;
                compile_curve(
                    *id,
                    &geometry,
                    *transform,
                    settings.score_projection(),
                    translation,
                )
                .map(|(mut item, approximation)| {
                    item.source = ScoreSource::Ellipse {
                        id: *id,
                        radius_x: *radius_x,
                        radius_y: *radius_y,
                        transform: *transform,
                    };
                    curve_approximation = Some(approximation);
                    item
                })
            }
        }
        .map_err(|cause| ProcessingError::Item { id, cause })?;
        let mut one_pass = one_pass;
        if let Some(clipped) = clip_outlines(
            id,
            &contours,
            &one_pass.emitted_points,
            curve_approximation,
            bed,
            settings.cut_options.active(),
        )? {
            if clipped.is_empty() {
                off_bed_ids.push(id);
                continue;
            }
            contours = Some(clipped);
            one_pass.emitted_points = Vec::new();
        }
        let outlines: Vec<&[Point]> = match &contours {
            Some(contours) => contours
                .iter()
                .map(|c| c.emitted_points.as_slice())
                .collect(),
            None => vec![one_pass.emitted_points.as_slice()],
        };
        let mut outline_length_mm = 0.0;
        for edge in outlines.iter().flat_map(|points| points.windows(2)) {
            let length = (edge[1].x - edge[0].x).hypot(edge[1].y - edge[0].y);
            outline_length_mm += length;
            if !length.is_finite() || !outline_length_mm.is_finite() {
                return Err(ProcessingError::ArithmeticOverflow);
            }
        }
        let processing_length_mm = outline_length_mm * f64::from(settings.passes);
        total_outline_length_mm += outline_length_mm;
        total_processing_length_mm += processing_length_mm;
        if !processing_length_mm.is_finite()
            || !total_outline_length_mm.is_finite()
            || !total_processing_length_mm.is_finite()
        {
            return Err(ProcessingError::ArithmeticOverflow);
        }
        // Each fixed-three-decimal XY record occupies at least 17 bytes.
        // This lower bound is safe even when quantization removed neighbours;
        // reject impossible repeated bodies before allocating their strings.
        let records = outlines
            .iter()
            .try_fold(0usize, |count, points| count.checked_add(points.len()))
            .and_then(|count| count.checked_mul(usize::from(settings.passes)))
            .ok_or_else(|| budget.error())?;
        let minimum = records
            .checked_mul(17)
            .and_then(|bytes| body_bytes.checked_add(bytes))
            .ok_or_else(|| budget.error())?;
        if minimum > budget.limit() {
            return Err(budget.error());
        }
        let mut motion_body = String::new();
        for points in outlines {
            for pass in 0..settings.passes {
                for (index, point) in points.iter().enumerate() {
                    let opcode = if index == 0 { "G0" } else { "G1" };
                    let power_feed = (pass == 0 && index == 1)
                        .then_some((one_pass.normalized_power_s, one_pass.normalized_feed_f));
                    let before = motion_body.len();
                    push_motion_line(&mut motion_body, opcode, *point, power_feed);
                    body_bytes = body_bytes
                        .checked_add(motion_body.len() - before)
                        .ok_or_else(|| budget.error())?;
                    if body_bytes > budget.limit() {
                        return Err(budget.error());
                    }
                }
            }
        }
        items.push(ProcessingItem {
            contours,
            source: one_pass.source,
            mode: resolved.active_mode,
            settings,
            translation,
            normalized_power_s: one_pass.normalized_power_s,
            normalized_feed_f: one_pass.normalized_feed_f,
            emitted_points: one_pass.emitted_points,
            motion_body,
            outline_length_mm,
            processing_length_mm,
            curve_approximation,
        });
    }
    // The internal prepared compiler still consumes vectors in document order.
    // Its completed Vector/Raster objects are ordered after source association.
    if !skip_raster {
        order_processing_items(document, &mut items, |v| v.source.id())?;
        if items.is_empty() && fill_items.is_empty() {
            return Err(ProcessingError::NothingOnBed);
        }
    }
    let preview = ProcessingDocumentPreview {
        mode: ProcessingDocumentMode::OfflineProcessingDocument,
        ordering: document.processing_ordering,
        repeat_order: ProcessingRepeatOrder::ObjectContiguousSameDirection,
        machine_sequence_verified: false,
        translation,
        items,
        fill_items,
        off_bed_ids,
        total_outline_length_mm,
        total_processing_length_mm,
    };
    // Only a reply is sent as JSON. A job plan stays in memory, bounded by
    // its motion bodies above and the job's own byte limit.
    if let ProcessingBudget::Reply = budget {
        let mut counter = BoundedPlanCounter {
            remaining: budget.limit(),
        };
        serde_json::to_writer(&mut counter, &preview).map_err(|_| budget.error())?;
    }
    Ok(preview)
}

#[cfg(test)]
mod clip_tests {
    use super::*;
    use crate::compound::CompiledContour;

    fn contour(index: u32, x0: f64, y0: f64, x1: f64, y1: f64) -> CompiledContour {
        CompiledContour {
            contour_index: index,
            emitted_points: vec![
                Point { x: x0, y: y0 },
                Point { x: x1, y: y0 },
                Point { x: x1, y: y1 },
                Point { x: x0, y: y1 },
                Point { x: x0, y: y0 },
            ],
            outline_length_mm: 0.,
            curve_approximation: None,
            source_hole: None,
        }
    }

    #[test]
    fn a_hole_stays_a_hole_when_the_bed_edge_opens_its_outer_contour() {
        let bed = crate::bed_clip::BedRect {
            min_x: 0.,
            min_y: 0.,
            max_x: 300.,
            max_y: 300.,
        };
        let contours = vec![
            contour(0, -10., 10., 310., 100.),
            contour(1, 50., 30., 80., 60.),
        ];
        let clipped = clip_outlines(1, &Some(contours.clone()), &[], None, bed, false)
            .unwrap()
            .unwrap();
        assert!(matches!(
            clip_outlines(1, &Some(contours.clone()), &[], None, bed, true),
            Err(ProcessingError::CutOptionsOffBed { id: 1 })
        ));
        let outer: Vec<_> = clipped.iter().filter(|c| c.contour_index == 0).collect();
        let hole: Vec<_> = clipped.iter().filter(|c| c.contour_index == 1).collect();
        assert_eq!((outer.len(), hole.len()), (2, 1));
        assert!(outer.iter().all(|c| c.source_hole == Some(false)));
        assert_eq!(hole[0].source_hole, Some(true));
        assert_eq!(hole[0].emitted_points, contours[1].emitted_points);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ProcessSettings, ProcessingAssignment};
    use serde_json::Value;

    #[test]
    fn plan_counter_has_exact_fixed_reply_and_job_boundaries() {
        use std::io::Write;
        for budget in [ProcessingBudget::Reply, ProcessingBudget::Job] {
            let mut counter = BoundedPlanCounter {
                remaining: budget.limit(),
            };
            let chunk = vec![0u8; 1 << 20];
            let mut left = budget.limit();
            while left > 0 {
                let n = left.min(chunk.len());
                counter.write_all(&chunk[..n]).unwrap();
                left -= n;
            }
            assert_eq!(counter.remaining, 0);
            assert!(counter.write_all(&[0]).is_err());
        }
        assert_eq!(ProcessingBudget::Reply.limit(), MAX_REPLY_BYTES);
        assert_eq!(
            ProcessingBudget::Job.limit(),
            crate::job::MAX_PLANAR_JOB_BYTES
        );
        assert_ne!(
            ProcessingBudget::Job.error(),
            ProcessingBudget::Reply.error()
        );
    }

    fn pair(value: &Value) -> Point {
        Point {
            x: value[0].as_f64().unwrap(),
            y: value[1].as_f64().unwrap(),
        }
    }

    #[test]
    fn two_pass_mixed_oracle_repeats_same_direction_and_modal_settings_once() {
        let fixture: Value = serde_json::from_str(include_str!(
            "../../../tests/fixtures/specs/draft/fixtures/JOB-004/score-cut-repeat.json"
        ))
        .unwrap();
        let l = &fixture["objects"]["L"]["canvas"]["sourcePathVerticesMm"];
        let c = &fixture["objects"]["C"]["canvas"]["boundsMm"];
        let document = Document {
            shapes: vec![
                Shape::Path {
                    id: 1,
                    points: l.as_array().unwrap().iter().map(pair).collect(),
                    transform: Default::default(),
                },
                Shape::Rectangle {
                    reflection: Default::default(),
                    corners: Default::default(),
                    transform: Default::default(),
                    id: 2,
                    x: c["x"].as_f64().unwrap(),
                    y: c["y"].as_f64().unwrap(),
                    width: c["width"].as_f64().unwrap(),
                    height: c["height"].as_f64().unwrap(),
                },
            ],
            processing_settings: vec![
                ProcessingAssignment {
                    shape_id: 1,
                    active_mode: ProcessingMode::Score,
                    score: Some(ProcessSettings {
                        power_percent: 2.0,
                        speed_mm_s: 30.0,
                        passes: 2,
                        cut_options: Default::default(),
                    }),
                    cut: None,
                }
                .into(),
                ProcessingAssignment {
                    shape_id: 2,
                    active_mode: ProcessingMode::Cut,
                    score: None,
                    cut: Some(ProcessSettings {
                        power_percent: 3.0,
                        speed_mm_s: 16.0,
                        passes: 2,
                        cut_options: Default::default(),
                    }),
                }
                .into(),
            ],
            ..Document::default()
        }
        .with_vector_bindings();
        let preview =
            compile_processing_document(&document, PlanarTranslation::explicit_offline(29.0, 0.0))
                .unwrap();
        assert_eq!(preview.items.len(), 2);
        assert_eq!(preview.items[0].source.id(), 1);
        assert_eq!(preview.items[1].source.id(), 2);
        assert_eq!(preview.items[0].mode, ProcessingMode::Score);
        assert_eq!(preview.items[1].mode, ProcessingMode::Cut);
        assert!(!preview.machine_sequence_verified);
        assert_eq!(
            preview.repeat_order,
            ProcessingRepeatOrder::ObjectContiguousSameDirection
        );
        assert!((preview.total_outline_length_mm - 239.585).abs() < 1e-9);
        assert!((preview.total_processing_length_mm - 479.170).abs() < 1e-9);

        let records = fixture["motion"]["records"].as_array().unwrap();
        assert_eq!(records.len(), 16);
        for (object, item) in [("L", &preview.items[0]), ("C", &preview.items[1])] {
            let mut expected = String::new();
            for record in records.iter().filter(|record| record["object"] == object) {
                let opcode = record["opcode"].as_str().unwrap();
                let x = record["x"].as_f64().unwrap();
                let y = record["y"].as_f64().unwrap();
                expected.push_str(&format!("{opcode} X{x:.3} Y{y:.3}"));
                if let Some(power) = record["explicitS"].as_f64() {
                    expected.push_str(&format!(" S{}", crate::score::plain_decimal(power)));
                }
                if let Some(feed) = record["explicitF"].as_f64() {
                    expected.push_str(&format!(" F{}", crate::score::plain_decimal(feed)));
                }
                expected.push('\n');
            }
            assert_eq!(item.motion_body, expected);
            assert_eq!(item.motion_body.matches(" S").count(), 1);
            assert_eq!(item.motion_body.matches(" F").count(), 1);
            assert_eq!(item.motion_body.matches("G0 ").count(), 2);
        }
    }

    #[test]
    fn rejects_unsupported_geometry_and_bounded_large_reply() {
        let mut document = Document::default();
        assert_eq!(
            compile_processing_document(&document, PlanarTranslation::document_coordinates()),
            Err(ProcessingError::EmptyDocument)
        );
        document.shapes.push(Shape::Path {
            id: 1,
            points: vec![Point { x: 1.0, y: 1.0 }, Point { x: 1.0, y: 1.0 }],
            transform: Default::default(),
        });
        assert_eq!(
            compile_processing_document(&document, PlanarTranslation::document_coordinates()),
            Err(ProcessingError::InvalidDocument)
        );
        document.shapes.clear();
        for id in 1..=10 {
            document.shapes.push(Shape::Path {
                id,
                points: (0..1024)
                    .map(|i| Point {
                        x: 1.0 + f64::from(i) * 0.1,
                        y: f64::from(u32::try_from(id).unwrap()),
                    })
                    .collect(),
                transform: Default::default(),
            });
            document.processing_settings.push(
                ProcessingAssignment {
                    shape_id: id,
                    active_mode: ProcessingMode::Score,
                    score: Some(ProcessSettings {
                        power_percent: 2.0,
                        speed_mm_s: 30.0,
                        passes: 10,
                        cut_options: Default::default(),
                    }),
                    cut: None,
                }
                .into(),
            );
        }
        document.validate().unwrap();
        assert!(document.to_json().unwrap().len() < crate::model::MAX_FILE_BYTES);
        assert_eq!(
            compile_processing_reply(&document, PlanarTranslation::document_coordinates()),
            Err(ProcessingError::OutputTooLarge)
        );
        // The canvas preview and the frame stay in memory: no reply, no limit.
        assert!(
            compile_processing_document(&document, PlanarTranslation::document_coordinates())
                .is_ok()
        );
    }
    fn closed_document(points: Vec<Point>) -> Document {
        Document {
            shapes: vec![Shape::Path {
                id: 1,
                points,
                transform: Default::default(),
            }],
            processing_settings: vec![
                ProcessingAssignment {
                    shape_id: 1,
                    active_mode: ProcessingMode::Cut,
                    score: None,
                    cut: Some(ProcessSettings {
                        power_percent: 3.0,
                        speed_mm_s: 16.0,
                        passes: 2,
                        cut_options: Default::default(),
                    }),
                }
                .into(),
            ],
            ..Document::default()
        }
        .with_vector_bindings()
    }

    #[test]
    fn closed_triangle_matches_job005_native_motion_and_lengths() {
        // Independent Studio JOB-005 output, retained in the research evidence.
        let fixture: Value = serde_json::from_str(include_str!(
            "../../../tests/fixtures/specs/draft/fixtures/JOB-005/triangle-cut-repeat.json"
        ))
        .unwrap();
        let mut points: Vec<Point> = fixture["sourceSvg"]["pathVerticesMm"]
            .as_array()
            .unwrap()
            .iter()
            .map(pair)
            .collect();
        points.push(points[0]);
        let document = closed_document(points);
        let preview =
            compile_processing_document(&document, PlanarTranslation::explicit_offline(29.0, 0.0))
                .unwrap();
        assert_eq!(
            preview.items[0].motion_body,
            "G0 X93.500 Y160.000\nG1 X123.500 Y160.000 S30 F960\nG1 X108.500 Y185.000\nG1 X93.500 Y160.000\nG0 X93.500 Y160.000\nG1 X123.500 Y160.000\nG1 X108.500 Y185.000\nG1 X93.500 Y160.000\n"
        );
        let length = 30.0 + 2.0 * 15.0_f64.hypot(25.0);
        assert!((preview.total_outline_length_mm - length).abs() < 1e-12);
        assert!((preview.total_processing_length_mm - 2.0 * length).abs() < 1e-12);
        assert_eq!(preview.items[0].emitted_points.len(), 4);
        assert_eq!(
            crate::score::compile_score_path(
                &document.shapes[0],
                crate::score::ScoreSettings {
                    power_percent: 1.0,
                    speed_mm_s: 20.0
                },
                PlanarTranslation::document_coordinates()
            ),
            Err(ScoreError::UnsupportedClosedPath)
        );
    }

    #[test]
    fn closed_contours_reject_degenerate_source_and_quantized_closing_edges() {
        for points in [
            vec![
                Point { x: 1.0, y: 1.0 },
                Point { x: 2.0, y: 2.0 },
                Point { x: 1.0, y: 1.0 },
            ],
            vec![
                Point { x: 1.0, y: 1.0 },
                Point { x: 2.0, y: 2.0 },
                Point {
                    x: 1.0001,
                    y: 1.0001,
                },
                Point { x: 1.0, y: 1.0 },
            ],
            // Three source vertices quantize to only two distinct vertices.
            vec![
                Point { x: 1.0, y: 1.0 },
                Point { x: 2.0, y: 2.0 },
                Point {
                    x: 1.0001,
                    y: 1.0001,
                },
                Point { x: 2.0, y: 2.0 },
                Point { x: 1.0, y: 1.0 },
            ],
        ] {
            assert!(
                compile_processing_document(
                    &closed_document(points),
                    PlanarTranslation::document_coordinates()
                )
                .is_err()
            );
        }
    }
}
