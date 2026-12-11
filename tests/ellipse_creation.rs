use lasercraft::{
    Controller,
    composition::SelectionTarget,
    curves::{CurveSegment, ellipse_geometry},
    model::{Document, ProcessSettings, ProcessingMode, Shape},
    processing::compile_processing_document,
    score::PlanarTranslation,
    session::LiveRequest,
};
use serde_json::{Value, json};

/// Well-formed arguments, so a refusal reflects the pending-edit guard.
fn wellformed(action: &str) -> Value {
    let context = json!({"profile":"m1_ultra20_w_neutral_offline","material_category":"plastic","translation":{"x_offset_mm":0.0,"y_offset_mm":0.0,"provenance":"document_coordinates"},"manual_distance_mm":10.0});
    match action {
        "prepare_job" | "begin_prepared_preview" => json!({ "context": context }),
        "preview_processing_document" => json!({ "translation": context["translation"] }),
        "save_file" => json!({"path":"/nonexistent/lasercraft-guard-probe.json"}),
        "add_ellipse" => json!({"x":1,"y":1,"width":2,"height":2}),
        "create_rectangle" => {
            json!({"x":1,"y":1,"width":2,"height":2,"expected_selection_epoch":0})
        }
        "create_line" => {
            json!({"start":{"x":1,"y":1},"end_point":{"x":2,"y":2},"expected_selection_epoch":0})
        }
        "marking_begin" => json!({"expected_connection_epoch":1,"shape":"rectangle"}),
        _ => json!({}),
    }
}

fn corpus() -> Value {
    serde_json::from_str(include_str!(
        "../tests/fixtures/specs/editor/ellipse-reference-corpus.json"
    ))
    .unwrap()
}
fn bounds(value: &Value) -> (f64, f64, f64, f64) {
    let b = &value["bounds_mm"];
    (
        b["x"].as_f64().unwrap(),
        b["y"].as_f64().unwrap(),
        b["width"].as_f64().unwrap(),
        b["height"].as_f64().unwrap(),
    )
}
fn close(a: f64, b: f64, tolerance: f64) {
    assert!((a - b).abs() <= tolerance, "{a} != {b}");
}

#[test]
fn independent_six_case_geometry_and_retained_processing() {
    let source = corpus();
    for case in source["cases"].as_array().unwrap() {
        let (x, y, w, h) = bounds(case);
        let tolerance = case["absolute_tolerance_mm"].as_f64().unwrap().max(1e-8);
        let mut controller = Controller::new();
        let id = controller.add_ellipse(x, y, w, h).unwrap();
        let Shape::Ellipse {
            radius_x,
            radius_y,
            transform,
            ..
        } = &controller.document().shapes[0]
        else {
            panic!("lost ellipse identity")
        };
        close(
            *radius_x,
            case["independent_normalization"]["radii_mm"]["x"]
                .as_f64()
                .unwrap(),
            tolerance,
        );
        close(
            *radius_y,
            case["independent_normalization"]["radii_mm"]["y"]
                .as_f64()
                .unwrap(),
            tolerance,
        );
        close(
            transform.translate_x,
            case["independent_normalization"]["center_mm"]["x"]
                .as_f64()
                .unwrap(),
            tolerance,
        );
        close(
            transform.translate_y,
            case["independent_normalization"]["center_mm"]["y"]
                .as_f64()
                .unwrap(),
            tolerance,
        );
        let geometry = ellipse_geometry(*radius_x, *radius_y).unwrap();
        assert_eq!(geometry.segments.len(), 4);
        assert!(
            geometry
                .segments
                .iter()
                .all(|segment| matches!(segment, CurveSegment::Arc { .. }))
        );
        let actual = controller.document().shapes[0].bounds();
        for (actual, expected) in [(actual.0, x), (actual.1, y), (actual.2, w), (actual.3, h)] {
            close(actual, expected, tolerance);
        }
        let processing = controller.document().processing_settings(id).unwrap();
        assert_eq!(processing.active_mode, ProcessingMode::Score);
        assert_eq!(
            processing.score,
            ProcessSettings {
                power_percent: 1.0,
                speed_mm_s: 20.0,
                passes: 1,
                cut_options: Default::default(),
            }
        );
        let compiled = compile_processing_document(
            controller.document(),
            PlanarTranslation::document_coordinates(),
        )
        .unwrap();
        assert_eq!(compiled.items.len(), 1);
        assert!(matches!(
            compiled.items[0].source,
            lasercraft::score::ScoreSource::Ellipse { .. }
        ));
        assert_eq!(
            serde_json::to_value(&compiled.items[0].source).unwrap()["kind"],
            "ellipse"
        );
        assert!(compiled.items[0].emitted_points.len() > 4);
        assert!(controller.svg().unwrap().contains("<ellipse cx=\""));
        let saved = controller.json().unwrap();
        let reopened = Document::from_json(&saved).unwrap();
        assert_eq!(reopened.version, lasercraft::model::DOCUMENT_VERSION);
        assert_eq!(reopened.shapes[0], controller.document().shapes[0]);
    }
}

