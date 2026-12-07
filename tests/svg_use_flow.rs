use lasercraft::{
    Controller,
    model::{Document, GroupMember},
};

const REPEATED: &[u8] = include_bytes!("fixtures/svg-use/repeated.svg");

#[test]
fn instances_place_together_remain_independent_and_roundtrip_as_one_import() {
    let mut c = Controller::new();
    let blank = c.document().clone();
    let cx = blank.width_mm / 2.;
    let cy = blank.height_mm / 2.;
    let imported = c.import_svg_design(REPEATED).unwrap();
    assert_eq!(imported.shape_ids, [1, 2, 3]);
    for (shape, expected) in c.document().shapes.iter().zip([
        (cx - 21., cy - 7., 3., 4.),
        (cx - 1., cy + 3., 3., 4.),
        (cx + 19., cy - 7., 2., 2.),
    ]) {
        assert_eq!(shape.bounds(), expected);
    }
    // Each instance owns distinct leaf membership, rather than aliasing a definition.
    for id in imported.shape_ids {
        assert_eq!(
            c.document()
                .groups
                .iter()
                .flat_map(|g| &g.members)
                .filter(|m| matches!(m, GroupMember::Shape { id: n } if *n == id))
                .count(),
            1
        );
    }
    let full = c.document().clone();
    let encoded = c.json().unwrap();
    assert_eq!(Document::from_json(&encoded).unwrap(), full);
    let mut loaded = Controller::new();
    loaded.load_json(&encoded).unwrap();
    assert_eq!(loaded.document(), &full);
    c.set_bounds(1, cx - 21., cy - 7., 6., 8.).unwrap();
    assert_eq!(c.document().shapes[1], full.shapes[1]);
    assert_eq!(c.document().shapes[2], full.shapes[2]);
    assert!(c.undo());
    assert_eq!(c.document(), &full);
    assert!(c.undo());
    assert_eq!(c.document(), &blank);
    assert!(!c.can_undo());
    assert!(c.redo());
    assert_eq!(c.document(), &full);
}

#[test]
fn late_reference_failures_preserve_document_history_and_future_placement() {
    let mut c = Controller::new();
    let mut control = Controller::new();
    c.import_svg_design(REPEATED).unwrap();
    control.import_svg_design(REPEATED).unwrap();
    let doc = c.json().unwrap();
    let vector = c.vector_state();
    // Unresolvable clones are skipped with a note; cycles and broken group
    // transforms refuse the whole file.
    for tail in [
        "<defs><g id=\"cycle\"><use href=\"#cycle\"/></g></defs><use href=\"#cycle\"/>",
        "<g transform=\"skewX(\"/>",
    ] {
        let bad = String::from_utf8(REPEATED.to_vec())
            .unwrap()
            .replace("</svg>", &format!("{tail}</svg>"));
        assert!(c.import_svg_design(bad.as_bytes()).is_err());
        assert_eq!(c.json().unwrap(), doc);
        assert_eq!(c.vector_state(), vector);
    }
    let got = c.import_svg_design(REPEATED).unwrap();
    let expected = control.import_svg_design(REPEATED).unwrap();
    assert_eq!(got.shape_ids, expected.shape_ids);
    assert_eq!(c.document(), control.document());
    assert!(c.undo());
    assert_eq!(c.json().unwrap(), doc);
}
