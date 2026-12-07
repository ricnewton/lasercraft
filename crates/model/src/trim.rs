//! Trim, as LightBurn's Trim tool and Studio's Scissors: remove the piece of
//! a vector between its nearest crossings with the shown vectors (itself
//! included) on either side of a point. A contour that nothing crosses is
//! removed whole, as LightBurn does.
use crate::compound::CompoundOutline;
use crate::model::{Document, Point, Shape};
use crate::path_ops::{path_contours, world_curves};
use kurbo::{BezPath, Line, ParamCurve, ParamCurveExtrema, ParamCurveNearest, PathEl, PathSeg};

/// One trim: the piece taken away and what is left of the shape, in world
/// millimetres. An outline with no contours means nothing is left.
#[derive(Clone, Debug)]
pub struct Trim {
    pub removed: BezPath,
    pub remaining: CompoundOutline,
}

/// Parameters closer than this along a contour are the same place.
const EPS: f64 = 1e-7;

struct Contour {
    segments: Vec<PathSeg>,
    closed: bool,
}

/// The contours of a path as segments, closing edges included and
/// zero-length segments left out.
fn contours(path: &BezPath) -> Vec<Contour> {
    let mut out: Vec<Contour> = Vec::new();
    let (mut start, mut last) = (kurbo::Point::ZERO, kurbo::Point::ZERO);
    for el in path.elements() {
        let segment = match *el {
            PathEl::MoveTo(p) => {
                (start, last) = (p, p);
                out.push(Contour {
                    segments: vec![],
                    closed: false,
                });
                continue;
            }
            PathEl::LineTo(p) => PathSeg::Line(Line::new(last, p)),
            PathEl::QuadTo(a, p) => PathSeg::Quad(kurbo::QuadBez::new(last, a, p)),
            PathEl::CurveTo(a, b, p) => PathSeg::Cubic(kurbo::CubicBez::new(last, a, b, p)),
            PathEl::ClosePath => {
                if let Some(c) = out.last_mut() {
                    c.closed = true;
                }
                PathSeg::Line(Line::new(last, start))
            }
        };
        last = segment.end();
        let size = segment.bounding_box().size();
        if let Some(c) = out.last_mut()
            && size.width + size.height > 0.
        {
            c.segments.push(segment);
        }
    }
    out.retain(|c| !c.segments.is_empty());
    out
}

/// Where `a` crosses `b`, as parameters on `a`. Lines are exact; two curves
/// meet within a micrometre, `b` being cut into short chords.
fn crossings(a: &PathSeg, b: &PathSeg) -> Vec<f64> {
    let padded = |s: &PathSeg| s.bounding_box().inflate(1e-6, 1e-6);
    if padded(a).intersect(padded(b)).is_zero_area() {
        return vec![];
    }
    match (a, b) {
        (_, PathSeg::Line(line)) => a
            .intersect_line(*line)
            .iter()
            .map(|i| i.segment_t)
            .collect(),
        (PathSeg::Line(line), _) => b.intersect_line(*line).iter().map(|i| i.line_t).collect(),
        _ => {
            let hull: f64 = match b {
                PathSeg::Quad(q) => (q.p1 - q.p0).hypot() + (q.p2 - q.p1).hypot(),
                PathSeg::Cubic(c) => {
                    (c.p1 - c.p0).hypot() + (c.p2 - c.p1).hypot() + (c.p3 - c.p2).hypot()
                }
                PathSeg::Line(_) => 0.,
            };
            let n = (hull / 0.05).ceil().clamp(8., 512.) as usize;
            (0..n)
                .flat_map(|k| {
                    let chord = Line::new(
                        b.eval(k as f64 / n as f64),
                        b.eval((k + 1) as f64 / n as f64),
                    );
                    a.intersect_line(chord).into_iter().map(|i| i.segment_t)
                })
                .collect()
        }
    }
}

/// The part of a contour between parameters `from` < `to`, counted in
/// segments; on a closed contour they may run past either end.
/// Where a looping cubic crosses itself, as parameters on it (both of each pair).
fn self_crossings(seg: &PathSeg) -> Vec<f64> {
    const N: usize = 8;
    if !matches!(seg, PathSeg::Cubic(_)) {
        return vec![];
    }
    let parts: Vec<PathSeg> = (0..N)
        .map(|i| seg.subsegment(i as f64 / N as f64..(i + 1) as f64 / N as f64))
        .collect();
    let mut ts = Vec::new();
    for i in 0..N {
        for j in (0..N).filter(|&j| j != i) {
            for t in crossings(&parts[i], &parts[j]) {
                // Neighbouring pieces meet at their shared end, which is no crossing.
                if (j == i + 1 && t > 1. - 1e-6) || (i == j + 1 && t < 1e-6) {
                    continue;
                }
                ts.push((i as f64 + t) / N as f64);
            }
        }
    }
    ts
}

