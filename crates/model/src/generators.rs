//! Generators (Studio's Applications): a finger-joint box, a jigsaw puzzle and
//! a tag, as compound outlines in millimetres with their top-left at (0, 0).
//! Pure; the controller places them on the canvas.
use crate::compound::{CompoundOutline, OutlineContour};
use crate::curves::CurveSegment;
use crate::model::{DocumentError, Point};
use serde::{Deserialize, Serialize};
use std::f64::consts::{FRAC_PI_2, PI};

/// Largest side of anything generated, in millimetres.
pub const MAX_SIZE_MM: f64 = 1000.;
pub const MAX_FINGERS: usize = 99;
pub const MAX_PUZZLE_SIDE: u8 = 30;
/// Space between box panels laid out flat.
const PANEL_GAP_MM: f64 = 4.;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Generator {
    Box(BoxParams),
    Puzzle(PuzzleParams),
    Tag(TagParams),
}

/// A closed box with finger joints on every edge, its panels laid out flat.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct BoxParams {
    pub width_mm: f64,
    pub depth_mm: f64,
    pub height_mm: f64,
    /// The sizes are inside measurements (outer = inner + 2 × thickness).
    pub inner: bool,
    pub thickness_mm: f64,
    /// Nominal finger width; null picks 2.5 × thickness (less on short
    /// edges). Each edge gets an odd count of equal fingers at least this wide.
    pub finger_mm: Option<f64>,
    /// Kerf compensation: outlines grow by half of it on every side.
    pub kerf_mm: f64,
    /// Leave out the lid.
    pub open_top: bool,
}
impl Default for BoxParams {
    fn default() -> Self {
        Self {
            width_mm: 80.,
            depth_mm: 60.,
            height_mm: 40.,
            inner: false,
            thickness_mm: 3.,
            finger_mm: None,
            kerf_mm: 0.,
            open_top: false,
        }
    }
}

/// A jigsaw puzzle: the border and the cut lines between pieces, each line
/// drawn once.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct PuzzleParams {
    pub width_mm: f64,
    pub height_mm: f64,
    #[schemars(range(min = 1, max = 30))]
    pub rows: u8,
    #[schemars(range(min = 1, max = 30))]
    pub columns: u8,
    /// The same seed always gives the same pieces.
    pub seed: u64,
    /// Tab size, percent of the piece side (10–25).
    pub tab_percent: f64,
}
impl Default for PuzzleParams {
    fn default() -> Self {
        Self {
            width_mm: 150.,
            height_mm: 100.,
            rows: 4,
            columns: 6,
            seed: 1,
            tab_percent: 20.,
        }
    }
}

/// A rounded rectangle tag with an optional round hole.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct TagParams {
    pub width_mm: f64,
    pub height_mm: f64,
    pub corner_radius_mm: f64,
    /// 0 for no hole.
    pub hole_diameter_mm: f64,
    /// Centre of the hole from the tag's top-left corner.
    pub hole_x_mm: f64,
    pub hole_y_mm: f64,
}
impl Default for TagParams {
    fn default() -> Self {
        Self {
            width_mm: 50.,
            height_mm: 25.,
            corner_radius_mm: 4.,
            hole_diameter_mm: 5.,
            hole_x_mm: 7.,
            hole_y_mm: 12.5,
        }
    }
}

