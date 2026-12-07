#![cfg(unix)]
//! The quick automation path from issue #238: schemas and examples, every
//! argument problem at once, and live defaults for omitted guards, through
//! the real CLI and MCP binaries.
use crate::support::adapters::invoke;
use lasercraft::session::{SessionMetadata, SessionOwner, SessionServer};
use serde_json::{Value, json};
use std::process::Command;

const CLI: &str = env!("CARGO_BIN_EXE_lasercraft-cli");
const MCP: &str = env!("CARGO_BIN_EXE_lasercraft-mcp");

fn cli(args: &[&str]) -> Value {
    let output = Command::new(CLI).args(args).output().unwrap();
    let reply: Value = serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|_| panic!("{args:?}: {}", String::from_utf8_lossy(&output.stderr)));
    assert_eq!(output.status.success(), reply["ok"] == true, "{reply}");
    reply
}

/// One attached CLI edit guarded by the document state of the last reply.
fn cli_edit(socket: &str, session: &SessionMetadata, command: &[&str]) -> Value {
    let revision = session.revision.to_string();
    let mut args = vec![
        "--socket",
        socket,
        "--expected-document-id",
        &session.document_id,
        "--expected-revision",
        &revision,
    ];
    args.extend(command);
    cli(&args)
}

fn mcp(args: &[&str], method: &str, params: Value) -> Value {
    let replies = invoke(
        MCP,
        args,
        &[
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"quick-start","version":"1"}}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":2,"method":method,"params":params}),
        ],
    );
    assert_eq!(replies.len(), 2, "{replies:?}");
    replies[1]["result"].clone()
}

/// One attached MCP tool call guarded by the document state of the last reply.
fn mcp_edit(socket: &str, session: &SessionMetadata, name: &str, mut arguments: Value) -> Value {
    arguments["expected_document_id"] = json!(session.document_id);
    arguments["expected_revision"] = json!(session.revision);
    let result = mcp(
        &["--socket", socket],
        "tools/call",
        json!({"name":name,"arguments":arguments}),
    );
    let mut content = result["structuredContent"].clone();
    content["ok"] = json!(result["isError"] == false);
    content
}

fn session(reply: &Value) -> SessionMetadata {
    serde_json::from_value(reply["session"].clone()).unwrap()
}

fn selection() -> Value {
    json!({"accessory_policy":"source_recommended","material":{"kind":"unknown_without_detail"},"placement":{"kind":"document_coordinates"}})
}

#[test]
fn schema_and_actions_publish_a_valid_example_for_every_action() {
    let schema = cli(&["api", "schema", "prepare_ordinary_process"])["result"].clone();
    assert_eq!(schema["attached_only"], true);
    assert_eq!(schema["document_guards"], true);
    assert_eq!(
        schema["live_guards"],
        json!([
            "expected_selection_revision",
            "expected_preparation_revision"
        ])
    );
    assert_eq!(
        schema["schema"],
        lasercraft::command::spec("prepare_ordinary_process")
            .unwrap()
            .arguments
    );
    assert!(schema["example"]["expected_preparation_revision"].is_u64());
    let actions = cli(&["api", "actions"])["result"].clone();
    for (group, attached) in [("document", false), ("attached", true)] {
        let examples = actions[group].as_object().unwrap();
        assert_eq!(examples.len(), lasercraft::command::names(attached).len());
        for (name, example) in examples {
            lasercraft::command::Command::parse(name, example.clone()).unwrap();
        }
    }
    let unknown = Command::new(CLI)
        .args(["api", "schema", "no_such_action"])
        .output()
        .unwrap();
    assert_eq!(unknown.status.code(), Some(2));
}

#[test]
fn wrong_arguments_list_every_problem_in_cli_and_mcp() {
    let bad = json!({"targets":[{"kind":"shape"}],"operation":"melt","extra":1});
    let cli_error = cli(&[
        "api",
        "call",
        "set_targets_vector_operation",
        &bad.to_string(),
    ]);
    let mcp_error = mcp(
        &[],
        "tools/call",
        json!({"name":"set_targets_vector_operation","arguments":bad}),
    );
    assert_eq!(mcp_error["isError"], true);
    let mcp_error = &mcp_error["structuredContent"];
    assert_eq!(cli_error["code"], "invalid_arguments");
    assert_eq!(mcp_error["code"], "invalid_arguments");
    assert_eq!(cli_error["error"], mcp_error["message"]);
    let message = cli_error["error"].as_str().unwrap();
    for part in [
        "missing `targets[0].id`",
        "missing `expected_selection_epoch`",
        "`operation` must be one of \"score\", \"fill\", \"cut\"",
        "unknown `extra`",
        r#"Example: {"targets":[{"kind":"shape","id":1}],"operation":"score","expected_selection_epoch":1}"#,
        "lasercraft-cli api schema set_targets_vector_operation",
    ] {
        assert!(message.contains(part), "{part}: {message}");
    }
}

