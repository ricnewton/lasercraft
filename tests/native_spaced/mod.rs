use super::*;
use serde_json::Value;

fn p(x: f32, y: f32) -> StagedPoint {
    StagedPoint { x, y }
}

fn g(a: StagedPoint, b: StagedPoint, c: StagedPoint, d: StagedPoint) -> CubicGroup {
    CubicGroup {
        controls: [a, b, c, d],
    }
}

fn frozen_groups() -> Vec<CubicGroup> {
    let frozen: Value = serde_json::from_str(include_str!(
        "../../tests/fixtures/evidence/studio-discovery/native-spaced-accepted-20261016/order/expected.json"
    ))
    .unwrap();
    frozen["staged_world_f32_groups"]
        .as_array()
        .unwrap()
        .iter()
        .map(|group| {
            let controls = group
                .as_array()
                .unwrap()
                .iter()
                .map(|point| {
                    p(
                        point[0].as_f64().unwrap() as f32,
                        point[1].as_f64().unwrap() as f32,
                    )
                })
                .collect::<Vec<_>>();
            CubicGroup {
                controls: controls.try_into().unwrap(),
            }
        })
        .collect()
}

fn dense(group: CubicGroup, t: f64) -> Point {
    // Independent de Casteljau evaluator, separate from kernel Bernstein.
    let mut q = group
        .controls
        .map(|v| Point::new(f64::from(v.x), f64::from(v.y)));
    for count in (1..=3).rev() {
        for i in 0..count {
            q[i] = Point::new(
                (1.0 - t) * q[i].x + t * q[i + 1].x,
                (1.0 - t) * q[i].y + t * q[i + 1].y,
            );
        }
    }
    q[0]
}

fn finite_chord_distance(q: Point, a: StagedPoint, b: StagedPoint) -> f64 {
    let a = as_point(a);
    let b = as_point(b);
    let v = b - a;
    let sq = v.hypot2();
    let t = if sq == 0.0 {
        0.0
    } else {
        ((q - a).dot(v) / sq).clamp(0.0, 1.0)
    };
    (q - (a + v * t)).hypot()
}

fn original_g1(text: &str) -> Vec<(f64, f64)> {
    text.lines()
        .filter_map(|line| {
            let tail = line.strip_prefix("G1X")?;
            let (x, tail) = tail.split_once('Y')?;
            let y = tail.split(['S', 'F']).next()?;
            Some((x.parse().unwrap(), y.parse().unwrap()))
        })
        .collect()
}

#[test]
fn accepted_conic_source_model_points_lengths_and_parameters() {
    let frozen: Value = serde_json::from_str(include_str!(
        "../../tests/fixtures/evidence/studio-discovery/native-spaced-accepted-20261016/order/expected.json"
    ))
    .unwrap();
    let actual = sample_spaced(&frozen_groups()).unwrap();
    let expected = &frozen["variants"]["spaced_raw"];
    assert_eq!(actual.raw_samples.len(), 12);
    assert_eq!(
        actual.raw_samples.len(),
        expected["raw_world_f32"].as_array().unwrap().len()
    );
    assert_eq!(actual.actual_step, Some(0.1_f32));
    assert_eq!(actual.straight_classified, [false, false]);
    for (sample, (point, param)) in actual.raw_samples.iter().zip(
        expected["raw_world_f32"]
            .as_array()
            .unwrap()
            .iter()
            .zip(expected["params"].as_array().unwrap()),
    ) {
        assert_eq!(
            sample.point,
            p(
                point[0].as_f64().unwrap() as f32,
                point[1].as_f64().unwrap() as f32
            )
        );
        assert_eq!(sample.segment_index, param[0].as_u64().unwrap() as usize);
        assert!((sample.parameter - param[1].as_f64().unwrap()).abs() <= 1e-12);
    }
    for (actual, expected) in actual.segment_lengths.iter().zip(
        frozen["spaced_contract"]["segment_lengths_double"]
            .as_array()
            .unwrap(),
    ) {
        assert!((actual - expected.as_f64().unwrap()).abs() <= 1e-12);
    }
    assert!(
        (actual.total_length
            - frozen["spaced_contract"]["total_length_double"]
                .as_f64()
                .unwrap())
        .abs()
            <= 1e-12
    );
    assert_eq!(actual.max_sample_f32_rounding_mm, 0.0);

    let original = include_str!(
        "../../tests/fixtures/evidence/studio-discovery/native-spaced-accepted-20261016/generated.txt"
    );
    let g1 = original_g1(original);
    assert_eq!(g1.len(), 11);
    assert_eq!(
        original
            .lines()
            .filter(|line| line.starts_with("G0X"))
            .count(),
        2
    );
    assert_eq!(
        original.lines().filter(|line| *line == "G0Z0.000").count(),
        1
    );
    assert_eq!(
        original
            .lines()
            .filter(|line| line.contains("S10F1200"))
            .count(),
        1
    );
    for ((x, y), sample) in g1.into_iter().zip(actual.raw_samples.iter().skip(1)) {
        assert!((x - f64::from(sample.point.x)).abs() <= 0.00051);
        assert!((y - f64::from(sample.point.y)).abs() <= 0.00051);
    }
}

