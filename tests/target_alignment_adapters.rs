use lasercraft::{
    Controller,
    automation::run_action,
    command::names,
    model::{Document, GroupMember, ShapeGroup},
    session::LiveRequest,
};
use serde_json::{Value, json};

use crate::support::adapters::invoke;
fn fixture() -> Value {
    let shapes = serde_json::from_value(json!([{"kind":"rectangle","id":1,"x":10,"y":20,"width":10,"height":15},{"kind":"rectangle","id":2,"x":30,"y":40,"width":5,"height":5},{"kind":"rectangle","id":3,"x":80,"y":60,"width":20,"height":10}])).unwrap();
    let groups = vec![ShapeGroup {
        id: 101,
        members: vec![GroupMember::Shape { id: 1 }, GroupMember::Shape { id: 2 }],
    }];
    let document = Document {
        shapes,
        groups,
        ..Default::default()
    };
    serde_json::to_value(document.with_vector_bindings()).unwrap()
}
fn args() -> Value {
    json!({"targets":[{"kind":"group","id":101},{"kind":"shape","id":3}],"relative_to":{"target":{"kind":"group","id":101}},"mode":"left"})
}
#[test]
fn group_alignment_action_is_strict_and_preserves_selection() {
    assert!(names(false).contains(&"align_targets"));
    let mut c = Controller::new();
    run_action(&mut c, "load_json", json!({"document":fixture()})).unwrap();
    let input = args();
    let selected = run_action(
        &mut c,
        "select_targets",
        json!({"targets":input["targets"],"change":"replace"}),
    )
    .unwrap();
    let epoch = selected["vector_state"]["selection_epoch"]
        .as_u64()
        .unwrap();
    let before = c.document().clone();
    let state = c.vector_state();
    for (key, value) in [
        ("mode", json!("page_center")),
        ("relative_to", json!("page")),
        (
            "relative_to",
            json!({"target":{"kind":"shape","id":3},"x":1}),
        ),
        ("mode", json!(null)),
        ("expected_selection_epoch", json!(null)),
        ("expected_selection_epoch", json!(1.5)),
        ("review", json!(true)),
    ] {
        let mut invalid = input.clone();
        invalid[key] = value;
        assert_eq!(
            run_action(&mut c, "align_targets", invalid)
                .unwrap_err()
                .code,
            "invalid_arguments"
        );
        assert_eq!(c.document(), &before);
    }
    let mut stale = input.clone();
    stale["expected_selection_epoch"] = json!(epoch + 1);
    assert_eq!(
        run_action(&mut c, "align_targets", stale).unwrap_err().code,
        "selection_changed"
    );
    let mut valid = input;
    valid["expected_selection_epoch"] = json!(epoch);
    let result = run_action(&mut c, "align_targets", valid).unwrap();
    assert_eq!(result["changed"], true);
    assert_eq!(c.vector_state(), state);
    assert_eq!(c.document().shapes[0], before.shapes[0]);
    assert_eq!(c.document().shapes[1], before.shapes[1]);
    assert_eq!(c.document().shapes[2].bounds().0, 10.0);
    assert!(c.undo());
    assert_eq!(c.document(), &before);
}
#[test]
fn live_group_alignment_requires_current_document_revision_and_selection() {
    let h_owner = lasercraft::session::SessionOwner::new().unwrap();
    let h = h_owner.client();
    assert!(
        h.action("load_json", json!({"document":fixture()}), false)
            .ok
    );
    let input = args();
    assert!(
        h.action(
            "select_targets",
            json!({"targets":input["targets"],"change":"replace"}),
            false
        )
        .ok
    );
    let before = h.editor_snapshot();
    let request = |arguments: Value, id: String, revision: u64| LiveRequest {
        action: "align_targets".into(),
        arguments,
        expected_document_id: Some(id),
        expected_revision: Some(revision),
        discard_document_id: None,
    };
    for (id, revision, code) in [
        ("other".to_owned(), before.2.revision, "stale_revision"),
        (
            before.2.document_id.clone(),
            before.2.revision + 1,
            "stale_revision",
        ),
    ] {
        let reply = h
            .try_document_request(request(input.clone(), id, revision))
            .unwrap();
        assert!(!reply.ok, "{reply:?}");
        assert_eq!(reply.code.as_deref(), Some(code));
        assert_eq!(h.editor_snapshot(), before);
    }
    let mut guarded = input.clone();
    guarded["expected_selection_epoch"] = json!(before.1.selection_epoch + 1);
    let reply = h
        .try_document_request(request(
            guarded,
            before.2.document_id.clone(),
            before.2.revision,
        ))
        .unwrap();
    assert_eq!(reply.code.as_deref(), Some("selection_changed"));
    assert_eq!(h.editor_snapshot(), before);
    let mut valid = input;
    valid["expected_selection_epoch"] = json!(before.1.selection_epoch);
    let reply = h
        .try_document_request(request(
            valid,
            before.2.document_id.clone(),
            before.2.revision,
        ))
        .unwrap();
    assert!(reply.ok, "{reply:?}");
    assert_eq!(h.metadata().revision, before.2.revision + 1);
    assert_eq!(h.editor_snapshot().1, before.1);
    assert!(h.undo());
    assert_eq!(h.document(), before.0);
}
#[test]
fn group_alignment_action_without_reference_uses_selection_bounds() {
    let mut c = Controller::new();
    run_action(&mut c, "load_json", json!({"document":fixture()})).unwrap();
    let mut input = args();
    input.as_object_mut().unwrap().remove("relative_to");
    input["mode"] = json!("right");
    // Group 101 spans x 10..35 and rectangle 3 spans x 80..100: both end at 100.
    let result = run_action(&mut c, "align_targets", input).unwrap();
    assert_eq!(result["changed"], true);
    let lefts: Vec<_> = c.document().shapes.iter().map(|s| s.bounds().0).collect();
    assert_eq!(lefts, [75., 95., 80.]);
}