impl Generator {
    /// One outline per shape to add, or a plain refusal of the parameters.
    pub fn outlines(&self) -> Result<Vec<CompoundOutline>, DocumentError> {
        match self {
            Self::Box(p) => {
                let gap = PANEL_GAP_MM + p.kerf_mm;
                let (mut x, mut y, mut row_height) = (0., 0., 0f64);
                let mut outlines = Vec::new();
                for (index, panel) in box_panels(p)?.into_iter().enumerate() {
                    // Two panels a row: the matching pairs side by side, so
                    // a box up to about 145 mm wide fits a 300 mm bed.
                    if index > 0 && index % 2 == 0 {
                        (x, y, row_height) = (0., y + row_height + gap, 0.);
                    }
                    let (left, top, right, bottom) = extent(&panel);
                    let at: Vec<_> = panel
                        .iter()
                        .map(|q| point(q.x - left + x, q.y - top + y))
                        .collect();
                    outlines.push(polygon(&at));
                    x += right - left + gap;
                    row_height = row_height.max(bottom - top);
                }
                Ok(outlines)
            }
            Self::Puzzle(p) => puzzle(p),
            Self::Tag(p) => tag(p).map(|outline| vec![outline]),
        }
    }
}

fn point(x: f64, y: f64) -> Point {
    Point { x, y }
}
fn size_ok(value: f64, min: f64) -> bool {
    value.is_finite() && (min..=MAX_SIZE_MM).contains(&value)
}
fn extent(points: &[Point]) -> (f64, f64, f64, f64) {
    points.iter().fold(
        (f64::MAX, f64::MAX, f64::MIN, f64::MIN),
        |(l, t, r, b), p| (l.min(p.x), t.min(p.y), r.max(p.x), b.max(p.y)),
    )
}
fn polygon(points: &[Point]) -> CompoundOutline {
    contour(
        points[0],
        points[1..].iter().map(|&to| CurveSegment::Line { to }),
        true,
    )
}
fn contour(
    start: Point,
    segments: impl IntoIterator<Item = CurveSegment>,
    closed: bool,
) -> CompoundOutline {
    CompoundOutline {
        contours: vec![OutlineContour {
            start,
            segments: segments.into_iter().collect(),
            closed,
        }],
    }
}

/// How a panel edge meets its neighbour. `Tabs` owns the even fingers
/// (both ends), `Slots` the odd ones; an odd count makes both symmetric.
#[derive(Clone, Copy, PartialEq)]
enum Edge {
    Free,
    Tabs(usize),
    Slots(usize),
}

/// Panels in local coordinates, kerf applied: front, back, left, right,
/// bottom, then the top unless the box is open. Front and back hold tabs on
/// every edge and own the box corners; left and right hold tabs against
/// bottom and top; bottom and top hold slots only.
fn box_panels(p: &BoxParams) -> Result<Vec<Vec<Point>>, DocumentError> {
    let t = p.thickness_mm;
    if !(t.is_finite() && (0.5..=20.).contains(&t)) {
        return Err("Material thickness must be between 0.5 and 20 mm".into());
    }
    if p.finger_mm
        .is_some_and(|finger| !finger.is_finite() || finger < t)
    {
        return Err("Finger width must be at least the material thickness".into());
    }
    if !(p.kerf_mm.is_finite() && (0. ..=1.).contains(&p.kerf_mm)) {
        return Err("Kerf must be between 0 and 1 mm".into());
    }
    let grow = if p.inner { 2. * t } else { 0. };
    let mut sizes = [0.; 3];
    let mut fingers = [0; 3];
    for (i, (name, size)) in [
        ("Width", p.width_mm),
        ("Depth", p.depth_mm),
        ("Height", p.height_mm),
    ]
    .into_iter()
    .enumerate()
    {
        let outer = size + grow;
        if !size_ok(outer, 10.) {
            return Err(format!("{name} must be between 10 and {MAX_SIZE_MM} mm outside").into());
        }
        // Auto: 2.5 × thickness, narrower (down to the thickness) on short edges.
        let finger = p
            .finger_mm
            .unwrap_or((2.5 * t).min((outer - 2. * t) / 3.).max(t));
        let count = ((outer - 2. * t) / finger + 1e-9).floor().max(0.) as usize;
        let count = count.saturating_sub(1 - count % 2);
        if count < 3 {
            return Err(format!(
                "{name} is too short for 3 fingers of {finger} mm; make it larger or the fingers narrower"
            )
            .into());
        }
        if count > MAX_FINGERS {
            return Err(format!(
                "{name} would need {count} fingers (at most {MAX_FINGERS}); use wider fingers"
            )
            .into());
        }
        (sizes[i], fingers[i]) = (outer, count);
    }
    let [w, d, h] = sizes;
    let [nx, ny, nz] = fingers;
    let lid = |edge| if p.open_top { Edge::Free } else { edge };
    let front = (
        w,
        h,
        [
            lid(Edge::Tabs(nx)),
            Edge::Tabs(nz),
            Edge::Tabs(nx),
            Edge::Tabs(nz),
        ],
    );
    let side = (
        d,
        h,
        [
            lid(Edge::Tabs(ny)),
            Edge::Slots(nz),
            Edge::Tabs(ny),
            Edge::Slots(nz),
        ],
    );
    let bottom = (
        w,
        d,
        [
            Edge::Slots(nx),
            Edge::Slots(ny),
            Edge::Slots(nx),
            Edge::Slots(ny),
        ],
    );
    let mut panels = vec![front, front, side, side, bottom];
    if !p.open_top {
        panels.push(bottom);
    }
    Ok(panels
        .into_iter()
        .map(|(a, b, edges)| grown(&panel(a, b, t, edges), p.kerf_mm / 2.))
        .collect())
}

