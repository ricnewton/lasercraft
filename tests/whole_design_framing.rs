use lasercraft::{
    Controller,
    curves::{CurveGeometry, CurveSegment, CurveTransform},
    frame_job::{FrameJobError, prepare_frame_job},
    framing::{
        FrameBounds, FrameDatum, FramePlanError, FramePlanInput, FrameRounding, FrameScope,
        WholeDesignFrameInput, prepare_frame_plan, prepare_whole_design_frame_plan,
    },
    model::{Document, Point, Shape},
    raster::{EngraveSettings, RasterAssetRef, decode_png},
    text::{TextPlacement, TextSpec},
};
use sha2::{Digest, Sha256};

const OBSERVATION: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
fn input() -> WholeDesignFrameInput<'static> {
    WholeDesignFrameInput {
        document_id: "design",
        revision: 7,
        speed_mm_s: 100,
        return_xy_mm: [10.0, 20.0],
        position_observation_sha256: OBSERVATION,
        position_observed_at_ms: 1_000,
        connection_epoch: 2,
    }
}
fn rectangle(id: u64, x: f64, y: f64, width: f64, height: f64) -> Shape {
    Shape::Rectangle {
        reflection: Default::default(),
        corners: Default::default(),
        transform: Default::default(),
        id,
        x,
        y,
        width,
        height,
    }
}
fn document(shapes: Vec<Shape>) -> Document {
    Document {
        shapes,
        ..Document::default()
    }
    .with_vector_bindings()
}
fn p(x: f64, y: f64) -> Point {
    Point { x, y }
}
fn fixture() -> Document {
    // Independently authored physical coordinates: relative to rectangle100/100,
    // quadratic extrema reach y95, cubic extrema reach x177.5, triangle reaches y150.
    document(vec![
        rectangle(9, 100.0, 100.0, 40.0, 20.0),
        Shape::CurvePath {
            id: 3,
            geometry: CurveGeometry {
                start: p(60.0, 10.0),
                segments: vec![
                    CurveSegment::Quadratic {
                        control: p(70.0, 0.0),
                        to: p(80.0, 10.0),
                    },
                    CurveSegment::Cubic {
                        control1: p(90.0, 20.0),
                        control2: p(90.0, 30.0),
                        to: p(80.0, 30.0),
                    },
                ],
            },
            transform: CurveTransform {
                translate_x: 90.0,
                translate_y: 90.0,
                ..CurveTransform::default()
            },
        },
        Shape::Path {
            id: 7,
            points: vec![
                p(100.0, 140.0),
                p(120.0, 140.0),
                p(120.0, 150.0),
                p(100.0, 140.0),
            ],
            transform: Default::default(),
        },
    ])
}

#[test]
fn entire_original_design_uses_analytic_identity_bounds_and_complete_zero_program() {
    let doc = fixture();
    let original = doc.clone();
    let plan = prepare_whole_design_frame_plan(&doc, input()).unwrap();
    let expected = FrameBounds {
        min_x: 100.0,
        min_y: 95.0,
        max_x: 177.5,
        max_y: 150.0,
    };
    assert_eq!(plan.bounds(), expected);
    assert_eq!(plan.selected_ids(), &[3, 7, 9]);
    let geometry = plan.whole_design_geometry().unwrap();
    assert_eq!(geometry.unrounded_bounds, expected);
    assert_eq!(geometry.commanded_bounds, expected);
    assert_eq!(geometry.scope, FrameScope::WholeDesign);
    assert_eq!(geometry.datum, FrameDatum::ArtworkIdentity);
    assert_eq!(geometry.rounding, FrameRounding::Outward001Mm);
    assert_eq!(geometry.xy_offset_mm, [0.0, 0.0]);
    assert_eq!(doc, original);
    assert!(!plan.physical_sequence_verified());
    let job = prepare_frame_job(&plan).unwrap();
    assert_eq!((job.power(), job.cycle_count()), (0, 1));
    assert_eq!(job.plan_sha256(), plan.plan_sha256());
    assert_eq!(
        job.gcode_sha256(),
        format!("{:x}", Sha256::digest(job.gcode_bytes()))
    );
    let text = std::str::from_utf8(job.gcode_bytes()).unwrap();
    assert!(text.contains("\"offset\":{\"x\":0,\"y\":0}"));
    assert!(text.contains(
        "G0X100Y95\nG0Z0.000\nG0X100Y95\nG1X177.5Y95S0F6000\nG1X177.5Y150\nG1X100Y150\nG1X100Y95\n"
    ));
    assert!(text.ends_with("G0 Z0\nG0 U0\nG0 W0\nG0 X10 Y20\nG4 P0.1\nM109 S0\nM6\n\n"));
    // Laser comparison is [69,92,146.5,147], never the framing datum.
    assert!(!text.contains("G0X69Y92"));
}

