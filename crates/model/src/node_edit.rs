//! Studio's pen and node editor as pure functions on vector paths in world
//! millimetres. A contour is a list of nodes, each with optional incoming
//! and outgoing Bézier handles: the segment between two nodes is a line when
//! neither of its handles is set, otherwise a cubic. Any vector shape can be
//! opened for editing ([`editable`]); the edited contours become a compound
//! path ([`outline`]), as Studio turns a rectangle into a path on its first
//! node edit.
use crate::compound::{CompoundOutline, OutlineContour};
use crate::curves::CurveSegment;
use crate::model::{DocumentError, Point, Shape};
use kurbo::{BezPath, CubicBez, ParamCurve, ParamCurveNearest, PathEl, PathSeg};
use serde::{Deserialize, Serialize};

/// Simplify keeps bends sharper than about 11 degrees (this tangent) as corners.
const SMOOTH_TANGENT: f64 = 0.2;
/// Two nodes closer than this (mm) are one point when contours are joined or closed.
const SAME_POINT_MM: f64 = 1e-3;

/// One node of a path: its point and the handles of the curves on either side.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Node {
    pub point: Point,
    /// Handle of the curve arriving at this node; none for a straight arrival.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handle_in: Option<Point>,
    /// Handle of the curve leaving this node; none for a straight departure.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handle_out: Option<Point>,
}
impl Node {
    pub fn corner(point: Point) -> Self {
        Self {
            point,
            handle_in: None,
            handle_out: None,
        }
    }
    fn shift(&mut self, dx: f64, dy: f64) {
        for p in [
            Some(&mut self.point),
            self.handle_in.as_mut(),
            self.handle_out.as_mut(),
        ]
        .into_iter()
        .flatten()
        {
            p.x += dx;
            p.y += dy;
        }
    }
    fn reversed(self) -> Self {
        Self {
            point: self.point,
            handle_in: self.handle_out,
            handle_out: self.handle_in,
        }
    }
    /// Studio's node type, read from the handles.
    pub fn kind(&self) -> NodeKind {
        let (Some(a), Some(b)) = (self.handle_in, self.handle_out) else {
            return if self.handle_in.is_none() && self.handle_out.is_none() {
                NodeKind::Sharp
            } else {
                NodeKind::Asymmetric
            };
        };
        let (u, v) = (k(a) - k(self.point), k(b) - k(self.point));
        let (lu, lv) = (u.hypot(), v.hypot());
        let tolerance = 1e-6 * lu.max(lv).max(1.);
        if u.cross(v).abs() > tolerance * lu.max(lv) || u.dot(v) >= 0. {
            NodeKind::Asymmetric
        } else if (lu - lv).abs() <= tolerance {
            NodeKind::Symmetric
        } else {
            NodeKind::Smooth
        }
    }
}

/// One contour of a path being edited.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NodeContour {
    pub nodes: Vec<Node>,
    pub closed: bool,
}

/// A node, by contour and node index, both from zero in path order.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    Hash,
    PartialOrd,
    Ord,
    Serialize,
    Deserialize,
    schemars::JsonSchema,
)]
#[serde(deny_unknown_fields)]
pub struct NodeRef {
    pub contour: usize,
    pub node: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum HandleSide {
    In,
    Out,
}

/// Studio's node types.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum NodeKind {
    /// "Sharp corner": no handles, so both sides are straight.
    Sharp,
    /// "Perfect symmetry": handles in line and of equal length.
    Symmetric,
    /// "Total asymmetry": handles move independently.
    Asymmetric,
    /// "Angled symmetry": handles in line, each keeping its own length.
    Smooth,
}

/// Studio's node alignment.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum NodeAlign {
    Left,
    HorizontalCenter,
    Right,
    Top,
    VerticalCenter,
    Bottom,
}

