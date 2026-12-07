use lasercraft::{
    model::{Point, Shape},
    score::{
        PlanarTranslation, ScoreError, ScoreSettings, TranslationProvenance,
        compile_score_rectangle,
    },
};

fn rectangle(x: f64, y: f64, width: f64, height: f64) -> Shape {
    Shape::Rectangle {
        reflection: Default::default(),
        corners: Default::default(),
        transform: Default::default(),
        id: 7,
        x,
        y,
        width,
        height,
    }
}

fn settings(power_percent: f64, speed_mm_s: f64) -> ScoreSettings {
    ScoreSettings {
        power_percent,
        speed_mm_s,
    }
}

#[test]
fn baseline_fixture_reconstructs_closed_body_without_job_commands() {
    let x = 50.031628411350084;
    let y = 50.03162841135008;
    let shape = rectangle(x, y, 150.0 - x, 99.84637628772819 - y);
    let original = shape.clone();
    let preview = compile_score_rectangle(
        &shape,
        settings(1.0, 20.0),
        PlanarTranslation::explicit_offline(29.0, 0.0),
    )
    .unwrap();
    assert_eq!(
        shape, original,
        "compilation must not mutate the document shape"
    );
    assert_eq!(preview.source.id, 7);
    assert_eq!(preview.normalized_power_s, 10.0);
    assert_eq!(preview.normalized_feed_f, 1200.0);
    assert_eq!(
        preview.translation.provenance,
        TranslationProvenance::ExplicitOfflineTranslation
    );
    assert_eq!(
        preview.emitted_points,
        [
            Point {
                x: 21.032,
                y: 50.032
            },
            Point {
                x: 121.0,
                y: 50.032
            },
            Point {
                x: 121.0,
                y: 99.846
            },
            Point {
                x: 21.032,
                y: 99.846
            },
            Point {
                x: 21.032,
                y: 50.032
            },
        ]
    );
    assert_eq!(
        preview.motion_body,
        "G0 X21.032 Y50.032\nG1 X121.000 Y50.032 S10 F1200\nG1 X121.000 Y99.846\nG1 X21.032 Y99.846\nG1 X21.032 Y50.032\n"
    );
    assert_eq!(preview.motion_body.lines().count(), 5);
    assert!(!preview.motion_body.contains(['M', '#', 'Z']));
}

#[test]
fn x_variation_and_document_coordinates_have_no_embedded_offset() {
    let x = 50.031628411350084;
    let y = 50.03162841135008;
    let width = 150.0 - x;
    let height = 99.84637628772819 - y;
    let first = compile_score_rectangle(
        &rectangle(x, y, width, height),
        settings(1.0, 20.0),
        PlanarTranslation::explicit_offline(29.0, 0.0),
    )
    .unwrap();
    let shifted = compile_score_rectangle(
        &rectangle(x + 10.0, y, width, height),
        settings(1.0, 20.0),
        PlanarTranslation::explicit_offline(29.0, 0.0),
    )
    .unwrap();
    for (a, b) in first.emitted_points.iter().zip(shifted.emitted_points) {
        assert!((b.x - a.x - 10.0).abs() < 1e-12);
        assert_eq!(b.y, a.y);
    }
    assert_eq!(first.normalized_power_s, shifted.normalized_power_s);
    assert_eq!(first.normalized_feed_f, shifted.normalized_feed_f);

    let document = compile_score_rectangle(
        &rectangle(x, y, width, height),
        settings(1.0, 20.0),
        PlanarTranslation::document_coordinates(),
    )
    .unwrap();
    assert_eq!(
        document.emitted_points[0],
        Point {
            x: 50.032,
            y: 50.032
        }
    );
    assert_eq!(
        document.emitted_points[1],
        Point {
            x: 150.0,
            y: 50.032
        }
    );
    assert_eq!(
        document.translation.provenance,
        TranslationProvenance::DocumentCoordinates
    );
}

