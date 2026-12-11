use lasercraft::{
    framing::{FramePlanInput, prepare_frame_plan},
    model::Document,
};
use serde_json::Value;
use std::{
    fs,
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
};
static NEXT_FILE: AtomicU64 = AtomicU64::new(0);

fn temp_file(bytes: &[u8]) -> std::path::PathBuf {
    let id = NEXT_FILE.fetch_add(1, Ordering::Relaxed);
    let path =
        std::env::temp_dir().join(format!("lasercraft-frame-{}-{id}.json", std::process::id()));
    fs::write(&path, bytes).unwrap();
    path
}
fn run_cli(path: &std::path::Path) -> std::process::Output {
    let executable = env!("CARGO_BIN_EXE_inspect_frame_plan");
    Command::new(executable)
        .args([
            path.to_str().unwrap(),
            "sample-square",
            "1",
            "1",
            "100",
            "3",
            "4",
            &"a".repeat(64),
            "1781049600000",
            "1",
        ])
        .output()
        .unwrap()
}
#[test]
fn cli_output_matches_api_and_rejects_malformed_and_oversized_input() {
    let source=br#"{"version":28,"width_mm":100.0,"height_mm":100.0,"shapes":[{"kind":"path","id":1,"points":[{"x":50.0,"y":60.0},{"x":60.0,"y":70.0}]}],"processing_settings":[{"shape_id":1,"active_operation":"score","score":{"settings":{"power_percent":1.0,"speed_mm_s":20.0,"passes":1},"origin":{"kind":"custom"}},"fill":{"settings":{"power_percent":1.0,"speed_mm_s":80.0,"passes":1,"laser":"laser_20W","process_head":"LASER","density_lines_per_cm":60,"scan_mode":"zMode","scan_angle_degrees":0.0,"angle_type":"incremental","cross_angle":false,"kerf_enabled":false,"kerf_distance_mm":0.0,"defocus_enabled":false,"defocus_distance_mm":3.0,"ramp_enabled":false,"ramp_length_mm":0.5,"ramp_min_power_percent":1.0,"ramp_outer_edge":false,"fill_type":"regular","offset_fill_direction":"IN_TO_OUT"},"origin":{"kind":"software_default"}},"cut":{"settings":{"power_percent":1.0,"speed_mm_s":16.0,"passes":1},"origin":{"kind":"custom"}}}],"material_contexts":[],"groups":[],"processing_ordering":"document_order","planning_assignments":[],"output_scopes":[]}"#;
    let input = temp_file(source);
    let output = run_cli(&input);
    fs::remove_file(&input).unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let from_cli: Value = serde_json::from_slice(&output.stdout).unwrap();
    let doc = Document::from_json(source).unwrap();
    let from_api = prepare_frame_plan(
        &doc,
        FramePlanInput {
            document_id: "sample-square",
            revision: 1,
            selected_ids: &[1],
            speed_mm_s: 100,
            return_xy_mm: [3., 4.],
            position_observation_sha256: &"a".repeat(64),
            position_observed_at_ms: 1781049600000,
            connection_epoch: 1,
        },
    )
    .unwrap();
    assert_eq!(from_cli["plan_sha256"], from_api.plan_sha256());
    assert_eq!(
        from_cli["corners"],
        serde_json::to_value(from_api.corners()).unwrap()
    );
    let malformed = temp_file(b"not json");
    let bad = run_cli(&malformed);
    fs::remove_file(malformed).unwrap();
    assert!(!bad.status.success());
    assert!(String::from_utf8_lossy(&bad.stderr).contains("invalid document"));
    let oversized = temp_file(b" ");
    fs::File::options()
        .write(true)
        .open(&oversized)
        .unwrap()
        .set_len(lasercraft::model::MAX_FILE_BYTES as u64 + 1)
        .unwrap();
    let large = run_cli(&oversized);
    fs::remove_file(oversized).unwrap();
    assert!(!large.status.success());
    assert!(String::from_utf8_lossy(&large.stderr).contains("exceeds size limit"));
}
