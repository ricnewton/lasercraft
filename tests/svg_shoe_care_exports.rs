use lasercraft::{
    Controller,
    svg_import::{SvgGeometry, SvgImportError, SvgUnitProfile, parse_svg_design_with_profile},
};

#[test]
fn shoe_care_exports_preserve_closed_contours_physical_bounds_history_and_reload() {
    for (bytes, expected) in [
        (
            &include_bytes!("svg_ordinary_fixtures/shoe-care-box/01-cut-through-square.svg")[..],
            &[(5., 5., 20., 20.)][..],
        ),
        (
            &include_bytes!("svg_ordinary_fixtures/shoe-care-box/02-slot-fit-gauge.svg")[..],
            &[(5., 5., 120., 35.), (5., 50., 40., 12.)][..],
        ),
        (
            &include_bytes!("svg_ordinary_fixtures/shoe-care-box/03-lamination-rectangle.svg")[..],
            &[(5., 5., 60., 80.)][..],
        ),
    ] {
        for profile in [SvgUnitProfile::Studio72, SvgUnitProfile::Svg96] {
            let parsed = parse_svg_design_with_profile(bytes, profile).unwrap();
            assert_eq!(parsed.leaves.len(), expected.len());
            for (leaf, &(x, y, w, h)) in parsed.leaves.iter().zip(expected) {
                let SvgGeometry::Path { points_mm } = leaf else {
                    panic!("expected polygon contour")
                };
                assert_eq!(points_mm.first(), points_mm.last());
                let min_x = points_mm.iter().map(|p| p.x).fold(f64::INFINITY, f64::min);
                let min_y = points_mm.iter().map(|p| p.y).fold(f64::INFINITY, f64::min);
                let max_x = points_mm
                    .iter()
                    .map(|p| p.x)
                    .fold(f64::NEG_INFINITY, f64::max);
                let max_y = points_mm
                    .iter()
                    .map(|p| p.y)
                    .fold(f64::NEG_INFINITY, f64::max);
                assert_eq!((min_x, min_y, max_x - min_x, max_y - min_y), (x, y, w, h));
            }
            let mut controller = Controller::new();
            let before = controller.json().unwrap();
            controller
                .import_svg_design_with_profile(bytes, profile)
                .unwrap();
            let imported = controller.json().unwrap();
            assert!(controller.undo());
            assert_eq!(controller.json().unwrap(), before);
            assert!(controller.redo());
            assert_eq!(controller.json().unwrap(), imported);
            let mut reloaded = Controller::new();
            reloaded.load_json(&imported).unwrap();
            assert_eq!(reloaded.json().unwrap(), imported);
        }
    }
}

#[test]
fn any_visible_paint_imports_and_unpainted_shapes_are_skipped() {
    let source = std::str::from_utf8(include_bytes!(
        "svg_ordinary_fixtures/shoe-care-box/01-cut-through-square.svg"
    ))
    .unwrap();
    let baseline =
        parse_svg_design_with_profile(source.as_bytes(), SvgUnitProfile::Studio72).unwrap();
    // Paint does not change the outline, so every visible paint gives the same
    // geometry; only the colour that picks a layer differs.
    for colour in [
        "red",
        "BLUE",
        "#f00",
        "rgb(255, 0, 0)",
        "#ff000080",
        "transparent",
        "url(#paint)",
        "currentColor",
    ] {
        let svg = source.replace("#ff0000", colour);
        let parsed =
            parse_svg_design_with_profile(svg.as_bytes(), SvgUnitProfile::Studio72).unwrap();
        assert_eq!(parsed.leaves, baseline.leaves, "{colour}");
    }
    let svg = source.replace("#ff0000", "none");
    assert_eq!(
        parse_svg_design_with_profile(svg.as_bytes(), SvgUnitProfile::Studio72),
        Err(SvgImportError::Empty)
    );
}
