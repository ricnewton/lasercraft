//! Smart nesting: pack shapes and groups (each moved whole) into an area, with
//! a gap of `spacing` between parts and half of it as a margin inside the area,
//! in one of Studio's three modes:
//!
//! - Standard packs bounding boxes: a skyline bottom-left packer, largest
//!   parts first.
//! - Compact packs true shapes: each part drops towards the top of the area
//!   against the outlines already placed, column by column, so parts sit in
//!   each other's hollows and notches (but never inside holes).
//! - Matrix lines the parts up in equal cells, in rows and columns, in
//!   selection order.
//!
//! With Auto-Rotate each part may also turn 90° (and 180° and 270° in Compact),
//! or to the angle whose bounding box is smallest (rotating calipers on its
//! convex hull), when that places it better. Parts that do not fit stay where
//! they are and are reported. The engine applies the plan in one history step.
use crate::{
    composition::{self, CompositionError, SelectionTarget, TargetBounds},
    model::{Document, Point},
};
use serde::{Deserialize, Serialize};

/// Smaller differences (mm) count as equal, so rounding never refuses a part
/// that exactly fills the area.
const EPS: f64 = 1e-6;
/// Moves and insets this small (mm) are rounding.
const SETTLED_MM: f64 = 1e-9;
/// Flattening tolerance (mm) for outlines: the convex hull that picks the
/// tightest angle and Compact's outlines, which allow for it.
const OUTLINE_TOLERANCE: f64 = 0.02;
/// Compact's columns are at least this wide (mm)...
const MIN_COLUMN_MM: f64 = 0.05;
/// ...and number 128 to 1024 across the area, fewer for many parts so the
/// work (orientations × columns²) stays bounded.
const COLUMN_BUDGET: f64 = 8e8;
/// The largest spacing accepted (mm).
pub const MAX_SPACING_MM: f64 = 100.;

/// Which way the area fills: rows left to right, then down (horizontal), or
/// columns top to bottom, then right (vertical).
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum NestDirection {
    #[default]
    Horizontal,
    Vertical,
}

/// How parts pack: by bounding box (Standard), by outline (Compact) or in
/// equal cells (Matrix).
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum NestMode {
    #[default]
    Standard,
    Compact,
    Matrix,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NestOptions {
    /// The area to fill; `None` is the whole bed.
    pub area: Option<TargetBounds>,
    pub spacing_mm: f64,
    pub rotate: bool,
    pub direction: NestDirection,
    pub mode: NestMode,
}

impl Default for NestOptions {
    fn default() -> Self {
        Self {
            area: None,
            spacing_mm: 1.,
            rotate: false,
            direction: NestDirection::Horizontal,
            mode: NestMode::Standard,
        }
    }
}

/// One placed target: turn it by `degrees` about `center`, then move it by
/// (`dx`, `dy`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NestPlacement {
    pub target: SelectionTarget,
    pub degrees: f64,
    pub center: Point,
    pub dx: f64,
    pub dy: f64,
}

impl NestPlacement {
    /// The turn about `center`, as the engine's rotation applies it.
    pub fn rotation(&self) -> kurbo::Affine {
        rotation(self.center, self.degrees)
    }
}

fn rotation(center: Point, degrees: f64) -> kurbo::Affine {
    let c = kurbo::Vec2::new(center.x, center.y);
    kurbo::Affine::translate(c)
        * kurbo::Affine::rotate(degrees.rem_euclid(360.).to_radians())
        * kurbo::Affine::translate(-c)
}

#[derive(Clone, Debug, PartialEq)]
pub struct NestPlan {
    pub placements: Vec<NestPlacement>,
    /// Targets that did not fit, in selection order; they stay where they are.
    pub unplaced: Vec<SelectionTarget>,
    /// Share of the area the placed parts' bounding boxes cover, in percent
    /// (at most 100: Compact's boxes may overlap).
    pub utilisation_percent: f64,
}

/// One way to place a part: its rotation and the size of its box then.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Orientation {
    pub degrees: f64,
    pub width: f64,
    pub height: f64,
}

/// Where a packed part goes: which orientation, and its box's top-left corner.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Packed {
    pub orientation: usize,
    pub x: f64,
    pub y: f64,
}

