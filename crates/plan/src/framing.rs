//! Offline, immutable rectangular frame planning and local attempt facts.
//! This module does not serialize firmware commands or perform I/O.
use crate::model::{Document, Shape};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct FrameBounds {
    pub min_x: f64,
    pub min_y: f64,
    pub max_x: f64,
    pub max_y: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FrameScope {
    WholeDesign,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FrameDatum {
    ArtworkIdentity,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FrameRounding {
    Outward001Mm,
}
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct WholeDesignFrameGeometry {
    pub scope: FrameScope,
    pub datum: FrameDatum,
    pub rounding: FrameRounding,
    pub unrounded_bounds: FrameBounds,
    pub commanded_bounds: FrameBounds,
    pub xy_offset_mm: [f64; 2],
}

/// Modelled software feature; multi-region motion has no physical qualification.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FrameRegionMode {
    AutoRegions,
    OneFrame,
}
pub const DEFAULT_FRAME_REGION_GAP_MM: f64 = 10.0;
pub const MAX_FRAME_REGIONS: usize = 64;
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct FrameRegion {
    pub output_ids: Vec<u64>,
    pub unrounded_bounds: FrameBounds,
    pub commanded_bounds: FrameBounds,
}
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct RegionalFrameGeometry {
    pub output_scope: crate::output::OutputScope,
    pub datum: FrameDatum,
    pub rounding: FrameRounding,
    pub mode: FrameRegionMode,
    pub gap_mm: f64,
    pub regions: Vec<FrameRegion>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PreparedFramePlan {
    document_id: String,
    revision: u64,
    selected_ids: Vec<u64>,
    bounds: FrameBounds,
    corners: [[f64; 2]; 5],
    speed_mm_s: u16,
    power: u8,
    cycle_count: u8,
    return_xy_mm: [f64; 2],
    position_observation_sha256: String,
    position_observed_at_ms: u64,
    connection_epoch: u64,
    physical_sequence_verified: bool,
    plan_sha256: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    whole_design_geometry: Option<WholeDesignFrameGeometry>,
    #[serde(skip_serializing_if = "Option::is_none")]
    regional_geometry: Option<RegionalFrameGeometry>,
}

impl PreparedFramePlan {
    pub fn regional_geometry(&self) -> Option<&RegionalFrameGeometry> {
        self.regional_geometry.as_ref()
    }
    pub fn whole_design_geometry(&self) -> Option<&WholeDesignFrameGeometry> {
        self.whole_design_geometry.as_ref()
    }
    pub fn document_id(&self) -> &str {
        &self.document_id
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn selected_ids(&self) -> &[u64] {
        &self.selected_ids
    }
    /// Overall containing envelope. For regional plans the actual traced rectangles
    /// and their order are in regional_geometry(), not this envelope.
    pub fn bounds(&self) -> FrameBounds {
        self.bounds
    }
    /// Corners of the overall envelope; regional renderers must use the regions.
    pub fn corners(&self) -> &[[f64; 2]; 5] {
        &self.corners
    }
    pub fn speed_mm_s(&self) -> u16 {
        self.speed_mm_s
    }
    pub fn power(&self) -> u8 {
        self.power
    }
    pub fn cycle_count(&self) -> u8 {
        self.cycle_count
    }
    pub fn return_xy_mm(&self) -> [f64; 2] {
        self.return_xy_mm
    }
    pub fn position_observation_sha256(&self) -> &str {
        &self.position_observation_sha256
    }
    pub fn position_observed_at_ms(&self) -> u64 {
        self.position_observed_at_ms
    }
    pub fn connection_epoch(&self) -> u64 {
        self.connection_epoch
    }
    pub fn physical_sequence_verified(&self) -> bool {
        self.physical_sequence_verified
    }
    pub fn plan_sha256(&self) -> &str {
        &self.plan_sha256
    }
}

pub struct FramePlanInput<'a> {
    pub document_id: &'a str,
    pub revision: u64,
    pub selected_ids: &'a [u64],
    pub speed_mm_s: u16,
    pub return_xy_mm: [f64; 2],
    pub position_observation_sha256: &'a str,
    pub position_observed_at_ms: u64,
    pub connection_epoch: u64,
}

/// Full-design scope derives all leaf IDs from the authoritative document;
/// it accepts no caller-selected subset or laser translation.
pub struct WholeDesignFrameInput<'a> {
    pub document_id: &'a str,
    pub revision: u64,
    pub speed_mm_s: u16,
    pub return_xy_mm: [f64; 2],
    pub position_observation_sha256: &'a str,
    pub position_observed_at_ms: u64,
    pub connection_epoch: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FramePlanError {
    InvalidDocument,
    InvalidRegionGap,
    RegionLimit,
    InvalidIdentity,
    InvalidSelection,
    MissingShape(u64),
    UnsupportedShape(u64, &'static str),
    InvalidGeometry,
    InvalidSpeed,
    InvalidReturnPosition,
    InvalidObservation,
    OutOfBed,
}

impl std::fmt::Display for FramePlanError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidRegionGap => {
                f.write_str("region gap must be finite and between 0 and 300 mm")
            }
            Self::RegionLimit => f.write_str("frame region count exceeds 64"),
            Self::InvalidDocument => f.write_str("document validation failed"),
            Self::InvalidIdentity => {
                f.write_str("document identity must be nonempty and at most 128 bytes")
            }
            Self::InvalidSelection => {
                f.write_str("selection must contain unique, nonzero shape IDs")
            }
            Self::MissingShape(id) => write!(f, "selected shape {id} does not exist"),
            Self::UnsupportedShape(id, kind) => {
                write!(f, "selected shape {id} has unsupported framing type {kind}")
            }
            Self::InvalidGeometry => {
                f.write_str("selected geometry has invalid or degenerate bounds")
            }
            Self::InvalidSpeed => {
                f.write_str("frame speed must be explicitly between 80 and 180 mm/s")
            }
            Self::InvalidReturnPosition => f.write_str("return XY must be finite"),
            Self::InvalidObservation => f.write_str("position observation metadata is invalid"),
            Self::OutOfBed => {
                f.write_str("whole-design frame or return XY exceeds the 300 x 300 mm bed")
            }
        }
    }
}
impl std::error::Error for FramePlanError {}

impl FramePlanError {
    /// Plain-language explanation for people preparing a frame. `Display`
    /// keeps the technical wording for logs and adapters.
    pub fn user_message(&self) -> &'static str {
        match self {
            Self::UnsupportedShape(_, "bitmap") => {
                "Framing can't trace images yet. Remove the image to frame the rest of the design."
            }
            Self::UnsupportedShape(..) => {
                "Framing can't trace one of the selected objects yet. Select other objects or frame the whole design."
            }
            Self::MissingShape(_) | Self::InvalidSelection => {
                "There is nothing to frame. Add or select an object and try again."
            }
            Self::InvalidGeometry => {
                "An object in the design has no size or could not be measured, so it can't be framed."
            }
            Self::OutOfBed => {
                "The design or the laser head is outside the 300 × 300 mm work area. Move the design onto the bed and try again."
            }
            Self::RegionLimit => {
                "The design has more than 64 separate areas to frame. Move objects closer together and try again."
            }
            Self::InvalidRegionGap => "The frame area gap must be between 0 and 300 mm.",
            Self::InvalidSpeed => "Frame speed must be between 80 and 180 mm/s.",
            Self::InvalidReturnPosition | Self::InvalidObservation => {
                "The laser head position could not be used. Read the position again and retry."
            }
            Self::InvalidDocument | Self::InvalidIdentity => {
                "The design could not be prepared for framing. Check it for problems and try again."
            }
        }
    }
}

