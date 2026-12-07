use lasercraft::{
    Controller,
    automation::run_action,
    composition::SelectionTarget,
    controller::SelectionChange,
    material_context::{FillSettings, FillSettingsPatch, VectorOperation},
    session::LiveRequest,
};
use serde_json::json;

fn fixture() -> (Controller, Vec<SelectionTarget>, u64) {
    let mut c = Controller::new();
    let a = c.add_rectangle(10., 10., 20., 20.).unwrap();
    let b = c.add_rectangle(50., 10., 20., 20.).unwrap();
    let cut = c.add_rectangle(80., 10., 20., 20.).unwrap();
    for id in [a, b] {
        c.set_vector_operation(id, VectorOperation::Fill, c.vector_state().selection_epoch)
            .unwrap();
    }
    c.set_vector_operation(cut, VectorOperation::Cut, c.vector_state().selection_epoch)
        .unwrap();
    c.set_fill_settings(
        b,
        FillSettings {
            power_percent: 80.,
            speed_mm_s: 120.,
            kerf_distance_mm: 0.3,
            ..FillSettings::default()
        },
        c.vector_state().selection_epoch,
    )
    .unwrap();
    let targets = vec![
        SelectionTarget::Shape { id: a },
        SelectionTarget::Shape { id: b },
    ];
    c.select_targets(targets.clone(), SelectionChange::Replace)
        .unwrap();
    (c, targets, cut)
}
#[test]
fn bulk_fill_sparse_edit_is_atomic_preserves_other_fields_and_undoes_once() {
    let (mut c, targets, cut) = fixture();
    let before = c.document().clone();
    let epoch = c.vector_state().selection_epoch;
    let patch = FillSettingsPatch {
        power_percent: Some(35.),
        ..Default::default()
    };
    assert!(
        c.patch_targets_fill_settings(&targets, patch.clone(), epoch)
            .unwrap()
    );
    for target in &targets {
        let SelectionTarget::Shape { id } = *target else {
            unreachable!()
        };
        let old = before.vector_assignment(id).unwrap();
        let new = c.document().vector_assignment(id).unwrap();
        assert_eq!(new.fill.settings.power_percent, 35.);
        assert_eq!(new.fill.settings.speed_mm_s, old.fill.settings.speed_mm_s);
        assert_eq!(
            new.fill.settings.kerf_distance_mm,
            old.fill.settings.kerf_distance_mm
        );
        assert_eq!(new.cut, old.cut);
    }
    assert_eq!(
        c.document().vector_assignment(cut).unwrap(),
        before.vector_assignment(cut).unwrap()
    );
    assert!(c.undo());
    assert_eq!(c.document(), &before);
    assert!(c.redo());
    let after = c.document().clone();
    assert!(
        c.patch_targets_fill_settings(&targets, patch, epoch)
            .is_err()
    );
    assert_eq!(c.document(), &after);
    let mut mixed = targets.clone();
    mixed.push(SelectionTarget::Shape { id: cut });
    c.select_targets(mixed.clone(), SelectionChange::Replace)
        .unwrap();
    assert!(
        c.patch_targets_fill_settings(
            &mixed,
            FillSettingsPatch {
                passes: Some(2),
                ..Default::default()
            },
            c.vector_state().selection_epoch
        )
        .is_err()
    );
    assert_eq!(c.document(), &after);
}
#[test]
fn hide_and_lock_are_saved_undoable_and_hidden_shapes_leave_output() {
    let (mut c, targets, cut) = fixture();
    let before = c.document().clone();
    assert!(
        c.set_object_state(&targets, Some(true), Some(true))
            .unwrap()
    );
    assert!(!c.set_object_state(&targets, Some(true), None).unwrap());
    let ids = lasercraft::controller::resolve_target_leaf_ids(c.document(), &targets).unwrap();
    assert_eq!(c.document().hidden_shape_ids, ids);
    assert_eq!(c.document().locked_shape_ids, ids);
    let output: Vec<_> = c
        .document()
        .output_shapes(lasercraft::output::OutputScope::PRIMARY)
        .map(|shape| shape.id())
        .collect();
    assert_eq!(output, [cut]);
    let locked = c.document().clone();
    assert!(c.translate_targets(&targets, 1., 0.).is_err());
    assert_eq!(c.document(), &locked);
    let saved = c.json().unwrap();
    c.load_json(&saved).unwrap();
    assert_eq!(c.document().locked_shape_ids, ids);
    assert!(c.set_object_state(&targets, None, Some(false)).unwrap());
    assert!(c.translate_targets(&targets, 1., 0.).unwrap());
    assert!(c.undo() && c.undo());
    assert_eq!(c.document().locked_shape_ids, ids);
    c.load_json(&before.to_json().unwrap()).unwrap();
    assert!(c.document().hidden_shape_ids.is_empty());
}
#[test]
fn copies_of_hidden_shapes_stay_hidden_and_out_of_output() {
    let (mut c, targets, cut) = fixture();
    let ids = lasercraft::controller::resolve_target_leaf_ids(c.document(), &targets).unwrap();
    c.set_object_state(&targets, Some(true), None).unwrap();
    let copy = c.duplicate_targets(&targets).unwrap();
    let mut hidden = ids.clone();
    hidden.extend(&copy.shape_ids);
    hidden.sort_unstable();
    assert_eq!(c.document().hidden_shape_ids, hidden);
    let output: Vec<_> = c
        .document()
        .output_shapes(lasercraft::output::OutputScope::PRIMARY)
        .map(|shape| shape.id())
        .collect();
    assert_eq!(output, [cut]);
}
#[test]
fn native_nonblocking_routes_guard_bulk_fill_and_visibility() {
    let (c, targets, _) = fixture();
    let h_owner = lasercraft::session::SessionOwner::new().unwrap();
    let h = h_owner.client();
    assert!(h.action("load_json",json!({"document":serde_json::from_slice::<serde_json::Value>(&c.json().unwrap()).unwrap()}),true).ok);
    assert!(
        h.action(
            "select_targets",
            json!({"targets":targets,"change":"replace"}),
            false
        )
        .ok
    );
    let (_, vector, meta) = h.editor_snapshot();
    let request = |action: &str, arguments| LiveRequest {
        action: action.into(),
        arguments,
        expected_document_id: Some(meta.document_id.clone()),
        expected_revision: Some(meta.revision),
        discard_document_id: None,
    };
    let before = h.json().unwrap();
    let changed=h.try_document_request(request("patch_targets_fill_settings",json!({"targets":targets,"patch":{"speed_mm_s":90},"expected_selection_epoch":vector.selection_epoch}))).unwrap();
    assert!(changed.ok, "{:?}", changed.error);
    assert_ne!(h.json().unwrap(), before);
    assert!(
        !h.try_document_request(request(
            "set_object_state",
            json!({"targets":targets,"hidden":true})
        ))
        .unwrap()
        .ok
    );
    let meta = h.metadata();
    let hidden = h
        .try_document_request(LiveRequest {
            expected_revision: Some(meta.revision),
            ..request("set_object_state", json!({"targets":targets,"hidden":true}))
        })
        .unwrap();
    assert!(hidden.ok, "{:?}", hidden.error);
    assert_eq!(h.document().hidden_shape_ids.len(), 2);
}
#[test]
fn action_arguments_refuse_unknown_fields_and_invalid_sparse_values() {
    let (mut c, targets, _) = fixture();
    let before = c.document().clone();
    let epoch = c.vector_state().selection_epoch;
    for patch in [
        json!({}),
        json!({"power_percent":null}),
        json!({"power_percent":101}),
        json!({"density_lines_per_cm":0}),
        json!({"unknown":2}),
    ] {
        assert!(
            run_action(
                &mut c,
                "patch_targets_fill_settings",
                json!({"targets":targets,"patch":patch,"expected_selection_epoch":epoch})
            )
            .is_err()
        );
        assert_eq!(c.document(), &before);
    }
}

