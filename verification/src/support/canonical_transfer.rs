//! Independent checker for the admitted one-contour 1% / 16 mm/s Process transfer.
//! Geometry is derived from the document, never from the captured task archive.
use super::arc_model;
use super::conic_selector;
use super::spaced_model;
use super::transfer_archive;

use regex::Regex;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    io::{Cursor, Write},
    sync::LazyLock,
};
use zip::{ZipWriter, write::SimpleFileOptions};

type Result<T> = std::result::Result<T, String>;
type Point = [f32; 2];
type Group = [Point; 4];
pub const MAX_INPUT: usize = 1024 * 1024;
const TOL: f64 = 0.00051;
const VECTOR_CONFIG: &str =
    "# blockConfig={\"powerFactor\":0.01,\"offset\":{\"x\":0,\"y\":0},\"useOffset\":true}";
const MEMBERS: [&str; 2] = ["1-laser_gcode.txt", "describe.json"];
static MOTION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\AG([01])X(-?(?:[0-9]+(?:\.[0-9]*)?|\.[0-9]+))Y(-?(?:[0-9]+(?:\.[0-9]*)?|\.[0-9]+))(?:S([0-9]+)F([0-9]+))?\z").unwrap()
});
static OUTSIDE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^G1\s*X").unwrap());
fn descriptor() -> Value {
    json!({"task_total":1,"task_list":["t_0"],"t_0":{"cycle_num":1,"tool_type":"Laser","file_name":MEMBERS[0]}})
}
fn sha(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn number(v: &Value) -> Result<f64> {
    v.as_f64()
        .filter(|v| v.is_finite())
        .ok_or_else(|| "expected finite numeric value".into())
}
fn point(v: &Value) -> Result<[f64; 2]> {
    Ok([number(&v["x"])?, number(&v["y"])?])
}
fn f32_checked(v: f64) -> Result<f32> {
    let f = v as f32;
    if f.is_finite() {
        Ok(f)
    } else {
        Err("Float32 staging overflow".into())
    }
}
fn f(v: f32) -> Result<f32> {
    f32_checked(f64::from(v))
}
fn exact_keys(v: &Value, keys: &[&str]) -> bool {
    v.as_object().is_some_and(|v| {
        v.keys().map(String::as_str).collect::<BTreeSet<_>>() == keys.iter().copied().collect()
    })
}
#[derive(Clone, Copy)]
struct Transform {
    sx: f64,
    sy: f64,
    kx: f64,
    ky: f64,
    tx: f64,
    ty: f64,
}
impl Transform {
    fn parse(v: &Value) -> Result<Self> {
        Ok(Self {
            sx: number(&v["scale_x"])?,
            sy: number(&v["scale_y"])?,
            kx: v.get("skew_x").map(number).transpose()?.unwrap_or(0.),
            ky: v.get("skew_y").map(number).transpose()?.unwrap_or(0.),
            tx: number(&v["translate_x"])?,
            ty: number(&v["translate_y"])?,
        })
    }
    fn vector(self, p: [f64; 2]) -> [f64; 2] {
        [
            self.sx * p[0] + self.kx * p[1],
            self.ky * p[0] + self.sy * p[1],
        ]
    }
    fn world(self, p: [f64; 2]) -> [f64; 2] {
        let v = self.vector(p);
        [v[0] + self.tx, v[1] + self.ty]
    }
    fn stage(self, p: &Value, world64: &mut Vec<[f64; 2]>) -> Result<Point> {
        let p = self.world(point(p)?);
        if p.iter().any(|v| !v.is_finite()) {
            return Err("nonfinite transformed point".into());
        }
        world64.push(p);
        Ok([f32_checked(p[0])?, f32_checked(p[1])?])
    }
}
fn is_straight(group: &Group) -> Result<bool> {
    let [p0, p1, p2, p3] = *group;
    let dx = f(p3[0] - p0[0])?;
    let dy = f(p3[1] - p0[1])?;
    let tol = 0.00101_f32;
    if !(tol <= dx.abs() || tol <= dy.abs()) {
        return Ok(false);
    }
    let departure = |p: Point| -> Result<f32> {
        if dx.abs() <= dy.abs() {
            f(p[0] - f(f(f(f(p[1] - p0[1])? * dx)? / dy)? + p0[0])?)
        } else {
            f(p[1] - f(f(f(f(p[0] - p0[0])? * dy)? / dx)? + p0[1])?)
        }
    };
    Ok(departure(p1)?.abs() < tol && departure(p2)?.abs() < tol)
}
fn arc_and_close(
    geometry: &Value,
    tr_value: &Value,
    tr: Transform,
    start: Point,
    world64: &mut Vec<[f64; 2]>,
) -> Result<(Vec<Group>, Value)> {
    if !exact_keys(geometry, &["start", "segments"]) {
        return Err("Arc geometry carries unsupported fields".into());
    }
    let arc = &geometry["segments"][0];
    let closing = &geometry["segments"][1];
    if !exact_keys(
        arc,
        &[
            "kind",
            "center",
            "axis_u",
            "axis_v",
            "start_angle",
            "sweep_angle",
            "to",
        ],
    ) {
        return Err("Arc segment fields changed".into());
    }
    if !exact_keys(closing, &["kind", "to"]) || closing["kind"] != "line" {
        return Err("Arc must have one explicit closing Line".into());
    }
    let start_local = point(&geometry["start"])?;
    let end_local = point(&arc["to"])?;
    if point(&closing["to"])? != start_local {
        return Err("closing Line does not return to authored Arc start".into());
    }
    let center = point(&arc["center"])?;
    let u_local = point(&arc["axis_u"])?;
    let v_local = point(&arc["axis_v"])?;
    let angle = number(&arc["start_angle"])?;
    let sweep = number(&arc["sweep_angle"])?;
    if (sweep.abs() - std::f64::consts::FRAC_PI_2).abs() > 1e-9 {
        return Err("only one authored quarter Arc is qualified".into());
    }
    let allowed = [
        "scale_x",
        "scale_y",
        "translate_x",
        "translate_y",
        "skew_x",
        "skew_y",
    ];
    if tr_value.as_object().is_none_or(|v| {
        v.keys().any(|k| !allowed.contains(&k.as_str())) || v.values().any(|v| number(v).is_err())
    }) {
        return Err("Arc transform fields changed".into());
    }
    if tr.sx * tr.sy - tr.kx * tr.ky <= 0. {
        return Err("Arc affine determinant is not positive".into());
    }
    let ideal = |a: f64| {
        [
            u_local[0].mul_add(a.cos(), v_local[0].mul_add(a.sin(), center[0])),
            u_local[1].mul_add(a.cos(), v_local[1].mul_add(a.sin(), center[1])),
        ]
    };
    let residual = [
        (ideal(angle), start_local),
        (ideal(angle + sweep), end_local),
    ]
    .iter()
    .map(|(p, q)| (p[0] - q[0]).hypot(p[1] - q[1]))
    .fold(0_f64, f64::max);
    if residual > 1e-9 {
        return Err(format!("authored Arc endpoints inconsistent: {residual}"));
    }
    let u = tr.vector(u_local);
    let v = tr.vector(v_local);
    let scale = u.into_iter().chain(v).map(f64::abs).fold(0_f64, f64::max);
    if !scale.is_finite() || scale == 0. {
        return Err("invalid world Arc axes".into());
    }
    let [ux, uy] = u.map(|x| x / scale);
    let [vx, vy] = v.map(|x| x / scale);
    let a = ux.mul_add(ux, vx * vx);
    let b = ux.mul_add(uy, vx * vy);
    let c = uy.mul_add(uy, vy * vy);
    let discriminant = (a - c).hypot(2. * b);
    let major2 = (a + c + discriminant) * 0.5;
    let det = ux.mul_add(vy, -uy * vx);
    if major2 <= 0. || det == 0. {
        return Err("degenerate authored world Arc".into());
    }
    let major = scale * major2.sqrt();
    let minor = scale * det.abs() / major2.sqrt();
    let rotation = if discriminant <= 64. * f64::EPSILON {
        0.
    } else {
        0.5 * (2. * b).atan2(a - c).to_degrees()
    };
    if !major.is_finite()
        || major <= 0.
        || !minor.is_finite()
        || minor <= 0.
        || !rotation.is_finite()
    {
        return Err("nonfinite world Arc token".into());
    }
    let world_start = tr.world(start_local);
    let world_end = tr.world(end_local);
    if [f32_checked(world_start[0])?, f32_checked(world_start[1])?] != start {
        return Err("authored world Arc start disagrees with staged parser start".into());
    }
    if world_start == world_end || sweep.abs() > std::f64::consts::TAU - 1e-7 {
        return Err("split authored Arc is outside this transfer fixture".into());
    }
    let large = sweep.abs() > std::f64::consts::PI;
    let direction = (det > 0.) == (sweep > 0.);
    if large || !direction {
        return Err("quarter source flags changed from A 0 1".into());
    }
    let mut state = arc_model::PathState::move_to(f64::from(start[0]), f64::from(start[1]))?;
    let end = tr.stage(&arc["to"], world64)?;
    let detail = arc_model::append_arc(
        &mut state,
        arc_model::ArcToken {
            rx: major,
            ry: minor,
            rotation_degrees: rotation,
            large_arc: f64::from(large),
            sweep: f64::from(direction),
            x: f64::from(end[0]),
            y: f64::from(end[1]),
            relative: false,
        },
        arc_model::CountRule::SourcePlusOne,
    )?;
    let segment_count = detail["segments"]
        .as_u64()
        .ok_or("missing Arc segment count")? as usize;
    if detail["branch"] != "arc" || segment_count < 1 {
        return Err("authored Arc did not stage as native A".into());
    }
    let stored_end = *state.points.last().ok_or("empty Arc points")?;
    let parser_end = state.cursor;
    let close = tr.stage(&closing["to"], world64)?;
    if close != start {
        return Err("closing Line no longer meets staged start".into());
    }
    state.line_to(f64::from(close[0]), f64::from(close[1]))?;
    let groups = arc_model::groups(&state.points)?;
    if groups.len() != segment_count + 1
        || groups.last().ok_or("empty Arc groups")?[0] != stored_end
    {
        return Err("Arc expansion and Z line are not contiguous".into());
    }
    Ok((
        groups,
        json!({"arc_world_token":[major,minor,rotation,u8::from(large),u8::from(direction),world_end[0],world_end[1]],"arc_segment_count":segment_count,"arc_stored_end_f32":stored_end,"arc_parser_end_f32":parser_end,"arc_model_uniform":arc_model::uniform(&state.points)?}),
    ))
}
fn route(decision: &Value) -> Result<(&'static str, String)> {
    let reason = decision["reason"]
        .as_str()
        .ok_or("missing selector reason")?;
    let mode = match (decision["accepted"].as_bool(), reason) {
        (Some(true), "within_bound") => "spaced",
        (Some(false), "fit_refused" | "non_elliptic_discriminant" | "residual_exceeds_bound") => {
            "uniform"
        }
        _ => return Err("curved-only routing not source-qualified".into()),
    };
    Ok((mode, reason.to_owned()))
}
pub fn expected(document: &[u8]) -> Result<Value> {
    expected_with_recipe(document, Recipe::Canonical)
}
fn expected_with_recipe(document: &[u8], recipe: Recipe) -> Result<Value> {
    expected_with_selector(document, recipe, &|groups| {
        conic_selector::classify(groups, conic_selector::DEFAULT_BOUND)
    })
}

fn expected_with_selector(
    document: &[u8],
    recipe: Recipe,
    selector: &dyn Fn(&[Group]) -> Result<Value>,
) -> Result<Value> {
    if document.len() > MAX_INPUT {
        return Err("document exceeds 1 MiB".into());
    }
    let doc: Value = serde_json::from_slice(document).map_err(|e| e.to_string())?;
    let shapes = doc["shapes"].as_array().ok_or("missing shapes")?;
    let bindings = doc["processing_settings"]
        .as_array()
        .ok_or("missing processing settings")?;
    if shapes.len() != 1 || bindings.len() != 1 {
        return Err("authored document does not contain one contour and one binding".into());
    }
    let shape = &shapes[0];
    let binding = &bindings[0];
    if shape["kind"] != "curve_path"
        || shape.get("id").is_none()
        || shape["id"] != binding["shape_id"]
    {
        return Err("authored contour binding changed".into());
    }
    if binding["active_operation"] != "cut" {
        return Err("captured journey was not active Cut".into());
    }
    let cut = &binding["cut"]["settings"];
    let (power, speed, _, _) = recipe.settings();
    if number(&cut["power_percent"])? != power
        || number(&cut["speed_mm_s"])? != speed
        || number(&cut["passes"])? != 1.
    {
        return Err(format!(
            "active Cut settings differ from admitted {power}%, {speed} mm/s, one pass"
        ));
    }
    if recipe == Recipe::Birch1137 {
        validate_birch(&doc, binding)?;
    }
    let geometry = &shape["geometry"];
    let segments = geometry["segments"].as_array().ok_or("missing segments")?;
    let kinds = segments
        .iter()
        .map(|s| s["kind"].as_str().ok_or("missing segment kind"))
        .collect::<std::result::Result<Vec<_>, _>>()?;
    if !matches!(
        kinds.as_slice(),
        ["line", "cubic"] | ["cubic"] | ["cubic", "cubic"] | ["arc", "line"]
    ) {
        return Err("expected C, C/C, L/C, or one quarter Arc plus closing Line".into());
    }
    let tr = Transform::parse(&shape["transform"])?;
    let mut world64 = Vec::new();
    let start = tr.stage(&geometry["start"], &mut world64)?;
    let mut current = start;
    let mut groups = Vec::new();
    let mut arc_projection = Value::Null;
    if kinds == ["arc", "line"] {
        (groups, arc_projection) =
            arc_and_close(geometry, &shape["transform"], tr, start, &mut world64)?;
    } else {
        for segment in segments {
            if segment["kind"] == "line" {
                let end = tr.stage(&segment["to"], &mut world64)?;
                let delta = [
                    f(f(end[0] - current[0])? / 3.)?,
                    f(f(end[1] - current[1])? / 3.)?,
                ];
                let c1 = [f(current[0] + delta[0])?, f(current[1] + delta[1])?];
                let c2 = [f(end[0] - delta[0])?, f(end[1] - delta[1])?];
                groups.push([current, c1, c2, end]);
                current = end;
            } else {
                let c1 = tr.stage(&segment["control1"], &mut world64)?;
                let c2 = tr.stage(&segment["control2"], &mut world64)?;
                let end = tr.stage(&segment["to"], &mut world64)?;
                groups.push([current, c1, c2, end]);
                current = end;
            }
        }
    }
    let straight = groups.iter().map(is_straight).collect::<Result<Vec<_>>>()?;
    if groups.windows(2).any(|g| g[0][3] != g[1][0]) {
        return Err("staged cubic groups are not contiguous".into());
    }
    let (sample_mode, selector_reason) = if kinds == ["arc", "line"] {
        let mut required = vec![false; groups.len() - 1];
        required.push(true);
        if straight != required {
            return Err("Arc/Z straight classification changed".into());
        }
        let decision = selector(&groups)?;
        if decision["accepted"] != false || decision["reason"] != "straight_group" {
            return Err("Arc/Z selector result is not source-qualified".into());
        }
        ("uniform", "straight_group".to_owned())
    } else if kinds == ["line", "cubic"] {
        if straight != [true, false] {
            return Err("L/C uniform branch premise changed".into());
        }
        ("uniform", "straight_group".to_owned())
    } else {
        if straight.iter().any(|v| *v) {
            return Err("curved-only branch contains a straight group".into());
        }
        route(&selector(&groups)?)?
    };
    let (raw, parameters): (Vec<Point>, Vec<Value>) = if sample_mode == "spaced" {
        let spaced = spaced_model::sample(&groups, 0.1, 256)?;
        if spaced["straight"] != json!(straight) {
            return Err("source models disagree on straight classification".into());
        }
        (
            serde_json::from_value(spaced["points"].clone()).map_err(|e| e.to_string())?,
            serde_json::from_value(spaced["params"].clone()).map_err(|e| e.to_string())?,
        )
    } else {
        let mut raw = vec![start];
        let mut parameters = vec![json!([0, 0.0])];
        let mut anchor = start;
        for (index, (group, line)) in groups.iter().zip(&straight).enumerate() {
            if *line {
                raw.push(group[3]);
                parameters.push(json!([index, 1.0]));
                continue;
            }
            for i in 0..=256 {
                let t = i as f64 / 256.;
                let u = 1. - t;
                let w = [u * u * u, u * 3. * u * t, u * 3. * t * t, t * t * t];
                let mut p = [0.; 2];
                for axis in 0..2 {
                    p[axis] = f32_checked(
                        f64::from(group[1][axis]) * w[1]
                            + f64::from(group[0][axis]) * w[0]
                            + f64::from(group[2][axis]) * w[2]
                            + f64::from(group[3][axis]) * w[3],
                    )?;
                }
                if i == 256
                    || f(anchor[0] - p[0])?.abs() > 0.1_f32
                    || f(anchor[1] - p[1])?.abs() > 0.1_f32
                {
                    raw.push(p);
                    parameters.push(json!([index, t]));
                    anchor = p;
                }
            }
        }
        (raw, parameters)
    };
    let mut dedup = vec![raw[0]];
    let mut dedup_parameters = vec![parameters[0].clone()];
    for (p, param) in raw.iter().zip(&parameters).skip(1) {
        if dedup.last() != Some(p) {
            dedup.push(*p);
            dedup_parameters.push(param.clone());
        }
    }
    if !arc_projection.is_null() {
        let model = arc_projection
            .as_object_mut()
            .unwrap()
            .remove("arc_model_uniform")
            .ok_or("missing Arc sample")?;
        if model["straight"] != json!(straight)
            || model["raw"] != json!(raw)
            || model["deduplicated"] != json!(dedup)
        {
            return Err("independent Arc sampler disagrees with local uniform staging".into());
        }
        if dedup.last() != dedup.first() {
            return Err("Arc/Line contour is not exactly closed".into());
        }
        let cost = |p: Point| -> Result<f32> {
            let x = f(p[0] - 0.)?;
            let y = f(p[1] - 0.)?;
            f(f(x * x)? + f(y * y)?)
        };
        let first = cost(dedup[0])?;
        if first >= 1e9_f32 {
            return Err("Default closed routing would rotate this Arc fixture".into());
        }
        for p in &dedup[1..dedup.len() - 1] {
            if cost(*p)? < first {
                return Err("Default closed routing would rotate this Arc fixture".into());
            }
        }
        arc_projection["default_entry_index"] = json!(0);
        arc_projection["default_entry_cost_f32"] = json!(first);
    }
    let machine = dedup
        .iter()
        .map(|p| [((p[0] - 0.) * 1.), ((p[1] - 0.) * 1.)])
        .collect::<Vec<_>>();
    Ok(
        json!({"g0":machine[0],"g1":machine[1..],"raw_count":raw.len(),"g1_count":machine.len()-1,"groups":groups,"straight_classified":straight,"selector_reason":selector_reason,"sample_mode":sample_mode,"parameters":dedup_parameters,"world64":world64,"document_sha256":sha(document),"arc_projection":arc_projection}),
    )
}
pub fn archive_members(archive: &[u8]) -> Result<(Vec<u8>, Vec<u8>)> {
    transfer_archive::members(archive)
}

type Motion = (Vec<[f64; 2]>, Vec<[f64; 2]>);
// Match Python str.splitlines(), including lone CR and Unicode separators.
// CRLF is one boundary; a terminal separator does not add an empty line.
fn split_lines(text: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let mut start = 0;
    let mut chars = text.char_indices().peekable();
    while let Some((index, ch)) = chars.next() {
        if matches!(
            ch,
            '\n' | '\r'
                | '\u{b}'
                | '\u{c}'
                | '\u{1c}'
                | '\u{1d}'
                | '\u{1e}'
                | '\u{85}'
                | '\u{2028}'
                | '\u{2029}'
        ) {
            lines.push(&text[start..index]);
            start = index + ch.len_utf8();
            if ch == '\r' && chars.peek().is_some_and(|(_, next)| *next == '\n') {
                let (index, _) = chars.next().unwrap();
                start = index + 1;
            }
        }
    }
    if start < text.len() {
        lines.push(&text[start..]);
    }
    lines
}
fn parse_motion(program: &[u8], recipe: Recipe) -> Result<Motion> {
    let text = std::str::from_utf8(program).map_err(|e| e.to_string())?;
    let lines = split_lines(text);
    let vector_config = recipe.vector_config();
    if recipe == Recipe::Birch1137
        && lines
            .iter()
            .filter(|line| line.starts_with("# blockConfig=") && line.contains("\"powerFactor\""))
            .count()
            != 1
    {
        return Err("Birch requires exactly one powered vector configuration".into());
    }
    if lines.iter().filter(|l| **l == vector_config).count() != 1
        || lines.iter().filter(|l| **l == "# motion_end").count() != 1
    {
        return Err("expected one powered vector block and motion end".into());
    }
    let start = lines.iter().position(|l| *l == vector_config).unwrap() + 1;
    let stop = lines.iter().position(|l| *l == "# motion_end").unwrap();
    if start >= stop {
        return Err("vector block ordering changed".into());
    }
    let body = lines[start..stop]
        .iter()
        .filter(|l| !l.is_empty())
        .copied()
        .collect::<Vec<_>>();
    if body.len() < 4 || body[1] != "G0Z10.000" {
        return Err("vector body lacks G0/Z10/G0/G1 sequence".into());
    }
    if lines[..start]
        .iter()
        .chain(&lines[stop..])
        .any(|l| l.starts_with("G0X") || OUTSIDE.is_match(l))
    {
        return Err("XY cut motion outside sole vector block".into());
    }
    let mut g0 = Vec::new();
    let mut g1 = Vec::new();
    for (index, line) in [body[0], body[2]]
        .into_iter()
        .chain(body[3..].iter().copied())
        .enumerate()
    {
        let m = MOTION
            .captures(line)
            .ok_or_else(|| format!("unexpected vector motion/opcode: {line:?}"))?;
        let power = m.get(4).map(|v| v.as_str());
        let feed = m.get(5).map(|v| v.as_str());
        let p = [
            m[2].parse::<f64>().map_err(|e| e.to_string())?,
            m[3].parse::<f64>().map_err(|e| e.to_string())?,
        ];
        if p.iter().any(|v| !v.is_finite()) {
            return Err("nonfinite motion coordinate".into());
        }
        if index < 2 {
            if &m[1] != "0" || power.is_some() {
                return Err("rapid move changed or became powered".into());
            }
            g0.push(p);
        } else {
            if &m[1] != "1" {
                return Err("extra rapid move or powered bridge".into());
            }
            let (_, _, expected_power, expected_feed) = recipe.settings();
            if index == 2 && (power, feed) != (Some(expected_power), Some(expected_feed)) {
                return Err(format!(
                    "first G1 must carry S{expected_power}F{expected_feed}"
                ));
            }
            if index > 2 && power.is_some() {
                return Err("extra powered run/modal reset".into());
            }
            g1.push(p);
        }
    }
    if g0.len() != 2 || g1.is_empty() {
        return Err("wrong rapid or powered move count".into());
    }
    Ok((g0, g1))
}
pub fn verify(archive: &[u8], document: &[u8]) -> Result<Value> {
    verify_with_recipe(archive, document, Recipe::Canonical)
}
pub fn verify_with_recipe(archive: &[u8], document: &[u8], recipe: Recipe) -> Result<Value> {
    let prediction = expected_with_recipe(document, recipe)?;
    let (program, description) = archive_members(archive)?;
    let (g0, g1) = parse_motion(&program, recipe)?;
    let expected_g1: Vec<[f64; 2]> =
        serde_json::from_value(prediction["g1"].clone()).map_err(|e| e.to_string())?;
    let start: [f64; 2] =
        serde_json::from_value(prediction["g0"].clone()).map_err(|e| e.to_string())?;
    if g1.len() != expected_g1.len() {
        return Err(format!("G1 count {} != {}", g1.len(), expected_g1.len()));
    }
    let err = |p: [f64; 2], q: [f64; 2]| (p[0] - q[0]).abs().max((p[1] - q[1]).abs());
    let g0_err = g0.iter().map(|p| err(*p, start)).fold(0_f64, f64::max);
    let g1_err = g1
        .iter()
        .zip(&expected_g1)
        .map(|(p, q)| err(*p, *q))
        .fold(0_f64, f64::max);
    if g0_err.max(g1_err) > TOL {
        return Err(format!(
            "source-derived coordinate mismatch: G0 {g0_err}, G1 {g1_err}"
        ));
    }
    let mut report = json!({"status":"source_derived_transfer_match","archive_bytes":archive.len(),"archive_sha256":sha(archive),"program_bytes":program.len(),"program_sha256":sha(&program),"descriptor_sha256":sha(&description),"document_sha256":prediction["document_sha256"],"g0_count":g0.len(),"g1_count":g1.len(),"raw_point_count":prediction["raw_count"],"straight_classified":prediction["straight_classified"],"selector_reason":prediction["selector_reason"],"sample_mode":prediction["sample_mode"],"arc_projection":prediction["arc_projection"],"g0_max_error_mm":g0_err,"g1_max_error_mm":g1_err,"coordinate_tolerance_mm_per_axis":TOL,"qualification":"captured simulator transfer at authored Cut coordinates; source-derived native model, no native output or physical claim"});
    if recipe == Recipe::Birch1137 {
        report["admitted_recipe"] = json!({"name":"birch1137","variant_id":1087248,"material_id":1137,"power_percent":90,"speed_mm_s":6,"passes":1,"power_s":900,"feed_f":360,"power_factor":0.9,"distance_mm":10,"offset_mm":[0,0],"fixture_sha256":BIRCH_FIXTURE_SHA});
        report["qualification"] = json!(
            "captured simulator vector block at authored Birch1137 Cut coordinates; independently checked geometry, S900/F360, powerFactor0.9, Distance10, zero offsets and one-cycle descriptor; source-derived mapping, no new Studio output or physical claim"
        );
        report["limits"] = json!([
            "setup and tail command semantics are not qualified by this vector-block checker",
            "inherited modal setup, including malformed or altered absolute/relative mode, is unqualified; a vector-block match is not a whole-job acceptance",
            "Distance10 is checked in emitted G0Z; saved document does not retain live Distance",
            "inactive Score and Fill profiles and material accessory recommendations are not emitted or qualified"
        ]);
        report["mapping_evidence"] = json!([
            "docs/design/specs/draft/STUDIO-07-native-planning.md:89",
            "docs/design/specs/draft/STUDIO-04-processing-materials.md:40",
            "docs/design/specs/approved/JOB-008-planar-job-assembly.md:41"
        ]);
    }
    Ok(report)
}
fn package(program: &[u8], description: &Value, extra: bool) -> Result<Vec<u8>> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (name, bytes) in [
        (MEMBERS[0], program.to_vec()),
        (
            MEMBERS[1],
            serde_json::to_vec(description).map_err(|e| e.to_string())?,
        ),
    ] {
        zip.start_file(name, options).map_err(|e| e.to_string())?;
        zip.write_all(&bytes).map_err(|e| e.to_string())?;
    }
    if extra {
        zip.start_file("extra.txt", options)
            .map_err(|e| e.to_string())?;
        zip.write_all(b"unexpected").map_err(|e| e.to_string())?;
    }
    Ok(zip.finish().map_err(|e| e.to_string())?.into_inner())
}
fn synthetic_archive(prediction: &Value, lines: &[String]) -> Result<Vec<u8>> {
    let start = lines
        .iter()
        .position(|l| l == VECTOR_CONFIG)
        .ok_or("missing vector config")?
        + 1;
    let stop = lines
        .iter()
        .position(|l| l == "# motion_end")
        .ok_or("missing motion end")?;
    let x = number(&prediction["g0"][0])?;
    let y = number(&prediction["g0"][1])?;
    let mut motion = vec![
        format!("G0X{x:.3}Y{y:.3}"),
        "G0Z10.000".into(),
        format!("G0X{x:.3}Y{y:.3}"),
    ];
    for (i, p) in prediction["g1"]
        .as_array()
        .ok_or("missing predicted G1")?
        .iter()
        .enumerate()
    {
        motion.push(format!(
            "G1X{:.3}Y{:.3}{}",
            number(&p[0])?,
            number(&p[1])?,
            if i == 0 { "S10F960" } else { "" }
        ));
    }
    let joined = lines[..start]
        .iter()
        .chain(&motion)
        .chain(&lines[stop..])
        .cloned()
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    package(joined.as_bytes(), &descriptor(), false)
}
fn cubic_document(template: &Value, groups: &[[[f64; 2]; 4]]) -> Value {
    let p = |p: [f64; 2]| json!({"x":p[0],"y":p[1]});
    let mut doc = template.clone();
    doc["shapes"][0]["geometry"] = json!({"start":p(groups[0][0]),"segments":groups.iter().map(|g|json!({"kind":"cubic","control1":p(g[1]),"control2":p(g[2]),"to":p(g[3])})).collect::<Vec<_>>()});
    doc["shapes"][0]["transform"] =
        json!({"scale_x":1.0,"scale_y":1.0,"translate_x":0.0,"translate_y":0.0});
    doc
}
pub fn self_test(archive: &[u8], document: &[u8]) -> Result<Value> {
    let baseline = verify(archive, document)?;
    let (program, _) = archive_members(archive)?;
    let text = std::str::from_utf8(&program).map_err(|e| e.to_string())?;
    let lines = split_lines(text)
        .into_iter()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    let indices = lines
        .iter()
        .enumerate()
        .filter_map(|(i, l)| l.starts_with("G1X").then_some(i))
        .collect::<Vec<_>>();
    let middle = indices[indices.len() / 2];
    let changed = |lines: Vec<String>| (lines.join("\n") + "\n").into_bytes();
    let mut coordinate = lines.clone();
    coordinate[middle] = coordinate[middle].replacen('X', "X1", 1);
    let mut missing = lines.clone();
    missing.remove(middle);
    let mut extra = lines.clone();
    extra.insert(middle, extra[middle].clone());
    let mut bridge = lines.clone();
    bridge.insert(middle, "G0X0Y0".into());
    let mut cycles = descriptor();
    cycles["t_0"]["cycle_num"] = json!(2);
    let mut members = descriptor();
    members["t_0"]["file_name"] = json!("other.txt");
    let mutations = vec![
        (
            "power",
            package(
                text.replacen("S10F960", "S11F960", 1).as_bytes(),
                &descriptor(),
                false,
            )?,
        ),
        (
            "coordinate",
            package(&changed(coordinate), &descriptor(), false)?,
        ),
        (
            "missing_g1",
            package(&changed(missing), &descriptor(), false)?,
        ),
        ("extra_g1", package(&changed(extra), &descriptor(), false)?),
        (
            "powered_bridge",
            package(&changed(bridge), &descriptor(), false)?,
        ),
        ("descriptor_cycles", package(&program, &cycles, false)?),
        ("descriptor_members", package(&program, &members, false)?),
        ("extra_member", package(&program, &descriptor(), true)?),
    ];
    let mut rejected = Vec::new();
    for (name, candidate) in mutations {
        if candidate == archive || verify(&candidate, document).is_ok() {
            return Err(format!("mutation ineffective or accepted: {name}"));
        }
        rejected.push(name);
    }
    let template: Value = serde_json::from_slice(document).map_err(|e| e.to_string())?;
    let group = conic_selector::fixtures()
        .into_iter()
        .find(|(name, _)| *name == "rejected_nonellipse_fractional_asymmetric_c")
        .ok_or("missing selector fixture")?
        .1[0]
        .map(|p| p.map(f64::from));
    let single = expected(
        &serde_json::to_vec(&cubic_document(&template, &[group])).map_err(|e| e.to_string())?,
    )?;
    if single["g1_count"] != 256
        || single["straight_classified"] != json!([false])
        || single["selector_reason"] != "non_elliptic_discriminant"
    {
        return Err("source single-C uniform prediction changed".into());
    }
    let fixture: Value = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../tests/fixtures/evidence/studio-discovery/native-spaced-accepted-20261016/order/expected.json"
    )))
    .map_err(|e| e.to_string())?;
    let groups: Vec<[[f64; 2]; 4]> =
        serde_json::from_value(fixture["original_world_f64_groups"].clone())
            .map_err(|e| e.to_string())?;
    let accepted_bytes =
        serde_json::to_vec(&cubic_document(&template, &groups)).map_err(|e| e.to_string())?;
    let accepted = expected(&accepted_bytes)?;
    if accepted["sample_mode"] != "spaced"
        || accepted["selector_reason"] != "within_bound"
        || accepted["g1_count"] != 11
        || accepted["g1"] != fixture["variants"]["spaced_raw"]["g1_machine"]
    {
        return Err("source accepted two-C spaced prediction changed".into());
    }
    let synthetic = verify(&synthetic_archive(&accepted, &lines)?, &accepted_bytes)?;
    if synthetic["sample_mode"] != "spaced" || synthetic["g1_count"] != 11 {
        return Err("synthetic accepted two-C transfer not verified".into());
    }
    let mut arc = template;
    arc["shapes"][0]["geometry"] = json!({"start":{"x":0.0,"y":0.0},"segments":[{"kind":"arc","center":{"x":0.0,"y":10.0},"axis_u":{"x":10.0,"y":0.0},"axis_v":{"x":0.0,"y":10.0},"start_angle":-std::f64::consts::FRAC_PI_2,"sweep_angle":std::f64::consts::FRAC_PI_2,"to":{"x":10.0,"y":10.0}},{"kind":"line","to":{"x":0.0,"y":0.0}}]});
    arc["shapes"][0]["transform"] =
        json!({"scale_x":1.0,"scale_y":1.0,"translate_x":32.25,"translate_y":50.125});
    let arc_bytes = serde_json::to_vec(&arc).map_err(|e| e.to_string())?;
    let arc_prediction = expected(&arc_bytes)?;
    if arc_prediction["g1_count"] != 125
        || arc_prediction["straight_classified"] != json!([false, false, true])
        || arc_prediction["selector_reason"] != "straight_group"
        || arc_prediction["arc_projection"]["default_entry_index"] != 0
    {
        return Err("shifted quarter Arc plus closing Line prediction changed".into());
    }
    let arc_result = verify(&synthetic_archive(&arc_prediction, &lines)?, &arc_bytes)?;
    if arc_result["g1_count"] != 125 || number(&arc_result["g1_max_error_mm"])? > TOL {
        return Err("synthetic shifted Arc transfer not verified".into());
    }
    let mut refused_arc = Vec::new();
    for name in [
        "missing_close",
        "wrong_close",
        "wrong_end",
        "wrong_sweep",
        "unknown_field",
    ] {
        let mut mutated = arc.clone();
        let g = &mut mutated["shapes"][0]["geometry"];
        match name {
            "missing_close" => {
                g["segments"].as_array_mut().unwrap().pop();
            }
            "wrong_close" => g["segments"][1]["to"]["x"] = json!(0.1),
            "wrong_end" => g["segments"][0]["to"]["x"] = json!(10.1),
            "wrong_sweep" => g["segments"][0]["sweep_angle"] = json!(std::f64::consts::PI),
            _ => g["segments"][0]["invented"] = json!(true),
        }
        if expected(&serde_json::to_vec(&mutated).map_err(|e| e.to_string())?).is_ok() {
            return Err(format!("unsupported Arc document accepted: {name}"));
        }
        refused_arc.push(name);
    }
    let mut refused = Vec::new();
    for (name, decision) in [
        ("unknown", json!({"accepted":null,"reason":"unknown"})),
        (
            "inconsistent_positive",
            json!({"accepted":true,"reason":"unexpected"}),
        ),
    ] {
        if expected_with_selector(
            &accepted_bytes,
            Recipe::Canonical,
            &|_| Ok(decision.clone()),
        )
        .is_ok()
        {
            return Err(format!("two-C {name} selector result accepted"));
        }
        refused.push(name);
    }
    Ok(
        json!({"baseline":baseline,"rejected_mutations":rejected,"single_c_prediction":{"g1_count":single["g1_count"],"straight_classified":single["straight_classified"],"selector_reason":single["selector_reason"]},"accepted_two_c_prediction":{"g1_count":accepted["g1_count"],"sample_mode":accepted["sample_mode"],"selector_reason":accepted["selector_reason"],"synthetic_archive_verified":true},"shifted_quarter_arc_prediction":{"g1_count":arc_prediction["g1_count"],"straight_classified":arc_prediction["straight_classified"],"selector_reason":arc_prediction["selector_reason"],"g0":arc_prediction["g0"],"synthetic_archive_verified":true,"refused_documents":refused_arc},"refused_selector_results":refused}),
    )
}

