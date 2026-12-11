use lasercraft::{
    curves::{CurveGeometry, CurveSegment, CurveTransform},
    model::{Document, Point, ProcessSettings, ProcessingAssignment, ProcessingMode, Shape},
    processing::compile_processing_document,
    score::{PlanarTranslation, ScoreSource, compile_score_document},
};
use serde_json::Value;

fn point(x: f64, y: f64) -> Point {
    Point { x, y }
}
fn fixture() -> Value {
    serde_json::from_str(include_str!(
        "../tests/fixtures/specs/draft/fixtures/JOB-006/mixed-curved-score-cut.json"
    ))
    .unwrap()
}
fn controls(case: &Value) -> Vec<Point> {
    case["source"]["worldControls"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| point(p[0].as_f64().unwrap(), p[1].as_f64().unwrap()))
        .collect()
}
fn geometry(points: &[Point]) -> CurveGeometry {
    CurveGeometry {
        start: points[0],
        segments: vec![match points.len() {
            3 => CurveSegment::Quadratic {
                control: points[1],
                to: points[2],
            },
            4 => CurveSegment::Cubic {
                control1: points[1],
                control2: points[2],
                to: points[3],
            },
            _ => panic!("fixture degree"),
        }],
    }
}
fn reference_document() -> Document {
    let f = fixture();
    let mut document = Document::default();
    for (i, case) in f["cases"].as_array().unwrap().iter().enumerate() {
        let id = i as u64 + 1;
        document.shapes.push(Shape::CurvePath {
            id,
            geometry: geometry(&controls(case)),
            transform: CurveTransform::default(),
        });
        let settings = ProcessSettings {
            power_percent: [2.0, 3.0][i],
            speed_mm_s: [30.0, 16.0][i],
            passes: 1,
            cut_options: Default::default(),
        };
        document.processing_settings.push(
            ProcessingAssignment {
                shape_id: id,
                active_mode: [ProcessingMode::Score, ProcessingMode::Cut][i],
                score: (i == 0).then_some(settings),
                cut: (i == 1).then_some(settings),
            }
            .into(),
        );
    }
    document
}
/// Bernstein evaluation independent of the implementation's de Casteljau loop.
fn evaluate(points: &[Point], t: f64) -> Point {
    let u = 1.0 - t;
    let weights = match points.len() {
        3 => vec![u * u, 2.0 * u * t, t * t],
        4 => vec![u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t],
        _ => panic!("degree"),
    };
    point(
        points.iter().zip(&weights).map(|(p, w)| p.x * w).sum(),
        points.iter().zip(weights).map(|(p, w)| p.y * w).sum(),
    )
}

#[test]
fn independent_oracle_comparison_names_the_native_rounding_residuals() {
    let f = fixture();
    for (i, case) in f["cases"].as_array().unwrap().iter().enumerate() {
        let mut mismatch = Vec::new();
        let records = case["motions"].as_array().unwrap();
        assert_eq!(records.len(), 257);
        for (k, r) in records.iter().enumerate() {
            let t = k as f64 / 256.0;
            let x = if i == 0 {
                101.0 + 40.0 * t
            } else {
                171.0 + 120.0 * t * t - 80.0 * t * t * t
            };
            let y = if i == 0 {
                140.009766 + 80.0 * t * (1.0 - t)
            } else {
                129.970703125 - 120.0 * t * (1.0 - t)
            };
            let ideal = point(
                (x * 1000.0).round_ties_even() / 1000.0,
                (y * 1000.0).round_ties_even() / 1000.0,
            );
            let actual = point(r["x"].as_f64().unwrap(), r["y"].as_f64().unwrap());
            if ideal != actual {
                mismatch.push((k, ideal, actual));
            }
            assert_eq!(r["command"], if k == 0 { "G0" } else { "G1" });
        }
        if i == 0 {
            assert!(mismatch.is_empty(), "{mismatch:?}");
        } else {
            assert_eq!(
                mismatch,
                vec![
                    (98, point(184.097, 101.619), point(184.098, 101.619)),
                    (158, point(197.903, 101.619), point(197.902, 101.619)),
                ]
            );
        }
    }
}