#[derive(Serialize)]
struct DigestInput<'a> {
    version: u8,
    document_id: &'a str,
    revision: u64,
    selected_ids: &'a [u64],
    bounds: FrameBounds,
    corners: [[f64; 2]; 5],
    speed_mm_s: u16,
    power: u8,
    cycle_count: u8,
    return_xy_mm: [f64; 2],
    position_observation_sha256: &'a str,
    position_observed_at_ms: u64,
    connection_epoch: u64,
}

pub fn prepare_frame_plan(
    document: &Document,
    input: FramePlanInput<'_>,
) -> Result<PreparedFramePlan, FramePlanError> {
    let masked = document
        .masked()
        .map_err(|_| FramePlanError::InvalidDocument)?;
    let document = &*masked;
    document
        .validate_for_processing()
        .map_err(|_| FramePlanError::InvalidDocument)?;
    if input.document_id.is_empty() || input.document_id.len() > 128 {
        return Err(FramePlanError::InvalidIdentity);
    }
    if !(80..=180).contains(&input.speed_mm_s) {
        return Err(FramePlanError::InvalidSpeed);
    }
    if !input.return_xy_mm.iter().all(|v| v.is_finite()) {
        return Err(FramePlanError::InvalidReturnPosition);
    }
    if input.position_observed_at_ms == 0
        || input.connection_epoch == 0
        || !valid_sha256(input.position_observation_sha256)
    {
        return Err(FramePlanError::InvalidObservation);
    }
    if input.selected_ids.is_empty()
        || input.selected_ids.len() > document.shapes.len()
        || input.selected_ids.contains(&0)
    {
        return Err(FramePlanError::InvalidSelection);
    }
    let mut selected_ids = input.selected_ids.to_vec();
    selected_ids.sort_unstable();
    if selected_ids.windows(2).any(|pair| pair[0] == pair[1]) {
        return Err(FramePlanError::InvalidSelection);
    }
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for id in &selected_ids {
        let shape = document
            .shapes
            .iter()
            .find(|shape| shape.id() == *id)
            .ok_or(FramePlanError::MissingShape(*id))?;
        match shape {
            Shape::Rectangle { .. }
            | Shape::Path { .. }
            | Shape::Line { .. }
            | Shape::Text { .. }
            | Shape::Outline { .. }
            | Shape::Code { .. }
            | Shape::RegularPolygon { .. }
            | Shape::Star { .. } => {}
            Shape::CurvePath { .. } => {
                return Err(FramePlanError::UnsupportedShape(*id, "curve_path"));
            }
            Shape::Ellipse { .. } => return Err(FramePlanError::UnsupportedShape(*id, "ellipse")),
            Shape::Bitmap { .. } => return Err(FramePlanError::UnsupportedShape(*id, "bitmap")),
        }
        let (x, y, width, height) = shape.bounds();
        let right = x + width;
        let bottom = y + height;
        if ![x, y, width, height, right, bottom]
            .iter()
            .all(|v| v.is_finite())
            || width < 0.0
            || height < 0.0
        {
            return Err(FramePlanError::InvalidGeometry);
        }
        let leaf = on_bed(
            FrameBounds {
                min_x: x,
                min_y: y,
                max_x: right,
                max_y: bottom,
            },
            document,
        );
        min_x = min_x.min(leaf.min_x);
        min_y = min_y.min(leaf.min_y);
        max_x = max_x.max(leaf.max_x);
        max_y = max_y.max(leaf.max_y);
    }
    let bounds = widen_flat_axes(FrameBounds {
        min_x,
        min_y,
        max_x,
        max_y,
    });
    let w = bounds.max_x - bounds.min_x;
    let h = bounds.max_y - bounds.min_y;
    if ![bounds.min_x, bounds.min_y, bounds.max_x, bounds.max_y, w, h]
        .iter()
        .all(|v| v.is_finite())
        || w <= 0.0
        || h <= 0.0
    {
        return Err(FramePlanError::InvalidGeometry);
    }
    finish_frame_plan(input, selected_ids, bounds, None)
}

