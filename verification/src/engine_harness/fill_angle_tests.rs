//! Scan angle and Crosshatch journey: a rectangle set to Engrave with a 45°
//! crosshatched Fill through the command API, estimated and processed to the
//! in-memory simulator.
use crate::air_tests::{action, finish, fixture, prepare, upload_preview};
use serde_json::json;
use std::time::{Duration, Instant};

#[test]
fn angled_crosshatch_fill_uploads_diagonal_rows_to_the_simulator() {
    let (harness, handle, output, owner) = fixture("fill");
    let id = handle.document().shapes[0].id();
    action(
        &handle,
        "select_targets",
        json!({"targets":[{"kind":"shape","id":id}],"change":"replace"}),
    );
    let epoch = handle.editor_snapshot().1.selection_epoch;
    action(
        &handle,
        "patch_targets_fill_settings",
        json!({"targets":[{"kind":"shape","id":id}],"expected_selection_epoch":epoch,"patch":{
            "scan_angle_degrees":45,"cross_angle":true,"density_lines_per_cm":20,"power_percent":5}}),
    );
    let prepared = prepare(&handle);
    // The time estimate follows the emitted diagonal motion.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let status = serde_json::to_value(handle.ordinary_process_estimate_status()).unwrap();
        if status["state"] == "ready" {
            assert!(status["duration"]["raw_seconds"].as_f64().unwrap() > 0.0);
            break;
        }
        assert!(Instant::now() < deadline, "{status}");
        std::thread::sleep(Duration::from_millis(5));
    }
    let preview = upload_preview(&handle, &output, &prepared);
    let burns: Vec<_> = preview.segments.iter().filter(|s| s.laser).collect();
    // 45° rows rise to the right on the bed (Y down); the crosshatch rows at
    // 135° fall to the right. Both run on the 2 mm square.
    let slope = |s: &&lasercraft_simulator::toolpath::Segment| {
        (s.to[1] - s.from[1]) / (s.to[0] - s.from[0])
    };
    assert!(burns.iter().any(|s| (slope(s) + 1.).abs() < 0.01));
    assert!(burns.iter().any(|s| (slope(s) - 1.).abs() < 0.01));
    for s in &burns {
        for [x, y] in [s.from, s.to] {
            assert!(
                (9.5..=12.5).contains(&x) && (9.5..=12.5).contains(&y),
                "{s:?}"
            );
        }
    }
    let state = harness.operator(json!({"action":"query"})).unwrap();
    assert_eq!(state["state"]["status"], "WORK_PREPARED", "{state}");
    finish(harness, &owner);
}
