//! Independent fixed copied-Score rectangle oracle; no production geometry/codecs.
use super::transfer_archive;
use regex::Regex;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    io::{Cursor, Write},
};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};
pub type Result<T> = std::result::Result<T, String>;
pub const MAX_ARCHIVE: usize = 1_000_000;
const FIXTURE: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../tests/fixtures/specs/draft/fixtures/JOB-008/neutral-planar-setup.json"
));
const FIXTURE_SHA: &str = "563b464db82960fabfa8fed32a75ae45f67c852add5dd79ce35e032166d413b3";
const BUILDER_SHA: &str = "1cf1d8c27ef7b7c829c65acd9a39cd83d4b5ab470f815750fefb18138076897d";
const DIALECT_SHA: &str = "a3bd9717c55d39d85f60e47c4606e26249d94a436c15518c19ba3ed0e6979e9f";
const HEAD: &str = "# M1 LITE HEAD\nG0 F9600\nM4 S0\nM19 S1\nM18 S0\nG90\nG0 Z0";
// JOB008 offline neutral tuple75/500/3/2/50; Score-only Plastic deduction194.
const PRELUDE: &str = "# M1 LITE LASER VECTOR START\n# gc={}\nG198 P84 \"M9033 V75\"\nG198 P85 \"M9401 D2 V500\"\nM9064 B3\nG198 P70 \"M9064 B3\"\nG198 P78 \"M9064 B3\"\nM9039 C2\nG198 P69 \"M9039 C2\"\nG198 P76 \"M9039 V50\"\nG198 P76 \"M9043 H1 I1 J1 K194 L1 M1\"\nM4010 S1\nM204 V0\n# blockConfig={\"powerFactor\":0.03,\"offset\":{\"x\":0,\"y\":0},\"useOffset\":true}";
const BLOCK_TAIL: &str =
    "# motion_end\n# M1 LITE LASER VECTOR TAIL\n# blockConfig={\"useOffset\":false}\nM4021 S1";
