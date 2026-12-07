//! Selection handles: what dragging one of the eight resize handles or the
//! rotate handle does to a selection, in document millimetres and degrees.
//! The GUI previews these and commits the result as one `resize_targets`
//! (sizes and an anchor) or `rotate_targets` command, which CLI and MCP send too.
use crate::composition::TargetBounds;
use serde::{Deserialize, Serialize};

/// A resize handle on the selection box: -1, 0 or 1 on each axis for the
/// left/centre/right column and top/middle/bottom row.
pub type ResizeHandle = (i8, i8);

/// The eight resize handles, corners and sides, in reading order.
pub const RESIZE_HANDLES: [ResizeHandle; 8] = [
    (-1, -1),
    (0, -1),
    (1, -1),
    (-1, 0),
    (1, 0),
    (-1, 1),
    (0, 1),
    (1, 1),
];

/// Smallest size a handle drag reaches: crossing the opposite edge stops here
/// and never reflects the artwork.
pub const MIN_SIZE: f64 = 0.001;

/// Shift-rotate turns the selection to multiples of this many degrees.
pub const ROTATE_STEP: f64 = 15.;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ResizeMode {
    /// Keep the aspect ratio. A corner follows the axis that grew more
    /// relatively, as Studio does; a side scales the other axis about its centre.
    pub proportional: bool,
    /// Resize about the centre instead of the opposite edge (Alt).
    pub from_centre: bool,
}

/// The point of a selection box that stays put while it is resized: a
/// corner, the middle of a side, or the center.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum ResizeAnchor {
    #[default]
    TopLeft,
    Top,
    TopRight,
    Left,
    Center,
    Right,
    BottomLeft,
    Bottom,
    BottomRight,
}
impl ResizeAnchor {
    const ALL: [Self; 9] = [
        Self::TopLeft,
        Self::Top,
        Self::TopRight,
        Self::Left,
        Self::Center,
        Self::Right,
        Self::BottomLeft,
        Self::Bottom,
        Self::BottomRight,
    ];
    /// The anchor's place on each axis: -1 left/top, 0 middle, 1 right/bottom.
    pub fn sides(self) -> ResizeHandle {
        let i = Self::ALL.iter().position(|a| *a == self).unwrap_or(0) as i8;
        (i % 3 - 1, i / 3 - 1)
    }
    /// The anchor at `sides`, each clamped to -1..=1.
    pub fn at(sides: ResizeHandle) -> Self {
        Self::ALL[(sides.0.clamp(-1, 1) + 1 + 3 * (sides.1.clamp(-1, 1) + 1)) as usize]
    }
}

/// A resize as the engine takes it: new sizes (a side left out keeps its
/// size), the aspect lock and the point that stays put.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Resize {
    pub width: Option<f64>,
    pub height: Option<f64>,
    /// Scale both sides by one factor: a side left out follows the other, and
    /// with both given the larger relative change wins, as Studio's locked
    /// corner drag does.
    pub lock_aspect: bool,
    pub anchor: ResizeAnchor,
}
impl Resize {
    /// `bounds` resized, keeping the anchor in place.
    pub fn apply(self, bounds: TargetBounds) -> TargetBounds {
        let ratio = |size: Option<f64>, old: f64| size.map(|size| size / old);
        let (sx, sy) = (
            ratio(self.width, bounds.width),
            ratio(self.height, bounds.height),
        );
        let locked = match (sx, sy) {
            (Some(x), Some(y)) => x.max(y),
            (Some(s), None) | (None, Some(s)) => s,
            (None, None) => 1.,
        };
        // A given side keeps its exact value unless the lock overrides it.
        let side = |given: Option<f64>, scale: Option<f64>, old: f64| match given {
            Some(size) if !self.lock_aspect || scale == Some(locked) => size,
            _ if self.lock_aspect => old * locked,
            _ => old,
        };
        let width = side(self.width, sx, bounds.width);
        let height = side(self.height, sy, bounds.height);
        let (ax, ay) = self.anchor.sides();
        TargetBounds {
            x: bounds.x + (bounds.width - width) * f64::from(ax + 1) / 2.,
            y: bounds.y + (bounds.height - height) * f64::from(ay + 1) / 2.,
            width,
            height,
        }
    }
}

