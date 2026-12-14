use super::*;

fn p(x: f32, y: f32) -> StagedPoint {
    StagedPoint { x, y }
}

fn halves(r: f32) -> [CubicGroup; 2] {
    let h = (f64::from(r) * 3.0_f64.sqrt() / 2.0) as f32;
    [
        CubicGroup {
            controls: [p(r, 0.0), p(r / 2.0, h), p(-r / 2.0, h), p(-r, 0.0)],
        },
        CubicGroup {
            controls: [p(-r, 0.0), p(-r / 2.0, -h), p(r / 2.0, -h), p(r, 0.0)],
        },
    ]
}

#[test]
fn accepted_fit_is_not_uniform_and_residual_rejection_is_distinct() {
    // Independent scalar source model: radius .2 max residual .054314;
    // radius 2 max residual .54314, against f32(.2), despite elliptic fits.
    assert_eq!(select(&halves(0.2)), Ok(Selection::SpacedCandidate));
    assert_eq!(
        select(&halves(2.0)),
        Ok(Selection::Uniform(UniformReason::ExcessiveResidual))
    );
    let points = halves(0.2)
        .iter()
        .flat_map(|g| {
            let mut points = g.controls.to_vec();
            points.push(point_at(g.controls, [0.125, 0.375, 0.375, 0.125]).unwrap());
            points
        })
        .collect::<Vec<_>>();
    let coefficients = fit(&points).unwrap().unwrap();
    assert!((coefficients[0] - 24.130002415993722).abs() < 1e-10);
    assert!((coefficients[2] - 29.92998330867878).abs() < 1e-10);
    assert!(coefficients[1].abs() < 1e-12);
}

#[test]
fn invalid_work_and_arithmetic_never_masquerade_as_native_false() {
    assert_eq!(select(&[]), Err(Unqualified::ResourceLimit));
    assert_eq!(
        select(&vec![halves(0.2)[0]; MAX_NATIVE_SEGMENTS + 1]),
        Err(Unqualified::ResourceLimit)
    );
    let mut groups = halves(0.2);
    groups[1].controls[0].x = 7.0;
    assert_eq!(select(&groups), Err(Unqualified::InvalidContour));
    groups[0].controls[1].x = f32::NAN;
    assert_eq!(select(&groups), Err(Unqualified::Arithmetic));
    assert_eq!(
        residual([f64::INFINITY; 5], p(1.0, 1.0)),
        Err(Unqualified::Arithmetic)
    );
}

#[test]
fn pivot_floor_is_strict_and_elimination_skip_is_preserved() {
    let identity = || {
        let mut a = [[0.0; 5]; 5];
        for (i, row) in a.iter_mut().enumerate() {
            row[i] = 1.0;
        }
        a
    };
    let mut a = identity();
    a[4][4] = f64::from_bits(PIVOT_FLOOR.to_bits() - 1);
    assert_eq!(solve(a, [1.0; 5]), Ok(None));
    a[4][4] = PIVOT_FLOOR;
    assert_eq!(solve(a, [1.0; 5]).unwrap().unwrap()[4], 1.0 / PIVOT_FLOOR);
    let mut a = identity();
    a[1][0] = PIVOT_FLOOR / 2.0;
    assert_eq!(solve(a, [1.0; 5]).unwrap().unwrap()[1], 1.0);
    a[1][0] = PIVOT_FLOOR;
    assert_eq!(solve(a, [1.0; 5]).unwrap().unwrap()[1], 1.0 - PIVOT_FLOOR);
    // Pivot row swap with first-maximum tie: both candidate magnitudes 2.
    let mut a = identity();
    a[0][0] = 0.0;
    a[1][0] = 2.0;
    a[2][0] = -2.0;
    a[0][1] = 1.0;
    assert_eq!(
        solve(a, [1.0, 3.0, -1.0, 1.0, 1.0]).unwrap(),
        Some([1.0; 5])
    );
}

#[test]
fn gradient_floor_uses_absolute_residual_below_and_normalized_at_equality() {
    let under = f64::from_bits(GRADIENT_FLOOR.to_bits() - 1);
    let over = f64::from_bits(GRADIENT_FLOOR.to_bits() + 1);
    assert_eq!(
        residual([0.0, 0.0, 0.0, under, 0.0], p(0.0, 0.0)).unwrap(),
        1.0
    );
    assert_eq!(
        residual([0.0, 0.0, 0.0, GRADIENT_FLOOR, 0.0], p(0.0, 0.0)).unwrap(),
        1.0 / GRADIENT_FLOOR
    );
    assert_eq!(
        residual([0.0, 0.0, 0.0, over, 0.0], p(0.0, 0.0)).unwrap(),
        1.0 / over
    );
}

#[test]
fn all_curved_arch_selects_uniform_and_matches_complete_original_sequence() {
    use crate::curves::{CurveGeometry, CurveSegment, CurveTransform, canonical_native_polyline};
    use crate::model::Point;
    let geometry = CurveGeometry {
        start: Point { x: 50.0, y: 50.0 },
        segments: vec![CurveSegment::Quadratic {
            control: Point { x: 60.0, y: 70.0 },
            to: Point { x: 70.0, y: 50.0 },
        }],
    };
    let result = canonical_native_polyline(&geometry, CurveTransform::default(), false).unwrap();
    let original = include_str!(
        "../../tests/fixtures/evidence/studio-discovery/native-curve-repeat/curve-generated.gcode"
    );
    let expected = original
        .lines()
        .filter_map(|line| {
            let (x, tail) = line.strip_prefix("G1X")?.split_once('Y')?;
            let y = tail.split(['S', 'F']).next()?;
            Some((x.parse::<f64>().unwrap(), y.parse::<f64>().unwrap()))
        })
        .take(174)
        .collect::<Vec<_>>();
    assert_eq!(expected.len(), 174);
    assert_eq!(result.raw_points_mm.len(), 175);
    for (point, (x, y)) in result.raw_points_mm.iter().skip(1).zip(expected) {
        assert!((point.x - 29.0 - x).abs() <= 0.00051 && (point.y - y).abs() <= 0.00051);
    }
}