/// One node edit. Segment `i` of a contour runs from node `i` to the next
/// node (to node 0 for the closing segment of a closed contour).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "edit", rename_all = "snake_case", deny_unknown_fields)]
pub enum PathEdit {
    /// Move nodes and their handles by dx, dy millimetres.
    MoveNodes {
        nodes: Vec<NodeRef>,
        dx: f64,
        dy: f64,
    },
    /// Put one handle of a node at x, y (mm). The opposite handle follows a
    /// symmetric or smooth node unless `independent`.
    MoveHandle {
        node: NodeRef,
        side: HandleSide,
        x: f64,
        y: f64,
        #[serde(default)]
        independent: bool,
    },
    /// Studio's Insert: add a node on a segment at parameter t (between 0 and
    /// 1) without changing the path's shape.
    InsertNode {
        contour: usize,
        segment: usize,
        t: f64,
    },
    /// Studio's Delete: remove nodes; the neighbours join with the remaining
    /// handles. A contour left with one node is removed.
    DeleteNodes { nodes: Vec<NodeRef> },
    /// Set the node type of nodes.
    SetNodeType { nodes: Vec<NodeRef>, kind: NodeKind },
    /// Studio's Break: open a closed contour at the node, or split an open
    /// one in two there.
    BreakNode { node: NodeRef },
    /// Studio's Scissors: remove one segment, opening or splitting its contour.
    DeleteSegment { contour: usize, segment: usize },
    /// Join two end nodes of open contours: the two ends of one contour close
    /// it; ends of two contours join them into one. Ends on the same point
    /// become one node, otherwise a straight segment joins them.
    JoinNodes { a: NodeRef, b: NodeRef },
    /// Studio's Simplify: fit the path with fewer nodes, staying within
    /// `tolerance_mm` of it.
    Simplify { tolerance_mm: f64 },
    /// Align nodes on the extreme or centre of their own bounds.
    AlignNodes {
        nodes: Vec<NodeRef>,
        align: NodeAlign,
    },
}

fn k(p: Point) -> kurbo::Point {
    kurbo::Point::new(p.x, p.y)
}
fn m(p: kurbo::Point) -> Point {
    Point { x: p.x, y: p.y }
}
fn invalid(message: impl Into<String>) -> DocumentError {
    DocumentError::Invalid(message.into())
}

impl NodeContour {
    fn segment_count(&self) -> usize {
        match self.nodes.len() {
            0 | 1 => 0,
            n if self.closed => n,
            n => n - 1,
        }
    }
    /// Segment `i` as a kurbo line or cubic.
    pub fn segment(&self, i: usize) -> PathSeg {
        let (a, b) = (self.nodes[i], self.nodes[(i + 1) % self.nodes.len()]);
        if a.handle_out.is_none() && b.handle_in.is_none() {
            PathSeg::Line(kurbo::Line::new(k(a.point), k(b.point)))
        } else {
            PathSeg::Cubic(CubicBez::new(
                k(a.point),
                k(a.handle_out.unwrap_or(a.point)),
                k(b.handle_in.unwrap_or(b.point)),
                k(b.point),
            ))
        }
    }
    pub fn segments(&self) -> impl Iterator<Item = PathSeg> + '_ {
        (0..self.segment_count()).map(|i| self.segment(i))
    }
    fn reverse(&mut self) {
        self.nodes.reverse();
        for n in &mut self.nodes {
            *n = n.reversed();
        }
    }
    fn node(&self, r: NodeRef) -> Result<&Node, DocumentError> {
        self.nodes.get(r.node).ok_or_else(|| {
            invalid(format!(
                "Node {} of contour {} does not exist",
                r.node, r.contour
            ))
        })
    }
    fn is_end(&self, node: usize) -> bool {
        !self.closed && (node == 0 || node + 1 == self.nodes.len())
    }
    /// The neighbours of a node along the contour.
    fn neighbours(&self, i: usize) -> (Option<Point>, Option<Point>) {
        let n = self.nodes.len();
        let prev = (i > 0 || self.closed).then(|| self.nodes[(i + n - 1) % n].point);
        let next = (i + 1 < n || self.closed).then(|| self.nodes[(i + 1) % n].point);
        (prev, next)
    }
}

/// The node contours of a kurbo path; quadratics are raised to cubics.
pub fn from_path(path: &BezPath) -> Vec<NodeContour> {
    let mut out: Vec<NodeContour> = Vec::new();
    let push = |out: &mut Vec<NodeContour>, handles: Option<(kurbo::Point, kurbo::Point)>, to| {
        let Some(c) = out.last_mut() else { return };
        if let (Some((a, _)), Some(last)) = (handles, c.nodes.last_mut()) {
            last.handle_out = Some(m(a));
        }
        c.nodes.push(Node {
            point: m(to),
            handle_in: handles.map(|(_, b)| m(b)),
            handle_out: None,
        });
    };
    for el in path.elements() {
        match *el {
            PathEl::MoveTo(p) => out.push(NodeContour {
                nodes: vec![Node::corner(m(p))],
                closed: false,
            }),
            PathEl::LineTo(p) => push(&mut out, None, p),
            PathEl::QuadTo(c, p) => {
                let from = out
                    .last()
                    .and_then(|c| c.nodes.last())
                    .map_or(p, |n| k(n.point));
                let q = kurbo::QuadBez::new(from, c, p).raise();
                push(&mut out, Some((q.p1, q.p2)), p);
            }
            PathEl::CurveTo(a, b, p) => push(&mut out, Some((a, b)), p),
            PathEl::ClosePath => {
                if let Some(c) = out.last_mut() {
                    c.closed = true;
                    if c.nodes.len() > 1
                        && let (Some(last), Some(first)) = (c.nodes.last(), c.nodes.first())
                        && k(last.point).distance(k(first.point)) <= 1e-9
                    {
                        let last = c.nodes.pop().expect("two nodes");
                        c.nodes[0].handle_in = last.handle_in;
                    }
                }
            }
        }
    }
    out.retain(|c| c.nodes.len() > 1);
    out
}

