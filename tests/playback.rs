use lasercraft::{
    Controller,
    job::{MaterialCategory, PlanarJobContext, PlanarSetupProfile},
    model::{Document, Point, ProcessSettings, ProcessingAssignment, ProcessingMode, Shape},
    playback::{MAX_PLAYBACK_VERTICES, PLAYBACK_SPEEDS, PlaybackCommand, PlaybackMode},
    score::PlanarTranslation,
};
use serde_json::{Value, json};
fn context() -> PlanarJobContext {
    PlanarJobContext {
        profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
        material_category: MaterialCategory::Plastic,
        translation: PlanarTranslation::explicit_offline(29.0, 0.0),
        manual_distance_mm: Some(10.0),
    }
}
fn controller() -> Controller {
    let mut controller = Controller::new();
    controller
        .load_json(&job004_document().to_json().unwrap())
        .unwrap();
    controller
}
fn command(
    controller: &mut Controller,
    command: PlaybackCommand,
) -> Option<lasercraft::playback::PlaybackSnapshot> {
    let state = controller.get_prepared_preview().unwrap();
    controller
        .control_prepared_preview(&state.generation, state.control_revision, command)
        .unwrap()
}
fn job004_document() -> Document {
    let fixture: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/specs/draft/fixtures/JOB-004/score-cut-repeat.json"
    ))
    .unwrap();
    let mut d = Document::default();
    let vertices = fixture["objects"]["L"]["canvas"]["sourcePathVerticesMm"]
        .as_array()
        .unwrap();
    d.shapes.push(Shape::Path {
        id: 1,
        points: vertices
            .iter()
            .map(|point| Point {
                x: point[0].as_f64().unwrap(),
                y: point[1].as_f64().unwrap(),
            })
            .collect(),
        transform: Default::default(),
    });
    let bounds = &fixture["objects"]["C"]["canvas"]["boundsMm"];
    d.shapes.push(Shape::Rectangle {
        reflection: Default::default(),
        corners: Default::default(),
        transform: Default::default(),
        id: 2,
        x: bounds["x"].as_f64().unwrap(),
        y: bounds["y"].as_f64().unwrap(),
        width: bounds["width"].as_f64().unwrap(),
        height: bounds["height"].as_f64().unwrap(),
    });
    for (id, label, mode) in [
        (1, "L", ProcessingMode::Score),
        (2, "C", ProcessingMode::Cut),
    ] {
        let profile = &fixture["objects"][label]["displayedSettings"];
        let value = Some(ProcessSettings {
            power_percent: profile["powerPercent"].as_f64().unwrap(),
            speed_mm_s: profile["speedMmPerSecond"].as_f64().unwrap(),
            passes: profile["passes"].as_u64().unwrap() as u8,
            cut_options: Default::default(),
        });
        d.processing_settings.push(
            ProcessingAssignment {
                shape_id: id,
                active_mode: mode,
                score: if mode == ProcessingMode::Score {
                    value
                } else {
                    None
                },
                cut: if mode == ProcessingMode::Cut {
                    value
                } else {
                    None
                },
            }
            .into(),
        );
    }
    d
}

