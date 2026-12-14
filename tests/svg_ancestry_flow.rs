use lasercraft::{
    Controller,
    composition::SelectionTarget as T,
    model::{Document, GroupMember as M, Shape, ShapeGroup},
};

const NESTED: &[u8] = include_bytes!("fixtures/svg-hierarchy/nested.svg");
fn expected_groups(first_group: u64, first_leaf: u64) -> Vec<ShapeGroup> {
    let s = |n| M::Shape { id: first_leaf + n };
    let g = |n| M::Group {
        id: first_group + n,
    };
    vec![
        ShapeGroup {
            id: first_group,
            members: vec![g(1), g(3), s(4)],
        },
        ShapeGroup {
            id: first_group + 1,
            members: vec![g(2), s(2)],
        },
        ShapeGroup {
            id: first_group + 2,
            members: vec![s(0), s(1)],
        },
        ShapeGroup {
            id: first_group + 3,
            members: vec![s(3)],
        },
    ]
}
#[test]
fn source_ancestors_place_once_and_ungroup_one_level_with_exact_history() {
    let mut c = Controller::new();
    let blank = c.document().clone();
    let imported = c.import_svg_design(NESTED).unwrap();
    assert_eq!(imported.shape_ids, [1, 2, 3, 4, 5]);
    assert_eq!(imported.group_id, Some(1));
    assert_eq!(c.document().groups, expected_groups(1, 1));
    assert_eq!(c.selection_targets(), [T::Group { id: 1 }]);
    for (s, x) in c
        .document()
        .shapes
        .iter()
        .zip([127.5, 137.5, 147.5, 157.5, 167.5])
    {
        assert_eq!(s.bounds(), (x, 147.5, 5., 5.));
    }
    let imported_doc = c.document().clone();
    assert!(c.undo());
    assert_eq!(c.document(), &blank);
    assert!(c.redo());
    assert_eq!(c.document(), &imported_doc);
    let ungroup = c.ungroup_targets(&[T::Group { id: 1 }]).unwrap();
    assert_eq!(
        ungroup.selection_targets,
        [T::Group { id: 2 }, T::Group { id: 4 }, T::Shape { id: 5 }]
    );
    assert_eq!(c.document().groups, expected_groups(1, 1)[1..]);
    assert!(c.undo());
    assert_eq!(c.document(), &imported_doc);
    let second = c.import_svg_design(NESTED).unwrap();
    assert_eq!(second.group_id, Some(5));
    assert_eq!(c.document().groups[4..], expected_groups(5, 6));
    assert_eq!(c.document().shapes[5].bounds(), (131.5, 151.5, 5., 5.));
    assert_eq!(
        Document::from_json(&c.json().unwrap()).unwrap(),
        *c.document()
    );
}

