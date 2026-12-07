//! Objects may hang off the bed. Only the part on the bed is processed:
//! outlines are cut at the bed edge, Fill and Engrave rows off the bed are left
//! out, and framing traces only the part on the bed.
use lasercraft::{
    Controller,
    composition::SelectionTarget,
    curves::CurveTransform,
    job::{
        MaterialCategory, PlanarJobContext, PlanarJobError, PlanarSetupProfile,
        prepare_ordinary_planar_job, prepare_planar_job,
    },
    material_context::VectorOperation,
    model::{Document, Shape},
    prepared_processing::PreparedItem,
    processing::compile_processing_document,
    raster::{self, EngraveSettings, RasterAssetRef},
    score::PlanarTranslation,
};

fn context(distance: Option<f64>) -> PlanarJobContext {
    PlanarJobContext {
        profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
        material_category: MaterialCategory::Wood,
        translation: PlanarTranslation::document_coordinates(),
        manual_distance_mm: distance,
    }
}

/// Every X and Y the job sends the head to.
fn destinations(gcode: &str) -> Vec<(char, f64)> {
    let mut out = Vec::new();
    for line in gcode
        .lines()
        .filter(|l| l.starts_with("G0") || l.starts_with("G1"))
    {
        let bytes: Vec<char> = line.chars().collect();
        for (i, &c) in bytes.iter().enumerate() {
            if c == 'X' || c == 'Y' {
                let number: String = bytes[i + 1..]
                    .iter()
                    .take_while(|c| c.is_ascii_digit() || **c == '.' || **c == '-')
                    .collect();
                out.push((c, number.parse().unwrap()));
            }
        }
    }
    out
}

fn assert_on_bed(gcode: &str) {
    for (axis, value) in destinations(gcode) {
        assert!(
            (0.0..=300.0).contains(&value),
            "{axis}{value} is off the bed"
        );
    }
}

#[test]
fn dragging_a_rectangle_partly_off_the_bed_is_allowed_and_clipped() {
    let mut c = Controller::new();
    let id = c.add_rectangle(250., 10., 40., 20.).unwrap();
    // Drag it 30 mm right: 20 mm now hang past the right edge.
    c.translate_target(SelectionTarget::Shape { id }, 30., 0.)
        .unwrap();
    assert_eq!(c.document().shapes[0].bounds(), (280., 10., 40., 20.));
    for job in [
        prepare_planar_job(c.document(), context(None)).unwrap(),
        prepare_ordinary_planar_job(c.document(), context(None)).unwrap(),
    ] {
        assert_on_bed(&job.gcode);
        // Reported lengths describe the clipped cut.
        assert_eq!(job.processing.total_processing_length_mm, 60.);
        // The cut runs along the bed edge's two crossings and the left side.
        let xs: Vec<f64> = destinations(&job.gcode)
            .into_iter()
            .filter(|(a, _)| *a == 'X')
            .map(|(_, v)| v)
            .collect();
        assert!(xs.contains(&300.) && xs.contains(&280.));
    }
    // The editor preview shows the same clipped outline.
    let preview =
        compile_processing_document(c.document(), PlanarTranslation::document_coordinates())
            .unwrap();
    let outline = &preview.items[0].contours.as_ref().unwrap()[0];
    assert!(outline.emitted_points.iter().all(|p| p.x <= 300.));
    assert_eq!(preview.total_outline_length_mm, 20. + 20. + 20.);
}

#[test]
fn every_shape_kind_may_hang_off_the_bed() {
    let mut c = Controller::new();
    c.add_ellipse(-20., 100., 60., 40.).unwrap();
    c.add_path(vec![
        lasercraft::model::Point { x: 150., y: 280. },
        lasercraft::model::Point { x: 170., y: 330. },
        lasercraft::model::Point { x: 190., y: 280. },
    ])
    .unwrap();
    let rect = c.add_rectangle(100., 100., 10., 10.).unwrap();
    c.set_bounds(rect, 100., -5., 10., 10.).unwrap();
    assert_eq!(c.document().shapes.len(), 3);
    for job in [
        prepare_planar_job(c.document(), context(None)).unwrap(),
        prepare_ordinary_planar_job(c.document(), context(None)).unwrap(),
    ] {
        assert_on_bed(&job.gcode);
    }
}

