//! Pure local contours for retained regular Polygon and Star primitives.
//!
//! Width and height are nominal authoring dimensions. The contour's bounding
//! box can be smaller, so callers must retain the nominal dimensions separately.

use crate::curves::{CurveGeometry, CurveSegment, CurveTransform};
use crate::model::Point;
use std::f64::consts::{PI, TAU};

pub const POLYGON_MIN_COUNT: u8 = 3;
pub const STAR_MIN_COUNT: u8 = 5;
pub const MAX_COUNT: u8 = 60;
/// The source-backed *new UI* percentage range, not a claim about all Studio files.
pub const STAR_UI_MIN_INNER_SCALE: f64 = 0.001;
pub const STAR_UI_MAX_INNER_SCALE: f64 = 1.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PrimitiveError {
    #[error("Primitive nominal size must be finite and positive")]
    InvalidNominalSize,
    #[error("Primitive point count is outside its supported range")]
    InvalidCount,
    #[error("Star inner scale is outside the new UI range")]
    InvalidInnerScale,
    #[error("Primitive transform must have positive finite scale and finite translation")]
    InvalidTransform,
    #[error("Primitive projection is not finite")]
    NonFiniteProjection,
}

fn nominal_size(width: f64, height: f64) -> Result<(), PrimitiveError> {
    // The pinned helper uses pT(width, height, 1): an overflowing aspect ratio
    // takes a different fallback branch. That regime is outside the supported
    // local projection domain, so refuse it rather than silently diverge.
    if width.is_finite()
        && width > 0.0
        && height.is_finite()
        && height > 0.0
        && (width / height).is_finite()
        && width / height > 0.0
    {
        Ok(())
    } else {
        Err(PrimitiveError::InvalidNominalSize)
    }
}

fn vertex(width: f64, height: f64, angle: f64, radius: f64) -> Result<Point, PrimitiveError> {
    // The pinned helpers rotate a top vertex about the nominal box center,
    // then apply pT(width, height, 1) to x. For finite positive dimensions,
    // this simplifies to the independent trigonometric projection below.
    let point = Point {
        x: (width / 2.0) * (1.0 + radius * angle.sin()),
        y: (height / 2.0) * (1.0 - radius * angle.cos()),
    };
    if point.x.is_finite() && point.y.is_finite() {
        Ok(point)
    } else {
        Err(PrimitiveError::NonFiniteProjection)
    }
}

/// Stored order starts at the nominal top center and proceeds to the right.
/// The closed
/// edge back to the first point is implicit; no duplicate endpoint is returned.
pub fn polygon_vertices(width: f64, height: f64, count: u8) -> Result<Vec<Point>, PrimitiveError> {
    nominal_size(width, height)?;
    if !(POLYGON_MIN_COUNT..=MAX_COUNT).contains(&count) {
        return Err(PrimitiveError::InvalidCount);
    }
    (0..count)
        .map(|index| {
            vertex(
                width,
                height,
                TAU * f64::from(index) / f64::from(count),
                1.0,
            )
        })
        .collect()
}

/// Alternates outer and inner points, starting with the nominal top center.
/// These are source-derived invariants; no literal Star contour has been pinned.
pub fn star_vertices(
    width: f64,
    height: f64,
    count: u8,
    inner_scale: f64,
) -> Result<Vec<Point>, PrimitiveError> {
    nominal_size(width, height)?;
    if !(STAR_MIN_COUNT..=MAX_COUNT).contains(&count) {
        return Err(PrimitiveError::InvalidCount);
    }
    if !inner_scale.is_finite()
        || !(STAR_UI_MIN_INNER_SCALE..=STAR_UI_MAX_INNER_SCALE).contains(&inner_scale)
    {
        return Err(PrimitiveError::InvalidInnerScale);
    }
    let mut result = Vec::with_capacity(usize::from(count) * 2);
    for index in 0..count {
        let angle = TAU * f64::from(index) / f64::from(count);
        result.push(vertex(width, height, angle, 1.0)?);
        result.push(vertex(
            width,
            height,
            angle + PI / f64::from(count),
            inner_scale,
        )?);
    }
    Ok(result)
}