#[test]
fn positive_nonuniform_transforms_and_elliptical_arc_extrema_are_analytic() {
    let quadratic = Shape::CurvePath {
        id: 1,
        geometry: CurveGeometry {
            start: p(0.0, 0.0),
            segments: vec![CurveSegment::Quadratic {
                control: p(10.0, 20.0),
                to: p(20.0, 0.0),
            }],
        },
        transform: CurveTransform {
            skew_x: 0.0,
            skew_y: 0.0,
            scale_x: 2.0,
            scale_y: 3.0,
            translate_x: 50.0,
            translate_y: 60.0,
        },
    };
    assert_eq!(
        prepare_whole_design_frame_plan(&document(vec![quadratic]), input())
            .unwrap()
            .bounds(),
        FrameBounds {
            min_x: 50.0,
            min_y: 60.0,
            max_x: 90.0,
            max_y: 90.0
        }
    );
    let arc = Shape::CurvePath {
        id: 2,
        geometry: CurveGeometry {
            start: p(4.0, 0.0),
            segments: vec![
                CurveSegment::Arc {
                    center: p(0.0, 0.0),
                    axis_u: p(4.0, 0.0),
                    axis_v: p(0.0, 2.0),
                    start_angle: 0.0,
                    sweep_angle: std::f64::consts::PI,
                    to: p(-4.0, 0.0),
                },
                CurveSegment::Arc {
                    center: p(0.0, 0.0),
                    axis_u: p(4.0, 0.0),
                    axis_v: p(0.0, 2.0),
                    start_angle: std::f64::consts::PI,
                    sweep_angle: std::f64::consts::PI,
                    to: p(4.0, 0.0),
                },
            ],
        },
        transform: CurveTransform {
            skew_x: 0.0,
            skew_y: 0.0,
            scale_x: 2.0,
            scale_y: 3.0,
            translate_x: 30.0,
            translate_y: 40.0,
        },
    };
    let plan = prepare_whole_design_frame_plan(&document(vec![arc]), input()).unwrap();
    assert_eq!(
        plan.bounds(),
        FrameBounds {
            min_x: 22.0,
            min_y: 34.0,
            max_x: 38.0,
            max_y: 46.0
        }
    );
    prepare_frame_job(&plan).unwrap();
}

#[test]
fn outward_grid_contains_submillimetre_geometry_that_nearest_rounding_collapses() {
    let doc = document(vec![Shape::Path {
        id: 1,
        points: vec![p(10.0001, 20.0001), p(10.0002, 20.0002)],
        transform: Default::default(),
    }]);
    let plan = prepare_whole_design_frame_plan(&doc, input()).unwrap();
    assert_eq!(
        plan.bounds(),
        FrameBounds {
            min_x: 10.0,
            min_y: 20.0,
            max_x: 10.001,
            max_y: 20.001
        }
    );
    prepare_frame_job(&plan).unwrap();
    let legacy = prepare_frame_plan(
        &doc,
        FramePlanInput {
            document_id: "design",
            revision: 7,
            selected_ids: &[1],
            speed_mm_s: 100,
            return_xy_mm: [10.0, 20.0],
            position_observation_sha256: OBSERVATION,
            position_observed_at_ms: 1_000,
            connection_epoch: 2,
        },
    )
    .unwrap();
    assert_eq!(
        prepare_frame_job(&legacy),
        Err(FrameJobError::DegenerateAfterRounding)
    );
}