#[test]
fn ellipse_uses_remembered_profile_and_undo_redo_is_one_transaction() {
    let mut c = Controller::new();
    let old = c.add_rectangle(10.0, 10.0, 20.0, 20.0).unwrap();
    c.set_processing_mode(old, ProcessingMode::Cut).unwrap();
    c.set_process_settings(
        old,
        ProcessingMode::Cut,
        ProcessSettings {
            power_percent: 47.0,
            speed_mm_s: 9.0,
            passes: 2,
            cut_options: Default::default(),
        },
    )
    .unwrap();
    c.select_target(Some(SelectionTarget::Shape { id: old }))
        .unwrap();
    let before = c.document().clone();
    let id = c.add_ellipse(40.0, 50.0, 30.0, 12.0).unwrap();
    assert_eq!(
        c.vector_state().selection,
        Some(SelectionTarget::Shape { id })
    );
    assert_eq!(
        c.document().processing_settings(id).unwrap().active_mode,
        ProcessingMode::Cut
    );
    assert_eq!(
        c.document().processing_settings(id).unwrap().cut,
        ProcessSettings {
            power_percent: 47.0,
            speed_mm_s: 9.0,
            passes: 2,
            cut_options: Default::default(),
        }
    );
    assert_eq!(
        c.document()
            .processing_settings(old)
            .unwrap()
            .cut
            .speed_mm_s,
        9.0
    );
    assert!(c.undo());
    assert_eq!(c.document(), &before);
    assert!(c.redo());
    assert_eq!(c.document().shapes[1].id(), id);
    assert_eq!(
        c.vector_state().selection,
        Some(SelectionTarget::Shape { id })
    );
}

#[test]
fn strict_v14_and_legacy_smuggling_reject_without_replacement() {
    let mut c = Controller::new();
    let id = c.add_ellipse(5.0, 6.0, 20.0, 10.0).unwrap();
    let valid: Value = serde_json::from_slice(&c.json().unwrap()).unwrap();
    assert_eq!(valid["version"], lasercraft::model::DOCUMENT_VERSION);
    for old in 1..=13 {
        let mut forged = valid.clone();
        forged["version"] = json!(old);
        assert!(
            Document::from_json(&serde_json::to_vec(&forged).unwrap()).is_err(),
            "old version {old} smuggled ellipse"
        );
    }
    for (field, value) in [
        ("radius_x", json!(0)),
        ("radius_y", json!(-1)),
        ("radius_x", json!(1e300)),
    ] {
        let mut bad = valid.clone();
        bad["shapes"][0][field] = value;
        assert!(Document::from_json(&serde_json::to_vec(&bad).unwrap()).is_err());
    }
    let mut extra = valid.clone();
    extra["shapes"][0]["unknown"] = json!(1);
    assert!(Document::from_json(&serde_json::to_vec(&extra).unwrap()).is_err());
    let before = c.document().clone();
    assert!(c.load_json(&serde_json::to_vec(&extra).unwrap()).is_err());
    assert_eq!(c.document(), &before);
    assert_eq!(c.document().shapes[0].id(), id);
}