#[test]
fn strict_prefix_ownership_zero_group_and_actual_bisection_parameter() {
    let straight = g(
        p(0.0, 0.0),
        p(1.0 / 3.0, 0.0),
        p(2.0 / 3.0, 0.0),
        p(1.0, 0.0),
    );
    let next = g(
        p(1.0, 0.0),
        p(4.0 / 3.0, 0.0),
        p(5.0 / 3.0, 0.0),
        p(2.0, 0.0),
    );
    let boundary = sample_with_limits(
        &[straight, next],
        1.0,
        DERIVATIVE_LIMIT,
        MAX_PROCESSING_POINTS,
    )
    .unwrap();
    assert_eq!(
        (
            boundary.raw_samples[1].segment_index,
            boundary.raw_samples[1].parameter
        ),
        (0, 1.0)
    );
    let zero = g(p(0.0, 0.0), p(0.0, 0.0), p(0.0, 0.0), p(0.0, 0.0));
    let after = g(p(0.0, 0.0), p(0.0, 1.0), p(1.0, 1.0), p(1.0, 0.0));
    let got =
        sample_with_limits(&[zero, after], 0.2, DERIVATIVE_LIMIT, MAX_PROCESSING_POINTS).unwrap();
    assert_eq!(got.prefix_lengths[0], got.prefix_lengths[1]);
    assert_eq!(got.raw_samples[1].segment_index, 1);
    let oracle = sample_spaced(&frozen_groups()).unwrap();
    assert_eq!(oracle.raw_samples[5].segment_index, 0);
    assert!(oracle.raw_samples[5].parameter < 1.0);
    assert!(oracle.raw_samples[5].parameter > 0.999999);
}

#[test]
fn endpoint_suppression_and_append_are_strict_float32() {
    let near = g(
        p(0.0, 0.0),
        p(0.0, 0.0),
        p(STEP_FLOOR, 0.0),
        p(STEP_FLOOR, 0.0),
    );
    let result =
        sample_with_limits(&[near], 10.0, DERIVATIVE_LIMIT, MAX_PROCESSING_POINTS).unwrap();
    assert_eq!(result.raw_samples.len(), 1);
    assert!(result.max_chord_error_mm >= 0.0);
    let above = f32::from_bits(STEP_FLOOR.to_bits() + 1);
    let above_group = g(p(0.0, 0.0), p(0.0, 0.0), p(above, 0.0), p(above, 0.0));
    assert_eq!(
        sample_with_limits(
            &[above_group],
            10.0,
            DERIVATIVE_LIMIT,
            MAX_PROCESSING_POINTS
        )
        .unwrap()
        .raw_samples
        .len(),
        2
    );
    let far = g(p(0.0, 0.0), p(0.0, 0.0), p(1.0, 0.0), p(1.0, 0.0));
    let result = sample_with_limits(&[far], 10.0, DERIVATIVE_LIMIT, MAX_PROCESSING_POINTS).unwrap();
    assert_eq!(result.raw_samples.len(), 2);
    assert_eq!(result.raw_samples[1].parameter, 1.0);
}

#[test]
fn retains_duplicate_float32_samples_at_large_coordinates() {
    let base = 10_000_000.0_f32;
    let group = g(
        p(base, base),
        p(base, base),
        p(base + 1.0, base + 1.0),
        p(base + 1.0, base + 1.0),
    );
    let got = sample_spaced(&[group]).unwrap();
    assert!(
        got.raw_samples
            .windows(2)
            .any(|pair| pair[0].point == pair[1].point && pair[0].parameter < pair[1].parameter)
    );
}