#[test]
fn nondefault_settings_and_signed_translation_are_independent() {
    let preview = compile_score_rectangle(
        &rectangle(10.0, 20.0, 30.0, 40.0),
        settings(2.5, 7.25),
        PlanarTranslation::explicit_offline(-7.5, 3.25),
    )
    .unwrap();
    assert_eq!(preview.emitted_points[0], Point { x: 17.5, y: 16.75 });
    assert_eq!(preview.emitted_points[2], Point { x: 47.5, y: 56.75 });
    assert!(preview.motion_body.contains(" S25 F435\n"));
    assert_eq!(preview.normalized_power_s, 25.0);
    assert_eq!(preview.normalized_feed_f, 435.0);
    let zero = compile_score_rectangle(
        &rectangle(0.0, 0.0, 1.0, 1.0),
        settings(0.0, 1.0),
        PlanarTranslation::explicit_offline(0.0001, 0.0001),
    )
    .unwrap();
    assert_eq!(zero.emitted_points[0], Point { x: 0.0, y: 0.0 });
    assert!(zero.motion_body.starts_with("G0 X0.000 Y0.000\n"));
    assert!(zero.motion_body.contains(" S0 F60\n"));
    assert!(!zero.motion_body.contains("-0.000"));
}

#[test]
fn invalid_inputs_cannot_produce_partial_motion() {
    let path = Shape::Path {
        id: 1,
        points: vec![Point { x: 0.0, y: 0.0 }, Point { x: 1.0, y: 1.0 }],
        transform: Default::default(),
    };
    assert_eq!(
        compile_score_rectangle(
            &path,
            settings(1.0, 20.0),
            PlanarTranslation::document_coordinates()
        ),
        Err(ScoreError::UnsupportedShape)
    );
    for shape in [
        rectangle(f64::INFINITY, 0.0, 1.0, 1.0),
        rectangle(0.0, f64::NAN, 1.0, 1.0),
        rectangle(0.0, 0.0, 0.0, 1.0),
    ] {
        assert_eq!(
            compile_score_rectangle(
                &shape,
                settings(1.0, 20.0),
                PlanarTranslation::document_coordinates()
            ),
            Err(ScoreError::InvalidGeometry)
        );
    }
    for invalid in [
        settings(-1.0, 20.0),
        settings(101.0, 20.0),
        settings(f64::NAN, 20.0),
        settings(1.0, 0.0),
        settings(1.0, f64::INFINITY),
    ] {
        assert_eq!(
            compile_score_rectangle(
                &rectangle(1.0, 1.0, 1.0, 1.0),
                invalid,
                PlanarTranslation::document_coordinates()
            ),
            Err(ScoreError::InvalidSettings)
        );
    }
    for invalid in [
        PlanarTranslation {
            x_offset_mm: 1.0,
            y_offset_mm: 0.0,
            provenance: TranslationProvenance::DocumentCoordinates,
        },
        PlanarTranslation::explicit_offline(f64::NAN, 0.0),
        PlanarTranslation::explicit_offline(0.0, f64::INFINITY),
    ] {
        assert_eq!(
            compile_score_rectangle(&rectangle(1.0, 1.0, 1.0, 1.0), settings(1.0, 20.0), invalid),
            Err(ScoreError::InvalidTranslation)
        );
    }
    for shape in [
        rectangle(f64::MAX, 0.0, f64::MAX, 1.0),
        rectangle(f64::MAX, 0.0, 1.0, 1.0),
    ] {
        let translation = if matches!(shape, Shape::Rectangle { width, .. } if width == 1.0) {
            PlanarTranslation::explicit_offline(-f64::MAX, 0.0)
        } else {
            PlanarTranslation::document_coordinates()
        };
        let result = compile_score_rectangle(&shape, settings(1.0, 20.0), translation);
        assert_eq!(result, Err(ScoreError::ArithmeticOverflow));
    }
    assert_eq!(
        compile_score_rectangle(
            &rectangle(0.0, 0.0, 1.0, 1.0),
            settings(1.0, f64::MAX),
            PlanarTranslation::document_coordinates()
        ),
        Err(ScoreError::ArithmeticOverflow)
    );
    for shape in [
        rectangle(10.0001, 1.0, 0.0001, 1.0),
        rectangle(1.0, 10.0001, 1.0, 0.0001),
    ] {
        assert_eq!(
            compile_score_rectangle(
                &shape,
                settings(1.0, 20.0),
                PlanarTranslation::document_coordinates()
            ),
            Err(ScoreError::QuantizedCollapse)
        );
    }
}

