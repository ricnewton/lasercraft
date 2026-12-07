//! Hide, Lock, Select same and Delete duplicates through the CLI and MCP adapters.
use crate::support::adapters::invoke;
use lasercraft::Controller;
use serde_json::{Value, json};

/// Two ellipses at one place, a third elsewhere and a rectangle.
fn shapes() -> Value {
    let mut c = Controller::new();
    for x in [20., 20., 60.] {
        c.add_ellipse(x, 20., 10., 10.).unwrap();
    }
    c.add_rectangle(80., 10., 10., 10.).unwrap();
    serde_json::to_value(c.document()).unwrap()
}
fn shape(id: u64) -> Value {
    json!({"kind":"shape","id":id})
}

#[test]
fn cli_stream_hides_locks_selects_same_and_deletes_duplicates() {
    let replies = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["stream"],
        &[
            json!({"action":"load_json","arguments":{"document":shapes()}}),
            json!({"action":"set_object_state","arguments":{"targets":[shape(3)],"hidden":true}}),
            json!({"action":"set_object_state","arguments":{"targets":[shape(4)],"locked":true}}),
            json!({"action":"translate_targets","arguments":{"targets":[shape(4)],"delta_x":1,"delta_y":0}}),
            json!({"action":"select_same","arguments":{"targets":[shape(1)],"property":"kind"}}),
            json!({"action":"delete_duplicates"}),
            json!({"action":"undo"}),
            json!({"action":"document"}),
        ],
    );
    for (index, reply) in replies.iter().enumerate() {
        assert_eq!(reply["ok"], index != 3, "{index}: {reply}");
    }
    assert_eq!(
        replies[2]["result"]["document"]["locked_shape_ids"],
        json!([4])
    );
    assert_eq!(
        replies[4]["result"]["vector_state"]["selection_targets"],
        json!([shape(1), shape(2)]),
        "the hidden ellipse is left out"
    );
    assert_eq!(replies[5]["result"]["removed"], json!([2]));
    let document = &replies[7]["result"]["document"];
    assert_eq!(document["shapes"].as_array().unwrap().len(), 4);
    assert_eq!(document["hidden_shape_ids"], json!([3]));
}

#[test]
fn mcp_lists_and_runs_object_state_tools() {
    let r = invoke(
        env!("CARGO_BIN_EXE_lasercraft-mcp"),
        &[],
        &[
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"objects-test","version":"1"}}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"load_json","arguments":{"document":shapes()}}}),
            json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"select_same","arguments":{"targets":[shape(4)],"property":"settings"}}}),
            json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"delete_duplicates","arguments":{}}}),
        ],
    );
    let names: Vec<_> = r[1]["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    for name in ["set_object_state", "select_same", "delete_duplicates"] {
        assert!(names.contains(&name), "{name}");
    }
    assert_eq!(
        r[3]["result"]["structuredContent"]["vector_state"]["selection_targets"],
        json!([shape(1), shape(2), shape(3), shape(4)]),
        "{r:?}"
    );
    assert_eq!(r[4]["result"]["structuredContent"]["removed"], json!([2]));
}

#[test]
fn cli_stream_makes_and_releases_a_compound_path() {
    let mut c = Controller::new();
    c.add_rectangle(10., 10., 40., 40.).unwrap();
    c.add_ellipse(20., 20., 10., 10.).unwrap();
    let document = serde_json::to_value(c.document()).unwrap();
    let replies = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["stream"],
        &[
            json!({"action":"load_json","arguments":{"document":document}}),
            json!({"action":"make_compound","arguments":{"targets":[shape(1),shape(2)]}}),
            json!({"action":"release_compound","arguments":{"targets":[shape(1)]}}),
        ],
    );
    assert!(replies.iter().all(|r| r["ok"] == true), "{replies:?}");
    assert_eq!(replies[1]["result"]["id"], 1);
    let shapes = replies[1]["result"]["document"]["shapes"]
        .as_array()
        .unwrap();
    assert_eq!(shapes.len(), 1);
    assert_eq!(
        shapes[0]["outline"]["contours"].as_array().unwrap().len(),
        2
    );
    assert_eq!(replies[2]["result"]["ids"], json!([2, 3]));
}
