//! Rectangle corner shapes: round, inverted round and chamfer.
//!
//! The radius and style stay parameters of the rectangle, so they remain
//! editable; every consumer takes the outline from [`rectangle_geometry`].
use crate::composition::{CompositionError, SelectionTarget, resolve_targets};
use crate::curves::{CurveError, CurveGeometry, CurveSegment};
use crate::model::{Document, Point, RectangleReflection, Shape};
use serde::{Deserialize, Serialize};
use std::f64::consts::FRAC_PI_2;

/// How each corner of a rectangle is cut.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum CornerStyle {
    /// A convex quarter circle.
    #[default]
    Round,
    /// A concave quarter circle centred on the corner.
    InvertedRound,
    /// A straight cut across the corner.
    Chamfer,
}

/// The corners of a rectangle: a radius in millimetres and a style.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RectangleCorners {
    /// Corner radius in mm; 0 keeps sharp corners. The outline uses at most half
    /// the shorter side.
    #[schemars(range(min = 0, max = 150))]
    pub radius: f64,
    #[serde(default)]
    pub style: CornerStyle,
}

impl RectangleCorners {
    pub fn is_sharp(&self) -> bool {
        self.radius == 0.0
    }
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.radius.is_finite() && self.radius >= 0.0 {
            Ok(())
        } else {
            Err("Corner radius must be finite and not negative")
        }
    }
    /// The radius the outline uses: at most half the shorter side.
    pub fn effective_radius(&self, width: f64, height: f64) -> f64 {
        self.radius.min(width.min(height) / 2.0).max(0.0)
    }
}

/// The document with the corners of every targeted rectangle set to `radius`
/// (clamped to half its shorter side) and `style`, or each rectangle's own
/// style when `style` is None. Refuses targets that hold no rectangle.
pub fn set_corners(
    document: &Document,
    targets: &[SelectionTarget],
    radius: f64,
    style: Option<CornerStyle>,
) -> Result<Document, CompositionError> {
    let probe = RectangleCorners {
        radius,
        style: CornerStyle::Round,
    };
    probe.validate().map_err(CompositionError::validation)?;
    let ids = resolve_targets(document, targets)?;
    let mut next = document.clone();
    let mut found = false;
    for shape in &mut next.shapes {
        if let Shape::Rectangle {
            id,
            width,
            height,
            corners,
            ..
        } = shape
            && ids.contains(id)
        {
            found = true;
            *corners = RectangleCorners {
                radius: probe.effective_radius(*width, *height),
                style: style.unwrap_or(corners.style),
            };
        }
    }
    if !found {
        return Err(CompositionError::validation(
            "Corner radius applies to rectangles only",
        ));
    }
    Ok(next)
}

fn add(a: Point, b: Point, scale: f64) -> Point {
    Point {
        x: b.x.mul_add(scale, a.x),
        y: b.y.mul_add(scale, a.y),
    }
}
fn direction(from: Point, to: Point) -> Point {
    let length = (to.x - from.x).hypot(to.y - from.y);
    Point {
        x: (to.x - from.x) / length,
        y: (to.y - from.y) / length,
    }
}

