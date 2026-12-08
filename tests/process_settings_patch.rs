use lasercraft::ErrorCode;
use lasercraft::{
    Controller,
    composition::SelectionTarget as T,
    controller::SelectionChange,
    material_catalogue::{RecipeKey, Thickness},
    material_context::{MaterialContext, ProfileOrigin, RecipeProvenance, VectorOperation},
    model::{
        GroupMember, ProcessSettings, ProcessSettingsPatch as Patch, ProcessingMode as Mode,
        ShapeGroup,
    },
};
use serde_json::json;

fn fixture(mode: Mode) -> (Controller, [T; 2]) {
    let mut c = Controller::new();
    let a = c.add_rectangle(10., 20., 10., 10.).unwrap();
    let b = c.add_rectangle(40., 20., 10., 10.).unwrap();
    for (id, power, speed, passes) in [(a, 1., 20., 1), (b, 2., 30., 2)] {
        c.set_processing_mode(id, mode).unwrap();
        c.set_process_settings(
            id,
            mode,
            ProcessSettings {
                power_percent: power,
                speed_mm_s: speed,
                passes,
                cut_options: Default::default(),
            },
        )
        .unwrap();
    }
    let mut doc = c.document().clone();
    doc.groups = vec![ShapeGroup {
        id: 100,
        members: vec![GroupMember::Shape { id: a }, GroupMember::Shape { id: b }],
    }];
    c.load_json(&serde_json::to_vec(&doc).unwrap()).unwrap();
    let targets = [T::Shape { id: a }, T::Shape { id: b }];
    c.select_targets(targets.to_vec(), SelectionChange::Replace)
        .unwrap();
    (c, targets)
}
fn official(mode: Mode) -> ProfileOrigin {
    ProfileOrigin::OfficialRecipe {
        provenance: Box::new(RecipeProvenance {
            recipe_key: RecipeKey {
                material_id: 12,
                device_code: "ZH009".into(),
                head_code: "LASER".into(),
                laser_source_code: Some("blue".into()),
                laser_power_code: "20".into(),
                processing_mode: "LASER_PLANE".into(),
                processing_type: match mode {
                    Mode::Score => "VECTOR_ENGRAVING",
                    Mode::Cut => "VECTOR_CUTTING",
                }
                .into(),
                thickness: Thickness::SourceDecimal("3".into()),
                plan_type: None,
            },
            variant_id: 2,
            catalogue_snapshot_sha256: "1".repeat(64),
            source_manifest_sha256: "2".repeat(64),
            source_detail_sha256: "3".repeat(64),
            recipe_sha256: "4".repeat(64),
            excluded_by_device_projection: vec![],
        }),
    }
}
#[test]
fn sparse_fields_preserve_each_leaf_and_inactive_profiles_with_one_history_step() {
    for mode in [Mode::Score, Mode::Cut] {
        for (patch, expected) in [
            (
                Patch {
                    power_percent: Some(3.),
                    ..Patch::default()
                },
                [(3., 20., 1), (3., 30., 2)],
            ),
            (
                Patch {
                    speed_mm_s: Some(40.),
                    ..Patch::default()
                },
                [(1., 40., 1), (2., 40., 2)],
            ),
            (
                Patch {
                    passes: Some(3),
                    ..Patch::default()
                },
                [(1., 20., 3), (2., 30., 3)],
            ),
            (
                Patch {
                    power_percent: Some(3.),
                    passes: Some(4),
                    ..Patch::default()
                },
                [(3., 20., 4), (3., 30., 4)],
            ),
        ] {
            let (mut c, _) = fixture(mode);
            let before = c.document().clone();
            let selection = c.vector_state();
            let mut expected_doc = before.clone();
            for (binding, (power, speed, passes)) in
                expected_doc.processing_settings.iter_mut().zip(expected)
            {
                let profile = match mode {
                    Mode::Score => &mut binding.score,
                    Mode::Cut => &mut binding.cut,
                };
                profile.settings = ProcessSettings {
                    power_percent: power,
                    speed_mm_s: speed,
                    passes,
                    cut_options: Default::default(),
                };
                profile.origin = ProfileOrigin::Custom;
            }
            assert!(
                c.patch_targets_process_settings(&[T::Group { id: 100 }], mode, patch)
                    .unwrap()
            );
            assert_eq!(c.document(), &expected_doc);
            assert_eq!(c.vector_state(), selection);
            let mut reopened = Controller::new();
            reopened
                .load_project_bytes(&lasercraft::project::encode_project(c.document()).unwrap())
                .unwrap();
            assert_eq!(reopened.document(), &expected_doc);
            assert!(c.undo());
            assert_eq!(c.document(), &before);
            assert!(!c.can_undo());
            assert!(c.redo());
            assert_eq!(c.document(), &expected_doc);
            assert!(!c.can_redo());
        }
    }
}
#[test]
fn material_origin_only_changes_for_effectively_changed_active_profiles() {
    let (mut c, targets) = fixture(Mode::Score);
    let mut doc = c.document().clone();
    for binding in &mut doc.processing_settings {
        binding.score.origin = official(Mode::Score);
        binding.cut.origin = official(Mode::Cut);
    }
    doc.material_contexts = vec![MaterialContext {
        effective_thickness_mm: 3.,
        ..Default::default()
    }];
    c.load_project_bytes(&lasercraft::project::encode_project(&doc).unwrap())
        .unwrap();
    let before = c.document().clone();
    let patch = Patch {
        power_percent: Some(1.),
        ..Patch::default()
    };
    assert!(
        !c.patch_targets_process_settings(&targets[..1], Mode::Score, patch)
            .unwrap()
    );
    assert_eq!(c.document(), &before);
    assert!(!c.can_undo());
    assert!(
        c.patch_targets_process_settings(&targets, Mode::Score, patch)
            .unwrap()
    );
    let mut expected = before.clone();
    expected.processing_settings[1].score.settings.power_percent = 1.;
    expected.processing_settings[1].score.origin = ProfileOrigin::Custom;
    assert_eq!(c.document(), &expected);
    assert!(c.undo());
    assert_eq!(c.document(), &before);
}
#[test]
fn rejects_invalid_targets_modes_and_values_without_partial_changes() {
    let patch = Patch {
        power_percent: Some(3.),
        ..Patch::default()
    };
    let (mut c, targets) = fixture(Mode::Score);
    for bad in [
        Patch::default(),
        Patch {
            power_percent: Some(f64::NAN),
            ..patch
        },
        Patch {
            power_percent: Some(f64::INFINITY),
            ..patch
        },
        Patch {
            power_percent: Some(101.),
            ..patch
        },
        Patch {
            speed_mm_s: Some(0.),
            ..patch
        },
        Patch {
            speed_mm_s: Some(f64::MAX),
            ..patch
        },
        Patch {
            passes: Some(0),
            ..patch
        },
        Patch {
            passes: Some(11),
            ..patch
        },
    ] {
        let before = c.document().clone();
        assert!(
            c.patch_targets_process_settings(&targets, Mode::Score, bad)
                .is_err()
        );
        assert_eq!(c.document(), &before);
        assert!(!c.can_undo());
    }
    for bad in [vec![], vec![targets[0], T::Shape { id: 999 }]] {
        let before = c.document().clone();
        assert!(
            c.patch_targets_process_settings(&bad, Mode::Score, patch)
                .is_err()
        );
        assert_eq!(c.document(), &before);
    }
    for operation in [VectorOperation::Cut, VectorOperation::Fill] {
        let mut doc = c.document().clone();
        doc.processing_settings[1].active_operation = operation;
        c.load_json(&serde_json::to_vec(&doc).unwrap()).unwrap();
        let before = c.document().clone();
        assert!(
            c.patch_targets_process_settings(&targets, Mode::Score, patch)
                .is_err()
        );
        assert_eq!(c.document(), &before);
        assert!(!c.can_undo());
    }
    let (mut c, targets) = fixture(Mode::Score);
    c.import_bitmap(
        include_bytes!("../tests/fixtures/specs/draft/fixtures/UI-019/opaque-asymmetric.png"),
        lasercraft::raster::BitmapImportOptions {
            width_mm: Some(10.),
        },
    )
    .unwrap();
    let bitmap = c.document().shapes.last().unwrap().id();
    let before = c.document().clone();
    assert!(
        c.patch_targets_process_settings(
            &[targets[0], T::Shape { id: bitmap }],
            Mode::Score,
            patch
        )
        .is_err()
    );
    assert_eq!(c.document(), &before);
}
#[test]
fn unfinished_vector_refuses_patch_atomically() {
    let (mut c, targets) = fixture(Mode::Score);
    c.vector_begin().unwrap();
    let before = c.document().clone();
    let selection = c.vector_state();
    let error = c
        .patch_targets_process_settings(
            &targets,
            Mode::Score,
            Patch {
                power_percent: Some(3.),
                ..Patch::default()
            },
        )
        .unwrap_err();
    assert_eq!(error.code(), "unfinished_vector");
    assert_eq!(c.document(), &before);
    assert_eq!(c.vector_state(), selection);
}

