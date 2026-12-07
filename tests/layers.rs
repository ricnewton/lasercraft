//! Layers and the cut list through the engine and the real attached CLI and
//! MCP adapters.
use lasercraft::{
    Controller,
    composition::SelectionTarget as T,
    layers::LayerEdit,
    material_context::VectorOperation,
    model::{ProcessSettingsPatch, ProcessingDocumentOrdering, ProcessingMode},
    processing::{ProcessingError, compile_processing_document},
    score::PlanarTranslation,
    session::SessionServer,
};
use serde_json::json;

use crate::support::adapters::invoke;

fn edit(layer: u8) -> LayerEdit {
    serde_json::from_value(json!({ "layer": layer })).unwrap()
}

fn order(c: &Controller) -> Vec<u64> {
    compile_processing_document(c.document(), PlanarTranslation::document_coordinates())
        .unwrap()
        .items
        .iter()
        .map(|item| item.source.id())
        .collect()
}

#[test]
fn layers_order_the_job_switch_output_and_keep_overrides() {
    let mut c = Controller::new();
    let ids = [10., 60., 110.].map(|x| c.add_rectangle(x, 20., 20., 20.).unwrap());
    // New objects with the same settings share layer 1.
    assert_eq!(c.cut_list().len(), 1);
    assert_eq!(c.cut_list()[0].objects, 3);
    assert!(c.set_targets_layer(&[T::Shape { id: ids[0] }], 4).unwrap());
    // Layer 4 is new, so it runs after layer 1.
    assert_eq!(order(&c), [ids[1], ids[2], ids[0]]);
    assert!(c.move_layer(4, 0).unwrap());
    assert_eq!(order(&c), [ids[0], ids[1], ids[2]]);
    assert!(c.move_layer(1, 0).unwrap());
    assert_eq!(order(&c), [ids[1], ids[2], ids[0]]);
    assert!(!c.move_layer(1, 0).unwrap(), "already first");
    assert!(c.move_layer(9, 0).is_err() && c.move_layer(1, 5).is_err());

    // A layer edit reaches its followers; an object edited on its own keeps
    // its settings as an override.
    c.patch_targets_process_settings(
        &[T::Shape { id: ids[1] }],
        ProcessingMode::Score,
        ProcessSettingsPatch {
            power_percent: Some(42.),
            ..Default::default()
        },
    )
    .unwrap();
    let override_ = c.document().vector_assignment(ids[1]).unwrap().clone();
    assert!(!override_.follow_layer);
    assert_eq!(c.cut_list()[0].own_settings, 1);
    let mut cut = edit(1);
    cut.operation = Some(VectorOperation::Cut);
    assert!(c.set_layer(&cut).unwrap());
    let doc = c.document();
    assert_eq!(
        doc.vector_assignment(ids[2]).unwrap().active_operation,
        VectorOperation::Cut
    );
    assert_eq!(doc.vector_assignment(ids[1]).unwrap(), &override_);
    // Putting the override back on its layer makes it follow again.
    assert!(c.set_targets_layer(&[T::Shape { id: ids[1] }], 1).unwrap());
    let back = c.document().vector_assignment(ids[1]).unwrap();
    assert!(back.follow_layer && back.active_operation == VectorOperation::Cut);

    let mut off = edit(4);
    off.output = Some(false);
    assert!(c.set_layer(&off).unwrap());
    assert_eq!(order(&c), [ids[1], ids[2]]);
    assert!(c.set_layer(&edit(4)).is_err(), "empty edit");
    assert!(c.set_layer(&edit(7)).is_err(), "no such layer");
    assert!(c.set_targets_layer(&[T::Shape { id: ids[0] }], 17).is_err());
    assert!(c.undo());
    assert_eq!(order(&c), [ids[1], ids[2], ids[0]]);

    // Saved and reopened, the cut list is the same.
    let mut reopened = Controller::new();
    reopened.load_json(&c.json().unwrap()).unwrap();
    assert_eq!(reopened.cut_list(), c.cut_list());

    // Automatic ordering cannot keep layer order, so it refuses several layers.
    assert!(
        c.set_processing_ordering(ProcessingDocumentOrdering::AutoContainedNearby)
            .is_err()
    );
    let error = lasercraft::processing::validate_processing_ordering(&{
        let mut d = c.document().clone();
        d.processing_ordering = ProcessingDocumentOrdering::AutoContainedNearby;
        d
    });
    assert!(matches!(
        error,
        Err(ProcessingError::AutomaticOrderingSpansLayers)
    ));
}

