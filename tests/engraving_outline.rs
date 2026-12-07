use lasercraft::{
    Controller,
    composition::SelectionTarget,
    controller::SelectionChange,
    job::{MaterialCategory, PlanarJobContext, PlanarSetupProfile, prepare_planar_job},
    material_context::{EngravingStyle, FillSettings, FillSettingsPatch, VectorOperation},
    score::PlanarTranslation,
};

#[test]
fn native_group_styles_sparse_width_history_and_persistence() {
    let mut c = Controller::new();
    let a = c.add_ellipse(20., 20., 10., 10.).unwrap();
    let b = c.add_rectangle(40., 20., 10., 10.).unwrap();
    let targets = vec![
        SelectionTarget::Shape { id: a },
        SelectionTarget::Shape { id: b },
    ];
    c.select_targets(targets.clone(), SelectionChange::Replace)
        .unwrap();
    c.set_targets_vector_operation(
        &targets,
        VectorOperation::Fill,
        c.vector_state().selection_epoch,
    )
    .unwrap();
    let before = c.document().clone();
    c.patch_targets_fill_settings(
        &targets,
        FillSettingsPatch {
            engraving_style: Some(EngravingStyle::Outline),
            outline_width_mm: Some(0.5),
            ..Default::default()
        },
        c.vector_state().selection_epoch,
    )
    .unwrap();
    let outlined = c.document().clone();
    assert!(c.undo());
    assert_eq!(c.document(), &before);
    assert!(c.redo());
    assert_eq!(c.document(), &outlined);
    for invalid in [0., -1., 20.01, f64::NAN, f64::INFINITY] {
        assert!(
            c.patch_targets_fill_settings(
                &targets,
                FillSettingsPatch {
                    outline_width_mm: Some(invalid),
                    ..Default::default()
                },
                c.vector_state().selection_epoch
            )
            .is_err()
        );
        assert_eq!(c.document(), &outlined);
    }
    let bytes = c.project_bytes().unwrap();
    let mut reopened = Controller::new();
    reopened.load_project_bytes(&bytes).unwrap();
    assert_eq!(reopened.document(), c.document());
    c.set_fill_settings(
        a,
        FillSettings {
            engraving_style: EngravingStyle::Fill,
            ..Default::default()
        },
        c.vector_state().selection_epoch,
    )
    .unwrap();
    c.patch_targets_fill_settings(
        &targets,
        FillSettingsPatch {
            outline_width_mm: Some(0.8),
            ..Default::default()
        },
        c.vector_state().selection_epoch,
    )
    .unwrap();
    assert_eq!(
        c.document()
            .vector_assignment(a)
            .unwrap()
            .fill
            .settings
            .engraving_style,
        EngravingStyle::Fill
    );
    assert_eq!(
        c.document()
            .vector_assignment(b)
            .unwrap()
            .fill
            .settings
            .engraving_style,
        EngravingStyle::Outline
    );
    assert_eq!(
        c.document()
            .vector_assignment(b)
            .unwrap()
            .fill
            .settings
            .outline_width_mm,
        0.8
    );
}

#[test]
fn old_profiles_default_to_fill_and_bad_optional_fields_are_rejected() {
    let original = FillSettings::default();
    let json = serde_json::to_value(&original).unwrap();
    assert!(json.get("engraving_style").is_none());
    assert!(json.get("outline_width_mm").is_none());
    assert_eq!(
        serde_json::from_value::<FillSettings>(json.clone()).unwrap(),
        original
    );
    for (field, value) in [
        ("engraving_style", serde_json::json!("fake")),
        ("outline_width_mm", serde_json::Value::Null),
    ] {
        let mut bad = json.clone();
        bad[field] = value;
        assert!(serde_json::from_value::<FillSettings>(bad).is_err());
    }
    assert!(
        serde_json::from_value::<FillSettingsPatch>(serde_json::json!({"outline_width_mm":null}))
            .is_err()
    );
}