fn shape(id: u64) -> Value {
    json!({"kind":"shape","id":id})
}
/// Bounds as the engine measures them; loading lays the text out.
fn bounds(document: &Value, target: Value) -> lasercraft::composition::TargetBounds {
    let mut c = Controller::new();
    c.load_json(&serde_json::to_vec(document).unwrap()).unwrap();
    c.targets_bounds(&[serde_json::from_value(target).unwrap()])
        .unwrap()
}
/// Text, an ellipse and a group, built and arranged through the shared actions.
fn mixed_kinds() -> Vec<Value> {
    let text = json!({"text":"AB","font":{"family":"Lato"},"font_size_pt":36});
    vec![
        json!({"action":"add_text","arguments":{"spec":text,"placement":{"center_x_mm":100,"baseline_y_mm":80}}}),
        json!({"action":"add_ellipse","arguments":{"x":20,"y":150,"width":30,"height":20}}),
        json!({"action":"add_rectangle","arguments":{"x":200,"y":40,"width":20,"height":10}}),
        json!({"action":"add_rectangle","arguments":{"x":240,"y":60,"width":20,"height":10}}),
        json!({"action":"group_targets","arguments":{"targets":[shape(3),shape(4)]}}),
    ]
}
#[test]
fn cli_aligns_and_distributes_text_ellipses_and_groups_in_one_undo_step_each() {
    let mut messages = mixed_kinds();
    messages.extend([
        json!({"action":"document"}),
        json!({"action":"align_targets","arguments":{"targets":[shape(1)],"relative_to":"bed","mode":"center"}}),
        json!({"action":"align_targets","arguments":{"targets":[shape(1),shape(2),{"kind":"group","id":1}],"mode":"top"}}),
        json!({"action":"distribute_targets","arguments":{"targets":[shape(1),shape(2),{"kind":"group","id":1}],"axis":"horizontal","spacing":"centers"}}),
        json!({"action":"document"}),
        json!({"action":"undo"}),
        json!({"action":"document"}),
    ]);
    let r = invoke(env!("CARGO_BIN_EXE_lasercraft-cli"), &["stream"], &messages);
    assert!(r.iter().all(|r| r["ok"] == true), "{r:?}");
    assert_eq!(r[4]["result"]["group_id"], 1, "{:?}", r[4]);
    let (before, after, undone) = (
        &r[5]["result"]["document"],
        &r[9]["result"]["document"],
        &r[11]["result"]["document"],
    );
    let group = json!({"kind":"group","id":1});
    // The text was centred on the 300 mm bed, then all three share a top edge.
    let text = bounds(&r[6]["result"]["document"], shape(1));
    assert!((text.x + text.width / 2. - 150.).abs() < 1e-9);
    assert!((text.y + text.height / 2. - 150.).abs() < 1e-9);
    let tops: Vec<_> = [shape(1), shape(2), group.clone()]
        .into_iter()
        .map(|t| bounds(after, t).y)
        .collect();
    assert!(tops.iter().all(|y| (y - tops[0]).abs() < 1e-9), "{tops:?}");
    // Equal centre spacing from the ellipse (leftmost) to the group (rightmost).
    let centre = |t: Value| {
        let b = bounds(after, t);
        b.x + b.width / 2.
    };
    let (e, t, g) = (centre(shape(2)), centre(shape(1)), centre(group.clone()));
    assert!((t - e - (g - t)).abs() < 1e-9, "{e} {t} {g}");
    assert_eq!(
        bounds(after, group.clone()).width,
        bounds(before, group).width
    );
    // Undo reverts only the distribution.
    let undone_text = bounds(undone, shape(1));
    assert!((undone_text.y - tops[0]).abs() < 1e-9);
    assert_ne!(undone, after);
}
#[test]
fn mcp_declares_align_and_distribute_and_runs_them_on_mixed_kinds() {
    let mut messages = vec![
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"align-test","version":"1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
    ];
    for (id, step) in (3..).zip(mixed_kinds()) {
        messages.push(json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":step["action"],"arguments":step["arguments"]}}));
    }
    messages.push(json!({"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"distribute_targets","arguments":{"targets":[shape(1),shape(2),{"kind":"group","id":1}],"axis":"vertical"}}}));
    let r = invoke(env!("CARGO_BIN_EXE_lasercraft-mcp"), &[], &messages);
    let tools = r[1]["result"]["tools"].as_array().unwrap();
    let schema =
        |name: &str| tools.iter().find(|t| t["name"] == name).unwrap()["inputSchema"].clone();
    let align = schema("align_targets");
    assert_eq!(align["additionalProperties"], false);
    assert!(align.to_string().contains("\"bed\""));
    assert!(align.to_string().contains("\"center\""));
    let distribute = schema("distribute_targets");
    assert!(distribute.to_string().contains("\"centers\""));
    let result = &r[7]["result"];
    assert_eq!(result["isError"], false, "{result:?}");
    assert_eq!(result["structuredContent"]["changed"], true);
    // Equal vertical gaps: ellipse (y 150..170) stays last, text first.
    let document = &result["structuredContent"]["document"];
    let mut spans: Vec<_> = [shape(1), shape(2), json!({"kind":"group","id":1})]
        .into_iter()
        .map(|t| {
            let b = bounds(document, t);
            (b.y, b.y + b.height)
        })
        .collect();
    spans.sort_by(|a, b| a.0.total_cmp(&b.0));
    let gaps: Vec<_> = spans.windows(2).map(|w| w[1].0 - w[0].1).collect();
    assert!((gaps[0] - gaps[1]).abs() < 1e-9, "{gaps:?}");
}
#[test]
fn cli_centres_and_fits_mixed_kinds_on_the_bed_as_one_block() {
    let all = json!([shape(1), shape(2), {"kind":"group","id":1}]);
    let mut messages = mixed_kinds();
    messages.extend([
        json!({"action":"document"}),
        json!({"action":"align_targets","arguments":{"targets":all,"mode":"center","relative_to":"bed_as_one"}}),
        json!({"action":"align_targets","arguments":{"targets":all,"mode":"center","relative_to":"bed_as_one"}}),
        json!({"action":"fit_targets_to_bed","arguments":{"targets":all}}),
        json!({"action":"undo"}),
        json!({"action":"document"}),
        json!({"action":"fit_targets_to_bed","arguments":{"targets":[]}}),
    ]);
    let r = invoke(env!("CARGO_BIN_EXE_lasercraft-cli"), &["stream"], &messages);
    assert!(r[..11].iter().all(|r| r["ok"] == true), "{r:?}");
    assert_eq!(r[11]["ok"], false, "{:?}", r[11]);
    let whole = |document: &Value| {
        let mut c = Controller::new();
        c.load_json(&serde_json::to_vec(document).unwrap()).unwrap();
        c.targets_bounds(&serde_json::from_value::<Vec<_>>(all.clone()).unwrap())
            .unwrap()
    };
    let before = whole(&r[5]["result"]["document"]);
    let centred = whole(&r[6]["result"]["document"]);
    assert_eq!(
        (centred.width, centred.height),
        (before.width, before.height)
    );
    assert!((centred.x + centred.width / 2. - 150.).abs() < 1e-9);
    assert!((centred.y + centred.height / 2. - 150.).abs() < 1e-9);
    // The objects kept their arrangement: the ellipse moved with the rest.
    let ellipse = |d: &Value| bounds(d, shape(2));
    let (e0, e1) = (
        ellipse(&r[5]["result"]["document"]),
        ellipse(&r[6]["result"]["document"]),
    );
    assert!((e1.x - e0.x - (centred.x - before.x)).abs() < 1e-9);
    // Centring again changes nothing.
    assert_eq!(r[7]["result"]["changed"], false);
    // Fit: the wider side spans the 300 mm bed, aspect kept, centred.
    let fitted = whole(&r[8]["result"]["document"]);
    assert!((fitted.width - 300.).abs() < 1e-6, "{fitted:?}");
    assert!((fitted.width / fitted.height - before.width / before.height).abs() < 1e-6);
    assert!((fitted.y + fitted.height / 2. - 150.).abs() < 1e-6);
    // One undo step reverts the fit and keeps the centring.
    assert_eq!(whole(&r[10]["result"]["document"]), centred);
}
