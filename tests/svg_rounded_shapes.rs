use lasercraft::{
    Controller,
    curves::CurveSegment,
    svg_import::{
        SvgGeometry, SvgImportError, SvgUnitProfile, parse_svg_design,
        parse_svg_design_with_profile, parse_svg_rectangle,
    },
};

fn svg(body: &str) -> String {
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="100mm" height="100mm" viewBox="0 0 100 100" fill="none" stroke="black">{body}</svg>"#
    )
}

fn curve(leaf: &SvgGeometry) -> &lasercraft::curves::CurveGeometry {
    let SvgGeometry::CurvePath { geometry } = leaf else {
        panic!("expected retained curve")
    };
    geometry
}

#[test]
fn mixed_shapes_remain_ordered_closed_and_persistent() {
    let input = svg(
        r#"<line x1="1" y1="1" x2="2" y2="2"/><circle cx="10" cy="10" r="3"/><ellipse cx="25" cy="10" rx="4" ry="2"/><rect x="35" y="5" width="10" height="8" rx="2" ry="3"/>"#,
    );
    let parsed = parse_svg_design(input.as_bytes()).unwrap();
    assert_eq!(parsed.leaves.len(), 4);
    assert!(matches!(parsed.leaves[0], SvgGeometry::Path { .. }));
    for (leaf, segments) in parsed.leaves[1..].iter().zip([4, 4, 8]) {
        let curve = curve(leaf);
        assert_eq!(curve.segments.len(), segments);
        assert_eq!(curve.start, curve.segments.last().unwrap().to());
        assert_eq!(
            curve
                .segments
                .iter()
                .filter(|s| matches!(s, CurveSegment::Arc { .. }))
                .count(),
            4
        );
    }
    let mut controller = Controller::default();
    controller.import_svg_design(input.as_bytes()).unwrap();
    let saved = controller.json().unwrap();
    let mut reloaded = Controller::default();
    reloaded.load_json(&saved).unwrap();
    assert_eq!(reloaded.json().unwrap(), saved);
    assert!(controller.undo());
    assert!(controller.redo());
    assert_eq!(controller.json().unwrap(), saved);
}

#[test]
fn auto_omission_and_rectangle_radius_resolution() {
    let input = svg(
        r#"<ellipse cx="10" cy="10" rx="3"/><rect x="20" y="5" width="10" height="4" rx="8"/><rect x="40" y="5" width="10" height="4" rx="0" ry="1"/><circle r="0"/><ellipse rx="0" ry="2"/><rect width="auto" height="10"/>"#,
    );
    let parsed = parse_svg_design(input.as_bytes()).unwrap();
    assert_eq!(parsed.leaves.len(), 3);
    let ellipse = curve(&parsed.leaves[0]);
    let CurveSegment::Arc { axis_u, axis_v, .. } = ellipse.segments[0] else {
        panic!()
    };
    assert_eq!(axis_u.x, 3.0);
    assert_eq!(axis_v.y, 3.0);
    let rounded = curve(&parsed.leaves[1]);
    let CurveSegment::Arc { axis_u, axis_v, .. } = rounded.segments[1] else {
        panic!()
    };
    assert_eq!((axis_u.x, axis_v.y), (5.0, 2.0));
    assert!(matches!(parsed.leaves[2], SvgGeometry::Rectangle { .. }));
    assert_eq!(
        parse_svg_design(svg("<circle/><ellipse/><rect/>").as_bytes()),
        Err(SvgImportError::Empty)
    );
    assert_eq!(
        parse_svg_rectangle(svg("<rect width=\"10\" height=\"4\" rx=\"1\"/>").as_bytes()),
        Err(SvgImportError::Unsupported)
    );
}

#[test]
fn unit_geometry_values_and_invalid_numbers_skip_only_that_shape() {
    for leaf in [
        "<circle r=\"2mm\"/>",
        "<circle r=\"2ch\"/>",
        "<circle r=\"2vmin\"/>",
        "<ellipse rx=\"50%\"/>",
        "<rect width=\"0\" height=\"3\" rx=\"2mm\"/>",
        "<circle r=\"-1\"/>",
        "<ellipse rx=\"0\" ry=\"-1\"/>",
        "<rect width=\"0\" height=\"3\" rx=\"-1\"/>",
        "<circle r=\"1e\"/>",
        "<circle r=\"1e-999\"/>",
        "<circle r=\"-1e-999\"/>",
        "<ellipse rx=\"1e-999\" ry=\"2\"/>",
        "<rect width=\"1e-999\" height=\"3\"/>",
        "<circle cx=\"1e-999\" r=\"2\"/>",
        "<rect width=\"NaN\"/>",
    ] {
        assert_eq!(
            parse_svg_design(svg(leaf).as_bytes()),
            Err(SvgImportError::Empty),
            "{leaf}"
        );
        let kept =
            parse_svg_design(svg(&format!("<rect width=\"2\" height=\"2\"/>{leaf}")).as_bytes())
                .unwrap();
        assert_eq!(kept.leaves.len(), 1, "{leaf}");
        assert_eq!(
            kept.warnings.messages(),
            vec!["Some damaged or unreadable shapes were skipped"],
            "{leaf}"
        );
    }
    // A px suffix is a user unit.
    let px = parse_svg_design(svg("<circle r=\"2px\"/>").as_bytes()).unwrap();
    assert_eq!(
        px,
        parse_svg_design(svg("<circle r=\"2\"/>").as_bytes()).unwrap()
    );
    let zero =
        parse_svg_design(svg("<rect width=\"2\" height=\"2\"/><circle r=\"-0e-999\"/>").as_bytes())
            .unwrap();
    assert_eq!(zero.leaves.len(), 1);
    assert!(zero.warnings.is_empty());
}

