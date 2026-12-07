//! Offline process boundaries plus independent regeneration of immutable hypotheses.
use lasercraft_verification::support::original_fixture;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};
fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}
fn directory(case: &str) -> String {
    format!(
        "tests/fixtures/evidence/studio-discovery/native-{}-20261016",
        match case {
            "arc" => "arc-quarter",
            "conic" => "conic-selector",
            _ => "spaced-accepted",
        }
    )
}
fn invoke(case: &str, command: &str, path: Option<&Path>) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_original-fixture-check"));
    cmd.args(["--case", case, command]);
    if let Some(path) = path {
        cmd.arg(path);
    }
    cmd.output().unwrap()
}
fn success(output: Output) -> Value {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}
#[test]
fn retained_original_outputs_and_all_hypotheses_are_independently_checked() {
    for (case, count) in [("arc", 125), ("conic", 256), ("spaced", 11)] {
        let frozen: Value = serde_json::from_slice(
            &fs::read(root().join(directory(case)).join("order/expected.json")).unwrap(),
        )
        .unwrap();
        let preview = success(invoke(case, "preview", None));
        assert_eq!(preview["historical_source_models"], frozen["source_models"]);
        let verified = success(invoke(
            case,
            "verify",
            Some(&root().join(directory(case)).join("generated.txt")),
        ));
        assert_eq!(verified["status"], "matches_one_frozen_source_hypothesis");
        assert_eq!(verified["g1_count"], count);
        assert_eq!(verified["g0_count"], 2);
        assert_eq!(verified["powered_runs"], 1);
        assert!(verified["max_coordinate_error_mm"].as_f64().unwrap() <= 0.00051);
        let report = success(invoke(case, "self-test", None));
        assert_eq!(report["rejected_mutations"].as_array().unwrap().len(), 10);
        assert_eq!(
            report[if case == "conic" {
                "accepted_frozen"
            } else {
                "accepted_hypotheses"
            }]
            .as_array()
            .unwrap()
            .len(),
            if case == "arc" { 4 } else { 2 }
        );
        let prepare = invoke(case, "prepare", None);
        assert!(!prepare.status.success());
        assert!(
            String::from_utf8_lossy(&prepare.stderr).contains("unimplemented historical action")
        );
    }
}
#[test]
fn full_motion_is_required_and_line_boundaries_cannot_hide_opcodes() {
    let dir = root().join(directory("arc"));
    let original = fs::read_to_string(dir.join("generated.txt")).unwrap();
    let path = root().join(format!(
        "target/original-fixture-mutants-{}.txt",
        std::process::id()
    ));
    for sep in [
        "\n", "\r\n", "\r", "\u{b}", "\u{c}", "\u{1c}", "\u{1d}", "\u{1e}", "\u{85}", "\u{2028}",
        "\u{2029}",
    ] {
        fs::write(&path, original.replace('\n', sep)).unwrap();
        success(invoke("arc", "verify", Some(&path)));
        let hidden = original.replacen(
            "# INDEPENDENT CONTOUR START",
            &format!("# INDEPENDENT CONTOUR START{sep}M3S90"),
            1,
        );
        fs::write(&path, hidden).unwrap();
        assert!(!invoke("arc", "verify", Some(&path)).status.success());
    }
    fs::write(&path, vec![b' '; 1024 * 1024 + 1]).unwrap();
    let output = invoke("arc", "verify", Some(&path));
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("exceeds 1 MiB"));
    fs::remove_file(path).unwrap();
}
#[test]
fn frozen_pins_and_recomputed_candidates_both_reject_changes_without_python_runtime() {
    let source = root();
    let temp = source.join(format!(
        "target/original-fixture-isolated-{}",
        std::process::id()
    ));
    let case_dir = directory("spaced");
    for relative in [
        format!("{case_dir}/preparation.json"),
        format!("{case_dir}/order/vector.svg"),
        format!("{case_dir}/order/manifest.json"),
        format!("{case_dir}/order/expected.json"),
        "tests/fixtures/evidence/studio-discovery/native-curve-repeat/curve-manifest.json"
            .to_owned(),
    ] {
        let dest = temp.join(&relative);
        fs::create_dir_all(dest.parent().unwrap()).unwrap();
        fs::copy(source.join(relative), dest).unwrap();
    }
    assert!(!temp.join("lab").exists());
    original_fixture::load(&temp, original_fixture::Case::Spaced).unwrap();
    let path = temp.join(&case_dir).join("order/expected.json");
    let mut frozen: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    frozen["variants"]["spaced_raw"]["params"][1][1] = json!(0.5);
    let bytes = serde_json::to_vec_pretty(&frozen).unwrap();
    fs::write(&path, &bytes).unwrap();
    assert!(
        original_fixture::load(&temp, original_fixture::Case::Spaced)
            .unwrap_err()
            .contains("order file pin")
    );
    // Even an updated artifact checksum cannot bless altered numeric expectations.
    let prep_path = temp.join(case_dir).join("preparation.json");
    let mut prep: Value = serde_json::from_slice(&fs::read(&prep_path).unwrap()).unwrap();
    for pin in prep["fixture_files"][0]["files"].as_array_mut().unwrap() {
        if pin["filename"] == "expected.json" {
            pin["bytes"] = json!(bytes.len());
            pin["sha256"] = json!(format!("{:x}", Sha256::digest(&bytes)));
        }
    }
    fs::write(&prep_path, serde_json::to_vec(&prep).unwrap()).unwrap();
    let error = original_fixture::load(&temp, original_fixture::Case::Spaced).unwrap_err();
    assert!(
        error.contains("spaced complete variants.spaced_raw.params"),
        "{error}"
    );
    fs::remove_dir_all(temp).unwrap();
}
