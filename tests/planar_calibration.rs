use lasercraft::{
    planar_calibration::{CalibrationError, derive_trial_offset},
    score::TranslationProvenance,
};

const POINTS: [[f64; 3]; 2] = [[-0.6, -0.8, 29.0], [-0.1, -0.9, 6.0]];

#[test]
fn observed_points_produce_signed_offsets_without_claiming_physical_calibration() {
    let middle = derive_trial_offset(POINTS, 17.5).unwrap();
    assert_eq!(middle.translation.x_offset_mm, 28.65);
    assert_eq!(middle.translation.y_offset_mm, -0.85);
    assert_eq!(
        middle.translation.provenance,
        TranslationProvenance::ExplicitOfflineTranslation
    );
    assert_eq!(middle.points, POINTS);
    assert_eq!(middle.distance_mm, 17.5);
    assert_eq!(
        derive_trial_offset([POINTS[1], POINTS[0]], 17.5)
            .unwrap()
            .translation,
        middle.translation
    );
}

#[test]
fn endpoints_use_exact_records_and_crosshair_sign() {
    let first = derive_trial_offset(POINTS, 29.0).unwrap();
    assert_eq!(first.interpolated_xy, [-0.6, -0.8]);
    assert_eq!(first.translation.x_offset_mm, 28.4);
    let second = derive_trial_offset(POINTS, 6.0).unwrap();
    assert_eq!(second.interpolated_xy, [-0.1, -0.9]);
    assert_eq!(second.translation.x_offset_mm, 28.9);
}

#[test]
fn invalid_or_unqualified_inputs_never_fall_back_to_fixture_offsets() {
    assert_eq!(
        derive_trial_offset([[0.0; 3]; 2], 10.0),
        Err(CalibrationError::EqualPointHeights)
    );
    for d in [0.0, -1.0, 34.0, f64::NAN, f64::INFINITY] {
        assert_eq!(
            derive_trial_offset(POINTS, d),
            Err(CalibrationError::InvalidDistance)
        );
    }
    for d in [5.9, 29.1] {
        assert_eq!(
            derive_trial_offset(POINTS, d),
            Err(CalibrationError::OutsideObservedInterval)
        );
    }
    for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        for axis in 0..3 {
            let mut points = POINTS;
            points[0][axis] = value;
            assert_eq!(
                derive_trial_offset(points, 17.5),
                Err(CalibrationError::InvalidPoint)
            );
        }
    }
}

#[test]
fn arithmetic_overflow_is_rejected() {
    assert_eq!(
        derive_trial_offset([[f64::MAX, 0.0, 6.0], [-f64::MAX, 0.0, 29.0]], 17.5),
        Err(CalibrationError::Arithmetic)
    );
}
