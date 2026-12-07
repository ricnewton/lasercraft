//! Tracked examples and project fixtures must match their native generators.
// They are generated on Linux; other platforms' maths libraries can differ in
// the last bit of a curve point.
#![cfg(target_os = "linux")]
fn check(program: &str) {
    let output = std::process::Command::new(program)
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

#[test]
fn tracked_examples_match_their_generator() {
    check(env!("CARGO_BIN_EXE_generate_examples"));
}

#[test]
fn tracked_hexagon_fixtures_round_trip_and_compile() {
    check(env!("CARGO_BIN_EXE_hexagon-bubbles-fixture"));
}
