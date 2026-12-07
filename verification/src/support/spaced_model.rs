//! Independent, bounded scalar port of lab/native-spaced-model.py.
//! Cubic controls are staged Float32 before any prediction; no product geometry is used.
use serde_json::{Value, json};

pub type Point = [f32; 2];
pub type Group = [Point; 4];
pub type Result<T> = std::result::Result<T, String>;
const MAX_GROUPS: usize = 64;
const MAX_POINTS: usize = 20_000;
const MAX_SPEED_EVALUATIONS: i32 = 2_000_000;
const BISECTIONS: usize = 28;
const DEPTH: usize = 12;
const REL_EPS: f64 = 1e-6;
const STEP_FLOOR: f32 = 0.0001_f32;
const STRAIGHT_TOL: f32 = 0.00101_f32;

fn finite_f32(value: f32) -> Result<f32> {
    if value.is_finite() {
        Ok(value)
    } else {
        Err("Float32 staging overflow".into())
    }
}

pub fn groups_from_json(value: &Value) -> Result<Vec<Group>> {
    let groups = value.as_array().ok_or("groups must be an array")?;
    if !(1..=MAX_GROUPS).contains(&groups.len()) {
        return Err(format!("group count outside 1..{MAX_GROUPS}"));
    }
    let mut staged = Vec::with_capacity(groups.len());
    for group in groups {
        let points = group
            .as_array()
            .ok_or("each cubic group needs four points")?;
        if points.len() != 4 {
            return Err("each cubic group needs four points".into());
        }
        let mut controls = [[0.0_f32; 2]; 4];
        for (index, point) in points.iter().enumerate() {
            let xy = point.as_array().ok_or("non-finite/invalid point")?;
            if xy.len() != 2 {
                return Err("non-finite/invalid point".into());
            }
            for axis in 0..2 {
                let value = xy[axis].as_f64().ok_or("non-finite/invalid point")?;
                if !value.is_finite() {
                    return Err("non-finite/invalid point".into());
                }
                controls[index][axis] = value as f32;
                if !controls[index][axis].is_finite() {
                    return Err("Float32 staging overflow".into());
                }
            }
        }
        staged.push(controls);
    }
    Ok(staged)
}

fn is_straight(group: &Group) -> Result<bool> {
    let [p0, p1, p2, p3] = *group;
    let dx = finite_f32(p3[0] - p0[0])?;
    let dy = finite_f32(p3[1] - p0[1])?;
    let ax = dx.abs();
    let ay = dy.abs();
    if !(STRAIGHT_TOL <= ax || STRAIGHT_TOL <= ay) {
        return Ok(false);
    }
    let departure = |p: Point| -> Result<f32> {
        if ax <= ay {
            let difference = finite_f32(p[1] - p0[1])?;
            let product = finite_f32(difference * dx)?;
            let projection = finite_f32(finite_f32(product / dy)? + p0[0])?;
            finite_f32(p[0] - projection)
        } else {
            let difference = finite_f32(p[0] - p0[0])?;
            let product = finite_f32(difference * dy)?;
            let projection = finite_f32(finite_f32(product / dx)? + p0[1])?;
            finite_f32(p[1] - projection)
        }
    };
    Ok(departure(p1)?.abs() < STRAIGHT_TOL && departure(p2)?.abs() < STRAIGHT_TOL)
}

fn chord_length(group: &Group) -> Result<f64> {
    let dx = finite_f32(group[3][0] - group[0][0])?;
    let dy = finite_f32(group[3][1] - group[0][1])?;
    Ok((f64::from(dy) * f64::from(dy) + f64::from(dx) * f64::from(dx)).sqrt())
}

fn speed(group: &Group, t: f64, budget: &mut i32) -> Result<f64> {
    *budget -= 1;
    if *budget < 0 {
        return Err("spaced prediction derivative evaluation cap".into());
    }
    let [p0, p1, p2, p3] = *group;
    let u = 1.0 - t;
    let c3u2 = u * 3.0 * u;
    let c6ut = u * 6.0 * t;
    let c3t2 = t * 3.0 * t;
    let dx = [finite_f32(p1[0] - p0[0])?, finite_f32(p1[1] - p0[1])?];
    let dy = [finite_f32(p2[0] - p1[0])?, finite_f32(p2[1] - p1[1])?];
    let dz = [finite_f32(p3[0] - p2[0])?, finite_f32(p3[1] - p2[1])?];
    // Y before X, with each control difference and result staged as Float32.
    let vy = finite_f32(
        (f64::from(dx[1]) * c3u2 + f64::from(dy[1]) * c6ut + f64::from(dz[1]) * c3t2) as f32,
    )?;
    let vx = finite_f32(
        (f64::from(dx[0]) * c3u2 + f64::from(dy[0]) * c6ut + f64::from(dz[0]) * c3t2) as f32,
    )?;
    Ok((f64::from(vx) * f64::from(vx) + f64::from(vy) * f64::from(vy)).sqrt())
}