/// The resize that dragging `handle` of `bounds` by `delta` millimetres
/// makes: the dragged sides follow the pointer about the opposite handle, or
/// about the centre (both sides moving) with `from_centre`.
pub fn drag(
    bounds: TargetBounds,
    (hx, hy): ResizeHandle,
    (dx, dy): (f64, f64),
    mode: ResizeMode,
) -> Resize {
    let reach = if mode.from_centre { 2. } else { 1. };
    let size = |old: f64, delta: f64, h: i8| {
        (h != 0).then(|| (old + reach * delta * f64::from(h)).max(MIN_SIZE))
    };
    Resize {
        width: size(bounds.width, dx, hx),
        height: size(bounds.height, dy, hy),
        lock_aspect: mode.proportional,
        anchor: if mode.from_centre {
            ResizeAnchor::Center
        } else {
            ResizeAnchor::at((-hx, -hy))
        },
    }
}

/// The bounds after dragging `handle` of `bounds` by `delta` millimetres.
pub fn resize(
    bounds: TargetBounds,
    handle: ResizeHandle,
    delta: (f64, f64),
    mode: ResizeMode,
) -> TargetBounds {
    drag(bounds, handle, delta, mode).apply(bounds)
}

/// Clockwise degrees (the canvas y axis points down) that turn the pointer
/// from `start` to `current` about `centre`, within (-180, 180]. With `snap`
/// the selection's resulting angle, `rotation` plus the turn, lands on a
/// multiple of [`ROTATE_STEP`].
pub fn rotate(
    centre: (f64, f64),
    start: (f64, f64),
    current: (f64, f64),
    rotation: f64,
    snap: bool,
) -> f64 {
    let angle = |(x, y): (f64, f64)| (y - centre.1).atan2(x - centre.0).to_degrees();
    let turn = normalize_degrees(angle(current) - angle(start));
    if snap {
        normalize_degrees(((rotation + turn) / ROTATE_STEP).round() * ROTATE_STEP - rotation)
    } else {
        turn
    }
}