/// The kurbo path of node contours.
pub fn to_path(contours: &[NodeContour]) -> BezPath {
    let mut path = BezPath::new();
    for c in contours.iter().filter(|c| c.nodes.len() > 1) {
        path.move_to(k(c.nodes[0].point));
        for s in c.segments() {
            match s {
                PathSeg::Cubic(c) => path.curve_to(c.p1, c.p2, c.p3),
                s => path.line_to(s.end()),
            }
        }
        if c.closed {
            path.close_path();
        }
    }
    path
}

/// The world contours of a vector shape, to edit node by node. Text and
/// bitmaps have no nodes.
pub fn editable(shape: &Shape) -> Result<Vec<NodeContour>, DocumentError> {
    let none = || invalid("Only vector shapes have nodes to edit; convert text to a path first");
    let mut path = BezPath::new();
    let transform = match shape {
        Shape::Text { .. } | Shape::Bitmap { .. } => return Err(none()),
        Shape::Outline {
            outline, transform, ..
        } => {
            for c in &outline.contours {
                crate::path_ops::append_contour(
                    &mut path,
                    &c.canonical_source_geometry(),
                    c.closed,
                );
            }
            *transform
        }
        Shape::CurvePath {
            geometry,
            transform,
            ..
        } => {
            let closed = geometry.segments.last().map(CurveSegment::to) == Some(geometry.start);
            crate::path_ops::append_contour(&mut path, geometry, closed);
            *transform
        }
        Shape::Line {
            start,
            end_point,
            transform,
            ..
        } => {
            path.move_to(k(*start));
            path.line_to((start.x + end_point.x, start.y + end_point.y));
            *transform
        }
        Shape::Path {
            points, transform, ..
        } => {
            let closed = points.len() > 2 && points.first() == points.last();
            let open = if closed {
                &points[..points.len() - 1]
            } else {
                points
            };
            for (i, p) in open.iter().enumerate() {
                if i == 0 {
                    path.move_to(k(*p));
                } else {
                    path.line_to(k(*p));
                }
            }
            if closed {
                path.close_path();
            }
            *transform
        }
        _ if shape.has_curve_outline() => {
            let (geometry, transform) = shape
                .curve_outline()
                .expect("curve outline")
                .map_err(|e| invalid(e.to_string()))?;
            crate::path_ops::append_contour(&mut path, &geometry, true);
            transform
        }
        _ => {
            path = crate::path_ops::world_path(shape).map_err(|e| invalid(e.to_string()))?;
            Default::default()
        }
    };
    transform.validate().map_err(|e| invalid(e.to_string()))?;
    path.apply_affine(transform.affine());
    let contours = from_path(&path);
    if contours.is_empty() {
        return Err(none());
    }
    Ok(contours)
}

/// The compound path of edited contours; contours of one node are dropped.
pub fn outline(contours: &[NodeContour]) -> Result<CompoundOutline, DocumentError> {
    let outline = CompoundOutline {
        contours: contours
            .iter()
            .filter(|c| c.nodes.len() > 1)
            .map(|c| {
                let start = c.nodes[0].point;
                let mut segments = Vec::new();
                for s in c.segments() {
                    let to = m(s.end());
                    match s {
                        PathSeg::Cubic(c) => segments.push(CurveSegment::Cubic {
                            control1: m(c.p1),
                            control2: m(c.p2),
                            to,
                        }),
                        s if s.start() != s.end() => segments.push(CurveSegment::Line { to }),
                        _ => {}
                    }
                }
                OutlineContour {
                    start,
                    segments,
                    closed: c.closed,
                }
            })
            .filter(|c| !c.segments.is_empty())
            .collect(),
    };
    if outline.contours.is_empty() {
        return Err(invalid("The path would have no segments left"));
    }
    outline.validate().map_err(|e| invalid(e.to_string()))?;
    Ok(outline)
}

