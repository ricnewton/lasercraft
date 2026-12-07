use lasercraft::{
    Controller,
    model::Point,
    processing::compile_processing_document,
    score::PlanarTranslation,
    svg_import::{SvgGeometry, SvgUnitProfile, parse_svg_design, parse_svg_design_with_profile},
};

fn svg(body: &str) -> String {
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="100mm" height="100mm" viewBox="0 0 100 100" fill="none" stroke="black">{body}</svg>"##
    )
}

fn p(x: f64, y: f64) -> Point {
    Point { x, y }
}

#[test]
fn line_defaults_and_primitives_match_paths_with_inherited_transform() {
    let imported = parse_svg_design(svg(r#"<g transform="translate(3 4)"><line x2="5"/><polyline points="1,2 3-4 5e0,6"/><polygon points="10,10 20,10 20,20"/></g>"#).as_bytes()).unwrap();
    assert_eq!(
        imported.leaves[0],
        SvgGeometry::Path {
            points_mm: vec![p(3.0, 4.0), p(8.0, 4.0)]
        }
    );
    assert_eq!(
        imported.leaves[1],
        SvgGeometry::Path {
            points_mm: vec![p(4.0, 6.0), p(6.0, 0.0), p(8.0, 10.0)]
        }
    );
    assert_eq!(
        imported.leaves[2],
        SvgGeometry::Path {
            points_mm: vec![p(13.0, 14.0), p(23.0, 14.0), p(23.0, 24.0), p(13.0, 14.0)]
        }
    );
    let path = parse_svg_design(
        svg(r#"<g transform="translate(3 4)"><path d="M10 10 L20 10 L20 20 Z"/></g>"#).as_bytes(),
    )
    .unwrap();
    assert_eq!(path.leaves[0], imported.leaves[2]);
}

#[test]
fn primitive_point_lists_reject_malformed_and_degenerate_geometry() {
    for points in [
        "",
        "1",
        "1 2 3",
        "1,,2 3,4",
        "1 2,",
        "1,2,3",
        "1+2 3 4",
        "1 2-3 4",
        "1\u{00a0}2 3 4",
        "1 2 1 2",
        "NaN 2 3 4",
        "1e999 2 3 4",
    ] {
        let input = svg(&format!(r#"<polyline points="{points}"/>"#));
        assert!(
            parse_svg_design(input.as_bytes()).is_err(),
            "accepted {points:?}"
        );
    }
    for points in ["1 2", "1 2 2 2", "1 2 3 4 1 2"] {
        let input = svg(&format!(r#"<polygon points="{points}"/>"#));
        assert!(
            parse_svg_design(input.as_bytes()).is_err(),
            "accepted {points:?}"
        );
    }
    for bad in [
        r#"<line x1="2mm"/>"#,
        r#"<line x1="1" x1="2"/>"#,
        r#"<line x1="1" y1="2" x2="1" y2="2"/>"#,
    ] {
        assert!(parse_svg_design(svg(bad).as_bytes()).is_err());
    }
}

#[test]
fn transforms_apply_to_primitive_coordinates_and_pixel_profiles() {
    let input = svg(
        r#"<g transform="translate(4,5)"><polyline transform="matrix(2,0,1,3,6,7)" points="1 2 3 4"/></g>"#,
    );
    assert_eq!(
        parse_svg_design(input.as_bytes()).unwrap().leaves[0],
        SvgGeometry::Path {
            points_mm: vec![p(14.0, 18.0), p(20.0, 24.0)]
        }
    );
    let pixels = r#"<svg xmlns="http://www.w3.org/2000/svg" width="96px" height="96px" viewBox="0 0 96 96" fill="none" stroke="black"><line x1="0" y1="0" x2="96" y2="48"/></svg>"#;
    assert_eq!(
        parse_svg_design_with_profile(pixels.as_bytes(), SvgUnitProfile::Svg96)
            .unwrap()
            .leaves[0],
        SvgGeometry::Path {
            points_mm: vec![p(0.0, 0.0), p(25.4, 12.7)]
        }
    );
}

#[test]
fn point_caps_include_polygon_closure_and_reject_overflow() {
    const MAX: usize = lasercraft::model::MAX_POINTS;
    let mut closed = Vec::with_capacity(MAX);
    for index in 0..MAX - 1 {
        closed.push(format!("{} {}", index, index % 2));
    }
    closed.push("0 0".to_owned());
    let accepted = svg(&format!(r#"<polygon points="{}"/>"#, closed.join(" ")));
    let parsed = parse_svg_design(accepted.as_bytes()).unwrap();
    let SvgGeometry::Path { points_mm } = &parsed.leaves[0] else {
        panic!("path")
    };
    assert_eq!(points_mm.len(), MAX);
    let mut too_many = closed;
    too_many.insert(MAX - 1, format!("{} 0", MAX - 1));
    let rejected = svg(&format!(r#"<polygon points="{}"/>"#, too_many.join(" ")));
    assert!(parse_svg_design(rejected.as_bytes()).is_err());
    let polyline = (0..=MAX)
        .map(|index| format!("{index} 0"))
        .collect::<Vec<_>>()
        .join(" ");
    assert!(
        parse_svg_design(svg(&format!(r#"<polyline points="{polyline}"/>"#)).as_bytes()).is_err()
    );
}

#[test]
fn primitive_contours_compile_like_independent_closed_path_contours() {
    let primitive =
        svg(r#"<polygon points="10 10 20 10 15 20"/><polyline points="30 30 40 30 35 40 30 30"/>"#);
    let equivalent = svg(r#"<path d="M10 10 L20 10 L15 20 Z"/><path d="M30 30 L40 30 L35 40 Z"/>"#);
    let compile = |input: &str| {
        let mut controller = Controller::default();
        controller.import_svg_design(input.as_bytes()).unwrap();
        compile_processing_document(
            controller.document(),
            PlanarTranslation::document_coordinates(),
        )
        .unwrap()
    };
    let primitive = compile(&primitive);
    let equivalent = compile(&equivalent);
    assert_eq!(primitive.items.len(), 2);
    assert_eq!(primitive.items.len(), equivalent.items.len());
    for (actual, expected) in primitive.items.iter().zip(&equivalent.items) {
        assert_eq!(actual.emitted_points, expected.emitted_points);
        assert!(actual.emitted_points.len() >= 4);
        assert_eq!(actual.emitted_points.first(), actual.emitted_points.last());
    }
}

#[test]
fn malformed_tail_does_not_change_controller_history() {
    let valid = svg(r#"<polyline points="1 2 3 4"/>"#);
    let mut controller = Controller::default();
    controller.import_svg_design(valid.as_bytes()).unwrap();
    let before = controller.json().unwrap();
    let mut reloaded = Controller::default();
    reloaded.load_json(&before).unwrap();
    assert_eq!(reloaded.json().unwrap(), before);
    assert!(controller.undo());
    assert!(controller.redo());
    assert_eq!(controller.json().unwrap(), before);
    let malformed = svg(r#"<polygon points="1 1 2 2"/>"#);
    assert!(controller.import_svg_design(malformed.as_bytes()).is_err());
    assert_eq!(controller.json().unwrap(), before);
}