#[test]
fn aggregate_arc_budget_is_atomic() {
    // Four arcs of 256 samples, plus the start point, per circle.
    let fit = lasercraft::curves::MAX_DOCUMENT_LAYOUT_POINTS / 1025;
    let circles = "<circle cx=\"5\" cy=\"5\" r=\"1\"/>".repeat(fit);
    assert_eq!(
        parse_svg_design(svg(&circles).as_bytes())
            .unwrap()
            .leaves
            .len(),
        fit
    );
    let too_many = format!("{circles}<circle cx=\"6\" cy=\"6\" r=\"1\"/>");
    assert_eq!(
        parse_svg_design(svg(&too_many).as_bytes()),
        Err(SvgImportError::TooLarge)
    );
    let mut controller = Controller::default();
    controller
        .import_svg_design(svg("<circle cx=\"5\" cy=\"5\" r=\"1\"/>").as_bytes())
        .unwrap();
    let before = controller.json().unwrap();
    assert!(
        controller
            .import_svg_design(svg(&too_many).as_bytes())
            .is_err()
    );
    assert_eq!(controller.json().unwrap(), before);
}

#[test]
fn pixel_profiles_scale_retained_basis() {
    let input = r#"<svg xmlns="http://www.w3.org/2000/svg" width="96px" height="96px" viewBox="0 0 96 96" fill="none" stroke="black"><circle cx="48" cy="48" r="24"/></svg>"#;
    let studio = parse_svg_design_with_profile(input.as_bytes(), SvgUnitProfile::Studio72).unwrap();
    let svg96 = parse_svg_design_with_profile(input.as_bytes(), SvgUnitProfile::Svg96).unwrap();
    let radius = |leaf: &SvgGeometry| match curve(leaf).segments[0] {
        CurveSegment::Arc { axis_u, .. } => axis_u.x,
        _ => panic!(),
    };
    assert!((radius(&studio.leaves[0]) - 24.0 * 25.4 / 72.0).abs() < 1e-12);
    assert!((radius(&svg96.leaves[0]) - 24.0 * 25.4 / 96.0).abs() < 1e-12);
}

#[test]
fn affine_basis_and_analytic_extrema_use_physical_coordinates() {
    let input = r#"<svg xmlns="http://www.w3.org/2000/svg" width="100mm" height="100mm" viewBox="10 20 100 100" fill="none" stroke="black"><g transform="translate(5 6)"><circle cx="20" cy="30" r="4" transform="matrix(1 .5 .5 1 0 0)"/></g></svg>"#;
    let parsed = parse_svg_design(input.as_bytes()).unwrap();
    let geometry = curve(&parsed.leaves[0]);
    assert_eq!(geometry.start.x, 34.0);
    assert_eq!(geometry.start.y, 28.0);
    let CurveSegment::Arc {
        center,
        axis_u,
        axis_v,
        ..
    } = geometry.segments[0]
    else {
        panic!()
    };
    assert_eq!((center.x, center.y), (30.0, 26.0));
    assert_eq!(
        (axis_u.x, axis_u.y, axis_v.x, axis_v.y),
        (4.0, 2.0, 2.0, 4.0)
    );
    let bounds = lasercraft::curves::analytic_bounds(geometry, Default::default()).unwrap();
    let radius = 20.0_f64.sqrt();
    assert!((bounds.x - (30.0 - radius)).abs() < 1e-10);
    assert!((bounds.y - (26.0 - radius)).abs() < 1e-10);
    assert!((bounds.width - 2.0 * radius).abs() < 1e-10);
    assert!((bounds.height - 2.0 * radius).abs() < 1e-10);
}

#[test]
fn omitted_shapes_still_consume_xml_budget_and_unrepresentable_arcs_fail() {
    // The root element plus these fill the XML element budget.
    let omitted = "<circle r=\"0\"/>".repeat((1 << 20) - 1);
    assert_eq!(
        parse_svg_design(svg(&omitted).as_bytes()),
        Err(SvgImportError::Empty)
    );
    let over_budget = format!("{omitted}<circle r=\"0\"/>");
    assert_eq!(
        parse_svg_design(svg(&over_budget).as_bytes()),
        Err(SvgImportError::TooLarge)
    );
    for leaf in [
        "<circle cx=\"1e20\" cy=\"1\" r=\"1\"/>",
        "<circle cx=\"10\" cy=\"10\" r=\"1e-300\"/>",
        "<ellipse cx=\"10\" cy=\"10\" rx=\"1\" ry=\"1e-300\"/>",
        "<rect x=\"1e20\" y=\"1\" width=\"10\" height=\"4\" rx=\"1\"/>",
    ] {
        assert_eq!(
            parse_svg_design(svg(leaf).as_bytes()),
            Err(SvgImportError::Empty),
            "{leaf}"
        );
    }
}
