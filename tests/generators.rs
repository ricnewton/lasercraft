//! Generated boxes, puzzles and tags: one grouped, selected undo step through
//! the CLI, refused parameters leave the document alone, and the shapes plan.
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
        json!({"kind":"box","open_top":true,"center":{"x":150,"y":150}}),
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
        json!({"kind":"box","width_mm":120,"depth_mm":90,"height_mm":50,"open_top":true,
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
        json!({"kind":"box","width_mm":250,"depth_mm":150,"height_mm":100,"open_top":true,"sheet":2}),
    );
    assert_eq!(big["ok"], true, "{big}");
    assert!(big["result"]["sheets"].as_u64().unwrap() >= 2, "{big}");
}

#[test]
fn generated_puzzles_and_tags_plan_as_cuts() {
    let mut c = lasercraft::Controller::new();
    let puzzle = serde_json::from_value(json!({"kind":"puzzle","rows":2,"columns":3})).unwrap();
    let (ids, sheets) = c.generate(&puzzle, None).unwrap();
    assert_eq!((ids.len(), sheets), (2, 1), "border and cut lines");
    let tag = serde_json::from_value(json!({"kind":"tag"})).unwrap();
    let tag = c.generate(&tag, Some(lasercraft::model::Point { x: 40., y: 40. }));
    assert_eq!(tag.unwrap().0.len(), 1);
    let too_big = serde_json::from_value(json!({"kind":"tag","width_mm":400})).unwrap();
    let error = c.generate(&too_big, None).unwrap_err().to_string();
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
