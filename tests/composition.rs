use lasercraft::ErrorCode;
use lasercraft::model::{
    Document, GroupMember as M, Point, ProcessSettings, ProcessingMode, Shape, ShapeGroup,
};
use lasercraft::{
    composition::SelectionTarget as T,
    controller::{
        Controller, MarqueeArea, PositionAxis, SelectionChange, marquee_targets,
        preview_targets_translation, resolve_target_leaf_ids,
    },
};
fn leaf(id: u64) -> T {
    T::Shape { id }
}
fn group(id: u64) -> T {
    T::Group { id }
}
fn base() -> Controller {
    let mut c = Controller::new();
    c.load_json(br#"{"version":28,"width_mm":300.0,"height_mm":300.0,"shapes":[{"kind":"path","id":1,"points":[{"x":39.865353,"y":39.865353},{"x":99.846376,"y":39.865353},{"x":99.846376,"y":79.852702}]},{"kind":"rectangle","id":2,"x":139.833725,"y":120.178926,"width":39.987349,"height":29.821074}],"processing_settings":[{"shape_id":1,"active_operation":"score","score":{"settings":{"power_percent":2.0,"speed_mm_s":30.0,"passes":2},"origin":{"kind":"custom"}},"fill":{"settings":{"power_percent":1.0,"speed_mm_s":80.0,"passes":1,"laser":"laser_20W","process_head":"LASER","density_lines_per_cm":60,"scan_mode":"zMode","scan_angle_degrees":0.0,"angle_type":"incremental","cross_angle":false,"kerf_enabled":false,"kerf_distance_mm":0.0,"defocus_enabled":false,"defocus_distance_mm":3.0,"ramp_enabled":false,"ramp_length_mm":0.5,"ramp_min_power_percent":1.0,"ramp_outer_edge":false,"fill_type":"regular","offset_fill_direction":"IN_TO_OUT"},"origin":{"kind":"software_default"}},"cut":{"settings":{"power_percent":1.0,"speed_mm_s":16.0,"passes":1},"origin":{"kind":"custom"}}},{"shape_id":2,"active_operation":"cut","score":{"settings":{"power_percent":1.0,"speed_mm_s":20.0,"passes":1},"origin":{"kind":"custom"}},"fill":{"settings":{"power_percent":1.0,"speed_mm_s":80.0,"passes":1,"laser":"laser_20W","process_head":"LASER","density_lines_per_cm":60,"scan_mode":"zMode","scan_angle_degrees":0.0,"angle_type":"incremental","cross_angle":false,"kerf_enabled":false,"kerf_distance_mm":0.0,"defocus_enabled":false,"defocus_distance_mm":3.0,"ramp_enabled":false,"ramp_length_mm":0.5,"ramp_min_power_percent":1.0,"ramp_outer_edge":false,"fill_type":"regular","offset_fill_direction":"IN_TO_OUT"},"origin":{"kind":"software_default"}},"cut":{"settings":{"power_percent":3.0,"speed_mm_s":16.0,"passes":2},"origin":{"kind":"custom"}}}],"material_contexts":[],"groups":[],"processing_ordering":"document_order","planning_assignments":[],"output_scopes":[]}"#).unwrap();
    c
}
#[test]
fn observed_fixture_selection_duplicate_group_ungroup_and_independence() {
    let fixture: serde_json::Value = serde_json::from_str(include_str!(
        "../tests/fixtures/specs/draft/fixtures/UI-017/composition.json"
    ))
    .unwrap();
    let mut c = base();
    let original = c.document().clone();
    c.select_targets(vec![leaf(1)], SelectionChange::Replace)
        .unwrap();
    c.select_targets(vec![leaf(2)], SelectionChange::Toggle)
        .unwrap();
    c.select_targets(vec![leaf(1)], SelectionChange::Toggle)
        .unwrap();
    c.select_targets(vec![leaf(1)], SelectionChange::Toggle)
        .unwrap();
    assert_eq!(c.selection_targets(), [leaf(2), leaf(1)]);
    assert!(!c.can_undo());
    assert_eq!(c.document(), &original);
    let first = c.duplicate_targets(&[leaf(2), leaf(1)]).unwrap();
    assert_eq!(first.shape_ids, [3, 4]);
    assert_eq!(first.selection_targets, [leaf(3), leaf(4)]);
    assert!(c.undo());
    assert_eq!(c.document(), &original);
    assert!(c.selection_targets().is_empty());
    assert!(c.redo());
    assert_eq!(c.selection_targets(), [leaf(3), leaf(4)]);
    let second = c.duplicate_targets(&[leaf(3), leaf(4)]).unwrap();
    assert_eq!(second.shape_ids, [5, 6]);
    let inner = c.group_targets(&[leaf(5), leaf(6)]).unwrap().group_id;
    let outer = c
        .group_targets(&[leaf(1), leaf(2), leaf(3), leaf(4), group(inner)])
        .unwrap()
        .group_id;
    assert_eq!(
        resolve_target_leaf_ids(c.document(), &[group(outer), leaf(5)]).unwrap(),
        [1, 2, 3, 4, 5, 6]
    );
    assert_eq!(
        c.document()
            .groups
            .iter()
            .find(|g| g.id == outer)
            .unwrap()
            .members,
        vec![
            M::Shape { id: 1 },
            M::Shape { id: 2 },
            M::Shape { id: 3 },
            M::Shape { id: 4 },
            M::Group { id: inner }
        ]
    );
    let nested = c.document().clone();
    c.ungroup_targets(&[group(outer)]).unwrap();
    assert_eq!(c.document().groups.len(), 1);
    assert_eq!(
        c.selection_targets(),
        [leaf(1), leaf(2), leaf(3), leaf(4), group(inner)]
    );
    assert!(c.undo());
    assert_eq!(c.document(), &nested);
    c.select_targets(vec![leaf(6)], SelectionChange::Replace)
        .unwrap();
    c.set_targets_process_settings(
        &[leaf(6)],
        ProcessingMode::Cut,
        ProcessSettings {
            power_percent: 7.0,
            speed_mm_s: 16.0,
            passes: 2,
            cut_options: Default::default(),
        },
    )
    .unwrap();
    let actual_clone_power_seven: Vec<_> = (1..=6)
        .map(|id| c.processing_settings(id).unwrap().active_settings())
        .collect();
    assert_eq!(c.processing_settings(6).unwrap().cut.power_percent, 7.0);
    for id in [2, 4] {
        assert_eq!(c.processing_settings(id).unwrap().cut.power_percent, 3.0);
    }
    assert!(c.undo());
    assert_eq!(c.processing_settings(6).unwrap().cut.power_percent, 3.0);
    let wire = c.json().unwrap();
    let mut reopened = Controller::new();
    reopened.load_json(&wire).unwrap();
    assert_eq!(reopened.document(), c.document());
    assert!(reopened.selection_targets().is_empty());
    assert!(!reopened.can_undo());
    // Independently normalized native fixture supplies the expected power/pass outcomes.
    let stage = fixture["stages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["stage"] == "clone-power-seven")
        .unwrap();
    for l in stage["leaves"].as_array().unwrap() {
        let id = match l["id"].as_str().unwrap() {
            "original_l" => 1,
            "original_rect" => 2,
            "copy1_l" => 3,
            "copy1_rect" => 4,
            "copy2_l" => 5,
            "copy2_rect" => 6,
            _ => unreachable!(),
        };
        let actual = actual_clone_power_seven[id - 1];
        assert_eq!(
            actual.power_percent,
            l["active_settings"]["power_percent"].as_f64().unwrap()
        );
        assert_eq!(
            actual.speed_mm_s,
            l["active_settings"]["speed_mm_s"].as_f64().unwrap()
        );
        assert_eq!(
            actual.passes as u64,
            l["active_settings"]["passes"].as_u64().unwrap()
        );
    }
}
#[test]
fn overlap_epoch_atomicity_and_exact_multitransform() {
    let mut c = base();
    let g = c.group_targets(&[leaf(1), leaf(2)]).unwrap().group_id;
    c.select_targets(
        vec![leaf(1), group(g), leaf(2), group(g)],
        SelectionChange::Replace,
    )
    .unwrap();
    assert_eq!(c.selection_targets(), [group(g)]);
    let epoch = c.vector_state().selection_epoch;
    let bytes = c.json().unwrap();
    assert!(
        c.check_composition_selection(&[group(g), leaf(1)], epoch)
            .is_ok()
    );
    c.select_targets(vec![leaf(1)], SelectionChange::Replace)
        .unwrap();
    assert_eq!(
        c.check_composition_selection(&[group(g)], epoch)
            .unwrap_err()
            .code(),
        "selection_changed"
    );
    let before = c.vector_state();
    assert!(
        c.translate_targets(&[group(g), leaf(1)], 300.0, 0.0)
            .is_err()
    );
    assert_eq!(c.json().unwrap(), bytes);
    assert_eq!(c.vector_state(), before);
    let preview =
        preview_targets_translation(c.document(), &[group(g), leaf(1)], 1.0, 2.0).unwrap();
    c.translate_targets(&[group(g), leaf(1)], 1.0, 2.0).unwrap();
    assert_eq!(c.document(), &preview);
    let b = c.targets_bounds(&[group(g)]).unwrap();
    c.set_targets_position(&[group(g)], PositionAxis::X, b.x)
        .unwrap();
    let epoch = c.vector_state().selection_epoch;
    c.resize_targets(
        &[group(g)],
        lasercraft::handles::Resize {
            width: Some(b.width),
            lock_aspect: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(c.vector_state().selection_epoch, epoch);
}
#[test]
fn nested_duplicate_clones_geometry_and_both_profiles_without_alias() {
    let mut c = base();
    c.set_targets_process_settings(
        &[leaf(1)],
        ProcessingMode::Cut,
        ProcessSettings {
            power_percent: 9.0,
            speed_mm_s: 11.0,
            passes: 3,
            cut_options: Default::default(),
        },
    )
    .unwrap();
    let inner = c.group_targets(&[leaf(1), leaf(2)]).unwrap().group_id;
    let copy = c.duplicate_targets(&[group(inner), leaf(1)]).unwrap();
    assert_eq!(copy.shape_ids, [3, 4]);
    assert_eq!(copy.group_ids.len(), 1);
    assert_eq!(
        c.processing_settings(3).unwrap(),
        c.processing_settings(1).unwrap()
    );
    for (a, b) in [(1, 3), (2, 4)] {
        assert_eq!(
            c.document()
                .shapes
                .iter()
                .find(|s| s.id() == a)
                .unwrap()
                .bounds(),
            c.document()
                .shapes
                .iter()
                .find(|s| s.id() == b)
                .unwrap()
                .bounds()
        );
    }
    c.set_targets_process_settings(
        &[leaf(3)],
        ProcessingMode::Cut,
        ProcessSettings {
            power_percent: 10.0,
            speed_mm_s: 11.0,
            passes: 3,
            cut_options: Default::default(),
        },
    )
    .unwrap();
    assert_eq!(c.processing_settings(1).unwrap().cut.power_percent, 9.0);
}
#[test]
fn stacking_and_recursive_singleton_cleanup_are_atomic_history() {
    let d = Document {
        shapes: (1..=4)
            .map(|id| Shape::Rectangle {
                reflection: Default::default(),
                corners: Default::default(),
                transform: Default::default(),
                id,
                x: id as f64 * 10.0,
                y: 10.0,
                width: 5.0,
                height: 5.0,
            })
            .collect(),
        ..Document::default()
    }
    .with_vector_bindings();
    let mut c = Controller::new();
    c.load_json(&d.to_json().unwrap()).unwrap();
    let g = c.group_targets(&[leaf(1), leaf(3)]).unwrap().group_id;
    assert_eq!(
        c.document()
            .shapes
            .iter()
            .map(Shape::id)
            .collect::<Vec<_>>(),
        [2, 1, 3, 4]
    );
    let outer = c.group_targets(&[group(g), leaf(4)]).unwrap().group_id;
    let before = c.document().clone();
    c.delete_targets(&[leaf(1), leaf(4)]).unwrap();
    assert!(c.document().groups.is_empty());
    assert_eq!(
        c.document()
            .shapes
            .iter()
            .map(Shape::id)
            .collect::<Vec<_>>(),
        [2, 3]
    );
    assert!(c.undo());
    assert_eq!(c.document(), &before);
    assert_eq!(
        resolve_target_leaf_ids(c.document(), &[group(outer)]).unwrap(),
        [1, 3, 4]
    );
}
#[test]
fn strict_forest_and_legacy_schema_boundaries() {
    let mut d = base().document().clone();
    d.groups = vec![ShapeGroup {
        id: 1,
        members: vec![M::Shape { id: 1 }, M::Shape { id: 2 }],
    }];
    assert!(d.validate().is_ok());
    let valid = d.clone();
    for members in [
        vec![M::Shape { id: 1 }, M::Shape { id: 1 }],
        vec![M::Shape { id: 1 }, M::Group { id: 1 }],
        vec![M::Shape { id: 1 }, M::Shape { id: 99 }],
        vec![M::Shape { id: 2 }, M::Shape { id: 1 }],
    ] {
        d = valid.clone();
        d.groups[0].members = members;
        assert!(d.validate().is_err());
    }
    d = valid.clone();
    d.groups.push(ShapeGroup {
        id: 2,
        members: vec![M::Shape { id: 1 }, M::Shape { id: 2 }],
    });
    assert!(d.validate().is_err());
    assert_eq!(
        Document::from_json(br#"{"version":28,"width_mm":300.0,"height_mm":200.0,"shapes":[],"processing_settings":[],"material_contexts":[],"groups":[],"processing_ordering":"document_order","planning_assignments":[],"output_scopes":[]}"#)
            .unwrap()
            .version,
        lasercraft::model::DOCUMENT_VERSION
    );
}
#[test]
fn contour_marquee_interior_partial_and_flat_paths() {
    let d = Document {
        shapes: vec![
            Shape::Rectangle {
                reflection: Default::default(),
                corners: Default::default(),
                transform: Default::default(),
                id: 1,
                x: 10.0,
                y: 10.0,
                width: 20.0,
                height: 20.0,
            },
            Shape::Path {
                id: 2,
                points: vec![Point { x: 50.0, y: 10.0 }, Point { x: 70.0, y: 10.0 }],
                transform: Default::default(),
            },
        ],
        ..Document::default()
    }
    .with_vector_bindings();
    let area = |x, y, w, h| MarqueeArea {
        min: Point { x, y },
        max: Point { x: x + w, y: y + h },
    };
    assert!(
        marquee_targets(&d, area(15.0, 15.0, 5.0, 5.0), false)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        marquee_targets(&d, area(5.0, 5.0, 10.0, 10.0), false).unwrap(),
        [leaf(1)]
    );
    assert_eq!(
        marquee_targets(&d, area(55.0, 5.0, 5.0, 10.0), false).unwrap(),
        [leaf(2)]
    );
    assert!(
        marquee_targets(&d, area(30.0, 10.0, 5.0, 10.0), false)
            .unwrap()
            .is_empty()
    );
}
#[test]
fn id_exhaustion_and_active_vector_fail_without_side_effects() {
    let d = Document {
        shapes: vec![Shape::Rectangle {
            reflection: Default::default(),
            corners: Default::default(),
            transform: Default::default(),
            id: u64::MAX,
            x: 10.0,
            y: 10.0,
            width: 20.0,
            height: 20.0,
        }],
        ..Document::default()
    }
    .with_vector_bindings();
    let mut c = Controller::new();
    c.load_json(&d.to_json().unwrap()).unwrap();
    let before = c.json().unwrap();
    assert!(c.duplicate_targets(&[leaf(u64::MAX)]).is_err());
    assert_eq!(c.json().unwrap(), before);
    assert!(!c.can_undo());
    let mut c = base();
    c.vector_begin().unwrap();
    assert_eq!(
        c.duplicate_targets(&[leaf(1)]).unwrap_err().code(),
        "unfinished_vector"
    );
}
#[test]
fn exact_depth32_selects_root_and_depth33_rejects() {
    let mut d = Document {
        shapes: (1..=34)
            .map(|id| Shape::Rectangle {
                reflection: Default::default(),
                corners: Default::default(),
                transform: Default::default(),
                id,
                x: id as f64,
                y: 10.0,
                width: 1.0,
                height: 1.0,
            })
            .collect(),
        ..Document::default()
    }
    .with_vector_bindings();
    for id in 1..=32 {
        d.groups.push(ShapeGroup {
            id,
            members: vec![
                if id == 1 {
                    M::Shape { id: 1 }
                } else {
                    M::Group { id: id - 1 }
                },
                M::Shape { id: id + 1 },
            ],
        });
    }
    assert!(d.validate().is_ok());
    assert_eq!(
        lasercraft::controller::selection_target_for_shape(&d, 1, false).unwrap(),
        group(32)
    );
    d.groups.push(ShapeGroup {
        id: 33,
        members: vec![M::Group { id: 32 }, M::Shape { id: 34 }],
    });
    assert!(d.validate().is_err());
}
#[test]
fn multiple_allocation_exhaustion_and_shape_cap_leave_state_exact() {
    let mut d = Document {
        shapes: vec![
            Shape::Rectangle {
                reflection: Default::default(),
                corners: Default::default(),
                transform: Default::default(),
                id: u64::MAX - 1,
                x: 10.0,
                y: 10.0,
                width: 5.0,
                height: 5.0,
            },
            Shape::Rectangle {
                reflection: Default::default(),
                corners: Default::default(),
                transform: Default::default(),
                id: 1,
                x: 20.0,
                y: 10.0,
                width: 5.0,
                height: 5.0,
            },
        ],
        ..Document::default()
    }
    .with_vector_bindings();
    let mut c = Controller::new();
    c.load_json(&d.to_json().unwrap()).unwrap();
    c.select_targets(vec![leaf(1)], SelectionChange::Replace)
        .unwrap();
    let before = (c.json().unwrap(), c.vector_state());
    assert!(c.duplicate_targets(&[leaf(1), leaf(u64::MAX - 1)]).is_err());
    assert_eq!((c.json().unwrap(), c.vector_state()), before);
    assert!(!c.can_undo());
    d.shapes = (1..=lasercraft::model::MAX_SHAPES as u64)
        .map(|id| Shape::Rectangle {
            reflection: Default::default(),
            corners: Default::default(),
            transform: Default::default(),
            id,
            x: 10.0,
            y: 10.0,
            width: 1.0,
            height: 1.0,
        })
        .collect();
    d.processing_settings.clear();
    d.initialize_vector_bindings();
    c.load_json(&d.to_json().unwrap()).unwrap();
    let before = c.json().unwrap();
    assert!(c.duplicate_targets(&[leaf(1)]).is_err());
    assert_eq!(c.json().unwrap(), before);
}
#[test]
fn mixed_parent_grouping_preserves_inner_children_and_delete_undo_profiles() {
    let mut d = Document {
        shapes: (1..=4)
            .map(|id| Shape::Rectangle {
                reflection: Default::default(),
                corners: Default::default(),
                transform: Default::default(),
                id,
                x: id as f64 * 10.0,
                y: 10.0,
                width: 5.0,
                height: 5.0,
            })
            .collect(),
        ..Document::default()
    }
    .with_vector_bindings();
    d.groups = vec![
        ShapeGroup {
            id: 1,
            members: vec![M::Shape { id: 1 }, M::Shape { id: 2 }],
        },
        ShapeGroup {
            id: 2,
            members: vec![M::Shape { id: 3 }, M::Shape { id: 4 }],
        },
    ];
    let mut c = Controller::new();
    c.load_json(&d.to_json().unwrap()).unwrap();
    c.set_targets_process_settings(
        &[leaf(1)],
        ProcessingMode::Cut,
        ProcessSettings {
            power_percent: 12.0,
            speed_mm_s: 13.0,
            passes: 4,
            cut_options: Default::default(),
        },
    )
    .unwrap();
    let new = c.group_targets(&[leaf(1), leaf(3)]).unwrap().group_id;
    assert_eq!(c.document().groups.len(), 1);
    assert_eq!(
        resolve_target_leaf_ids(c.document(), &[group(new)]).unwrap(),
        [1, 3]
    );
    let before = c.document().clone();
    c.delete_targets(&[group(new)]).unwrap();
    assert_eq!(
        c.document().processing_settings.len(),
        c.document().shapes.len()
    );
    assert!(c.undo());
    assert_eq!(c.document(), &before);
}
#[test]
fn retained_curve_duplicate_and_processing_count_are_lossless() {
    let mut c = Controller::new();
    let import=c.import_svg_design(br#"<svg xmlns="http://www.w3.org/2000/svg" width="100mm" height="100mm" viewBox="0 0 100 100"><path d="M10 10 Q30 40 50 10" fill="none" stroke="black"/></svg>"#).unwrap();
    let id = import.shape_ids[0];
    let original = c.document().shapes[0].clone();
    let duplicated = c.duplicate_targets(&[leaf(id)]).unwrap();
    let mut expected = original;
    match &mut expected {
        Shape::CurvePath { id, .. } => *id = duplicated.shape_ids[0],
        _ => panic!("curve expected"),
    };
    assert_eq!(c.document().shapes[1], expected);
    let g = c
        .group_targets(&[leaf(id), leaf(duplicated.shape_ids[0])])
        .unwrap()
        .group_id;
    assert_eq!(
        resolve_target_leaf_ids(c.document(), &[group(g), leaf(id)])
            .unwrap()
            .len(),
        2
    );
    assert_eq!(c.preview().unwrap().total, 2);
}
#[test]
fn selection_and_settings_noops_keep_prepared_generation() {
    use lasercraft::job::{MaterialCategory, PlanarJobContext, PlanarSetupProfile};
    use lasercraft::score::PlanarTranslation;
    let mut c = base();
    let snapshot = c
        .begin_prepared_preview(PlanarJobContext {
            profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
            material_category: MaterialCategory::Wood,
            translation: PlanarTranslation::explicit_offline(0.0, 0.0),
            manual_distance_mm: Some(10.0),
        })
        .unwrap();
    c.select_targets(vec![leaf(1), leaf(2)], SelectionChange::Replace)
        .unwrap();
    let epoch = c.vector_state().selection_epoch;
    c.select_targets(vec![leaf(1), leaf(2)], SelectionChange::Replace)
        .unwrap();
    assert_eq!(c.vector_state().selection_epoch, epoch);
    assert!(
        !c.set_targets_process_settings(
            &[leaf(1)],
            ProcessingMode::Score,
            ProcessSettings {
                power_percent: 2.0,
                speed_mm_s: 30.0,
                passes: 2,
                cut_options: Default::default(),
            }
        )
        .unwrap()
    );
    assert_eq!(
        c.get_prepared_preview().unwrap().generation,
        snapshot.generation
    );
    assert!(c.group_targets(&[leaf(1)]).is_err());
    assert_eq!(
        c.get_prepared_preview().unwrap().generation,
        snapshot.generation
    );
    c.translate_targets(&[leaf(1)], 1.0, 0.0).unwrap();
    assert!(c.get_prepared_preview().is_none());
}
