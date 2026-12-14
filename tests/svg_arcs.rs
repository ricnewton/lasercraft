use lasercraft::{
    curves::CurveSegment,
    svg_import::{SvgGeometry, SvgImportError, parse_svg_design},
};
fn svg(path: &str) -> String {
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="100mm" height="100mm" viewBox="0 0 100 100" fill="none" stroke="#000"><path d="{path}"/></svg>"##
    )
}
fn curve(path: &str) -> lasercraft::curves::CurveGeometry {
    let design = parse_svg_design(svg(path).as_bytes()).unwrap();
    let SvgGeometry::CurvePath { geometry } = &design.leaves[0] else {
        panic!("expected curve")
    };
    geometry.clone()
}
#[test]
fn compact_and_explicit_flags() {
    let a = curve("M0 0 A10 10 0 0110 10");
    let b = curve("M0 0 A10 10 0 0 1 10 10");
    assert_eq!(a, b);
    assert!(matches!(a.segments[0], CurveSegment::Arc { .. }));
}
#[test]
fn malformed_flags_and_commas() {
    for path in [
        "M0 0 A10 10 0 2 1 10 10",
        "M0 0 A10 10 0 0 +1 10 10",
        "M0 0 A10 10 0 1.0 10 10",
        "M0 0 A10 10 0 0 1e0 10 10",
        "M0 0 A10 10 0.01.0 10",
        "M0 0 A,10 10 0 0 1 10 10",
        "M0 0 A10,,10 0 0 1 10 10",
        "M0 0 A10 10 0 0 1 10 10,",
    ] {
        assert_eq!(
            parse_svg_design(svg(path).as_bytes()).unwrap_err(),
            SvgImportError::Empty,
            "{path}"
        );
    }
}

#[test]
fn four_flags_choose_expected_circle_loci() {
    for (large, sweep, cx, cy, sign) in [
        (0, 0, 10., 0., -1.),
        (0, 1, 0., 10., 1.),
        (1, 0, 0., 10., -1.),
        (1, 1, 10., 0., 1.),
    ] {
        let g = curve(&format!("M0 0 A10 10 0 {large} {sweep} 10 10"));
        let CurveSegment::Arc {
            center,
            axis_u,
            axis_v,
            sweep_angle,
            to,
            ..
        } = g.segments[0]
        else {
            panic!("arc")
        };
        assert!(
            (center.x - cx).abs() < 1e-12 && (center.y - cy).abs() < 1e-12,
            "flags {large} {sweep}: center {:?}",
            center
        );
        assert!((axis_u.x.hypot(axis_u.y) - 10.).abs() < 1e-12);
        assert!((axis_v.x.hypot(axis_v.y) - 10.).abs() < 1e-12);
        assert_eq!(sweep_angle.signum(), sign);
        assert_eq!(sweep_angle.abs() > std::f64::consts::PI, large == 1);
        assert_eq!(to.x, 10.);
        assert_eq!(to.y, 10.);
    }
}
#[test]
fn radius_correction_and_negative_radii() {
    let a = curve("M0 0 A2 2 0 0 1 10 0");
    let b = curve("M0 0 A-2 -2 0 0 1 10 0");
    assert_eq!(a, b);
    let CurveSegment::Arc {
        center,
        axis_u,
        axis_v,
        ..
    } = a.segments[0]
    else {
        panic!("arc")
    };
    assert!((center.x - 5.).abs() < 1e-12 && center.y.abs() < 1e-12);
    assert!((axis_u.x.hypot(axis_u.y) - 5.).abs() < 1e-12);
    assert!((axis_v.x.hypot(axis_v.y) - 5.).abs() < 1e-12);
    let zero = parse_svg_design(svg("M0 0 A0 10 0 0 1 10 0").as_bytes()).unwrap();
    assert!(matches!(&zero.leaves[0], SvgGeometry::Path { .. }));
}
#[test]
fn repeated_relative_compact_flags_and_legal_numeric_adjacency() {
    let g = curve("M0 0 a10 10 0 0110 10 10 10 0 0110 10");
    assert_eq!(g.segments.len(), 2);
    assert_eq!(g.segments[0].to().x, 10.);
    assert_eq!(g.segments[1].to().x, 20.);
    for path in ["M0 0 A10 10 0 01.0 10", "M0 0 A10 10 0 0 1.0 10"] {
        let g = curve(path);
        assert_eq!(g.segments[0].to().x, 0.);
    }
    assert_eq!(
        curve("M0 0 A10 10 0 011e1 10"),
        curve("M0 0 A10 10 0 0 1 10 10")
    );
    let g = curve("M0 0 A10 10 0 01-10-10");
    assert_eq!(g.segments[0].to().x, -10.);
}
#[test]
fn omitted_arcs_preserve_other_leaves_and_reset_reflection() {
    let design = parse_svg_design(svg("M0 0 A1 1 0 0 0 0 0 M10 10 L20 10").as_bytes()).unwrap();
    assert_eq!(design.leaves.len(), 1);
    assert_eq!(
        parse_svg_design(svg("M0 0 A1 1 0 0 0 0 0").as_bytes()).unwrap_err(),
        SvgImportError::Empty
    );
    let g = curve("M0 0 Q5 10 10 0 A1 1 0 0 1 10 0 T20 0");
    assert_eq!(g.segments.len(), 2);
    let CurveSegment::Quadratic { control, .. } = g.segments[1] else {
        panic!("T")
    };
    assert_eq!(control.x, 10.);
    assert_eq!(control.y, 0.);
    let g = curve("M0 0 C2 4 8 4 10 0 A1 1 0 0 1 10 0 S18 -4 20 0");
    let CurveSegment::Cubic { control1, .. } = g.segments[1] else {
        panic!("S")
    };
    assert_eq!(control1.x, 10.);
    assert_eq!(control1.y, 0.);
}

