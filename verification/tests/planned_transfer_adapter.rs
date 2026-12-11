//! Exact-byte reference checks and real malformed ZIP boundaries.
use lasercraft_verification::support::planned_transfer;
use serde_json::{Value, json};
use std::{
    fs,
    io::{Cursor, Read, Write},
    path::{Path, PathBuf},
    process::Command,
};
fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}
fn descriptor() -> Vec<u8> {
    serde_json::to_vec(&json!({"task_total":1,"task_list":["t_0"],"t_0":{"cycle_num":1,"tool_type":"Laser","file_name":"1-laser_gcode.txt"}})).unwrap()
}
fn archive(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in entries {
        zip.start_file(
            *name,
            zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored),
        )
        .unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap().into_inner()
}
fn duplicate(program: &[u8], desc: &[u8]) -> Vec<u8> {
    let mut bytes = archive(&[
        ("1-laser_gcode.txt", program),
        ("describe.json", desc),
        ("2-laser_gcode.txt", program),
    ]);
    let old = b"2-laser_gcode.txt";
    let indexes: Vec<_> = bytes
        .windows(old.len())
        .enumerate()
        .filter_map(|(i, s)| (s == old).then_some(i))
        .collect();
    assert_eq!(indexes.len(), 2);
    for i in indexes {
        bytes[i] = b'1';
    }
    bytes
}
#[test]
fn retained_square_exact_report_and_five_mutations() {
    let path = root().join("tests/fixtures/evidence/planned-process-20261016/received-task.zip");
    let bytes = fs::read(&path).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_planned-transfer-check"))
        .arg(&path)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report, planned_transfer::verify(&bytes).unwrap());
    assert_eq!(report["program_bytes"], 640);
    assert_eq!(
        report["native_reference_sha256"],
        planned_transfer::REFERENCE_SHA
    );
    let output = Command::new(env!("CARGO_BIN_EXE_planned-transfer-check"))
        .arg("--self-test")
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(
        output.stdout,
        b"PASS: valid archive and five rejected mutations\n"
    );
}
#[test]
fn duplicates_missing_extra_and_size_boundaries_are_refused() {
    let program = planned_transfer::expected_program(planned_transfer::REFERENCE).unwrap();
    let desc = descriptor();
    let duplicate = duplicate(&program, &desc);
    // Reproduce the old reader's blind spot: the crate hides the third physical entry.
    let mut old = zip::ZipArchive::new(Cursor::new(&duplicate)).unwrap();
    assert_eq!(old.len(), 2);
    let mut observed = Vec::new();
    old.by_name("1-laser_gcode.txt")
        .unwrap()
        .read_to_end(&mut observed)
        .unwrap();
    assert_eq!(observed, program);
    assert!(
        planned_transfer::verify(&duplicate)
            .unwrap_err()
            .contains("duplicated")
    );
    for bad in [
        archive(&[("1-laser_gcode.txt", &program)]),
        archive(&[
            ("1-laser_gcode.txt", &program),
            ("describe.json", &desc),
            ("extra.txt", b"extra"),
        ]),
        archive(&[
            ("1-laser_gcode.txt", &vec![b' '; 65537]),
            ("describe.json", &desc),
        ]),
        archive(&[
            ("1-laser_gcode.txt", &program),
            ("describe.json", &vec![b' '; 65537]),
        ]),
        vec![0; 1024 * 1024 + 1],
    ] {
        assert!(planned_transfer::verify(&bad).is_err());
    }
    let mut bad = archive(&[("1-laser_gcode.txt", &program), ("describe.json", &desc)]);
    let central = bad.windows(4).position(|s| s == b"PK\x01\x02").unwrap();
    let offset = central + 24;
    bad[offset..offset + 4].copy_from_slice(&((program.len() + 1) as u32).to_le_bytes());
    assert!(
        planned_transfer::verify(&bad)
            .unwrap_err()
            .contains("size mismatch")
    );
    let mut encrypted = archive(&[("1-laser_gcode.txt", &program), ("describe.json", &desc)]);
    let central = encrypted
        .windows(4)
        .position(|s| s == b"PK\x01\x02")
        .unwrap();
    encrypted[6] |= 1; // Local general-purpose encryption flag.
    encrypted[central + 8] |= 1;
    assert!(planned_transfer::verify(&encrypted).is_err());
    let output = Command::new(env!("CARGO_BIN_EXE_planned-transfer-check"))
        .output()
        .unwrap();
    assert!(!output.status.success());
}
#[test]
fn ordinary_zip_entry_comments_and_extra_fields_are_supported() {
    let program = planned_transfer::expected_program(planned_transfer::REFERENCE).unwrap();
    let desc = descriptor();
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    zip.set_comment("archive comment").unwrap();
    for (name, bytes) in [("1-laser_gcode.txt", &program), ("describe.json", &desc)] {
        let mut options = zip::write::FullFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated)
            .with_file_comment(format!("comment for {name}"));
        options
            .add_extra_field(0xF001, b"local and central metadata", false)
            .unwrap();
        options
            .add_extra_field(0xF002, b"central-only metadata", true)
            .unwrap();
        zip.start_file(name, options).unwrap();
        zip.write_all(bytes).unwrap();
    }
    let bytes = zip.finish().unwrap().into_inner();
    assert!(planned_transfer::verify(&bytes).is_ok());
}
#[test]
fn canonical_wrapper_rejects_real_duplicate_with_unchanged_program() {
    let dir = root().join("tests/fixtures/evidence/native-canonical-adapter-20261016");
    let input = fs::read(dir.join("received-task.zip")).unwrap();
    let mut zip = zip::ZipArchive::new(Cursor::new(input)).unwrap();
    let mut program = Vec::new();
    zip.by_name("1-laser_gcode.txt")
        .unwrap()
        .read_to_end(&mut program)
        .unwrap();
    let mut desc = Vec::new();
    zip.by_name("describe.json")
        .unwrap()
        .read_to_end(&mut desc)
        .unwrap();
    let bad = duplicate(&program, &desc);
    let path = root().join(format!(
        "target/planned-canonical-duplicate-{}.zip",
        std::process::id()
    ));
    fs::write(&path, bad).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_canonical-transfer-check"))
        .arg("--archive")
        .arg(&path)
        .arg("--document")
        .arg(dir.join("authored-document.json"))
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("duplicated"));
    fs::remove_file(path).unwrap();
}
