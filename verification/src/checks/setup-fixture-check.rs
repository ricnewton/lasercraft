//! Independent JOB-008 setup reconstruction from normalized JSON evidence.
//! Reads retained manifests only when explicitly requested. No production job
//! builders, device code, or motion compiler are used here.
use clap::Parser;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

const GENERAL_HEAD: &str = "# M1 LITE HEAD\nG0 F9600\nM4 S0\nM19 S1\nM18 S0\nG90\nG0 Z0\n";
const GENERAL_TAIL: &str = "# M1 LITE TAIL\nG90\nG0 S0\nM3 S0\nG0 F10000\nG1 F10000\nG0 Z0\nG0 U0\nG0 W0\nG0 X0 Y0\nG4 P0.1\nM109 S0\nM6\n";
const ELEMENT_TAIL: &str =
    "# motion_end\n# M1 LITE LASER VECTOR TAIL\n# blockConfig={\"useOffset\":false}\nM4021 S1\n";
const FIXTURE_MAX_BYTES: u64 = 1024 * 1024;
const MANIFEST_MAX_BYTES: u64 = 2 * 1024 * 1024;
const GCODE_MAX_BYTES: u64 = 20 * 1024 * 1024;

#[derive(Parser)]
#[command(
    about = "Verify independent JOB-008 setup fixture hashes and optional retained manifests"
)]
struct Args {
    #[arg(long)]
    manifest_dir: Option<PathBuf>,
}

fn fail(message: impl Into<String>) -> Box<dyn std::error::Error> {
    std::io::Error::other(message.into()).into()
}

fn read_bounded(path: &Path, maximum: u64) -> Result<Vec<u8>> {
    use std::io::Read;
    let file = fs::File::open(path)?;
    if file.metadata()?.len() > maximum {
        return Err(fail(format!("{} exceeds byte limit", path.display())));
    }
    let mut bytes = Vec::new();
    file.take(maximum + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > maximum {
        return Err(fail(format!("{} exceeds byte limit", path.display())));
    }
    Ok(bytes)
}

fn sha256(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn describe(text: &str) -> Value {
    json!({"utf8_bytes":text.len(),"sha256":sha256(text.as_bytes())})
}

fn required<'a>(value: &'a Value, key: &str) -> Result<&'a Value> {
    value.get(key).ok_or_else(|| fail(format!("missing {key}")))
}

fn string<'a>(value: &'a Value, key: &str) -> Result<&'a str> {
    required(value, key)?
        .as_str()
        .ok_or_else(|| fail(format!("{key} must be text")))
}

fn number(value: &Value, key: &str) -> Result<u64> {
    required(value, key)?
        .as_u64()
        .ok_or_else(|| fail(format!("{key} must be a nonnegative integer")))
}

fn false_flag(value: &Value, key: &str) -> Result<()> {
    if required(value, key)? != false {
        return Err(fail(format!("{key} must be false")));
    }
    Ok(())
}

fn accessory_lines(context: &Value, modes: &[Value]) -> Result<(String, [u64; 6])> {
    if string(context, "model")? != "ZH009"
        || number(context, "power_watts")? != 20
        || string(context, "operation")? != "ordinary_planar_laser"
    {
        return Err(fail("unsupported model, power, or operation"));
    }
    for flag in [
        "walk_border",
        "print_cover",
        "legacy_air_assist",
        "air_pump_v2",
        "abnormal_shaking_head",
    ] {
        false_flag(context, flag)?;
    }
    let accessories = required(context, "accessories")?;
    if string(accessories, "ap2_mini_mode")? != "automatic"
        || string(accessories, "deduction_machine_class")? != "MD2"
    {
        return Err(fail("unsupported accessory mode or deduction class"));
    }
    let material = string(context, "material_category")?;
    if material != "Wood" && material != "Plastic" {
        return Err(fail("unsupported material category"));
    }
    let mut vector = [0_u64; 6];
    for mode in modes {
        let ratio = match mode.as_str() {
            Some("VECTOR_ENGRAVING") => {
                [1, 1, 1, if material == "Plastic" { 194 } else { 1 }, 1, 1]
            }
            Some("VECTOR_CUTTING") => [
                11,
                11,
                11,
                if material == "Plastic" { 583 } else { 11 },
                11,
                11,
            ],
            _ => return Err(fail("unsupported canvas mode")),
        };
        for (current, next) in vector.iter_mut().zip(ratio) {
            *current = (*current).max(next);
        }
    }
    let backpack = number(accessories, "backpack_gear")?;
    let ap2 = number(accessories, "ap2_mini_value")?;
    let fan = number(accessories, "duct_fan_gear")?;
    let purifier = number(accessories, "large_purifier_gear")?;
    let later = number(accessories, "later_purifier_gear")?;
    let deductions = "HIJKLM"
        .chars()
        .zip(vector)
        .map(|(letter, value)| format!("{letter}{value}"))
        .collect::<Vec<_>>()
        .join(" ");
    let lines = format!(
        "G198 P84 \"M9033 V{backpack}\"\nG198 P85 \"M9401 D2 V{ap2}\"\nM9064 B{fan}\nG198 P70 \"M9064 B{fan}\"\nG198 P78 \"M9064 B{fan}\"\nM9039 C{purifier}\nG198 P69 \"M9039 C{purifier}\"\nG198 P76 \"M9039 V{later}\"\nG198 P76 \"M9043 {deductions}\"\n"
    );
    Ok((lines, vector))
}

