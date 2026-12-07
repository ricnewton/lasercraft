use std::{fs, process::Command};

#[test]
fn vector_checker_process_accepts_native_edges_and_refuses_bridge() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let output = root.join("target/vector-adapter-tests").join(format!(
        "{}-{:016x}",
        std::process::id(),
        rand::random::<u64>()
    ));
    fs::create_dir_all(&output).unwrap();
    let program = "G0X21Y50\nG1X41Y50S10F1200\nG0X151Y100\nG1X171Y100\n";
    let input = output.join("motion.gcode");
    let expected = root
        .join("tests/fixtures/evidence/vector-planner-integration-20261016/default-two-open.json");
    fs::write(&input, program).unwrap();
    let run = || {
        Command::new(env!("CARGO_BIN_EXE_vector-output-check"))
            .arg(&input)
            .arg(&expected)
            .output()
            .unwrap()
    };
    let valid = run();
    assert!(
        valid.status.success(),
        "{}",
        String::from_utf8_lossy(&valid.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&valid.stdout).unwrap();
    assert_eq!(report["powered_edges"].as_array().unwrap().len(), 2);
    assert_eq!(report["powered_length"], 40.0);
    assert_eq!(report["powered_edges"][0]["edge"], "B0");
    assert_eq!(report["powered_edges"][1]["edge"], "A0");
    fs::write(output.join("report.json"), &valid.stdout).unwrap();

    fs::write(&input, program.replace("G0X151Y100", "G1X151Y100")).unwrap();
    let invalid = run();
    assert!(!invalid.status.success());
    assert!(
        invalid.stdout.is_empty(),
        "rejection must not emit a valid report"
    );
    assert!(!invalid.stderr.is_empty());
}
