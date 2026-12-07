use lasercraft::{
    Controller,
    curves::CurveSegment,
    model::Point,
    processing::compile_processing_document,
    score::PlanarTranslation,
    svg_import::{SvgGeometry, SvgImportError, parse_svg_design},
};

fn p(x: f64, y: f64) -> Point {
    Point { x, y }
}

fn svg(body: &str) -> Vec<u8> {
    format!(r##"<svg xmlns="http://www.w3.org/2000/svg" width="100mm" height="100mm" viewBox="0 0 100 100" fill="none" stroke="#000">{body}</svg>"##).into_bytes()
}

fn curve_segments(data: &str) -> Vec<CurveSegment> {
    let design = parse_svg_design(&svg(&format!(r#"<path d="{data}"/>"#))).unwrap();
    let SvgGeometry::CurvePath { geometry } = &design.leaves[0] else {
        panic!("expected curve")
    };
    geometry.segments.clone()
}

#[test]
fn cubic_shorthand_reflects_explicit_and_repeated_controls() {
    assert_eq!(
        curve_segments("M0 10 C10 0 20 0 30 10 S40 20 50 10 s10 -10 20 0"),
        vec![
            CurveSegment::Cubic {
                control1: p(10., 0.),
                control2: p(20., 0.),
                to: p(30., 10.)
            },
            CurveSegment::Cubic {
                control1: p(40., 20.),
                control2: p(40., 20.),
                to: p(50., 10.)
            },
            CurveSegment::Cubic {
                control1: p(60., 0.),
                control2: p(60., 0.),
                to: p(70., 10.)
            },
        ]
    );
    assert_eq!(
        curve_segments("M0 10 S10 0 20 10 30 20 40 10"),
        vec![
            CurveSegment::Cubic {
                control1: p(0., 10.),
                control2: p(10., 0.),
                to: p(20., 10.)
            },
            CurveSegment::Cubic {
                control1: p(30., 20.),
                control2: p(30., 20.),
                to: p(40., 10.)
            },
        ]
    );
    assert_eq!(
        curve_segments("M0 10 s10 -10 20 0 10 10 20 0"),
        vec![
            CurveSegment::Cubic {
                control1: p(0., 10.),
                control2: p(10., 0.),
                to: p(20., 10.),
            },
            CurveSegment::Cubic {
                control1: p(30., 20.),
                control2: p(30., 20.),
                to: p(40., 10.),
            },
        ]
    );
}

#[test]
fn quadratic_shorthand_reflects_explicit_and_repeated_controls() {
    assert_eq!(
        curve_segments("M0 10 Q10 0 20 10 T40 10 t20 0"),
        vec![
            CurveSegment::Quadratic {
                control: p(10., 0.),
                to: p(20., 10.)
            },
            CurveSegment::Quadratic {
                control: p(30., 20.),
                to: p(40., 10.)
            },
            CurveSegment::Quadratic {
                control: p(50., 0.),
                to: p(60., 10.)
            },
        ]
    );
    assert_eq!(
        curve_segments("M0 10 T20 10 40 10"),
        vec![
            CurveSegment::Quadratic {
                control: p(0., 10.),
                to: p(20., 10.)
            },
            CurveSegment::Quadratic {
                control: p(40., 10.),
                to: p(40., 10.)
            },
        ]
    );
    assert_eq!(
        curve_segments("M0 10 t20 0 20 0"),
        vec![
            CurveSegment::Quadratic {
                control: p(0., 10.),
                to: p(20., 10.),
            },
            CurveSegment::Quadratic {
                control: p(40., 10.),
                to: p(40., 10.),
            },
        ]
    );
}

#[test]
fn incompatible_commands_and_new_subpaths_reset_reflection() {
    assert_eq!(
        curve_segments("M0 10 C10 0 20 0 30 10 L40 10 S50 0 60 10 Q70 0 80 10 T90 10"),
        vec![
            CurveSegment::Cubic {
                control1: p(10., 0.),
                control2: p(20., 0.),
                to: p(30., 10.)
            },
            CurveSegment::Line { to: p(40., 10.) },
            CurveSegment::Cubic {
                control1: p(40., 10.),
                control2: p(50., 0.),
                to: p(60., 10.)
            },
            CurveSegment::Quadratic {
                control: p(70., 0.),
                to: p(80., 10.)
            },
            CurveSegment::Quadratic {
                control: p(90., 20.),
                to: p(90., 10.)
            },
        ]
    );
    assert_eq!(
        curve_segments("M0 10 Q10 0 20 10 S30 0 40 10 T60 10"),
        vec![
            CurveSegment::Quadratic {
                control: p(10., 0.),
                to: p(20., 10.)
            },
            CurveSegment::Cubic {
                control1: p(20., 10.),
                control2: p(30., 0.),
                to: p(40., 10.)
            },
            CurveSegment::Quadratic {
                control: p(40., 10.),
                to: p(60., 10.)
            },
        ]
    );
    let design = parse_svg_design(&svg(
        r#"<path d="M0 10 Q10 0 20 10 M30 10 T40 10 L50 10 Z M60 10 S70 0 80 10"/>"#,
    ))
    .unwrap();
    let [SvgGeometry::Outline { outline }] = &design.leaves[..] else {
        panic!("expected one compound path")
    };
    assert_eq!(outline.contours.len(), 3);
    let geometry = outline.contours[1].canonical_source_geometry();
    assert_eq!(
        geometry.segments[0],
        CurveSegment::Quadratic {
            control: p(30., 10.),
            to: p(40., 10.)
        }
    );
    let geometry = outline.contours[2].canonical_source_geometry();
    assert_eq!(
        geometry.segments[0],
        CurveSegment::Cubic {
            control1: p(60., 10.),
            control2: p(70., 0.),
            to: p(80., 10.)
        }
    );
}

#[test]
fn shorthand_controls_and_endpoints_receive_group_transform() {
    let design = parse_svg_design(&svg(
        r#"<g transform="matrix(2 0 0 3 5 7)"><path d="M0 10 Q10 0 20 10 T40 10"/></g>"#,
    ))
    .unwrap();
    let SvgGeometry::CurvePath { geometry } = &design.leaves[0] else {
        panic!("expected curve")
    };
    assert_eq!(geometry.start, p(5., 37.));
    assert_eq!(
        geometry.segments[0],
        CurveSegment::Quadratic {
            control: p(25., 7.),
            to: p(45., 37.)
        }
    );
    assert_eq!(
        geometry.segments[1],
        CurveSegment::Quadratic {
            control: p(65., 67.),
            to: p(85., 37.)
        }
    );
    let design = parse_svg_design(&svg(
        r#"<g transform="matrix(2 0 0 3 5 7)"><path d="M0 10 C10 0 20 0 30 10 S40 20 50 10"/></g>"#,
    ))
    .unwrap();
    let SvgGeometry::CurvePath { geometry } = &design.leaves[0] else {
        panic!("expected curve")
    };
    assert_eq!(
        geometry.segments[1],
        CurveSegment::Cubic {
            control1: p(85., 67.),
            control2: p(85., 67.),
            to: p(105., 37.),
        }
    );
}

#[test]
fn malformed_shorthand_trailing_parameters_reject_atomically() {
    let mut controller = Controller::new();
    controller
        .import_svg_design(&svg(r#"<path d="M0 10 L10 10"/>"#))
        .unwrap();
    let before = (
        controller.json().unwrap(),
        controller.vector_state(),
        controller.can_undo(),
        controller.can_redo(),
    );
    for data in [
        "M0 10 S10 0 20",
        "M0 10 T20",
        "M0 10 Q10 0 20 10 T40 10 50",
        "M0 10 C10 0 20 0 30 10 S40 20 50 10 60",
    ] {
        let input = svg(&format!(r#"<path d="{data}"/>"#));
        assert_eq!(parse_svg_design(&input), Err(SvgImportError::Empty));
        assert!(controller.import_svg_design(&input).is_err());
        assert_eq!(
            before,
            (
                controller.json().unwrap(),
                controller.vector_state(),
                controller.can_undo(),
                controller.can_redo()
            )
        );
    }
}

#[test]
fn shorthand_compiles_like_equivalent_explicit_curves() {
    let mut shorthand = Controller::new();
    shorthand
        .import_svg_design(&svg(r#"<path d="M0 10 Q10 0 20 10 T40 10"/>"#))
        .unwrap();
    let mut expanded = Controller::new();
    expanded
        .import_svg_design(&svg(r#"<path d="M0 10 Q10 0 20 10 Q30 20 40 10"/>"#))
        .unwrap();
    let compiled = |controller: &Controller| {
        compile_processing_document(
            controller.document(),
            PlanarTranslation::document_coordinates(),
        )
        .unwrap()
    };
    let smooth_preview = compiled(&shorthand);
    let explicit_preview = compiled(&expanded);
    assert_eq!(smooth_preview.items.len(), 1);
    assert_eq!(
        smooth_preview.items[0].emitted_points,
        explicit_preview.items[0].emitted_points
    );
    assert_eq!(
        smooth_preview.items[0].motion_body,
        explicit_preview.items[0].motion_body
    );
}