#[test]
fn adjacent_floating_grid_values_never_round_inward() {
    let low = f64::from_bits(1.001_f64.to_bits() - 1);
    let high = f64::from_bits(1.002_f64.to_bits() + 1);
    let plan = prepare_whole_design_frame_plan(
        &document(vec![Shape::Path {
            id: 1,
            points: vec![p(low, low), p(high, high)],
            transform: Default::default(),
        }]),
        input(),
    )
    .unwrap();
    let geometry = plan.whole_design_geometry().unwrap();
    assert!(geometry.commanded_bounds.min_x <= low);
    assert!(geometry.commanded_bounds.min_y <= low);
    assert!(geometry.commanded_bounds.max_x >= high);
    assert!(geometry.commanded_bounds.max_y >= high);
    prepare_frame_job(&plan).unwrap();
}

#[test]
fn out_of_bed_return_invalid_geometry_and_empty_design_refuse() {
    let mut wide = document(vec![rectangle(1, 299.9999, 10.0, 0.001, 1.0)]);
    wide.width_mm = 400.0; // Source page cannot enlarge the physical300mm bed.
    assert_eq!(
        prepare_whole_design_frame_plan(&wide, input()),
        Err(FramePlanError::InvalidDocument)
    );
    let mut bad_return = input();
    bad_return.return_xy_mm = [301.0, 10.0];
    assert_eq!(
        prepare_whole_design_frame_plan(&fixture(), bad_return),
        Err(FramePlanError::OutOfBed)
    );
    assert_eq!(
        prepare_whole_design_frame_plan(&Document::default(), input()),
        Err(FramePlanError::InvalidSelection)
    );
    // A flat path on the bed edge frames as a thin box inside the bed.
    let edge = document(vec![Shape::Path {
        id: 1,
        points: vec![p(10.0, 0.0), p(20.0, 0.0)],
        transform: Default::default(),
    }]);
    let edge = prepare_whole_design_frame_plan(&edge, input()).unwrap();
    assert_eq!(
        edge.whole_design_geometry().unwrap().commanded_bounds,
        FrameBounds {
            min_x: 10.0,
            min_y: 0.0,
            max_x: 20.0,
            max_y: 1.0
        }
    );
    prepare_frame_job(&edge).unwrap();
    let invalid = document(vec![rectangle(1, f64::NAN, 10.0, 1.0, 1.0)]);
    assert_eq!(
        prepare_whole_design_frame_plan(&invalid, input()),
        Err(FramePlanError::InvalidDocument)
    );
}

#[test]
fn supported_leaves_never_hide_unsupported_bitmap() {
    let mut doc = fixture();
    doc.shapes.push(Shape::Bitmap {
        id: 11,
        asset: RasterAssetRef::new(
            decode_png(include_bytes!(
                "../tests/fixtures/specs/draft/fixtures/UI-019/opaque-asymmetric.png"
            ))
            .unwrap(),
        ),
        transform: CurveTransform::default(),
        engrave: EngraveSettings::default(),
    });
    let error = prepare_whole_design_frame_plan(&doc, input()).unwrap_err();
    assert_eq!(error, FramePlanError::UnsupportedShape(11, "bitmap"));
    assert!(!error.user_message().contains("bitmap"));
}