fn piece(c: &Contour, from: f64, to: f64, path: &mut BezPath) {
    let n = c.segments.len() as f64;
    let mut k = from.floor();
    let mut started = false;
    while k < to {
        let (t0, t1) = ((from - k).max(0.), (to - k).min(1.));
        if t1 - t0 > EPS {
            let index = k.rem_euclid(n) as usize;
            let segment = c.segments[index].subsegment(t0..t1);
            if !started {
                path.move_to(segment.start());
                started = true;
            }
            path.push(segment.as_path_el());
        }
        k += 1.;
    }
}

fn whole(c: &Contour, path: &mut BezPath) {
    piece(c, 0., c.segments.len() as f64, path);
    if c.closed {
        path.close_path();
    }
}

/// The shown, unlocked vector shape whose outline passes nearest `point`,
/// within `tolerance` millimetres; the front-most on a tie.
pub fn trim_target(document: &Document, point: Point, tolerance: f64) -> Option<u64> {
    let p = kurbo::Point::new(point.x, point.y);
    document
        .shapes
        .iter()
        .rev()
        .filter(|s| document.pickable(s.id()))
        .filter_map(|s| {
            let path = world_curves(s).ok()?;
            let d = path
                .segments()
                .map(|seg| seg.nearest(p, 1e-9).distance_sq)
                .fold(f64::INFINITY, f64::min)
                .sqrt();
            (d <= tolerance).then_some((s.id(), d))
        })
        .fold(None, |best: Option<(u64, f64)>, (id, d)| match best {
            Some((_, b)) if b <= d => best,
            _ => Some((id, d)),
        })
        .map(|(id, _)| id)
}

