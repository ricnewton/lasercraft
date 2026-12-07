//! Regular Fill: oracle-qualified rectangles and bounded convex contour scans.
use crate::{
    material_context::{EngravingStyle, FillSettings, FillType, ScanMode},
    model::{Point, Shape},
    score::{PlanarTranslation, TranslationProvenance, quantize},
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum FillError {
    #[error(
        "fill_unsupported_geometry: requires valid native vector geometry; Fill requires closed boundaries"
    )]
    Geometry,
    #[error(
        "fill_unsupported_settings: qualified settings are power 1–100%, speed 1–400 mm/s, one pass, density 1–300, with Kerf offset and Defocus off"
    )]
    Settings,
    #[error(
        "fill_unsupported_context: requires supported planar accessories with head Air Assist off and an accepted Distance in 0–33 mm"
    )]
    Context,
    #[error("fill_resource_limit: intermediate grid or scan exceeds the resource limit")]
    Resource,
    #[error("fill_arithmetic_error: scan coordinates are not representable")]
    Arithmetic,
}
impl crate::ErrorCode for FillError {
    fn code(&self) -> &'static str {
        match self {
            Self::Geometry => "fill_unsupported_geometry",
            Self::Settings => "fill_unsupported_settings",
            Self::Context => "fill_unsupported_context",
            Self::Resource => "fill_resource_limit",
            Self::Arithmetic => "fill_arithmetic_error",
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FillPhase {
    Approach,
    Entry,
    Powered,
    Departure,
    RowChange,
    /// Uni-directional: back across the row at power 0 before the next row.
    Return,
    /// Offset Fill: laser-off move to the start of the next loop.
    Travel,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FillMove {
    pub destination_mm: Point,
    pub phase: FillPhase,
    pub row_index: u32,
    /// Ramp power for this powered run; `None` uses the Fill power.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub power_percent: Option<f64>,
}
impl FillMove {
    pub fn new(destination_mm: Point, phase: FillPhase, row_index: u32) -> Self {
        Self {
            destination_mm,
            phase,
            row_index,
            power_percent: None,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FillItem {
    pub source_id: u64,
    pub operation: crate::material_context::VectorOperation,
    pub settings: FillSettings,
    pub translation: PlanarTranslation,
    pub pixel_width: u32,
    pub pixel_height: u32,
    pub pitch_mm: f64,
    pub overscan_mm: f64,
    pub moves: Vec<FillMove>,
    pub processing_length_mm: f64,
}
/// The settings every Fill accepts: one pass with Kerf offset and Defocus off,
/// and a finite translation. Disabled modifiers retain their values but have
/// no effect on the scan.
pub fn check_settings(
    settings: &FillSettings,
    translation: PlanarTranslation,
) -> Result<(), FillError> {
    if settings.validate().is_err()
        || settings.passes != 1
        || settings.kerf_enabled
        || settings.defocus_enabled
    {
        return Err(FillError::Settings);
    }
    if !translation.x_offset_mm.is_finite()
        || !translation.y_offset_mm.is_finite()
        || (translation.provenance == TranslationProvenance::DocumentCoordinates
            && (translation.x_offset_mm != 0. || translation.y_offset_mm != 0.))
    {
        return Err(FillError::Context);
    }
    Ok(())
}

/// Seven independent native outputs qualify rectangle scans. Convex contours
/// use bounded geometric clipping; native raster antialias parity is not claimed.
/// Offset Fill is planned from the outline's loops, not scanned here.
pub fn compile_rectangle(
    shape: &Shape,
    settings: &FillSettings,
    translation: PlanarTranslation,
) -> Result<FillItem, FillError> {
    check_settings(settings, translation)?;
    if settings.fill_type != FillType::Regular {
        return Err(FillError::Settings);
    }
    if settings.engraving_style == EngravingStyle::Outline
        // Shaped corners may be concave: scan them as a general outline.
        || matches!(shape, Shape::Rectangle { corners, .. } if !corners.is_sharp())
        || settings.ramp_enabled
        // An angled or crosshatched scan rotates the outline: scan it as a general outline.
        || settings.scan_angle_degrees != 0.
        || settings.cross_angle
        || !matches!(
            shape,
            Shape::Rectangle { .. } | Shape::CurvePath { .. } | Shape::Ellipse { .. }
        )
    {
        return compile_general(shape, settings, translation);
    }
    if let Shape::CurvePath {
        geometry,
        transform,
        ..
    } = shape
        && matches!(
            convex_outline(geometry, *transform),
            Err(FillError::Geometry)
        )
    {
        return compile_general(shape, settings, translation);
    }
    let polygon = match shape {
        Shape::Rectangle { transform, .. } if transform.is_identity() => None,
        // A rotated rectangle scans as its convex world outline.
        Shape::Rectangle { .. } => {
            let corners = shape
                .world_rectangle_corners()
                .map_err(|_| FillError::Geometry)?;
            Some(corners[..4].to_vec())
        }
        Shape::CurvePath {
            geometry,
            transform,
            ..
        } => Some(convex_outline(geometry, *transform)?),
        Shape::Ellipse {
            radius_x,
            radius_y,
            transform,
            ..
        } => {
            let geometry = crate::curves::ellipse_geometry(*radius_x, *radius_y)
                .map_err(|_| FillError::Geometry)?;
            Some(convex_outline(&geometry, *transform)?)
        }
        _ => return Err(FillError::Geometry),
    };
    let id = shape.id();
    let (x, y, width, height) = shape.bounds();
    if [x, y, width, height].iter().any(|v| !v.is_finite()) || width <= 0. || height <= 0. {
        return Err(FillError::Geometry);
    }
    let pitch = 10. / f64::from(settings.density_lines_per_cm);
    let overscan = (settings.speed_mm_s.powi(2) / 2000. / 2.).max(10.);
    let one_way = settings.scan_mode == ScanMode::OneWay;
    // Source-derived SVG grid sizing: a remainder <= 0.1 rounds down.
    let dimension = |extent: f64| {
        let n = extent * f64::from(settings.density_lines_per_cm) / 10.;
        (if n.fract() > 0.1 { n.ceil() } else { n.floor() }).max(1.)
    };
    let w = dimension(width);
    let h = dimension(height);
    // Cap both intermediate pixel accounting and records before allocation.
    if !w.is_finite()
        || !h.is_finite()
        || w < 1.
        || h < 1.
        || w > 16384.
        || h > 16384.
        || w * h > 16_777_216.
        || h * if one_way { 5. } else { 4. } > 65_536.
        || polygon
            .as_ref()
            .is_some_and(|points| h * points.len() as f64 > 16_777_216.)
    {
        return Err(FillError::Resource);
    }
    let (w, h) = (w as u32, h as u32);
    let q = |v| quantize(v).map_err(|_| FillError::Arithmetic);
    // The installed parser rounds world origins before native translation.
    // Do not quantize the translated origin again before adding scan pitch.
    let origin = |v: f64| (v * 1000. + 0.5).floor() / 1000.;
    let left = origin(x) - translation.x_offset_mm;
    let base_y = origin(y) - translation.y_offset_mm;
    let right = left + f64::from(w) * pitch;
    if right <= left {
        return Err(FillError::Arithmetic);
    }
    let mut moves = Vec::with_capacity(h as usize * 5);
    for row in 0..h {
        let scan_y = if polygon.is_some() {
            y + (f64::from(row) + 0.5) * height / f64::from(h)
        } else {
            base_y + f64::from(row) * pitch + translation.y_offset_mm
        };
        let (left, right) = if let Some(points) = &polygon {
            let mut intersections = Vec::with_capacity(4);
            for i in 0..points.len() {
                let (a, b) = (points[i], points[(i + 1) % points.len()]);
                if (a.y <= scan_y && b.y > scan_y) || (b.y <= scan_y && a.y > scan_y) {
                    intersections.push(a.x + (scan_y - a.y) * (b.x - a.x) / (b.y - a.y));
                }
            }
            if intersections.len() != 2 {
                return Err(FillError::Geometry);
            }
            (
                intersections[0].min(intersections[1]) - translation.x_offset_mm,
                intersections[0].max(intersections[1]) - translation.x_offset_mm,
            )
        } else {
            (left, right)
        };
        let y = q(if polygon.is_some() {
            scan_y - translation.y_offset_mm
        } else {
            base_y + f64::from(row) * pitch
        })?;
        let forward = one_way || row % 2 == 0;
        let (start, end) = if forward {
            (left, right)
        } else {
            (right, left)
        };
        let approach = q(start + if forward { -overscan } else { overscan })?;
        let departure = q(end + if forward { overscan } else { -overscan })?;
        moves.push(FillMove::new(
            Point { x: approach, y },
            if row == 0 {
                FillPhase::Approach
            } else {
                FillPhase::RowChange
            },
            row,
        ));
        for (x, phase) in [
            (start, FillPhase::Entry),
            (end, FillPhase::Powered),
            (departure, FillPhase::Departure),
        ] {
            moves.push(FillMove::new(Point { x: q(x)?, y }, phase, row));
        }
        if one_way {
            moves.push(FillMove::new(
                Point { x: approach, y },
                FillPhase::Return,
                row,
            ));
        }
    }
    let processing_length_mm = moves
        .windows(2)
        .filter(|pair| pair[1].phase == FillPhase::Powered)
        .map(|pair| (pair[1].destination_mm.x - pair[0].destination_mm.x).abs())
        .sum::<f64>();
    if !processing_length_mm.is_finite() {
        return Err(FillError::Arithmetic);
    }
    Ok(FillItem {
        source_id: id,
        operation: crate::material_context::VectorOperation::Fill,
        settings: settings.clone(),
        translation,
        pixel_width: w,
        pixel_height: h,
        pitch_mm: pitch,
        overscan_mm: overscan,
        moves,
        processing_length_mm,
    })
}

/// Scan a bounded native fill or centred outline band. A new Entry precedes
/// every powered span, so holes and disconnected contours remain laser-off.
fn compile_general(
    shape: &Shape,
    settings: &FillSettings,
    translation: PlanarTranslation,
) -> Result<FillItem, FillError> {
    let region = crate::engraving_geometry::engraving_region(
        shape,
        settings.engraving_style,
        settings.outline_width_mm,
    )?;
    let contours = crate::engraving_geometry::region_contours(&region)?;
    let offset = (translation.x_offset_mm, translation.y_offset_mm);
    let scan = if settings.scan_angle_degrees == 0. && !settings.cross_angle {
        scan_rows(&contours, settings, offset)?
    } else {
        angled_scan(&contours, settings, offset)?
    };
    Ok(FillItem {
        source_id: shape.id(),
        operation: crate::material_context::VectorOperation::Fill,
        settings: settings.clone(),
        translation,
        pixel_width: scan.columns,
        pixel_height: scan.rows,
        pitch_mm: 10. / f64::from(settings.density_lines_per_cm),
        overscan_mm: (settings.speed_mm_s.powi(2) / 2000. / 2.).max(10.),
        moves: scan.moves,
        processing_length_mm: scan.processing_length_mm,
    })
}

struct RowScan {
    moves: Vec<FillMove>,
    processing_length_mm: f64,
    columns: u32,
    rows: u32,
}

/// Scan angle and crosshatch, as in LightBurn: rotate the region by the scan
/// angle (counter-clockwise as seen on the bed) about its centre, scan
/// horizontal rows there and rotate the moves back, so overscan, Ramp and
/// Uni-directional follow the scan direction. Crosshatch adds a second scan at
/// the angle + 90°. Bed bounds are checked on these rotated-back moves.
fn angled_scan(
    contours: &[Vec<Point>],
    settings: &FillSettings,
    (dx, dy): (f64, f64),
) -> Result<RowScan, FillError> {
    let (mut lo, mut hi) = (
        Point {
            x: f64::INFINITY,
            y: f64::INFINITY,
        },
        Point {
            x: f64::NEG_INFINITY,
            y: f64::NEG_INFINITY,
        },
    );
    for p in contours.iter().flatten() {
        (lo.x, lo.y) = (lo.x.min(p.x), lo.y.min(p.y));
        (hi.x, hi.y) = (hi.x.max(p.x), hi.y.max(p.y));
    }
    let pivot = Point {
        x: (lo.x + hi.x) / 2.,
        y: (lo.y + hi.y) / 2.,
    };
    // Rotate by `degrees` with Y pointing down the bed.
    let rotate = |p: Point, degrees: f64| {
        let (sin, cos) = degrees.to_radians().sin_cos();
        let (x, y) = (p.x - pivot.x, p.y - pivot.y);
        Point {
            x: pivot.x + x * cos + y * sin,
            y: pivot.y - x * sin + y * cos,
        }
    };
    let q = |value| quantize(value).map_err(|_| FillError::Arithmetic);
    let angle = settings.scan_angle_degrees;
    let angles: &[f64] = if settings.cross_angle {
        &[angle, angle + 90.]
    } else {
        &[angle]
    };
    let mut out = RowScan {
        moves: Vec::new(),
        processing_length_mm: 0.,
        columns: 0,
        rows: 0,
    };
    for &degrees in angles {
        let rotated: Vec<Vec<Point>> = contours
            .iter()
            .map(|c| c.iter().map(|&p| rotate(p, -degrees)).collect())
            .collect();
        let scan = scan_rows(&rotated, settings, (0., 0.))?;
        for m in scan.moves {
            let p = rotate(m.destination_mm, degrees);
            out.moves.push(FillMove {
                destination_mm: Point {
                    x: q(p.x - dx)?,
                    y: q(p.y - dy)?,
                },
                // The crosshatch pass joins the first one laser-off.
                phase: if m.phase == FillPhase::Approach && !out.moves.is_empty() {
                    FillPhase::RowChange
                } else {
                    m.phase
                },
                row_index: m
                    .row_index
                    .checked_add(out.rows)
                    .ok_or(FillError::Resource)?,
                ..m
            });
        }
        out.processing_length_mm += scan.processing_length_mm;
        out.columns = out.columns.max(scan.columns);
        out.rows = out.rows.checked_add(scan.rows).ok_or(FillError::Resource)?;
    }
    if out.moves.len() > 65_536 {
        return Err(FillError::Resource);
    }
    Ok(out)
}

/// Horizontal rows over the region's contours, offset by the translation.
fn scan_rows(
    contours: &[Vec<Point>],
    settings: &FillSettings,
    (dx, dy): (f64, f64),
) -> Result<RowScan, FillError> {
    let edges: Vec<(Point, Point)> = contours
        .iter()
        .flat_map(|contour| contour.windows(2).map(|e| (e[0], e[1])))
        .collect();
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    );
    for (a, b) in &edges {
        for p in [a, b] {
            min_x = min_x.min(p.x);
            min_y = min_y.min(p.y);
            max_x = max_x.max(p.x);
            max_y = max_y.max(p.y);
        }
    }
    let (width, height) = (max_x - min_x, max_y - min_y);
    if ![width, height].into_iter().all(f64::is_finite) || width <= 0. || height <= 0. {
        return Err(FillError::Geometry);
    }
    let pitch = 10. / f64::from(settings.density_lines_per_cm);
    let overscan = (settings.speed_mm_s.powi(2) / 2000. / 2.).max(10.);
    let columns = (width / pitch).ceil().max(1.);
    let rows = (height / pitch).ceil().max(1.);
    if !columns.is_finite()
        || !rows.is_finite()
        || columns > 16_384.
        || rows > 16_384.
        || columns * rows > 16_777_216.
        || rows * edges.len() as f64 > 16_777_216.
    {
        return Err(FillError::Resource);
    }
    let (columns, rows) = (columns as u32, rows as u32);
    let ramp = ramp_edges(contours, settings);
    let one_way = settings.scan_mode == ScanMode::OneWay;
    let mut moves = Vec::new();
    let mut processing_length_mm = 0.;
    let q = |value| quantize(value).map_err(|_| FillError::Arithmetic);
    for row in 0..rows {
        // Sample each row at its centre (a narrow region once at its
        // midline); rows run from the top of the box.
        let y = if height < pitch {
            (min_y + max_y) / 2.
        } else {
            min_y + (f64::from(row) + 0.5) * pitch
        };
        let row_y = min_y + f64::from(row) * pitch;
        let mut crossings = Vec::new();
        for (a, b) in &edges {
            if (a.y <= y && y < b.y) || (b.y <= y && y < a.y) {
                let x = a.x + (y - a.y) * (b.x - a.x) / (b.y - a.y);
                if !x.is_finite() {
                    return Err(FillError::Arithmetic);
                }
                crossings.push((x, if b.y > a.y { 1_i32 } else { -1_i32 }));
            }
        }
        crossings.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut spans: Vec<(f64, f64)> = Vec::new();
        let (mut winding, mut opened) = (0_i32, None);
        // Burn whole grid cells whose centre lies inside the span, on a grid
        // anchored at the box's left, as Studio does (flip-units-2026-12.md §1).
        let mut push_span = |left: f64, right: f64| {
            let first = ((left - min_x) / pitch - 0.5).ceil().max(0.);
            let end = ((right - min_x) / pitch - 0.5)
                .ceil()
                .min(f64::from(columns));
            if first >= end {
                return;
            }
            let (left, right) = (min_x + first * pitch, min_x + end * pitch);
            match spans.last_mut() {
                Some(last) if last.1 >= left => last.1 = right,
                _ => spans.push((left, right)),
            }
        };
        let mut i = 0;
        while i < crossings.len() {
            let x = crossings[i].0;
            let before = winding;
            while i < crossings.len() && crossings[i].0 == x {
                winding += crossings[i].1;
                i += 1;
            }
            if before == 0 && winding != 0 {
                opened = Some(x);
            } else if before != 0
                && winding == 0
                && let Some(left) = opened.take()
                && x > left
            {
                push_span(left, x);
            }
        }
        if winding != 0 {
            return Err(FillError::Geometry);
        }
        let forward = one_way || row % 2 == 0;
        if !forward {
            spans.reverse();
        }
        let scan_y = y;
        let y = q(row_y - dy)?;
        let mut approach = None;
        for (left, right) in spans {
            let (start, end) = if forward {
                (left, right)
            } else {
                (right, left)
            };
            let start = q(start - dx)?;
            let end = q(end - dx)?;
            if start == end {
                continue;
            }
            if approach.is_none() {
                let x = q(start + if forward { -overscan } else { overscan })?;
                approach = Some(x);
                moves.push(FillMove::new(
                    Point { x, y },
                    if moves.is_empty() {
                        FillPhase::Approach
                    } else {
                        FillPhase::RowChange
                    },
                    row,
                ));
            }
            moves.push(FillMove::new(Point { x: start, y }, FillPhase::Entry, row));
            let mut runs = match &ramp {
                Some(ramp) => ramp.runs(settings, (left, right), scan_y, min_x, pitch),
                None => vec![(left, right, None)],
            };
            if !forward {
                runs.reverse();
            }
            for (run_left, run_right, power) in runs {
                let x = q(if forward { run_right } else { run_left } - dx)?;
                if moves.last().is_some_and(|m| m.destination_mm.x == x) {
                    continue;
                }
                moves.push(FillMove {
                    power_percent: power,
                    ..FillMove::new(Point { x, y }, FillPhase::Powered, row)
                });
            }
            processing_length_mm += (end - start).abs();
            if moves.len() > 65_536 {
                return Err(FillError::Resource);
            }
        }
        if let Some(approach) = approach {
            let end = moves.last().ok_or(FillError::Arithmetic)?.destination_mm.x;
            moves.push(FillMove::new(
                Point {
                    x: q(end + if forward { overscan } else { -overscan })?,
                    y,
                },
                FillPhase::Departure,
                row,
            ));
            if one_way {
                moves.push(FillMove::new(
                    Point { x: approach, y },
                    FillPhase::Return,
                    row,
                ));
            }
        }
    }
    if moves.is_empty() {
        return Err(FillError::Geometry);
    }
    if moves.len() > 65_536 || !processing_length_mm.is_finite() {
        return Err(FillError::Resource);
    }
    Ok(RowScan {
        moves,
        processing_length_mm,
        columns,
        rows,
    })
}

// Convexity is checked against every edge, rejecting self-intersections as well
// as concavities. Bounded sampling and point count bound this quadratic check.
fn convex_outline(
    geometry: &crate::curves::CurveGeometry,
    transform: crate::curves::CurveTransform,
) -> Result<Vec<Point>, FillError> {
    if !geometry
        .segments
        .last()
        .is_some_and(|s| s.to() == geometry.start)
    {
        return Err(FillError::Geometry);
    }
    let sampled =
        crate::curves::processing_polyline(geometry, transform).map_err(|_| FillError::Geometry)?;
    let mut points = sampled.points_mm;
    points.dedup();
    if points.first() == points.last() {
        points.pop();
    }
    if points.len() > 2048 {
        return Err(FillError::Resource);
    }
    if points.len() < 3 {
        return Err(FillError::Geometry);
    }
    let mut orientation = 0.0_f64;
    for i in 0..points.len() {
        let a = points[i];
        let b = points[(i + 1) % points.len()];
        for c in &points {
            let cross = (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x);
            if !cross.is_finite() {
                return Err(FillError::Arithmetic);
            }
            if cross == 0.0 {
                continue;
            }
            if orientation != 0.0 && orientation != cross.signum() {
                return Err(FillError::Geometry);
            }
            orientation = cross.signum();
        }
    }
    if orientation == 0.0 {
        return Err(FillError::Geometry);
    }
    Ok(points)
}

/// Ramp: power rises from the ramp minimum at an edge to the Fill power
/// `ramp_length_mm` inside it. Hole edges always ramp; the outer edge only
/// with Ramp outer edge on.
struct Ramp {
    grid: crate::engraving_geometry::EdgeGrid,
    length: f64,
}
fn ramp_edges(contours: &[Vec<Point>], settings: &FillSettings) -> Option<Ramp> {
    use i_overlay::core::fill_rule::FillRule;
    use i_overlay::float::simplify::SimplifyShape;
    if !settings.ramp_enabled {
        return None;
    }
    // The region as the scan fills it (nonzero winding): each shape's first
    // contour is an outer edge and the rest are holes, so a contour nested in
    // a same-direction one, filled on both sides, is no edge at all.
    let region = contours
        .iter()
        .map(|c| c.iter().map(|p| [p.x, p.y]).collect::<Vec<_>>())
        .collect::<Vec<_>>()
        .simplify_shape(FillRule::NonZero);
    let edges: Vec<(Point, Point)> = region
        .iter()
        .flat_map(|shape| {
            let skip = usize::from(!settings.ramp_outer_edge);
            shape.iter().skip(skip)
        })
        .flat_map(|contour| {
            let point = |[x, y]: [f64; 2]| Point { x, y };
            (0..contour.len())
                .map(move |i| (point(contour[i]), point(contour[(i + 1) % contour.len()])))
        })
        .collect();
    if edges.is_empty() {
        return None;
    }
    let length = settings.ramp_length_mm;
    let perimeter: f64 = edges
        .iter()
        .map(|(a, b)| (b.x - a.x).hypot(b.y - a.y))
        .sum();
    let cell = length.max(perimeter / edges.len() as f64);
    Some(Ramp {
        grid: crate::engraving_geometry::EdgeGrid::new(edges, cell),
        length,
    })
}
impl Ramp {
    /// The pixel runs of one span, left to right: (left, right, ramp power).
    /// Neighbouring pixels at the same power merge into one run.
    fn runs(
        &self,
        settings: &FillSettings,
        (left, right): (f64, f64),
        y: f64,
        origin_x: f64,
        pitch: f64,
    ) -> Vec<(f64, f64, Option<f64>)> {
        let (min, max) = (settings.ramp_min_power_percent, settings.power_percent);
        let mut runs: Vec<(f64, f64, Option<f64>)> = Vec::new();
        let mut column = ((left - origin_x) / pitch).floor();
        let mut at = left;
        while at < right {
            let edge = (origin_x + (column + 1.) * pitch).min(right);
            if edge > at {
                let centre = Point {
                    x: origin_x + (column + 0.5) * pitch,
                    y,
                };
                let d = self.grid.distance_within(centre, self.length);
                let power = (d < self.length)
                    .then(|| ((min + (max - min) * d / self.length) * 10.).round() / 10.);
                match runs.last_mut() {
                    Some(last) if last.2 == power => last.1 = edge,
                    _ => runs.push((at, edge, power)),
                }
                at = edge;
            }
            column += 1.;
        }
        runs
    }
}
