//! Boolean operations and offsets of closed vector shapes, in world
//! millimetres. Booleans keep curves as curves: operands are cut where they
//! cross and the pieces stay the lines, quadratics and cubics they were.
//! Offsets work on the shapes flattened to fine polygons.
use crate::compound::{CompoundOutline, OutlineContour};
use crate::curves::{CurveError, CurveGeometry, CurveSegment, CurveTransform};
use crate::model::{Point, Shape};
use kurbo::{BezPath, PathEl};
use serde::{Deserialize, Serialize};

/// Studio's Combine menu. Operands are taken back-most first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BooleanOperation {
    /// Everything any operand covers (weld).
    Union,
    /// The back-most operand minus all the others.
    Subtract,
    /// Only what every operand covers.
    Intersect,
    /// What an odd number of operands cover, so overlaps become holes.
    Exclude,
    /// Each operand trimmed by the operands in front of it; the front one stays whole.
    RemoveOverlap,
}

/// The closed boundary of a vector shape in world millimetres, curves kept.
/// Open shapes (lines, open paths, single-line text) and bitmaps have no
/// inside and are refused.
pub fn world_path(shape: &Shape) -> Result<BezPath, CurveError> {
    let path = world_curves(shape)?;
    let count = |f: fn(&PathEl) -> bool| path.elements().iter().filter(|el| f(el)).count();
    if count(|el| matches!(el, PathEl::MoveTo(_))) != count(|el| matches!(el, PathEl::ClosePath)) {
        return Err(CurveError::InvalidGeometry);
    }
    Ok(path)
}

/// The outline of any vector shape in world millimetres, curves kept: closed
/// contours end in a close, open ones (lines, open paths, single-line text)
/// do not. Bitmaps are refused.
pub fn world_curves(shape: &Shape) -> Result<BezPath, CurveError> {
    let polygon = |points: Vec<Point>| -> Result<BezPath, CurveError> {
        let mut path = BezPath::new();
        let closed = points.first() == points.last();
        append_contour(&mut path, &polyline_geometry(&points)?, closed);
        Ok(path)
    };
    let local = |contours: &[(CurveGeometry, bool)], transform: CurveTransform| {
        transform.validate()?;
        let mut path = BezPath::new();
        for (c, closed) in contours {
            append_contour(&mut path, c, *closed);
        }
        path.apply_affine(transform.affine());
        Ok(path)
    };
    let primitive = |w: f64, h: f64, count: u8, inner: Option<f64>, transform| {
        let geometry = crate::primitives::closed_geometry(w, h, count, inner)
            .map_err(|_| CurveError::InvalidGeometry)?;
        local(&[(geometry, true)], transform)
    };
    // Ellipses and shaped rectangles keep their arcs.
    if let Some(outline) = shape.curve_outline() {
        let (geometry, transform) = outline?;
        return local(&[(geometry, true)], transform);
    }
    match shape {
        Shape::Rectangle { .. } => polygon(
            shape
                .world_rectangle_corners()
                .map_err(|_| CurveError::InvalidGeometry)?
                .to_vec(),
        ),
        Shape::Path { .. } => polygon(
            shape
                .world_path_points()
                .map_err(|_| CurveError::InvalidGeometry)?,
        ),
        Shape::Line { .. } => polygon(
            shape
                .world_line_endpoints()
                .map_err(|_| CurveError::InvalidGeometry)?
                .to_vec(),
        ),
        Shape::CurvePath {
            geometry,
            transform,
            ..
        } => {
            geometry.validate()?;
            let closed = geometry.segments.last().map(CurveSegment::to) == Some(geometry.start);
            local(&[(geometry.clone(), closed)], *transform)
        }
        Shape::RegularPolygon {
            nominal_width,
            nominal_height,
            count,
            transform,
            ..
        } => primitive(*nominal_width, *nominal_height, *count, None, *transform),
        Shape::Star {
            nominal_width,
            nominal_height,
            count,
            inner_scale,
            transform,
            ..
        } => primitive(
            *nominal_width,
            *nominal_height,
            *count,
            Some(*inner_scale),
            *transform,
        ),
        Shape::Text { .. } | Shape::Outline { .. } | Shape::Code { .. } => {
            let (outline, transform) = shape.compound().ok_or(CurveError::InvalidGeometry)?;
            outline.validate()?;
            let contours: Vec<_> = outline
                .contours
                .iter()
                .map(|c| (c.canonical_source_geometry(), c.closed))
                .collect();
            local(&contours, transform)
        }
        // Ellipses always have a curve outline, handled above.
        Shape::Bitmap { .. } | Shape::Ellipse { .. } => Err(CurveError::InvalidGeometry),
    }
}

