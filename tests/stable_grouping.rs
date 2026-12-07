use lasercraft::{
    Controller,
    automation::run_action,
    composition::SelectionTarget,
    job::{MaterialCategory, PlanarJobContext, PlanarSetupProfile},
    model::ProcessingDocumentOrdering as Order,
    model::{Document, PlanningAssignment, Point, Shape},
    processing::compile_processing_document,
    score::PlanarTranslation,
    session::LiveRequest,
};
use serde_json::json;
use sha2::{Digest, Sha256};

// Literal wire input, independent source/settings/encounter order.
const FIXTURE: &[u8] = br#"{"version":28,"width_mm":300.0,"height_mm":300.0,"shapes":[{"kind":"path","id":9,"points":[{"x":90.0,"y":10.0},{"x":91.0,"y":10.0}]},{"kind":"path","id":2,"points":[{"x":20.0,"y":20.0},{"x":22.0,"y":20.0}]},{"kind":"path","id":7,"points":[{"x":70.0,"y":30.0},{"x":73.0,"y":30.0}]},{"kind":"path","id":4,"points":[{"x":40.0,"y":40.0},{"x":44.0,"y":40.0}]}],"processing_settings":[{"shape_id":9,"active_operation":"score","score":{"settings":{"power_percent":1.0,"speed_mm_s":10.0,"passes":1},"origin":{"kind":"custom"}},"fill":{"settings":{"power_percent":1.0,"speed_mm_s":80.0,"passes":1,"laser":"laser_20W","process_head":"LASER","density_lines_per_cm":60,"scan_mode":"zMode","scan_angle_degrees":0.0,"angle_type":"incremental","cross_angle":false,"kerf_enabled":false,"kerf_distance_mm":0.0,"defocus_enabled":false,"defocus_distance_mm":3.0,"ramp_enabled":false,"ramp_length_mm":0.5,"ramp_min_power_percent":1.0,"ramp_outer_edge":false,"fill_type":"regular","offset_fill_direction":"IN_TO_OUT"},"origin":{"kind":"software_default"}},"cut":{"settings":{"power_percent":1.0,"speed_mm_s":16.0,"passes":1},"origin":{"kind":"custom"}}},{"shape_id":2,"active_operation":"cut","score":{"settings":{"power_percent":1.0,"speed_mm_s":20.0,"passes":1},"origin":{"kind":"custom"}},"fill":{"settings":{"power_percent":1.0,"speed_mm_s":80.0,"passes":1,"laser":"laser_20W","process_head":"LASER","density_lines_per_cm":60,"scan_mode":"zMode","scan_angle_degrees":0.0,"angle_type":"incremental","cross_angle":false,"kerf_enabled":false,"kerf_distance_mm":0.0,"defocus_enabled":false,"defocus_distance_mm":3.0,"ramp_enabled":false,"ramp_length_mm":0.5,"ramp_min_power_percent":1.0,"ramp_outer_edge":false,"fill_type":"regular","offset_fill_direction":"IN_TO_OUT"},"origin":{"kind":"software_default"}},"cut":{"settings":{"power_percent":2.0,"speed_mm_s":20.0,"passes":2},"origin":{"kind":"custom"}}},{"shape_id":7,"active_operation":"score","score":{"settings":{"power_percent":3.0,"speed_mm_s":30.0,"passes":1},"origin":{"kind":"custom"}},"fill":{"settings":{"power_percent":1.0,"speed_mm_s":80.0,"passes":1,"laser":"laser_20W","process_head":"LASER","density_lines_per_cm":60,"scan_mode":"zMode","scan_angle_degrees":0.0,"angle_type":"incremental","cross_angle":false,"kerf_enabled":false,"kerf_distance_mm":0.0,"defocus_enabled":false,"defocus_distance_mm":3.0,"ramp_enabled":false,"ramp_length_mm":0.5,"ramp_min_power_percent":1.0,"ramp_outer_edge":false,"fill_type":"regular","offset_fill_direction":"IN_TO_OUT"},"origin":{"kind":"software_default"}},"cut":{"settings":{"power_percent":1.0,"speed_mm_s":16.0,"passes":1},"origin":{"kind":"custom"}}},{"shape_id":4,"active_operation":"cut","score":{"settings":{"power_percent":1.0,"speed_mm_s":20.0,"passes":1},"origin":{"kind":"custom"}},"fill":{"settings":{"power_percent":1.0,"speed_mm_s":80.0,"passes":1,"laser":"laser_20W","process_head":"LASER","density_lines_per_cm":60,"scan_mode":"zMode","scan_angle_degrees":0.0,"angle_type":"incremental","cross_angle":false,"kerf_enabled":false,"kerf_distance_mm":0.0,"defocus_enabled":false,"defocus_distance_mm":3.0,"ramp_enabled":false,"ramp_length_mm":0.5,"ramp_min_power_percent":1.0,"ramp_outer_edge":false,"fill_type":"regular","offset_fill_direction":"IN_TO_OUT"},"origin":{"kind":"software_default"}},"cut":{"settings":{"power_percent":4.0,"speed_mm_s":40.0,"passes":2},"origin":{"kind":"custom"}}}],"material_contexts":[],"groups":[],"processing_ordering":"document_order","planning_assignments":[],"output_scopes":[]}"#;
fn context() -> PlanarJobContext {
    PlanarJobContext {
        profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
        material_category: MaterialCategory::Wood,
        translation: PlanarTranslation::document_coordinates(),
        manual_distance_mm: None,
    }
}
fn fixture() -> Controller {
    let mut c = Controller::new();
    c.load_json(FIXTURE).unwrap();
    c
}
fn assign(c: &mut Controller) {
    for (id, layer, priority) in [(4, -2, 3), (9, 0, 0), (7, -2, -1), (2, -2, 3)] {
        c.set_planning_keys(&[SelectionTarget::Shape { id }], layer, priority)
            .unwrap();
    }
}
#[test]
fn stable_keys_preserve_source_bodies_passes_and_default_program() {
    let mut c = fixture();
    let original = c.prepare_job(context()).unwrap();
    let bodies: Vec<_> = original
        .processing
        .items
        .iter()
        .map(|i| (i.id(), i.clone()))
        .collect();
    assert_eq!(
        original
            .processing
            .items
            .iter()
            .map(|i| i.id())
            .collect::<Vec<_>>(),
        [9, 2, 7, 4]
    );
    assert_eq!(original.processing.total_outline_length_mm, 10.0);
    assert_eq!(original.processing.total_processing_length_mm, 16.0);
    let expected = [
        (9, "G0 X90.000 Y10.000\nG1 X91.000 Y10.000 S10 F600\n"),
        (
            2,
            "G0 X20.000 Y20.000\nG1 X22.000 Y20.000 S20 F1200\nG0 X20.000 Y20.000\nG1 X22.000 Y20.000\n",
        ),
        (7, "G0 X70.000 Y30.000\nG1 X73.000 Y30.000 S30 F1800\n"),
        (
            4,
            "G0 X40.000 Y40.000\nG1 X44.000 Y40.000 S40 F2400\nG0 X40.000 Y40.000\nG1 X44.000 Y40.000\n",
        ),
    ];
    for (id, body) in expected {
        assert_eq!(
            bodies
                .iter()
                .find(|(i, _)| *i == id)
                .unwrap()
                .1
                .as_vector()
                .unwrap()
                .motion_body,
            body
        );
    }
    assign(&mut c);
    assert_eq!(c.prepare_job(context()).unwrap().gcode, original.gcode);
    c.set_processing_ordering(Order::StableLayerPriority)
        .unwrap();
    let grouped = c.prepare_job(context()).unwrap();
    assert_eq!(grouped.processing.ordering, Order::StableLayerPriority);
    assert_eq!(
        grouped
            .processing
            .items
            .iter()
            .map(|i| i.id())
            .collect::<Vec<_>>(),
        [7, 2, 4, 9]
    );
    for item in &grouped.processing.items {
        assert_eq!(
            item,
            &bodies.iter().find(|(id, _)| *id == item.id()).unwrap().1
        );
    }
    assert_eq!(grouped.processing.total_processing_length_mm, 16.0);
    assert!(!grouped.device_acceptance_verified);
    let preview =
        compile_processing_document(c.document(), PlanarTranslation::document_coordinates())
            .unwrap();
    assert_eq!(
        preview
            .items
            .iter()
            .map(|i| i.source.id())
            .collect::<Vec<_>>(),
        [7, 2, 4, 9]
    );
    let result = run_action(&mut c, "prepare_job", json!({"context":context()})).unwrap();
    assert_eq!(result["summary"]["ordering"], "stable_layer_priority");
    assert_eq!(result["summary"]["ordered_object_ids"], json!([7, 2, 4, 9]));
    assert_eq!(result["summary"]["object_pass_count"], 6);
    assert_eq!(
        result["summary"]["gcode_sha256"],
        format!("{:x}", Sha256::digest(grouped.gcode.as_bytes()))
    );
    let mut reversed = c.document().clone();
    reversed.shapes.reverse();
    let reversed = lasercraft::job::prepare_planar_job(&reversed, context()).unwrap();
    assert_eq!(
        reversed
            .processing
            .items
            .iter()
            .map(|i| i.id())
            .collect::<Vec<_>>(),
        [7, 4, 2, 9]
    );
    c.set_processing_ordering(Order::DocumentOrder).unwrap();
    assert_eq!(c.prepare_job(context()).unwrap().gcode, original.gcode);
}
#[test]
fn strict_planning_schema_round_trips_and_rejects_malformed_keys() {
    let loaded = Document::from_json(FIXTURE).unwrap();
    assert_eq!(loaded.version, lasercraft::model::DOCUMENT_VERSION);
    assert_eq!(loaded.processing_ordering, Order::DocumentOrder);
    assert!(loaded.planning_assignments.is_empty());
    let saved = loaded.to_json().unwrap();
    assert_eq!(Document::from_json(&saved).unwrap(), loaded);
    let valid = json!({"shape_id":9,"layer_id":i32::MIN,"priority_id":i32::MAX});
    let mut endpoint = serde_json::to_value(&loaded).unwrap();
    endpoint["planning_assignments"] = json!([valid.clone()]);
    assert_eq!(
        Document::from_json(&serde_json::to_vec(&endpoint).unwrap())
            .unwrap()
            .planning_assignments[0],
        PlanningAssignment {
            shape_id: 9,
            layer_id: i32::MIN,
            priority_id: i32::MAX
        }
    );
    for field in ["planning_assignments", "processing_ordering"] {
        let mut missing = serde_json::to_value(&loaded).unwrap();
        missing.as_object_mut().unwrap().remove(field);
        assert!(Document::from_json(&serde_json::to_vec(&missing).unwrap()).is_err());
    }

    for bad in [
        json!(null),
        json!({"shape_id":9,"layer_id":0}),
        json!({"shape_id":9,"layer_id":1.5,"priority_id":0}),
        json!({"shape_id":9,"layer_id":2147483648i64,"priority_id":0}),
        json!({"shape_id":9,"layer_id":0,"priority_id":null}),
        json!({"shape_id":9,"layer_id":0,"priority_id":0,"other":0}),
        json!({"shape_id":999,"layer_id":0,"priority_id":0}),
    ] {
        let mut value = serde_json::to_value(&loaded).unwrap();
        value["planning_assignments"] = json!([bad]);
        assert!(Document::from_json(&serde_json::to_vec(&value).unwrap()).is_err());
    }
    let mut value = serde_json::to_value(&loaded).unwrap();
    value["planning_assignments"] = json!([valid.clone(), valid]);
    assert!(Document::from_json(&serde_json::to_vec(&value).unwrap()).is_err());
    let duplicate=String::from_utf8(saved).unwrap().replace("\"planning_assignments\":[]", "\"planning_assignments\": [{\"shape_id\":9,\"layer_id\":0,\"layer_id\":1,\"priority_id\":0}]");
    assert!(Document::from_json(duplicate.as_bytes()).is_err());
}
#[test]
fn metadata_edits_are_atomic_undoable_and_copy_delete_keys() {
    let mut c = fixture();
    let before = c.json().unwrap();
    assert!(
        c.set_processing_ordering(Order::StableLayerPriority)
            .is_err()
    );
    assert!(
        c.set_planning_keys(&[SelectionTarget::Shape { id: 999 }], 0, 0)
            .is_err()
    );
    assert_eq!(c.json().unwrap(), before);
    assert!(!c.can_undo());
    let group = c
        .group_targets(&[
            SelectionTarget::Shape { id: 9 },
            SelectionTarget::Shape { id: 2 },
        ])
        .unwrap()
        .group_id;
    let grouped = c.json().unwrap();
    c.set_planning_keys(&[SelectionTarget::Group { id: group }], i32::MIN, i32::MAX)
        .unwrap();
    let edited = c.document().clone();
    assert_eq!(edited.planning_assignments.len(), 2);
    assert!(
        !c.set_planning_keys(&[SelectionTarget::Group { id: group }], i32::MIN, i32::MAX)
            .unwrap()
    );
    assert!(c.undo());
    assert_eq!(c.json().unwrap(), grouped);
    assert!(c.redo());
    assert_eq!(c.document(), &edited);
    let cloned = c
        .duplicate_targets(&[
            SelectionTarget::Shape { id: 9 },
            SelectionTarget::Shape { id: 7 },
        ])
        .unwrap();
    assert!(
        c.document()
            .planning_assignments
            .iter()
            .any(|a| a.shape_id == cloned.shape_ids[0] && a.layer_id == i32::MIN)
    );
    assert!(
        !c.document()
            .planning_assignments
            .iter()
            .any(|a| a.shape_id == cloned.shape_ids[1])
    );
    c.delete(cloned.shape_ids[0]).unwrap();
    assert!(
        !c.document()
            .planning_assignments
            .iter()
            .any(|a| a.shape_id == cloned.shape_ids[0])
    );
    let saved = c.json().unwrap();
    let mut reopened = Controller::new();
    reopened.load_json(&saved).unwrap();
    assert_eq!(reopened.document(), c.document());
}
#[test]
fn incomplete_or_unsupported_opt_in_refuses_without_changing_default_admission() {
    let mut c = fixture();
    assign(&mut c);
    c.set_processing_ordering(Order::StableLayerPriority)
        .unwrap();
    let mut incomplete = c.document().clone();
    incomplete.planning_assignments.pop();
    assert!(lasercraft::job::prepare_planar_job(&incomplete, context()).is_err());
    assert_eq!(
        Document::from_json(&incomplete.to_json().unwrap()).unwrap(),
        incomplete
    );
    c.add_rectangle(100.0, 100.0, 10.0, 10.0).unwrap();
    assert!(c.prepare_job(context()).is_err());
    c.set_processing_ordering(Order::DocumentOrder).unwrap();
    assert!(c.prepare_job(context()).is_ok());
    // Retained curves keep their default source body when explicit grouping is enabled.
    let mut curve = fixture().document().clone();
    curve.shapes[0] = Shape::CurvePath {
        id: 9,
        geometry: lasercraft::curves::CurveGeometry {
            start: Point { x: 90.0, y: 10.0 },
            segments: vec![lasercraft::curves::CurveSegment::Quadratic {
                control: Point { x: 90.5, y: 11.0 },
                to: Point { x: 91.0, y: 10.0 },
            }],
        },
        transform: lasercraft::curves::CurveTransform::default(),
    };
    assert!(lasercraft::job::prepare_planar_job(&curve, context()).is_ok());
    curve.processing_ordering = Order::StableLayerPriority;
    curve.planning_assignments = curve
        .shapes
        .iter()
        .map(|s| PlanningAssignment {
            shape_id: s.id(),
            layer_id: 0,
            priority_id: 0,
        })
        .collect();
    let grouped = lasercraft::job::prepare_planar_job(&curve, context()).unwrap();
    assert_eq!(
        grouped
            .processing
            .items
            .iter()
            .map(|item| item.id())
            .collect::<Vec<_>>(),
        [9, 2, 7, 4]
    );
}
#[test]
fn session_guard_and_integer_action_validation_are_atomic() {
    let h_owner = lasercraft::session::SessionOwner::new().unwrap();
    let h = h_owner.client();
    let id = h.add_rectangle(10.0, 10.0, 10.0, 10.0).unwrap();
    let before = h.editor_snapshot();
    let request = |args, revision| LiveRequest {
        action: "set_planning_keys".into(),
        arguments: args,
        expected_document_id: Some(before.2.document_id.clone()),
        expected_revision: Some(revision),
        discard_document_id: None,
    };
    let args = json!({"targets":[{"kind":"shape","id":id}],"layer_id":-1,"priority_id":0});
    assert!(!h.request(request(args.clone(), before.2.revision + 1)).ok);
    assert_eq!(h.editor_snapshot(), before);
    let mut bad = args.clone();
    bad["layer_id"] = json!(1.5);
    assert!(!h.request(request(bad, before.2.revision)).ok);
    assert_eq!(h.editor_snapshot(), before);
    assert!(h.request(request(args, before.2.revision)).ok);
    assert_eq!(h.metadata().revision, before.2.revision + 1);
    assert!(h.undo());
    assert_eq!(h.document(), before.0);
}

