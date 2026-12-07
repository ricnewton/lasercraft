use lasercraft::{
    model::{
        Document, MAX_POINTS, Point, ProcessSettings, ProcessingAssignment, ProcessingMode, Shape,
    },
    score::{
        PlanarTranslation, ScoreError, ScoreSettings, ScoreSource, compile_score_document,
        compile_score_path,
    },
};

const BASE: ScoreSettings = ScoreSettings {
    power_percent: 1.0,
    speed_mm_s: 20.0,
};
fn path(points: &[(f64, f64)]) -> Shape {
    Shape::Path {
        id: 1,
        points: points.iter().map(|&(x, y)| Point { x, y }).collect(),
        transform: Default::default(),
    }
}

#[test]
fn retained_open_vector_oracle_matches_both_sources_without_closure() {
    let oracle: serde_json::Value = serde_json::from_str(include_str!(
        "../tests/fixtures/specs/draft/fixtures/JOB-003/open-vector-score.json"
    ))
    .unwrap();
    assert_eq!(
        oracle["schema"],
        "JOB-003-open-vector-score-motion-oracle-v1"
    );
    let records = oracle["motion"]["records"].as_array().unwrap();
    assert_eq!(records.len(), 5);
    let translation = PlanarTranslation::explicit_offline(29.0, 0.0);
    for representation in ["canvas", "sourceSvg"] {
        let mut doc = Document::default();
        for (index, label) in ["L", "H"].into_iter().enumerate() {
            let vertices = if representation == "canvas" {
                &oracle["objects"][label]["canvas"]["dPathVerticesMm"]
            } else {
                &oracle["sourceSvg"][index]["pathVerticesMm"]
            };
            let points = vertices
                .as_array()
                .unwrap()
                .iter()
                .map(|xy| Point {
                    x: xy[0].as_f64().unwrap(),
                    y: xy[1].as_f64().unwrap(),
                })
                .collect();
            doc.shapes.push(Shape::Path {
                id: (index + 1) as u64,
                points,
                transform: Default::default(),
            });
        }
        doc.processing_settings.push(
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
        );
        doc.initialize_vector_bindings();
        let result = compile_score_document(&doc, translation).unwrap();
        assert_eq!(result.items.len(), 2);
        assert_eq!(
            result
                .items
                .iter()
                .map(|item| item.source.id())
                .collect::<Vec<_>>(),
            vec![1, 2]
        );
        assert!(matches!(&result.items[0].source, ScoreSource::Path { .. }));
        assert!(matches!(&result.items[1].source, ScoreSource::Path { .. }));
        assert!(!result.machine_sequence_verified);
        for (index, label) in ["L", "H"].into_iter().enumerate() {
            let item = &result.items[index];
            let expected: Vec<_> = records
                .iter()
                .filter(|record| record["object"] == label)
                .collect();
            assert_eq!(item.emitted_points.len(), expected.len());
            assert_eq!(item.motion_body.lines().count(), expected.len());
            assert_eq!(
                item.motion_body
                    .lines()
                    .filter(|line| line.starts_with("G1 "))
                    .count(),
                expected.len() - 1
            );
            assert_ne!(item.emitted_points.first(), item.emitted_points.last());
            for (point, record) in item.emitted_points.iter().zip(expected.iter()) {
                assert_eq!(point.x, record["x"].as_f64().unwrap());
                assert_eq!(point.y, record["y"].as_f64().unwrap());
                // The observed JOB-003 rounded delta is zero at every endpoint;
                // this does not imply universal native precision equivalence.
                assert_eq!(record["signedDeltaFromRoundSvgMinusTransformMm"]["dx"], 0.0);
                assert_eq!(record["signedDeltaFromRoundSvgMinusTransformMm"]["dy"], 0.0);
            }
            assert_eq!(
                item.normalized_power_s,
                expected[1]["explicitS"].as_f64().unwrap()
            );
            assert_eq!(
                item.normalized_feed_f,
                expected[1]["explicitF"].as_f64().unwrap()
            );
            assert_eq!(item.motion_body.matches(" S").count(), 1);
            assert_eq!(item.motion_body.matches(" F").count(), 1);
        }
        assert_eq!(
            result.items[0].motion_body,
            "G0 X10.865 Y39.865\nG1 X70.846 Y39.865 S20 F1800\nG1 X70.846 Y79.853\n"
        );
        assert_eq!(
            result.items[1].motion_body,
            "G0 X110.834 Y120.179\nG1 X150.821 Y120.179 S10 F1200\n"
        );
    }
}

