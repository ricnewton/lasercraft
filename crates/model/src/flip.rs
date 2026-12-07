//! Lossless selection reflection with an explicitly supplied world-space pivot.
//!
//! The caller owns source-qualified pivot calculation and controller/history guards.
//! This pure candidate builder does not start a device operation or mutate a session.
use crate::{
    composition::SelectionTarget,
    composition::{self, CompositionError},
    curves::CurveTransform,
    model::{Document, Point, Shape},
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FlipAxis {
    Horizontal,
    Vertical,
}

/// Reflect one resolved selection about one world-space pivot, retaining local
/// geometry, editable payloads, processing profiles, groups and document order.
/// Validate the complete candidate before returning it; errors leave the input intact.
pub fn reflected_document(
    document: &Document,
    targets: &[SelectionTarget],
    pivot: Point,
    axis: FlipAxis,
) -> Result<Document, CompositionError> {
    let next = reflected_candidate(document, targets, pivot, axis)?;
    next.metadata_json()?;
    Ok(next)
}

/// [`reflected_document`] without validating the result, for an edit that
/// validates the candidate itself before admitting it.
pub fn reflected_candidate(
    document: &Document,
    targets: &[SelectionTarget],
    pivot: Point,
    axis: FlipAxis,
) -> Result<Document, CompositionError> {
    if !pivot.x.is_finite() || !pivot.y.is_finite() {
        return Err(CompositionError::validation("Flip pivot must be finite"));
    }
    let ids = composition::resolve_targets(document, targets)?;
    if ids.is_empty() {
        return Err(CompositionError::validation("Selection is empty"));
    }
    let affine = match axis {
        FlipAxis::Horizontal => kurbo::Affine::new([-1., 0., 0., 1., 2. * pivot.x, 0.]),
        FlipAxis::Vertical => kurbo::Affine::new([1., 0., 0., -1., 0., 2. * pivot.y]),
    };
    CurveTransform::from_affine(affine).map_err(|e| CompositionError::validation(e.to_string()))?;
    let invalid = |e: crate::curves::CurveError| CompositionError::validation(e.to_string());
    let mut next = document.clone();
    for shape in &mut next.shapes {
        if !ids.contains(&shape.id()) {
            continue;
        }
        match shape {
            Shape::Rectangle {
                x,
                y,
                width,
                height,
                reflection,
                transform,
                ..
            } if transform.is_identity() => match axis {
                FlipAxis::Horizontal => {
                    *x = 2. * pivot.x - (*x + *width);
                    reflection.x = !reflection.x;
                }
                FlipAxis::Vertical => {
                    *y = 2. * pivot.y - (*y + *height);
                    reflection.y = !reflection.y;
                }
            },
            Shape::Rectangle {
                x,
                y,
                width,
                height,
                reflection,
                transform,
                ..
            } => {
                // Mirror the box in its own frame and keep the transform a pure
                // rotation, so the rectangle stays editable and its angle negates.
                let local = match axis {
                    FlipAxis::Horizontal => {
                        reflection.x = !reflection.x;
                        kurbo::Affine::new([-1., 0., 0., 1., 2. * *x + *width, 0.])
                    }
                    FlipAxis::Vertical => {
                        reflection.y = !reflection.y;
                        kurbo::Affine::new([1., 0., 0., -1., 0., 2. * *y + *height])
                    }
                };
                *transform = CurveTransform::from_affine(affine * transform.affine() * local)
                    .map_err(invalid)?;
            }
            Shape::Line { transform, .. }
            | Shape::Path { transform, .. }
            | Shape::CurvePath { transform, .. }
            | Shape::Text { transform, .. }
            | Shape::Outline { transform, .. }
            | Shape::Code { transform, .. }
            | Shape::Bitmap { transform, .. }
            | Shape::Ellipse { transform, .. }
            | Shape::RegularPolygon { transform, .. }
            | Shape::Star { transform, .. } => {
                *transform =
                    CurveTransform::from_affine(affine * transform.affine()).map_err(invalid)?;
            }
        }
    }
    Ok(next)
}
