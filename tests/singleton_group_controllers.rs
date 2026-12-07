use lasercraft::{
    Controller,
    clipboard::PastePlacement,
    composition::SelectionTarget as T,
    model::{GroupMember as M, ShapeGroup},
};

fn fixture() -> Controller {
    let mut c = Controller::new();
    for x in [20., 40., 80.] {
        c.add_rectangle(x, 20., 10., 10.).unwrap();
    }
    let mut doc = c.document().clone();
    doc.groups = vec![
        ShapeGroup {
            id: 10,
            members: vec![M::Shape { id: 1 }],
        },
        ShapeGroup {
            id: 20,
            members: vec![M::Group { id: 10 }, M::Shape { id: 2 }],
        },
        ShapeGroup {
            id: 30,
            members: vec![M::Group { id: 20 }],
        },
    ];
    c.load_json(&doc.to_json().unwrap()).unwrap();
    c
}

#[test]
fn deletion_preserves_existing_unary_ancestors_and_collapses_new_singletons() {
    let mut c = fixture();
    let original = c.document().clone();
    c.delete_targets(&[T::Shape { id: 3 }]).unwrap();
    assert_eq!(c.document().groups, original.groups);
    assert!(c.undo());
    assert_eq!(c.document(), &original);
    c.delete_targets(&[T::Shape { id: 2 }]).unwrap();
    assert_eq!(
        c.document().groups,
        vec![
            ShapeGroup {
                id: 10,
                members: vec![M::Shape { id: 1 }]
            },
            ShapeGroup {
                id: 30,
                members: vec![M::Group { id: 10 }]
            },
        ]
    );
    let after = c.document().clone();
    assert!(c.undo());
    assert_eq!(c.document(), &original);
    assert!(c.redo());
    assert_eq!(c.document(), &after);
    c.delete_targets(&[T::Shape { id: 1 }]).unwrap();
    assert!(c.document().groups.is_empty());
    assert!(c.undo());
    assert_eq!(c.document(), &after);
}

#[test]
fn unary_ungroup_removes_exactly_one_level_and_group_still_needs_two_targets() {
    let mut c = fixture();
    let original = c.document().clone();
    assert!(c.group_targets(&[T::Group { id: 30 }]).is_err());
    assert_eq!(c.document(), &original);
    let result = c.ungroup_targets(&[T::Group { id: 30 }]).unwrap();
    assert_eq!(result.removed_group_ids, [30]);
    assert_eq!(result.selection_targets, [T::Group { id: 20 }]);
    assert_eq!(c.document().groups, original.groups[..2]);
    assert!(c.undo());
    assert_eq!(c.document(), &original);
    assert!(c.redo());
    assert_eq!(c.selection_targets(), [T::Group { id: 20 }]);
}

#[test]
fn duplicate_and_clipboard_roundtrip_retain_exact_unary_topology() {
    let mut c = fixture();
    let before = c.document().clone();
    let roots = [T::Group { id: 30 }];
    let fragment = c.copy_fragment(&roots).unwrap();
    let bytes = fragment.encode().unwrap();
    let decoded = c.decode_clipboard_fragment(&bytes).unwrap();
    let mut destination = Controller::new();
    let guard = destination.clipboard_guard().unwrap();
    let pasted = destination
        .paste_fragment(
            &decoded,
            PastePlacement::Pointer {
                position: lasercraft::model::Point { x: 20., y: 20. },
            },
            &guard,
        )
        .unwrap();
    let pasted_doc = destination.document();
    assert_eq!(pasted_doc.shapes, before.shapes[..2]);
    assert_eq!(
        pasted_doc
            .groups
            .iter()
            .map(|g| g.members.len())
            .collect::<Vec<_>>(),
        [1, 2, 1]
    );
    assert_eq!(
        pasted_doc
            .member_leaf_ids(M::Group {
                id: pasted.inserted.group_ids[2]
            })
            .unwrap(),
        [1, 2]
    );
    pasted_doc.validate().unwrap();
    let duplicated = c.duplicate_targets(&roots).unwrap();
    assert_eq!(duplicated.shape_ids.len(), 2);
    assert_eq!(duplicated.group_ids.len(), 3);
    assert_eq!(
        c.document().groups[3..]
            .iter()
            .map(|g| g.members.len())
            .collect::<Vec<_>>(),
        [1, 2, 1]
    );
    c.document().validate().unwrap();
    assert!(c.undo());
    assert_eq!(c.document(), &before);
    assert!(c.redo());
    assert_eq!(c.document().groups.len(), 6);
    let reopened = lasercraft::model::Document::from_json(&c.json().unwrap()).unwrap();
    assert_eq!(&reopened, c.document());
}

#[test]
fn reparenting_preserves_unrelated_nonempty_unary_ancestors() {
    let mut c = fixture();
    let before = c.document().clone();
    c.group_targets(&[T::Shape { id: 1 }, T::Shape { id: 3 }])
        .unwrap();
    assert_eq!(
        c.document()
            .groups
            .iter()
            .find(|g| g.id == 30)
            .unwrap()
            .members,
        [M::Shape { id: 2 }]
    );
    assert!(c.document().groups.iter().all(|g| !g.members.is_empty()));
    c.document().validate().unwrap();
    assert!(c.undo());
    assert_eq!(c.document(), &before);
}
