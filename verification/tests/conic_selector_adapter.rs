//! CLI boundary proof for the independent staged conic selector.
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

fn binary() -> &'static str {
    env!("CARGO_BIN_EXE_conic-selector-check")
}

#[test]
fn default_report_and_explicit_bound_keep_retained_decisions() {
    let output = Command::new(binary()).output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        report["accepted_two_half_arcs_r0_2"]["reason"],
        "within_bound"
    );
    assert_eq!(
        report["rejected_nonellipse_fractional_asymmetric_c"]["reason"],
        "non_elliptic_discriminant"
    );
    let output = Command::new(binary())
        .args(["--bound", "0.05"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        report["accepted_two_half_arcs_r0_2"]["reason"],
        "residual_exceeds_bound"
    );
}

#[test]
fn supplied_staged_groups_are_checked_and_malformed_bound_is_refused() {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/conic-selector-adapter");
    fs::create_dir_all(&directory).unwrap();
    let path = directory.join(format!("groups-{}.json", std::process::id()));
    fs::write(
        &path,
        serde_json::to_vec(&json!({"groups":[[[0,0],[1,0],[2,0],[3,0]]]})).unwrap(),
    )
    .unwrap();
    let output = Command::new(binary())
        .args(["--groups-json", path.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(output.status.success());
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["reason"], "straight_group");

    fs::write(
        &path,
        serde_json::to_vec(&json!({"groups":[[[0,0],[1,0],[2,0],[3,0]]],"bound":"bad"})).unwrap(),
    )
    .unwrap();
    let output = Command::new(binary())
        .args(["--groups-json", path.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("bound must be numeric"));

    fs::write(
        &path,
        serde_json::to_vec(&json!({"groups":[[[-3e38,0],[-3e38,0],[-3e38,0],[3e38,0]]]})).unwrap(),
    )
    .unwrap();
    let output = Command::new(binary())
        .args(["--groups-json", path.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("Float32 arithmetic overflow"));

    fs::write(&path, vec![b' '; 1024 * 1024 + 1]).unwrap();
    let output = Command::new(binary())
        .args(["--groups-json", path.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("exceeds 1 MiB"));
    fs::remove_file(path).unwrap();
}
