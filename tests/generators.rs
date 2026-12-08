//! Generated boxes, fit tests, puzzles and tags: one grouped, selected undo
//! step through the CLI and MCP, each part set to Cut and each label to
//! Score, refused parameters leave the document alone, and the shapes plan.
use lasercraft::{
    composition::SelectionTarget,
    job::{MaterialCategory, PlanarJobContext, PlanarSetupProfile},
    score::PlanarTranslation,
    session::SessionServer,
};
use serde_json::json;

use crate::support::adapters::invoke;

#[test]
fn generate_adds_one_grouped_undo_step_and_refuses_bad_parameters() {
    let owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = owner.client();
    let server = SessionServer::start(handle.clone(), None).unwrap();
    let socket = server.socket_path().to_str().unwrap();
    let call = |action: &str, arguments: serde_json::Value| {
        let (_, _, metadata) = handle.editor_snapshot();
        invoke(
            env!("CARGO_BIN_EXE_lasercraft-cli"),
            &["--socket", socket, "api", "stream"],
            &[json!({
                "action": action,
                "arguments": arguments,
                "expected_document_id": metadata.document_id,
                "expected_revision": metadata.revision,
            })],
        )
        .remove(0)
    };
    let refused = call(
        "generate",
        json!({"kind":"box","thickness_mm":3,"finger_mm":2}),
    );
    assert_eq!(refused["ok"], false, "{refused}");
    assert!(
        refused
            .to_string()
            .contains("at least the material thickness"),
        "{refused}"
    );
    let typo = call("generate", json!({"kind":"tag","widht_mm":30}));
    assert_eq!(typo["ok"], false, "{typo}");
    assert!(handle.document().shapes.is_empty());

    let reply = call(
        "generate",
        json!({"kind":"box","lid":"open","center":{"x":150,"y":150}}),
    );
    assert_eq!(reply["ok"], true, "{reply}");
    let ids = reply["result"]["ids"].as_array().unwrap();
    assert_eq!(ids.len(), 5, "an open box has five panels");
    let document = handle.document();
    assert_eq!(document.shapes.len(), 5);
    assert_eq!(document.groups.len(), 1);
    let (_, state, _) = handle.editor_snapshot();
    assert_eq!(
        state.selection_targets,
        vec![SelectionTarget::Group {
            id: document.groups[0].id
        }]
    );

    let undo = call("undo", json!({}));
    assert_eq!(undo["result"]["changed"], true, "{undo}");
    assert!(handle.document().shapes.is_empty());
    assert!(handle.document().groups.is_empty());

    // Dividers, through the CLI: named parts, every one set to Cut, and the
    // count of bedfuls the parts need.
    let reply = call(
        "generate",
        json!({"kind":"box","width_mm":120,"depth_mm":90,"height_mm":50,"lid":"open",
            "inner":true,"kerf_mm":0.1,"width_dividers":2,"depth_dividers":1}),
    );
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["result"]["sheets"], 1, "{reply}");
    assert_eq!(reply["result"]["ids"].as_array().unwrap().len(), 8);
    let document = handle.document();
    assert!(document.processing_settings.iter().all(|binding| {
        binding.active_operation == lasercraft::material_context::VectorOperation::Cut
    }));
    let names: Vec<_> = document
        .object_names
        .iter()
        .map(|n| n.name.as_str())
        .collect();
    assert_eq!(
        names,
        [
            "Front",
            "Back",
            "Left side",
            "Right side",
            "Bottom",
            "Front-to-back divider",
            "Front-to-back divider",
            "Side-to-side divider",
            "Box"
        ]
    );
    let crowded = call("generate", json!({"kind":"box","depth_dividers":30}));
    assert_eq!(crowded["ok"], false, "{crowded}");
    assert!(
        crowded.to_string().contains("dividers leave compartments"),
        "{crowded}"
    );
    let big = call(
        "generate",
        json!({"kind":"box","width_mm":250,"depth_mm":150,"height_mm":100,"lid":"open","sheet":2}),
    );
    assert_eq!(big["ok"], true, "{big}");
    assert_eq!(
        big["result"]["sheets"], 2,
        "turned sides share a bed: {big}"
    );

    // Dividers stand in holes in the bottom as well as the walls.
    call("undo", json!({}));
    let reply = call(
        "generate",
        json!({"kind":"box","lid":"open","width_dividers":1}),
    );
    assert_eq!(reply["ok"], true, "{reply}");
    let document = handle.document();
    let bottom = document
        .object_names
        .iter()
        .rev()
        .find(|n| n.name == "Bottom")
        .unwrap();
    let lasercraft::model::GroupMember::Shape { id } = bottom.target else {
        panic!("{bottom:?}")
    };
    let outline = document.shapes.iter().find_map(|shape| match shape {
        lasercraft::model::Shape::Outline { id: i, outline, .. } if *i == id => Some(outline),
        _ => None,
    });
    assert_eq!(
        outline.unwrap().contours.len(),
        2,
        "a foot hole and the outline"
    );
}

