use lasercraft::{
    model::{Document, Point, ProcessSettings, ProcessingAssignment, ProcessingMode, Shape},
    score::{
        PlanarTranslation, ScoreDocumentError, ScoreError, ScoreSettings, compile_score_document,
    },
};

fn two_rectangles() -> Document {
    Document {
        shapes: vec![
            Shape::Rectangle {
                reflection: Default::default(),
                corners: Default::default(),
                transform: Default::default(),
                id: 1,
                x: 50.371,
                y: 50.032,
                width: 50.831,
                height: 30.498,
            },
            Shape::Rectangle {
                reflection: Default::default(),
                corners: Default::default(),
                transform: Default::default(),
                id: 2,
                x: 148.645,
                y: 109.335,
                width: 40.665,
                height: 20.332,
            },
        ],
        processing_settings: vec![
            ProcessingAssignment {
                shape_id: 1,
                active_mode: ProcessingMode::Score,
                score: Some(ProcessSettings {
                    power_percent: 2.0,
                    speed_mm_s: 30.0,
                    passes: 1,
                    cut_options: Default::default(),
                }),
                cut: None,
            }
            .into(),
        ],
        ..Document::default()
    }
    .with_vector_bindings()
}

#[test]
fn normalized_two_object_outlines_are_independent_without_claiming_machine_order() {
    let document = two_rectangles();
    let before = document.clone();
    let translation = PlanarTranslation::explicit_offline(29.0, 0.0);
    let preview = compile_score_document(&document, translation).unwrap();
    assert_eq!(document, before);
    let serialized = serde_json::to_value(&preview).unwrap();
    assert_eq!(serialized["mode"], "offline_score_document");
    assert_eq!(serialized["ordering"], "document_order");
    assert_eq!(serialized["machine_sequence_verified"], false);
    assert!(serialized.get("motion_body").is_none());
    assert_eq!(
        preview
            .items
            .iter()
            .map(|item| item.source.id())
            .collect::<Vec<_>>(),
        vec![1, 2]
    );
    let a = &preview.items[0];
    let b = &preview.items[1];
    assert_eq!(a.normalized_power_s, 20.0);
    assert_eq!(a.normalized_feed_f, 1800.0);
    assert_eq!(b.normalized_power_s, 10.0);
    assert_eq!(b.normalized_feed_f, 1200.0);
    assert_eq!(
        a.emitted_points,
        [
            Point {
                x: 21.371,
                y: 50.032
            },
            Point {
                x: 72.202,
                y: 50.032
            },
            Point {
                x: 72.202,
                y: 80.530
            },
            Point {
                x: 21.371,
                y: 80.530
            },
            Point {
                x: 21.371,
                y: 50.032
            },
        ]
    );
    assert_eq!(
        b.emitted_points,
        [
            Point {
                x: 119.645,
                y: 109.335
            },
            Point {
                x: 160.310,
                y: 109.335
            },
            Point {
                x: 160.310,
                y: 129.667
            },
            Point {
                x: 119.645,
                y: 129.667
            },
            Point {
                x: 119.645,
                y: 109.335
            },
        ]
    );
    assert!(a.motion_body.contains(" S20 F1800\n"));
    assert!(b.motion_body.contains(" S10 F1200\n"));
    assert_eq!(a.motion_body.lines().count(), 5);
    assert_eq!(b.motion_body.lines().count(), 5);
    assert!((preview.total_path_length_mm - 284.652).abs() < 1e-9);
    assert_eq!(
        serde_json::from_value::<lasercraft::score::ScoreDocumentPreview>(serialized).unwrap(),
        preview
    );
}