/// The segment nearest `at` as (contour, segment, t, distance in mm).
pub fn nearest_segment(contours: &[NodeContour], at: Point) -> Option<(usize, usize, f64, f64)> {
    let mut best: Option<(usize, usize, f64, f64)> = None;
    for (ci, c) in contours.iter().enumerate() {
        for (si, s) in c.segments().enumerate() {
            let hit = s.nearest(k(at), 1e-6);
            let distance = hit.distance_sq.sqrt();
            if best.is_none_or(|b| distance < b.3) {
                best = Some((ci, si, hit.t, distance));
            }
        }
    }
    best
}

fn check(contours: &[NodeContour], r: NodeRef) -> Result<Node, DocumentError> {
    contours
        .get(r.contour)
        .ok_or_else(|| invalid(format!("Contour {} does not exist", r.contour)))?
        .node(r)
        .copied()
}
fn check_segment(
    contours: &[NodeContour],
    contour: usize,
    segment: usize,
) -> Result<(), DocumentError> {
    let c = contours
        .get(contour)
        .ok_or_else(|| invalid(format!("Contour {contour} does not exist")))?;
    if segment >= c.segment_count() {
        return Err(invalid(format!(
            "Segment {segment} of contour {contour} does not exist"
        )));
    }
    Ok(())
}
fn finite(values: &[f64]) -> Result<(), DocumentError> {
    if values.iter().all(|v| v.is_finite()) {
        Ok(())
    } else {
        Err(invalid("Node coordinates must be finite"))
    }
}

