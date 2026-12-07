//! The pen and node editor through the CLI and MCP adapters on the shared engine.
use crate::support::adapters::invoke;
use serde_json::json;

#[test]
fn cli_draws_a_bezier_with_the_pen_then_edits_its_nodes_one_undo_step_each() {
    let replies = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["stream"],
        &[
            json!({"action":"vector_begin"}),
            json!({"action":"vector_add_point","arguments":{"point":{"x":10,"y":10}}}),
            json!({"action":"vector_add_point","arguments":{"point":{"x":30,"y":10},"handle":{"x":30,"y":20}}}),
            json!({"action":"vector_add_point","arguments":{"point":{"x":30,"y":40}}}),
            // Clicking the first node closes the path and finishes it.
            json!({"action":"vector_add_point","arguments":{"point":{"x":10,"y":10}}}),
            json!({"action":"path_nodes","arguments":{"id":1}}),
            json!({"action":"edit_path","arguments":{"id":1,"edit":{"edit":"insert_node","contour":0,"segment":2,"t":0.5}}}),
            json!({"action":"edit_path","arguments":{"id":1,"edit":{"edit":"move_nodes","nodes":[{"contour":0,"node":3}],"dx":-5,"dy":0}}}),
            json!({"action":"edit_path","arguments":{"id":1,"edit":{"edit":"delete_nodes","nodes":[{"contour":0,"node":3}]}}}),
            json!({"action":"undo"}),
            json!({"action":"path_nodes","arguments":{"id":1}}),
            json!({"action":"edit_path","arguments":{"id":1,"edit":{"edit":"set_node_type","nodes":[{"contour":0,"node":0}],"kind":"symmetric"}}}),
            json!({"action":"edit_path","arguments":{"id":1,"edit":{"edit":"break_node","node":{"contour":0,"node":0}}}}),
            json!({"action":"edit_path","arguments":{"id":1,"edit":{"edit":"join_nodes","a":{"contour":0,"node":0},"b":{"contour":0,"node":4}}}}),
            json!({"action":"edit_path","arguments":{"id":1,"edit":{"edit":"simplify","tolerance_mm":0.1}}}),
        ],
    );
    assert!(replies.iter().all(|r| r["ok"] == true), "{replies:#?}");
    let nodes = &replies[5]["result"]["nodes"][0];
    assert_eq!(nodes["closed"], true);
    assert_eq!(nodes["nodes"].as_array().unwrap().len(), 3);
    assert_eq!(nodes["nodes"][1]["handle_out"], json!({"x":30.0,"y":20.0}));
    assert_eq!(nodes["nodes"][1]["handle_in"], json!({"x":30.0,"y":0.0}));
    assert_eq!(
        replies[6]["result"]["nodes"][0]["nodes"]
            .as_array()
            .unwrap()
            .len(),
        4
    );
    assert_eq!(
        replies[7]["result"]["nodes"][0]["nodes"][3]["point"],
        json!({"x":15.0,"y":25.0})
    );
    assert_eq!(
        replies[8]["result"]["nodes"][0]["nodes"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    // Undo takes back the delete alone.
    assert_eq!(
        replies[10]["result"]["nodes"][0]["nodes"][3]["point"],
        json!({"x":15.0,"y":25.0})
    );
    assert_eq!(replies[12]["result"]["nodes"][0]["closed"], false);
    assert_eq!(replies[13]["result"]["nodes"][0]["closed"], true);
}

#[test]
fn a_rectangle_becomes_a_path_on_its_first_node_edit_over_mcp() {
    let r = invoke(
        env!("CARGO_BIN_EXE_lasercraft-mcp"),
        &[],
        &[
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"node-test","version":"1"}}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"add_rectangle","arguments":{"x":10,"y":10,"width":20,"height":10}}}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"path_nodes","arguments":{"id":1}}}),
            json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"edit_path","arguments":{"id":1,"edit":{"edit":"move_nodes","nodes":[{"contour":0,"node":2}],"dx":0,"dy":5}}}}),
            json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"document"}}),
            json!({"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"edit_path","arguments":{"id":1,"edit":{"edit":"delete_nodes","nodes":[{"contour":3,"node":0}]}}}}),
        ],
    );
    let result = |i: usize| &r[i]["result"]["structuredContent"];
    assert_eq!(r[1]["result"]["isError"], false, "{r:#?}");
    assert_eq!(result(2)["nodes"][0]["nodes"].as_array().unwrap().len(), 4);
    assert_eq!(result(3)["changed"], true, "{r:#?}");
    assert_eq!(result(4)["document"]["shapes"][0]["kind"], "outline");
    assert_eq!(r[5]["result"]["isError"], true);
}
