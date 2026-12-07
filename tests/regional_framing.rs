use lasercraft::{
    curves::{CurveGeometry, CurveSegment, CurveTransform},
    frame_attempt::PreparedFrameCandidate,
    frame_job::prepare_frame_job,
    framing::{
        FrameBounds, FramePlanError, FrameRegionMode as Mode, MAX_FRAME_REGIONS,
        WholeDesignFrameInput, prepare_regional_frame_plan, prepare_whole_design_frame_plan,
    },
    model::{Document, GroupMember, Point, Shape, ShapeGroup},
    output::{OutputScope, OutputScopeState},
};
fn input() -> WholeDesignFrameInput<'static> {
    WholeDesignFrameInput {
        document_id: "regional",
        revision: 4,
        speed_mm_s: 100,
        return_xy_mm: [5., 6.],
        position_observation_sha256: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        position_observed_at_ms: 1000,
        connection_epoch: 7,
    }
}
fn rect(id: u64, x: f64, y: f64, w: f64, h: f64) -> Shape {
    Shape::Rectangle {
        id,
        x,
        y,
        width: w,
        height: h,
        reflection: Default::default(),
        corners: Default::default(),
        transform: Default::default(),
    }
}
fn doc(shapes: Vec<Shape>) -> Document {
    Document {
        shapes,
        ..Default::default()
    }
    .with_vector_bindings()
}
fn bounds(x: f64, y: f64, w: f64, h: f64) -> FrameBounds {
    FrameBounds {
        min_x: x,
        min_y: y,
        max_x: x + w,
        max_y: y + h,
    }
}
fn plan(d: &Document, gap: f64) -> lasercraft::framing::PreparedFramePlan {
    prepare_regional_frame_plan(d, input(), Mode::AutoRegions, gap).unwrap()
}
#[test]
fn separated_four_leaf_layout_groups_by_geometry_and_contains_inner_hole() {
    let mut d = doc(vec![
        rect(1, 10., 10., 126., 30.),
        rect(2, 10., 232., 30., 35.),
        rect(3, 15., 240., 5., 5.),
        rect(4, 50., 232., 30., 35.),
    ]);
    d.groups = vec![ShapeGroup {
        id: 20,
        members: vec![GroupMember::Shape { id: 1 }, GroupMember::Shape { id: 4 }],
    }];
    let original = d.clone();
    let p = plan(&d, 10.);
    let r = &p.regional_geometry().unwrap().regions;
    assert_eq!(r.len(), 2);
    assert_eq!(r[0].output_ids, [1]);
    assert_eq!(r[1].output_ids, [2, 3, 4]);
    assert_eq!(r[0].commanded_bounds, bounds(10., 10., 126., 30.));
    assert_eq!(r[1].commanded_bounds, bounds(10., 232., 70., 35.));
    assert_eq!(d, original);
    assert!(!p.physical_sequence_verified());
    let one = prepare_regional_frame_plan(&d, input(), Mode::OneFrame, 10.).unwrap();
    assert_eq!(one.regional_geometry().unwrap().regions.len(), 1);
    assert_eq!(
        prepare_frame_job(&one).unwrap().gcode_bytes(),
        prepare_frame_job(&prepare_whole_design_frame_plan(&d, input()).unwrap())
            .unwrap()
            .gcode_bytes()
    );
    let summary = PreparedFrameCandidate::new("c".into(), p)
        .unwrap()
        .summary();
    assert_eq!(summary.regional_geometry.unwrap().regions.len(), 2);
}
#[test]
fn exact_euclidean_gap_and_just_over_use_original_bounds() {
    let d = doc(vec![rect(1, 0., 0., 1., 1.), rect(2, 7., 9., 1., 1.)]); // gap vector (6,8), length 10
    assert_eq!(plan(&d, 10.).regional_geometry().unwrap().regions.len(), 1);
    let d = doc(vec![rect(1, 0., 0., 1., 1.), rect(2, 7., 9.000001, 1., 1.)]);
    assert_eq!(plan(&d, 10.).regional_geometry().unwrap().regions.len(), 2);
    let d = doc(vec![
        rect(1, 10.0004, 10., 1., 1.),
        rect(2, 21.0005, 10., 1., 1.),
    ]);
    let p = plan(&d, 10.);
    let r = &p.regional_geometry().unwrap().regions;
    assert_eq!(r.len(), 2);
    assert_eq!(r[0].commanded_bounds.min_x, 10.);
    assert_eq!(r[0].commanded_bounds.max_x, 11.001);
    assert!(r[0].commanded_bounds.min_x <= r[0].unrounded_bounds.min_x);
}
#[test]
fn chains_join_and_containment_does_not_add_a_trace() {
    let d = doc(vec![
        rect(1, 0., 0., 10., 10.),
        rect(2, 20., 0., 10., 10.),
        rect(3, 40., 0., 10., 10.),
        rect(4, 2., 2., 2., 2.),
    ]);
    let p = plan(&d, 10.);
    let r = &p.regional_geometry().unwrap().regions;
    assert_eq!(r.len(), 1);
    assert_eq!(r[0].output_ids, [1, 2, 3, 4]);
    assert_eq!(r[0].commanded_bounds, bounds(0., 0., 50., 10.));
}
#[test]
fn zero_gap_links_touching_and_sub_tolerance_bounds_but_not_larger_separation() {
    for (separation, expected_regions) in [(0.0, 1), (0.5e-9, 1), (2.0e-9, 2)] {
        let d = doc(vec![
            rect(1, 10., 10., 1., 1.),
            rect(2, 11. + separation, 10., 1., 1.),
        ]);
        let original = d.clone();
        let positive = plan(&d, 0.0);
        let negative = plan(&d, -0.0);
        assert_eq!(
            positive.regional_geometry().unwrap().regions.len(),
            expected_regions,
            "separation {separation}"
        );
        assert_eq!(positive.plan_sha256(), negative.plan_sha256());
        assert_eq!(d, original);
    }
}
#[test]
fn region_order_uses_unrounded_y_before_x_when_commanded_y_ties() {
    let d = doc(vec![
        rect(1, 0., 10.0005, 1., 1.),
        rect(20, 100., 10.0004, 1., 1.),
    ]);
    let original = d.clone();
    let p = plan(&d, 0.);
    let regions = &p.regional_geometry().unwrap().regions;
    assert_eq!(regions.len(), 2);
    assert_eq!(regions[0].output_ids, [20]);
    assert_eq!(regions[1].output_ids, [1]);
    assert_eq!(regions[0].commanded_bounds.min_y, 10.);
    assert_eq!(regions[1].commanded_bounds.min_y, 10.);
    let mut reordered = d.clone();
    reordered.shapes.reverse();
    assert_eq!(p.plan_sha256(), plan(&reordered, 0.).plan_sha256());
    assert_eq!(d, original);
}
#[test]
fn output_exclusion_and_empty_scope_preserve_artwork() {
    let mut d = doc(vec![
        rect(1, 0., 0., 10., 10.),
        rect(2, 100., 100., 10., 10.),
    ]);
    d.shapes.push(Shape::Line {
        id: 3,
        start: Point { x: 0., y: 0. },
        end_point: Point { x: 1., y: 1. },
        transform: Default::default(),
    });
    d = d.with_vector_bindings();
    d.output_scopes = vec![OutputScopeState {
        scope: OutputScope::PRIMARY,
        disabled_shape_ids: vec![2, 3],
    }];
    assert_eq!(plan(&d, 10.).selected_ids(), [1]);
    assert_eq!(d.shapes.len(), 3);
    d.output_scopes[0].disabled_shape_ids = vec![1, 2, 3];
    assert_eq!(
        prepare_regional_frame_plan(&d, input(), Mode::AutoRegions, 10.),
        Err(FramePlanError::InvalidSelection)
    );
}
#[test]
fn transformed_curve_uses_analytic_extremum_not_control_polygon() {
    let d = doc(vec![
        Shape::CurvePath {
            id: 1,
            geometry: CurveGeometry {
                start: Point { x: 0., y: 10. },
                segments: vec![CurveSegment::Quadratic {
                    control: Point { x: 10., y: 0. },
                    to: Point { x: 20., y: 10. },
                }],
            },
            transform: CurveTransform {
                translate_x: 10.,
                translate_y: 10.,
                ..Default::default()
            },
        },
        rect(2, 10., 0., 5., 3.),
    ]);
    let p = plan(&d, 10.);
    let r = &p.regional_geometry().unwrap().regions;
    assert_eq!(r.len(), 2);
    assert_eq!(r[1].unrounded_bounds, bounds(10., 15., 20., 5.));
}
#[test]
fn metadata_mode_gap_output_ids_and_region_geometry_bind_digest() {
    let d = doc(vec![rect(1, 0., 0., 5., 5.), rect(2, 20., 20., 5., 5.)]);
    let base = plan(&d, 10.);
    let mut revision = input();
    revision.revision += 1;
    let mut epoch = input();
    epoch.connection_epoch += 1;
    for p in [
        prepare_regional_frame_plan(&d, revision, Mode::AutoRegions, 10.).unwrap(),
        prepare_regional_frame_plan(&d, epoch, Mode::AutoRegions, 10.).unwrap(),
        prepare_regional_frame_plan(&d, input(), Mode::OneFrame, 10.).unwrap(),
        plan(&d, 9.),
    ] {
        assert_ne!(base.plan_sha256(), p.plan_sha256());
    }
    let shifted = doc(vec![rect(1, 0., 0., 5., 5.), rect(2, 19., 20., 6., 5.)]);
    assert_ne!(base.plan_sha256(), plan(&shifted, 10.).plan_sha256());
    let renamed = doc(vec![rect(3, 0., 0., 5., 5.), rect(2, 20., 20., 5., 5.)]);
    assert_ne!(base.plan_sha256(), plan(&renamed, 10.).plan_sha256());
    let mut reordered = d.clone();
    reordered.shapes.reverse();
    assert_eq!(base.plan_sha256(), plan(&reordered, 10.).plan_sha256());
}
#[test]
fn program_traces_each_rectangle_once_laser_off_and_returns_only_at_end() {
    let p = plan(
        &doc(vec![
            rect(1, 10., 10., 10., 10.),
            rect(2, 100., 100., 10., 10.),
        ]),
        10.,
    );
    let job = prepare_frame_job(&p).unwrap();
    let text = std::str::from_utf8(job.gcode_bytes()).unwrap();
    assert_eq!(text.lines().filter(|l| l.starts_with("G1X")).count(), 8);
    assert_eq!(text.matches("G0 X5 Y6\n").count(), 1);
    assert_eq!(text.matches("# M1 LITE TAIL\n").count(), 1);
    assert!(text.contains("G1X10Y10\nG0 S0\nG0X100Y100\n"));
    let mut power = None;
    for line in text.lines() {
        if line.starts_with("G0")
            || line.starts_with("G1")
            || line.starts_with("M3")
            || line.starts_with("M4 ")
        {
            if line.contains("S0") {
                power = Some(0);
            }
            if line.contains('X') {
                assert_eq!(power, Some(0), "{line}");
            }
        }
    }
    assert_eq!((job.power(), job.cycle_count()), (0, 1));
}
#[test]
fn limits_invalid_gap_return_and_degenerate_or_unsupported_refuse() {
    let d = doc((0..MAX_FRAME_REGIONS + 1)
        .map(|i| {
            rect(
                i as u64 + 1,
                (i % 9) as f64 * 20.,
                (i / 9) as f64 * 20.,
                1.,
                1.,
            )
        })
        .collect());
    assert_eq!(
        prepare_regional_frame_plan(&d, input(), Mode::AutoRegions, 0.),
        Err(FramePlanError::RegionLimit)
    );
    assert!(prepare_regional_frame_plan(&d, input(), Mode::OneFrame, 0.).is_ok());
    let at_limit = doc(d.shapes[..MAX_FRAME_REGIONS].to_vec());
    let accepted = plan(&at_limit, 0.);
    assert_eq!(
        accepted.regional_geometry().unwrap().regions.len(),
        MAX_FRAME_REGIONS
    );
    assert_eq!(
        std::str::from_utf8(prepare_frame_job(&accepted).unwrap().gcode_bytes())
            .unwrap()
            .lines()
            .filter(|l| l.starts_with("G1X"))
            .count(),
        4 * MAX_FRAME_REGIONS
    );

    let d = doc(vec![rect(1, 10., 10., 1., 1.)]);
    for gap in [-1., f64::NAN, f64::INFINITY, 301.] {
        assert_eq!(
            prepare_regional_frame_plan(&d, input(), Mode::AutoRegions, gap),
            Err(FramePlanError::InvalidRegionGap)
        );
    }
    let mut bad = input();
    bad.return_xy_mm = [-0.01, 10.];
    assert_eq!(
        prepare_regional_frame_plan(&d, bad, Mode::AutoRegions, 10.),
        Err(FramePlanError::OutOfBed)
    );
}

