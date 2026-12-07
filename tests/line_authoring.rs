use lasercraft::ErrorCode;
use lasercraft::{
    Controller,
    automation::run_action,
    composition::SelectionTarget,
    controller::{preview_target_translation, preview_targets_translation},
    model::{Document, Point, ProcessingMode, Shape},
    processing::compile_processing_document,
    score::{PlanarTranslation, ScoreSource},
    session::{LiveRequest, ShapeDrawKind},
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
        "../tests/fixtures/evidence/studio-discovery/line-authoring-corpus/corpus.json"
    ))
    .unwrap()
}

#[test]
fn literal_forward_reverse_and_zero_axes_preserve_direction_and_one_history_entry() {
    let cases = corpus();
    assert!(cases["cases"].as_array().unwrap().len() >= 15);
    for (start, delta, expected_bounds) in [
        (
            Point {
                x: 80.72534637326814,
                y: 81.74409127954361,
            },
            Point {
                x: 37.353979896767186,
                y: 16.97908177125781,
            },
            (
                80.72534637326814,
                81.74409127954361,
                37.353979896767186,
                16.97908177125781,
            ),
        ),
        (
            Point {
                x: 118.07932627003532,
                y: 122.49388753056235,
            },
            Point {
                x: -37.353979896767186,
                y: -13.583265417006231,
            },
            (
                80.72534637326814,
                108.91062211355612,
                37.353979896767186,
                13.583265417006231,
            ),
        ),
        (
            Point { x: 50.0, y: 60.0 },
            Point { x: 30.0, y: 0.0 },
            (50.0, 60.0, 30.0, 0.0),
        ),
        (
            Point { x: 50.0, y: 60.0 },
            Point { x: 0.0, y: -20.0 },
            (50.0, 40.0, 0.0, 20.0),
        ),
    ] {
        let mut c = Controller::new();
        let epoch = c.vector_state().selection_epoch;
        let id = c.create_line(start, delta, epoch).unwrap();
        let line = &c.document().shapes[0];
        assert!(
            matches!(line, Shape::Line { start: got_start, end_point: got_delta, .. } if *got_start == start && *got_delta == delta)
        );
        for (got, expected) in [
            (line.bounds().0, expected_bounds.0),
            (line.bounds().1, expected_bounds.1),
            (line.bounds().2, expected_bounds.2),
            (line.bounds().3, expected_bounds.3),
        ] {
            assert!((got - expected).abs() < 1e-10, "{got} != {expected}");
        }
        assert_eq!(
            c.vector_state().selection,
            Some(SelectionTarget::Shape { id })
        );
        let settings = c.document().processing_settings(id).unwrap();
        assert_eq!(settings.active_mode, ProcessingMode::Score);
        assert_eq!(
            (
                settings.score.power_percent,
                settings.score.speed_mm_s,
                settings.score.passes
            ),
            (1.0, 20.0, 1)
        );
        let svg = c.svg().unwrap();
        assert!(svg.contains("<line x1="));
        assert!(!svg.contains(" Z"));
        let reopened = Document::from_json(&c.json().unwrap()).unwrap();
        assert_eq!(reopened.version, lasercraft::model::DOCUMENT_VERSION);
        assert_eq!(reopened.shapes[0], *line);
        assert!(c.undo());
        assert!(c.document().shapes.is_empty());
        assert!(c.redo());
        assert_eq!(c.document().shapes[0].id(), id);
    }
}

