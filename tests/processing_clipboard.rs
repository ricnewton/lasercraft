use lasercraft::ErrorCode;
use lasercraft::{
    Controller,
    composition::SelectionTarget as T,
    controller::SelectionChange,
    material_catalogue::{RecipeKey, Thickness},
    material_context::{
        MaterialContext, MaterialIdentity, ProfileOrigin, RecipeProvenance, VectorAssignment,
        VectorOperation,
    },
    model::{ProcessSettings, ProcessingMode as Mode},
    output::OutputScope,
    processing_clipboard::ProcessingClipboard,
};
fn t(id: u64) -> T {
    T::Shape { id }
}
fn origin(kind: &str) -> ProfileOrigin {
    ProfileOrigin::OfficialRecipe {
        provenance: Box::new(RecipeProvenance {
            recipe_key: RecipeKey {
                material_id: 12,
                device_code: "ZH009".into(),
                head_code: "LASER".into(),
                laser_source_code: Some("blue".into()),
                laser_power_code: "20".into(),
                processing_mode: "LASER_PLANE".into(),
                processing_type: kind.into(),
                thickness: Thickness::SourceDecimal("3".into()),
                plan_type: None,
            },
            variant_id: 2,
            catalogue_snapshot_sha256: "1".repeat(64),
            source_manifest_sha256: "2".repeat(64),
            source_detail_sha256: "3".repeat(64),
            recipe_sha256: "4".repeat(64),
            excluded_by_device_projection: vec!["opaque-retained-projection-note".into()],
        }),
    }
}
fn reopen(c: &mut Controller) {
    let bytes = lasercraft::project::encode_project(c.document()).unwrap();
    c.load_project_bytes(&bytes).unwrap();
}
fn source(mode: Mode, origin: ProfileOrigin) -> (Controller, u64) {
    let mut c = Controller::new();
    let id = c.add_rectangle(10., 20., 10., 10.).unwrap();
    let mut doc = c.document().clone();
    let b = &mut doc.processing_settings[0];
    b.active_operation = mode.into();
    let p = match mode {
        Mode::Score => &mut b.score,
        Mode::Cut => &mut b.cut,
    };
    p.settings = ProcessSettings {
        power_percent: 3.,
        speed_mm_s: 20.,
        passes: 2,
        cut_options: Default::default(),
    };
    p.origin = origin;
    c.load_json(&serde_json::to_vec(&doc).unwrap()).unwrap();
    c.set_targets_output(OutputScope::PRIMARY, &[t(id)], false)
        .unwrap();
    reopen(&mut c);
    (c, id)
}
#[test]
fn full_profiles_all_origins_inactive_fill_output_history_and_saved_roundtrip() {
    for mode in [Mode::Score, Mode::Cut] {
        for provenance in [
            ProfileOrigin::Custom,
            ProfileOrigin::SoftwareDefault,
            origin(match mode {
                Mode::Score => "VECTOR_ENGRAVING",
                Mode::Cut => "VECTOR_CUTTING",
            }),
        ] {
            let (mut src, id) = source(mode, provenance);
            let before_source = src.document().clone();
            let mut clipboard = ProcessingClipboard::default();
            let status = clipboard.copy(&src, &[t(id)]).unwrap();
            assert_eq!(src.document(), &before_source);
            assert!(!src.can_undo());
            let captured = match mode {
                Mode::Score => before_source.processing_settings[0].score.clone(),
                Mode::Cut => before_source.processing_settings[0].cut.clone(),
            };
            src.set_process_settings(
                id,
                mode,
                ProcessSettings {
                    power_percent: 77.,
                    speed_mm_s: 99.,
                    passes: 5,
                    cut_options: Default::default(),
                },
            )
            .unwrap();
            drop(src);
            let mut dst = Controller::new();
            let a = dst.add_rectangle(10., 20., 10., 10.).unwrap();
            let b = dst.add_rectangle(40., 20., 10., 10.).unwrap();
            let mut doc = dst.document().clone();
            for binding in &mut doc.processing_settings {
                binding.active_operation = VectorOperation::Fill;
                binding.fill.settings.power_percent = 11.;
                binding.score.settings.power_percent = 8.;
                binding.cut.settings.power_percent = 9.;
            }
            dst.load_json(&serde_json::to_vec(&doc).unwrap()).unwrap();
            dst.select_targets(vec![t(b)], SelectionChange::Replace)
                .unwrap();
            let before = dst.document().clone();
            let selection = dst.vector_state();
            let result = clipboard
                .paste(&mut dst, &[t(b), t(a), t(a)], status.generation)
                .unwrap();
            assert_eq!(result.applied_ids, vec![a, b]);
            assert_eq!(result.status, "complete");
            assert!(result.changed);
            assert_eq!(dst.vector_state(), selection);
            let after = dst.document().clone();
            for binding in &after.processing_settings {
                assert_eq!(binding.active_operation, mode.into());
                assert_eq!(binding.fill, before.processing_settings[0].fill);
                match mode {
                    Mode::Score => {
                        assert_eq!(binding.score, captured);
                        assert_eq!(binding.cut, before.processing_settings[0].cut);
                    }
                    Mode::Cut => {
                        assert_eq!(binding.cut, captured);
                        assert_eq!(binding.score, before.processing_settings[0].score);
                    }
                }
                assert!(!after.output_enabled(OutputScope::PRIMARY, binding.shape_id));
            }
            assert!(dst.undo());
            assert_eq!(dst.document(), &before);
            assert_eq!(dst.vector_state().selection_targets, vec![t(a), t(b)]);
            assert!(!dst.can_undo());
            assert!(dst.redo());
            assert_eq!(dst.document(), &after);
            assert_eq!(dst.vector_state().selection_targets, vec![t(a), t(b)]);
            let same = clipboard
                .paste(&mut dst, &[t(a), t(b)], status.generation)
                .unwrap();
            assert!(!same.changed);
            assert!(dst.undo());
            assert_eq!(dst.document(), &after);
            assert!(dst.undo());
            assert_eq!(dst.document(), &before);
            assert!(dst.redo());
            let mut loaded = Controller::new();
            loaded
                .load_project_bytes(&lasercraft::project::encode_project(dst.document()).unwrap())
                .unwrap();
            assert_eq!(loaded.document(), dst.document());
            assert!(
                ProcessingClipboard::default()
                    .paste(&mut loaded, &[t(a)], 0)
                    .is_err()
            );
        }
    }
}
#[test]
fn mixed_sources_stale_generations_unknown_targets_and_unfinished_edits_preserve_buffer() {
    let (mut c, a) = source(Mode::Score, ProfileOrigin::Custom);
    let b = c.add_rectangle(40., 20., 10., 10.).unwrap();
    let mut clipboard = ProcessingClipboard::default();
    let first = clipboard.copy(&c, &[t(a)]).unwrap();
    let before = c.document().clone();
    for targets in [vec![], vec![t(a), t(b)], vec![t(a), t(999)]] {
        assert!(clipboard.copy(&c, &targets).is_err());
        assert_eq!(clipboard.status(), first);
        assert_eq!(c.document(), &before);
    }
    let second = clipboard.copy(&c, &[t(a)]).unwrap();
    assert_eq!(second.generation, first.generation + 1);
    assert_eq!(
        clipboard
            .paste(&mut c, &[t(b)], first.generation)
            .unwrap_err()
            .code(),
        "clipboard_changed"
    );
    assert!(
        clipboard
            .paste(&mut c, &[t(b), t(999)], second.generation)
            .is_err()
    );
    assert_eq!(c.document(), &before);
    c.vector_begin().unwrap();
    let vector = c.vector_state();
    assert!(clipboard.copy(&c, &[t(a)]).is_err());
    assert!(clipboard.paste(&mut c, &[t(b)], second.generation).is_err());
    assert_eq!(c.vector_state(), vector);
    assert_eq!(clipboard.status(), second);
}
#[test]
fn equivalent_multisource_requires_origin_and_output_equality_and_fill_sources_refuse() {
    let (mut c, a) = source(Mode::Score, ProfileOrigin::Custom);
    let b = c.add_rectangle(40., 20., 10., 10.).unwrap();
    c.set_process_settings(b, Mode::Score, c.processing_settings(a).unwrap().score)
        .unwrap();
    c.set_targets_output(OutputScope::PRIMARY, &[t(b)], false)
        .unwrap();
    let mut clipboard = ProcessingClipboard::default();
    let status = clipboard.copy(&c, &[t(a), t(b)]).unwrap();
    let mut doc = c.document().clone();
    doc.processing_settings[1].score.origin = ProfileOrigin::SoftwareDefault;
    c.load_json(&serde_json::to_vec(&doc).unwrap()).unwrap();
    assert!(clipboard.copy(&c, &[t(a), t(b)]).is_err());
    assert_eq!(clipboard.status(), status);
    let mut doc = c.document().clone();
    doc.processing_settings[1].active_operation = VectorOperation::Fill;
    c.load_json(&serde_json::to_vec(&doc).unwrap()).unwrap();
    assert!(clipboard.copy(&c, &[t(b)]).is_err());
}
#[test]
fn partial_bitmap_skip_and_no_eligible_batch_have_truthful_results() {
    let (mut c, a) = source(Mode::Cut, ProfileOrigin::Custom);
    let b = c.add_rectangle(40., 20., 10., 10.).unwrap();
    c.import_bitmap(
        include_bytes!("../tests/fixtures/specs/draft/fixtures/UI-019/opaque-asymmetric.png"),
        lasercraft::raster::BitmapImportOptions {
            width_mm: Some(10.),
        },
    )
    .unwrap();
    let bitmap = c.document().shapes.last().unwrap().id();
    reopen(&mut c);
    let mut clipboard = ProcessingClipboard::default();
    let status = clipboard.copy(&c, &[t(a)]).unwrap();
    let before = c.document().clone();
    let none = clipboard
        .paste(&mut c, &[t(bitmap)], status.generation)
        .unwrap();
    assert!(!none.changed);
    assert!(none.applied_ids.is_empty());
    assert_eq!(none.skipped[0].reason, "unsupported_bitmap");
    assert_eq!(c.document(), &before);
    assert!(!c.can_undo());
    assert!(clipboard.copy(&c, &[t(bitmap)]).is_err());
    assert_eq!(clipboard.status(), status);
    let result = clipboard
        .paste(&mut c, &[t(bitmap), t(b)], status.generation)
        .unwrap();
    assert_eq!(result.status, "partial");
    assert_eq!(result.applied_ids, vec![b]);
    assert_eq!(result.skipped[0].id, bitmap);
    assert_eq!(c.document().shapes, before.shapes);
    assert!(c.undo());
    assert_eq!(c.document(), &before);
}
fn with_material(mut c: Controller, id: i64, thickness: f64) -> Controller {
    let mut doc = c.document().clone();
    let mut defaults = VectorAssignment::defaults(0);
    defaults.score.origin = origin("VECTOR_ENGRAVING");
    defaults.cut.origin = origin("VECTOR_CUTTING");
    defaults.fill.origin = origin("FILL_VECTOR_ENGRAVING");
    for origin in [
        &mut defaults.score.origin,
        &mut defaults.cut.origin,
        &mut defaults.fill.origin,
    ] {
        if let ProfileOrigin::OfficialRecipe { provenance } = origin {
            provenance.recipe_key.material_id = id;
        }
    }
    doc.material_contexts = vec![MaterialContext {
        material: Some(MaterialIdentity {
            id,
            name: format!("material{id}"),
            category: "wood".into(),
            catalogue_snapshot_sha256: "1".repeat(64),
            source_manifest_sha256: "2".repeat(64),
            source_detail_sha256: "3".repeat(64),
        }),
        effective_thickness_mm: thickness,
        defaults: Some(defaults),
        ..Default::default()
    }];
    c.load_json(&serde_json::to_vec(&doc).unwrap()).unwrap();
    c
}
#[test]
fn material_compatibility_uses_scalar_identity_not_thickness_or_recipe_metadata() {
    let (c, a) = source(Mode::Score, ProfileOrigin::Custom);
    let c = with_material(c, 12, 3.);
    let mut clipboard = ProcessingClipboard::default();
    let status = clipboard.copy(&c, &[t(a)]).unwrap();
    let (mut d, b) = source(Mode::Cut, ProfileOrigin::Custom);
    d = with_material(d, 12, 9.);
    let context = d.document().material_contexts.clone();
    assert!(clipboard.paste(&mut d, &[t(b)], status.generation).is_ok());
    assert_eq!(d.document().material_contexts, context);
    let mut mismatch = with_material(d, 13, 9.);
    let before = mismatch.document().clone();
    assert!(
        clipboard
            .paste(&mut mismatch, &[t(b)], status.generation)
            .is_err()
    );
    assert_eq!(mismatch.document(), &before);
}

