//! Independent Float32 transcription of lab/native-arc-model.py.
//! Host trigonometry followed by Float32 staging approximates pinned MSVCRT float entrypoints.
use serde_json::{Value, json};

pub type Result<T> = std::result::Result<T, String>;
pub type Point = [f32; 2];
const HALF: f32 = 0.5;
const ONE: f32 = 1.0;
const THREE: f32 = 3.0;
const PI: f32 = std::f32::consts::PI;
const PI_OVER_TWO: f32 = std::f32::consts::FRAC_PI_2;
const TWO_PI: f32 = std::f32::consts::TAU;
const FOUR_THIRDS: f32 = 4.0_f64 as f32 / 3.0_f32;
const SMALL_ANGLE: f32 = 0.001_f32;
const DEGENERATE: f32 = 1e-6_f32;
const SUPPRESSION: f32 = 0.1_f32;
const COUNT: usize = 256;
const MAX_GROUPS: usize = 4096;

fn stage(value: f64) -> Result<f32> {
    let staged = value as f32;
    if staged.is_finite() {
        Ok(staged)
    } else {
        Err("Float32 arithmetic overflow".into())
    }
}
fn add(a: f32, b: f32) -> Result<f32> {
    stage(f64::from(a) + f64::from(b))
}
fn sub(a: f32, b: f32) -> Result<f32> {
    stage(f64::from(a) - f64::from(b))
}
fn mul(a: f32, b: f32) -> Result<f32> {
    stage(f64::from(a) * f64::from(b))
}
fn div(a: f32, b: f32) -> Result<f32> {
    stage(f64::from(a) / f64::from(b))
}
fn sqrt(a: f32) -> Result<f32> {
    stage(f64::from(a).sqrt())
}
fn sine(a: f32) -> Result<f32> {
    stage(f64::from(a).sin())
}
fn cosine(a: f32) -> Result<f32> {
    stage(f64::from(a).cos())
}
fn acosine(a: f32) -> Result<f32> {
    stage(f64::from(a).acos())
}
fn point(x: f64, y: f64) -> Result<Point> {
    Ok([stage(x)?, stage(y)?])
}

#[derive(Clone, Copy)]
pub struct ArcToken {
    pub rx: f64,
    pub ry: f64,
    pub rotation_degrees: f64,
    pub large_arc: f64,
    pub sweep: f64,
    pub x: f64,
    pub y: f64,
    pub relative: bool,
}