#[test]
fn both_retained_two_object_oracles_match_each_object_with_stated_precision_limit() {
    let mut outputs = Vec::new();
    for fixture in [
        include_str!("../tests/fixtures/specs/draft/fixtures/JOB-002/far-then-near-input.json"),
        include_str!("../tests/fixtures/specs/draft/fixtures/JOB-002/near-then-far-input.json"),
    ] {
        let oracle: serde_json::Value = serde_json::from_str(fixture).unwrap();
        assert_eq!(
            oracle["schema"],
            "JOB-002-two-object-score-motion-oracle-v1"
        );
        let order = oracle["orders"]["parserSource"].as_array().unwrap();
        let mut document = Document::default();
        for label in order {
            let label = label.as_str().unwrap();
            let id = if label == "A" { 1 } else { 2 };
            let source = &oracle["objects"][label]["sourceRectMm"];
            document.shapes.push(Shape::Rectangle {
                reflection: Default::default(),
                corners: Default::default(),
                transform: Default::default(),
                id,
                x: source["x"].as_f64().unwrap(),
                y: source["y"].as_f64().unwrap(),
                width: source["width"].as_f64().unwrap(),
                height: source["height"].as_f64().unwrap(),
            });
            let displayed = &oracle["objects"][label]["displayedSettings"];
            let settings = ScoreSettings {
                power_percent: displayed["powerPercent"].as_f64().unwrap(),
                speed_mm_s: displayed["speedMmPerSecond"].as_f64().unwrap(),
            };
            if settings.power_percent != 1.0 || settings.speed_mm_s != 20.0 {
                document.processing_settings.push(
                    ProcessingAssignment {
                        shape_id: id,
                        active_mode: ProcessingMode::Score,
                        score: Some(ProcessSettings {
                            power_percent: settings.power_percent,
                            speed_mm_s: settings.speed_mm_s,
                            passes: 1,
                            cut_options: Default::default(),
                        }),
                        cut: None,
                    }
                    .into(),
                );
            }
        }
        let transform = oracle["manifest"]["transform"].as_array().unwrap();
        assert_eq!(transform[0]["factor"], 1);
        assert_eq!(transform[1]["factor"], 1);
        let translation = PlanarTranslation::explicit_offline(
            transform[0]["offset"].as_f64().unwrap(),
            transform[1]["offset"].as_f64().unwrap(),
        );
        document.initialize_vector_bindings();
        let preview = compile_score_document(&document, translation).unwrap();
        assert_eq!(
            preview
                .items
                .iter()
                .map(|item| item.source.id())
                .collect::<Vec<_>>(),
            order
                .iter()
                .map(|label| if label == "A" { 1 } else { 2 })
                .collect::<Vec<_>>()
        );
        let records = oracle["motion"]["records"].as_array().unwrap();
        for item in &preview.items {
            let label = if item.source.id() == 1 { "A" } else { "B" };
            let expected = records
                .iter()
                .filter(|record| record["object"] == label)
                .collect::<Vec<_>>();
            assert_eq!(expected.len(), 5);
            let deltas = oracle["motion"]["blocks"][label]["deltasFromRoundSourceMinusOffsetMm"]
                .as_array()
                .unwrap();
            let expected_dx = if label == "A" {
                [0.0; 5]
            } else {
                [0.001, 0.0, 0.0, 0.001, 0.001]
            };
            for (index, (point, record)) in
                item.emitted_points.iter().zip(expected.iter()).enumerate()
            {
                let dx = deltas[index]["dx"].as_f64().unwrap();
                let dy = deltas[index]["dy"].as_f64().unwrap();
                assert!((dx - expected_dx[index]).abs() < 1e-12);
                assert_eq!(dy, 0.0);
                // The only retained discrepancy is the three B-left X values.
                // Do not promote this fixture delta to a general rounding rule.
                if dx == 0.0 {
                    assert_eq!(point.x, record["x"].as_f64().unwrap());
                } else {
                    assert!((record["x"].as_f64().unwrap() - point.x - dx).abs() < 1e-9);
                }
                assert_eq!(point.y, record["y"].as_f64().unwrap());
            }
            assert_eq!(
                item.normalized_power_s,
                expected[1]["explicitS"].as_f64().unwrap()
            );
            assert_eq!(
                item.normalized_feed_f,
                expected[1]["explicitF"].as_f64().unwrap()
            );
        }
        outputs.push(preview);
    }
    assert_eq!(outputs[0].items[0].source.id(), 2);
    assert_eq!(outputs[1].items[0].source.id(), 1);
    assert_eq!(outputs[0].items[0], outputs[1].items[1]);
    assert_eq!(outputs[0].items[1], outputs[1].items[0]);
}