/// The same angle within (-180, 180], the range the angle field shows.
pub fn normalize_degrees(degrees: f64) -> f64 {
    let wrapped = degrees.rem_euclid(360.);
    if wrapped > 180. {
        wrapped - 360.
    } else {
        wrapped
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const B: TargetBounds = TargetBounds {
        x: 30.,
        y: 40.,
        width: 20.,
        height: 10.,
    };
    fn free() -> ResizeMode {
        ResizeMode::default()
    }

    #[test]
    fn every_handle_keeps_the_opposite_edge() {
        for handle in RESIZE_HANDLES {
            let b = resize(B, handle, (4., 2.), free());
            assert_eq!(b.width, 20. + 4. * f64::from(handle.0));
            assert_eq!(b.height, 10. + 2. * f64::from(handle.1));
            if handle.0 < 0 {
                assert_eq!(b.x + b.width, 50.);
            } else {
                assert_eq!(b.x, 30.);
            }
            if handle.1 < 0 {
                assert_eq!(b.y + b.height, 50.);
            } else {
                assert_eq!(b.y, 40.);
            }
        }
    }

    #[test]
    fn proportional_corner_follows_the_larger_relative_change() {
        let mode = ResizeMode {
            proportional: true,
            ..free()
        };
        // Width +50 %, height +20 %: width wins.
        let b = resize(B, (1, 1), (10., 2.), mode);
        assert_eq!((b.x, b.y, b.width, b.height), (30., 40., 30., 15.));
        // Top-left keeps the bottom-right corner.
        let b = resize(B, (-1, -1), (-10., -2.), mode);
        assert_eq!(b.width / b.height, 2.);
        assert_eq!((b.x + b.width, b.y + b.height), (50., 50.));
    }

    #[test]
    fn proportional_side_scales_the_other_axis_about_its_centre() {
        let mode = ResizeMode {
            proportional: true,
            ..free()
        };
        let b = resize(B, (1, 0), (20., 99.), mode);
        assert_eq!((b.x, b.width, b.height), (30., 40., 20.));
        assert_eq!(b.y + b.height / 2., 45.);
        let b = resize(B, (0, -1), (99., -10.), mode);
        assert_eq!((b.y, b.height, b.width), (30., 20., 40.));
        assert_eq!(b.x + b.width / 2., 40.);
    }

    #[test]
    fn from_centre_moves_both_sides() {
        let mode = ResizeMode {
            from_centre: true,
            ..free()
        };
        for handle in RESIZE_HANDLES {
            let b = resize(B, handle, (3., 1.), mode);
            assert_eq!(b.width, 20. + 6. * f64::from(handle.0));
            assert_eq!(b.height, 10. + 2. * f64::from(handle.1));
            assert_eq!((b.x + b.width / 2., b.y + b.height / 2.), (40., 45.));
        }
        let b = resize(
            B,
            (1, 1),
            (5., 0.),
            ResizeMode {
                proportional: true,
                from_centre: true,
            },
        );
        assert_eq!((b.x, b.y, b.width, b.height), (25., 37.5, 30., 15.));
    }

    #[test]
    fn crossing_the_opposite_edge_clamps_positive() {
        for handle in RESIZE_HANDLES {
            for proportional in [false, true] {
                let b = resize(
                    B,
                    handle,
                    (-100. * f64::from(handle.0), -100. * f64::from(handle.1)),
                    ResizeMode {
                        proportional,
                        from_centre: false,
                    },
                );
                assert!(b.width > 0. && b.height > 0., "{handle:?}");
            }
        }
    }

    #[test]
    fn every_anchor_stays_put() {
        for anchor in ResizeAnchor::ALL {
            assert_eq!(ResizeAnchor::at(anchor.sides()), anchor);
            let (ax, ay) = anchor.sides();
            let at = |b: TargetBounds| {
                (
                    b.x + b.width * f64::from(ax + 1) / 2.,
                    b.y + b.height * f64::from(ay + 1) / 2.,
                )
            };
            let resize = Resize {
                width: Some(30.),
                height: Some(20.),
                lock_aspect: false,
                anchor,
            };
            let b = resize.apply(B);
            assert_eq!((b.width, b.height), (30., 20.));
            assert_eq!(at(b), at(B), "{anchor:?}");
            // Locked, both given: height doubles, so width doubles too.
            let b = Resize {
                lock_aspect: true,
                ..resize
            }
            .apply(B);
            assert_eq!((b.width, b.height), (40., 20.));
            assert_eq!(at(b), at(B), "{anchor:?}");
        }
    }

    #[test]
    fn rotate_is_clockwise_and_shift_snaps_the_result() {
        let c = (0., 0.);
        // Right to down is a quarter turn clockwise on a y-down canvas.
        assert!((rotate(c, (10., 0.), (0., 10.), 0., false) - 90.).abs() < 1e-9);
        assert!((rotate(c, (10., 0.), (0., -10.), 0., false) + 90.).abs() < 1e-9);
        // Across the ±180 seam the turn stays short.
        assert!((rotate(c, (-10., 1.), (-10., -1.), 0., false) - 11.42).abs() < 0.01);
        let turn = rotate(c, (10., 0.), (10., 2.), 0., false);
        assert!(turn > 11. && turn < 12.);
        assert_eq!(rotate(c, (10., 0.), (10., 2.), 0., true), 15.);
        // Snapping lands the shape's angle, not the turn, on a step.
        assert_eq!(rotate(c, (10., 0.), (10., 2.), 10., true), 5.);
        assert_eq!(rotate(c, (10., 0.), (10., 0.2), 5., true), -5.);
    }

    #[test]
    fn normalized_angles_match_the_angle_field_range() {
        assert_eq!(normalize_degrees(190.), -170.);
        assert_eq!(normalize_degrees(-180.), 180.);
        assert_eq!(normalize_degrees(540.), 180.);
        assert_eq!(normalize_degrees(-30.), -30.);
    }
}
