//! Combine and offset through the CLI and MCP adapters on the shared engine.
use crate::support::adapters::invoke;
use lasercraft::Controller;
use serde_json::{Value, json};

/// Studio's two overlapping 50.831 mm squares.
fn squares() -> Value {
    let mut c = Controller::new();
    c.add_rectangle(63.93, 81.55, 50.831, 50.831).unwrap();
    c.add_rectangle(91.04, 108.66, 50.831, 50.831).unwrap();
    serde_json::to_value(c.document()).unwrap()
}
fn both() -> Value {
    json!([{"kind":"shape","id":1},{"kind":"shape","id":2}])
}

#[test]
fn cli_stream_combines_two_squares_and_undoes_in_one_step() {
    let replies = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["stream"],
        &[
            json!({"action":"load_json","arguments":{"document":squares()}}),
            json!({"action":"combine_targets","arguments":{"targets":both(),"operation":"subtract"}}),
            json!({"action":"undo"}),
            json!({"action":"document"}),
        ],
    );
    assert!(replies.iter().all(|r| r["ok"] == true), "{replies:?}");
    let result = &replies[1]["result"];
    assert_eq!(result["ids"], json!([1]));
    let shapes = result["document"]["shapes"].as_array().unwrap();
    assert_eq!(shapes.len(), 1);
    assert_eq!(shapes[0]["kind"], "outline");
    assert_eq!(
        shapes[0]["outline"]["contours"][0]["segments"]
            .as_array()
            .unwrap()
            .len(),
        6,
        "an L shape"
    );
    assert_eq!(replies[3]["result"]["document"], squares());
}

#[test]
fn mcp_lists_combine_operations_and_runs_combine_and_offset() {
    let r = invoke(
        env!("CARGO_BIN_EXE_lasercraft-mcp"),
        &[],
        &[
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"combine-test","version":"1"}}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"load_json","arguments":{"document":squares()}}}),
            json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"combine_targets","arguments":{"targets":both(),"operation":"intersect"}}}),
            json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"offset_targets","arguments":{"targets":[{"kind":"shape","id":1}],"settings":{"inner":true,"corner":"bevel"}}}}),
            json!({"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"trim_at","arguments":{"x":100,"y":108.66}}}),
        ],
    );
    let tool = r[1]["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "combine_targets")
        .unwrap();
    let schema = tool["inputSchema"].to_string();
    for op in [
        "union",
        "subtract",
        "intersect",
        "exclude",
        "remove_overlap",
    ] {
        assert!(schema.contains(op), "{schema}");
    }
    assert_eq!(r[3]["result"]["isError"], false, "{r:?}");
    assert_eq!(r[3]["result"]["structuredContent"]["ids"], json!([1]));
    assert_eq!(
        r[4]["result"]["structuredContent"]["ids"],
        json!([2, 3]),
        "{r:?}"
    );
    assert_eq!(r[5]["result"]["isError"], false, "{r:?}");
    assert!(r[1]["result"]["tools"].to_string().contains("trim_at"));
}

#[test]
fn text_offsets_follow_its_letters_and_can_leave_counters_out() {
    use lasercraft::{
        composition::SelectionTarget,
        model::Shape,
        path_ops::OffsetSettings,
        text::{FontRegistry, TextPlacement, TextSpec},
    };
    let mut c = Controller::new();
    let spec = TextSpec::new("O", FontRegistry::standard().list()[0].clone(), 72.);
    let id = c
        .add_text(
            spec,
            TextPlacement::Centered {
                center_x_mm: 100.,
                baseline_y_mm: 100.,
            },
        )
        .unwrap();
    let text = [SelectionTarget::Shape { id }];
    let contours = |c: &Controller, id: u64| match c.document().shapes.iter().find(|s| s.id() == id)
    {
        Some(Shape::Outline { outline, .. }) => outline.contours.len(),
        other => panic!("{other:?}"),
    };
    let all = c.offset_targets(&text, OffsetSettings::default()).unwrap();
    assert_eq!(contours(&c, all[0]), 2, "the O and its counter");
    let outer = OffsetSettings {
        outer_only: true,
        ..OffsetSettings::default()
    };
    let only = c.offset_targets(&text, outer).unwrap();
    assert_eq!(contours(&c, only[0]), 1);
    assert!(
        matches!(c.document().shapes[0], Shape::Text { .. }),
        "the text stays"
    );
}

#[test]
fn cli_stream_offsets_with_studio_defaults() {
    let replies = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["stream"],
        &[
            json!({"action":"load_json","arguments":{"document":squares()}}),
            json!({"action":"offset_targets","arguments":{"targets":[{"kind":"shape","id":1}]}}),
            json!({"action":"offset_targets","arguments":{"targets":[{"kind":"shape","id":1}],"settings":{"distance_mm":30}}}),
        ],
    );
    assert_eq!(replies[1]["ok"], true, "{replies:?}");
    assert_eq!(replies[1]["result"]["ids"], json!([3]));
    let shapes = replies[1]["result"]["document"]["shapes"]
        .as_array()
        .unwrap();
    assert_eq!(shapes.len(), 3, "the squares stay");
    assert_eq!(replies[2]["ok"], false, "beyond 25.4 mm");
}

#[test]
fn cli_stream_trims_a_square_where_a_line_crosses_it_and_undoes_in_one_step() {
    let mut c = Controller::new();
    c.add_rectangle(10., 10., 20., 20.).unwrap();
    c.add_path(vec![
        lasercraft::model::Point { x: 0., y: 20. },
        lasercraft::model::Point { x: 40., y: 20. },
    ])
    .unwrap();
    let document = serde_json::to_value(c.document()).unwrap();
    let replies = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["stream"],
        &[
            json!({"action":"load_json","arguments":{"document":document}}),
            json!({"action":"trim_at","arguments":{"x":20,"y":10.3}}),
            json!({"action":"trim_at","arguments":{"target":2,"x":20,"y":20}}),
            json!({"action":"trim_at","arguments":{"x":100,"y":100}}),
            json!({"action":"undo"}),
            json!({"action":"undo"}),
            json!({"action":"document"}),
        ],
    );
    for (index, reply) in replies.iter().enumerate() {
        assert_eq!(reply["ok"], index != 3, "{index}: {reply}");
    }
    assert_eq!(replies[1]["result"]["id"], 1);
    let shapes = replies[2]["result"]["document"]["shapes"]
        .as_array()
        .unwrap();
    assert_eq!(shapes[0]["kind"], "outline", "the square is an open path");
    assert_eq!(shapes[0]["outline"]["contours"][0]["closed"], false);
    assert_eq!(
        shapes[1]["outline"]["contours"].as_array().unwrap().len(),
        2,
        "the line keeps its two ends"
    );
    assert_eq!(replies[6]["result"]["document"], document);
}
