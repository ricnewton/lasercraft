//! Finite public local-preview lifecycle checks; no adapter/native/device claim.
use lasercraft::{
    device::DeviceOwner,
    job::{MaterialCategory, PlanarJobContext, PlanarSetupProfile},
    model::Shape,
    playback::PlaybackCommand,
    score::PlanarTranslation,
    session::{
        LiveReply, LiveRequest, NetworkServices, SessionDependencies, SessionHandle, SessionOwner,
    },
    text::{FontRef, FontRegistry, TextPlacement, TextSpec},
};
use serde_json::{Value, json};
const FONT: &str = "e82542aed8293f49fc83c4aaea566b1f6b4fc7a9ab5da11e6fb9bc0973b5324b";
fn owner() -> SessionOwner {
    SessionOwner::new_with_dependencies(SessionDependencies {
        device: DeviceOwner::new(None),
        fonts: FontRegistry::bundled(),
        network_services: NetworkServices::Disabled,
    })
    .unwrap()
}
fn request(h: &SessionHandle, action: &str, arguments: Value) -> LiveReply {
    let m = h.metadata();
    h.request(LiveRequest {
        action: action.into(),
        arguments,
        expected_document_id: Some(m.document_id),
        expected_revision: Some(m.revision),
        discard_document_id: None,
    })
}
fn ok(h: &SessionHandle, action: &str, args: Value) -> Value {
    let r = request(h, action, args);
    assert!(r.ok, "{action}: {r:?}");
    r.result.unwrap()
}
fn translation() -> Value {
    json!({"x_offset_mm":0,"y_offset_mm":0,"provenance":"document_coordinates"})
}
#[test]
fn local_summary_and_prepared_getters_survive_owner_drop() {
    let owner = owner();
    let h = owner.client();
    let id = h.add_rectangle(10., 20., 30., 40.).unwrap();
    let summary = h.preview().unwrap();
    assert_eq!(summary.mode, "document_summary");
    assert_eq!(summary.total, 1);
    assert_eq!(summary.items[0].id, id);
    assert_eq!(summary.items[0].kind, "rectangle");
    assert!(h.prepared_preview_data().is_none());
    assert!(matches!(h.try_prepared_preview_data(), Some(None)));
    let context = PlanarJobContext {
        profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
        material_category: MaterialCategory::Wood,
        translation: PlanarTranslation::explicit_offline(0., 0.),
        manual_distance_mm: Some(10.),
    };
    ok(&h, "begin_prepared_preview", json!({"context":context}));
    let before = h.prepared_preview_data().unwrap();
    let editor = h.editor_snapshot();
    drop(owner);
    assert_eq!(h.preview().unwrap(), summary);
    assert_eq!(ok(&h, "preview", json!({}))["preview"], json!(summary));
    let after = h.prepared_preview_data().unwrap();
    let polled = h.try_prepared_preview_data().unwrap().unwrap();
    assert_eq!(after.snapshot.generation, before.snapshot.generation);
    assert_eq!(polled.summary, before.summary);
    // Timeline includes the literal (0,0) → (10,20) travel plus 140mm rectangle.
    assert!((after.snapshot.total_distance_mm - (140. + 500_f64.sqrt())).abs() < 1e-9);
    assert_eq!(h.editor_snapshot(), editor);
    ok(
        &h,
        "control_prepared_preview",
        json!({"expected_generation":after.snapshot.generation,"expected_control_revision":after.snapshot.control_revision,"command":PlaybackCommand::Close}),
    );
    assert!(h.prepared_preview_data().is_none());
    assert!(matches!(h.try_prepared_preview_data(), Some(None)));
    assert_eq!(h.preview().unwrap(), summary);
}
#[test]
fn malformed_local_preview_arguments_refuse_without_vector_masking_then_recover() {
    let owner = owner();
    let h = owner.client();
    let id = h.add_rectangle(10., 20., 30., 40.).unwrap();
    drop(owner);
    let rectangle =
        json!({"id":id,"settings":{"power_percent":1,"speed_mm_s":20},"translation":translation()});
    for (action, bad, good) in [
        ("preview", json!({"unexpected":true}), json!({})),
        (
            "preview_score_document",
            json!({"translation":translation(),"unexpected":true}),
            json!({"translation":translation()}),
        ),
        (
            "preview_processing_document",
            json!({"translation":{"x_offset_mm":"invalid","y_offset_mm":0,"provenance":"document_coordinates"}}),
            json!({"translation":translation()}),
        ),
        (
            "preview_score_rectangle",
            json!({"id":id,"settings":"invalid","translation":translation()}),
            rectangle,
        ),
    ] {
        let before = h.editor_snapshot();
        let summary = h.preview().unwrap();
        let r = request(&h, action, bad);
        assert!(!r.ok, "{r:?}");
        assert_eq!(r.code.unwrap(), "invalid_arguments");
        assert_eq!(h.editor_snapshot(), before);
        assert_eq!(h.preview().unwrap(), summary);
        ok(&h, action, good);
        assert_eq!(h.editor_snapshot(), before);
    }
    ok(&h, "vector_begin", json!({}));
    ok(&h, "vector_add_point", json!({"point":{"x":70.,"y":80.}}));
    let before = h.editor_snapshot();
    let r = request(&h, "preview", json!({}));
    assert!(!r.ok);
    assert_eq!(r.code.unwrap(), "unfinished_vector");
    assert_eq!(h.editor_snapshot(), before);
    ok(&h, "vector_discard", json!({}));
    ok(&h, "preview", json!({}));
}
#[test]
fn new_text_preview_is_local_after_owner_drop_and_refuses_real_cross_document_origin() {
    let owner = owner();
    let h = owner.client();
    h.add_rectangle(10., 20., 30., 40.).unwrap();
    drop(owner);
    let spec = TextSpec::new(
        "LOCAL AV",
        FontRef {
            family: "Lato".into(),
            style: "Regular".into(),
            postscript_name: "Lato-Regular".into(),
            sha256: FONT.into(),
            face_index: 0,
        },
        24.,
    );
    let placement = TextPlacement::Centered {
        center_x_mm: 100.,
        baseline_y_mm: 80.,
    };
    let (d, v, m) = h.editor_snapshot();
    let origin = (m.document_id.as_str(), m.revision, v.selection_epoch);
    let (draft, id) = h
        .preview_text(origin, None, spec.clone(), placement)
        .unwrap();
    assert_eq!(h.editor_snapshot(), (d.clone(), v.clone(), m.clone()));
    assert_eq!(draft.shapes.len(), d.shapes.len() + 1);
    assert_eq!(draft.shapes[0], d.shapes[0]);
    match draft.shapes.iter().find(|s| s.id() == id).unwrap() {
        Shape::Text { spec: actual, .. } => assert_eq!(actual, &spec),
        other => panic!("{other:?}"),
    }
    assert!(!d.shapes.iter().any(|s| s.id() == id));
    assert!(h.action("new_document", json!({}), true).ok);
    let (fresh_d, fresh_v, fresh_m) = h.editor_snapshot();
    assert_ne!(fresh_m.document_id, m.document_id);
    assert_eq!(
        h.preview_text(origin, None, spec.clone(), placement)
            .unwrap_err(),
        "Text preview origin changed"
    );
    assert_eq!(
        h.editor_snapshot(),
        (fresh_d.clone(), fresh_v.clone(), fresh_m.clone())
    );
    let (next, next_id) = h
        .preview_text(
            (
                &fresh_m.document_id,
                fresh_m.revision,
                fresh_v.selection_epoch,
            ),
            None,
            spec.clone(),
            placement,
        )
        .unwrap();
    assert_eq!(next.shapes.len(), 1);
    match &next.shapes[0] {
        Shape::Text {
            id, spec: actual, ..
        } => {
            assert_eq!(*id, next_id);
            assert_eq!(actual, &spec)
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(h.editor_snapshot(), (fresh_d, fresh_v, fresh_m));
}
