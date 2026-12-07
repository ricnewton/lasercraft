use lasercraft::{
    frame_attempt::{FrameCandidateError, PreparedFrameCandidate},
    frame_job::FrameJobError,
    framing::{FramePlanInput, PreparedFramePlan, prepare_frame_plan},
    model::Document,
};
use sha2::{Digest, Sha256};

fn plan(observation: &str, observed_at_ms: u64, shape: &str) -> PreparedFramePlan {
    let document = Document {
        shapes: vec![serde_json::from_str(shape).unwrap()],
        ..Default::default()
    }
    .with_vector_bindings();
    let document = Document::from_json(&serde_json::to_vec(&document).unwrap()).unwrap();
    prepare_frame_plan(
        &document,
        FramePlanInput {
            document_id: "frame-candidate",
            revision: 3,
            selected_ids: &[1],
            speed_mm_s: 120,
            return_xy_mm: [12.3456, 23.4567],
            position_observation_sha256: observation,
            position_observed_at_ms: observed_at_ms,
            connection_epoch: 4,
        },
    )
    .unwrap()
}

fn asymmetric(observation: &str, observed_at_ms: u64) -> PreparedFramePlan {
    plan(
        observation,
        observed_at_ms,
        r#"{"kind":"rectangle","id":1,"x":73.25,"y":41.5,"width":17.75,"height":8.125}"#,
    )
}

#[test]
fn candidate_summary_binds_native_fixture_bytes_to_plan_and_provenance() {
    let candidate =
        PreparedFrameCandidate::new("candidate-1".into(), asymmetric(&"ab".repeat(32), 11))
            .unwrap();
    let summary = candidate.summary();
    let expected = include_bytes!("fixtures/framing/asymmetric.gcode");
    assert_eq!(summary.candidate_id, "candidate-1");
    assert_eq!(summary.document_id, "frame-candidate");
    assert_eq!(summary.revision, 3);
    assert_eq!(summary.selected_ids, vec![1]);
    assert_eq!(summary.speed_mm_s, 120);
    assert_eq!(summary.return_xy_mm, [12.3456, 23.4567]);
    assert_eq!(summary.position_observation_sha256, "ab".repeat(32));
    assert_eq!(summary.position_observed_at_ms, 11);
    assert_eq!(summary.connection_epoch, 4);
    assert_eq!(summary.gcode_bytes, expected.len());
    assert_eq!(
        summary.gcode_sha256,
        format!("{:x}", Sha256::digest(expected))
    );
    assert_eq!(summary.power, 0);
    assert_eq!(summary.cycle_count, 1);
    assert_eq!(summary.max_coordinate_error_mm, 0.0005);
    assert!(!summary.physical_sequence_verified);
    assert_eq!(summary.plan_sha256.len(), 64);
    assert_eq!(
        serde_json::to_value(&summary).unwrap()["gcode_sha256"],
        summary.gcode_sha256
    );
}

#[test]
fn provenance_changes_plan_digest_without_changing_rounded_job_digest() {
    let first =
        PreparedFrameCandidate::new("same-shape-1".into(), asymmetric(&"ab".repeat(32), 11))
            .unwrap();
    let second =
        PreparedFrameCandidate::new("same-shape-2".into(), asymmetric(&"cd".repeat(32), 12))
            .unwrap();
    let first = first.summary();
    let second = second.summary();
    assert_ne!(first.plan_sha256, second.plan_sha256);
    assert_eq!(first.gcode_sha256, second.gcode_sha256);
    assert_eq!(first.gcode_bytes, second.gcode_bytes);
}

#[test]
fn cloned_summary_cannot_mutate_retained_candidate() {
    let candidate =
        PreparedFrameCandidate::new("sealed".into(), asymmetric(&"ab".repeat(32), 11)).unwrap();
    let original = candidate.summary();
    let mut copy = candidate.summary();
    copy.candidate_id = "forged".into();
    copy.plan_sha256.clear();
    copy.gcode_sha256.clear();
    copy.selected_ids.push(99);
    assert_eq!(candidate.summary(), original);
}

#[test]
fn invalid_id_and_unrenderable_plan_are_refused() {
    let good = asymmetric(&"ab".repeat(32), 11);
    assert!(matches!(
        PreparedFrameCandidate::new(String::new(), good.clone()),
        Err(FrameCandidateError::InvalidCandidateId)
    ));
    assert!(matches!(
        PreparedFrameCandidate::new("x".repeat(129), good),
        Err(FrameCandidateError::InvalidCandidateId)
    ));
    let document = Document::from_json(br#"{"version":28,"width_mm":300.0,"height_mm":300.0,"shapes":[{"kind":"rectangle","id":1,"x":73.25,"y":41.5,"width":17.75,"height":8.125}],"processing_settings":[{"shape_id":1,"active_operation":"score","score":{"settings":{"power_percent":1.0,"speed_mm_s":20.0,"passes":1},"origin":{"kind":"custom"}},"fill":{"settings":{"power_percent":1.0,"speed_mm_s":80.0,"passes":1,"laser":"laser_20W","process_head":"LASER","density_lines_per_cm":60,"scan_mode":"zMode","scan_angle_degrees":0.0,"angle_type":"incremental","cross_angle":false,"kerf_enabled":false,"kerf_distance_mm":0.0,"defocus_enabled":false,"defocus_distance_mm":3.0,"ramp_enabled":false,"ramp_length_mm":0.5,"ramp_min_power_percent":1.0,"ramp_outer_edge":false,"fill_type":"regular","offset_fill_direction":"IN_TO_OUT"},"origin":{"kind":"software_default"}},"cut":{"settings":{"power_percent":1.0,"speed_mm_s":16.0,"passes":1},"origin":{"kind":"custom"}}}],"material_contexts":[],"groups":[],"processing_ordering":"document_order","planning_assignments":[],"output_scopes":[]}"#).unwrap();
    // The planner accepts a finite observation; the renderer applies its
    // stricter physical-bed bound before candidate construction succeeds.
    let out_of_bed = prepare_frame_plan(
        &document,
        FramePlanInput {
            document_id: "frame-candidate",
            revision: 3,
            selected_ids: &[1],
            speed_mm_s: 120,
            return_xy_mm: [301.0, 0.0],
            position_observation_sha256: &"ab".repeat(32),
            position_observed_at_ms: 11,
            connection_epoch: 4,
        },
    )
    .unwrap();
    assert!(matches!(
        PreparedFrameCandidate::new("unrenderable".into(), out_of_bed),
        Err(FrameCandidateError::Render(FrameJobError::OutOfBed))
    ));
}
