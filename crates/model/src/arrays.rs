//! Grid and circular arrays: where each copy of a selection goes.
//!
//! The selection is arrayed as one block around the centre of its world
//! bounds. Each copy is described by a rotation about that centre followed by
//! a translation; the engine duplicates the selection once per copy and
//! applies it, so every object kind and group arrays the same way. The source
//! stays where it is: the array position it already occupies gets no copy.
use crate::{
    composition::{CompositionError, TargetBounds},
    model::Point,
};
use serde::{Deserialize, Serialize};

/// Most items (source included) one array makes.
pub const MAX_ARRAY_ITEMS: u32 = 500;

/// Angles within this many degrees of a whole turn are the source's own spot.
const SAME_ANGLE: f64 = 1e-9;

/// Offsets smaller than this (mm) are no move.
const SETTLED_MM: f64 = 1e-9;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ArrayLayout {
    /// Columns to the right and rows downwards, the source in the top-left cell.
    Grid(GridArray),
    /// Copies around a centre point, clockwise on the canvas for positive angles.
    Circular(CircularArray),
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GridArray {
    #[schemars(range(min = 1, max = MAX_ARRAY_ITEMS))]
    pub columns: u32,
    #[schemars(range(min = 1, max = MAX_ARRAY_ITEMS))]
    pub rows: u32,
    /// Horizontal spacing in mm (Studio default 1).
    pub x_spacing: f64,
    /// Vertical spacing in mm (Studio default 1).
    pub y_spacing: f64,
    /// How the spacing is measured; "between_edges" by default.
    #[serde(default)]
    pub spacing: GridSpacing,
}

impl Default for GridArray {
    /// Studio's defaults: 2 × 2, 1 mm between edges.
    fn default() -> Self {
        Self {
            columns: 2,
            rows: 2,
            x_spacing: 1.,
            y_spacing: 1.,
            spacing: GridSpacing::BetweenEdges,
        }
    }
}

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum GridSpacing {
    /// The gap between neighbouring copies' edges.
    #[default]
    BetweenEdges,
    /// The distance between neighbouring copies' centres.
    CenterToCenter,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CircularArray {
    /// Centre of the circle in mm. Omitted: the selection's centre moved down
    /// by its diagonal, as Studio suggests.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub center: Option<Point>,
    /// First item's angle in degrees; 0 is the source's own position.
    #[serde(default)]
    pub start_degrees: f64,
    /// Last angle in degrees. A whole turn spreads the items evenly without
    /// doubling the start; a partial arc puts items on both ends.
    #[serde(default = "full_turn")]
    pub end_degrees: f64,
    /// Items on the circle, counting the one at the source's position.
    #[schemars(range(min = 1, max = MAX_ARRAY_ITEMS))]
    pub copies: u32,
    /// Turn each copy with its angle (default), or keep it upright.
    #[serde(default = "yes")]
    pub rotate_copies: bool,
}

impl Default for CircularArray {
    /// Studio's defaults: 0° to 360°, 8 items, rotated.
    fn default() -> Self {
        Self {
            center: None,
            start_degrees: 0.,
            end_degrees: 360.,
            copies: 8,
            rotate_copies: true,
        }
    }
}

fn full_turn() -> f64 {
    360.
}

fn yes() -> bool {
    true
}

/// One copy: rotate by `degrees` about the source centre, then move by `dx`, `dy`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct ArrayCopy {
    pub dx: f64,
    pub dy: f64,
    pub degrees: f64,
}

/// The centre of `bounds`.
pub fn bounds_center(bounds: TargetBounds) -> Point {
    Point {
        x: bounds.x + bounds.width / 2.,
        y: bounds.y + bounds.height / 2.,
    }
}

/// Studio's default circle centre: the selection centre moved down by its diagonal.
pub fn default_circle_center(bounds: TargetBounds) -> Point {
    let c = bounds_center(bounds);
    Point {
        x: c.x,
        y: c.y + bounds.width.hypot(bounds.height),
    }
}

/// The angle between neighbouring items of a circular array.
pub fn circular_step(start: f64, end: f64, copies: u32) -> f64 {
    let span = end - start;
    if span.abs() >= 360. - SAME_ANGLE {
        span / f64::from(copies.max(1))
    } else if copies > 1 {
        span / f64::from(copies - 1)
    } else {
        0.
    }
}

fn invalid(message: &str) -> CompositionError {
    CompositionError::validation(message)
}

/// The copies `layout` makes of a selection with world `bounds`, without the source.
pub fn array_copies(
    layout: &ArrayLayout,
    bounds: TargetBounds,
) -> Result<Vec<ArrayCopy>, CompositionError> {
    if ![bounds.x, bounds.y, bounds.width, bounds.height]
        .iter()
        .all(|v| v.is_finite())
    {
        return Err(invalid("The selection has no measurable size"));
    }
    let copies: Vec<_> = match *layout {
        ArrayLayout::Grid(grid) => {
            if grid.columns == 0 || grid.rows == 0 {
                return Err(invalid("A grid array needs at least one column and row"));
            }
            if u64::from(grid.columns) * u64::from(grid.rows) > u64::from(MAX_ARRAY_ITEMS) {
                return Err(invalid("An array makes at most 500 items"));
            }
            if !grid.x_spacing.is_finite() || !grid.y_spacing.is_finite() {
                return Err(invalid("Array spacing must be finite"));
            }
            let (step_x, step_y) = match grid.spacing {
                GridSpacing::BetweenEdges => (
                    bounds.width + grid.x_spacing,
                    bounds.height + grid.y_spacing,
                ),
                GridSpacing::CenterToCenter => (grid.x_spacing, grid.y_spacing),
            };
            (0..grid.rows)
                .flat_map(|row| (0..grid.columns).map(move |column| (column, row)))
                .skip(1)
                .map(|(column, row)| ArrayCopy {
                    dx: f64::from(column) * step_x,
                    dy: f64::from(row) * step_y,
                    degrees: 0.,
                })
                .collect()
        }
        ArrayLayout::Circular(circle) => {
            if circle.copies == 0 || circle.copies > MAX_ARRAY_ITEMS {
                return Err(invalid("A circular array makes 1 to 500 items"));
            }
            let center = circle
                .center
                .unwrap_or_else(|| default_circle_center(bounds));
            if ![center.x, center.y, circle.start_degrees, circle.end_degrees]
                .iter()
                .all(|v| v.is_finite())
            {
                return Err(invalid("Array centre and angles must be finite"));
            }
            let step = circular_step(circle.start_degrees, circle.end_degrees, circle.copies);
            let source = bounds_center(bounds);
            let (rx, ry) = (source.x - center.x, source.y - center.y);
            (0..circle.copies)
                .map(|k| circle.start_degrees + f64::from(k) * step)
                .filter(|angle| {
                    let turn = angle.rem_euclid(360.);
                    turn > SAME_ANGLE && turn < 360. - SAME_ANGLE
                })
                .map(|angle| {
                    let (sin, cos) = angle.to_radians().sin_cos();
                    ArrayCopy {
                        dx: rx * cos - ry * sin - rx,
                        dy: rx * sin + ry * cos - ry,
                        degrees: if circle.rotate_copies { angle } else { 0. },
                    }
                })
                .collect()
        }
    };
    if copies
        .iter()
        .any(|c| !c.dx.is_finite() || !c.dy.is_finite())
    {
        return Err(invalid("Array positions must be finite"));
    }
    // Rounding in sin and cos leaves specks where a copy lines up with the
    // source; a speck too small to move a coordinate would be refused.
    let settle = |v: f64| if v.abs() < SETTLED_MM { 0. } else { v };
    Ok(copies
        .into_iter()
        .map(|c| ArrayCopy {
            dx: settle(c.dx),
            dy: settle(c.dy),
            ..c
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    const B: TargetBounds = TargetBounds {
        x: 10.,
        y: 20.,
        width: 30.,
        height: 40.,
    };

    fn near(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    fn offsets(copies: &[ArrayCopy]) -> Vec<(f64, f64)> {
        copies.iter().map(|c| (c.dx, c.dy)).collect()
    }

    #[test]
    fn grid_spaces_between_edges_or_centres_and_skips_the_source_cell() {
        let grid = GridArray {
            columns: 3,
            ..GridArray::default()
        };
        let copies = array_copies(&ArrayLayout::Grid(grid), B).unwrap();
        assert_eq!(
            offsets(&copies),
            [(31., 0.), (62., 0.), (0., 41.), (31., 41.), (62., 41.)]
        );
        assert!(copies.iter().all(|c| c.degrees == 0.));
        let centres = GridArray {
            spacing: GridSpacing::CenterToCenter,
            x_spacing: 50.,
            y_spacing: -45.,
            ..GridArray::default()
        };
        assert_eq!(
            offsets(&array_copies(&ArrayLayout::Grid(centres), B).unwrap()),
            [(50., 0.), (0., -45.), (50., -45.)]
        );
        let single = GridArray {
            columns: 1,
            rows: 1,
            ..GridArray::default()
        };
        assert!(
            array_copies(&ArrayLayout::Grid(single), B)
                .unwrap()
                .is_empty()
        );
        for bad in [
            GridArray {
                columns: 0,
                ..GridArray::default()
            },
            GridArray {
                columns: 30,
                rows: 30,
                ..GridArray::default()
            },
            GridArray {
                x_spacing: f64::NAN,
                ..GridArray::default()
            },
        ] {
            assert!(array_copies(&ArrayLayout::Grid(bad), B).is_err());
        }
    }

    #[test]
    fn circle_defaults_put_eight_items_round_a_centre_one_diagonal_below() {
        let center = default_circle_center(B);
        assert_eq!((center.x, center.y), (25., 90.));
        let copies = array_copies(&ArrayLayout::Circular(CircularArray::default()), B).unwrap();
        // Seven new copies; the source is the eighth item.
        assert_eq!(copies.len(), 7);
        assert!(near(circular_step(0., 360., 8), 45.));
        // A quarter turn clockwise moves the top item to the right of the centre.
        let quarter = copies[1];
        assert!(near(quarter.degrees, 90.));
        assert!(near(25. + quarter.dx, 75.) && near(40. + quarter.dy, 90.));
        // Half a turn puts it straight below the centre.
        let half = copies[3];
        assert!(near(half.dx, 0.) && near(40. + half.dy, 140.));
    }

    #[test]
    fn upright_copies_move_without_turning() {
        let circle = CircularArray {
            center: Some(Point {
                x: 25.,
                y: 40. + 50.,
            }),
            copies: 4,
            rotate_copies: false,
            ..CircularArray::default()
        };
        let copies = array_copies(&ArrayLayout::Circular(circle), B).unwrap();
        assert_eq!(copies.len(), 3);
        assert!(copies.iter().all(|c| c.degrees == 0.));
        assert!(near(copies[0].dx, 50.) && near(copies[0].dy, 50.));
    }

    #[test]
    fn partial_arcs_include_both_ends_and_offset_starts_keep_every_item() {
        let arc = CircularArray {
            end_degrees: 90.,
            copies: 4,
            ..CircularArray::default()
        };
        assert!(near(circular_step(0., 90., 4), 30.));
        let degrees: Vec<_> = array_copies(&ArrayLayout::Circular(arc), B)
            .unwrap()
            .iter()
            .map(|c| c.degrees)
            .collect();
        assert_eq!(degrees.len(), 3);
        assert!(near(degrees[0], 30.) && near(degrees[1], 60.) && near(degrees[2], 90.));
        let offset = CircularArray {
            start_degrees: 10.,
            end_degrees: 100.,
            copies: 4,
            ..CircularArray::default()
        };
        let copies = array_copies(&ArrayLayout::Circular(offset), B).unwrap();
        assert_eq!(copies.len(), 4);
        assert!(near(copies[0].degrees, 10.) && near(copies[3].degrees, 100.));
        // A whole turn the other way still skips the source's spot.
        let back = CircularArray {
            end_degrees: -360.,
            copies: 4,
            ..CircularArray::default()
        };
        let copies = array_copies(&ArrayLayout::Circular(back), B).unwrap();
        assert_eq!(copies.len(), 3);
        assert!(near(copies[0].degrees, -90.));
        let none = CircularArray {
            copies: 0,
            ..CircularArray::default()
        };
        assert!(array_copies(&ArrayLayout::Circular(none), B).is_err());
    }

    #[test]
    fn layouts_round_trip_with_defaults() {
        let layout: ArrayLayout =
            serde_json::from_value(serde_json::json!({"kind":"circular","copies":8})).unwrap();
        assert_eq!(layout, ArrayLayout::Circular(CircularArray::default()));
        let layout: ArrayLayout = serde_json::from_value(serde_json::json!({
            "kind":"grid","columns":2,"rows":2,"x_spacing":1,"y_spacing":1
        }))
        .unwrap();
        assert_eq!(layout, ArrayLayout::Grid(GridArray::default()));
    }
}
