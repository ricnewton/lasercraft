#![cfg(unix)]
//! Shared Flip controller/adapters and native nonblocking admission; not GUI usability.
use lasercraft::{
    Controller,
    composition::SelectionTarget,
    flip::FlipAxis,
    model::Shape,
    session::{LiveRequest, SessionHandle},
};
use serde_json::{Value, json};
use std::process::Command;
fn targets() -> Value {
    json!([{"kind":"shape","id":1},{"kind":"shape","id":2}])
}
fn input() -> Value {
    let mut c = Controller::new();
    c.add_rectangle(20., 30., 10., 6.).unwrap();
    c.add_rectangle(80., 30., 10., 6.).unwrap();
    serde_json::to_value(c.document()).unwrap()
}
fn expected() -> Value {
    let mut v = input();
    v["shapes"][0]["x"] = json!(80.);
    v["shapes"][1]["x"] = json!(20.);
    for s in v["shapes"].as_array_mut().unwrap() {
        s["reflection"] = json!({"x":true,"y":false});
    }
    v
}
fn args() -> Value {
    json!({"targets":targets(),"axis":"horizontal"})
}
fn request(h: &SessionHandle, action: &str, arguments: Value) -> LiveRequest {
    let m = h.metadata();
    LiveRequest {
        action: action.into(),
        arguments,
        expected_document_id: Some(m.document_id),
        expected_revision: Some(m.revision),
        discard_document_id: None,
    }
}
#[test]
fn controller_shared_pivot_retains_one_history_entry_and_restores_selection() {
    let mut c = Controller::new();
    c.load_json(&serde_json::to_vec(&input()).unwrap()).unwrap();
    let selected = [
        SelectionTarget::Shape { id: 1 },
        SelectionTarget::Shape { id: 2 },
    ];
    c.select_targets(
        selected.to_vec(),
        lasercraft::composition::SelectionChange::Replace,
    )
    .unwrap();
    let before = c.document().clone();
    let selection = c.vector_state();
    assert!(c.flip_targets(&selected, FlipAxis::Horizontal).unwrap());
    assert_eq!(serde_json::to_value(c.document()).unwrap(), expected());
    assert_eq!(
        c.vector_state().selection_targets,
        selection.selection_targets
    );
    assert!(c.undo());
    assert_eq!(c.document(), &before);
    assert!(c.redo());
    assert_eq!(serde_json::to_value(c.document()).unwrap(), expected());
    c.flip_targets(&selected, FlipAxis::Horizontal).unwrap();
    assert_eq!(c.document(), &before);
}
#[test]
fn nonblocking_native_route_guards_edits_and_advances_revision_once_per_flip_undo_redo() {
    let h_owner = lasercraft::session::SessionOwner::new().unwrap();
    let h = h_owner.client();
    h.load_json(&serde_json::to_vec(&input()).unwrap(), false)
        .unwrap();
    assert!(
        h.action(
            "select_targets",
            json!({"targets":targets(),"change":"replace"}),
            false
        )
        .ok
    );
    let (_, v, m) = h.editor_snapshot();
    h.set_text_edit_pending(true, &m.document_id, m.revision, v.selection_epoch)
        .unwrap();
    assert_eq!(
        h.try_document_request(request(&h, "flip_targets", args()))
            .unwrap()
            .code
            .as_deref(),
        Some("unfinished_edit")
    );
    assert_eq!(h.metadata().revision, m.revision);
    h.set_text_edit_pending(false, &m.document_id, m.revision, v.selection_epoch)
        .unwrap();
    let context = lasercraft::job::PlanarJobContext {
        profile: lasercraft::job::PlanarSetupProfile::M1Ultra20WNeutralOffline,
        material_category: lasercraft::job::MaterialCategory::Wood,
        translation: lasercraft::score::PlanarTranslation::document_coordinates(),
        manual_distance_mm: Some(10.),
    };
    assert!(
        h.action("begin_prepared_preview", json!({"context":context}), false)
            .ok
    );
    assert!(h.prepared_preview_data().is_some());
    let m = h.metadata();
    let mut a = args();
    a["expected_selection_epoch"] = json!(v.selection_epoch);
    let old = request(&h, "flip_targets", a);
    let r = h
        .try_document_request(old.clone())
        .expect("Flip admitted by native route");
    assert!(r.ok, "{r:?}");
    assert_eq!(h.metadata().revision, m.revision + 1);
    assert!(h.prepared_preview_data().is_none());
    assert_eq!(serde_json::to_value(h.document()).unwrap(), expected());
    let after = h.editor_snapshot();
    assert_eq!(
        h.try_document_request(old).unwrap().code.as_deref(),
        Some("stale_revision")
    );
    assert_eq!(h.editor_snapshot(), after);
    assert!(h.undo());
    assert_eq!(h.metadata().revision, m.revision + 2);
    assert_eq!(serde_json::to_value(h.document()).unwrap(), input());
    assert!(h.redo());
    assert_eq!(h.metadata().revision, m.revision + 3);
    assert_eq!(serde_json::to_value(h.document()).unwrap(), expected());
}
#[test]
fn invalid_axes_targets_and_selection_epochs_preserve_live_state_and_history() {
    let h_owner = lasercraft::session::SessionOwner::new().unwrap();
    let h = h_owner.client();
    h.load_json(&serde_json::to_vec(&input()).unwrap(), false)
        .unwrap();
    for a in [
        json!({"targets":targets(),"axis":"diagonal"}),
        json!({"targets":[],"axis":"horizontal"}),
        json!({"targets":targets(),"axis":"horizontal","extra":1}),
        json!({"targets":targets(),"axis":"vertical","expected_selection_epoch":999}),
        json!({"targets":[{"kind":"shape","id":999}],"axis":"horizontal"}),
    ] {
        let before = h.editor_snapshot();
        let r = h
            .try_document_request(request(&h, "flip_targets", a))
            .unwrap();
        assert!(!r.ok, "{r:?}");
        assert_eq!(h.editor_snapshot(), before);
    }
    assert!(!h.undo(), "refused operations must not add history");
}
use crate::support::adapters::invoke;
#[test]
fn standalone_cli_stream_flips_and_undoes_the_same_retained_document() {
    let replies = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["stream"],
        &[
            json!({"action":"load_json","arguments":{"document":input()}}),
            json!({"action":"flip_targets","arguments":args()}),
            json!({"action":"document"}),
            json!({"action":"undo"}),
            json!({"action":"document"}),
        ],
    );
    assert!(replies.iter().all(|r| r["ok"] == true), "{replies:?}");
    assert_eq!(replies[2]["result"]["document"], expected());
    assert_eq!(replies[4]["result"]["document"], input());
    let help = Command::new(env!("CARGO_BIN_EXE_lasercraft-cli"))
        .args(["object", "flip", "--help"])
        .output()
        .unwrap();
    assert!(help.status.success());
    assert!(String::from_utf8_lossy(&help.stdout).contains("Flip selected"));
}
#[test]
fn standalone_mcp_declares_strict_axis_and_runs_the_shared_flip_action() {
    let r = invoke(
        env!("CARGO_BIN_EXE_lasercraft-mcp"),
        &[],
        &[
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"flip-test","version":"1"}}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"load_json","arguments":{"document":input()}}}),
            json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"flip_targets","arguments":args()}}),
            json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"document","arguments":{}}}),
        ],
    );
    let tool = r[1]["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "flip_targets")
        .unwrap();
    assert_eq!(
        tool["inputSchema"]["properties"]["axis"]["enum"],
        json!(["horizontal", "vertical"])
    );
    assert_eq!(tool["inputSchema"]["additionalProperties"], false);
    assert!(
        tool["inputSchema"]["required"]
            .as_array()
            .unwrap()
            .contains(&json!("axis"))
    );
    assert_eq!(r[3]["result"]["isError"], false, "{:?}", r[3]);
    assert_eq!(r[4]["result"]["structuredContent"]["document"], expected());
    assert!(matches!(
        lasercraft::model::Document::from_json(&serde_json::to_vec(&expected()).unwrap())
            .unwrap()
            .shapes[0],
        Shape::Rectangle { .. }
    ));
}