#[test]
fn open_polyline_policy_preserves_direction_intermediate_points_and_negative_translation() {
    let cases = [
        (
            vec![(1.0, 1.0), (2.0, 2.0)],
            "G0 X-2.000 Y1.000\nG1 X-1.000 Y2.000 S10 F1200\n",
        ),
        (
            vec![(1.0, 1.0), (1.0, 2.0)],
            "G0 X-2.000 Y1.000\nG1 X-2.000 Y2.000 S10 F1200\n",
        ),
        (
            vec![(1.0, 1.0), (2.0, 1.0), (3.0, 1.0)],
            "G0 X-2.000 Y1.000\nG1 X-1.000 Y1.000 S10 F1200\nG1 X0.000 Y1.000\n",
        ),
        (
            vec![(3.0, 1.0), (2.0, 1.0), (1.0, 1.0)],
            "G0 X0.000 Y1.000\nG1 X-1.000 Y1.000 S10 F1200\nG1 X-2.000 Y1.000\n",
        ),
    ];
    for (vertices, body) in cases {
        let result = compile_score_path(
            &path(&vertices),
            BASE,
            PlanarTranslation::explicit_offline(3.0, 0.0),
        )
        .unwrap();
        assert_eq!(result.motion_body, body);
        assert_eq!(result.source.points_mm.len(), vertices.len());
    }
}

#[test]
fn invalid_paths_fail_atomically_and_point_cap_is_explicit() {
    let translation = PlanarTranslation::document_coordinates();
    let invalid = [
        (
            path(&[(1.0, 1.0), (2.0, 2.0), (1.0, 1.0)]),
            ScoreError::UnsupportedClosedPath,
        ),
        (
            path(&[(1.0, 1.0), (1.0, 1.0)]),
            ScoreError::UnsupportedClosedPath,
        ),
        (
            path(&[(1.0, 1.0), (1.0004, 1.0)]),
            ScoreError::QuantizedSegmentCollapse,
        ),
        (
            path(&[(f64::NAN, 1.0), (2.0, 2.0)]),
            ScoreError::InvalidPathGeometry,
        ),
    ];
    for (shape, error) in invalid {
        let before = format!("{shape:?}");
        assert_eq!(compile_score_path(&shape, BASE, translation), Err(error));
        assert_eq!(format!("{shape:?}"), before);
    }
    assert_eq!(
        compile_score_path(
            &path(&[(1.0, 1.0), (2.0, 2.0), (2.0, 2.0)]),
            BASE,
            translation
        ),
        Err(ScoreError::InvalidPathGeometry)
    );
    assert_eq!(
        compile_score_path(
            &path(&[(f64::MAX, 1.0), (2.0, 2.0)]),
            BASE,
            PlanarTranslation::explicit_offline(-f64::MAX, 0.0)
        ),
        Err(ScoreError::ArithmeticOverflow)
    );
    assert_eq!(
        compile_score_path(&path(&[(1.0, 1.0)]), BASE, translation),
        Err(ScoreError::InvalidPathGeometry)
    );
    let max_points = Shape::Path {
        id: 1,
        points: (0..MAX_POINTS)
            .map(|n| Point {
                x: n as f64 / 10.0,
                y: 1.0,
            })
            .collect(),
        transform: Default::default(),
    };
    assert_eq!(
        compile_score_path(&max_points, BASE, translation)
            .unwrap()
            .emitted_points
            .len(),
        MAX_POINTS
    );
    let over_cap = Shape::Path {
        id: 1,
        points: (0..=MAX_POINTS)
            .map(|n| Point {
                x: n as f64 / 10.0,
                y: 1.0,
            })
            .collect(),
        transform: Default::default(),
    };
    assert_eq!(
        compile_score_path(&over_cap, BASE, translation),
        Err(ScoreError::InvalidPathGeometry)
    );
    let ordinary = path(&[(1.0, 1.0), (2.0, 2.0)]);
    for bad_settings in [
        ScoreSettings {
            power_percent: f64::NAN,
            speed_mm_s: 20.0,
        },
        ScoreSettings {
            power_percent: 101.0,
            speed_mm_s: 20.0,
        },
        ScoreSettings {
            power_percent: 1.0,
            speed_mm_s: 0.0,
        },
        ScoreSettings {
            power_percent: 1.0,
            speed_mm_s: f64::INFINITY,
        },
    ] {
        assert_eq!(
            compile_score_path(&ordinary, bad_settings, translation),
            Err(ScoreError::InvalidSettings)
        );
    }
    assert_eq!(
        compile_score_path(
            &ordinary,
            ScoreSettings {
                power_percent: 1.0,
                speed_mm_s: 1e307
            },
            translation
        ),
        Err(ScoreError::ArithmeticOverflow)
    );
    assert_eq!(
        compile_score_path(
            &ordinary,
            BASE,
            PlanarTranslation {
                x_offset_mm: 1.0,
                y_offset_mm: 0.0,
                provenance: lasercraft::score::TranslationProvenance::DocumentCoordinates
            }
        ),
        Err(ScoreError::InvalidTranslation)
    );
    assert_eq!(
        compile_score_path(
            &ordinary,
            BASE,
            PlanarTranslation::explicit_offline(f64::NAN, 0.0)
        ),
        Err(ScoreError::InvalidTranslation)
    );
}