/// Plan nesting the normalized roots of `targets` into the area.
pub fn nest_plan(
    document: &Document,
    targets: &[SelectionTarget],
    options: NestOptions,
) -> Result<NestPlan, CompositionError> {
    let area = options.area.unwrap_or(TargetBounds {
        x: 0.,
        y: 0.,
        width: document.width_mm,
        height: document.height_mm,
    });
    if ![area.x, area.y, area.width, area.height]
        .iter()
        .all(|v| v.is_finite())
        || area.width <= 0.
        || area.height <= 0.
    {
        return Err(CompositionError::validation(
            "The nesting area needs a positive width and height",
        ));
    }
    if area.x < 0.
        || area.y < 0.
        || area.x + area.width > document.width_mm + EPS
        || area.y + area.height > document.height_mm + EPS
    {
        return Err(CompositionError::validation(
            "The nesting area must lie on the bed",
        ));
    }
    if !(0. ..=MAX_SPACING_MM).contains(&options.spacing_mm) {
        return Err(CompositionError::validation(format!(
            "Spacing must be between 0 and {MAX_SPACING_MM} mm"
        )));
    }
    let roots = composition::normalize_targets(document, targets)?;
    if roots.is_empty() {
        return Err(CompositionError::validation("Select artwork to nest"));
    }
    let mut parts = Vec::with_capacity(roots.len());
    let mut centers = Vec::with_capacity(roots.len());
    for &root in &roots {
        let b = composition::targets_bounds(document, &[root])?;
        if ![b.x, b.y, b.width, b.height].iter().all(|v| v.is_finite()) {
            return Err(CompositionError::validation(
                "An object has no measurable size",
            ));
        }
        let center = Point {
            x: b.x + b.width / 2.,
            y: b.y + b.height / 2.,
        };
        let mut orientations = vec![(0., b)];
        if options.rotate {
            orientations.push((90., turned_bounds(document, root, center, 90.)?));
            if let Some(degrees) = tightest_angle(document, root)? {
                let tight = turned_bounds(document, root, center, degrees)?;
                // Only worth turning when the box gets clearly smaller.
                if tight.width * tight.height < 0.99 * b.width * b.height {
                    orientations.push((degrees, tight));
                    let turned = turned_bounds(document, root, center, degrees + 90.)?;
                    orientations.push((degrees + 90., turned));
                }
            }
            // Outlines can interlock upside down too.
            if options.mode == NestMode::Compact {
                for index in 0..orientations.len() {
                    let degrees = orientations[index].0 + 180.;
                    orientations.push((degrees, turned_bounds(document, root, center, degrees)?));
                }
            }
        }
        parts.push(orientations);
        centers.push(center);
    }
    let sizes: Vec<Vec<Orientation>> = parts
        .iter()
        .map(|o| {
            o.iter()
                .map(|(degrees, b)| Orientation {
                    degrees: *degrees,
                    width: b.width,
                    height: b.height,
                })
                .collect()
        })
        .collect();
    // Inset a little so rounding in turned geometry cannot push an edge just
    // off the bed.
    let inset = TargetBounds {
        x: area.x + SETTLED_MM,
        y: area.y + SETTLED_MM,
        width: area.width - 2. * SETTLED_MM,
        height: area.height - 2. * SETTLED_MM,
    };
    let packed = match options.mode {
        NestMode::Standard => pack(&sizes, inset, options.spacing_mm, options.direction),
        NestMode::Matrix => matrix(&sizes, inset, options.spacing_mm, options.direction),
        NestMode::Compact => {
            let mut outlines = Vec::with_capacity(roots.len());
            for ((&root, orientations), &center) in roots.iter().zip(&parts).zip(&centers) {
                let lines = polylines(document, root)?;
                let turned = orientations
                    .iter()
                    .map(|&(degrees, bounds)| {
                        let turn = rotation(center, degrees);
                        Outline {
                            bounds,
                            polylines: lines
                                .iter()
                                .map(|line| line.iter().map(|&p| turn * p).collect())
                                .collect(),
                        }
                    })
                    .collect();
                outlines.push(turned);
            }
            pack_outlines(&outlines, inset, options.spacing_mm, options.direction)
        }
    };
    let mut plan = NestPlan {
        placements: Vec::new(),
        unplaced: Vec::new(),
        utilisation_percent: 0.,
    };
    let mut covered = 0.;
    for (index, place) in packed.into_iter().enumerate() {
        let Some(place) = place else {
            plan.unplaced.push(roots[index]);
            continue;
        };
        let (degrees, b) = parts[index][place.orientation];
        covered += b.width * b.height;
        // The packer accepts parts overhanging the inset by up to `EPS`, so an
        // exact fit can end just past the bed: pull it back on.
        let fit = |at: f64, bed: f64, size: f64| at.min(bed - SETTLED_MM - size).max(0.);
        let x = fit(place.x, document.width_mm, b.width);
        let y = fit(place.y, document.height_mm, b.height);
        plan.placements.push(NestPlacement {
            target: roots[index],
            degrees,
            center: centers[index],
            dx: settled(x - b.x),
            dy: settled(y - b.y),
        });
    }
    plan.utilisation_percent = (100. * covered / (area.width * area.height)).min(100.);
    Ok(plan)
}

fn settled(delta: f64) -> f64 {
    if delta.abs() <= SETTLED_MM { 0. } else { delta }
}

/// The world bounds of `root` turned by `degrees` about `center`, exactly as
/// the engine's rotation transforms its shapes.
fn turned_bounds(
    document: &Document,
    root: SelectionTarget,
    center: Point,
    degrees: f64,
) -> Result<TargetBounds, CompositionError> {
    let ids = composition::resolve_targets(document, &[root])?;
    let rotation = rotation(center, degrees);
    let (mut x, mut y, mut max_x, mut max_y) = (
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    );
    for shape in document.shapes.iter().filter(|s| ids.contains(&s.id())) {
        let mut shape = shape.clone();
        shape.retransform(rotation)?;
        let (a, b, w, h) = shape.bounds();
        (x, y) = (x.min(a), y.min(b));
        (max_x, max_y) = (max_x.max(a + w), max_y.max(b + h));
    }
    let bounds = TargetBounds {
        x,
        y,
        width: max_x - x,
        height: max_y - y,
    };
    if [x, y, bounds.width, bounds.height]
        .iter()
        .all(|v| v.is_finite())
    {
        Ok(bounds)
    } else {
        Err(CompositionError::validation(
            "An object has no measurable size",
        ))
    }
}

/// The rotation (degrees, within ±45) that makes the bounding box of `root`'s
/// convex hull smallest, or `None` when the hull is degenerate.
fn tightest_angle(
    document: &Document,
    root: SelectionTarget,
) -> Result<Option<f64>, CompositionError> {
    let points = polylines(document, root)?
        .into_iter()
        .flatten()
        .map(|p| Point { x: p.x, y: p.y })
        .collect();
    Ok(min_area_angle(&convex_hull(points)))
}

