use lasercraft::{
    Controller,
    composition::SelectionTarget,
    controller::{PositionAxis, SizeAxis, preview_target_translation},
    curves::{self, CurveGeometry, CurveSegment, CurveTransform},
    model::{Document, Point, Shape},
    svg_import::{SvgGeometry, parse_svg_design},
};
fn point(x: f64, y: f64) -> Point {
    Point { x, y }
}
fn q() -> CurveGeometry {
    CurveGeometry {
        start: point(10.0, 10.0),
        segments: vec![CurveSegment::Quadratic {
            control: point(30.0, 50.0),
            to: point(50.0, 10.0),
        }],
    }
}
fn svg(body: &str) -> String {
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="100mm" height="100mm" viewBox="0 0 100 100" fill="none" stroke="#000">{body}</svg>"##
    )
}
fn near(a: f64, b: f64) {
    assert!((a - b).abs() < 1e-10, "{a} != {b}");
}
fn retained_geometry(shape: &Shape) -> &CurveGeometry {
    let Shape::CurvePath { geometry, .. } = shape else {
        panic!("curve required")
    };
    geometry
}
#[test]
fn original_imports_preserve_commands_and_independent_sampled_bounds() {
    let mut controller = Controller::default();
    let id = controller
        .import_svg_design(include_bytes!(
            "../tests/fixtures/specs/draft/fixtures/UI-015/quadratic.svg"
        ))
        .unwrap()
        .shape_ids[0];
    assert_eq!(retained_geometry(&controller.document().shapes[0]), &q());
    let bounds = controller
        .target_bounds(SelectionTarget::Shape { id })
        .unwrap();
    near(bounds.x, 130.0);
    near(bounds.y, 140.009765625);
    assert_eq!(bounds.width, 40.0);
    assert_eq!(bounds.height, 19.98046875);
    let saved = controller.json().unwrap();
    assert!(controller.undo());
    assert!(controller.document().shapes.is_empty());
    assert!(controller.redo());
    assert_eq!(controller.json().unwrap(), saved);
    let imported = controller
        .import_svg_design(include_bytes!(
            "../tests/fixtures/specs/draft/fixtures/UI-015/cubic.svg"
        ))
        .unwrap();
    let bounds = controller
        .target_bounds(SelectionTarget::Shape {
            id: imported.shape_ids[0],
        })
        .unwrap();
    near(bounds.x, 134.0);
    near(bounds.y, 139.0146484375);
    assert_eq!(bounds.width, 40.0);
    assert_eq!(bounds.height, 29.970703125);
    let Shape::CurvePath {
        geometry,
        transform,
        ..
    } = &controller.document().shapes[1]
    else {
        unreachable!()
    };
    near(
        curves::analytic_bounds(geometry, *transform).unwrap().y,
        138.9853515625,
    );
}
#[test]
fn absolute_relative_mixed_commands_units_and_implicit_runs_retain_geometry() {
    let relative = svg(r#"<path d="m10 10 l5 0 q10 20 20 0 10 -20 20 0 c1 2 3 4 5 6 h5 v2"/>"#);
    let absolute =
        svg(r#"<path d="M10 10 L15 10 Q25 30 35 10 Q45 -10 55 10 C56 12 58 14 60 16 H65 V18"/>"#);
    assert_eq!(
        parse_svg_design(relative.as_bytes()).unwrap(),
        parse_svg_design(absolute.as_bytes()).unwrap()
    );
    let candidate = parse_svg_design(relative.as_bytes()).unwrap();
    let SvgGeometry::CurvePath { geometry } = &candidate.leaves[0] else {
        unreachable!()
    };
    assert_eq!(geometry.segments.len(), 6);
    let scaled = absolute.replace("100mm", "200mm");
    let scaled = parse_svg_design(scaled.as_bytes()).unwrap();
    let SvgGeometry::CurvePath { geometry } = &scaled.leaves[0] else {
        unreachable!()
    };
    assert_eq!(geometry.start, point(20.0, 20.0));
    assert_eq!(
        geometry.segments[1],
        CurveSegment::Quadratic {
            control: point(50.0, 60.0),
            to: point(70.0, 20.0)
        }
    );
    assert!(matches!(
        parse_svg_design(svg(r#"<path d="M1 1 h2 v3"/>"#).as_bytes())
            .unwrap()
            .leaves[0],
        SvgGeometry::Path { .. }
    ));
}
#[test]
fn malformed_unsupported_and_out_of_page_imports_are_atomic() {
    let mut controller = Controller::default();
    controller
        .import_svg_design(svg(r#"<path d="M10 10 Q30 50 50 10"/>"#).as_bytes())
        .unwrap();
    let before = controller.json().unwrap();
    let selection = controller.vector_state();
    for data in [
        "M10 10 T50",
        "M10 10 S30 50 50",
        "M10 10 A20 20 0 2 0 50 10",
        "M10 10 Q30 50",
        "M10 10 C20 30 40 50",
        "M10 10 Q1e999 50 50 10",
        "M10 10 Q30 2000 50 10",
    ] {
        // A malformed path is skipped, so on its own nothing is left to import.
        let body = format!(r#"<path d="{data}"/>"#);
        assert!(
            controller.import_svg_design(svg(&body).as_bytes()).is_err(),
            "accepted {data}"
        );
        assert_eq!(controller.json().unwrap(), before);
        assert_eq!(controller.vector_state(), selection);
    }
    let next = controller
        .import_svg_design(svg(r#"<path d="M10 10 Q30 50 50 10"/>"#).as_bytes())
        .unwrap();
    near(
        controller
            .document()
            .shapes
            .iter()
            .find(|s| s.id() == next.shape_ids[0])
            .unwrap()
            .bounds()
            .0,
        134.0,
    );
    assert!(controller.undo());
    assert_eq!(controller.json().unwrap(), before);
}
#[test]
fn width_edit_translation_preview_and_history_preserve_local_controls() {
    let mut controller = Controller::default();
    let id = controller
        .import_svg_design(svg(r#"<path d="M10 10 Q30 50 50 10"/>"#).as_bytes())
        .unwrap()
        .shape_ids[0];
    let target = SelectionTarget::Shape { id };
    let before = controller.document().clone();
    controller
        .resize_target(target, SizeAxis::Width, 80.0, false)
        .unwrap();
    assert_eq!(retained_geometry(&controller.document().shapes[0]), &q());
    let bounds = controller.document().shapes[0].bounds();
    near(bounds.0, 130.0);
    near(bounds.2, 80.0);
    assert_eq!(bounds.3, 19.98046875);
    let Shape::CurvePath {
        geometry,
        transform,
        ..
    } = &controller.document().shapes[0]
    else {
        unreachable!()
    };
    assert_eq!(transform.scale_x, 2.0);
    near(transform.apply(geometry.start).unwrap().x, 130.0);
    let projected = preview_target_translation(controller.document(), target, 5.0, -3.0).unwrap();
    let frozen = controller.document().clone();
    controller.translate_target(target, 5.0, -3.0).unwrap();
    assert_eq!(controller.document(), &projected);
    assert_eq!(retained_geometry(&controller.document().shapes[0]), &q());
    assert!(controller.undo());
    assert_eq!(controller.document(), &frozen);
    assert!(controller.undo());
    assert_eq!(controller.document(), &before);
    assert!(controller.redo());
    assert_eq!(controller.document(), &frozen);
}
#[test]
fn mixed_group_affine_composition_is_atomic_and_preserves_curve_controls() {
    let mut controller = Controller::default();
    let imported=controller.import_svg_design(svg(r#"<rect x="0" y="0" width="5" height="5"/><path d="M10 10 Q30 50 50 10"/><path d="M50 30 L60 35"/>"#).as_bytes()).unwrap();
    let target = SelectionTarget::Group {
        id: imported.group_id.unwrap(),
    };
    let before = controller.document().clone();
    let controls = retained_geometry(&before.shapes[1]).clone();
    let bounds = controller.target_bounds(target).unwrap();
    controller
        .resize_target(target, SizeAxis::Width, bounds.width * 1.5, true)
        .unwrap();
    controller
        .set_target_position(target, PositionAxis::X, 100.0)
        .unwrap();
    assert_eq!(
        retained_geometry(&controller.document().shapes[1]),
        &controls
    );
    let Shape::CurvePath { transform, .. } = &controller.document().shapes[1] else {
        unreachable!()
    };
    assert_eq!(transform.scale_x, 1.5);
    assert_eq!(transform.scale_y, 1.5);
    let changed = controller.json().unwrap();
    assert!(controller.translate_target(target, 400.0, 0.0).is_err());
    assert_eq!(controller.json().unwrap(), changed);
    assert!(controller.undo());
    assert!(controller.undo());
    assert_eq!(controller.document(), &before);
    assert_eq!(
        Document::from_json(&before.to_json().unwrap()).unwrap(),
        before
    );
}
#[test]
fn analytic_page_validation_accepts_outside_controls_but_rejects_sampled_box_overshoot() {
    let geometry = CurveGeometry {
        start: point(20.0, 20.0),
        segments: vec![CurveSegment::Quadratic {
            control: point(-5.0, 80.0),
            to: point(80.0, 20.0),
        }],
    };
    let mut document = Document::default();
    document.shapes.push(Shape::CurvePath {
        id: 1,
        geometry,
        transform: CurveTransform::default(),
    });
    document.initialize_vector_bindings();
    document.validate().unwrap();
    document.shapes[0] = Shape::CurvePath {
        id: 1,
        geometry: q(),
        transform: CurveTransform {
            translate_y: 270.01953125,
            ..CurveTransform::default()
        },
    };
    near(
        document.shapes[0].bounds().1 + document.shapes[0].bounds().3,
        300.0,
    );
    // Curves may hang off the bed, but their analytic extent must touch it.
    document.validate().unwrap();
    document.shapes[0] = Shape::CurvePath {
        id: 1,
        geometry: q(),
        transform: CurveTransform {
            translate_y: 290.5,
            ..CurveTransform::default()
        },
    };
    assert!(document.shapes[0].bounds().1 > 300.0);
    assert!(document.validate().is_err());
    let malformed = Shape::CurvePath {
        id: 1,
        geometry: CurveGeometry {
            start: point(0.0, 0.0),
            segments: vec![],
        },
        transform: CurveTransform::default(),
    };
    assert!(malformed.bounds().0.is_nan());
}
#[test]
fn curve_round_trip_preserves_values_and_rejects_unknown_fields() {
    let mut document = Document::default();
    document.shapes.push(Shape::CurvePath {
        id: 1,
        geometry: q(),
        transform: CurveTransform {
            scale_x: 1.2345678901234567,
            translate_x: 12.345678901234567,
            ..CurveTransform::default()
        },
    });
    document.initialize_vector_bindings();
    let json = document.to_json().unwrap();
    assert_eq!(Document::from_json(&json).unwrap(), document);
    assert_eq!(document.version, lasercraft::model::DOCUMENT_VERSION);
    let original: serde_json::Value = serde_json::from_slice(&json).unwrap();
    for selector in ["geometry", "transform", "segment"] {
        let mut raw = original.clone();
        let shape = &mut raw["shapes"][0];
        let object = match selector {
            "geometry" => shape["geometry"].as_object_mut().unwrap(),
            "transform" => shape["transform"].as_object_mut().unwrap(),
            _ => shape["geometry"]["segments"][0].as_object_mut().unwrap(),
        };
        object.insert("extra".into(), true.into());
        assert!(Document::from_json(&serde_json::to_vec(&raw).unwrap()).is_err());
    }
}
#[test]
fn retained_svg_export_reimports_original_and_nonuniform_world_curves() {
    for transform in [
        CurveTransform::default(),
        CurveTransform {
            skew_x: 0.0,
            skew_y: 0.0,
            scale_x: 2.0,
            scale_y: 0.5,
            translate_x: 30.0,
            translate_y: 50.0,
        },
    ] {
        let mut document = Document::default();
        document.shapes.push(Shape::CurvePath {
            id: 1,
            geometry: q(),
            transform,
        });
        document.initialize_vector_bindings();
        let svg = document.svg().unwrap();
        assert!(svg.contains(" Q"));
        assert!(!svg.contains(" Z"));
        let parsed = parse_svg_design(svg.as_bytes()).unwrap();
        let SvgGeometry::CurvePath { geometry: imported } = &parsed.leaves[0] else {
            unreachable!()
        };
        assert_eq!(imported.start, transform.apply(q().start).unwrap());
        let CurveSegment::Quadratic { control, to } = imported.segments[0] else {
            unreachable!()
        };
        assert_eq!(control, transform.apply(point(30.0, 50.0)).unwrap());
        assert_eq!(to, transform.apply(point(50.0, 10.0)).unwrap());
    }
}

#[test]
fn invalid_curve_load_preserves_document_selection_history_and_placement() {
    let mut controller = Controller::default();
    controller
        .import_svg_design(svg(r#"<path d="M10 10 Q30 50 50 10"/>"#).as_bytes())
        .unwrap();
    let before = controller.json().unwrap();
    let selection = controller.vector_state();
    let mut invalid: serde_json::Value = serde_json::from_slice(&before).unwrap();
    invalid["shapes"][0]["transform"]["scale_x"] = 0.0.into();
    assert!(
        controller
            .load_json(&serde_json::to_vec(&invalid).unwrap())
            .is_err()
    );
    assert_eq!(controller.json().unwrap(), before);
    assert_eq!(controller.vector_state(), selection);
    assert!(controller.undo());
    assert!(controller.document().shapes.is_empty());
    assert!(controller.redo());
    assert_eq!(controller.json().unwrap(), before);
    let imported = controller
        .import_svg_design(svg(r#"<path d="M10 10 Q30 50 50 10"/>"#).as_bytes())
        .unwrap();
    near(
        controller
            .document()
            .shapes
            .iter()
            .find(|s| s.id() == imported.shape_ids[0])
            .unwrap()
            .bounds()
            .0,
        134.0,
    );
}
#[test]
fn separate_curve_and_document_sample_budgets_are_enforced() {
    fn alternating(span: f64) -> CurveGeometry {
        CurveGeometry {
            start: point(0.0, 0.0),
            segments: (0..curves::MAX_LAYOUT_POINTS / 64)
                .map(|i| CurveSegment::Quadratic {
                    control: point(span / 2.0, span),
                    to: point(if i % 2 == 0 { span } else { 0.0 }, 0.0),
                })
                .collect(),
        }
    }
    assert!(curves::layout_polyline(&alternating(5000.0)).is_err());
    let geometry = alternating(40.0);
    let count = curves::layout_polyline(&geometry).unwrap().len();
    assert!(count <= curves::MAX_LAYOUT_POINTS);
    let allowed = curves::MAX_DOCUMENT_LAYOUT_POINTS / count;
    let mut document = Document::default();
    for id in 1..=allowed as u64 {
        document.shapes.push(Shape::CurvePath {
            id,
            geometry: geometry.clone(),
            transform: CurveTransform::default(),
        });
    }
    document.initialize_vector_bindings();
    document.validate().unwrap();
    document.shapes.push(Shape::CurvePath {
        id: allowed as u64 + 1,
        geometry,
        transform: CurveTransform::default(),
    });
    assert!(
        document
            .validate()
            .unwrap_err()
            .to_string()
            .contains("layout point limit")
    );
}
#[test]
fn v7_curve_profiles_groups_and_history_round_trip_without_precision_loss() {
    use lasercraft::model::{ProcessSettings, ProcessingMode};
    let mut controller = Controller::default();
    let imported = controller
        .import_svg_design(
            svg(r#"<path d="M10 10 Q30 50 50 10"/><path d="M60 60 C60 20 100 20 100 60"/>"#)
                .as_bytes(),
        )
        .unwrap();
    let ids = imported.shape_ids;
    controller
        .set_process_settings(
            ids[0],
            ProcessingMode::Score,
            ProcessSettings {
                power_percent: 2.0,
                speed_mm_s: 30.0,
                passes: 1,
                cut_options: Default::default(),
            },
        )
        .unwrap();
    controller
        .set_processing_mode(ids[1], ProcessingMode::Cut)
        .unwrap();
    controller
        .set_process_settings(
            ids[1],
            ProcessingMode::Cut,
            ProcessSettings {
                power_percent: 3.0,
                speed_mm_s: 16.0,
                passes: 1,
                cut_options: Default::default(),
            },
        )
        .unwrap();
    let before = controller.document().clone();
    let target = SelectionTarget::Group {
        id: imported.group_id.unwrap(),
    };
    controller
        .translate_target(target, 0.123456789012345, 0.987654321098765)
        .unwrap();
    let saved = controller.json().unwrap();
    let mut reopened = Controller::default();
    reopened.load_json(&saved).unwrap();
    assert_eq!(reopened.document(), controller.document());
    assert_eq!(reopened.document().groups, before.groups);
    assert_eq!(
        reopened.document().processing_settings,
        before.processing_settings
    );
    assert!(controller.undo());
    assert_eq!(controller.document(), &before);
}

#[test]
fn analytic_world_extent_survives_cancelling_large_local_origin() {
    let geometry = CurveGeometry {
        start: point(10.0, 1e16),
        segments: vec![CurveSegment::Quadratic {
            control: point(30.0, 1e16 + 2.0),
            to: point(50.0, 1e16),
        }],
    };
    for (translation, accepted, y) in [(-1e16 + 300.0, false, 300.0), (-1e16 + 298.0, false, 298.0)]
    {
        let transform = CurveTransform {
            translate_y: translation,
            ..CurveTransform::default()
        };
        let bounds = curves::analytic_bounds(&geometry, transform).unwrap();
        assert_eq!((bounds.y, bounds.height), (y, 1.0));
        let sampled = curves::processing_polyline(&geometry, transform).unwrap();
        assert_eq!(
            sampled
                .points_mm
                .iter()
                .map(|p| p.y)
                .fold(f64::NEG_INFINITY, f64::max),
            y + 1.0
        );
        let mut document = Document::default();
        document.shapes.push(Shape::CurvePath {
            id: 1,
            geometry: geometry.clone(),
            transform,
        });
        assert_eq!(document.validate().is_ok(), accepted);
        assert!(curves::world_layout_polyline(&geometry, transform).is_err());
    }
    let stable = CurveGeometry {
        start: point(10.0, 0.0),
        segments: vec![CurveSegment::Quadratic {
            control: point(30.0, 2.0),
            to: point(50.0, 0.0),
        }],
    };
    let transform = CurveTransform {
        translate_y: 298.0,
        ..CurveTransform::default()
    };
    let actual = curves::analytic_bounds(&stable, transform).unwrap();
    assert_eq!((actual.y, actual.height), (298.0, 1.0));
    assert!(curves::world_layout_polyline(&stable, transform).is_ok());
    let mut document = Document::default();
    document.shapes.push(Shape::CurvePath {
        id: 1,
        geometry: stable,
        transform,
    });
    document.initialize_vector_bindings();
    document.validate().unwrap();
}

#[test]
fn tiny_cubic_derivative_coefficients_are_normalized_before_discriminant() {
    let geometry = CurveGeometry {
        start: point(10.0, 1e-200),
        segments: vec![CurveSegment::Cubic {
            control1: point(20.0, -9e-200),
            control2: point(30.0, -10e-200),
            to: point(40.0, 1e-200),
        }],
    };
    let transform = CurveTransform::default();
    let bounds = curves::analytic_bounds(&geometry, transform).unwrap();
    assert!(bounds.y < -6e-200);
    let mut document = Document::default();
    document.shapes.push(Shape::CurvePath {
        id: 1,
        geometry,
        transform,
    });
    assert!(document.validate().is_err());
}
