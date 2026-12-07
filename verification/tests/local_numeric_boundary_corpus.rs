//! Unexecuted local-Qwen numeric data corpus, independently source-reviewed.
//! Symbolic target placeholders are fixture bindings, not inputs under test.
use lasercraft::{
    composition::SelectionTarget as T,
    device::DeviceOwner,
    model::{Document, Shape},
    session::{LiveRequest, NetworkServices, SessionDependencies, SessionHandle, SessionOwner},
    text::FontRegistry,
};
use serde_json::{Value, json};
use std::panic::{AssertUnwindSafe, catch_unwind};

struct Case {
    name: &'static str,
    raw: &'static str,
    accepted: bool,
    changed: bool,
    code: Option<&'static str>,
    bounds: [f64; 4],
}
// These numeric fields, outcomes and bounds are the six retained local model
// cases, not outputs computed by the production transform implementation.
const CASES: [Case; 6] = [
    Case {
        name: "x50",
        raw: r#"{"targets":[{"id":"rect1"}],"axis":"x","value":50.0}"#,
        accepted: true,
        changed: true,
        code: None,
        bounds: [50., 20., 30., 40.],
    },
    Case {
        name: "y10",
        raw: r#"{"targets":[{"id":"rect1"}],"axis":"y","value":10.0}"#,
        accepted: true,
        changed: true,
        code: None,
        bounds: [10., 10., 30., 40.],
    },
    Case {
        name: "negative",
        raw: r#"{"targets":[{"id":"rect1"}],"axis":"x","value":-50.0}"#,
        accepted: false,
        changed: false,
        code: Some("validation_error"),
        bounds: [10., 20., 30., 40.],
    },
    Case {
        name: "outside",
        raw: r#"{"targets":[{"id":"rect1"}],"axis":"y","value":301.0}"#,
        accepted: false,
        changed: false,
        code: Some("validation_error"),
        bounds: [10., 20., 30., 40.],
    },
    Case {
        name: "noop",
        raw: r#"{"targets":[{"id":"rect1"}],"axis":"x","value":10.0}"#,
        accepted: true,
        changed: false,
        code: None,
        bounds: [10., 20., 30., 40.],
    },
    Case {
        name: "unknown",
        raw: r#"{"targets":[{"id":"rect1"}],"axis":"x","value":100.0,"unknown_field":42}"#,
        accepted: false,
        changed: false,
        code: Some("invalid_arguments"),
        bounds: [10., 20., 30., 40.],
    },
];
fn owner() -> SessionOwner {
    SessionOwner::new_with_dependencies(SessionDependencies {
        device: DeviceOwner::new(None),
        fonts: FontRegistry::bundled(),
        network_services: NetworkServices::Disabled,
    })
    .unwrap()
}
fn request(h: &SessionHandle, mut args: Value, id: u64) -> LiveRequest {
    let (_, v, m) = h.editor_snapshot();
    args["targets"] = json!([T::Shape { id }]);
    args["expected_selection_epoch"] = json!(v.selection_epoch);
    LiveRequest {
        action: "set_targets_position".into(),
        arguments: args,
        expected_document_id: Some(m.document_id),
        expected_revision: Some(m.revision),
        discard_document_id: None,
    }
}
fn query(h: &SessionHandle, id: u64) -> [f64; 4] {
    let r = h.action("target_bounds", json!({"target":T::Shape{id}}), false);
    assert!(r.ok, "{r:?}");
    let r = r.result.unwrap();
    [
        r["x"].as_f64().unwrap(),
        r["y"].as_f64().unwrap(),
        r["width"].as_f64().unwrap(),
        r["height"].as_f64().unwrap(),
    ]
}
fn expected_document(before: &Document, id: u64, bounds: [f64; 4]) -> Document {
    let mut expected = before.clone();
    match expected.shapes.iter_mut().find(|s| s.id() == id).unwrap() {
        Shape::Rectangle {
            x,
            y,
            width,
            height,
            ..
        } => {
            [*x, *y, *width, *height] = bounds;
        }
        _ => panic!("public fixture must remain Rectangle"),
    }
    expected
}
fn assert_bounds(actual: [f64; 4], expected: [f64; 4]) {
    assert_eq!(actual, expected);
}

#[test]
fn local_numeric_inputs_preserve_history_queries_and_same_route_correction() {
    for case in CASES {
        let owner = owner();
        let h = owner.client();
        let id = h.add_rectangle(10., 20., 30., 40.).unwrap();
        h.add_rectangle(100., 100., 5., 6.).unwrap();
        h.add_rectangle(150., 150., 2., 2.).unwrap();
        let original_redo = h.document();
        assert!(h.undo());
        assert!(
            h.action(
                "select_targets",
                json!({"targets":[T::Shape{id}],"change":"replace"}),
                false
            )
            .ok
        );
        let before = h.editor_snapshot();
        assert!(before.2.can_redo);
        assert_bounds(query(&h, id), [10., 20., 30., 40.]);
        assert_eq!(h.editor_snapshot(), before);
        let mut args: Value = serde_json::from_str(case.raw).unwrap();
        // The prompt declared valid targets/epoch as harness-provided. Reject an
        // unexpected scaffold rather than silently ignore additional model fields.
        assert_eq!(
            args.as_object_mut().unwrap().remove("targets"),
            Some(json!([{"id":"rect1"}]))
        );
        let r = h.try_document_request(request(&h, args, id)).unwrap();
        assert_eq!(r.ok, case.accepted, "{}: {r:?}", case.name);
        assert_eq!(r.code.as_deref(), case.code, "{}", case.name);
        let expected = expected_document(&before.0, id, case.bounds);
        assert_eq!(h.document(), expected, "{}", case.name);
        let after = h.editor_snapshot();
        assert_bounds(query(&h, id), case.bounds);
        assert_eq!(h.editor_snapshot(), after);
        if case.accepted {
            assert_eq!(r.result.unwrap()["changed"], case.changed);
        }
        if !case.changed {
            assert_eq!(
                after, before,
                "refusal/noop must preserve entire immediate state"
            );
            assert!(h.redo());
            assert_eq!(h.document(), original_redo);
            assert!(h.undo());
            assert_eq!(h.document(), before.0);
        } else {
            assert_eq!(after.1, before.1);
            assert_eq!(after.2.revision, before.2.revision + 1);
            assert!(h.undo());
            assert_eq!(h.document(), before.0);
            assert!(h.redo());
            assert_eq!(h.document(), expected);
        }
        assert!(
            h.action(
                "select_targets",
                json!({"targets":[T::Shape{id}],"change":"replace"}),
                false
            )
            .ok
        );
        // Real same-route correction with current source/selection, retaining
        // the authored current y. No malformed-input shortcut is an oracle test.
        let r = h
            .try_document_request(request(&h, json!({"axis":"x","value":60.}), id))
            .unwrap();
        assert!(r.ok, "{}: {r:?}", case.name);
        let corrected = [60., case.bounds[1], 30., 40.];
        assert_bounds(query(&h, id), corrected);
        assert_eq!(h.document(), expected_document(&before.0, id, corrected));
        // Locally implemented comparator negative: expected x61 is a valid
        // rectangle on the canvas, but wrong for the actual successful x60 read.
        let wrong = [61., corrected[1], 30., 40.];
        expected_document(&before.0, id, wrong).validate().unwrap();
        assert!(catch_unwind(AssertUnwindSafe(|| assert_bounds(query(&h, id), wrong))).is_err());
        owner.shutdown(lasercraft::session::SHUTDOWN_LIMIT).unwrap();
    }
}