fn polyline_geometry(points: &[Point]) -> Result<CurveGeometry, CurveError> {
    let (start, rest) = points.split_first().ok_or(CurveError::InvalidGeometry)?;
    Ok(CurveGeometry {
        start: *start,
        segments: rest.iter().map(|&to| CurveSegment::Line { to }).collect(),
    })
}

/// The closed paths of filled outlines placed by `transform`.
pub fn outline_path(
    outline: &CompoundOutline,
    transform: CurveTransform,
) -> Result<BezPath, CurveError> {
    world_path(&Shape::Outline {
        id: 0,
        outline: outline.clone(),
        transform,
    })
}

/// Combine closed paths, back-most first, each filled nonzero on its own.
/// Returns one outline per result object: one for every operation except
/// [`BooleanOperation::RemoveOverlap`], which returns one per operand. An
/// outline with no contours means nothing of it is left.
pub fn combine(
    parts: &[BezPath],
    operation: BooleanOperation,
) -> Result<Vec<CompoundOutline>, CurveError> {
    let bounds = parts
        .iter()
        .map(kurbo::Shape::bounding_box)
        .reduce(|a, b| a.union(b))
        .ok_or(CurveError::InvalidGeometry)?;
    // linesweeper's own choice of tolerance for this extent.
    let extent = [bounds.x0, bounds.y0, bounds.x1, bounds.y1]
        .into_iter()
        .fold(0f64, |m, v| m.max(v.abs()));
    if !extent.is_finite() {
        return Err(CurveError::Arithmetic);
    }
    let eps = (extent * f64::EPSILON * 64.).max(1e-6);
    let topology =
        linesweeper::topology::Topology::<PartWinding>::from_paths(parts.iter().zip(0u32..), eps)
            .map_err(|_| CurveError::InvalidGeometry)?;
    let n = parts.len();
    let extract = |inside: &dyn Fn(&PartWinding) -> bool| {
        let mut contours = Vec::new();
        for contour in topology.contours(inside).contours() {
            contours.extend(
                path_contours(&contour.path)?
                    .into_iter()
                    .map(drop_collinear),
            );
        }
        let outline = CompoundOutline { contours };
        if !outline.contours.is_empty() {
            outline.validate()?;
        }
        Ok(outline)
    };
    match operation {
        BooleanOperation::Union => Ok(vec![extract(&|w| !w.0.is_empty())?]),
        BooleanOperation::Subtract => Ok(vec![extract(&|w| matches!(w.0[..], [(0, _)]))?]),
        BooleanOperation::Intersect => Ok(vec![extract(&|w| w.0.len() == n)?]),
        BooleanOperation::Exclude => Ok(vec![extract(&|w| w.0.len() % 2 == 1)?]),
        BooleanOperation::RemoveOverlap => (0..n as u32)
            .map(|part| extract(&|w| w.0.last().is_some_and(|e| e.0 == part)))
            .collect(),
    }
}

/// Studio's corner styles for an offset.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Corner {
    /// Sharp corners, cut off where they would reach far out.
    Miter,
    /// Corners rounded with the offset distance as radius.
    #[default]
    Round,
    /// Corners cut by a straight chamfer.
    Bevel,
}

/// The longest offset Studio allows: one inch.
pub const MAX_OFFSET_MM: f64 = 25.4;

