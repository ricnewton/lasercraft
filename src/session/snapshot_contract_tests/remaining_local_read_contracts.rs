//! Finite remaining local admission/lifetime boundaries. Public edits and public
//! immutable clipboard capture author data; only idle lock contention is injected.
use super::*;
use crate::{
    app_preferences::{DisplayUnits, PreferenceSnapshot},
    clipboard::{ClipboardFragment, ClipboardGuard},
    composition::SelectionTarget,
    svg_import::SvgUnitProfile,
};

fn request(h: &SessionHandle, action: &str, arguments: Value) -> CommandRequest {
    let m = h.metadata();
    CommandRequest {
        command: crate::command::Command::parse(action, arguments).unwrap(),
        expected_document_id: Some(m.document_id),
        expected_revision: Some(m.revision),
        discard_document_id: None,
    }
}

#[test]
fn nondefault_preferences_busy_and_release() {
    let root = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/reliability"));
    let directory = root.join("remaining-local-read").join(random_id().unwrap());
    fs::create_dir_all(&directory).unwrap();
    let path = directory.join("preferences.json");
    fs::write(
        &path,
        br#"{"schema_version":2,"svg_import_profile":"svg96","display_units":"in"}"#,
    )
    .unwrap();
    let owner = SessionOwner::new_with_preferences(path.clone()).unwrap();
    let h = owner.client();
    let e = authored(&h);
    let expected = PreferenceSnapshot {
        svg_import_profile: SvgUnitProfile::Svg96,
        display_units: DisplayUnits::In,
        favorite_fonts: vec![],
        recent_templates: vec![],
        shortcuts: Default::default(),
        snapping: Default::default(),
        autosave: Default::default(),
        appearance: Default::default(),
        bed_photo_corners: None,
        guides: vec![],
        panel_layout: Default::default(),
        keymap_file: Some(path.with_extension("keymap.json")),
        persistence_available: true,
        diagnostic: None,
    };
    assert_eq!(h.editor().preferences, expected);
    // Published: a held session does not hide them.
    let held = Held::new(&h, false);
    let busy = h.editor().preferences.clone();
    let released = held.finish();
    assert!(released, "explicit release, not holder watchdog");
    assert_eq!(busy, expected);
    check(&h, &e);
    drop(owner);
    assert_eq!(h.editor().preferences, expected);
    assert!(h.redo());
    assert_eq!(h.document(), e.redo);
    assert!(h.undo());
    assert_eq!(h.document(), e.document);
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn exact_history_and_document_admission_remain_local_after_owner_drop() {
    let (owner, network) = owner();
    let h = owner.client();
    let e = authored(&h);
    let original_epoch = e.vector.selection_epoch;
    drop(owner);
    let r = h
        .submit_history(request(&h, "redo", json!({})), original_epoch)
        .wait()
        .unwrap()
        .unwrap();
    assert!(r.ok, "{r:?}");
    assert_eq!(h.document(), e.redo);
    let after_redo = h.editor_snapshot();
    assert_ne!(after_redo.1.selection_epoch, original_epoch);
    let stale = h
        .submit_history(request(&h, "undo", json!({})), original_epoch)
        .wait()
        .unwrap()
        .unwrap_err();
    assert_eq!(stale.code, "stale_selection");
    assert_eq!(h.editor_snapshot(), after_redo);
    let epoch = h.editor_snapshot().1.selection_epoch;
    let r = h
        .submit_history(request(&h, "undo", json!({})), epoch)
        .wait()
        .unwrap()
        .unwrap();
    assert!(r.ok, "{r:?}");
    assert_eq!(h.document(), e.document);
    let id = e.document.shapes[0].id();
    let mut rename = request(
        &h,
        "rename_object",
        json!({"target":{"kind":"shape","id":id},"name":"After owner"}),
    );
    let old = rename.clone();
    let r = h.try_document_request(rename.clone()).unwrap();
    assert!(r.ok, "{r:?}");
    assert_eq!(
        h.document()
            .object_name(crate::model::GroupMember::Shape { id }),
        Some("After owner")
    );
    let named = h.editor_snapshot();
    let r = h.try_document_request(old).unwrap();
    assert_eq!(r.code.as_deref(), Some("stale_revision"));
    assert_eq!(h.editor_snapshot(), named);
    rename = request(
        &h,
        "rename_object",
        json!({"target":{"kind":"shape","id":id},"name":"Next local"}),
    );
    assert!(h.try_document_request(rename).unwrap().ok);
    assert_eq!(
        h.document()
            .object_name(crate::model::GroupMember::Shape { id }),
        Some("Next local")
    );
    let final_document = h.document();
    let epoch = h.editor_snapshot().1.selection_epoch;
    assert!(
        h.submit_history(request(&h, "undo", json!({})), epoch)
            .wait()
            .unwrap()
            .unwrap()
            .ok
    );
    assert_eq!(h.document(), named.0);
    let epoch = h.editor_snapshot().1.selection_epoch;
    assert!(
        h.submit_history(request(&h, "redo", json!({})), epoch)
            .wait()
            .unwrap()
            .unwrap()
            .ok
    );
    assert_eq!(h.document(), final_document);
    assert_eq!(network.load(Ordering::SeqCst), 0);
}

#[derive(Clone, Copy, Debug)]
enum ClipboardMethod {
    Request,
    Decoded,
}
const METHODS: [ClipboardMethod; 2] = [ClipboardMethod::Request, ClipboardMethod::Decoded];
fn shape(id: u64) -> Vec<SelectionTarget> {
    vec![SelectionTarget::Shape { id }]
}
fn fragment(h: &SessionHandle) -> ClipboardFragment {
    let (d, v, m) = h.editor_snapshot();
    h.submit_capture_clipboard(
        false,
        (m.document_id, m.revision),
        shape(d.shapes[0].id()),
        v.selection_epoch,
    )
    .wait()
    .unwrap()
    .unwrap()
    .fragment
}
fn guard(h: &SessionHandle) -> ClipboardGuard {
    h.submit_clipboard_context().wait().unwrap().unwrap().guard
}
fn clipboard_call(
    h: &SessionHandle,
    method: ClipboardMethod,
    fragment: &ClipboardFragment,
    prepared: &CommandRequest,
) -> Option<Value> {
    let reply = match method {
        ClipboardMethod::Request => h.try_clipboard_request(prepared.clone()),
        ClipboardMethod::Decoded => h.try_paste_decoded(prepared.clone(), fragment),
    }?;
    assert!(reply.ok, "{reply:?}");
    reply.result
}
fn prepared(h: &SessionHandle, paste: bool, guard: &ClipboardGuard) -> CommandRequest {
    if paste {
        request(
            h,
            "paste_fragment",
            json!({"path":"<immutable decoded>","placement":{"mode":"ordinary"},"expected_guard":guard}),
        )
    } else {
        request(h, "clipboard_guard", json!({}))
    }
}
fn literal_copy(d: &Document, original: u64, delta: f64) {
    assert_ne!(d.shapes.last().unwrap().id(), original);
    match d.shapes.last().unwrap() {
        Shape::Rectangle {
            x,
            y,
            width,
            height,
            reflection,
            ..
        } => {
            assert_eq!(
                (*x, *y, *width, *height),
                (10. + delta, 20. + delta, 30., 40.)
            );
            assert_eq!(*reflection, crate::model::RectangleReflection::default());
        }
        other => panic!("wrong copied leaf: {other:?}"),
    }
}

#[test]
fn clipboard_exact_try_methods_release_and_survive_owner_drop_without_reopening_services() {
    for method in METHODS {
        let paste = matches!(method, ClipboardMethod::Decoded);
        let (owner, network) = owner();
        let h = owner.client();
        let e = authored(&h);
        let id = e.document.shapes[0].id();
        let fragment = fragment(&h);
        let req = prepared(&h, paste, &guard(&h));
        for device in [false, true] {
            let held = Held::new(&h, device);
            let result = clipboard_call(&h, method, &fragment, &req);
            let released = held.finish();
            assert!(released, "{method:?}: release must precede assertions");
            assert!(result.is_none(), "{method:?}, device={device}");
            check(&h, &e);
        }
        let mut owner = Some(owner);
        for phase in 0..2 {
            if phase == 1 {
                drop(owner.take());
            }
            let before = h.editor_snapshot();
            let req = prepared(&h, paste, &guard(&h));
            assert!(clipboard_call(&h, method, &fragment, &req).is_some());
            if paste {
                let pasted = h.document();
                assert_eq!(
                    &pasted.shapes[..before.0.shapes.len()],
                    before.0.shapes.as_slice()
                );
                assert_eq!(pasted.shapes.len(), before.0.shapes.len() + 1);
                literal_copy(&pasted, id, 4. * (phase + 1) as f64);
                assert_eq!(h.metadata().revision, before.2.revision + 1);
                assert!(h.undo());
                assert_eq!(h.document(), before.0);
                assert!(h.redo());
                assert_eq!(h.document(), pasted);
            } else {
                assert_eq!(h.editor_snapshot(), before);
            }
        }
        assert_eq!(network.load(Ordering::SeqCst), 0);
    }
}

#[test]
fn native_clipboard_queues_behind_a_held_session_and_survives_owner_drop() {
    let (owner, network) = owner();
    let h = owner.client();
    let e = authored(&h);
    let id = e.document.shapes[0].id();
    let expected = (e.metadata.document_id.clone(), e.metadata.revision);
    // A held session queues the context and Copy; both apply once it is free.
    let held = Held::new(&h, false);
    let mut context = h.submit_clipboard_context();
    let mut capture =
        h.submit_capture_clipboard(false, expected.clone(), shape(id), e.vector.selection_epoch);
    assert!(context.try_take().is_none() && capture.try_take().is_none());
    assert!(held.finish());
    let guard = context.wait().unwrap().unwrap().guard;
    let fragment = capture.wait().unwrap().unwrap().fragment;
    check(&h, &e);
    // Under the session lock the device is only tried: a busy device refuses
    // capture and Paste, never waits for it.
    let paste = prepared(&h, true, &guard);
    let held = Held::new(&h, true);
    let refused = h
        .submit_capture_clipboard(true, expected, shape(id), e.vector.selection_epoch)
        .wait()
        .unwrap();
    let busy = h
        .submit_clipboard(paste, Some(fragment.clone()))
        .wait()
        .unwrap();
    assert!(h.submit_clipboard_context().wait().unwrap().is_ok());
    assert!(held.finish());
    assert!(matches!(refused, Err(error) if error.code == "session_busy"));
    assert_eq!(busy.code.as_deref(), Some("session_busy"));
    check(&h, &e);
    // A Paste cancelled while it waits is never applied.
    let paste = prepared(&h, true, &guard);
    let held = Held::new(&h, false);
    let cancelled = h.submit_clipboard(paste, Some(fragment.clone()));
    cancelled.cancel();
    assert!(held.finish());
    assert!(cancelled.wait().is_none());
    check(&h, &e);
    let mut owner = Some(owner);
    for phase in 0..2 {
        if phase == 1 {
            drop(owner.take());
        }
        let before = h.metadata();
        let reply = h
            .submit_clipboard(prepared(&h, true, &self::guard(&h)), Some(fragment.clone()))
            .wait()
            .unwrap();
        assert!(reply.ok, "{reply:?}");
        literal_copy(&h.document(), id, 4. * (phase + 1) as f64);
        assert_eq!(h.metadata().revision, before.revision + 1);
    }
    assert_eq!(network.load(Ordering::SeqCst), 0);
}

#[test]
fn literal_clipboard_oracle_refuses_valid_wrong_geometry() {
    let (owner, _) = owner();
    let h = owner.client();
    let e = authored(&h);
    let f = fragment(&h);
    let g = guard(&h);
    assert!(
        h.submit_clipboard(prepared(&h, true, &g), Some(f))
            .wait()
            .unwrap()
            .ok
    );
    let d = h.document();
    literal_copy(&d, e.document.shapes[0].id(), 4.);
    let mut wrong = d;
    if let Shape::Rectangle { x, .. } = wrong.shapes.last_mut().unwrap() {
        *x += 1.;
    }
    assert!(
        catch_unwind(AssertUnwindSafe(|| literal_copy(
            &wrong,
            e.document.shapes[0].id(),
            4.
        )))
        .is_err()
    );
}