impl ArcToken {
    pub fn from_json(value: &Value) -> Result<Self> {
        let number = |name: &str| {
            value
                .get(name)
                .and_then(Value::as_f64)
                .ok_or_else(|| format!("missing or invalid arc {name}"))
        };
        let relative = match value.get("relative") {
            Some(flag) => flag.as_bool().ok_or("relative must be boolean")?,
            None => false,
        };
        Ok(Self {
            rx: number("rx")?,
            ry: number("ry")?,
            rotation_degrees: number("rotation_degrees")?,
            large_arc: number("large_arc")?,
            sweep: number("sweep")?,
            x: number("x")?,
            y: number("y")?,
            relative,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum CountRule {
    SourcePlusOne,
    Ceil,
}
impl CountRule {
    pub fn parse(value: &str) -> Result<Self> {
        match value {
            "source_plus_one" => Ok(Self::SourcePlusOne),
            "ceil" => Ok(Self::Ceil),
            _ => Err("unknown count rule".into()),
        }
    }
}

pub struct PathState {
    first: Point,
    pub cursor: Point,
    pub points: Vec<Point>,
    pub arc_segments: Vec<usize>,
}
impl PathState {
    pub fn move_to(x: f64, y: f64) -> Result<Self> {
        let first = point(x, y)?;
        Ok(Self {
            first,
            cursor: first,
            points: vec![first],
            arc_segments: Vec::new(),
        })
    }
    pub fn line_to(&mut self, x: f64, y: f64) -> Result<()> {
        let target = point(x, y)?;
        if let Some(p) = self.points.last().copied() {
            let third = [
                div(sub(target[0], p[0])?, THREE)?,
                div(sub(target[1], p[1])?, THREE)?,
            ];
            self.points.extend([
                [add(p[0], third[0])?, add(p[1], third[1])?],
                [sub(target[0], third[0])?, sub(target[1], third[1])?],
                target,
            ]);
        }
        self.cursor = target;
        Ok(())
    }
    pub fn close(&mut self) -> Result<()> {
        self.line_to(f64::from(self.first[0]), f64::from(self.first[1]))
    }
}

fn signed_angle(u: Point, v: Point) -> Result<f32> {
    let [ux, uy] = u;
    let [vx, vy] = v;
    let nu = sqrt(add(mul(ux, ux)?, mul(uy, uy)?)?)?;
    let nv = sqrt(add(mul(vx, vx)?, mul(vy, vy)?)?)?;
    if nu == 0.0 || nv == 0.0 {
        return Err("zero-length signed-angle vector".into());
    }
    let dot = add(mul(ux, vx)?, mul(uy, vy)?)?;
    let cosine_value = div(dot, mul(nu, nv)?)?;
    let clamped = cosine_value.clamp(-ONE, ONE);
    let sign = if mul(uy, vx)? <= mul(ux, vy)? {
        ONE
    } else {
        -ONE
    };
    mul(acosine(clamped)?, sign)
}

fn group_from_angle(
    center: Point,
    rx: f32,
    ry: f32,
    cos_phi: f32,
    sin_phi: f32,
    angle: f32,
    k: f32,
) -> Result<(Point, Point)> {
    let ca = cosine(angle)?;
    let sa = sine(angle)?;
    let px = add(
        add(mul(mul(sa, ry)?, -sin_phi)?, mul(mul(ca, rx)?, cos_phi)?)?,
        center[0],
    )?;
    let py = add(
        add(mul(mul(sa, ry)?, cos_phi)?, mul(mul(ca, rx)?, sin_phi)?)?,
        center[1],
    )?;
    let tx = add(
        mul(mul(mul(ca, ry)?, k)?, -sin_phi)?,
        mul(mul(mul(-sa, rx)?, k)?, cos_phi)?,
    )?;
    let ty = add(
        mul(mul(mul(-sa, rx)?, k)?, sin_phi)?,
        mul(mul(mul(ca, ry)?, k)?, cos_phi)?,
    )?;
    Ok(([px, py], [tx, ty]))
}

pub fn append_arc(state: &mut PathState, token: ArcToken, rule: CountRule) -> Result<Value> {
    let raw = [
        token.rx,
        token.ry,
        token.rotation_degrees,
        token.large_arc,
        token.sweep,
        token.x,
        token.y,
    ];
    if raw.iter().any(|v| !v.is_finite()) {
        return Err("nonfinite arc token".into());
    }
    let mut rx = stage(token.rx)?.abs();
    let mut ry = stage(token.ry)?.abs();
    let rotation = stage(token.rotation_degrees)?;
    let large = f64::from(stage(token.large_arc)?.abs()) > 1e-6_f64;
    let sweep_flag = f64::from(stage(token.sweep)?.abs()) > 1e-6_f64;
    let mut endx = stage(token.x)?;
    let mut endy = stage(token.y)?;
    let phi = mul(div(rotation, stage(180.0)?)?, PI)?;
    let [sx, sy] = state.cursor;
    if token.relative {
        endx = add(endx, sx)?;
        endy = add(endy, sy)?;
    }
    let end = [endx, endy];
    let dx = sub(sx, endx)?;
    let dy = sub(sy, endy)?;
    let distance = sqrt(add(mul(dy, dy)?, mul(dx, dx)?)?)?;
    if distance < DEGENERATE || rx < DEGENERATE || ry < DEGENERATE {
        state.line_to(f64::from(endx), f64::from(endy))?;
        return Ok(json!({"branch":"line","segments":1,"cursor":state.cursor}));
    }
    let sin_phi = sine(phi)?;
    let cos_phi = cosine(phi)?;
    let xp = add(mul(mul(sin_phi, dy)?, HALF)?, mul(mul(cos_phi, dx)?, HALF)?)?;
    let yp = sub(mul(mul(cos_phi, dy)?, HALF)?, mul(mul(sin_phi, dx)?, HALF)?)?;
    let lambda = add(
        div(mul(yp, yp)?, mul(ry, ry)?)?,
        div(mul(xp, xp)?, mul(rx, rx)?)?,
    )?;
    if lambda > ONE {
        let scale = sqrt(lambda)?;
        rx = mul(rx, scale)?;
        ry = mul(ry, scale)?;
    }
    let rx2 = mul(rx, rx)?;
    let ry2 = mul(ry, ry)?;
    let xp2 = mul(xp, xp)?;
    let yp2 = mul(yp, yp)?;
    let n1 = mul(rx2, yp2)?;
    let n2 = mul(ry2, xp2)?;
    let denominator = add(n1, n2)?;
    let numerator = sub(sub(mul(ry2, rx2)?, n1)?, n2)?;
    let mut coefficient = if denominator > 0.0 {
        sqrt(div(numerator.max(0.0), denominator)?)?
    } else {
        stage(0.0)?
    };
    if large == sweep_flag {
        coefficient = -coefficient;
    }
    let cxp = div(mul(mul(coefficient, rx)?, yp)?, ry)?;
    let cyp = div(mul(mul(-ry, coefficient)?, xp)?, rx)?;
    let u = [div(sub(xp, cxp)?, rx)?, div(sub(yp, cyp)?, ry)?];
    let v = [div(sub(-xp, cxp)?, rx)?, div(sub(-yp, cyp)?, ry)?];
    let start_angle = signed_angle([ONE, stage(0.0)?], u)?;
    let mut delta = signed_angle(u, v)?;
    if sweep_flag && delta < 0.0 {
        delta = add(delta, TWO_PI)?;
    } else if !sweep_flag && delta > 0.0 {
        delta = sub(delta, TWO_PI)?;
    }
    let center = [
        sub(
            add(mul(add(sx, endx)?, HALF)?, mul(cxp, cos_phi)?)?,
            mul(cyp, sin_phi)?,
        )?,
        add(
            add(mul(add(sy, endy)?, HALF)?, mul(cxp, sin_phi)?)?,
            mul(cyp, cos_phi)?,
        )?,
    ];
    let ratio = div(delta.abs(), PI_OVER_TWO)?;
    let segment_float = if rule == CountRule::SourcePlusOne {
        add(ratio, ONE)?
    } else {
        ratio.ceil()
    };
    if !segment_float.is_finite() || segment_float < 1.0 || segment_float > MAX_GROUPS as f32 {
        return Err("arc segment resource limit".into());
    }
    let segments = segment_float as usize;
    let halfstep = mul(div(delta, stage(segments as f64)?)?, HALF)?;
    let tangent_ratio = if -SMALL_ANGLE < halfstep && halfstep < SMALL_ANGLE {
        mul(halfstep, HALF)?
    } else {
        div(sub(ONE, cosine(halfstep)?)?, sine(halfstep)?)?
    };
    let mut k = mul(tangent_ratio, FOUR_THIRDS)?.abs();
    if delta < 0.0 {
        k = -k;
    }
    let mut previous: Option<(Point, Point)> = None;
    for i in 0..=segments {
        let angle = add(
            mul(div(stage(i as f64)?, stage(segments as f64)?)?, delta)?,
            start_angle,
        )?;
        let current = group_from_angle(center, rx, ry, cos_phi, sin_phi, angle, k)?;
        if i > 0 && !state.points.is_empty() {
            let (prior_point, prior_tangent) = previous.ok_or("missing preceding arc tangent")?;
            state.points.extend([
                [
                    add(prior_point[0], prior_tangent[0])?,
                    add(prior_point[1], prior_tangent[1])?,
                ],
                [
                    sub(current.0[0], current.1[0])?,
                    sub(current.0[1], current.1[1])?,
                ],
                current.0,
            ]);
        }
        previous = Some(current);
    }
    state.cursor = end;
    state.arc_segments.push(segments);
    if state.points.iter().flatten().any(|v| !v.is_finite()) {
        return Err("nonfinite staged arc".into());
    }
    Ok(
        json!({"branch":"arc","segments":segments,"start_angle":start_angle,
      "sweep_angle":delta,"center":center,"radius":[rx,ry],
      "stored_end":state.points[state.points.len()-1],"cursor":state.cursor}),
    )
}

pub fn groups(points: &[Point]) -> Result<Vec<[Point; 4]>> {
    if points.is_empty() || !(points.len() - 1).is_multiple_of(3) {
        return Err("noncontiguous cubic point array".into());
    }
    Ok((0..points.len() - 1)
        .step_by(3)
        .map(|i| [points[i], points[i + 1], points[i + 2], points[i + 3]])
        .collect())
}

fn straight(group: &[Point; 4]) -> Result<bool> {
    let [p0, p1, p2, p3] = *group;
    let dx = sub(p3[0], p0[0])?;
    let dy = sub(p3[1], p0[1])?;
    let tolerance = stage(0.00101)?;
    if !(dx.abs() >= tolerance || dy.abs() >= tolerance) {
        return Ok(false);
    }
    let mut residuals = [0.0_f32; 2];
    for (index, p) in [p1, p2].into_iter().enumerate() {
        residuals[index] = if dx.abs() <= dy.abs() {
            sub(p[0], add(div(mul(sub(p[1], p0[1])?, dx)?, dy)?, p0[0])?)?
        } else {
            sub(p[1], add(div(mul(sub(p[0], p0[0])?, dy)?, dx)?, p0[1])?)?
        };
    }
    Ok(residuals.iter().all(|r| r.abs() < tolerance))
}

pub fn uniform(points: &[Point]) -> Result<Value> {
    let first = *points.first().ok_or("empty path point array")?;
    let mut raw = vec![first];
    let mut anchor = first;
    let mut classifications = Vec::new();
    for group in groups(points)? {
        let is_line = straight(&group)?;
        classifications.push(is_line);
        if is_line {
            raw.push(group[3]);
            continue;
        }
        for i in 0..=COUNT {
            let t = i as f64 / COUNT as f64;
            let q = 1.0 - t;
            let weights = [q * q * q, q * 3.0 * t * q, q * 3.0 * t * t, t * t * t];
            let mut sample = [0.0_f32; 2];
            for axis in 0..2 {
                sample[axis] = stage(
                    f64::from(group[1][axis]) * weights[1]
                        + f64::from(group[0][axis]) * weights[0]
                        + f64::from(group[2][axis]) * weights[2]
                        + f64::from(group[3][axis]) * weights[3],
                )?;
            }
            let mut emit = i == COUNT;
            if !emit {
                for axis in 0..2 {
                    if sub(anchor[axis], sample[axis])?.abs() > SUPPRESSION {
                        emit = true;
                        break;
                    }
                }
            }
            if emit {
                raw.push(sample);
                anchor = sample;
            }
        }
    }
    let mut deduplicated = vec![raw[0]];
    for sample in raw.iter().skip(1) {
        if *sample != deduplicated[deduplicated.len() - 1] {
            deduplicated.push(*sample);
        }
    }
    Ok(json!({"straight":classifications,"raw":raw,"deduplicated":deduplicated}))
}

pub fn quarter(rule: CountRule) -> Result<Value> {
    let mut state = PathState::move_to(0.0, 0.0)?;
    let arc = append_arc(
        &mut state,
        ArcToken {
            rx: 10.0,
            ry: 10.0,
            rotation_degrees: 0.0,
            large_arc: 0.0,
            sweep: 1.0,
            x: 10.0,
            y: 10.0,
            relative: false,
        },
        rule,
    )?;
    let stored_end = *state.points.last().ok_or("missing arc endpoint")?;
    state.close()?;
    let sampled = uniform(&state.points)?;
    let grouped = groups(&state.points)?;
    let dedup = sampled["deduplicated"]
        .as_array()
        .ok_or("missing deduplicated points")?;
    Ok(json!({"arc":arc,"arc_stored_end_before_Z":stored_end,
        "Z_uses_stored_end":grouped[grouped.len()-1][0],"path_cursor_after_Z":state.cursor,
        "controls":state.points,"group_count":grouped.len(),"uniform":sampled,
        "g1_world_f32":&dedup[1..],"g1_count":dedup.len()-1}))
}

pub fn quarter_report() -> Result<Value> {
    Ok(
        json!({"source_plus_one":quarter(CountRule::SourcePlusOne)?,"ceil":quarter(CountRule::Ceil)?}),
    )
}

pub fn self_test() -> Result<()> {
    let source = quarter(CountRule::SourcePlusOne)?;
    let alternate = quarter(CountRule::Ceil)?;
    if source["arc"]["segments"] != 2
        || source["group_count"] != 3
        || alternate["arc"]["segments"] != 1
        || alternate["group_count"] != 2
        || source["uniform"]["straight"] != json!([false, false, true])
        || alternate["uniform"]["straight"] != json!([false, true])
        || source["Z_uses_stored_end"] != source["arc_stored_end_before_Z"]
        || source["controls"].as_array().and_then(|a| a.last()) != Some(&json!([0.0, 0.0]))
        || source["g1_count"] == alternate["g1_count"]
    {
        return Err("quarter fixture sanity check".into());
    }
    let mut state = PathState::move_to(1.0, 2.0)?;
    append_arc(
        &mut state,
        ArcToken {
            rx: 10.0,
            ry: 10.0,
            rotation_degrees: 0.0,
            large_arc: 0.0,
            sweep: 1.0,
            x: 10.0,
            y: 10.0,
            relative: true,
        },
        CountRule::SourcePlusOne,
    )?;
    if state.cursor != [11.0, 12.0] {
        return Err("relative cursor check".into());
    }
    let mut state = PathState::move_to(0.0, 0.0)?;
    let line = append_arc(
        &mut state,
        ArcToken {
            rx: 0.0,
            ry: 10.0,
            rotation_degrees: 0.0,
            large_arc: 0.0,
            sweep: 1.0,
            x: 10.0,
            y: 0.0,
            relative: false,
        },
        CountRule::SourcePlusOne,
    )?;
    if line["branch"] != "line" || state.points.last() != Some(&[10.0, 0.0]) {
        return Err("degenerate A-as-L check".into());
    }
    let mut state = PathState::move_to(0.0, 0.0)?;
    let corrected = append_arc(
        &mut state,
        ArcToken {
            rx: 1.0,
            ry: 1.0,
            rotation_degrees: 0.0,
            large_arc: 0.0,
            sweep: 1.0,
            x: 10.0,
            y: 0.0,
            relative: false,
        },
        CountRule::SourcePlusOne,
    )?;
    if corrected["radius"][0].as_f64().unwrap_or(0.0) <= 1.0
        || corrected["radius"][1].as_f64().unwrap_or(0.0) <= 1.0
    {
        return Err("radius correction check".into());
    }
    let mut state = PathState::move_to(0.0, 0.0)?;
    append_arc(
        &mut state,
        ArcToken {
            rx: 8.0,
            ry: 15.0,
            rotation_degrees: 31.0,
            large_arc: 1.0,
            sweep: 0.0,
            x: 17.0,
            y: 9.0,
            relative: false,
        },
        CountRule::SourcePlusOne,
    )?;
    let stored = *state.points.last().ok_or("missing stored arc point")?;
    if stored == state.cursor {
        return Err("separate cursor check".into());
    }
    state.close()?;
    if groups(&state.points)?.last().map(|group| group[0]) != Some(stored)
        || state.cursor != [0.0, 0.0]
    {
        return Err("stored-end close check".into());
    }
    let mut state = PathState::move_to(0.0, 0.0)?;
    let threshold = append_arc(
        &mut state,
        ArcToken {
            rx: 10.0,
            ry: 10.0,
            rotation_degrees: 0.0,
            large_arc: 1e-6,
            sweep: 1.0,
            x: 10.0,
            y: 10.0,
            relative: false,
        },
        CountRule::SourcePlusOne,
    )?;
    if threshold["segments"] != 2 {
        return Err("flag threshold check".into());
    }
    let mut state = PathState::move_to(0.0, 0.0)?;
    if append_arc(
        &mut state,
        ArcToken {
            rx: f64::NAN,
            ry: 1.0,
            rotation_degrees: 0.0,
            large_arc: 0.0,
            sweep: 1.0,
            x: 1.0,
            y: 1.0,
            relative: false,
        },
        CountRule::SourcePlusOne,
    )
    .is_ok()
    {
        return Err("nonfinite token admitted".into());
    }
    Ok(())
}

pub fn case_report(data: &Value) -> Result<Value> {
    let start = data
        .get("start")
        .and_then(Value::as_array)
        .ok_or("case needs start [x,y]")?;
    if start.len() != 2 {
        return Err("case needs start [x,y]".into());
    }
    let x = start[0].as_f64().ok_or("invalid start x")?;
    let y = start[1].as_f64().ok_or("invalid start y")?;
    let mut state = PathState::move_to(x, y)?;
    let token = ArcToken::from_json(data.get("arc").ok_or("case needs arc token")?)?;
    let rule_name = match data.get("count_rule") {
        Some(value) => value.as_str().ok_or("count_rule must be a string")?,
        None => "source_plus_one",
    };
    let rule = CountRule::parse(rule_name)?;
    let arc = append_arc(&mut state, token, rule)?;
    let stored_end = *state.points.last().ok_or("missing stored arc point")?;
    let cursor_after_arc = state.cursor;
    let close = match data.get("close") {
        Some(value) => value.as_bool().ok_or("close must be boolean")?,
        None => false,
    };
    if close {
        state.close()?;
    }
    let grouped = groups(&state.points)?;
    let include_uniform = match data.get("uniform") {
        Some(value) => value.as_bool().ok_or("uniform must be boolean")?,
        None => false,
    };
    let sample = if include_uniform {
        Some(uniform(&state.points)?)
    } else {
        None
    };
    Ok(
        json!({"arc":arc,"arc_stored_end_before_Z":stored_end,"path_cursor_after_arc":cursor_after_arc,
        "path_cursor_final":state.cursor,"controls":state.points,"group_count":grouped.len(),
        "uniform":sample}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn source_sanity_and_refusals() {
        self_test().unwrap();
        assert!(CountRule::parse("unknown").is_err());
        let mut state = PathState::move_to(0.0, 0.0).unwrap();
        assert!(
            append_arc(
                &mut state,
                ArcToken {
                    rx: 1e100,
                    ry: 1.0,
                    rotation_degrees: 0.0,
                    large_arc: 0.0,
                    sweep: 1.0,
                    x: 1.0,
                    y: 1.0,
                    relative: false
                },
                CountRule::SourcePlusOne
            )
            .is_err()
        );
    }
}
