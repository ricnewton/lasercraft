use lasercraft::{
    curves::{self, CurveGeometry, CurveSegment, CurveTransform},
    model::{Document, Point, Shape},
};
use std::f64::consts::PI;
fn p(x: f64, y: f64) -> Point {
    Point { x, y }
}
fn ellipse() -> CurveGeometry {
    CurveGeometry {
        start: p(70., 50.),
        segments: vec![CurveSegment::Arc {
            center: p(50., 50.),
            axis_u: p(20., 0.),
            axis_v: p(0., 10.),
            start_angle: 0.,
            sweep_angle: PI,
            to: p(30., 50.),
        }],
    }
}
fn chord_distance(p: Point, a: Point, b: Point) -> f64 {
    let dx = b.x - a.x;
    let dy = b.y - a.y;
    let t = (((p.x - a.x) * dx + (p.y - a.y) * dy) / (dx * dx + dy * dy)).clamp(0., 1.);
    (p.x - a.x - t * dx).hypot(p.y - a.y - t * dy)
}
#[test]
fn extrema_and_chord_bound() {
    let g = ellipse();
    let b = curves::analytic_bounds(&g, CurveTransform::default()).unwrap();
    assert_eq!((b.x, b.y, b.width, b.height), (30., 50., 40., 10.));
    let s = curves::processing_polyline(&g, CurveTransform::default()).unwrap();
    assert_eq!(s.points_mm.len(), 257);
    assert_eq!(s.points_mm[0], g.start);
    assert_eq!(*s.points_mm.last().unwrap(), g.segments[0].to());
    let mut worst: f64 = 0.;
    for i in 0..256 {
        for j in 1..20 {
            let a = PI * (i as f64 + j as f64 / 20.) / 256.;
            let q = p(50. + 20. * a.cos(), 50. + 10. * a.sin());
            worst = worst.max(chord_distance(q, s.points_mm[i], s.points_mm[i + 1]));
        }
    }
    assert!(worst > 0. && worst <= s.max_chord_error_mm);
}
#[test]
fn reflected_skewed_arc_bounds_and_export() {
    let mut g = CurveGeometry {
        start: p(24., 30.),
        segments: vec![CurveSegment::Arc {
            center: p(20., 30.),
            axis_u: p(4., 0.),
            axis_v: p(1.5, -3.),
            start_angle: 0.,
            sweep_angle: -1.5 * PI,
            to: p(18.5, 27.),
        }],
    };
    assert!(g.validate().is_err());
    if let CurveSegment::Arc { to, .. } = &mut g.segments[0] {
        *to = p(21.5, 27.);
    }
    g.validate().unwrap();
    let layout = curves::layout_polyline(&g).unwrap();
    assert_eq!(layout.first(), Some(&g.start));
    assert_eq!(layout.last(), Some(&g.segments[0].to()));
    let data = g.segments[0]
        .svg_command(g.start, CurveTransform::default())
        .unwrap();
    let tokens: Vec<_> = data.split_whitespace().collect();
    assert!(tokens[0].starts_with("A"));
    assert_eq!(tokens[3], "1");
    assert_eq!(tokens[4], "1");
    let b = curves::analytic_bounds(&g, CurveTransform::default()).unwrap();
    for k in 0..=10000 {
        let a = -1.5 * PI * k as f64 / 10000.;
        let x = 20. + 4. * a.cos() + 1.5 * a.sin();
        let y = 30. - 3. * a.sin();
        assert!(x >= b.x - 1e-10 && x <= b.x + b.width + 1e-10);
        assert!(y >= b.y - 1e-10 && y <= b.y + b.height + 1e-10);
    }
}
#[test]
fn json_round_trip_and_endpoint_validation() {
    let mut d = Document::default();
    d.shapes.push(Shape::CurvePath {
        id: 1,
        geometry: ellipse(),
        transform: CurveTransform::default(),
    });
    d.initialize_vector_bindings();
    d.validate().unwrap();
    let bytes = d.to_json().unwrap();
    assert_eq!(Document::from_json(&bytes).unwrap(), d);
    let mut v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    v["shapes"][0]["geometry"]["segments"][0]["to"]["x"] = 31.into();
    assert!(Document::from_json(&serde_json::to_vec(&v).unwrap()).is_err());
}

