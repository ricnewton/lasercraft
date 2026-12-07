//! Independent scalar port of lab/native-conic-selector-fixture.py.
//! Inputs are already staged Float32 cubic controls; no product geometry is used.
use serde_json::{Value, json};

pub type Point = [f32; 2];
pub type Group = [Point; 4];
pub type Result<T> = std::result::Result<T, String>;
pub const DEFAULT_BOUND: f64 = 0.2_f32 as f64;
const STRAIGHT_TOLERANCE: f32 = 0.00101_f32;
const FIT_PIVOT_FLOOR: f64 = 1e-12;
const GRADIENT_FLOOR: f64 = 0.007;

fn finite_f32(value: f32) -> Result<f32> {
    if value.is_finite() {
        Ok(value)
    } else {
        Err("Float32 arithmetic overflow".into())
    }
}

pub fn groups_from_json(value: &Value) -> Result<Vec<Group>> {
    let groups = value.as_array().ok_or("groups must be an array")?;
    if groups.is_empty() {
        return Err("expected contiguous cubic groups".into());
    }
    let mut result = Vec::with_capacity(groups.len());
    for group in groups {
        let points = group
            .as_array()
            .ok_or("each cubic group needs four points")?;
        if points.len() != 4 {
            return Err("each cubic group needs four points".into());
        }
        let mut staged = [[0.0_f32; 2]; 4];
        for (index, point) in points.iter().enumerate() {
            let xy = point.as_array().ok_or("point must contain x,y")?;
            if xy.len() != 2 {
                return Err("point must contain x,y".into());
            }
            for axis in 0..2 {
                let value = xy[axis].as_f64().ok_or("coordinate must be numeric")?;
                if !value.is_finite() || !(value as f32).is_finite() {
                    return Err("nonfinite staged coordinate".into());
                }
                staged[index][axis] = value as f32;
            }
        }
        result.push(staged);
    }
    Ok(result)
}

fn straight(group: &Group) -> Result<bool> {
    let [p0, p1, p2, p3] = *group;
    let dx = finite_f32(p3[0] - p0[0])?;
    let dy = finite_f32(p3[1] - p0[1])?;
    if !(STRAIGHT_TOLERANCE <= dx.abs() || STRAIGHT_TOLERANCE <= dy.abs()) {
        return Ok(false);
    }
    let departure = |p: Point| -> Result<f32> {
        if dx.abs() <= dy.abs() {
            let difference = finite_f32(p[1] - p0[1])?;
            let product = finite_f32(difference * dx)?;
            let projection = finite_f32(product / dy)?;
            finite_f32(p[0] - finite_f32(projection + p0[0])?)
        } else {
            let difference = finite_f32(p[0] - p0[0])?;
            let product = finite_f32(difference * dy)?;
            let projection = finite_f32(product / dx)?;
            finite_f32(p[1] - finite_f32(projection + p0[1])?)
        }
    };
    let first = departure(p1)?;
    let second = departure(p2)?;
    Ok(first.abs() < STRAIGHT_TOLERANCE && second.abs() < STRAIGHT_TOLERANCE)
}

fn weighted(group: &Group, weights: [f64; 4], order: [usize; 4]) -> Result<Point> {
    let mut components = [0.0_f32; 2];
    for axis in 0..2 {
        let mut value = f64::from(group[order[0]][axis]) * weights[order[0]];
        for &index in &order[1..] {
            value += f64::from(group[index][axis]) * weights[index];
        }
        components[axis] = finite_f32(value as f32)?;
    }
    Ok(components)
}

fn fit_points(groups: &[Group]) -> Result<Vec<[f64; 2]>> {
    let mut points = Vec::with_capacity(groups.len() * 5);
    for group in groups {
        points.extend(group.iter().map(|p| [f64::from(p[0]), f64::from(p[1])]));
        let weights = [0.125, 0.375, 0.375, 0.125];
        let x = weighted(group, weights, [0, 1, 2, 3])?[0];
        let y = weighted(group, weights, [1, 0, 2, 3])?[1];
        points.push([f64::from(x), f64::from(y)]);
    }
    Ok(points)
}