#[test]
fn exact_parser_records_and_independent_rendered_distance() {
    let mut controller = controller();
    controller.begin_prepared_preview(context()).unwrap();
    let local = controller.prepared_preview_local().unwrap();
    let parser: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/specs/draft/fixtures/JOB-011/parser-observation.json"
    ))
    .unwrap();
    let renderer: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/specs/draft/fixtures/JOB-011/render-distance-reference.json"
    ))
    .unwrap();
    let rows = parser["rows"].as_array().unwrap();
    assert_eq!(local.timeline.vertices.len(), 27);
    for ((vertex, row), render) in local
        .timeline
        .vertices
        .iter()
        .zip(rows)
        .zip(renderer["rows"].as_array().unwrap())
    {
        assert_eq!(vertex.line_number, row["line"].as_u64().unwrap() as usize);
        assert_eq!(vertex.travel, row["G"] == "0");
        assert_eq!(vertex.style_token, row["power"].as_f64().unwrap());
        assert_eq!(
            vertex.position.x,
            (row["point"][0].as_f64().unwrap() as f32) as f64
        );
        assert_eq!(
            vertex.position.y,
            (row["point"][1].as_f64().unwrap() as f32) as f64
        );
        assert_eq!(vertex.position.z, 0.0);
        assert!(
            (vertex.cumulative_distance - render["viewerDistance"].as_f64().unwrap()).abs() < 1e-10
        );
    }
    assert!((local.timeline.total_distance_mm - 792.4311244550873).abs() < 1e-10);
    assert_eq!(
        local
            .timeline
            .vertices
            .iter()
            .filter(|v| v.object_id == Some(1))
            .map(|v| v.pass_index)
            .collect::<Vec<_>>(),
        vec![
            Some(0),
            Some(0),
            Some(0),
            Some(0),
            Some(0),
            Some(1),
            Some(1),
            Some(1)
        ]
    );
    assert!(serde_json::to_vec(&local.snapshot).unwrap().len() < 16 * 1024);
}
#[test]
fn strict_controls_stale_atomic_and_document_unchanged() {
    let mut controller = controller();
    let before = controller.json().unwrap();
    let first = controller.begin_prepared_preview(context()).unwrap();
    assert_eq!(first.mode, PlaybackMode::Artwork);
    assert_eq!(
        controller
            .control_prepared_preview(&first.generation, 0, PlaybackCommand::Play)
            .unwrap_err()
            .code,
        "invalid_preview_mode"
    );
    let state = command(&mut controller, PlaybackCommand::ShowPath).unwrap();
    assert_eq!(state.control_revision, 1);
    assert_eq!(
        command(&mut controller, PlaybackCommand::ShowPath).unwrap(),
        state
    );
    for value in [f64::NAN, f64::INFINITY, -1.0, state.total_distance_mm + 1.0] {
        assert!(
            controller
                .control_prepared_preview(
                    &state.generation,
                    state.control_revision,
                    PlaybackCommand::Seek { distance_mm: value }
                )
                .is_err()
        );
        assert_eq!(controller.get_prepared_preview().unwrap(), state);
    }
    assert!(
        controller
            .control_prepared_preview("old", state.control_revision, PlaybackCommand::Play)
            .is_err()
    );
    assert!(
        controller
            .control_prepared_preview(&state.generation, 0, PlaybackCommand::Play)
            .is_err()
    );
    for speed in PLAYBACK_SPEEDS {
        let state = command(
            &mut controller,
            PlaybackCommand::SetSpeed { multiplier: speed },
        )
        .unwrap();
        assert_eq!(state.speed_multiplier, speed);
    }
    let end = command(
        &mut controller,
        PlaybackCommand::Seek {
            distance_mm: state.total_distance_mm,
        },
    )
    .unwrap();
    assert!(!end.playing);
    assert_eq!(end.position.unwrap().x, 0.0);
    let trajectory = command(
        &mut controller,
        PlaybackCommand::SetTrajectory { visible: false },
    )
    .unwrap();
    assert_eq!(trajectory.total_distance_mm, state.total_distance_mm);
    assert_eq!(controller.json().unwrap(), before);
    assert!(command(&mut controller, PlaybackCommand::Close).is_none());
    assert!(controller.get_prepared_preview().is_none());
    assert_eq!(
        controller
            .control_prepared_preview(&state.generation, 0, PlaybackCommand::Pause)
            .unwrap_err()
            .code,
        "no_prepared_preview"
    );
    assert!(serde_json::from_value::<PlaybackCommand>(json!({"kind":"play","extra":1})).is_err());
    assert!(
        serde_json::from_value::<PlaybackCommand>(json!({"kind":"seek","distance_mm":1,"extra":1}))
            .is_err()
    );
}
#[test]
fn failed_begin_preserves_owner_and_edits_undo_vector_invalidate() {
    let mut controller = controller();
    let initial = controller.begin_prepared_preview(context()).unwrap();
    let mut invalid = context();
    invalid.manual_distance_mm = None;
    assert!(controller.begin_prepared_preview(invalid).is_err());
    assert_eq!(controller.get_prepared_preview().unwrap(), initial);
    controller.add_rectangle(10.0, 10.0, 5.0, 5.0).unwrap();
    assert!(controller.get_prepared_preview().is_none());
    controller.undo();
    assert!(controller.get_prepared_preview().is_none());
    controller.begin_prepared_preview(context()).unwrap();
    controller.vector_begin().unwrap();
    assert!(controller.get_prepared_preview().is_none());
    assert_eq!(
        controller
            .begin_prepared_preview(context())
            .unwrap_err()
            .code,
        "unfinished_vector"
    );
}
#[test]
fn upstream_resource_cap_rejects_atomically_and_ten_passes_are_indexed() {
    let mut controller = Controller::new();
    let mut document = Document::default();
    document.shapes.push(Shape::Path {
        id: 1,
        points: (0..1024)
            .map(|i| Point {
                x: 1.001 + (i % 2) as f64,
                y: 1.001 + (i % 3) as f64,
            })
            .collect(),
        transform: Default::default(),
    });
    document.processing_settings.push(
        ProcessingAssignment {
            shape_id: 1,
            active_mode: ProcessingMode::Score,
            score: Some(ProcessSettings {
                power_percent: 2.0,
                speed_mm_s: 30.0,
                passes: 10,
                cut_options: Default::default(),
            }),
            cut: None,
        }
        .into(),
    );
    for id in 2..=27 {
        let Shape::Path { points, .. } = &document.shapes[0] else {
            unreachable!()
        };
        document.shapes.push(Shape::Path {
            id,
            points: points.clone(),
            transform: Default::default(),
        });
        let mut assignment = document.processing_settings[0].clone();
        assignment.shape_id = id;
        document.processing_settings.push(assignment);
    }
    document.initialize_vector_bindings();
    controller.load_json(&document.to_json().unwrap()).unwrap();
    assert_eq!(
        controller
            .begin_prepared_preview(context())
            .unwrap_err()
            .code,
        "resource_limit"
    );
    assert!(controller.get_prepared_preview().is_none());
    document.shapes.truncate(1);
    document.processing_settings.truncate(1);
    if let Shape::Path { points, .. } = &mut document.shapes[0] {
        points.truncate(3);
    }
    document.initialize_vector_bindings();
    controller.load_json(&document.to_json().unwrap()).unwrap();
    controller.begin_prepared_preview(context()).unwrap();
    let view = controller.prepared_preview_local().unwrap();
    assert!(view.timeline.vertices.len() < MAX_PLAYBACK_VERTICES);
    assert!(
        view.timeline
            .vertices
            .iter()
            .any(|v| v.pass_index == Some(9))
    );
}
#[test]
fn zero_power_work_is_retained_without_invalid_factor() {
    let mut document = job004_document();
    document.processing_settings[0].score.settings.power_percent = 0.0;
    let mut controller = Controller::new();
    document.initialize_vector_bindings();
    controller.load_json(&document.to_json().unwrap()).unwrap();
    controller.begin_prepared_preview(context()).unwrap();
    let view = controller.prepared_preview_local().unwrap();
    assert!(
        view.timeline
            .vertices
            .iter()
            .any(|v| !v.travel && v.style_token == 0.0)
    );
}