/// The outline of `root` in world mm as flattened polylines; a bitmap's box
/// stands in for its outline.
fn polylines(
    document: &Document,
    root: SelectionTarget,
) -> Result<Vec<Vec<kurbo::Point>>, CompositionError> {
    let ids = composition::resolve_targets(document, &[root])?;
    let mut lines: Vec<Vec<kurbo::Point>> = Vec::new();
    for shape in document.shapes.iter().filter(|s| ids.contains(&s.id())) {
        match crate::path_ops::world_curves(shape) {
            Ok(path) => {
                kurbo::flatten(
                    path.elements().iter().copied(),
                    OUTLINE_TOLERANCE,
                    |el| match el {
                        kurbo::PathEl::MoveTo(p) => lines.push(vec![p]),
                        kurbo::PathEl::LineTo(p) => match lines.last_mut() {
                            Some(line) => line.push(p),
                            None => lines.push(vec![p]),
                        },
                        kurbo::PathEl::ClosePath => {
                            if let Some(line) = lines.last_mut()
                                && let Some(&first) = line.first()
                            {
                                line.push(first);
                            }
                        }
                        _ => {}
                    },
                )
            }
            Err(_) => {
                let (x, y, w, h) = shape.bounds();
                lines.push(
                    [(x, y), (x + w, y), (x + w, y + h), (x, y + h), (x, y)]
                        .map(kurbo::Point::from)
                        .to_vec(),
                );
            }
        }
    }
    Ok(lines)
}

/// Counter-clockwise convex hull (Andrew's monotone chain), without
/// collinear points.
pub fn convex_hull(mut points: Vec<Point>) -> Vec<Point> {
    points.retain(|p| p.x.is_finite() && p.y.is_finite());
    points.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
    points.dedup();
    if points.len() < 3 {
        return points;
    }
    let cross =
        |o: Point, a: Point, b: Point| (a.x - o.x) * (b.y - o.y) - (a.y - o.y) * (b.x - o.x);
    let half = |points: &mut dyn Iterator<Item = Point>| {
        let mut chain: Vec<Point> = Vec::new();
        for p in points {
            while chain.len() >= 2 && cross(chain[chain.len() - 2], chain[chain.len() - 1], p) <= 0.
            {
                chain.pop();
            }
            chain.push(p);
        }
        chain.pop();
        chain
    };
    let mut hull = half(&mut points.iter().copied());
    hull.extend(half(&mut points.iter().rev().copied()));
    hull
}

/// The rotation (degrees, within ±45) that turns the minimum-area enclosing
/// rectangle of a counter-clockwise convex hull upright, by rotating calipers.
pub fn min_area_angle(hull: &[Point]) -> Option<f64> {
    let n = hull.len();
    if n < 3 {
        return None;
    }
    let dot = |p: Point, (x, y): (f64, f64)| p.x * x + p.y * y;
    let (mut right, mut top, mut left) = (1, 1, 1);
    let mut best: Option<(f64, f64)> = None;
    for i in 0..n {
        let (a, b) = (hull[i], hull[(i + 1) % n]);
        let length = (b.x - a.x).hypot(b.y - a.y);
        if length <= 0. {
            continue;
        }
        let u = ((b.x - a.x) / length, (b.y - a.y) / length);
        let normal = (-u.1, u.0);
        // Each caliper only ever moves forward round the hull.
        let advance = |mut k: usize, better: &dyn Fn(Point, Point) -> bool| {
            for _ in 0..n {
                if better(hull[(k + 1) % n], hull[k]) {
                    k = (k + 1) % n;
                } else {
                    break;
                }
            }
            k
        };
        right = advance(right, &|next, at| dot(next, u) > dot(at, u) + EPS);
        if i == 0 {
            top = right;
        }
        top = advance(top, &|next, at| dot(next, normal) > dot(at, normal) + EPS);
        if i == 0 {
            left = top;
        }
        left = advance(left, &|next, at| dot(next, u) < dot(at, u) - EPS);
        let width = dot(hull[right], u) - dot(hull[left], u);
        let height = dot(hull[top], normal) - dot(a, normal);
        let area = width * height;
        if best.is_none_or(|(smallest, _)| area < smallest - EPS) {
            best = Some((area, u.1.atan2(u.0)));
        }
    }
    let (_, angle) = best?;
    // Turning by -angle lays the edge flat; any multiple of 90° does too.
    let mut degrees = (-angle.to_degrees()).rem_euclid(90.);
    if degrees > 45. {
        degrees -= 90.;
    }
    (degrees.abs() > 0.01).then_some(degrees)
}

/// Pack parts (each a list of orientations, the first unrotated) into `area`
/// with `spacing` between parts and half of it as margin: skyline
/// bottom-left, largest first. `None` for a part that does not fit.
pub fn pack(
    parts: &[Vec<Orientation>],
    area: TargetBounds,
    spacing: f64,
    direction: NestDirection,
) -> Vec<Option<Packed>> {
    // Vertical packs the transposed area, so one packer serves both.
    let vertical = direction == NestDirection::Vertical;
    let swap = |a: f64, b: f64| if vertical { (b, a) } else { (a, b) };
    let (area_w, area_h) = swap(area.width, area.height);
    let mut order: Vec<usize> = (0..parts.len()).collect();
    let size = |i: usize| parts[i].first().map_or(0., |o| o.width * o.height);
    order.sort_by(|&a, &b| size(b).total_cmp(&size(a)).then(a.cmp(&b)));
    // (start, width, filled height) along the packing axis, covering the area.
    let mut skyline = vec![(0., area_w, 0.)];
    let mut result = vec![None; parts.len()];
    for index in order {
        // (top, start, orientation, y, width)
        let mut best: Option<(f64, f64, usize, f64, f64)> = None;
        for (orientation, o) in parts[index].iter().enumerate() {
            let (w, h) = swap(o.width + spacing, o.height + spacing);
            for (s, &(x, _, _)) in skyline.iter().enumerate() {
                if x + w > area_w + EPS {
                    break;
                }
                let y = skyline[s..]
                    .iter()
                    .take_while(|(start, _, _)| *start < x + w - EPS)
                    .map(|(_, _, y)| *y)
                    .fold(0., f64::max);
                if y + h > area_h + EPS {
                    continue;
                }
                let better = best.is_none_or(|(top, start, ..)| {
                    y + h < top - EPS || (y + h <= top + EPS && x < start - EPS)
                });
                if better {
                    best = Some((y + h, x, orientation, y, w));
                }
            }
        }
        let Some((top, x, orientation, y, w)) = best else {
            continue;
        };
        let mut next = Vec::with_capacity(skyline.len() + 2);
        // `x` starts a segment, so the part covers whole segments from there
        // and at most the start of the last one.
        for &(start, width, height) in &skyline {
            let end = start + width;
            if end <= x + EPS || start >= x + w - EPS {
                next.push((start, width, height));
                continue;
            }
            if start <= x + EPS {
                next.push((x, w, top));
            }
            if end > x + w + EPS {
                next.push((x + w, end - (x + w), height));
            }
        }
        skyline = merge(next);
        let (px, py) = swap(x, y);
        result[index] = Some(Packed {
            orientation,
            x: area.x + px + spacing / 2.,
            y: area.y + py + spacing / 2.,
        });
    }
    result
}

