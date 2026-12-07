//! Independent retained-transfer and malformed-input proof through the CLI boundary.
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};
fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}
fn fixture(name: &str) -> PathBuf {
    root().join(format!("tests/fixtures/evidence/native-{name}-20261016"))
}
fn invoke(archive: &Path, document: &Path, extra: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_canonical-transfer-check"))
        .arg("--archive")
        .arg(archive)
        .arg("--document")
        .arg(document)
        .args(extra)
        .output()
        .unwrap()
}
#[test]
fn four_retained_documents_and_captured_archives_match() {
    for (name, count, mode, reason) in [
        ("canonical-adapter", 257, "uniform", "straight_group"),
        (
            "conic-selector",
            256,
            "uniform",
            "non_elliptic_discriminant",
        ),
        ("spaced-adapter", 11, "spaced", "within_bound"),
        ("arc-adapter", 125, "uniform", "straight_group"),
    ] {
        let dir = fixture(name);
        let output = invoke(
            &dir.join("received-task.zip"),
            &dir.join("authored-document.json"),
            &[],
        );
        assert!(
            output.status.success(),
            "{name}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let actual: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(actual["status"], "source_derived_transfer_match");
        assert_eq!(actual["g1_count"], count, "{name}");
        assert_eq!(actual["sample_mode"], mode);
        assert_eq!(actual["selector_reason"], reason);
        assert!(actual["g0_max_error_mm"].as_f64().unwrap() <= 0.00051);
        assert!(actual["g1_max_error_mm"].as_f64().unwrap() <= 0.00051);
    }
}
#[test]
fn self_test_rejects_all_retained_mutations_and_checks_both_sampling_branches() {
    let dir = fixture("canonical-adapter");
    let output = invoke(
        &dir.join("received-task.zip"),
        &dir.join("authored-document.json"),
        &["--self-test"],
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let actual: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        actual["rejected_mutations"],
        json!([
            "power",
            "coordinate",
            "missing_g1",
            "extra_g1",
            "powered_bridge",
            "descriptor_cycles",
            "descriptor_members",
            "extra_member"
        ])
    );
    assert_eq!(actual["single_c_prediction"]["g1_count"], 256);
    assert_eq!(
        actual["accepted_two_c_prediction"]["synthetic_archive_verified"],
        true
    );
    assert_eq!(
        actual["shifted_quarter_arc_prediction"]["synthetic_archive_verified"],
        true
    );
    assert_eq!(
        actual["shifted_quarter_arc_prediction"]["refused_documents"],
        json!([
            "missing_close",
            "wrong_close",
            "wrong_end",
            "wrong_sweep",
            "unknown_field"
        ])
    );
    assert_eq!(
        actual["refused_selector_results"],
        json!(["unknown", "inconsistent_positive"])
    );
}
#[test]
fn fixed_settings_invalid_json_input_bound_and_result_exclusivity() {
    let dir = fixture("canonical-adapter");
    let archive = dir.join("received-task.zip");
    let temp = root().join(format!(
        "target/canonical-transfer-adapter-{}",
        std::process::id()
    ));
    fs::create_dir_all(&temp).unwrap();
    let path = temp.join("document.json");
    let result = temp.join("result.json");
    let original: Value =
        serde_json::from_slice(&fs::read(dir.join("authored-document.json")).unwrap()).unwrap();
    for (field, value) in [
        ("power_percent", json!(2.0)),
        ("speed_mm_s", json!(17.0)),
        ("passes", json!(2)),
    ] {
        let mut changed = original.clone();
        changed["processing_settings"][0]["cut"]["settings"][field] = value;
        fs::write(&path, serde_json::to_vec(&changed).unwrap()).unwrap();
        assert!(!invoke(&archive, &path, &[]).status.success());
    }
    fs::write(&path, b"{broken").unwrap();
    assert!(!invoke(&archive, &path, &[]).status.success());
    fs::write(&path, vec![b' '; 1024 * 1024 + 1]).unwrap();
    let output = invoke(&archive, &path, &[]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("exceeds 1 MiB"));
    fs::write(&path, serde_json::to_vec(&original).unwrap()).unwrap();
    fs::write(&result, b"retain").unwrap();
    let output = invoke(
        &archive,
        &path,
        &["--result-json", result.to_str().unwrap()],
    );
    assert!(!output.status.success());
    assert_eq!(fs::read(&result).unwrap(), b"retain");
    fs::remove_dir_all(temp).unwrap();
}

fn repackage(program: &[u8], descriptor: &[u8]) -> Vec<u8> {
    use std::io::{Cursor, Write};
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (name, bytes) in [
        ("1-laser_gcode.txt", program),
        ("describe.json", descriptor),
    ] {
        zip.start_file(name, options).unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

#[test]
fn python_line_boundaries_are_accepted_and_cannot_hide_outside_motion() {
    use std::io::{Cursor, Read};
    let dir = fixture("canonical-adapter");
    let mut archive = zip::ZipArchive::new(Cursor::new(
        fs::read(dir.join("received-task.zip")).unwrap(),
    ))
    .unwrap();
    let mut program = String::new();
    archive
        .by_name("1-laser_gcode.txt")
        .unwrap()
        .read_to_string(&mut program)
        .unwrap();
    let mut descriptor = Vec::new();
    archive
        .by_name("describe.json")
        .unwrap()
        .read_to_end(&mut descriptor)
        .unwrap();
    let normalized = program.lines().collect::<Vec<_>>().join("\n") + "\n";
    let path = root().join(format!(
        "target/canonical-separators-{}.zip",
        std::process::id()
    ));
    for separator in [
        "\n", "\r\n", "\r", "\u{b}", "\u{c}", "\u{1c}", "\u{1d}", "\u{1e}", "\u{85}", "\u{2028}",
        "\u{2029}",
    ] {
        fs::write(
            &path,
            repackage(normalized.replace('\n', separator).as_bytes(), &descriptor),
        )
        .unwrap();
        let output = invoke(&path, &dir.join("authored-document.json"), &[]);
        assert!(
            output.status.success(),
            "separator {separator:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );

        // The payload follows a comment, outside the sole vector block.
        let hidden = format!("# comment{separator}G0X0Y0\n{normalized}");
        fs::write(&path, repackage(hidden.as_bytes(), &descriptor)).unwrap();
        let output = invoke(&path, &dir.join("authored-document.json"), &[]);
        assert!(
            !output.status.success(),
            "hidden motion accepted for {separator:?}"
        );
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains("XY cut motion outside sole vector block")
        );
    }
    fs::remove_file(path).unwrap();
}

#[test]
fn malformed_central_directory_uncompressed_size_is_refused() {
    use std::io::{Cursor, Read};
    let dir = fixture("canonical-adapter");
    let mut archive = zip::ZipArchive::new(Cursor::new(
        fs::read(dir.join("received-task.zip")).unwrap(),
    ))
    .unwrap();
    let mut program = Vec::new();
    archive
        .by_name("1-laser_gcode.txt")
        .unwrap()
        .read_to_end(&mut program)
        .unwrap();
    let mut descriptor = Vec::new();
    archive
        .by_name("describe.json")
        .unwrap()
        .read_to_end(&mut descriptor)
        .unwrap();
    let mut bytes = repackage(&program, &descriptor);
    let central = bytes.windows(4).position(|p| p == b"PK\x01\x02").unwrap();
    let size_offset = central + 24;
    let size = u32::from_le_bytes(bytes[size_offset..size_offset + 4].try_into().unwrap());
    assert_eq!(size as usize, program.len());
    bytes[size_offset..size_offset + 4].copy_from_slice(&(size + 1).to_le_bytes());
    let path = root().join(format!(
        "target/canonical-central-size-{}.zip",
        std::process::id()
    ));
    fs::write(&path, bytes).unwrap();
    let output = invoke(&path, &dir.join("authored-document.json"), &[]);
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("task member size mismatch"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    fs::remove_file(path).unwrap();
}

#[test]
fn birch1137_requires_explicit_admission_and_matches_captured_complete_geometry() {
    let dir = root().join("tests/fixtures/evidence/birch-transfer-20261018");
    let archive = dir.join("received-task.zip");
    let document = dir.join("authored-document.json");
    assert!(!invoke(&archive, &document, &[]).status.success());
    let output = invoke(&archive, &document, &["--recipe", "birch1137"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        report["archive_sha256"],
        "50835fac4d9242885cc7aacdd78dc2cd750e715e5294c7e45ecc45c97b58d94c"
    );
    assert_eq!(
        report["document_sha256"],
        "f5adc8099c2df4dff13713832907a5ad6a7cfe3593040605a9bed66746cc936e"
    );
    assert_eq!(report["g0_count"], 2);
    assert_eq!(report["g1_count"], 257);
    assert_eq!(report["raw_point_count"], 259);
    assert_eq!(report["straight_classified"], json!([true, false]));
    assert_eq!(report["sample_mode"], "uniform");
    assert_eq!(report["admitted_recipe"]["power_s"], 900);
    assert_eq!(report["admitted_recipe"]["feed_f"], 360);
    assert_eq!(report["admitted_recipe"]["distance_mm"], 10);
    assert!(report["g1_max_error_mm"].as_f64().unwrap() <= 0.00051);
    assert!(
        report["limits"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v.as_str().unwrap().contains("setup and tail"))
    );
    let default_dir = fixture("canonical-adapter");
    assert!(
        !invoke(
            &default_dir.join("received-task.zip"),
            &default_dir.join("authored-document.json"),
            &["--recipe", "birch1137"]
        )
        .status
        .success()
    );
}

#[test]
fn birch_recipe_and_transfer_mutations_are_refused() {
    use std::io::{Cursor, Read};
    let dir = root().join("tests/fixtures/evidence/birch-transfer-20261018");
    let document = dir.join("authored-document.json");
    let archive_path = dir.join("received-task.zip");
    let original: Value = serde_json::from_slice(&fs::read(&document).unwrap()).unwrap();
    let mut zip = zip::ZipArchive::new(Cursor::new(fs::read(&archive_path).unwrap())).unwrap();
    let mut program = String::new();
    zip.by_name("1-laser_gcode.txt")
        .unwrap()
        .read_to_string(&mut program)
        .unwrap();
    let mut descriptor = Vec::new();
    zip.by_name("describe.json")
        .unwrap()
        .read_to_end(&mut descriptor)
        .unwrap();
    let temp = root().join(format!(
        "target/birch-transfer-mutants-{}",
        std::process::id()
    ));
    fs::create_dir_all(&temp).unwrap();
    let mutated_archive = temp.join("task.zip");
    let mutated_document = temp.join("document.json");
    for (name, before, after) in [
        ("power", "S900F360", "S899F360"),
        ("feed", "S900F360", "S900F361"),
        ("distance", "G0Z10.000", "G0Z9.000"),
        (
            "power factor",
            "\"powerFactor\":0.9",
            "\"powerFactor\":0.89",
        ),
        ("offset", "\"offset\":{\"x\":0", "\"offset\":{\"x\":1"),
        ("geometry", "G1X111.66Y99.998", "G1X112.66Y99.998"),
        (
            "extra pass",
            "# motion_end",
            "G1X111.66Y99.998S900F360\n# motion_end",
        ),
    ] {
        let changed = program.replacen(before, after, 1);
        assert_ne!(changed, program, "{name}");
        fs::write(&mutated_archive, repackage(changed.as_bytes(), &descriptor)).unwrap();
        assert!(
            !invoke(&mutated_archive, &document, &["--recipe", "birch1137"])
                .status
                .success(),
            "{name}"
        );
    }
    let mut desc: Value = serde_json::from_slice(&descriptor).unwrap();
    desc["t_0"]["cycle_num"] = json!(2);
    fs::write(
        &mutated_archive,
        repackage(program.as_bytes(), &serde_json::to_vec(&desc).unwrap()),
    )
    .unwrap();
    assert!(
        !invoke(&mutated_archive, &document, &["--recipe", "birch1137"])
            .status
            .success()
    );
    for name in [
        "power",
        "speed",
        "passes",
        "origin",
        "variant",
        "material",
        "recipe hash",
        "thickness",
        "geometry",
        "modifier",
    ] {
        let mut doc = original.clone();
        match name {
            "power" => {
                doc["processing_settings"][0]["cut"]["settings"]["power_percent"] = json!(89)
            }
            "speed" => doc["processing_settings"][0]["cut"]["settings"]["speed_mm_s"] = json!(7),
            "passes" => doc["processing_settings"][0]["cut"]["settings"]["passes"] = json!(2),
            "origin" => doc["processing_settings"][0]["cut"]["origin"]["kind"] = json!("custom"),
            "variant" => {
                doc["processing_settings"][0]["cut"]["origin"]["provenance"]["variant_id"] =
                    json!(1087245)
            }
            "material" => {
                doc["processing_settings"][0]["cut"]["origin"]["provenance"]["recipe_key"]["material_id"] =
                    json!(1138)
            }
            "recipe hash" => {
                doc["processing_settings"][0]["cut"]["origin"]["provenance"]["recipe_sha256"] =
                    json!("0".repeat(64))
            }
            "thickness" => doc["material_contexts"][0]["effective_thickness_mm"] = json!(4),
            "geometry" => {
                let x = doc["shapes"][0]["transform"]["translate_x"]
                    .as_f64()
                    .unwrap();
                doc["shapes"][0]["transform"]["translate_x"] = json!(x + 1.0);
            }
            _ => doc["processing_settings"][0]["cut"]["settings"]["kerf_enabled"] = json!(true),
        }
        doc["material_contexts"][0]["defaults"]["cut"] =
            doc["processing_settings"][0]["cut"].clone();
        fs::write(&mutated_document, serde_json::to_vec(&doc).unwrap()).unwrap();
        assert!(
            !invoke(&archive_path, &mutated_document, &["--recipe", "birch1137"])
                .status
                .success(),
            "{name}"
        );
    }
    fs::remove_dir_all(temp).unwrap();
}

#[test]
fn birch_complete_job_checks_independent_setup_context_and_all_non_motion_bytes() {
    use std::io::{Cursor, Read};
    let dir = root().join("tests/fixtures/evidence/birch-transfer-20261018");
    let archive = dir.join("received-task.zip");
    let document = dir.join("authored-document.json");
    let context = dir.join("setup-context.json");
    let extra = [
        "--recipe",
        "birch1137",
        "--complete-job",
        "--context",
        context.to_str().unwrap(),
    ];
    let output = invoke(&archive, &document, &extra);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["complete_job"]["non_motion_bytes_exact"], true);
    assert_eq!(
        report["complete_job"]["accessories"],
        json!([75, 500, 3, 2, 50])
    );
    assert!(
        invoke(
            &archive,
            &document,
            &["--recipe", "birch1137", "--complete-job"]
        )
        .status
        .code()
        .is_some_and(|n| n != 0)
    );
    assert!(
        !invoke(
            &archive,
            &document,
            &["--context", context.to_str().unwrap()]
        )
        .status
        .success()
    );
    assert!(
        !invoke(
            &archive,
            &document,
            &["--complete-job", "--context", context.to_str().unwrap()]
        )
        .status
        .success()
    );
    let mut zip = zip::ZipArchive::new(Cursor::new(fs::read(&archive).unwrap())).unwrap();
    let mut program = String::new();
    zip.by_name("1-laser_gcode.txt")
        .unwrap()
        .read_to_string(&mut program)
        .unwrap();
    let mut descriptor = Vec::new();
    zip.by_name("describe.json")
        .unwrap()
        .read_to_end(&mut descriptor)
        .unwrap();
    let temp = root().join(format!(
        "target/birch-complete-mutants-{}",
        std::process::id()
    ));
    fs::create_dir_all(&temp).unwrap();
    let mutated_archive = temp.join("task.zip");
    for (name, before, after) in [
        ("relative mode", "G90\n", "G91\n"),
        ("startup power", "M4 S0\n", "M4 S900\n"),
        ("backpack", "M9033 V75", "M9033 V100"),
        ("purifier", "M9039 C2", "M9039 C4"),
        ("deduction", "K11", "K583"),
        ("tail motion", "G0 X0 Y0", "G0 X1 Y0"),
        ("tail power reset", "M3 S0", "M3 S900"),
        ("tail missing", "M6\n", ""),
        ("extra opcode", "M6\n", "M6\nM4 S900\n"),
        ("reordered setup", "M19 S1\nM18 S0", "M18 S0\nM19 S1"),
        ("motion blank line", "G0Z10.000\n", "G0Z10.000\n\n"),
        (
            "motion boundary LF",
            "\"useOffset\":true}\n",
            "\"useOffset\":true}\n\n",
        ),
        ("motion CRLF", "G0Z10.000\n", "G0Z10.000\r\n"),
    ] {
        let changed = program.replacen(before, after, 1);
        assert_ne!(changed, program, "{name}");
        fs::write(&mutated_archive, repackage(changed.as_bytes(), &descriptor)).unwrap();
        assert!(
            !invoke(&mutated_archive, &document, &extra).status.success(),
            "{name}"
        );
    }
    let original: Value = serde_json::from_slice(&fs::read(&context).unwrap()).unwrap();
    let mutated_context = temp.join("context.json");
    for (pointer, value) in [
        (
            "/profile",
            json!({"m1_ultra20_w_explicit_planar":{"backpack":75,"ap2_automatic":500,"duct":3,"purifier":2,"purifier_later":50,"head_air_assist":"off"}}),
        ),
        ("/material_category", json!("plastic")),
        ("/manual_distance_mm", json!(11.0)),
        ("/translation/x_offset_mm", json!(29.0)),
        ("/translation/provenance", json!("document_coordinates")),
    ] {
        let mut changed = original.clone();
        *changed.pointer_mut(pointer).unwrap() = value;
        fs::write(&mutated_context, serde_json::to_vec(&changed).unwrap()).unwrap();
        assert!(
            !invoke(
                &archive,
                &document,
                &[
                    "--recipe",
                    "birch1137",
                    "--complete-job",
                    "--context",
                    mutated_context.to_str().unwrap()
                ]
            )
            .status
            .success(),
            "{pointer}"
        );
    }
    let mut changed = original;
    changed["physical_reviewed"] = json!(true);
    fs::write(&mutated_context, serde_json::to_vec(&changed).unwrap()).unwrap();
    assert!(
        !invoke(
            &archive,
            &document,
            &[
                "--recipe",
                "birch1137",
                "--complete-job",
                "--context",
                mutated_context.to_str().unwrap()
            ]
        )
        .status
        .success()
    );
    fs::remove_dir_all(temp).unwrap();
}