fn element_head(context: &Value, accessory: &str, normalized_power: u64) -> Result<String> {
    let power_factor = match normalized_power {
        20 => "0.02",
        30 => "0.03",
        _ => return Err(fail("unsupported normalized power")),
    };
    let offset = required(context, "calibration_offset_mm")?;
    let x = required(offset, "x")?;
    let y = required(offset, "y")?;
    if !x.is_number() || !y.is_number() {
        return Err(fail("calibration offsets must be numbers"));
    }
    let config = format!(
        "{{\"powerFactor\":{power_factor},\"offset\":{{\"x\":{x},\"y\":{y}}},\"useOffset\":true}}"
    );
    Ok(format!(
        "# M1 LITE LASER VECTOR START\n# gc={{}}\n{accessory}\n\nM4010 S1\nM204 V0\n\n\n# blockConfig={config}\n"
    ))
}

fn compare_description(actual: &str, expected: &Value, label: &str) -> Result<()> {
    if &describe(actual) != expected {
        return Err(fail(format!(
            "{label} normalized block hash/length mismatch"
        )));
    }
    Ok(())
}

fn manifest_filename(id: &str) -> Result<&'static str> {
    match id {
        "JOB-004" => Ok("LOCAL-REPEAT-manifest.json"),
        "JOB-005" => Ok("LOCAL-TRIANGLE-manifest.json"),
        "JOB-006" => Ok("LOCAL-CURVE-JOB006-manifest.json"),
        _ => Err(fail("unsupported JOB-008 case id")),
    }
}

fn verify_manifest(directory: &Path, case: &Value, heads: &[String]) -> Result<()> {
    let id = string(case, "id")?;
    let name = manifest_filename(id)?;
    let evidence = required(case, "evidence")?;
    let manifest_bytes = read_bounded(&directory.join(name), MANIFEST_MAX_BYTES)?;
    if sha256(&manifest_bytes) != string(evidence, "manifest_sha256")? {
        return Err(fail(format!("{id} manifest hash mismatch")));
    }
    let manifest: Value = serde_json::from_slice(&manifest_bytes)?;
    if string(&manifest, "head")? != GENERAL_HEAD || string(&manifest, "tail")? != GENERAL_TAIL {
        return Err(fail(format!("{id} manifest general strings mismatch")));
    }
    let elements = required(&manifest, "elements")?
        .as_array()
        .ok_or_else(|| fail("manifest elements must be an array"))?;
    if elements.len() != heads.len() {
        return Err(fail(format!("{id} manifest element count mismatch")));
    }
    for (element, head) in elements.iter().zip(heads) {
        if string(element, "head")? != head || string(element, "tail")? != ELEMENT_TAIL {
            return Err(fail(format!("{id} manifest element strings mismatch")));
        }
    }
    let gcode_name = name.replace("-manifest.json", "-gcode.txt");
    let gcode_bytes = read_bounded(&directory.join(gcode_name), GCODE_MAX_BYTES)?;
    if sha256(&gcode_bytes) != string(evidence, "gcode_sha256")?
        || gcode_bytes.len() as u64 != number(evidence, "gcode_utf8_bytes")?
    {
        return Err(fail(format!("{id} retained gcode hash/length mismatch")));
    }
    let gcode = std::str::from_utf8(&gcode_bytes)?;
    let prefix = format!("{GENERAL_HEAD}\n");
    if !gcode.starts_with(&prefix) {
        return Err(fail(format!(
            "{id} general head assembly boundary mismatch"
        )));
    }
    let mut cursor = prefix.len();
    for head in heads {
        if !gcode[cursor..].starts_with(head) {
            return Err(fail(format!(
                "{id} element head assembly boundary mismatch"
            )));
        }
        let search_from = cursor + head.len();
        let end = gcode[search_from..]
            .find(ELEMENT_TAIL)
            .ok_or_else(|| fail(format!("{id} element tail missing")))?
            + search_from;
        cursor = end + ELEMENT_TAIL.len();
    }
    if gcode[cursor..] != format!("{GENERAL_TAIL}\n") {
        return Err(fail(format!(
            "{id} general tail assembly boundary mismatch"
        )));
    }
    Ok(())
}