/// Join neighbouring skyline segments of the same height.
fn merge(segments: Vec<(f64, f64, f64)>) -> Vec<(f64, f64, f64)> {
    let mut merged: Vec<(f64, f64, f64)> = Vec::with_capacity(segments.len());
    for segment in segments {
        match merged.last_mut() {
            Some(last) if (last.2 - segment.2).abs() <= EPS => last.1 += segment.1,
            _ => merged.push(segment),
        }
    }
    merged
}

/// Matrix: equal cells, as large as the largest part, in rows (horizontal) or
/// columns (vertical) with `spacing` between cells and half of it as margin.
/// Parts fill the cells in selection order, each centred in its cell. Every
/// part takes its smallest orientation, its narrowest or its flattest,
/// whichever of the three choices fits the most parts into the area. `None`
/// for a part beyond the last cell.
pub fn matrix(
    parts: &[Vec<Orientation>],
    area: TargetBounds,
    spacing: f64,
    direction: NestDirection,
) -> Vec<Option<Packed>> {
    let keys: [fn(&Orientation) -> f64; 3] = [|o| o.width * o.height, |o| o.width, |o| o.height];
    keys.into_iter()
        .map(|key| {
            let chosen = parts
                .iter()
                .map(|orientations| {
                    orientations
                        .iter()
                        .copied()
                        .enumerate()
                        .min_by(|(_, a), (_, b)| key(a).total_cmp(&key(b)))
                })
                .collect();
            matrix_cells(chosen, parts.len(), area, spacing, direction)
        })
        .reduce(|best, next| {
            let placed = |layout: &[Option<Packed>]| layout.iter().flatten().count();
            if placed(&next) > placed(&best) {
                next
            } else {
                best
            }
        })
        .unwrap_or_default()
}

fn matrix_cells(
    chosen: Vec<Option<(usize, Orientation)>>,
    count: usize,
    area: TargetBounds,
    spacing: f64,
    direction: NestDirection,
) -> Vec<Option<Packed>> {
    let (cell_w, cell_h) = chosen.iter().flatten().fold((0., 0.), |(w, h), (_, o)| {
        (f64::max(w, o.width), f64::max(h, o.height))
    });
    let fit = |length: f64, cell: f64| {
        if cell + spacing <= 0. {
            count
        } else {
            (((length + EPS) / (cell + spacing)).floor() as usize).min(count)
        }
    };
    let (columns, rows) = (fit(area.width, cell_w), fit(area.height, cell_h));
    chosen
        .into_iter()
        .enumerate()
        .map(|(index, chosen)| {
            let (orientation, o) = chosen?;
            let (column, row) = match direction {
                NestDirection::Horizontal => (index % columns.max(1), index / columns.max(1)),
                NestDirection::Vertical => (index / rows.max(1), index % rows.max(1)),
            };
            (column < columns && row < rows).then(|| Packed {
                orientation,
                x: area.x
                    + spacing / 2.
                    + column as f64 * (cell_w + spacing)
                    + (cell_w - o.width) / 2.,
                y: area.y
                    + spacing / 2.
                    + row as f64 * (cell_h + spacing)
                    + (cell_h - o.height) / 2.,
            })
        })
        .collect()
}

/// One orientation of a part for Compact: its bounding box and its outline as
/// polylines, both in world mm and turned already.
#[derive(Clone, Debug, PartialEq)]
pub struct Outline {
    pub bounds: TargetBounds,
    pub polylines: Vec<Vec<kurbo::Point>>,
}

/// A part's outline grown by half the spacing, cut into columns `width` wide:
/// per column the span (top, bottom) it covers, measured from the top left of
/// its grown box (`width` × `height`), or `None` where it covers nothing.
struct Profile {
    width: f64,
    height: f64,
    columns: Vec<Option<(f64, f64)>>,
}