fn solve(points: &[[f64; 2]]) -> Result<(Option<[f64; 5]>, f64)> {
    let mut matrix = [[0.0_f64; 5]; 5];
    let mut rhs = [0.0_f64; 5];
    for &[x, y] in points {
        let xx = x * x;
        let yy = y * y;
        let yx = y * x;
        rhs[0] += xx;
        rhs[1] += yx;
        rhs[2] += yy;
        rhs[3] += x;
        rhs[4] += y;
        let terms = [
            [xx * xx, yx * xx, yy * xx, xx * x, y * xx],
            [yx * xx, yx * yx, yy * yx, yx * x, y * yx],
            [yy * xx, yy * yx, yy * yy, yy * x, y * yy],
            [xx * x, yx * x, yy * x, xx, yx],
            [y * xx, y * yx, y * yy, yx, yy],
        ];
        for row in 0..5 {
            for column in 0..5 {
                matrix[row][column] += terms[row][column];
            }
        }
    }
    if matrix
        .iter()
        .flatten()
        .chain(rhs.iter())
        .any(|v| !v.is_finite())
    {
        return Err("nonfinite fit arithmetic".into());
    }
    let mut minimum_pivot = f64::INFINITY;
    for column in 0..5 {
        let mut pivot = column;
        for row in column + 1..5 {
            if matrix[row][column].abs() > matrix[pivot][column].abs() {
                pivot = row;
            }
        }
        let magnitude = matrix[pivot][column].abs();
        minimum_pivot = minimum_pivot.min(magnitude);
        if !magnitude.is_finite() {
            return Err("nonfinite pivot arithmetic".into());
        }
        if magnitude < FIT_PIVOT_FLOOR {
            return Ok((None, minimum_pivot));
        }
        matrix.swap(column, pivot);
        rhs.swap(column, pivot);
        let scale = matrix[column][column];
        for value in &mut matrix[column][column..] {
            *value /= scale;
        }
        rhs[column] /= scale;
        let normalized_row = matrix[column];
        for row in 0..5 {
            if row == column {
                continue;
            }
            let factor = matrix[row][column];
            if factor.abs() < FIT_PIVOT_FLOOR {
                continue;
            }
            for (value, normalized) in matrix[row][column..]
                .iter_mut()
                .zip(&normalized_row[column..])
            {
                *value -= factor * normalized;
            }
            rhs[row] -= factor * rhs[column];
            matrix[row][column] = 0.0;
        }
    }
    if rhs.iter().any(|v| !v.is_finite()) {
        return Err("nonfinite solved coefficients".into());
    }
    Ok((Some(rhs), minimum_pivot))
}

fn conic_residual(coefficients: [f64; 5], sample: [f64; 2]) -> Result<f64> {
    let [a, b, c, d, e] = coefficients;
    let [x, y] = sample;
    let gx = (a + a) * x + y * b + d;
    let gy = (c + c) * y + x * b + e;
    let gradient = (gy * gy + gx * gx).sqrt();
    let numerator = (x * a * x + x * b * y + y * c * y + x * d + y * e - 1.0).abs();
    if !numerator.is_finite() || !gradient.is_finite() {
        return Err("nonfinite residual arithmetic".into());
    }
    Ok(if gradient >= GRADIENT_FLOOR {
        numerator / gradient
    } else {
        numerator
    })
}