#[test]
fn joint_fit_test_through_mcp_scores_labels_and_cuts_pieces() {
    let messages = [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"fit-test","version":"1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"generate","arguments":
            {"kind":"fit_test","thickness_mm":4,"kerf_from_mm":0.1,"kerf_step_mm":0.02,"pairs":3}}}),
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"document","arguments":{}}}),
        json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"generate","arguments":
            {"kind":"fit_test","kerf_from_mm":0.9,"kerf_step_mm":0.1}}}),
    ];
    let r = invoke(env!("CARGO_BIN_EXE_lasercraft-mcp"), &[], &messages);
    let created = &r[1]["result"];
    assert_eq!(created["isError"], false, "{created}");
    assert_eq!(
        created["structuredContent"]["ids"]
            .as_array()
            .unwrap()
            .len(),
        7
    );
    let document = &r[2]["result"]["structuredContent"]["document"];
    let names = document["object_names"].as_array().unwrap();
    let name = |id: &serde_json::Value| {
        names
            .iter()
            .find(|n| n["target"]["id"] == *id && n["target"]["kind"] == "shape")
            .map(|n| n["name"].as_str().unwrap().to_string())
            .unwrap_or_else(|| panic!("{id} in {names:?}"))
    };
    let mut operations: Vec<_> = document["processing_settings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| {
            (
                name(&b["shape_id"]),
                b["active_operation"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    operations.sort();
    let expected: Vec<_> = [
        ("Kerf 0.10 slots", "cut"),
        ("Kerf 0.10 tabs", "cut"),
        ("Kerf 0.12 slots", "cut"),
        ("Kerf 0.12 tabs", "cut"),
        ("Kerf 0.14 slots", "cut"),
        ("Kerf 0.14 tabs", "cut"),
        ("Kerf labels", "score"),
    ]
    .map(|(n, o)| (n.to_string(), o.to_string()))
    .into();
    assert_eq!(operations, expected);
    let refused = &r[3]["result"];
    assert_eq!(refused["isError"], true, "{refused}");
    assert!(
        refused.to_string().contains("outside 0 to 1 mm"),
        "{refused}"
    );
}

#[test]
fn generated_puzzles_and_tags_plan_as_cuts() {
    let mut c = lasercraft::Controller::new();
    let puzzle = serde_json::from_value(json!({"kind":"puzzle","rows":2,"columns":3})).unwrap();
    let (ids, sheets) = c.generate(&puzzle, None, None).unwrap();
    assert_eq!((ids.len(), sheets), (2, 1), "border and cut lines");
    let tag = serde_json::from_value(json!({"kind":"tag"})).unwrap();
    let tag = c.generate(
        &tag,
        Some(lasercraft::model::Point { x: 40., y: 40. }),
        None,
    );
    assert_eq!(tag.unwrap().0.len(), 1);
    let too_big = serde_json::from_value(json!({"kind":"tag","width_mm":400})).unwrap();
    let error = c.generate(&too_big, None, None).unwrap_err().to_string();
    assert!(
        error.contains("doesn't fit on the 300 × 300 mm canvas"),
        "{error}"
    );
    let job = c
        .prepare_job(PlanarJobContext {
            profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
            material_category: MaterialCategory::Plastic,
            translation: PlanarTranslation::explicit_offline(29., 0.),
            manual_distance_mm: Some(10.),
        })
        .unwrap();
    assert!(
        job.gcode.contains("G1"),
        "the generated outlines are planned"
    );
}