#[test]
fn strict_old_versions_and_invalid_line_inputs_refuse_without_mutation() {
    let mut c = Controller::new();
    let id = c
        .create_line(Point { x: 10.0, y: 20.0 }, Point { x: -5.0, y: 0.0 }, 0)
        .unwrap();
    let valid: Value = serde_json::from_slice(&c.json().unwrap()).unwrap();
    for version in 1..15 {
        let mut old = valid.clone();
        old["version"] = json!(version);
        assert!(
            Document::from_json(&serde_json::to_vec(&old).unwrap()).is_err(),
            "v{version} smuggled Line"
        );
    }
    let before = c.json().unwrap();
    let epoch = c.vector_state().selection_epoch;
    for (start, delta) in [
        (Point { x: 1.0, y: 1.0 }, Point { x: 0.0, y: 0.0 }),
        (
            Point { x: 100.0, y: 100.0 },
            Point {
                x: f64::MIN_POSITIVE,
                y: 0.0,
            },
        ),
        (Point { x: 1.0, y: 1.0 }, Point { x: -400.0, y: 0.0 }),
        (Point { x: 300.0, y: 1.0 }, Point { x: 0.01, y: 0.0 }),
        (
            Point {
                x: f64::NAN,
                y: 1.0,
            },
            Point { x: 1.0, y: 0.0 },
        ),
        (
            Point { x: 1.0, y: 1.0 },
            Point {
                x: f64::MAX,
                y: 0.0,
            },
        ),
    ] {
        assert!(c.create_line(start, delta, epoch).is_err());
        assert_eq!(c.json().unwrap(), before);
    }
    assert_eq!(
        c.create_line(
            Point { x: 1.0, y: 1.0 },
            Point { x: 1.0, y: 0.0 },
            epoch + 1
        )
        .unwrap_err()
        .code(),
        "selection_changed"
    );
    assert_eq!(c.document().shapes[0].id(), id);
    let mut malformed = valid.clone();
    malformed["shapes"][0]["start"]["z"] = json!(1);
    assert!(Document::from_json(&serde_json::to_vec(&malformed).unwrap()).is_err());
    assert!(
        c.document().shapes[0]
            .clone()
            .set_bounds(1.0, 1.0, 1.0, 1.0, 300.0, 300.0)
            .is_err()
    );
}

#[test]
fn shared_public_args_are_strict_and_local_score_cut_keep_line_provenance() {
    let mut c = Controller::new();
    let args =
        json!({"start":{"x":50,"y":20},"end_point":{"x":-10,"y":5},"expected_selection_epoch":0});
    for mut bad in [
        json!({"start":{"x":50,"y":20,"z":0},"end_point":{"x":-10,"y":5},"expected_selection_epoch":0}),
        json!({"start":{"x":50,"y":20},"end_point":{"x":-10,"y":5,"z":0},"expected_selection_epoch":0}),
        json!({"start":{"x":50,"y":20},"end_point":{"x":-10,"y":5},"expected_selection_epoch":null}),
        json!({"start":{"x":50,"y":20},"end_point":{"x":-10,"y":5},"expected_selection_epoch":0,"token":"forged"}),
    ] {
        assert!(run_action(&mut c, "create_line", bad.take()).is_err());
        assert!(c.document().shapes.is_empty());
    }
    let id = run_action(&mut c, "create_line", args).unwrap()["id"]
        .as_u64()
        .unwrap();
    let score =
        compile_processing_document(c.document(), PlanarTranslation::document_coordinates())
            .unwrap();
    assert!(matches!(score.items[0].source,ScoreSource::Line { id: got, .. } if got==id));
    assert_eq!(
        score.items[0].emitted_points,
        [Point { x: 50.0, y: 20.0 }, Point { x: 40.0, y: 25.0 }]
    );
    c.set_processing_mode(id, ProcessingMode::Cut).unwrap();
    let cut = compile_processing_document(c.document(), PlanarTranslation::document_coordinates())
        .unwrap();
    assert!(matches!(cut.items[0].source,ScoreSource::Line { id: got, .. } if got==id));
    assert_eq!(cut.items[0].emitted_points, score.items[0].emitted_points);
}

#[test]
fn literal_reverse_line_quantizes_open_score_and_cut_without_relabelling_source() {
    let start = Point {
        x: 118.07932627003532,
        y: 122.49388753056235,
    };
    let end_point = Point {
        x: -37.353979896767186,
        y: -13.583265417006231,
    };
    let mut c = Controller::new();
    let id = c.create_line(start, end_point, 0).unwrap();
    for mode in [ProcessingMode::Score, ProcessingMode::Cut] {
        c.set_processing_mode(id, mode).unwrap();
        let compiled =
            compile_processing_document(c.document(), PlanarTranslation::document_coordinates())
                .unwrap();
        assert_eq!(compiled.items.len(), 1);
        assert_eq!(
            compiled.items[0].source,
            ScoreSource::Line {
                id,
                start,
                end_point,
                transform: Default::default(),
            }
        );
        assert_eq!(
            compiled.items[0].emitted_points,
            [
                Point {
                    x: 118.079,
                    y: 122.494,
                },
                Point {
                    x: 80.725,
                    y: 108.911,
                },
            ]
        );
        assert_eq!(compiled.items[0].emitted_points.len(), 2);
    }
}