/// Studio's Offset dialog. Each chosen direction adds one new path; the
/// shapes themselves are kept.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct OffsetSettings {
    /// Distance in millimetres: more than 0, at most 25.4. Default 2.
    #[schemars(range(min = 0.0, max = MAX_OFFSET_MM))]
    pub distance_mm: f64,
    /// Add a path outside the shapes. Default on.
    pub external: bool,
    /// Add a path inside the shapes. Default off.
    pub inner: bool,
    /// Default round.
    pub corner: Corner,
    /// Offset only outer boundaries, leaving out holes such as letter
    /// counters. Default off.
    pub outer_only: bool,
}
impl Default for OffsetSettings {
    fn default() -> Self {
        Self {
            distance_mm: 2.,
            external: true,
            inner: false,
            corner: Corner::Round,
            outer_only: false,
        }
    }
}

/// Curves are flattened this finely, in millimetres, before offsetting.
const FLATTEN_MM: f64 = 0.005;

/// Offset the union of closed paths by `distance` millimetres: outward when
/// positive, inward when negative. An outline with no contours means an
/// inward offset left nothing.
pub fn offset(
    parts: &[BezPath],
    distance: f64,
    corner: Corner,
    outer_only: bool,
) -> Result<CompoundOutline, CurveError> {
    use i_overlay::core::fill_rule::FillRule;
    use i_overlay::float::simplify::SimplifyShape;
    use i_overlay::mesh::float::outline::offset::OutlineOffset;
    use i_overlay::mesh::float::style::{LineJoin, OutlineStyle};
    if parts.is_empty() || !distance.is_finite() || distance.abs() > MAX_OFFSET_MM {
        return Err(CurveError::InvalidGeometry);
    }
    // Each part fills nonzero on its own; simplified, they all wind the same
    // way, so a second pass unites them.
    let mut contours = Vec::new();
    for part in parts {
        let mut flat: Vec<Vec<[f64; 2]>> = Vec::new();
        kurbo::flatten(part.elements().iter().copied(), FLATTEN_MM, |el| match el {
            PathEl::MoveTo(p) => flat.push(vec![[p.x, p.y]]),
            PathEl::LineTo(p) => {
                if let Some(c) = flat.last_mut() {
                    c.push([p.x, p.y]);
                }
            }
            _ => {}
        });
        contours.extend(flat.simplify_shape(FillRule::NonZero).into_iter().flatten());
    }
    let mut shapes = contours.simplify_shape(FillRule::NonZero);
    if outer_only {
        for shape in &mut shapes {
            shape.truncate(1);
        }
    }
    let join = match corner {
        // SVG's default miter limit of 4.
        Corner::Miter => LineJoin::Miter(2. * (0.25f64).asin()),
        // Arc steps of at most 0.05 radians.
        Corner::Round => LineJoin::Round(0.05),
        Corner::Bevel => LineJoin::Bevel,
    };
    let outline = CompoundOutline {
        contours: shapes
            .outline(&OutlineStyle::new(distance).line_join(join))
            .into_iter()
            .flatten()
            .filter_map(|c| {
                let point = |p: [f64; 2]| Point { x: p[0], y: p[1] };
                let (start, rest) = c.split_first()?;
                (rest.len() >= 2).then(|| OutlineContour {
                    start: point(*start),
                    segments: rest
                        .iter()
                        .chain([start])
                        .map(|&p| CurveSegment::Line { to: point(p) })
                        .collect(),
                    closed: true,
                })
            })
            .collect(),
    };
    if !outline.contours.is_empty() {
        outline.validate()?;
    }
    Ok(outline)
}

/// The contours of a path; a contour is closed when the path closes it.
pub(crate) fn path_contours(path: &BezPath) -> Result<Vec<OutlineContour>, CurveError> {
    let point = |p: kurbo::Point| Point { x: p.x, y: p.y };
    let mut contours = Vec::new();
    let mut current: Option<OutlineContour> = None;
    for el in path.elements() {
        let segment = match *el {
            PathEl::MoveTo(p) => {
                contours.extend(current.take().filter(|c| !c.segments.is_empty()));
                current = Some(OutlineContour {
                    start: point(p),
                    segments: vec![],
                    closed: false,
                });
                continue;
            }
            PathEl::LineTo(p) => CurveSegment::Line { to: point(p) },
            PathEl::QuadTo(c, p) => CurveSegment::Quadratic {
                control: point(c),
                to: point(p),
            },
            PathEl::CurveTo(a, b, p) => CurveSegment::Cubic {
                control1: point(a),
                control2: point(b),
                to: point(p),
            },
            PathEl::ClosePath => {
                contours.extend(
                    current
                        .take()
                        .filter(|c| !c.segments.is_empty())
                        .map(|c| OutlineContour { closed: true, ..c }),
                );
                continue;
            }
        };
        current
            .as_mut()
            .ok_or(CurveError::InvalidGeometry)?
            .segments
            .push(segment);
    }
    contours.extend(current.filter(|c| !c.segments.is_empty()));
    Ok(contours)
}

