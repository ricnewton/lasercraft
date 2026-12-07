//! Process-boundary checks for the independent spaced cubic predictor.
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

fn binary() -> &'static str {
    env!("CARGO_BIN_EXE_spaced-model-check")
}

fn run_input(name: &str, input: &Value) -> std::process::Output {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/spaced-model-adapter");
    fs::create_dir_all(&directory).unwrap();
    let path = directory.join(format!("{name}-{}.json", std::process::id()));
    fs::write(&path, serde_json::to_vec(input).unwrap()).unwrap();
    let output = Command::new(binary())
        .args(["--groups-json", path.to_str().unwrap()])
        .output()
        .unwrap();
    fs::remove_file(path).unwrap();
    output
}

#[test]
fn self_test_and_retained_accepted_fixture_match() {
    let output = Command::new(binary()).arg("--self-test").output().unwrap();
    assert!(output.status.success());
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["status"], "sanity_only");
    assert_eq!(report["boundary_parameter"], json!([0, 1.0]));
    assert_eq!(report["bounded_step_refusals"], 1);

    let retained: Value = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../tests/fixtures/evidence/studio-discovery/native-spaced-accepted-20261016/order/expected.json"
    )))
    .unwrap();
    let output = run_input(
        "retained",
        &json!({"groups":retained["staged_world_f32_groups"],"step":0.1}),
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let actual: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        actual["points"],
        retained["variants"]["spaced_raw"]["raw_world_f32"]
    );
    assert_eq!(
        actual["params"],
        retained["variants"]["spaced_raw"]["params"]
    );
    assert_eq!(
        actual["lengths"],
        retained["spaced_contract"]["segment_lengths_double"]
    );
    assert_eq!(
        actual["total_length"],
        retained["spaced_contract"]["total_length_double"]
    );
    assert_eq!(actual["straight"], json!([false, false]));
}

#[test]
fn boundaries_and_budgets_refuse_or_select_expected_group() {
    let straight = json!([[0, 0], [1.0 / 3.0, 0], [2.0 / 3.0, 0], [1, 0]]);
    let boundary = run_input(
        "boundary",
        &json!({"groups":[straight,[[1,0],[4.0/3.0,0],[5.0/3.0,0],[2,0]]],"step":1.0}),
    );
    assert!(boundary.status.success());
    let actual: Value = serde_json::from_slice(&boundary.stdout).unwrap();
    assert_eq!(actual["params"][1], json!([0, 1.0]));

    let long = json!([[0, 0], [1, 0], [2, 0], [3, 0]]);
    for (name, input, expected) in [
        (
            "points",
            json!({"groups":[long],"step":0.0001}),
            "spaced prediction exceeds 20000 points",
        ),
        (
            "tiny",
            json!({"groups":[long],"step":1e-9}),
            "spaced prediction exceeds 20000 points",
        ),
        (
            "groups",
            json!({"groups":vec![long.clone();65]}),
            "group count outside 1..64",
        ),
        (
            "overflow",
            json!({"groups":[long],"step":1e100}),
            "Float32 staging overflow",
        ),
        (
            "control-difference-overflow",
            json!({"groups":[[[-3e38,0],[-3e38,0],[-3e38,0],[3e38,0]]]}),
            "Float32 staging overflow",
        ),
    ] {
        let output = run_input(name, &input);
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains(expected));
    }

    let curved: Vec<_> = (0..64)
        .map(|i| {
            json!([
                [i, 0],
                [i as f64 + 0.25, 0.5],
                [i as f64 + 0.75, 0.5],
                [i + 1, 0]
            ])
        })
        .collect();
    let output = run_input("speed", &json!({"groups":curved,"step":0.005}));
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("derivative evaluation cap"));
}

#[test]
fn malformed_and_oversized_json_are_refused() {
    let output = run_input("malformed", &json!({"groups":[[[0,0],[1,0],[2,0]]]}));
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("four points"));

    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/spaced-model-adapter");
    fs::create_dir_all(&directory).unwrap();
    let path = directory.join(format!("oversized-{}.json", std::process::id()));
    fs::write(&path, vec![b' '; 1024 * 1024 + 1]).unwrap();
    let output = Command::new(binary())
        .args(["--groups-json", path.to_str().unwrap()])
        .output()
        .unwrap();
    fs::remove_file(path).unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("exceeds 1 MiB"));
}