#[test]
fn cli_and_mcp_list_assign_edit_and_move_layers() {
    let mut controller = Controller::new();
    let a = controller.add_rectangle(10., 10., 20., 20.).unwrap();
    let b = controller.add_rectangle(40., 10., 20., 20.).unwrap();
    let owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = owner.client();
    handle
        .load_json(&controller.json().unwrap(), false)
        .unwrap();
    let server = SessionServer::start(handle.clone(), None).unwrap();
    let socket = server.socket_path().to_str().unwrap();
    let request = |action: &str, arguments: serde_json::Value| {
        let (_, _, metadata) = handle.editor_snapshot();
        json!({
            "action": action,
            "arguments": arguments,
            "expected_document_id": metadata.document_id,
            "expected_revision": metadata.revision,
        })
    };
    let cli = |line: serde_json::Value| {
        invoke(
            env!("CARGO_BIN_EXE_lasercraft-cli"),
            &["--socket", socket, "api", "stream"],
            &[line],
        )
        .remove(0)
    };
    let reply = cli(request(
        "set_targets_layer",
        json!({"targets":[{"kind":"shape","id":b}],"layer":10}),
    ));
    assert_eq!(reply["ok"], true, "{reply}");
    let reply = cli(json!({"action":"list_layers","arguments":{}}));
    let layers = &reply["result"]["layers"];
    assert_eq!(layers[1]["layer"], 10, "{reply}");
    assert_eq!(layers[1]["colour"], "#00BEFE");
    assert_eq!(layers[1]["objects"], 1);

    let (_, _, metadata) = handle.editor_snapshot();
    let guards = |mut arguments: serde_json::Value, revision: u64| {
        arguments["expected_document_id"] = json!(metadata.document_id);
        arguments["expected_revision"] = json!(revision);
        arguments
    };
    let mcp = invoke(
        env!("CARGO_BIN_EXE_lasercraft-mcp"),
        &["--socket", socket],
        &[
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"layers-test","version":"1"}}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"set_layer","arguments":guards(json!({"layer":10,"operation":"cut","cut":{"power_percent":80}}), metadata.revision)}}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"move_layer","arguments":guards(json!({"layer":10,"position":0}), metadata.revision + 1)}}),
        ],
    );
    assert_eq!(
        mcp[1]["result"]["structuredContent"]["result"]["changed"], true,
        "{mcp:?}"
    );
    assert_eq!(
        mcp[2]["result"]["structuredContent"]["result"]["changed"], true,
        "{mcp:?}"
    );
    let document = handle.document();
    let moved = document.vector_assignment(b).unwrap();
    assert_eq!(moved.active_operation, VectorOperation::Cut);
    assert_eq!(moved.cut.settings.power_percent, 80.);
    assert_eq!(
        document.vector_assignment(a).unwrap().active_operation,
        VectorOperation::Score
    );
    assert_eq!(document.cut_list()[0].layer, 10);
}

#[test]
fn pasting_into_another_project_keeps_an_output_off_layer_off() {
    let mut source = Controller::new();
    let kept = source.add_rectangle(10., 20., 20., 20.).unwrap();
    let skipped = source.add_rectangle(60., 20., 20., 20.).unwrap();
    assert!(
        source
            .set_targets_layer(&[T::Shape { id: skipped }], 4)
            .unwrap()
    );
    let mut off = edit(4);
    off.output = Some(false);
    assert!(source.set_layer(&off).unwrap());
    let fragment = source
        .copy_fragment(&[T::Shape { id: kept }, T::Shape { id: skipped }])
        .unwrap();

    let mut destination = Controller::new();
    let guard = destination.clipboard_guard().unwrap();
    destination
        .paste_fragment(
            &fragment,
            lasercraft::clipboard::PastePlacement::Ordinary,
            &guard,
        )
        .unwrap();
    let layer_4 = destination
        .document()
        .layers
        .iter()
        .find(|entry| entry.layer == 4)
        .expect("layer 4 arrives with the paste");
    assert!(!layer_4.output);
    assert_eq!(order(&destination).len(), 1);
}