/// The local closed outline of a rectangle with shaped corners, starting on
/// the edge after the retained start corner and keeping its winding.
pub fn rectangle_geometry(
    reflection: RectangleReflection,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    corners: RectangleCorners,
) -> Result<CurveGeometry, CurveError> {
    if ![x, y, width, height].into_iter().all(f64::is_finite)
        || width <= 0.0
        || height <= 0.0
        || corners.validate().is_err()
    {
        return Err(CurveError::InvalidGeometry);
    }
    let c = reflection.corners(x, y, x + width, y + height);
    let r = corners.effective_radius(width, height);
    let start = add(c[0], direction(c[0], c[1]), r);
    let mut segments = Vec::with_capacity(8);
    let mut current = start;
    for i in 1..=4 {
        let corner = c[i % 4];
        let u_in = direction(c[i - 1], corner);
        let u_out = direction(corner, c[(i + 1) % 4]);
        let edge_end = add(corner, u_in, -r);
        if (edge_end.x - current.x).hypot(edge_end.y - current.y) > 1e-12 {
            segments.push(CurveSegment::Line { to: edge_end });
        }
        let to = if i == 4 { start } else { add(corner, u_out, r) };
        if r == 0.0 {
            current = to;
            continue;
        }
        // +1 when the outline turns towards +y (clockwise on screen).
        let turn = (u_in.x * u_out.y - u_in.y * u_out.x).signum();
        let axis_u = Point { x: r, y: 0.0 };
        let axis_v = Point { x: 0.0, y: r };
        segments.push(match corners.style {
            CornerStyle::Chamfer => CurveSegment::Line { to },
            CornerStyle::Round => CurveSegment::Arc {
                center: add(edge_end, u_out, r),
                axis_u,
                axis_v,
                start_angle: (-u_out.y).atan2(-u_out.x),
                sweep_angle: turn * FRAC_PI_2,
                to,
            },
            CornerStyle::InvertedRound => CurveSegment::Arc {
                center: corner,
                axis_u,
                axis_v,
                start_angle: (-u_in.y).atan2(-u_in.x),
                sweep_angle: -turn * FRAC_PI_2,
                to,
            },
        });
        current = to;
    }
    let geometry = CurveGeometry { start, segments };
    geometry.validate()?;
    Ok(geometry)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::curves::{CurveTransform, processing_polyline};

    fn area(style: CornerStyle, radius: f64, reflection: RectangleReflection) -> f64 {
        let geometry = rectangle_geometry(
            reflection,
            10.0,
            20.0,
            40.0,
            30.0,
            RectangleCorners { radius, style },
        )
        .unwrap();
        let points = processing_polyline(&geometry, CurveTransform::default())
            .unwrap()
            .points_mm;
        assert_eq!(points.first(), points.last());
        points
            .windows(2)
            .map(|p| p[0].x * p[1].y - p[1].x * p[0].y)
            .sum::<f64>()
            / 2.0
    }

    #[test]
    fn corner_styles_cut_the_expected_area() {
        let box_area = 40.0 * 30.0;
        let quarter = (4.0 - std::f64::consts::PI) * 25.0; // four r=5 corners: (4 - π) r²
        let cases = [
            (CornerStyle::Round, box_area - quarter),
            (CornerStyle::Chamfer, box_area - 2.0 * 25.0),
            (
                CornerStyle::InvertedRound,
                box_area - std::f64::consts::PI * 25.0,
            ),
        ];
        for (style, expected) in cases {
            let a = area(style, 5.0, RectangleReflection::default());
            assert!((a - expected).abs() < 1e-3, "{style:?}: {a} vs {expected}");
            // A reflected rectangle winds the other way with the same outline.
            let b = area(style, 5.0, RectangleReflection { x: true, y: false });
            assert!((b + expected).abs() < 1e-3, "{style:?} reflected: {b}");
        }
        assert_eq!(area(CornerStyle::Round, 0.0, Default::default()), box_area);
    }

    #[test]
    fn radius_is_clamped_to_half_the_shorter_side() {
        let full = area(CornerStyle::Round, 15.0, Default::default());
        assert_eq!(area(CornerStyle::Round, 90.0, Default::default()), full);
        let expected = 40.0 * 30.0 - (4.0 - std::f64::consts::PI) * 225.0;
        assert!((full - expected).abs() < 1e-2, "{full} vs {expected}");
        let corners = RectangleCorners {
            radius: 90.0,
            style: CornerStyle::Round,
        };
        assert_eq!(corners.effective_radius(40.0, 30.0), 15.0);
        assert!(
            RectangleCorners {
                radius: -1.0,
                ..corners
            }
            .validate()
            .is_err()
        );
    }
}
