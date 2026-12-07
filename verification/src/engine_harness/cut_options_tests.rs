//! Cut options journey: a rectangle set to Cut with kerf, overcut and tabs
//! through the command API, processed to the in-memory simulator.
use crate::air_tests::{action, finish, fixture, prepare, upload_preview};
use serde_json::json;
use std::io::Read;

#[test]
fn cut_with_kerf_overcut_and_tabs_uploads_to_the_simulator() {
    let (harness, handle, output, owner) = fixture("cut");
    let id = handle.document().shapes[0].id();
    action(
        &handle,
        "patch_targets_process_settings",
        json!({"targets":[{"kind":"shape","id":id}],"mode":"cut","patch":{
            "kerf_enabled":true,"kerf_distance_mm":0.2,"overcut_enabled":true,
            "tabs_enabled":true,"tab_count":2,"tab_power_percent":5}}),
    );
    let prepared = prepare(&handle);
    let preview = upload_preview(&handle, &output, &prepared);
    assert!(preview.segments.iter().any(|segment| segment.laser));
    // The simulator holds the uploaded job; its G-code carries the tabs.
    let raw = std::fs::read(output.join("last-transfer.bin")).unwrap();
    let mut gcode = String::new();
    zip::ZipArchive::new(std::io::Cursor::new(raw))
        .unwrap()
        .by_name("1-laser_gcode.txt")
        .unwrap()
        .read_to_string(&mut gcode)
        .unwrap();
    assert_eq!(gcode.matches("# breakPointStart\n").count(), 2, "{gcode}");
    assert_eq!(gcode.matches("# breakPointEnd\n").count(), 2, "{gcode}");
    // Tabs run at 5 % (S50); the kerf moves the 2 mm square out to 9.8..12.2.
    assert!(gcode.contains("S50F"), "{gcode}");
    assert!(gcode.contains("X9.8Y9.8"), "{gcode}");
    let state = harness.operator(json!({"action":"query"})).unwrap();
    assert_eq!(state["state"]["status"], "WORK_PREPARED", "{state}");
    finish(harness, &owner);
}
