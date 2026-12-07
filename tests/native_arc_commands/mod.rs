use super::*;

fn point(x: f64, y: f64) -> Point {
    Point { x, y }
}

fn arc(sweep: f64) -> CurveSegment {
    let to = arc_point(point(0.0, 0.0), point(2.0, 0.0), point(0.0, 1.0), sweep).unwrap();
    CurveSegment::Arc {
        center: point(0.0, 0.0),
        axis_u: point(2.0, 0.0),
        axis_v: point(0.0, 1.0),
        start_angle: 0.0,
        sweep_angle: sweep,
        to,
    }
}

fn assert_export_fields(segment: &CurveSegment, from: Point, transform: CurveTransform) {
    let commands = segment.world_arc_commands(from, transform).unwrap();
    let text = segment.svg_command(from, transform).unwrap();
    let exported: Vec<_> = text.split(" A").skip(1).collect();
    assert_eq!(exported.len(), commands.len());
    for (text, command) in exported.into_iter().zip(commands) {
        let fields: Vec<f64> = text
            .split_whitespace()
            .map(|number| number.parse().unwrap())
            .collect();
        assert_eq!(
            fields,
            [
                command.rx,
                command.ry,
                command.rotation_degrees,
                f64::from(u8::from(command.large_arc)),
                f64::from(u8::from(command.sweep)),
                command.to.x,
                command.to.y,
            ]
        );
    }
}

#[test]
fn quarter_fields_and_export_spelling_are_preserved() {
    let mut segment = arc(std::f64::consts::FRAC_PI_2);
    let CurveSegment::Arc { to, .. } = &mut segment else {
        unreachable!()
    };
    *to = point(0.0, 1.0);
    let transform = CurveTransform::default();
    let command = segment
        .world_arc_commands(point(2.0, 0.0), transform)
        .unwrap();
    assert_eq!(command.len(), 1);
    assert_eq!((command[0].rx, command[0].ry), (2.0, 1.0));
    assert_eq!(command[0].rotation_degrees, 0.0);
    assert!(!command[0].large_arc);
    assert!(command[0].sweep);
    assert_eq!((command[0].source_start, command[0].source_end), (0.0, 1.0));
    assert_eq!(
        segment.svg_command(point(2.0, 0.0), transform).unwrap(),
        " A2 1 0 0 1 0 1"
    );
    assert_export_fields(&segment, point(2.0, 0.0), transform);
}

#[test]
fn rotated_and_skewed_world_fields_describe_the_transformed_ellipse() {
    let segment = arc(std::f64::consts::FRAC_PI_2);
    let rotated = CurveTransform {
        scale_x: 0.0,
        skew_x: -1.0,
        skew_y: 1.0,
        scale_y: 0.0,
        translate_x: 3.0,
        translate_y: 4.0,
    };
    let c = segment
        .world_arc_commands(point(2.0, 0.0), rotated)
        .unwrap()[0];
    assert_eq!((c.rx, c.ry, c.rotation_degrees), (2.0, 1.0, 90.0));
    assert_eq!(c.to, rotated.apply(segment.to()).unwrap());
    assert_export_fields(&segment, point(2.0, 0.0), rotated);

    let skewed = CurveTransform {
        skew_x: 0.5,
        ..CurveTransform::default()
    };
    let c = segment.world_arc_commands(point(2.0, 0.0), skewed).unwrap()[0];
    let (s, co) = c.rotation_degrees.to_radians().sin_cos();
    // Independently reconstruct the world ellipse quadratic covariance.
    let xx = c.rx * c.rx * co * co + c.ry * c.ry * s * s;
    let xy = (c.rx * c.rx - c.ry * c.ry) * s * co;
    let yy = c.rx * c.rx * s * s + c.ry * c.ry * co * co;
    assert!((xx - 4.25).abs() < 1e-12);
    assert!((xy - 0.5).abs() < 1e-12);
    assert!((yy - 1.0).abs() < 1e-12);
    assert_export_fields(&segment, point(2.0, 0.0), skewed);
}