const TAIL: &str = "# M1 LITE TAIL\nG90\nG0 S0\nM3 S0\nG0 F10000\nG1 F10000\nG0 Z0\nG0 U0\nG0 W0\nG0 X0 Y0\nG4 P0.1\nM109 S0\nM6";
const VERTICES: [[f64; 2]; 4] = [[100., 50.], [130., 50.], [130., 70.], [100., 70.]];
const TOL: f64 = 1e-6;
fn sha(b: &[u8]) -> String {
    format!("{:x}", Sha256::digest(b))
}
fn lines(s: &str) -> Vec<&str> {
    s.split([
        '\n', '\r', '\u{b}', '\u{c}', '\u{1c}', '\u{1d}', '\u{1e}', '\u{85}', '\u{2028}',
        '\u{2029}',
    ])
    .filter(|s| !s.is_empty())
    .collect()
}
fn unpack(data: &[u8]) -> Result<(Vec<u8>, Vec<u8>)> {
    if !data.starts_with(b"PK\x03\x04") {
        return Err("task ZIP missing local header".into());
    }
    if data.len() > MAX_ARCHIVE {
        return Err("archive exceeds bounded read".into());
    }
    let mut z = ZipArchive::new(Cursor::new(data)).map_err(|e| e.to_string())?;
    for i in 0..z.len() {
        let f = z.by_index(i).map_err(|e| e.to_string())?;
        if !matches!(
            f.compression(),
            zip::CompressionMethod::Stored | zip::CompressionMethod::Deflated
        ) || f.compressed_size() > 100_000
            || f.unix_mode().is_some_and(|m| m & 0o170000 == 0o120000)
        {
            return Err("unsafe task member".into());
        }
    }
    let pair = transfer_archive::members(data)?;
    // All keys in this exact descriptor schema are globally unique. Decode
    // escaped key spelling before comparison, retaining duplicate refusal.
    let keys = Regex::new(r#"("(?:[^"\\]|\\.)*")\s*:"#).unwrap();
    let text = std::str::from_utf8(&pair.1).map_err(|e| e.to_string())?;
    let mut seen = BTreeSet::new();
    for cap in keys.captures_iter(text) {
        let k: String = serde_json::from_str(&cap[1]).map_err(|e| e.to_string())?;
        if !seen.insert(k) {
            return Err("duplicate descriptor key".into());
        }
    }
    Ok(pair)
}
pub fn prediction() -> Result<Value> {
    if sha(FIXTURE) != FIXTURE_SHA {
        return Err("retained setup evidence changed".into());
    }
    let mut context: Value =
        serde_json::from_slice::<Value>(FIXTURE).map_err(|e| e.to_string())?["cases"][0]["context"]
            .clone();
    context["calibration_offset_mm"] = json!({"x":0,"y":0});
    context["material_category"] = json!("Plastic");
    Ok(
        json!({"contours":[{"id":11,"name":"copied_score_rectangle","vertices":VERTICES,"closed":true,"power_percent":3,"speed_mm_s":20,"passes":2}],"powered_edges":8,"powered_length_mm":200.,"focus_z_mm":10.,"output_offsets_mm":[0.,0.],"protocol_units":"power_percent x10; speed_mm_s x60 => S30 F1200","tolerance_mm":TOL,"descriptor":transfer_archive::descriptor(),"pass_dialect":{"archive":"target/group-processing-20261017/native07/simulator/last-transfer.bin","archive_sha256":"87fa84c420d8af208e19b938e7960fa146564c0e7a70583da8c00d4279e46f40","program_sha256":"1684bfb650c1d5a78a8326ca1a7e14dbfb9893529865b327ad8d359d78f8f38f","observed_structure":"Three contour blocks; each initial G0 XY, G0 Z10, G0 XY; passes within block separated by G0 XY, one focus per block. Prior G1 counts8/4/6 and XY rapid counts3/3/3 at two passes each.","scope":"Prior receipt establishes grammar only; no coordinates/settings are read from it."},"setup_oracle":{"builder_sha256":BUILDER_SHA,"fixture_sha256":FIXTURE_SHA,"context":context,"enabled_modes":["VECTOR_ENGRAVING"],"normalized_power":30,"deduction":[1,1,1,194,1,1]},"provenance":"Literal rectangle/settings expectation frozen from the actual clipboard SaveAs project, before Process receipt. Modelled output expectation; no fresh Studio or physical claim."}),
    )
}
struct Parser<'a> {
    lines: Vec<&'a str>,
    at: usize,
    xy: Regex,
}
impl<'a> Parser<'a> {
    fn take(&mut self, text: &str) -> Result<()> {
        let expected = lines(text);
        if self.lines.get(self.at..self.at + expected.len()) != Some(expected.as_slice()) {
            return Err("unknown/missing/misplaced dialect command".into());
        }
        self.at += expected.len();
        Ok(())
    }
    fn point(&mut self, opcode: u8) -> Result<([f64; 2], Option<[f64; 2]>)> {
        let line = self.lines.get(self.at).ok_or("truncated motion")?;
        let c = self
            .xy
            .captures(line)
            .ok_or("unexpected motion opcode/words")?;
        if c[1] != opcode.to_string() {
            return Err("unexpected opcode".into());
        }
        let number = |i| -> Result<f64> {
            let v = c
                .get(i)
                .ok_or("missing number")?
                .as_str()
                .parse::<f64>()
                .map_err(|e| e.to_string())?;
            if !v.is_finite() {
                return Err("nonfinite motion".into());
            }
            Ok(v)
        };
        let p = [number(2)?, number(3)?];
        let modal = if c.get(4).is_some() {
            Some([number(4)?, number(5)?])
        } else {
            None
        };
        self.at += 1;
        Ok((p, modal))
    }
    fn rapid(&mut self) -> Result<[f64; 2]> {
        let (p, m) = self.point(0)?;
        if m.is_some() {
            return Err("rapid carries settings".into());
        }
        Ok(p)
    }
    fn begins(&self, s: &str) -> bool {
        self.lines.get(self.at).is_some_and(|l| l.starts_with(s))
    }
}
fn distance(a: [f64; 2], b: [f64; 2]) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}
pub fn verify(data: &[u8]) -> Result<Value> {
    let expected = prediction()?;
    let (program, descriptor) = unpack(data)?;
    let source = std::str::from_utf8(&program).map_err(|e| e.to_string())?;
    let n = r"[-+]?(?:[0-9]+(?:\.[0-9]*)?|\.[0-9]+)";
    let mut p = Parser {
        lines: lines(source),
        at: 0,
        xy: Regex::new(&format!(r"^G([01])X({n})Y({n})(?:S({n})F({n}))?$")).unwrap(),
    };
    p.take(HEAD)?;
    p.take(PRELUDE)?;
    let approach = p.rapid()?;
    p.take("G0Z10.000")?;
    let mut current = p.rapid()?;
    if distance(approach, current) > TOL {
        return Err("approach and focused start disagree".into());
    }
    let mut modal = None;
    let mut passes = vec![];
    let mut total = 0.;
    let mut edges = 0;
    loop {
        let mut points = vec![current];
        while p.begins("G1") {
            let (end, m) = p.point(1)?;
            if m.is_some() {
                modal = m;
            }
            if modal != Some([30., 1200.]) {
                return Err("powered edge missing/wrong S/F".into());
            }
            points.push(end);
        }
        let mut matches = vec![];
        for start in 0..4 {
            for direction in [1_i32, -1] {
                if points.len() == 5
                    && (0..5).all(|i| {
                        distance(
                            points[i],
                            VERTICES[(start + direction * i as i32).rem_euclid(4) as usize],
                        ) <= TOL
                    })
                {
                    matches.push((start, direction));
                }
            }
        }
        if matches.len() != 1 {
            return Err("wrong/missing/extra edge or inconsistent orientation".into());
        }
        let length: f64 = points.windows(2).map(|v| distance(v[0], v[1])).sum();
        total += length;
        edges += points.len() - 1;
        passes.push(json!({"start_vertex":matches[0].0,"orientation":if matches[0].1==1{"forward"}else{"reverse"},"points":points,"power":30.,"feed_mm_min":1200.,"powered_length_mm":length}));
        if p.begins("G0") {
            current = p.rapid()?;
        } else {
            break;
        }
    }
    p.take(BLOCK_TAIL)?;
    p.take(TAIL)?;
    if p.at != p.lines.len() || passes.len() != 2 || edges != 8 || (total - 200.).abs() > 32. * TOL
    {
        return Err("pass multiplicity/length or terminal tail differs".into());
    }
    Ok(
        json!({"status":"independent_clipboard_received_archive_match","archive_bytes":data.len(),"archive_sha256":sha(data),"program_sha256":sha(&program),"descriptor_sha256":sha(&descriptor),"powered_edges":edges,"powered_length_mm":total,"blocks":[{"id":11,"name":"copied_score_rectangle","focus_z_mm":10.,"passes":passes}],"expected":expected,"checker_sha256":sha(include_bytes!("clipboard_transfer.rs")),"dialect_checker_sha256":DIALECT_SHA}),
    )
}
fn package(program: &str, descriptor: &Value, extra: bool) -> Result<Vec<u8>> {
    let mut z = ZipWriter::new(Cursor::new(vec![]));
    for (name, b) in [
        ("1-laser_gcode.txt", program.as_bytes().to_vec()),
        (
            "describe.json",
            serde_json::to_vec(descriptor).map_err(|e| e.to_string())?,
        ),
    ] {
        z.start_file(name, SimpleFileOptions::default())
            .map_err(|e| e.to_string())?;
        z.write_all(&b).map_err(|e| e.to_string())?;
    }
    if extra {
        z.start_file("extra", SimpleFileOptions::default())
            .map_err(|e| e.to_string())?;
        z.write_all(b"extra").map_err(|e| e.to_string())?;
    }
    Ok(z.finish().map_err(|e| e.to_string())?.into_inner())
}
fn synthetic(alternate: bool) -> String {
    let vertices = if alternate {
        vec![VERTICES[1], VERTICES[0], VERTICES[3], VERTICES[2]]
    } else {
        VERTICES.to_vec()
    };
    let start = vertices[0];
    let rapid = format!("G0X{}Y{}", start[0], start[1]);
    let mut s = format!("{HEAD}\n{PRELUDE}\n{rapid}\nG0Z10.000\n{rapid}\n");
    for repeat in 0..2 {
        if repeat > 0 {
            s += &format!("{rapid}\n");
        }
        for edge in 0..4 {
            let end = vertices[(edge + 1) % 4];
            s += &format!(
                "G1X{}Y{}{}\n",
                end[0],
                end[1],
                if repeat == 0 && edge == 0 {
                    "S30F1200"
                } else {
                    ""
                }
            );
        }
    }
    s + BLOCK_TAIL + "\n" + TAIL + "\n"
}
pub fn mutation_checks(data: &[u8]) -> Result<Vec<String>> {
    verify(data)?;
    let (program, _) = unpack(data)?;
    let source = String::from_utf8(program).map_err(|e| e.to_string())?;
    let ls = lines(&source);
    let cuts: Vec<_> = ls
        .iter()
        .enumerate()
        .filter(|(_, l)| l.starts_with("G1X"))
        .map(|(i, _)| i)
        .collect();
    let resets: Vec<_> = ls
        .iter()
        .enumerate()
        .filter(|(_, l)| l.starts_with("G0X"))
        .map(|(i, _)| i)
        .collect();
    let end = ls.iter().position(|l| *l == "# motion_end").ok_or("tail")?;
    let mut cases = vec![];
    for (name, a, b) in [
        ("wrong_power", "S30", "S31"),
        (
            "wrong_power_factor",
            "powerFactor\":0.03",
            "powerFactor\":0.01",
        ),
        (
            "wrong_deduction_mode",
            "M9043 H1 I1 J1 K194 L1 M1",
            "M9043 H11 I11 J11 K583 L11 M11",
        ),
        (
            "wrong_material_deduction",
            "M9043 H1 I1 J1 K194 L1 M1",
            "M9043 H1 I1 J1 K1 L1 M1",
        ),
        ("wrong_speed", "F1200", "F1260"),
        ("wrong_focus", "G0Z10.000", "G0Z11.000"),
        ("wrong_geometry", "X130", "X131"),
        ("wrong_offsets", "\"x\":0,\"y\":0", "\"x\":29,\"y\":0"),
    ] {
        let changed = source.replacen(a, b, 1);
        if changed == source {
            return Err(format!("ineffective mutation {name}"));
        }
        cases.push((
            name,
            package(&changed, &transfer_archive::descriptor(), false)?,
        ));
    }
    for name in [
        "missing_pass",
        "extra_pass",
        "powered_pass_bridge",
        "dropped_edge",
        "duplicate_edge",
    ] {
        let mut changed: Vec<String> = ls.iter().map(|s| s.to_string()).collect();
        match name {
            "missing_pass" => {
                changed.drain(resets[2]..end);
            }
            "extra_pass" => {
                let pass = changed[resets[2]..end].to_vec();
                changed.splice(end..end, pass);
            }
            "powered_pass_bridge" => {
                changed[resets[2]] = changed[resets[2]].replacen("G0X", "G1X", 1)
            }
            "dropped_edge" => {
                changed.remove(cuts[0]);
            }
            _ => {
                changed.insert(cuts[0], changed[cuts[0]].clone());
            }
        }
        cases.push((
            name,
            package(
                &(changed.join("\n") + "\n"),
                &transfer_archive::descriptor(),
                false,
            )?,
        ));
    }
    cases.push((
        "unknown_command",
        package(
            &(source.clone() + "G92 X0 Y0\n"),
            &transfer_archive::descriptor(),
            false,
        )?,
    ));
    let mut d = transfer_archive::descriptor();
    d["t_0"]["cycle_num"] = json!(2);
    cases.push(("descriptor_cycles", package(&source, &d, false)?));
    cases.push((
        "extra_zip_member",
        package(&source, &transfer_archive::descriptor(), true)?,
    ));
    let mut rejected = vec![];
    for (name, candidate) in cases {
        if verify(&candidate).is_ok() {
            return Err(format!("mutation accepted: {name}"));
        }
        rejected.push(name.to_string());
    }
    let original_order = [
        "wrong_power",
        "wrong_power_factor",
        "wrong_deduction_mode",
        "wrong_material_deduction",
        "wrong_speed",
        "wrong_focus",
        "missing_pass",
        "extra_pass",
        "powered_pass_bridge",
        "dropped_edge",
        "duplicate_edge",
        "wrong_geometry",
        "unknown_command",
        "descriptor_cycles",
        "extra_zip_member",
        "wrong_offsets",
    ];
    rejected.sort_by_key(|name| {
        original_order
            .iter()
            .position(|expected| expected == name)
            .unwrap()
    });
    Ok(rejected)
}
pub fn self_test() -> Result<Value> {
    let data = package(&synthetic(false), &transfer_archive::descriptor(), false)?;
    let mut report = verify(&data)?;
    let alternate = verify(&package(
        &synthetic(true),
        &transfer_archive::descriptor(),
        false,
    )?)?;
    if alternate["blocks"][0]["passes"]
        .as_array()
        .ok_or("passes")?
        .iter()
        .any(|p| p["orientation"] != "reverse")
    {
        return Err("alternate orientation".into());
    }
    report["status"] = json!("synthetic_self_test_passed_no_actual_transfer");
    report["accepted_alternate"] = json!("synthetic cyclic closed start and reversed orientation");
    report["rejected_mutations"] = json!(mutation_checks(&data)?);
    Ok(report)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn synthetic_and_mutants() {
        assert_eq!(
            self_test().unwrap()["rejected_mutations"]
                .as_array()
                .unwrap()
                .len(),
            16
        );
    }
    #[test]
    fn nonfinite_and_bad_grammar() {
        for bad in ["NaN", "inf", "1e999", &"9".repeat(400)] {
            let s = synthetic(false).replacen("X130", &format!("X{bad}"), 1);
            assert!(verify(&package(&s, &transfer_archive::descriptor(), false).unwrap()).is_err());
        }
    }
    #[test]
    fn archive_boundaries_and_duplicate_json() {
        assert!(verify(&vec![0; MAX_ARCHIVE + 1]).is_err());
        assert!(verify(b"not zip").is_err());
        let good = synthetic(false);
        let mut prefixed = b"unadmitted-prefix".to_vec();
        prefixed.extend(package(&good, &transfer_archive::descriptor(), false).unwrap());
        assert!(verify(&prefixed).is_err());
        for description in [
            r#"{"task_total":1,"task_total":1,"task_list":["t_0"],"t_0":{"cycle_num":1,"tool_type":"Laser","file_name":"1-laser_gcode.txt"}}"#,
            r#"{"task_total":1,"task_list":["t_0"],"t_0":{"cycle_num":1,"cycle_\u006eum":1,"tool_type":"Laser","file_name":"1-laser_gcode.txt"}}"#,
        ] {
            let mut z = ZipWriter::new(Cursor::new(vec![]));
            for (name, bytes) in [
                ("1-laser_gcode.txt", good.as_bytes()),
                ("describe.json", description.as_bytes()),
            ] {
                z.start_file(name, SimpleFileOptions::default()).unwrap();
                z.write_all(bytes).unwrap();
            }
            assert!(verify(&z.finish().unwrap().into_inner()).is_err());
        }
    }
    #[test]
    fn line_separator_compatibility() {
        for separator in ["\r", "\r\n", "\u{2028}"] {
            let s = synthetic(false).replace('\n', separator);
            verify(&package(&s, &transfer_archive::descriptor(), false).unwrap()).unwrap();
        }
    }
}
