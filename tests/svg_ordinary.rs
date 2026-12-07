use lasercraft::{
    Controller,
    curves::CurveSegment,
    model::Point,
    svg_import::{
        SvgGeometry, SvgImportError, SvgUnitProfile, parse_svg_design, parse_svg_rectangle,
    },
};

const STYLED: &[u8] = include_bytes!("svg_ordinary_fixtures/styled-cut.svg");
const GROUP: &[u8] = include_bytes!("svg_ordinary_fixtures/group-transform.svg");
const SUBPATHS: &[u8] = include_bytes!("svg_ordinary_fixtures/closed-curve-subpaths.svg");
const EFFECT: &[u8] = include_bytes!("svg_ordinary_fixtures/effect-after-cut.svg");
const PIXEL: &[u8] = include_bytes!("svg_ordinary_fixtures/pixel-cut.svg");

fn point(x: f64, y: f64) -> Point {
    Point { x, y }
}

#[test]
fn styled_cut_preserves_three_separate_physical_contours() {
    let design = parse_svg_design(STYLED).unwrap();
    assert_eq!(design.leaves.len(), 3);
    assert_eq!(
        design.leaves[0],
        SvgGeometry::Rectangle {
            x_mm: 10.0,
            y_mm: 10.0,
            width_mm: 40.0,
            height_mm: 20.0,
        }
    );
    let SvgGeometry::CurvePath { geometry } = &design.leaves[1] else {
        panic!("curve geometry expected")
    };
    assert_eq!(geometry.start, point(60.0, 10.0));
    assert_eq!(geometry.segments.len(), 2);
    assert_eq!(
        geometry.segments[0],
        CurveSegment::Quadratic {
            control: point(70.0, 0.0),
            to: point(80.0, 10.0),
        }
    );
    assert_eq!(
        geometry.segments[1],
        CurveSegment::Cubic {
            control1: point(90.0, 20.0),
            control2: point(90.0, 30.0),
            to: point(80.0, 30.0),
        }
    );
    assert_eq!(
        design.leaves[2],
        SvgGeometry::Path {
            points_mm: vec![
                point(10.0, 50.0),
                point(30.0, 50.0),
                point(30.0, 60.0),
                point(10.0, 50.0),
            ],
        }
    );
    // The older, single-rectangle reference action remains deliberately strict.
    assert_eq!(
        parse_svg_rectangle(STYLED),
        Err(SvgImportError::Unsupported)
    );
}

#[test]
fn pixel_viewbox_uses_retained_reference_scale() {
    assert_eq!(
        parse_svg_design(PIXEL).unwrap().leaves,
        vec![SvgGeometry::Rectangle {
            x_mm: 6.35,
            y_mm: 6.35,
            width_mm: 12.7,
            height_mm: 6.35,
        }]
    );
}

#[test]
fn explicit_pixel_profile_survives_history_and_reload() {
    let mut controller = Controller::default();
    controller
        .import_svg_design_with_profile(PIXEL, SvgUnitProfile::Svg96)
        .unwrap();
    let chosen = controller.json().unwrap();
    assert!(controller.undo());
    assert!(controller.redo());
    assert_eq!(controller.json().unwrap(), chosen);
    let mut loaded = Controller::default();
    loaded.load_json(&chosen).unwrap();
    assert_eq!(loaded.json().unwrap(), chosen);
    // This styled ordinary-design fixture remains outside the legacy parser.
    assert_eq!(parse_svg_rectangle(PIXEL), Err(SvgImportError::Unsupported));
}

#[test]
fn degenerate_contours_refuse_and_effects_are_ignored() {
    assert!(parse_svg_design(SUBPATHS).is_err()); // Its second contour is a two-vertex retrace.
    let effect = parse_svg_design(EFFECT).unwrap();
    assert_eq!(effect.leaves.len(), 2);
    assert!(effect.warnings.is_empty());
}

#[test]
fn nested_group_fixture_flattens_with_composed_transform() {
    assert_eq!(
        parse_svg_design(GROUP).unwrap().leaves,
        vec![SvgGeometry::Path {
            points_mm: vec![point(10.0, 5.0), point(50.0, 5.0)]
        }]
    );
}

#[test]
fn style_precedence_and_malformed_declarations_are_bounded() {
    let base = r##"<svg xmlns="http://www.w3.org/2000/svg" width="40mm" height="40mm" viewBox="0 0 40 40" fill="red" stroke="red" style="fill:none;stroke:black"><path d="M0 0 L10 10" stroke="red" style="stroke:#000"/></svg>"##;
    assert_eq!(parse_svg_design(base.as_bytes()).unwrap().leaves.len(), 1);
    // Paint servers, opacity, repeated and malformed declarations are tolerated as in
    // browsers; the last declaration wins.
    for relaxed in [
        base.replace("stroke:#000", "stroke:url(#paint)"),
        base.replace("stroke:#000", "stroke:#000;opacity:0.5"),
        base.replace("stroke:#000", "stroke:#000;stroke:red"),
        base.replace("stroke:#000", "stroke"),
        base.replace("stroke:#000", "stroke:none ! important;stroke:#000"),
    ] {
        assert_eq!(
            parse_svg_design(relaxed.as_bytes()).unwrap().leaves.len(),
            1
        );
    }
    // An unpainted shape is skipped.
    let unpainted = base.replace("stroke:#000", "stroke:none");
    assert_eq!(
        parse_svg_design(unpainted.as_bytes()),
        Err(SvgImportError::Empty)
    );
}

#[test]
fn styled_cut_survives_controller_save_and_reload() {
    let mut controller = Controller::default();
    let imported = controller.import_svg_design(STYLED).unwrap();
    assert_eq!(imported.shape_ids.len(), 3);
    let saved = controller.json().unwrap();
    let mut reloaded = Controller::default();
    reloaded.load_json(&saved).unwrap();
    assert_eq!(reloaded.json().unwrap(), saved);
}