#[test]
fn attached_mcp_lists_live_guards_as_optional_and_standalone_keeps_them_required() {
    let owner = SessionOwner::new().unwrap();
    let server = SessionServer::start(owner.client(), None).unwrap();
    let socket = server.socket_path().to_str().unwrap();
    let tool = |args: &[&str], name: &str| {
        mcp(args, "tools/list", json!({}))["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|tool| tool["name"] == name)
            .unwrap()["inputSchema"]
            .clone()
    };
    let standalone = tool(&[], "set_targets_vector_operation");
    assert!(
        standalone["required"]
            .as_array()
            .unwrap()
            .contains(&json!("expected_selection_epoch"))
    );
    let attached = tool(&["--socket", socket], "set_targets_vector_operation");
    let required = attached["required"].as_array().unwrap();
    assert!(!required.contains(&json!("expected_selection_epoch")));
    assert!(required.contains(&json!("expected_revision")));
    assert!(
        attached["properties"]["expected_selection_epoch"]["description"]
            .as_str()
            .unwrap()
            .contains("current value")
    );
    let prepare = tool(&["--socket", socket], "prepare_ordinary_process");
    assert_eq!(
        prepare["required"],
        json!(["expected_document_id", "expected_revision"])
    );
}

/// The `process --help` recipe, through both adapters, with every live guard
/// omitted: add, Cut, context, Distance and prepare succeed; Begin is still
/// refused without a qualified connection, and explicit stale guards refuse.
#[test]
fn cut_one_shape_recipe_runs_with_defaulted_live_guards() {
    let help = Command::new(CLI)
        .args(["process", "--help"])
        .output()
        .unwrap();
    let help = String::from_utf8(help.stdout).unwrap();
    for step in [
        "object add rectangle",
        "process set-vector-operation",
        "process set-context",
        "process set-distance",
        "process prepare",
        "process upload",
        "press Start on the machine",
    ] {
        assert!(help.contains(step), "{step}: {help}");
    }
    for use_mcp in [false, true] {
        let owner = SessionOwner::new().unwrap();
        let handle = owner.client();
        let server = SessionServer::start(handle.clone(), None).unwrap();
        let socket = server.socket_path().to_str().unwrap();
        let edit = |session: &SessionMetadata, cli_args: &[&str], tool: &str, arguments: Value| {
            if use_mcp {
                mcp_edit(socket, session, tool, arguments)
            } else {
                let raw = arguments.to_string();
                let mut args = cli_args.to_vec();
                if arguments != json!({}) {
                    args.push(&raw);
                }
                cli_edit(socket, session, &args)
            }
        };
        let ok = |reply: &Value| assert_eq!(reply["ok"], true, "mcp={use_mcp} {reply}");
        let mut state = handle.metadata();
        let added = if use_mcp {
            edit(
                &state,
                &[],
                "create_rectangle",
                json!({"x":10,"y":10,"width":20,"height":20}),
            )
        } else {
            cli_edit(
                socket,
                &state,
                &[
                    "object",
                    "add",
                    "rectangle",
                    "--x",
                    "10",
                    "--y",
                    "10",
                    "--width",
                    "20",
                    "--height",
                    "20",
                ],
            )
        };
        ok(&added);
        state = session(&added);
        let id = added["result"]["id"].as_u64().unwrap();
        let targets = json!([{"kind":"shape","id":id}]);
        let stale = edit(
            &state,
            &["process", "set-vector-operation"],
            "set_targets_vector_operation",
            json!({"targets":targets,"operation":"cut","expected_selection_epoch":999}),
        );
        assert_eq!(stale["ok"], false, "{stale}");
        assert_eq!(handle.metadata().revision, state.revision);
        let cut = edit(
            &state,
            &["process", "set-vector-operation"],
            "set_targets_vector_operation",
            json!({"targets":targets,"operation":"cut"}),
        );
        ok(&cut);
        state = session(&cut);
        let context = edit(
            &state,
            &["process", "set-context"],
            "set_ordinary_process_context",
            json!({"selection":selection()}),
        );
        ok(&context);
        state = session(&context);
        let distance = edit(
            &state,
            &["process", "set-distance"],
            "set_preparation_distance",
            json!({"value_mm":10.0}),
        );
        ok(&distance);
        state = session(&distance);
        let prepared = edit(
            &state,
            &["process", "prepare"],
            "prepare_ordinary_process",
            json!({}),
        );
        ok(&prepared);
        state = session(&prepared);
        let candidate = prepared["result"]["candidate"]["candidate_id"]
            .as_str()
            .unwrap();
        let upload = edit(
            &state,
            &["process", "upload"],
            "begin_upload",
            json!({"candidate_id":candidate,"completion_policy":"configure"}),
        );
        assert_eq!(upload["ok"], false, "{upload}");
        assert_eq!(upload["code"], "upload_not_qualified", "{upload}");
        assert!(handle.upload_status().is_none());
    }
}