#[test]
fn patch_json_is_sparse_strict_and_nonnullable() {
    assert_eq!(
        serde_json::to_value(Patch {
            power_percent: Some(3.),
            ..Patch::default()
        })
        .unwrap(),
        json!({"power_percent":3.})
    );
    for value in [
        json!({"power_percent":null}),
        json!({"speed_mm_s":null}),
        json!({"passes":null}),
        json!({"extra":3}),
        json!({"passes":1.5}),
        json!({"passes":256}),
    ] {
        assert!(serde_json::from_value::<Patch>(value).is_err());
    }
}

#[test]
fn cut_options_patch_round_trips_and_score_takes_only_the_kerf_offset() {
    use lasercraft::model::{CutOptions, TabPlacement};
    let (mut c, targets) = fixture(Mode::Cut);
    let patch: Patch = serde_json::from_value(json!({
        "kerf_enabled": true, "kerf_distance_mm": -0.2, "overcut_enabled": true,
        "overcut_mm": 1.0, "tabs_enabled": true, "tab_placement": "spacing",
        "tab_count": 4, "tab_spacing_mm": 50.0, "tab_size_mm": 0.8, "tab_power_percent": 5.0
    }))
    .unwrap();
    assert!(patch.edits_cut_only_options());
    assert!(
        c.patch_targets_process_settings(&targets, Mode::Cut, patch)
            .unwrap()
    );
    let expected = CutOptions {
        kerf_enabled: true,
        kerf_distance_mm: -0.2,
        overcut_enabled: true,
        overcut_mm: 1.0,
        tabs_enabled: true,
        tab_placement: TabPlacement::Spacing,
        tab_count: 4,
        tab_spacing_mm: 50.0,
        tab_size_mm: 0.8,
        tab_power_percent: 5.0,
        ..CutOptions::OFF
    };
    for binding in &c.document().processing_settings {
        assert_eq!(binding.cut.settings.cut_options, expected);
        // Power, speed and passes are kept per leaf.
        assert_ne!(binding.cut.settings.passes, 0);
    }
    let bytes = lasercraft::project::encode_project(c.document()).unwrap();
    let mut reopened = Controller::new();
    reopened.load_project_bytes(&bytes).unwrap();
    assert_eq!(reopened.document(), c.document());
    // Options that are all off are not written.
    let off = serde_json::to_value(lasercraft::model::DEFAULT_CUT_PROCESS_SETTINGS).unwrap();
    assert_eq!(off.get("cut_options"), None);

    let before = c.document().clone();
    for bad in [
        json!({"kerf_distance_mm": 1.5}),
        json!({"overcut_mm": 0.1}),
        json!({"tab_count": 0}),
        json!({"tab_count": 51}),
        json!({"tab_size_mm": 0.0}),
        json!({"tab_power_percent": 101.0}),
    ] {
        let patch: Patch = serde_json::from_value(bad.clone()).unwrap();
        assert!(
            c.patch_targets_process_settings(&targets, Mode::Cut, patch)
                .is_err(),
            "{bad}"
        );
        assert_eq!(c.document(), &before);
    }
    let (mut c, targets) = fixture(Mode::Score);
    let kerf = Patch {
        kerf_enabled: Some(true),
        kerf_distance_mm: Some(0.2),
        ..Patch::default()
    };
    assert!(!kerf.edits_cut_only_options());
    assert!(
        c.patch_targets_process_settings(&targets, Mode::Score, kerf)
            .unwrap()
    );
    let before = c.document().clone();
    let error = c
        .patch_targets_process_settings(
            &targets,
            Mode::Score,
            Patch {
                overcut_enabled: Some(true),
                ..Patch::default()
            },
        )
        .unwrap_err();
    assert_eq!(error.to_string(), "Overcut and tabs apply to Cut only");
    assert_eq!(c.document(), &before);
    // A saved Score profile with Cut options is refused.
    let mut doc = before.clone();
    doc.processing_settings[0]
        .score
        .settings
        .cut_options
        .tabs_enabled = true;
    assert!(c.load_json(&serde_json::to_vec(&doc).unwrap()).is_err());
}
