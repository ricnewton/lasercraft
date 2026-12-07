use super::*;
use serde_json::Value;

fn p(x: f32, y: f32) -> StagedPoint {
    StagedPoint { x, y }
}

fn group(a: StagedPoint, b: StagedPoint, c: StagedPoint, d: StagedPoint) -> CubicGroup {
    CubicGroup {
        controls: [a, b, c, d],
    }
}

fn transition() -> [CubicGroup; 2] {
    [
        group(p(50.0, 50.0), p(50.0, 50.0), p(70.0, 50.0), p(70.0, 50.0)),
        group(
            p(70.0, 50.0),
            p(70.0, 150.0),
            p(150.0, 50.0),
            p(150.0, 150.0),
        ),
    ]
}

fn frozen_transition() -> Value {
    serde_json::from_str(include_str!("../../tests/fixtures/evidence/studio-discovery/native-curve-transition-20261016/order/expected.json")).unwrap()
}

fn expected_points(value: &Value) -> Vec<StagedPoint> {
    value
        .as_array()
        .unwrap()
        .iter()
        .map(|v| p(v[0].as_f64().unwrap() as f32, v[1].as_f64().unwrap() as f32))
        .collect()
}

fn actual_g1(text: &str) -> Vec<(f64, f64)> {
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
fn complete_frozen_raw_transition_and_original_deduplicated_output() {
    let result = sample_uniform(&transition()).unwrap();
    let frozen = frozen_transition();
    let raw = &frozen["candidates"]["raw_uniform"];
    let expected = expected_points(&raw["source_world_f32"]);
    assert_eq!(
        result
            .raw_samples
            .iter()
            .map(|s| s.point)
            .collect::<Vec<_>>(),
        expected
    );
    assert_eq!(result.raw_samples.len(), 259);
    assert_eq!(
        result
            .segments
            .iter()
            .map(|s| s.straight_classified)
            .collect::<Vec<_>>(),
        [true, false]
    );
    assert_eq!(result.candidate_evaluations, 257);
    assert_eq!(result.raw_samples[1].kind, SampleKind::StraightEndpoint);
    assert_eq!(result.raw_samples[2].kind, SampleKind::CurvedSample);
    assert_eq!(result.raw_samples[1].point, result.raw_samples[2].point);
    assert_eq!(result.raw_samples[2].parameter_index, 0);
    assert_eq!(result.raw_samples[2].segment_index, 1);
    let mut emitted = result
        .raw_samples
        .iter()
        .map(|s| s.point)
        .collect::<Vec<_>>();
    emitted.dedup(); // Explicit qualified final-emission hypothesis; kernel stayed raw.
    assert_eq!(emitted.len(), 258);
    let expected_dedup =
        expected_points(&frozen["candidates"]["junction_deduplicated_uniform"]["source_world_f32"]);
    assert_eq!(emitted, expected_dedup);
    let mapped = emitted
        .into_iter()
        .skip(1)
        .map(|v| ((v.x - 29.0_f32) as f64, v.y as f64))
        .collect::<Vec<_>>();
    let original = actual_g1(include_str!(
        "../../tests/fixtures/evidence/studio-discovery/native-curve-transition-20261016/generated.txt"
    ));
    assert_eq!(original.len(), 257);
    assert_eq!(original.len(), mapped.len());
    for ((x, y), (expected_x, expected_y)) in original.into_iter().zip(mapped) {
        assert!((x - expected_x).abs() <= 0.00051);
        assert!((y - expected_y).abs() <= 0.00051);
    }
}

#[test]
fn original_arch_conditional_uniform_sequence_has_174_g1_points() {
    let controls = [
        p(50.0, 50.0),
        p(
            (50.0_f64 + 20.0 / 3.0) as f32,
            (50.0_f64 + 40.0 / 3.0) as f32,
        ),
        p(
            (70.0_f64 - 20.0 / 3.0) as f32,
            (50.0_f64 + 40.0 / 3.0) as f32,
        ),
        p(70.0, 50.0),
    ];
    let result = sample_uniform(&[CubicGroup { controls }]).unwrap();
    let original = actual_g1(include_str!(
        "../../tests/fixtures/evidence/studio-discovery/native-curve-repeat/curve-generated.gcode"
    ));
    assert_eq!(result.raw_samples.len() - 1, 174);
    assert_eq!(original.len(), 174);
    for (sample, (x, y)) in result.raw_samples.iter().skip(1).zip(original) {
        assert!((f64::from(sample.point.x - 29.0_f32) - x).abs() <= 0.00051);
        assert!((f64::from(sample.point.y) - y).abs() <= 0.00051);
    }
}

#[test]
fn strict_classifier_respects_short_chords_projected_axes_and_equality() {
    assert!(
        !is_straight(group(
            p(0.0, 0.0),
            p(0.0, 0.0),
            p(0.0003, 0.0),
            p(0.0005, 0.0)
        ))
        .unwrap()
    );
    assert!(is_straight(group(p(0.0, 0.0), p(2.5, 5.0), p(7.5, 15.0), p(10.0, 20.0))).unwrap());
    assert!(
        !is_straight(group(
            p(0.0, 0.0),
            p(2.502, 5.0),
            p(7.5, 15.0),
            p(10.0, 20.0)
        ))
        .unwrap()
    );
    assert!(
        is_straight(group(
            p(0.0, 0.0),
            p(2.5, 0.0009),
            p(7.5, 0.0009),
            p(10.0, 0.0)
        ))
        .unwrap()
    );
    assert!(
        !is_straight(group(
            p(0.0, 0.0),
            p(2.5, 0.00101_f32),
            p(7.5, 0.0),
            p(10.0, 0.0)
        ))
        .unwrap()
    );
    assert!(
        !is_straight(group(
            p(0.0, 0.0),
            p(2.5, 0.0),
            p(7.5, 0.00101_f32),
            p(10.0, 0.0)
        ))
        .unwrap()
    );
}

#[test]
fn threshold_float32_equality_and_next_representable_are_distinct() {
    let threshold = 0.1_f32;
    let next = f32::from_bits(threshold.to_bits() + 1);
    assert!(!exceeds_suppression(p(0.0, 0.0), p(threshold, 0.0)).unwrap());
    assert!(exceeds_suppression(p(0.0, 0.0), p(next, 0.0)).unwrap());
    assert!(exceeds_suppression(p(0.0, 0.0), p(0.0, -next)).unwrap());
    assert!(!exceeds_suppression(p(0.0, 0.0), p(-threshold, threshold)).unwrap());
}

#[test]
fn consecutive_straights_keep_initial_anchor_for_next_curve_i0() {
    let groups = [
        group(p(0.0, 0.0), p(0.0, 0.0), p(10.0, 0.0), p(10.0, 0.0)),
        group(p(10.0, 0.0), p(10.0, 0.0), p(20.0, 0.0), p(20.0, 0.0)),
        group(p(20.0, 0.0), p(20.0, 20.0), p(30.0, 0.0), p(30.0, 20.0)),
    ];
    let result = sample_uniform(&groups).unwrap();
    assert_eq!(result.raw_samples[0].point, p(0.0, 0.0));
    assert_eq!(result.raw_samples[1].point, p(10.0, 0.0));
    assert_eq!(result.raw_samples[2].point, p(20.0, 0.0));
    assert_eq!(result.raw_samples[3].point, p(20.0, 0.0));
    assert_eq!(
        (
            result.raw_samples[3].segment_index,
            result.raw_samples[3].parameter_index
        ),
        (2, 0)
    );
}

fn dense_cubic(group: CubicGroup, t: f64) -> (f64, f64) {
    // Independent de Casteljau evaluator, never the kernel's Bernstein path.
    let mut q = group.controls.map(|v| (f64::from(v.x), f64::from(v.y)));
    for count in (1..=3).rev() {
        for i in 0..count {
            q[i] = (
                (1.0 - t) * q[i].0 + t * q[i + 1].0,
                (1.0 - t) * q[i].1 + t * q[i + 1].1,
            );
        }
    }
    q[0]
}

fn distance_to_chord(point: (f64, f64), a: StagedPoint, b: StagedPoint) -> f64 {
    let (ax, ay) = (f64::from(a.x), f64::from(a.y));
    let (dx, dy) = (f64::from(b.x) - ax, f64::from(b.y) - ay);
    let denom = dx * dx + dy * dy;
    let fraction = if denom == 0.0 {
        0.0
    } else {
        (((point.0 - ax) * dx + (point.1 - ay) * dy) / denom).clamp(0.0, 1.0)
    };
    (point.0 - (ax + fraction * dx)).hypot(point.1 - (ay + fraction * dy))
}

fn dense_bound_check(group: CubicGroup) -> SegmentApproximation {
    let result = sample_uniform(&[group]).unwrap();
    let segment = result.segments[0];
    let mut previous = (0usize, group.controls[0]);
    for sample in result.raw_samples.iter().skip(1) {
        let end = usize::from(sample.parameter_index);
        for k in 0..=64 {
            let t = (previous.0 as f64 + (end - previous.0) as f64 * k as f64 / 64.0) / 256.0;
            let exact = dense_cubic(group, t);
            let distance = distance_to_chord(exact, previous.1, sample.point);
            assert!(
                distance
                    <= segment.max_chord_error_mm
                        + segment.numeric_allowance_mm
                        + segment.max_sample_f32_rounding_mm
                        + 1e-9,
                "distance {distance} exceeded staged bound {segment:?} at t={t}"
            );
        }
        previous = (end, sample.point);
    }
    segment
}

#[test]
fn actual_retained_gaps_and_straight_excursion_have_dense_falsification_checks() {
    let suppressed = dense_bound_check(group(p(0.0, 0.0), p(0.0, 1.0), p(1.0, 1.0), p(1.0, 0.0)));
    assert!(!suppressed.straight_classified);
    assert!(suppressed.max_retained_parameter_gap > 1.0 / 256.0);
    assert!(suppressed.max_chord_error_mm > 6.0 / (8.0 * 256.0 * 256.0));
    let tangent_excursion = dense_bound_check(group(
        p(0.0, 0.0),
        p(-100.0, 0.0005),
        p(100.0, 0.0005),
        p(10.0, 0.0),
    ));
    assert!(tangent_excursion.straight_classified);
    assert_eq!(tangent_excursion.max_retained_parameter_gap, 1.0);
    assert!(tangent_excursion.max_chord_error_mm > 10.0);
}

#[test]
fn finite_contiguity_work_and_raw_output_caps_refuse_atomically() {
    assert_eq!(sample_uniform(&[]), Err(NativeUniformError::Empty));
    assert_eq!(
        sample_uniform(&[group(
            p(0.0, 0.0),
            p(f32::NAN, 0.0),
            p(1.0, 0.0),
            p(2.0, 0.0)
        )]),
        Err(NativeUniformError::NonFinite)
    );
    assert_eq!(
        sample_uniform(&[
            group(p(0.0, 0.0), p(0.0, 1.0), p(1.0, 1.0), p(2.0, 0.0)),
            group(p(3.0, 0.0), p(3.0, 1.0), p(4.0, 1.0), p(5.0, 0.0))
        ]),
        Err(NativeUniformError::NonContiguous)
    );
    let repeated = group(p(0.0, 0.0), p(0.0, 1.0), p(1.0, 1.0), p(0.0, 0.0));
    assert_eq!(
        sample_uniform(&vec![repeated; 1021]),
        Err(NativeUniformError::ResourceLimit)
    );
    let many = (0..260)
        .map(|i| {
            let base = i as f32 * 100.0;
            group(
                p(base, base),
                p(base, base + 100.0),
                p(base + 100.0, base),
                p(base + 100.0, base + 100.0),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        sample_uniform(&many),
        Err(NativeUniformError::ResourceLimit)
    );
}

#[test]
fn staged_control_conversion_bound_is_separate() {
    let staged = group(p(0.0, 0.0), p(1.0, 2.0), p(3.0, 4.0), p(5.0, 6.0));
    let original = [[0.0, 0.0], [1.0001, 2.0], [3.0, 4.0002], [5.0, 6.0]];
    let bound = control_conversion_displacement(&original, staged).unwrap();
    assert!((bound - 0.0002).abs() < 1e-12);
    assert_eq!(
        sample_uniform(&[staged])
            .unwrap()
            .input_control_conversion_error_mm,
        None
    );
}