#[derive(Serialize)]
struct WholeDesignDigestInput<'a> {
    #[serde(flatten)]
    plan: DigestInput<'a>,
    geometry: WholeDesignFrameGeometry,
}

fn finish_frame_plan(
    input: FramePlanInput<'_>,
    selected_ids: Vec<u64>,
    bounds: FrameBounds,
    whole_design_geometry: Option<WholeDesignFrameGeometry>,
) -> Result<PreparedFramePlan, FramePlanError> {
    let norm = |v: f64| if v == 0.0 { 0.0 } else { v };
    let bounds = FrameBounds {
        min_x: norm(bounds.min_x),
        min_y: norm(bounds.min_y),
        max_x: norm(bounds.max_x),
        max_y: norm(bounds.max_y),
    };
    let corners = [
        [bounds.min_x, bounds.min_y],
        [bounds.max_x, bounds.min_y],
        [bounds.max_x, bounds.max_y],
        [bounds.min_x, bounds.max_y],
        [bounds.min_x, bounds.min_y],
    ];
    let return_xy_mm = input.return_xy_mm.map(norm);
    let position_observation_sha256 = input.position_observation_sha256.to_ascii_lowercase();
    let digest_input = DigestInput {
        version: if whole_design_geometry.is_some() {
            2
        } else {
            1
        },
        document_id: input.document_id,
        revision: input.revision,
        selected_ids: &selected_ids,
        bounds,
        corners,
        speed_mm_s: input.speed_mm_s,
        power: 0,
        cycle_count: 1,
        return_xy_mm,
        position_observation_sha256: &position_observation_sha256,
        position_observed_at_ms: input.position_observed_at_ms,
        connection_epoch: input.connection_epoch,
    };
    let digest_bytes = if let Some(geometry) = whole_design_geometry {
        serde_json::to_vec(&WholeDesignDigestInput {
            plan: digest_input,
            geometry,
        })
    } else {
        serde_json::to_vec(&digest_input)
    }
    .expect("fixed digest input serializes");
    let plan_sha256 = format!("{:x}", Sha256::digest(digest_bytes));
    Ok(PreparedFramePlan {
        document_id: input.document_id.to_owned(),
        revision: input.revision,
        selected_ids,
        bounds,
        corners,
        speed_mm_s: input.speed_mm_s,
        power: 0,
        cycle_count: 1,
        return_xy_mm,
        position_observation_sha256,
        position_observed_at_ms: input.position_observed_at_ms,
        connection_epoch: input.connection_epoch,
        physical_sequence_verified: false,
        plan_sha256,
        whole_design_geometry,
        regional_geometry: None,
    })
}
/// Prepare a containing identity-datum rectangle for every current vector leaf.
/// This is offline geometry, not live position or physical admission authority.
pub fn prepare_whole_design_frame_plan(
    document: &Document,
    input: WholeDesignFrameInput<'_>,
) -> Result<PreparedFramePlan, FramePlanError> {
    let masked = document
        .masked()
        .map_err(|_| FramePlanError::InvalidDocument)?;
    let document = &*masked;
    document
        .validate_for_processing()
        .map_err(|_| FramePlanError::InvalidDocument)?;
    if input.document_id.is_empty() || input.document_id.len() > 128 {
        return Err(FramePlanError::InvalidIdentity);
    }
    if !(80..=180).contains(&input.speed_mm_s) {
        return Err(FramePlanError::InvalidSpeed);
    }
    if !input.return_xy_mm.iter().all(|v| v.is_finite()) {
        return Err(FramePlanError::InvalidReturnPosition);
    }
    if input.position_observed_at_ms == 0
        || input.connection_epoch == 0
        || !valid_sha256(input.position_observation_sha256)
    {
        return Err(FramePlanError::InvalidObservation);
    }
    if document.shapes.is_empty() {
        return Err(FramePlanError::InvalidSelection);
    }
    let mut selected_ids = Vec::with_capacity(document.shapes.len());
    let mut bounds = FrameBounds {
        min_x: f64::INFINITY,
        min_y: f64::INFINITY,
        max_x: f64::NEG_INFINITY,
        max_y: f64::NEG_INFINITY,
    };
    for shape in &document.shapes {
        let id = shape.id();
        selected_ids.push(id);
        let leaf = frame_leaf_bounds(shape, document)?;
        let (x, y, right, bottom) = (leaf.min_x, leaf.min_y, leaf.max_x, leaf.max_y);
        bounds.min_x = bounds.min_x.min(x);
        bounds.min_y = bounds.min_y.min(y);
        bounds.max_x = bounds.max_x.max(right);
        bounds.max_y = bounds.max_y.max(bottom);
    }
    let traced = widen_flat_axes(bounds);
    if traced.min_x >= traced.max_x || traced.min_y >= traced.max_y {
        return Err(FramePlanError::InvalidGeometry);
    }
    if [
        traced.min_x,
        traced.min_y,
        traced.max_x,
        traced.max_y,
        input.return_xy_mm[0],
        input.return_xy_mm[1],
    ]
    .iter()
    .any(|v| !(0.0..=300.0).contains(v))
    {
        return Err(FramePlanError::OutOfBed);
    }
    let commanded = outward_bounds(traced);
    if commanded.min_x < 0.0
        || commanded.min_y < 0.0
        || commanded.max_x > 300.0
        || commanded.max_y > 300.0
    {
        return Err(FramePlanError::OutOfBed);
    }
    if commanded.min_x >= commanded.max_x || commanded.min_y >= commanded.max_y {
        return Err(FramePlanError::InvalidGeometry);
    }
    selected_ids.sort_unstable();
    let geometry = WholeDesignFrameGeometry {
        scope: FrameScope::WholeDesign,
        datum: FrameDatum::ArtworkIdentity,
        rounding: FrameRounding::Outward001Mm,
        unrounded_bounds: bounds,
        commanded_bounds: commanded,
        xy_offset_mm: [0.0, 0.0],
    };
    finish_frame_plan(
        FramePlanInput {
            document_id: input.document_id,
            revision: input.revision,
            selected_ids: &[],
            speed_mm_s: input.speed_mm_s,
            return_xy_mm: input.return_xy_mm,
            position_observation_sha256: input.position_observation_sha256,
            position_observed_at_ms: input.position_observed_at_ms,
            connection_epoch: input.connection_epoch,
        },
        selected_ids,
        commanded,
        Some(geometry),
    )
}