#[test]
fn original_cli_golden_keeps_default_bytes() {
    let mut c = Controller::new();
    c.load_json(include_bytes!(
        "../tests/fixtures/documents/stable-grouping-baseline.json"
    ))
    .unwrap();
    let context: PlanarJobContext = serde_json::from_str(include_str!(
        "../tests/fixtures/evidence/studio-discovery/stable-grouping-baseline-20261011/context.json"
    ))
    .unwrap();
    let job = c.prepare_job(context).unwrap();
    assert_eq!(
        job.gcode,
        include_str!(
            "../tests/fixtures/evidence/studio-discovery/stable-grouping-baseline-20261011/default.gcode"
        )
    );
    assert_eq!(
        format!("{:x}", Sha256::digest(job.gcode.as_bytes())),
        "5cf4bf50a0ec27ed086839089124bb075f13964a8974834d6716c5a9d1e17859"
    );
    assign(&mut c);
    c.set_processing_ordering(Order::StableLayerPriority)
        .unwrap();
    c.set_processing_ordering(Order::DocumentOrder).unwrap();
    assert_eq!(c.prepare_job(context).unwrap().gcode, job.gcode);
}

#[test]
fn pending_edits_and_selection_epoch_refuse_planning_changes() {
    let mut c = fixture();
    assign(&mut c);
    c.vector_begin().unwrap();
    let before = c.json().unwrap();
    let vector = c.vector_state();
    assert!(
        c.set_planning_keys(&[SelectionTarget::Shape { id: 9 }], 3, 4)
            .is_err()
    );
    assert!(
        c.set_processing_ordering(Order::StableLayerPriority)
            .is_err()
    );
    assert_eq!(c.json().unwrap(), before);
    assert_eq!(c.vector_state(), vector);
    let h_owner = lasercraft::session::SessionOwner::new().unwrap();
    let h = h_owner.client();
    let id = h.add_rectangle(10.0, 10.0, 10.0, 10.0).unwrap();
    let before = h.editor_snapshot();
    let make = |action: &str, args| LiveRequest {
        action: action.into(),
        arguments: args,
        expected_document_id: Some(before.2.document_id.clone()),
        expected_revision: Some(before.2.revision),
        discard_document_id: None,
    };
    let args = json!({"targets":[{"kind":"shape","id":id}],"layer_id":0,"priority_id":0});
    h.set_text_edit_pending(
        true,
        &before.2.document_id,
        before.2.revision,
        before.1.selection_epoch,
    )
    .unwrap();
    assert_eq!(
        h.request(make("set_planning_keys", args.clone()))
            .code
            .as_deref(),
        Some("unfinished_text")
    );
    assert_eq!(
        h.request(make(
            "set_processing_ordering",
            json!({"ordering":"document_order"})
        ))
        .code
        .as_deref(),
        Some("unfinished_text")
    );
    h.set_text_edit_pending(
        false,
        &before.2.document_id,
        before.2.revision,
        before.1.selection_epoch,
    )
    .unwrap();
    let mut guarded = args;
    guarded["expected_selection_epoch"] = json!(before.1.selection_epoch + 1);
    assert!(!h.request(make("set_planning_keys", guarded)).ok);
    assert_eq!(h.editor_snapshot(), before);
}

