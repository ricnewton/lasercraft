//! Align and distribute selected roots (shapes of any kind and groups).
//!
//! Each normalized root moves as one object by a translation computed from its
//! world bounds, so groups keep their arrangement. The functions here only
//! compute the translations; the engine applies them in one history step.
use crate::{
    composition::{self, CompositionError, SelectionTarget, TargetBounds},
    model::Document,
};
use serde::{Deserialize, Serialize};

/// Translations smaller than this (mm) count as already aligned, so repeating
/// an alignment is a no-op despite rounding in union bounds.
const SETTLED_MM: f64 = 1e-9;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AlignmentMode {
    Left,
    Right,
    Top,
    Bottom,
    /// Share one X centre.
    HorizontalCenter,
    /// Share one Y centre.
    VerticalCenter,
    /// Share both centres.
    Center,
}

/// What the targets align to.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum AlignTo {
    /// The combined bounds of every target; needs at least two targets.
    #[default]
    Selection,
    /// The bed (document page); one target is enough.
    Bed,
    /// The bed, moving the targets together as one block that keeps its
    /// arrangement (Center on bed); one target is enough.
    BedAsOne,
    /// A key object, one of the targets, which stays put.
    Target(SelectionTarget),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DistributeAxis {
    Horizontal,
    Vertical,
}

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum DistributeSpacing {
    /// Equal gaps between neighbouring edges (Studio's distribute).
    #[default]
    Gaps,
    /// Equal distances between neighbouring centres.
    Centers,
}

/// One root and the translation that aligns or distributes it.
pub type Move = (SelectionTarget, f64, f64);

/// Normalized roots with their frozen world bounds.
fn roots(
    document: &Document,
    targets: &[SelectionTarget],
    minimum: usize,
    what: &str,
) -> Result<Vec<(SelectionTarget, TargetBounds)>, CompositionError> {
    let roots = composition::normalize_targets(document, targets)?;
    if roots.len() < minimum {
        return Err(CompositionError::validation(format!(
            "{what} needs at least {minimum} separate objects"
        )));
    }
    roots
        .into_iter()
        .map(|root| {
            let b = composition::targets_bounds(document, &[root])?;
            if [b.x, b.y, b.width, b.height].iter().all(|v| v.is_finite()) {
                Ok((root, b))
            } else {
                Err(CompositionError::validation(
                    "An object has no measurable size",
                ))
            }
        })
        .collect()
}

fn settled(delta: f64) -> f64 {
    if delta.abs() <= SETTLED_MM {
        0.0
    } else {
        delta
    }
}

/// Translations that align each root's edge or centre to the reference.
pub fn alignment_moves(
    document: &Document,
    targets: &[SelectionTarget],
    to: AlignTo,
    mode: AlignmentMode,
) -> Result<Vec<Move>, CompositionError> {
    let roots = roots(
        document,
        targets,
        if matches!(to, AlignTo::Bed | AlignTo::BedAsOne) {
            1
        } else {
            2
        },
        "Aligning",
    )?;
    let reference = match to {
        AlignTo::Selection => union(roots.iter().map(|(_, b)| *b)),
        AlignTo::Bed | AlignTo::BedAsOne => bed(document),
        AlignTo::Target(key) => roots
            .iter()
            .find(|(root, _)| *root == key)
            .map(|(_, b)| *b)
            .ok_or_else(|| {
                CompositionError::validation("The key object must be one of the selected objects")
            })?,
    };
    // Fraction of the extent the mode aligns on each axis, if it moves that axis.
    let (fx, fy) = match mode {
        AlignmentMode::Left => (Some(0.0), None),
        AlignmentMode::HorizontalCenter => (Some(0.5), None),
        AlignmentMode::Right => (Some(1.0), None),
        AlignmentMode::Top => (None, Some(0.0)),
        AlignmentMode::VerticalCenter => (None, Some(0.5)),
        AlignmentMode::Bottom => (None, Some(1.0)),
        AlignmentMode::Center => (Some(0.5), Some(0.5)),
    };
    let delta = |f: Option<f64>, start: f64, extent: f64, ref_start: f64, ref_extent: f64| {
        f.map_or(0.0, |f| {
            settled((ref_start + ref_extent * f) - (start + extent * f))
        })
    };
    let block = (to == AlignTo::BedAsOne).then(|| union(roots.iter().map(|(_, b)| *b)));
    let moves = roots
        .iter()
        .map(|(root, b)| {
            if to == AlignTo::Target(*root) {
                return (*root, 0.0, 0.0);
            }
            let b = block.as_ref().unwrap_or(b);
            (
                *root,
                delta(fx, b.x, b.width, reference.x, reference.width),
                delta(fy, b.y, b.height, reference.y, reference.height),
            )
        })
        .collect();
    finite(moves)
}