/// Remove the points where an operand's straight edge was cut but its
/// direction did not change, so a kept square still has four corners.
fn drop_collinear(mut c: OutlineContour) -> OutlineContour {
    c.closed = true;
    if c.segments.last().map(CurveSegment::to) != Some(c.start) {
        c.segments.push(CurveSegment::Line { to: c.start });
    }
    let straight = |a: Point, b: Point, d: Point| {
        let (u, v) = ((b.x - a.x, b.y - a.y), (d.x - b.x, d.y - b.y));
        let cross = u.0 * v.1 - u.1 * v.0;
        cross.abs() <= 1e-9 * u.0.hypot(u.1) * v.0.hypot(v.1) && u.0 * v.0 + u.1 * v.1 > 0.
    };
    let mut segments: Vec<CurveSegment> = Vec::with_capacity(c.segments.len());
    for s in c.segments {
        let previous_from = segments
            .len()
            .checked_sub(2)
            .map_or(c.start, |i| segments[i].to());
        match (segments.last_mut(), s) {
            (Some(CurveSegment::Line { to: mid }), CurveSegment::Line { to })
                if straight(previous_from, *mid, to) =>
            {
                *mid = to;
            }
            (_, s) => segments.push(s),
        }
    }
    // The start itself may sit on a straight run through the closing edge.
    if let [
        CurveSegment::Line { to: first },
        ..,
        CurveSegment::Line { .. },
    ] = segments[..]
    {
        let before = segments[segments.len().saturating_sub(2)].to();
        if segments.len() > 3 && straight(before, c.start, first) {
            c.start = first;
            segments.remove(0);
            if let Some(CurveSegment::Line { to }) = segments.last_mut() {
                *to = first;
            }
        }
    }
    c.segments = segments;
    c
}

pub(crate) fn append_contour(path: &mut BezPath, g: &CurveGeometry, closed: bool) {
    let k = |p: Point| kurbo::Point::new(p.x, p.y);
    path.move_to(k(g.start));
    for s in &g.segments {
        match *s {
            CurveSegment::Line { to } => path.line_to(k(to)),
            CurveSegment::Quadratic { control, to } => path.quad_to(k(control), k(to)),
            CurveSegment::Cubic {
                control1,
                control2,
                to,
            } => path.curve_to(k(control1), k(control2), k(to)),
            CurveSegment::Arc {
                center,
                axis_u,
                axis_v,
                start_angle,
                sweep_angle,
                ..
            } => {
                let ellipse = kurbo::Affine::new([
                    axis_u.x, axis_u.y, axis_v.x, axis_v.y, center.x, center.y,
                ]);
                let arc = kurbo::Arc::new((0., 0.), (1., 1.), start_angle, sweep_angle, 0.);
                arc.to_cubic_beziers(1e-4, |a, b, p| {
                    path.curve_to(ellipse * a, ellipse * b, ellipse * p)
                });
            }
        }
    }
    if closed {
        path.close_path();
    }
}