#[test]
fn private_draw_blocks_public_mutation_and_consumes_exact_owner_atomically() {
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let meta = handle.metadata();
    let epoch = handle.editor().vector.selection_epoch;
    let token = handle
        .begin_ellipse_draw(&meta.document_id, meta.revision, epoch)
        .unwrap();
    for action in [
        "add_ellipse",
        "new_document",
        "save_file",
        "prepare_job",
        "preview_processing_document",
    ] {
        let reply = handle.request(LiveRequest {
            action: action.into(),
            arguments: wellformed(action),
            expected_document_id: Some(meta.document_id.clone()),
            expected_revision: Some(meta.revision),
            discard_document_id: None,
        });
        assert!(!reply.ok, "{action} was admitted during draw");
        assert_eq!(reply.code.as_deref(), Some("unfinished_ellipse"));
    }
    for action in ["document", "json", "vector_state"] {
        let reply = handle.request(LiveRequest {
            action: action.into(),
            arguments: json!({}),
            expected_document_id: None,
            expected_revision: None,
            discard_document_id: None,
        });
        assert!(reply.ok, "{action} observation was blocked");
    }
    assert!(handle.cancel_ellipse_draw(token.clone()));
    let current = handle
        .begin_ellipse_draw(&meta.document_id, meta.revision, epoch)
        .unwrap();
    assert!(!handle.cancel_ellipse_draw(token.clone()));
    assert!(
        handle
            .finish_ellipse_draw(token, 20.0, 30.0, 12.0, 8.0)
            .is_err()
    );
    let id = handle
        .finish_ellipse_draw(current.clone(), 20.0, 30.0, 12.0, 8.0)
        .unwrap();
    assert!(
        handle
            .finish_ellipse_draw(current, 20.0, 30.0, 12.0, 8.0)
            .is_err()
    );
    assert_eq!(handle.metadata().revision, meta.revision + 1);
    let doc: Document = serde_json::from_slice(&handle.json().unwrap()).unwrap();
    assert_eq!(doc.shapes.len(), 1);
    assert_eq!(doc.shapes[0].id(), id);
}

#[test]
fn resize_duplicate_and_invalid_geometry_preserve_retained_identity() {
    let mut c = Controller::new();
    let id = c.add_ellipse(10.0, 20.0, 40.0, 14.0).unwrap();
    c.set_bounds(id, 30.0, 40.0, 60.0, 10.0).unwrap();
    let Shape::Ellipse {
        radius_x,
        radius_y,
        transform,
        ..
    } = &c.document().shapes[0]
    else {
        panic!("resize lowered shape")
    };
    assert_eq!((*radius_x, *radius_y), (20.0, 7.0));
    assert_eq!((transform.scale_x, transform.scale_y), (1.5, 10.0 / 14.0));
    let copies = c
        .duplicate_targets(&[SelectionTarget::Shape { id }])
        .unwrap();
    assert_eq!(copies.shape_ids.len(), 1);
    assert!(matches!(c.document().shapes[1], Shape::Ellipse { .. }));
    let before = c.json().unwrap();
    for geometry in [
        (0.0, 0.0, 0.0, 1.0),
        (0.0, 0.0, 1.0, -1.0),
        (301.0, 0.0, 2.0, 1.0),
        (0.0, 0.0, f64::NAN, 1.0),
    ] {
        assert!(
            c.add_ellipse(geometry.0, geometry.1, geometry.2, geometry.3)
                .is_err()
        );
        assert_eq!(c.json().unwrap(), before);
    }
}

#[test]
fn failed_private_finish_releases_only_current_registration_without_mutation() {
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let meta = handle.metadata();
    let epoch = handle.editor().vector.selection_epoch;
    let token = handle
        .begin_ellipse_draw(&meta.document_id, meta.revision, epoch)
        .unwrap();
    assert!(
        handle
            .finish_ellipse_draw(token.clone(), 301.0, 10.0, 2.0, 2.0)
            .is_err()
    );
    assert!(!handle.cancel_ellipse_draw(token));
    assert_eq!(handle.metadata().revision, meta.revision);
    let next = handle
        .begin_ellipse_draw(&meta.document_id, meta.revision, epoch)
        .unwrap();
    assert_eq!(
        handle
            .finish_ellipse_draw(next, 10.0, 10.0, 2.0, 2.0)
            .unwrap(),
        1
    );
}

