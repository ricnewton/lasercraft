use lasercraft::{
    Controller,
    composition::SelectionTarget as T,
    model::{Document, GroupMember},
    output::OutputScope,
};
#[test]
fn moves_preserve_singletons_settings_visibility_and_names() {
    let mut c = Controller::new();
    let a = T::Shape {
        id: c.add_rectangle(5., 5., 10., 10.).unwrap(),
    };
    let b = T::Shape {
        id: c.add_rectangle(20., 5., 10., 10.).unwrap(),
    };
    let d = T::Shape {
        id: c.add_rectangle(35., 5., 10., 10.).unwrap(),
    };
    let group = c.group_targets(&[a, b]).unwrap().group_id;
    c.rename_object(T::Group { id: group }, "Panel").unwrap();
    c.rename_object(a, "Cutout α").unwrap();
    c.set_targets_output(OutputScope::PRIMARY, &[a], false)
        .unwrap();
    c.set_object_state(&[a], Some(true), None).unwrap();
    let before = c.document().clone();
    c.move_objects(&[a], None, Some(d)).unwrap();
    assert_eq!(
        c.document()
            .groups
            .iter()
            .find(|g| g.id == group)
            .unwrap()
            .members,
        vec![lasercraft::composition::member(b)]
    );
    assert_eq!(
        c.document().object_name(GroupMember::Group { id: group }),
        Some("Panel")
    );
    assert_eq!(c.document().output_scopes, before.output_scopes);
    assert_eq!(c.document().processing_settings, before.processing_settings);
    assert_eq!(c.document().hidden_shape_ids, before.hidden_shape_ids);
    c.move_objects(&[b], None, None).unwrap();
    assert!(c.document().groups.is_empty());
    assert!(
        c.document()
            .object_name(GroupMember::Group { id: group })
            .is_none()
    );
    assert!(c.undo());
    assert!(c.undo());
    assert_eq!(c.document(), &before);
    let duplicated = c.duplicate_targets(&[T::Group { id: group }]).unwrap();
    assert!(!duplicated.selection_targets.is_empty());
    assert_eq!(
        c.document()
            .object_names
            .iter()
            .filter(|n| n.name == "Panel")
            .count(),
        2
    );
    let fragment = c.copy_fragment(&[T::Group { id: group }]).unwrap();
    let fragment = c
        .decode_clipboard_fragment(&fragment.encode().unwrap())
        .unwrap();
    let guard = c.clipboard_guard().unwrap();
    c.paste_fragment(
        &fragment,
        lasercraft::clipboard::PastePlacement::Ordinary,
        &guard,
    )
    .unwrap();
    assert_eq!(
        c.document()
            .object_names
            .iter()
            .filter(|n| n.name == "Cutout α")
            .count(),
        3
    );
    assert_eq!(
        Document::from_json(&c.json().unwrap()).unwrap(),
        *c.document()
    );
}
#[test]
fn fast_dirty_comparison_matches_validated_archive_after_edits_and_navigation() {
    fn compare(c: &Controller) {
        let design = lasercraft::design::decode_design(
            &c.project_bytes().unwrap(),
            &lasercraft::text::FontRegistry::standard(),
        )
        .unwrap();
        assert_eq!(
            c.metadata_for_comparison().unwrap(),
            design.dirty_metadata().unwrap()
        );
    }
    let mut c = Controller::new();
    let id = c.add_rectangle(5., 5., 10., 10.).unwrap();
    compare(&c);
    c.rename_object(T::Shape { id }, "Base").unwrap();
    compare(&c);
    c.add_sheet().unwrap();
    compare(&c);
    let other = c.add_rectangle(30., 5., 10., 10.).unwrap();
    c.rename_object(T::Shape { id: other }, "Lid").unwrap();
    compare(&c);
    c.switch_sheet(1).unwrap();
    compare(&c);
    assert!(c.undo());
    compare(&c);
    assert!(c.redo());
    compare(&c);
}