#[test]
fn crossed_joint_and_coincident_chord_hulls_cover_dense_geometry() {
    let groups = [
        g(p(0.0, 0.0), p(0.0, 12.0), p(10.0, 12.0), p(10.0, 0.0)),
        g(p(10.0, 0.0), p(10.0, -12.0), p(20.0, -12.0), p(20.0, 0.0)),
        g(p(20.0, 0.0), p(20.0, 12.0), p(0.0, 12.0), p(0.0, 0.0)),
    ];
    let samples = [
        SpacedSample {
            point: p(0.0, 0.0),
            segment_index: 0,
            parameter: 0.0,
        },
        SpacedSample {
            point: p(0.0, 0.0),
            segment_index: 2,
            parameter: 1.0,
        },
    ];
    let (hull, allowance) = bound(&groups, &samples).unwrap();
    assert!(hull > 20.0); // Endpoint-only and a single-segment bound would miss this.
    for group in groups {
        for k in 0..=1024 {
            let q = dense(group, k as f64 / 1024.0);
            assert!(
                finite_chord_distance(q, samples[0].point, samples[1].point) <= hull + allowance
            );
        }
    }
    assert_eq!(
        finite_chord_distance(dense(groups[0], 0.0), p(0.0, 0.0), p(0.0, 0.0)),
        0.0
    );
}

#[test]
fn omitted_tail_and_single_point_output_bound_returning_curve() {
    let returning = g(p(0.0, 0.0), p(100.0, 0.0), p(-100.0, 0.0), p(0.00001, 0.0));
    let result = sample_with_limits(
        &[returning],
        1000.0,
        DERIVATIVE_LIMIT,
        MAX_PROCESSING_POINTS,
    )
    .unwrap();
    assert_eq!(result.raw_samples.len(), 1);
    assert!(result.max_chord_error_mm > 99.0);
    let mut dense_max = 0.0_f64;
    for k in 0..=4096 {
        dense_max = dense_max.max(finite_chord_distance(
            dense(returning, k as f64 / 4096.0),
            p(0.0, 0.0),
            p(0.0, 0.0),
        ));
    }
    assert!(dense_max > 20.0);
    assert!(dense_max <= result.max_chord_error_mm + result.max_numeric_allowance_mm);
    assert!(dense_max > f64::from(STEP_FLOOR) * 2.0_f64.sqrt());
}

#[test]
fn finite_segment_distance_catches_collinear_overshoot() {
    let overshoot = g(p(0.0, 0.0), p(100.0, 0.0), p(100.0, 0.0), p(1.0, 0.0));
    let a = SpacedSample {
        point: p(0.0, 0.0),
        segment_index: 0,
        parameter: 0.0,
    };
    let b = SpacedSample {
        point: p(1.0, 0.0),
        segment_index: 0,
        parameter: 1.0,
    };
    let limit = interval_bound(
        &[overshoot],
        a,
        b,
        Line::new(as_point(a.point), as_point(b.point)),
    )
    .unwrap();
    assert!(limit >= 99.0); // Infinite-line distance would be zero.
    for k in 0..=1024 {
        assert!(
            finite_chord_distance(dense(overshoot, k as f64 / 1024.0), a.point, b.point) <= limit
        );
    }
}

#[test]
fn guards_are_atomic_and_location_validation_rejects_regression() {
    let curve = g(p(0.0, 0.0), p(0.0, 1.0), p(1.0, 1.0), p(1.0, 0.0));
    assert_eq!(
        sample_with_limits(&[curve], 0.1, 0, MAX_PROCESSING_POINTS),
        Err(Error::ResourceLimit)
    );
    assert_eq!(
        sample_with_limits(&[curve], 0.1, DERIVATIVE_LIMIT, 1),
        Err(Error::ResourceLimit)
    );
    assert_eq!(sample_spaced(&[]), Err(Error::Empty));
    let disconnected = g(p(2.0, 0.0), p(2.0, 1.0), p(3.0, 1.0), p(3.0, 0.0));
    assert_eq!(
        sample_spaced(&[curve, disconnected]),
        Err(Error::NonContiguous)
    );
    let nonfinite = g(p(0.0, 0.0), p(f32::NAN, 0.0), p(1.0, 1.0), p(1.0, 0.0));
    assert_eq!(sample_spaced(&[nonfinite]), Err(Error::NonFinite));
    let a = SpacedSample {
        point: p(0.0, 0.0),
        segment_index: 0,
        parameter: 0.8,
    };
    let b = SpacedSample {
        point: p(1.0, 0.0),
        segment_index: 0,
        parameter: 0.2,
    };
    assert_eq!(
        interval_bound(
            &[curve],
            a,
            b,
            Line::new(as_point(a.point), as_point(b.point))
        ),
        Err(Error::Arithmetic)
    );
}
