use std::{fs, process::Command};

#[test]
fn clipboard_checker_process_checks_receipt_and_refuses_bad_input_or_overwrite() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let out = root.join("target/clipboard-adapter-tests").join(format!(
        "{}-{:016x}",
        std::process::id(),
        rand::random::<u64>()
    ));
    fs::create_dir_all(&out).unwrap();
    let fixture =
        root.join("tests/fixtures/evidence/clipboard-transfer-rust-20261018/received-task.zip");
    let report_path = out.join("report.json");
    let run = |args: &[&std::ffi::OsStr]| {
        Command::new(env!("CARGO_BIN_EXE_clipboard-transfer-check"))
            .args(args)
            .output()
            .unwrap()
    };
    let valid = run(&[
        fixture.as_os_str(),
        "--output".as_ref(),
        report_path.as_os_str(),
    ]);
    assert!(
        valid.status.success(),
        "{}",
        String::from_utf8_lossy(&valid.stderr)
    );
    assert_eq!(fs::read(&report_path).unwrap(), valid.stdout);
    let report: serde_json::Value = serde_json::from_slice(&valid.stdout).unwrap();
    assert_eq!(
        report["status"],
        "independent_clipboard_received_archive_match"
    );
    assert_eq!(report["rejected_mutations"].as_array().unwrap().len(), 16);
    let repeated = run(&[
        fixture.as_os_str(),
        "--output".as_ref(),
        report_path.as_os_str(),
    ]);
    assert!(!repeated.status.success());
    assert_eq!(fs::read(&report_path).unwrap(), valid.stdout);
    let bad = out.join("bad.zip");
    fs::write(&bad, b"not a task archive").unwrap();
    for args in [
        vec![bad.as_os_str()],
        vec![],
        vec![fixture.as_os_str(), "--self-test".as_ref()],
    ] {
        let rejected = run(&args);
        assert!(!rejected.status.success());
        assert!(rejected.stdout.is_empty());
    }
}