/// Explicitly admitted output contracts; settings are never inferred from the archive.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Recipe {
    Canonical,
    Birch1137,
}
impl Recipe {
    fn vector_config(self) -> &'static str {
        match self {
            Self::Canonical => VECTOR_CONFIG,
            Self::Birch1137 => {
                "# blockConfig={\"powerFactor\":0.9,\"offset\":{\"x\":0,\"y\":0},\"useOffset\":true}"
            }
        }
    }
    fn settings(self) -> (f64, f64, &'static str, &'static str) {
        match self {
            Self::Canonical => (1., 16., "10", "960"),
            Self::Birch1137 => (90., 6., "900", "360"),
        }
    }
}
const BIRCH_FIXTURE_SHA: &str = "c36dd107b3fcd827a3fdda96d0d84418372db8dfeec41188672e5e43c2efb2e3";
const BIRCH_FIXTURE: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../tests/fixtures/material-context/birch1137.json"
));
fn validate_birch(doc: &Value, binding: &Value) -> Result<()> {
    if sha(BIRCH_FIXTURE) != BIRCH_FIXTURE_SHA {
        return Err("pinned Birch material fixture changed".into());
    }
    let fixture: Value = serde_json::from_slice(BIRCH_FIXTURE).map_err(|e| e.to_string())?;
    let material = &fixture["materials"][0];
    let recipes = material["raw_detail"]["machineParas"]
        .as_array()
        .ok_or("missing pinned Birch recipes")?;
    let matches: Vec<_> = recipes.iter().filter(|r| r["id"] == 1087248).collect();
    if material["id"] != 1137 || matches.len() != 1 {
        return Err("pinned Birch recipe identity changed".into());
    }
    let row = matches[0];
    if row["materialId"] != 1137
        || row["power"] != 90
        || row["speed"] != 6
        || row["repeat"] != 1
        || row["deviceMode"]["code"] != "ZH009"
        || row["processHead"]["code"] != "LASER"
        || row["laserSource"]["code"] != "blue"
        || row["laserPower"]["code"] != "20"
        || row["processingMode"]["code"] != "LASER_PLANE"
        || row["processingType"]["code"] != "VECTOR_CUTTING"
    {
        return Err("pinned Birch recipe tuple or settings changed".into());
    }
    let origin = &binding["cut"]["origin"];
    let provenance = &origin["provenance"];
    let key = json!({"material_id":1137,"device_code":"ZH009","head_code":"LASER","laser_source_code":"blue","laser_power_code":"20","processing_mode":"LASER_PLANE","processing_type":"VECTOR_CUTTING","thickness":{"source_decimal":"3"},"plan_type":null});
    if origin["kind"] != "official_recipe"
        || provenance["variant_id"] != 1087248
        || provenance["recipe_key"] != key
        || provenance["recipe_sha256"]
            != "0dacb25e1796fdc73b3b7a140ad20ef375df52ebd56c7789e60c461286aba420"
    {
        return Err("Cut is not the admitted Birch1137 official recipe".into());
    }
    let contexts = doc["material_contexts"]
        .as_array()
        .ok_or("missing Birch material context")?;
    if contexts.len() != 1 {
        return Err("expected one Birch material context".into());
    }
    let context = &contexts[0];
    if context["scope"]
        != json!({"canvas":"primary","target":"project_primary","mode":"laser_plane"})
        || context["software_target"] != "m1_ultra20_w_planar"
        || context["material"]["id"] != 1137
        || number(&context["effective_thickness_mm"])? != 3.
    {
        return Err("Birch material context or thickness changed".into());
    }
    for (field, expected) in [
        (
            "catalogue_snapshot_sha256",
            "f78f84643a8219497f77bdc7f7d6f59cf84e4db8c4665c326955d51edfb1e3a0",
        ),
        (
            "source_manifest_sha256",
            "a3a3a8bee3a073d272cda50607727abb838af2afc536e006e87dc6683a5e6843",
        ),
        (
            "source_detail_sha256",
            "927f033760fc5979f597e17e6d0e8582d715058a1a8b365aff97245ae312d10a",
        ),
    ] {
        if provenance[field] != expected || context["material"][field] != expected {
            return Err(format!("Birch provenance changed: {field}"));
        }
    }
    if !exact_keys(
        &binding["cut"]["settings"],
        &["power_percent", "speed_mm_s", "passes"],
    ) || context["defaults"]["cut"] != binding["cut"]
    {
        return Err("Birch Cut settings or context defaults changed".into());
    }
    if doc["processing_ordering"] != "document_order"
        || ["groups", "planning_assignments", "output_scopes"]
            .iter()
            .any(|key| doc[key].as_array().is_none_or(|v| !v.is_empty()))
    {
        return Err("Birch fixture has unsupported ordering or output scope".into());
    }
    Ok(())
}