fn frame_leaf_bounds(shape: &Shape, document: &Document) -> Result<FrameBounds, FramePlanError> {
    let id = shape.id();
    let (x, y, width, height) = match shape {
        // Text frames its glyph outline; a line frames its endpoints.
        Shape::Rectangle { .. }
        | Shape::Path { .. }
        | Shape::Line { .. }
        | Shape::Text { .. }
        | Shape::Outline { .. }
        | Shape::Code { .. } => shape.bounds(),
        Shape::CurvePath {
            geometry,
            transform,
            ..
        } => {
            let b = crate::curves::analytic_bounds(geometry, *transform)
                .map_err(|_| FramePlanError::InvalidGeometry)?;
            (b.x, b.y, b.width, b.height)
        }
        Shape::Ellipse {
            radius_x,
            radius_y,
            transform,
            ..
        } => {
            let geometry = crate::curves::ellipse_geometry(*radius_x, *radius_y)
                .map_err(|_| FramePlanError::InvalidGeometry)?;
            let b = crate::curves::analytic_bounds(&geometry, *transform)
                .map_err(|_| FramePlanError::InvalidGeometry)?;
            (b.x, b.y, b.width, b.height)
        }
        Shape::RegularPolygon { .. } | Shape::Star { .. } => shape.bounds(),
        Shape::Bitmap { .. } => return Err(FramePlanError::UnsupportedShape(id, "bitmap")),
    };
    let right = x + width;
    let bottom = y + height;
    if ![x, y, width, height, right, bottom]
        .iter()
        .all(|v| v.is_finite())
        || width < 0.0
        || height < 0.0
    {
        return Err(FramePlanError::InvalidGeometry);
    }
    Ok(on_bed(
        FrameBounds {
            min_x: x,
            min_y: y,
            max_x: right,
            max_y: bottom,
        },
        document,
    ))
}

