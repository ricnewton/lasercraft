//! Source-derived ordinary contour dispatch. An unqualified computation is not
//! a negative conic test. Positive conic tests await spaced-converter admission.

use crate::curves::MAX_NATIVE_SEGMENTS;
use crate::native_uniform::{CubicGroup, StagedPoint, is_straight};

const PIVOT_FLOOR: f64 = 1e-12;
const GRADIENT_FLOOR: f64 = 0.007;
const RESIDUAL_TOLERANCE: f64 = (0.1_f32 + 0.1_f32) as f64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UniformReason {
    StraightGroup,
    SingularFit,
    NonEllipticFit,
    ExcessiveResidual,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Selection {
    Uniform(UniformReason),
    SpacedCandidate,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Unqualified {
    ResourceLimit,
    Arithmetic,
    InvalidContour,
}

fn finite(value: f64) -> Result<f64, Unqualified> {
    value
        .is_finite()
        .then_some(value)
        .ok_or(Unqualified::Arithmetic)
}

// Five-variable partial-pivot Gauss–Jordan, matching 180184030. Ties retain
// the first row; native skips elimination factors strictly below its floor.
fn solve(mut a: [[f64; 5]; 5], mut b: [f64; 5]) -> Result<Option<[f64; 5]>, Unqualified> {
    for k in 0..5 {
        let mut pivot = k;
        for row in k + 1..5 {
            if finite(a[row][k])?.abs() > finite(a[pivot][k])?.abs() {
                pivot = row;
            }
        }
        if finite(a[pivot][k])?.abs() < PIVOT_FLOOR {
            return Ok(None);
        }
        if pivot != k {
            let (before, after) = a.split_at_mut(pivot);
            before[k][k..].swap_with_slice(&mut after[0][k..]);
        }
        b.swap(k, pivot);
        let divisor = a[k][k];
        for value in &mut a[k][k..] {
            *value = finite(*value / divisor)?;
        }
        b[k] = finite(b[k] / divisor)?;
        let normalized = a[k];
        let normalized_rhs = b[k];
        for (index, (row, rhs)) in a.iter_mut().zip(&mut b).enumerate() {
            if index == k || row[k].abs() < PIVOT_FLOOR {
                continue;
            }
            let factor = row[k];
            for (value, pivot_value) in row[k..].iter_mut().zip(&normalized[k..]) {
                *value = finite(*value - factor * pivot_value)?;
            }
            *rhs = finite(*rhs - factor * normalized_rhs)?;
        }
    }
    Ok(Some(b))
}

fn point_at(p: [StagedPoint; 4], weights: [f64; 4]) -> Result<StagedPoint, Unqualified> {
    // The native midpoint and quarter expressions add control1 before start.
    let axis = |v: [f32; 4]| -> Result<f32, Unqualified> {
        let result = (f64::from(v[1]) * weights[1]
            + f64::from(v[0]) * weights[0]
            + f64::from(v[2]) * weights[2]
            + f64::from(v[3]) * weights[3]) as f32;
        finite(f64::from(result))?;
        Ok(result)
    };
    Ok(StagedPoint {
        x: axis(p.map(|v| v.x))?,
        y: axis(p.map(|v| v.y))?,
    })
}

fn fit(points: &[StagedPoint]) -> Result<Option<[f64; 5]>, Unqualified> {
    let mut a = [[0.0; 5]; 5];
    let mut b = [0.0; 5];
    for p in points {
        let (x, y) = (f64::from(p.x), f64::from(p.y));
        let (xx, yy, xy) = (x * x, y * y, y * x);
        // Preserve the normal-matrix products in 180174930; evaluating a
        // generic outer product changes the cubic/fourth-order associations.
        let products = [
            [xx * xx, xy * xx, yy * xx, xx * x, y * xx],
            [xy * xx, xy * xy, yy * xy, xy * x, y * xy],
            [yy * xx, yy * xy, yy * yy, yy * x, y * yy],
            [xx * x, xy * x, yy * x, xx, xy],
            [y * xx, y * xy, y * yy, xy, yy],
        ];
        let rhs = [xx, xy, yy, x, y];
        for row in 0..5 {
            b[row] = finite(b[row] + rhs[row])?;
            for col in 0..5 {
                a[row][col] = finite(a[row][col] + products[row][col])?;
            }
        }
    }
    solve(a, b)
}

fn residual([a, b, c, d, e]: [f64; 5], p: StagedPoint) -> Result<f64, Unqualified> {
    let (x, y) = (f64::from(p.x), f64::from(p.y));
    let gx = (a + a) * x + b * y + d;
    let gy = (c + c) * y + b * x + e;
    let gradient = finite(gx * gx + gy * gy)?.sqrt();
    let value = finite(x * a * x + x * b * y + y * c * y + x * d + y * e - 1.0)?.abs();
    finite(if gradient >= GRADIENT_FLOOR {
        value / gradient
    } else {
        value
    })
}

pub(crate) fn select(groups: &[CubicGroup]) -> Result<Selection, Unqualified> {
    if groups.is_empty() || groups.len() > MAX_NATIVE_SEGMENTS {
        return Err(Unqualified::ResourceLimit);
    }
    if !groups
        .iter()
        .flat_map(|g| g.controls)
        .all(|p| p.x.is_finite() && p.y.is_finite())
    {
        return Err(Unqualified::Arithmetic);
    }
    if groups
        .windows(2)
        .any(|g| g[0].controls[3] != g[1].controls[0])
    {
        return Err(Unqualified::InvalidContour);
    }
    let mut points = Vec::with_capacity(groups.len() * 5);
    for group in groups {
        if is_straight(*group).map_err(|_| Unqualified::Arithmetic)? {
            return Ok(Selection::Uniform(UniformReason::StraightGroup));
        }
        points.extend(group.controls);
        points.push(point_at(group.controls, [0.125, 0.375, 0.375, 0.125])?);
    }
    let Some(coefficients) = fit(&points)? else {
        return Ok(Selection::Uniform(UniformReason::SingularFit));
    };
    let [a, b, c, _, _] = coefficients;
    if finite(b * b - a * 4.0 * c)? >= 0.0 {
        return Ok(Selection::Uniform(UniformReason::NonEllipticFit));
    }
    for group in groups {
        let p = group.controls;
        let quarter = point_at(p, [0.421875, 0.421875, 0.140625, 0.015625])?;
        let three_quarters = point_at(p, [0.015625, 0.140625, 0.421875, 0.421875])?;
        for point in [p[0], p[1], p[2], p[3], quarter, three_quarters] {
            if residual(coefficients, point)? > RESIDUAL_TOLERANCE {
                return Ok(Selection::Uniform(UniformReason::ExcessiveResidual));
            }
        }
    }
    Ok(Selection::SpacedCandidate)
}

#[cfg(test)]
#[path = "../../../tests/native_curve_selector/mod.rs"]
mod tests;