#[test]
fn reflected_skewed_export_reimport_preserves_locus() {
    use lasercraft::{
        curves::CurveTransform,
        model::{Document, Point, Shape},
    };
    let source = r##"<svg xmlns="http://www.w3.org/2000/svg" width="100mm" height="100mm" viewBox="0 0 100 100" fill="none" stroke="#000"><path transform="matrix(-1 0.2 0.5 1 80 20)" d="M10 0 A20 8 25 1 0 30 10"/></svg>"##;
    let design = parse_svg_design(source.as_bytes()).unwrap();
    let SvgGeometry::CurvePath { geometry: original } = &design.leaves[0] else {
        panic!("curve")
    };
    let mut document = Document::default();
    document.shapes.push(Shape::CurvePath {
        id: 1,
        geometry: original.clone(),
        transform: CurveTransform::default(),
    });
    document.initialize_vector_bindings();
    let exported = document.svg().unwrap();
    let design = parse_svg_design(exported.as_bytes()).unwrap();
    let SvgGeometry::CurvePath {
        geometry: reimported,
    } = &design.leaves[0]
    else {
        panic!("reimport")
    };
    assert_eq!(original.start, reimported.start);
    assert_eq!(original.segments[0].to(), reimported.segments[0].to());
    fn point_at(segment: &CurveSegment, t: f64) -> Point {
        let CurveSegment::Arc {
            center,
            axis_u,
            axis_v,
            start_angle,
            sweep_angle,
            ..
        } = segment
        else {
            panic!("arc")
        };
        let a = start_angle + sweep_angle * t;
        Point {
            x: center.x + axis_u.x * a.cos() + axis_v.x * a.sin(),
            y: center.y + axis_u.y * a.cos() + axis_v.y * a.sin(),
        }
    }
    for k in 0..=1000 {
        let t = k as f64 / 1000.;
        let a = point_at(&original.segments[0], t);
        let b = point_at(&reimported.segments[0], t);
        assert!((a.x - b.x).hypot(a.y - b.y) < 1e-8, "t {t}: {a:?} {b:?}");
    }
}