fn profile(outline: &Outline, vertical: bool, margin: f64, column: f64) -> Profile {
    let b = outline.bounds;
    let flip = |x: f64, y: f64| if vertical { (y, x) } else { (x, y) };
    let (x0, y0) = flip(b.x - margin, b.y - margin);
    let (width, height) = flip(b.width + 2. * margin, b.height + 2. * margin);
    let count = ((width - EPS) / column).ceil().max(1.) as usize;
    let mut columns: Vec<Option<(f64, f64)>> = vec![None; count];
    // A square of this half-size round every outline point holds the disc of
    // half the spacing and the flattening error, so grown outlines that do not
    // overlap keep their parts at least `spacing` apart.
    let reach = margin + OUTLINE_TOLERANCE;
    for line in &outline.polylines {
        let points: Vec<(f64, f64)> = line
            .iter()
            .map(|p| {
                let (x, y) = flip(p.x, p.y);
                (x - x0, y - y0)
            })
            .collect();
        let segments = points
            .windows(2)
            .map(|w| (w[0], w[1]))
            .chain((points.len() == 1).then(|| (points[0], points[0])));
        for ((ax, ay), (bx, by)) in segments {
            let first = ((ax.min(bx) - reach) / column).floor().max(0.) as usize;
            let last = ((ax.max(bx) + reach) / column).floor();
            if !last.is_finite() || last < 0. {
                continue;
            }
            for (index, span) in columns
                .iter_mut()
                .enumerate()
                .take(last as usize + 1)
                .skip(first)
            {
                // The part of the segment within reach of this column.
                let (left, right) = (
                    index as f64 * column - reach,
                    (index + 1) as f64 * column + reach,
                );
                let (t0, t1) = if (bx - ax).abs() <= f64::EPSILON {
                    (0., 1.)
                } else {
                    let (ta, tb) = ((left - ax) / (bx - ax), (right - ax) / (bx - ax));
                    (ta.min(tb).max(0.), ta.max(tb).min(1.))
                };
                if t0 > t1 {
                    continue;
                }
                let (ya, yb) = (ay + t0 * (by - ay), ay + t1 * (by - ay));
                // The grown outline never leaves its grown box.
                let top = (ya.min(yb) - reach).max(0.);
                let bottom = (ya.max(yb) + reach).min(height);
                *span = Some(span.map_or((top, bottom), |(t, b)| (t.min(top), b.max(bottom))));
            }
        }
    }
    if columns.iter().all(Option::is_none) {
        columns.fill(Some((0., height)));
    }
    Profile {
        width,
        height,
        columns,
    }
}