/// Translations that space the roots evenly between the two outermost ones,
/// in their order along the axis (ties keep selection order).
pub fn distribution_moves(
    document: &Document,
    targets: &[SelectionTarget],
    axis: DistributeAxis,
    spacing: DistributeSpacing,
) -> Result<Vec<Move>, CompositionError> {
    let roots = roots(document, targets, 3, "Distributing")?;
    let span = |b: &TargetBounds| match axis {
        DistributeAxis::Horizontal => (b.x, b.width),
        DistributeAxis::Vertical => (b.y, b.height),
    };
    let key = |b: &TargetBounds| {
        let (start, extent) = span(b);
        match spacing {
            DistributeSpacing::Gaps => start,
            DistributeSpacing::Centers => start + extent / 2.0,
        }
    };
    let mut order: Vec<_> = roots.iter().collect();
    order.sort_by(|a, b| key(&a.1).total_cmp(&key(&b.1)));
    let steps = (order.len() - 1) as f64;
    let mut moves = Vec::with_capacity(order.len());
    match spacing {
        DistributeSpacing::Gaps => {
            let start = roots
                .iter()
                .map(|(_, b)| span(b).0)
                .fold(f64::INFINITY, f64::min);
            let end = roots
                .iter()
                .map(|(_, b)| span(b).0 + span(b).1)
                .fold(f64::NEG_INFINITY, f64::max);
            let total: f64 = roots.iter().map(|(_, b)| span(b).1).sum();
            let gap = (end - start - total) / steps;
            let mut cursor = start;
            for (root, b) in order {
                let (position, extent) = span(b);
                moves.push((*root, settled(cursor - position)));
                cursor += extent + gap;
            }
        }
        DistributeSpacing::Centers => {
            let first = key(&order[0].1);
            let step = (key(&order[order.len() - 1].1) - first) / steps;
            for (index, (root, b)) in order.into_iter().enumerate() {
                moves.push((*root, settled(first + step * index as f64 - key(b))));
            }
        }
    }
    finite(
        moves
            .into_iter()
            .map(|(root, delta)| match axis {
                DistributeAxis::Horizontal => (root, delta, 0.0),
                DistributeAxis::Vertical => (root, 0.0, delta),
            })
            .collect(),
    )
}

/// Inset by the settling tolerance so rounding in the moved geometry cannot
/// push an edge just off the bed.
fn bed(document: &Document) -> TargetBounds {
    TargetBounds {
        x: SETTLED_MM,
        y: SETTLED_MM,
        width: document.width_mm - 2.0 * SETTLED_MM,
        height: document.height_mm - 2.0 * SETTLED_MM,
    }
}