#[test]
fn retained_controls_preview_bounds_every_emitted_chord_and_keeps_provenance() {
    let document = reference_document();
    let preview =
        compile_processing_document(&document, PlanarTranslation::explicit_offline(29.0, 0.0))
            .unwrap();
    assert!(!preview.machine_sequence_verified);
    assert_eq!(preview.items.len(), 2);
    assert!(compile_score_document(&document, PlanarTranslation::document_coordinates()).is_err());
    let f = fixture();
    for (i, item) in preview.items.iter().enumerate() {
        let p = controls(&f["cases"][i]);
        assert_eq!(item.emitted_points.len(), 257);
        assert_eq!(item.normalized_power_s, [20.0, 30.0][i]);
        assert_eq!(item.normalized_feed_f, [1800.0, 960.0][i]);
        assert_eq!(item.motion_body.lines().count(), 257);
        assert_ne!(item.emitted_points.first(), item.emitted_points.last());
        let ScoreSource::CurvePath {
            geometry: retained,
            transform,
            ..
        } = &item.source
        else {
            panic!("retained source")
        };
        assert_eq!(*retained, geometry(&p));
        assert_eq!(*transform, CurveTransform::default());
        let bound = item.curve_approximation.unwrap();
        assert!(bound.max_deviation_mm < 0.0014);
        assert!(bound.max_arithmetic_error_mm > 0.0);
        assert_eq!(
            bound.max_deviation_mm,
            bound.max_chord_error_mm
                + bound.max_quantization_error_mm
                + bound.max_arithmetic_error_mm
        );
        let mut differences = Vec::new();
        for (k, actual) in item.emitted_points.iter().enumerate() {
            let r = &f["cases"][i]["motions"][k];
            let native = point(r["x"].as_f64().unwrap(), r["y"].as_f64().unwrap());
            if *actual != native {
                differences.push((k, *actual, native));
            }
        }
        // Kept separate from the ideal-grid oracle assertion above: raw control
        // floats and Rust's unchanged decimal formatter can affect half-grid ties.
        let expected_indices: Vec<usize> = if i == 0 {
            (2..=250).step_by(8).collect()
        } else {
            vec![98, 158]
        };
        assert_eq!(
            differences.iter().map(|(k, _, _)| *k).collect::<Vec<_>>(),
            expected_indices
        );
        for (k, local, native) in &differences {
            assert_eq!(local.y, native.y);
            let signed_milli =
                (local.x * 1000.0).round() as i64 - (native.x * 1000.0).round() as i64;
            assert_eq!(signed_milli, if i == 0 || *k == 158 { 1 } else { -1 });
        }
        for k in 0..256 {
            for j in 0..=32 {
                let u = j as f64 / 32.0;
                let t = (k as f64 + u) / 256.0;
                let mut exact = evaluate(&p, t);
                exact.x -= 29.0;
                let a = item.emitted_points[k];
                let b = item.emitted_points[k + 1];
                let chord = point(a.x * (1.0 - u) + b.x * u, a.y * (1.0 - u) + b.y * u);
                assert!(
                    (exact.x - chord.x).hypot(exact.y - chord.y) <= bound.max_deviation_mm,
                    "case{i} segment{k} fraction{u}"
                );
            }
        }
    }
}

#[test]
fn passes_and_existing_shapes_keep_their_meaning() {
    let mut document = reference_document();
    document.processing_settings[0].score.settings.passes = 3;
    document.shapes.push(Shape::Rectangle {
        reflection: Default::default(),
        corners: Default::default(),
        transform: Default::default(),
        id: 3,
        x: 10.0,
        y: 10.0,
        width: 10.0,
        height: 10.0,
    });
    document.initialize_vector_bindings();
    let p =
        compile_processing_document(&document, PlanarTranslation::document_coordinates()).unwrap();
    assert_eq!(p.items[0].motion_body.lines().count(), 771);
    assert_eq!(p.items[0].motion_body.matches(" S20 F1800").count(), 1);
    assert_eq!(
        p.items[0].processing_length_mm,
        p.items[0].outline_length_mm * 3.0
    );
    let json = serde_json::to_value(&p).unwrap();
    assert!(json["items"][0].get("curve_approximation").is_some());
    assert!(json["items"][2].get("curve_approximation").is_none());
}

