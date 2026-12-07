use lasercraft::{
    controller::Controller,
    job::{MaterialCategory, PlanarAccessories, PlanarSetupProfile, prepare_planar_job},
    model::ProcessingMode,
    process_preparation::{
        MaterialResolutionProvenance, PlacementResolutionProvenance, PreparationAuthority,
        ProcessMaterialSelection, ProcessPlacementSelection, ProcessPreparationError,
        ProcessPreparationInput, resolve_process_preparation,
    },
    score::PlanarTranslation,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const SQUARE: &[u8] = include_bytes!("fixtures/first-cut/square.svg");
const STUDIO_GCODE: &[u8] =
    include_bytes!("../tests/fixtures/protocol/fixtures/process-square/studio-unknown.gcode");
const EXPECTED_GCODE_SHA256: &str =
    "09c543f11e8594fdd0701fc664c9d9f75db27a47ae2afb71565f27767c0c243a";

fn input(
    material: ProcessMaterialSelection,
    placement: ProcessPlacementSelection,
) -> ProcessPreparationInput {
    ProcessPreparationInput {
        profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
        material,
        placement,
        manual_distance_mm: 10.0,
    }
}

fn unknown() -> ProcessMaterialSelection {
    ProcessMaterialSelection::UnknownWithoutDetail {}
}
fn pinned() -> ProcessPlacementSelection {
    ProcessPlacementSelection::PinnedM1Ultra20WOfflineDefault {}
}

fn imported_square() -> Controller {
    let mut editor = Controller::new();
    let imported = editor
        .import_svg_design(SQUARE)
        .expect("real SVG design import");
    assert_eq!(imported.shape_ids.len(), 1);
    editor
        .set_processing_mode(imported.shape_ids[0], ProcessingMode::Cut)
        .unwrap();
    editor
}

#[test]
fn ordinary_unknown_square_exactly_matches_independent_studio_program() {
    let editor = imported_square();
    let resolved = resolve_process_preparation(input(unknown(), pinned())).unwrap();
    assert_eq!(resolved.authority, PreparationAuthority::OfflineOnly);
    assert_eq!(
        resolved.material_provenance,
        MaterialResolutionProvenance::AbsentMaterialDetailPlasticBranch
    );
    assert_eq!(
        resolved.placement_provenance,
        PlacementResolutionProvenance::PinnedM1Ultra20WOfflineDefault
    );
    assert_eq!(resolved.context.translation.x_offset_mm, 29.0);
    assert_eq!(STUDIO_GCODE.len(), 641);
    assert_eq!(
        format!("{:x}", Sha256::digest(STUDIO_GCODE)),
        EXPECTED_GCODE_SHA256
    );
    let job = prepare_planar_job(editor.document(), resolved.context).unwrap();
    assert_eq!(job.gcode.as_bytes(), STUDIO_GCODE);
}

#[test]
fn explicit_categories_and_placements_retain_distinct_provenance() {
    let editor = imported_square();
    let resolved_unknown = resolve_process_preparation(input(unknown(), pinned())).unwrap();
    let plastic = resolve_process_preparation(input(
        ProcessMaterialSelection::ExplicitCategory {
            category: MaterialCategory::Plastic,
        },
        pinned(),
    ))
    .unwrap();
    assert_eq!(plastic.context, resolved_unknown.context);
    assert_eq!(
        plastic.material_provenance,
        MaterialResolutionProvenance::ExplicitPlastic
    );
    assert_ne!(
        plastic.material_provenance,
        resolved_unknown.material_provenance
    );
    assert_eq!(
        prepare_planar_job(editor.document(), plastic.context)
            .unwrap()
            .gcode
            .as_bytes(),
        STUDIO_GCODE
    );

    let wood = resolve_process_preparation(input(
        ProcessMaterialSelection::ExplicitCategory {
            category: MaterialCategory::Wood,
        },
        pinned(),
    ))
    .unwrap();
    assert_eq!(
        wood.material_provenance,
        MaterialResolutionProvenance::ExplicitWood
    );
    let wood_gcode = prepare_planar_job(editor.document(), wood.context)
        .unwrap()
        .gcode;
    assert!(wood_gcode.contains("M9043 H11 I11 J11 K11 L11 M11"));
    assert_ne!(wood_gcode.as_bytes(), STUDIO_GCODE);

    for placement in [
        ProcessPlacementSelection::ExplicitOffline {
            translation: PlanarTranslation::explicit_offline(0.0, 0.0),
        },
        ProcessPlacementSelection::DocumentCoordinates {},
    ] {
        let zero = resolve_process_preparation(input(unknown(), placement)).unwrap();
        let gcode = prepare_planar_job(editor.document(), zero.context)
            .unwrap()
            .gcode;
        assert!(gcode.contains("G0X145Y145"));
        assert_ne!(gcode.as_bytes(), STUDIO_GCODE);
    }
}

#[test]
fn strict_input_rejects_present_detail_unknown_categories_and_extras() {
    let value = serde_json::to_value(input(unknown(), pinned())).unwrap();
    assert_eq!(value["material"]["kind"], "unknown_without_detail");
    assert!(serde_json::from_value::<ProcessPreparationInput>(value.clone()).is_ok());
    for altered in [
        {
            let mut v = value.clone();
            v["material"]["detail"] = json!("wood");
            v
        },
        {
            let mut v = value.clone();
            v["material"]["category"] = json!("wood");
            v
        },
        {
            let mut v = value.clone();
            v["material"] = json!({"kind":"explicit_category","category":"metal"});
            v
        },
        {
            let mut v = value.clone();
            v["material"] = json!({"kind":"explicit_category","category":"wood","detail":"extra"});
            v
        },
        {
            let mut v = value.clone();
            v["placement"]["detail"] = json!("extra");
            v
        },
        {
            let mut v = value.clone();
            v["extra"] = json!(true);
            v
        },
        {
            let mut v = value.clone();
            v.as_object_mut().unwrap().remove("material");
            v
        },
    ] {
        assert!(serde_json::from_value::<ProcessPreparationInput>(altered).is_err());
    }
    let mut valid_explicit: Value = value;
    valid_explicit["material"] = json!({"kind":"explicit_category","category":"wood"});
    assert!(serde_json::from_value::<ProcessPreparationInput>(valid_explicit).is_ok());
}

#[test]
fn pinned_preset_rejects_incompatible_profile_and_invalid_distance() {
    let incompatible = ProcessPreparationInput {
        profile: PlanarSetupProfile::M1Ultra20WExplicitPlanar(PlanarAccessories::neutral()),
        ..input(unknown(), pinned())
    };
    assert_eq!(
        resolve_process_preparation(incompatible),
        Err(ProcessPreparationError::IncompatiblePinnedPreset)
    );
    for distance in [f64::NAN, f64::INFINITY, -1.0, 34.0] {
        assert_eq!(
            resolve_process_preparation(ProcessPreparationInput {
                manual_distance_mm: distance,
                ..input(unknown(), pinned())
            }),
            Err(ProcessPreparationError::InvalidDistance)
        );
    }
}

/// #239: a job context that names no material is Studio's Unknown material,
/// whose purifier deduction is `K583` for Cut, byte-for-byte Studio's job.
#[test]
fn context_without_material_matches_studio_unknown_purifier_deduction() {
    let editor = imported_square();
    let context: lasercraft::job::PlanarJobContext = serde_json::from_value(json!({
        "profile": "m1_ultra20_w_neutral_offline",
        "translation": {"x_offset_mm": 29.0, "y_offset_mm": 0.0,
            "provenance": "explicit_offline_translation"},
        "manual_distance_mm": 10.0
    }))
    .unwrap();
    assert_eq!(context.material_category, MaterialCategory::Plastic);
    let gcode = prepare_planar_job(editor.document(), context)
        .unwrap()
        .gcode;
    assert!(gcode.contains("G198 P76 \"M9043 H11 I11 J11 K583 L11 M11\"\n"));
    assert_eq!(gcode.as_bytes(), STUDIO_GCODE);
}