#[test]
fn shared_candidate_and_archive_bind_the_exact_grouped_program_and_revision() {
    let mut c = fixture();
    assign(&mut c);
    c.set_processing_ordering(Order::StableLayerPriority)
        .unwrap();
    let mut context = context();
    context.manual_distance_mm = Some(10.0);
    let job = c.prepare_job(context).unwrap();
    let archive =
        lasercraft::job_archive::build_single_laser_archive(job.gcode.as_bytes()).unwrap();
    let h_owner = lasercraft::session::SessionOwner::new().unwrap();
    let h = h_owner.client();
    h.load_json(&c.json().unwrap(), false).unwrap();
    let before = h.editor_snapshot();
    let candidate = h
        .prepare_upload(&before.2.document_id, before.2.revision, context)
        .unwrap();
    assert_eq!(
        candidate.gcode_sha256,
        format!("{:x}", Sha256::digest(job.gcode.as_bytes()))
    );
    assert_eq!(
        candidate.archive_sha256,
        format!("{:x}", Sha256::digest(&archive.zip_bytes))
    );
    assert_eq!(candidate.revision, before.2.revision);
    let request = |args| LiveRequest {
        action: "set_planning_keys".into(),
        arguments: args,
        expected_document_id: Some(before.2.document_id.clone()),
        expected_revision: Some(before.2.revision),
        discard_document_id: None,
    };
    assert!(
        !h.request(request(
            json!({"targets":[{"kind":"shape","id":999}],"layer_id":0,"priority_id":0})
        ))
        .ok
    );
    assert_eq!(h.editor_snapshot(), before);
    assert_eq!(h.job().upload_review().1.unwrap(), candidate);
    assert!(
        h.request(request(
            json!({"targets":[{"kind":"shape","id":9}],"layer_id":-3,"priority_id":0})
        ))
        .ok
    );
    assert!(
        h.prepare_upload(&before.2.document_id, before.2.revision, context)
            .is_err()
    );
    // Reject stale source before any device lane, even with an old exact candidate ID.
    let error = h
        .begin_upload(
            &candidate.candidate_id,
            &before.2.document_id,
            before.2.revision,
            0,
            lasercraft::transport::upload_session::CompletionPolicy::Configure,
        )
        .unwrap_err();
    assert_eq!(error.code, "stale_revision");
    assert!(h.upload_status().is_none());
}