#[test]
fn malformed_arc_tails_and_legacy_numeric_preflight() {
    for path in [
        "M0 0 A10 10 0 0 -1 10 10",
        "M0 0 A10 10 0 0 1.0 10 10",
        "M0 0 A10 10 0, ,0 1 10 10",
        "M0 0 A10 10 0 0,,1 10 10",
        "M0 0 A10 10 0 0 1,10,,10",
        "M0 0 A10 10 0 0 1 10 10,L20 20",
        "M0 0 A10 10 0 0 1 10",
        "M0 0 A1 1 0 0 0 0 0 A2 2 0 1",
        "M0 0 A1 1 0 0 0 0 0 L1e999 0",
    ] {
        assert_eq!(
            parse_svg_design(svg(path).as_bytes()).unwrap_err(),
            SvgImportError::Empty,
            "{path}"
        );
    }
    assert_eq!(
        parse_svg_design(svg("M0 0 R1 2 L1e999 0").as_bytes()).unwrap_err(),
        SvgImportError::Empty
    );
    assert_eq!(
        parse_svg_design(svg("M0 0 R1 2 L10 0").as_bytes()).unwrap_err(),
        SvgImportError::Empty
    );
    for path in [
        "M0,0 L10.,10.",
        "M0 0L10-10",
        "M.6.5L10 10",
        "M0 0 L10 10,20 20",
    ] {
        assert!(parse_svg_design(svg(path).as_bytes()).is_ok(), "{path}");
    }
}

#[test]
fn noop_only_contours_and_path_element_can_disappear() {
    let path_only = svg("M0 0 A1 1 0 0 0 0 0");
    assert_eq!(
        parse_svg_design(path_only.as_bytes()).unwrap_err(),
        SvgImportError::Empty
    );
    let mixed = svg("M0 0 A1 1 0 0 0 0 0 M10 10 L20 10");
    assert_eq!(parse_svg_design(mixed.as_bytes()).unwrap().leaves.len(), 1);
    let mixed = svg("M10 10 L20 10 M0 0 A1 1 0 0 0 0 0 Z");
    assert_eq!(parse_svg_design(mixed.as_bytes()).unwrap().leaves.len(), 1);
    let document = r##"<svg xmlns="http://www.w3.org/2000/svg" width="100mm" height="100mm" viewBox="0 0 100 100" fill="none" stroke="#000"><path d="M0 0 A1 1 0 0 0 0 0"/><rect x="1" y="1" width="2" height="3"/></svg>"##;
    assert_eq!(
        parse_svg_design(document.as_bytes()).unwrap().leaves.len(),
        1
    );
}

#[test]
fn affine_root_and_profile_map_basis_without_translation_cancellation() {
    use lasercraft::svg_import::{SvgUnitProfile, parse_svg_design_with_profile};
    let input = r##"<svg xmlns="http://www.w3.org/2000/svg" width="100mm" height="100mm" viewBox="0 0 100 100" fill="none" stroke="#000"><path transform="translate(-10000000000,0)" d="M10000000010 10 A5 3 20 0 1 10000000020 10"/></svg>"##;
    let design = parse_svg_design(input.as_bytes()).unwrap();
    let SvgGeometry::CurvePath { geometry } = &design.leaves[0] else {
        panic!("curve")
    };
    assert_eq!(geometry.start.x, 10.);
    let CurveSegment::Arc { axis_u, axis_v, .. } = geometry.segments[0] else {
        panic!("arc")
    };
    assert!(axis_u.x.hypot(axis_u.y) > 4.9 && axis_v.x.hypot(axis_v.y) > 2.9);
    let px = r##"<svg xmlns="http://www.w3.org/2000/svg" width="96px" height="96px" viewBox="0 0 96 96" fill="none" stroke="#000"><path d="M0 0 A20 20 0 0 1 20 20"/></svg>"##;
    let a = parse_svg_design_with_profile(px.as_bytes(), SvgUnitProfile::Svg96).unwrap();
    let b = parse_svg_design_with_profile(px.as_bytes(), SvgUnitProfile::Studio72).unwrap();
    let SvgGeometry::CurvePath { geometry: a } = &a.leaves[0] else {
        panic!()
    };
    let SvgGeometry::CurvePath { geometry: b } = &b.leaves[0] else {
        panic!()
    };
    assert!((b.segments[0].to().x / a.segments[0].to().x - 4. / 3.).abs() < 1e-12);
}

