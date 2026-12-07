use lasercraft::{
    frame_job::{FrameJobError, prepare_frame_job},
    framing::{FramePlanInput, PreparedFramePlan, prepare_frame_plan},
    model::Document,
};
use sha2::{Digest, Sha256};

fn make_plan(shape: &str, speed: u16, return_xy: [f64; 2]) -> PreparedFramePlan {
    make_plan_variant(shape, speed, return_xy, 3)
}

fn make_plan_variant(
    shape: &str,
    speed: u16,
    return_xy: [f64; 2],
    revision: u64,
) -> PreparedFramePlan {
    let doc = Document {
        shapes: vec![serde_json::from_str(shape).unwrap()],
        ..Default::default()
    }
    .with_vector_bindings();
    let doc = Document::from_json(&serde_json::to_vec(&doc).unwrap()).unwrap();
    prepare_frame_plan(
        &doc,
        FramePlanInput {
            document_id: "fixture-doc",
            revision,
            selected_ids: &[1],
            speed_mm_s: speed,
            return_xy_mm: return_xy,
            position_observation_sha256: &"a".repeat(64),
            position_observed_at_ms: 10,
            connection_epoch: 4,
        },
    )
    .unwrap()
}

#[test]
fn full_native_fixtures_match_and_bind_to_the_plan() {
    let cases = [
        (
            r#"{"kind":"rectangle","id":1,"x":50,"y":50,"width":10,"height":10}"#,
            100,
            [0., 0.],
            include_bytes!("fixtures/framing/square.gcode").as_slice(),
        ),
        (
            r#"{"kind":"rectangle","id":1,"x":73.25,"y":41.5,"width":17.75,"height":8.125}"#,
            120,
            [12.3456, 23.4567],
            include_bytes!("fixtures/framing/asymmetric.gcode").as_slice(),
        ),
        (
            r#"{"kind":"rectangle","id":1,"x":73.123456789,"y":41.87654321,"width":17.11111,"height":8.22222}"#,
            180,
            [12.3455, 23.4565],
            include_bytes!("fixtures/framing/precision.gcode").as_slice(),
        ),
        (
            r#"{"kind":"rectangle","id":1,"x":73.3125,"y":41.0625,"width":17.125,"height":8.125}"#,
            80,
            [12.3125, 23.0625],
            include_bytes!("fixtures/framing/half-ties.gcode").as_slice(),
        ),
    ];
    for (shape, speed, return_xy, expected) in cases {
        let plan = make_plan(shape, speed, return_xy);
        let job = prepare_frame_job(&plan).unwrap();
        assert_eq!(job.gcode_bytes(), expected);
        assert_eq!(job.plan_sha256(), plan.plan_sha256());
        assert_eq!(job.power(), 0);
        assert_eq!(job.cycle_count(), 1);
        assert_eq!(job.max_coordinate_error_mm(), 0.0005);
        assert_eq!(
            job.gcode_sha256(),
            format!("{:x}", Sha256::digest(expected))
        );
        assert_eq!(
            job.gcode_bytes().iter().filter(|&&b| b == b'\n').count(),
            42
        );
    }
}

#[test]
fn output_keeps_power_zero_single_cycle_and_modal_feed_shape() {
    let plan = make_plan(
        r#"{"kind":"rectangle","id":1,"x":20,"y":30,"width":5,"height":8}"#,
        100,
        [4., 6.],
    );
    let output =
        String::from_utf8(prepare_frame_job(&plan).unwrap().gcode_bytes().to_vec()).unwrap();
    let perimeter: Vec<_> = output.lines().filter(|l| l.starts_with("G1X")).collect();
    assert_eq!(perimeter.len(), 4);
    assert!(perimeter[0].ends_with("S0F6000"));
    assert!(perimeter[1..].iter().all(|l| !l.contains('F')));
    assert_eq!(output.matches("S0").count(), 6);
    assert!(output.contains("G0X20Y30\nG0Z0.000\nG0X20Y30\n"));
    assert!(output.contains("G0 Z0\nG0 U0\nG0 W0\nG0 X4 Y6\n"));
    assert!(output.contains(
        "# blockConfig={\"powerFactor\":0,\"offset\":{\"x\":0,\"y\":0},\"useOffset\":true}"
    ));
    assert!(output.contains("# blockConfig={\"useOffset\":false}"));
}

