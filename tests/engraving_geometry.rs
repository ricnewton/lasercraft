use lasercraft::{
    curves::{CurveGeometry, CurveSegment, CurveTransform},
    engraving_geometry::{engraving_region, shape_geometry},
    material_context::{EngravingStyle, FillSettings},
    model::{Point, Shape},
    score::PlanarTranslation,
    text::{FontRegistry, TextSpec},
    vector_fill::{FillError, FillPhase, compile_rectangle},
};

fn p(x: f64, y: f64) -> Point {
    Point { x, y }
}
fn outline(width: f64) -> FillSettings {
    FillSettings {
        engraving_style: EngravingStyle::Outline,
        outline_width_mm: width,
        density_lines_per_cm: 100,
        ..Default::default()
    }
}
fn compile(shape: &Shape, settings: &FillSettings) -> lasercraft::vector_fill::FillItem {
    compile_rectangle(shape, settings, PlanarTranslation::document_coordinates()).unwrap()
}

#[test]
fn every_native_vector_boundary_has_an_outline_region() {
    let t = CurveTransform::default();
    let shapes = [
        Shape::Rectangle {
            id: 1,
            reflection: Default::default(),
            corners: Default::default(),
            transform: Default::default(),
            x: 10.,
            y: 10.,
            width: 10.,
            height: 10.,
        },
        Shape::Ellipse {
            id: 2,
            radius_x: 5.,
            radius_y: 3.,
            transform: CurveTransform {
                translate_x: 15.,
                translate_y: 15.,
                ..t
            },
        },
        Shape::Line {
            id: 3,
            start: p(10., 10.),
            end_point: p(10., 10.),
            transform: t,
        },
        Shape::Path {
            id: 4,
            points: vec![p(10., 10.), p(20., 10.), p(15., 20.)],
            transform: t,
        },
        Shape::CurvePath {
            id: 5,
            geometry: CurveGeometry {
                start: p(10., 10.),
                segments: vec![CurveSegment::Quadratic {
                    control: p(15., 20.),
                    to: p(20., 10.),
                }],
            },
            transform: t,
        },
        Shape::RegularPolygon {
            id: 6,
            nominal_width: 10.,
            nominal_height: 10.,
            count: 5,
            transform: CurveTransform {
                translate_x: 15.,
                translate_y: 15.,
                ..t
            },
        },
        Shape::Star {
            id: 7,
            nominal_width: 10.,
            nominal_height: 10.,
            count: 5,
            inner_scale: 0.5,
            transform: CurveTransform {
                translate_x: 15.,
                translate_y: 15.,
                ..t
            },
        },
    ];
    for shape in shapes {
        let geometry = shape_geometry(&shape).unwrap();
        assert!(!geometry.path.elements().is_empty(), "{}", shape.id());
        assert!(
            !engraving_region(&shape, EngravingStyle::Outline, 0.5)
                .unwrap()
                .elements()
                .is_empty()
        );
        let compiled = compile(&shape, &outline(0.5));
        assert!(compiled.processing_length_mm > 0., "{}", shape.id());
        assert_eq!(compiled.pitch_mm, 0.1);
    }
}

#[test]
fn open_path_cannot_fill_and_rectangle_band_lights_only_edges() {
    let open = Shape::Path {
        id: 1,
        points: vec![p(0., 0.), p(10., 0.), p(10., 10.)],
        transform: Default::default(),
    };
    assert!(!shape_geometry(&open).unwrap().fill_eligible);
    assert!(matches!(
        compile_rectangle(
            &open,
            &FillSettings::default(),
            PlanarTranslation::document_coordinates()
        ),
        Err(FillError::Geometry)
    ));
    let rect = Shape::Rectangle {
        id: 2,
        reflection: Default::default(),
        corners: Default::default(),
        transform: Default::default(),
        x: 10.,
        y: 10.,
        width: 10.,
        height: 10.,
    };
    let compiled = compile(&rect, &outline(0.5));
    let center_row = compiled
        .moves
        .iter()
        .find(|m| m.phase == FillPhase::Powered && (m.destination_mm.y - 15.).abs() < 0.1)
        .unwrap()
        .row_index;
    let row: Vec<_> = compiled
        .moves
        .iter()
        .filter(|m| m.row_index == center_row)
        .collect();
    let powered: Vec<_> = row
        .iter()
        .filter(|m| m.phase == FillPhase::Powered)
        .collect();
    assert_eq!(powered.len(), 2);
    assert!(powered.iter().any(|m| m.destination_mm.x < 11.));
    assert!(powered.iter().any(|m| m.destination_mm.x > 19.));
    for pair in row.windows(2).filter(|w| w[1].phase == FillPhase::Powered) {
        assert_eq!(pair[0].phase, FillPhase::Entry);
        assert!((pair[0].destination_mm.x - pair[1].destination_mm.x).abs() < 0.6);
    }
}

