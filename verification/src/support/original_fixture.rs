//! Offline revalidation of three immutable original-generator experiments.
//! Numeric hypotheses are independently rebuilt; the captured output is comparison-only.
use super::arc_model;
use super::conic_selector;
use super::spaced_model;
use regex::Regex;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{fs::File, io::Read, path::Path, sync::LazyLock};
type Result<T> = std::result::Result<T, String>;
type Point = [f32; 2];
type Group = [Point; 4];
pub const MAX_BYTES: usize = 1024 * 1024;
const TOL: f64 = 0.00051;
const COMMENTS: [&str; 4] = [
    "# INDEPENDENT OFFLINE FIXTURE START",
    "# INDEPENDENT CONTOUR START",
    "# INDEPENDENT CONTOUR END",
    "# INDEPENDENT OFFLINE FIXTURE END",
];
static MOTION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\AG([01])X(-?(?:[0-9]+(?:\.[0-9]*)?|\.[0-9]+))Y(-?(?:[0-9]+(?:\.[0-9]*)?|\.[0-9]+))(?:S([0-9]+)F([0-9]+))?\z").unwrap()
});
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Case {
    Arc,
    Conic,
    Spaced,
}
impl Case {
    fn directory(self) -> &'static str {
        match self {
            Self::Arc => "native-arc-quarter-20261016",
            Self::Conic => "native-conic-selector-20261016",
            Self::Spaced => "native-spaced-accepted-20261016",
        }
    }
}
pub fn read(path: &Path) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    File::open(path)
        .map_err(|e| format!("{}: {e}", path.display()))?
        .take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut data)
        .map_err(|e| e.to_string())?;
    if data.len() > MAX_BYTES {
        return Err("input exceeds 1 MiB".into());
    }
    Ok(data)
}
fn json_read(path: &Path) -> Result<Value> {
    serde_json::from_slice(&read(path)?).map_err(|e| e.to_string())
}
fn sha(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn check(actual: &Value, expected: &Value, label: &str) -> Result<()> {
    if actual == expected {
        Ok(())
    } else {
        if let (Some(a), Some(b)) = (actual.as_object(), expected.as_object()) {
            for (key, value) in a {
                check(
                    value,
                    b.get(key).unwrap_or(&Value::Null),
                    &format!("{label}.{key}"),
                )?;
            }
        }
        if let (Some(a), Some(b)) = (actual.as_array(), expected.as_array()) {
            for (i, (a, b)) in a.iter().zip(b).enumerate() {
                check(a, b, &format!("{label}[{i}]"))?;
            }
        }
        Err(format!("independent hypothesis mismatch: {label}"))
    }
}
fn finite(v: f32) -> Result<f32> {
    if v.is_finite() {
        Ok(v)
    } else {
        Err("Float32 overflow".into())
    }
}
fn py_float(v: f64) -> String {
    let text = serde_json::to_string(&v).expect("finite source coordinate");
    if let Some((mantissa, exponent)) = text.split_once('e') {
        let exponent = exponent.parse::<i32>().unwrap();
        format!("{mantissa}e{exponent:+03}")
    } else {
        text
    }
}
// Python's jbytes(points): sorted keys are irrelevant for this numeric array.
fn sequence_sha(points: &[Point]) -> String {
    let rows = points
        .iter()
        .map(|p| {
            format!(
                "  [\n    {},\n    {}\n  ]",
                py_float(f64::from(p[0])),
                py_float(f64::from(p[1]))
            )
        })
        .collect::<Vec<_>>();
    let serialized = format!("[\n{}\n]\n", rows.join(",\n"));
    sha(serialized.as_bytes())
}
fn uniform(groups: &[Group]) -> Result<(Vec<Point>, Vec<Value>)> {
    let mut points = vec![groups[0][0]];
    let mut params = vec![json!([0, 0.0])];
    let mut anchor = groups[0][0];
    for (g, group) in groups.iter().enumerate() {
        for i in 0..=256 {
            let t = i as f64 / 256.;
            let u = 1. - t;
            let w = [u * u * u, u * 3. * u * t, u * 3. * t * t, t * t * t];
            let mut p = [0.; 2];
            for axis in 0..2 {
                p[axis] = finite(
                    (f64::from(group[1][axis]) * w[1]
                        + f64::from(group[0][axis]) * w[0]
                        + f64::from(group[2][axis]) * w[2]
                        + f64::from(group[3][axis]) * w[3]) as f32,
                )?;
            }
            if i == 256
                || finite(anchor[0] - p[0])?.abs() > 0.1_f32
                || finite(anchor[1] - p[1])?.abs() > 0.1_f32
            {
                points.push(p);
                params.push(json!([g, t]));
                anchor = p;
            }
        }
    }
    Ok((points, params))
}
fn dedup(points: &[Point], params: &[Value]) -> (Vec<Point>, Vec<Value>) {
    let mut out = vec![points[0]];
    let mut par = vec![params[0].clone()];
    for (p, t) in points.iter().zip(params).skip(1) {
        if out.last() != Some(p) {
            out.push(*p);
            par.push(t.clone());
        }
    }
    (out, par)
}
fn variant(points: &[Point], params: &[Value]) -> Value {
    let machine: Vec<Point> = points
        .iter()
        .map(|p| [(p[0] - 0.) * 1., (p[1] - 0.) * 1.])
        .collect();
    json!({"raw_world_f32":points,"params":params,"machine_f32":machine,"g0_start_machine":machine[0],"g1_machine":machine[1..],"g1_count":machine.len()-1,"sequence_sha256":sequence_sha(&machine)})
}
fn hypotheses(variants: &Value, names: &[String]) -> Result<Value> {
    let mut unique: Vec<Value> = Vec::new();
    for name in names {
        let v = &variants[name];
        if let Some(hit) = unique.iter_mut().find(|h| {
            h["g0_start_machine"] == v["g0_start_machine"] && h["g1_machine"] == v["g1_machine"]
        }) {
            hit["aliases"].as_array_mut().unwrap().push(json!(name));
        } else {
            unique.push(json!({"aliases":[name],"g0_start_machine":v["g0_start_machine"],"g1_machine":v["g1_machine"],"g1_count":v["g1_count"]}));
        }
    }
    Ok(json!(unique))
}
fn validate_arc(frozen: &Value) -> Result<()> {
    let mut variants = json!({});
    let mut details = json!({});
    let mut names = Vec::new();
    let mut counts = json!({});
    for (rule_name, rule) in [
        ("source_plus_one", arc_model::CountRule::SourcePlusOne),
        ("ceil", arc_model::CountRule::Ceil),
    ] {
        for closure in [true, false] {
            let mut state = arc_model::PathState::move_to(0., 0.)?;
            let arc = arc_model::append_arc(
                &mut state,
                arc_model::ArcToken {
                    rx: 10.,
                    ry: 10.,
                    rotation_degrees: 0.,
                    large_arc: 0.,
                    sweep: 1.,
                    x: 10.,
                    y: 10.,
                    relative: false,
                },
                rule,
            )?;
            let stored = *state.points.last().ok_or("empty Arc")?;
            let cursor = state.cursor;
            if closure {
                state.close()?;
            }
            let groups = arc_model::groups(&state.points)?;
            let sampled = arc_model::uniform(&state.points)?;
            if arc["branch"] != "arc"
                || sampled["straight"].as_array().and_then(|v| v.last()) != Some(&json!(closure))
                || groups.len()
                    != arc["segments"].as_u64().ok_or("missing segments")? as usize
                        + usize::from(closure)
            {
                return Err("Arc/Z classification changed".into());
            }
            if closure
                && (groups.last().unwrap()[0] != stored || groups.last().unwrap()[3] != [0., 0.])
            {
                return Err("Z endpoint provenance changed".into());
            }
            if !closure && cursor != [10., 10.] {
                return Err("Arc cursor changed".into());
            }
            let key = format!(
                "{rule_name}_{}",
                if closure { "explicit_z" } else { "missing_z" }
            );
            details[&key] = json!({"arc":arc,"stored_end_before_z":stored,"parser_cursor_after_arc":cursor,"group_count":groups.len(),"controls_f32":state.points,"straight":sampled["straight"]});
            for emission in ["raw", "consecutive_dedup"] {
                let points: Vec<Point> = serde_json::from_value(
                    sampled[if emission == "raw" {
                        "raw"
                    } else {
                        "deduplicated"
                    }]
                    .clone(),
                )
                .map_err(|e| e.to_string())?;
                if points[0] != [0., 0.] || (points.last() == Some(&[0., 0.])) != closure {
                    return Err("Arc default entry/closure changed".into());
                }
                let name = format!("{key}_{emission}");
                names.push(name.clone());
                counts[&name] = json!(points.len() - 1);
                variants[&name] = json!({"count_rule":rule_name,"explicit_z":closure,"emission":emission,"staged_controls_f32":state.points,"group_straight_classification":sampled["straight"],"world_f32":points,"machine_f32":points,"g0_start_machine":points[0],"g1_machine":points[1..],"g1_count":points.len()-1,"sequence_sha256":sequence_sha(&points)});
            }
        }
    }
    for (base, count) in [
        ("source_plus_one_explicit_z", 125),
        ("ceil_explicit_z", 118),
        ("source_plus_one_missing_z", 124),
        ("ceil_missing_z", 117),
    ] {
        if variants[format!("{base}_raw")]["g1_count"] != count {
            return Err(format!("source model moved: {base} G1 count"));
        }
    }
    let unique = hypotheses(&variants, &names)?;
    let unique_array = unique.as_array().ok_or("missing Arc hypotheses")?;
    if unique_array.len() != 4
        || unique_array
            .iter()
            .filter_map(|h| h["g1_count"].as_u64())
            .collect::<std::collections::BTreeSet<_>>()
            .len()
            != 4
    {
        return Err("four distinct Arc count/closure hypotheses required".into());
    }
    check(&details, &frozen["arc_details"], "Arc details")?;
    check(&variants, &frozen["variants"], "Arc complete variants")?;
    check(
        &unique,
        &frozen["unique_hypotheses"],
        "Arc unique hypotheses",
    )?;
    check(
        &json!({"kind":"distinct complete G1 counts and coordinates","g1_counts":counts}),
        &frozen["discriminator"],
        "Arc discriminator",
    )
}
fn spaced_original() -> Vec<[[f64; 2]; 4]> {
    let h = 3_f64.sqrt() * 0.1;
    vec![
        [
            [10. + 0.2, 10.],
            [10. + 0.1, 10. + h],
            [10. - 0.1, 10. + h],
            [10. - 0.2, 10.],
        ],
        [
            [10. - 0.2, 10.],
            [10. - 0.1, 10. - h],
            [10. + 0.1, 10. - h],
            [10. + 0.2 + 0.02, 10.],
        ],
    ]
}
fn validate_curves(case: Case, frozen: &Value) -> Result<()> {
    let groups = if case == Case::Conic {
        let groups = conic_selector::fixtures()
            .into_iter()
            .find(|(name, _)| *name == "rejected_nonellipse_fractional_asymmetric_c")
            .ok_or("missing fixed conic")?
            .1;
        check(
            &json!(groups[0]),
            &frozen["single_cubic_world_f32"],
            "single controls",
        )?;
        groups
    } else {
        let original = spaced_original();
        check(
            &json!(original),
            &frozen["original_world_f64_groups"],
            "original controls",
        )?;
        let groups: Vec<Group> = original
            .iter()
            .map(|g| g.map(|p| p.map(|v| v as f32)))
            .collect();
        check(
            &json!(groups),
            &frozen["staged_world_f32_groups"],
            "staged controls",
        )?;
        let start = groups[0][0];
        let end = groups[1][3];
        let cost = |p: Point| -> f32 { p[0] * p[0] + p[1] * p[1] };
        if (start[0] - end[0]).abs() <= 0.001_f32 && (start[1] - end[1]).abs() <= 0.001_f32
            || cost(start) >= cost(end)
        {
            return Err("Default open entry changed".into());
        }
        check(
            &json!({"source_index":0,"entry_index":0,"zero_seed_start_cost_f32":cost(start),"zero_seed_end_cost_f32":cost(end)}),
            &frozen["default_entry"],
            "Default entry",
        )?;
        groups
    };
    let decision = conic_selector::classify(&groups, conic_selector::DEFAULT_BOUND)?;
    let wanted = if case == Case::Conic {
        "non_elliptic_discriminant"
    } else {
        "within_bound"
    };
    if decision["reason"] != wanted || decision["accepted"] != json!(case == Case::Spaced) {
        return Err("selector premise changed".into());
    }
    check(&decision, &frozen["selector"], "selector decision")?;
    let spaced = spaced_model::sample(&groups, 0.1, 256)?;
    check(
        &spaced["straight"],
        &json!(vec![false; groups.len()]),
        "curved classification",
    )?;
    let (u, up) = uniform(&groups)?;
    let s: Vec<Point> =
        serde_json::from_value(spaced["points"].clone()).map_err(|e| e.to_string())?;
    let sp: Vec<Value> =
        serde_json::from_value(spaced["params"].clone()).map_err(|e| e.to_string())?;
    if case == Case::Conic {
        let mut variants = json!({"uniform":variant(&u,&up),"spaced":variant(&s,&sp)});
        for name in ["uniform", "spaced"] {
            variants[name]["name"] = json!(name);
        }
        check(
            &variants,
            &frozen["candidates"],
            "conic complete candidates",
        )?;
        check(
            &json!({"uniform_g1_count":u.len()-1,"spaced_g1_count":s.len()-1,"count_gap":u.len().abs_diff(s.len())}),
            &frozen["discriminator"],
            "conic discriminator",
        )?;
        check(
            &json!({"count":256,"suppression_threshold_f32":0.1_f32,"final_sample_forced":true}),
            &frozen["uniform_contract"],
            "uniform contract",
        )?;
        check(
            &json!({"effective_step_f32":spaced["actual_step"],"segment_lengths_double":spaced["lengths"],"total_length_double":spaced["total_length"],"raw_point_count":s.len(),"straight_classified":spaced["straight"],"bisections":28}),
            &frozen["spaced_contract"],
            "spaced contract",
        )?;
    } else {
        let (ud, udp) = dedup(&u, &up);
        let (sd, sdp) = dedup(&s, &sp);
        let variants = json!({"uniform_raw":variant(&u,&up),"uniform_dedup":variant(&ud,&udp),"spaced_raw":variant(&s,&sp),"spaced_dedup":variant(&sd,&sdp)});
        check(&variants, &frozen["variants"], "spaced complete variants")?;
        let names =
            ["uniform_raw", "uniform_dedup", "spaced_raw", "spaced_dedup"].map(str::to_owned);
        check(
            &hypotheses(&variants, &names)?,
            &frozen["unique_hypotheses"],
            "spaced unique hypotheses",
        )?;
        let mut best = (f64::NEG_INFINITY, 0, 0);
        for (i, (p, q)) in u.iter().skip(1).zip(s.iter().skip(1)).enumerate() {
            for axis in 0..2 {
                let candidate = ((f64::from(p[axis]) - f64::from(q[axis])).abs(), i, axis);
                if candidate > best {
                    best = candidate;
                }
            }
        }
        let margin = if u.len() != s.len() {
            json!({"kind":"count_and_shared_prefix_coordinate","g1_counts":[u.len()-1,s.len()-1],"shared_prefix_max_gap_mm":best.0,"g1_zero_based_index":best.1,"axis":if best.2==0{"X"}else{"Y"},"twice_tolerance_mm":2.*TOL})
        } else {
            if best.0 <= 2. * TOL {
                return Err("hypotheses overlap".into());
            }
            json!({"kind":"coordinate","max_gap_mm":best.0,"g1_zero_based_index":best.1,"axis":if best.2==0{"X"}else{"Y"},"twice_tolerance_mm":2.*TOL})
        };
        check(&margin, &frozen["discriminator"], "spaced discriminator")?;
        check(
            &json!({"count":256,"threshold_f32":0.1_f32,"final_sample_forced_per_group":true}),
            &frozen["uniform_contract"],
            "uniform contract",
        )?;
        check(
            &json!({"effective_step_f32":spaced["actual_step"],"segment_lengths_double":spaced["lengths"],"total_length_double":spaced["total_length"],"straight_classified":spaced["straight"],"bisections":28}),
            &frozen["spaced_contract"],
            "spaced contract",
        )?;
    }
    Ok(())
}
pub fn load(root: &Path, case: Case) -> Result<Value> {
    let base = root.join("tests/fixtures/evidence/studio-discovery");
    let dir = base.join(case.directory());
    let prep = json_read(&dir.join("preparation.json"))?;
    let files = prep["fixture_files"][0]["files"]
        .as_array()
        .ok_or("missing frozen pins")?;
    if files.len() != 3 {
        return Err("expected three frozen order files".into());
    }
    let mut names = std::collections::BTreeSet::new();
    for item in files {
        let name = item["filename"].as_str().ok_or("missing filename")?;
        if !["vector.svg", "manifest.json", "expected.json"].contains(&name) || !names.insert(name)
        {
            return Err("unexpected frozen filename".into());
        }
        let bytes = read(&dir.join("order").join(name))?;
        check(
            &json!({"filename":name,"bytes":bytes.len(),"sha256":sha(&bytes)}),
            item,
            "order file pin",
        )?;
    }
    let frozen = json_read(&dir.join("order/expected.json"))?;
    let baseline_bytes = read(&base.join("native-curve-repeat/curve-manifest.json"))?;
    check(
        &json!(sha(&baseline_bytes)),
        &frozen["baseline_manifest_sha256"],
        "baseline pin",
    )?;
    for (name, key) in [
        ("vector.svg", "source_svg_sha256"),
        ("manifest.json", "manifest_sha256"),
    ] {
        check(
            &json!(sha(&read(&dir.join("order").join(name))?)),
            &frozen[key],
            "frozen artifact pin",
        )?;
    }
    let mut original: Value = serde_json::from_slice(&baseline_bytes).map_err(|e| e.to_string())?;
    let clone = json_read(&dir.join("order/manifest.json"))?;
    if original["elements"].as_array().map(Vec::len) != Some(1)
        || clone["elements"].as_array().map(Vec::len) != Some(1)
        || original["params"].get("subdivide").is_some()
        || original["params"].get("divideCurveByEqualLen").is_some()
    {
        return Err("ordinary Score baseline changed".into());
    }
    let element = &original["elements"][0];
    if element["power"] != 10
        || element["speed"] != 1200
        || element["repeat"] != 1
        || element["planningMode"] != "Default"
        || element["processingType"] != "VECTOR_ENGRAVING"
    {
        return Err("ordinary Score settings changed".into());
    }
    for key in [
        "x", "y", "width", "height", "oWidth", "oHeight", "id", "center",
    ] {
        original["elements"][0][key] = clone["elements"][0][key].clone();
    }
    let a = original["params"]["transform"]
        .as_array_mut()
        .ok_or("missing transform")?;
    let b = clone["params"]["transform"]
        .as_array()
        .ok_or("missing frozen transform")?;
    if a.len() != 2 || b.len() != 2 {
        return Err("mapping cardinality changed".into());
    }
    for (index, (a, b)) in a.iter_mut().zip(b).enumerate() {
        if a["originalKey"] != if index == 0 { "P1" } else { "P2" }
            || a["targetKey"] != if index == 0 { "X" } else { "Y" }
            || a["factor"] != 1
            || a["offset"] != if index == 0 { 29 } else { 0 }
            || b["offset"] != 0
        {
            return Err("baseline machine mapping changed".into());
        }
        a["offset"] = b["offset"].clone();
    }
    check(
        &original,
        &clone,
        "manifest changed outside geometry/id/bounds/offset",
    )?;
    if frozen["text_tolerance_mm_per_axis"] != json!(TOL) {
        return Err("tolerance changed".into());
    }
    let settings = json!({"power_s":10,"feed_f":1200,"repeat":1,"planning_mode":"Default",if case==Case::Conic{"machine_offset"}else{"machine_offsets"}:[0,0]});
    check(&settings, &frozen["settings"], "frozen settings")?;
    if case == Case::Arc {
        validate_arc(&frozen)?;
    } else {
        validate_curves(case, &frozen)?;
    }
    Ok(frozen)
}
fn lines(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut chars = text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        if matches!(
            c,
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
            if start < i {
                out.push(&text[start..i]);
            }
            start = i + c.len_utf8();
            if c == '\r' && chars.peek().is_some_and(|(_, c)| *c == '\n') {
                let (i, _) = chars.next().unwrap();
                start = i + 1;
            }
        }
    }
    if start < text.len() {
        out.push(&text[start..]);
    }
    out
}
type Motion = (Vec<[f64; 2]>, Vec<[f64; 2]>);
fn observed(text: &str) -> Result<Motion> {
    if text.len() > MAX_BYTES {
        return Err("generated text exceeds 1 MiB".into());
    }
    let lines = lines(text);
    if lines.len() < 8 || lines[..2] != COMMENTS[..2] || lines[lines.len() - 2..] != COMMENTS[2..] {
        return Err("one-contour comment framing changed".into());
    }
    let body = &lines[2..lines.len() - 2];
    if body.len() < 4 || body[1] != "G0Z0.000" {
        return Err("expected G0/Z0/G0 then one G1 run".into());
    }
    let mut rapid = Vec::new();
    let mut cutting = Vec::new();
    for (i, line) in [body[0], body[2]]
        .into_iter()
        .chain(body[3..].iter().copied())
        .enumerate()
    {
        let m = MOTION.captures(line).ok_or("unexpected motion/opcode")?;
        let p = [
            m[2].parse::<f64>().map_err(|e| e.to_string())?,
            m[3].parse::<f64>().map_err(|e| e.to_string())?,
        ];
        if p.iter().any(|v| !v.is_finite()) {
            return Err("nonfinite motion coordinate".into());
        }
        let power = m.get(4).map(|v| v.as_str());
        let feed = m.get(5).map(|v| v.as_str());
        if i < 2 {
            if &m[1] != "0" || power.is_some() {
                return Err("rapid move/settings changed".into());
            }
            rapid.push(p);
        } else {
            if &m[1] != "1" {
                return Err("extra rapid or bridge within vector".into());
            }
            if i == 2 && (power, feed) != (Some("10"), Some("1200")) {
                return Err("first G1 S10F1200 changed".into());
            }
            if i > 2 && power.is_some() {
                return Err("extra G1 settings/pass".into());
            }
            cutting.push(p);
        }
    }
    if cutting.is_empty() {
        return Err("empty powered contour".into());
    }
    Ok((rapid, cutting))
}
fn candidates(case: Case, frozen: &Value) -> Result<Vec<Value>> {
    if case == Case::Conic {
        Ok(frozen["candidates"]
            .as_object()
            .ok_or("missing candidates")?
            .values()
            .cloned()
            .collect())
    } else {
        Ok(frozen["unique_hypotheses"]
            .as_array()
            .ok_or("missing unique hypotheses")?
            .clone())
    }
}
fn compare(case: Case, text: &str, frozen: &Value) -> Result<Value> {
    let (g0, g1) = observed(text)?;
    let mut hits = Vec::new();
    for candidate in candidates(case, frozen)? {
        let expected: Vec<[f64; 2]> =
            serde_json::from_value(candidate["g1_machine"].clone()).map_err(|e| e.to_string())?;
        if g1.len() != expected.len()
            || candidate["g1_count"].as_u64() != Some(expected.len() as u64)
        {
            continue;
        }
        let start: [f64; 2] = serde_json::from_value(candidate["g0_start_machine"].clone())
            .map_err(|e| e.to_string())?;
        let err = |p: [f64; 2], q: [f64; 2]| (p[0] - q[0]).abs().max((p[1] - q[1]).abs());
        let error = g0
            .iter()
            .map(|p| err(*p, start))
            .chain(g1.iter().zip(expected).map(|(p, q)| err(*p, q)))
            .fold(0_f64, f64::max);
        if error <= TOL {
            hits.push((candidate, error));
        }
    }
    if hits.len() != 1 {
        return Err(format!(
            "generated output matched {} hypotheses",
            hits.len()
        ));
    }
    let (hit, error) = hits.pop().unwrap();
    let mut result = json!({"status":"matches_one_frozen_source_hypothesis","g0_count":g0.len(),"g1_count":g1.len(),"powered_runs":1,"max_coordinate_error_mm":error,"qualification":frozen["qualification"]});
    if case == Case::Conic {
        result["matched"] = hit["name"].clone();
    } else {
        result["matched_aliases"] = hit["aliases"].clone();
    }
    Ok(result)
}
pub fn preview(case: Case, frozen: &Value) -> Value {
    match case {
        Case::Conic => json!({"discriminator":frozen["discriminator"]}),
        Case::Spaced => {
            json!({"selector":frozen["selector"],"discriminator":frozen["discriminator"],"hypotheses":frozen["unique_hypotheses"].as_array().unwrap().iter().map(|h|h["aliases"].clone()).collect::<Vec<_>>()})
        }
        Case::Arc => {
            json!({"hypotheses":frozen["unique_hypotheses"].as_array().unwrap().iter().map(|h|h["aliases"].clone()).collect::<Vec<_>>(),"g1_counts":frozen["discriminator"]["g1_counts"]})
        }
    }
}
pub fn verify(case: Case, frozen: &Value, bytes: &[u8]) -> Result<Value> {
    let mut result = compare(
        case,
        std::str::from_utf8(bytes).map_err(|e| e.to_string())?,
        frozen,
    )?;
    result["generated_bytes"] = json!(bytes.len());
    result["generated_sha256"] = json!(sha(bytes));
    Ok(result)
}
fn synthetic(candidate: &Value) -> Result<String> {
    let start: [f64; 2] =
        serde_json::from_value(candidate["g0_start_machine"].clone()).map_err(|e| e.to_string())?;
    let points: Vec<[f64; 2]> =
        serde_json::from_value(candidate["g1_machine"].clone()).map_err(|e| e.to_string())?;
    let [x, y] = start;
    let mut lines = vec![
        COMMENTS[0].to_owned(),
        COMMENTS[1].to_owned(),
        format!("G0X{x:.3}Y{y:.3}"),
        "G0Z0.000".into(),
        format!("G0X{x:.3}Y{y:.3}"),
    ];
    for (i, [x, y]) in points.into_iter().enumerate() {
        lines.push(format!(
            "G1X{x:.3}Y{y:.3}{}",
            if i == 0 { "S10F1200" } else { "" }
        ));
    }
    lines.extend(COMMENTS[2..].iter().map(|s| s.to_string()));
    Ok(lines.join("\n") + "\n")
}
pub fn self_test(case: Case, frozen: &Value) -> Result<Value> {
    let candidates = candidates(case, frozen)?;
    let mut accepted = Vec::new();
    for candidate in &candidates {
        let identified = compare(case, &synthetic(candidate)?, frozen)?;
        let key = if case == Case::Conic {
            "matched"
        } else {
            "matched_aliases"
        };
        let expected = if case == Case::Conic {
            &candidate["name"]
        } else {
            &candidate["aliases"]
        };
        check(&identified[key], expected, "synthetic hypothesis")?;
        accepted.push(expected.clone());
    }
    let candidate = if case == Case::Conic {
        &frozen["candidates"]["uniform"]
    } else {
        &candidates[0]
    };
    let base = synthetic(candidate)?;
    let lines = base.lines().map(str::to_owned).collect::<Vec<_>>();
    let first = lines
        .iter()
        .position(|s| s.starts_with("G1"))
        .ok_or("missing synthetic G1")?;
    let offset = match case {
        Case::Arc => 1,
        Case::Conic => 20,
        Case::Spaced => 2,
    };
    let index = first + offset;
    let mut coordinate = lines.clone();
    if case == Case::Arc {
        let captures = MOTION
            .captures(&coordinate[index])
            .ok_or("bad synthetic point")?;
        let x = captures[2].parse::<f64>().map_err(|e| e.to_string())?;
        let replacement = format!("X{:.3}", x + 0.01);
        let start = captures.get(2).unwrap().start() - 1;
        let end = captures.get(2).unwrap().end();
        coordinate[index].replace_range(start..end, &replacement);
    } else {
        coordinate[index] = coordinate[index].replacen('X', "X1", 1);
    }
    let mut missing = lines.clone();
    missing.remove(index);
    let mut extra = lines.clone();
    extra.insert(index, extra[index].clone());
    let mutations = vec![
        (
            "wrong_g0",
            base.replacen(
                &lines[2],
                if case == Case::Arc {
                    "G0X0.010Y0.000"
                } else {
                    "G0X0Y0"
                },
                1,
            ),
        ),
        ("wrong_power", base.replacen("S10F1200", "S11F1200", 1)),
        ("wrong_feed", base.replacen("S10F1200", "S10F1201", 1)),
        (
            if case == Case::Arc {
                "wrong_coordinate"
            } else {
                "coordinate"
            },
            coordinate.join("\n") + "\n",
        ),
        (
            if case == Case::Conic {
                "missing_middle"
            } else {
                "missing_g1"
            },
            missing.join("\n") + "\n",
        ),
        (
            if case == Case::Conic {
                "extra_point"
            } else {
                "extra_g1"
            },
            extra.join("\n") + "\n",
        ),
        (
            "extra_pass",
            base.replacen(
                COMMENTS[2],
                &format!("G0X0Y0\nG1X0Y0S10F1200\n{}", COMMENTS[2]),
                1,
            ),
        ),
        ("changed_z", base.replacen("G0Z0.000", "G0Z1.000", 1)),
        (
            "unexpected_opcode",
            base.replacen(COMMENTS[2], &format!("M3S90\n{}", COMMENTS[2]), 1),
        ),
        (
            "missing_comment",
            base.replacen(&(COMMENTS[2].to_owned() + "\n"), "", 1),
        ),
    ];
    let mut rejected = Vec::new();
    for (name, mutation) in mutations {
        if mutation == base || compare(case, &mutation, frozen).is_ok() {
            return Err(format!("mutation accepted or ineffective: {name}"));
        }
        rejected.push(name);
    }
    if case == Case::Arc {
        let counts = candidates
            .iter()
            .map(|h| h["g1_count"].as_u64().unwrap())
            .collect::<std::collections::BTreeSet<_>>();
        Ok(
            json!({"accepted_hypotheses":accepted,"rejected_mutations":rejected,"distinct_g1_counts":counts}),
        )
    } else {
        Ok(
            json!({if case==Case::Conic{"accepted_frozen"}else{"accepted_hypotheses"}:accepted,"rejected_mutations":rejected,"discriminator":frozen["discriminator"]}),
        )
    }
}
pub fn report_provenance(result: &mut Value, frozen: &Value) {
    result["historical_source_models"] = frozen["source_models"].clone();
}