fn partial_length(group: &Group, a: f64, b: f64, budget: &mut i32) -> Result<f64> {
    if !(a.is_finite() && b.is_finite() && 0.0 <= a && a <= b && b <= 1.0) {
        return Err("invalid parameter interval".into());
    }
    let fa = speed(group, a, budget)?;
    let fb = speed(group, b, budget)?;
    let mid = (a + b) * 0.5;
    let fm = speed(group, mid, budget)?;
    let eps = (chord_length(group)? * REL_EPS).max(REL_EPS);
    fn recurse(
        group: &Group,
        interval: [f64; 2],
        speeds: [f64; 3],
        allowed: f64,
        depth: usize,
        budget: &mut i32,
    ) -> Result<f64> {
        let [lo, hi] = interval;
        let [slo, shi, smid] = speeds;
        let m = (lo + hi) * 0.5;
        let q1 = (m + lo) * 0.5;
        let q3 = (m + hi) * 0.5;
        let f1 = speed(group, q1, budget)?;
        let f3 = speed(group, q3, budget)?;
        let right = ((f3 * 4.0 + smid + shi) * (hi - m)) / 6.0;
        let left = ((f1 * 4.0 + slo + smid) * (m - lo)) / 6.0;
        let refined = right + left;
        let whole = ((smid * 4.0 + slo + shi) * (hi - lo)) / 6.0;
        let delta = refined - whole;
        if depth > 0 && allowed * 15.0 < delta.abs() {
            let half = allowed * 0.5;
            let first = recurse(group, [lo, m], [slo, smid, f1], half, depth - 1, budget)?;
            let second = recurse(group, [m, hi], [smid, shi, f3], half, depth - 1, budget)?;
            return Ok(second + first);
        }
        Ok(delta / 15.0 + refined)
    }
    recurse(group, [a, b], [fa, fb, fm], eps, DEPTH, budget)
}

fn evaluate(group: &Group, t: f64) -> Result<Point> {
    let [p0, p1, p2, p3] = *group;
    let u = 1.0 - t;
    let w0 = u * u * u;
    let w1 = u * 3.0 * u * t;
    let w2 = u * 3.0 * t * t;
    let w3 = t * t * t;
    let mut point = [0.0_f32; 2];
    for axis in 0..2 {
        point[axis] = finite_f32(
            (f64::from(p0[axis]) * w0
                + f64::from(p1[axis]) * w1
                + f64::from(p2[axis]) * w2
                + f64::from(p3[axis]) * w3) as f32,
        )?;
    }
    Ok(point)
}

