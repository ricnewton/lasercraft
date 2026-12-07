use lasercraft::{
    Controller,
    model::{Point, Shape},
};

const MM: &[u8] = include_bytes!("../tests/fixtures/specs/draft/fixtures/UI-008/rectangle-mm.svg");
const PX: &[u8] = include_bytes!("../tests/fixtures/specs/draft/fixtures/UI-008/rectangle-px.svg");

fn rectangle(c: &Controller, index: usize, expected: [f64; 4]) {
    let Shape::Rectangle {
        x,
        y,
        width,
        height,
        ..
    } = c.document().shapes[index]
    else {
        panic!("expected native rectangle")
    };
    for (actual, expected) in [x, y, width, height].into_iter().zip(expected) {
        assert!((actual - expected).abs() < 1e-9, "{actual} != {expected}");
    }
}

#[test]
fn observed_geometry_history_and_repeated_imports() {
    let mut c = Controller::new();
    let id = c.import_svg_rectangle(MM).unwrap();
    rectangle(&c, 0, [130., 135., 40., 30.]);
    assert_eq!(c.vector_state().selected_id, Some(id));
    assert!(c.undo());
    assert!(c.document().shapes.is_empty());
    assert!(!c.can_undo());
    assert!(c.redo());
    assert_eq!(c.vector_state().selected_id, Some(id));
    rectangle(&c, 0, [130., 135., 40., 30.]);
    assert!(c.undo());
    c.import_svg_rectangle(PX).unwrap();
    let w = 40. * 25.4 / 72.;
    let h = 30. * 25.4 / 72.;
    rectangle(&c, 0, [154. - w / 2., 154. - h / 2., w, h]);
    assert!(!c.can_redo());
    c.clear();
    c.import_svg_rectangle(PX).unwrap();
    rectangle(&c, 0, [150. - w / 2., 150. - h / 2., w, h]);
}

#[test]
fn rejected_import_preserves_document_selection_history_and_vector() {
    let mut c = Controller::new();
    c.import_svg_rectangle(MM).unwrap();
    let before = (
        c.json().unwrap(),
        c.vector_state(),
        c.can_undo(),
        c.can_redo(),
    );
    assert!(c.import_svg_rectangle(b"<svg><path/></svg>").is_err());
    assert_eq!(
        before,
        (
            c.json().unwrap(),
            c.vector_state(),
            c.can_undo(),
            c.can_redo()
        )
    );
    c.import_svg_rectangle(MM).unwrap();
    rectangle(&c, 1, [134., 139., 40., 30.]);
    c.vector_begin().unwrap();
    c.vector_add_point(Point { x: 1., y: 2. }, None).unwrap();
    let before = (
        c.json().unwrap(),
        c.vector_state(),
        c.can_undo(),
        c.can_redo(),
    );
    assert!(c.import_svg_rectangle(MM).is_err());
    assert_eq!(
        before,
        (
            c.json().unwrap(),
            c.vector_state(),
            c.can_undo(),
            c.can_redo()
        )
    );
}

#[test]
fn advanced_center_wraps_after_inclusive_view_boundary_without_undo_rewind() {
    use lasercraft::controller::ImportView;
    let mut c = Controller::new();
    c.set_import_view(ImportView {
        min: Point { x: 140., y: 140. },
        max: Point { x: 154., y: 154. },
    })
    .unwrap();
    // Publishing a view does not move the already pending centre150.
    c.import_svg_rectangle(MM).unwrap();
    rectangle(&c, 0, [130., 135., 40., 30.]);
    c.import_svg_rectangle(MM).unwrap();
    rectangle(&c, 1, [134., 139., 40., 30.]); //154 lies exactly on inclusive edge.
    assert!(c.undo());
    c.import_svg_rectangle(MM).unwrap();
    rectangle(&c, 1, [127., 132., 40., 30.]); //next had reset to midpoint147.
    let state = (c.json().unwrap(), c.vector_state());
    assert!(
        c.set_import_view(ImportView {
            min: Point { x: f64::NAN, y: 0. },
            max: Point { x: 1., y: 1. }
        })
        .is_err()
    );
    assert_eq!(state, (c.json().unwrap(), c.vector_state()));
    c.import_svg_rectangle(MM).unwrap();
    rectangle(&c, 2, [131., 136., 40., 30.]); //failed view update retained next151.
}

#[test]
fn bounds_and_exhausted_ids_reject_before_history_or_placement_changes() {
    let mut c = Controller::new();
    let oversized = std::str::from_utf8(MM)
        .unwrap()
        .replace("width=\"40\"", "width=\"1000\"");
    assert!(c.import_svg_rectangle(oversized.as_bytes()).is_err());
    assert!(!c.can_undo());
    c.import_svg_rectangle(MM).unwrap();
    rectangle(&c, 0, [130., 135., 40., 30.]);
    let exhausted = lasercraft::model::Document {
        shapes: vec![lasercraft::model::Shape::Rectangle {
            id: u64::MAX,
            reflection: Default::default(),
            corners: Default::default(),
            x: 1.0,
            y: 1.0,
            width: 1.0,
            height: 1.0,
            transform: Default::default(),
        }],
        ..Default::default()
    }
    .with_vector_bindings();
    c.load_json(&serde_json::to_vec(&exhausted).unwrap())
        .unwrap();
    let before = (c.json().unwrap(), c.vector_state());
    assert!(c.import_svg_rectangle(MM).is_err());
    assert_eq!(before, (c.json().unwrap(), c.vector_state()));
    assert!(!c.can_undo());
}