#[test]
fn preview_is_deterministic_and_typed_decoding_rejects_unknown_fields() {
    let shape = rectangle(1.23456, 2.34567, 3.45678, 4.56789);
    let a = compile_score_rectangle(
        &shape,
        settings(12.5, 21.25),
        PlanarTranslation::document_coordinates(),
    )
    .unwrap();
    let b = compile_score_rectangle(
        &shape,
        settings(12.5, 21.25),
        PlanarTranslation::document_coordinates(),
    )
    .unwrap();
    assert_eq!(a, b);
    let json = serde_json::to_value(&a).unwrap();
    assert_eq!(
        serde_json::from_value::<lasercraft::score::ScorePreview>(json).unwrap(),
        a
    );
    assert!(
        serde_json::from_str::<ScoreSettings>(r#"{"power_percent":1,"speed_mm_s":20,"extra":1}"#)
            .is_err()
    );
    assert!(
        serde_json::from_str::<PlanarTranslation>(
            r#"{"x_offset_mm":0,"y_offset_mm":0,"provenance":"document_coordinates","extra":1}"#
        )
        .is_err()
    );
}

#[test]
fn independently_retained_motion_oracles_match_both_source_paths() {
    for fixture in [
        include_str!("../tests/fixtures/specs/draft/fixtures/JOB-001/rectangle-baseline.json"),
        include_str!("../tests/fixtures/specs/draft/fixtures/JOB-001/rectangle-x-plus-10.json"),
    ] {
        let oracle: serde_json::Value = serde_json::from_str(fixture).unwrap();
        let vertices = oracle["sourceSvg"]["closedPathVerticesMm"]
            .as_array()
            .unwrap();
        let value = |index: usize, axis: usize| vertices[index][axis].as_f64().unwrap();
        let shape = rectangle(
            value(0, 0),
            value(0, 1),
            value(1, 0) - value(0, 0),
            value(2, 1) - value(1, 1),
        );
        let transform = oracle["manifest"]["transform"].as_array().unwrap();
        assert_eq!(transform[0]["factor"], 1);
        assert_eq!(transform[1]["factor"], 1);
        let preview = compile_score_rectangle(
            &shape,
            settings(
                oracle["displayedSettings"]["powerPercent"]
                    .as_f64()
                    .unwrap(),
                oracle["displayedSettings"]["speedMmPerSecond"]
                    .as_f64()
                    .unwrap(),
            ),
            PlanarTranslation::explicit_offline(
                transform[0]["offset"].as_f64().unwrap(),
                transform[1]["offset"].as_f64().unwrap(),
            ),
        )
        .unwrap();
        let motion = oracle["expectedVectorMotion"].as_array().unwrap();
        assert_eq!(motion.len(), 5);
        for (index, expected) in motion.iter().enumerate() {
            assert_eq!(
                preview.emitted_points[index].x,
                expected["x"].as_f64().unwrap()
            );
            assert_eq!(
                preview.emitted_points[index].y,
                expected["y"].as_f64().unwrap()
            );
            assert_eq!(expected["mode"], if index == 0 { "G0" } else { "G1" });
        }
        assert_eq!(preview.normalized_power_s, motion[1]["s"].as_f64().unwrap());
        assert_eq!(preview.normalized_feed_f, motion[1]["f"].as_f64().unwrap());
        assert_eq!(preview.motion_body.lines().count(), motion.len());
    }
}

#[test]
fn rotated_rectangle_with_negative_local_origin_compiles_from_world_corners() {
    let quarter_turn = lasercraft::curves::CurveTransform {
        skew_x: -1.0,
        skew_y: 1.0,
        scale_x: 0.0,
        scale_y: 0.0,
        translate_x: 100.0,
        translate_y: 100.0,
    };
    let mut shape = rectangle(-10.0, -10.0, 20.0, 20.0);
    let Shape::Rectangle { transform, .. } = &mut shape else {
        unreachable!()
    };
    *transform = quarter_turn;
    let preview = compile_score_rectangle(
        &shape,
        settings(10.0, 20.0),
        PlanarTranslation::explicit_offline(0.0, 0.0),
    )
    .unwrap();
    for point in &preview.emitted_points {
        assert!((90.0..=110.0).contains(&point.x), "{point:?}");
        assert!((90.0..=110.0).contains(&point.y), "{point:?}");
    }
    // Moved so a world corner leaves the bed origin: it compiles as is, and
    // processing clips it to the bed.
    let Shape::Rectangle { transform, .. } = &mut shape else {
        unreachable!()
    };
    transform.translate_x = 5.0;
    let preview = compile_score_rectangle(
        &shape,
        settings(10.0, 20.0),
        PlanarTranslation::explicit_offline(0.0, 0.0),
    )
    .unwrap();
    assert!(preview.emitted_points.iter().any(|point| point.x < 0.0));
}
