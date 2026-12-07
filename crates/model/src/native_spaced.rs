//! Source-bound equal-length conversion of already staged Float32 cubics.
//!
//! Ingestion and selector policy belong to the caller. Samples retain the
//! native segment and bisection parameter even when their Float32 points
//! coincide. Bounds include all crossed joints and any omitted final tail.

use kurbo::{CubicBez, Line, ParamCurve, ParamCurveNearest, Point};

use crate::curves::{MAX_CURVE_SEGMENTS, MAX_PROCESSING_POINTS};
use crate::native_uniform::{CubicGroup, NativeUniformError, StagedPoint, is_straight};

const ORDINARY_STEP: f32 = 0.1;
const STEP_FLOOR: f32 = 0.0001;
const DERIVATIVE_LIMIT: usize = 16_000_000;
const BISECTIONS: usize = 28;
const DEPTH: usize = 12;
const REL_EPS: f64 = 1e-6;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpacedSample {
    pub point: StagedPoint,
    pub segment_index: usize,
    pub parameter: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SpacedPolyline {
    pub raw_samples: Vec<SpacedSample>,
    pub segment_lengths: Vec<f64>,
    pub prefix_lengths: Vec<f64>,
    pub straight_classified: Vec<bool>,
    pub total_length: f64,
    pub actual_step: Option<f32>,
    pub derivative_evaluations: usize,
    /// Convex-hull distance to the actual Float32 sample chord. This already
    /// includes sample Float32 rounding; it includes the omitted tail.
    pub max_chord_error_mm: f64,
    /// Engineering allowance for f64 subsegment/projection arithmetic.
    pub max_numeric_allowance_mm: f64,
    /// The chord term above includes this displacement, so it is zero here.
    pub max_sample_f32_rounding_mm: f64,
}

type Error = NativeUniformError;

fn checked(value: f64) -> Result<f64, Error> {
    if value.is_finite() {
        Ok(value)
    } else {
        Err(Error::Arithmetic)
    }
}

fn staged(value: f64) -> Result<f32, Error> {
    let out = checked(value)? as f32;
    if out.is_finite() {
        Ok(out)
    } else {
        Err(Error::Arithmetic)
    }
}

fn finite_point(p: StagedPoint) -> bool {
    p.x.is_finite() && p.y.is_finite()
}

fn speed(group: CubicGroup, t: f64, evaluations: &mut usize, cap: usize) -> Result<f64, Error> {
    if *evaluations >= cap {
        return Err(Error::ResourceLimit);
    }
    *evaluations += 1;
    let p = group.controls;
    let u = 1.0 - t;
    let c3u2 = u * 3.0 * u;
    let c6ut = u * 6.0 * t;
    let c3t2 = t * 3.0 * t;
    let dx = [p[1].x - p[0].x, p[1].y - p[0].y];
    let dy = [p[2].x - p[1].x, p[2].y - p[1].y];
    let dz = [p[3].x - p[2].x, p[3].y - p[2].y];
    if !dx.into_iter().chain(dy).chain(dz).all(f32::is_finite) {
        return Err(Error::Arithmetic);
    }
    // The retained derivative forms coefficients in f64, then rounds each
    // component once to f32. Y is evaluated before X; there is no FMA.
    let vy = staged(f64::from(dx[1]) * c3u2 + f64::from(dy[1]) * c6ut + f64::from(dz[1]) * c3t2)?;
    let vx = staged(f64::from(dx[0]) * c3u2 + f64::from(dy[0]) * c6ut + f64::from(dz[0]) * c3t2)?;
    checked((f64::from(vx) * f64::from(vx) + f64::from(vy) * f64::from(vy)).sqrt())
}

fn chord_length(group: CubicGroup) -> Result<f64, Error> {
    let p = group.controls;
    let dx = p[3].x - p[0].x;
    let dy = p[3].y - p[0].y;
    if !dx.is_finite() || !dy.is_finite() {
        return Err(Error::Arithmetic);
    }
    checked((f64::from(dy) * f64::from(dy) + f64::from(dx) * f64::from(dx)).sqrt())
}

#[allow(clippy::too_many_arguments)]
fn simpson(
    group: CubicGroup,
    lo: f64,
    hi: f64,
    slo: f64,
    shi: f64,
    smid: f64,
    allowed: f64,
    depth: usize,
    evaluations: &mut usize,
    cap: usize,
) -> Result<f64, Error> {
    let mid = (lo + hi) * 0.5;
    let q1 = (mid + lo) * 0.5;
    let q3 = (mid + hi) * 0.5;
    let f1 = speed(group, q1, evaluations, cap)?;
    let f3 = speed(group, q3, evaluations, cap)?;
    let right = ((f3 * 4.0 + smid + shi) * (hi - mid)) / 6.0;
    let left = ((f1 * 4.0 + slo + smid) * (mid - lo)) / 6.0;
    let refined = right + left;
    let whole = ((smid * 4.0 + slo + shi) * (hi - lo)) / 6.0;
    let delta = checked(refined - whole)?;
    if depth > 0 && allowed * 15.0 < delta.abs() {
        let half = allowed * 0.5;
        let first = simpson(
            group,
            lo,
            mid,
            slo,
            smid,
            f1,
            half,
            depth - 1,
            evaluations,
            cap,
        )?;
        let second = simpson(
            group,
            mid,
            hi,
            smid,
            shi,
            f3,
            half,
            depth - 1,
            evaluations,
            cap,
        )?;
        checked(second + first)
    } else {
        checked(delta / 15.0 + refined)
    }
}

fn partial_length(
    group: CubicGroup,
    a: f64,
    b: f64,
    evaluations: &mut usize,
    cap: usize,
) -> Result<f64, Error> {
    if !(a.is_finite() && b.is_finite() && 0.0 <= a && a <= b && b <= 1.0) {
        return Err(Error::Arithmetic);
    }
    let fa = speed(group, a, evaluations, cap)?;
    let fb = speed(group, b, evaluations, cap)?;
    let mid = (a + b) * 0.5;
    let fm = speed(group, mid, evaluations, cap)?;
    let allowed = (chord_length(group)? * REL_EPS).max(REL_EPS);
    let length = simpson(group, a, b, fa, fb, fm, allowed, DEPTH, evaluations, cap)?;
    if length < 0.0 {
        return Err(Error::Arithmetic);
    }
    Ok(length)
}

fn evaluate(group: CubicGroup, t: f64) -> Result<StagedPoint, Error> {
    let p = group.controls;
    let u = 1.0 - t;
    let w0 = u * u * u;
    let w1 = u * 3.0 * u * t;
    let w2 = u * 3.0 * t * t;
    let w3 = t * t * t;
    let axis = |coord: fn(StagedPoint) -> f32| {
        f64::from(coord(p[0])) * w0
            + f64::from(coord(p[1])) * w1
            + f64::from(coord(p[2])) * w2
            + f64::from(coord(p[3])) * w3
    };
    Ok(StagedPoint {
        x: staged(axis(|q| q.x))?,
        y: staged(axis(|q| q.y))?,
    })
}

fn location_valid(sample: SpacedSample, groups: &[CubicGroup]) -> bool {
    sample.segment_index < groups.len()
        && sample.parameter.is_finite()
        && (0.0..=1.0).contains(&sample.parameter)
        && finite_point(sample.point)
}

fn before_or_equal(a: SpacedSample, b: SpacedSample) -> bool {
    a.segment_index < b.segment_index
        || (a.segment_index == b.segment_index && a.parameter <= b.parameter)
}

fn as_point(p: StagedPoint) -> Point {
    Point::new(f64::from(p.x), f64::from(p.y))
}

fn cubic(group: CubicGroup) -> CubicBez {
    let p = group.controls;
    CubicBez::new(
        as_point(p[0]),
        as_point(p[1]),
        as_point(p[2]),
        as_point(p[3]),
    )
}

fn piece_distance(group: CubicGroup, from: f64, to: f64, chord: Line) -> Result<f64, Error> {
    if !(0.0 <= from && from <= to && to <= 1.0) {
        return Err(Error::Arithmetic);
    }
    if from == to {
        let point = cubic(group).eval(from);
        return checked(chord.nearest(point, 0.0).distance_sq.sqrt());
    }
    let part = if from == 0.0 && to == 1.0 {
        cubic(group)
    } else {
        cubic(group).subsegment(from..to)
    };
    let mut maximum = 0.0_f64;
    for control in [part.p0, part.p1, part.p2, part.p3] {
        if !control.x.is_finite() || !control.y.is_finite() {
            return Err(Error::Arithmetic);
        }
        let distance_sq = checked(chord.nearest(control, 0.0).distance_sq)?;
        if distance_sq < 0.0 {
            return Err(Error::Arithmetic);
        }
        maximum = maximum.max(checked(distance_sq.sqrt())?);
    }
    Ok(maximum)
}

fn interval_bound(
    groups: &[CubicGroup],
    from: SpacedSample,
    to: SpacedSample,
    chord: Line,
) -> Result<f64, Error> {
    if !location_valid(from, groups) || !location_valid(to, groups) || !before_or_equal(from, to) {
        return Err(Error::Arithmetic);
    }
    let mut maximum = 0.0_f64;
    for (offset, group) in groups[from.segment_index..=to.segment_index]
        .iter()
        .enumerate()
    {
        let index = from.segment_index + offset;
        let start = if index == from.segment_index {
            from.parameter
        } else {
            0.0
        };
        let end = if index == to.segment_index {
            to.parameter
        } else {
            1.0
        };
        maximum = maximum.max(piece_distance(*group, start, end, chord)?);
    }
    Ok(maximum)
}

fn bound(groups: &[CubicGroup], samples: &[SpacedSample]) -> Result<(f64, f64), Error> {
    let first = *samples.first().ok_or(Error::Arithmetic)?;
    if first.segment_index != 0 || first.parameter != 0.0 || first.point != groups[0].controls[0] {
        return Err(Error::Arithmetic);
    }
    let mut maximum = 0.0_f64;
    let mut scale = 1.0_f64;
    for group in groups {
        for p in group.controls {
            scale = scale.max(f64::from(p.x).abs()).max(f64::from(p.y).abs());
        }
    }
    for sample in samples {
        scale = scale
            .max(f64::from(sample.point.x).abs())
            .max(f64::from(sample.point.y).abs());
    }
    for pair in samples.windows(2) {
        maximum = maximum.max(interval_bound(
            groups,
            pair[0],
            pair[1],
            Line::new(as_point(pair[0].point), as_point(pair[1].point)),
        )?);
    }
    let last = *samples.last().ok_or(Error::Arithmetic)?;
    let end = SpacedSample {
        point: groups.last().ok_or(Error::Arithmetic)?.controls[3],
        segment_index: groups.len() - 1,
        parameter: 1.0,
    };
    maximum = maximum.max(interval_bound(
        groups,
        last,
        end,
        Line::new(as_point(last.point), as_point(last.point)),
    )?);
    // This is an engineering allowance, not formal directed rounding. The
    // convex-hull term already contains Float32 sample displacement.
    let allowance = checked(4096.0 * f64::EPSILON * (1.0 + scale))?;
    Ok((checked(maximum)?, allowance))
}

fn sample_with_limits(
    groups: &[CubicGroup],
    step: f32,
    derivative_cap: usize,
    output_cap: usize,
) -> Result<SpacedPolyline, Error> {
    if groups.is_empty() {
        return Err(Error::Empty);
    }
    if groups.len() > MAX_CURVE_SEGMENTS || output_cap == 0 {
        return Err(Error::ResourceLimit);
    }
    if !step.is_finite() || step <= 0.0 {
        return Err(Error::Arithmetic);
    }
    for (index, group) in groups.iter().enumerate() {
        if !group.controls.into_iter().all(finite_point) {
            return Err(Error::NonFinite);
        }
        if index > 0 && group.controls[0] != groups[index - 1].controls[3] {
            return Err(Error::NonContiguous);
        }
    }
    let mut evaluations = 0usize;
    let mut segment_lengths = Vec::with_capacity(groups.len());
    let mut prefix_lengths = Vec::with_capacity(groups.len() + 1);
    let mut straight_classified = Vec::with_capacity(groups.len());
    prefix_lengths.push(0.0);
    let mut total = 0.0;
    for &group in groups {
        let straight = is_straight(group)?;
        let length = if straight {
            chord_length(group)?
        } else {
            partial_length(group, 0.0, 1.0, &mut evaluations, derivative_cap)?
        };
        if length < 0.0 {
            return Err(Error::Arithmetic);
        }
        total = checked(total + length)?;
        segment_lengths.push(length);
        prefix_lengths.push(total);
        straight_classified.push(straight);
    }
    let mut raw_samples = vec![SpacedSample {
        point: groups[0].controls[0],
        segment_index: 0,
        parameter: 0.0,
    }];
    let mut actual_step = None;
    if total > 0.0 {
        let actual = step.max(STEP_FLOOR);
        if !actual.is_finite() || actual <= 0.0 {
            return Err(Error::Arithmetic);
        }
        actual_step = Some(actual);
        let mut distance = f64::from(actual);
        let mut index = 0usize;
        while distance < total {
            if raw_samples.len() >= output_cap {
                return Err(Error::ResourceLimit);
            }
            while index + 1 < groups.len() && distance > prefix_lengths[index + 1] {
                index += 1;
            }
            let offset = checked(distance - prefix_lengths[index])?;
            let t = if offset <= 0.0 {
                0.0
            } else if offset >= segment_lengths[index] {
                1.0
            } else {
                let (mut lo, mut hi) = (0.0, 1.0);
                for _ in 0..BISECTIONS {
                    let mid = (hi + lo) * 0.5;
                    if partial_length(groups[index], 0.0, mid, &mut evaluations, derivative_cap)?
                        < offset
                    {
                        lo = mid;
                    } else {
                        hi = mid;
                    }
                }
                (hi + lo) * 0.5
            };
            if !t.is_finite() || !(0.0..=1.0).contains(&t) {
                return Err(Error::Arithmetic);
            }
            raw_samples.push(SpacedSample {
                point: evaluate(groups[index], t)?,
                segment_index: index,
                parameter: t,
            });
            let next = checked(distance + f64::from(actual))?;
            if next <= distance {
                return Err(Error::Arithmetic);
            }
            distance = next;
        }
        let end = groups.last().ok_or(Error::Arithmetic)?.controls[3];
        let last = raw_samples.last().ok_or(Error::Arithmetic)?.point;
        let dx = last.x - end.x;
        let dy = last.y - end.y;
        if !dx.is_finite() || !dy.is_finite() {
            return Err(Error::Arithmetic);
        }
        if dx.abs() > STEP_FLOOR || dy.abs() > STEP_FLOOR {
            if raw_samples.len() >= output_cap {
                return Err(Error::ResourceLimit);
            }
            raw_samples.push(SpacedSample {
                point: end,
                segment_index: groups.len() - 1,
                parameter: 1.0,
            });
        }
    }
    let (max_chord_error_mm, max_numeric_allowance_mm) = bound(groups, &raw_samples)?;
    Ok(SpacedPolyline {
        raw_samples,
        segment_lengths,
        prefix_lengths,
        straight_classified,
        total_length: total,
        actual_step,
        derivative_evaluations: evaluations,
        max_chord_error_mm,
        max_numeric_allowance_mm,
        max_sample_f32_rounding_mm: 0.0,
    })
}

/// Sample a qualified contour at the ordinary native spacing of `0.1_f32`.
pub fn sample_spaced(groups: &[CubicGroup]) -> Result<SpacedPolyline, NativeUniformError> {
    sample_with_limits(
        groups,
        ORDINARY_STEP,
        DERIVATIVE_LIMIT,
        MAX_PROCESSING_POINTS,
    )
}

#[cfg(test)]
#[path = "../../../tests/native_spaced/mod.rs"]
mod tests;