#[test]
fn attached_cli_and_mcp_share_visibility_fill_and_stale_guards() {
    use lasercraft::session::SessionServer;
    use std::{
        io::Write,
        process::{Command, Stdio},
    };
    fn invoke(
        binary: &str,
        args: &[&str],
        messages: Vec<serde_json::Value>,
    ) -> Vec<serde_json::Value> {
        let mut child = Command::new(binary)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        for message in messages {
            writeln!(input, "{message}").unwrap();
        }
        drop(input);
        let output = child.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }
    let (c, targets, cut) = fixture();
    let h_owner = lasercraft::session::SessionOwner::new().unwrap();
    let h = h_owner.client();
    h.load_json(&c.json().unwrap(), false).unwrap();
    assert!(
        h.action(
            "select_targets",
            json!({"targets":targets,"change":"replace"}),
            false
        )
        .ok
    );
    let server = SessionServer::start(h.clone(), None).unwrap();
    let socket = server.socket_path().to_str().unwrap();
    let (_, vector, meta) = h.editor_snapshot();
    let replies = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["--socket", socket, "api", "stream"],
        vec![
            json!({"action":"set_object_state","arguments":{"targets":targets,"hidden":true},"expected_document_id":meta.document_id,"expected_revision":meta.revision}),
            json!({"action":"patch_targets_fill_settings","arguments":{"targets":targets,"patch":{"power_percent":45},"expected_selection_epoch":vector.selection_epoch},"expected_document_id":meta.document_id,"expected_revision":meta.revision + 1}),
            json!({"action":"patch_targets_fill_settings","arguments":{"targets":targets,"patch":{"power_percent":46},"expected_selection_epoch":vector.selection_epoch},"expected_document_id":meta.document_id,"expected_revision":meta.revision + 1}),
        ],
    );
    assert_eq!(replies[0]["ok"], true);
    assert_eq!(replies[1]["ok"], true);
    assert_eq!(replies[2]["code"], "stale_revision");
    let now = h.metadata();
    let replies = invoke(
        env!("CARGO_BIN_EXE_lasercraft-mcp"),
        &["--socket", socket],
        vec![
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"objects-test","version":"1"}}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"set_object_state","arguments":{"targets":targets,"hidden":false,"expected_document_id":now.document_id,"expected_revision":now.revision}}}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"patch_targets_fill_settings","arguments":{"targets":targets,"patch":{"speed_mm_s":95},"expected_selection_epoch":vector.selection_epoch,"expected_document_id":now.document_id,"expected_revision":now.revision + 1}}}),
        ],
    );
    assert_eq!(
        replies[1]["result"]["structuredContent"]["result"]["changed"], true,
        "{replies:?}"
    );
    assert_eq!(
        replies[2]["result"]["structuredContent"]["result"]["changed"], true,
        "{replies:?}"
    );
    assert!(h.document().hidden_shape_ids.is_empty());
    assert_eq!(
        h.document().vector_assignment(cut),
        c.document().vector_assignment(cut)
    );
}
