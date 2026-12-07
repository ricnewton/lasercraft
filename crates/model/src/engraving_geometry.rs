//! Bounded world-space vector boundaries shared by engraving and presentation.
use crate::{
    curves::{self, CurveTransform},
    material_context::EngravingStyle,
    model::{Point, Shape},
    vector_fill::FillError,
};
use kurbo::{BezPath, PathEl, Stroke, StrokeOpts};

const MAX_BOUNDARY_POINTS: usize = 65_537;
const MAX_REGION_ELEMENTS: usize = 262_144;

/// `path` is in document millimetres. Open paths remain open for round caps.
pub struct EngravingGeometry {
    pub path: BezPath,
    pub fill_eligible: bool,
}

fn append_contour(path: &mut BezPath, points: &[Point], closed: bool) -> Result<(), FillError> {
    if points.len() < 2 {
        return Err(FillError::Geometry);
    }
    if points.len() > MAX_BOUNDARY_POINTS
        || path.elements().len().saturating_add(points.len()) > MAX_BOUNDARY_POINTS
    {
        return Err(FillError::Resource);
    }
    if points.iter().any(|p| {
        !p.x.is_finite() || !p.y.is_finite() || p.x.abs() > 1_000_000. || p.y.abs() > 1_000_000.
    }) {
        return Err(FillError::Geometry);
    }
    path.move_to((points[0].x, points[0].y));
    for point in points.iter().skip(1) {
        path.line_to((point.x, point.y));
    }
    if closed {
        path.close_path();
    }
    if path.elements().len() > MAX_BOUNDARY_POINTS {
        return Err(FillError::Resource);
    }
    Ok(())
}

fn curve_points(
    geometry: &curves::CurveGeometry,
    transform: CurveTransform,
) -> Result<Vec<Point>, FillError> {
    curves::processing_polyline(geometry, transform)
        .map(|sample| sample.points_mm)
        .map_err(|error| match error {
            curves::CurveError::ResourceLimit => FillError::Resource,
            _ => FillError::Geometry,
        })
}

/// Recover native boundaries without rasterizing the object. Text includes all
/// glyph contours, including counters such as the opening in an `O`.
pub fn shape_geometry(shape: &Shape) -> Result<EngravingGeometry, FillError> {
    let mut path = BezPath::new();
    let closed = match shape {
        Shape::Bitmap { .. } => return Err(FillError::Geometry),
        Shape::Rectangle { corners, .. } if corners.is_sharp() => {
            append_contour(
                &mut path,
                &shape
                    .world_rectangle_corners()
                    .map_err(|_| FillError::Geometry)?,
                true,
            )?;
            true
        }
        Shape::Ellipse { .. } | Shape::Rectangle { .. } => {
            let (geometry, transform) = shape
                .curve_outline()
                .expect("curve outline")
                .map_err(|_| FillError::Geometry)?;
            append_contour(&mut path, &curve_points(&geometry, transform)?, true)?;
            true
        }
        Shape::Line { .. } => {
            append_contour(
                &mut path,
                &shape
                    .world_line_endpoints()
                    .map_err(|_| FillError::Geometry)?,
                false,
            )?;
            false
        }
        Shape::Path { .. } => {
            let points = shape.world_path_points().map_err(|_| FillError::Geometry)?;
            let closed = points.first() == points.last();
            append_contour(&mut path, &points, closed)?;
            closed
        }
        Shape::CurvePath {
            geometry,
            transform,
            ..
        } => {
            let closed = geometry
                .segments
                .last()
                .is_some_and(|segment| segment.to() == geometry.start);
            append_contour(&mut path, &curve_points(geometry, *transform)?, closed)?;
            closed
        }
        Shape::RegularPolygon {
            nominal_width,
            nominal_height,
            count,
            transform,
            ..
        } => {
            let points = crate::primitives::world_vertices(
                *nominal_width,
                *nominal_height,
                *count,
                None,
                *transform,
            )
            .map_err(|_| FillError::Geometry)?;
            append_contour(&mut path, &points, true)?;
            true
        }
        Shape::Star {
            nominal_width,
            nominal_height,
            count,
            inner_scale,
            transform,
            ..
        } => {
            let points = crate::primitives::world_vertices(
                *nominal_width,
                *nominal_height,
                *count,
                Some(*inner_scale),
                *transform,
            )
            .map_err(|_| FillError::Geometry)?;
            append_contour(&mut path, &points, true)?;
            true
        }
        Shape::Text { .. } | Shape::Outline { .. } | Shape::Code { .. } => {
            if let Shape::Text {
                spec,
                layout,
                transform,
                ..
            } = shape
            {
                layout
                    .validate(spec, *transform)
                    .map_err(|_| FillError::Geometry)?;
            }
            let (outline, transform) = shape.compound().ok_or(FillError::Geometry)?;
            let contours =
                crate::compound::processing_polylines(outline, transform).map_err(|error| {
                    match error {
                        curves::CurveError::ResourceLimit => FillError::Resource,
                        _ => FillError::Geometry,
                    }
                })?;
            for (contour, source) in contours.iter().zip(&outline.contours) {
                append_contour(&mut path, &contour.points_mm, source.closed)?;
            }
            outline.is_closed()
        }
    };
    if path.elements().len() > MAX_BOUNDARY_POINTS {
        return Err(FillError::Resource);
    }
    Ok(EngravingGeometry {
        path,
        fill_eligible: closed,
    })
}