#[test]
fn affine_chord_bound_and_exported_ellipse_covariance() {
    let g = CurveGeometry {
        start: p(24., 30.),
        segments: vec![CurveSegment::Arc {
            center: p(20., 30.),
            axis_u: p(4., 0.),
            axis_v: p(1.5, -3.),
            start_angle: 0.,
            sweep_angle: -1.5 * PI,
            to: p(21.5, 27.),
        }],
    };
    let tr = CurveTransform {
        skew_x: 0.0,
        skew_y: 0.0,
        scale_x: 3.,
        scale_y: 0.5,
        translate_x: 100.,
        translate_y: -10.,
    };
    let sampled = curves::processing_polyline(&g, tr).unwrap();
    let mut worst: f64 = 0.;
    for i in 0..256 {
        for j in 1..20 {
            let a = -1.5 * PI * (i as f64 + j as f64 / 20.) / 256.;
            let q = p(
                100. + 3. * (20. + 4. * a.cos() + 1.5 * a.sin()),
                -10. + 0.5 * (30. - 3. * a.sin()),
            );
            worst = worst.max(chord_distance(
                q,
                sampled.points_mm[i],
                sampled.points_mm[i + 1],
            ));
        }
    }
    assert!(worst > 0. && worst <= sampled.max_chord_error_mm);
    let cmd = g.segments[0].svg_command(g.start, tr).unwrap();
    let fields: Vec<_> = cmd.split_whitespace().collect();
    let r1: f64 = fields[0][1..].parse().unwrap();
    let r2: f64 = fields[1].parse().unwrap();
    let phi: f64 = fields[2].parse::<f64>().unwrap().to_radians();
    let (s, c) = phi.sin_cos();
    let (l1, l2) = (r1 * r1, r2 * r2);
    let (xx, xy, yy) = (
        l1 * c * c + l2 * s * s,
        (l1 - l2) * s * c,
        l1 * s * s + l2 * c * c,
    );
    let (u, v) = (p(12., 0.), p(4.5, -1.5));
    for (actual, expected) in [
        (xx, u.x * u.x + v.x * v.x),
        (xy, u.x * u.y + v.x * v.y),
        (yy, u.y * u.y + v.y * v.y),
    ] {
        assert!((actual - expected).abs() < 1e-9);
    }
    assert_eq!(fields[3], "1");
    assert_eq!(fields[4], "1");
    let end = tr.apply(g.segments[0].to()).unwrap();
    assert_eq!(fields[5].parse::<f64>().unwrap(), end.x);
    assert_eq!(fields[6].parse::<f64>().unwrap(), end.y);
}

#[test]
fn rejects_invalid_basis_angles_residuals_and_processing_cap() {
    let mut g = ellipse();
    if let CurveSegment::Arc { axis_v, .. } = &mut g.segments[0] {
        *axis_v = p(40., 0.);
    }
    assert!(g.validate().is_err());
    let mut g = ellipse();
    if let CurveSegment::Arc { sweep_angle, .. } = &mut g.segments[0] {
        *sweep_angle = 2. * PI;
    }
    assert!(g.validate().is_err());
    let mut g = ellipse();
    g.start.x += 0.001;
    assert!(g.validate().is_err());
    let mut g = ellipse();
    if let CurveSegment::Arc { to, .. } = &mut g.segments[0] {
        to.y += 0.001;
    }
    assert!(g.validate().is_err());
    let quarter = [p(70., 50.), p(50., 60.), p(30., 50.), p(50., 40.)];
    let mut g = CurveGeometry {
        start: quarter[0],
        segments: vec![],
    };
    for i in 0..curves::MAX_PROCESSING_POINTS / 256 {
        g.segments.push(CurveSegment::Arc {
            center: p(50., 50.),
            axis_u: p(20., 0.),
            axis_v: p(0., 10.),
            start_angle: (i % 4) as f64 * PI / 2.,
            sweep_angle: PI / 2.,
            to: quarter[(i + 1) % 4],
        });
    }
    assert_eq!(
        curves::processing_polyline(&g, CurveTransform::default())
            .unwrap()
            .points_mm
            .len(),
        curves::MAX_PROCESSING_POINTS
    );
    g.segments.push(CurveSegment::Arc {
        center: p(50., 50.),
        axis_u: p(20., 0.),
        axis_v: p(0., 10.),
        start_angle: 0.,
        sweep_angle: PI / 2.,
        to: quarter[1],
    });
    assert_eq!(
        curves::processing_polyline(&g, CurveTransform::default()).unwrap_err(),
        curves::CurveError::ResourceLimit
    );
}

