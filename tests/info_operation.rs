//! Info objects are notes for people: panel labels, arrows, glue-up marks.
//! They show and save like any artwork but must never reach the laser. These
//! tests hold that at the plan and job level, whatever the UI does: a design
//! with Info notes prepares exactly the job it would without them, frames the
//! same rectangle, and a design of only notes has nothing to process.
use lasercraft::{
    Controller,
    framing::{
        FramePlanError, FramePlanInput, FrameRegionMode, WholeDesignFrameInput, prepare_frame_plan,
        prepare_regional_frame_plan, prepare_whole_design_frame_plan,
    },
    job::{
        MaterialCategory, PlanarJobContext, PlanarSetupProfile, PreparedPlanarJob,
        prepare_ordinary_planar_job, prepare_planar_job,
    },
    layers::LayerEdit,
    material_context::VectorOperation,
    model::{Document, Point, Shape},
    output::OutputScope,
    score::PlanarTranslation,
};

fn context() -> PlanarJobContext {
    PlanarJobContext {
        profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
        material_category: MaterialCategory::Wood,
        translation: PlanarTranslation::document_coordinates(),
        manual_distance_mm: Some(26.),
    }
}

/// A cut square: the only thing the laser should ever see.
fn cut_only() -> Document {
    let mut c = Controller::new();
    c.add_rectangle(10., 10., 20., 20.).unwrap();
    let mut document = c.document().clone();
    document.processing_settings[0].active_operation = VectorOperation::Cut;
    document
}

/// The same design with a label box and an arrow marked Info, the arrow on
/// its own layer, both far from the cut and both with Output on.
fn with_notes() -> (Document, Vec<u64>) {
    let mut document = cut_only();
    document.shapes.push(
        serde_json::from_str(
            r#"{"kind":"rectangle","id":2,"x":200.0,"y":200.0,"width":60.0,"height":20.0}"#,
        )
        .unwrap(),
    );
    document.shapes.push(Shape::Line {
        id: 3,
        start: Point { x: 150., y: 250. },
        end_point: Point { x: 120., y: 20. },
        transform: Default::default(),
    });
    document.initialize_vector_bindings();
    for binding in &mut document.processing_settings {
        if binding.shape_id != 1 {
            binding.active_operation = VectorOperation::Info;
        }
        if binding.shape_id == 3 {
            binding.layer = 7;
        }
    }
    document.validate().unwrap();
    assert!(document.output_enabled(OutputScope::PRIMARY, 2));
    (document, vec![2, 3])
}

fn same_job(a: &PreparedPlanarJob, b: &PreparedPlanarJob) {
    assert_eq!(a.gcode, b.gcode);
    assert_eq!(a.motion_line_metadata, b.motion_line_metadata);
    assert_eq!(
        a.processing.total_processing_length_mm,
        b.processing.total_processing_length_mm
    );
    assert_eq!(
        a.processing.total_outline_length_mm,
        b.processing.total_outline_length_mm
    );
    assert_eq!(
        a.processing
            .items
            .iter()
            .map(|i| i.id())
            .collect::<Vec<_>>(),
        b.processing
            .items
            .iter()
            .map(|i| i.id())
            .collect::<Vec<_>>()
    );
}

#[test]
fn info_objects_are_never_output_shapes() {
    let (document, notes) = with_notes();
    let output: Vec<u64> = document
        .output_shapes(OutputScope::PRIMARY)
        .map(Shape::id)
        .collect();
    assert_eq!(output, vec![1]);
    for id in notes {
        assert!(document.is_info(id));
    }
    assert!(!document.is_info(1));
}

#[test]
fn info_objects_never_change_the_job() {
    let (document, _) = with_notes();
    let plain = cut_only();
    same_job(
        &prepare_planar_job(&document, context()).unwrap(),
        &prepare_planar_job(&plain, context()).unwrap(),
    );
    // The ordinary route drives Process, the job preview and the time
    // estimate (which is bound to this job's G-code).
    same_job(
        &prepare_ordinary_planar_job(&document, context()).unwrap(),
        &prepare_ordinary_planar_job(&plain, context()).unwrap(),
    );
}

#[test]
fn info_objects_never_change_the_job_even_with_output_switched_on() {
    let (mut document, notes) = with_notes();
    document.set_output_ids(OutputScope::PRIMARY, &notes, true);
    same_job(
        &prepare_ordinary_planar_job(&document, context()).unwrap(),
        &prepare_ordinary_planar_job(&cut_only(), context()).unwrap(),
    );
}

