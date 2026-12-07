use crate::support::adapters::invoke;
use lasercraft::{
    Controller,
    automation::run_action,
    composition::{SelectionTarget as T, TargetBounds},
    controller::SelectionChange,
};
use serde_json::{Value, json};

fn shape(id: u64) -> Value {
    json!({"kind":"shape","id":id})
}

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-6
}

/// A 20 × 10 rectangle (1), an ellipse (2) and a group (1) of two rectangles (3, 4).
fn fixture() -> Controller {
    let mut c = Controller::new();
    for (action, arguments) in [
        (
            "add_rectangle",
            json!({"x":100,"y":100,"width":20,"height":10}),
        ),
        (
            "add_ellipse",
            json!({"x":20,"y":150,"width":30,"height":20}),
        ),
        (
            "add_rectangle",
            json!({"x":200,"y":40,"width":20,"height":10}),
        ),
        (
            "add_rectangle",
            json!({"x":230,"y":40,"width":10,"height":10}),
        ),
        ("group_targets", json!({"targets":[shape(3),shape(4)]})),
    ] {
        run_action(&mut c, action, arguments).unwrap();
    }
    c
}

fn bounds(c: &Controller, target: T) -> TargetBounds {
    c.targets_bounds(&[target]).unwrap()
}

fn centre(b: TargetBounds) -> (f64, f64) {
    (b.x + b.width / 2., b.y + b.height / 2.)
}

#[test]
fn grid_array_adds_copies_in_one_undo_step_and_selects_the_whole_array() {
    let mut c = fixture();
    let before = c.document().clone();
    let layout = serde_json::from_value(
        json!({"kind":"grid","columns":3,"rows":2,"x_spacing":5,"y_spacing":2}),
    )
    .unwrap();
    let result = c.array_targets(&[T::Shape { id: 1 }], &layout).unwrap();
    assert_eq!(result.shape_ids.len(), 5);
    assert_eq!(result.selection_targets.len(), 6);
    assert_eq!(c.selection_targets(), result.selection_targets);
    let positions: Vec<_> = result
        .shape_ids
        .iter()
        .map(|id| {
            let b = bounds(&c, T::Shape { id: *id });
            (b.x, b.y)
        })
        .collect();
    assert_eq!(
        positions,
        [
            (125., 100.),
            (150., 100.),
            (100., 112.),
            (125., 112.),
            (150., 112.)
        ]
    );
    // Copies carry the source's settings but are independent.
    let source = c.document().processing_settings(1).unwrap();
    assert_eq!(
        c.document()
            .processing_settings(result.shape_ids[0])
            .unwrap(),
        source
    );
    assert!(c.undo());
    assert_eq!(c.document(), &before);
}

#[test]
fn grid_array_measures_centre_spacing_and_copies_groups_whole() {
    let mut c = fixture();
    let group = T::Group { id: 1 };
    c.select_targets(vec![group], SelectionChange::Replace)
        .unwrap();
    let layout = serde_json::from_value(json!({"kind":"grid","columns":1,"rows":3,"x_spacing":0,"y_spacing":30,"spacing":"center_to_center"})).unwrap();
    let result = c.array_targets(&[group], &layout).unwrap();
    assert_eq!(result.group_ids.len(), 2);
    assert_eq!(result.shape_ids.len(), 4);
    let source = bounds(&c, group);
    for (k, id) in result.group_ids.iter().enumerate() {
        let b = bounds(&c, T::Group { id: *id });
        assert_eq!((b.x, b.width, b.height), (source.x, source.width, 10.));
        assert!(near(b.y, source.y + 30. * (k + 1) as f64));
    }
}

#[test]
fn circular_array_turns_copies_round_the_centre_or_keeps_them_upright() {
    for rotate in [true, false] {
        let mut c = fixture();
        let layout = serde_json::from_value(
            json!({"kind":"circular","copies":4,"center":{"x":110,"y":155},"rotate_copies":rotate}),
        )
        .unwrap();
        let result = c.array_targets(&[T::Shape { id: 1 }], &layout).unwrap();
        assert_eq!(result.shape_ids.len(), 3);
        // The source centre (110, 105) is 50 mm above the centre; a quarter
        // turn clockwise puts the first copy 50 mm to its right.
        let expected = [(160., 155.), (110., 205.), (60., 155.)];
        for ((id, at), degrees) in result.shape_ids.iter().zip(expected).zip([90., 180., -90.]) {
            let (x, y) = centre(bounds(&c, T::Shape { id: *id }));
            assert!(near(x, at.0) && near(y, at.1), "{x},{y} {at:?}");
            let shape = c.document().shapes.iter().find(|s| s.id() == *id).unwrap();
            let turned = if rotate { degrees } else { 0. };
            assert!(near(shape.rotation_degrees(), turned), "{rotate} {degrees}");
        }
    }
}