/// A rectangular panel `a` × `b` with fingers `t` deep, clockwise on screen
/// from the top-left, with collinear points removed.
fn panel(a: f64, b: f64, t: f64, edges: [Edge; 4]) -> Vec<Point> {
    let corners = [point(0., 0.), point(a, 0.), point(a, b), point(0., b)];
    let dirs = [point(1., 0.), point(0., 1.), point(-1., 0.), point(0., -1.)];
    let filled = |k: usize| {
        ![edges[(k + 3) % 4], edges[k]]
            .iter()
            .any(|e| matches!(e, Edge::Slots(_)))
    };
    let mut out: Vec<Point> = Vec::new();
    for k in 0..4 {
        let (from, dir, inward) = (corners[k], dirs[k], dirs[(k + 1) % 4]);
        let at = |s: f64, depth: f64| {
            point(
                from.x + s * dir.x + depth * inward.x,
                from.y + s * dir.y + depth * inward.y,
            )
        };
        let length = if k % 2 == 0 { a } else { b };
        // A corner the panel doesn't own is notched t × t.
        let corner = |k| if filled(k) { 0. } else { t };
        out.push(at(corner(k), corner(k)));
        out.push(at(t, corner(k)));
        let (count, owns_even) = match edges[k] {
            Edge::Free => (1, true),
            Edge::Tabs(n) => (n, true),
            Edge::Slots(n) => (n, false),
        };
        let step = (length - 2. * t) / count as f64;
        for i in 0..count {
            let depth = if (i % 2 == 0) == owns_even { 0. } else { t };
            let s = t + step * i as f64;
            out.push(at(s, depth));
            out.push(at(s + step, depth));
        }
        out.push(at(length - t, corner((k + 1) % 4)));
    }
    simplify(out)
}

/// Drop repeated and collinear points of a closed polygon.
fn simplify(points: Vec<Point>) -> Vec<Point> {
    let mut out: Vec<Point> = Vec::with_capacity(points.len());
    let close = |p: Point, q: Point| (p.x - q.x).abs() < 1e-9 && (p.y - q.y).abs() < 1e-9;
    for p in points {
        if out.last().is_none_or(|&q| !close(p, q)) {
            out.push(p);
        }
    }
    while out.len() > 1 && close(out[0], out[out.len() - 1]) {
        out.pop();
    }
    let n = out.len();
    let straight = |i: usize| {
        let (a, b, c) = (out[(i + n - 1) % n], out[i], out[(i + 1) % n]);
        ((b.x - a.x) * (c.y - b.y) - (b.y - a.y) * (c.x - b.x)).abs() < 1e-9
    };
    let keep: Vec<bool> = (0..n).map(|i| !straight(i)).collect();
    out.into_iter()
        .zip(keep)
        .filter_map(|(p, keep)| keep.then_some(p))
        .collect()
}

