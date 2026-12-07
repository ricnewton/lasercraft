use std::{
    fs,
    io::Write,
    process::{Command, Stdio},
};

#[test]
fn separate_builds_preserve_binary_task_and_pass_independent_reader() {
    let task = b"; serialization fixture, no machine qualification\nG1 X1 Y2\n\x00\xff\x80\r\n";
    let output = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../target/archive-adapter-tests")
        .join(format!(
            "{}-{:016x}",
            std::process::id(),
            rand::random::<u64>()
        ));
    fs::create_dir_all(&output).unwrap();
    fs::write(output.join("task.bin"), task).unwrap();
    for name in ["first.zip", "second.zip"] {
        let mut child = Command::new(env!("CARGO_BIN_EXE_archive-fixture"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(task).unwrap();
        let result = child.wait_with_output().unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        fs::write(output.join(name), result.stdout).unwrap();
    }
    let result = Command::new(env!("CARGO_BIN_EXE_job-archive-check"))
        .arg("--archive")
        .arg(output.join("first.zip"))
        .arg("--repeat-archive")
        .arg(output.join("second.zip"))
        .arg("--task")
        .arg(output.join("task.bin"))
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["result"], "PASS");
    assert_eq!(report["deterministic_rebuild"], true);
    // Pinned by the original independent Python report in job-preparation.
    assert_eq!(
        report["archive_sha256"],
        "8909bac2b2925e54442ae32a4212498daceb35d57e229900d53eab60ca8e03f7"
    );
    assert_eq!(report["entries"][0]["bytes"], task.len());
    assert_eq!(report["machine_sequence_verified"], false);
    assert_eq!(report["device_acceptance_verified"], false);
    fs::write(output.join("report.json"), result.stdout).unwrap();

    fs::write(output.join("wrong.bin"), b"different task").unwrap();
    let refused = Command::new(env!("CARGO_BIN_EXE_job-archive-check"))
        .arg("--archive")
        .arg(output.join("first.zip"))
        .arg("--task")
        .arg(output.join("wrong.bin"))
        .output()
        .unwrap();
    assert!(!refused.status.success());
    assert!(
        refused.stdout.is_empty(),
        "failure must not emit a PASS report"
    );
}