#[test]
fn translation_refuses_loss_of_a_nonzero_line_axis_without_history_or_group_mutation() {
    let mut c = Controller::new();
    let line_id = c
        .create_line(Point { x: 0.0, y: 10.0 }, Point { x: 1e-20, y: 10.0 }, 0)
        .unwrap();
    let line = SelectionTarget::Shape { id: line_id };
    let line_only = c.document().clone();
    assert!(preview_target_translation(c.document(), line, 100.0, 0.0).is_err());
    assert!(c.translate_target(line, 100.0, 0.0).is_err());
    assert_eq!(c.document(), &line_only);
    assert!(c.undo(), "failed translation must not add history");
    assert!(c.document().shapes.is_empty());
    assert!(c.redo());
    assert_eq!(c.document(), &line_only);

    let rect_id = c.add_rectangle(40.0, 40.0, 10.0, 10.0).unwrap();
    let group_id = c
        .group_targets(&[line, SelectionTarget::Shape { id: rect_id }])
        .unwrap()
        .group_id;
    let group = SelectionTarget::Group { id: group_id };
    let grouped = c.document().clone();
    assert!(preview_targets_translation(c.document(), &[group], 100.0, 0.0).is_err());
    assert!(c.translate_targets(&[group], 100.0, 0.0).is_err());
    assert_eq!(c.document(), &grouped);
    assert!(c.undo(), "failed group translation must not add history");
    assert_eq!(c.document().groups.len(), 0);
    assert_eq!(c.document().shapes.len(), 2);

    let mut representable = Controller::new();
    let id = representable
        .create_line(Point { x: 20.0, y: 30.0 }, Point { x: -5.0, y: 10.0 }, 0)
        .unwrap();
    assert!(
        representable
            .translate_target(SelectionTarget::Shape { id }, 100.0, 0.0)
            .unwrap()
    );
    let line = &representable.document().shapes[0];
    assert_eq!(
        line.world_line_endpoints().unwrap(),
        [Point { x: 120., y: 30. }, Point { x: 115., y: 40. }]
    );
    assert_eq!(line.world_line_delta().unwrap(), Point { x: -5., y: 10. });
    assert!(
        matches!(line,Shape::Line{start,end_point,..} if *start==Point{x:20.,y:30.} && *end_point==Point{x:-5.,y:10.})
    );
}

#[test]
fn private_token_kind_guards_and_pending_effects_preserve_one_commit() {
    let h_owner = lasercraft::session::SessionOwner::new().unwrap();
    let h = h_owner.client();
    let m = h.metadata();
    let epoch = h.editor().vector.selection_epoch;
    let t = h
        .begin_shape_draw(ShapeDrawKind::Line, &m.document_id, m.revision, epoch)
        .unwrap();
    assert!(
        h.finish_shape_draw(t.clone(), 10.0, 10.0, 20.0, 20.0)
            .is_err()
    );
    for action in [
        "save_file",
        "new_document",
        "create_line",
        "marking_begin",
        "prepare_job",
    ] {
        let reply = h.request(LiveRequest {
            action: action.into(),
            arguments: wellformed(action),
            expected_document_id: Some(m.document_id.clone()),
            expected_revision: Some(m.revision),
            discard_document_id: None,
        });
        assert_eq!(reply.code.as_deref(), Some("unfinished_line"), "{action}");
    }
    let observed = h.request(LiveRequest {
        action: "document".into(),
        arguments: json!({}),
        expected_document_id: None,
        expected_revision: None,
        discard_document_id: None,
    });
    assert!(observed.ok);
    let id = h
        .finish_line_draw(
            t.clone(),
            Point { x: 50.0, y: 60.0 },
            Point { x: -20.0, y: 0.0 },
        )
        .unwrap();
    assert!(
        h.finish_line_draw(t, Point { x: 50.0, y: 60.0 }, Point { x: -20.0, y: 0.0 })
            .is_err()
    );
    assert_eq!(h.metadata().revision, m.revision + 1);
    assert_eq!(
        h.editor().vector.selection,
        Some(SelectionTarget::Shape { id })
    );
}