/// Winding numbers of each part at a point, as (part, winding) pairs sorted
/// by part with zeros left out, so a point is inside a part when it is listed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct PartWinding(Vec<(u32, i32)>);
impl std::ops::Add for PartWinding {
    type Output = Self;
    fn add(mut self, other: Self) -> Self {
        self += other;
        self
    }
}
impl std::ops::AddAssign for PartWinding {
    fn add_assign(&mut self, other: Self) {
        for (part, winding) in other.0 {
            match self.0.binary_search_by_key(&part, |e| e.0) {
                Ok(i) => {
                    self.0[i].1 += winding;
                    if self.0[i].1 == 0 {
                        self.0.remove(i);
                    }
                }
                Err(i) => self.0.insert(i, (part, winding)),
            }
        }
    }
}
impl linesweeper::topology::WindingNumber for PartWinding {
    type Tag = u32;
    fn single(part: u32, positive: bool) -> Self {
        Self(vec![(part, if positive { 1 } else { -1 })])
    }
    fn of_tag(&self, part: u32) -> Self {
        Self(self.0.iter().copied().filter(|e| e.0 == part).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Studio's test: two 50.831 mm squares overlapping by 23.72 mm.
    const SIDE: f64 = 50.831;
    const OVERLAP: f64 = 23.72;
    fn square(x: f64, y: f64, side: f64, clockwise: bool) -> BezPath {
        let mut corners = [(x, y), (x + side, y), (x + side, y + side), (x, y + side)];
        if clockwise {
            corners.reverse();
        }
        let mut path = BezPath::new();
        path.move_to(corners[0]);
        for c in &corners[1..] {
            path.line_to(*c);
        }
        path.close_path();
        path
    }
    fn studio_pair() -> [BezPath; 2] {
        let step = SIDE - OVERLAP;
        [square(0., 0., SIDE, false), square(step, step, SIDE, true)]
    }
    /// Area as filled nonzero: the sum of signed contour areas, whichever way
    /// the outer contour winds.
    fn area(outline: &CompoundOutline) -> f64 {
        let path = outline_path(outline, CurveTransform::default()).unwrap();
        kurbo::Shape::area(&path).abs()
    }
    fn nodes(outline: &CompoundOutline) -> Vec<usize> {
        outline.contours.iter().map(|c| c.segments.len()).collect()
    }
    fn close(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-6, "{a} != {b}");
    }

    #[test]
    fn two_overlapping_squares_combine_like_studio() {
        let parts = studio_pair();
        let one = |op| {
            let mut r = combine(&parts, op).unwrap();
            assert_eq!(r.len(), 1);
            r.pop().unwrap()
        };
        let square = SIDE * SIDE;
        let overlap = OVERLAP * OVERLAP;
        let union = one(BooleanOperation::Union);
        assert_eq!(nodes(&union), [8]);
        close(area(&union), 2. * square - overlap);
        let subtract = one(BooleanOperation::Subtract);
        assert_eq!(nodes(&subtract), [6], "an L shape");
        close(area(&subtract), square - overlap);
        let intersect = one(BooleanOperation::Intersect);
        assert_eq!(nodes(&intersect), [4]);
        close(area(&intersect), overlap);
        let b = intersect
            .analytic_bounds(CurveTransform::default())
            .unwrap();
        close(b.width, OVERLAP);
        let exclude = one(BooleanOperation::Exclude);
        // The union less the overlap: two L shapes that touch at two corners.
        assert_eq!(nodes(&exclude), [6, 6]);
        close(area(&exclude), 2. * square - 2. * overlap);
        let divided = combine(&parts, BooleanOperation::RemoveOverlap).unwrap();
        assert_eq!(divided.iter().map(nodes).collect::<Vec<_>>(), [[6], [4]]);
        close(area(&divided[0]), square - overlap);
        close(area(&divided[1]), square);
    }

    #[test]
    fn apart_shapes_and_curves() {
        let apart = [
            square(0., 0., 10., false),
            square(20., 0., 10., true),
            square(2., 2., 6., true),
        ];
        let union = combine(&apart[..2], BooleanOperation::Union).unwrap();
        assert_eq!(union[0].contours.len(), 2);
        assert!(
            combine(&apart[..2], BooleanOperation::Intersect).unwrap()[0]
                .contours
                .is_empty()
        );
        // A square inside another: subtracting it leaves a hole.
        let holed = combine(
            &[apart[0].clone(), apart[2].clone()],
            BooleanOperation::Subtract,
        )
        .unwrap()
        .remove(0);
        close(area(&holed), 100. - 36.);
        let circle = world_path(&Shape::Ellipse {
            id: 1,
            radius_x: 5.,
            radius_y: 5.,
            transform: CurveTransform {
                translate_x: 10.,
                translate_y: 5.,
                ..CurveTransform::default()
            },
        })
        .unwrap();
        let bite = combine(&[apart[0].clone(), circle], BooleanOperation::Subtract)
            .unwrap()
            .remove(0);
        assert!(
            bite.contours[0]
                .segments
                .iter()
                .any(|s| matches!(s, CurveSegment::Cubic { .. })),
            "the circle's edge stays a curve"
        );
        assert!((area(&bite) - (100. - std::f64::consts::PI * 12.5)).abs() < 1e-3);
        assert!(combine(&[], BooleanOperation::Union).is_err());
    }

    /// Studio's offsets of square A at 2 mm.
    #[test]
    fn offsets_grow_and_shrink_a_square_like_studio() {
        let a = [square(0., 0., SIDE, true)];
        let bounds = |o: &CompoundOutline| {
            let b = o.analytic_bounds(CurveTransform::default()).unwrap();
            (b.width, b.height)
        };
        let miter = offset(&a, 2., Corner::Miter, false).unwrap();
        assert_eq!(nodes(&miter), [4], "sharp corners");
        let (w, h) = bounds(&miter);
        close(w, SIDE + 4.);
        close(h, SIDE + 4.);
        let bevel = offset(&a, 2., Corner::Bevel, false).unwrap();
        assert_eq!(nodes(&bevel), [8], "chamfered corners");
        let round = offset(&a, 2., Corner::Round, false).unwrap();
        assert!(nodes(&round)[0] > 40, "{:?}", nodes(&round));
        let quarter_circles = std::f64::consts::PI * 4. - 16.;
        assert!((area(&round) - ((SIDE + 4.) * (SIDE + 4.) + quarter_circles)).abs() < 0.05);
        for corner in [Corner::Miter, Corner::Round, Corner::Bevel] {
            let inner = offset(&a, -2., corner, false).unwrap();
            assert_eq!(nodes(&inner), [4], "convex corners stay sharp inside");
            let (w, _) = bounds(&inner);
            close(w, SIDE - 4.);
        }
        assert!(
            offset(&[square(0., 0., 10., true)], -6., Corner::Round, false)
                .unwrap()
                .contours
                .is_empty(),
            "nothing is left"
        );
        assert!(offset(&a, 30., Corner::Round, false).is_err());
    }

    #[test]
    fn offsets_unite_parts_and_can_leave_holes_out() {
        let ring = {
            let mut path = square(0., 0., 20., false);
            path.extend(square(5., 5., 10., true));
            path
        };
        let both = offset(std::slice::from_ref(&ring), 1., Corner::Miter, false).unwrap();
        assert_eq!(nodes(&both), [4, 4], "outer edge and hole");
        close(area(&both), 22. * 22. - 8. * 8.);
        let outer = offset(&[ring], 1., Corner::Miter, true).unwrap();
        assert_eq!(nodes(&outer), [4]);
        let overlapping = offset(
            &[square(0., 0., 10., false), square(5., 0., 10., true)],
            1.,
            Corner::Miter,
            false,
        )
        .unwrap();
        assert_eq!(nodes(&overlapping), [4], "one path around both");
        close(area(&overlapping), 17. * 12.);
    }

    #[test]
    fn open_shapes_and_bitmaps_have_no_inside() {
        let line = Shape::Line {
            id: 1,
            start: Point { x: 0., y: 0. },
            end_point: Point { x: 5., y: 5. },
            transform: CurveTransform::default(),
        };
        assert!(world_path(&line).is_err());
        let open = Shape::Path {
            id: 2,
            points: vec![
                Point { x: 0., y: 0. },
                Point { x: 5., y: 0. },
                Point { x: 5., y: 5. },
            ],
            transform: CurveTransform::default(),
        };
        assert!(world_path(&open).is_err());
        let rect = Shape::Rectangle {
            id: 3,
            reflection: Default::default(),
            corners: Default::default(),
            x: 1.,
            y: 2.,
            width: 3.,
            height: 4.,
            transform: CurveTransform::default(),
        };
        close(kurbo::Shape::area(&world_path(&rect).unwrap()).abs(), 12.);
    }
}