#[test]
fn near_full_split_keeps_contiguous_source_intervals_and_flags() {
    let sweep = std::f64::consts::TAU - 5e-8;
    let segment = arc(sweep);
    let transform = CurveTransform::default();
    let commands = segment
        .world_arc_commands(point(2.0, 0.0), transform)
        .unwrap();
    assert_eq!(commands.len(), 2);
    assert_eq!(
        (commands[0].source_start, commands[0].source_end),
        (0.0, 0.5)
    );
    assert_eq!(
        (commands[1].source_start, commands[1].source_end),
        (0.5, 1.0)
    );
    assert!(commands.iter().all(|c| !c.large_arc && c.sweep));
    assert_eq!(
        commands[0].to,
        arc_point(
            point(0.0, 0.0),
            point(2.0, 0.0),
            point(0.0, 1.0),
            sweep * 0.5
        )
        .unwrap()
    );
    assert_eq!(commands[1].to, segment.to());
    assert_export_fields(&segment, point(2.0, 0.0), transform);

    let reverse = arc(-sweep);
    let commands = reverse
        .world_arc_commands(point(2.0, 0.0), transform)
        .unwrap();
    assert!(commands.iter().all(|c| !c.large_arc && !c.sweep));
    assert_export_fields(&reverse, point(2.0, 0.0), transform);
}

#[test]
fn invalid_endpoints_and_non_arc_commands_are_refused() {
    let mut segment = arc(std::f64::consts::FRAC_PI_2);
    let transform = CurveTransform::default();
    assert!(
        segment
            .world_arc_commands(point(3.0, 0.0), transform)
            .is_err()
    );
    let CurveSegment::Arc { to, .. } = &mut segment else {
        unreachable!()
    };
    *to = point(0.0, 2.0);
    assert!(
        segment
            .world_arc_commands(point(2.0, 0.0), transform)
            .is_err()
    );
    assert!(segment.svg_command(point(2.0, 0.0), transform).is_err());
    assert_eq!(
        CurveSegment::Line {
            to: point(1.0, 0.0)
        }
        .world_arc_commands(point(0.0, 0.0), transform),
        Err(CurveError::InvalidGeometry)
    );
}

fn quarter() -> CurveSegment {
    let mut segment = arc(std::f64::consts::FRAC_PI_2);
    let CurveSegment::Arc { to, .. } = &mut segment else {
        unreachable!()
    };
    *to = point(0.0, 1.0);
    segment
}

fn staged_cubic_at(group: crate::native_uniform::CubicGroup, t: f64) -> Point {
    let mut p = group
        .controls
        .map(|p| point(f64::from(p.x), f64::from(p.y)));
    for remaining in (1..=3).rev() {
        for i in 0..remaining {
            p[i] = point(
                (1.0 - t) * p[i].x + t * p[i + 1].x,
                (1.0 - t) * p[i].y + t * p[i + 1].y,
            );
        }
    }
    p[0]
}

#[test]
fn active_arc_conversion_bound_covers_independent_dense_parameter_comparison() {
    let geometry = CurveGeometry {
        start: point(2.0, 0.0),
        segments: vec![quarter()],
    };
    for transform in [
        CurveTransform::default(),
        CurveTransform {
            scale_x: 1.7,
            scale_y: 0.8,
            skew_x: 0.3,
            translate_x: 20.0,
            ..CurveTransform::default()
        },
    ] {
        let result = canonical_native_polyline(&geometry, transform, false).unwrap();
        assert!(matches!(
            result.policy,
            CurveSamplingPolicy::CanonicalWorldNativeUniformV2
                | CurveSamplingPolicy::CanonicalWorldNativeSpacedV2
        ));
        let count = result.staged_groups.len();
        assert!(count >= 1);
        let mut observed = 0.0_f64;
        for (index, group) in result.staged_groups.iter().enumerate() {
            for k in 0..=2048 {
                let t = k as f64 / 2048.0;
                let theta = std::f64::consts::FRAC_PI_2 * (index as f64 + t) / count as f64;
                let ideal = transform
                    .apply(point(2.0 * theta.cos(), theta.sin()))
                    .unwrap();
                let actual = staged_cubic_at(*group, t);
                observed = observed.max((ideal.x - actual.x).hypot(ideal.y - actual.y));
            }
        }
        assert!(observed > 0.0);
        assert!(observed <= result.max_source_conversion_mm);
        assert_eq!(result.raw_points_mm.len(), result.ideal_points_mm.len());
        // Ideal samples remain on the original ellipse, not on an ideal cubic.
        if transform == CurveTransform::default() {
            for p in result.ideal_points_mm {
                assert!((p.x * p.x / 4.0 + p.y * p.y - 1.0).abs() < 1e-12);
            }
        }
    }
}