#[test]
fn changing_plan_settings_changes_the_binding_and_relevant_bytes() {
    let a = make_plan(
        r#"{"kind":"rectangle","id":1,"x":20,"y":30,"width":5,"height":8}"#,
        100,
        [4., 6.],
    );
    let speed = make_plan(
        r#"{"kind":"rectangle","id":1,"x":20,"y":30,"width":5,"height":8}"#,
        120,
        [4., 6.],
    );
    let ret = make_plan(
        r#"{"kind":"rectangle","id":1,"x":20,"y":30,"width":5,"height":8}"#,
        100,
        [4., 7.],
    );
    let ja = prepare_frame_job(&a).unwrap();
    let js = prepare_frame_job(&speed).unwrap();
    let jr = prepare_frame_job(&ret).unwrap();
    assert_ne!(ja.plan_sha256(), js.plan_sha256());
    assert_ne!(ja.plan_sha256(), jr.plan_sha256());
    assert_ne!(ja.gcode_bytes(), js.gcode_bytes());
    assert_ne!(ja.gcode_bytes(), jr.gcode_bytes());
    assert_ne!(ja.gcode_sha256(), js.gcode_sha256());
    assert_ne!(ja.gcode_sha256(), jr.gcode_sha256());
}

#[test]
fn rejects_out_of_bed_bounds_and_return_coordinates() {
    for return_xy in [[300.001, 0.], [0., 300.001], [-0.001, 0.], [0., -0.001]] {
        let plan = make_plan(
            r#"{"kind":"rectangle","id":1,"x":20,"y":30,"width":5,"height":8}"#,
            100,
            return_xy,
        );
        assert_eq!(prepare_frame_job(&plan), Err(FrameJobError::OutOfBed));
    }
    // A shape hanging off the bed frames only the part on the bed.
    let plan = make_plan(
        r#"{"kind":"rectangle","id":1,"x":290,"y":30,"width":20,"height":8}"#,
        100,
        [0., 0.],
    );
    assert_eq!((plan.bounds().min_x, plan.bounds().max_x), (290., 300.));
    prepare_frame_job(&plan).unwrap();
    // A shape that misses the bed entirely is refused by the document.
    let outside = Document {
        shapes: vec![
            serde_json::from_str(
                r#"{"kind":"rectangle","id":1,"x":301,"y":30,"width":2,"height":8}"#,
            )
            .unwrap(),
        ],
        ..Default::default()
    }
    .with_vector_bindings();
    let outside = serde_json::to_vec(&outside).unwrap();
    assert!(
        Document::from_json(&outside)
            .unwrap_err()
            .to_string()
            .contains("must overlap")
    );
}

#[test]
fn accepts_bed_endpoints_and_normalizes_tiny_or_signed_zero_returns() {
    let shape = r#"{"kind":"rectangle","id":1,"x":0,"y":0,"width":300,"height":300}"#;
    let boundary = prepare_frame_job(&make_plan(shape, 100, [300., 300.])).unwrap();
    let text = std::str::from_utf8(boundary.gcode_bytes()).unwrap();
    assert!(text.contains("G1X300Y0S0F6000\n"));
    assert!(text.contains("G0 X300 Y300\n"));
    let zero = prepare_frame_job(&make_plan(shape, 100, [0., 0.])).unwrap();
    for ret in [[-0., -0.], [f64::from_bits(1), f64::from_bits(1)]] {
        let job = prepare_frame_job(&make_plan(shape, 100, ret)).unwrap();
        assert_eq!(job.gcode_bytes(), zero.gcode_bytes());
        assert_eq!(job.gcode_sha256(), zero.gcode_sha256());
    }
}

#[test]
fn metadata_changes_binding_even_when_machine_bytes_are_identical() {
    let shape = r#"{"kind":"rectangle","id":1,"x":20,"y":30,"width":5,"height":8}"#;
    let first = prepare_frame_job(&make_plan_variant(shape, 100, [0., 0.], 3)).unwrap();
    let next = prepare_frame_job(&make_plan_variant(shape, 100, [0., 0.], 4)).unwrap();
    assert_ne!(first.plan_sha256(), next.plan_sha256());
    assert_eq!(first.gcode_bytes(), next.gcode_bytes());
    assert_eq!(first.gcode_sha256(), next.gcode_sha256());
}

#[test]
fn rejects_geometry_that_collapses_after_native_rounding() {
    let fine = make_plan(
        r#"{"kind":"path","id":1,"points":[{"x":20.0001,"y":30},{"x":20.0003,"y":38}]}"#,
        100,
        [0., 0.],
    );
    assert_eq!(
        prepare_frame_job(&fine),
        Err(FrameJobError::DegenerateAfterRounding)
    );
}