#[test]
fn partial_arc_array_reaches_both_ends_and_refusals_change_nothing() {
    let mut c = fixture();
    let ellipse = T::Shape { id: 2 };
    let layout = serde_json::from_value(
        json!({"kind":"circular","copies":3,"end_degrees":180,"rotate_copies":false}),
    )
    .unwrap();
    let source = centre(bounds(&c, ellipse));
    let diagonal = 30f64.hypot(20.);
    let result = c.array_targets(&[ellipse], &layout).unwrap();
    // Default centre: one diagonal below. Items at 0°, 90° and 180°.
    let ends: Vec<_> = result
        .shape_ids
        .iter()
        .map(|id| centre(bounds(&c, T::Shape { id: *id })))
        .collect();
    assert!(near(ends[0].0, source.0 + diagonal) && near(ends[0].1, source.1 + diagonal));
    assert!(near(ends[1].0, source.0) && near(ends[1].1, source.1 + 2. * diagonal));
    let before = c.document().clone();
    for refused in [
        json!({"kind":"grid","columns":1,"rows":1,"x_spacing":1,"y_spacing":1}),
        json!({"kind":"grid","columns":30,"rows":30,"x_spacing":1,"y_spacing":1}),
        json!({"kind":"grid","columns":25,"rows":20,"x_spacing":1,"y_spacing":1}),
    ] {
        let layout = serde_json::from_value(refused).unwrap();
        assert!(c.array_targets(&[ellipse], &layout).is_err());
        assert_eq!(c.document(), &before);
    }
}

#[test]
fn cli_and_mcp_array_text_and_groups_through_the_shared_command() {
    let text = json!({"text":"AB","font":{"family":"Lato"},"font_size_pt":36});
    let steps = [
        json!({"action":"add_text","arguments":{"spec":text,"placement":{"center_x_mm":100,"baseline_y_mm":80}}}),
        json!({"action":"add_rectangle","arguments":{"x":200,"y":40,"width":20,"height":10}}),
        json!({"action":"add_rectangle","arguments":{"x":230,"y":40,"width":10,"height":10}}),
        json!({"action":"group_targets","arguments":{"targets":[shape(2),shape(3)]}}),
        json!({"action":"array_targets","arguments":{"targets":[shape(1)],"layout":{"kind":"grid","columns":2,"rows":2,"x_spacing":1,"y_spacing":1}}}),
        json!({"action":"array_targets","arguments":{"targets":[{"kind":"group","id":1}],"layout":{"kind":"circular","copies":8}}}),
    ];
    let mut messages = steps.to_vec();
    messages.extend([json!({"action":"undo"}), json!({"action":"document"})]);
    let r = invoke(env!("CARGO_BIN_EXE_lasercraft-cli"), &["stream"], &messages);
    assert!(r.iter().all(|r| r["ok"] == true), "{r:?}");
    assert_eq!(r[4]["result"]["shape_ids"].as_array().unwrap().len(), 3);
    assert_eq!(r[5]["result"]["group_ids"].as_array().unwrap().len(), 7);
    assert_eq!(
        r[5]["result"]["vector_state"]["selection_targets"]
            .as_array()
            .unwrap()
            .len(),
        8
    );
    // Undo removes only the circular array: the text and its three copies stay.
    assert_eq!(
        r[7]["result"]["document"]["shapes"]
            .as_array()
            .unwrap()
            .len(),
        6
    );

    let mut messages = vec![
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"array-test","version":"1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
    ];
    for (id, step) in (3..).zip(steps) {
        messages.push(json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":step["action"],"arguments":step["arguments"]}}));
    }
    let r = invoke(env!("CARGO_BIN_EXE_lasercraft-mcp"), &[], &messages);
    let tools = r[1]["result"]["tools"].as_array().unwrap();
    let schema =
        tools.iter().find(|t| t["name"] == "array_targets").unwrap()["inputSchema"].to_string();
    for word in ["center_to_center", "rotate_copies", "circular"] {
        assert!(schema.contains(word), "{word}: {schema}");
    }
    for reply in &r[2..] {
        assert_eq!(reply["result"]["isError"], false, "{reply:?}");
    }
    assert_eq!(
        r[7]["result"]["structuredContent"]["group_ids"]
            .as_array()
            .unwrap()
            .len(),
        7
    );
}