/// Apply one edit to the contours.
pub fn apply(contours: &mut Vec<NodeContour>, edit: &PathEdit) -> Result<(), DocumentError> {
    match *edit {
        PathEdit::MoveNodes { ref nodes, dx, dy } => {
            finite(&[dx, dy])?;
            let mut nodes = nodes.clone();
            nodes.sort();
            nodes.dedup();
            for r in nodes {
                check(contours, r)?;
                contours[r.contour].nodes[r.node].shift(dx, dy);
            }
        }
        PathEdit::MoveHandle {
            node: r,
            side,
            x,
            y,
            independent,
        } => {
            finite(&[x, y])?;
            let node = check(contours, r)?;
            let kind = node.kind();
            let n = &mut contours[r.contour].nodes[r.node];
            let to = Point { x, y };
            let (this, other) = match side {
                HandleSide::In => (&mut n.handle_in, &mut n.handle_out),
                HandleSide::Out => (&mut n.handle_out, &mut n.handle_in),
            };
            *this = Some(to);
            if !independent && let Some(o) = other.as_mut() {
                let p = k(node.point);
                let away = p - k(to);
                let length = match kind {
                    NodeKind::Symmetric => Some(away.hypot()),
                    NodeKind::Smooth => Some((k(*o) - p).hypot()),
                    _ => None,
                };
                if let Some(length) = length
                    && away.hypot() > 0.
                {
                    *o = m(p + away.normalize() * length);
                }
            }
        }
        PathEdit::InsertNode {
            contour,
            segment,
            t,
        } => {
            check_segment(contours, contour, segment)?;
            if !(t > 0. && t < 1.) {
                return Err(invalid("Insert a node between 0 and 1 along the segment"));
            }
            let c = &mut contours[contour];
            let next = (segment + 1) % c.nodes.len();
            let node = match c.segment(segment) {
                PathSeg::Cubic(s) => {
                    let (a, b) = (s.subsegment(0.0..t), s.subsegment(t..1.0));
                    c.nodes[segment].handle_out = Some(m(a.p1));
                    c.nodes[next].handle_in = Some(m(b.p2));
                    Node {
                        point: m(a.p3),
                        handle_in: Some(m(a.p2)),
                        handle_out: Some(m(b.p1)),
                    }
                }
                s => Node::corner(m(s.eval(t))),
            };
            c.nodes.insert(segment + 1, node);
        }
        PathEdit::DeleteNodes { ref nodes } => {
            let mut nodes = nodes.clone();
            for r in &nodes {
                check(contours, *r)?;
            }
            nodes.sort();
            nodes.dedup();
            for r in nodes.iter().rev() {
                let c = &mut contours[r.contour];
                c.nodes.remove(r.node);
                if c.closed
                    && c.nodes.len() < 3
                    && c.nodes.iter().all(|n| n.kind() == NodeKind::Sharp)
                {
                    c.closed = false;
                }
            }
            contours.retain(|c| c.nodes.len() > 1);
        }
        PathEdit::SetNodeType { ref nodes, kind } => {
            for r in nodes {
                check(contours, *r)?;
                set_kind(&mut contours[r.contour], r.node, kind);
            }
        }
        PathEdit::BreakNode { node: r } => {
            check(contours, r)?;
            let c = &mut contours[r.contour];
            if c.closed {
                c.nodes.rotate_left(r.node);
                let mut end = c.nodes[0];
                end.handle_out = None;
                c.nodes[0].handle_in = None;
                c.nodes.push(end);
                c.closed = false;
            } else if c.is_end(r.node) {
                return Err(invalid("Break a path at a node between its ends"));
            } else {
                let mut tail = c.nodes.split_off(r.node);
                let mut end = tail[0];
                end.handle_out = None;
                tail[0].handle_in = None;
                c.nodes.push(end);
                contours.insert(
                    r.contour + 1,
                    NodeContour {
                        nodes: tail,
                        closed: false,
                    },
                );
            }
        }
        PathEdit::DeleteSegment { contour, segment } => {
            check_segment(contours, contour, segment)?;
            let c = &mut contours[contour];
            if c.closed {
                c.nodes.rotate_left(segment + 1);
                c.closed = false;
            } else {
                let tail = c.nodes.split_off(segment + 1);
                contours.insert(
                    contour + 1,
                    NodeContour {
                        nodes: tail,
                        closed: false,
                    },
                );
            }
            let end = (contour + 2).min(contours.len());
            for c in &mut contours[contour..end] {
                if let Some(first) = c.nodes.first_mut() {
                    first.handle_in = None;
                }
                if let Some(last) = c.nodes.last_mut() {
                    last.handle_out = None;
                }
            }
            contours.retain(|c| c.nodes.len() > 1);
        }
        PathEdit::JoinNodes { a, b } => {
            check(contours, a)?;
            check(contours, b)?;
            for r in [a, b] {
                if !contours[r.contour].is_end(r.node) {
                    return Err(invalid("Join the end nodes of open paths"));
                }
            }
            if a.contour == b.contour {
                if a.node == b.node {
                    return Err(invalid("Choose two different end nodes to join"));
                }
                let c = &mut contours[a.contour];
                c.closed = true;
                merge_ends(c);
            } else {
                let mut other = contours[b.contour].clone();
                if b.node != 0 {
                    other.reverse();
                }
                let c = &mut contours[a.contour];
                if a.node == 0 {
                    c.reverse();
                }
                let join = c.nodes.len() - 1;
                c.nodes.extend(other.nodes);
                if k(c.nodes[join].point).distance(k(c.nodes[join + 1].point)) <= SAME_POINT_MM {
                    let next = c.nodes.remove(join + 1);
                    c.nodes[join].handle_out = next.handle_out;
                }
                contours.remove(b.contour);
            }
        }
        PathEdit::Simplify { tolerance_mm } => {
            if !(tolerance_mm > 0. && tolerance_mm.is_finite()) {
                return Err(invalid("Simplify needs a tolerance above 0 mm"));
            }
            let simplified = kurbo::simplify::simplify_bezpath(
                to_path(contours),
                tolerance_mm,
                &kurbo::simplify::SimplifyOptions::default()
                    .angle_thresh(SMOOTH_TANGENT)
                    .opt_level(kurbo::simplify::SimplifyOptLevel::Optimize),
            );
            *contours = from_path(&simplified);
            for c in contours.iter_mut().filter(|c| c.closed) {
                merge_ends(c);
            }
        }
        PathEdit::AlignNodes { ref nodes, align } => {
            let points = nodes
                .iter()
                .map(|r| check(contours, *r).map(|n| n.point))
                .collect::<Result<Vec<_>, _>>()?;
            let extreme = |f: fn(&Point) -> f64, max: bool| {
                points
                    .iter()
                    .map(f)
                    .fold(if max { f64::MIN } else { f64::MAX }, |a, b| {
                        if max { a.max(b) } else { a.min(b) }
                    })
            };
            let (x, y) = (|p: &Point| p.x, |p: &Point| p.y);
            let target = match align {
                NodeAlign::Left => (Some(extreme(x, false)), None),
                NodeAlign::Right => (Some(extreme(x, true)), None),
                NodeAlign::HorizontalCenter => {
                    (Some((extreme(x, false) + extreme(x, true)) / 2.), None)
                }
                NodeAlign::Top => (None, Some(extreme(y, false))),
                NodeAlign::Bottom => (None, Some(extreme(y, true))),
                NodeAlign::VerticalCenter => {
                    (None, Some((extreme(y, false) + extreme(y, true)) / 2.))
                }
            };
            for (r, p) in nodes.iter().zip(points) {
                contours[r.contour].nodes[r.node].shift(
                    target.0.map_or(0., |t| t - p.x),
                    target.1.map_or(0., |t| t - p.y),
                );
            }
        }
    }
    Ok(())
}