#[test]
fn mixed_document_keeps_every_independent_edge_and_uses_stored_settings() {
    let mut doc = Document::default();
    doc.shapes.push(Shape::Rectangle {
        reflection: Default::default(),
        corners: Default::default(),
        transform: Default::default(),
        id: 1,
        x: 1.0,
        y: 1.0,
        width: 2.0,
        height: 3.0,
    });
    doc.shapes.push(Shape::Path {
        id: 2,
        points: vec![
            Point { x: 10.0, y: 10.0 },
            Point { x: 20.0, y: 10.0 },
            Point { x: 20.0, y: 30.0 },
        ],
        transform: Default::default(),
    });
    doc.shapes.push(Shape::Path {
        id: 3,
        points: vec![Point { x: 40.0, y: 50.0 }, Point { x: 60.0, y: 50.0 }],
        transform: Default::default(),
    });
    doc.processing_settings.push(
        ProcessingAssignment {
            shape_id: 2,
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
    );
    doc.initialize_vector_bindings();
    let before = doc.clone();
    let result = compile_score_document(&doc, PlanarTranslation::document_coordinates()).unwrap();
    assert_eq!(doc, before);
    assert_eq!(
        result
            .items
            .iter()
            .map(|item| item.source.id())
            .collect::<Vec<_>>(),
        vec![1, 2, 3]
    );
    assert_eq!(
        result
            .items
            .iter()
            .map(|item| item.motion_body.lines().count())
            .collect::<Vec<_>>(),
        vec![5, 3, 2]
    );
    assert_eq!(result.items[1].normalized_power_s, 20.0);
    assert_eq!(result.items[1].normalized_feed_f, 1800.0);
    assert_eq!(result.items[2].normalized_power_s, 10.0);
    assert_eq!(result.items[2].normalized_feed_f, 1200.0);
    assert_eq!(result.total_path_length_mm, 10.0 + 30.0 + 20.0);
    assert_eq!(
        result.items[1].motion_body,
        "G0 X10.000 Y10.000\nG1 X20.000 Y10.000 S20 F1800\nG1 X20.000 Y30.000\n"
    );
    let json = serde_json::to_value(&result).unwrap();
    assert_eq!(json["items"][0]["source"]["kind"], "rectangle");
    assert_eq!(json["items"][1]["source"]["kind"], "path");
    assert_eq!(
        serde_json::from_value::<lasercraft::score::ScoreDocumentPreview>(json).unwrap(),
        result
    );
}
