//! Source-bound ordinary uniform conversion of already staged Float32 cubics.
//!
//! This kernel has no SVG ingestion or selector policy. Callers must qualify
//! those independently before using it in ordinary preparation.

use crate::curves::{MAX_CURVE_SEGMENTS, MAX_DOCUMENT_LAYOUT_POINTS, MAX_PROCESSING_POINTS};

const COUNT: usize = 256;
const STRAIGHT_TOLERANCE: f32 = 0.00101_f32;
const SUPPRESSION_THRESHOLD: f32 = 0.1_f32;
const MAX_CANDIDATE_EVALUATIONS: usize = MAX_DOCUMENT_LAYOUT_POINTS;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StagedPoint {
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CubicGroup {
    pub controls: [StagedPoint; 4],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SampleKind {
    Initial,
    StraightEndpoint,
    CurvedSample,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RawSample {
    pub point: StagedPoint,
    pub segment_index: usize,
    pub parameter_index: u16,
    pub kind: SampleKind,
}

impl RawSample {
    pub fn parameter(&self) -> f64 {
        f64::from(self.parameter_index) / COUNT as f64
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SegmentApproximation {
    pub straight_classified: bool,
    pub candidate_evaluations: usize,
    pub retained_samples: usize,
    pub max_retained_parameter_gap: f64,
    /// Conservative second-derivative interpolation bound for the actual
    /// retained intervals, excluding sample Float32 rounding.
    pub max_chord_error_mm: f64,
    /// Finite engineering allowance for bound arithmetic, reported separately.
    pub numeric_allowance_mm: f64,
    /// Measured discrepancy between the f64 Bernstein evaluation and its
    /// Float32 emitted sample. Staged controls are treated as exact inputs.
    pub max_sample_f32_rounding_mm: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct UniformPolyline {
    pub raw_samples: Vec<RawSample>,
    pub segments: Vec<SegmentApproximation>,
    pub candidate_evaluations: usize,
    pub max_chord_error_mm: f64,
    pub max_numeric_allowance_mm: f64,
    pub max_sample_f32_rounding_mm: f64,
    /// Input-control conversion, output mapping/decimal rounding and closure
    /// seam replacement remain separate adapter responsibilities.
    pub input_control_conversion_error_mm: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NativeUniformError {
    Empty,
    NonFinite,
    NonContiguous,
    ResourceLimit,
    Arithmetic,
}

fn finite(point: StagedPoint) -> bool {
    point.x.is_finite() && point.y.is_finite()
}

fn magnitude(value: f32) -> f32 {
    f32::from_bits(value.to_bits() & 0x7fff_ffff)
}

fn exceeds_suppression(
    anchor: StagedPoint,
    sample: StagedPoint,
) -> Result<bool, NativeUniformError> {
    let dx = anchor.x - sample.x;
    let dy = anchor.y - sample.y;
    if !dx.is_finite() || !dy.is_finite() {
        return Err(NativeUniformError::Arithmetic);
    }
    Ok(magnitude(dx) > SUPPRESSION_THRESHOLD || magnitude(dy) > SUPPRESSION_THRESHOLD)
}

fn checked_f32(value: f64) -> Result<f32, NativeUniformError> {
    let staged = value as f32;
    if !value.is_finite() || !staged.is_finite() {
        return Err(NativeUniformError::Arithmetic);
    }
    Ok(staged)
}

/// Retained 18017ccb0 dominant-axis projection and strict comparisons.
/// Every operation before each comparison remains Float32.
pub fn is_straight(group: CubicGroup) -> Result<bool, NativeUniformError> {
    let [p0, p1, p2, p3] = group.controls;
    if !group.controls.into_iter().all(finite) {
        return Err(NativeUniformError::NonFinite);
    }
    let dx = p3.x - p0.x;
    let dy = p3.y - p0.y;
    if !dx.is_finite() || !dy.is_finite() {
        return Err(NativeUniformError::Arithmetic);
    }
    let adx = magnitude(dx);
    let ady = magnitude(dy);
    if !(STRAIGHT_TOLERANCE <= adx || STRAIGHT_TOLERANCE <= ady) {
        return Ok(false);
    }
    let first_departure = if adx <= ady {
        let first_projection = ((p1.y - p0.y) * dx) / dy + p0.x;
        p1.x - first_projection
    } else {
        let first_projection = ((p1.x - p0.x) * dy) / dx + p0.y;
        p1.y - first_projection
    };
    if !first_departure.is_finite() {
        return Err(NativeUniformError::Arithmetic);
    }
    if STRAIGHT_TOLERANCE <= magnitude(first_departure) {
        return Ok(false);
    }
    let second_departure = if adx <= ady {
        let second_projection = ((p2.y - p0.y) * dx) / dy + p0.x;
        p2.x - second_projection
    } else {
        let second_projection = ((p2.x - p0.x) * dy) / dx + p0.y;
        p2.y - second_projection
    };
    if !second_departure.is_finite() {
        return Err(NativeUniformError::Arithmetic);
    }
    Ok(magnitude(second_departure) < STRAIGHT_TOLERANCE)
}

fn evaluate(group: CubicGroup, i: usize) -> Result<(StagedPoint, f64), NativeUniformError> {
    let t = i as f64 / COUNT as f64;
    let u = 1.0_f64 - t;
    let t3 = t * t * t;
    let u3 = u * u * u;
    let w2 = u * 3.0 * t * t;
    let w1 = u * 3.0 * u * t;
    let p = group.controls;
    let x = f64::from(p[1].x) * w1
        + f64::from(p[0].x) * u3
        + f64::from(p[2].x) * w2
        + f64::from(p[3].x) * t3;
    let y = f64::from(p[1].y) * w1
        + f64::from(p[0].y) * u3
        + f64::from(p[2].y) * w2
        + f64::from(p[3].y) * t3;
    let point = StagedPoint {
        x: checked_f32(x)?,
        y: checked_f32(y)?,
    };
    let rounding = (x - f64::from(point.x)).hypot(y - f64::from(point.y));
    if !rounding.is_finite() {
        return Err(NativeUniformError::Arithmetic);
    }
    Ok((point, rounding))
}

fn segment_curvature(group: CubicGroup) -> Result<(f64, f64), NativeUniformError> {
    let p = group.controls;
    let second = |a: f32, b: f32, c: f32| -> f64 {
        6.0 * ((f64::from(c) - f64::from(b)) - (f64::from(b) - f64::from(a)))
    };
    let a = second(p[0].x, p[1].x, p[2].x).hypot(second(p[0].y, p[1].y, p[2].y));
    let b = second(p[1].x, p[2].x, p[3].x).hypot(second(p[1].y, p[2].y, p[3].y));
    let maximum = a.max(b);
    let scale = p.iter().fold(1.0_f64, |v, q| {
        v.max(f64::from(q.x).abs()).max(f64::from(q.y).abs())
    });
    // This margin covers the few f64 differences, products and hypot used in
    // the bound. It is separate from measured Float32 sample conversion.
    let allowance = 4096.0 * f64::EPSILON * (scale + maximum + 1.0);
    if !maximum.is_finite() || !allowance.is_finite() {
        return Err(NativeUniformError::Arithmetic);
    }
    Ok((maximum, allowance))
}

fn segment_bound(
    group: CubicGroup,
    straight: bool,
    accepted_indices: &[usize],
    evaluations: usize,
    max_rounding: f64,
) -> Result<SegmentApproximation, NativeUniformError> {
    let (curvature, allowance) = segment_curvature(group)?;
    let mut previous = 0usize;
    let mut max_gap = 0usize;
    for &index in accepted_indices {
        max_gap = max_gap.max(index - previous);
        previous = index;
    }
    if previous != COUNT {
        return Err(NativeUniformError::Arithmetic);
    }
    let gap = if straight {
        1.0
    } else {
        max_gap as f64 / COUNT as f64
    };
    let bound = curvature * gap * gap / 8.0;
    if !bound.is_finite() || !gap.is_finite() {
        return Err(NativeUniformError::Arithmetic);
    }
    Ok(SegmentApproximation {
        straight_classified: straight,
        candidate_evaluations: evaluations,
        retained_samples: accepted_indices.len(),
        max_retained_parameter_gap: gap,
        max_chord_error_mm: bound,
        numeric_allowance_mm: allowance,
        max_sample_f32_rounding_mm: max_rounding,
    })
}

/// Convert qualified staged groups with native raw retention semantics.
/// Validation and work accounting finish before output allocation.
pub fn sample_uniform(groups: &[CubicGroup]) -> Result<UniformPolyline, NativeUniformError> {
    if groups.is_empty() {
        return Err(NativeUniformError::Empty);
    }
    if groups.len() > MAX_CURVE_SEGMENTS {
        return Err(NativeUniformError::ResourceLimit);
    }
    let mut straight = Vec::with_capacity(groups.len());
    let mut evaluations = 0usize;
    for (index, &group) in groups.iter().enumerate() {
        if index > 0 && group.controls[0] != groups[index - 1].controls[3] {
            return Err(NativeUniformError::NonContiguous);
        }
        let classified = is_straight(group)?;
        evaluations = evaluations
            .checked_add(if classified { 0 } else { COUNT + 1 })
            .filter(|count| *count <= MAX_CANDIDATE_EVALUATIONS)
            .ok_or(NativeUniformError::ResourceLimit)?;
        straight.push(classified);
    }
    let reserve = groups
        .len()
        .checked_mul(COUNT + 1)
        .and_then(|n| n.checked_add(1))
        .ok_or(NativeUniformError::ResourceLimit)?
        .min(MAX_PROCESSING_POINTS);
    let mut raw = Vec::with_capacity(reserve);
    raw.push(RawSample {
        point: groups[0].controls[0],
        segment_index: 0,
        parameter_index: 0,
        kind: SampleKind::Initial,
    });
    let mut anchor = groups[0].controls[0];
    let mut segments = Vec::with_capacity(groups.len());
    for (segment_index, (&group, &classified)) in groups.iter().zip(&straight).enumerate() {
        let mut accepted = Vec::with_capacity(if classified { 1 } else { COUNT + 1 });
        let mut max_rounding = 0.0_f64;
        if classified {
            if raw.len() == MAX_PROCESSING_POINTS {
                return Err(NativeUniformError::ResourceLimit);
            }
            raw.push(RawSample {
                point: group.controls[3],
                segment_index,
                parameter_index: COUNT as u16,
                kind: SampleKind::StraightEndpoint,
            });
            accepted.push(COUNT);
            // Source quirk: straight append does not update `anchor`.
        } else {
            for i in 0..=COUNT {
                let (point, rounding) = evaluate(group, i)?;
                if i == COUNT || exceeds_suppression(anchor, point)? {
                    if raw.len() == MAX_PROCESSING_POINTS {
                        return Err(NativeUniformError::ResourceLimit);
                    }
                    raw.push(RawSample {
                        point,
                        segment_index,
                        parameter_index: i as u16,
                        kind: SampleKind::CurvedSample,
                    });
                    accepted.push(i);
                    anchor = point;
                    max_rounding = max_rounding.max(rounding);
                }
            }
        }
        segments.push(segment_bound(
            group,
            classified,
            &accepted,
            if classified { 0 } else { COUNT + 1 },
            max_rounding,
        )?);
    }
    let max_chord_error_mm = segments
        .iter()
        .map(|s| s.max_chord_error_mm)
        .fold(0.0_f64, f64::max);
    let max_numeric_allowance_mm = segments
        .iter()
        .map(|s| s.numeric_allowance_mm)
        .fold(0.0_f64, f64::max);
    let max_sample_f32_rounding_mm = segments
        .iter()
        .map(|s| s.max_sample_f32_rounding_mm)
        .fold(0.0_f64, f64::max);
    Ok(UniformPolyline {
        raw_samples: raw,
        segments,
        candidate_evaluations: evaluations,
        max_chord_error_mm,
        max_numeric_allowance_mm,
        max_sample_f32_rounding_mm,
        input_control_conversion_error_mm: None,
    })
}

/// Convex-hull bound for known pre-staging controls. This is separate from the
/// kernel's staged-cubic interpolation and Float32 evaluation terms.
pub fn control_conversion_displacement(
    original: &[[f64; 2]; 4],
    staged: CubicGroup,
) -> Result<f64, NativeUniformError> {
    let mut maximum = 0.0_f64;
    for (source, point) in original.iter().zip(staged.controls) {
        if !source[0].is_finite() || !source[1].is_finite() || !finite(point) {
            return Err(NativeUniformError::NonFinite);
        }
        maximum =
            maximum.max((source[0] - f64::from(point.x)).hypot(source[1] - f64::from(point.y)));
    }
    if !maximum.is_finite() {
        return Err(NativeUniformError::Arithmetic);
    }
    Ok(maximum)
}

#[cfg(test)]
#[path = "../../../tests/native_uniform/mod.rs"]
mod tests;
