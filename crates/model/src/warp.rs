//! Studio's "Warp" presets (the same set as Photoshop's "Warp Text"): an
//! envelope that bends a finished text outline.
//!
//! Studio's exact geometry per preset wasn't recorded, so these envelopes are
//! our own well-known formulas, not measurements: each preset maps the ink box
//! to a deformed envelope, a point moving by its normalised place in the box,
//! and the two perspective terms then grow one side of the result. A warp is
//! not affine, so each segment is split into short cubics whose ends and
//! tangents are mapped exactly; the error is far below a laser's kerf.
use crate::{
    compound::{CompoundOutline, MAX_OUTLINE_SEGMENTS, OutlineContour},
    curves::{CurveError, CurveSegment, CurveTransform},
    model::Point,
};
use serde::{Deserialize, Serialize};
use std::f64::consts::PI;

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum WarpStyle {
    #[default]
    Arc,
    ArcLower,
    ArcUpper,
    Arch,
    Bulge,
    Shell,
    Flower,
    Wave,
    Flag,
    Fish,
    Rise,
    FishEye,
    Inflate,
    Squeeze,
    Twist,
    /// Studio's Custom tab: the box bends to an envelope of eight handles.
    Custom,
}
impl WarpStyle {
    pub const ALL: [(Self, &'static str); 15] = [
        (Self::Arc, "Arc"),
        (Self::ArcLower, "Arc Lower"),
        (Self::ArcUpper, "Arc Upper"),
        (Self::Arch, "Arch"),
        (Self::Bulge, "Bulge"),
        (Self::Shell, "Shell"),
        (Self::Flower, "Flower"),
        (Self::Wave, "Wave"),
        (Self::Flag, "Flag"),
        (Self::Fish, "Fish"),
        (Self::Rise, "Rise"),
        (Self::FishEye, "Fish Eye"),
        (Self::Inflate, "Inflate"),
        (Self::Squeeze, "Squeeze"),
        (Self::Twist, "Twist"),
    ];
}
/// Vertical applies the preset turned a quarter, along the box's height.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum WarpDirection {
    #[default]
    Horizontal,
    Vertical,
}
impl WarpDirection {
    fn is_horizontal(&self) -> bool {
        *self == Self::Horizontal
    }
}
fn is_zero(value: &f64) -> bool {
    *value == 0.
}
/// A custom envelope's handles: the corners and edge midpoints of the
/// normalised ink box (−1 … 1 each way, y down), clockwise from top left.
pub const ENVELOPE_HANDLES: [(f64, f64); 8] = [
    (-1., -1.),
    (0., -1.),
    (1., -1.),
    (1., 0.),
    (1., 1.),
    (0., 1.),
    (-1., 1.),
    (-1., 0.),
];
/// How far a handle may move from its place, in half box sizes.
pub const ENVELOPE_LIMIT: f64 = 2.;
pub type Envelope = [[f64; 2]; 8];
fn is_flat(envelope: &Envelope) -> bool {
    *envelope == Envelope::default()
}
/// A preset warp; the percentages are −100 to 100. A custom warp moves the
/// box's corners and edge midpoints instead.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Warp {
    pub style: WarpStyle,
    #[serde(default, skip_serializing_if = "WarpDirection::is_horizontal")]
    pub direction: WarpDirection,
    /// Bend in percent ("Warp Value"); a custom warp has none.
    #[serde(default, skip_serializing_if = "is_zero")]
    #[schemars(range(min = -100, max = 100))]
    pub value: f64,
    /// Horizontal perspective in percent: positive makes the right side taller.
    #[serde(default, skip_serializing_if = "is_zero")]
    #[schemars(range(min = -100, max = 100))]
    pub horizontal: f64,
    /// Vertical perspective in percent: positive makes the bottom wider.
    #[serde(default, skip_serializing_if = "is_zero")]
    #[schemars(range(min = -100, max = 100))]
    pub vertical: f64,
    /// A custom warp's handle offsets, in `ENVELOPE_HANDLES` order, as
    /// [x, y] in half box sizes (−2 … 2): an edge bends as the parabola
    /// through its corners and midpoint, and the inside follows the edges.
    #[serde(default, skip_serializing_if = "is_flat")]
    pub envelope: Envelope,
}
impl Default for Warp {
    /// Studio's defaults: Arc, 50 %, no perspective.
    fn default() -> Self {
        Self {
            style: WarpStyle::Arc,
            direction: WarpDirection::Horizontal,
            value: 50.,
            horizontal: 0.,
            vertical: 0.,
            envelope: Envelope::default(),
        }
    }
}
/// Short pieces per box diagonal; each piece is a cubic.
const PIECES_PER_DIAGONAL: f64 = 48.;
const MAX_PIECES_PER_SEGMENT: usize = 64;