/// A closed contour whose last node lies on its first keeps only the first.
fn merge_ends(c: &mut NodeContour) {
    if c.nodes.len() > 2
        && k(c.nodes[0].point).distance(k(c.nodes[c.nodes.len() - 1].point)) <= SAME_POINT_MM
    {
        let last = c.nodes.pop().expect("nodes");
        c.nodes[0].handle_in = last.handle_in;
    }
}

/// Give a node `kind`'s handles. New handles point along the neighbours'
/// chord, a third of the way to each neighbour.
fn set_kind(c: &mut NodeContour, i: usize, kind: NodeKind) {
    let (prev, next) = c.neighbours(i);
    let n = &mut c.nodes[i];
    let p = k(n.point);
    if kind == NodeKind::Sharp {
        n.handle_in = None;
        n.handle_out = None;
        return;
    }
    let default = |neighbour: Option<Point>| neighbour.map(|q| p + (k(q) - p) / 3.);
    let handle_in = n.handle_in.map(k).or(default(prev));
    let handle_out = n.handle_out.map(k).or(default(next));
    if kind == NodeKind::Asymmetric {
        n.handle_in = handle_in.map(m);
        n.handle_out = handle_out.map(m);
        return;
    }
    let (Some(a), Some(b)) = (handle_in, handle_out) else {
        // An end node has one side only: nothing to keep in line.
        n.handle_in = handle_in.map(m);
        n.handle_out = handle_out.map(m);
        return;
    };
    let chord = match (prev, next) {
        (Some(q), Some(r)) if k(r) != k(q) => k(r) - k(q),
        _ => b - a,
    };
    if chord.hypot() == 0. {
        return;
    }
    let direction = chord.normalize();
    let (mut li, mut lo) = ((a - p).hypot(), (b - p).hypot());
    if kind == NodeKind::Symmetric {
        li = (li + lo) / 2.;
        lo = li;
    }
    n.handle_in = Some(m(p - direction * li));
    n.handle_out = Some(m(p + direction * lo));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(x: f64, y: f64) -> Point {
        Point { x, y }
    }
    fn square() -> Vec<NodeContour> {
        vec![NodeContour {
            nodes: [(0., 0.), (10., 0.), (10., 10.), (0., 10.)]
                .map(|(x, y)| Node::corner(p(x, y)))
                .to_vec(),
            closed: true,
        }]
    }
    fn r(contour: usize, node: usize) -> NodeRef {
        NodeRef { contour, node }
    }
    fn area(contours: &[NodeContour]) -> f64 {
        kurbo::Shape::area(&to_path(contours))
    }

    #[test]
    fn a_rectangle_opens_as_four_sharp_nodes_and_round_trips() {
        let rect = Shape::Rectangle {
            id: 1,
            reflection: Default::default(),
            corners: Default::default(),
            x: 0.,
            y: 0.,
            width: 10.,
            height: 10.,
            transform: Default::default(),
        };
        let contours = editable(&rect).unwrap();
        assert_eq!(contours, square());
        let outline = outline(&contours).unwrap();
        assert_eq!(outline.contours[0].segments.len(), 4);
        assert!(outline.contours[0].closed);
    }

    #[test]
    fn an_ellipse_opens_as_smooth_cubic_nodes() {
        let ellipse = Shape::Ellipse {
            id: 1,
            radius_x: 10.,
            radius_y: 5.,
            transform: Default::default(),
        };
        let contours = editable(&ellipse).unwrap();
        assert!(contours[0].closed);
        assert!(contours[0].nodes.len() >= 4);
        assert!(
            contours[0]
                .nodes
                .iter()
                .all(|n| n.kind() != NodeKind::Sharp)
        );
        let a = area(&contours).abs();
        assert!((a - std::f64::consts::PI * 50.).abs() < 0.1, "{a}");
    }

    #[test]
    fn moving_a_node_carries_its_handles() {
        let mut c = square();
        apply(
            &mut c,
            &PathEdit::SetNodeType {
                nodes: vec![r(0, 1)],
                kind: NodeKind::Symmetric,
            },
        )
        .unwrap();
        let before = c[0].nodes[1];
        apply(
            &mut c,
            &PathEdit::MoveNodes {
                nodes: vec![r(0, 1)],
                dx: 2.,
                dy: 3.,
            },
        )
        .unwrap();
        let after = c[0].nodes[1];
        assert_eq!(after.point, p(12., 3.));
        assert_eq!(after.handle_in.unwrap().x, before.handle_in.unwrap().x + 2.);
    }

    #[test]
    fn symmetric_handles_mirror_smooth_handles_keep_length_asymmetric_move_alone() {
        let mut c = square();
        apply(
            &mut c,
            &PathEdit::SetNodeType {
                nodes: vec![r(0, 1)],
                kind: NodeKind::Symmetric,
            },
        )
        .unwrap();
        assert_eq!(c[0].nodes[1].kind(), NodeKind::Symmetric);
        let handle = |c: &[NodeContour]| c[0].nodes[1].handle_in.unwrap();
        let mv = |x, y, independent| PathEdit::MoveHandle {
            node: r(0, 1),
            side: HandleSide::Out,
            x,
            y,
            independent,
        };
        apply(&mut c, &mv(13., 0., false)).unwrap();
        assert!((handle(&c).x - 7.).abs() < 1e-9 && handle(&c).y.abs() < 1e-9);
        apply(
            &mut c,
            &PathEdit::SetNodeType {
                nodes: vec![r(0, 1)],
                kind: NodeKind::Smooth,
            },
        )
        .unwrap();
        // Equal handles read as symmetric; a longer out handle makes it smooth.
        let d = 6. / 2f64.sqrt();
        apply(&mut c, &mv(10. + d, d, true)).unwrap();
        assert_eq!(c[0].nodes[1].kind(), NodeKind::Smooth);
        apply(&mut c, &mv(10., 6., false)).unwrap();
        assert_eq!(c[0].nodes[1].kind(), NodeKind::Smooth);
        assert!((handle(&c).y + 3.).abs() < 1e-9, "{:?}", handle(&c));
        apply(&mut c, &mv(14., 6., true)).unwrap();
        assert_eq!(c[0].nodes[1].kind(), NodeKind::Asymmetric);
        apply(
            &mut c,
            &PathEdit::SetNodeType {
                nodes: vec![r(0, 1)],
                kind: NodeKind::Sharp,
            },
        )
        .unwrap();
        assert_eq!(c, square());
    }

    #[test]
    fn inserting_a_node_keeps_the_curve() {
        let ellipse = Shape::Ellipse {
            id: 1,
            radius_x: 10.,
            radius_y: 5.,
            transform: Default::default(),
        };
        let mut c = editable(&ellipse).unwrap();
        let (count, a) = (c[0].nodes.len(), area(&c));
        apply(
            &mut c,
            &PathEdit::InsertNode {
                contour: 0,
                segment: 0,
                t: 0.3,
            },
        )
        .unwrap();
        assert_eq!(c[0].nodes.len(), count + 1);
        assert!((area(&c) - a).abs() < 1e-9);
        let mut s = square();
        apply(
            &mut s,
            &PathEdit::InsertNode {
                contour: 0,
                segment: 3,
                t: 0.5,
            },
        )
        .unwrap();
        assert_eq!(s[0].nodes[4], Node::corner(p(0., 5.)));
        assert!(
            apply(
                &mut s,
                &PathEdit::InsertNode {
                    contour: 0,
                    segment: 9,
                    t: 0.5
                }
            )
            .is_err()
        );
    }

    #[test]
    fn deleting_nodes_joins_neighbours_and_drops_spent_contours() {
        let mut c = square();
        apply(
            &mut c,
            &PathEdit::DeleteNodes {
                nodes: vec![r(0, 1)],
            },
        )
        .unwrap();
        assert_eq!(c[0].nodes.len(), 3);
        assert!((area(&c) - 50.).abs() < 1e-9);
        apply(
            &mut c,
            &PathEdit::DeleteNodes {
                nodes: vec![r(0, 0), r(0, 1)],
            },
        )
        .unwrap();
        assert!(c.is_empty());
        assert!(outline(&c).is_err());
    }

    #[test]
    fn breaking_opens_a_closed_contour_and_splits_an_open_one() {
        let mut c = square();
        apply(&mut c, &PathEdit::BreakNode { node: r(0, 2) }).unwrap();
        assert!(!c[0].closed);
        assert_eq!(c[0].nodes.len(), 5);
        assert_eq!(c[0].nodes[0].point, p(10., 10.));
        assert_eq!(c[0].nodes[4].point, p(10., 10.));
        apply(&mut c, &PathEdit::BreakNode { node: r(0, 2) }).unwrap();
        assert_eq!(c.len(), 2);
        assert_eq!((c[0].nodes.len(), c[1].nodes.len()), (3, 3));
        assert!(apply(&mut c, &PathEdit::BreakNode { node: r(0, 0) }).is_err());
    }

    #[test]
    fn scissors_remove_a_segment() {
        let mut c = square();
        apply(
            &mut c,
            &PathEdit::DeleteSegment {
                contour: 0,
                segment: 0,
            },
        )
        .unwrap();
        assert!(!c[0].closed);
        assert_eq!(c[0].nodes[0].point, p(10., 0.));
        assert_eq!(c[0].nodes[3].point, p(0., 0.));
        apply(
            &mut c,
            &PathEdit::DeleteSegment {
                contour: 0,
                segment: 1,
            },
        )
        .unwrap();
        assert_eq!(c.len(), 2);
        let out = outline(&c).unwrap();
        assert_eq!(out.contours.len(), 2);
        assert!(!out.is_closed());
    }

    #[test]
    fn joining_ends_closes_one_contour_or_merges_two() {
        let mut c = square();
        apply(&mut c, &PathEdit::BreakNode { node: r(0, 0) }).unwrap();
        apply(
            &mut c,
            &PathEdit::JoinNodes {
                a: r(0, 4),
                b: r(0, 0),
            },
        )
        .unwrap();
        assert_eq!(c, square());
        let line = |a: (f64, f64), b: (f64, f64)| NodeContour {
            nodes: vec![Node::corner(p(a.0, a.1)), Node::corner(p(b.0, b.1))],
            closed: false,
        };
        let mut two = vec![line((0., 0.), (5., 0.)), line((9., 9.), (5., 0.))];
        apply(
            &mut two,
            &PathEdit::JoinNodes {
                a: r(0, 1),
                b: r(1, 1),
            },
        )
        .unwrap();
        assert_eq!(two.len(), 1);
        let points: Vec<_> = two[0].nodes.iter().map(|n| n.point).collect();
        assert_eq!(points, vec![p(0., 0.), p(5., 0.), p(9., 9.)]);
        assert!(
            apply(
                &mut square(),
                &PathEdit::JoinNodes {
                    a: r(0, 0),
                    b: r(0, 1)
                }
            )
            .is_err()
        );
    }

    #[test]
    fn simplify_fits_a_dense_polyline_with_few_nodes() {
        let n = 200;
        let mut c = vec![NodeContour {
            nodes: (0..n)
                .map(|i| {
                    let a = i as f64 / n as f64 * std::f64::consts::TAU;
                    Node::corner(p(20. * a.cos(), 20. * a.sin()))
                })
                .collect(),
            closed: true,
        }];
        let before = area(&c);
        apply(&mut c, &PathEdit::Simplify { tolerance_mm: 0.1 }).unwrap();
        assert!(c[0].closed);
        assert!(c[0].nodes.len() < 20, "{}", c[0].nodes.len());
        assert!((area(&c) - before).abs() / before < 0.01);
    }

    #[test]
    fn aligning_nodes_moves_them_onto_one_line() {
        let mut c = square();
        apply(
            &mut c,
            &PathEdit::AlignNodes {
                nodes: vec![r(0, 0), r(0, 2)],
                align: NodeAlign::VerticalCenter,
            },
        )
        .unwrap();
        assert_eq!(c[0].nodes[0].point, p(0., 5.));
        assert_eq!(c[0].nodes[2].point, p(10., 5.));
    }

    #[test]
    fn nearest_segment_finds_the_parameter() {
        let (contour, segment, t, d) = nearest_segment(&square(), p(4., 1.)).unwrap();
        assert_eq!((contour, segment), (0, 0));
        assert!((t - 0.4).abs() < 1e-9 && (d - 1.).abs() < 1e-9);
    }
}