#[test]
fn public_add_ellipse_refuses_unfinished_text_and_vector() {
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let meta = handle.metadata();
    let epoch = handle.editor().vector.selection_epoch;
    handle
        .set_text_edit_pending(true, &meta.document_id, meta.revision, epoch)
        .unwrap();
    let add = || {
        handle.request(LiveRequest {
            action: "add_ellipse".into(),
            arguments: json!({"x":1,"y":1,"width":2,"height":2}),
            expected_document_id: Some(meta.document_id.clone()),
            expected_revision: Some(meta.revision),
            discard_document_id: None,
        })
    };
    assert_eq!(add().code.as_deref(), Some("unfinished_text"));
    assert_eq!(handle.metadata().revision, meta.revision);
    handle
        .set_text_edit_pending(false, &meta.document_id, meta.revision, epoch)
        .unwrap();
    let begin = handle.request(LiveRequest {
        action: "vector_begin".into(),
        arguments: json!({}),
        expected_document_id: Some(meta.document_id.clone()),
        expected_revision: Some(meta.revision),
        discard_document_id: None,
    });
    assert!(begin.ok);
    let active = handle.metadata();
    let refused = handle.request(LiveRequest {
        action: "add_ellipse".into(),
        arguments: json!({"x":1,"y":1,"width":2,"height":2}),
        expected_document_id: Some(active.document_id.clone()),
        expected_revision: Some(active.revision),
        discard_document_id: None,
    });
    assert!(!refused.ok);
    assert_eq!(handle.metadata().revision, meta.revision + 1);
}

#[test]
fn native_project_round_trip_keeps_ellipse_id_and_processing() {
    let mut c = Controller::new();
    let id = c.add_ellipse(22.0, 31.0, 18.0, 9.0).unwrap();
    let bytes = c.project_bytes().unwrap();
    let mut reopened = Controller::new();
    reopened.load_project_bytes(&bytes).unwrap();
    assert_eq!(
        reopened.document().version,
        lasercraft::model::DOCUMENT_VERSION
    );
    assert_eq!(reopened.document().shapes[0], c.document().shapes[0]);
    assert_eq!(
        reopened.document().processing_settings(id).unwrap(),
        c.document().processing_settings(id).unwrap()
    );
}

#[test]
fn exhausted_id_and_shape_capacity_reject_without_history_step() {
    let mut c = Controller::new();
    let mut doc = c.document().clone();
    doc.shapes.push(Shape::Rectangle {
        reflection: Default::default(),
        corners: Default::default(),
        transform: Default::default(),
        id: u64::MAX,
        x: 1.0,
        y: 1.0,
        width: 1.0,
        height: 1.0,
    });
    doc.initialize_vector_bindings();
    c.load_json(&doc.to_json().unwrap()).unwrap();
    let before = c.json().unwrap();
    assert!(c.add_ellipse(2.0, 2.0, 4.0, 3.0).is_err());
    assert_eq!(c.json().unwrap(), before);
    assert!(!c.can_undo());
    let full = Document {
        shapes: (1..=lasercraft::model::MAX_SHAPES as u64)
            .map(|id| Shape::Rectangle {
                reflection: Default::default(),
                corners: Default::default(),
                transform: Default::default(),
                id,
                x: 1.0,
                y: 1.0,
                width: 1.0,
                height: 1.0,
            })
            .collect(),
        ..Document::default()
    }
    .with_vector_bindings();
    c.load_json(&full.to_json().unwrap()).unwrap();
    let before = c.json().unwrap();
    assert!(c.add_ellipse(2.0, 2.0, 4.0, 3.0).is_err());
    assert_eq!(c.json().unwrap(), before);
    assert!(!c.can_undo());
}
