use super::*;

fn p(x: f64, y: f64) -> Point {
    Point { x, y }
}

fn line_curve() -> CurveGeometry {
    CurveGeometry {
        start: p(50.0, 50.0),
        segments: vec![
            CurveSegment::Line { to: p(70.0, 50.0) },
            CurveSegment::Cubic {
                control1: p(70.0, 150.0),
                control2: p(150.0, 50.0),
                to: p(150.0, 150.0),
            },
        ],
    }
}

#[test]
fn canonical_world_controls_and_raw_junction_match_absolute_export() {
    let sampled =
        canonical_native_polyline(&line_curve(), CurveTransform::default(), false).unwrap();
    assert_eq!(sampled.staged_groups.len(), 2);
    assert_eq!(sampled.staged_groups[0].controls[0].x, 50.0);
    assert_eq!(sampled.staged_groups[0].controls[1].x, 56.666668);
    assert_eq!(sampled.staged_groups[0].controls[2].x, 63.333332);
    assert_eq!(sampled.staged_groups[0].controls[3].x, 70.0);
    assert_eq!(sampled.staged_groups[1].controls[1].y, 150.0);
    assert_eq!(sampled.raw_points_mm.len(), 259);
    assert_eq!(sampled.raw_points_mm[1], sampled.raw_points_mm[2]);
    assert_eq!(sampled.ideal_points_mm.len(), sampled.raw_points_mm.len());
}

#[test]
fn quadratic_second_control_uses_q_minus_endpoint_after_world_stage() {
    let geometry = CurveGeometry {
        start: p(0.0, 0.0),
        segments: vec![
            CurveSegment::Line { to: p(30.0, 0.0) },
            CurveSegment::Quadratic {
                control: p(40.0, 20.0),
                to: p(60.0, 0.0),
            },
        ],
    };
    let sampled = canonical_native_polyline(&geometry, CurveTransform::default(), false).unwrap();
    let q = sampled.staged_groups[1].controls;
    let two_thirds = 2.0_f32 / 3.0_f32;
    assert_eq!(q[1].x, 30.0_f32 + (40.0_f32 - 30.0_f32) * two_thirds);
    assert_eq!(q[2].x, 60.0_f32 + (40.0_f32 - 60.0_f32) * two_thirds);
    assert!(q[2].x < q[3].x);
}

#[test]
fn curve_endpoint_coincidence_does_not_add_z_but_compound_does() {
    let geometry = CurveGeometry {
        start: p(0.0, 0.0),
        segments: vec![
            CurveSegment::Line { to: p(20.0, 0.0) },
            CurveSegment::Cubic {
                control1: p(25.0, 20.0),
                control2: p(-5.0, 20.0),
                to: p(0.0, 0.0),
            },
        ],
    };
    let open_syntax =
        canonical_native_polyline(&geometry, CurveTransform::default(), false).unwrap();
    let explicit_z = canonical_native_polyline(&geometry, CurveTransform::default(), true).unwrap();
    assert_eq!(open_syntax.staged_groups.len(), 2);
    assert_eq!(explicit_z.staged_groups.len(), 3);
    assert_eq!(
        explicit_z.staged_groups[2].controls[0],
        explicit_z.staged_groups[2].controls[3]
    );
    assert_eq!(
        open_syntax.raw_points_mm.last(),
        explicit_z.raw_points_mm.last()
    );
    assert!(explicit_z.raw_points_mm.len() > open_syntax.raw_points_mm.len());
}

#[test]
fn selector_admits_native_rejections_and_preserves_unqualified_arcs() {
    let all_curved = CurveGeometry {
        start: p(0.0, 0.0),
        segments: vec![CurveSegment::Quadratic {
            control: p(10.0, 20.0),
            to: p(20.0, 0.0),
        }],
    };
    assert!(canonical_native_polyline(&all_curved, CurveTransform::default(), false).is_ok());
    let straight_cubic = CurveGeometry {
        start: p(0.0, 0.0),
        segments: vec![CurveSegment::Cubic {
            control1: p(10.0, 0.0),
            control2: p(20.0, 0.0),
            to: p(30.0, 0.0),
        }],
    };
    assert!(canonical_native_polyline(&straight_cubic, CurveTransform::default(), false).is_ok());
    let arc = CurveGeometry {
        start: p(10.0, 0.0),
        segments: vec![CurveSegment::Arc {
            center: p(0.0, 0.0),
            axis_u: p(10.0, 0.0),
            axis_v: p(0.0, 10.0),
            start_angle: 0.0,
            sweep_angle: std::f64::consts::FRAC_PI_2,
            to: p(0.0, 10.0),
        }],
    };
    let sampled = canonical_native_polyline(&arc, CurveTransform::default(), false).unwrap();
    assert!(matches!(
        sampled.policy,
        CurveSamplingPolicy::CanonicalWorldNativeUniformV2
            | CurveSamplingPolicy::CanonicalWorldNativeSpacedV2
    ));
}

#[test]
fn resource_refusal_is_contour_local_and_finite() {
    let geometry = CurveGeometry {
        start: p(0.0, 0.0),
        segments: vec![CurveSegment::Line { to: p(1.0, 0.0) }; MAX_CURVE_SEGMENTS + 1],
    };
    assert_eq!(
        canonical_native_polyline(&geometry, CurveTransform::default(), false),
        Err(CanonicalSamplingRefusal::ResourceLimit)
    );
}

fn segment_distance(sample: Point, a: Point, b: Point) -> f64 {
    let dx = b.x - a.x;
    let dy = b.y - a.y;
    let length2 = dx * dx + dy * dy;
    let t = if length2 == 0.0 {
        0.0
    } else {
        (((sample.x - a.x) * dx + (sample.y - a.y) * dy) / length2).clamp(0.0, 1.0)
    };
    (sample.x - (a.x + t * dx)).hypot(sample.y - (a.y + t * dy))
}

#[test]
fn transformed_bound_dominates_independent_dense_cubic_evaluation() {
    let transform = CurveTransform {
        scale_x: 1.125,
        scale_y: 0.875,
        skew_x: 0.125,
        skew_y: -0.0625,
        translate_x: 1000.00043,
        translate_y: -731.00027,
    };
    let geometry = line_curve();
    let sampled = canonical_native_polyline(&geometry, transform, false).unwrap();
    let arithmetic = crate::curves::curve_arithmetic_allowance(
        &geometry,
        transform,
        crate::score::PlanarTranslation::document_coordinates(),
    )
    .unwrap();
    let bound = sampled.max_chord_error_mm
        + sampled.max_source_conversion_mm
        + sampled.max_numeric_allowance_mm
        + sampled.max_sample_f32_rounding_mm
        + arithmetic;
    assert!(bound.is_finite());
    let CurveSegment::Cubic {
        control1,
        control2,
        to,
    } = geometry.segments[1]
    else {
        panic!()
    };
    let controls = [p(70.0, 50.0), control1, control2, to].map(|q| transform.apply(q).unwrap());
    for i in 0..=4096 {
        let point = canonical_ideal_at(&controls, i as f64 / 4096.0).unwrap();
        let distance = sampled
            .raw_points_mm
            .windows(2)
            .map(|edge| segment_distance(point, edge[0], edge[1]))
            .fold(f64::INFINITY, f64::min);
        assert!(distance <= bound, "dense point {i}: {distance} > {bound}");
    }
}
