//! Native-arc oracle process boundary and retained fixture checks.
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

fn binary() -> &'static str {
    env!("CARGO_BIN_EXE_native-arc-check")
}

fn run_case(name: &str, input: &Value) -> std::process::Output {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/arc-model-adapter");
    fs::create_dir_all(&directory).unwrap();
    let path = directory.join(format!("{name}-{}.json", std::process::id()));
    fs::write(&path, serde_json::to_vec(input).unwrap()).unwrap();
    let output = Command::new(binary())
        .args(["--case-json", path.to_str().unwrap()])
        .output()
        .unwrap();
    fs::remove_file(path).unwrap();
    output
}

#[test]
fn original_actions_and_quarter_categories() {
    let output = Command::new(binary()).arg("self-test").output().unwrap();
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        "arc model self-test PASS"
    );
    let output = Command::new(binary()).arg("quarter-json").output().unwrap();
    assert!(output.status.success());
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["source_plus_one"]["arc"]["segments"], 2);
    assert_eq!(
        report["source_plus_one"]["uniform"]["straight"],
        json!([false, false, true])
    );
    assert_eq!(report["source_plus_one"]["g1_count"], 125);
    assert_eq!(report["ceil"]["arc"]["segments"], 1);
    assert_eq!(report["ceil"]["g1_count"], 118);
    assert_eq!(
        report["source_plus_one"]["Z_uses_stored_end"],
        report["source_plus_one"]["arc_stored_end_before_Z"]
    );
}

#[test]
fn supplied_relative_degenerate_and_overflow_cases() {
    let quarter = json!({"rx":10,"ry":10,"rotation_degrees":0,"large_arc":0,"sweep":1,"x":10,"y":10,"relative":true});
    let output = run_case(
        "relative",
        &json!({"start":[1,2],"arc":quarter,"uniform":true}),
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["path_cursor_after_arc"], json!([11.0, 12.0]));
    assert_eq!(report["arc"]["branch"], "arc");

    let degenerate =
        json!({"rx":0,"ry":10,"rotation_degrees":0,"large_arc":0,"sweep":1,"x":10,"y":0});
    let output = run_case(
        "degenerate",
        &json!({"start":[0,0],"arc":degenerate,"close":true,"uniform":true}),
    );
    assert!(output.status.success());
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["arc"]["branch"], "line");
    assert_eq!(report["arc_stored_end_before_Z"], json!([10.0, 0.0]));
    assert_eq!(report["group_count"], 2);

    let overflow =
        json!({"rx":1e100,"ry":10,"rotation_degrees":0,"large_arc":0,"sweep":1,"x":10,"y":10});
    let output = run_case("overflow", &json!({"start":[0,0],"arc":overflow}));
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("Float32 arithmetic overflow"));
}

#[test]
fn malformed_and_oversized_input_are_refused() {
    let output = run_case("missing", &json!({"start":[0,0]}));
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("case needs arc token"));
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/arc-model-adapter");
    fs::create_dir_all(&directory).unwrap();
    let path = directory.join(format!("oversized-{}.json", std::process::id()));
    fs::write(&path, vec![b' '; 1024 * 1024 + 1]).unwrap();
    let output = Command::new(binary())
        .args(["--case-json", path.to_str().unwrap()])
        .output()
        .unwrap();
    fs::remove_file(path).unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("exceeds 1 MiB"));
}
