//! Sol-authored finite draft. Not compiled/executed. No native/system clipboard.
use lasercraft::{
    clipboard::PastePlacement,
    composition::SelectionTarget as T,
    device::DeviceOwner,
    model::{Document, GroupMember as M, RectangleReflection, Shape},
    session::{LiveRequest, NetworkServices, SessionDependencies, SessionHandle, SessionOwner},
    text::FontRegistry,
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    panic::{AssertUnwindSafe, catch_unwind},
};

fn owner() -> SessionOwner {
    SessionOwner::new_with_dependencies(SessionDependencies {
        device: DeviceOwner::new(None),
        fonts: FontRegistry::bundled(),
        network_services: NetworkServices::Disabled,
    })
    .unwrap()
}
fn request(h: &SessionHandle, action: &str, arguments: Value) -> LiveRequest {
    let m = h.metadata();
    LiveRequest {
        action: action.into(),
        arguments,
        expected_document_id: Some(m.document_id),
        expected_revision: Some(m.revision),
        discard_document_id: None,
    }
}
fn ok(h: &SessionHandle, action: &str, arguments: Value) -> Value {
    let r = h.action(action, arguments, false);
    assert!(r.ok, "{action}: {r:?}");
    r.result.unwrap()
}
fn group(h: &SessionHandle, targets: Vec<T>) -> u64 {
    ok(h, "group_targets", json!({"targets":targets}))["group_id"]
        .as_u64()
        .unwrap()
}
fn geometry(d: &Document, expected: &[(u64, [f64; 4])]) {
    assert_eq!(
        d.shapes.iter().map(Shape::id).collect::<Vec<_>>(),
        expected.iter().map(|x| x.0).collect::<Vec<_>>()
    );
    assert_eq!(
        expected.iter().map(|x| x.0).collect::<BTreeSet<_>>().len(),
        expected.len()
    );
    for (shape, (_, bounds)) in d.shapes.iter().zip(expected) {
        match shape {
            Shape::Rectangle {
                x,
                y,
                width,
                height,
                reflection,
                ..
            } => {
                assert_eq!([*x, *y, *width, *height], *bounds);
                assert_eq!(*reflection, RectangleReflection::default());
            }
            other => panic!("wrong primitive {other:?}"),
        }
    }
}
fn topology(d: &Document, a: u64, b: u64, c: u64, inner: u64, outer: u64) {
    let actual = d
        .groups
        .iter()
        .map(|g| (g.id, g.members.clone()))
        .collect::<BTreeMap<_, _>>();
    assert_eq!(actual.len(), d.groups.len(), "duplicate group identity");
    assert_eq!(
        actual,
        BTreeMap::from([
            (inner, vec![M::Shape { id: a }, M::Shape { id: b }]),
            (outer, vec![M::Group { id: inner }, M::Shape { id: c }]),
        ])
    );
    assert_eq!(d.object_name(M::Shape { id: a }), Some("A first"));
    assert_eq!(d.object_name(M::Group { id: inner }), Some("A inner"));
    assert_eq!(d.object_name(M::Group { id: outer }), Some("A outer"));
}

