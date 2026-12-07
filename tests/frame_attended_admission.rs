#![cfg(unix)]
use lasercraft::device_error::DeviceError::Refused;
use lasercraft::{
    frame_attempt::PreparedFrameCandidate,
    framing::{FramePlanInput, prepare_frame_plan},
    model::Document,
    session::{LocalAttendedFrameReview, LocalPhysicalUploadChecks},
};
use std::time::Duration;

fn candidate() -> PreparedFrameCandidate {
    let document = Document::from_json(br#"{"version":28,"width_mm":300.0,"height_mm":300.0,"shapes":[{"kind":"rectangle","id":1,"x":50.0,"y":50.0,"width":10.0,"height":10.0}],"processing_settings":[{"shape_id":1,"active_operation":"score","score":{"settings":{"power_percent":1.0,"speed_mm_s":20.0,"passes":1},"origin":{"kind":"custom"}},"fill":{"settings":{"power_percent":1.0,"speed_mm_s":80.0,"passes":1,"laser":"laser_20W","process_head":"LASER","density_lines_per_cm":60,"scan_mode":"zMode","scan_angle_degrees":0.0,"angle_type":"incremental","cross_angle":false,"kerf_enabled":false,"kerf_distance_mm":0.0,"defocus_enabled":false,"defocus_distance_mm":3.0,"ramp_enabled":false,"ramp_length_mm":0.5,"ramp_min_power_percent":1.0,"ramp_outer_edge":false,"fill_type":"regular","offset_fill_direction":"IN_TO_OUT"},"origin":{"kind":"software_default"}},"cut":{"settings":{"power_percent":1.0,"speed_mm_s":16.0,"passes":1},"origin":{"kind":"custom"}}}],"material_contexts":[],"groups":[],"processing_ordering":"document_order","planning_assignments":[],"output_scopes":[]}"#).unwrap();
    let plan = prepare_frame_plan(
        &document,
        FramePlanInput {
            document_id: "document",
            revision: 1,
            selected_ids: &[1],
            speed_mm_s: 100,
            return_xy_mm: [12.0, 23.0],
            position_observation_sha256: &"ab".repeat(32),
            position_observed_at_ms: 1,
            connection_epoch: 1,
        },
    )
    .unwrap();
    PreparedFrameCandidate::new("frame".into(), plan).unwrap()
}
#[test]
fn lowest_digest_only_frame_arming_refuses_including_capture() {
    let controller_owner = lasercraft::device::DeviceOwner::new(None);
    let controller = controller_owner.client();
    let candidate = candidate();
    assert_eq!(
        controller.arm_attended_frame(&candidate, 1, &"ab".repeat(32), Duration::from_secs(30)),
        Err(Refused("local_frame_review_required"))
    );
    assert_eq!(
        controller
            .arm_attended_frame_captured(&candidate, 1, &"ab".repeat(32), Duration::from_secs(30))
            .err(),
        Some(Refused("local_frame_review_required"))
    );
    assert!(controller.frame_status().is_none());
}
#[test]
fn session_digest_only_review_refuses_before_any_device_attempt() {
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let make = || LocalAttendedFrameReview {
        candidate: candidate().summary(),
        document_id: "document".into(),
        revision: 1,
        expected_connection_epoch: 1,
        position_observation_id: "position".into(),
        setup_evidence_sha256: "ab".repeat(32),
        lifetime: Duration::from_secs(30),
    };
    assert_eq!(
        handle.arm_attended_frame(make()).unwrap_err().code,
        "local_frame_review_required"
    );
    assert_eq!(
        handle
            .arm_attended_frame_captured(make())
            .err()
            .unwrap()
            .code,
        "local_frame_review_required"
    );
    assert!(handle.frame_status().is_none());
}
#[test]
fn complete_travel_and_all_six_declarations_are_required_before_review() {
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let complete = LocalPhysicalUploadChecks {
        unchanged_setup: true,
        attended: true,
        cover_and_key: true,
        baseplate_and_riser: true,
        extraction: true,
        stop_access: true,
    };
    assert_eq!(
        handle
            .review_frame_physical_now("frame", 1, &"ab".repeat(32), complete, false)
            .err()
            .unwrap()
            .code,
        "incomplete_frame_physical_review"
    );
    for index in 0..6 {
        let mut checks = complete;
        match index {
            0 => checks.unchanged_setup = false,
            1 => checks.attended = false,
            2 => checks.cover_and_key = false,
            3 => checks.baseplate_and_riser = false,
            4 => checks.extraction = false,
            _ => checks.stop_access = false,
        }
        assert_eq!(
            handle
                .review_frame_physical_now("frame", 1, &"ab".repeat(32), checks, true)
                .err()
                .unwrap()
                .code,
            "incomplete_frame_physical_review"
        );
    }
    assert!(handle.frame_status().is_none());
}
