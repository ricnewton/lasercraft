//! Fixed source-record inputs, independent literal expectations, real controllers.
use lasercraft::{
    Controller,
    material_catalogue::{Catalogue, CatalogueCache, RecipeKey, Thickness},
    material_context::*,
    model::{Document, ProcessingMode, Shape},
    output::OutputScope,
};
use serde_json::json;
use std::{
    fs::OpenOptions,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};
static CATALOGUE_SEQUENCE: AtomicU64 = AtomicU64::new(0);
fn catalogue() -> Catalogue {
    CatalogueCache::new(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/material-context/birch1137.json"),
    )
    .load()
    .unwrap()
}
fn loaded() -> (Controller, PathBuf, String) {
    let c = catalogue();
    let digest = c.snapshot_sha256().unwrap();
    let directory = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/canvas-material-tests");
    std::fs::create_dir_all(&directory).unwrap();
    let path = loop {
        let sequence = CATALOGUE_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let path = directory.join(format!("material-{}-{sequence}.json", std::process::id()));
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(_) => break path,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => panic!("reserve catalogue fixture: {error}"),
        }
    };
    CatalogueCache::new(path.clone()).replace(&c).unwrap();
    let mut controller = Controller::new();
    controller.load_material_catalogue(&path).unwrap();
    (controller, path, digest)
}
fn request(c: &Controller, digest: &str) -> ApplyCanvasMaterial {
    ApplyCanvasMaterial {
        scope: OutputScope::PRIMARY,
        material_choice: MaterialChoice::Catalogue { material_id: 1137 },
        explicit_variants: [
            (VectorOperation::Score, 1087245),
            (VectorOperation::Fill, 1087246),
            (VectorOperation::Cut, 1087248),
        ]
        .into_iter()
        .map(|(operation, variant_id)| VariantChoice {
            operation,
            variant_id,
            recipe_key: RecipeKey {
                material_id: 1137,
                device_code: "ZH009".into(),
                head_code: "LASER".into(),
                laser_source_code: Some("blue".into()),
                laser_power_code: "20".into(),
                processing_mode: "LASER_PLANE".into(),
                processing_type: operation.source_type().into(),
                thickness: Thickness::SourceDecimal("3".into()),
                plan_type: None,
            },
        })
        .collect(),
        laser_power_code: None,
        expected_catalogue_sha256: Some(digest.into()),
        expected_selection_epoch: c.vector_state().selection_epoch,
        expected_context_fingerprint: c.document().material_context_fingerprint(),
    }
}
fn assert_birch(a: &VectorAssignment) {
    assert_eq!(
        (
            a.score.settings.power_percent,
            a.score.settings.speed_mm_s,
            a.score.settings.passes
        ),
        (50., 75., 1)
    );
    assert_eq!(
        (
            a.cut.settings.power_percent,
            a.cut.settings.speed_mm_s,
            a.cut.settings.passes
        ),
        (90., 6., 1)
    );
    let expected = FillSettings {
        power_percent: 40.,
        speed_mm_s: 200.,
        density_lines_per_cm: 100,
        ..FillSettings::default()
    };
    assert_eq!(a.fill.settings, expected);
}
#[test]
fn exact_unstripped_birch_row_atomic_history_newleaf_and_cacheless_reopen() {
    let (mut c, path, digest) = loaded();
    let a = c.add_rectangle(1., 2., 10., 12.).unwrap();
    let b = c.add_ellipse(20., 20., 10., 12.).unwrap();
    c.set_processing_mode(b, ProcessingMode::Cut).unwrap();
    let before = c.document().clone();
    let req = request(&c, &digest);
    let preview = c.preview_canvas_material(&req).unwrap();
    assert_eq!(c.document(), &before);
    assert_eq!(preview["changed"], true);
    assert_eq!(c.apply_canvas_material(&req).unwrap()["changed"], true);
    for binding in &c.document().processing_settings {
        assert_birch(binding);
    }
    assert_eq!(
        c.document().vector_assignment(b).unwrap().active_operation,
        VectorOperation::Cut
    );
    assert_eq!(c.document().shapes, before.shapes);
    assert_eq!(
        c.document().material_contexts[0]
            .material
            .as_ref()
            .unwrap()
            .name,
        "1/8\"(3mm) Birch Plywood"
    );
    assert!(c.undo());
    assert_eq!(c.document(), &before);
    assert!(c.redo());
    let applied = c.document().clone();
    assert_eq!(
        c.apply_canvas_material(&request(&c, &digest)).unwrap()["changed"],
        false
    );
    let bytes = c.document().to_json().unwrap();
    std::fs::remove_file(path).unwrap();
    let mut fresh = Controller::new();
    fresh.load_json(&bytes).unwrap();
    assert_eq!(fresh.document(), &applied);
    let id = fresh.add_rectangle(40., 40., 2., 3.).unwrap();
    assert_birch(fresh.document().vector_assignment(id).unwrap());
    let mut unknown = request(&fresh, &digest);
    unknown.material_choice = MaterialChoice::Unknown;
    unknown.explicit_variants.clear();
    unknown.expected_catalogue_sha256 = None;
    fresh.apply_canvas_material(&unknown).unwrap();
    assert_eq!(
        fresh.document().material_contexts[0].effective_thickness_mm,
        3.
    );
    assert!(fresh.document().material_contexts[0].material.is_none());
    assert_birch(fresh.document().vector_assignment(a).unwrap());
    let n = fresh.add_rectangle(45., 45., 2., 3.).unwrap();
    let remembered = fresh.document().vector_assignment(n).unwrap();
    assert_birch(remembered);
    assert_eq!(remembered.score.origin, ProfileOrigin::Custom);
    assert_eq!(remembered.cut.origin, ProfileOrigin::Custom);
    assert_eq!(remembered.fill.origin, ProfileOrigin::Custom);
}
#[test]
fn every_vector_kind_inherits_material_without_dropping_modifiers() {
    let (mut c, path, digest) = loaded();
    c.apply_canvas_material(&request(&c, &digest)).unwrap();
    assert!(c.document().shapes.is_empty());
    let a = c.add_rectangle(1., 1., 2., 2.).unwrap();
    c.add_ellipse(10., 10., 2., 3.).unwrap();
    c.create_line(
        lasercraft::model::Point { x: 1., y: 1. },
        lasercraft::model::Point { x: 2., y: 3. },
        c.vector_state().selection_epoch,
    )
    .unwrap();
    c.create_polygon(20., 20., 4., 4., c.vector_state().selection_epoch)
        .unwrap();
    c.create_star(30., 30., 4., 4., c.vector_state().selection_epoch)
        .unwrap();
    c.add_path(vec![
        lasercraft::model::Point { x: 5., y: 5. },
        lasercraft::model::Point { x: 6., y: 7. },
    ])
    .unwrap();
    c.import_svg_design(br##"<svg xmlns="http://www.w3.org/2000/svg" width="20mm" height="20mm" viewBox="0 0 20 20"><path d="M1 1 C2 4 4 2 5 5" fill="none" stroke="#000"/></svg>"##).unwrap();
    let fonts = lasercraft::text::FontRegistry::standard();
    let font = fonts.list().into_iter().next().unwrap();
    c.add_text(
        lasercraft::text::TextSpec::new("A", font, 12.),
        lasercraft::text::TextPlacement::Centered {
            center_x_mm: 70.,
            baseline_y_mm: 70.,
        },
    )
    .unwrap();
    assert_eq!(c.document().shapes.len(), 8);
    assert_eq!(c.document().processing_settings.len(), 8);
    for binding in &c.document().processing_settings {
        assert_birch(binding);
    }
    std::fs::remove_file(path).unwrap();
    let settings = FillSettings {
        kerf_enabled: true,
        kerf_distance_mm: -0.5,
        defocus_enabled: true,
        defocus_distance_mm: 8.,
        ramp_enabled: true,
        ramp_length_mm: 2.,
        fill_type: FillType::Offset,
        ..FillSettings::default()
    };
    c.set_fill_settings(a, settings.clone(), c.vector_state().selection_epoch)
        .unwrap();
    let saved = c.document().to_json().unwrap();
    assert_eq!(
        Document::from_json(&saved)
            .unwrap()
            .vector_assignment(a)
            .unwrap()
            .fill
            .settings,
        settings
    );
    c.apply_canvas_material(&request(&c, &digest)).unwrap();
    assert_birch(c.document().vector_assignment(a).unwrap());
    assert!(c.undo());
    assert_eq!(
        c.document().vector_assignment(a).unwrap().fill.settings,
        settings
    );
}
#[test]
fn refusals_do_not_commit_and_active_fill_is_never_score() {
    let (mut c, path, digest) = loaded();
    let a = c.add_rectangle(1., 1., 10., 10.).unwrap();
    let before = c.document().clone();
    for change in 0..5 {
        let mut req = request(&c, &digest);
        match change {
            0 => req.expected_selection_epoch += 1,
            1 => req.expected_context_fingerprint = "0".repeat(64),
            2 => req.explicit_variants[2] = req.explicit_variants[1].clone(),
            3 => req.explicit_variants[1].recipe_key.processing_mode = "RELIEF_PROCESS".into(),
            _ => req.expected_catalogue_sha256 = Some("0".repeat(64)),
        };
        assert!(c.apply_canvas_material(&req).is_err());
        assert_eq!(c.document(), &before);
    }
    c.set_vector_operation(a, VectorOperation::Fill, c.vector_state().selection_epoch)
        .unwrap();
    assert!(
        c.document()
            .processing_settings(a)
            .unwrap_err()
            .to_string()
            .contains("unsupported_active_fill")
    );
    c.set_fill_settings(
        a,
        FillSettings {
            passes: 2,
            ..Default::default()
        },
        c.vector_state().selection_epoch,
    )
    .unwrap();
    assert!(
        matches!(lasercraft::processing::compile_processing_document(c.document(),lasercraft::score::PlanarTranslation::document_coordinates()),Err(lasercraft::processing::ProcessingError::Fill{id,cause:lasercraft::vector_fill::FillError::Settings}) if id==a)
    );
    assert!(
        matches!(lasercraft::score::compile_score_document(c.document(),lasercraft::score::PlanarTranslation::document_coordinates()),Err(lasercraft::score::ScoreDocumentError::ActiveFillUnsupported{id}) if id==a)
    );
    std::fs::remove_file(path).unwrap();
}
#[test]
fn maximum_required_profiles_roundtrip_without_raising_budget() {
    let mut d = Document {
        shapes: (1..=500)
            .map(|id| Shape::Rectangle {
                reflection: Default::default(),
                corners: Default::default(),
                transform: Default::default(),
                id,
                x: 1.,
                y: 1.,
                width: 1.,
                height: 1.,
            })
            .collect(),
        ..Document::default()
    };
    d.initialize_vector_bindings();
    let bytes = d.to_json().unwrap();
    assert!(bytes.len() < lasercraft::model::MAX_FILE_BYTES);
    assert_eq!(Document::from_json(&bytes).unwrap(), d);
    let (mut c, path, digest) = loaded();
    c.load_json(&bytes).unwrap();
    c.apply_canvas_material(&request(&c, &digest)).unwrap();
    let bytes = c.document().to_json().unwrap();
    assert!(bytes.len() < lasercraft::model::MAX_FILE_BYTES);
    assert_eq!(Document::from_json(&bytes).unwrap(), *c.document());
    std::fs::remove_file(path).unwrap();
}

#[test]
fn ignored_group_bindings_clone_and_fill_refusal_share_output_scope() {
    use lasercraft::composition::SelectionTarget as T;
    let (mut c, path, digest) = loaded();
    let a = c.add_rectangle(1., 1., 10., 10.).unwrap();
    let b = c.add_rectangle(20., 20., 10., 10.).unwrap();
    c.set_targets_output(OutputScope::PRIMARY, &[T::Shape { id: b }], false)
        .unwrap();
    c.set_vector_operation(b, VectorOperation::Fill, c.vector_state().selection_epoch)
        .unwrap();
    let before = c.document().clone();
    c.apply_canvas_material(&request(&c, &digest)).unwrap();
    assert_birch(c.document().vector_assignment(b).unwrap());
    assert!(!c.document().output_enabled(OutputScope::PRIMARY, b));
    let preview = lasercraft::processing::compile_processing_document(
        c.document(),
        lasercraft::score::PlanarTranslation::document_coordinates(),
    )
    .unwrap();
    assert_eq!(preview.items.len(), 1);
    assert_eq!(preview.items[0].source.id(), a);
    assert!(c.undo());
    assert_eq!(c.document(), &before);
    assert!(c.redo());
    let result = c.duplicate_targets(&[T::Shape { id: b }]).unwrap();
    let copy = result.shape_ids[0];
    let copied = c.document().vector_assignment(copy).unwrap();
    assert_eq!(copied.active_operation, VectorOperation::Fill);
    assert_birch(copied);
    assert!(!c.document().output_enabled(OutputScope::PRIMARY, copy));
    c.group_targets(&[T::Shape { id: a }, T::Shape { id: b }])
        .unwrap();
    let grouped = c.document().groups.clone();
    c.apply_canvas_material(&request(&c, &digest)).unwrap();
    assert_eq!(c.document().groups, grouped);
    for binding in &c.document().processing_settings {
        assert_birch(binding);
    }
    std::fs::remove_file(path).unwrap();
}
#[test]
fn strict_v18_rejects_missing_slots_unknown_fields_and_invalid_fill() {
    let mut c = Controller::new();
    c.add_rectangle(1., 1., 2., 2.).unwrap();
    let original = serde_json::to_value(c.document()).unwrap();
    for alteration in 0..7 {
        let mut v = original.clone();
        match alteration {
            0 => {
                v["processing_settings"][0]
                    .as_object_mut()
                    .unwrap()
                    .remove("fill");
            }
            1 => {
                v["processing_settings"][0]["fill"]["settings"]["density_lines_per_cm"] = json!(301)
            }
            2 => v["processing_settings"][0]["fill"]["settings"]["power_percent"] = json!(0),
            3 => v["processing_settings"][0]["fill"]["settings"]["novel"] = json!(0),
            4 => v["processing_settings"][0]["fill"]["settings"]["scan_mode"] = json!("invented"),
            5 => v["material_assignments"] = json!([]),
            _ => v["processing_settings"] = json!([]),
        };
        assert!(
            Document::from_json(&serde_json::to_vec(&v).unwrap()).is_err(),
            "{alteration}"
        );
    }
}
#[test]
fn exact_recipe_active_or_unknown_scalars_are_atomic_refusals() {
    let base = catalogue();
    let c = Controller::new();
    let digest = base.snapshot_sha256().unwrap();
    let req = request(&c, &digest);
    for (field, value) in [
        ("minPower", json!(1)),
        ("processAngle", json!(90)),
        ("cuttingDrop", json!(true)),
        ("newZeroField", json!(0)),
        ("archCode", json!("another-frame")),
        ("defocus", json!(true)),
    ] {
        let mut changed = base.clone();
        let row = changed.materials[0].raw_detail["machineParas"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|r| {
                r["id"] == 1087246
                    && r["processingMode"]["code"] == "LASER_PLANE"
                    && r["laserPower"]["code"] == "20"
            })
            .unwrap();
        row[field] = value;
        assert!(
            project_context(&changed, &digest, &req, None)
                .unwrap_err()
                .to_string()
                .contains("UnsupportedScalarField"),
            "{field}"
        );
    }
}
#[test]
fn session_original_cas_selection_and_replace_guards() {
    use lasercraft::session::LiveRequest;
    let h_owner = lasercraft::session::SessionOwner::new().unwrap();
    let h = h_owner.client();
    let id = h.add_rectangle(1., 1., 2., 2.).unwrap();
    let before = h.metadata();
    let state = h
        .action(
            "canvas_material_state",
            json!({"scope":OutputScope::PRIMARY}),
            false,
        )
        .result
        .unwrap();
    assert_eq!(state["software_target"], "m1_ultra20_w_planar");
    let req = LiveRequest {
        action: "apply_canvas_material".into(),
        arguments: json!({"scope":OutputScope::PRIMARY,"material_choice":{"kind":"unknown"},"explicit_variants":[],"expected_catalogue_sha256":null,"expected_selection_epoch":state["selection_epoch"],"expected_context_fingerprint":state["context_fingerprint"]}),
        expected_document_id: Some(before.document_id.clone()),
        expected_revision: Some(before.revision),
        discard_document_id: None,
    };
    let first = h.request(req.clone());
    assert!(first.ok, "{first:?}");
    assert_eq!(h.metadata().revision, before.revision + 1);
    assert!(!h.request(req.clone()).ok);
    assert_eq!(h.metadata().revision, before.revision + 1);
    assert!(h.action("undo", json!({}), false).ok);
    let mut stale = req;
    stale.expected_revision = Some(h.metadata().revision);
    assert!(
        h.action(
            "select_target",
            json!({"target":{"kind":"shape","id":id}}),
            false
        )
        .ok
    );
    assert!(h.action("select_target", json!({"target":null}), false).ok);
    let d = h.document();
    assert!(!h.request(stale.clone()).ok);
    assert_eq!(h.document(), d);
    assert!(h.action("new_document", json!({}), true).ok);
    let replacement = h.document();
    assert!(!h.request(stale).ok);
    assert_eq!(h.document(), replacement);
}

#[test]
fn rectangle_diagnostic_cannot_override_active_fill_or_disabled_output() {
    use lasercraft::{
        composition::SelectionTarget,
        score::{PlanarTranslation, ScoreSettings},
    };
    let mut c = Controller::new();
    let id = c.add_rectangle(10., 10., 10., 10.).unwrap();
    c.set_vector_operation(id, VectorOperation::Fill, c.vector_state().selection_epoch)
        .unwrap();
    let before = c.document().clone();
    for settings in [
        None,
        Some(ScoreSettings {
            power_percent: 1.,
            speed_mm_s: 20.,
        }),
    ] {
        assert_eq!(
            c.preview_score_rectangle(id, settings, PlanarTranslation::document_coordinates())
                .unwrap_err()
                .to_string(),
            "unsupported_active_fill_processing"
        );
        assert_eq!(c.document(), &before);
    }
    c.set_targets_output(
        OutputScope::PRIMARY,
        &[SelectionTarget::Shape { id }],
        false,
    )
    .unwrap();
    for settings in [
        None,
        Some(ScoreSettings {
            power_percent: 1.,
            speed_mm_s: 20.,
        }),
    ] {
        assert_eq!(
            c.preview_score_rectangle(id, settings, PlanarTranslation::document_coordinates())
                .unwrap_err()
                .to_string(),
            "output_disabled"
        );
    }
    let other = c.add_rectangle(30., 30., 10., 10.).unwrap();
    // New artwork inherits the last operation; this diagnostic requires Score.
    c.set_vector_operation(
        other,
        VectorOperation::Score,
        c.vector_state().selection_epoch,
    )
    .unwrap();
    let p = c
        .preview_processing_document(PlanarTranslation::document_coordinates())
        .unwrap();
    assert_eq!(p.items.len(), 1);
    assert_eq!(p.items[0].source.id(), other);
}

#[test]
fn known_unhandled_material_category_is_not_absent_detail() {
    use lasercraft::{job::PlanarSetupProfile, process_preparation::*};
    let (mut c, path, digest) = loaded();
    c.apply_canvas_material(&request(&c, &digest)).unwrap();
    let input = ProcessPreparationInput {
        profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
        material: ProcessMaterialSelection::UnknownWithoutDetail {},
        placement: ProcessPlacementSelection::DocumentCoordinates {},
        manual_distance_mm: 10.,
    };
    let resolved = resolve_document_preparation(c.document(), input).unwrap();
    assert_eq!(
        resolved.material_provenance,
        MaterialResolutionProvenance::ExplicitWood
    );
    assert_eq!(resolved.context.manual_distance_mm, Some(10.));
    let mut future = c.document().clone();
    future.material_contexts[0]
        .material
        .as_mut()
        .unwrap()
        .category = "FutureCategory".into();
    future.validate().unwrap();
    let error = resolve_document_preparation(&future, input).unwrap_err();
    assert_eq!(error.code(), "unsupported_material_category");
    let mut unknown = request(&c, &digest);
    unknown.material_choice = MaterialChoice::Unknown;
    unknown.explicit_variants.clear();
    unknown.expected_catalogue_sha256 = None;
    c.apply_canvas_material(&unknown).unwrap();
    let resolved = resolve_document_preparation(c.document(), input).unwrap();
    assert_eq!(
        resolved.material_provenance,
        MaterialResolutionProvenance::AbsentMaterialDetailPlasticBranch
    );
    assert_eq!(resolved.context.manual_distance_mm, Some(10.));
    std::fs::remove_file(path).unwrap();
}

#[test]
fn ignored_bitmap_refuses_entire_material_preview_and_apply() {
    use lasercraft::{composition::SelectionTarget, raster::BitmapImportOptions};
    let (mut c, path, digest) = loaded();
    c.add_rectangle(1., 1., 2., 2.).unwrap();
    let bitmap = c
        .import_bitmap(
            include_bytes!("../tests/fixtures/specs/draft/fixtures/UI-019/opaque-asymmetric.png"),
            BitmapImportOptions::default(),
        )
        .unwrap()
        .id;
    c.set_targets_output(
        OutputScope::PRIMARY,
        &[SelectionTarget::Shape { id: bitmap }],
        false,
    )
    .unwrap();
    let before = c.document().clone();
    let req = request(&c, &digest);
    assert!(
        c.preview_canvas_material(&req)
            .unwrap_err()
            .to_string()
            .contains("bitmap")
    );
    assert!(
        c.apply_canvas_material(&req)
            .unwrap_err()
            .to_string()
            .contains("bitmap")
    );
    assert_eq!(c.document(), &before);
    assert!(c.undo());
    assert!(c.document().output_enabled(OutputScope::PRIMARY, bitmap));
    std::fs::remove_file(path).unwrap();
}

#[test]
fn material_metadata_merge_unknown_history_and_persistence_follow_literal_setters() {
    let (mut c, path, digest) = loaded();
    c.add_rectangle(145., 145., 10., 10.).unwrap();
    c.apply_canvas_material(&request(&c, &digest)).unwrap();
    let original = c.document().clone();
    let context = &original.material_contexts[0];
    assert_eq!(context.recommendations.fan_gear, Some(3));
    assert_eq!(context.recommendations.purifier_gear, Some(4));
    assert_eq!(
        serde_json::to_value(&context.precaution_codes).unwrap(),
        json!(["FLAMMABLE", "TURN_ON_AIR_PUMP", "ODOR_PROTECTION"])
    );
    let mut unknown = request(&c, &digest);
    unknown.material_choice = MaterialChoice::Unknown;
    unknown.explicit_variants.clear();
    unknown.expected_catalogue_sha256 = None;
    c.apply_canvas_material(&unknown).unwrap();
    assert_eq!(
        c.document().material_contexts[0].recommendations,
        context.recommendations
    );
    assert_eq!(
        c.document().material_contexts[0].precaution_codes,
        context.precaution_codes
    );
    assert_eq!(c.document().material_contexts[0].effective_thickness_mm, 3.);
    assert!(c.document().material_contexts[0].material.is_none());
    let saved = c.document().to_json().unwrap();
    assert_eq!(Document::from_json(&saved).unwrap(), *c.document());
    assert!(c.undo());
    assert_eq!(c.document(), &original);
    assert!(c.redo());
    for explicit in [None, Some(serde_json::Value::Null), Some(json!([]))] {
        let mut cat = catalogue();
        let raw = cat.materials[0].raw_detail.as_object_mut().unwrap();
        raw.remove("fanGear");
        raw.remove("purifierGear");
        raw.remove("precautionCodes");
        if let Some(value) = &explicit {
            raw.insert("fanGear".into(), serde_json::Value::Null);
            raw.insert("purifierGear".into(), serde_json::Value::Null);
            raw.insert("precautionCodes".into(), value.clone());
        }
        let new_digest = cat.snapshot_sha256().unwrap();
        let mut req = request(&c, &new_digest);
        req.expected_catalogue_sha256 = Some(new_digest.clone());
        let projected = project_context(&cat, &new_digest, &req, Some(context)).unwrap();
        if explicit.is_none() {
            assert_eq!(projected.recommendations, context.recommendations);
            assert_eq!(projected.precaution_codes, context.precaution_codes);
        } else {
            assert_eq!(projected.recommendations.fan_gear, None);
            assert_eq!(projected.recommendations.purifier_gear, None);
            assert_eq!(
                projected.precaution_codes,
                explicit
                    .map(|v| serde_json::from_value::<Option<Vec<PrecautionCode>>>(v).unwrap())
                    .unwrap()
            );
        }
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
fn unsupported_material_geometry_gears_and_precautions_refuse_projection() {
    let (c, path, digest) = loaded();
    for (field, value) in [
        ("diameter", json!(20)),
        ("perimeter", json!(42)),
        ("diameter", json!("0")),
        ("fanGear", json!(5)),
        ("fanGear", json!(1.5)),
        ("purifierGear", json!(5)),
        ("precautionCodes", json!(["UNKNOWN_CODE"])),
        ("precautionCodes", json!("FLAMMABLE")),
    ] {
        let mut cat = catalogue();
        cat.materials[0].raw_detail[field] = value;
        assert!(
            project_context(&cat, &digest, &request(&c, &digest), None)
                .unwrap_err()
                .to_string()
                .contains(field),
            "{field}"
        );
    }
    for gear in 0..=4 {
        let mut cat = catalogue();
        cat.materials[0].raw_detail["fanGear"] = json!(gear);
        cat.materials[0].raw_detail["purifierGear"] = json!(gear);
        let projected = project_context(&cat, &digest, &request(&c, &digest), None).unwrap();
        assert_eq!(projected.recommendations.fan_gear, Some(gear));
        assert_eq!(projected.recommendations.purifier_gear, Some(gear));
    }
    let codes = json!([
        "FLAMMABLE",
        "PEEL_FILM_BEFORE",
        "TURN_ON_AIR_PUMP",
        "ODOR_PROTECTION",
        "MATERIAL_MIRROR",
        "CLEAN_AFTER",
        "HIGH_REFLECT",
        "HIGH_TRANSMIT",
        "OXIDATION",
        "HOT_SURFACE_WARN"
    ]);
    for neutral in [json!(0), serde_json::Value::Null] {
        let mut cat = catalogue();
        cat.materials[0].raw_detail["diameter"] = neutral.clone();
        cat.materials[0].raw_detail["perimeter"] = neutral;
        cat.materials[0].raw_detail["precautionCodes"] = codes.clone();
        let projected = project_context(&cat, &digest, &request(&c, &digest), None).unwrap();
        assert_eq!(
            serde_json::to_value(projected.precaution_codes).unwrap(),
            codes
        );
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
fn ordinary_candidate_binds_retained_metadata_without_accessory_authority() {
    use lasercraft::{job::PlanarSetupProfile, process_preparation::*};
    let (mut c, path, digest) = loaded();
    c.add_rectangle(145., 145., 10., 10.).unwrap();
    c.apply_canvas_material(&request(&c, &digest)).unwrap();
    let h_owner = lasercraft::session::SessionOwner::new().unwrap();
    let h = h_owner.client();
    h.load_json(&c.document().to_json().unwrap(), true).unwrap();
    let m = h.metadata();
    let initial = h.ordinary_process_context_status();
    assert!(
        h.action(
            "set_preparation_distance",
            json!({"value_mm":10.,"expected_preparation_revision":initial.preparation_distance.revision}),
            false
        )
        .ok
    );
    let selected = h
        .set_ordinary_process_context(
            &m.document_id,
            m.revision,
            OrdinaryProcessSelection {
                routing_start: None,
                accessory_policy:
                    lasercraft::accessory_policy::ProcessAccessoryPolicy::NeutralOffline,
                material: ProcessMaterialSelection::UnknownWithoutDetail {},
                placement: ProcessPlacementSelection::PinnedM1Ultra20WOfflineDefault {},
            },
            initial.selection_revision,
        )
        .unwrap();
    let prepared = h
        .prepare_ordinary_process(
            &m.document_id,
            m.revision,
            selected.selection_revision,
            selected.preparation_distance.revision,
        )
        .unwrap();
    let binding = prepared.candidate.ordinary_process_binding.unwrap();
    assert_eq!(
        binding.material_context_fingerprint,
        c.document().material_context_fingerprint()
    );
    assert_eq!(
        binding.material_metadata,
        Some(Box::new(
            c.document().material_contexts[0].metadata_summary()
        ))
    );
    assert_eq!(binding.authority, PreparationAuthority::OfflineOnly);
    assert_eq!(
        prepared.candidate.context.profile,
        PlanarSetupProfile::M1Ultra20WNeutralOffline
    );
    assert_eq!(h.document(), *c.document());
    std::fs::remove_file(path).unwrap();
}

#[test]
fn fill_capability_reports_partial_support_without_claiming_document_readiness() {
    let mut c = Controller::new();
    let expected = json!({
        "support": "qualified_subset",
        "policy": "regular_rectangle_z_mode_scalar_v2",
        "legacy_bool_semantics": "at_least_one_fill_configuration_supported",
        "current_document_readiness": "not_evaluated",
        "readiness_authority": "guarded_process_preparation"
    });
    let empty = c.canvas_material_state();
    assert_eq!(empty["active_fill_compilation_supported"], true);
    assert_eq!(empty["fill_compilation_capability"], expected);
    let mut document = Document::default();
    document.shapes.push(Shape::Rectangle {
        reflection: Default::default(),
        corners: Default::default(),
        transform: Default::default(),
        id: 1,
        x: 20.,
        y: 30.,
        width: 10.,
        height: 6.,
    });
    document.initialize_vector_bindings();
    document.processing_settings[0].active_operation = VectorOperation::Fill;
    // Repeated Fill is retained but not within the executable single-pass scope.
    document.processing_settings[0].fill.settings.passes = 2;
    c.load_json(&document.to_json().unwrap()).unwrap();
    let before = c.document().clone();
    let state = c.canvas_material_state();
    assert_eq!(state["active_fill_compilation_supported"], true);
    assert_eq!(state["fill_compilation_capability"], expected);
    assert_eq!(c.document(), &before);
    assert!(!c.can_undo());
    assert!(
        lasercraft::processing::compile_processing_document(
            c.document(),
            lasercraft::score::PlanarTranslation::document_coordinates()
        )
        .is_err()
    );
}

/// A material without Cut settings takes one chosen (say starred) variant; its
/// other offered operation keeps the default and Cut stays as it was.
/// Each laser module gets its own recipes, also on artwork already set for the
/// other one, and a recipe of the wrong module is refused.
#[test]
fn material_recipes_follow_the_laser_module() {
    use lasercraft::material_context::LaserModule;
    let (mut c, path, digest) = loaded();
    let id = c.add_rectangle(1., 2., 10., 12.).unwrap();
    c.apply_canvas_material(&request(&c, &digest)).unwrap();
    assert_eq!(
        c.document().recipe_for_other_module(LaserModule::W10),
        Some(LaserModule::W20)
    );
    let mut ten = request(&c, &digest);
    ten.laser_power_code = Some(LaserModule::W10);
    assert!(
        c.preview_canvas_material(&ten).is_err(),
        "20 W variants must not be applied for the 10 W module"
    );
    ten.explicit_variants.clear();
    c.apply_canvas_material(&ten).unwrap();
    let numbers = |c: &Controller| {
        let a = c.document().vector_assignment(id).unwrap();
        let (s, f, k) = (&a.score.settings, &a.fill.settings, &a.cut.settings);
        [
            (s.power_percent, s.speed_mm_s, s.passes),
            (f.power_percent, f.speed_mm_s, f.passes),
            (k.power_percent, k.speed_mm_s, k.passes),
        ]
    };
    assert_eq!(numbers(&c), [(70., 75., 1), (80., 200., 1), (90., 4., 2)]);
    assert_eq!(c.document().recipe_for_other_module(LaserModule::W10), None);
    // The document keeps its 10 W recipes across a save.
    let bytes = c.document().to_json().unwrap();
    let mut reopened = Controller::new();
    reopened.load_json(&bytes).unwrap();
    assert_eq!(reopened.document(), c.document());
    // Omitted, the module is the 20 W one, as before.
    let mut twenty = request(&c, &digest);
    twenty.explicit_variants.clear();
    c.apply_canvas_material(&twenty).unwrap();
    assert_eq!(numbers(&c), [(50., 75., 1), (40., 200., 1), (90., 6., 1)]);
    std::fs::remove_file(path).unwrap();
}

/// Rows xTool now sends carry an architecture and a row id, and some omit the
/// power cutoff. None of these changes the settings.
#[test]
fn current_online_rows_apply_like_the_older_ones() {
    use lasercraft::material_context::LaserModule;
    let c = Controller::new();
    let base = catalogue();
    let mut current = base.clone();
    for row in current.materials[0].raw_detail["machineParas"]
        .as_array_mut()
        .unwrap()
    {
        row["archCode"] = json!("laser-frame");
        row["uuid"] = json!("97207f7a-7578-48a1-ab3b-fe2133712169");
        row.as_object_mut().unwrap().remove("powerCutoffType");
        row["minPower"] = json!(0);
    }
    let settings = |catalogue: &Catalogue| {
        let digest = catalogue.snapshot_sha256().unwrap();
        let mut req = request(&c, &digest);
        req.explicit_variants.clear();
        req.laser_power_code = Some(LaserModule::W10);
        let context = project_context(catalogue, &digest, &req, None).unwrap();
        let d = context.defaults.unwrap();
        (
            (d.score.settings, d.fill.settings, d.cut.settings),
            context.precaution_codes,
        )
    };
    current.materials[0].raw_detail["precautionCodes"] = json!([
        "SURFACE_PRETREATMENT",
        "",
        "CLOSE_TO_EXHAUST",
        "Anti-Static Cleaning",
        "THICK_METAL_RISK"
    ]);
    let (now, precautions) = settings(&current);
    assert_eq!(now, settings(&base).0);
    assert_eq!(
        precautions.unwrap(),
        [
            PrecautionCode::SurfacePretreatment,
            PrecautionCode::CloseToExhaust,
            PrecautionCode::AntiStaticCleaning,
            PrecautionCode::ThickMetalRisk
        ]
    );
}

#[test]
fn one_explicit_variant_applies_to_a_material_without_every_operation() {
    let c = Controller::new();
    let mut sparse = catalogue();
    sparse.materials[0].raw_detail["machineParas"]
        .as_array_mut()
        .unwrap()
        .retain(|row| row["processingType"]["code"] != "VECTOR_CUTTING");
    let digest = sparse.snapshot_sha256().unwrap();
    let mut req = request(&c, &digest);
    req.explicit_variants.truncate(1);
    let context = project_context(&sparse, &digest, &req, None).unwrap();
    let defaults = context.defaults.unwrap();
    let variant = |origin: &ProfileOrigin| match origin {
        ProfileOrigin::OfficialRecipe { provenance } => Some(provenance.variant_id),
        _ => None,
    };
    assert_eq!(variant(&defaults.score.origin), Some(1087245));
    assert!(variant(&defaults.fill.origin).is_some());
    assert_eq!(variant(&defaults.cut.origin), None);
}

#[test]
fn switching_known_material_clears_missing_detail_recommendations_only() {
    let c = Controller::new();
    let cat_a = catalogue();
    let digest_a = cat_a.snapshot_sha256().unwrap();
    let context_a = project_context(&cat_a, &digest_a, &request(&c, &digest_a), None).unwrap();
    assert_eq!(context_a.recommendations.backpack, Some(100.));
    assert_eq!(context_a.recommendations.ap2_mini, Some(0.));
    let mut cat_b = catalogue();
    // Synthetic second known material: same admitted recipe family, but no
    // accessory detail or mode-field updates. This is not a catalogue claim.
    let record = &mut cat_b.materials[0];
    record.id = 1138;
    record.raw_list["id"] = json!(1138);
    record.raw_detail["id"] = json!(1138);
    for row in record.raw_detail["machineParas"].as_array_mut().unwrap() {
        row["materialId"] = json!(1138);
    }
    for key in [
        "backpackPurifierGear",
        "ap2miniPurifierGear",
        "fanGear",
        "purifierGear",
        "purifierV3Gear",
    ] {
        record.raw_detail.as_object_mut().unwrap().remove(key);
    }
    let digest_b = cat_b.snapshot_sha256().unwrap();
    let mut req_b = request(&c, &digest_b);
    req_b.material_choice = MaterialChoice::Catalogue { material_id: 1138 };
    for choice in &mut req_b.explicit_variants {
        choice.recipe_key.material_id = 1138;
    }
    let context_b = project_context(&cat_b, &digest_b, &req_b, Some(&context_a)).unwrap();
    assert_eq!(context_b.material.as_ref().unwrap().id, 1138);
    assert_eq!(context_b.recommendations.backpack, None);
    assert_eq!(context_b.recommendations.ap2_mini, None);
    assert_eq!(context_b.recommendations.fan_gear, Some(3));
    assert_eq!(context_b.recommendations.purifier_gear, Some(4));
    assert_eq!(context_b.recommendations.purifier_v3, Some(50.));
    assert_eq!(context_b.precaution_codes, context_a.precaution_codes);
    assert_eq!(context_a.recommendations.backpack, Some(100.));
    // Returning to a detail with explicit values repopulates both fields,
    // including zero, whose fallback semantics belong to the consumer.
    let restored =
        project_context(&cat_a, &digest_a, &request(&c, &digest_a), Some(&context_b)).unwrap();
    assert_eq!(restored.recommendations, context_a.recommendations);
    // Explicit Unknown retains metadata; it does not enter known projection.
    let mut unknown = request(&c, &digest_a);
    unknown.material_choice = MaterialChoice::Unknown;
    unknown.explicit_variants.clear();
    unknown.expected_catalogue_sha256 = None;
    let unknown_context = project_context(&cat_a, &digest_a, &unknown, Some(&context_a)).unwrap();
    assert!(unknown_context.material.is_none());
    assert_eq!(unknown_context.recommendations, context_a.recommendations);
    // A refused known projection cannot mutate the previous context.
    let before = context_a.clone();
    req_b.explicit_variants[2] = req_b.explicit_variants[1].clone();
    assert!(project_context(&cat_b, &digest_b, &req_b, Some(&context_a)).is_err());
    assert_eq!(context_a, before);
}

#[test]
fn material_selection_resolves_presets_atomically_and_preserves_active_operations() {
    let (mut c, path, digest) = loaded();
    let score = c.add_rectangle(1., 2., 10., 12.).unwrap();
    let cut = c.add_rectangle(20., 20., 10., 12.).unwrap();
    c.set_processing_mode(cut, ProcessingMode::Cut).unwrap();
    let before = c.document().clone();
    let mut req = request(&c, &digest);
    req.explicit_variants.clear();
    let preview = c.preview_canvas_material(&req).unwrap();
    assert_eq!(c.document(), &before);
    assert_eq!(c.apply_canvas_material(&req).unwrap()["changed"], true);
    assert_eq!(
        preview["bindings"],
        serde_json::to_value(&c.document().processing_settings).unwrap()
    );
    assert_birch(c.document().vector_assignment(score).unwrap());
    assert_birch(c.document().vector_assignment(cut).unwrap());
    assert_eq!(
        c.document()
            .vector_assignment(score)
            .unwrap()
            .active_operation,
        VectorOperation::Score
    );
    assert_eq!(
        c.document()
            .vector_assignment(cut)
            .unwrap()
            .active_operation,
        VectorOperation::Cut
    );
    assert!(c.apply_canvas_material(&req).is_err()); // stale context cannot retarget the selection
    assert!(c.undo());
    assert_eq!(c.document(), &before);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn automatic_material_presets_choose_first_compatible_row_but_refuse_unsupported_fields() {
    let (c, path, _) = loaded();
    for ambiguous in [true, false] {
        let mut cat = catalogue();
        let rows = cat.materials[0].raw_detail["machineParas"]
            .as_array_mut()
            .unwrap();
        let index = rows.iter().position(|row| row["id"] == 1087245).unwrap();
        if ambiguous {
            let mut duplicate = rows[index].clone();
            duplicate["id"] = json!(999999);
            rows.push(duplicate);
        } else {
            rows[index]["power"] = json!(-1);
        }
        let digest = cat.snapshot_sha256().unwrap();
        let mut req = request(&c, &digest);
        req.explicit_variants.clear();
        let projected = project_context(&cat, &digest, &req, None);
        if ambiguous {
            let defaults = projected.unwrap().defaults.unwrap();
            let ProfileOrigin::OfficialRecipe { provenance } = defaults.score.origin else {
                panic!("expected official Score preset");
            };
            assert_eq!(provenance.variant_id, 1087245);
        } else {
            assert!(projected.is_err());
        }
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
fn automatic_presets_prefer_source_default_only_within_exact_compatibility() {
    let mut cat = catalogue();
    let rows = cat.materials[0].raw_detail["machineParas"]
        .as_array_mut()
        .unwrap();
    let score = rows
        .iter()
        .find(|row| row["id"] == 1087245)
        .unwrap()
        .clone();
    let mut preferred = score.clone();
    preferred["id"] = json!(999991);
    preferred["isDefault"] = json!(true);
    preferred["power"] = json!(42);
    rows.push(preferred.clone());
    preferred["id"] = json!(999992);
    preferred["laserPower"]["code"] = json!("10");
    preferred["power"] = json!(13);
    rows.insert(0, preferred);
    let digest = cat.snapshot_sha256().unwrap();
    let mut req = request(&Controller::new(), &digest);
    req.explicit_variants.clear();
    let defaults = project_context(&cat, &digest, &req, None)
        .unwrap()
        .defaults
        .unwrap();
    assert_eq!(defaults.score.settings.power_percent, 42.);
    let ProfileOrigin::OfficialRecipe { provenance } = defaults.score.origin else {
        panic!("expected official Score preset");
    };
    assert_eq!(provenance.variant_id, 999991);
    assert_eq!(provenance.recipe_key.laser_power_code, "20");
}

#[test]
fn absent_operation_retains_values_without_attributing_them_to_the_new_material() {
    let complete = catalogue();
    let digest = complete.snapshot_sha256().unwrap();
    let mut req = request(&Controller::new(), &digest);
    req.explicit_variants.clear();
    let mut old = project_context(&complete, &digest, &req, None).unwrap();
    old.defaults.as_mut().unwrap().cut.settings.power_percent = 37.;
    let mut cat = complete;
    cat.materials[0].raw_detail["machineParas"]
        .as_array_mut()
        .unwrap()
        .retain(|row| row["processingType"]["code"] != "VECTOR_CUTTING");
    let digest = cat.snapshot_sha256().unwrap();
    req.expected_catalogue_sha256 = Some(digest.clone());
    let retained = project_context(&cat, &digest, &req, Some(&old)).unwrap();
    let defaults = retained.defaults.unwrap();
    assert_eq!(defaults.cut.settings.power_percent, 37.);
    assert_eq!(defaults.cut.origin, ProfileOrigin::Custom);
    assert!(matches!(
        defaults.score.origin,
        ProfileOrigin::OfficialRecipe { .. }
    ));
    let initial = project_context(&cat, &digest, &req, None).unwrap();
    let defaults = initial.defaults.unwrap();
    assert_eq!(defaults.cut, VectorAssignment::defaults(0).cut);
    assert_eq!(defaults.cut.origin, ProfileOrigin::SoftwareDefault);
}
