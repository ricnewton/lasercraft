//! Offset Fill journey: a rectangle set to Engrave with Offset Fill through
//! the command API, processed to the in-memory simulator.
use crate::air_tests::{action, finish, fixture, prepare, upload_preview};
use serde_json::json;
use std::io::Read;

#[test]
fn offset_fill_uploads_concentric_loops_to_the_simulator() {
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
            "fill_type":"offset","density_lines_per_cm":20,"power_percent":5}}),
    );
    let prepared = prepare(&handle);
    let preview = upload_preview(&handle, &output, &prepared);
    assert!(preview.segments.iter().any(|segment| segment.laser));
    let raw = std::fs::read(output.join("last-transfer.bin")).unwrap();
    let mut gcode = String::new();
    zip::ZipArchive::new(std::io::Cursor::new(raw))
        .unwrap()
        .by_name("1-laser_gcode.txt")
        .unwrap()
        .read_to_string(&mut gcode)
        .unwrap();
    // The 2 mm square at 0.5 mm pitch: a 1 mm loop inside, then the outline,
    // each cut clockwise as a vector element.
    assert!(!gcode.contains("BITMAP START"), "{gcode}");
    assert!(
        gcode.contains("G0X10.5Y10.5\nG1X11.5Y10.5S50F4800\nG1X11.5Y11.5\nG1X10.5Y11.5\nG1X10.5Y10.5\nG0X10Y10\nG1X12Y10S50F4800\n"),
        "{gcode}"
    );
    let state = harness.operator(json!({"action":"query"})).unwrap();
    assert_eq!(state["state"]["status"], "WORK_PREPARED", "{state}");
    finish(harness, &owner);
}
