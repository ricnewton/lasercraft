//! Pure offline Score outline motion-body compilers.
//!
//! This is an inspectable geometric preview, not a complete or runnable job.
//! It emits no setup, accessory, homing, transport, or device commands.

use crate::curves::{CurveGeometry, CurveTransform};
use crate::model::{Document, MAX_POINTS, Point, ProcessingMode, Shape};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ScoreSettings {
    #[schemars(range(min = 0, max = 100))]
    pub power_percent: f64,
    #[schemars(extend("exclusiveMinimum" = 0))]
    pub speed_mm_s: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TranslationProvenance {
    DocumentCoordinates,
    ExplicitOfflineTranslation,
}

/// Output coordinate = document coordinate - explicit offset, with factor 1.
/// Neither provenance denotes a measured or device-calibrated transform.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PlanarTranslation {
    pub x_offset_mm: f64,
    pub y_offset_mm: f64,
    pub provenance: TranslationProvenance,
}

impl PlanarTranslation {
    pub const fn document_coordinates() -> Self {
        Self {
            x_offset_mm: 0.0,
            y_offset_mm: 0.0,
            provenance: TranslationProvenance::DocumentCoordinates,
        }
    }

    pub const fn explicit_offline(x_offset_mm: f64, y_offset_mm: f64) -> Self {
        Self {
            x_offset_mm,
            y_offset_mm,
            provenance: TranslationProvenance::ExplicitOfflineTranslation,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScoreRectangle {
    #[serde(
        default,
        skip_serializing_if = "crate::model::RectangleReflection::is_identity"
    )]
    pub reflection: crate::model::RectangleReflection,
    pub id: u64,
    pub x_mm: f64,
    pub y_mm: f64,
    pub width_mm: f64,
    pub height_mm: f64,
    #[serde(default, skip_serializing_if = "CurveTransform::is_identity")]
    pub transform: CurveTransform,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScorePreview {
    pub source: ScoreRectangle,
    pub settings: ScoreSettings,
    pub translation: PlanarTranslation,
    /// Numeric values that appear as S and F on the first G1 line.
    pub normalized_power_s: f64,
    pub normalized_feed_f: f64,
    /// Quantized coordinates, including the repeated closing point, exactly as emitted.
    pub emitted_points: [Point; 5],
    /// Original, deterministic motion body only; no job header or device commands.
    pub motion_body: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScorePath {
    pub id: u64,
    /// Retained LOCAL ordered vertices; emitted_points are world coordinates.
    pub points_mm: Vec<Point>,
    #[serde(default, skip_serializing_if = "CurveTransform::is_identity")]
    pub transform: CurveTransform,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScorePathPreview {
    pub source: ScorePath,
    pub settings: ScoreSettings,
    pub translation: PlanarTranslation,
    pub normalized_power_s: f64,
    pub normalized_feed_f: f64,
    pub emitted_points: Vec<Point>,
    pub motion_body: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ScoreSource {
    Text {
        id: u64,
        spec: Box<crate::text::TextSpec>,
        transform: CurveTransform,
    },
    Rectangle {
        #[serde(
            default,
            skip_serializing_if = "crate::model::RectangleReflection::is_identity"
        )]
        reflection: crate::model::RectangleReflection,
        id: u64,
        x_mm: f64,
        y_mm: f64,
        width_mm: f64,
        height_mm: f64,
        #[serde(default, skip_serializing_if = "CurveTransform::is_identity")]
        transform: CurveTransform,
    },
    Path {
        id: u64,
        points_mm: Vec<Point>,
        #[serde(default, skip_serializing_if = "CurveTransform::is_identity")]
        transform: CurveTransform,
    },
    Line {
        id: u64,
        start: Point,
        end_point: Point,
        #[serde(default, skip_serializing_if = "CurveTransform::is_identity")]
        transform: CurveTransform,
    },
    RegularPolygon {
        id: u64,
        nominal_width: f64,
        nominal_height: f64,
        count: u8,
        transform: CurveTransform,
    },
    Star {
        id: u64,
        nominal_width: f64,
        nominal_height: f64,
        count: u8,
        inner_scale: f64,
        transform: CurveTransform,
    },
    CurvePath {
        id: u64,
        geometry: CurveGeometry,
        transform: CurveTransform,
    },
    Ellipse {
        id: u64,
        radius_x: f64,
        radius_y: f64,
        transform: CurveTransform,
    },
    Outline {
        id: u64,
        outline: crate::compound::CompoundOutline,
        transform: CurveTransform,
    },
}

impl ScoreSource {
    pub fn id(&self) -> u64 {
        match self {
            Self::Text { id, .. }
            | Self::Rectangle { id, .. }
            | Self::Path { id, .. }
            | Self::Line { id, .. }
            | Self::RegularPolygon { id, .. }
            | Self::Star { id, .. }
            | Self::CurvePath { id, .. }
            | Self::Outline { id, .. }
            | Self::Ellipse { id, .. } => *id,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScoreItem {
    pub source: ScoreSource,
    pub settings: ScoreSettings,
    pub translation: PlanarTranslation,
    pub normalized_power_s: f64,
    pub normalized_feed_f: f64,
    pub emitted_points: Vec<Point>,
    pub motion_body: String,
}

impl From<ScorePreview> for ScoreItem {
    fn from(preview: ScorePreview) -> Self {
        Self {
            source: ScoreSource::Rectangle {
                reflection: preview.source.reflection,
                id: preview.source.id,
                x_mm: preview.source.x_mm,
                y_mm: preview.source.y_mm,
                width_mm: preview.source.width_mm,
                height_mm: preview.source.height_mm,
                transform: preview.source.transform,
            },
            settings: preview.settings,
            translation: preview.translation,
            normalized_power_s: preview.normalized_power_s,
            normalized_feed_f: preview.normalized_feed_f,
            emitted_points: preview.emitted_points.to_vec(),
            motion_body: preview.motion_body,
        }
    }
}

impl From<ScorePathPreview> for ScoreItem {
    fn from(preview: ScorePathPreview) -> Self {
        Self {
            source: ScoreSource::Path {
                id: preview.source.id,
                points_mm: preview.source.points_mm,
                transform: preview.source.transform,
            },
            settings: preview.settings,
            translation: preview.translation,
            normalized_power_s: preview.normalized_power_s,
            normalized_feed_f: preview.normalized_feed_f,
            emitted_points: preview.emitted_points,
            motion_body: preview.motion_body,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScoreDocumentMode {
    OfflineScoreDocument,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScoreDocumentOrdering {
    DocumentOrder,
}

/// Independent one-pass outlines in local document order. This is not a
/// machine execution sequence or a concatenated job.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScoreDocumentPreview {
    pub mode: ScoreDocumentMode,
    pub ordering: ScoreDocumentOrdering,
    pub machine_sequence_verified: bool,
    pub translation: PlanarTranslation,
    pub items: Vec<ScoreItem>,
    /// Sum of quantized outline edges only; excludes all travel between items.
    pub total_path_length_mm: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ScoreDocumentError {
    #[error("unsupported_active_fill_processing: shape #{id}")]
    ActiveFillUnsupported { id: u64 },
    #[error("raster_processing_not_implemented")]
    RasterUnsupported,
    #[error("Score document is invalid")]
    InvalidDocument,
    #[error("Score document has no objects")]
    EmptyDocument,
    #[error(
        "Score object #{id} uses curves, Cut or multiple passes; use preview_processing_document"
    )]
    UnsupportedProcessing { id: u64 },
    #[error("Score object #{id}: {cause}")]
    Item { id: u64, cause: ScoreError },
    #[error("Score outline length exceeds finite numeric range")]
    ArithmeticOverflow,
}

impl crate::ErrorCode for ScoreDocumentError {
    fn code(&self) -> &'static str {
        match self {
            Self::ActiveFillUnsupported { .. } => "unsupported_active_fill_processing",
            Self::RasterUnsupported => "raster_processing_not_implemented",
            _ => "validation_error",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ScoreError {
    #[error("Score preview requires a rectangle")]
    UnsupportedShape,
    #[error("Score path preview requires a path")]
    UnsupportedPathShape,
    #[error("Closed Score paths are unsupported")]
    UnsupportedClosedPath,
    #[error("Score rectangle geometry is invalid")]
    InvalidGeometry,
    #[error("Score path geometry is invalid")]
    InvalidPathGeometry,
    #[error("Score power or speed is invalid")]
    InvalidSettings,
    #[error("Score translation is invalid or lacks matching provenance")]
    InvalidTranslation,
    #[error("Score path arithmetic exceeds finite numeric range")]
    ArithmeticOverflow,
    #[error("Score rectangle collapses at three-decimal precision")]
    QuantizedCollapse,
    #[error("Score path has a segment that collapses at three-decimal precision")]
    QuantizedSegmentCollapse,
    #[error("Curve processing exceeds the generated-point limit")]
    CurveSamplingLimit,
}

impl crate::ErrorCode for ScoreError {
    fn code(&self) -> &'static str {
        "validation_error"
    }
}

/// Compile one open straight polyline in its declared point order. No closing
/// edge or segment simplification is added.
pub fn compile_score_path(
    shape: &Shape,
    settings: ScoreSettings,
    translation: PlanarTranslation,
) -> Result<ScorePathPreview, ScoreError> {
    compile_path_outline(shape, settings, translation, false)
}

/// Literal processing outline, including explicitly closed contours (JOB-005).
/// The public legacy Score diagnostic intentionally remains open-path only.
pub fn compile_processing_path(
    shape: &Shape,
    settings: ScoreSettings,
    translation: PlanarTranslation,
) -> Result<ScorePathPreview, ScoreError> {
    compile_path_outline(shape, settings, translation, true)
}

/// Local open-segment compiler. It reuses the established two-point path
/// quantizer but preserves Line identity and direction in its public source.
pub fn compile_processing_line(
    shape: &Shape,
    settings: ScoreSettings,
    translation: PlanarTranslation,
) -> Result<ScoreItem, ScoreError> {
    let Shape::Line {
        id,
        start,
        end_point,
        transform,
    } = shape
    else {
        return Err(ScoreError::UnsupportedPathShape);
    };
    shape
        .world_line_endpoints()
        .map_err(|_| ScoreError::InvalidPathGeometry)?;
    let path = Shape::Path {
        id: *id,
        points: vec![
            *start,
            Point {
                x: start.x + end_point.x,
                y: start.y + end_point.y,
            },
        ],
        transform: *transform,
    };
    let preview = compile_processing_path(&path, settings, translation)?;
    let mut item = ScoreItem::from(preview);
    item.source = ScoreSource::Line {
        id: *id,
        start: *start,
        end_point: *end_point,
        transform: *transform,
    };
    Ok(item)
}

pub fn compile_processing_primitive(
    shape: &Shape,
    settings: ScoreSettings,
    translation: PlanarTranslation,
) -> Result<ScoreItem, ScoreError> {
    let (id, width, height, count, inner_scale, transform) = match shape {
        Shape::RegularPolygon {
            id,
            nominal_width,
            nominal_height,
            count,
            transform,
        } => (
            *id,
            *nominal_width,
            *nominal_height,
            *count,
            None,
            *transform,
        ),
        Shape::Star {
            id,
            nominal_width,
            nominal_height,
            count,
            inner_scale,
            transform,
        } => (
            *id,
            *nominal_width,
            *nominal_height,
            *count,
            Some(*inner_scale),
            *transform,
        ),
        _ => return Err(ScoreError::UnsupportedPathShape),
    };
    let mut points =
        crate::primitives::world_vertices(width, height, count, inner_scale, transform)
            .map_err(|_| ScoreError::InvalidPathGeometry)?;
    points.push(points[0]);
    // Compile the retained contour directly. It is never relabelled or stored as
    // a generic document Path just to reuse the straight-segment quantizer.
    let preview = compile_points_outline(id, &points, settings, translation, true)?;
    let mut item = ScoreItem::from(preview);
    item.source = match inner_scale {
        None => ScoreSource::RegularPolygon {
            id,
            nominal_width: width,
            nominal_height: height,
            count,
            transform,
        },
        Some(scale) => ScoreSource::Star {
            id,
            nominal_width: width,
            nominal_height: height,
            count,
            inner_scale: scale,
            transform,
        },
    };
    Ok(item)
}

fn has_three_distinct_vertices(points: &[Point]) -> bool {
    let Some(first) = points.first() else {
        return false;
    };
    let Some(second) = points.iter().find(|point| *point != first) else {
        return false;
    };
    points.iter().any(|point| point != first && point != second)
}

fn compile_path_outline(
    shape: &Shape,
    settings: ScoreSettings,
    translation: PlanarTranslation,
    allow_closed: bool,
) -> Result<ScorePathPreview, ScoreError> {
    let Shape::Path {
        id,
        points,
        transform,
    } = shape
    else {
        return Err(ScoreError::UnsupportedPathShape);
    };
    // Preserve the established diagnostic precedence for untransformed paths
    // (notably a closed two-point path), rather than pre-validating topology
    // through the retained-frame accessor before the Score compiler sees it.
    let mut preview = if transform.is_identity() {
        compile_points_outline(*id, points, settings, translation, allow_closed)?
    } else {
        let world = shape
            .world_path_points()
            .map_err(|_| ScoreError::InvalidPathGeometry)?;
        compile_points_outline(*id, &world, settings, translation, allow_closed)?
    };
    preview.source.points_mm = points.clone();
    preview.source.transform = *transform;
    Ok(preview)
}

fn compile_points_outline(
    id: u64,
    points: &[Point],
    settings: ScoreSettings,
    translation: PlanarTranslation,
    allow_closed: bool,
) -> Result<ScorePathPreview, ScoreError> {
    if id == 0 || points.len() < 2 || points.len() > MAX_POINTS {
        return Err(ScoreError::InvalidPathGeometry);
    }
    if points
        .iter()
        .any(|point| !point.x.is_finite() || !point.y.is_finite())
    {
        return Err(ScoreError::InvalidPathGeometry);
    }
    let closed = points.first() == points.last();
    if closed && !allow_closed {
        return Err(ScoreError::UnsupportedClosedPath);
    }
    if closed && !has_three_distinct_vertices(points) {
        return Err(ScoreError::InvalidPathGeometry);
    }
    if points.windows(2).any(|edge| edge[0] == edge[1]) {
        return Err(ScoreError::InvalidPathGeometry);
    }
    let (normalized_power_s, normalized_feed_f) = normalize_parameters(settings, translation)?;
    let mut emitted_points = Vec::with_capacity(points.len());
    for point in points {
        let x = point.x - translation.x_offset_mm;
        let y = point.y - translation.y_offset_mm;
        if !x.is_finite() || !y.is_finite() {
            return Err(ScoreError::ArithmeticOverflow);
        }
        let emitted = Point {
            x: quantize(x)?,
            y: quantize(y)?,
        };
        if emitted_points.last() == Some(&emitted) {
            return Err(ScoreError::QuantizedSegmentCollapse);
        }
        emitted_points.push(emitted);
    }
    if closed && !has_three_distinct_vertices(&emitted_points) {
        return Err(ScoreError::QuantizedSegmentCollapse);
    }
    let mut motion_body = String::new();
    for (index, point) in emitted_points.iter().enumerate() {
        let opcode = if index == 0 { "G0" } else { "G1" };
        let power_feed = (index == 1).then_some((normalized_power_s, normalized_feed_f));
        push_motion_line(&mut motion_body, opcode, *point, power_feed);
    }
    Ok(ScorePathPreview {
        source: ScorePath {
            id,
            points_mm: points.to_vec(),
            transform: CurveTransform::default(),
        },
        settings,
        translation,
        normalized_power_s,
        normalized_feed_f,
        emitted_points,
        motion_body,
    })
}

/// Compile each supported shape independently in document order, with its stored
/// effective settings. A failed item rejects the whole result.
pub fn compile_score_document(
    document: &Document,
    translation: PlanarTranslation,
) -> Result<ScoreDocumentPreview, ScoreDocumentError> {
    document
        .validate_for_processing()
        .map_err(|_| ScoreDocumentError::InvalidDocument)?;
    if document
        .output_shapes(crate::output::OutputScope::PRIMARY)
        .any(|shape| matches!(shape, Shape::Bitmap { .. }))
    {
        return Err(ScoreDocumentError::RasterUnsupported);
    }
    if document
        .output_shapes(crate::output::OutputScope::PRIMARY)
        .next()
        .is_none()
    {
        return Err(ScoreDocumentError::EmptyDocument);
    }
    for shape in document.output_shapes(crate::output::OutputScope::PRIMARY) {
        if document.processing_settings.iter().any(|a| {
            a.shape_id == shape.id()
                && a.active_operation == crate::material_context::VectorOperation::Fill
        }) {
            return Err(ScoreDocumentError::ActiveFillUnsupported { id: shape.id() });
        }
    }
    let mut items = Vec::with_capacity(document.shapes.len());
    let mut total_path_length_mm = 0.0;
    for shape in document.output_shapes(crate::output::OutputScope::PRIMARY) {
        let id = shape.id();
        let resolved = document
            .processing_settings(id)
            .map_err(|_| ScoreDocumentError::InvalidDocument)?;
        if resolved.active_mode != ProcessingMode::Score || resolved.score.passes != 1 {
            return Err(ScoreDocumentError::UnsupportedProcessing { id });
        }
        let settings = resolved.score.score_projection();
        let item = match shape {
            Shape::Bitmap { .. } => return Err(ScoreDocumentError::RasterUnsupported),
            Shape::Rectangle { corners, .. } if !corners.is_sharp() => {
                return Err(ScoreDocumentError::UnsupportedProcessing { id });
            }
            Shape::Rectangle { .. } => {
                compile_score_rectangle(shape, settings, translation).map(ScoreItem::from)
            }
            Shape::Path { .. } => {
                compile_score_path(shape, settings, translation).map(ScoreItem::from)
            }
            Shape::Line { .. } => compile_processing_line(shape, settings, translation),
            Shape::RegularPolygon { .. } | Shape::Star { .. } => {
                compile_processing_primitive(shape, settings, translation)
            }
            Shape::CurvePath { .. }
            | Shape::Ellipse { .. }
            | Shape::Text { .. }
            | Shape::Outline { .. }
            | Shape::Code { .. } => {
                return Err(ScoreDocumentError::UnsupportedProcessing { id });
            }
        }
        .map_err(|cause| ScoreDocumentError::Item { id, cause })?;
        for edge in item.emitted_points.windows(2) {
            let length = (edge[1].x - edge[0].x).hypot(edge[1].y - edge[0].y);
            total_path_length_mm += length;
            if !length.is_finite() || !total_path_length_mm.is_finite() {
                return Err(ScoreDocumentError::ArithmeticOverflow);
            }
        }
        items.push(item);
    }
    Ok(ScoreDocumentPreview {
        mode: ScoreDocumentMode::OfflineScoreDocument,
        ordering: ScoreDocumentOrdering::DocumentOrder,
        machine_sequence_verified: false,
        translation,
        items,
        total_path_length_mm,
    })
}

/// Compile one pass in top-left → top-right → bottom-right → bottom-left order.
/// Three-decimal XY formatting and ordinary Rust decimal rounding are local policies.
pub fn compile_score_rectangle(
    shape: &Shape,
    settings: ScoreSettings,
    translation: PlanarTranslation,
) -> Result<ScorePreview, ScoreError> {
    let Shape::Rectangle {
        reflection,
        corners,
        id,
        x,
        y,
        width,
        height,
        transform,
    } = shape
    else {
        return Err(ScoreError::UnsupportedShape);
    };
    if !corners.is_sharp() {
        return Err(ScoreError::UnsupportedShape);
    };
    if *id == 0
        || ![x, y, width, height]
            .into_iter()
            .all(|value| value.is_finite())
        || *width <= 0.0
        || *height <= 0.0
    {
        return Err(ScoreError::InvalidGeometry);
    }
    let (normalized_power_s, normalized_feed_f) = normalize_parameters(settings, translation)?;
    let right = x + width;
    let bottom = y + height;
    if ![normalized_power_s, normalized_feed_f, right, bottom]
        .into_iter()
        .all(f64::is_finite)
    {
        return Err(ScoreError::ArithmeticOverflow);
    }
    let emitted_points = if transform.is_identity() {
        let left = x - translation.x_offset_mm;
        let right = right - translation.x_offset_mm;
        let top = y - translation.y_offset_mm;
        let bottom = bottom - translation.y_offset_mm;
        if ![left, right, top, bottom].into_iter().all(f64::is_finite) {
            return Err(ScoreError::ArithmeticOverflow);
        }
        let left = quantize(left)?;
        let right = quantize(right)?;
        let top = quantize(top)?;
        let bottom = quantize(bottom)?;
        if right <= left || bottom <= top {
            return Err(ScoreError::QuantizedCollapse);
        }
        reflection.corners(left, top, right, bottom)
    } else {
        // Rotated (or otherwise transformed) rectangles emit their world corners.
        let mut points = shape
            .world_rectangle_corners()
            .map_err(|_| ScoreError::InvalidGeometry)?;
        for point in &mut points {
            let px = point.x - translation.x_offset_mm;
            let py = point.y - translation.y_offset_mm;
            if !px.is_finite() || !py.is_finite() {
                return Err(ScoreError::ArithmeticOverflow);
            }
            *point = Point {
                x: quantize(px)?,
                y: quantize(py)?,
            };
        }
        if points.windows(2).any(|edge| edge[0] == edge[1]) {
            return Err(ScoreError::QuantizedCollapse);
        }
        points
    };
    let mut motion_body = String::new();
    for (index, point) in emitted_points.iter().enumerate() {
        let opcode = if index == 0 { "G0" } else { "G1" };
        let power_feed = (index == 1).then_some((normalized_power_s, normalized_feed_f));
        push_motion_line(&mut motion_body, opcode, *point, power_feed);
    }
    Ok(ScorePreview {
        source: ScoreRectangle {
            reflection: *reflection,
            id: *id,
            x_mm: *x,
            y_mm: *y,
            width_mm: *width,
            height_mm: *height,
            transform: *transform,
        },
        settings,
        translation,
        normalized_power_s,
        normalized_feed_f,
        emitted_points,
        motion_body,
    })
}

pub fn normalize_parameters(
    settings: ScoreSettings,
    translation: PlanarTranslation,
) -> Result<(f64, f64), ScoreError> {
    if !settings.power_percent.is_finite()
        || !(0.0..=100.0).contains(&settings.power_percent)
        || !settings.speed_mm_s.is_finite()
        || settings.speed_mm_s <= 0.0
    {
        return Err(ScoreError::InvalidSettings);
    }
    if !translation.x_offset_mm.is_finite()
        || !translation.y_offset_mm.is_finite()
        || (translation.provenance == TranslationProvenance::DocumentCoordinates
            && (translation.x_offset_mm != 0.0 || translation.y_offset_mm != 0.0))
    {
        return Err(ScoreError::InvalidTranslation);
    }
    let normalized_power_s = settings.power_percent * 10.0;
    let normalized_feed_f = settings.speed_mm_s * 60.0;
    if !normalized_power_s.is_finite() || !normalized_feed_f.is_finite() {
        return Err(ScoreError::ArithmeticOverflow);
    }
    Ok((normalized_power_s, normalized_feed_f))
}

pub fn quantize(value: f64) -> Result<f64, ScoreError> {
    if let Some(count) = thousandths(value) {
        // Dividing the exact count is correctly rounded, the same double that
        // parsing the `{:.3}` spelling gives; zero comes back positive.
        let magnitude = count as f64 / 1000.0;
        return Ok(if value < 0.0 && count != 0 {
            -magnitude
        } else {
            magnitude
        });
    }
    let rounded = format!("{value:.3}")
        .parse::<f64>()
        .map_err(|_| ScoreError::ArithmeticOverflow)?;
    if !rounded.is_finite() {
        return Err(ScoreError::ArithmeticOverflow);
    }
    Ok(if rounded == 0.0 { 0.0 } else { rounded })
}

pub fn plain_decimal(value: f64) -> String {
    let mut out = String::new();
    push_plain_decimal(&mut out, value);
    out
}

/// Appends [`plain_decimal`] of `value`.
pub fn push_plain_decimal(out: &mut String, value: f64) {
    if value == 0.0 {
        out.push('0');
        return;
    }
    match thousandths(value) {
        // The double nearest a whole number of thousandths: no other decimal
        // as short reads back as it, so that decimal is its shortest spelling.
        Some(count) if count as f64 / 1000.0 == value.abs() => {
            push_thousandths(out, value < 0.0, count, true)
        }
        _ => {
            use std::fmt::Write;
            let _ = write!(out, "{value}");
        }
    }
}

/// Appends one diagnostic motion line, `G0 X… Y…` or `G1 X… Y…`, followed by
/// ` S… F…` when the power and feed are given.
pub fn push_motion_line(
    out: &mut String,
    opcode: &str,
    point: Point,
    power_feed: Option<(f64, f64)>,
) {
    out.push_str(opcode);
    out.push_str(" X");
    push_fixed3(out, point.x);
    out.push_str(" Y");
    push_fixed3(out, point.y);
    if let Some((power, feed)) = power_feed {
        out.push_str(" S");
        push_plain_decimal(out, power);
        out.push_str(" F");
        push_plain_decimal(out, feed);
    }
    out.push('\n');
}

/// Appends `value` exactly as `format!("{value:.3}")` writes it.
pub fn push_fixed3(out: &mut String, value: f64) {
    match thousandths(value) {
        Some(count) => push_thousandths(out, value.is_sign_negative(), count, false),
        None => {
            use std::fmt::Write;
            let _ = write!(out, "{value:.3}");
        }
    }
}

/// `|value|` rounded to whole thousandths as `{:.3}` rounds it, or `None` when
/// the product is too near a halfway point (or too large, or not finite) to
/// decide without the exact decimal expansion.
fn thousandths(value: f64) -> Option<u64> {
    let scaled = value.abs() * 1000.0;
    // Below 2^40 the product is within 2^-13 of the exact one, so a distance
    // under 0.499 from a whole number rounds to it whatever the tie rule.
    if scaled.is_nan() || scaled >= (1u64 << 40) as f64 {
        return None;
    }
    let rounded = scaled.round();
    ((scaled - rounded).abs() < 0.499).then_some(rounded as u64)
}

/// Writes `count` thousandths with three decimals, or with trailing zeros
/// (and a bare point) dropped when `trim` is set.
fn push_thousandths(out: &mut String, negative: bool, count: u64, trim: bool) {
    let mut digits = [b'0'; 20];
    let mut start = digits.len();
    let mut rest = count;
    while rest > 0 || start > digits.len() - 4 {
        start -= 1;
        digits[start] = b'0' + (rest % 10) as u8;
        rest /= 10;
    }
    let (whole, mut fraction) = digits[start..].split_at(digits.len() - start - 3);
    if trim {
        while let [head @ .., b'0'] = fraction {
            fraction = head;
        }
    }
    if negative {
        out.push('-');
    }
    // ASCII digits only.
    out.push_str(std::str::from_utf8(whole).unwrap_or_default());
    if !fraction.is_empty() {
        out.push('.');
        out.push_str(std::str::from_utf8(fraction).unwrap_or_default());
    }
}

#[cfg(test)]
mod decimal_tests {
    use super::*;

    /// Values around every rounding hazard: zero signs, exact and near
    /// halfway thousandths, shortest-spelling neighbours, huge and non-finite.
    fn samples() -> Vec<f64> {
        let mut values = vec![
            0.0,
            -0.0,
            0.0004,
            -0.0004,
            0.0005,
            -0.0005,
            0.0015,
            1.0005,
            2.675,
            -2.675,
            0.1 + 0.2,
            1e-300,
            -1e-300,
            f64::MIN_POSITIVE,
            1099511627.775,
            1e12,
            -1e15,
            f64::MAX,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NAN,
        ];
        for k in -3000i64..3000 {
            for value in [k as f64 / 1000.0, (k as f64 + 0.5) / 1000.0] {
                values.extend([value, value.next_up(), value.next_down()]);
            }
        }
        let mut state = 0x9e37_79b9_7f4a_7c15u64;
        for _ in 0..200_000 {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let millimetres = (state >> 11) as f64 / (1u64 << 53) as f64 * 2000.0 - 1000.0;
            let quantized = (millimetres * 1000.0).round() / 1000.0;
            values.extend([
                f64::from_bits(state),
                millimetres,
                quantized,
                quantized * 10.0,
            ]);
        }
        values
    }

    #[test]
    fn decimal_writers_match_the_standard_formatter() {
        for value in samples() {
            let mut fixed = String::new();
            push_fixed3(&mut fixed, value);
            assert_eq!(fixed, format!("{value:.3}"), "{value:e}");
            let plain = if value == 0.0 {
                "0".to_owned()
            } else {
                value.to_string()
            };
            assert_eq!(plain_decimal(value), plain, "{value:e}");
        }
    }

    #[test]
    fn quantize_matches_parsing_the_fixed_spelling() {
        for value in samples() {
            let parsed = format!("{value:.3}").parse::<f64>().unwrap();
            let expected = if !parsed.is_finite() {
                None
            } else if parsed == 0.0 {
                Some(0.0)
            } else {
                Some(parsed)
            };
            let actual = quantize(value).ok();
            assert_eq!(
                actual.map(f64::to_bits),
                expected.map(f64::to_bits),
                "{value:e}"
            );
        }
    }
}