#[test]
fn single_source_element_has_no_ancestors_and_contours_stay_one_object() {
    let wrap = |body: &str| {
        format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="100mm" height="100mm" viewBox="0 0 100 100" fill="none" stroke="#000"><g><g>{body}</g></g></svg>"##
        )
    };
    let mut c = Controller::new();
    let result = c
        .import_svg_design(wrap(r#"<rect x="10" y="10" width="5" height="5"/>"#).as_bytes())
        .unwrap();
    assert_eq!(result.group_id, None);
    assert!(c.document().groups.is_empty());
    let mut c = Controller::new();
    let result = c
        .import_svg_design(wrap(r#"<path d="M10 10L15 10 M20 20L25 20"/>"#).as_bytes())
        .unwrap();
    assert_eq!(result.shape_ids.len(), 1);
    assert_eq!(result.group_id, None);
    assert!(matches!(c.document().shapes[0], Shape::Outline { .. }));
}

#[test]
fn hierarchy_group_capacity_and_id_exhaustion_refuse_atomically() {
    let mut doc = Document::default();
    for id in 1..lasercraft::model::MAX_GROUPS as u64 {
        doc.shapes.push(lasercraft::model::Shape::Rectangle {
            reflection: Default::default(),
            corners: Default::default(),
            transform: Default::default(),
            id,
            x: 1.,
            y: 1.,
            width: 1.,
            height: 1.,
        });
        doc.groups.push(ShapeGroup {
            id,
            members: vec![M::Shape { id }],
        });
    }
    doc.initialize_vector_bindings();
    let mut c = Controller::new();
    c.load_json(&doc.to_json().unwrap()).unwrap();
    let before = c.json().unwrap();
    let selection = c.vector_state();
    assert!(
        c.import_svg_design(NESTED)
            .unwrap_err()
            .to_string()
            .contains("group limit")
    );
    assert_eq!(c.json().unwrap(), before);
    assert_eq!(c.vector_state(), selection);
    assert!(!c.can_undo());
    let mut c = Controller::new();
    c.add_rectangle(1., 1., 1., 1.).unwrap();
    let mut doc = c.document().clone();
    doc.groups = vec![ShapeGroup {
        id: u64::MAX - 1,
        members: vec![M::Shape { id: 1 }],
    }];
    c.load_json(&doc.to_json().unwrap()).unwrap();
    let before = c.json().unwrap();
    assert!(
        c.import_svg_design(NESTED)
            .unwrap_err()
            .to_string()
            .contains("group IDs")
    );
    assert_eq!(c.json().unwrap(), before);
    assert!(!c.can_undo());
}

#[test]
fn retained_root_counts_toward_depth_limit_and_failure_keeps_next_placement() {
    let body =
        r#"<rect x="10" y="10" width="1" height="1"/><rect x="20" y="10" width="1" height="1"/>"#;
    let input = |depth| {
        format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="100mm" height="100mm" viewBox="0 0 100 100" fill="none" stroke="#000">{}{body}{}</svg>"##,
            "<g>".repeat(depth),
            "</g>".repeat(depth)
        )
    };
    let mut c = Controller::new();
    c.import_svg_design(input(31).as_bytes()).unwrap();
    assert_eq!(c.document().groups.len(), 32);
    // Independently retain the exact model depth refusal behind aggregate validation.
    let mut too_deep = c.document().clone();
    let root = too_deep
        .groups
        .iter()
        .find(|group| {
            !too_deep
                .groups
                .iter()
                .any(|parent| parent.members.contains(&M::Group { id: group.id }))
        })
        .unwrap()
        .id;
    let id = too_deep.groups.iter().map(|group| group.id).max().unwrap() + 1;
    too_deep.groups.push(ShapeGroup {
        id,
        members: vec![M::Group { id: root }],
    });
    assert!(
        too_deep
            .validate()
            .unwrap_err()
            .to_string()
            .contains("nesting exceeds 32")
    );
    let mut c = Controller::new();
    let blank = c.document().clone();
    let error = c.import_svg_design(input(32).as_bytes()).unwrap_err();
    assert_eq!(error.to_string(), "Group nesting exceeds 32 or is cyclic");
    assert_eq!(c.document(), &blank);
    assert!(!c.can_undo());
    let mut baseline = Controller::new();
    baseline.import_svg_design(input(0).as_bytes()).unwrap();
    c.import_svg_design(input(0).as_bytes()).unwrap();
    assert_eq!(c.document(), baseline.document());
}

#[test]
fn zero_geometry_source_sibling_does_not_create_a_selectable_group() {
    let wrap = |body: &str| {
        format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="100mm" height="100mm" viewBox="0 0 100 100" fill="none" stroke="#000">{body}</svg>"##
        )
    };
    let mut baseline = Controller::new();
    baseline
        .import_svg_design(wrap(r#"<g><rect width="2" height="3"/></g>"#).as_bytes())
        .unwrap();
    let mut c = Controller::new();
    let result = c
        .import_svg_design(wrap(r#"<g><rect width="2" height="3"/></g><circle r="0"/>"#).as_bytes())
        .unwrap();
    assert_eq!(result.group_id, None);
    assert_eq!(c.document(), baseline.document());
    assert_eq!(c.selection_targets(), [T::Shape { id: 1 }]);
}