#[test]
fn a_design_of_only_info_notes_has_nothing_to_process() {
    let (mut document, _) = with_notes();
    document.processing_settings[0].active_operation = VectorOperation::Info;
    assert_eq!(document.output_shapes(OutputScope::PRIMARY).count(), 0);
    assert!(prepare_planar_job(&document, context()).is_err());
    assert!(prepare_ordinary_planar_job(&document, context()).is_err());
}

#[test]
fn a_layer_set_to_info_takes_its_objects_off_the_laser() {
    let (mut document, _) = with_notes();
    // Put the arrow back on Score, then make its whole layer Info.
    document
        .processing_settings
        .iter_mut()
        .find(|b| b.shape_id == 3)
        .unwrap()
        .active_operation = VectorOperation::Score;
    assert!(
        document
            .output_shapes(OutputScope::PRIMARY)
            .any(|s| s.id() == 3)
    );
    document.list_layers();
    LayerEdit {
        layer: 7,
        output: None,
        operation: Some(VectorOperation::Info),
        score: None,
        cut: None,
        fill: None,
        foil: None,
    }
    .apply(&mut document)
    .unwrap();
    assert!(document.is_info(3));
    same_job(
        &prepare_ordinary_planar_job(&document, context()).unwrap(),
        &prepare_ordinary_planar_job(&cut_only(), context()).unwrap(),
    );
}

fn whole() -> WholeDesignFrameInput<'static> {
    WholeDesignFrameInput {
        document_id: "design",
        revision: 1,
        speed_mm_s: 100,
        return_xy_mm: [0., 0.],
        position_observation_sha256: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        position_observed_at_ms: 1,
        connection_epoch: 1,
    }
}

#[test]
fn framing_never_traces_info_notes() {
    let (document, _) = with_notes();
    let plain = cut_only();
    let framed = prepare_whole_design_frame_plan(&document, whole()).unwrap();
    let expected = prepare_whole_design_frame_plan(&plain, whole()).unwrap();
    assert_eq!(framed.bounds(), expected.bounds());
    assert_eq!(framed.selected_ids(), &[1]);
    for mode in [FrameRegionMode::AutoRegions, FrameRegionMode::OneFrame] {
        let regional = prepare_regional_frame_plan(&document, whole(), mode, 10.).unwrap();
        assert_eq!(
            regional.bounds(),
            prepare_regional_frame_plan(&plain, whole(), mode, 10.)
                .unwrap()
                .bounds()
        );
    }
    let selection = |ids: &'static [u64]| FramePlanInput {
        document_id: "design",
        revision: 1,
        selected_ids: ids,
        speed_mm_s: 100,
        return_xy_mm: [0., 0.],
        position_observation_sha256: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        position_observed_at_ms: 1,
        connection_epoch: 1,
    };
    // Framing a selection that includes a note frames only the artwork.
    let mixed = prepare_frame_plan(&document, selection(&[1, 2])).unwrap();
    assert_eq!(mixed.bounds(), expected.bounds());
    // A selection of only notes has nothing to frame.
    assert_eq!(
        prepare_frame_plan(&document, selection(&[2])).err(),
        Some(FramePlanError::InvalidSelection)
    );
}

#[test]
fn a_design_of_only_info_notes_has_nothing_to_frame() {
    let (mut document, _) = with_notes();
    document.processing_settings[0].active_operation = VectorOperation::Info;
    assert!(prepare_whole_design_frame_plan(&document, whole()).is_err());
    assert!(
        prepare_regional_frame_plan(&document, whole(), FrameRegionMode::AutoRegions, 10.).is_err()
    );
}

#[test]
fn svg_paths_marked_info_import_as_info() {
    let mut c = Controller::new();
    let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="100mm" height="100mm" viewBox="0 0 100 100">
        <rect x="10" y="10" width="20" height="20" fill="none" stroke="#ff0000" data-operation="cut"/>
        <path d="M50 50 L80 80" fill="none" stroke="#808080" data-operation="info"/>
    </svg>"##;
    let result = c.import_svg_design(svg).unwrap();
    assert_eq!(result.shape_ids.len(), 2);
    let document = c.document();
    assert!(!document.is_info(result.shape_ids[0]));
    assert!(document.is_info(result.shape_ids[1]));
    assert_eq!(
        document
            .output_shapes(OutputScope::PRIMARY)
            .map(Shape::id)
            .collect::<Vec<_>>(),
        vec![result.shape_ids[0]]
    );
}

#[test]
fn info_survives_a_save_and_reopen() {
    let (document, notes) = with_notes();
    let json = serde_json::to_string(&document).unwrap();
    assert!(json.contains(r#""active_operation":"info""#));
    let reopened: Document = serde_json::from_str(&json).unwrap();
    reopened.validate().unwrap();
    for id in notes {
        assert!(reopened.is_info(id));
    }
}
