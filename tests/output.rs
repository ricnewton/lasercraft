use lasercraft::{
    composition::SelectionTarget as T,
    controller::Controller,
    model::Document,
    output::{OutputScope as S, OutputState},
    processing::{ProcessingError, compile_processing_document},
    score::{PlanarTranslation, compile_score_document},
};
fn leaf(id: u64) -> T {
    T::Shape { id }
}
fn base() -> Controller {
    let mut c = Controller::new();
    c.load_json(br#"{"version":28,"width_mm":300.0,"height_mm":300.0,"shapes":[{"kind":"rectangle","id":1,"x":10.0,"y":20.0,"width":10.0,"height":10.0},{"kind":"rectangle","id":2,"x":100.0,"y":120.0,"width":20.0,"height":30.0}],"processing_settings":[{"shape_id":1,"active_operation":"score","score":{"settings":{"power_percent":1.0,"speed_mm_s":20.0,"passes":1},"origin":{"kind":"custom"}},"fill":{"settings":{"power_percent":1.0,"speed_mm_s":80.0,"passes":1,"laser":"laser_20W","process_head":"LASER","density_lines_per_cm":60,"scan_mode":"zMode","scan_angle_degrees":0.0,"angle_type":"incremental","cross_angle":false,"kerf_enabled":false,"kerf_distance_mm":0.0,"defocus_enabled":false,"defocus_distance_mm":3.0,"ramp_enabled":false,"ramp_length_mm":0.5,"ramp_min_power_percent":1.0,"ramp_outer_edge":false,"fill_type":"regular","offset_fill_direction":"IN_TO_OUT"},"origin":{"kind":"software_default"}},"cut":{"settings":{"power_percent":1.0,"speed_mm_s":16.0,"passes":1},"origin":{"kind":"custom"}}},{"shape_id":2,"active_operation":"score","score":{"settings":{"power_percent":1.0,"speed_mm_s":20.0,"passes":1},"origin":{"kind":"custom"}},"fill":{"settings":{"power_percent":1.0,"speed_mm_s":80.0,"passes":1,"laser":"laser_20W","process_head":"LASER","density_lines_per_cm":60,"scan_mode":"zMode","scan_angle_degrees":0.0,"angle_type":"incremental","cross_angle":false,"kerf_enabled":false,"kerf_distance_mm":0.0,"defocus_enabled":false,"defocus_distance_mm":3.0,"ramp_enabled":false,"ramp_length_mm":0.5,"ramp_min_power_percent":1.0,"ramp_outer_edge":false,"fill_type":"regular","offset_fill_direction":"IN_TO_OUT"},"origin":{"kind":"software_default"}},"cut":{"settings":{"power_percent":1.0,"speed_mm_s":16.0,"passes":1},"origin":{"kind":"custom"}}}],"material_contexts":[],"groups":[],"processing_ordering":"document_order","planning_assignments":[],"output_scopes":[]}"#).unwrap();
    c
}
#[test]
fn aggregate_atomic_history_noop_and_retained_artwork() {
    let mut c = base();
    let original = c.document().clone();
    assert_eq!(
        c.targets_output_state(S::PRIMARY, &[leaf(1), leaf(2)])
            .unwrap()
            .state,
        OutputState::On
    );
    assert!(!c.set_targets_output(S::PRIMARY, &[leaf(1)], true).unwrap());
    assert!(!c.can_undo());
    assert!(c.set_targets_output(S::PRIMARY, &[leaf(2)], false).unwrap());
    let off = c.document().clone();
    assert_eq!(off.shapes, original.shapes);
    assert_eq!(off.processing_settings, original.processing_settings);
    assert_eq!(
        c.targets_output_state(S::PRIMARY, &[leaf(1), leaf(2), leaf(2)])
            .unwrap()
            .state,
        OutputState::Mixed
    );
    assert!(
        c.set_targets_output(S::PRIMARY, &[leaf(1), leaf(999)], false)
            .is_err()
    );
    assert_eq!(c.document(), &off);
    assert!(!c.set_targets_output(S::PRIMARY, &[leaf(2)], false).unwrap());
    assert!(c.undo());
    assert_eq!(c.document(), &original);
    assert!(!c.can_undo());
    assert!(c.redo());
    assert_eq!(c.document(), &off);
    assert!(
        c.set_targets_output(S::PRIMARY, &[leaf(1), leaf(2)], true)
            .unwrap()
    );
    assert!(c.document().output_scopes.is_empty());
    assert!(c.undo());
    assert_eq!(c.document(), &off);
}
#[test]
fn nested_groups_duplicate_delete_and_roundtrip_keep_leaf_eligibility() {
    let mut c = base();
    c.set_targets_output(S::PRIMARY, &[leaf(2)], false).unwrap();
    let inner = c.group_targets(&[leaf(1), leaf(2)]).unwrap().group_id;
    let third = c.add_rectangle(200., 200., 10., 10.).unwrap();
    let outer = c
        .group_targets(&[T::Group { id: inner }, leaf(third)])
        .unwrap()
        .group_id;
    let mixed = c.document().clone();
    assert_eq!(
        c.targets_output_state(S::PRIMARY, &[T::Group { id: outer }])
            .unwrap()
            .state,
        OutputState::Mixed
    );
    c.set_targets_output(S::PRIMARY, &[T::Group { id: outer }], true)
        .unwrap();
    assert!(c.undo());
    assert_eq!(c.document(), &mixed);
    let duplicated = c.duplicate_targets(&[T::Group { id: outer }]).unwrap();
    assert_eq!(duplicated.shape_ids.len(), 3);
    let states: Vec<_> = duplicated
        .shape_ids
        .iter()
        .map(|id| c.document().output_enabled(S::PRIMARY, *id))
        .collect();
    assert_eq!(states, [true, false, true]);
    let duplicate = c.document().clone();
    c.delete_targets(&duplicated.selection_targets).unwrap();
    assert_eq!(c.document().output_scopes[0].disabled_shape_ids, [2]);
    assert!(c.undo());
    assert_eq!(c.document(), &duplicate);
    let bytes = c.document().to_json().unwrap();
    assert_eq!(Document::from_json(&bytes).unwrap(), duplicate);
}
#[test]
fn output_scope_references_are_validated() {
    let d = base().document().clone();
    let wire = serde_json::to_value(&d).unwrap();
    assert_eq!(wire["version"], lasercraft::model::DOCUMENT_VERSION);
    for ids in [
        serde_json::json!([0]),
        serde_json::json!([999]),
        serde_json::json!([1, 1]),
    ] {
        let mut wire = serde_json::to_value(&d).unwrap();
        wire["output_scopes"] = serde_json::json!([{"scope":S::PRIMARY,"disabled_shape_ids":ids}]);
        assert!(Document::from_json(&serde_json::to_vec(&wire).unwrap()).is_err());
    }
    let mut wire = serde_json::to_value(&d).unwrap();
    wire["output_scopes"] = serde_json::json!([{"scope":{"canvas":"primary","target":"connected_device","mode":"laser_plane"},"disabled_shape_ids":[1]}]);
    assert!(Document::from_json(&serde_json::to_vec(&wire).unwrap()).is_err());
}
#[test]
fn processing_and_legacy_score_emit_only_enabled_geometry_and_refuse_all_off() {
    let mut c = base();
    let translation = PlanarTranslation::document_coordinates();
    c.set_targets_output(S::PRIMARY, &[leaf(2)], false).unwrap();
    let doc = c.document();
    let preview = compile_processing_document(doc, translation).unwrap();
    assert_eq!(preview.items.len(), 1);
    assert_eq!(preview.total_outline_length_mm, 40.);
    let score = compile_score_document(doc, translation).unwrap();
    assert_eq!(score.items.len(), 1);
    assert_eq!(score.total_path_length_mm, 40.);
    let mut expected = base();
    expected.delete_targets(&[leaf(2)]).unwrap();
    assert_eq!(
        preview,
        compile_processing_document(expected.document(), translation).unwrap()
    );
    c.set_targets_output(S::PRIMARY, &[leaf(1)], false).unwrap();
    assert!(matches!(
        compile_processing_document(c.document(), translation),
        Err(ProcessingError::EmptyDocument)
    ));
    assert!(compile_score_document(c.document(), translation).is_err());
    assert_eq!(c.document().shapes.len(), 2);
}
#[test]
fn prepared_interleaving_and_disabled_unsupported_raster_share_eligibility() {
    use lasercraft::{
        curves::CurveTransform,
        model::Shape,
        prepared_processing::compile_prepared_document,
        raster::{self, EngraveSettings, RasterAssetRef},
    };
    let mut c = base();
    let mut d = c.document().clone();
    d.shapes.insert(
        1,
        Shape::Bitmap {
            id: 3,
            asset: RasterAssetRef::new(
                raster::decode_png(include_bytes!(
                    "../tests/fixtures/specs/draft/fixtures/UI-019/opaque-asymmetric.png"
                ))
                .unwrap(),
            ),
            transform: CurveTransform {
                skew_x: 0.0,
                skew_y: 0.0,
                scale_x: 0.625,
                scale_y: 0.625,
                translate_x: 147.178,
                translate_y: 147.883,
            },
            engrave: EngraveSettings::default(),
        },
    );
    c.load_project_bytes(&lasercraft::project::encode_project(&d).unwrap())
        .unwrap();
    let t = PlanarTranslation::document_coordinates();
    assert!(compile_processing_document(c.document(), t).is_err());
    c.set_targets_output(S::PRIMARY, &[leaf(1)], false).unwrap();
    let p = compile_prepared_document(c.document(), t).unwrap();
    assert_eq!(p.items.iter().map(|i| i.id()).collect::<Vec<_>>(), [3, 2]);
    c.set_targets_output(S::PRIMARY, &[leaf(3)], false).unwrap();
    let p = compile_prepared_document(c.document(), t).unwrap();
    assert_eq!(p.items.iter().map(|i| i.id()).collect::<Vec<_>>(), [2]);
    assert!(compile_processing_document(c.document(), t).is_ok());
    assert!(compile_score_document(c.document(), t).is_ok());
}

#[test]
fn disabled_leaf_needs_no_planning_key_and_keeps_editable_recipe() {
    use lasercraft::{
        model::ProcessingDocumentOrdering,
        model::{PlanningAssignment, ProcessSettings, ProcessingMode},
    };
    let mut c = base();
    c.set_targets_output(S::PRIMARY, &[leaf(2)], false).unwrap();
    c.set_process_settings(
        2,
        ProcessingMode::Score,
        ProcessSettings {
            power_percent: 37.,
            speed_mm_s: 77.,
            passes: 1,
            cut_options: Default::default(),
        },
    )
    .unwrap();
    assert!(!c.document().output_enabled(S::PRIMARY, 2));
    let mut d = c.document().clone();
    d.processing_ordering = ProcessingDocumentOrdering::StableLayerPriority;
    d.planning_assignments = vec![PlanningAssignment {
        shape_id: 1,
        layer_id: 0,
        priority_id: 0,
    }];
    let p = compile_processing_document(&d, PlanarTranslation::document_coordinates()).unwrap();
    assert_eq!(p.items.len(), 1);
    assert_eq!(d.processing_settings(2).unwrap().score.power_percent, 37.);
    c.load_json(&d.to_json().unwrap()).unwrap();
    c.set_targets_output(S::PRIMARY, &[leaf(2)], true).unwrap();
    assert!(
        compile_processing_document(c.document(), PlanarTranslation::document_coordinates())
            .is_err()
    );
    assert_eq!(
        c.document()
            .processing_settings(2)
            .unwrap()
            .score
            .speed_mm_s,
        77.
    );
}