/// Compact: pack parts (each a list of orientations, the first unrotated) by
/// their outlines into `area` with `spacing` between outlines and half of it
/// as margin. Largest first, each part drops from below towards the top of
/// the area (the left, vertically) at every column, and goes where its bottom
/// ends highest, then furthest left. `None` for a part that does not fit.
pub fn pack_outlines(
    parts: &[Vec<Outline>],
    area: TargetBounds,
    spacing: f64,
    direction: NestDirection,
) -> Vec<Option<Packed>> {
    let vertical = direction == NestDirection::Vertical;
    let (area_w, area_h) = if vertical {
        (area.height, area.width)
    } else {
        (area.width, area.height)
    };
    let margin = spacing / 2.;
    let orientations = parts.iter().map(Vec::len).sum::<usize>().max(1);
    let columns = (COLUMN_BUDGET / orientations as f64)
        .sqrt()
        .clamp(128., 1024.);
    let column = (area_w / columns).max(MIN_COLUMN_MM);
    let count = (area_w / column).ceil() as usize;
    let profiles: Vec<Vec<Profile>> = parts
        .iter()
        .map(|o| {
            o.iter()
                .map(|o| profile(o, vertical, margin, column))
                .collect()
        })
        .collect();
    let mut order: Vec<usize> = (0..parts.len()).collect();
    let size = |i: usize| {
        parts[i]
            .first()
            .map_or(0., |o| o.bounds.width * o.bounds.height)
    };
    order.sort_by(|&a, &b| size(b).total_cmp(&size(a)).then(a.cmp(&b)));
    // Per area column, the lowest edge of the grown outlines placed there.
    let mut sky = vec![f64::NEG_INFINITY; count];
    let mut result = vec![None; parts.len()];
    for index in order {
        // (bottom, column, orientation, y)
        let mut best: Option<(f64, usize, usize, f64)> = None;
        for (orientation, p) in profiles[index].iter().enumerate() {
            for at in 0..count {
                if at as f64 * column + p.width > area_w + EPS {
                    break;
                }
                let y = p
                    .columns
                    .iter()
                    .enumerate()
                    .filter_map(|(j, span)| Some(sky.get(at + j)? - span.as_ref()?.0))
                    .fold(0., f64::max);
                let bottom = y + p.height;
                if bottom > area_h + EPS {
                    continue;
                }
                if best.is_none_or(|(lowest, first, ..)| {
                    bottom < lowest - EPS || (bottom <= lowest + EPS && at < first)
                }) {
                    best = Some((bottom, at, orientation, y));
                }
            }
        }
        let Some((_, at, orientation, y)) = best else {
            continue;
        };
        for (j, span) in profiles[index][orientation].columns.iter().enumerate() {
            if let (Some(level), Some((_, bottom))) = (sky.get_mut(at + j), span) {
                *level = level.max(y + bottom);
            }
        }
        let (x, y) = (at as f64 * column + margin, y + margin);
        let (x, y) = if vertical { (y, x) } else { (x, y) };
        result[index] = Some(Packed {
            orientation,
            x: area.x + x,
            y: area.y + y,
        });
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn upright(width: f64, height: f64) -> Vec<Orientation> {
        vec![Orientation {
            degrees: 0.,
            width,
            height,
        }]
    }
    fn turnable(width: f64, height: f64) -> Vec<Orientation> {
        let mut o = upright(width, height);
        o.push(Orientation {
            degrees: 90.,
            width: height,
            height: width,
        });
        o
    }
    fn area(width: f64, height: f64) -> TargetBounds {
        TargetBounds {
            x: 100.,
            y: 100.,
            width,
            height,
        }
    }
    fn at(p: Option<Packed>) -> (f64, f64) {
        let p = p.expect("placed");
        (p.x, p.y)
    }

    #[test]
    fn fills_rows_with_spacing_and_half_spacing_margin() {
        let parts = [upright(40., 20.), upright(40., 20.), upright(40., 20.)];
        let packed = pack(&parts, area(100., 100.), 2., NestDirection::Horizontal);
        assert_eq!(at(packed[0]), (101., 101.));
        // A 2 mm gap between parts, and the third starts the next row.
        assert_eq!(at(packed[1]), (143., 101.));
        assert_eq!(at(packed[2]), (101., 123.));
    }

    #[test]
    fn vertical_fills_columns_first() {
        let parts = [upright(20., 40.), upright(20., 40.), upright(20., 40.)];
        let packed = pack(&parts, area(100., 100.), 0., NestDirection::Vertical);
        assert_eq!(at(packed[0]), (100., 100.));
        assert_eq!(at(packed[1]), (100., 140.));
        assert_eq!(at(packed[2]), (120., 100.));
    }

    #[test]
    fn exact_fit_is_accepted_and_overflow_is_reported() {
        let parts = vec![upright(50., 50.); 5];
        let packed = pack(&parts, area(100., 100.), 0., NestDirection::Horizontal);
        assert_eq!(packed.iter().filter(|p| p.is_some()).count(), 4);
        assert!(packed[4].is_none());
        let huge = pack(
            &[upright(101., 1.)],
            area(100., 100.),
            0.,
            NestDirection::Horizontal,
        );
        assert_eq!(huge, [None]);
    }

    #[test]
    fn rotation_places_a_part_that_only_fits_turned() {
        // 30 wide strip left beside a 70 mm block: the 60 × 25 part fits only turned.
        let parts = [upright(70., 100.), turnable(60., 25.)];
        let packed = pack(&parts, area(100., 100.), 0., NestDirection::Horizontal);
        let turned = packed[1].expect("placed");
        assert_eq!((turned.orientation, turned.x, turned.y), (1, 170., 100.));
        let fixed = [upright(70., 100.), upright(60., 25.)];
        assert!(pack(&fixed, area(100., 100.), 0., NestDirection::Horizontal)[1].is_none());
    }

    #[test]
    fn packing_is_deterministic_and_never_overlaps() {
        let parts: Vec<_> = (0..40)
            .map(|i| turnable(5. + (i * 7 % 23) as f64, 4. + (i * 5 % 17) as f64))
            .collect();
        let first = pack(&parts, area(120., 90.), 1., NestDirection::Horizontal);
        assert_eq!(
            first,
            pack(&parts, area(120., 90.), 1., NestDirection::Horizontal)
        );
        let boxes: Vec<_> = first
            .iter()
            .zip(&parts)
            .filter_map(|(p, o)| {
                let p = (*p)?;
                let o = o[p.orientation];
                Some((p.x, p.y, p.x + o.width, p.y + o.height))
            })
            .collect();
        assert!(boxes.len() > 10);
        for (i, a) in boxes.iter().enumerate() {
            assert!(a.0 >= 100.5 - EPS && a.1 >= 100.5 - EPS);
            assert!(a.2 <= 219.5 + EPS && a.3 <= 189.5 + EPS);
            for b in &boxes[i + 1..] {
                let apart = a.2 + 1. <= b.0 + EPS
                    || b.2 + 1. <= a.0 + EPS
                    || a.3 + 1. <= b.1 + EPS
                    || b.3 + 1. <= a.1 + EPS;
                assert!(apart, "{a:?} {b:?}");
            }
        }
    }

    #[test]
    fn calipers_find_the_angle_that_lays_a_tilted_rectangle_flat() {
        let (sin, cos) = 30f64.to_radians().sin_cos();
        let corners = [(0., 0.), (40., 0.), (40., 10.), (0., 10.)]
            .map(|(x, y): (f64, f64)| Point {
                x: x * cos - y * sin,
                y: x * sin + y * cos,
            })
            .to_vec();
        let degrees = min_area_angle(&convex_hull(corners)).unwrap();
        assert!((degrees + 30.).abs() < 1e-6, "{degrees}");
        let square = [(0., 0.), (1., 0.), (1., 1.), (0., 1.), (0.5, 0.5)]
            .map(|(x, y)| Point { x, y })
            .to_vec();
        assert_eq!(convex_hull(square.clone()).len(), 4);
        assert_eq!(min_area_angle(&convex_hull(square)), None);
    }

    #[test]
    fn plan_keeps_groups_whole_and_turns_a_tilted_part_with_auto_rotate() {
        let document = Document {
            shapes: serde_json::from_value(serde_json::json!([
            {"kind":"rectangle","id":1,"x":300,"y":300,"width":10,"height":10},
            {"kind":"rectangle","id":2,"x":320,"y":300,"width":10,"height":10},
            {"kind":"path","id":3,"points":[{"x":0,"y":0},{"x":34.64,"y":20},{"x":29.64,"y":28.66},{"x":-5,"y":8.66},{"x":0,"y":0}]}
        ]))
        .unwrap(),
            groups: serde_json::from_value(serde_json::json!([
                {"id":1,"members":[{"kind":"shape","id":1},{"kind":"shape","id":2}]}
            ]))
            .unwrap(),
            ..Document::default()
        };
        let targets = [
            SelectionTarget::Group { id: 1 },
            SelectionTarget::Shape { id: 3 },
        ];
        let options = NestOptions {
            area: Some(area(100., 100.)),
            rotate: true,
            ..NestOptions::default()
        };
        let plan = nest_plan(&document, &targets, options).unwrap();
        assert!(plan.unplaced.is_empty());
        let group = plan
            .placements
            .iter()
            .find(|p| p.target == targets[0])
            .unwrap();
        assert_eq!(group.degrees, 0.);
        let tilted = plan
            .placements
            .iter()
            .find(|p| p.target == targets[1])
            .unwrap();
        assert!(
            (tilted.degrees.rem_euclid(90.) - 60.).abs() < 0.1,
            "{tilted:?}"
        );
        // Group 30 × 10 + path 40 × 10 laid flat, over 100 × 100.
        assert!((plan.utilisation_percent - 7.).abs() < 0.1, "{plan:?}");
        let without = NestOptions {
            rotate: false,
            ..options
        };
        let plan = nest_plan(&document, &targets, without).unwrap();
        assert!(plan.placements.iter().all(|p| p.degrees == 0.));
        assert!(nest_plan(&document, &[], options).is_err());
        let bad = NestOptions {
            spacing_mm: -1.,
            ..options
        };
        assert!(nest_plan(&document, &targets, bad).is_err());
    }

    fn polygon(points: &[(f64, f64)]) -> Vec<kurbo::Point> {
        let mut line: Vec<_> = points.iter().copied().map(kurbo::Point::from).collect();
        line.push(line[0]);
        line
    }
    fn outline(line: Vec<kurbo::Point>) -> Outline {
        let (mut x, mut y, mut right, mut bottom) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
        for p in &line {
            (x, y, right, bottom) = (x.min(p.x), y.min(p.y), right.max(p.x), bottom.max(p.y));
        }
        Outline {
            bounds: TargetBounds {
                x,
                y,
                width: right - x,
                height: bottom - y,
            },
            polylines: vec![line],
        }
    }
    /// The outline turned by `degrees` about its centre.
    fn turned(o: &Outline, degrees: f64) -> Outline {
        let b = o.bounds;
        let turn = rotation(
            Point {
                x: b.x + b.width / 2.,
                y: b.y + b.height / 2.,
            },
            degrees,
        );
        outline(o.polylines[0].iter().map(|&p| turn * p).collect())
    }
    fn circle(diameter: f64) -> Outline {
        let r = diameter / 2.;
        let points: Vec<_> = (0..64)
            .map(|i| {
                let a = std::f64::consts::TAU * f64::from(i) / 64.;
                (r + r * a.cos(), r + r * a.sin())
            })
            .collect();
        outline(polygon(&points))
    }
    /// Placed outlines moved to their packed positions.
    fn placed(parts: &[Vec<Outline>], packed: &[Option<Packed>]) -> Vec<Vec<kurbo::Point>> {
        packed
            .iter()
            .zip(parts)
            .filter_map(|(p, o)| {
                let p = (*p)?;
                let o = &o[p.orientation];
                let shift = kurbo::Vec2::new(p.x - o.bounds.x, p.y - o.bounds.y);
                Some(o.polylines[0].iter().map(|&q| q + shift).collect())
            })
            .collect()
    }
    fn segment_distance(a: (kurbo::Point, kurbo::Point), b: (kurbo::Point, kurbo::Point)) -> f64 {
        let to = |p: kurbo::Point, (s, e): (kurbo::Point, kurbo::Point)| {
            kurbo::ParamCurveNearest::nearest(&kurbo::Line::new(s, e), p, 1e-9)
                .distance_sq
                .sqrt()
        };
        let crosses = {
            let side = |p: kurbo::Point, (s, e): (kurbo::Point, kurbo::Point)| (e - s).cross(p - s);
            side(b.0, a) * side(b.1, a) < 0. && side(a.0, b) * side(a.1, b) < 0.
        };
        if crosses {
            return 0.;
        }
        to(a.0, b).min(to(a.1, b)).min(to(b.0, a)).min(to(b.1, a))
    }
    fn inside(p: kurbo::Point, line: &[kurbo::Point]) -> bool {
        line.windows(2).fold(false, |odd, w| {
            let (a, b) = (w[0], w[1]);
            let crosses =
                (a.y > p.y) != (b.y > p.y) && p.x < a.x + (p.y - a.y) / (b.y - a.y) * (b.x - a.x);
            odd != crosses
        })
    }
    /// Every pair of placed outlines is `spacing` apart and neither holds the
    /// other, and every outline keeps half the spacing inside the area.
    fn assert_apart(lines: &[Vec<kurbo::Point>], area: TargetBounds, spacing: f64) {
        for (i, a) in lines.iter().enumerate() {
            for p in a {
                assert!(p.x >= area.x + spacing / 2. - 1e-6 && p.y >= area.y + spacing / 2. - 1e-6);
                assert!(p.x <= area.x + area.width - spacing / 2. + 1e-6);
                assert!(p.y <= area.y + area.height - spacing / 2. + 1e-6);
            }
            for b in &lines[i + 1..] {
                assert!(!inside(a[0], b) && !inside(b[0], a), "{i} nested");
                for sa in a.windows(2) {
                    for sb in b.windows(2) {
                        let d = segment_distance((sa[0], sa[1]), (sb[0], sb[1]));
                        assert!(d >= spacing - 1e-6, "{i}: {d} < {spacing}");
                    }
                }
            }
        }
    }

    #[test]
    fn compact_interlocks_triangles_that_boxes_cannot_fit() {
        let triangle = outline(polygon(&[(0., 0.), (40., 0.), (0., 40.)]));
        let parts = vec![
            vec![triangle.clone(), turned(&triangle, 180.)],
            vec![triangle.clone(), turned(&triangle, 180.)],
        ];
        let target = area(50., 50.);
        let packed = pack_outlines(&parts, target, 1., NestDirection::Horizontal);
        assert!(packed.iter().all(Option::is_some), "{packed:?}");
        assert_ne!(
            packed[0].unwrap().orientation,
            packed[1].unwrap().orientation
        );
        assert_apart(&placed(&parts, &packed), target, 1.);
        // Their boxes don't fit side by side or stacked.
        let boxes = vec![turnable(40., 40.); 2];
        assert!(pack(&boxes, target, 1., NestDirection::Horizontal)[1].is_none());
    }

    #[test]
    fn compact_staggers_circles_into_more_rows_than_boxes() {
        let target = area(100., 95.);
        let parts = vec![vec![circle(10.)]; 100];
        for direction in [NestDirection::Horizontal, NestDirection::Vertical] {
            let target = if direction == NestDirection::Vertical {
                area(95., 100.)
            } else {
                target
            };
            let packed = pack_outlines(&parts, target, 0., direction);
            assert_eq!(packed, pack_outlines(&parts, target, 0., direction));
            let count = packed.iter().flatten().count();
            let boxes = pack(&vec![upright(10., 10.); 100], target, 0., direction);
            assert_eq!(boxes.iter().flatten().count(), 90);
            assert!(count > 90, "{direction:?}: {count}");
            assert_apart(&placed(&parts, &packed), target, 0.);
        }
    }

    #[test]
    fn compact_keeps_spacing_between_mixed_outlines() {
        let notch = outline(polygon(&[
            (0., 0.),
            (30., 0.),
            (30., 30.),
            (20., 30.),
            (20., 10.),
            (10., 10.),
            (10., 30.),
            (0., 30.),
        ]));
        let parts: Vec<Vec<Outline>> = (0..30)
            .map(|i| match i % 3 {
                0 => vec![notch.clone(), turned(&notch, 180.)],
                1 => vec![circle(6. + f64::from(i % 5))],
                _ => {
                    let t = outline(polygon(&[(0., 0.), (12., 3.), (2., 9.)]));
                    vec![
                        t.clone(),
                        turned(&t, 90.),
                        turned(&t, 180.),
                        turned(&t, 270.),
                    ]
                }
            })
            .collect();
        let target = area(90., 70.);
        let packed = pack_outlines(&parts, target, 1.5, NestDirection::Horizontal);
        assert!(packed.iter().flatten().count() > 15);
        assert_apart(&placed(&parts, &packed), target, 1.5);
        let huge = pack_outlines(&[vec![circle(80.)]], target, 1.5, NestDirection::Horizontal);
        assert_eq!(huge, [None]);
    }

    #[test]
    fn matrix_lines_parts_up_in_equal_cells_in_selection_order() {
        let lying = Orientation {
            degrees: 30.,
            width: 25.,
            height: 8.,
        };
        let parts = [
            upright(10., 5.),
            upright(20., 10.),
            vec![upright(10., 30.)[0], lying],
            upright(4., 4.),
            upright(4., 4.),
        ];
        // Cells 25 × 10 (the third part in its smaller box) with 2 mm between:
        // 3 across, 3 down, each part centred in its cell.
        let packed = matrix(&parts, area(90., 36.), 2., NestDirection::Horizontal);
        assert_eq!(at(packed[0]), (108.5, 103.5));
        assert_eq!(at(packed[1]), (130.5, 101.));
        let third = packed[2].unwrap();
        assert_eq!((third.orientation, third.x, third.y), (1, 155., 102.));
        assert_eq!(at(packed[3]), (111.5, 116.));
        assert_eq!(at(packed[4]), (138.5, 116.));
        let columns = matrix(&parts, area(90., 36.), 2., NestDirection::Vertical);
        assert_eq!(at(columns[1]), (103.5, 113.));
        assert_eq!(at(columns[3]), (138.5, 104.));
        // One row of two cells: the rest stay put.
        let few = matrix(&parts, area(56., 12.), 2., NestDirection::Horizontal);
        assert_eq!(few.iter().flatten().count(), 2);
        assert!(few[2].is_none());
    }

    #[test]
    fn matrix_turns_parts_that_only_fit_on_their_side() {
        let long = vec![
            upright(80., 20.)[0],
            Orientation {
                degrees: 90.,
                width: 20.,
                height: 80.,
            },
        ];
        let packed = matrix(&[long], area(30., 100.), 1., NestDirection::Horizontal);
        assert_eq!(packed[0].map(|p| p.orientation), Some(1));
    }

    #[test]
    fn compact_and_matrix_plans_place_turned_outlines() {
        let document = Document {
            shapes: serde_json::from_value(serde_json::json!([
                {"kind":"path","id":1,"points":[{"x":200,"y":200},{"x":240,"y":200},{"x":200,"y":240},{"x":200,"y":200}]},
                {"kind":"path","id":2,"points":[{"x":300,"y":200},{"x":340,"y":200},{"x":300,"y":240},{"x":300,"y":200}]}
            ]))
            .unwrap(),
            ..Document::default()
        };
        let targets = [
            SelectionTarget::Shape { id: 1 },
            SelectionTarget::Shape { id: 2 },
        ];
        let options = NestOptions {
            area: Some(area(50., 50.)),
            rotate: true,
            mode: NestMode::Compact,
            ..NestOptions::default()
        };
        let plan = nest_plan(&document, &targets, options).unwrap();
        assert!(plan.unplaced.is_empty(), "{plan:?}");
        assert!(plan.utilisation_percent <= 100.);
        let standard = NestOptions {
            mode: NestMode::Standard,
            ..options
        };
        assert_eq!(
            nest_plan(&document, &targets, standard)
                .unwrap()
                .unplaced
                .len(),
            1
        );
        let matrix = NestOptions {
            mode: NestMode::Matrix,
            area: Some(area(100., 50.)),
            ..options
        };
        let plan = nest_plan(&document, &targets, matrix).unwrap();
        let x: Vec<f64> = plan.placements.iter().map(|p| p.dx).collect();
        assert!(
            (x[0] + 99.5).abs() < 1e-6 && (x[1] + 158.5).abs() < 1e-6,
            "{x:?}"
        );
    }
}