#[test]
fn selection_noop_and_read_only_prepare_keep_owner_but_redo_closes_it() {
    let mut controller = controller();
    controller.begin_prepared_preview(context()).unwrap();
    let state = controller.get_prepared_preview().unwrap();
    controller
        .select_target(Some(lasercraft::composition::SelectionTarget::Shape {
            id: 1,
        }))
        .unwrap();
    let settings = controller.processing_settings(1).unwrap().score;
    assert!(
        !controller
            .set_process_settings(1, ProcessingMode::Score, settings)
            .unwrap()
    );
    controller.prepare_job(context()).unwrap();
    assert_eq!(controller.get_prepared_preview().unwrap(), state);
    controller.add_rectangle(10.0, 10.0, 5.0, 5.0).unwrap();
    assert!(controller.undo());
    controller.begin_prepared_preview(context()).unwrap();
    assert!(controller.redo());
    assert!(controller.get_prepared_preview().is_none());
}
#[test]
fn retained_curve_timeline_uses_compiler_samples_and_restores_source_offsets() {
    use lasercraft::curves::{CurveGeometry, CurveSegment, CurveTransform};
    let mut document = Document::default();
    document.shapes.push(Shape::CurvePath {
        id: 1,
        geometry: CurveGeometry {
            start: Point { x: 40.0, y: 40.0 },
            segments: vec![CurveSegment::Quadratic {
                control: Point { x: 80.0, y: 90.0 },
                to: Point { x: 120.0, y: 40.0 },
            }],
        },
        transform: CurveTransform::default(),
    });
    let mut controller = Controller::new();
    document.initialize_vector_bindings();
    controller.load_json(&document.to_json().unwrap()).unwrap();
    let prepared = controller.prepare_job(context()).unwrap();
    assert!(
        prepared.processing.items[0]
            .as_vector()
            .unwrap()
            .curve_approximation
            .is_some()
    );
    controller.begin_prepared_preview(context()).unwrap();
    let view = controller.prepared_preview_local().unwrap();
    assert_eq!(*view.source, document);
    assert_eq!(view.timeline.vertices[0].position.x, 40.0);
    let work = view
        .timeline
        .vertices
        .iter()
        .filter(|v| !v.travel && v.object_id == Some(1))
        .collect::<Vec<_>>();
    let expected = &prepared.processing.items[0]
        .as_vector()
        .unwrap()
        .emitted_points;
    assert_eq!(work.len(), expected.len() - 1);
    for (vertex, point) in work.iter().zip(expected.iter().skip(1)) {
        assert_eq!(vertex.position.x, ((point.x + 29.0) as f32) as f64);
        assert_eq!(vertex.position.y, (point.y as f32) as f64);
    }
}
