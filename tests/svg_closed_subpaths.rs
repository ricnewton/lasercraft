use lasercraft::{
    Controller,
    compound::OutlineContour,
    curves::CurveSegment,
    model::Point,
    processing::compile_processing_document,
    score::PlanarTranslation,
    svg_import::{SvgDesignCandidate, SvgGeometry, SvgImportError, parse_svg_design},
};

const POSITIVE: &[u8] = include_bytes!("svg_ordinary_fixtures/closed-curves-triangle.svg");
fn svg(body: &str) -> Vec<u8> {
    format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="100mm" height="100mm" viewBox="0 0 100 100" fill="none" stroke="black">{body}</svg>"#).into_bytes()
}
fn p(x: f64, y: f64) -> Point {
    Point { x, y }
}

/// The contours of a design that is one compound path.
fn contours(design: &SvgDesignCandidate) -> &[OutlineContour] {
    let [SvgGeometry::Outline { outline }] = &design.leaves[..] else {
        panic!("one compound path: {:?}", design.leaves)
    };
    &outline.contours
}

#[test]
fn closed_cubic_and_triangle_are_one_compound_object_with_separate_travels() {
    let design = parse_svg_design(POSITIVE).unwrap();
    let [curve, triangle] = contours(&design) else {
        panic!("two contours")
    };
    assert!(curve.closed && triangle.closed);
    assert_eq!(curve.start, p(12., 13.));
    assert_eq!(
        curve.segments[0],
        CurveSegment::Cubic {
            control1: p(22., 3.),
            control2: p(32., 3.),
            to: p(42., 13.)
        }
    );
    assert_eq!(curve.segments[1], CurveSegment::Line { to: p(12., 13.) });
    assert_eq!(triangle.start, p(52., 53.));
    assert_eq!(
        triangle.segments,
        [p(62., 53.), p(57., 63.), p(52., 53.)].map(|to| CurveSegment::Line { to })
    );
    let mut controller = Controller::new();
    let before = controller.json().unwrap();
    let imported = controller.import_svg_design(POSITIVE).unwrap();
    assert_eq!(imported.shape_ids.len(), 1);
    assert!(imported.group_id.is_none());
    let processed = compile_processing_document(
        controller.document(),
        PlanarTranslation::document_coordinates(),
    )
    .unwrap();
    assert_eq!(processed.items.len(), 1);
    assert_eq!(
        processed.items[0].motion_body.matches("G0").count(),
        2,
        "each contour starts with its own travel"
    );
    let saved = controller.json().unwrap();
    let mut loaded = Controller::new();
    loaded.load_json(&saved).unwrap();
    assert_eq!(loaded.json().unwrap(), saved);
    assert!(controller.undo());
    assert_eq!(controller.json().unwrap(), before);
    assert!(controller.redo());
    assert_eq!(controller.json().unwrap(), saved);
}

#[test]
fn multiple_open_and_closed_subpaths_keep_order_and_relative_m_after_z() {
    let design = parse_svg_design(&svg(
        r#"<path d="M10 10 L20 10 L15 20 Z m10 0 l5 0 M50 50 Q60 60 70 50 Z"/>"#,
    ))
    .unwrap();
    let [triangle, tail, curve] = contours(&design) else {
        panic!("three contours")
    };
    assert!(triangle.closed && !tail.closed && curve.closed);
    assert_eq!(triangle.start, p(10., 10.));
    assert_eq!(
        triangle.segments,
        [p(20., 10.), p(15., 20.), p(10., 10.)].map(|to| CurveSegment::Line { to })
    );
    assert_eq!(
        (tail.start, &tail.segments[..]),
        (p(20., 10.), &[CurveSegment::Line { to: p(25., 10.) }][..])
    );
    assert_eq!(curve.start, p(50., 50.));
    assert_eq!(
        curve.segments.last(),
        Some(&CurveSegment::Line { to: p(50., 50.) })
    );
}

#[test]
fn explicit_bezier_return_has_no_extra_closing_line() {
    let design =
        parse_svg_design(&svg(r#"<path d="M10 10 Q20 30 30 10 Q20 -10 10 10 Z"/>"#)).unwrap();
    let SvgGeometry::CurvePath { geometry } = &design.leaves[0] else {
        panic!("curve")
    };
    assert_eq!(geometry.segments.len(), 2);
    assert_eq!(geometry.segments.last().unwrap().to(), geometry.start);
}

#[test]
fn late_invalid_subpath_preserves_atomic_controller_state_and_ids() {
    let mut controller = Controller::new();
    let first = controller.import_svg_design(POSITIVE).unwrap();
    let before = (
        controller.json().unwrap(),
        controller.vector_state(),
        controller.can_undo(),
        controller.can_redo(),
    );
    for data in [
        "M1 1 L2 1 M3 3 L4 3 A1 1 0 2 0 5 5",
        "M1 1 L2 1 M3 3 L4 3 Z",
        "M1 1 L2 1 M3 3 Q4 4",
        "M1 1 L2 1 M3 3 L4 3 M5 5",
    ] {
        let input = svg(&format!(r#"<path d="{data}"/>"#));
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
    let next = controller.import_svg_design(POSITIVE).unwrap();
    assert_eq!(next.shape_ids[0], first.shape_ids[0] + 1);
}

#[test]
fn closed_curve_collapsed_by_manufacturing_quantization_is_rejected() {
    let tiny = svg(r#"<path d="M10 10 Q10.002 10.002 10 10"/>"#);
    let mut controller = Controller::new();
    controller.import_svg_design(&tiny).unwrap();
    assert!(
        compile_processing_document(
            controller.document(),
            PlanarTranslation::document_coordinates()
        )
        .is_err()
    );
}

#[test]
fn aggregate_curve_sampling_budget_rejects_many_small_leaves() {
    let leaf = r#"<path d="M1 1 C2 1 2 2 3 2 C4 2 4 3 5 3 C6 3 6 4 7 4"/>"#;
    assert_eq!(
        // Three curves of 256 samples each per leaf.
        parse_svg_design(&svg(
            &leaf.repeat(lasercraft::curves::MAX_DOCUMENT_LAYOUT_POINTS / 768 + 1)
        )),
        Err(SvgImportError::TooLarge)
    );
}

#[test]
fn large_closed_curve_compiles_with_bounded_vertex_check() {
    let mut data = String::from("M10 10");
    for _ in 0..100 {
        data.push_str(" C10 20 20 20 10 10");
    }
    let mut controller = Controller::new();
    controller
        .import_svg_design(&svg(&format!(r#"<path d="{data}"/>"#)))
        .unwrap();
    let preview = compile_processing_document(
        controller.document(),
        PlanarTranslation::document_coordinates(),
    )
    .unwrap();
    let points = &preview.items[0].emitted_points;
    assert!(points.len() > 20_000);
    assert_eq!(points.first(), points.last());
}
