//! Hot foil pen journey: a Foil rectangle prepared against the in-memory
//! simulator, which answers the pen calibration reads, then uploaded.
use crate::air_tests::{finish, fixture, prepare, upload_preview};
use serde_json::json;
use std::io::Read;

#[test]
fn foil_rectangle_uploads_a_hot_pen_task_with_the_lasers_calibration() {
    let (harness, handle, output, owner) = fixture("foil");
    harness
        .operator(json!({"action":"head","value":{"driving":3,"drived":44,"drivingLock":1,"drivingError":0}}))
        .unwrap();
    for (offset, point) in [
        ("1", json!({"X":-0.3,"Y":-0.2,"Z":0.0})),
        ("3", json!({"X":0.0,"Y":0.0,"Z":23.8})),
    ] {
        harness
            .operator(json!({"action":"calibration_point","type":"Zcontrol","offset":offset,"point":point}))
            .unwrap();
    }
    let prepared = prepare(&handle);
    let preview = upload_preview(&handle, &output, &prepared);
    assert!(!preview.segments.is_empty());
    let raw = std::fs::read(output.join("last-transfer.bin")).unwrap();
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(raw)).unwrap();
    let mut description = String::new();
    archive
        .by_name("describe.json")
        .unwrap()
        .read_to_string(&mut description)
        .unwrap();
    assert!(
        description.contains(r#""tool_type":"Hot_Pen""#),
        "{description}"
    );
    let mut gcode = String::new();
    archive
        .by_name("1-regular-hot_pan_gcode.txt")
        .unwrap()
        .read_to_string(&mut gcode)
        .unwrap();
    // The 2 mm square at (10, 10), less the pen offset (-20.3, -0.2), at
    // 35 g on the laser's 23.8 mm pen reference.
    assert!(
        gcode.contains("G0 X30.300 Y10.200 \nG0 V23.810\n"),
        "{gcode}"
    );
    let state = harness.operator(json!({"action":"query"})).unwrap();
    assert_eq!(state["state"]["status"], "WORK_PREPARED", "{state}");
    finish(harness, &owner);
}

#[test]
fn foil_design_frame_follows_the_pen_like_studio() {
    use lasercraft::device::ConnectionState;
    use lasercraft::frame_position::FramePositionState;
    let (harness, handle, _output, owner) = fixture("foil");
    harness
        .operator(json!({"action":"head","value":{"driving":3,"drived":44,"drivingLock":1,"drivingError":0}}))
        .unwrap();
    harness
        .operator(json!({"action":"calibration_point","type":"Zcontrol","offset":"1","point":{"X":-0.3,"Y":-0.2,"Z":0.0}}))
        .unwrap();
    let epoch = handle.device_connection_snapshot().epoch;
    handle.refresh_frame_position(epoch).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !(handle.frame_position_status().state == FramePositionState::Available
        && handle
            .device_connection_snapshot()
            .pending_operation
            .is_none())
    {
        assert!(std::time::Instant::now() < deadline, "position");
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    let observed = handle.frame_position_status().observation.unwrap();
    let meta = handle.metadata();
    let candidate = handle
        .prepare_observed_whole_design_frame_candidate(
            &meta.document_id,
            meta.revision,
            80,
            &observed.observation_id,
            epoch,
        )
        .unwrap();
    let program = handle
        .get_frame_candidate_program(&candidate.candidate_id, &meta.document_id, meta.revision)
        .unwrap();
    assert!(
        program.gcode.contains(
            r#"# blockConfig={"powerFactor":0,"offset":{"x":-20.3,"y":-0.2},"useOffset":true}"#
        ),
        "{}",
        program.gcode
    );
    assert!(program.gcode.contains("G0X10Y10\n"), "{}", program.gcode);
    assert_eq!(
        handle.device_connection_snapshot().state,
        ConnectionState::Connected
    );
    finish(harness, &owner);
}