pub fn sample(staged: &[Group], step: f64, count: i32) -> Result<Value> {
    if !(1..=MAX_GROUPS).contains(&staged.len()) {
        return Err(format!("group count outside 1..{MAX_GROUPS}"));
    }
    if staged
        .iter()
        .flatten()
        .flatten()
        .any(|value| !value.is_finite())
    {
        return Err("Float32 staging overflow".into());
    }
    if !step.is_finite() {
        return Err("invalid step or count".into());
    }
    let mut budget = MAX_SPEED_EVALUATIONS;
    let straight: Vec<_> = staged.iter().map(is_straight).collect::<Result<_>>()?;
    let mut lengths = Vec::with_capacity(staged.len());
    for (group, is_line) in staged.iter().zip(&straight) {
        lengths.push(if *is_line {
            chord_length(group)?
        } else {
            partial_length(group, 0.0, 1.0, &mut budget)?
        });
    }
    let mut total = 0.0;
    let mut prefix = vec![0.0];
    for length in &lengths {
        total += length;
        prefix.push(total);
    }
    if !total.is_finite() {
        return Err("arc length overflow".into());
    }
    if total <= 0.0 {
        return Ok(
            json!({"points":[staged[0][0]],"params":[[0,0.0]],"lengths":lengths,
            "prefix_lengths":prefix,"total_length":total,"actual_step":null,"straight":straight}),
        );
    }
    let chosen = if step > 0.0 {
        finite_f32(step as f32)?
    } else {
        finite_f32((total / (count.max(1) as usize * staged.len()) as f64) as f32)?
    };
    let actual = STEP_FLOOR.max(chosen);
    if !actual.is_finite() || actual <= 0.0 {
        return Err("invalid actual step".into());
    }
    if total / f64::from(actual) + 2.0 > MAX_POINTS as f64 {
        return Err(format!("spaced prediction exceeds {MAX_POINTS} points"));
    }
    let mut points = vec![staged[0][0]];
    let mut params = vec![json!([0, 0.0])];
    let mut distance = f64::from(actual);
    let mut idx = 0;
    while distance < total {
        if points.len() >= MAX_POINTS - 1 {
            return Err("spaced prediction point cap".into());
        }
        while idx + 1 < staged.len() && distance > prefix[idx + 1] {
            idx += 1;
        }
        let offset = distance - prefix[idx];
        let t = if offset <= 0.0 {
            0.0
        } else if offset >= lengths[idx] {
            1.0
        } else {
            let mut lo = 0.0;
            let mut hi = 1.0;
            for _ in 0..BISECTIONS {
                let mid = (hi + lo) * 0.5;
                if partial_length(&staged[idx], 0.0, mid, &mut budget)? < offset {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            (hi + lo) * 0.5
        };
        points.push(evaluate(&staged[idx], t)?);
        params.push(json!([idx, t]));
        distance += f64::from(actual);
    }
    let end = staged[staged.len() - 1][3];
    let mut append_end = false;
    for axis in 0..2 {
        if finite_f32(points[points.len() - 1][axis] - end[axis])?.abs() > STEP_FLOOR {
            append_end = true;
            break;
        }
    }
    if append_end {
        points.push(end);
        params.push(json!([staged.len() - 1, 1.0]));
    }
    Ok(json!({"points":points,"params":params,"lengths":lengths,
        "prefix_lengths":prefix,"total_length":total,"actual_step":actual,"straight":straight}))
}

pub fn self_test() -> Result<Value> {
    let straight = [[[0.0, 0.0], [1.0 / 3.0, 0.0], [2.0 / 3.0, 0.0], [1.0, 0.0]]];
    let s = sample(&straight, 0.1, 256)?;
    if s["straight"][0] != true
        || s["lengths"][0] != 1.0
        || s["points"][0] != json!([0.0, 0.0])
        || s["points"].as_array().unwrap().last() != Some(&json!([1.0, 0.0]))
    {
        return Err("straight sanity check".into());
    }
    let zero = sample(&[[[0.0, 0.0]; 4]], 0.1, 256)?;
    if zero["points"] != json!([[0.0, 0.0]]) || zero["total_length"] != 0.0 {
        return Err("zero-length sanity check".into());
    }
    let multi = sample(
        &[
            straight[0],
            [[1.0, 0.0], [1.25, 0.5], [1.75, 0.5], [2.0, 0.0]],
        ],
        0.2,
        256,
    )?;
    if multi["points"].as_array().unwrap().len() < 5
        || multi["points"][0] != json!([0.0, 0.0])
        || multi["points"].as_array().unwrap().last() != Some(&json!([2.0, 0.0]))
        || multi["prefix_lengths"][1] != s["lengths"][0]
    {
        return Err("multi-group sanity check".into());
    }
    let boundary = sample(
        &[
            straight[0],
            [[1.0, 0.0], [4.0 / 3.0, 0.0], [5.0 / 3.0, 0.0], [2.0, 0.0]],
        ],
        1.0,
        256,
    )?;
    if boundary["params"][1] != json!([0, 1.0]) || boundary["points"][1] != json!([1.0, 0.0]) {
        return Err("exact group-boundary ownership check".into());
    }
    let long = [[[0.0, 0.0], [1.0, 0.0], [2.0, 0.0], [3.0, 0.0]]];
    let zero_step = sample(&long, 0.0, 256)?;
    if zero_step["points"].as_array().unwrap().is_empty() || sample(&long, 1e-9, 256).is_ok() {
        return Err("step budget sanity check".into());
    }
    Ok(
        json!({"status":"sanity_only","straight_points":s["points"].as_array().unwrap().len(),
        "zero_points":zero["points"].as_array().unwrap().len(),
        "multigroup_points":multi["points"].as_array().unwrap().len(),
        "boundary_parameter":boundary["params"][1],"bounded_step_refusals":1}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn original_sanity_and_budget() {
        assert_eq!(self_test().unwrap()["bounded_step_refusals"], 1);
        assert!(sample(&[[[0.0, 0.0]; 4]; 65], 0.1, 256).is_err());
        assert!(sample(&[[[0.0, 0.0]; 4]], f64::NAN, 256).is_err());
    }
}