#[test]
fn objects_must_still_touch_the_bed() {
    let mut c = Controller::new();
    let id = c.add_rectangle(250., 10., 40., 20.).unwrap();
    let error = c
        .translate_target(SelectionTarget::Shape { id }, 100., 0.)
        .unwrap_err();
    assert!(error.to_string().contains("must overlap"), "{error}");
    // Nor stray further than one bed size away while touching it.
    assert!(c.set_bounds(id, -10., 10., 700., 20.).is_err());
    assert_eq!(c.document().shapes[0].bounds(), (250., 10., 40., 20.));
}

#[test]
fn fill_rows_off_the_bed_are_left_out() {
    let mut c = Controller::new();
    let id = c.add_rectangle(100., 280., 40., 40.).unwrap();
    c.set_vector_operation(id, VectorOperation::Fill, c.vector_state().selection_epoch)
        .unwrap();
    let job = prepare_planar_job(c.document(), context(Some(10.))).unwrap();
    assert_on_bed(&job.gcode);
    let PreparedItem::Fill(fill) = &job.processing.items[0] else {
        panic!("fill item");
    };
    assert!(fill.moves.iter().all(|m| m.destination_mm.y <= 300.));
    assert!(fill.moves.iter().any(|m| m.destination_mm.y > 299.));
    // About half the rows remain.
    let rows: std::collections::BTreeSet<u32> = fill.moves.iter().map(|m| m.row_index).collect();
    let height = fill.pixel_height as usize;
    assert!(
        rows.len().abs_diff(height / 2) <= 1,
        "{} of {height}",
        rows.len()
    );
    assert_eq!(
        fill.moves[0].phase,
        lasercraft::vector_fill::FillPhase::Approach
    );
    // Off a side edge, the run-up beside each row would leave the bed.
    c.set_bounds(id, 280., 100., 40., 40.).unwrap();
    assert!(matches!(
        prepare_planar_job(c.document(), context(Some(10.))),
        Err(PlanarJobError::OutsideBed { scan: true, .. })
    ));
    // Scanned at 90°, the columns off that edge are left out instead, and the
    // run-up stays on the bed.
    let mut settings = c.document().processing_settings[0].fill.settings.clone();
    settings.scan_angle_degrees = 90.;
    c.set_fill_settings(id, settings, c.vector_state().selection_epoch)
        .unwrap();
    let job = prepare_planar_job(c.document(), context(Some(10.))).unwrap();
    assert_on_bed(&job.gcode);
}

#[test]
fn engrave_rows_off_the_bed_are_left_out() {
    let image = |y: f64| {
        let mut d = Document::default();
        d.shapes.push(Shape::Bitmap {
            id: 1,
            asset: RasterAssetRef::new(
                raster::decode_png(include_bytes!(
                    "../tests/fixtures/specs/draft/fixtures/UI-019/opaque-asymmetric.png"
                ))
                .unwrap(),
            ),
            transform: CurveTransform {
                skew_x: 0.0,
                skew_y: 0.0,
                scale_x: 10.0 / 16.0,
                scale_y: 7.5 / 12.0,
                translate_x: 147.178,
                translate_y: y,
            },
            engrave: EngraveSettings::default(),
        });
        d
    };
    let whole = prepare_planar_job(&image(150.), context(None)).unwrap();
    let clipped = prepare_planar_job(&image(296.), context(None)).unwrap();
    assert_on_bed(&clipped.gcode);
    let rows = |job: &lasercraft::job::PreparedPlanarJob| match &job.processing.items[0] {
        PreparedItem::Raster(r) => r.processing_length_mm,
        _ => panic!("raster item"),
    };
    assert!(rows(&clipped) > 0. && rows(&clipped) < rows(&whole));
}

