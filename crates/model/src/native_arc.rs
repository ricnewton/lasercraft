//! Float32 expansion of one already-qualified, absolute SVG A command.
//!
//! Arithmetic follows the retained 1800cf5f0 helper. Platform Float32
//! sin/cos/acos results still need original-result qualification at tight
//! thresholds. SVG parsing, world-A construction, source bounds and selector
//! policy belong to the caller.

use crate::curves::MAX_NATIVE_SEGMENTS;
use crate::native_uniform::{CubicGroup, NativeUniformError, StagedPoint};

const ONE: f32 = 1.0;
const HALF: f32 = 0.5;
const DEGENERATE: f32 = 1.0e-6;
const SMALL_ANGLE: f32 = 0.001;
const FOUR_THIRDS: f32 = 1.333_333_4;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ArcToken {
    pub rx: f32,
    pub ry: f32,
    pub rotation_degrees: f32,
    pub large_arc: bool,
    pub sweep: bool,
    pub to: StagedPoint,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ArcExpansion {
    pub groups: Vec<CubicGroup>,
    /// Native parser current point: the parsed A endpoint, which may differ
    /// from the final cubic's computed and stored endpoint.
    pub cursor: StagedPoint,
}

fn valid_point(p: StagedPoint) -> bool {
    p.x.is_finite() && p.y.is_finite()
}

fn finite(values: &[f32]) -> Result<(), NativeUniformError> {
    if values.iter().all(|value| value.is_finite()) {
        Ok(())
    } else {
        Err(NativeUniformError::Arithmetic)
    }
}

fn signed_acos(u: StagedPoint, v: StagedPoint) -> Result<f32, NativeUniformError> {
    // 1800d1f80: separately rounded squared norms and normalized dot,
    // clamp to [-1,1], acos, then cross-product sign. No atan2 substitute.
    let nu = (u.x * u.x + u.y * u.y).sqrt();
    let nv = (v.x * v.x + v.y * v.y).sqrt();
    finite(&[nu, nv])?;
    if nu == 0.0 || nv == 0.0 {
        return Err(NativeUniformError::Arithmetic);
    }
    let normalized = (u.x * v.x + u.y * v.y) / (nu * nv);
    finite(&[normalized])?;
    let clamped = normalized.clamp(-ONE, ONE);
    let angle = clamped.acos();
    let cross_left = u.y * v.x;
    let cross_right = u.x * v.y;
    finite(&[angle, cross_left, cross_right])?;
    Ok(if cross_left <= cross_right {
        angle
    } else {
        -angle
    })
}

fn line_from_stored(
    stored_start: StagedPoint,
    to: StagedPoint,
) -> Result<ArcExpansion, NativeUniformError> {
    // 1800cb310 reads its prior point from the actual path buffer, not the
    // parser's current-point fields.
    let third_x = (to.x - stored_start.x) / 3.0_f32;
    let third_y = (to.y - stored_start.y) / 3.0_f32;
    let c1 = StagedPoint {
        x: stored_start.x + third_x,
        y: stored_start.y + third_y,
    };
    let c2 = StagedPoint {
        x: to.x - third_x,
        y: to.y - third_y,
    };
    if ![stored_start, c1, c2, to].into_iter().all(valid_point) {
        return Err(NativeUniformError::Arithmetic);
    }
    Ok(ArcExpansion {
        groups: vec![CubicGroup {
            controls: [stored_start, c1, c2, to],
        }],
        cursor: to,
    })
}

fn ellipse_point_and_tangent(
    center: StagedPoint,
    rx: f32,
    ry: f32,
    cos_phi: f32,
    sin_phi: f32,
    angle: f32,
    k: f32,
) -> Result<(StagedPoint, StagedPoint), NativeUniformError> {
    // 1800cfb16–cfbc5. Keep separate Float32 products and source additions.
    let cos_angle = angle.cos();
    let sin_angle = angle.sin();
    let x = ((sin_angle * ry) * -sin_phi + (cos_angle * rx) * cos_phi) + center.x;
    let y = ((sin_angle * ry) * cos_phi + (cos_angle * rx) * sin_phi) + center.y;
    let tx = ((cos_angle * ry) * k) * -sin_phi + ((-sin_angle * rx) * k) * cos_phi;
    let ty = ((-sin_angle * rx) * k) * sin_phi + ((cos_angle * ry) * k) * cos_phi;
    finite(&[cos_angle, sin_angle, x, y, tx, ty])?;
    Ok((StagedPoint { x, y }, StagedPoint { x: tx, y: ty }))
}

/// Expand a source-qualified, absolute A token into contiguous staged cubics.
///
/// `cursor` is the parser's prior command endpoint. `stored_start` is the
/// actual last buffered point; these can differ after an earlier A command.
/// Failure is atomic: no group is returned on any guard or arithmetic error.
pub(crate) fn append_arc(
    cursor: StagedPoint,
    stored_start: StagedPoint,
    token: ArcToken,
) -> Result<ArcExpansion, NativeUniformError> {
    if !valid_point(cursor)
        || !valid_point(stored_start)
        || !valid_point(token.to)
        || !token.rx.is_finite()
        || !token.ry.is_finite()
        || !token.rotation_degrees.is_finite()
    {
        return Err(NativeUniformError::NonFinite);
    }
    let rx = token.rx.abs();
    let ry = token.ry.abs();
    let phi = (token.rotation_degrees / 180.0_f32) * std::f32::consts::PI;
    let dx = cursor.x - token.to.x;
    let dy = cursor.y - token.to.y;
    let distance = (dy * dy + dx * dx).sqrt();
    finite(&[rx, ry, phi, dx, dy, distance])?;
    if distance < DEGENERATE || rx < DEGENERATE || ry < DEGENERATE {
        return line_from_stored(stored_start, token.to);
    }

    let sin_phi = phi.sin();
    let cos_phi = phi.cos();
    let xp = (sin_phi * dy) * HALF + (cos_phi * dx) * HALF;
    let yp = (cos_phi * dy) * HALF - (sin_phi * dx) * HALF;
    let mut rx = rx;
    let mut ry = ry;
    let lambda = (yp * yp) / (ry * ry) + (xp * xp) / (rx * rx);
    finite(&[sin_phi, cos_phi, xp, yp, lambda])?;
    if lambda > ONE {
        let scale = lambda.sqrt();
        rx *= scale;
        ry *= scale;
        finite(&[scale, rx, ry])?;
    }

    // Raw 1800cf7e4/cf802 first square rotated coordinates; 1800cf859–
    // cf895 multiply already-rounded squares and subtract left-associated.
    let rx2 = rx * rx;
    let ry2 = ry * ry;
    let xp2 = xp * xp;
    let yp2 = yp * yp;
    let term_y = rx2 * yp2;
    let term_x = ry2 * xp2;
    let denominator = term_y + term_x;
    let numerator = (ry2 * rx2 - term_y) - term_x;
    finite(&[rx2, ry2, xp2, yp2, term_y, term_x, denominator, numerator])?;
    let mut coefficient = if denominator > 0.0 {
        (numerator.max(0.0) / denominator).sqrt()
    } else {
        0.0_f32
    };
    if token.large_arc == token.sweep {
        coefficient = -coefficient;
    }
    let cxp = ((coefficient * rx) * yp) / ry;
    let cyp = ((-ry * coefficient) * xp) / rx;
    let u = StagedPoint {
        x: (xp - cxp) / rx,
        y: (yp - cyp) / ry,
    };
    let v = StagedPoint {
        x: (-xp - cxp) / rx,
        y: (-yp - cyp) / ry,
    };
    finite(&[coefficient, cxp, cyp, u.x, u.y, v.x, v.y])?;
    let start_angle = signed_acos(StagedPoint { x: ONE, y: 0.0 }, u)?;
    let mut sweep_angle = signed_acos(u, v)?;
    if token.sweep && sweep_angle < 0.0 {
        sweep_angle += std::f32::consts::TAU;
    } else if !token.sweep && sweep_angle > 0.0 {
        sweep_angle -= std::f32::consts::TAU;
    }
    finite(&[start_angle, sweep_angle])?;
    if sweep_angle == 0.0 {
        return Err(NativeUniformError::Arithmetic);
    }

    // cf9da–cfa5d rounds center coordinates once; each loop evaluation
    // later adds the stored center (cfb96/cfbb0).
    let center = StagedPoint {
        x: ((cursor.x + token.to.x) * HALF + cxp * cos_phi) - cyp * sin_phi,
        y: ((cursor.y + token.to.y) * HALF + cxp * sin_phi) + cyp * cos_phi,
    };
    finite(&[center.x, center.y])?;
    let count_value = sweep_angle.abs() / std::f32::consts::FRAC_PI_2 + ONE;
    if !count_value.is_finite() || count_value < ONE {
        return Err(NativeUniformError::Arithmetic);
    }
    if count_value > MAX_NATIVE_SEGMENTS as f32 {
        return Err(NativeUniformError::ResourceLimit);
    }
    let count = count_value.trunc() as usize; // cvttss2si, not ceil.
    if count == 0 || count > MAX_NATIVE_SEGMENTS {
        return Err(NativeUniformError::ResourceLimit);
    }
    let halfstep = (sweep_angle / count as f32) * HALF;
    let ratio = if -SMALL_ANGLE < halfstep && halfstep < SMALL_ANGLE {
        halfstep * HALF
    } else {
        (ONE - halfstep.cos()) / halfstep.sin()
    };
    let mut k = (ratio * FOUR_THIRDS).abs();
    if sweep_angle < 0.0 {
        k = -k;
    }
    finite(&[halfstep, ratio, k])?;

    let mut groups = Vec::with_capacity(count);
    let mut previous_point: Option<StagedPoint> = None;
    let mut previous_tangent: Option<StagedPoint> = None;
    let mut stored = stored_start;
    for i in 0..=count {
        let angle = (i as f32 / count as f32) * sweep_angle + start_angle;
        finite(&[angle])?;
        let (current, tangent) =
            ellipse_point_and_tangent(center, rx, ry, cos_phi, sin_phi, angle, k)?;
        if let (Some(previous), Some(prior_tangent)) = (previous_point, previous_tangent) {
            let c1 = StagedPoint {
                x: previous.x + prior_tangent.x,
                y: previous.y + prior_tangent.y,
            };
            let c2 = StagedPoint {
                x: current.x - tangent.x,
                y: current.y - tangent.y,
            };
            if !valid_point(c1) || !valid_point(c2) {
                return Err(NativeUniformError::Arithmetic);
            }
            groups.push(CubicGroup {
                controls: [stored, c1, c2, current],
            });
            stored = current;
        }
        previous_point = Some(current);
        previous_tangent = Some(tangent);
    }
    if groups.len() != count {
        return Err(NativeUniformError::Arithmetic);
    }
    Ok(ArcExpansion {
        groups,
        cursor: token.to,
    })
}

#[cfg(test)]
#[path = "../../../tests/native_arc/mod.rs"]
mod tests;