#[test]
fn controller_arc_import_history_save_reload_and_processing() {
    use lasercraft::{
        Controller, model::Document, processing::compile_processing_document,
        score::PlanarTranslation,
    };
    let mut controller = Controller::default();
    let source = svg("M10 10 A20 10 0 0 1 50 10");
    let result = controller.import_svg_design(source.as_bytes()).unwrap();
    assert_eq!(result.shape_ids.len(), 1);
    let saved = controller.json().unwrap();
    assert!(controller.undo());
    assert!(controller.document().shapes.is_empty());
    assert!(controller.redo());
    assert_eq!(controller.json().unwrap(), saved);
    let loaded = Document::from_json(&saved).unwrap();
    let preview =
        compile_processing_document(&loaded, PlanarTranslation::document_coordinates()).unwrap();
    assert_eq!(preview.items.len(), 1);
    assert!(preview.items[0].curve_approximation.is_some());
    assert_eq!(preview.items[0].emitted_points.len(), 257);
    let before = (
        controller.json().unwrap(),
        controller.vector_state(),
        controller.can_undo(),
        controller.can_redo(),
    );
    let malformed = svg("M10 10 A20 10 0 0 1 50 10 A1 1 0 0 1 0");
    assert!(controller.import_svg_design(malformed.as_bytes()).is_err());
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

#[test]
fn many_omitted_arcs_exhaust_lexical_budget() {
    let mut path = String::from("M0 0");
    for _ in 0..lasercraft::curves::MAX_CURVE_SEGMENTS + 100 {
        path.push_str(" A1 1 0 0 1 0 0");
    }
    assert_eq!(
        parse_svg_design(svg(&path).as_bytes()).unwrap_err(),
        SvgImportError::TooLarge
    );
}

#[test]
fn arc_processing_point_cap_is_checked_before_sampling() {
    let mut path = String::from("M70 50");
    let endpoints = ["50 60", "30 50", "50 40", "70 50"];
    // 256 samples per arc: the most arcs one path can hold.
    for i in 0..lasercraft::curves::MAX_PROCESSING_POINTS / 256 {
        path.push_str(&format!(" A20 10 0 0 1 {}", endpoints[i % 4]));
    }
    assert!(parse_svg_design(svg(&path).as_bytes()).is_ok());
    path.push_str(" A20 10 0 0 1 50 60");
    assert_eq!(
        parse_svg_design(svg(&path).as_bytes()).unwrap_err(),
        SvgImportError::TooLarge
    );
}

#[test]
fn small_and_nearly_full_sweeps_are_retained_or_rejected_explicitly() {
    let small = curve("M10 10 A1000000 1000000 0 0 1 10.000001 10");
    let CurveSegment::Arc { sweep_angle, .. } = small.segments[0] else {
        panic!()
    };
    assert!(sweep_angle > 0. && sweep_angle < 1e-10);
    let near_full = curve("M10 10 A20 20 0 1 1 10.000001 10");
    let CurveSegment::Arc { sweep_angle, .. } = near_full.segments[0] else {
        panic!()
    };
    assert!(sweep_angle > std::f64::consts::TAU - 1e-6 && sweep_angle < std::f64::consts::TAU);
    let command = near_full.segments[0]
        .svg_command(
            near_full.start,
            lasercraft::curves::CurveTransform::default(),
        )
        .unwrap();
    assert_eq!(command.matches('A').count(), 2);
}