#[test]
fn late_document_size_validation_rolls_back_the_entire_eligible_batch() {
    let mut provenance = origin("VECTOR_ENGRAVING");
    if let ProfileOrigin::OfficialRecipe { provenance } = &mut provenance {
        provenance.excluded_by_device_projection = vec!["x".repeat(128); 32];
    }
    let (src, id) = source(Mode::Score, provenance);
    let mut clipboard = ProcessingClipboard::default();
    let status = clipboard.copy(&src, &[t(id)]).unwrap();
    let mut dst = Controller::new();
    dst.add_rectangle(10., 20., 10., 10.).unwrap();
    let mut doc = dst.document().clone();
    doc.shapes = (1..=500)
        .map(|id| lasercraft::model::Shape::Rectangle {
            reflection: Default::default(),
            corners: Default::default(),
            transform: Default::default(),
            id,
            x: 10.,
            y: 20.,
            width: 10.,
            height: 10.,
        })
        .collect();
    doc.processing_settings = (1..=500).map(VectorAssignment::defaults).collect();
    dst.load_json(&serde_json::to_vec(&doc).unwrap()).unwrap();
    let before = dst.document().clone();
    let selection = dst.vector_state();
    let error = clipboard
        .paste(
            &mut dst,
            &(1..=500).map(t).collect::<Vec<_>>(),
            status.generation,
        )
        .unwrap_err();
    // The aggregate Design budget now runs before per-Document serialization.
    assert_eq!(error.to_string(), "Design resource limit reached");
    let mut oversized = before.clone();
    for binding in &mut oversized.processing_settings {
        binding.score = src.document().vector_assignment(id).unwrap().score.clone();
    }
    assert!(serde_json::to_vec(&oversized).unwrap().len() > lasercraft::model::MAX_FILE_BYTES);
    assert!(
        oversized
            .to_json()
            .unwrap_err()
            .to_string()
            .contains("2 MB")
    );
    assert_eq!(dst.document(), &before);
    assert_eq!(dst.vector_state(), selection);
    assert!(!dst.can_undo());
    assert_eq!(clipboard.status(), status);
}