#[test]
fn after_arc_commands_keep_stored_start_and_distinct_parser_cursor() {
    let from = point(2.0, 0.0);
    let geometry = CurveGeometry {
        start: from,
        segments: vec![quarter()],
    };
    let only = canonical_native_polyline(&geometry, CurveTransform::default(), false).unwrap();
    let stored = only.staged_groups.last().unwrap().controls[3];
    let cursor = canonical_staged(point(0.0, 1.0)).unwrap();
    assert_ne!(
        stored, cursor,
        "fixture must expose native trig endpoint drift"
    );
    let next = [
        CurveSegment::Line {
            to: point(3.0, 2.0),
        },
        CurveSegment::Quadratic {
            control: point(1.0, 3.0),
            to: point(3.0, 2.0),
        },
        CurveSegment::Cubic {
            control1: point(1.0, 3.0),
            control2: point(2.0, 3.0),
            to: point(3.0, 2.0),
        },
    ];
    for segment in next {
        let mut extended = geometry.clone();
        extended.segments.push(segment.clone());
        let result = canonical_native_polyline(&extended, CurveTransform::default(), true).unwrap();
        assert!(
            result
                .staged_groups
                .windows(2)
                .all(|p| p[0].controls[3] == p[1].controls[0])
        );
        let appended = result.staged_groups[only.staged_groups.len()];
        assert_eq!(appended.controls[0], stored);
        let endpoint = canonical_staged(segment.to()).unwrap();
        match segment {
            CurveSegment::Line { .. } => {
                assert_eq!(
                    appended.controls[1].x,
                    stored.x + (endpoint.x - stored.x) / 3.0_f32
                );
                assert_eq!(
                    appended.controls[1].y,
                    stored.y + (endpoint.y - stored.y) / 3.0_f32
                );
            }
            CurveSegment::Quadratic { control, .. } => {
                let q = canonical_staged(control).unwrap();
                assert_eq!(
                    appended.controls[1].x,
                    cursor.x + (q.x - cursor.x) * (2.0_f32 / 3.0)
                );
                assert_eq!(
                    appended.controls[1].y,
                    cursor.y + (q.y - cursor.y) * (2.0_f32 / 3.0)
                );
            }
            CurveSegment::Cubic { control1, .. } => {
                assert_eq!(appended.controls[1], canonical_staged(control1).unwrap());
            }
            _ => unreachable!(),
        }
        assert_eq!(
            result.staged_groups.last().unwrap().controls[3],
            canonical_staged(from).unwrap()
        );
    }
    let closed = canonical_native_polyline(&geometry, CurveTransform::default(), true).unwrap();
    let z = closed.staged_groups.last().unwrap();
    assert_eq!(z.controls[0], stored);
    assert_eq!(z.controls[3], canonical_staged(from).unwrap());
}

#[test]
fn primitive_ellipse_uses_left_start_two_large_sweep_halves_and_separate_z() {
    use crate::native_arc::{ArcToken, append_arc};
    let result = canonical_native_primitive_ellipse(2.0, 1.0, CurveTransform::default()).unwrap();
    let first = canonical_staged(point(-2.0, 0.0)).unwrap();
    assert_eq!(result.staged_groups[0].controls[0], first);
    let mut cursor = first;
    let mut stored = first;
    let mut expected = Vec::new();
    for to in [point(2.0, 0.0), point(-2.0, 0.0)] {
        let expansion = append_arc(
            cursor,
            stored,
            ArcToken {
                rx: 2.0,
                ry: 1.0,
                rotation_degrees: 0.0,
                large_arc: true,
                sweep: true,
                to: canonical_staged(to).unwrap(),
            },
        )
        .unwrap();
        cursor = expansion.cursor;
        stored = expansion.groups.last().unwrap().controls[3];
        expected.extend(expansion.groups);
    }
    assert_eq!(&result.staged_groups[..expected.len()], expected.as_slice());
    assert_eq!(result.staged_groups.len(), expected.len() + 1);
    let close = result.staged_groups.last().unwrap();
    assert_eq!(close.controls[0], stored);
    assert_eq!(close.controls[3], first);
}