pub fn classify(groups: &[Group], bound: f64) -> Result<Value> {
    if !bound.is_finite() || bound < 0.0 {
        return Err("invalid residual bound".into());
    }
    if groups.is_empty() {
        return Err("expected contiguous cubic groups".into());
    }
    if groups.windows(2).any(|pair| pair[0][3] != pair[1][0]) {
        return Err("groups are not contiguous".into());
    }
    if groups.iter().flatten().flatten().any(|v| !v.is_finite()) {
        return Err("nonfinite staged coordinate".into());
    }
    let mut straight_groups = Vec::new();
    for (index, group) in groups.iter().enumerate() {
        if straight(group)? {
            straight_groups.push(index);
        }
    }
    if !straight_groups.is_empty() {
        return Ok(
            json!({"accepted":false,"reason":"straight_group","straight_groups":straight_groups}),
        );
    }
    let points = fit_points(groups)?;
    let (coefficients, minimum_pivot) = solve(&points)?;
    let Some(coefficients) = coefficients else {
        return Ok(
            json!({"accepted":false,"reason":"fit_refused","fit_points":points.len(),"minimum_pivot":minimum_pivot}),
        );
    };
    let [a, b, c, _, _] = coefficients;
    let discriminant = b * b - a * 4.0 * c;
    if !discriminant.is_finite() {
        return Err("nonfinite discriminant arithmetic".into());
    }
    if discriminant >= 0.0 {
        return Ok(
            json!({"accepted":false,"reason":"non_elliptic_discriminant","fit_points":points.len(),"coefficients":coefficients,"minimum_pivot":minimum_pivot,"discriminant":discriminant}),
        );
    }
    let mut residuals_by_group = Vec::new();
    let mut maximum = f64::NEG_INFINITY;
    for group in groups {
        let quarter = weighted(
            group,
            [0.421875, 0.421875, 0.140625, 0.015625],
            [1, 0, 2, 3],
        )?;
        let three_quarter = weighted(
            group,
            [0.015625, 0.140625, 0.421875, 0.421875],
            [1, 0, 2, 3],
        )?;
        let samples = [
            group[0],
            group[1],
            group[2],
            group[3],
            quarter,
            three_quarter,
        ];
        let mut residuals = Vec::with_capacity(6);
        for sample in samples {
            let residual =
                conic_residual(coefficients, [f64::from(sample[0]), f64::from(sample[1])])?;
            maximum = maximum.max(residual);
            residuals.push(residual);
        }
        residuals_by_group.push(residuals);
    }
    let accepted = maximum <= bound;
    Ok(
        json!({"accepted":accepted,"reason":if accepted {"within_bound"} else {"residual_exceeds_bound"},"fit_points":points.len(),"coefficients":coefficients,"minimum_pivot":minimum_pivot,"discriminant":discriminant,"max_residual":maximum,"bound":bound,"residuals_by_group":residuals_by_group}),
    )
}

fn staged(points: [[f64; 2]; 4]) -> Group {
    points.map(|p| p.map(|v| v as f32))
}

pub fn fixtures() -> Vec<(&'static str, Vec<Group>)> {
    vec![
        (
            "accepted_two_half_arcs_r0_2",
            vec![
                staged([
                    [0.2, 0.0],
                    [0.1, 0.17320508075688773],
                    [-0.1, 0.17320508075688773],
                    [-0.2, 0.0],
                ]),
                staged([
                    [-0.2, 0.0],
                    [-0.1, -0.17320508075688773],
                    [0.1, -0.17320508075688773],
                    [0.2, 0.0],
                ]),
            ],
        ),
        (
            "rejected_residual_two_half_arcs_r2",
            vec![
                staged([
                    [2.0, 0.0],
                    [1.0, 1.7320508075688772],
                    [-1.0, 1.7320508075688772],
                    [-2.0, 0.0],
                ]),
                staged([
                    [-2.0, 0.0],
                    [-1.0, -1.7320508075688772],
                    [1.0, -1.7320508075688772],
                    [2.0, 0.0],
                ]),
            ],
        ),
        (
            "rejected_nonellipse_fractional_asymmetric_c",
            vec![staged([
                [79.41112499999872, 49.818949999999994],
                [96.07937529999617, 149.81945009],
                [159.43937529999675, 49.88825009],
                [176.09537529999943, 149.82425009],
            ])],
        ),
        (
            "rejected_straight_group",
            vec![staged([[0.0, 0.0], [1.0, 0.0], [2.0, 0.0], [3.0, 0.0]])],
        ),
    ]
}