fn verify_fixture(fixture: &Value, manifest_dir: Option<&Path>) -> Result<Value> {
    let cases = required(fixture, "cases")?
        .as_array()
        .ok_or_else(|| fail("cases must be an array"))?;
    if cases.len() != 3 {
        return Err(fail("normalized fixture must contain three retained cases"));
    }
    let mut elements_checked = 0;
    for (index, case) in cases.iter().enumerate() {
        let id = string(case, "id")?;
        if id != ["JOB-004", "JOB-005", "JOB-006"][index] {
            return Err(fail("case order/id differs from retained fixture"));
        }
        let context = required(case, "context")?;
        let modes = required(case, "enabled_canvas_modes")?
            .as_array()
            .ok_or_else(|| fail("modes must be an array"))?;
        let expected = required(case, "expected")?;
        let (accessory, vector) = accessory_lines(context, modes)?;
        let expected_vector = required(expected, "deduction_vector")?
            .as_array()
            .ok_or_else(|| fail("deduction vector must be an array"))?;
        if expected_vector.len() != 6
            || expected_vector
                .iter()
                .zip(vector)
                .any(|(value, actual)| value.as_u64() != Some(actual))
        {
            return Err(fail(format!("{id} deduction vector mismatch")));
        }
        compare_description(
            GENERAL_HEAD,
            required(expected, "general_head")?,
            "general head",
        )?;
        compare_description(
            GENERAL_TAIL,
            required(expected, "general_tail")?,
            "general tail",
        )?;
        let expected_elements = required(expected, "elements")?
            .as_array()
            .ok_or_else(|| fail("elements must be an array"))?;
        let mut heads = Vec::with_capacity(expected_elements.len());
        for element in expected_elements {
            let power = number(element, "normalized_power_s")?;
            let head = element_head(context, &accessory, power)?;
            compare_description(&head, required(element, "head")?, "element head")?;
            compare_description(ELEMENT_TAIL, required(element, "tail")?, "element tail")?;
            if required(element, "power_factor")?.as_f64() != Some(power as f64 / 1000.0) {
                return Err(fail(format!("{id} power factor mismatch")));
            }
            heads.push(head);
            elements_checked += 1;
        }
        if let Some(directory) = manifest_dir {
            verify_manifest(directory, case, &heads)?;
        }
    }
    Ok(json!({"cases":cases.len(),"elements":elements_checked,
        "normalized_block_hashes_match":true,"private_manifest_bytes_checked":manifest_dir.is_some()}))
}

fn fixture_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../tests/fixtures/specs/draft/fixtures/JOB-008/neutral-planar-setup.json")
}

