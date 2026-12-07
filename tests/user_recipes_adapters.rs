#![cfg(unix)]
use crate::support::adapters::invoke;
use lasercraft::{
    Controller,
    automation::{ActionResult, run_action},
    command::names,
    session::SessionServer,
};
use serde_json::{Value, json};

fn dispatch(controller: &mut Controller, action: &str, arguments: Value) -> ActionResult<Value> {
    run_action(controller, action, arguments)
}
fn details(name: &str) -> Value {
    json!({"name":name,"material":"Birch plywood","thickness_mm":3})
}
fn shape(id: u64) -> Value {
    json!([{"kind":"shape","id":id}])
}

#[test]
fn saved_recipes_apply_edit_star_and_delete_through_the_shared_dispatch() {
    let mut c = Controller::new();
    for name in ["user_recipes", "apply_user_recipe"] {
        assert!(names(false).contains(&name), "{name}");
    }
    // Library edits need the owner's session, which keeps the library on disk.
    for name in [
        "save_user_recipe",
        "update_user_recipe",
        "duplicate_user_recipe",
        "delete_user_recipe",
        "set_recipe_favourite",
    ] {
        assert!(names(true).contains(&name), "{name}");
    }
    let a = c.add_rectangle(10., 20., 10., 10.).unwrap();
    let b = c.add_rectangle(40., 20., 10., 10.).unwrap();
    dispatch(
        &mut c,
        "set_targets_processing_mode",
        json!({"targets":shape(a),"mode":"cut"}),
    )
    .unwrap();
    dispatch(
        &mut c,
        "set_targets_process_settings",
        json!({"targets":shape(a),"mode":"cut","settings":{"power_percent":90,"speed_mm_s":6,"passes":2}}),
    )
    .unwrap();
    let saved = dispatch(
        &mut c,
        "save_user_recipe",
        json!({"details":details("Birch cut"),"targets":shape(a)}),
    )
    .unwrap();
    let id = saved["recipe"]["id"].as_u64().unwrap();
    assert_eq!(saved["recipe"]["process"]["operation"], "cut");
    // Targets read from an older selection are refused.
    assert_eq!(
        dispatch(
            &mut c,
            "save_user_recipe",
            json!({"details":details("Stale"),"targets":shape(a),"expected_selection_epoch":u64::MAX}),
        )
        .unwrap_err()
        .code,
        "selection_changed"
    );
    assert_eq!(saved["recipe"]["process"]["settings"]["power_percent"], 90.);
    // Either targets or settings, never both or neither.
    for arguments in [
        json!({"details":details("x")}),
        json!({"details":details("x"),"targets":shape(a),"settings":{"operation":"score","settings":{"power_percent":1,"speed_mm_s":1,"passes":1}}}),
        json!({"details":details("x"),"targets":null}),
    ] {
        assert_eq!(
            dispatch(&mut c, "save_user_recipe", arguments)
                .unwrap_err()
                .code,
            "invalid_arguments"
        );
    }
    let score = dispatch(
        &mut c,
        "save_user_recipe",
        json!({"details":{"name":"Light score","material":"Acrylic"},"settings":{"operation":"score","settings":{"power_percent":12,"speed_mm_s":200,"passes":1}}}),
    )
    .unwrap()["recipe"]["id"]
        .as_u64()
        .unwrap();

    // Applied to an explicit target, the recipe's operation becomes active.
    let applied = dispatch(
        &mut c,
        "apply_user_recipe",
        json!({"id":id,"targets":shape(b)}),
    )
    .unwrap();
    assert_eq!(applied["applied_ids"], json!([b]));
    let binding = c.document().vector_assignment(b).unwrap().clone();
    assert_eq!(
        binding.active_operation,
        lasercraft::material_context::VectorOperation::Cut
    );
    assert_eq!(binding.cut.settings.passes, 2);
    assert!(c.undo());
    // Without targets it applies to artwork already using its process type only.
    assert_eq!(
        dispatch(&mut c, "apply_user_recipe", json!({"id":score})).unwrap()["applied_ids"],
        json!([b])
    );
    assert_eq!(
        c.document()
            .vector_assignment(b)
            .unwrap()
            .score
            .settings
            .power_percent,
        12.
    );

    dispatch(
        &mut c,
        "update_user_recipe",
        json!({"id":id,"details":{"name":"Birch 3 mm cut","material":"Birch plywood","notes":"Masking on"}}),
    )
    .unwrap();
    let copy = dispatch(&mut c, "duplicate_user_recipe", json!({"id":id})).unwrap()["recipe"]["id"]
        .as_u64()
        .unwrap();
    for recipe in [
        json!({"kind":"user","id":copy}),
        json!({"kind":"catalogue","material_id":7,"variant_id":17}),
    ] {
        assert_eq!(
            dispatch(
                &mut c,
                "set_recipe_favourite",
                json!({"recipe":recipe,"favourite":true})
            )
            .unwrap()["changed"],
            true
        );
    }
    let listed = dispatch(&mut c, "user_recipes", json!({})).unwrap();
    let names: Vec<_> = listed["recipes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["details"]["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        ["Birch 3 mm cut copy", "Light score", "Birch 3 mm cut"]
    );
    assert_eq!(listed["recipes"][0]["favourite"], true);
    assert_eq!(listed["recipes"][2]["details"]["notes"], "Masking on");
    assert_eq!(
        listed["catalogue_favourites"],
        json!([{"material_id":7,"variant_id":17,"material":null}])
    );
    let favourites = dispatch(&mut c, "user_recipes", json!({"favourites_only":true})).unwrap();
    assert_eq!(favourites["recipes"].as_array().unwrap().len(), 1);

    dispatch(&mut c, "delete_user_recipe", json!({"id":copy})).unwrap();
    for (action, arguments) in [
        ("delete_user_recipe", json!({"id":copy})),
        ("apply_user_recipe", json!({"id":copy})),
    ] {
        assert!(dispatch(&mut c, action, arguments).is_err());
    }
    assert_eq!(
        dispatch(&mut c, "user_recipes", json!({"favourites_only":true})).unwrap()["recipes"],
        json!([])
    );
}