// Independent JOB-008 reconstruction, from the normalized setup corpus and
// xtool-planar-job-setup-contract.md. No production serializer is imported.
const GENERAL_HEAD: &str = "# M1 LITE HEAD\nG0 F9600\nM4 S0\nM19 S1\nM18 S0\nG90\nG0 Z0\n";
const GENERAL_TAIL: &str = "# M1 LITE TAIL\nG90\nG0 S0\nM3 S0\nG0 F10000\nG1 F10000\nG0 Z0\nG0 U0\nG0 W0\nG0 X0 Y0\nG4 P0.1\nM109 S0\nM6\n";
const ELEMENT_TAIL: &str =
    "# motion_end\n# M1 LITE LASER VECTOR TAIL\n# blockConfig={\"useOffset\":false}\nM4021 S1\n";
const SETUP_CORPUS: &[u8] = include_bytes!(
    "../../../tests/fixtures/specs/draft/fixtures/JOB-008/neutral-planar-setup.json"
);
const SETUP_CORPUS_SHA: &str = "563b464db82960fabfa8fed32a75ae45f67c852add5dd79ce35e032166d413b3";
fn neutral_element_head(power_factor: &str, x: &str, y: &str, deduction: [u64; 6]) -> String {
    let deduction = "HIJKLM"
        .chars()
        .zip(deduction)
        .map(|(c, n)| format!("{c}{n}"))
        .collect::<Vec<_>>()
        .join(" ");
    format!(
        "# M1 LITE LASER VECTOR START\n# gc={{}}\nG198 P84 \"M9033 V75\"\nG198 P85 \"M9401 D2 V500\"\nM9064 B3\nG198 P70 \"M9064 B3\"\nG198 P78 \"M9064 B3\"\nM9039 C2\nG198 P69 \"M9039 C2\"\nG198 P76 \"M9039 V50\"\nG198 P76 \"M9043 {deduction}\"\n\n\nM4010 S1\nM204 V0\n\n\n# blockConfig={{\"powerFactor\":{power_factor},\"offset\":{{\"x\":{x},\"y\":{y}}},\"useOffset\":true}}\n"
    )
}
fn neutral_deduction(material: &str, modes: &[Value]) -> Result<[u64; 6]> {
    if !matches!(material, "Wood" | "Plastic") {
        return Err("unsupported setup material category".into());
    }
    let mut result = [0; 6];
    for mode in modes {
        let (ordinary, plastic) = match mode.as_str() {
            Some("VECTOR_CUTTING") => (11, 583),
            Some("VECTOR_ENGRAVING") => (1, 194),
            _ => return Err("unsupported setup canvas mode".into()),
        };
        let mut next = [ordinary; 6];
        if material == "Plastic" {
            next[3] = plastic;
        }
        for (value, next) in result.iter_mut().zip(next) {
            *value = (*value).max(next);
        }
    }
    Ok(result)
}
fn verify_setup_corpus() -> Result<()> {
    if sha(SETUP_CORPUS) != SETUP_CORPUS_SHA {
        return Err("JOB-008 setup corpus pin changed".into());
    }
    let corpus: Value = serde_json::from_slice(SETUP_CORPUS).map_err(|e| e.to_string())?;
    let describe = |text: &str| json!({"utf8_bytes":text.len(),"sha256":sha(text.as_bytes())});
    for case in corpus["cases"].as_array().ok_or("setup cases")? {
        let expected = &case["expected"];
        if describe(GENERAL_HEAD) != expected["general_head"]
            || describe(GENERAL_TAIL) != expected["general_tail"]
        {
            return Err("independent general setup corpus mismatch".into());
        }
        let deduction = neutral_deduction(
            case["context"]["material_category"]
                .as_str()
                .ok_or("setup category")?,
            case["enabled_canvas_modes"]
                .as_array()
                .ok_or("setup modes")?,
        )?;
        if json!(deduction) != expected["deduction_vector"] {
            return Err("independent setup deduction corpus mismatch".into());
        }
        for element in expected["elements"].as_array().ok_or("setup elements")? {
            let head = neutral_element_head(
                &element["power_factor"].to_string(),
                &case["context"]["calibration_offset_mm"]["x"].to_string(),
                &case["context"]["calibration_offset_mm"]["y"].to_string(),
                deduction,
            );
            if describe(&head) != element["head"] || describe(ELEMENT_TAIL) != element["tail"] {
                return Err("independent element setup corpus mismatch".into());
            }
        }
    }
    Ok(())
}