#[test]
fn text_and_lines_frame_as_regions_and_flat_lines_get_a_thin_box() {
    use lasercraft::{
        Controller,
        text::{TextPlacement, TextSpec},
    };
    let mut controller = Controller::new();
    let text_id = controller
        .add_text(
            TextSpec::new("Hi", controller.list_fonts()[0].clone(), 36.0),
            TextPlacement::Centered {
                center_x_mm: 50.0,
                baseline_y_mm: 50.0,
            },
        )
        .unwrap();
    let mut d = controller.document().clone();
    let (tx, ty, tw, th) = d.shapes[0].bounds();
    // A diagonal line, a horizontal line and a vertical line on the bed edge,
    // each far enough apart to be its own region.
    d.shapes.push(Shape::Line {
        id: 41,
        start: Point { x: 100., y: 100. },
        end_point: Point { x: 20., y: 30. },
        transform: Default::default(),
    });
    d.shapes.push(Shape::Line {
        id: 42,
        start: Point { x: 150., y: 200. },
        end_point: Point { x: 60., y: 0. },
        transform: Default::default(),
    });
    d.shapes.push(Shape::Line {
        id: 43,
        start: Point { x: 300., y: 250. },
        end_point: Point { x: 0., y: 40. },
        transform: Default::default(),
    });
    d.initialize_vector_bindings();
    let plan = plan(&d, 10.);
    let regions = &plan.regional_geometry().unwrap().regions;
    let ids: Vec<_> = regions.iter().map(|r| r.output_ids.clone()).collect();
    assert_eq!(ids, vec![vec![text_id], vec![41], vec![42], vec![43]]);
    assert_eq!(regions[0].unrounded_bounds, bounds(tx, ty, tw, th));
    assert_eq!(regions[1].commanded_bounds, bounds(100., 100., 20., 30.));
    // Flat lines keep their true bounds but trace a 1 mm box that stays on the bed.
    assert_eq!(regions[2].unrounded_bounds, bounds(150., 200., 60., 0.));
    assert_eq!(regions[2].commanded_bounds, bounds(150., 199.5, 60., 1.));
    assert_eq!(regions[3].commanded_bounds, bounds(299., 250., 1., 40.));
    prepare_frame_job(&plan).unwrap();
    let one = prepare_regional_frame_plan(&d, input(), Mode::OneFrame, 10.).unwrap();
    assert_eq!(one.regional_geometry().unwrap().regions.len(), 1);
    prepare_frame_job(&one).unwrap();
}
