//! Material test journeys: a focus row and a bitmap grid through the command
//! API, processed to the in-memory simulator.
use crate::air_tests::{action, finish, fixture, prepare, upload_preview};
use serde_json::json;
use std::io::Read;

fn focus_row(handle: &lasercraft::session::SessionHandle, min: f64, max: f64, count: u8) {
    let epoch = handle.editor_snapshot().1.selection_epoch;
    action(
        handle,
        "create_material_test_grid",
        json!({"grid":{
            "operation":"score","title":"Focus test",
            "columns":{"parameter":"focus","min":min,"max":max,"count":count,"spacing_mm":2},
            "rows":{"parameter":"power","min":20,"max":20,"count":1,"spacing_mm":2},
            "base":{"power_percent":20,"speed_mm_s":100,"passes":1}
        },"expected_selection_epoch":epoch}),
    );
}

/// The G-code of the job the simulator holds.
fn uploaded_gcode(output: &std::path::Path) -> String {
    let raw = std::fs::read(output.join("last-transfer.bin")).unwrap();
    let mut gcode = String::new();
    zip::ZipArchive::new(std::io::Cursor::new(raw))
        .unwrap()
        .by_name("1-laser_gcode.txt")
        .unwrap()
        .read_to_string(&mut gcode)
        .unwrap();
    gcode
}

#[test]
fn focus_row_uploads_one_z_per_cell_to_the_simulator() {
    let (harness, handle, output, owner) = fixture("score");
    // Distance 10 mm: an offset of -11 mm would put Z below 0, so it's refused.
    focus_row(&handle, -11., -11., 1);
    let meta = handle.metadata();
    let status = handle.ordinary_process_context_status();
    let refused = handle
        .prepare_ordinary_process(
            &meta.document_id,
            meta.revision,
            status.selection_revision,
            status.preparation_distance.revision,
        )
        .unwrap_err();
    assert!(refused.message.contains("0 to 33 mm"), "{refused:?}");
    action(&handle, "undo", json!({}));

    focus_row(&handle, -2., 2., 5);
    let prepared = prepare(&handle);
    let preview = upload_preview(&handle, &output, &prepared);
    assert!(preview.segments.iter().any(|segment| segment.laser));
    let gcode = uploaded_gcode(&output);
    // Each cell's Z is the Distance plus its offset; the labels stay at 10.
    let mut z: Vec<_> = gcode
        .lines()
        .filter_map(|line| line.strip_prefix("G0Z"))
        .collect();
    z.sort_unstable();
    z.dedup();
    assert_eq!(
        z,
        ["10.000", "11.000", "12.000", "8.000", "9.000"],
        "{gcode}"
    );
    let state = harness.operator(json!({"action":"query"})).unwrap();
    assert_eq!(state["state"]["status"], "WORK_PREPARED", "{state}");
    finish(harness, &owner);
}

#[test]
fn bitmap_grid_uploads_one_engraved_square_per_cell_to_the_simulator() {
    let (harness, handle, output, owner) = fixture("score");
    let epoch = handle.editor_snapshot().1.selection_epoch;
    action(
        &handle,
        "create_material_test_grid",
        json!({"grid":{
            "operation":"bitmap","title":"Bitmap test",
            "columns":{"parameter":"power","min":20,"max":40,"count":2,"spacing_mm":2},
            "rows":{"parameter":"speed","min":100,"max":200,"count":2,"spacing_mm":2},
            "base":{"power_percent":20,"speed_mm_s":100,"passes":1}
        },"expected_selection_epoch":epoch}),
    );
    let prepared = prepare(&handle);
    let preview = upload_preview(&handle, &output, &prepared);
    // Engraved rows at both cell speeds; the labels are scored at 150 mm/s.
    let mut speeds: Vec<_> = preview
        .segments
        .iter()
        .filter(|segment| segment.laser)
        .map(|segment| segment.speed_mm_s.round() as u64)
        .collect();
    speeds.sort_unstable();
    speeds.dedup();
    assert!(
        [100, 150, 200].iter().all(|s| speeds.contains(s)),
        "{speeds:?}"
    );
    let gcode = uploaded_gcode(&output);
    assert_eq!(
        gcode.matches("# M1 LITE BITMAP START").count(),
        4,
        "{gcode}"
    );
    let state = harness.operator(json!({"action":"query"})).unwrap();
    assert_eq!(state["state"]["status"], "WORK_PREPARED", "{state}");
    finish(harness, &owner);
}