/// Project a retained nominal contour into document coordinates. Refuse any
/// collapsed component, including a transform too small to represent after
/// floating-point arithmetic, before a caller can publish it.
pub fn world_vertices(
    width: f64,
    height: f64,
    count: u8,
    inner_scale: Option<f64>,
    transform: CurveTransform,
) -> Result<Vec<Point>, PrimitiveError> {
    if transform.validate().is_err() {
        return Err(PrimitiveError::InvalidTransform);
    }
    let local = match inner_scale {
        Some(scale) => star_vertices(width, height, count, scale)?,
        None => polygon_vertices(width, height, count)?,
    };
    let mut world = Vec::with_capacity(local.len());
    for point in local {
        let mapped = transform
            .apply(point)
            .map_err(|_| PrimitiveError::NonFiniteProjection)?;
        world.push(mapped);
    }
    // A representable enclosing box is insufficient: rounding after a large
    // translation can collapse individual edges while other vertices still
    // keep the box positive. Refuse that loss of retained contour topology.
    if world.windows(2).any(|edge| edge[0] == edge[1]) || world.first() == world.last() {
        return Err(PrimitiveError::NonFiniteProjection);
    }
    let (x, y, w, h) = world_bounds(&world)?;
    if ![x, y, w, h].into_iter().all(f64::is_finite) || w <= 0.0 || h <= 0.0 {
        return Err(PrimitiveError::NonFiniteProjection);
    }
    Ok(world)
}

pub fn world_bounds(points: &[Point]) -> Result<(f64, f64, f64, f64), PrimitiveError> {
    if points.len() < 3 {
        return Err(PrimitiveError::NonFiniteProjection);
    }
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for point in points {
        if !point.x.is_finite() || !point.y.is_finite() {
            return Err(PrimitiveError::NonFiniteProjection);
        }
        min_x = min_x.min(point.x);
        min_y = min_y.min(point.y);
        max_x = max_x.max(point.x);
        max_y = max_y.max(point.y);
    }
    let width = max_x - min_x;
    let height = max_y - min_y;
    if width <= 0.0 || height <= 0.0 || !width.is_finite() || !height.is_finite() {
        return Err(PrimitiveError::NonFiniteProjection);
    }
    Ok((min_x, min_y, width, height))
}

pub fn checked_world_bounds(
    width: f64,
    height: f64,
    count: u8,
    inner_scale: Option<f64>,
    transform: CurveTransform,
    canvas_width: f64,
    canvas_height: f64,
) -> Result<(f64, f64, f64, f64), PrimitiveError> {
    let bounds = world_bounds(&world_vertices(
        width,
        height,
        count,
        inner_scale,
        transform,
    )?)?;
    if !crate::model::placement_allowed(
        bounds.0,
        bounds.1,
        bounds.2,
        bounds.3,
        canvas_width,
        canvas_height,
    ) {
        return Err(PrimitiveError::NonFiniteProjection);
    }
    Ok(bounds)
}

pub fn resized_transform(
    nominal_width: f64,
    nominal_height: f64,
    count: u8,
    inner_scale: Option<f64>,
    original: CurveTransform,
    requested: (f64, f64, f64, f64),
    canvas: (f64, f64),
) -> Result<CurveTransform, PrimitiveError> {
    let old = checked_world_bounds(
        nominal_width,
        nominal_height,
        count,
        inner_scale,
        original,
        canvas.0,
        canvas.1,
    )?;
    let (x, y, width, height) = requested;
    if ![x, y, width, height].into_iter().all(f64::is_finite) || width <= 0.0 || height <= 0.0 {
        return Err(PrimitiveError::NonFiniteProjection);
    }
    let sx = width / old.2;
    let sy = height / old.3;
    let candidate = CurveTransform {
        skew_x: original.skew_x * sx,
        skew_y: original.skew_y * sy,
        scale_x: original.scale_x * sx,
        scale_y: original.scale_y * sy,
        translate_x: x + (original.translate_x - old.0) * sx,
        translate_y: y + (original.translate_y - old.1) * sy,
    };
    checked_world_bounds(
        nominal_width,
        nominal_height,
        count,
        inner_scale,
        candidate,
        canvas.0,
        canvas.1,
    )?;
    Ok(candidate)
}