#[test]
fn local_document_order_reversal_preserves_per_id_outlines_and_settings() {
    let forward = two_rectangles();
    let translation = PlanarTranslation::explicit_offline(29.0, 0.0);
    let a_then_b = compile_score_document(&forward, translation).unwrap();
    let mut reversed = forward.clone();
    reversed.shapes.reverse();
    let b_then_a = compile_score_document(&reversed, translation).unwrap();
    assert_eq!(
        b_then_a.items,
        a_then_b.items.iter().rev().cloned().collect::<Vec<_>>()
    );
    assert_eq!(b_then_a.total_path_length_mm, a_then_b.total_path_length_mm);
    assert_eq!(b_then_a.items[0].settings.power_percent, 1.0);
    assert_eq!(b_then_a.items[1].settings.power_percent, 2.0);
    let no_offset =
        compile_score_document(&forward, PlanarTranslation::document_coordinates()).unwrap();
    assert_eq!(
        no_offset.items[0].emitted_points[0],
        Point {
            x: 50.371,
            y: 50.032
        }
    );
    assert_eq!(
        no_offset.items[1].emitted_points[0],
        Point {
            x: 148.645,
            y: 109.335
        }
    );
    assert_eq!(
        no_offset.total_path_length_mm,
        a_then_b.total_path_length_mm
    );
}

#[test]
fn empty_invalid_and_later_unsupported_item_reject_whole_preview() {
    let empty = Document::default();
    assert_eq!(
        compile_score_document(&empty, PlanarTranslation::document_coordinates()),
        Err(ScoreDocumentError::EmptyDocument)
    );
    let mut mixed = two_rectangles();
    mixed.shapes.push(Shape::Path {
        id: 3,
        points: vec![
            Point { x: 1.0, y: 1.0 },
            Point { x: 2.0, y: 2.0 },
            Point { x: 1.0, y: 1.0 },
        ],
        transform: Default::default(),
    });
    mixed.initialize_vector_bindings();
    let before = mixed.clone();
    assert_eq!(
        compile_score_document(&mixed, PlanarTranslation::document_coordinates()),
        Err(ScoreDocumentError::Item {
            id: 3,
            cause: ScoreError::UnsupportedClosedPath
        })
    );
    assert_eq!(mixed, before);

    let mut dangling = two_rectangles();
    dangling.processing_settings[0].shape_id = 99;
    assert_eq!(
        compile_score_document(&dangling, PlanarTranslation::document_coordinates()),
        Err(ScoreDocumentError::InvalidDocument)
    );
    let mut invalid_setting = two_rectangles();
    invalid_setting.processing_settings[0]
        .score
        .settings
        .speed_mm_s = f64::NAN;
    assert_eq!(
        compile_score_document(&invalid_setting, PlanarTranslation::document_coordinates()),
        Err(ScoreDocumentError::InvalidDocument)
    );
    let mut invalid_geometry = two_rectangles();
    if let Shape::Rectangle { width, .. } = &mut invalid_geometry.shapes[1] {
        *width = 0.0;
    }
    assert_eq!(
        compile_score_document(&invalid_geometry, PlanarTranslation::document_coordinates()),
        Err(ScoreDocumentError::InvalidDocument)
    );
    assert_eq!(
        compile_score_document(
            &two_rectangles(),
            PlanarTranslation::explicit_offline(f64::NAN, 0.0)
        ),
        Err(ScoreDocumentError::Item {
            id: 1,
            cause: ScoreError::InvalidTranslation
        })
    );
}