#[test]
fn nonuniform_transform_multisegment_preview_has_a_conservative_bound() {
    let points = [point(10.0, 10.0), point(20.0, 70.0), point(40.0, 10.0)];
    let mut g = geometry(&points);
    g.segments.push(CurveSegment::Line {
        to: point(45.0, 15.0),
    });
    g.segments.push(CurveSegment::Cubic {
        control1: point(50.0, 0.0),
        control2: point(60.0, 30.0),
        to: point(65.0, 15.0),
    });
    let transform = CurveTransform {
        skew_x: 0.0,
        skew_y: 0.0,
        scale_x: 2.0,
        scale_y: 0.5,
        translate_x: 50.0,
        translate_y: 70.0,
    };
    let mut d = Document::default();
    d.shapes.push(Shape::CurvePath {
        id: 1,
        geometry: g,
        transform,
    });
    d.initialize_vector_bindings();
    let p =
        compile_processing_document(&d, PlanarTranslation::explicit_offline(17.0, 4.0)).unwrap();
    let item = &p.items[0];
    assert_eq!(item.emitted_points.len(), 514);
    let bound = item.curve_approximation.unwrap();
    assert!(bound.max_deviation_mm > bound.max_quantization_error_mm);
    for k in 0..256 {
        for j in 0..=32 {
            let u = j as f64 / 32.0;
            let exact = transform
                .apply(evaluate(&points, (k as f64 + u) / 256.0))
                .unwrap();
            let a = item.emitted_points[k];
            let b = item.emitted_points[k + 1];
            let chord = point(a.x * (1.0 - u) + b.x * u, a.y * (1.0 - u) + b.y * u);
            assert!(
                (exact.x - 17.0 - chord.x).hypot(exact.y - 4.0 - chord.y) <= bound.max_deviation_mm
            );
        }
    }
}

#[test]
fn allowance_tracks_large_local_origins_before_affine_cancellation() {
    let mut d = Document::default();
    let g = geometry(&[
        point(1e12, 10.0),
        point(1e12 + 10.0, 30.0),
        point(1e12 + 20.0, 10.0),
    ]);
    d.shapes.push(Shape::CurvePath {
        id: 1,
        geometry: g,
        transform: CurveTransform {
            translate_x: -1e12 + 10.0,
            ..CurveTransform::default()
        },
    });
    d.initialize_vector_bindings();
    let p = compile_processing_document(&d, PlanarTranslation::document_coordinates()).unwrap();
    let bound = p.items[0].curve_approximation.unwrap();
    assert!(bound.max_arithmetic_error_mm > 0.05, "{bound:?}");
    assert!(bound.max_deviation_mm > bound.max_arithmetic_error_mm);
}

#[test]
fn coalesced_quantized_neighbours_preserve_an_open_contour() {
    let mut d = Document::default();
    d.shapes.push(Shape::CurvePath {
        id: 1,
        geometry: geometry(&[point(10.0, 10.0), point(10.005, 10.01), point(10.01, 10.0)]),
        transform: CurveTransform::default(),
    });
    d.initialize_vector_bindings();
    let p = compile_processing_document(&d, PlanarTranslation::document_coordinates()).unwrap();
    let points = &p.items[0].emitted_points;
    assert!(points.len() > 2 && points.len() < 257);
    assert!(points.windows(2).all(|p| p[0] != p[1]));
    assert_eq!(points[0], point(10.0, 10.0));
    assert_eq!(*points.last().unwrap(), point(10.01, 10.0));
}

#[test]
fn generated_curve_limit_and_quantized_collapse_are_explicit_errors() {
    use lasercraft::{processing::ProcessingError, score::ScoreError};
    let mut d = Document::default();
    d.shapes.push(Shape::CurvePath {
        id: 1,
        geometry: geometry(&[
            point(10.0, 10.0),
            point(10.00005, 10.0001),
            point(10.0001, 10.0),
        ]),
        transform: CurveTransform::default(),
    });
    d.initialize_vector_bindings();
    assert_eq!(
        compile_processing_document(&d, PlanarTranslation::document_coordinates()),
        Err(ProcessingError::Item {
            id: 1,
            cause: ScoreError::QuantizedSegmentCollapse
        })
    );
    // 256 samples per segment: one segment more than the cap allows.
    let segments = (0..=lasercraft::curves::MAX_PROCESSING_POINTS / 256)
        .map(|i| CurveSegment::Quadratic {
            control: point(if i % 2 == 0 { 15.0 } else { 15.5 }, 20.0),
            to: point(if i % 2 == 0 { 20.0 } else { 10.0 }, 10.0),
        })
        .collect();
    d.shapes[0] = Shape::CurvePath {
        id: 1,
        geometry: CurveGeometry {
            start: point(10.0, 10.0),
            segments,
        },
        transform: CurveTransform::default(),
    };
    d.validate().unwrap();
    d.initialize_vector_bindings();
    assert_eq!(
        compile_processing_document(&d, PlanarTranslation::document_coordinates()),
        Err(ProcessingError::Item {
            id: 1,
            cause: ScoreError::CurveSamplingLimit
        })
    );
}
