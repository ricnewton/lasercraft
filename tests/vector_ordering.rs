use lasercraft::{
    Controller,
    automation::run_action,
    composition::SelectionTarget as T,
    job::{MaterialCategory, PlanarJobContext, PlanarSetupProfile},
    model::Document,
    model::ProcessingDocumentOrdering as Order,
    processing::compile_processing_document,
    raster::BitmapImportOptions,
    score::PlanarTranslation,
    session::LiveRequest,
};
use serde_json::json;
use sha2::{Digest, Sha256};
// Independently frozen root fixtures, before eligibility changed. Literal default hashes below
// originate from the old CLI, not from preparing these tests with the changed validator.
const RECT:&[u8]=br#"{"version":28,"width_mm":300.0,"height_mm":300.0,"shapes":[{"kind":"rectangle","id":9,"x":50.0,"y":50.0,"width":10.0,"height":10.0},{"kind":"text","id":2,"spec":{"text":"AV O8 i","font":{"family":"Lato","sha256":"e82542aed8293f49fc83c4aaea566b1f6b4fc7a9ab5da11e6fb9bc0973b5324b","face_index":0},"font_size_pt":36.0},"transform":{"scale_x":0.5,"scale_y":0.5,"translate_x":78.9688,"translate_y":80.0}}],"processing_settings":[{"shape_id":9,"active_operation":"cut","score":{"settings":{"power_percent":1.0,"speed_mm_s":20.0,"passes":1},"origin":{"kind":"custom"}},"fill":{"settings":{"power_percent":1.0,"speed_mm_s":80.0,"passes":1,"laser":"laser_20W","process_head":"LASER","density_lines_per_cm":60,"scan_mode":"zMode","scan_angle_degrees":0.0,"angle_type":"incremental","cross_angle":false,"kerf_enabled":false,"kerf_distance_mm":0.0,"defocus_enabled":false,"defocus_distance_mm":3.0,"ramp_enabled":false,"ramp_length_mm":0.5,"ramp_min_power_percent":1.0,"ramp_outer_edge":false,"fill_type":"regular","offset_fill_direction":"IN_TO_OUT"},"origin":{"kind":"software_default"}},"cut":{"settings":{"power_percent":90.0,"speed_mm_s":6.0,"passes":1},"origin":{"kind":"custom"}}},{"shape_id":2,"active_operation":"score","score":{"settings":{"power_percent":10.0,"speed_mm_s":20.0,"passes":2},"origin":{"kind":"custom"}},"fill":{"settings":{"power_percent":1.0,"speed_mm_s":80.0,"passes":1,"laser":"laser_20W","process_head":"LASER","density_lines_per_cm":60,"scan_mode":"zMode","scan_angle_degrees":0.0,"angle_type":"incremental","cross_angle":false,"kerf_enabled":false,"kerf_distance_mm":0.0,"defocus_enabled":false,"defocus_distance_mm":3.0,"ramp_enabled":false,"ramp_length_mm":0.5,"ramp_min_power_percent":1.0,"ramp_outer_edge":false,"fill_type":"regular","offset_fill_direction":"IN_TO_OUT"},"origin":{"kind":"software_default"}},"cut":{"settings":{"power_percent":1.0,"speed_mm_s":16.0,"passes":1},"origin":{"kind":"custom"}}}],"material_contexts":[],"groups":[],"processing_ordering":"document_order","planning_assignments":[{"shape_id":9,"layer_id":0,"priority_id":1},{"shape_id":2,"layer_id":0,"priority_id":0}],"output_scopes":[]}"#;
const CURVE: &str = r#"{"kind":"curve_path","id":9,"geometry":{"start":{"x":60.0,"y":10.0},"segments":[{"kind":"quadratic","control":{"x":70.0,"y":0.0},"to":{"x":80.0,"y":10.0}},{"kind":"cubic","control1":{"x":90.0,"y":20.0},"control2":{"x":90.0,"y":30.0},"to":{"x":80.0,"y":30.0}}]},"transform":{"scale_x":1.0,"scale_y":1.0,"translate_x":101.253662109375,"translate_y":117.490234375}}"#;
fn context() -> PlanarJobContext {
    PlanarJobContext {
        profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
        material_category: MaterialCategory::Wood,
        translation: PlanarTranslation::document_coordinates(),
        manual_distance_mm: None,
    }
}
fn fixture(curved: bool) -> Controller {
    let mut input: serde_json::Value = serde_json::from_slice(RECT).unwrap();
    if curved {
        input["shapes"][0] = serde_json::from_str(CURVE).unwrap();
    }
    let mut c = Controller::new();
    c.load_json(&serde_json::to_vec(&input).unwrap()).unwrap();
    c
}
#[test]
fn retained_text_and_curve_order_preserve_exact_original_bodies_and_default_hashes() {
    for (curved, bytes, hash) in [
        (
            false,
            16782,
            "02855d6ea8f368faee7da2f8745ac18371b4ce4aa11ce0109e840ce5101b61ef",
        ),
        (
            true,
            26369,
            "b21b0878e3fc9f92d82a3a13727049c7157194e5552ab2123f948dc49254e43f",
        ),
    ] {
        let mut c = fixture(curved);
        let before = c.document().clone();
        let state = c.vector_state();
        assert!(compile_processing_document(c.document(), context().translation).is_ok());
        let original = c.prepare_job(context()).unwrap();
        assert_eq!(original.gcode.len(), bytes);
        assert_eq!(
            format!("{:x}", Sha256::digest(original.gcode.as_bytes())),
            hash
        );
        assert_eq!(
            original
                .processing
                .items
                .iter()
                .map(|item| item.id())
                .collect::<Vec<_>>(),
            [9, 2]
        );
        let bodies = original.processing.items.clone();
        assert!(
            c.set_processing_ordering(Order::StableLayerPriority)
                .unwrap()
        );
        let mut expected = before.clone();
        expected.processing_ordering = Order::StableLayerPriority;
        assert_eq!(c.document(), &expected);
        assert_eq!(c.vector_state(), state);
        let grouped = c.prepare_job(context()).unwrap();
        assert_eq!(
            grouped
                .processing
                .items
                .iter()
                .map(|item| item.id())
                .collect::<Vec<_>>(),
            [2, 9]
        );
        for item in &grouped.processing.items {
            assert_eq!(
                item,
                bodies.iter().find(|old| old.id() == item.id()).unwrap()
            );
        }
        assert_eq!(
            grouped.processing.total_outline_length_mm,
            original.processing.total_outline_length_mm
        );
        assert_eq!(
            grouped.processing.total_processing_length_mm,
            original.processing.total_processing_length_mm
        );
        let label = grouped.processing.items[0].as_vector().unwrap();
        assert_eq!(
            (
                label.settings.power_percent,
                label.settings.speed_mm_s,
                label.settings.passes
            ),
            (10., 20., 2)
        );
        assert_eq!(
            (label.normalized_power_s, label.normalized_feed_f),
            (100., 1200.)
        );
        assert!(label.contours.is_some());
        let outline = grouped.processing.items[1].as_vector().unwrap();
        assert_eq!(
            (
                outline.settings.power_percent,
                outline.settings.speed_mm_s,
                outline.settings.passes
            ),
            (90., 6., 1)
        );
        assert_eq!(
            (outline.normalized_power_s, outline.normalized_feed_f),
            (900., 360.)
        );
        assert_eq!(outline.curve_approximation.is_some(), curved);
        assert!(grouped.gcode.find("S100F1200").unwrap() < grouped.gcode.find("S900F360").unwrap());
        let mut traversals = Vec::new();
        for line in &grouped.motion_line_metadata {
            let key = line.object_id;
            if traversals.last() != Some(&key) {
                traversals.push(key);
            }
        }
        assert_eq!(traversals, [2, 9]);
        for id in [2, 9] {
            let attribution = |job: &lasercraft::job::PreparedPlanarJob| {
                job.motion_line_metadata
                    .iter()
                    .filter(|line| line.object_id == id)
                    .map(|line| {
                        (
                            line.contour_index,
                            line.pass_index,
                            line.row_index,
                            line.raster_phase,
                        )
                    })
                    .collect::<Vec<_>>()
            };
            assert_eq!(attribution(&grouped), attribution(&original));
        }
        assert!(compile_processing_document(c.document(), context().translation).is_ok());
        let public = run_action(&mut c, "prepare_job", json!({"context":context()})).unwrap();
        assert_eq!(public["summary"]["ordered_object_ids"], json!([2, 9]));
        assert_eq!(public["summary"]["object_pass_count"], 3);
        assert_eq!(
            public["summary"]["gcode_sha256"],
            format!("{:x}", Sha256::digest(grouped.gcode.as_bytes()))
        );
        let wire = c.json().unwrap();
        let mut reopened = Controller::new();
        reopened.load_json(&wire).unwrap();
        assert_eq!(reopened.document(), c.document());
        assert_eq!(
            reopened.prepare_job(context()).unwrap().gcode,
            grouped.gcode
        );
        assert!(
            !c.set_processing_ordering(Order::StableLayerPriority)
                .unwrap()
        );
        assert!(c.undo());
        assert_eq!(c.document(), &before);
        assert!(!c.can_undo());
        assert!(c.redo());
        assert_eq!(c.document(), &expected);
        c.set_processing_ordering(Order::DocumentOrder).unwrap();
        assert_eq!(c.prepare_job(context()).unwrap().gcode, original.gcode);
    }
}
#[test]
fn bounded_public_preview_sorts_completed_text_and_curve_items() {
    let mut input: serde_json::Value = serde_json::from_slice(RECT).unwrap();
    input["shapes"][0] = serde_json::from_str(CURVE).unwrap();
    input["shapes"][1]["spec"]["text"] = json!("i");
    let mut c = Controller::new();
    c.load_json(&serde_json::to_vec(&input).unwrap()).unwrap();
    let original = compile_processing_document(c.document(), context().translation).unwrap();
    c.set_processing_ordering(Order::StableLayerPriority)
        .unwrap();
    let grouped = compile_processing_document(c.document(), context().translation).unwrap();
    assert_eq!(
        grouped
            .items
            .iter()
            .map(|item| item.source.id())
            .collect::<Vec<_>>(),
        [2, 9]
    );
    for item in &grouped.items {
        assert_eq!(
            item,
            original
                .items
                .iter()
                .find(|old| old.source.id() == item.source.id())
                .unwrap()
        );
    }
}
#[test]
fn equal_keys_preserve_encounter_not_id_or_implicit_score_first() {
    let mut c = fixture(true);
    c.set_planning_keys(&[T::Shape { id: 2 }], 0, 1).unwrap();
    c.set_processing_ordering(Order::StableLayerPriority)
        .unwrap();
    assert_eq!(
        c.prepare_job(context())
            .unwrap()
            .processing
            .items
            .iter()
            .map(|item| item.id())
            .collect::<Vec<_>>(),
        [9, 2]
    );
    let mut reversed = c.document().clone();
    reversed.shapes.reverse();
    let job = lasercraft::job::prepare_planar_job(&reversed, context()).unwrap();
    assert_eq!(
        job.processing
            .items
            .iter()
            .map(|item| item.id())
            .collect::<Vec<_>>(),
        [2, 9]
    );
}
#[test]
fn missing_keys_bitmap_and_invalid_text_refuse_atomically() {
    let mut c = fixture(false);
    let mut input: serde_json::Value = serde_json::from_slice(RECT).unwrap();
    input["planning_assignments"].as_array_mut().unwrap().pop();
    c.load_json(&serde_json::to_vec(&input).unwrap()).unwrap();
    let before = c.document().clone();
    let state = c.vector_state();
    assert!(
        c.set_processing_ordering(Order::StableLayerPriority)
            .is_err()
    );
    assert_eq!(c.document(), &before);
    assert_eq!(c.vector_state(), state);
    assert!(!c.can_undo());
    input["processing_ordering"] = json!("stable_layer_priority");
    let incomplete = Document::from_json(&serde_json::to_vec(&input).unwrap()).unwrap();
    assert!(lasercraft::job::prepare_planar_job(&incomplete, context()).is_err());
    let mut c = fixture(false);
    let bitmap = c
        .import_bitmap(
            include_bytes!("../tests/fixtures/specs/draft/fixtures/UI-019/opaque-asymmetric.png"),
            BitmapImportOptions {
                width_mm: Some(10.),
            },
        )
        .unwrap();
    c.set_planning_keys(&[T::Shape { id: bitmap.id }], 0, 2)
        .unwrap();
    let before = c.document().clone();
    let state = c.vector_state();
    let history = c.can_undo();
    let error = c
        .set_processing_ordering(Order::StableLayerPriority)
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("stable_grouping_requires_vector_outlines")
    );
    assert_eq!(c.document(), &before);
    assert_eq!(c.vector_state(), state);
    assert_eq!(c.can_undo(), history);
    let mut c = fixture(false);
    let before = c.document().clone();
    let mut invalid: serde_json::Value = serde_json::from_slice(RECT).unwrap();
    invalid["shapes"][1]["transform"]["scale_x"] = json!(0.);
    assert!(c.load_json(&serde_json::to_vec(&invalid).unwrap()).is_err());
    assert_eq!(c.document(), &before);
    assert!(!c.can_undo());
}
#[test]
fn attached_stale_order_request_keeps_original_sources_and_policy() {
    let h_owner = lasercraft::session::SessionOwner::new().unwrap();
    let h = h_owner.client();
    h.load_json(RECT, false).unwrap();
    let before = h.editor_snapshot();
    let make = |rev| LiveRequest {
        action: "set_processing_ordering".into(),
        arguments: json!({"ordering":"stable_layer_priority"}),
        expected_document_id: Some(before.2.document_id.clone()),
        expected_revision: Some(rev),
        discard_document_id: None,
    };
    assert_eq!(
        h.request(make(before.2.revision + 1)).code.as_deref(),
        Some("stale_revision")
    );
    assert_eq!(h.editor_snapshot(), before);
    assert!(h.request(make(before.2.revision)).ok);
    let after = h.editor_snapshot();
    assert_eq!(after.1, before.1);
    assert_eq!(after.2.revision, before.2.revision + 1);
    assert!(h.undo());
    assert_eq!(h.document(), before.0);
}