fn main() {
    if let Err(error) = run() {
        eprintln!("setup fixture check failed: {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let args = Args::parse();
    let fixture: Value =
        serde_json::from_slice(&read_bounded(&fixture_path(), FIXTURE_MAX_BYTES)?)?;
    let report = verify_fixture(&fixture, args.manifest_dir.as_deref())?;
    println!("{}", serde_json::to_string(&report)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Value {
        serde_json::from_str(include_str!(
            "../../../tests/fixtures/specs/draft/fixtures/JOB-008/neutral-planar-setup.json"
        ))
        .unwrap()
    }

    #[test]
    fn retained_normalized_fixture_matches_all_five_elements() {
        let report = verify_fixture(&fixture(), None).unwrap();
        assert_eq!(report["cases"], 3);
        assert_eq!(report["elements"], 5);
        assert_eq!(report["normalized_block_hashes_match"], true);
        assert_eq!(report["private_manifest_bytes_checked"], false);
    }

    #[test]
    fn altered_deduction_and_head_hash_are_refused() {
        let mut changed = fixture();
        changed["cases"][0]["expected"]["deduction_vector"][3] = json!(194);
        assert!(verify_fixture(&changed, None).is_err());
        let mut changed = fixture();
        changed["cases"][1]["expected"]["elements"][0]["head"]["sha256"] = json!("0".repeat(64));
        assert!(verify_fixture(&changed, None).is_err());
    }

    #[test]
    fn unsupported_context_or_missing_cases_are_refused() {
        let mut changed = fixture();
        changed["cases"][0]["context"]["model"] = json!("different");
        assert!(verify_fixture(&changed, None).is_err());
        let mut changed = fixture();
        changed["cases"].as_array_mut().unwrap().pop();
        assert!(verify_fixture(&changed, None).is_err());
    }

    #[test]
    fn optional_manifest_branch_rejects_missing_retained_files() {
        assert!(
            verify_fixture(
                &fixture(),
                Some(Path::new("/definitely-absent-job008-manifests"))
            )
            .is_err()
        );
    }

    #[test]
    fn optional_manifest_checks_exact_strings_and_assembly_boundaries() {
        let mut case = fixture()["cases"][0].clone();
        let (accessory, _) = accessory_lines(
            &case["context"],
            case["enabled_canvas_modes"].as_array().unwrap(),
        )
        .unwrap();
        let heads = case["expected"]["elements"]
            .as_array()
            .unwrap()
            .iter()
            .map(|element| {
                element_head(
                    &case["context"],
                    &accessory,
                    number(element, "normalized_power_s").unwrap(),
                )
                .unwrap()
            })
            .collect::<Vec<_>>();
        let manifest = json!({
            "head": GENERAL_HEAD,
            "tail": GENERAL_TAIL,
            "elements": heads.iter().map(|head| json!({"head":head,"tail":ELEMENT_TAIL})).collect::<Vec<_>>()
        });
        let mut gcode = format!("{GENERAL_HEAD}\n");
        for head in &heads {
            gcode.push_str(head);
            gcode.push_str("G1 X1\n");
            gcode.push_str(ELEMENT_TAIL);
        }
        gcode.push_str(&format!("{GENERAL_TAIL}\n"));

        let directory = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../target/setup-fixture-check-tests")
            .join(format!(
                "{}-{}",
                std::process::id(),
                std::thread::current()
                    .name()
                    .unwrap_or("unnamed")
                    .replace("::", "-")
            ));
        fs::create_dir_all(&directory).unwrap();
        let manifest_path = directory.join("LOCAL-REPEAT-manifest.json");
        let gcode_path = directory.join("LOCAL-REPEAT-gcode.txt");
        let manifest_bytes = serde_json::to_vec(&manifest).unwrap();
        fs::write(&manifest_path, &manifest_bytes).unwrap();
        fs::write(&gcode_path, &gcode).unwrap();
        case["evidence"]["manifest_sha256"] = json!(sha256(&manifest_bytes));
        case["evidence"]["gcode_sha256"] = json!(sha256(gcode.as_bytes()));
        case["evidence"]["gcode_utf8_bytes"] = json!(gcode.len());
        assert!(verify_manifest(&directory, &case, &heads).is_ok());

        let mut changed_manifest = manifest;
        changed_manifest["elements"][0]["tail"] = json!("different tail");
        let changed_bytes = serde_json::to_vec(&changed_manifest).unwrap();
        fs::write(&manifest_path, &changed_bytes).unwrap();
        case["evidence"]["manifest_sha256"] = json!(sha256(&changed_bytes));
        assert!(
            verify_manifest(&directory, &case, &heads)
                .unwrap_err()
                .to_string()
                .contains("manifest element strings mismatch")
        );
        fs::write(&manifest_path, &manifest_bytes).unwrap();
        case["evidence"]["manifest_sha256"] = json!(sha256(&manifest_bytes));

        let bad_gcode = gcode.replacen(&heads[0], &format!("# extra before head\n{}", heads[0]), 1);
        fs::write(&gcode_path, &bad_gcode).unwrap();
        case["evidence"]["gcode_sha256"] = json!(sha256(bad_gcode.as_bytes()));
        case["evidence"]["gcode_utf8_bytes"] = json!(bad_gcode.len());
        assert!(
            verify_manifest(&directory, &case, &heads)
                .unwrap_err()
                .to_string()
                .contains("element head assembly boundary mismatch")
        );
        fs::remove_dir_all(directory).unwrap();
    }
}
