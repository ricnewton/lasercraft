use lasercraft::{
    Controller,
    curves::CurveSegment,
    model::Point,
    svg_import::{SvgGeometry, parse_svg_design},
};

fn svg(body: &str) -> Vec<u8> {
    format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="100mm" height="100mm" viewBox="0 0 100 100" fill="none" stroke="black">{body}</svg>"#).into_bytes()
}
fn p(x: f64, y: f64) -> Point {
    Point { x, y }
}
fn path(body: &str) -> Vec<Point> {
    let design = parse_svg_design(&svg(body)).unwrap();
    let SvgGeometry::Path { points_mm } = &design.leaves[0] else {
        panic!("expected path")
    };
    points_mm.clone()
}
fn close(actual: Point, expected: Point) {
    assert!(
        (actual.x - expected.x).abs() < 1e-9,
        "x: {actual:?} != {expected:?}"
    );
    assert!(
        (actual.y - expected.y).abs() < 1e-9,
        "y: {actual:?} != {expected:?}"
    );
}

#[test]
fn transform_list_order_and_matrix_use_column_vectors() {
    close(
        path(r#"<path transform="translate(10,5) scale(2,3)" d="M1 2 L2 2"/>"#)[0],
        p(12., 11.),
    );
    close(
        path(r#"<path transform="scale(2,3) translate(10,5)" d="M1 2 L2 2"/>"#)[0],
        p(22., 21.),
    );
    close(
        path(r#"<path transform="matrix(1,2,3,4,5,6)" d="M7 8 L8 8"/>"#)[0],
        p(36., 52.),
    );
}

#[test]
fn nested_groups_map_retained_curves_and_restore_sibling_style() {
    let design = parse_svg_design(&svg(
        r##"<g fill="red" stroke="red" transform="translate(10,5)">
      <g style="fill:none;stroke:black" transform="scale(2,3)">
        <path id="curve" d="M1 2 Q3 4 5 6 C7 8 9 10 11 12"/>
      </g></g><path d="M1 2 L2 2"/>"##,
    ))
    .unwrap();
    assert_eq!(design.leaves.len(), 2);
    let SvgGeometry::CurvePath { geometry } = &design.leaves[0] else {
        panic!("curve")
    };
    close(geometry.start, p(12., 11.));
    assert_eq!(
        geometry.segments[0],
        CurveSegment::Quadratic {
            control: p(16., 17.),
            to: p(20., 23.)
        }
    );
    assert_eq!(
        geometry.segments[1],
        CurveSegment::Cubic {
            control1: p(24., 29.),
            control2: p(28., 35.),
            to: p(32., 41.)
        }
    );
    assert_eq!(
        design.leaves[1],
        SvgGeometry::Path {
            points_mm: vec![p(1., 2.), p(2., 2.)]
        }
    );
}

#[test]
fn rotation_center_reflection_skew_and_rectangle_corners() {
    let rotated = path(r#"<path transform="rotate(90,10,20)" d="M11 20 L12 20"/>"#);
    close(rotated[0], p(10., 21.));
    let reflected = path(r#"<path transform="scale(-1,1)" d="M1 2 L2 2"/>"#);
    close(reflected[0], p(-1., 2.));
    let skewed = path(r#"<path transform="skewX(45) skewY(45)" d="M1 2 L2 2"/>"#);
    close(skewed[0], p(4., 3.));
    let corners = path(r#"<rect transform="skewX(45)" x="1" y="2" width="3" height="4"/>"#);
    for (actual, expected) in
        corners
            .into_iter()
            .zip([p(3., 2.), p(6., 2.), p(10., 6.), p(7., 6.), p(3., 2.)])
    {
        close(actual, expected);
    }
    assert_eq!(
        parse_svg_design(&svg(
            r#"<rect transform="scale(-2,3)" x="1" y="2" width="3" height="4"/>"#
        ))
        .unwrap()
        .leaves[0],
        SvgGeometry::Rectangle {
            x_mm: -8.,
            y_mm: 6.,
            width_mm: 6.,
            height_mm: 12.
        }
    );
}

#[test]
fn late_unknown_and_budgets_leave_controller_atomic_and_next_id_intact() {
    let good = svg(r#"<g transform="translate(2,3)"><rect width="10" height="10"/></g>"#);
    let mut controller = Controller::new();
    let first = controller.import_svg_design(&good).unwrap();
    let before = (
        controller.json().unwrap(),
        controller.vector_state(),
        controller.can_undo(),
        controller.can_redo(),
    );
    // A shape with a broken transform is skipped, so a file of only such shapes is
    // refused; a broken group transform refuses the whole file.
    let mut rejected = vec![
        svg(r#"<g><text/></g>"#),
        svg(r#"<path transform="scale(0)" d="M1 2 L2 3"/>"#),
        svg(
            r#"<path transform="matrix(1e308,0,0,1e308,0,0) matrix(1e308,0,0,1e308,0,0)" d="M1 2 L2 3"/>"#,
        ),
        svg(r#"<path transform="translate(1,)" d="M1 2 L2 3"/>"#),
        svg(r#"<path transform="translate(1)translate(2)" d="M1 2 L2 3"/>"#),
        svg(r#"<path transform="rotate(10,1)" d="M1 2 L2 3"/>"#),
        svg(r#"<path d="M1 2 L2 3"/><g transform="matrix(1,0,0,0,0,0)"/>"#),
    ];
    rejected.push(svg(&format!(
        "{}<path d=\"M1 2 L2 3\"/>",
        "<g>".repeat(33) + &"</g>".repeat(33)
    )));
    rejected.push(svg(&format!(
        "<path transform=\"{}\" d=\"M1 2 L2 3\"/>",
        "translate(1) ".repeat(33)
    )));
    for input in rejected {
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
    let next = controller.import_svg_design(&good).unwrap();
    assert_eq!(next.shape_ids[0], first.shape_ids[0] + 1);
    assert!(controller.undo());
    assert_eq!(controller.json().unwrap(), before.0);
    let saved = controller.json().unwrap();
    let mut reloaded = Controller::new();
    reloaded.load_json(&saved).unwrap();
    assert_eq!(reloaded.json().unwrap(), saved);
}

#[test]
fn root_transform_applies_like_a_group_around_the_content() {
    let body = r#"<path d="M1 2 L2 3"/><rect x="5" width="2" height="4"/>"#;
    let transform = "matrix(0 2 -2 0 7 9)";
    let input = String::from_utf8(svg(body))
        .unwrap()
        .replace("viewBox=", &format!("transform=\"{transform}\" viewBox="));
    let wrapped = svg(&format!(r#"<g transform="{transform}">{body}</g>"#));
    let root = parse_svg_design(input.as_bytes()).unwrap();
    let group = parse_svg_design(&wrapped).unwrap();
    assert_eq!(root.leaves, group.leaves);
    assert_eq!(
        root.leaves[0],
        SvgGeometry::Path {
            points_mm: vec![p(3.0, 11.0), p(1.0, 13.0)]
        }
    );
}

#[test]
fn source_groups_retain_unary_ancestors_with_atomic_undo() {
    let input = svg(
        r#"<g transform="translate(1,2)"><rect width="3" height="4"/></g><g transform="translate(10,20)"><path d="M0 0 L2 0"/></g>"#,
    );
    let parsed = parse_svg_design(&input).unwrap();
    assert_eq!(parsed.leaves.len(), 2);
    let mut controller = Controller::new();
    let before = controller.json().unwrap();
    let imported = controller.import_svg_design(&input).unwrap();
    assert_eq!(imported.shape_ids.len(), 2);
    assert!(imported.group_id.is_some());
    use lasercraft::model::{GroupMember as M, ShapeGroup};
    assert_eq!(
        controller.document().groups,
        vec![
            ShapeGroup {
                id: 1,
                members: vec![M::Group { id: 2 }, M::Group { id: 3 }]
            },
            ShapeGroup {
                id: 2,
                members: vec![M::Shape { id: 1 }]
            },
            ShapeGroup {
                id: 3,
                members: vec![M::Shape { id: 2 }]
            },
        ]
    );
    let saved = controller.json().unwrap();
    let mut reloaded = Controller::new();
    reloaded.load_json(&saved).unwrap();
    assert_eq!(reloaded.json().unwrap(), saved);
    assert!(controller.undo());
    assert_eq!(controller.json().unwrap(), before);
    assert!(controller.redo());
    assert_eq!(controller.json().unwrap(), saved);
}
