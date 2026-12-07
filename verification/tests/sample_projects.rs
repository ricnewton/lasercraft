//! Tracked user examples must match their reproducible native generator.
// The examples are generated on Linux; other platforms' maths libraries can
// differ in the last bit of a curve point.
#![cfg(target_os = "linux")]
#[test]
fn tracked_sample_projects_round_trip_and_compile() {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_generate_sample_projects"))
        .arg("--check")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