pub fn fixture_report() -> Result<Value> {
    let mut report = serde_json::Map::new();
    for (name, groups) in fixtures() {
        report.insert(name.to_owned(), classify(&groups, DEFAULT_BOUND)?);
    }
    Ok(Value::Object(report))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn retained_decisions_and_numeric_metrics_match_python() {
        let report = fixture_report().unwrap();
        assert_eq!(
            report["accepted_two_half_arcs_r0_2"]["reason"],
            "within_bound"
        );
        assert_eq!(
            report["rejected_residual_two_half_arcs_r2"]["reason"],
            "residual_exceeds_bound"
        );
        assert_eq!(
            report["rejected_nonellipse_fractional_asymmetric_c"]["reason"],
            "non_elliptic_discriminant"
        );
        assert_eq!(
            report["rejected_straight_group"]["reason"],
            "straight_group"
        );
        let residual = report["accepted_two_half_arcs_r0_2"]["max_residual"]
            .as_f64()
            .unwrap();
        assert!((residual - 0.05431383706289025).abs() < 1e-9);
        let residual = report["rejected_residual_two_half_arcs_r2"]["max_residual"]
            .as_f64()
            .unwrap();
        assert!((residual - 0.5431383835624519).abs() < 1e-9);
    }
    #[test]
    fn strict_bound_and_malformed_inputs_are_refused() {
        let accepted = &fixtures()[0].1;
        assert_eq!(
            classify(accepted, 0.05).unwrap()["reason"],
            "residual_exceeds_bound"
        );
        assert!(classify(accepted, f64::NAN).is_err());
        assert!(classify(accepted, -0.01).is_err());
        assert!(classify(&[], DEFAULT_BOUND).is_err());
        let mut noncontiguous = accepted.clone();
        noncontiguous[1][0][0] += 0.01;
        assert!(classify(&noncontiguous, DEFAULT_BOUND).is_err());
        assert!(groups_from_json(&json!([[[1e100, 0], [0, 0], [0, 0], [0, 0]]])).is_err());
        let finite_controls = [
            [-3e38_f32, 0.0],
            [-3e38_f32, 0.0],
            [-3e38_f32, 0.0],
            [3e38_f32, 0.0],
        ];
        assert!(
            classify(&[finite_controls], DEFAULT_BOUND)
                .unwrap_err()
                .contains("Float32 arithmetic overflow")
        );
        let finite_product_overflow = [
            [0.0, 0.0],
            [1e38_f32, 1e38_f32],
            [2e38_f32, 2e38_f32],
            [3e38_f32, 3e38_f32],
        ];
        // Python evaluates both departures even when the first is nonstraight.
        assert!(
            classify(
                &[[[0.0, 0.0], [0.0, 1.0], [3e38, 0.0], [3.0, 2.0]]],
                DEFAULT_BOUND
            )
            .unwrap_err()
            .contains("Float32 arithmetic overflow")
        );
        assert!(
            classify(&[finite_product_overflow], DEFAULT_BOUND)
                .unwrap_err()
                .contains("Float32 arithmetic overflow")
        );
    }

    #[test]
    fn translated_and_boundary_groups_preserve_staging() {
        let original = &fixtures()[0].1;
        let translated: Vec<Group> = original
            .iter()
            .map(|group| {
                group.map(|[x, y]| [(f64::from(x) + 7.125) as f32, (f64::from(y) - 2.5) as f32])
            })
            .collect();
        let actual = classify(&translated, DEFAULT_BOUND).unwrap();
        assert_eq!(actual["reason"], "within_bound");
        let residual = actual["max_residual"].as_f64().unwrap();
        assert!((residual - 0.021185879760942515).abs() < 1e-12);

        let maximum = classify(original, DEFAULT_BOUND).unwrap()["max_residual"]
            .as_f64()
            .unwrap();
        assert_eq!(
            classify(original, maximum).unwrap()["reason"],
            "within_bound"
        );
        assert_eq!(
            classify(original, f64::from_bits(maximum.to_bits() - 1)).unwrap()["reason"],
            "residual_exceeds_bound"
        );
    }
}
