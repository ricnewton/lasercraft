use lasercraft::{
    Controller,
    model::Shape,
    svg_import::{SvgUnitProfile, parse_vector_design},
};

const DXF: &[u8] = include_bytes!("fixtures/vector-import/plate.dxf");
const PDF: &[u8] = include_bytes!("fixtures/vector-import/plate.pdf");

fn bounds(c: &Controller) -> (f64, f64) {
    let (mut min, mut max) = ((f64::MAX, f64::MAX), (f64::MIN, f64::MIN));
    for shape in &c.document().shapes {
        let points = match shape {
            Shape::Path { points, .. } => points.clone(),
            Shape::CurvePath {
                geometry,
                transform,
                ..
            } => lasercraft::curves::world_layout_polyline(geometry, *transform).unwrap(),
            other => panic!("unexpected {other:?}"),
        };
        for p in points {
            min = (min.0.min(p.x), min.1.min(p.y));
            max = (max.0.max(p.x), max.1.max(p.y));
        }
    }
    (max.0 - min.0, max.1 - min.1)
}

#[test]
fn dxf_imports_as_one_placed_grouped_undoable_design() {
    let mut c = Controller::default();
    let imported = c
        .import_vector_design(DXF, SvgUnitProfile::Studio72)
        .unwrap();
    // Outline, slot, two block holes, arc and line; the text label is skipped.
    assert_eq!(imported.shape_ids.len(), 6);
    assert!(imported.group_id.is_some());
    assert_eq!(
        imported.warnings,
        vec!["Text was skipped; convert text to outlines before importing"]
    );
    let (width, height) = bounds(&c);
    assert!((width - 60.0).abs() < 1e-6 && (height - 40.0).abs() < 1e-6);
    let saved = c.json().unwrap();
    let mut reloaded = Controller::default();
    reloaded.load_json(&saved).unwrap();
    assert_eq!(reloaded.json().unwrap(), saved);
    assert!(c.undo());
    assert!(c.document().shapes.is_empty());
}

#[test]
fn pdf_and_illustrator_bytes_import_in_millimetres() {
    let mut c = Controller::default();
    let imported = c
        .import_vector_design(PDF, SvgUnitProfile::Studio72)
        .unwrap();
    assert_eq!(imported.shape_ids.len(), 2);
    let (width, height) = bounds(&c);
    assert!((width - 60.0).abs() < 1e-3 && (height - 40.0).abs() < 1e-3);
}

#[test]
fn format_is_recognised_from_content() {
    let svg = br#"<?xml version="1.0"?><svg xmlns="http://www.w3.org/2000/svg" width="10mm" height="10mm" viewBox="0 0 10 10"><rect width="5" height="5"/></svg>"#;
    assert_eq!(
        parse_vector_design(svg, SvgUnitProfile::Studio72)
            .unwrap()
            .leaves
            .len(),
        1
    );
    assert_eq!(
        parse_vector_design(DXF, SvgUnitProfile::Studio72)
            .unwrap()
            .leaves
            .len(),
        6
    );
    assert_eq!(
        parse_vector_design(PDF, SvgUnitProfile::Studio72)
            .unwrap()
            .leaves
            .len(),
        2
    );
    let postscript = parse_vector_design(b"%!PS-Adobe-3.0 EPSF", SvgUnitProfile::Studio72);
    assert_eq!(
        postscript.unwrap_err().to_string(),
        "The file uses a format or feature Lasercraft can't import"
    );
}
