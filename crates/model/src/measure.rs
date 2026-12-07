//! Measure tool maths: distance, angle, snap choice and angle constraint.
//! Angles are degrees counter-clockwise from +X as seen on screen (Y down).
use crate::model::{Document, Point};
use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Measurement {
    pub distance: f64,
    pub dx: f64,
    pub dy: f64,
    pub angle_degrees: f64,
}

pub fn measure(from: Point, to: Point) -> Measurement {
    let (dx, dy) = (to.x - from.x, to.y - from.y);
    Measurement {
        distance: dx.hypot(dy),
        dx,
        dy,
        angle_degrees: (from.y - to.y).atan2(dx).to_degrees(),
    }
}

/// `to` turned about `from` to the nearest multiple of `step_degrees`, keeping its distance.
pub fn constrain(from: Point, to: Point, step_degrees: f64) -> Point {
    let m = measure(from, to);
    let angle = ((m.angle_degrees / step_degrees).round() * step_degrees).to_radians();
    Point {
        x: from.x + m.distance * angle.cos(),
        y: from.y - m.distance * angle.sin(),
    }
}

/// Bounds corners and centres of every shape with finite bounds.
pub fn snap_candidates(document: &Document) -> Vec<Point> {
    document
        .shapes
        .iter()
        .map(|shape| shape.bounds())
        .filter(|(x, y, w, h)| [x, y, w, h].into_iter().all(|v| v.is_finite()))
        .flat_map(|(x, y, w, h)| {
            [(0., 0.), (1., 0.), (0., 1.), (1., 1.), (0.5, 0.5)].map(|(u, v)| Point {
                x: x + u * w,
                y: y + v * h,
            })
        })
        .collect()
}

/// The candidate nearest `at` within `tolerance`, if any.
pub fn snap(at: Point, candidates: &[Point], tolerance: f64) -> Option<Point> {
    candidates
        .iter()
        .map(|&c| (measure(at, c).distance, c))
        .filter(|(d, _)| *d <= tolerance)
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, c)| c)
}

/// Clear space between two `(x, y, width, height)` boxes along X and Y; 0 where they overlap.
pub fn bounds_gap(a: (f64, f64, f64, f64), b: (f64, f64, f64, f64)) -> (f64, f64) {
    let axis = |a0: f64, a1: f64, b0: f64, b1: f64| (b0 - (a0 + a1)).max(a0 - (b0 + b1)).max(0.);
    (axis(a.0, a.2, b.0, b.2), axis(a.1, a.3, b.1, b.3))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(x: f64, y: f64) -> Point {
        Point { x, y }
    }

    #[test]
    fn measures_distance_deltas_and_screen_angle() {
        let m = measure(p(10., 20.), p(13., 16.));
        assert_eq!((m.distance, m.dx, m.dy), (5., 3., -4.));
        assert!((m.angle_degrees - 53.130_102).abs() < 1e-5);
        assert_eq!(measure(p(0., 0.), p(0., 5.)).angle_degrees, -90.);
        assert_eq!(measure(p(0., 0.), p(-1., 0.)).angle_degrees, 180.);
        assert_eq!(measure(p(1., 1.), p(1., 1.)).angle_degrees, 0.);
    }

    #[test]
    fn constrains_to_angle_steps_keeping_distance() {
        let to = constrain(p(0., 0.), p(10., -1.), 15.);
        assert!((to.x - 10f64.hypot(1.)).abs() < 1e-9 && to.y.abs() < 1e-9);
        let to = constrain(p(0., 0.), p(10., -9.), 15.);
        let m = measure(p(0., 0.), to);
        assert!((m.angle_degrees - 45.).abs() < 1e-9);
        assert!((m.distance - 10f64.hypot(9.)).abs() < 1e-9);
    }

    #[test]
    fn snaps_to_the_nearest_candidate_within_tolerance() {
        let document = Document {
            shapes: serde_json::from_value(serde_json::json!([
                {"kind":"rectangle","id":1,"x":10,"y":20,"width":30,"height":40}
            ]))
            .unwrap(),
            ..Default::default()
        };
        let candidates = snap_candidates(&document);
        assert_eq!(candidates.len(), 5);
        assert!(candidates.contains(&p(40., 60.)) && candidates.contains(&p(25., 40.)));
        assert_eq!(snap(p(24., 41.), &candidates, 2.), Some(p(25., 40.)));
        assert_eq!(snap(p(11., 21.), &candidates, 2.), Some(p(10., 20.)));
        assert_eq!(snap(p(18., 30.), &candidates, 2.), None);
    }

    #[test]
    fn gap_is_clear_space_per_axis() {
        assert_eq!(bounds_gap((0., 0., 10., 10.), (15., 2., 5., 5.)), (5., 0.));
        assert_eq!(
            bounds_gap((15., 30., 5., 5.), (0., 0., 10., 10.)),
            (5., 20.)
        );
        assert_eq!(bounds_gap((0., 0., 10., 10.), (5., 5., 10., 10.)), (0., 0.));
    }
}