/// The bounds `current` takes when scaled to the largest size that fits the
/// bed keeping its aspect ratio, and centred on it. A size already fitting
/// within the settling tolerance is returned exactly, so the caller can move
/// instead of resize.
pub fn fit_to_bed_bounds(
    document: &Document,
    current: TargetBounds,
) -> Result<TargetBounds, CompositionError> {
    let bed = bed(document);
    // A flat side gives an infinite ratio; the other side decides.
    let scale = (bed.width / current.width).min(bed.height / current.height);
    if !(scale.is_finite() && scale > 0.0) {
        return Err(CompositionError::validation(
            "An object has no measurable size",
        ));
    }
    let (width, height) = if (scale - 1.0).abs() <= SETTLED_MM {
        (current.width, current.height)
    } else {
        (current.width * scale, current.height * scale)
    };
    let start = |at: f64, to: f64| at + settled(to - at);
    Ok(TargetBounds {
        x: start(current.x, bed.x + (bed.width - width) / 2.0),
        y: start(current.y, bed.y + (bed.height - height) / 2.0),
        width,
        height,
    })
}

fn finite(moves: Vec<Move>) -> Result<Vec<Move>, CompositionError> {
    if moves
        .iter()
        .all(|(_, dx, dy)| dx.is_finite() && dy.is_finite())
    {
        Ok(moves)
    } else {
        Err(CompositionError::validation(
            "The objects are too far apart to move",
        ))
    }
}

