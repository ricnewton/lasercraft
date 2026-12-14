//! Retained line, Bézier and elliptical arc geometry.
use crate::model::Point;
use serde::{Deserialize, Serialize};

pub const MAX_CURVE_SEGMENTS: usize = 1 << 16;
pub const MAX_LAYOUT_POINTS: usize = (1 << 20) + 1;
pub const MAX_DOCUMENT_LAYOUT_POINTS: usize = 1 << 24;
pub const MAX_PROCESSING_POINTS: usize = (1 << 20) + 1;
/// The native (Studio-matching) samplers keep their own smaller budgets; a
/// contour past them falls back to independent sampling.
pub const MAX_NATIVE_SEGMENTS: usize = 1024;
pub const MAX_NATIVE_POINTS: usize = 65_537;
pub const MAX_NATIVE_EVALUATIONS: usize = 262_144;
/// Parameter steps per processed curve segment: fixed for retained curves,
/// the most an adaptive (text) segment uses.
const MAX_SUBDIVISIONS: usize = 256;
/// Largest chord error processed curves may add, far below the beam width.
pub const CHORD_TOLERANCE_MM: f64 = 0.005;
const MAX_LAYOUT_DEPTH: usize = 8;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CurveGeometry {
    pub start: Point,
    pub segments: Vec<CurveSegment>,
}
/// A retained axis-aligned ellipse is represented by exactly four local quarter arcs.
/// Callers retain radii and transform, never this derived geometry.
pub fn ellipse_geometry(radius_x: f64, radius_y: f64) -> Result<CurveGeometry, CurveError> {
    if !radius_x.is_finite() || !radius_y.is_finite() || radius_x <= 0.0 || radius_y <= 0.0 {
        return Err(CurveError::InvalidGeometry);
    }
    let center = Point { x: 0.0, y: 0.0 };
    let axis_u = Point {
        x: radius_x,
        y: 0.0,
    };
    let axis_v = Point {
        x: 0.0,
        y: radius_y,
    };
    let ends = [
        Point {
            x: 0.0,
            y: radius_y,
        },
        Point {
            x: -radius_x,
            y: 0.0,
        },
        Point {
            x: 0.0,
            y: -radius_y,
        },
        Point {
            x: radius_x,
            y: 0.0,
        },
    ];
    let geometry = CurveGeometry {
        start: ends[3],
        segments: ends
            .into_iter()
            .enumerate()
            .map(|(quarter, to)| CurveSegment::Arc {
                center,
                axis_u,
                axis_v,
                start_angle: quarter as f64 * std::f64::consts::FRAC_PI_2,
                sweep_angle: std::f64::consts::FRAC_PI_2,
                to,
            })
            .collect(),
    };
    Ok(geometry)
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum CurveSegment {
    Line {
        to: Point,
    },
    Quadratic {
        control: Point,
        to: Point,
    },
    Cubic {
        control1: Point,
        control2: Point,
        to: Point,
    },
    /// P(t) = center + axis_u cos(start_angle + sweep_angle*t)
    ///                  + axis_v sin(start_angle + sweep_angle*t).
    Arc {
        center: Point,
        axis_u: Point,
        axis_v: Point,
        start_angle: f64,
        sweep_angle: f64,
        to: Point,
    },
}
fn is_zero(value: &f64) -> bool {
    *value == 0.0
}
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CurveTransform {
    #[serde(default, skip_serializing_if = "is_zero")]
    pub skew_x: f64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub skew_y: f64,
    pub scale_x: f64,
    pub scale_y: f64,
    pub translate_x: f64,
    pub translate_y: f64,
}
impl Default for CurveTransform {
    fn default() -> Self {
        Self {
            skew_x: 0.0,
            skew_y: 0.0,
            scale_x: 1.0,
            scale_y: 1.0,
            translate_x: 0.0,
            translate_y: 0.0,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CurveBounds {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CurveSamplingPolicy {
    #[serde(rename = "uniform_256_v1")]
    Uniform256V1,
    /// Text outlines: as few uniform steps per segment as keep chord error
    /// within `CHORD_TOLERANCE_MM`.
    #[serde(rename = "adaptive_v1")]
    AdaptiveV1,
    #[serde(rename = "canonical_world_native_uniform_v1")]
    CanonicalWorldNativeUniformV1,
    #[serde(rename = "canonical_world_native_spaced_v1")]
    CanonicalWorldNativeSpacedV1,
    #[serde(rename = "canonical_world_native_uniform_v2")]
    CanonicalWorldNativeUniformV2,
    #[serde(rename = "canonical_world_native_spaced_v2")]
    CanonicalWorldNativeSpacedV2,
}

/// Analytic chord and quantization bounds relative to the retained mathematical
/// curve. The arithmetic allowance for arcs is an engineering margin for
/// floating-point trig, not an interval-certified libm error bound.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CurveApproximation {
    pub policy: CurveSamplingPolicy,
    pub max_chord_error_mm: f64,
    pub max_quantization_error_mm: f64,
    pub max_arithmetic_error_mm: f64,
    pub max_deviation_mm: f64,
}

pub fn curve_arithmetic_allowance(
    geometry: &CurveGeometry,
    transform: CurveTransform,
    translation: crate::score::PlanarTranslation,
) -> Result<f64, crate::score::ScoreError> {
    let mut magnitude = [geometry.start.x.abs(), geometry.start.y.abs()];
    let mut has_arc = false;
    let mut include = |point: Point| {
        magnitude[0] = magnitude[0].max(point.x.abs());
        magnitude[1] = magnitude[1].max(point.y.abs());
    };
    for segment in &geometry.segments {
        match segment {
            CurveSegment::Arc {
                center,
                axis_u,
                axis_v,
                to,
                ..
            } => {
                has_arc = true;
                for p in [center, axis_u, axis_v, to] {
                    include(*p);
                }
            }
            CurveSegment::Line { to } => include(*to),
            CurveSegment::Quadratic { control, to } => {
                include(*control);
                include(*to);
            }
            CurveSegment::Cubic {
                control1,
                control2,
                to,
            } => {
                include(*control1);
                include(*control2);
                include(*to);
            }
        }
    }
    // Absolute magnitudes BEFORE cancellation are essential. Three levels of
    // convex de Casteljau evaluation, affine mapping, job translation, decimal
    // conversion and the derivative bound use fewer than 64 rounded operations
    // along any dependency path. 128*epsilon exceeds gamma_64, with a 1 mm
    // absolute floor also covering gradual-underflow errors. Reject overflow
    // in this deliberately conservative sum rather than report a false bound.
    let x = transform.scale_x.abs() * magnitude[0]
        + transform.skew_x.abs() * magnitude[1]
        + transform.translate_x.abs()
        + translation.x_offset_mm.abs()
        + 1.0;
    let y = transform.scale_y.abs() * magnitude[1]
        + transform.skew_y.abs() * magnitude[0]
        + transform.translate_y.abs()
        + translation.y_offset_mm.abs()
        + 1.0;
    // The Bézier margin follows the rounded-operation count above. Arc
    // evaluation additionally calls libm sin/cos and atan2; Rust does not
    // promise a certified ulp bound for those functions. Use an explicit
    // measured-scale engineering allowance without claiming a formal proof.
    let factor = if has_arc { 4096.0 } else { 128.0 };
    let allowance = (x * (factor * f64::EPSILON)).hypot(y * (factor * f64::EPSILON));
    if !x.is_finite() || !y.is_finite() || !allowance.is_finite() {
        return Err(crate::score::ScoreError::ArithmeticOverflow);
    }
    Ok(allowance)
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CurveProcessingPolyline {
    pub points_mm: Vec<Point>,
    pub policy: CurveSamplingPolicy,
    pub max_chord_error_mm: f64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CurveError {
    #[error(
        "Curve requires finite nondegenerate geometry and a finite nonsingular affine transform"
    )]
    InvalidGeometry,
    #[error("Curve arithmetic or transformed extent is not representable")]
    Arithmetic,
    #[error("Curve exceeds the bounded sampling resource limit")]
    ResourceLimit,
}
fn finite(point: Point) -> Result<Point, CurveError> {
    if point.x.is_finite() && point.y.is_finite() {
        Ok(point)
    } else {
        Err(CurveError::Arithmetic)
    }
}
impl CurveTransform {
    /// Identity fast paths retain exact authored floats, including signed zero.
    pub fn is_identity(&self) -> bool {
        *self == Self::default()
    }
    pub fn affine(self) -> kurbo::Affine {
        kurbo::Affine::new([
            self.scale_x,
            self.skew_y,
            self.skew_x,
            self.scale_y,
            self.translate_x,
            self.translate_y,
        ])
    }
    pub fn from_affine(affine: kurbo::Affine) -> Result<Self, CurveError> {
        let [scale_x, skew_y, skew_x, scale_y, translate_x, translate_y] = affine.as_coeffs();
        let value = Self {
            scale_x,
            skew_y,
            skew_x,
            scale_y,
            translate_x,
            translate_y,
        };
        value.validate()?;
        Ok(value)
    }
    pub fn vector(self, p: Point) -> Result<Point, CurveError> {
        finite(Point {
            x: self.scale_x * p.x + self.skew_x * p.y,
            y: self.skew_y * p.x + self.scale_y * p.y,
        })
    }

    pub fn validate(self) -> Result<(), CurveError> {
        if [
            self.skew_x,
            self.skew_y,
            self.scale_x,
            self.scale_y,
            self.translate_x,
            self.translate_y,
        ]
        .into_iter()
        .all(f64::is_finite)
            && self.affine().determinant().is_finite()
            && self.affine().determinant() != 0.0
        {
            Ok(())
        } else {
            Err(CurveError::InvalidGeometry)
        }
    }
    pub fn apply(self, point: Point) -> Result<Point, CurveError> {
        self.validate()?;
        finite(point)?;
        finite(Point {
            x: self.scale_x * point.x + self.skew_x * point.y + self.translate_x,
            y: self.skew_y * point.x + self.scale_y * point.y + self.translate_y,
        })
    }
}
/// Absolute world SVG A fields before Float32 parser staging.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WorldArcCommand {
    pub rx: f64,
    pub ry: f64,
    pub rotation_degrees: f64,
    pub large_arc: bool,
    pub sweep: bool,
    pub to: Point,
    pub source_start: f64,
    pub source_end: f64,
}

impl CurveSegment {
    pub fn to(&self) -> Point {
        match self {
            Self::Line { to }
            | Self::Quadratic { to, .. }
            | Self::Cubic { to, .. }
            | Self::Arc { to, .. } => *to,
        }
    }
    fn controls(&self, from: Point) -> Controls {
        match self {
            Self::Line { to } => Controls::new(&[from, *to]),
            Self::Quadratic { control, to } => Controls::new(&[from, *control, *to]),
            Self::Cubic {
                control1,
                control2,
                to,
            } => Controls::new(&[from, *control1, *control2, *to]),
            Self::Arc { .. } => unreachable!("arc has no Bézier controls"),
        }
    }
    /// Numeric world-A commands shared by SVG export and native ingestion.
    /// Source intervals are normalized parameters of this retained Arc.
    pub fn world_arc_commands(
        &self,
        from: Point,
        transform: CurveTransform,
    ) -> Result<Vec<WorldArcCommand>, CurveError> {
        let Self::Arc {
            center,
            axis_u,
            axis_v,
            start_angle,
            sweep_angle,
            to,
        } = self
        else {
            return Err(CurveError::InvalidGeometry);
        };
        // Validate the represented world endpoints, including rounding
        // introduced by a cancelling translation, before exporting.
        arc_bounds(self, from, transform)?;
        let u = transform.vector(*axis_u)?;
        let v = transform.vector(*axis_v)?;
        let scale = u.x.abs().max(u.y.abs()).max(v.x.abs()).max(v.y.abs());
        if scale == 0.0 {
            return Err(CurveError::InvalidGeometry);
        }
        let (ux, uy, vx, vy) = (u.x / scale, u.y / scale, v.x / scale, v.y / scale);
        let (a, b, c) = (
            ux.mul_add(ux, vx * vx),
            ux.mul_add(uy, vx * vy),
            uy.mul_add(uy, vy * vy),
        );
        let discriminant = (a - c).hypot(2.0 * b);
        let major2 = (a + c + discriminant) * 0.5;
        let major = scale * major2.sqrt();
        let det = ux.mul_add(vy, -uy * vx);
        let minor = scale * det.abs() / major2.sqrt();
        let rotation = if discriminant <= 64.0 * f64::EPSILON {
            0.0
        } else {
            0.5 * (2.0 * b).atan2(a - c).to_degrees()
        };
        if !major.is_finite() || !minor.is_finite() || minor == 0.0 || !rotation.is_finite() {
            return Err(CurveError::Arithmetic);
        }
        let p = transform.apply(*to)?;
        let sweep = det.signum() == sweep_angle.signum();
        let command = |to, large_arc, source_start, source_end| WorldArcCommand {
            rx: major,
            ry: minor,
            rotation_degrees: rotation,
            large_arc,
            sweep,
            to,
            source_start,
            source_end,
        };
        // Preserve the exporter split when endpoints coincide or the sweep
        // approaches a full turn; each command retains its source interval.
        if transform.apply(from)? == p || sweep_angle.abs() > std::f64::consts::TAU - 1e-7 {
            let midpoint = transform.apply(arc_point(
                *center,
                *axis_u,
                *axis_v,
                *start_angle + *sweep_angle * 0.5,
            )?)?;
            let beginning = transform.apply(arc_point(*center, *axis_u, *axis_v, *start_angle)?)?;
            if midpoint == beginning || midpoint == p {
                return Err(CurveError::Arithmetic);
            }
            return Ok(vec![
                command(midpoint, false, 0.0, 0.5),
                command(p, false, 0.5, 1.0),
            ]);
        }
        Ok(vec![command(
            p,
            sweep_angle.abs() > std::f64::consts::PI,
            0.0,
            1.0,
        )])
    }
    pub fn svg_command(
        &self,
        from: Point,
        transform: CurveTransform,
    ) -> Result<String, CurveError> {
        Ok(match self {
            Self::Line { to } => {
                let p = transform.apply(*to)?;
                format!(" L{} {}", p.x, p.y)
            }
            Self::Quadratic { control, to } => {
                let c = transform.apply(*control)?;
                let p = transform.apply(*to)?;
                format!(" Q{} {} {} {}", c.x, c.y, p.x, p.y)
            }
            Self::Cubic {
                control1,
                control2,
                to,
            } => {
                let a = transform.apply(*control1)?;
                let b = transform.apply(*control2)?;
                let p = transform.apply(*to)?;
                format!(" C{} {} {} {} {} {}", a.x, a.y, b.x, b.y, p.x, p.y)
            }
            Self::Arc { .. } => self
                .world_arc_commands(from, transform)?
                .into_iter()
                .map(|command| {
                    format!(
                        " A{} {} {} {} {} {} {}",
                        command.rx,
                        command.ry,
                        command.rotation_degrees,
                        u8::from(command.large_arc),
                        u8::from(command.sweep),
                        command.to.x,
                        command.to.y
                    )
                })
                .collect::<String>(),
        })
    }
}
fn arc_point(center: Point, u: Point, v: Point, angle: f64) -> Result<Point, CurveError> {
    let (s, c) = angle.sin_cos();
    finite(Point {
        x: u.x.mul_add(c, v.x.mul_add(s, center.x)),
        y: u.y.mul_add(c, v.y.mul_add(s, center.y)),
    })
}
fn arc_residual(a: Point, b: Point) -> f64 {
    (a.x - b.x).hypot(a.y - b.y)
}
fn arc_data(segment: &CurveSegment) -> Option<(Point, Point, Point, f64, f64, Point)> {
    if let CurveSegment::Arc {
        center,
        axis_u,
        axis_v,
        start_angle,
        sweep_angle,
        to,
    } = *segment
    {
        Some((center, axis_u, axis_v, start_angle, sweep_angle, to))
    } else {
        None
    }
}
pub(crate) fn arc_validate(segment: &CurveSegment, from: Point) -> Result<f64, CurveError> {
    let (center, u, v, start, sweep, to) = arc_data(segment).ok_or(CurveError::InvalidGeometry)?;
    for p in [from, center, u, v, to] {
        finite(p)?;
    }
    if !start.is_finite()
        || !sweep.is_finite()
        || start.abs() > std::f64::consts::TAU
        || sweep == 0.0
        || sweep.abs() >= std::f64::consts::TAU
    {
        return Err(CurveError::InvalidGeometry);
    }
    let scale = u.x.abs().max(u.y.abs()).max(v.x.abs()).max(v.y.abs());
    if scale == 0.0 || !scale.is_finite() {
        return Err(CurveError::InvalidGeometry);
    }
    let (ux, uy, vx, vy) = (u.x / scale, u.y / scale, v.x / scale, v.y / scale);
    let det = ux.mul_add(vy, -uy * vx);
    // Reject a numerically rank-deficient basis, including a projected arc.
    if !det.is_finite() || det.abs() <= 64.0 * f64::EPSILON {
        return Err(CurveError::InvalidGeometry);
    }
    let ideal_start = arc_point(center, u, v, start)?;
    let ideal_end = arc_point(center, u, v, start + sweep)?;
    let residual = arc_residual(from, ideal_start).max(arc_residual(to, ideal_end));
    let magnitude = center
        .x
        .abs()
        .max(center.y.abs())
        .max(from.x.abs())
        .max(from.y.abs())
        .max(to.x.abs())
        .max(to.y.abs())
        .max(scale);
    // A coordinate near 1e16 has a multi-mm ULP. That cannot justify an
    // equally large endpoint discrepancy in physical geometry: reject such
    // ill-conditioned data instead of treating it as an arc with a huge error.
    let tolerance = (128.0 * f64::EPSILON * magnitude).min(1e-9);
    if !residual.is_finite() || !tolerance.is_finite() || residual > tolerance {
        return Err(CurveError::InvalidGeometry);
    }
    Ok(residual)
}
fn arc_world(
    segment: &CurveSegment,
    transform: CurveTransform,
) -> Result<(Point, Point, Point, f64, f64, Point), CurveError> {
    let (center, u, v, start, sweep, to) = arc_data(segment).ok_or(CurveError::InvalidGeometry)?;
    let center = transform.apply(center)?;
    let to = transform.apply(to)?;
    let u = transform.vector(u)?;
    let v = transform.vector(v)?;
    Ok((center, u, v, start, sweep, to))
}
fn arc_curvature_bound(
    u: Point,
    v: Point,
    sweep: f64,
    subdivisions: usize,
) -> Result<f64, CurveError> {
    let f = u.x.hypot(u.y).hypot(v.x.hypot(v.y));
    let h = sweep.abs() / (subdivisions as f64);
    let error = (f * h) * (h / 8.0);
    if !f.is_finite() || !error.is_finite() || (error == 0.0 && f != 0.0) {
        return Err(CurveError::Arithmetic);
    }
    Ok(error)
}
impl CurveGeometry {
    pub fn validate(&self) -> Result<(), CurveError> {
        if self.segments.is_empty() || self.segments.len() > MAX_CURVE_SEGMENTS {
            return Err(CurveError::ResourceLimit);
        }
        finite(self.start)?;
        let mut from = self.start;
        let mut curved = false;
        for segment in &self.segments {
            curved |= !matches!(segment, CurveSegment::Line { .. });
            if matches!(segment, CurveSegment::Arc { .. }) {
                arc_validate(segment, from)?;
            } else {
                for &point in segment.controls(from).as_slice() {
                    finite(point)?;
                }
            }
            if matches!(segment, CurveSegment::Line { to } if *to == from) {
                return Err(CurveError::InvalidGeometry);
            }
            from = segment.to();
        }
        if !curved && (self.segments.len() < 3 || from != self.start) {
            return Err(CurveError::InvalidGeometry);
        }
        Ok(())
    }
}
fn push(points: &mut Vec<Point>, point: Point, cap: usize) -> Result<(), CurveError> {
    finite(point)?;
    if points.len() >= cap {
        return Err(CurveError::ResourceLimit);
    }
    points.push(point);
    Ok(())
}
fn midpoint(a: Point, b: Point) -> Result<Point, CurveError> {
    finite(Point {
        x: a.x * 0.5 + b.x * 0.5,
        y: a.y * 0.5 + b.y * 0.5,
    })
}
/// Bézier controls (2 to 4 points) held inline, so subdivision never allocates.
#[derive(Clone, Copy)]
struct Controls {
    points: [Point; 4],
    len: usize,
}
impl Controls {
    fn new(controls: &[Point]) -> Self {
        let mut points = [Point { x: 0.0, y: 0.0 }; 4];
        points[..controls.len()].copy_from_slice(controls);
        Self {
            points,
            len: controls.len(),
        }
    }
    fn as_slice(&self) -> &[Point] {
        &self.points[..self.len]
    }
}
/// de Casteljau split at t = 1/2.
fn split(controls: &Controls) -> Result<(Controls, Controls), CurveError> {
    let n = controls.len;
    let mut row = controls.points;
    let mut left = *controls;
    let mut right = *controls;
    left.points[0] = row[0];
    right.points[n - 1] = row[n - 1];
    for level in 1..n {
        for i in 0..n - level {
            row[i] = midpoint(row[i], row[i + 1])?;
        }
        left.points[level] = row[0];
        right.points[n - 1 - level] = row[n - 1 - level];
    }
    Ok((left, right))
}
/// Running count and bounds of finite points, so callers that only need the
/// extent of a point sequence never collect it.
struct Extent {
    count: usize,
    cap: usize,
    x: f64,
    y: f64,
    right: f64,
    bottom: f64,
}
impl Extent {
    fn new(cap: usize) -> Self {
        Self {
            count: 0,
            cap,
            x: f64::INFINITY,
            y: f64::INFINITY,
            right: f64::NEG_INFINITY,
            bottom: f64::NEG_INFINITY,
        }
    }
    /// Same checks, in the same order, as `push` into a vector of `cap`.
    fn push(&mut self, p: Point) -> Result<(), CurveError> {
        finite(p)?;
        if self.count >= self.cap {
            return Err(CurveError::ResourceLimit);
        }
        self.count += 1;
        self.x = self.x.min(p.x);
        self.y = self.y.min(p.y);
        self.right = self.right.max(p.x);
        self.bottom = self.bottom.max(p.y);
        Ok(())
    }
    fn bounds(&self) -> Result<CurveBounds, CurveError> {
        if self.count == 0 {
            return Err(CurveError::InvalidGeometry);
        }
        let bounds = CurveBounds {
            x: self.x,
            y: self.y,
            width: self.right - self.x,
            height: self.bottom - self.y,
        };
        if ![bounds.width, bounds.height]
            .into_iter()
            .all(f64::is_finite)
        {
            return Err(CurveError::Arithmetic);
        }
        Ok(bounds)
    }
}
fn point_bounds(points: &[Point]) -> Result<CurveBounds, CurveError> {
    let mut extent = Extent::new(usize::MAX);
    for &p in points {
        extent.push(p)?;
    }
    extent.bounds()
}
/// The most points one curved segment flattens to: 2^depth chords.
const MAX_SEGMENT_LAYOUT_POINTS: usize = (1 << MAX_LAYOUT_DEPTH) + 1;
/// One segment's flattened points, held inline so layout never allocates.
struct SegmentPoints {
    points: [Point; MAX_SEGMENT_LAYOUT_POINTS],
    len: usize,
}
impl SegmentPoints {
    fn new() -> Self {
        Self {
            points: [Point { x: 0.0, y: 0.0 }; MAX_SEGMENT_LAYOUT_POINTS],
            len: 0,
        }
    }
    fn push(&mut self, point: Point) -> Result<(), CurveError> {
        finite(point)?;
        if self.len >= MAX_SEGMENT_LAYOUT_POINTS {
            return Err(CurveError::ResourceLimit);
        }
        self.points[self.len] = point;
        self.len += 1;
        Ok(())
    }
    fn as_slice(&self) -> &[Point] {
        &self.points[..self.len]
    }
}
fn layout_segment(controls: &Controls, accepted: &mut SegmentPoints) -> Result<(), CurveError> {
    let bounds = point_bounds(controls.as_slice())?;
    let tolerance = (bounds.width.max(bounds.height) * 0.0025).clamp(0.0001, 1.0);
    // Depth-first, left half first; a node pushes at most two children and
    // the depth is bounded, so the stack stays small and inline.
    let mut stack = [(*controls, 0usize); MAX_LAYOUT_DEPTH + 2];
    let mut len = 1;
    while len > 0 {
        len -= 1;
        let (controls, depth) = stack[len];
        let (left, right) = split(&controls)?;
        let points = controls.as_slice();
        let center = *left.as_slice().last().ok_or(CurveError::Arithmetic)?;
        let end = *points.last().ok_or(CurveError::Arithmetic)?;
        let dx = end.x - points[0].x;
        let dy = end.y - points[0].y;
        let mut area = 0.0;
        for control in &points[1..points.len() - 1] {
            let cross = ((control.x - end.x) * dy - (control.y - end.y) * dx).abs();
            if !cross.is_finite() {
                return Err(CurveError::Arithmetic);
            }
            if cross > 1.1920929e-7 {
                area += cross;
            }
        }
        let (lhs, rhs) = if area > 0.0 {
            (area * area, tolerance * tolerance * (dx * dx + dy * dy))
        } else {
            let chord_center = midpoint(points[0], end)?;
            (
                (center.x - chord_center.x).powi(2) + (center.y - chord_center.y).powi(2),
                tolerance * tolerance,
            )
        };
        if !lhs.is_finite() || !rhs.is_finite() {
            return Err(CurveError::Arithmetic);
        }
        let flat = lhs <= rhs && (points.len() == 3 || depth > 0);
        if flat {
            accepted.push(center)?;
        } else {
            if depth >= MAX_LAYOUT_DEPTH {
                return Err(CurveError::ResourceLimit);
            }
            stack[len] = (right, depth + 1);
            stack[len + 1] = (left, depth + 1);
            len += 2;
        }
    }
    accepted.push(*controls.as_slice().last().ok_or(CurveError::Arithmetic)?)
}
fn layout_arc(
    segment: &CurveSegment,
    from: Point,
    points: &mut SegmentPoints,
) -> Result<(), CurveError> {
    let (center, u, v, start, sweep, to) = arc_data(segment).ok_or(CurveError::InvalidGeometry)?;
    let bounds = arc_bounds(segment, from, CurveTransform::default())?;
    let tolerance = (bounds.width.max(bounds.height) * 0.0025).clamp(0.0001, 1.0);
    let f = u.x.hypot(u.y).hypot(v.x.hypot(v.y));
    let estimate = sweep.abs() * (f / (8.0 * tolerance)).sqrt();
    if !estimate.is_finite() {
        return Err(CurveError::Arithmetic);
    }
    let n = estimate.ceil().max(1.0) as usize;
    if n > 1usize << MAX_LAYOUT_DEPTH {
        return Err(CurveError::ResourceLimit);
    }
    for k in 1..=n {
        points.push(if k == n {
            to
        } else {
            arc_point(center, u, v, start + sweep * (k as f64 / n as f64))?
        })?;
    }
    Ok(())
}
/// Fixed local scale-one renderer policy; skip the first accepted midpoint per
/// curved segment while retaining move, segment junctions and exact endpoints.
pub fn layout_polyline(geometry: &CurveGeometry) -> Result<Vec<Point>, CurveError> {
    let mut points = Vec::new();
    layout_geometry(geometry, Some(&mut points))?;
    Ok(points)
}
/// The number of points `layout_polyline` makes, without making them.
pub fn layout_point_count(geometry: &CurveGeometry) -> Result<usize, CurveError> {
    Ok(layout_geometry(geometry, None)?.0)
}
fn layout_geometry(
    geometry: &CurveGeometry,
    out: Option<&mut Vec<Point>>,
) -> Result<(usize, CurveBounds), CurveError> {
    geometry.validate()?;
    layout_contour(geometry.start, geometry.segments.iter().cloned(), out)
}
/// Flattens one contour, appending to `out` when given, and returns the
/// number of points and their bounds. Without `out` it allocates nothing.
pub(crate) fn layout_contour(
    start: Point,
    segments: impl Iterator<Item = CurveSegment>,
    mut out: Option<&mut Vec<Point>>,
) -> Result<(usize, CurveBounds), CurveError> {
    let mut extent = Extent::new(MAX_LAYOUT_POINTS);
    let mut emit = |point: Point| {
        extent.push(point)?;
        if let Some(out) = out.as_deref_mut() {
            out.push(point);
        }
        Ok::<_, CurveError>(())
    };
    emit(start)?;
    let mut from = start;
    let mut flat = SegmentPoints::new();
    for segment in segments {
        flat.len = 0;
        match segment {
            CurveSegment::Line { to } => emit(to)?,
            CurveSegment::Arc { .. } => {
                layout_arc(&segment, from, &mut flat)?;
                for &point in flat.as_slice() {
                    emit(point)?;
                }
            }
            _ => {
                layout_segment(&segment.controls(from), &mut flat)?;
                for &point in flat.as_slice().iter().skip(1) {
                    emit(point)?;
                }
            }
        }
        from = segment.to();
    }
    let bounds = extent.bounds()?;
    if bounds.width == 0.0 && bounds.height == 0.0 {
        return Err(CurveError::InvalidGeometry);
    }
    Ok((extent.count, bounds))
}
fn angle_in_sweep(angle: f64, start: f64, sweep: f64) -> Option<f64> {
    let tau = std::f64::consts::TAU;
    let offset = if sweep > 0.0 {
        (angle - start).rem_euclid(tau)
    } else {
        (start - angle).rem_euclid(tau)
    };
    // Evaluate the same equivalent angle used for membership. Evaluating
    // another turn can introduce a tiny negative page extent at an endpoint.
    (offset <= sweep.abs()).then(|| start + sweep.signum() * offset)
}
fn arc_bounds(
    segment: &CurveSegment,
    from: Point,
    transform: CurveTransform,
) -> Result<CurveBounds, CurveError> {
    let (center, u, v, start, sweep, to) = arc_world(segment, transform)?;
    let world_from = transform.apply(from)?;
    arc_validate(
        &CurveSegment::Arc {
            center,
            axis_u: u,
            axis_v: v,
            start_angle: start,
            sweep_angle: sweep,
            to,
        },
        world_from,
    )?;
    let mut extent = Extent::new(usize::MAX);
    extent.push(world_from)?;
    extent.push(to)?;
    for (a, b) in [(u.x, v.x), (u.y, v.y)] {
        let theta = b.atan2(a);
        for angle in [theta, theta + std::f64::consts::PI] {
            if let Some(angle) = angle_in_sweep(angle, start, sweep) {
                extent.push(arc_point(center, u, v, angle)?)?;
            }
        }
    }
    extent.bounds()
}
pub fn layout_bounds(geometry: &CurveGeometry) -> Result<CurveBounds, CurveError> {
    Ok(layout_geometry(geometry, None)?.1)
}
fn transform_bounds(
    bounds: CurveBounds,
    transform: CurveTransform,
) -> Result<CurveBounds, CurveError> {
    let start = transform.apply(Point {
        x: bounds.x,
        y: bounds.y,
    })?;
    let end = transform.apply(Point {
        x: bounds.x + bounds.width,
        y: bounds.y + bounds.height,
    })?;
    let mapped = CurveBounds {
        x: start.x,
        y: start.y,
        width: end.x - start.x,
        height: end.y - start.y,
    };
    if ![mapped.width, mapped.height]
        .into_iter()
        .all(f64::is_finite)
        || (bounds.width > 0.0 && mapped.width <= 0.0)
        || (bounds.height > 0.0 && mapped.height <= 0.0)
    {
        return Err(CurveError::Arithmetic);
    }
    Ok(mapped)
}
pub fn world_layout_bounds(
    geometry: &CurveGeometry,
    transform: CurveTransform,
) -> Result<CurveBounds, CurveError> {
    let actual = analytic_bounds(geometry, transform)?;
    if transform.skew_x != 0.0
        || transform.skew_y != 0.0
        || transform.scale_x <= 0.0
        || transform.scale_y <= 0.0
    {
        return Ok(actual);
    }
    let local = layout_bounds(geometry)?;
    let mapped = transform_bounds(local, transform)?;
    // The layout policy can legitimately omit a tiny extremum. Reject only
    // curvature lost by local analytic arithmetic and recovered by cancellation.
    let local_actual = analytic_bounds(geometry, CurveTransform::default())?;
    if (local_actual.width == 0.0 && actual.width > 0.0)
        || (local_actual.height == 0.0 && actual.height > 0.0)
    {
        return Err(CurveError::Arithmetic);
    }
    if geometry
        .segments
        .iter()
        .any(|s| matches!(s, CurveSegment::Arc { .. }))
    {
        let left = mapped.x.min(actual.x);
        let top = mapped.y.min(actual.y);
        let right = (mapped.x + mapped.width).max(actual.x + actual.width);
        let bottom = (mapped.y + mapped.height).max(actual.y + actual.height);
        if ![left, top, right, bottom, right - left, bottom - top]
            .into_iter()
            .all(f64::is_finite)
        {
            return Err(CurveError::Arithmetic);
        }
        return Ok(CurveBounds {
            x: left,
            y: top,
            width: right - left,
            height: bottom - top,
        });
    }
    Ok(mapped)
}
pub fn world_layout_polyline(
    geometry: &CurveGeometry,
    transform: CurveTransform,
) -> Result<Vec<Point>, CurveError> {
    world_layout_bounds(geometry, transform)?;
    layout_polyline(geometry)?
        .into_iter()
        .map(|p| transform.apply(p))
        .collect()
}
fn evaluate(controls: &[Point], t: f64) -> Result<Point, CurveError> {
    let mut row = Controls::new(controls).points;
    for len in (1..controls.len()).rev() {
        for i in 0..len {
            row[i] = finite(Point {
                x: (1.0 - t) * row[i].x + t * row[i + 1].x,
                y: (1.0 - t) * row[i].y + t * row[i + 1].y,
            })?;
        }
    }
    controls
        .first()
        .map(|_| row[0])
        .ok_or(CurveError::InvalidGeometry)
}
fn derivative_roots(values: &[f64]) -> Result<impl Iterator<Item = f64>, CurveError> {
    let mut roots = [None; 2];
    let mut push = |t: f64| {
        let slot = if roots[0].is_none() { 0 } else { 1 };
        roots[slot] = Some(t);
    };
    if values.len() == 3 {
        let a = values[0] - values[1];
        let b = (values[0] - values[1]) + (values[2] - values[1]);
        if ![a, b].into_iter().all(f64::is_finite) {
            return Err(CurveError::Arithmetic);
        }
        if b != 0.0 {
            push(a / b);
        }
    } else if values.len() == 4 {
        let d0 = values[1] - values[0];
        let d1 = values[2] - values[1];
        let d2 = values[3] - values[2];
        let a = (d2 - d1) - (d1 - d0);
        let b = 2.0 * (d1 - d0);
        let c = d0;
        if ![a, b, c].into_iter().all(f64::is_finite) {
            return Err(CurveError::Arithmetic);
        }
        let scale = a.abs().max(b.abs()).max(c.abs());
        let (a, b, c) = (a / scale, b / scale, c / scale);
        if scale == 0.0 {
            // A constant coordinate has no extremum.
        } else if a == 0.0 {
            if b != 0.0 {
                push(-c / b);
            }
        } else {
            let discriminant = b * b - 4.0 * a * c;
            if discriminant >= 0.0 {
                let q = -0.5 * (b + discriminant.sqrt().copysign(b));
                if q == 0.0 {
                    push(-b / (2.0 * a));
                } else {
                    push(q / a);
                    push(c / q);
                }
            }
        }
    }
    Ok(roots
        .into_iter()
        .flatten()
        .filter(|t| t.is_finite() && *t > 0.0 && *t < 1.0))
}
pub fn analytic_bounds(
    geometry: &CurveGeometry,
    transform: CurveTransform,
) -> Result<CurveBounds, CurveError> {
    geometry.validate()?;
    analytic_bounds_contour(geometry, transform)
}
pub fn analytic_bounds_contour(
    geometry: &CurveGeometry,
    transform: CurveTransform,
) -> Result<CurveBounds, CurveError> {
    contour_bounds(geometry.start, geometry.segments.iter().cloned(), transform)
}
pub(crate) fn contour_bounds(
    start: Point,
    segments: impl Iterator<Item = CurveSegment>,
    transform: CurveTransform,
) -> Result<CurveBounds, CurveError> {
    transform.validate()?;
    // Evaluate the represented world controls, as processing does. Evaluating a
    // local extremum before a cancelling translation can discard its curvature.
    let mut candidates = Extent::new(MAX_LAYOUT_POINTS);
    candidates.push(transform.apply(start)?)?;
    let mut from = start;
    for segment in segments {
        let segment = &segment;
        if matches!(segment, CurveSegment::Arc { .. }) {
            let bounds = arc_bounds(segment, from, transform)?;
            for p in [
                Point {
                    x: bounds.x,
                    y: bounds.y,
                },
                Point {
                    x: bounds.x + bounds.width,
                    y: bounds.y + bounds.height,
                },
            ] {
                candidates.push(p)?;
            }
            from = segment.to();
            continue;
        }
        let mut controls = segment.controls(from);
        for p in &mut controls.points[..controls.len] {
            *p = transform.apply(*p)?;
        }
        let controls = controls.as_slice();
        candidates.push(transform.apply(segment.to())?)?;
        for axis in 0..2 {
            let mut values = [0.0; 4];
            for (value, p) in values.iter_mut().zip(controls) {
                *value = if axis == 0 { p.x } else { p.y };
            }
            for t in derivative_roots(&values[..controls.len()])? {
                candidates.push(evaluate(controls, t)?)?;
            }
        }
        from = segment.to();
    }
    let world = candidates.bounds()?;
    if world.width == 0.0 && world.height == 0.0 {
        return Err(CurveError::InvalidGeometry);
    }
    Ok(world)
}
pub fn processing_polyline(
    geometry: &CurveGeometry,
    transform: CurveTransform,
) -> Result<CurveProcessingPolyline, CurveError> {
    geometry.validate()?;
    processing_polyline_contour(geometry, transform, CurveSamplingPolicy::Uniform256V1)
}
pub(crate) fn processing_polyline_contour(
    geometry: &CurveGeometry,
    transform: CurveTransform,
    policy: CurveSamplingPolicy,
) -> Result<CurveProcessingPolyline, CurveError> {
    let steps = |single_step_error_mm: f64| match policy {
        CurveSamplingPolicy::AdaptiveV1 => subdivisions(single_step_error_mm),
        _ => MAX_SUBDIVISIONS,
    };
    transform.validate()?;
    analytic_bounds_contour(geometry, transform)?;
    let mut points = Vec::with_capacity(geometry.segments.len() + 1);
    push(
        &mut points,
        transform.apply(geometry.start)?,
        MAX_PROCESSING_POINTS,
    )?;
    let mut from = geometry.start;
    let mut max_chord_error_mm: f64 = 0.0;
    for segment in &geometry.segments {
        if matches!(segment, CurveSegment::Arc { .. }) {
            let (center, u, v, start, sweep, to) = arc_world(segment, transform)?;
            let residual = arc_validate(segment, from)?;
            let world_residual = ((transform.scale_x.abs()
                + transform.scale_y.abs()
                + transform.skew_x.abs()
                + transform.skew_y.abs())
                * residual)
                .max(arc_residual(
                    transform.apply(from)?,
                    arc_point(center, u, v, start)?,
                ))
                .max(arc_residual(to, arc_point(center, u, v, start + sweep)?));
            let n = steps(arc_curvature_bound(u, v, sweep, 1)?);
            let bound = arc_curvature_bound(u, v, sweep, n)? + world_residual;
            if !bound.is_finite() {
                return Err(CurveError::Arithmetic);
            }
            max_chord_error_mm = max_chord_error_mm.max(bound);
            for k in 1..=n {
                let p = if k == n {
                    to
                } else {
                    arc_point(center, u, v, start + sweep * (k as f64 / n as f64))?
                };
                push(&mut points, p, MAX_PROCESSING_POINTS)?;
            }
            from = segment.to();
            continue;
        }
        let local = segment.controls(from);
        let local = local.as_slice();
        let world = local
            .iter()
            .copied()
            .map(|p| transform.apply(p))
            .collect::<Result<Vec<_>, _>>()?;
        if world.len() > 2 {
            let degree = (world.len() - 1) as f64;
            let mut max_second: f64 = 0.0;
            // Translation cancels from B''. Form local second differences then
            // apply diagonal scale, avoiding cancellation from translated controls.
            for triple in local.windows(3) {
                let x = degree
                    * (degree - 1.0)
                    * ((triple[2].x - triple[1].x) - (triple[1].x - triple[0].x));
                let y = degree
                    * (degree - 1.0)
                    * ((triple[2].y - triple[1].y) - (triple[1].y - triple[0].y));
                let world = transform.vector(Point { x, y })?;
                let norm = world.x.hypot(world.y);
                if !norm.is_finite() {
                    return Err(CurveError::Arithmetic);
                }
                max_second = max_second.max(norm);
            }
            let n = steps(max_second / 8.0);
            max_chord_error_mm = max_chord_error_mm.max(max_second / (8.0 * (n * n) as f64));
            for k in 1..=n {
                push(
                    &mut points,
                    evaluate(&world, k as f64 / n as f64)?,
                    MAX_PROCESSING_POINTS,
                )?;
            }
        } else {
            push(&mut points, world[1], MAX_PROCESSING_POINTS)?;
        }
        from = segment.to();
    }
    Ok(CurveProcessingPolyline {
        points_mm: points,
        policy,
        max_chord_error_mm,
    })
}
/// Uniform parameter steps for a segment whose chord error with one step is
/// `single_step_error_mm`. Chord error falls with the square of the step count.
fn subdivisions(single_step_error_mm: f64) -> usize {
    let steps = (single_step_error_mm / CHORD_TOLERANCE_MM).sqrt().ceil();
    if steps.is_finite() {
        (steps as usize).clamp(1, MAX_SUBDIVISIONS)
    } else {
        MAX_SUBDIVISIONS
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CanonicalSamplingRefusal {
    ResourceLimit,
    BoundUnavailable,
}

/// Native raw samples remain paired with points on the retained mathematical
/// curve. The latter are used only to measure final mapping displacement.
#[derive(Clone, Debug, PartialEq)]
pub struct NativeCanonicalPolyline {
    pub policy: CurveSamplingPolicy,
    #[cfg(test)]
    pub staged_groups: Vec<crate::native_uniform::CubicGroup>,
    pub raw_points_mm: Vec<Point>,
    pub ideal_points_mm: Vec<Point>,
    pub max_chord_error_mm: f64,
    pub max_numeric_allowance_mm: f64,
    pub max_sample_f32_rounding_mm: f64,
    pub max_source_conversion_mm: f64,
}

fn canonical_staged(
    point: Point,
) -> Result<crate::native_uniform::StagedPoint, CanonicalSamplingRefusal> {
    let (x, y) = (point.x as f32, point.y as f32);
    if !x.is_finite() || !y.is_finite() {
        return Err(CanonicalSamplingRefusal::BoundUnavailable);
    }
    Ok(crate::native_uniform::StagedPoint { x, y })
}

fn canonical_ideal_at(controls: &[Point; 4], t: f64) -> Result<Point, CanonicalSamplingRefusal> {
    let u = 1.0 - t;
    let weights = [u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t];
    let point = Point {
        x: controls[0].x * weights[0]
            + controls[1].x * weights[1]
            + controls[2].x * weights[2]
            + controls[3].x * weights[3],
        y: controls[0].y * weights[0]
            + controls[1].y * weights[1]
            + controls[2].y * weights[2]
            + controls[3].y * weights[3],
    };
    if !point.x.is_finite() || !point.y.is_finite() {
        return Err(CanonicalSamplingRefusal::BoundUnavailable);
    }
    Ok(point)
}

#[derive(Clone, Copy)]
enum CanonicalIdealPiece {
    Cubic([Point; 4]),
    Arc {
        center: Point,
        u: Point,
        v: Point,
        start: f64,
        sweep: f64,
    },
}

impl CanonicalIdealPiece {
    fn at(self, t: f64) -> Result<Point, CanonicalSamplingRefusal> {
        match self {
            Self::Cubic(controls) => canonical_ideal_at(&controls, t),
            Self::Arc {
                center,
                u,
                v,
                start,
                sweep,
            } => arc_point(center, u, v, start + sweep * t)
                .map_err(|_| CanonicalSamplingRefusal::BoundUnavailable),
        }
    }

    /// Paired-parameter interpolation remainder, not a circle radial-error
    /// estimate. It includes the actual stored cubic start and native drift.
    fn arc_conversion_bound(
        self,
        group: crate::native_uniform::CubicGroup,
    ) -> Result<f64, CanonicalSamplingRefusal> {
        const GRID: usize = 32;
        let Self::Arc {
            center,
            u,
            v,
            start,
            sweep,
        } = self
        else {
            return Err(CanonicalSamplingRefusal::BoundUnavailable);
        };
        let controls = group.controls.map(|p| Point {
            x: f64::from(p.x),
            y: f64::from(p.y),
        });
        let arc_second = sweep * sweep * (u.x.hypot(u.y) + v.x.hypot(v.y));
        let second = |a: Point, b: Point, c: Point| {
            (6.0 * ((c.x - b.x) - (b.x - a.x))).hypot(6.0 * ((c.y - b.y) - (b.y - a.y)))
        };
        let cubic_second = second(controls[0], controls[1], controls[2]).max(second(
            controls[1],
            controls[2],
            controls[3],
        ));
        let mut maximum = 0.0_f64;
        for index in 0..=GRID {
            let t = index as f64 / GRID as f64;
            let a = self.at(t)?;
            let c = canonical_ideal_at(&controls, t)?;
            let discrepancy = (a.x - c.x).hypot(a.y - c.y);
            if !discrepancy.is_finite() {
                return Err(CanonicalSamplingRefusal::BoundUnavailable);
            }
            maximum = maximum.max(discrepancy);
        }
        let scale = controls
            .iter()
            .chain([&center, &u, &v])
            .fold(1.0_f64, |n, p| n.max(p.x.abs()).max(p.y.abs()));
        let allowance = 4096.0
            * f64::EPSILON
            * (1.0 + scale * (1.0 + start.abs() + sweep.abs()) + arc_second + cubic_second);
        let bound =
            maximum + (arc_second + cubic_second) / (8.0 * (GRID * GRID) as f64) + allowance;
        if ![arc_second, cubic_second, allowance, bound]
            .into_iter()
            .all(f64::is_finite)
        {
            return Err(CanonicalSamplingRefusal::BoundUnavailable);
        }
        Ok(bound)
    }
}

/// Project canonical absolute world commands. `explicit_close` mirrors SVG Z.
pub fn canonical_native_polyline(
    geometry: &CurveGeometry,
    transform: CurveTransform,
    explicit_close: bool,
) -> Result<NativeCanonicalPolyline, CanonicalSamplingRefusal> {
    canonical_native_impl(geometry, transform, explicit_close, false)
}

/// Studio's primitive ellipse route starts leftmost and uses two half A
/// commands with both flags set, followed by a separate Z command.
pub fn canonical_native_primitive_ellipse(
    radius_x: f64,
    radius_y: f64,
    transform: CurveTransform,
) -> Result<NativeCanonicalPolyline, CanonicalSamplingRefusal> {
    if !radius_x.is_finite() || !radius_y.is_finite() || radius_x <= 0.0 || radius_y <= 0.0 {
        return Err(CanonicalSamplingRefusal::BoundUnavailable);
    }
    let start = Point {
        x: -radius_x,
        y: 0.0,
    };
    let geometry = CurveGeometry {
        start,
        segments: (0..2)
            .map(|half| CurveSegment::Arc {
                center: Point { x: 0.0, y: 0.0 },
                axis_u: Point {
                    x: radius_x,
                    y: 0.0,
                },
                axis_v: Point {
                    x: 0.0,
                    y: radius_y,
                },
                start_angle: std::f64::consts::PI * (half + 1) as f64,
                sweep_angle: std::f64::consts::PI,
                to: if half == 0 {
                    Point {
                        x: radius_x,
                        y: 0.0,
                    }
                } else {
                    start
                },
            })
            .collect(),
    };
    canonical_native_impl(&geometry, transform, true, true)
}

fn canonical_native_impl(
    geometry: &CurveGeometry,
    transform: CurveTransform,
    explicit_close: bool,
    primitive_half_flags: bool,
) -> Result<NativeCanonicalPolyline, CanonicalSamplingRefusal> {
    use crate::native_uniform::{CubicGroup, NativeUniformError};
    if geometry.segments.is_empty()
        || geometry.segments.len() + usize::from(explicit_close) > MAX_CURVE_SEGMENTS
        || transform.validate().is_err()
    {
        return Err(CanonicalSamplingRefusal::ResourceLimit);
    }
    let has_arc = geometry
        .segments
        .iter()
        .any(|s| matches!(s, CurveSegment::Arc { .. }));
    let mut segments = geometry.segments.clone();
    if explicit_close {
        segments.push(CurveSegment::Line { to: geometry.start });
    }
    let mut groups = Vec::with_capacity(segments.len());
    let mut ideal = Vec::with_capacity(segments.len());
    let mut from = geometry.start;
    let mut max_source_conversion_mm = 0.0_f64;
    let mut cursor = canonical_staged(
        transform
            .apply(from)
            .map_err(|_| CanonicalSamplingRefusal::BoundUnavailable)?,
    )?;
    let mut stored = cursor;
    for segment in &segments {
        let p = transform
            .apply(from)
            .map_err(|_| CanonicalSamplingRefusal::BoundUnavailable)?;
        let e = transform
            .apply(segment.to())
            .map_err(|_| CanonicalSamplingRefusal::BoundUnavailable)?;
        let e32 = canonical_staged(e)?;
        if let CurveSegment::Arc {
            center,
            axis_u,
            axis_v,
            start_angle,
            sweep_angle,
            ..
        } = segment
        {
            let center = transform
                .apply(*center)
                .map_err(|_| CanonicalSamplingRefusal::BoundUnavailable)?;
            let u = transform
                .vector(*axis_u)
                .map_err(|_| CanonicalSamplingRefusal::BoundUnavailable)?;
            let v = transform
                .vector(*axis_v)
                .map_err(|_| CanonicalSamplingRefusal::BoundUnavailable)?;
            let start_ideal = arc_point(center, u, v, *start_angle)
                .map_err(|_| CanonicalSamplingRefusal::BoundUnavailable)?;
            let end_ideal = arc_point(center, u, v, *start_angle + *sweep_angle)
                .map_err(|_| CanonicalSamplingRefusal::BoundUnavailable)?;
            let endpoint_residual = (p.x - start_ideal.x)
                .hypot(p.y - start_ideal.y)
                .max((e.x - end_ideal.x).hypot(e.y - end_ideal.y));
            for mut command in segment
                .world_arc_commands(from, transform)
                .map_err(|_| CanonicalSamplingRefusal::BoundUnavailable)?
            {
                if primitive_half_flags {
                    command.large_arc = true;
                }
                let token = crate::native_arc::ArcToken {
                    rx: command.rx as f32,
                    ry: command.ry as f32,
                    rotation_degrees: command.rotation_degrees as f32,
                    large_arc: command.large_arc,
                    sweep: command.sweep,
                    to: canonical_staged(command.to)?,
                };
                let expansion =
                    crate::native_arc::append_arc(cursor, stored, token).map_err(|error| {
                        match error {
                            NativeUniformError::ResourceLimit => {
                                CanonicalSamplingRefusal::ResourceLimit
                            }
                            _ => CanonicalSamplingRefusal::BoundUnavailable,
                        }
                    })?;
                let count = expansion.groups.len();
                if count == 0
                    || groups
                        .len()
                        .checked_add(count)
                        .is_none_or(|n| n > MAX_CURVE_SEGMENTS)
                {
                    return Err(CanonicalSamplingRefusal::ResourceLimit);
                }
                for (index, group) in expansion.groups.into_iter().enumerate() {
                    let source_start = command.source_start
                        + (command.source_end - command.source_start) * index as f64 / count as f64;
                    let source_sweep = (command.source_end - command.source_start) / count as f64;
                    let piece = CanonicalIdealPiece::Arc {
                        center,
                        u,
                        v,
                        start: *start_angle + *sweep_angle * source_start,
                        sweep: *sweep_angle * source_sweep,
                    };
                    let conversion = piece.arc_conversion_bound(group)? + endpoint_residual;
                    if !conversion.is_finite() {
                        return Err(CanonicalSamplingRefusal::BoundUnavailable);
                    }
                    max_source_conversion_mm = max_source_conversion_mm.max(conversion);
                    stored = group.controls[3];
                    groups.push(group);
                    ideal.push(piece);
                }
                cursor = expansion.cursor;
            }
            from = segment.to();
            continue;
        }
        let (controls, ideal_controls) = match segment {
            CurveSegment::Line { .. } => {
                let dx = (e32.x - stored.x) / 3.0_f32;
                let dy = (e32.y - stored.y) / 3.0_f32;
                let staged = [
                    stored,
                    crate::native_uniform::StagedPoint {
                        x: stored.x + dx,
                        y: stored.y + dy,
                    },
                    crate::native_uniform::StagedPoint {
                        x: e32.x - dx,
                        y: e32.y - dy,
                    },
                    e32,
                ];
                let d = Point {
                    x: (e.x - p.x) / 3.0,
                    y: (e.y - p.y) / 3.0,
                };
                let original = [
                    p,
                    Point {
                        x: p.x + d.x,
                        y: p.y + d.y,
                    },
                    Point {
                        x: e.x - d.x,
                        y: e.y - d.y,
                    },
                    e,
                ];
                (staged, original)
            }
            CurveSegment::Quadratic { control, .. } => {
                let q = transform
                    .apply(*control)
                    .map_err(|_| CanonicalSamplingRefusal::BoundUnavailable)?;
                let q32 = canonical_staged(q)?;
                let two_thirds = 2.0_f32 / 3.0_f32;
                let staged = [
                    stored,
                    crate::native_uniform::StagedPoint {
                        x: cursor.x + (q32.x - cursor.x) * two_thirds,
                        y: cursor.y + (q32.y - cursor.y) * two_thirds,
                    },
                    crate::native_uniform::StagedPoint {
                        x: e32.x + (q32.x - e32.x) * two_thirds,
                        y: e32.y + (q32.y - e32.y) * two_thirds,
                    },
                    e32,
                ];
                let fraction = 2.0 / 3.0;
                let original = [
                    p,
                    Point {
                        x: p.x + (q.x - p.x) * fraction,
                        y: p.y + (q.y - p.y) * fraction,
                    },
                    Point {
                        x: e.x + (q.x - e.x) * fraction,
                        y: e.y + (q.y - e.y) * fraction,
                    },
                    e,
                ];
                (staged, original)
            }
            CurveSegment::Cubic {
                control1, control2, ..
            } => {
                let a = transform
                    .apply(*control1)
                    .map_err(|_| CanonicalSamplingRefusal::BoundUnavailable)?;
                let b = transform
                    .apply(*control2)
                    .map_err(|_| CanonicalSamplingRefusal::BoundUnavailable)?;
                (
                    [stored, canonical_staged(a)?, canonical_staged(b)?, e32],
                    [p, a, b, e],
                )
            }
            CurveSegment::Arc { .. } => unreachable!("arc expanded before cubic projection"),
        };
        let group = CubicGroup { controls };
        let displacement = crate::native_uniform::control_conversion_displacement(
            &ideal_controls.map(|point| [point.x, point.y]),
            group,
        )
        .map_err(|_| CanonicalSamplingRefusal::BoundUnavailable)?;
        max_source_conversion_mm = max_source_conversion_mm.max(displacement);
        if groups.len() == MAX_CURVE_SEGMENTS {
            return Err(CanonicalSamplingRefusal::ResourceLimit);
        }
        groups.push(group);
        ideal.push(CanonicalIdealPiece::Cubic(ideal_controls));
        cursor = e32;
        stored = e32;
        from = segment.to();
    }
    let kernel_error = |cause| match cause {
        NativeUniformError::ResourceLimit => CanonicalSamplingRefusal::ResourceLimit,
        _ => CanonicalSamplingRefusal::BoundUnavailable,
    };
    let (raw, max_chord_error_mm, max_numeric_allowance_mm, max_sample_f32_rounding_mm, policy) =
        match crate::native_curve_selector::select(&groups) {
            Ok(crate::native_curve_selector::Selection::Uniform(_)) => {
                let sampled =
                    crate::native_uniform::sample_uniform(&groups).map_err(kernel_error)?;
                let raw = sampled
                    .raw_samples
                    .into_iter()
                    .map(|sample| (sample.point, sample.segment_index, sample.parameter()))
                    .collect::<Vec<_>>();
                (
                    raw,
                    sampled.max_chord_error_mm,
                    sampled.max_numeric_allowance_mm,
                    sampled.max_sample_f32_rounding_mm,
                    if has_arc {
                        CurveSamplingPolicy::CanonicalWorldNativeUniformV2
                    } else {
                        CurveSamplingPolicy::CanonicalWorldNativeUniformV1
                    },
                )
            }
            Ok(crate::native_curve_selector::Selection::SpacedCandidate) => {
                let sampled = crate::native_spaced::sample_spaced(&groups).map_err(kernel_error)?;
                let raw = sampled
                    .raw_samples
                    .into_iter()
                    .map(|sample| (sample.point, sample.segment_index, sample.parameter))
                    .collect::<Vec<_>>();
                (
                    raw,
                    sampled.max_chord_error_mm,
                    sampled.max_numeric_allowance_mm,
                    sampled.max_sample_f32_rounding_mm,
                    if has_arc {
                        CurveSamplingPolicy::CanonicalWorldNativeSpacedV2
                    } else {
                        CurveSamplingPolicy::CanonicalWorldNativeSpacedV1
                    },
                )
            }
            Err(crate::native_curve_selector::Unqualified::ResourceLimit) => {
                return Err(CanonicalSamplingRefusal::ResourceLimit);
            }
            Err(_) => return Err(CanonicalSamplingRefusal::BoundUnavailable),
        };
    let mut raw_points_mm = Vec::with_capacity(raw.len());
    let mut ideal_points_mm = Vec::with_capacity(raw.len());
    for (sample, segment_index, parameter) in raw {
        let point = Point {
            x: f64::from(sample.x),
            y: f64::from(sample.y),
        };
        let original = ideal[segment_index].at(parameter)?;
        raw_points_mm.push(point);
        ideal_points_mm.push(original);
    }
    let terms = [
        max_chord_error_mm,
        max_numeric_allowance_mm,
        max_sample_f32_rounding_mm,
        max_source_conversion_mm,
    ];
    if !terms.into_iter().all(f64::is_finite) {
        return Err(CanonicalSamplingRefusal::BoundUnavailable);
    }
    Ok(NativeCanonicalPolyline {
        policy,
        #[cfg(test)]
        staged_groups: groups,
        raw_points_mm,
        ideal_points_mm,
        max_chord_error_mm,
        max_numeric_allowance_mm,
        max_sample_f32_rounding_mm,
        max_source_conversion_mm,
    })
}

#[cfg(test)]
#[path = "../../../tests/native_canonical/mod.rs"]
mod native_canonical_tests;

#[cfg(test)]
mod tests {
    use super::*;
    fn p(x: f64, y: f64) -> Point {
        Point { x, y }
    }
    fn q() -> CurveGeometry {
        CurveGeometry {
            start: p(10.0, 10.0),
            segments: vec![CurveSegment::Quadratic {
                control: p(30.0, 50.0),
                to: p(50.0, 10.0),
            }],
        }
    }
    fn c() -> CurveGeometry {
        CurveGeometry {
            start: p(10.0, 60.0),
            segments: vec![CurveSegment::Cubic {
                control1: p(10.0, 20.0),
                control2: p(50.0, 20.0),
                to: p(50.0, 60.0),
            }],
        }
    }
    #[test]
    fn observed_layout_extrema_and_analytic_extrema_are_distinct() {
        assert_eq!(
            layout_bounds(&q()).unwrap(),
            CurveBounds {
                x: 10.0,
                y: 10.0,
                width: 40.0,
                height: 19.98046875
            }
        );
        assert_eq!(
            layout_bounds(&c()).unwrap(),
            CurveBounds {
                x: 10.0,
                y: 30.029296875,
                width: 40.0,
                height: 29.970703125
            }
        );
        assert_eq!(
            analytic_bounds(&q(), CurveTransform::default()).unwrap(),
            CurveBounds {
                x: 10.0,
                y: 10.0,
                width: 40.0,
                height: 20.0
            }
        );
        assert_eq!(
            analytic_bounds(&c(), CurveTransform::default()).unwrap(),
            CurveBounds {
                x: 10.0,
                y: 30.0,
                width: 40.0,
                height: 30.0
            }
        );
        assert_eq!(layout_polyline(&q()).unwrap().len(), 27);
        assert_eq!(layout_polyline(&c()).unwrap().len(), 33);
        let samples = layout_polyline(&q()).unwrap();
        assert_eq!(samples[0], q().start);
        assert_eq!(*samples.last().unwrap(), p(50.0, 10.0));
        assert!(samples.contains(&p(29.375, 29.98046875)));
        assert!(!samples.contains(&p(30.0, 30.0)));
    }
    #[test]
    fn local_sampling_stays_fixed_under_nonuniform_transform() {
        let transform = CurveTransform {
            skew_x: 0.0,
            skew_y: 0.0,
            scale_x: 2.0,
            scale_y: 0.5,
            translate_x: 110.0,
            translate_y: 120.0,
        };
        let world = world_layout_polyline(&q(), transform).unwrap();
        let local = layout_polyline(&q()).unwrap();
        assert_eq!(
            world,
            local
                .into_iter()
                .map(|p| transform.apply(p).unwrap())
                .collect::<Vec<_>>()
        );
        assert_eq!(
            world_layout_bounds(&q(), transform).unwrap(),
            CurveBounds {
                x: 130.0,
                y: 125.0,
                width: 80.0,
                height: 9.990234375
            }
        );
    }
    #[test]
    fn mixed_segments_keep_all_junctions_and_endpoints() {
        let geometry = CurveGeometry {
            start: p(0.0, 0.0),
            segments: vec![
                CurveSegment::Line { to: p(10.0, 10.0) },
                CurveSegment::Quadratic {
                    control: p(30.0, 50.0),
                    to: p(50.0, 10.0),
                },
                CurveSegment::Line { to: p(60.0, 15.0) },
            ],
        };
        for points in [
            layout_polyline(&geometry).unwrap(),
            processing_polyline(&geometry, CurveTransform::default())
                .unwrap()
                .points_mm,
        ] {
            assert_eq!(points[0], p(0.0, 0.0));
            assert_eq!(*points.last().unwrap(), p(60.0, 15.0));
            assert_eq!(
                points
                    .iter()
                    .filter(|&&p| p == Point { x: 10.0, y: 10.0 })
                    .count(),
                1
            );
            assert_eq!(
                points
                    .iter()
                    .filter(|&&p| p == Point { x: 50.0, y: 10.0 })
                    .count(),
                1
            );
        }
    }
    #[test]
    fn collinear_overshoot_is_not_reduced_to_endpoint_bounds() {
        let geometry = CurveGeometry {
            start: p(10.0, 10.0),
            segments: vec![CurveSegment::Quadratic {
                control: p(100.0, 10.0),
                to: p(20.0, 10.0),
            }],
        };
        let bounds = analytic_bounds(&geometry, CurveTransform::default()).unwrap();
        assert!(bounds.width > 40.0);
        assert_eq!(bounds.height, 0.0);
        assert!(layout_bounds(&geometry).unwrap().width > 40.0);
        assert_eq!(
            *layout_polyline(&geometry).unwrap().last().unwrap(),
            p(20.0, 10.0)
        );
    }
    #[test]
    fn analytic_cubic_bounds_enclose_independent_dense_evaluations() {
        let geometry = CurveGeometry {
            start: p(5.0, 6.0),
            segments: vec![CurveSegment::Cubic {
                control1: p(-20.0, 70.0),
                control2: p(80.0, -40.0),
                to: p(15.0, 20.0),
            }],
        };
        let bounds = analytic_bounds(&geometry, CurveTransform::default()).unwrap();
        for i in 0..=10_000 {
            let t = i as f64 / 10_000.0;
            let s = 1.0 - t;
            let x = s.powi(3) * 5.0
                + 3.0 * s * s * t * (-20.0)
                + 3.0 * s * t * t * 80.0
                + t.powi(3) * 15.0;
            let y = s.powi(3) * 6.0
                + 3.0 * s * s * t * 70.0
                + 3.0 * s * t * t * (-40.0)
                + t.powi(3) * 20.0;
            assert!(x >= bounds.x - 1e-12 && x <= bounds.x + bounds.width + 1e-12);
            assert!(y >= bounds.y - 1e-12 && y <= bounds.y + bounds.height + 1e-12);
        }
    }
    #[test]
    fn processing_uses_world_uniform_grid_and_separate_rigorous_chord_bound() {
        for (geometry, bound) in [
            (q(), 160.0 / (8.0 * 256.0 * 256.0)),
            (c(), 240.0 * 2f64.sqrt() / (8.0 * 256.0 * 256.0)),
        ] {
            let output = processing_polyline(&geometry, CurveTransform::default()).unwrap();
            assert_eq!(output.points_mm.len(), 257);
            assert_eq!(output.policy, CurveSamplingPolicy::Uniform256V1);
            assert!((output.max_chord_error_mm - bound).abs() < 1e-15);
            assert_eq!(output.points_mm[128], p(30.0, 30.0));
            assert_eq!(output.points_mm[256], geometry.segments[0].to());
        }
    }
    #[test]
    fn adaptive_processing_uses_fewest_uniform_steps_within_chord_tolerance() {
        // max ||B''|| is 160 for q() and 240√2 for c(); n = ceil(sqrt(max/8/tol)).
        for (geometry, second, steps) in [(q(), 160.0, 64), (c(), 240.0 * 2f64.sqrt(), 93)] {
            let output = processing_polyline_contour(
                &geometry,
                CurveTransform::default(),
                CurveSamplingPolicy::AdaptiveV1,
            )
            .unwrap();
            assert_eq!(output.points_mm.len(), steps + 1);
            assert_eq!(output.policy, CurveSamplingPolicy::AdaptiveV1);
            let bound = second / (8.0 * (steps * steps) as f64);
            assert!((output.max_chord_error_mm - bound).abs() < 1e-15);
            assert!(output.max_chord_error_mm <= CHORD_TOLERANCE_MM);
            assert_eq!(output.points_mm[steps], geometry.segments[0].to());
        }
    }
    #[test]
    fn bounded_sampler_accepts_closed_curve_and_rejects_overflow_and_collapsed() {
        let mut invalid = q();
        invalid.start.x = f64::NAN;
        assert!(layout_polyline(&invalid).is_err());
        let mut closed = q();
        closed.segments[0] = CurveSegment::Quadratic {
            control: p(30.0, 50.0),
            to: closed.start,
        };
        let sampled = processing_polyline(&closed, CurveTransform::default()).unwrap();
        assert_eq!(sampled.points_mm.first(), sampled.points_mm.last());
        let mut huge = q();
        huge.segments[0] = CurveSegment::Quadratic {
            control: p(2e8, 1e9),
            to: p(5e8, 10.0),
        };
        assert!(layout_polyline(&huge).is_err());
        for transform in [
            CurveTransform {
                scale_x: 0.0,
                ..CurveTransform::default()
            },
            CurveTransform {
                translate_x: f64::INFINITY,
                ..CurveTransform::default()
            },
            CurveTransform {
                translate_x: 1e30,
                ..CurveTransform::default()
            },
        ] {
            assert!(world_layout_bounds(&q(), transform).is_err());
        }
        let geometry = CurveGeometry {
            start: p(0.0, 0.0),
            segments: (1..=MAX_PROCESSING_POINTS / 256 + 1)
                .map(|i| CurveSegment::Quadratic {
                    control: p(i as f64 - 0.5, 1.0),
                    to: p(i as f64, 0.0),
                })
                .collect(),
        };
        assert_eq!(
            processing_polyline(&geometry, CurveTransform::default()),
            Err(CurveError::ResourceLimit)
        );
    }
}

#[cfg(test)]
#[path = "../../../tests/native_arc_commands/mod.rs"]
mod native_arc_commands_tests;