/// Full non-motion byte qualification is opt-in and admits only the recorded
/// neutral offline context. Geometry retains the independent numeric tolerance.
pub fn verify_complete_job(
    archive: &[u8],
    document: &[u8],
    context: &[u8],
    recipe: Recipe,
) -> Result<Value> {
    if recipe != Recipe::Birch1137 {
        return Err("complete-job qualification requires explicit Birch1137 recipe".into());
    }
    if context.len() > MAX_INPUT {
        return Err("setup context exceeds 1 MiB".into());
    }
    let supplied: Value = serde_json::from_slice(context).map_err(|e| e.to_string())?;
    let admitted = json!({"profile":"m1_ultra20_w_neutral_offline","material_category":"wood","translation":{"x_offset_mm":0.0,"y_offset_mm":0.0,"provenance":"explicit_offline_translation"},"manual_distance_mm":10.0});
    if supplied != admitted {
        return Err("setup context differs from admitted neutral offline Birch context".into());
    }
    verify_setup_corpus()?;
    let mut report = verify_with_recipe(archive, document, recipe)?;
    let (program, _) = archive_members(archive)?;
    let text = std::str::from_utf8(&program).map_err(|e| e.to_string())?;
    let prefix = format!(
        "{GENERAL_HEAD}\n{}",
        neutral_element_head(
            "0.9",
            "0",
            "0",
            neutral_deduction("Wood", &[json!("VECTOR_CUTTING")])?
        )
    );
    let suffix = format!("{ELEMENT_TAIL}{GENERAL_TAIL}\n");
    let motion = text
        .strip_prefix(&prefix)
        .and_then(|s| s.strip_suffix(&suffix))
        .ok_or("complete job setup/tail bytes or assembly boundaries differ")?;
    // The vector parser checks every opcode and coordinate. Full qualification
    // additionally admits only the LF framing used by the independent assembly.
    if motion.starts_with('\n')
        || !motion.ends_with('\n')
        || motion.contains("\n\n")
        || motion.chars().any(|c| c != '\n' && !c.is_ascii_graphic())
    {
        return Err("complete job motion framing changed".into());
    }
    report["qualification"] = json!(
        "complete captured simulator neutral-offline Birch job: independently checked setup/tail bytes, descriptor, recipe and numeric geometry; source-derived model, no new Studio execution or physical claim"
    );
    report["complete_job"] = json!({"setup_context":supplied,"setup_context_sha256":sha(context),"setup_corpus_sha256":SETUP_CORPUS_SHA,"non_motion_bytes_exact":true,"accessories":[75,500,3,2,50],"material_deduction":[11,11,11,11,11,11]});
    report["mapping_evidence"]
        .as_array_mut()
        .ok_or("mapping evidence")?
        .extend([
            json!("lasercraft-research:notes/docs/research/xtool-planar-job-setup-contract.md"),
            json!("tests/fixtures/specs/draft/fixtures/JOB-008/neutral-planar-setup.json"),
        ]);
    report["limits"] = json!([
        "neutral offline accessories are explicit preparation inputs, not Studio Birch Recommended policy or installed-device facts",
        "geometry uses the reported independent model and per-axis tolerance; full native byte identity and physical execution are not claimed",
        "saved document does not retain live Distance; the separately supplied preparation context and emitted G0Z10 are checked",
        "inactive Score and Fill profiles and material accessory recommendations are not emitted or qualified"
    ]);
    Ok(report)
}