fn union(bounds: impl Iterator<Item = TargetBounds>) -> TargetBounds {
    let (mut x, mut y, mut max_x, mut max_y) = (
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    );
    for b in bounds {
        x = x.min(b.x);
        y = y.min(b.y);
        max_x = max_x.max(b.x + b.width);
        max_y = max_y.max(b.y + b.height);
    }
    TargetBounds {
        x,
        y,
        width: max_x - x,
        height: max_y - y,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{GroupMember, Shape, ShapeGroup};

    fn shape(id: u64) -> SelectionTarget {
        SelectionTarget::Shape { id }
    }
    /// A rectangle, a rotated rectangle, an ellipse, a line and a group of two rectangles.
    fn document() -> Document {
        let rotated = crate::curves::CurveTransform::from_affine(
            kurbo::Affine::translate((110.0, 55.0))
                * kurbo::Affine::rotate(0.5)
                * kurbo::Affine::translate((-110.0, -55.0)),
        )
        .unwrap();
        let ellipse =
            crate::curves::CurveTransform::from_affine(kurbo::Affine::translate((200.0, 100.0)))
                .unwrap();
        let mut shapes: Vec<Shape> = serde_json::from_value(serde_json::json!([
            {"kind":"rectangle","id":1,"x":10,"y":20,"width":10,"height":10},
            {"kind":"rectangle","id":2,"x":100,"y":50,"width":20,"height":10},
            {"kind":"ellipse","id":3,"radius_x":5,"radius_y":10,"transform":ellipse},
            {"kind":"line","id":4,"start":{"x":40,"y":150},"end_point":{"x":70,"y":170}},
            {"kind":"rectangle","id":5,"x":60,"y":200,"width":10,"height":10},
            {"kind":"rectangle","id":6,"x":80,"y":230,"width":10,"height":10}
        ]))
        .unwrap();
        if let Shape::Rectangle { transform, .. } = &mut shapes[1] {
            *transform = rotated;
        }
        Document {
            shapes,
            groups: vec![ShapeGroup {
                id: 7,
                members: vec![GroupMember::Shape { id: 5 }, GroupMember::Shape { id: 6 }],
            }],
            ..Default::default()
        }
    }
    fn group() -> SelectionTarget {
        SelectionTarget::Group { id: 7 }
    }
    fn all() -> Vec<SelectionTarget> {
        vec![shape(1), shape(2), shape(3), shape(4), group()]
    }
    fn bounds(d: &Document, t: SelectionTarget) -> TargetBounds {
        composition::targets_bounds(d, &[t]).unwrap()
    }
    fn moved(d: &Document, moves: &[Move], t: SelectionTarget) -> TargetBounds {
        let (_, dx, dy) = moves.iter().find(|m| m.0 == t).unwrap();
        let b = bounds(d, t);
        TargetBounds {
            x: b.x + dx,
            y: b.y + dy,
            ..b
        }
    }

    #[test]
    fn every_kind_aligns_to_the_selection_edges_and_centres() {
        let d = document();
        let selection = composition::targets_bounds(&d, &all()).unwrap();
        for (mode, anchor) in [
            (AlignmentMode::Left, selection.x),
            (AlignmentMode::Right, selection.x + selection.width),
            (
                AlignmentMode::HorizontalCenter,
                selection.x + selection.width / 2.,
            ),
            (AlignmentMode::Top, selection.y),
            (AlignmentMode::Bottom, selection.y + selection.height),
            (
                AlignmentMode::VerticalCenter,
                selection.y + selection.height / 2.,
            ),
        ] {
            let moves = alignment_moves(&d, &all(), AlignTo::Selection, mode).unwrap();
            assert_eq!(moves.len(), 5);
            for t in all() {
                let (before, after) = (bounds(&d, t), moved(&d, &moves, t));
                let (edge, other, old_other) = match mode {
                    AlignmentMode::Left => (after.x, after.y, before.y),
                    AlignmentMode::Right => (after.x + after.width, after.y, before.y),
                    AlignmentMode::HorizontalCenter => {
                        (after.x + after.width / 2., after.y, before.y)
                    }
                    AlignmentMode::Top => (after.y, after.x, before.x),
                    AlignmentMode::Bottom => (after.y + after.height, after.x, before.x),
                    _ => (after.y + after.height / 2., after.x, before.x),
                };
                assert!((edge - anchor).abs() < 1e-9, "{mode:?} {t:?}");
                assert_eq!(other, old_other);
            }
        }
    }

    #[test]
    fn center_moves_both_axes_and_a_key_object_stays_put() {
        let d = document();
        let key = bounds(&d, shape(3));
        let moves =
            alignment_moves(&d, &all(), AlignTo::Target(shape(3)), AlignmentMode::Center).unwrap();
        assert!(moves.contains(&(shape(3), 0.0, 0.0)));
        for t in all() {
            let b = moved(&d, &moves, t);
            assert!((b.x + b.width / 2. - (key.x + key.width / 2.)).abs() < 1e-9);
            assert!((b.y + b.height / 2. - (key.y + key.height / 2.)).abs() < 1e-9);
        }
        assert!(
            alignment_moves(
                &d,
                &[shape(1), shape(4)],
                AlignTo::Target(shape(3)),
                AlignmentMode::Left
            )
            .is_err()
        );
    }

    #[test]
    fn one_object_aligns_to_the_bed() {
        let d = document();
        let moves = alignment_moves(&d, &[group()], AlignTo::Bed, AlignmentMode::Bottom).unwrap();
        let b = moved(&d, &moves, group());
        assert!((b.y + b.height - d.height_mm).abs() < 1e-8);
        let moves = alignment_moves(&d, &[shape(2)], AlignTo::Bed, AlignmentMode::Center).unwrap();
        let b = moved(&d, &moves, shape(2));
        assert!((b.x + b.width / 2. - d.width_mm / 2.).abs() < 1e-9);
        assert!((b.y + b.height / 2. - d.height_mm / 2.).abs() < 1e-9);
        assert!(alignment_moves(&d, &[shape(1)], AlignTo::Selection, AlignmentMode::Left).is_err());
    }

    #[test]
    fn a_grouped_member_and_its_group_count_once() {
        let d = document();
        let err = alignment_moves(
            &d,
            &[group(), shape(5)],
            AlignTo::Selection,
            AlignmentMode::Left,
        )
        .unwrap_err();
        assert_eq!(
            err.to_string(),
            "Aligning needs at least 2 separate objects"
        );
    }

    #[test]
    fn equal_gaps_keep_the_outer_objects_and_order() {
        let d = document();
        for axis in [DistributeAxis::Horizontal, DistributeAxis::Vertical] {
            let moves = distribution_moves(&d, &all(), axis, DistributeSpacing::Gaps).unwrap();
            let mut spans: Vec<_> = all()
                .into_iter()
                .map(|t| {
                    let b = moved(&d, &moves, t);
                    match axis {
                        DistributeAxis::Horizontal => (b.x, b.x + b.width),
                        DistributeAxis::Vertical => (b.y, b.y + b.height),
                    }
                })
                .collect();
            spans.sort_by(|a, b| a.0.total_cmp(&b.0));
            let gaps: Vec<_> = spans.windows(2).map(|w| w[1].0 - w[0].1).collect();
            assert!(
                gaps.iter().all(|g| (g - gaps[0]).abs() < 1e-9),
                "{axis:?} {gaps:?}"
            );
            let selection = composition::targets_bounds(&d, &all()).unwrap();
            let (start, end) = match axis {
                DistributeAxis::Horizontal => (selection.x, selection.x + selection.width),
                DistributeAxis::Vertical => (selection.y, selection.y + selection.height),
            };
            assert_eq!(spans[0].0, start);
            assert!((spans[4].1 - end).abs() < 1e-9);
        }
    }

    #[test]
    fn equal_centres_keep_the_first_and_last_centre() {
        let d = document();
        let moves = distribution_moves(
            &d,
            &all(),
            DistributeAxis::Vertical,
            DistributeSpacing::Centers,
        )
        .unwrap();
        let centre = |b: TargetBounds| b.y + b.height / 2.;
        let mut before: Vec<_> = all().into_iter().map(|t| centre(bounds(&d, t))).collect();
        let mut after: Vec<_> = all()
            .into_iter()
            .map(|t| centre(moved(&d, &moves, t)))
            .collect();
        before.sort_by(f64::total_cmp);
        after.sort_by(f64::total_cmp);
        assert_eq!((after[0], after[4]), (before[0], before[4]));
        let step = (before[4] - before[0]) / 4.;
        for (i, c) in after.iter().enumerate() {
            assert!((c - (before[0] + step * i as f64)).abs() < 1e-9);
        }
        assert!(moves.iter().all(|(_, dx, _)| *dx == 0.0));
        assert!(
            distribution_moves(
                &d,
                &[shape(1), shape(2)],
                DistributeAxis::Vertical,
                DistributeSpacing::Centers
            )
            .is_err()
        );
    }

    #[test]
    fn centring_on_the_bed_as_one_or_fitting_moves_the_whole_selection() {
        let d = Document {
            width_mm: 300.0,
            height_mm: 200.0,
            ..document()
        };
        let current = composition::targets_bounds(&d, &all()).unwrap();
        let moves = alignment_moves(&d, &all(), AlignTo::BedAsOne, AlignmentMode::Center).unwrap();
        // Every root moves by the same delta: the block keeps its arrangement.
        assert!(
            moves
                .windows(2)
                .all(|w| (w[0].1, w[0].2) == (w[1].1, w[1].2))
        );
        let (dx, dy) = (moves[0].1, moves[0].2);
        assert!((current.x + dx + current.width / 2. - 150.).abs() < 1e-9);
        assert!((current.y + dy + current.height / 2. - 100.).abs() < 1e-9);

        let fitted = fit_to_bed_bounds(&d, current).unwrap();
        // The selection is taller than wide, so its height fills the bed.
        assert!((fitted.height - 200.).abs() < 1e-6 && fitted.y >= 0.);
        assert!((fitted.width / fitted.height - current.width / current.height).abs() < 1e-9);
        assert!((fitted.x + fitted.width / 2. - 150.).abs() < 1e-9);
        assert_eq!(fit_to_bed_bounds(&d, fitted).unwrap(), fitted);

        // A horizontal line fits by its length.
        let flat = TargetBounds {
            x: 5.,
            y: 5.,
            width: 30.,
            height: 0.,
        };
        let line = fit_to_bed_bounds(&d, flat).unwrap();
        assert!((line.width - 300.).abs() < 1e-6 && line.height == 0.);
        let point = TargetBounds { width: 0., ..flat };
        assert!(fit_to_bed_bounds(&d, point).is_err());
    }
}
