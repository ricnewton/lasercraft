//! Independent semantic reader for compact linear motion and retained native edges.
//! No production planner, parser, or expected-output generation is used here.
use regex::Regex;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::LazyLock,
};

static RECORD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\AG([01])(?:[XYZSF][-+]?(?:[0-9]+(?:\.[0-9]*)?|\.[0-9]+))*\z").unwrap()
});
static WORD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"([XYZSF])([-+]?(?:[0-9]+(?:\.[0-9]*)?|\.[0-9]+))").unwrap());
static META: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(?:source|object)[=_: ]+([^\s;,]+).*?contour[=_: ]+([0-9]+).*?pass[=_: ]+([0-9]+)",
    )
    .unwrap()
});
fn number(value: &Value) -> Result<f64, String> {
    value
        .as_f64()
        .filter(|n| n.is_finite())
        .ok_or_else(|| format!("expected finite number: {value}"))
}
fn point(value: &Value) -> Result<[f64; 2], String> {
    let values = value
        .as_array()
        .filter(|a| a.len() == 2)
        .ok_or("expected XY point")?;
    Ok([number(&values[0])?, number(&values[1])?])
}
fn distance(a: [f64; 2], b: [f64; 2]) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

pub fn verify(program: &str, expected: &Value) -> Result<Value, String> {
    let tolerance = expected
        .get("tolerance")
        .map(number)
        .transpose()?
        .unwrap_or(1e-6);
    if tolerance < 0. {
        return Err("negative tolerance".into());
    }
    let edges = expected["edges"].as_object().ok_or("expected edge map")?;
    let mut position = [0.; 3];
    let (mut power, mut feed) = (None, None);
    let mut metadata = Value::Null;
    let mut powered = Vec::new();
    let mut connectors = Vec::new();
    for line in program.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if line.starts_with(['#', ';', '(']) {
            if let Some(m) = META.captures(line) {
                let contour = m[2].parse::<u64>().map_err(|_| "contour index overflow")?;
                let pass = m[3].parse::<u64>().map_err(|_| "pass index overflow")?;
                metadata = json!({"source_id":&m[1],"contour_index":contour,"pass_index":pass});
            }
            continue;
        }
        let record = RECORD
            .captures(line)
            .ok_or_else(|| format!("unsupported header/record form: {line}"))?;
        let mut fields = BTreeMap::new();
        for word in WORD.captures_iter(line) {
            let value = word[2].parse::<f64>().map_err(|_| "invalid numeric word")?;
            if !value.is_finite() || fields.insert(word[1].as_bytes()[0], value).is_some() {
                return Err(format!("duplicate or nonfinite word: {line}"));
            }
        }
        let before = [position[0], position[1]];
        for (i, axis) in b"XYZ".iter().enumerate() {
            if let Some(value) = fields.get(axis) {
                position[i] = *value;
            }
        }
        power = fields.get(&b'S').copied().or(power);
        feed = fields.get(&b'F').copied().or(feed);
        let after = [position[0], position[1]];
        if &record[1] == "0" {
            if before != after {
                connectors.push(json!([before, after]));
            }
            continue;
        }
        let mut matches = Vec::new();
        for (key, edge) in edges {
            let points = edge["points"]
                .as_array()
                .filter(|p| p.len() == 2)
                .ok_or("expected two edge endpoints")?;
            let (a, b) = (point(&points[0])?, point(&points[1])?);
            let forward = distance(before, a) <= tolerance && distance(after, b) <= tolerance;
            let reverse = distance(before, b) <= tolerance && distance(after, a) <= tolerance;
            if forward || reverse {
                matches.push((key, if forward { "forward" } else { "reverse" }, edge));
            }
        }
        if matches.len() != 1 {
            return Err(format!(
                "powered move is bridge, unknown edge, or ambiguous: {before:?} -> {after:?}"
            ));
        }
        let (key, direction, edge) = matches[0];
        if !edge["direction"].is_null() && edge["direction"] != direction {
            return Err(format!("edge direction mismatch on {key}"));
        }
        if power != Some(number(&edge["power"])?)
            || feed != Some(number(&edge["feed"])?)
            || position[2] != edge.get("z").map(number).transpose()?.unwrap_or(0.)
        {
            return Err(format!("modal S/F/Z mismatch on {key}"));
        }
        if !metadata.is_null()
            && edge["identity"].as_object().is_some_and(|v| !v.is_empty())
            && metadata != edge["identity"]
        {
            return Err(format!("source/contour/pass metadata mismatch on {key}"));
        }
        powered.push(
            json!({"edge":key,"direction":direction,"source_id":metadata["source_id"],
            "contour_index":metadata["contour_index"],"pass_index":metadata["pass_index"],
            "start":before,"end":after,"power":power,"feed":feed,"length":distance(before,after)}),
        );
    }
    let mut sources = BTreeSet::new();
    for (key, edge) in edges {
        let count = powered.iter().filter(|v| v["edge"] == *key).count() as u64;
        let expected_count = edge
            .get("multiplicity")
            .map(|v| v.as_u64().ok_or("invalid multiplicity"))
            .transpose()?
            .unwrap_or(1);
        if count != expected_count {
            return Err(format!(
                "edge {key} multiplicity {count} != {expected_count}"
            ));
        }
        if let Some(source) = edge["identity"]["source_id"].as_str() {
            sources.insert(source);
        }
    }
    let length = powered
        .iter()
        .map(|v| number(&v["length"]))
        .collect::<Result<Vec<_>, _>>()?
        .iter()
        .sum::<f64>();
    if !length.is_finite() || (length - number(&expected["powered_length"])?).abs() > tolerance {
        return Err("powered length mismatch".into());
    }
    if !expected["order"].is_null()
        && json!(powered.iter().map(|v| &v["edge"]).collect::<Vec<_>>()) != expected["order"]
    {
        return Err("powered edge order mismatch".into());
    }
    if !expected["source_order"].is_null()
        && powered.iter().all(|v| !v["source_id"].is_null())
        && json!(powered.iter().map(|v| &v["source_id"]).collect::<Vec<_>>())
            != expected["source_order"]
    {
        return Err("source order / contour association mismatch".into());
    }
    Ok(
        json!({"powered_edges":powered,"powered_length":length,"connectors":connectors,"logical_source_ids":sources}),
    )
}
const GOOD: &str = "G0X21Y50\nG1X41Y50S10F1200\nG0X151Y100\nG1X171Y100\n";
fn fixture() -> Value {
    serde_json::from_str(include_str!(
        "../../../tests/fixtures/evidence/vector-planner-integration-20261016/default-two-open.json"
    ))
    .unwrap()
}
pub fn self_test() -> Result<(), String> {
    let expected = fixture();
    verify(GOOD, &expected)?;
    for mutation in [
        GOOD.replace("G0X151Y100", "G1X151Y100"),
        GOOD.replace("X41Y50", "X42Y50"),
        GOOD.replace("S10", "S9"),
        GOOD.replace("F1200", "F900"),
        GOOD.replace("G0X151Y100", "G0X21Y50"),
        GOOD.replace("G0X21Y50\nG1X41Y50", "G0X41Y50\nG1X21Y50"),
    ] {
        if verify(&mutation, &expected).is_ok() {
            return Err("negative mutation accepted".into());
        }
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn retained_six_mutations() {
        self_test().unwrap();
    }
    #[test]
    fn strict_words_and_modal_z() {
        for replacement in ["S10S10", "S1e1", "SNaN", "Sinf", " S10", "Z1S10"] {
            assert!(
                verify(&GOOD.replace("S10", replacement), &fixture()).is_err(),
                "{replacement}"
            );
        }
        assert!(
            verify(
                &GOOD.replace("S10", &format!("S{}", "9".repeat(400))),
                &fixture()
            )
            .is_err()
        );
    }
    #[test]
    fn metadata_is_case_insensitive_and_sticky_but_identity_is_exact() {
        let program = format!(
            "; SoUrCe: original-B CoNtOuR_0 PaSs=0\n{}",
            GOOD.replace("G1X41", "; ordinary comment\nG1X41")
                .replace("G0X151", "; object original-A contour:0 pass_0\nG0X151")
        );
        let report = verify(&program, &fixture()).unwrap();
        assert_eq!(report["powered_edges"][0]["source_id"], "original-B");
        for wrong in [
            program.replace("original-B", "wrong"),
            program.replace("CoNtOuR_0", "contour_1"),
            program.replace("PaSs=0", "pass=1"),
        ] {
            assert!(verify(&wrong, &fixture()).is_err());
        }
        let mut expected = fixture();
        expected["source_order"] = json!(["original-A", "original-B"]);
        assert!(verify(&program, &expected).is_err());
    }
    #[test]
    fn rejects_missing_repeated_ambiguous_edges_and_invalid_tolerance() {
        assert!(verify("", &fixture()).is_err());
        assert!(verify(&GOOD.repeat(2), &fixture()).is_err());
        let mut expected = fixture();
        expected["edges"]["duplicate"] = expected["edges"]["B0"].clone();
        assert!(verify(GOOD, &expected).is_err());
        expected = fixture();
        expected["tolerance"] = json!(-1);
        assert!(verify(GOOD, &expected).is_err());
    }
}