/// Fill uses the closed source boundary; Outline expands a centred round band.
pub fn engraving_region(
    shape: &Shape,
    style: EngravingStyle,
    outline_width_mm: f64,
) -> Result<BezPath, FillError> {
    let geometry = shape_geometry(shape)?;
    match style {
        EngravingStyle::Fill if geometry.fill_eligible => Ok(geometry.path),
        EngravingStyle::Fill => Err(FillError::Geometry),
        EngravingStyle::Outline => {
            if !outline_width_mm.is_finite() || !(0.01..=20.).contains(&outline_width_mm) {
                return Err(FillError::Settings);
            }
            let region = kurbo::stroke(
                geometry.path.elements().iter().copied(),
                &Stroke::new(outline_width_mm),
                &StrokeOpts::default(),
                0.01,
            );
            if region.elements().is_empty() || region.elements().len() > MAX_REGION_ELEMENTS {
                return Err(FillError::Resource);
            }
            Ok(region)
        }
    }
}

/// Flatten a bounded region into its contours. A closed contour repeats its
/// first point at the end.
pub fn region_contours(path: &BezPath) -> Result<Vec<Vec<Point>>, FillError> {
    let mut contours: Vec<Vec<Point>> = Vec::new();
    let mut count = 0usize;
    let mut invalid = false;
    kurbo::flatten(path.elements().iter().copied(), 0.01, |el| {
        count += 1;
        if count > MAX_REGION_ELEMENTS {
            invalid = true;
            return;
        }
        match el {
            PathEl::MoveTo(p) => contours.push(vec![Point { x: p.x, y: p.y }]),
            PathEl::LineTo(p) => match contours.last_mut() {
                Some(contour) if contour.last() != Some(&Point { x: p.x, y: p.y }) => {
                    contour.push(Point { x: p.x, y: p.y });
                }
                Some(_) => {}
                None => invalid = true,
            },
            PathEl::ClosePath => match contours.last_mut() {
                Some(contour) if contour.last() != contour.first() => {
                    contour.push(contour[0]);
                }
                Some(_) => {}
                None => invalid = true,
            },
            _ => invalid = true,
        }
    });
    contours.retain(|contour| contour.len() > 1);
    if invalid
        || contours.is_empty()
        || contours
            .iter()
            .flatten()
            .any(|p| !p.x.is_finite() || !p.y.is_finite())
    {
        return Err(FillError::Resource);
    }
    Ok(contours)
}

/// Distance from `p` to the segment `a`–`b`.
pub fn segment_distance(p: Point, a: Point, b: Point) -> f64 {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let length_squared = dx * dx + dy * dy;
    let t = if length_squared == 0.0 {
        0.0
    } else {
        (((p.x - a.x) * dx + (p.y - a.y) * dy) / length_squared).clamp(0.0, 1.0)
    };
    (p.x - a.x - t * dx).hypot(p.y - a.y - t * dy)
}

/// Edges bucketed in square cells, so a short-range distance query only meets
/// the edges near the point. Cells no smaller than the mean edge keep the
/// bucketing linear in the number of edges.
pub struct EdgeGrid {
    edges: Vec<(Point, Point)>,
    cell: f64,
    cells: std::collections::HashMap<(i64, i64), Vec<usize>>,
}
impl EdgeGrid {
    pub fn new(edges: Vec<(Point, Point)>, cell: f64) -> Self {
        let mut grid = Self {
            edges,
            cell,
            cells: Default::default(),
        };
        for (i, &(a, b)) in grid.edges.iter().enumerate() {
            // Pieces of at most one cell touch at most 2 x 2 cells each.
            let pieces = ((b.x - a.x).hypot(b.y - a.y) / cell).ceil().max(1.0) as usize;
            for k in 0..pieces {
                let along = |t: f64| Point {
                    x: a.x + (b.x - a.x) * t,
                    y: a.y + (b.y - a.y) * t,
                };
                let (p, q) = (
                    along(k as f64 / pieces as f64),
                    along((k + 1) as f64 / pieces as f64),
                );
                let (low, high) = (
                    grid.key(p.x.min(q.x), p.y.min(q.y)),
                    grid.key(p.x.max(q.x), p.y.max(q.y)),
                );
                for cx in low.0..=high.0 {
                    for cy in low.1..=high.1 {
                        let bucket = grid.cells.entry((cx, cy)).or_default();
                        if bucket.last() != Some(&i) {
                            bucket.push(i);
                        }
                    }
                }
            }
        }
        grid
    }
    fn key(&self, x: f64, y: f64) -> (i64, i64) {
        (
            (x / self.cell).floor() as i64,
            (y / self.cell).floor() as i64,
        )
    }
    /// Distance from `p` to the nearest edge, capped at `reach`.
    pub fn distance_within(&self, p: Point, reach: f64) -> f64 {
        let (low, high) = (
            self.key(p.x - reach, p.y - reach),
            self.key(p.x + reach, p.y + reach),
        );
        let mut nearest = reach;
        for cx in low.0..=high.0 {
            for cy in low.1..=high.1 {
                for &i in self.cells.get(&(cx, cy)).into_iter().flatten() {
                    let (a, b) = self.edges[i];
                    nearest = nearest.min(segment_distance(p, a, b));
                }
            }
        }
        nearest
    }
}

/// Even-odd point-in-polygon test for a closed contour.
pub fn contains_point(polygon: &[Point], p: Point) -> bool {
    let mut inside = false;
    for edge in polygon.windows(2) {
        let (a, b) = (edge[0], edge[1]);
        if (a.y > p.y) != (b.y > p.y) && p.x < a.x + (p.y - a.y) * (b.x - a.x) / (b.y - a.y) {
            inside = !inside;
        }
    }
    inside
}

/// `[min_x, min_y, max_x, max_y]` of `points`.
pub fn point_bounds(points: &[Point]) -> [f64; 4] {
    points.iter().fold(
        [
            f64::INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NEG_INFINITY,
        ],
        |b, p| [b[0].min(p.x), b[1].min(p.y), b[2].max(p.x), b[3].max(p.y)],
    )
}