/// Offset a clockwise, axis-aligned polygon outward by `by`: every corner is
/// a right angle, so each vertex moves along both outward edge normals.
fn grown(points: &[Point], by: f64) -> Vec<Point> {
    let n = points.len();
    let outward = |a: Point, b: Point| {
        let len = ((b.x - a.x).powi(2) + (b.y - a.y).powi(2)).sqrt();
        point((b.y - a.y) / len, -(b.x - a.x) / len)
    };
    (0..n)
        .map(|i| {
            let (prev, here, next) = (points[(i + n - 1) % n], points[i], points[(i + 1) % n]);
            let (a, b) = (outward(prev, here), outward(here, next));
            point(here.x + by * (a.x + b.x), here.y + by * (a.y + b.y))
        })
        .collect()
}

/// SplitMix64: a small, fixed pseudo-random sequence for puzzle shapes.
struct Random(u64);
impl Random {
    fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) >> 11) as f64 / (1u64 << 53) as f64
    }
    fn jitter(&mut self) -> f64 {
        (self.next() * 2. - 1.) * 0.04
    }
}

fn puzzle(p: &PuzzleParams) -> Result<Vec<CompoundOutline>, DocumentError> {
    let (w, h) = (p.width_mm, p.height_mm);
    if !size_ok(w, 10.) || !size_ok(h, 10.) {
        return Err(format!("Puzzle sides must be between 10 and {MAX_SIZE_MM} mm").into());
    }
    let sides = 1..=MAX_PUZZLE_SIDE;
    if !sides.contains(&p.rows)
        || !sides.contains(&p.columns)
        || u16::from(p.rows) * u16::from(p.columns) < 2
    {
        return Err(
            format!("Use 1 to {MAX_PUZZLE_SIDE} rows and columns, and at least 2 pieces").into(),
        );
    }
    let (pw, ph) = (w / f64::from(p.columns), h / f64::from(p.rows));
    if pw.min(ph) < 5. {
        return Err("Pieces must be at least 5 mm; use fewer rows or columns".into());
    }
    if !(p.tab_percent.is_finite() && (10. ..=25.).contains(&p.tab_percent)) {
        return Err("Tab size must be between 10 and 25 %".into());
    }
    let t = p.tab_percent / 200.;
    let mut random = Random(p.seed);
    let mut lines = Vec::new();
    // Horizontal lines run along x and bulge along y; vertical lines the reverse.
    for (count, pieces, along, across, horizontal) in [
        (p.rows, p.columns, pw, ph, true),
        (p.columns, p.rows, ph, pw, false),
    ] {
        for line in 1..count {
            let map = |u: f64, v: f64| {
                let (a, b) = (u * along, f64::from(line) * across + v * across);
                if horizontal { point(a, b) } else { point(b, a) }
            };
            let mut segments = Vec::new();
            // Each piece's edge leaves the joint along the line the last one
            // entered it, so the cut stays smooth.
            let mut entry = random.jitter();
            for piece in 0..pieces {
                let u0 = f64::from(piece);
                let flip = if random.next() < 0.5 { -1. } else { 1. };
                let [b, c, d, e] = [0; 4].map(|_| random.jitter());
                let a = -entry * flip;
                let q = |u: f64, v: f64| map(u0 + u, flip * v);
                let knob = [
                    (0.2, a),
                    (0.5 + b + d, -t + c),
                    (0.5 - t + b, t + c),
                    (0.5 - 2. * t + b - d, 3. * t + c),
                    (0.5 + 2. * t + b - d, 3. * t + c),
                    (0.5 + t + b, t + c),
                    (0.5 + b + d, -t + c),
                    (0.8, e),
                    (1., 0.),
                ];
                for cubic in knob.chunks(3) {
                    segments.push(CurveSegment::Cubic {
                        control1: q(cubic[0].0, cubic[0].1),
                        control2: q(cubic[1].0, cubic[1].1),
                        to: q(cubic[2].0, cubic[2].1),
                    });
                }
                entry = e * flip;
            }
            lines.push(OutlineContour {
                start: map(0., 0.),
                segments,
                closed: false,
            });
        }
    }
    let border = polygon(&[point(0., 0.), point(w, 0.), point(w, h), point(0., h)]);
    Ok(vec![border, CompoundOutline { contours: lines }])
}