#[test]
fn conversion_bound_covers_scale_eccentricity_small_angles_and_radius_correction() {
    // These are analytic source arcs, independently evaluated with sin/cos
    // and a de Casteljau cubic below, not points generated by the bound grid.
    let cases = [
        (1e-7, 2e-7, 0.0, 1.2, point(0.0, 0.0)), // native radius-degenerate L
        (1e6, 4e5, 0.0, 1.7, point(0.0, 0.0)),
        (100.0, 0.01, 0.0, 1.2, point(0.0, 0.0)),
        (100.0, 100.0, 0.0, 0.0015, point(0.0, 0.0)), // tangent series branch
        (0.1, 0.1, 0.0, std::f64::consts::PI, point(1e6, 1e6)), // f32 chord enlarges radius
        (8.0, 15.0, 0.3, -2.2, point(0.125, -0.375)),
    ];
    for (rx, ry, start, sweep, center) in cases {
        let at = |theta: f64| point(center.x + rx * theta.cos(), center.y + ry * theta.sin());
        let from = at(start);
        let geometry = CurveGeometry {
            start: from,
            segments: vec![CurveSegment::Arc {
                center,
                axis_u: point(rx, 0.0),
                axis_v: point(0.0, ry),
                start_angle: start,
                sweep_angle: sweep,
                to: at(start + sweep),
            }],
        };
        let result = canonical_native_polyline(&geometry, CurveTransform::default(), false)
            .unwrap_or_else(|error| panic!("rx={rx} ry={ry} sweep={sweep}: {error:?}"));
        let count = result.staged_groups.len();
        let mut dense_max = 0.0_f64;
        for (index, group) in result.staged_groups.iter().enumerate() {
            for k in 0..=4096 {
                let t = k as f64 / 4096.0;
                let theta = start + sweep * (index as f64 + t) / count as f64;
                let a = at(theta);
                let c = staged_cubic_at(*group, t);
                dense_max = dense_max.max((a.x - c.x).hypot(a.y - c.y));
            }
        }
        assert!(
            dense_max <= result.max_source_conversion_mm,
            "rx={rx} ry={ry} sweep={sweep}: dense={dense_max} bound={}",
            result.max_source_conversion_mm
        );
        assert!(result.max_source_conversion_mm.is_finite());
        if rx == 0.1 {
            // Input rounding really forces a different radius; this fixture
            // cannot pass a zero-conversion-error assertion.
            assert!(dense_max > 0.01);
        }
    }
}

#[test]
fn arc_expansion_budget_is_checked_after_conversion_and_before_return() {
    let from = point(2.0, 0.0);
    let mut segments = Vec::new();
    for i in 0..MAX_CURVE_SEGMENTS / 2 + 1 {
        let angle = (i % 4) as f64 * std::f64::consts::FRAC_PI_2;
        let next_angle = angle + std::f64::consts::FRAC_PI_2;
        segments.push(CurveSegment::Arc {
            center: point(0.0, 0.0),
            axis_u: point(2.0, 0.0),
            axis_v: point(0.0, 2.0),
            start_angle: angle,
            sweep_angle: std::f64::consts::FRAC_PI_2,
            to: arc_point(
                point(0.0, 0.0),
                point(2.0, 0.0),
                point(0.0, 2.0),
                next_angle,
            )
            .unwrap(),
        });
    }
    assert_eq!(
        canonical_native_polyline(
            &CurveGeometry {
                start: from,
                segments
            },
            CurveTransform::default(),
            false
        ),
        Err(CanonicalSamplingRefusal::ResourceLimit)
    );
}

#[test]
fn extrema_membership_and_evaluation_use_the_same_turn() {
    use std::f64::consts::{FRAC_PI_2, PI, TAU};
    assert_eq!(
        angle_in_sweep(1.5 * PI, -FRAC_PI_2, FRAC_PI_2),
        Some(-FRAC_PI_2)
    );
    assert_eq!(angle_in_sweep(1.5 * PI, 0.0, -FRAC_PI_2), Some(-FRAC_PI_2));
    assert_eq!(angle_in_sweep(0.0, 1.5 * PI, PI), Some(TAU));
    assert_eq!(angle_in_sweep(0.0, FRAC_PI_2, -PI), Some(0.0));
    assert_eq!(angle_in_sweep(PI, -FRAC_PI_2, FRAC_PI_2), None);
    for (start_angle, sweep_angle, start, end) in [
        (-FRAC_PI_2, FRAC_PI_2, point(0.0, 0.0), point(10.0, 10.0)),
        (0.0, -FRAC_PI_2, point(10.0, 10.0), point(0.0, 0.0)),
    ] {
        let geometry = CurveGeometry {
            start,
            segments: vec![CurveSegment::Arc {
                center: point(0.0, 10.0),
                axis_u: point(10.0, 0.0),
                axis_v: point(0.0, 10.0),
                start_angle,
                sweep_angle,
                to: end,
            }],
        };
        let bounds = analytic_bounds(&geometry, CurveTransform::default()).unwrap();
        assert_eq!(
            bounds,
            CurveBounds {
                x: 0.0,
                y: 0.0,
                width: 10.0,
                height: 10.0
            }
        );
    }
}