#[test]
fn concave_fill_preserves_empty_notch_and_width_guards() {
    let concave = Shape::Path {
        id: 1,
        points: vec![
            p(10., 10.),
            p(20., 10.),
            p(20., 20.),
            p(17., 20.),
            p(17., 13.),
            p(13., 13.),
            p(13., 20.),
            p(10., 20.),
            p(10., 10.),
        ],
        transform: Default::default(),
    };
    let fill = compile(
        &concave,
        &FillSettings {
            density_lines_per_cm: 100,
            ..Default::default()
        },
    );
    let row_index = fill
        .moves
        .iter()
        .find(|m| (m.destination_mm.y - 15.).abs() < 0.06 && m.phase == FillPhase::Powered)
        .unwrap()
        .row_index;
    let row: Vec<_> = fill
        .moves
        .iter()
        .filter(|m| m.row_index == row_index && m.phase == FillPhase::Powered)
        .collect();
    assert_eq!(row.len(), 2);
    for width in [0., f64::NAN, f64::INFINITY, 20.01] {
        assert!(matches!(
            engraving_region(&concave, EngravingStyle::Outline, width),
            Err(FillError::Settings)
        ));
    }
}

#[test]
fn text_uses_all_glyph_contours_and_keeps_counter_dark() {
    let fonts = FontRegistry::standard();
    let spec = TextSpec::new("O", fonts.list()[0].clone(), 72.);
    let layout = fonts.shape(&spec).unwrap();
    assert_eq!(layout.outline.contours.len(), 2);
    let shape = Shape::Text {
        id: 8,
        spec,
        layout,
        transform: Default::default(),
    };
    let geometry = shape_geometry(&shape).unwrap();
    assert_eq!(
        geometry
            .path
            .elements()
            .iter()
            .filter(|e| matches!(e, kurbo::PathEl::MoveTo(_)))
            .count(),
        2
    );
    let fill = compile(
        &shape,
        &FillSettings {
            density_lines_per_cm: 100,
            ..Default::default()
        },
    );
    let mut counts = std::collections::BTreeMap::new();
    for move_ in fill.moves.iter().filter(|m| m.phase == FillPhase::Powered) {
        *counts.entry(move_.row_index).or_insert(0_usize) += 1;
    }
    assert!(counts.values().any(|count| *count == 2));
    let band = compile(&shape, &outline(0.5));
    assert!(band.moves.iter().any(|m| m.phase == FillPhase::Powered));
}

#[test]
fn large_or_nonfinite_input_is_refused_before_scan_allocation() {
    let long_line = Shape::Line {
        id: 9,
        start: p(0., 0.),
        end_point: p(100_000., 0.),
        transform: Default::default(),
    };
    assert!(matches!(
        compile_rectangle(
            &long_line,
            &outline(0.5),
            PlanarTranslation::document_coordinates()
        ),
        Err(FillError::Resource)
    ));
    let bad = Shape::Path {
        id: 10,
        points: vec![p(0., 0.), p(f64::NAN, 1.)],
        transform: Default::default(),
    };
    assert!(matches!(shape_geometry(&bad), Err(FillError::Geometry)));
}

/// Studio (flip-units-2026-12.md §1): the hatch ignores a flip. Rows run from
/// the top of the box, the first left to right, on a grid anchored at the box's
/// top-left; a flipped outline is filled again on that grid, not mirrored.
#[test]
fn flipped_fill_is_refilled_on_the_box_grid() {
    let l_shape = |transform| Shape::Path {
        id: 1,
        points: vec![
            p(10., 10.),
            p(15.5, 10.),
            p(15.5, 12.2),
            p(12.3, 12.2),
            p(12.3, 14.8),
            p(10., 14.8),
            p(10., 10.),
        ],
        transform,
    };
    let spans = |shape: &Shape| {
        let fill = compile(
            shape,
            &FillSettings {
                density_lines_per_cm: 10,
                ..Default::default()
            },
        );
        fill.moves
            .windows(2)
            .filter(|w| w[0].phase == FillPhase::Entry && w[1].phase == FillPhase::Powered)
            .map(|w| {
                (
                    w[0].row_index,
                    w[0].destination_mm.y,
                    w[0].destination_mm.x,
                    w[1].destination_mm.x,
                )
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        spans(&l_shape(CurveTransform::default())),
        [
            (0, 10., 10., 15.),
            (1, 11., 15., 10.),
            (2, 12., 10., 12.),
            (3, 13., 12., 10.),
            (4, 14., 10., 12.),
        ]
    );
    // Shift+H about the box centre (12.75): the box and its grid stay put and
    // the notch side is snapped to the grid (13, not the mirrored 13.5).
    let flipped = CurveTransform {
        scale_x: -1.,
        translate_x: 25.5,
        ..Default::default()
    };
    assert_eq!(
        spans(&l_shape(flipped)),
        [
            (0, 10., 10., 15.),
            (1, 11., 15., 10.),
            (2, 12., 13., 15.),
            (3, 13., 15., 13.),
            (4, 14., 13., 15.),
        ]
    );
    // Shift+V: still from the top, first row left to right.
    let flipped = CurveTransform {
        scale_y: -1.,
        translate_y: 24.8,
        ..Default::default()
    };
    assert_eq!(
        spans(&l_shape(flipped)),
        [
            (0, 10., 10., 12.),
            (1, 11., 12., 10.),
            (2, 12., 10., 12.),
            (3, 13., 15., 10.),
            (4, 14., 10., 15.),
        ]
    );
}