#[test]
fn captured_nested_copy_survives_source_undo_but_old_authority_cannot_target_reused_document_ids() {
    let owner = owner();
    let h = owner.client();
    let a = h.add_rectangle(20., 20., 8., 10.).unwrap();
    let b = h.add_rectangle(40., 30., 12., 6.).unwrap();
    let c = h.add_rectangle(70., 50., 5., 9.).unwrap();
    let inner = group(&h, vec![T::Shape { id: a }, T::Shape { id: b }]);
    let outer = group(&h, vec![T::Group { id: inner }, T::Shape { id: c }]);
    for (target, name) in [
        (T::Shape { id: a }, "A first"),
        (T::Group { id: inner }, "A inner"),
        (T::Group { id: outer }, "A outer"),
    ] {
        ok(&h, "rename_object", json!({"target":target,"name":name}));
    }
    let source = h.editor_snapshot();
    geometry(
        &source.0,
        &[
            (a, [20., 20., 8., 10.]),
            (b, [40., 30., 12., 6.]),
            (c, [70., 50., 5., 9.]),
        ],
    );
    topology(&source.0, a, b, c, inner, outer);
    let old_capture = h.metadata();
    let old_epoch = source.1.selection_epoch;
    let captured = h
        .submit_capture_clipboard(
            false,
            (old_capture.document_id.clone(), old_capture.revision),
            [T::Group { id: outer }].to_vec(),
            old_epoch,
        )
        .wait()
        .unwrap()
        .unwrap();
    let fragment = captured.fragment;
    let original_encoding = fragment.encode().unwrap();
    let old_destination = h.submit_clipboard_context().wait().unwrap().unwrap().guard;

    ok(
        &h,
        "ungroup_targets",
        json!({"targets":[T::Group {id:inner}]}),
    );
    let flattened = h.document();
    assert_eq!(flattened.groups.len(), 1);
    assert_eq!(flattened.groups[0].id, outer);
    assert_eq!(
        flattened.groups[0].members,
        vec![M::Shape { id: a }, M::Shape { id: b }, M::Shape { id: c }]
    );
    assert!(h.undo());
    assert_eq!(h.document(), source.0);
    assert!(h.redo());
    assert_eq!(h.document(), flattened);
    assert!(h.undo());
    assert_eq!(h.document(), source.0);
    let equal_bytes_new_revision = h.editor_snapshot();
    assert_ne!(equal_bytes_new_revision.2.revision, source.2.revision);
    let refused = h
        .submit_capture_clipboard(
            false,
            (old_capture.document_id.clone(), old_capture.revision),
            [T::Group { id: outer }].to_vec(),
            old_epoch,
        )
        .wait()
        .unwrap()
        .err()
        .expect("old capture must be refused after history traversal");
    assert_eq!(refused.code, "stale_revision");
    assert_eq!(h.editor_snapshot(), equal_bytes_new_revision);

    // Actual new document, not private identifier injection; allocator intentionally
    // reuses the first leaf ID. The public document authority must still differ.
    assert!(h.action("new_document", json!({}), true).ok);
    let sentinel = h.add_rectangle(180., 170., 7., 9.).unwrap();
    assert_eq!(
        sentinel, a,
        "activate actual leaf-ID reuse across document identities"
    );
    assert_ne!(h.metadata().document_id, source.2.document_id);
    ok(
        &h,
        "rename_object",
        json!({"target":T::Shape{id:sentinel},"name":"B sentinel"}),
    );
    let before = h.editor_snapshot();
    let refused = h
        .submit_capture_clipboard(
            false,
            (old_capture.document_id.clone(), old_capture.revision),
            [T::Group { id: outer }].to_vec(),
            old_epoch,
        )
        .wait()
        .unwrap()
        .err()
        .expect("old capture must be refused in the replacement document");
    assert_eq!(refused.code, "stale_revision");
    assert_eq!(h.editor_snapshot(), before);
    let refused = h
        .submit_clipboard(lasercraft::session::IntoCommandRequest::into_command_request(request(&h, "paste_fragment", json!({"path":"","placement":PastePlacement::Ordinary,"expected_guard":old_destination}))).unwrap(), Some(fragment.clone())).wait()
        .unwrap();
    assert_eq!(refused.code.as_deref(), Some("stale_clipboard_destination"));
    assert_eq!(h.editor_snapshot(), before);
    assert_eq!(fragment.encode().unwrap(), original_encoding);

    let fresh = h.submit_clipboard_context().wait().unwrap().unwrap();
    let pasted = h
        .submit_clipboard(lasercraft::session::IntoCommandRequest::into_command_request(request(&h, "paste_fragment", json!({"path":"","placement":PastePlacement::Ordinary,"expected_guard":fresh.guard}))).unwrap(), Some(fragment.clone())).wait()
        .unwrap();
    assert!(pasted.ok, "{pasted:?}");
    let result = pasted.result.unwrap();
    let ids: Vec<u64> = serde_json::from_value(result["shape_ids"].clone()).unwrap();
    let groups: Vec<u64> = serde_json::from_value(result["group_ids"].clone()).unwrap();
    assert_eq!(ids.len(), 3);
    assert_eq!(groups.len(), 2);
    assert_eq!(result["delta"], json!({"x":0.,"y":0.}));
    let copied = h.document();
    // Cross-document copy starts at source positions, not source's same-owner4mm
    // offset. Result vectors supply only opaque IDs; literal geometry/tree is authored.
    geometry(
        &copied,
        &[
            (sentinel, [180., 170., 7., 9.]),
            (ids[0], [20., 20., 8., 10.]),
            (ids[1], [40., 30., 12., 6.]),
            (ids[2], [70., 50., 5., 9.]),
        ],
    );
    topology(&copied, ids[0], ids[1], ids[2], groups[0], groups[1]);
    assert_eq!(
        copied.object_name(M::Shape { id: sentinel }),
        Some("B sentinel")
    );
    assert!(h.undo());
    assert_eq!(h.document(), before.0);
    assert!(h.redo());
    assert_eq!(h.document(), copied);
    assert_eq!(fragment.encode().unwrap(), original_encoding);

    let mut wrong = copied.clone();
    if let Shape::Rectangle { x, .. } = &mut wrong.shapes[1] {
        *x += 1.;
    }
    wrong.validate().unwrap();
    assert!(
        catch_unwind(AssertUnwindSafe(|| geometry(
            &wrong,
            &[
                (sentinel, [180., 170., 7., 9.]),
                (ids[0], [20., 20., 8., 10.]),
                (ids[1], [40., 30., 12., 6.]),
                (ids[2], [70., 50., 5., 9.])
            ]
        )))
        .is_err()
    );
    owner.shutdown(lasercraft::session::SHUTDOWN_LIMIT).unwrap();
}