/// The part of artwork bounds on the bed. Artwork may hang off the bed, and
/// only the part on it is burned, so only that part is framed.
fn on_bed(bounds: FrameBounds, document: &Document) -> FrameBounds {
    let x = |v: f64| v.clamp(0.0, document.width_mm.min(BED_MM));
    let y = |v: f64| v.clamp(0.0, document.height_mm.min(BED_MM));
    FrameBounds {
        min_x: x(bounds.min_x),
        min_y: y(bounds.min_y),
        max_x: x(bounds.max_x),
        max_y: y(bounds.max_y),
    }
}
/// Smallest traced extent for a frame around straight horizontal or vertical
/// artwork (a line, or a flat path), which has no area of its own.
pub const MIN_FRAME_EXTENT_MM: f64 = 1.0;
const BED_MM: f64 = 300.0;

/// Give a zero-extent axis a centred `MIN_FRAME_EXTENT_MM` span so straight
/// lines frame as a thin rectangle. The span is shifted, never shrunk, to stay
/// on the bed when the artwork itself is on the bed; artwork off the bed stays
/// off the bed and is refused by the bed checks that follow.
fn widen_flat_axes(bounds: FrameBounds) -> FrameBounds {
    let widen = |min: f64, max: f64| -> (f64, f64) {
        if !(min.is_finite() && max.is_finite()) || max != min {
            return (min, max);
        }
        let centre = min;
        let half = MIN_FRAME_EXTENT_MM / 2.0;
        if (0.0..half).contains(&centre) {
            (0.0, MIN_FRAME_EXTENT_MM)
        } else if centre > BED_MM - half && centre <= BED_MM {
            (BED_MM - MIN_FRAME_EXTENT_MM, BED_MM)
        } else {
            (centre - half, centre + half)
        }
    };
    let (min_x, max_x) = widen(bounds.min_x, bounds.max_x);
    let (min_y, max_y) = widen(bounds.min_y, bounds.max_y);
    FrameBounds {
        min_x,
        min_y,
        max_x,
        max_y,
    }
}
fn outward_bounds(bounds: FrameBounds) -> FrameBounds {
    // Check against the original value after scaling: floating multiplication
    // can round across a grid boundary. Never let that make a bound inward.
    let down = |value: f64| {
        let grid = (value * 1000.0).floor();
        let result = grid / 1000.0;
        if result > value {
            (grid - 1.0) / 1000.0
        } else {
            result
        }
    };
    let up = |value: f64| {
        let grid = (value * 1000.0).ceil();
        let result = grid / 1000.0;
        if result < value {
            (grid + 1.0) / 1000.0
        } else {
            result
        }
    };
    FrameBounds {
        min_x: down(bounds.min_x),
        min_y: down(bounds.min_y),
        max_x: up(bounds.max_x),
        max_y: up(bounds.max_y),
    }
}