pub fn closed_geometry(
    width: f64,
    height: f64,
    count: u8,
    inner_scale: Option<f64>,
) -> Result<CurveGeometry, PrimitiveError> {
    let points = match inner_scale {
        Some(scale) => star_vertices(width, height, count, scale)?,
        None => polygon_vertices(width, height, count)?,
    };
    let start = points[0];
    let mut segments: Vec<_> = points
        .into_iter()
        .skip(1)
        .map(|to| CurveSegment::Line { to })
        .collect();
    segments.push(CurveSegment::Line { to: start });
    Ok(CurveGeometry { start, segments })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    const POLYGON_LITERAL: &str = include_str!(
        "../../../tests/fixtures/evidence/studio-discovery/primitive-contour-inspection-01/literal-fixture.json"
    );
    const POLYGON_RAW: &str = include_str!(
        "../../../tests/fixtures/evidence/studio-discovery/primitive-contour-inspection-01/raw/polygon-count-inspect-dadccc73673945b7f7746c2a.json"
    );

    fn close(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() <= 1e-11,
            "actual {actual:.16} differs from literal {expected:.16}"
        );
    }

    #[test]
    fn count_three_matches_independent_studio_contour_literal() {
        let fixture: Value = serde_json::from_str(POLYGON_LITERAL).unwrap();
        let raw: Value = serde_json::from_str(POLYGON_RAW).unwrap();
        assert_eq!(fixture["shape_type"], "REGULAR_POLYGON");
        assert_eq!(fixture["count"], 3);
        assert_eq!(fixture["closed"], true);
        assert_eq!(fixture["shape_id"], raw["observed"]["rawJson"]["id"]);
        let width = raw["observed"]["rawJson"]["oWidth"].as_f64().unwrap();
        let height = raw["observed"]["rawJson"]["oHeight"].as_f64().unwrap();
        let actual = polygon_vertices(width, height, 3).unwrap();
        let literals = fixture["nodes"].as_array().unwrap();
        assert_eq!(literals.len(), actual.len());
        for (point, literal) in actual.iter().zip(literals) {
            close(point.x, literal["position"]["x"].as_f64().unwrap());
            close(point.y, literal["position"]["y"].as_f64().unwrap());
        }
        let min_x = actual.iter().map(|p| p.x).fold(f64::INFINITY, f64::min);
        let max_x = actual.iter().map(|p| p.x).fold(f64::NEG_INFINITY, f64::max);
        let min_y = actual.iter().map(|p| p.y).fold(f64::INFINITY, f64::min);
        let max_y = actual.iter().map(|p| p.y).fold(f64::NEG_INFINITY, f64::max);
        let bbox = &fixture["raw_document_bbox"];
        let transform = &fixture["document_transform"];
        assert_eq!(transform.as_array().unwrap().len(), 6);
        assert_eq!(transform[0], 1);
        assert_eq!(transform[1], 0);
        assert_eq!(transform[2], 0);
        assert_eq!(transform[3], 1);
        close(
            min_x + transform[4].as_f64().unwrap(),
            bbox["x"].as_f64().unwrap(),
        );
        close(
            min_y + transform[5].as_f64().unwrap(),
            bbox["y"].as_f64().unwrap(),
        );
        close(max_x - min_x, bbox["width"].as_f64().unwrap());
        close(max_y - min_y, bbox["height"].as_f64().unwrap());
        assert!(max_x - min_x < width);
        assert!(max_y - min_y < height);
    }

    #[test]
    fn star_alternates_outer_inner_and_closes_without_duplicate_endpoint() {
        let width = 37.353979896767186;
        let height = 15.281173594132028;
        let vertices = star_vertices(width, height, 5, 0.382).unwrap();
        assert_eq!(vertices.len(), 10);
        close(vertices[0].x, width / 2.0);
        close(vertices[0].y, 0.0);
        for (index, point) in vertices.iter().enumerate() {
            let center_x = width / 2.0;
            let center_y = height / 2.0;
            let ellipse_radius = ((point.x - center_x) / center_x).powi(2)
                + ((point.y - center_y) / center_y).powi(2);
            close(
                ellipse_radius,
                if index % 2 == 0 {
                    1.0
                } else {
                    0.382_f64.powi(2)
                },
            );
        }
        assert_ne!(vertices[0], *vertices.last().unwrap());
        // This test checks the pinned source topology, not Star parity: no
        // independent literal Star vertex contour is available yet.
    }

    #[test]
    fn rejects_invalid_new_ui_domain_and_nonfinite_dimensions() {
        for count in [0, 2, 61, 255] {
            assert_eq!(
                polygon_vertices(10.0, 5.0, count),
                Err(PrimitiveError::InvalidCount)
            );
        }
        for count in [0, 4, 61, 255] {
            assert_eq!(
                star_vertices(10.0, 5.0, count, 0.382),
                Err(PrimitiveError::InvalidCount)
            );
        }
        for scale in [f64::NAN, f64::INFINITY, 0.0, 0.0009, 1.0001] {
            assert_eq!(
                star_vertices(10.0, 5.0, 5, scale),
                Err(PrimitiveError::InvalidInnerScale)
            );
        }
        for size in [f64::NAN, f64::INFINITY, 0.0, -1.0] {
            assert_eq!(
                polygon_vertices(size, 5.0, 3),
                Err(PrimitiveError::InvalidNominalSize)
            );
            assert_eq!(
                star_vertices(10.0, size, 5, 0.382),
                Err(PrimitiveError::InvalidNominalSize)
            );
        }
        assert_eq!(
            polygon_vertices(300.0, f64::MIN_POSITIVE, 3),
            Err(PrimitiveError::InvalidNominalSize)
        );
        assert_eq!(polygon_vertices(10.0, 5.0, 60).unwrap().len(), 60);
        assert_eq!(star_vertices(10.0, 5.0, 60, 0.001).unwrap().len(), 120);
    }
}
