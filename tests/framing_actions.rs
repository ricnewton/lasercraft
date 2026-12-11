use lasercraft::{Controller, automation::run_action, controller::VectorState, model::Point};
use serde_json::{Value, json};

fn args(ids: Vec<u64>) -> Value {
    json!({
        "document_id":"offline-doc",
        "revision":4,
        "selected_ids":ids,
        "speed_mm_s":120,
        "return_xy_mm":[2.5,3.5],
        "position_observation_sha256":"ab".repeat(32),
        "position_observed_at_ms":17,
        "connection_epoch":9
    })
}

fn controller_with_path() -> Controller {
    let mut controller = Controller::new();
    controller
        .add_path(vec![Point { x: 50.0, y: 60.0 }, Point { x: 60.0, y: 70.0 }])
        .unwrap();
    controller
}

#[test]
fn action_matches_direct_planner_and_marks_caller_provenance_unverified() {
    let mut controller = controller_with_path();
    let input = lasercraft::framing::FramePlanInput {
        document_id: "offline-doc",
        revision: 4,
        selected_ids: &[1],
        speed_mm_s: 120,
        return_xy_mm: [2.5, 3.5],
        position_observation_sha256: &"ab".repeat(32),
        position_observed_at_ms: 17,
        connection_epoch: 9,
    };
    let expected = lasercraft::framing::prepare_frame_plan(controller.document(), input).unwrap();
    let result = run_action(&mut controller, "prepare_frame_plan", args(vec![1])).unwrap();
    assert_eq!(
        result["frame_plan"],
        serde_json::to_value(expected).unwrap()
    );
    assert_eq!(result["qualification"], "offline_only");
    assert_eq!(result["provenance_verified"], false);
}

#[test]
fn action_is_read_only_for_document_selection_and_history() {
    let mut controller = controller_with_path();
    let before_document = controller.document().clone();
    let before_selection: VectorState = controller.vector_state();
    let before_can_undo = controller.can_undo();
    let before_can_redo = controller.can_redo();
    run_action(&mut controller, "prepare_frame_plan", args(vec![1])).unwrap();
    assert_eq!(controller.document(), &before_document);
    assert_eq!(controller.vector_state(), before_selection);
    assert_eq!(controller.can_undo(), before_can_undo);
    assert_eq!(controller.can_redo(), before_can_redo);
}

#[test]
fn selected_unsupported_shape_is_rejected_but_unselected_one_is_ignored() {
    let mut controller = Controller::new();
    let shapes = serde_json::from_value(json!([
            {"kind":"path","id":1,"points":[{"x":50,"y":60},{"x":60,"y":70}]},
            {"kind":"curve_path","id":2,
             "geometry":{"start":{"x":2,"y":2},"segments":[{"kind":"quadratic","control":{"x":3,"y":5},"to":{"x":5,"y":3}}]},
             "transform":{"scale_x":1,"scale_y":1,"translate_x":0,"translate_y":0}}
    ]))
    .unwrap();
    let document = lasercraft::model::Document {
        shapes,
        ..Default::default()
    }
    .with_vector_bindings();
    controller
        .load_json(&serde_json::to_vec(&document).unwrap())
        .unwrap();
    assert!(run_action(&mut controller, "prepare_frame_plan", args(vec![1])).is_ok());
    let error = run_action(&mut controller, "prepare_frame_plan", args(vec![2])).unwrap_err();
    assert_eq!(error.code, "validation_error");
    assert!(
        error
            .message
            .contains("unsupported framing type curve_path")
    );
}

#[test]
fn action_rejects_malformed_or_unbounded_arguments() {
    let mut controller = controller_with_path();
    let missing = run_action(
        &mut controller,
        "prepare_frame_plan",
        json!({"selected_ids":[1]}),
    )
    .unwrap_err();
    assert_eq!(missing.code, "invalid_arguments");
    let mut extra = args(vec![1]);
    extra["endpoint"] = json!("127.0.0.1");
    assert_eq!(
        run_action(&mut controller, "prepare_frame_plan", extra)
            .unwrap_err()
            .code,
        "invalid_arguments"
    );
    assert_eq!(
        run_action(
            &mut controller,
            "prepare_frame_plan",
            args(vec![1; lasercraft::model::MAX_SHAPES + 1])
        )
        .unwrap_err()
        .code,
        "invalid_arguments"
    );
    let mut invalid = args(vec![1]);
    invalid["speed_mm_s"] = json!(50);
    assert_eq!(
        run_action(&mut controller, "prepare_frame_plan", invalid)
            .unwrap_err()
            .code,
        "validation_error"
    );
}

#[test]
fn action_refuses_an_unfinished_vector() {
    let mut controller = Controller::new();
    controller.vector_begin().unwrap();
    controller
        .vector_add_point(Point { x: 5.0, y: 5.0 }, None)
        .unwrap();
    controller
        .vector_add_point(Point { x: 15.0, y: 15.0 }, None)
        .unwrap();
    let error = run_action(&mut controller, "prepare_frame_plan", args(vec![1])).unwrap_err();
    assert_eq!(error.code, "unfinished_vector");
}