/// Explicit active-document PRIMARY output scope; grouping does not join leaves.
/// Regions are ordered by min-Y, min-X, then minimum output ID. Distances use
/// original analytic bounds; each component is outward-rounded only afterward.
pub fn prepare_regional_frame_plan(
    document: &Document,
    input: WholeDesignFrameInput<'_>,
    mode: FrameRegionMode,
    gap_mm: f64,
) -> Result<PreparedFramePlan, FramePlanError> {
    let masked = document
        .masked()
        .map_err(|_| FramePlanError::InvalidDocument)?;
    let document = &*masked;
    document
        .validate_for_processing()
        .map_err(|_| FramePlanError::InvalidDocument)?;
    if input.document_id.is_empty() || input.document_id.len() > 128 {
        return Err(FramePlanError::InvalidIdentity);
    }
    if !(80..=180).contains(&input.speed_mm_s) {
        return Err(FramePlanError::InvalidSpeed);
    }
    if !input.return_xy_mm.iter().all(|v| v.is_finite()) {
        return Err(FramePlanError::InvalidReturnPosition);
    }
    if input.position_observed_at_ms == 0
        || input.connection_epoch == 0
        || !valid_sha256(input.position_observation_sha256)
    {
        return Err(FramePlanError::InvalidObservation);
    }

    if !gap_mm.is_finite() || !(0.0..=300.0).contains(&gap_mm) {
        return Err(FramePlanError::InvalidRegionGap);
    }
    let gap_mm = if gap_mm == 0.0 { 0.0 } else { gap_mm };
    let mut leaves = Vec::new();
    for shape in document.output_shapes(crate::output::OutputScope::PRIMARY) {
        let b = frame_leaf_bounds(shape, document)?;
        if [b.min_x, b.min_y, b.max_x, b.max_y]
            .iter()
            .any(|v| !(0.0..=300.0).contains(v))
        {
            return Err(FramePlanError::OutOfBed);
        }
        leaves.push((shape.id(), b));
    }
    if leaves.is_empty() {
        return Err(FramePlanError::InvalidSelection);
    }
    if input
        .return_xy_mm
        .iter()
        .any(|v| !(0.0..=300.0).contains(v))
    {
        return Err(FramePlanError::OutOfBed);
    }
    leaves.sort_by_key(|x| x.0);
    let mut parent: Vec<usize> = (0..leaves.len()).collect();
    fn root(parent: &[usize], mut i: usize) -> usize {
        while parent[i] != i {
            i = parent[i];
        }
        i
    }
    for i in 0..leaves.len() {
        for j in 0..i {
            let (a, b) = (leaves[i].1, leaves[j].1);
            let dx = (a.min_x - b.max_x).max(b.min_x - a.max_x).max(0.0);
            let dy = (a.min_y - b.max_y).max(b.min_y - a.max_y).max(0.0);
            // A fixed 1e-9 mm arithmetic tolerance applies only to component linkage.
            if mode == FrameRegionMode::OneFrame || dx.hypot(dy) <= gap_mm + 1e-9 {
                let ri = root(&parent, i);
                let rj = root(&parent, j);
                parent[ri] = rj;
            }
        }
    }
    let mut components = std::collections::BTreeMap::<usize, FrameRegion>::new();
    for (i, (id, b)) in leaves.iter().enumerate() {
        let region = components.entry(root(&parent, i)).or_insert(FrameRegion {
            output_ids: vec![],
            unrounded_bounds: *b,
            commanded_bounds: *b,
        });
        region.output_ids.push(*id);
        region.unrounded_bounds = union_bounds(region.unrounded_bounds, *b);
    }
    if components.len() > MAX_FRAME_REGIONS {
        return Err(FramePlanError::RegionLimit);
    }
    let mut regions: Vec<_> = components.into_values().collect();
    for r in &mut regions {
        let b = widen_flat_axes(r.unrounded_bounds);
        if b.min_x >= b.max_x || b.min_y >= b.max_y {
            return Err(FramePlanError::InvalidGeometry);
        }
        r.commanded_bounds = outward_bounds(b);
        let b = r.commanded_bounds;
        if [b.min_x, b.min_y, b.max_x, b.max_y]
            .iter()
            .any(|v| !(0.0..=300.0).contains(v))
        {
            return Err(FramePlanError::OutOfBed);
        }
    }
    regions.sort_by(|a, b| {
        a.unrounded_bounds
            .min_y
            .total_cmp(&b.unrounded_bounds.min_y)
            .then(
                a.unrounded_bounds
                    .min_x
                    .total_cmp(&b.unrounded_bounds.min_x),
            )
            .then(a.output_ids[0].cmp(&b.output_ids[0]))
    });
    let bounds = regions
        .iter()
        .skip(1)
        .fold(regions[0].commanded_bounds, |a, b| {
            union_bounds(a, b.commanded_bounds)
        });
    let mut plan = finish_frame_plan(
        FramePlanInput {
            document_id: input.document_id,
            revision: input.revision,
            selected_ids: &[],
            speed_mm_s: input.speed_mm_s,
            return_xy_mm: input.return_xy_mm,
            position_observation_sha256: input.position_observation_sha256,
            position_observed_at_ms: input.position_observed_at_ms,
            connection_epoch: input.connection_epoch,
        },
        leaves.iter().map(|x| x.0).collect(),
        bounds,
        None,
    )?;
    let geometry = RegionalFrameGeometry {
        output_scope: crate::output::OutputScope::PRIMARY,
        datum: FrameDatum::ArtworkIdentity,
        rounding: FrameRounding::Outward001Mm,
        mode,
        gap_mm,
        regions,
    };
    let bytes = serde_json::to_vec(&("regional-frame-v1", &plan.plan_sha256, &geometry))
        .expect("finite immutable geometry serializes");
    plan.plan_sha256 = format!("{:x}", Sha256::digest(bytes));
    plan.regional_geometry = Some(geometry);
    Ok(plan)
}
fn union_bounds(a: FrameBounds, b: FrameBounds) -> FrameBounds {
    FrameBounds {
        min_x: a.min_x.min(b.min_x),
        min_y: a.min_y.min(b.min_y),
        max_x: a.max_x.max(b.max_x),
        max_y: a.max_y.max(b.max_y),
    }
}