#[test]
fn standalone_cli_refuses_library_edits_it_could_not_keep() {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_lasercraft-cli"))
        .args([
            "material",
            "save-recipe",
            r#"{"details":{"name":"Lost"},"settings":{"operation":"score","settings":{"power_percent":1,"speed_mm_s":1,"passes":1}}}"#,
        ])
        .output()
        .unwrap();
    assert!(!output.status.success());
    let text = String::from_utf8_lossy(&output.stdout) + String::from_utf8_lossy(&output.stderr);
    assert!(text.contains("requires --socket"), "{text}");
}

fn initialize() -> Value {
    json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"user-recipes-test","version":"1"}}})
}

#[test]
fn attached_cli_saves_and_mcp_lists_and_applies_with_document_guards() {
    let owner = lasercraft::session::SessionOwner::new().unwrap();
    let h = owner.client();
    let server = SessionServer::start(h.clone(), None).unwrap();
    let socket = server.socket_path().to_str().unwrap();
    let a = h.add_rectangle(10., 20., 10., 10.).unwrap();
    let saved = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["--socket", socket, "api", "stream"],
        &[
            json!({"action":"save_user_recipe","arguments":{"details":details("Birch score"),"settings":{"operation":"score","settings":{"power_percent":33,"speed_mm_s":120,"passes":1}}}}),
        ],
    );
    assert_eq!(saved[0]["ok"], true, "{saved:?}");
    let id = saved[0]["result"]["recipe"]["id"].as_u64().unwrap();
    let m = h.metadata();
    let responses = invoke(
        env!("CARGO_BIN_EXE_lasercraft-mcp"),
        &["--socket", socket],
        &[
            initialize(),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"user_recipes","arguments":{}}}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"apply_user_recipe","arguments":{"id":id,"targets":shape(a),"expected_document_id":m.document_id,"expected_revision":m.revision+1}}}),
            json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"apply_user_recipe","arguments":{"id":id,"targets":shape(a),"expected_document_id":m.document_id,"expected_revision":m.revision}}}),
            // Saving from targets reads the document, so a stale revision is refused.
            json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"save_user_recipe","arguments":{"details":details("Stale"),"targets":shape(a),"expected_document_id":m.document_id,"expected_revision":m.revision}}}),
            json!({"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"save_user_recipe","arguments":{"details":details("Fresh"),"targets":shape(a),"expected_document_id":m.document_id,"expected_revision":m.revision+1}}}),
            json!({"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"user_recipes","arguments":{}}}),
        ],
    );
    assert_eq!(responses[4]["result"]["isError"], true, "{responses:?}");
    assert!(
        responses[4].to_string().contains("stale_revision"),
        "{responses:?}"
    );
    assert_eq!(responses[5]["result"]["isError"], false, "{responses:?}");
    let names: Vec<_> = responses[6]["result"]["structuredContent"]["result"]["recipes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["details"]["name"].clone())
        .collect();
    assert!(names.contains(&json!("Fresh")) && !names.contains(&json!("Stale")));
    assert_eq!(
        responses[1]["result"]["structuredContent"]["result"]["recipes"][0]["details"]["name"],
        "Birch score"
    );
    assert_eq!(responses[2]["result"]["isError"], true, "stale revision");
    assert_eq!(responses[3]["result"]["isError"], false, "{responses:?}");
    assert_eq!(h.metadata().revision, m.revision + 1);
    assert_eq!(
        h.document()
            .vector_assignment(a)
            .unwrap()
            .score
            .settings
            .power_percent,
        33.
    );
}

#[test]
fn starred_catalogue_recipes_list_first_with_their_material() {
    let mut c = Controller::new();
    dispatch(
        &mut c,
        "load_material_catalogue",
        json!({"path":concat!(env!("CARGO_MANIFEST_DIR"), "/assets/materials/starter-m1-ultra-20w.json")}),
    )
    .unwrap();
    let page = |c: &mut Controller| {
        dispatch(
            c,
            "material_recipes",
            json!({"material_id":900001,"limit":20}),
        )
        .unwrap()["recipes"]
            .as_array()
            .unwrap()
            .clone()
    };
    let before = page(&mut c);
    let last = before.last().unwrap()["id"].clone();
    assert!(before.iter().all(|r| r["favourite"] == false));
    dispatch(
        &mut c,
        "set_recipe_favourite",
        json!({"recipe":{"kind":"catalogue","material_id":900001,"variant_id":last},"favourite":true}),
    )
    .unwrap();
    let after = page(&mut c);
    assert_eq!(after[0]["id"], last);
    assert_eq!(after[0]["favourite"], true);
    let listed = dispatch(&mut c, "user_recipes", json!({"favourites_only":true})).unwrap();
    assert_eq!(listed["catalogue_favourites"][0]["material"]["id"], 900001);
}
