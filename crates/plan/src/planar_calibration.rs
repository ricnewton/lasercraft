//! Source-derived planar laser offset arithmetic for an attended trial.
//! This performs no reads and does not establish units, origin or physical
//! calibration. The caller must associate both points with the reviewed device.

use crate::score::PlanarTranslation;
use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CalibrationError {
    InvalidPoint,
    InvalidDistance,
    EqualPointHeights,
    OutsideObservedInterval,
    Arithmetic,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct DerivedPlanarOffset {
    pub points: [[f64; 3]; 2],
    pub distance_mm: f64,
    pub interpolated_xy: [f64; 2],
    /// Explicit offline translation; physical alignment remains unverified.
    pub translation: PlanarTranslation,
}

/// The trial requires nonzero Distance within both the local 0..33 input range
/// and the observed Z interval. Studio's extrapolation/fallback is not admitted.
pub fn derive_trial_offset(
    points: [[f64; 3]; 2],
    distance_mm: f64,
) -> Result<DerivedPlanarOffset, CalibrationError> {
    if !points.iter().flatten().all(|v| v.is_finite()) {
        return Err(CalibrationError::InvalidPoint);
    }
    if !distance_mm.is_finite() || distance_mm <= 0.0 || distance_mm > 33.0 {
        return Err(CalibrationError::InvalidDistance);
    }
    let [first, second] = points;
    if first[2] == second[2] {
        return Err(CalibrationError::EqualPointHeights);
    }
    if !(first[2].min(second[2])..=first[2].max(second[2])).contains(&distance_mm) {
        return Err(CalibrationError::OutsideObservedInterval);
    }
    let xy = if distance_mm == first[2] {
        [first[0], first[1]]
    } else if distance_mm == second[2] {
        [second[0], second[1]]
    } else {
        // Preserve the source's division-before-multiplication order.
        [0, 1].map(|axis| {
            (second[axis] - first[axis]) / (second[2] - first[2]) * (distance_mm - first[2])
                + first[axis]
        })
    };
    if !xy.iter().all(|v| v.is_finite()) {
        return Err(CalibrationError::Arithmetic);
    }
    // Source red-cross displacement is (-29, 0); emitted XY subtracts this
    // resulting signed translation, rather than adding it to the artwork.
    let translation =
        PlanarTranslation::explicit_offline(fixed_three(xy[0] + 29.0)?, fixed_three(xy[1])?);
    Ok(DerivedPlanarOffset {
        points,
        distance_mm,
        interpolated_xy: xy,
        translation,
    })
}

// Number(value.toFixed(3)) for finite values below the JS exponential threshold.
// Round the exact binary fraction: multiplying a float by 1000 first would
// introduce a second rounding, while Rust formatting uses a different tie rule.
fn fixed_three(value: f64) -> Result<f64, CalibrationError> {
    if !value.is_finite() || value.abs() >= 1e21 {
        return Err(CalibrationError::Arithmetic);
    }
    let bits = value.abs().to_bits();
    let exponent = ((bits >> 52) & 0x7ff) as i32;
    let fraction = bits & ((1u64 << 52) - 1);
    let (mantissa, shift) = if exponent == 0 {
        (fraction, -1074)
    } else {
        (fraction | (1u64 << 52), exponent - 1023 - 52)
    };
    let numerator = u128::from(mantissa) * 1000;
    let rounded = if shift >= 0 {
        numerator
            .checked_shl(shift as u32)
            .ok_or(CalibrationError::Arithmetic)?
    } else {
        let denominator_bits = (-shift) as u32;
        if denominator_bits >= 128 {
            0
        } else {
            let whole = numerator >> denominator_bits;
            let remainder = numerator & ((1u128 << denominator_bits) - 1);
            whole + u128::from(remainder >= (1u128 << (denominator_bits - 1)))
        }
    };
    let sign = if value.is_sign_negative() && rounded != 0 {
        "-"
    } else {
        ""
    };
    format!("{sign}{}.{:03}", rounded / 1000, rounded % 1000)
        .parse()
        .map_err(|_| CalibrationError::Arithmetic)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decimal_rounding_matches_source_ties_and_binary_neighbours() {
        for (input, expected) in [
            (0.0625, 0.063),
            (-0.0625, -0.063),
            (1.2345, 1.234),
            (1.2355, 1.236),
            (0.0005, 0.001),
            (-0.0001, 0.0),
            (f64::from_bits(1), 0.0),
            (0.0, 0.0),
        ] {
            assert_eq!(fixed_three(input).unwrap(), expected, "{input}");
        }
    }
}
