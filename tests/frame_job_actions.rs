use lasercraft::{
    Controller,
    automation::run_action,
    frame_job::prepare_frame_job,
    framing::{FramePlanInput, prepare_frame_plan},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

fn args() -> Value {
    json!({
        "document_id":"frame-action-fixture", "revision":7, "selected_ids":[1],
        "speed_mm_s":120, "return_xy_mm":[12.3456,23.4567],
        "position_observation_sha256":"ab".repeat(32),
        "position_observed_at_ms":17, "connection_epoch":9
    })
}
fn controller() -> Controller {
    let mut controller = Controller::new();
    controller.add_rectangle(73.25, 41.5, 17.75, 8.125).unwrap();
    controller
}

#[test]
fn action_matches_immutable_renderer_and_full_native_fixture_without_editing_document() {
    let mut controller = controller();
    let before = controller.document().clone();
    let selection = controller.vector_state();
    let history = (controller.can_undo(), controller.can_redo());
    let expected_plan = prepare_frame_plan(
        controller.document(),
        FramePlanInput {
            document_id: "frame-action-fixture",
            revision: 7,
            selected_ids: &[1],
            speed_mm_s: 120,
            return_xy_mm: [12.3456, 23.4567],
            position_observation_sha256: &"ab".repeat(32),
            position_observed_at_ms: 17,
            connection_epoch: 9,
        },
    )
    .unwrap();
    let expected = prepare_frame_job(&expected_plan).unwrap();
    let actual = run_action(&mut controller, "prepare_frame_job", args()).unwrap();
    let text = actual["frame_job"]["gcode_utf8"].as_str().unwrap();
    assert_eq!(text.as_bytes(), expected.gcode_bytes());
    assert_eq!(
        text.as_bytes(),
        include_bytes!("fixtures/framing/asymmetric.gcode")
    );
    assert_eq!(actual["frame_job"]["gcode_sha256"], expected.gcode_sha256());
    assert_eq!(
        actual["frame_job"]["plan_sha256"],
        expected_plan.plan_sha256()
    );
    assert_eq!(
        actual["frame_job"]["gcode_sha256"],
        format!("{:x}", Sha256::digest(text.as_bytes()))
    );
    assert_eq!(actual["frame_job"]["max_coordinate_error_mm"], 0.0005);
    assert_eq!(actual["frame_job"]["power"], 0);
    assert_eq!(actual["frame_job"]["cycle_count"], 1);
    assert_eq!(actual["qualification"], "offline_only");
    assert_eq!(actual["provenance_verified"], false);
    assert_eq!(controller.document(), &before);
    assert_eq!(controller.vector_state(), selection);
    assert_eq!((controller.can_undo(), controller.can_redo()), history);
}

#[test]
fn action_rejects_forged_bytes_plan_and_unfinished_vector() {
    let mut controller = controller();
    for key in ["gcode", "prepared_plan", "endpoint", "start"] {
        let mut forged = args();
        forged[key] = json!("forged");
        assert_eq!(
            run_action(&mut controller, "prepare_frame_job", forged)
                .unwrap_err()
                .code,
            "invalid_arguments"
        );
    }
    let mut wrong = args();
    wrong["selected_ids"] = json!([2]);
    assert_eq!(
        run_action(&mut controller, "prepare_frame_job", wrong)
            .unwrap_err()
            .code,
        "validation_error"
    );
    controller.vector_begin().unwrap();
    assert_eq!(
        run_action(&mut controller, "prepare_frame_job", args())
            .unwrap_err()
            .code,
        "unfinished_vector"
    );
}

#[test]
fn standalone_cli_and_mcp_return_identical_frame_job() {
    use crate::support::adapters::invoke;
    let rectangle = json!({"x":73.25,"y":41.5,"width":17.75,"height":8.125});
    let cli = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["stream"],
        &[
            json!({"action":"add_rectangle","arguments":rectangle}),
            json!({"action":"prepare_frame_job","arguments":args()}),
        ],
    );
    assert_eq!(cli[0]["result"]["id"], 1);
    assert_eq!(cli[1]["ok"], true);
    let mcp = invoke(
        env!("CARGO_BIN_EXE_lasercraft-mcp"),
        &[],
        &[
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"frame-test","version":"1"}}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"add_rectangle","arguments":rectangle}}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"prepare_frame_job","arguments":args()}}),
        ],
    );
    assert_eq!(mcp[1]["result"]["structuredContent"]["id"], 1);
    assert_eq!(mcp[2]["result"]["isError"], false);
    assert_eq!(mcp[2]["result"]["structuredContent"], cli[1]["result"]);
}