fn tag(p: &TagParams) -> Result<CompoundOutline, DocumentError> {
    let (w, h, r) = (p.width_mm, p.height_mm, p.corner_radius_mm);
    if !size_ok(w, 5.) || !size_ok(h, 5.) {
        return Err(format!("Tag sides must be between 5 and {MAX_SIZE_MM} mm").into());
    }
    if !(r.is_finite() && (0. ..=w.min(h) / 2.).contains(&r)) {
        return Err(format!("Corner radius must be between 0 and {} mm", w.min(h) / 2.).into());
    }
    let hole = p.hole_diameter_mm / 2.;
    if !(hole == 0. || (0.5..=MAX_SIZE_MM).contains(&hole)) {
        return Err("Hole diameter must be 0 (no hole) or at least 1 mm".into());
    }
    // Distance from the hole centre to the rounded rectangle's edge.
    let (qx, qy) = (
        (p.hole_x_mm - w / 2.).abs() - (w / 2. - r),
        (p.hole_y_mm - h / 2.).abs() - (h / 2. - r),
    );
    let inside = r - qx.max(0.).hypot(qy.max(0.)) - qx.max(qy).min(0.);
    if hole > 0. && (inside.is_nan() || inside < hole + 1.) {
        return Err("The hole must lie inside the tag with at least 1 mm to spare".into());
    }
    let mut segments = Vec::new();
    let corners = [(w - r, r), (w - r, h - r), (r, h - r), (r, r)];
    let mut from = point(r, 0.);
    for (quarter, (cx, cy)) in corners.into_iter().enumerate() {
        let start = -FRAC_PI_2 + quarter as f64 * FRAC_PI_2;
        let on = |angle: f64| point(cx + r * angle.cos(), cy + r * angle.sin());
        let (begin, end) = (on(start), on(start + FRAC_PI_2));
        if (begin.x - from.x).hypot(begin.y - from.y) > 1e-9 {
            segments.push(CurveSegment::Line { to: begin });
        }
        if r > 0. {
            segments.push(CurveSegment::Arc {
                center: point(cx, cy),
                axis_u: point(r, 0.),
                axis_v: point(0., r),
                start_angle: start,
                sweep_angle: FRAC_PI_2,
                to: end,
            });
        }
        from = end;
    }
    let mut outline = contour(point(r, 0.), segments, true);
    if hole > 0. {
        // Drawn the other way round, so the hole stays open when filled.
        let center = point(p.hole_x_mm, p.hole_y_mm);
        let arc = |start: f64, to: Point| CurveSegment::Arc {
            center,
            axis_u: point(hole, 0.),
            axis_v: point(0., hole),
            start_angle: start,
            sweep_angle: -PI,
            to,
        };
        let east = point(center.x + hole, center.y);
        outline.contours.push(OutlineContour {
            start: east,
            segments: vec![arc(0., point(center.x - hole, center.y)), arc(-PI, east)],
            closed: true,
        });
    }
    Ok(outline)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inside(polygon: &[Point], x: f64, y: f64) -> bool {
        let mut inside = false;
        for (i, a) in polygon.iter().enumerate() {
            let b = polygon[(i + 1) % polygon.len()];
            if (a.y > y) != (b.y > y) && x < a.x + (y - a.y) * (b.x - a.x) / (b.y - a.y) {
                inside = !inside;
            }
        }
        inside
    }

    /// Walk the shared bar of two mating edges: at every point exactly one
    /// panel has material. Returns how many separate tabs the first one has.
    fn mate(
        (a, at_a): (&[Point], impl Fn(f64) -> (f64, f64)),
        (b, at_b): (&[Point], impl Fn(f64) -> (f64, f64)),
        length: f64,
    ) -> usize {
        let (mut tabs, mut previous) = (0, false);
        for i in 0..2000 {
            let s = (i as f64 + 0.5) / 2000. * length;
            let (ax, ay) = at_a(s);
            let (bx, by) = at_b(s);
            let here = inside(a, ax, ay);
            assert_ne!(here, inside(b, bx, by), "both or neither panel at {s} mm");
            tabs += usize::from(here && !previous);
            previous = here;
        }
        tabs
    }

    #[test]
    fn box_joints_mate_on_every_edge() {
        let p = BoxParams::default();
        let panels = box_panels(&p).unwrap();
        assert_eq!(panels.len(), 6);
        let (w, d, h, t) = (80., 60., 40., 3.);
        let [front, _, left, _, bottom, top] = &panels[..] else {
            unreachable!()
        };
        let mid = t / 2.;
        // Width edge: front's bottom against bottom's front; 9 fingers of
        // 74/9 mm, front holds 5 of them plus both corners (one run each end).
        let tabs = mate((front, |s| (s, h - mid)), (bottom, |s| (s, mid)), w);
        assert_eq!(tabs, 5);
        mate((front, |s| (s, mid)), (top, |s| (s, mid)), w);
        // Height edge: front's left against left's left.
        mate((front, |s| (mid, s)), (left, |s| (mid, s)), h);
        // Depth edge: left's bottom against bottom's left; corners belong to
        // the front and back, so skip them.
        let tabs = mate(
            (left, |s| (s + t, h - mid)),
            (bottom, |s| (mid, s + t)),
            d - 2. * t,
        );
        assert_eq!(tabs, 4, "7 fingers on 54 mm: 4 tabs, 3 slots");
    }

    #[test]
    fn box_panels_lay_out_two_a_row() {
        let coaster_box = BoxParams {
            width_mm: 92.,
            depth_mm: 92.,
            height_mm: 32.,
            ..BoxParams::default()
        };
        let outlines = Generator::Box(coaster_box).outlines().unwrap();
        let bounds: Vec<_> = outlines
            .iter()
            .map(|o| o.analytic_bounds(Default::default()).unwrap())
            .collect();
        let right = bounds.iter().map(|b| b.x + b.width).fold(0., f64::max);
        let bottom = bounds.iter().map(|b| b.y + b.height).fold(0., f64::max);
        assert!(right < 200. && bottom < 200., "{right} × {bottom}");
        for pair in bounds.chunks(2) {
            assert_eq!(pair[0].y, pair[1].y, "a pair shares its row");
        }
    }

    #[test]
    fn box_sizes_kerf_and_open_top() {
        let inner = BoxParams {
            inner: true,
            kerf_mm: 0.2,
            open_top: true,
            ..BoxParams::default()
        };
        let panels = box_panels(&inner).unwrap();
        assert_eq!(panels.len(), 5);
        let (l, t, r, b) = extent(&panels[0]);
        assert!((r - l - 86.2).abs() < 1e-9 && (b - t - 46.2).abs() < 1e-9);
        let outlines = Generator::Box(inner).outlines().unwrap();
        assert_eq!(outlines.len(), 5);
        let bounds: Vec<_> = outlines
            .iter()
            .map(|o| o.analytic_bounds(Default::default()).unwrap())
            .collect();
        for (i, a) in bounds.iter().enumerate() {
            for b in &bounds[i + 1..] {
                let apart = a.x + a.width < b.x
                    || b.x + b.width < a.x
                    || a.y + a.height < b.y
                    || b.y + b.height < a.y;
                assert!(apart, "panels overlap: {a:?} {b:?}");
            }
        }
    }

    #[test]
    fn refuses_unusable_parameters() {
        let error = |g: Generator| g.outlines().unwrap_err().to_string();
        let thin = BoxParams {
            finger_mm: Some(2.),
            ..BoxParams::default()
        };
        assert!(error(Generator::Box(thin)).contains("at least the material thickness"));
        let many = BoxParams {
            width_mm: 900.,
            thickness_mm: 1.,
            finger_mm: Some(1.),
            ..BoxParams::default()
        };
        assert!(error(Generator::Box(many)).contains("fingers (at most 99)"));
        let short = BoxParams {
            height_mm: 20.,
            finger_mm: Some(6.),
            ..BoxParams::default()
        };
        assert!(error(Generator::Box(short)).contains("Height is too short"));
        let huge = BoxParams {
            width_mm: 2000.,
            ..BoxParams::default()
        };
        assert!(error(Generator::Box(huge)).contains("between 10 and 1000"));
        let one = PuzzleParams {
            rows: 1,
            columns: 1,
            ..PuzzleParams::default()
        };
        assert!(error(Generator::Puzzle(one)).contains("at least 2 pieces"));
        for width_mm in [10., 11., 12.] {
            let tight = BoxParams {
                width_mm,
                thickness_mm: 5.,
                ..BoxParams::default()
            };
            assert!(Generator::Box(tight).outlines().is_err(), "{width_mm}");
        }
        let wide = BoxParams {
            finger_mm: Some(500.),
            ..BoxParams::default()
        };
        assert!(error(Generator::Box(wide)).contains("too short"));
        let many = PuzzleParams {
            rows: 16,
            columns: 16,
            ..PuzzleParams::default()
        };
        assert!(Generator::Puzzle(many).outlines().is_ok());
        let outside = TagParams {
            hole_x_mm: 1.,
            ..TagParams::default()
        };
        assert!(error(Generator::Tag(outside)).contains("inside the tag"));
    }

    #[test]
    fn puzzles_repeat_from_their_seed_and_draw_each_line_once() {
        let p = PuzzleParams::default();
        let a = Generator::Puzzle(p.clone()).outlines().unwrap();
        assert_eq!(a, Generator::Puzzle(p.clone()).outlines().unwrap());
        let other = PuzzleParams { seed: 2, ..p };
        assert_ne!(a, Generator::Puzzle(other).outlines().unwrap());
        assert!(a[0].is_closed());
        // 3 horizontal and 5 vertical lines, three curves per piece edge.
        assert_eq!(a[1].contours.len(), 8);
        assert_eq!(a[1].contours[0].segments.len(), 18);
        let bounds = a[1].analytic_bounds(Default::default()).unwrap();
        assert!(bounds.x >= -1e-9 && bounds.x + bounds.width <= 150. + 1e-9);
    }

    #[test]
    fn tags_have_a_hole_inside_rounded_corners() {
        let tag = Generator::Tag(TagParams::default()).outlines().unwrap();
        assert_eq!(tag.len(), 1);
        assert_eq!(tag[0].contours.len(), 2);
        let bounds = tag[0].analytic_bounds(Default::default()).unwrap();
        assert!((bounds.width - 50.).abs() < 1e-6 && (bounds.height - 25.).abs() < 1e-6);
        let square = TagParams {
            corner_radius_mm: 0.,
            hole_diameter_mm: 0.,
            ..TagParams::default()
        };
        let square = Generator::Tag(square).outlines().unwrap();
        assert_eq!(square[0].contours.len(), 1);
        assert_eq!(square[0].contours[0].segments.len(), 4);
    }
}