#[test]
fn text_and_line_frame_by_their_outline_bounds() {
    let mut controller = Controller::new();
    let text_id = controller
        .add_text(
            TextSpec::new("A", controller.list_fonts()[0].clone(), 36.0),
            TextPlacement::Centered {
                center_x_mm: 100.0,
                baseline_y_mm: 100.0,
            },
        )
        .unwrap();
    let mut doc = controller.document().clone();
    let (tx, ty, tw, th) = doc.shapes[0].bounds();
    assert!(tw > 0.0 && th > 0.0);
    doc.shapes.push(Shape::Line {
        id: 30,
        start: p(150.0, 160.0),
        end_point: p(20.0, -40.0),
        transform: Default::default(),
    });
    doc.initialize_vector_bindings();
    let plan = prepare_whole_design_frame_plan(&doc, input()).unwrap();
    assert_eq!(plan.selected_ids(), &[text_id.min(30), text_id.max(30)]);
    let unrounded = plan.whole_design_geometry().unwrap().unrounded_bounds;
    assert_eq!(
        unrounded,
        FrameBounds {
            min_x: tx,
            min_y: ty,
            max_x: 170.0,
            max_y: 160.0
        }
    );
    prepare_frame_job(&plan).unwrap();
}

#[test]
fn whole_hash_binds_original_ids_unrounded_bounds_and_source_metadata() {
    let original = fixture();
    let first = prepare_whole_design_frame_plan(&original, input()).unwrap();
    let mut reversed = original.clone();
    reversed.shapes.reverse();
    assert_eq!(
        prepare_whole_design_frame_plan(&reversed, input())
            .unwrap()
            .plan_sha256(),
        first.plan_sha256()
    );
    reversed.shapes.push(rectangle(15, 110.0, 110.0, 1.0, 1.0));
    reversed.initialize_vector_bindings();
    let added = prepare_whole_design_frame_plan(&reversed, input()).unwrap();
    assert_eq!(added.bounds(), first.bounds());
    assert_ne!(added.plan_sha256(), first.plan_sha256());
    let mut changed = input();
    changed.revision += 1;
    assert_ne!(
        prepare_whole_design_frame_plan(&original, changed)
            .unwrap()
            .plan_sha256(),
        first.plan_sha256()
    );
    let a = prepare_whole_design_frame_plan(
        &document(vec![rectangle(1, 10.0001, 20.0, 10.0, 10.0)]),
        input(),
    )
    .unwrap();
    let b = prepare_whole_design_frame_plan(
        &document(vec![rectangle(1, 10.0002, 20.0, 10.0, 10.0)]),
        input(),
    )
    .unwrap();
    assert_eq!(a.bounds(), b.bounds());
    assert_ne!(a.plan_sha256(), b.plan_sha256());
}

#[test]
fn legacy_selected_plan_keeps_version_one_bytes_and_no_new_metadata() {
    let doc = document(vec![rectangle(9, 100.0, 100.0, 40.0, 20.0)]);
    let legacy = prepare_frame_plan(
        &doc,
        FramePlanInput {
            document_id: "design",
            revision: 7,
            selected_ids: &[9],
            speed_mm_s: 100,
            return_xy_mm: [10.0, 20.0],
            position_observation_sha256: OBSERVATION,
            position_observed_at_ms: 1_000,
            connection_epoch: 2,
        },
    )
    .unwrap();
    // Exact historical digest field order and version; independent literal receipt.
    let original_bytes = br#"{"version":1,"document_id":"design","revision":7,"selected_ids":[9],"bounds":{"min_x":100.0,"min_y":100.0,"max_x":140.0,"max_y":120.0},"corners":[[100.0,100.0],[140.0,100.0],[140.0,120.0],[100.0,120.0],[100.0,100.0]],"speed_mm_s":100,"power":0,"cycle_count":1,"return_xy_mm":[10.0,20.0],"position_observation_sha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","position_observed_at_ms":1000,"connection_epoch":2}"#;
    assert_eq!(
        legacy.plan_sha256(),
        format!("{:x}", Sha256::digest(original_bytes))
    );
    assert!(legacy.whole_design_geometry().is_none());
    assert!(
        serde_json::to_value(&legacy)
            .unwrap()
            .get("whole_design_geometry")
            .is_none()
    );
    let whole = prepare_whole_design_frame_plan(&doc, input()).unwrap();
    assert_eq!(whole.bounds(), legacy.bounds());
    assert_ne!(whole.plan_sha256(), legacy.plan_sha256());
}