impl Warp {
    pub fn validate(&self) -> Result<(), String> {
        for value in [self.value, self.horizontal, self.vertical] {
            if !value.is_finite() || !(-100.0..=100.0).contains(&value) {
                return Err("Warp values must be −100% to 100%".into());
            }
        }
        if self.style != WarpStyle::Custom && !is_flat(&self.envelope) {
            return Err("Only a custom warp has an envelope".into());
        }
        if !self
            .envelope
            .iter()
            .flatten()
            .all(|v| v.is_finite() && v.abs() <= ENVELOPE_LIMIT)
        {
            return Err("Warp envelope handles must stay within two box sizes".into());
        }
        Ok(())
    }
    /// Clamps the percentages to −100 … 100, as Studio's fields do.
    pub fn clamped(self) -> Self {
        let clamp = |v: f64| {
            if v.is_finite() {
                v.clamp(-100., 100.)
            } else {
                0.
            }
        };
        let envelope = self.envelope.map(|handle| {
            handle.map(|v| {
                if v.is_finite() {
                    v.clamp(-ENVELOPE_LIMIT, ENVELOPE_LIMIT)
                } else {
                    0.
                }
            })
        });
        Self {
            value: clamp(self.value),
            horizontal: clamp(self.horizontal),
            vertical: clamp(self.vertical),
            envelope,
            ..self
        }
    }
    fn is_identity(&self) -> bool {
        let bend = if self.style == WarpStyle::Custom {
            is_flat(&self.envelope)
        } else {
            self.value == 0.
        };
        bend && self.horizontal == 0. && self.vertical == 0.
    }
    /// A custom envelope's handles on an outline's ink box, in its space.
    pub fn handles(&self, outline: &CompoundOutline) -> Result<[Point; 8], CurveError> {
        let (b, _) = InkBox::of(*self, outline)?;
        Ok(std::array::from_fn(|i| {
            let ((s, t), [ds, dt]) = (ENVELOPE_HANDLES[i], self.envelope[i]);
            Point {
                x: b.cx + (s + ds) * b.a,
                y: b.cy + (t + dt) * b.c,
            }
        }))
    }
    /// The custom warp with handle `index` moved to `at` on the outline's
    /// ink box, as far as the limit lets it.
    pub fn with_handle_at(
        mut self,
        outline: &CompoundOutline,
        index: usize,
        at: Point,
    ) -> Result<Self, CurveError> {
        let (b, _) = InkBox::of(self, outline)?;
        let (s, t) = ENVELOPE_HANDLES[index];
        self.style = WarpStyle::Custom;
        self.envelope[index] = [(at.x - b.cx) / b.a - s, (at.y - b.cy) / b.c - t];
        Ok(self.clamped())
    }
    /// Where the custom envelope takes the normalised point (s, t): a Coons
    /// patch blending its four parabolic edges.
    fn coons(&self, s: f64, t: f64) -> (f64, f64) {
        let h: [(f64, f64); 8] = std::array::from_fn(|i| {
            let ((x, y), [dx, dy]) = (ENVELOPE_HANDLES[i], self.envelope[i]);
            (x + dx, y + dy)
        });
        // The parabola from a to b through m at its middle.
        let edge = |a: (f64, f64), m: (f64, f64), b: (f64, f64), u: f64| {
            let c = (2. * m.0 - (a.0 + b.0) / 2., 2. * m.1 - (a.1 + b.1) / 2.);
            let (w0, w1, w2) = ((1. - u) * (1. - u), 2. * u * (1. - u), u * u);
            (
                w0 * a.0 + w1 * c.0 + w2 * b.0,
                w0 * a.1 + w1 * c.1 + w2 * b.1,
            )
        };
        let (u, v) = ((s + 1.) / 2., (t + 1.) / 2.);
        let top = edge(h[0], h[1], h[2], u);
        let bottom = edge(h[6], h[5], h[4], u);
        let left = edge(h[0], h[7], h[6], v);
        let right = edge(h[2], h[3], h[4], v);
        let blend = |f: fn((f64, f64)) -> f64| {
            (1. - v) * f(top) + v * f(bottom) + (1. - u) * f(left) + u * f(right)
                - (1. - u) * (1. - v) * f(h[0])
                - u * (1. - v) * f(h[2])
                - u * v * f(h[4])
                - (1. - u) * v * f(h[6])
        };
        (blend(|p| p.0), blend(|p| p.1))
    }
    /// The warped outline, as lines and cubics within the segment budget.
    pub fn apply(&self, outline: &CompoundOutline) -> Result<CompoundOutline, CurveError> {
        if self.is_identity() {
            return Ok(outline.clone());
        }
        let (envelope, diagonal) = InkBox::of(*self, outline)?;
        // A closed contour's closing edge bends too, so it becomes a segment.
        let contours: Vec<OutlineContour> = outline
            .contours
            .iter()
            .map(|c| {
                let mut c = c.clone();
                if c.closed && c.segments.last().is_some_and(|s| s.to() != c.start) {
                    c.segments.push(CurveSegment::Line { to: c.start });
                }
                c
            })
            .collect();
        let step = diagonal / PIECES_PER_DIAGONAL;
        let mut pieces: Vec<Vec<usize>> = contours
            .iter()
            .map(|c| {
                let mut from = c.start;
                c.segments
                    .iter()
                    .map(|s| {
                        let n = (length(from, s) / step).ceil() as usize;
                        from = s.to();
                        n.clamp(1, MAX_PIECES_PER_SEGMENT)
                    })
                    .collect()
            })
            .collect();
        let count: usize = contours.iter().map(|c| c.segments.len()).sum();
        let total: usize = pieces.iter().flatten().sum();
        if count > MAX_OUTLINE_SEGMENTS {
            return Err(CurveError::ResourceLimit);
        }
        if total > MAX_OUTLINE_SEGMENTS {
            // Σ max(1, ⌊n·k⌋) ≤ count + (budget − count).
            let k = (MAX_OUTLINE_SEGMENTS - count) as f64 / total as f64;
            for n in pieces.iter_mut().flatten() {
                *n = ((*n as f64 * k).floor() as usize).max(1);
            }
        }
        let mut warped = Vec::with_capacity(contours.len());
        for (contour, pieces) in contours.iter().zip(pieces) {
            let mut segments = vec![];
            let mut from = contour.start;
            for (segment, n) in contour.segments.iter().zip(pieces) {
                for i in 0..n {
                    let (t0, t1) = (i as f64 / n as f64, (i + 1) as f64 / n as f64);
                    let (p0, d0) = eval(from, segment, t0);
                    let (p1, d1) = eval(from, segment, t1);
                    let h = (t1 - t0) / 3.;
                    let (q0, q1) = (envelope.map(p0), envelope.map(p1));
                    let (e0, e1) = (envelope.along(p0, d0), envelope.along(p1, d1));
                    segments.push(CurveSegment::Cubic {
                        control1: Point {
                            x: q0.x + h * e0.x,
                            y: q0.y + h * e0.y,
                        },
                        control2: Point {
                            x: q1.x - h * e1.x,
                            y: q1.y - h * e1.y,
                        },
                        to: q1,
                    });
                }
                from = segment.to();
            }
            warped.push(OutlineContour {
                start: envelope.map(contour.start),
                segments,
                closed: contour.closed,
            });
        }
        let warped = CompoundOutline { contours: warped };
        warped.validate()?;
        Ok(warped)
    }
}
fn distance(a: Point, b: Point) -> f64 {
    (b.x - a.x).hypot(b.y - a.y)
}
/// A segment's length, or a bound on it from its control polygon.
fn length(from: Point, segment: &CurveSegment) -> f64 {
    match *segment {
        CurveSegment::Line { to } => distance(from, to),
        CurveSegment::Quadratic { control, to } => distance(from, control) + distance(control, to),
        CurveSegment::Cubic {
            control1,
            control2,
            to,
        } => distance(from, control1) + distance(control1, control2) + distance(control2, to),
        CurveSegment::Arc {
            axis_u,
            axis_v,
            sweep_angle,
            ..
        } => sweep_angle.abs() * axis_u.x.hypot(axis_u.y).max(axis_v.x.hypot(axis_v.y)),
    }
}
/// The point at `t` of a segment and its derivative there.
fn eval(from: Point, segment: &CurveSegment, t: f64) -> (Point, Point) {
    let mix = |terms: &[(f64, Point)]| Point {
        x: terms.iter().map(|(w, p)| w * p.x).sum(),
        y: terms.iter().map(|(w, p)| w * p.y).sum(),
    };
    let u = 1. - t;
    match *segment {
        CurveSegment::Line { to } => (mix(&[(u, from), (t, to)]), mix(&[(-1., from), (1., to)])),
        CurveSegment::Quadratic { control, to } => (
            mix(&[(u * u, from), (2. * u * t, control), (t * t, to)]),
            mix(&[(-2. * u, from), (2. * (u - t), control), (2. * t, to)]),
        ),
        CurveSegment::Cubic {
            control1,
            control2,
            to,
        } => (
            mix(&[
                (u * u * u, from),
                (3. * u * u * t, control1),
                (3. * u * t * t, control2),
                (t * t * t, to),
            ]),
            mix(&[
                (-3. * u * u, from),
                (3. * u * (u - 2. * t), control1),
                (3. * t * (2. * u - t), control2),
                (3. * t * t, to),
            ]),
        ),
        CurveSegment::Arc {
            center,
            axis_u,
            axis_v,
            start_angle,
            sweep_angle,
            to,
        } => {
            // The arc's own ends, so pieces join the neighbours exactly.
            if t == 0. || t == 1. {
                let a = start_angle + sweep_angle * t;
                let d = mix(&[
                    (-a.sin() * sweep_angle, axis_u),
                    (a.cos() * sweep_angle, axis_v),
                ]);
                return (if t == 0. { from } else { to }, d);
            }
            let a = start_angle + sweep_angle * t;
            (
                mix(&[(1., center), (a.cos(), axis_u), (a.sin(), axis_v)]),
                mix(&[
                    (-a.sin() * sweep_angle, axis_u),
                    (a.cos() * sweep_angle, axis_v),
                ]),
            )
        }
    }
}
/// The ink box the warp maps: centre and half sizes in mm.
struct InkBox {
    warp: Warp,
    cx: f64,
    cy: f64,
    a: f64,
    c: f64,
}
impl InkBox {
    /// The outline's ink box, and its diagonal.
    fn of(warp: Warp, outline: &CompoundOutline) -> Result<(Self, f64), CurveError> {
        let ink = outline.analytic_bounds(CurveTransform::default())?;
        let diagonal = ink.width.hypot(ink.height).max(1e-6);
        let b = Self {
            warp,
            cx: ink.x + ink.width / 2.,
            cy: ink.y + ink.height / 2.,
            a: (ink.width / 2.).max(diagonal * 1e-3),
            c: (ink.height / 2.).max(diagonal * 1e-3),
        };
        Ok((b, diagonal))
    }
    fn map(&self, p: Point) -> Point {
        let (s, t) = ((p.x - self.cx) / self.a, (p.y - self.cy) / self.c);
        let b = self.warp.value / 100.;
        let (x, y) = match self.warp.direction {
            _ if self.warp.style == WarpStyle::Custom => self.warp.coons(s, t),
            WarpDirection::Horizontal => preset(self.warp.style, b, s, t, self.a, self.c),
            WarpDirection::Vertical => {
                let (y, x) = preset(self.warp.style, b, t, s, self.c, self.a);
                (x, y)
            }
        };
        // Perspective grows one side: the right (horizontal) or the bottom
        // (vertical) for positive values.
        let (h, v) = (self.warp.horizontal / 200., self.warp.vertical / 200.);
        Point {
            x: self.cx + x * (1. + v * y) * self.a,
            y: self.cy + y * (1. + h * x) * self.c,
        }
    }
    /// The derivative of the map along `d` at `p`.
    fn along(&self, p: Point, d: Point) -> Point {
        let size = d.x.hypot(d.y);
        if size == 0. {
            return d;
        }
        let e = self.a.max(self.c) * 1e-6 / size;
        let ahead = self.map(Point {
            x: p.x + d.x * e,
            y: p.y + d.y * e,
        });
        let behind = self.map(Point {
            x: p.x - d.x * e,
            y: p.y - d.y * e,
        });
        Point {
            x: (ahead.x - behind.x) / (2. * e),
            y: (ahead.y - behind.y) / (2. * e),
        }
    }
}
/// Where the normalised box point (s, t), each −1 … 1 with t down, goes for
/// a bend `b` of −1 … 1, on a box `a` × `c` mm from its centre. Arc, Arch,
/// Flag, Wave, Rise and Twist move by a share of the width, the rest by a
/// share of the height.
fn preset(style: WarpStyle, b: f64, s: f64, t: f64, a: f64, c: f64) -> (f64, f64) {
    let bump = 1. - s * s;
    let wide = a / c;
    match style {
        // Concentric arcs about a centre below (above when negative), the
        // middle line keeping its length; b = 100 % bends it through 180°.
        WarpStyle::Arc => {
            let angle = b * PI;
            if angle.abs() < 1e-9 {
                return (s, t);
            }
            let radius = a / (angle / 2.);
            let r = radius - t * c;
            let turn = s * a / radius;
            (r * turn.sin() / a, (radius - r * turn.cos()) / c)
        }
        WarpStyle::ArcLower => (s, t + (t + 1.) / 2. * b * bump),
        WarpStyle::ArcUpper => (s, t - (1. - t) / 2. * b * bump),
        WarpStyle::Arch => (s, t - b * bump * wide / 2.),
        WarpStyle::Bulge => (s, t * (1. + b * bump)),
        WarpStyle::Shell => (s, t + (t + 1.) / 2. * b * s * s),
        WarpStyle::Flower => (
            s * (1. + b / 8. * (1. - t * t)),
            t * (1. + b / 2. * (2. * PI * s).cos()),
        ),
        WarpStyle::Wave => (s, t - b * wide / 4. * (PI * s + (t + 1.) * PI / 4.).sin()),
        WarpStyle::Flag => (s, t - b * wide / 4. * (PI * s).sin()),
        // A body on the left, a narrow waist and a fanned tail on the right.
        WarpStyle::Fish => (s, t * (1. + b / 2. * (1.25 * PI * (s + 1.)).sin())),
        WarpStyle::Rise => (s, t - b * wide / 2. * (PI / 2. * s).sin()),
        WarpStyle::FishEye => {
            let k = 1. + b / 2. * (1. - (s * s + t * t) / 2.);
            (s * k, t * k)
        }
        WarpStyle::Inflate => (s * (1. + b / 2. * (1. - t * t)), t * (1. + b / 2. * bump)),
        WarpStyle::Squeeze => (s * (1. - b / 2. * (1. - t * t)), t * (1. + b / 2. * bump)),
        // Turns most at the centre, not at all at the corners.
        WarpStyle::Custom => (s, t),
        WarpStyle::Twist => {
            let turn = b * PI / 2. * (1. - (s * s + t * t) / 2.);
            let (x, y) = (s * a, t * c);
            (
                (x * turn.cos() - y * turn.sin()) / a,
                (x * turn.sin() + y * turn.cos()) / c,
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn square() -> CompoundOutline {
        let p = |x, y| Point { x, y };
        CompoundOutline {
            contours: vec![OutlineContour {
                start: p(0., -10.),
                segments: vec![
                    CurveSegment::Line { to: p(40., -10.) },
                    CurveSegment::Quadratic {
                        control: p(45., -5.),
                        to: p(40., 0.),
                    },
                    CurveSegment::Line { to: p(0., 0.) },
                ],
                closed: true,
            }],
        }
    }
    #[test]
    fn mapped_pieces_follow_the_warp_closely() {
        let outline = square();
        let mut warps: Vec<Warp> = WarpStyle::ALL
            .iter()
            .map(|&(style, _)| Warp {
                style,
                value: 100.,
                horizontal: 30.,
                ..Warp::default()
            })
            .collect();
        warps.push(custom());
        for warp in warps {
            let style = warp.style;
            let ink = outline.analytic_bounds(CurveTransform::default()).unwrap();
            let (envelope, _) = InkBox::of(warp, &outline).unwrap();
            let warped = warp.apply(&outline).unwrap();
            // Each piece's middle lies on the warped source curve.
            let contour = &warped.contours[0];
            let source = &outline.contours[0];
            let mut from = contour.start;
            let mut k = 0;
            let mut source_from = source.start;
            let mut segments = source.segments.clone();
            segments.push(CurveSegment::Line { to: source.start });
            for segment in &segments {
                let n = (length(source_from, segment) / (ink.width.hypot(ink.height) / 48.))
                    .ceil()
                    .clamp(1., 64.) as usize;
                for i in 0..n {
                    let piece = &contour.segments[k];
                    let (mid, _) = eval(from, piece, 0.5);
                    let (want, _) = eval(source_from, segment, (i as f64 + 0.5) / n as f64);
                    let want = envelope.map(want);
                    assert!(
                        distance(mid, want) < 0.005,
                        "{style:?}: {mid:?} vs {want:?}"
                    );
                    from = piece.to();
                    k += 1;
                }
                source_from = segment.to();
            }
            assert_eq!(k, contour.segments.len());
        }
    }
    fn custom() -> Warp {
        let mut envelope = Envelope::default();
        envelope[0] = [-0.5, -0.25];
        envelope[1] = [0., -0.6];
        envelope[3] = [0.3, 0.2];
        envelope[6] = [0.2, 0.];
        Warp {
            style: WarpStyle::Custom,
            value: 0.,
            envelope,
            ..Warp::default()
        }
    }
    #[test]
    fn custom_envelope_moves_its_handles_and_keeps_the_rest() {
        let outline = square();
        let flat = Warp {
            style: WarpStyle::Custom,
            value: 0.,
            ..Warp::default()
        };
        // A flat envelope leaves the outline as it is.
        assert_eq!(flat.apply(&outline).unwrap(), outline);
        // Box (0 … 42.5) × (−10 … 0): moving the top-left corner moves that
        // corner of the ink box, and the other corners stay.
        let dragged = flat
            .with_handle_at(&outline, 0, Point { x: -21.25, y: -15. })
            .unwrap();
        assert_eq!(dragged.envelope[0], [-1., -1.]);
        let handles = dragged.handles(&outline).unwrap();
        assert!(distance(handles[0], Point { x: -21.25, y: -15. }) < 1e-9);
        let (b, _) = InkBox::of(dragged, &outline).unwrap();
        for (i, (s, t)) in ENVELOPE_HANDLES.into_iter().enumerate() {
            let at = b.map(Point {
                x: b.cx + s * b.a,
                y: b.cy + t * b.c,
            });
            assert!(distance(at, handles[i]) < 1e-9, "{i}: {at:?}");
        }
        assert_eq!(handles[4], Point { x: 42.5, y: 0. });
        let warped = dragged.apply(&outline).unwrap();
        let ink = warped.analytic_bounds(CurveTransform::default()).unwrap();
        assert!(
            (ink.x + 21.25).abs() < 1e-6 && (ink.y + 15.).abs() < 1e-6,
            "{ink:?}"
        );
        // The edge midpoint bends its edge through it.
        let arched = flat
            .with_handle_at(&outline, 1, Point { x: 20., y: -20. })
            .unwrap()
            .apply(&outline)
            .unwrap();
        let ink = arched.analytic_bounds(CurveTransform::default()).unwrap();
        assert!((ink.y + 20.).abs() < 0.01, "{ink:?}");
        // Handles stop two box sizes out.
        let far = flat
            .with_handle_at(&outline, 4, Point { x: 1e6, y: 0. })
            .unwrap();
        assert_eq!(far.envelope[4], [ENVELOPE_LIMIT, 0.]);
    }
    #[test]
    fn custom_envelope_serde_and_validation() {
        let warp = custom();
        let json = serde_json::to_value(warp).unwrap();
        assert_eq!(json["style"], "custom");
        assert!(json.get("value").is_none());
        assert_eq!(json["envelope"][1], serde_json::json!([0.0, -0.6]));
        assert_eq!(serde_json::from_value::<Warp>(json).unwrap(), warp);
        // A flat envelope isn't saved.
        let flat = Warp {
            envelope: Envelope::default(),
            ..warp
        };
        assert!(
            serde_json::to_value(flat)
                .unwrap()
                .get("envelope")
                .is_none()
        );
        // Handles beyond the limit, not finite, or on a preset are refused.
        let mut wild = warp;
        wild.envelope[2] = [2.5, 0.];
        assert!(wild.validate().is_err());
        assert_eq!(wild.clamped().envelope[2], [2., 0.]);
        wild.envelope[2] = [f64::NAN, 0.];
        assert!(wild.validate().is_err());
        assert_eq!(wild.clamped().envelope[2], [0., 0.]);
        let preset = Warp {
            style: WarpStyle::Arc,
            ..warp
        };
        assert!(preset.validate().is_err());
        assert!(warp.validate().is_ok());
    }
    #[test]
    fn serde_omits_defaults_and_clamps_on_request() {
        let warp = Warp::default();
        assert_eq!(
            serde_json::to_value(warp).unwrap(),
            serde_json::json!({"style": "arc", "value": 50.0})
        );
        let wild = Warp {
            value: 200.,
            vertical: -150.,
            ..warp
        };
        assert!(wild.validate().is_err());
        let tame = wild.clamped();
        assert_eq!((tame.value, tame.vertical), (100., -100.));
        assert!(tame.validate().is_ok());
    }
}