fn valid_sha256(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FrameAttemptKey {
    pub attempt_id: u64,
    pub connection_epoch: u64,
    pub plan_sha256: String,
}
impl FrameAttemptKey {
    pub fn valid(&self) -> bool {
        self.attempt_id > 0 && self.connection_epoch > 0 && valid_sha256(&self.plan_sha256)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameState {
    Prepared,
    TransferPending,
    TransferComplete,
    ConfigurationPending,
    ConfigurationAcknowledgedExecutionUnknown,
    StopRequested,
    StopAcknowledgedExecutionUnverified,
    CancelledBeforeSend,
    TransferAbortedProcessingUnverified,
    RemoteOutcomeUnknown,
    FailedBeforeSend,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameEvent {
    TransferStarted,
    TransferCompleted,
    ConfigurationSent,
    ConfigurationAcknowledged,
    StopSent,
    StopAcknowledged,
    TransferAbortAcknowledged,
    Cancelled,
    FailedBeforeSend,
    TimedOut,
    ConnectionLost,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReduceResult {
    Applied,
    Ignored,
}

pub struct FrameAttemptReducer {
    key: FrameAttemptKey,
    state: FrameState,
    transfer_started: bool,
    configuration_sent: bool,
    stop_sent: bool,
}
impl FrameAttemptReducer {
    pub fn new(key: FrameAttemptKey) -> Result<Self, &'static str> {
        if !key.valid() {
            return Err("invalid frame attempt key");
        }
        Ok(Self {
            key,
            state: FrameState::Prepared,
            transfer_started: false,
            configuration_sent: false,
            stop_sent: false,
        })
    }
    pub fn key(&self) -> &FrameAttemptKey {
        &self.key
    }
    pub fn state(&self) -> FrameState {
        self.state
    }
    pub fn apply(&mut self, key: &FrameAttemptKey, event: FrameEvent) -> ReduceResult {
        if key != &self.key {
            return ReduceResult::Ignored;
        }
        let next = match (self.state, event) {
            (FrameState::Prepared, FrameEvent::TransferStarted) if !self.transfer_started => {
                self.transfer_started = true;
                Some(FrameState::TransferPending)
            }
            (FrameState::TransferPending, FrameEvent::TransferCompleted) => {
                Some(FrameState::TransferComplete)
            }
            (FrameState::TransferComplete, FrameEvent::ConfigurationSent)
                if !self.configuration_sent =>
            {
                self.configuration_sent = true;
                Some(FrameState::ConfigurationPending)
            }
            (FrameState::ConfigurationPending, FrameEvent::ConfigurationAcknowledged) => {
                Some(FrameState::ConfigurationAcknowledgedExecutionUnknown)
            }
            (FrameState::ConfigurationAcknowledgedExecutionUnknown, FrameEvent::StopSent)
            | (FrameState::TransferPending, FrameEvent::StopSent)
            | (FrameState::TransferComplete, FrameEvent::StopSent)
            | (FrameState::ConfigurationPending, FrameEvent::StopSent)
                if !self.stop_sent =>
            {
                self.stop_sent = true;
                Some(FrameState::StopRequested)
            }
            (FrameState::StopRequested, FrameEvent::StopAcknowledged) => {
                Some(FrameState::StopAcknowledgedExecutionUnverified)
            }
            (FrameState::TransferPending, FrameEvent::TransferAbortAcknowledged)
                if !self.configuration_sent =>
            {
                Some(FrameState::TransferAbortedProcessingUnverified)
            }
            (FrameState::Prepared, FrameEvent::Cancelled) => Some(FrameState::CancelledBeforeSend),
            (FrameState::Prepared, FrameEvent::FailedBeforeSend) => {
                Some(FrameState::FailedBeforeSend)
            }
            (
                FrameState::Prepared
                | FrameState::TransferPending
                | FrameState::TransferComplete
                | FrameState::ConfigurationPending
                | FrameState::ConfigurationAcknowledgedExecutionUnknown
                | FrameState::StopRequested,
                FrameEvent::TimedOut | FrameEvent::ConnectionLost,
            ) => Some(FrameState::RemoteOutcomeUnknown),
            _ => None,
        };
        if let Some(state) = next {
            self.state = state;
            ReduceResult::Applied
        } else {
            ReduceResult::Ignored
        }
    }
}