#[test]
fn framing_traces_only_the_part_on_a_smaller_page() {
    use lasercraft::framing::{WholeDesignFrameInput, prepare_whole_design_frame_plan};
    let mut c = Controller::new();
    c.add_rectangle(10., 150., 20., 20.).unwrap();
    let mut document = c.document().clone();
    document.height_mm = 200.;
    if let Shape::Rectangle { y, height, .. } = &mut document.shapes[0] {
        (*y, *height) = (180., 40.);
    }
    document.validate().unwrap();
    let plan = prepare_whole_design_frame_plan(
        &document,
        WholeDesignFrameInput {
            document_id: "design",
            revision: 1,
            speed_mm_s: 100,
            return_xy_mm: [0., 0.],
            position_observation_sha256: &"a".repeat(64),
            position_observed_at_ms: 1,
            connection_epoch: 1,
        },
    )
    .unwrap();
    assert_eq!((plan.bounds().min_y, plan.bounds().max_y), (180., 200.));
}

#[test]
fn framing_ignores_artwork_whose_outline_misses_the_bed() {
    use lasercraft::framing::{WholeDesignFrameInput, prepare_whole_design_frame_plan};
    use lasercraft::model::Point;
    let mut c = Controller::new();
    c.add_rectangle(50., 50., 10., 10.).unwrap();
    let mut document = c.document().clone();
    // Its bounding box covers the bed's corner, but the line itself never
    // touches the bed: processing burns none of it. Its end is relative.
    document.shapes.push(Shape::Line {
        id: 2,
        start: Point { x: -10., y: 2. },
        end_point: Point { x: 12., y: -12. },
        transform: Default::default(),
    });
    document.initialize_vector_bindings();
    document.validate_for_processing().unwrap();
    let sha = "a".repeat(64);
    let input = || WholeDesignFrameInput {
        document_id: "design",
        revision: 1,
        speed_mm_s: 100,
        return_xy_mm: [0., 0.],
        position_observation_sha256: &sha,
        position_observed_at_ms: 1,
        connection_epoch: 1,
    };
    let plan = prepare_whole_design_frame_plan(&document, input()).unwrap();
    let b = plan.bounds();
    assert_eq!((b.min_x, b.min_y, b.max_x, b.max_y), (50., 50., 60., 60.));
    document.shapes.remove(0);
    document.initialize_vector_bindings();
    assert!(prepare_whole_design_frame_plan(&document, input()).is_err());
}

#[test]
fn cut_options_are_never_dropped_from_an_outline_the_bed_edge_opens() {
    use lasercraft::model::{CutOptions, ProcessingMode};
    let mut c = Controller::new();
    let id = c.add_rectangle(10., 10., 40., 20.).unwrap();
    c.set_processing_mode(id, ProcessingMode::Cut).unwrap();
    let mut settings = c.document().processing_settings(id).unwrap().cut;
    settings.cut_options = CutOptions {
        tabs_enabled: true,
        ..CutOptions::OFF
    };
    c.set_process_settings(id, ProcessingMode::Cut, settings)
        .unwrap();
    let tabs = |gcode: &str| gcode.matches("breakPointStart").count();
    let on_bed = prepare_ordinary_planar_job(c.document(), context(None)).unwrap();
    assert!(tabs(&on_bed.gcode) > 0, "{}", on_bed.gcode);
    // Its left edge moves 2 mm off the bed: the outline would be cut open
    // and lose its tabs, so preparation is refused instead.
    c.set_bounds(id, -2., 10., 40., 20.).unwrap();
    for error in [
        prepare_planar_job(c.document(), context(None)).unwrap_err(),
        prepare_ordinary_planar_job(c.document(), context(None)).unwrap_err(),
    ] {
        assert!(error.to_string().contains("hangs off the bed"), "{error}");
    }
}