#[test]
fn open_paths_enter_outline_and_fill_patch_is_atomic() {
    let mut c = Controller::new();
    let line = c
        .create_line(
            lasercraft::model::Point { x: 20., y: 20. },
            lasercraft::model::Point { x: 30., y: 20. },
            c.vector_state().selection_epoch,
        )
        .unwrap();
    c.set_vector_operation(
        line,
        VectorOperation::Fill,
        c.vector_state().selection_epoch,
    )
    .unwrap();
    assert_eq!(
        c.document()
            .vector_assignment(line)
            .unwrap()
            .fill
            .settings
            .engraving_style,
        EngravingStyle::Outline
    );
    let before = c.document().clone();
    assert!(
        c.patch_targets_fill_settings(
            &[SelectionTarget::Shape { id: line }],
            FillSettingsPatch {
                engraving_style: Some(EngravingStyle::Fill),
                ..Default::default()
            },
            c.vector_state().selection_epoch
        )
        .is_err()
    );
    assert_eq!(c.document(), &before);
}

#[test]
fn new_open_shapes_normalize_remembered_fill_to_outline() {
    let mut c = Controller::new();
    let rect = c.add_rectangle(10., 10., 10., 10.).unwrap();
    c.set_vector_operation(
        rect,
        VectorOperation::Fill,
        c.vector_state().selection_epoch,
    )
    .unwrap();
    let line = c
        .create_line(
            lasercraft::model::Point { x: 20., y: 20. },
            lasercraft::model::Point { x: 30., y: 20. },
            c.vector_state().selection_epoch,
        )
        .unwrap();
    let binding = c.document().vector_assignment(line).unwrap();
    assert_eq!(binding.active_operation, VectorOperation::Fill);
    assert_eq!(
        binding.fill.settings.engraving_style,
        EngravingStyle::Outline
    );
}

#[test]
fn emitted_gcode_explicitly_turns_laser_off_across_the_bubble_centre() {
    let mut c = Controller::new();
    let id = c.add_ellipse(20., 20., 10., 10.).unwrap();
    c.set_vector_operation(id, VectorOperation::Fill, c.vector_state().selection_epoch)
        .unwrap();
    c.set_fill_settings(
        id,
        FillSettings {
            engraving_style: EngravingStyle::Outline,
            outline_width_mm: 0.5,
            density_lines_per_cm: 100,
            ..Default::default()
        },
        c.vector_state().selection_epoch,
    )
    .unwrap();
    let job = prepare_planar_job(
        c.document(),
        PlanarJobContext {
            profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
            material_category: MaterialCategory::Plastic,
            translation: PlanarTranslation::document_coordinates(),
            manual_distance_mm: Some(23.),
        },
    )
    .unwrap();
    let re = regex::Regex::new(r"([XYS])(-?\d+(?:\.\d+)?)").unwrap();
    let (mut x, mut y, mut power) = (0_f64, 0_f64, 0_f64);
    let (mut gaps, mut powered) = (0, 0);
    for line in job.gcode.lines() {
        let (old_x, old_y) = (x, y);
        let mut moved = false;
        for cap in re.captures_iter(line) {
            let v = cap[2].parse::<f64>().unwrap();
            match &cap[1] {
                "X" => {
                    x = v;
                    moved = true
                }
                "Y" => {
                    y = v;
                    moved = true
                }
                "S" => power = v,
                _ => unreachable!(),
            }
        }
        if moved && line.starts_with("G1") {
            let radius = ((x + old_x) / 2. - 25.).hypot((y + old_y) / 2. - 25.);
            if power > 0. {
                assert!(
                    (4.70..=5.30).contains(&radius),
                    "laser on across empty area: {line}"
                );
                powered += 1;
            } else if radius < 4. {
                assert!(line.contains("S0"));
                gaps += 1;
            }
        }
    }
    assert!(powered > 50 && gaps > 50);
}
