//! Actual standalone adapters admit current signed documents without migrating fragments.
use lasercraft::{
    Controller,
    curves::CurveTransform,
    model::{DOCUMENT_VERSION, Shape},
};
use serde_json::{Value, json};

fn reflected_document() -> Value {
    let mut c = Controller::new();
    c.import_svg_design(br#"<svg xmlns="http://www.w3.org/2000/svg" width="300mm" height="300mm" viewBox="0 0 300 300"><path fill="none" stroke="black" d="M10 10 C12 5 17 20 20 10 Z"/></svg>"#).unwrap();
    let mut document = c.document().clone();
    document.name = Some("Mirrored curve".into());
    let Shape::CurvePath { transform, .. } = &mut document.shapes[0] else {
        panic!("curve fixture")
    };
    *transform = CurveTransform::from_affine(
        kurbo::Affine::new([-1., 0., 0., 1., 300., 0.]) * transform.affine(),
    )
    .unwrap();
    document.validate().unwrap();
    serde_json::to_value(document).unwrap()
}
use crate::support::adapters::invoke;
#[test]
fn standalone_cli_load_and_document_preserve_signed_current_payload() {
    let expected = reflected_document();
    let replies = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["stream"],
        &[
            json!({"action":"load_json","arguments":{"document":expected}}),
            json!({"action":"document"}),
        ],
    );
    assert_eq!(replies.len(), 2);
    assert_eq!(replies[0]["ok"], true, "{}", replies[0]);
    assert_eq!(replies[1]["result"]["document"], expected);
}
#[test]
fn standalone_mcp_declares_and_loads_signed_current_payload() {
    let expected = reflected_document();
    let replies = invoke(
        env!("CARGO_BIN_EXE_lasercraft-mcp"),
        &[],
        &[
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"signed-document-test","version":"1"}}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"load_json","arguments":{"document":expected}}}),
            json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"document","arguments":{}}}),
        ],
    );
    assert_eq!(replies.len(), 4);
    let tools = replies[1]["result"]["tools"].as_array().unwrap();
    let load = tools
        .iter()
        .find(|tool| tool["name"] == "load_json")
        .unwrap();
    let current = &load["inputSchema"]["properties"]["document"];
    assert_eq!(current["properties"]["version"]["const"], DOCUMENT_VERSION);
    assert_eq!(current["properties"]["name"]["type"], "string");
    let shapes = current["properties"]["shapes"]["items"]["oneOf"]
        .as_array()
        .unwrap();
    let curve = shapes
        .iter()
        .find(|shape| shape["properties"]["kind"]["const"] == "curve_path")
        .unwrap();
    assert!(
        curve["properties"]["transform"]["properties"]["scale_x"]
            .get("exclusiveMinimum")
            .is_none()
    );
    assert_eq!(
        curve["properties"]["transform"]["properties"]["skew_x"]["type"],
        "number"
    );
    assert_eq!(curve["properties"]["closed"]["type"], "boolean");
    assert_eq!(replies[2]["result"]["isError"], false, "{}", replies[2]);
    assert_eq!(
        replies[3]["result"]["structuredContent"]["document"],
        expected
    );
}

fn framed_line_path_document() -> Value {
    let mut c = Controller::new();
    c.create_line(
        lasercraft::model::Point { x: 10., y: 20. },
        lasercraft::model::Point { x: -4., y: 3. },
        0,
    )
    .unwrap();
    c.add_path(vec![
        lasercraft::model::Point { x: 10., y: 20. },
        lasercraft::model::Point { x: 6., y: 23. },
        lasercraft::model::Point { x: 12., y: 25. },
    ])
    .unwrap();
    let mut doc = c.document().clone();
    for shape in &mut doc.shapes {
        match shape {
            Shape::Line { transform, .. } | Shape::Path { transform, .. } => {
                *transform = CurveTransform {
                    scale_x: -1.,
                    scale_y: 2.,
                    skew_x: 0.5,
                    translate_x: 60.,
                    translate_y: 30.,
                    ..Default::default()
                }
            }
            _ => unreachable!(),
        }
    }
    doc.validate().unwrap();
    serde_json::to_value(doc).unwrap()
}
#[test]
fn standalone_cli_roundtrips_retained_line_path_frames() {
    let expected = framed_line_path_document();
    let replies = invoke(
        env!("CARGO_BIN_EXE_lasercraft-cli"),
        &["stream"],
        &[
            json!({"action":"load_json","arguments":{"document":expected}}),
            json!({"action":"document"}),
        ],
    );
    assert_eq!(replies[0]["ok"], true, "{}", replies[0]);
    assert_eq!(replies[1]["result"]["document"], expected);
}
#[test]
fn standalone_mcp_admits_current_line_path_frames_and_refuses_legacy_null_unknown() {
    let expected = framed_line_path_document();
    let mut unknown = expected.clone();
    unknown["shapes"][0]["transform"]["extra"] = json!(true);
    let mut null = expected.clone();
    null["shapes"][1]["transform"] = Value::Null;
    let mut legacy = expected.clone();
    legacy["version"] = json!(19);
    let mut requests = vec![
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"line-path-frame-test","version":"1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
    ];
    for (index, document) in [expected.clone(), unknown, null, legacy]
        .into_iter()
        .enumerate()
    {
        requests.push(json!({"jsonrpc":"2.0","id":index+2,"method":"tools/call","params":{"name":"load_json","arguments":{"document":document}}}));
    }
    requests.push(json!({"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"document","arguments":{}}}));
    let replies = invoke(env!("CARGO_BIN_EXE_lasercraft-mcp"), &[], &requests);
    assert_eq!(replies[1]["result"]["isError"], false, "{}", replies[1]);
    for reply in &replies[2..5] {
        assert_eq!(reply["result"]["isError"], true, "{reply}");
    }
    assert_eq!(
        replies[5]["result"]["structuredContent"]["document"],
        expected
    );
}