#[test]
fn near_full_arc_exports_two_connected_half_arcs() {
    let g = CurveGeometry {
        start: p(70., 50.),
        segments: vec![CurveSegment::Arc {
            center: p(50., 50.),
            axis_u: p(20., 0.),
            axis_v: p(0., 10.),
            start_angle: 0.,
            sweep_angle: std::f64::consts::TAU - 1e-15,
            to: p(70., 50.),
        }],
    };
    g.validate().unwrap();
    assert_eq!(
        curves::processing_polyline(&g, CurveTransform::default())
            .unwrap()
            .points_mm
            .len(),
        257
    );
    let command = g.segments[0]
        .svg_command(g.start, CurveTransform::default())
        .unwrap();
    let fields: Vec<_> = command.split_whitespace().collect();
    assert_eq!(fields.len(), 14);
    assert!(fields[0].starts_with('A'));
    assert!(fields[7].starts_with('A'));
    for offset in [0, 7] {
        assert!((fields[offset][1..].parse::<f64>().unwrap() - 20.).abs() < 1e-12);
        assert!((fields[offset + 1].parse::<f64>().unwrap() - 10.).abs() < 1e-12);
        assert_eq!(fields[offset + 3], "0");
        assert_eq!(fields[offset + 4], "1");
    }
    let mid = p(fields[5].parse().unwrap(), fields[6].parse().unwrap());
    let end = p(fields[12].parse().unwrap(), fields[13].parse().unwrap());
    assert!((mid.x - 30.).abs() < 1e-12 && (mid.y - 50.).abs() < 1e-12);
    assert_eq!(end, g.start);
    // Each half ellipse has a nonzero chord and the specified radii produce
    // the original center without SVG radius correction.
    for (a, b) in [(g.start, mid), (mid, end)] {
        assert_ne!(a, b);
        assert!(
            (((a.x + b.x) * 0.5 - 50.).abs() < 1e-12) && (((a.y + b.y) * 0.5 - 50.).abs() < 1e-12)
        );
    }
}

#[test]
fn large_translation_cannot_license_millimetre_endpoint_residual() {
    let c = 1e16;
    let g = CurveGeometry {
        start: p(c + 100., c),
        segments: vec![CurveSegment::Arc {
            center: p(c, c),
            axis_u: p(20., 0.),
            axis_v: p(0., 10.),
            start_angle: 0.,
            sweep_angle: PI,
            to: p(c - 20., c),
        }],
    };
    assert!(g.validate().is_err());
    let mut d = Document::default();
    d.shapes.push(Shape::CurvePath {
        id: 1,
        geometry: g,
        transform: CurveTransform::default(),
    });
    assert!(d.validate().is_err());
}

#[test]
fn processing_preview_reports_arc_error_components() {
    use lasercraft::{processing::compile_processing_document, score::PlanarTranslation};
    let mut d = Document::default();
    d.shapes.push(Shape::CurvePath {
        id: 1,
        geometry: ellipse(),
        transform: CurveTransform::default(),
    });
    d.initialize_vector_bindings();
    let preview =
        compile_processing_document(&d, PlanarTranslation::document_coordinates()).unwrap();
    let approximation = preview.items[0].curve_approximation.unwrap();
    assert!(approximation.max_chord_error_mm > 0.);
    assert!(approximation.max_arithmetic_error_mm > 0.);
    assert!(
        (approximation.max_deviation_mm
            - (approximation.max_chord_error_mm
                + approximation.max_quantization_error_mm
                + approximation.max_arithmetic_error_mm))
            .abs()
            < 1e-12
    );
    assert!(approximation.max_arithmetic_error_mm > 128. * f64::EPSILON * 70.);
}

#[test]
fn cancelling_translation_rejects_rounded_away_endpoint_disagreement() {
    let c = 1e16;
    let g = CurveGeometry {
        start: p(c + 20., c),
        segments: vec![CurveSegment::Arc {
            center: p(c, c),
            axis_u: p(20., 0.),
            axis_v: p(0., 10.),
            start_angle: 0.,
            sweep_angle: std::f64::consts::TAU - 1e-5,
            to: p(c + 20., c),
        }],
    };
    // Local rounding hides the discrepancy, but world-space validation must
    // detect the intended ellipse endpoint's 0.0001 mm disagreement.
    g.validate().unwrap();
    let tr = CurveTransform {
        translate_x: -c + 150.,
        translate_y: -c + 150.,
        ..CurveTransform::default()
    };
    assert!(curves::analytic_bounds(&g, tr).is_err());
    assert!(curves::processing_polyline(&g, tr).is_err());
    assert!(g.segments[0].svg_command(g.start, tr).is_err());
    let mut d = Document::default();
    d.shapes.push(Shape::CurvePath {
        id: 1,
        geometry: g,
        transform: tr,
    });
    assert!(d.validate().is_err());
}