/// Trim shape `shape_id` at `point`: find the piece of its outline under the
/// point (within `tolerance` mm), bounded by the nearest crossings with the
/// other shown vector shapes or itself on either side, and take it away.
/// What is left stays open. `None` when the shape is hidden, locked, not a
/// vector or not under the point.
pub fn trim_at(document: &Document, shape_id: u64, point: Point, tolerance: f64) -> Option<Trim> {
    let target = document.shapes.iter().find(|s| s.id() == shape_id)?;
    if !document.pickable(shape_id) || !tolerance.is_finite() {
        return None;
    }
    let own = contours(&world_curves(target).ok()?);
    let p = kurbo::Point::new(point.x, point.y);
    let (hit_contour, hit) = own
        .iter()
        .enumerate()
        .flat_map(|(ci, c)| {
            c.segments.iter().enumerate().map(move |(si, s)| {
                let near = s.nearest(p, 1e-9);
                (ci, si as f64 + near.t, near.distance_sq)
            })
        })
        .filter(|h| h.2.sqrt() <= tolerance)
        .min_by(|a, b| a.2.total_cmp(&b.2))
        .map(|(ci, h, _)| (ci, h))?;
    let cutters: Vec<PathSeg> = document
        .shapes
        .iter()
        .filter(|s| s.id() != shape_id && !document.is_hidden(s.id()))
        .filter(|s| !matches!(s, Shape::Bitmap { .. }))
        .filter_map(|s| world_curves(s).ok())
        .flat_map(|path| contours(&path))
        .flat_map(|c| c.segments)
        .chain(
            own.iter()
                .enumerate()
                .filter(|(ci, _)| *ci != hit_contour)
                .flat_map(|(_, c)| c.segments.iter().copied()),
        )
        .collect();

    let contour = &own[hit_contour];
    let n = contour.segments.len();
    let len = n as f64;
    let mut cuts = Vec::new();
    for (si, a) in contour.segments.iter().enumerate() {
        let mut ts: Vec<f64> = cutters.iter().flat_map(|b| crossings(a, b)).collect();
        // The contour crossing itself; neighbours meet at their shared node,
        // which is no crossing.
        ts.extend(self_crossings(a));
        for (sj, b) in contour.segments.iter().enumerate() {
            if sj == si {
                continue;
            }
            let next = (si + 1 < n || contour.closed) && sj == (si + 1) % n;
            let previous = (sj + 1 < n || contour.closed) && si == (sj + 1) % n;
            ts.extend(
                crossings(a, b)
                    .into_iter()
                    .filter(|&t| !(next && t > 1. - 1e-6) && !(previous && t < 1e-6)),
            );
        }
        cuts.extend(ts.into_iter().map(|t| si as f64 + t.clamp(0., 1.)));
    }
    let cuts: Vec<f64> = {
        let mut cuts: Vec<f64> = cuts
            .into_iter()
            .map(|s| if contour.closed { s.rem_euclid(len) } else { s })
            .filter(|&s| contour.closed || (s > EPS && s < len - EPS))
            .collect();
        cuts.sort_by(f64::total_cmp);
        cuts.dedup_by(|a, b| (*a - *b).abs() < EPS);
        if contour.closed && cuts.len() > 1 && cuts[0] + len - cuts[cuts.len() - 1] < EPS {
            cuts.pop();
        }
        cuts
    };

    let mut removed = BezPath::new();
    let mut remaining = BezPath::new();
    for (ci, c) in own.iter().enumerate() {
        if ci != hit_contour {
            whole(c, &mut remaining);
        }
    }
    let below = cuts.iter().copied().rfind(|&s| s < hit);
    let above = cuts.iter().copied().find(|&s| s > hit);
    if contour.closed {
        if cuts.len() < 2 {
            whole(contour, &mut removed);
        } else {
            let from = below.unwrap_or(cuts[cuts.len() - 1] - len);
            let to = above.unwrap_or(cuts[0] + len);
            piece(contour, from, to, &mut removed);
            piece(contour, to, from + len, &mut remaining);
        }
    } else {
        let (from, to) = (below.unwrap_or(0.), above.unwrap_or(len));
        piece(contour, from, to, &mut removed);
        if from > 0. {
            piece(contour, 0., from, &mut remaining);
        }
        if to < len {
            piece(contour, to, len, &mut remaining);
        }
    }
    Some(Trim {
        removed,
        remaining: CompoundOutline {
            contours: path_contours(&remaining).ok()?,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::curves::CurveTransform;

    fn pt(x: f64, y: f64) -> Point {
        Point { x, y }
    }
    fn line(id: u64, a: (f64, f64), b: (f64, f64)) -> Shape {
        Shape::Line {
            id,
            start: pt(a.0, a.1),
            end_point: pt(b.0 - a.0, b.1 - a.1),
            transform: CurveTransform::default(),
        }
    }
    fn moved(x: f64, y: f64) -> CurveTransform {
        CurveTransform {
            translate_x: x,
            translate_y: y,
            ..CurveTransform::default()
        }
    }
    fn document(shapes: Vec<Shape>) -> Document {
        Document {
            shapes,
            ..Document::default()
        }
    }
    type Ends = Vec<(bool, (f64, f64), (f64, f64))>;
    /// Each remaining contour as (closed, start, end).
    fn ends(trim: &Trim) -> Ends {
        let round = |p: Point| ((p.x * 1e4).round() / 1e4, (p.y * 1e4).round() / 1e4);
        trim.remaining
            .contours
            .iter()
            .map(|c| {
                (
                    c.closed,
                    round(c.start),
                    round(c.segments.last().unwrap().to()),
                )
            })
            .collect()
    }
    fn length(path: &BezPath) -> f64 {
        path.segments()
            .map(|s| kurbo::ParamCurveArclen::arclen(&s, 1e-9))
            .sum()
    }
    fn close(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-3, "{a} != {b}");
    }

    #[test]
    fn two_crossing_lines_lose_the_clicked_end() {
        let d = document(vec![
            line(1, (0., 10.), (20., 10.)),
            line(2, (10., 0.), (10., 20.)),
        ]);
        let trim = trim_at(&d, 1, pt(15., 10.2), 0.5).unwrap();
        assert_eq!(ends(&trim), [(false, (0., 10.), (10., 10.))]);
        close(length(&trim.removed), 10.);
        assert!(
            trim_at(&d, 1, pt(15., 12.), 0.5).is_none(),
            "nothing under the point"
        );
        assert_eq!(trim_target(&d, pt(10.2, 3.), 0.5), Some(2));
    }

    #[test]
    fn a_square_crossed_by_a_line_opens_between_the_crossings() {
        let square = Shape::Rectangle {
            id: 1,
            reflection: Default::default(),
            corners: Default::default(),
            x: 0.,
            y: 0.,
            width: 20.,
            height: 20.,
            transform: CurveTransform::default(),
        };
        let d = document(vec![square, line(2, (-5., 10.), (25., 10.))]);
        // The top edge and the upper halves of both sides go.
        let trim = trim_at(&d, 1, pt(10., 0.), 0.5).unwrap();
        close(length(&trim.removed), 40.);
        let [(false, a, b)] = ends(&trim)[..] else {
            panic!("{:?}", ends(&trim))
        };
        let mut e = [a, b];
        e.sort_by(|p, q| p.0.total_cmp(&q.0));
        assert_eq!(e, [(0., 10.), (20., 10.)]);
        // Trimming the line between the sides leaves its two stubs.
        let trim = trim_at(&d, 2, pt(10., 10.), 0.5).unwrap();
        assert_eq!(
            ends(&trim),
            [
                (false, (-5., 10.), (0., 10.)),
                (false, (20., 10.), (25., 10.))
            ]
        );
    }

    #[test]
    fn a_circle_crossed_twice_keeps_the_far_arc() {
        let circle = Shape::Ellipse {
            id: 1,
            radius_x: 10.,
            radius_y: 10.,
            transform: moved(50., 50.),
        };
        let d = document(vec![circle, line(2, (45., 30.), (45., 70.))]);
        // The line x = 45 cuts the circle where cos θ = -1/2: the left arc is a third.
        let trim = trim_at(&d, 1, pt(40.3, 50.), 0.5).unwrap();
        let circumference = 2. * std::f64::consts::PI * 10.;
        close(length(&trim.removed), circumference / 3.);
        let [(false, a, b)] = ends(&trim)[..] else {
            panic!("{:?}", ends(&trim))
        };
        close(a.0, 45.);
        close(b.0, 45.);
        close((a.1 - b.1).abs(), 2. * 75f64.sqrt());
        // The circle cuts the line in turn, on a curve.
        let trim = trim_at(&d, 2, pt(45., 50.), 0.5).unwrap();
        assert_eq!(ends(&trim).len(), 2);
        close(
            trim.remaining.contours[0].segments.last().unwrap().to().y,
            50. - 75f64.sqrt(),
        );
    }

    #[test]
    fn a_path_nothing_crosses_is_removed_whole() {
        let d = document(vec![
            line(1, (0., 0.), (10., 0.)),
            Shape::Ellipse {
                id: 2,
                radius_x: 5.,
                radius_y: 5.,
                transform: moved(50., 50.),
            },
        ]);
        let trim = trim_at(&d, 1, pt(5., 0.), 0.5).unwrap();
        assert!(trim.remaining.contours.is_empty());
        close(length(&trim.removed), 10.);
        let trim = trim_at(&d, 2, pt(55., 50.), 0.5).unwrap();
        assert!(trim.remaining.contours.is_empty());
    }

    #[test]
    fn a_self_crossing_path_trims_at_its_own_crossing_and_hidden_shapes_do_not_cut() {
        // A bow tie drawn as one open polyline: 0,0 → 10,10 → 10,0 → 0,10.
        let bow = Shape::Path {
            id: 1,
            points: vec![pt(0., 0.), pt(10., 10.), pt(10., 0.), pt(0., 10.)],
            transform: CurveTransform::default(),
        };
        let mut d = document(vec![bow, line(2, (8., -1.), (8., 11.))]);
        let trim = trim_at(&d, 1, pt(1., 1.), 0.3).unwrap();
        assert_eq!(ends(&trim), [(false, (5., 5.), (0., 10.))]);
        d.set_object_state(&[2], Some(false), Some(true));
        assert!(trim_at(&d, 2, pt(8., 5.), 0.3).is_none(), "locked");
        d.set_object_state(&[2], Some(true), Some(false));
        let trim = trim_at(&d, 1, pt(10., 5.), 0.3).unwrap();
        close(length(&trim.removed), 5f64.hypot(5.) * 2. + 10.);
    }

    #[test]
    fn a_looping_cubic_loses_only_its_loop() {
        use crate::curves::{CurveGeometry, CurveSegment};
        let loop_shape = Shape::CurvePath {
            id: 1,
            geometry: CurveGeometry {
                start: pt(20., 20.),
                segments: vec![CurveSegment::Cubic {
                    control1: pt(120., 120.),
                    control2: pt(-30., 120.),
                    to: pt(70., 20.),
                }],
            },
            transform: CurveTransform::default(),
        };
        let d = document(vec![loop_shape]);
        let trim = trim_at(&d, 1, pt(45., 95.), 2.).unwrap();
        let ends = ends(&trim);
        assert_eq!(ends.len(), 2, "{ends:?}");
        let near = |p: (f64, f64), q: (f64, f64)| (p.0 - q.0).hypot(p.1 - q.1) < 0.01;
        assert!(
            near(ends[0].1, (20., 20.)) && near(ends[0].2, (45., 50.)),
            "{ends:?}"
        );
        assert!(
            near(ends[1].1, (45., 50.)) && near(ends[1].2, (70., 20.)),
            "{ends:?}"
        );
    }
}
