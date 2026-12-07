//! Dedicated Flip pivots: sample LOCAL source commands, bound them, then project
//! the four local-box corners. This intentionally does not change editor bounds.
//!
//! Q/C/endpoint-Arc sampling and ordinary primitive/bitmap class mappings follow
//! the pinned 17 October source witnesses. Text uses its exact glyph ink box
//! (Studio VM, flip-units-2026-12.md §1); no advance/em/layout rectangle is used.
//! Admitted near-full CurvePath Arcs use the model canonical two-command
//! SVG endpoint route. Exact full retained Arc sweeps are refused by validation. This is not original-project token correspondence or the
//! direct 200-point embedEllipse route; native Ellipse uses its exact radius box.
use crate::{
    composition,
    composition::{CompositionError, SelectionTarget, TargetBounds},
    curves::{CurveSegment, CurveTransform, MAX_DOCUMENT_LAYOUT_POINTS, MAX_LAYOUT_POINTS},
    model::{Document, Point, Shape},
};
use std::f64::consts::TAU;

fn invalid(message: impl Into<String>) -> CompositionError {
    CompositionError::validation(message)
}
fn finite(point: Point) -> Result<Point, CompositionError> {
    if point.x.is_finite() && point.y.is_finite() {
        Ok(point)
    } else {
        Err(invalid("Flip local bounds arithmetic is not finite"))
    }
}
#[derive(Clone, Copy)]
struct Bounds {
    left: f64,
    top: f64,
    right: f64,
    bottom: f64,
}
impl Bounds {
    fn point(point: Point) -> Result<Self, CompositionError> {
        let point = finite(point)?;
        Ok(Self {
            left: point.x,
            top: point.y,
            right: point.x,
            bottom: point.y,
        })
    }
    fn add(&mut self, point: Point) -> Result<(), CompositionError> {
        let point = finite(point)?;
        self.left = self.left.min(point.x);
        self.top = self.top.min(point.y);
        self.right = self.right.max(point.x);
        self.bottom = self.bottom.max(point.y);
        Ok(())
    }
    fn union(&mut self, other: Self) {
        self.left = self.left.min(other.left);
        self.top = self.top.min(other.top);
        self.right = self.right.max(other.right);
        self.bottom = self.bottom.max(other.bottom);
    }
    fn from_points(points: impl IntoIterator<Item = Point>) -> Result<Self, CompositionError> {
        let mut points = points.into_iter();
        let mut bounds = Self::point(
            points
                .next()
                .ok_or_else(|| invalid("Flip local geometry is empty"))?,
        )?;
        for point in points {
            bounds.add(point)?;
        }
        Ok(bounds)
    }
    fn checked(self) -> Result<Self, CompositionError> {
        if [
            self.left,
            self.top,
            self.right,
            self.bottom,
            self.right - self.left,
            self.bottom - self.top,
        ]
        .into_iter()
        .all(f64::is_finite)
            && self.right >= self.left
            && self.bottom >= self.top
        {
            Ok(self)
        } else {
            Err(invalid("Flip local box extent is not representable"))
        }
    }
    fn padded(self) -> Result<Self, CompositionError> {
        let mut b = self.checked()?;
        let width = b.right - b.left;
        let height = b.bottom - b.top;
        if width != 0. || height != 0. {
            if width == 0. {
                b.right = b.left + 0.001;
                if b.right <= b.left {
                    return Err(invalid("Flip local padding collapsed"));
                }
            }
            if height == 0. {
                b.bottom = b.top + 0.001;
                if b.bottom <= b.top {
                    return Err(invalid("Flip local padding collapsed"));
                }
            }
        }
        b.checked()
    }
    fn projected(self, transform: CurveTransform) -> Result<Self, CompositionError> {
        Self::from_points(
            [
                Point {
                    x: self.left,
                    y: self.top,
                },
                Point {
                    x: self.right,
                    y: self.top,
                },
                Point {
                    x: self.right,
                    y: self.bottom,
                },
                Point {
                    x: self.left,
                    y: self.bottom,
                },
            ]
            .into_iter()
            .map(|p| transform.apply(p).map_err(|e| invalid(e.to_string())))
            .collect::<Result<Vec<_>, _>>()?,
        )?
        .checked()
    }
    fn target(self) -> Result<TargetBounds, CompositionError> {
        let b = self.checked()?;
        Ok(TargetBounds {
            x: b.left,
            y: b.top,
            width: b.right - b.left,
            height: b.bottom - b.top,
        })
    }
}
#[derive(Default)]
struct Budget {
    points: usize,
}
struct Sampler<'a> {
    bounds: Bounds,
    local_points: usize,
    budget: &'a mut Budget,
}
impl<'a> Sampler<'a> {
    fn new(start: Point, budget: &'a mut Budget) -> Result<Self, CompositionError> {
        let mut sampler = Self {
            bounds: Bounds::point(start)?,
            local_points: 0,
            budget,
        };
        sampler.push(start)?;
        Ok(sampler)
    }
    fn push(&mut self, p: Point) -> Result<(), CompositionError> {
        if self.local_points >= MAX_LAYOUT_POINTS
            || self.budget.points >= MAX_DOCUMENT_LAYOUT_POINTS
        {
            return Err(invalid("Flip source sampling point limit reached"));
        }
        self.bounds.add(p)?;
        self.local_points += 1;
        self.budget.points += 1;
        Ok(())
    }
}
// Source adaptive count: NaN/zero length returns20 BEFORE the initialized min50.
fn segment_count(length: f64) -> usize {
    if length == 0. || length.is_nan() {
        20
    } else {
        (length / 10.).ceil().clamp(50., 2048.) as usize
    }
}
fn cubic_at(a: Point, b: Point, c: Point, d: Point, t: f64) -> Point {
    let u = 1. - t;
    let u2 = u * u;
    let t2 = t * t;
    Point {
        x: u2 * u * a.x + 3. * u2 * t * b.x + 3. * u * t2 * c.x + t2 * t * d.x,
        y: u2 * u * a.y + 3. * u2 * t * b.y + 3. * u * t2 * c.y + t2 * t * d.y,
    }
}
fn cubic_length(a: Point, b: Point, c: Point, d: Point) -> f64 {
    let mut previous = a;
    let mut length = 0.;
    for i in 1..=10 {
        let p = cubic_at(a, b, c, d, f64::from(i) / 10.);
        let dx = p.x - previous.x;
        let dy = p.y - previous.y;
        length += (dx * dx + dy * dy).sqrt();
        previous = p;
    }
    length
}
fn quadratic_length(a: Point, b: Point, c: Point) -> f64 {
    // Analytic speed integral, retaining the characterized singular NaN behavior.
    // Stabilizing linear/coincident cases would change the source count20 rule.
    let ax = a.x - 2. * b.x + c.x;
    let ay = a.y - 2. * b.y + c.y;
    let bx = 2. * b.x - 2. * a.x;
    let by = 2. * b.y - 2. * a.y;
    let alpha = 4. * (ax * ax + ay * ay);
    let beta = 4. * (ax * bx + ay * by);
    let gamma = bx * bx + by * by;
    let end = 2. * (alpha + beta + gamma).sqrt();
    let root = alpha.sqrt();
    let denominator = 2. * alpha * root;
    let start = 2. * gamma.sqrt();
    let ratio = beta / root;
    (denominator * end
        + root * beta * (end - start)
        + (4. * gamma * alpha - beta * beta) * ((2. * root + ratio + end) / (ratio + start)).ln())
        / (4. * denominator)
}
struct EllipticalInterval {
    center: Point,
    rx: f64,
    ry: f64,
    start: f64,
    end: f64,
    rotation: f64,
    anticlockwise: bool,
}
fn sample_interval(
    sampler: &mut Sampler<'_>,
    arc: EllipticalInterval,
) -> Result<(), CompositionError> {
    let EllipticalInterval {
        center,
        rx,
        ry,
        start,
        end,
        rotation,
        anticlockwise,
    } = arc;
    let interval = end - start;
    if ![center.x, center.y, rx, ry, start, end, rotation, interval]
        .into_iter()
        .all(f64::is_finite)
        || rx <= 0.
        || ry <= 0.
        || interval.abs() > TAU + 1e-7
    {
        return Err(invalid("Flip elliptical interval is unsupported"));
    }
    // Original midpoint length policy uses a fixed .05 final step, and starts
    // at start+.025 even for a negative interval. Do not shorten or repair it.
    let mut angle = start + 0.025;
    let mut traveled = 0.;
    let mut length = 0.;
    let rx2 = rx * rx;
    let difference = ry * ry - rx2;
    while traveled < interval.abs() {
        let cosine = angle.cos();
        length += 0.05 * (rx2 + difference * cosine * cosine).sqrt();
        angle += interval.signum() * 0.05;
        traveled += 0.05;
    }
    if !length.is_finite() {
        return Err(invalid("Flip elliptical length is not finite"));
    }
    let count = segment_count(length) * 4;
    let step = if anticlockwise { -1. } else { 1. } * interval.abs() / (count - 1) as f64;
    let (sin, cos) = rotation.sin_cos();
    for index in 1..count {
        let theta = start + index as f64 * step;
        let x = rx * theta.cos();
        let y = ry * theta.sin();
        sampler.push(Point {
            x: center.x + x * cos - y * sin,
            y: center.y + x * sin + y * cos,
        })?;
    }
    Ok(())
}
fn sample_endpoint_arc(
    sampler: &mut Sampler<'_>,
    from: Point,
    command: crate::curves::WorldArcCommand,
) -> Result<(), CompositionError> {
    let to = command.to;
    let mut rx = command.rx;
    let mut ry = command.ry;
    if rx == 0. || ry == 0. {
        return sampler.push(to);
    }
    let rotation = command.rotation_degrees.to_radians();
    let (sin, cos) = rotation.sin_cos();
    let midpoint = Point {
        x: (from.x + to.x) / 2.,
        y: (from.y + to.y) / 2.,
    };
    let dx = from.x - midpoint.x;
    let dy = from.y - midpoint.y;
    let x = dx * cos + dy * sin;
    let y = -dx * sin + dy * cos;
    let normalized = (x / rx).powi(2) + (y / ry).powi(2);
    if normalized > 1. {
        let scale = normalized.sqrt();
        rx *= scale;
        ry *= scale;
    }
    let rx2 = rx * rx;
    let ry2 = ry * ry;
    let denominator = rx2 * y * y + ry2 * x * x;
    if !denominator.is_finite() || denominator == 0. {
        return Err(invalid("Flip endpoint Arc center is not representable"));
    }
    let anticlockwise = !command.sweep;
    let sign = if anticlockwise == command.large_arc {
        1.
    } else {
        -1.
    };
    let factor = sign * ((rx2 * ry2 - rx2 * y * y - ry2 * x * x).abs() / denominator).sqrt();
    let local_center = Point {
        x: factor * rx * y / ry,
        y: -factor * ry * x / rx,
    };
    let center = finite(Point {
        x: midpoint.x + local_center.x * cos - local_center.y * sin,
        y: midpoint.y + local_center.x * sin + local_center.y * cos,
    })?;
    let start_unit = Point {
        x: (x - local_center.x) / rx,
        y: (y - local_center.y) / ry,
    };
    let end_unit = Point {
        x: (-x - local_center.x) / rx,
        y: (-y - local_center.y) / ry,
    };
    let direction_angle = |p: Point| {
        let sign = if p.y >= 0. { 1. } else { -1. };
        sign * (p.x / (p.x * p.x + p.y * p.y).sqrt()).acos()
    };
    let start = direction_angle(start_unit);
    let mut end = direction_angle(end_unit);
    if end > start && anticlockwise {
        end -= TAU;
    } else if start > end && !anticlockwise {
        end += TAU;
    }
    sample_interval(
        sampler,
        EllipticalInterval {
            center,
            rx,
            ry,
            start,
            end,
            rotation,
            anticlockwise,
        },
    )
}
fn sample_contour(
    start: Point,
    segments: &[CurveSegment],
    budget: &mut Budget,
) -> Result<Bounds, CompositionError> {
    let mut sampler = Sampler::new(start, budget)?;
    let mut from = start;
    for segment in segments {
        match segment {
            CurveSegment::Line { to } => sampler.push(*to)?,
            CurveSegment::Quadratic { control, to } => {
                let count = segment_count(quadratic_length(from, *control, *to));
                for i in 1..=count {
                    let t = i as f64 / count as f64;
                    let first = Point {
                        x: from.x + (control.x - from.x) * t,
                        y: from.y + (control.y - from.y) * t,
                    };
                    let second = Point {
                        x: control.x + (to.x - control.x) * t,
                        y: control.y + (to.y - control.y) * t,
                    };
                    sampler.push(Point {
                        x: first.x + (second.x - first.x) * t,
                        y: first.y + (second.y - first.y) * t,
                    })?;
                }
            }
            CurveSegment::Cubic {
                control1,
                control2,
                to,
            } => {
                let count = segment_count(cubic_length(from, *control1, *control2, *to));
                for i in 1..=count {
                    sampler.push(cubic_at(
                        from,
                        *control1,
                        *control2,
                        *to,
                        i as f64 / count as f64,
                    ))?;
                }
            }
            CurveSegment::Arc { .. } => {
                let mut current = from;
                for command in segment
                    .world_arc_commands(from, CurveTransform::default())
                    .map_err(|e| invalid(e.to_string()))?
                {
                    sample_endpoint_arc(&mut sampler, current, command)?;
                    current = command.to;
                }
            }
        }
        from = segment.to();
    }
    sampler.bounds.checked()
}
fn local_box(
    shape: &Shape,
    budget: &mut Budget,
) -> Result<(Bounds, CurveTransform), CompositionError> {
    let (bounds, transform) = match shape {
        Shape::Rectangle {
            x,
            y,
            width,
            height,
            transform,
            ..
        } => (
            Bounds {
                left: *x,
                top: *y,
                right: x + width,
                bottom: y + height,
            },
            *transform,
        ),
        Shape::Line {
            start,
            end_point,
            transform,
            ..
        } => (
            Bounds::from_points([
                *start,
                Point {
                    x: start.x + end_point.x,
                    y: start.y + end_point.y,
                },
            ])?
            .padded()?,
            *transform,
        ),
        Shape::Path {
            points, transform, ..
        } => (
            Bounds::from_points(points.iter().copied())?.padded()?,
            *transform,
        ),
        Shape::CurvePath {
            geometry,
            transform,
            ..
        } => (
            sample_contour(geometry.start, &geometry.segments, budget)?.padded()?,
            *transform,
        ),
        Shape::Ellipse {
            radius_x,
            radius_y,
            transform,
            ..
        } => (
            Bounds {
                left: -radius_x,
                top: -radius_y,
                right: *radius_x,
                bottom: *radius_y,
            },
            *transform,
        ),
        Shape::RegularPolygon {
            nominal_width,
            nominal_height,
            count,
            transform,
            ..
        } => (
            Bounds::from_points(
                crate::primitives::polygon_vertices(*nominal_width, *nominal_height, *count)
                    .map_err(|e| invalid(e.to_string()))?,
            )?,
            *transform,
        ),
        Shape::Star {
            nominal_width,
            nominal_height,
            count,
            inner_scale,
            transform,
            ..
        } => (
            Bounds::from_points(
                crate::primitives::star_vertices(
                    *nominal_width,
                    *nominal_height,
                    *count,
                    *inner_scale,
                )
                .map_err(|e| invalid(e.to_string()))?,
            )?,
            *transform,
        ),
        Shape::Bitmap {
            asset, transform, ..
        } => (
            Bounds {
                left: 0.,
                top: 0.,
                right: f64::from(asset.info.pixel_width),
                bottom: f64::from(asset.info.pixel_height),
            },
            *transform,
        ),
        // Studio boxes and pivots Text on its exact glyph ink box, so a flip
        // leaves the box where it was.
        Shape::Text {
            layout, transform, ..
        } => {
            let ink = layout.ink_bounds;
            (
                Bounds {
                    left: ink.x,
                    top: ink.y,
                    right: ink.x + ink.width,
                    bottom: ink.y + ink.height,
                }
                .padded()?,
                *transform,
            )
        }
        Shape::Outline { .. } | Shape::Code { .. } => {
            let (outline, transform) = shape
                .compound()
                .ok_or_else(|| invalid("Flip outline geometry is missing"))?;
            let mut result: Option<Bounds> = None;
            for contour in &outline.contours {
                let bounds = sample_contour(contour.start, &contour.segments, budget)?;
                if let Some(result) = &mut result {
                    result.union(bounds);
                } else {
                    result = Some(bounds);
                }
            }
            (
                result
                    .ok_or_else(|| invalid("Flip outline geometry is empty"))?
                    .padded()?,
                transform,
            )
        }
    };
    Ok((bounds.checked()?, transform))
}
/// Unique selected leaf local boxes, projected through their retained transforms.
/// Invalid documents, targets, arithmetic and source-sampling resource excesses
/// refuse the request; no editor state or geometry is changed.
pub fn selection_bounds(
    document: &Document,
    targets: &[SelectionTarget],
) -> Result<TargetBounds, CompositionError> {
    // Shared validation is admission only; its independent layout/tight bounds
    // never supply the Flip pivot calculated below.
    document.validate()?;
    let ids = composition::resolve_targets(document, targets)?;
    if ids.is_empty() {
        return Err(invalid("Select artwork to Flip"));
    }
    let mut budget = Budget::default();
    let mut union: Option<Bounds> = None;
    for id in ids {
        let shape = document
            .shapes
            .iter()
            .find(|s| s.id() == id)
            .ok_or_else(|| invalid("Flip target disappeared"))?;
        let (local, transform) = local_box(shape, &mut budget)?;
        let bounds = local.projected(transform)?;
        if let Some(union) = &mut union {
            union.union(bounds);
        } else {
            union = Some(bounds);
        }
    }
    union
        .ok_or_else(|| invalid("Select artwork to Flip"))?
        .target()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Controller,
        curves::{CurveGeometry, WorldArcCommand},
        flip::{FlipAxis, reflected_document},
        model::{GroupMember, ShapeGroup},
        raster::BitmapImportOptions,
        text::{TextPlacement, TextSpec},
    };
    use serde_json::Value;

    fn p(x: f64, y: f64) -> Point {
        Point { x, y }
    }
    fn target(id: u64) -> SelectionTarget {
        SelectionTarget::Shape { id }
    }
    fn close(actual: f64, expected: f64) {
        assert!((actual - expected).abs() < 1e-7, "{actual} != {expected}");
    }
    fn json_close(actual: &Value, expected: &Value) {
        match (actual, expected) {
            (Value::Number(a), Value::Number(e)) => close(a.as_f64().unwrap(), e.as_f64().unwrap()),
            (Value::Array(a), Value::Array(e)) => {
                assert_eq!(a.len(), e.len());
                for (a, e) in a.iter().zip(e) {
                    json_close(a, e);
                }
            }
            (Value::Object(a), Value::Object(e)) => {
                assert_eq!(a.len(), e.len());
                for (key, a) in a {
                    json_close(a, &e[key]);
                }
            }
            _ => assert_eq!(actual, expected),
        }
    }
    fn box_close(actual: Bounds, expected: [f64; 4]) {
        let actual = actual.target().unwrap();
        for (a, e) in [actual.x, actual.y, actual.width, actual.height]
            .into_iter()
            .zip(expected)
        {
            close(a, e);
        }
    }
    fn array4(value: &Value) -> [f64; 4] {
        std::array::from_fn(|i| value[i].as_f64().unwrap())
    }
    fn shear() -> CurveTransform {
        CurveTransform {
            skew_x: 1.,
            translate_x: 20.,
            translate_y: 30.,
            ..Default::default()
        }
    }
    fn cubic() -> CurveGeometry {
        CurveGeometry {
            start: p(0., 0.),
            segments: vec![CurveSegment::Cubic {
                control1: p(1., 20.),
                control2: p(7., -2.),
                to: p(10., 4.),
            }],
        }
    }
    fn document(geometry: CurveGeometry, transform: CurveTransform) -> Document {
        let mut c = Controller::new();
        c.import_svg_design(br#"<svg xmlns="http://www.w3.org/2000/svg" width="300mm" height="300mm" viewBox="0 0 300 300"><path fill="none" stroke="black" d="M20 30 C21 50 27 28 30 34"/></svg>"#).unwrap();
        let mut doc = c.document().clone();
        if let Shape::CurvePath {
            geometry: g,
            transform: t,
            ..
        } = &mut doc.shapes[0]
        {
            *g = geometry;
            *t = transform;
        } else {
            panic!("curve import fixture");
        }
        doc.validate().unwrap();
        doc
    }

    #[test]
    fn pinned_cubic_local_box_and_all_projected_selection_centers() {
        let fixture: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/evidence/flip-bounds-source-20261017/fixtures.json"
        ))
        .unwrap();
        let local =
            sample_contour(cubic().start, &cubic().segments, &mut Budget::default()).unwrap();
        box_close(local, array4(&fixture["localExpected"]));
        for case in fixture["cases"].as_array().unwrap() {
            let mut union: Option<Bounds> = None;
            for matrix in case["matrices"].as_array().unwrap() {
                let a: Vec<f64> = matrix
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|v| v.as_f64().unwrap())
                    .collect();
                let transform = CurveTransform {
                    scale_x: a[0],
                    skew_y: a[1],
                    skew_x: a[2],
                    scale_y: a[3],
                    translate_x: a[4],
                    translate_y: a[5],
                };
                let projected = local.projected(transform).unwrap();
                if let Some(union) = &mut union {
                    union.union(projected);
                } else {
                    union = Some(projected);
                }
            }
            let b = union.unwrap().target().unwrap();
            close(
                b.x + b.width / 2.,
                case["expectedCenter"][0].as_f64().unwrap(),
            );
            close(
                b.y + b.height / 2.,
                case["expectedCenter"][1].as_f64().unwrap(),
            );
        }
        let doc = document(cubic(), shear());
        let b = selection_bounds(&doc, &[target(doc.shapes[0].id())]).unwrap();
        close(b.x + b.width / 2., 29.29568); // tight transformed curve would give 27
        close(b.y + b.height / 2., 34.29568);
    }

    #[test]
    fn pinned_quadratic_and_endpoint_arc_providers() {
        let fixture: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/evidence/flip-provider-source-20261017/fixtures.json"
        ))
        .unwrap();
        for case in fixture["cases"].as_array().unwrap() {
            if case["kind"] == "embed-ellipse" {
                continue;
            }
            let commands = &case["commands"];
            let start = p(
                commands[0]["values"][0].as_f64().unwrap(),
                commands[0]["values"][1].as_f64().unwrap(),
            );
            let values: Vec<f64> = commands[1]["values"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_f64().unwrap())
                .collect();
            let mut budget = Budget::default();
            let bounds = if case["kind"] == "quadratic" {
                sample_contour(
                    start,
                    &[CurveSegment::Quadratic {
                        control: p(values[0], values[1]),
                        to: p(values[2], values[3]),
                    }],
                    &mut budget,
                )
                .unwrap()
            } else {
                let mut sampler = Sampler::new(start, &mut budget).unwrap();
                sample_endpoint_arc(
                    &mut sampler,
                    start,
                    WorldArcCommand {
                        rx: values[0],
                        ry: values[1],
                        rotation_degrees: values[2],
                        large_arc: values[3] != 0.,
                        sweep: values[4] != 0.,
                        to: p(values[5], values[6]),
                        source_start: 0.,
                        source_end: 1.,
                    },
                )
                .unwrap();
                sampler.bounds
            };
            assert_eq!(
                budget.points,
                case["segments"].as_u64().unwrap() as usize + 1,
                "{}",
                case["name"]
            );
            box_close(bounds.padded().unwrap(), array4(&case["bounds"]));
            let b = bounds
                .padded()
                .unwrap()
                .projected(shear())
                .unwrap()
                .target()
                .unwrap();
            close(
                b.x + b.width / 2.,
                case["projectedCenter"][0].as_f64().unwrap(),
            );
            close(
                b.y + b.height / 2.,
                case["projectedCenter"][1].as_f64().unwrap(),
            );
        }
    }

    #[test]
    fn exact_full_retained_arc_refuses_and_admitted_nearfull_uses_two_half_endpoint_route() {
        // Independent trig grid: two half-intervals, 199 divisions each.
        // These are deliberately distinct from the direct embedEllipse 199-grid.
        let full = CurveSegment::Arc {
            center: p(10., 12.),
            axis_u: p(8., 0.),
            axis_v: p(0., 3.),
            start_angle: 0.,
            sweep_angle: TAU,
            to: p(18., 12.),
        };
        assert!(
            full.world_arc_commands(p(18., 12.), CurveTransform::default())
                .is_err()
        );
        assert!(
            sample_contour(
                p(18., 12.),
                std::slice::from_ref(&full),
                &mut Budget::default()
            )
            .is_err()
        );
        let (sweep, expected) = (
            TAU - 5e-8,
            [
                2.0000000000000027,
                9.000093458428042,
                15.999999999999996,
                5.999813082551915,
            ],
        );
        {
            let start = p(18., 12.);
            let segment = CurveSegment::Arc {
                center: p(10., 12.),
                axis_u: p(8., 0.),
                axis_v: p(0., 3.),
                start_angle: 0.,
                sweep_angle: sweep,
                to: p(10. + 8. * sweep.cos(), 12. + 3. * sweep.sin()),
            };
            let commands = segment
                .world_arc_commands(start, CurveTransform::default())
                .unwrap();
            assert_eq!(commands.len(), 2);
            close(commands[0].to.x, 2.);
            close(commands[0].to.y, 12.);
            assert_eq!(
                (commands[0].source_start, commands[0].source_end),
                (0., 0.5)
            );
            assert_eq!(
                (commands[1].source_start, commands[1].source_end),
                (0.5, 1.)
            );
            let mut budget = Budget::default();
            box_close(
                sample_contour(start, std::slice::from_ref(&segment), &mut budget).unwrap(),
                expected,
            );
            assert_eq!(budget.points, 399);
            let doc = document(
                CurveGeometry {
                    start,
                    segments: vec![segment],
                },
                shear(),
            );
            assert_reflection_stable(&doc, &[target(doc.shapes[0].id())]);
        }
    }

    #[test]
    fn direct_svg_embed_ellipse_route_is_separately_named_not_native_ellipse() {
        let fixture: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/evidence/flip-provider-source-20261017/fixtures.json"
        ))
        .unwrap();
        let case = fixture["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == "svg-embed-ellipse-full")
            .unwrap();
        let mut budget = Budget::default();
        let mut sampler = Sampler::new(p(18., 12.), &mut budget).unwrap();
        sample_interval(
            &mut sampler,
            EllipticalInterval {
                center: p(10., 12.),
                rx: 8.,
                ry: 3.,
                start: 0.,
                end: TAU,
                rotation: 0.,
                anticlockwise: false,
            },
        )
        .unwrap();
        box_close(sampler.bounds, array4(&case["bounds"]));
        assert_eq!(budget.points, 200);
    }

    fn assert_reflection_stable(doc: &Document, targets: &[SelectionTarget]) {
        let before = selection_bounds(doc, targets).unwrap();
        let pivot = p(before.x + before.width / 2., before.y + before.height / 2.);
        for axis in [FlipAxis::Horizontal, FlipAxis::Vertical] {
            let once = reflected_document(doc, targets, pivot, axis).unwrap();
            let after = selection_bounds(&once, targets).unwrap();
            for (a, e) in [after.x, after.y, after.width, after.height]
                .into_iter()
                .zip([before.x, before.y, before.width, before.height])
            {
                close(a, e);
            }
            let twice = reflected_document(&once, targets, pivot, axis).unwrap();
            let again = selection_bounds(&twice, targets).unwrap();
            for (a, e) in [again.x, again.y, again.width, again.height]
                .into_iter()
                .zip([before.x, before.y, before.width, before.height])
            {
                close(a, e);
            }
            json_close(
                &serde_json::to_value(doc).unwrap(),
                &serde_json::to_value(twice).unwrap(),
            );
        }
    }

    #[test]
    fn group_union_deduplicates_overlapping_selected_leaves_and_refuses_stale_targets() {
        let mut c = Controller::new();
        c.add_rectangle(10., 20., 30., 10.).unwrap();
        c.add_rectangle(60., 40., 20., 10.).unwrap();
        let mut doc = c.document().clone();
        doc.groups = vec![
            ShapeGroup {
                id: 1,
                members: vec![GroupMember::Shape { id: 1 }],
            },
            ShapeGroup {
                id: 2,
                members: vec![GroupMember::Group { id: 1 }, GroupMember::Shape { id: 2 }],
            },
        ];
        let targets = [
            SelectionTarget::Group { id: 2 },
            SelectionTarget::Group { id: 1 },
            target(1),
        ];
        assert_eq!(
            selection_bounds(&doc, &targets).unwrap(),
            TargetBounds {
                x: 10.,
                y: 20.,
                width: 70.,
                height: 30.
            }
        );
        assert_reflection_stable(&doc, &targets);
        assert!(selection_bounds(&doc, &[]).is_err());
        assert!(selection_bounds(&doc, &[target(1), target(999)]).is_err());
        assert!(selection_bounds(&doc, &[SelectionTarget::Group { id: 999 }]).is_err());
    }

    #[test]
    fn primitive_class_local_boxes_match_pinned_class_fixture_numbers() {
        // Literal source fixture boxes from flip-class-bounds-contract-20261017;
        // generated by original class methods, not these primitive helpers.
        let cases = [
            (
                false,
                3,
                0.,
                [2.009618943233429, 0., 25.980762113533153, 12.75],
            ),
            (
                false,
                7,
                0.,
                [0.37608131727265537, 0., 29.2478373654547, 16.15823537717056],
            ),
            (
                true,
                5,
                0.382,
                [
                    0.7341522555726971,
                    0.,
                    28.53169548885461,
                    15.376644452187055,
                ],
            ),
            (
                true,
                6,
                0.65,
                [2.00961894323342, 0., 25.980762113533167, 17.],
            ),
        ];
        let mut c = Controller::new();
        c.create_polygon(30., 30., 30., 17., c.vector_state().selection_epoch)
            .unwrap();
        c.create_star(90., 30., 30., 17., c.vector_state().selection_epoch)
            .unwrap();
        for (star, count, inner, expected) in cases {
            let mut shape = c.document().shapes[usize::from(star)].clone();
            match &mut shape {
                Shape::RegularPolygon { count: n, .. } => *n = count,
                Shape::Star {
                    count: n,
                    inner_scale,
                    ..
                } => {
                    *n = count;
                    *inner_scale = inner;
                }
                _ => unreachable!(),
            }
            let (bounds, _) = local_box(&shape, &mut Budget::default()).unwrap();
            box_close(bounds, expected);
        }
    }

    #[test]
    fn all_nine_providers_preserve_retained_payloads_and_use_glyph_geometry_for_text() {
        let mut c = Controller::new();
        c.add_rectangle(10., 20., 30., 10.).unwrap();
        c.create_line(p(50., 40.), p(-7., 9.), c.vector_state().selection_epoch)
            .unwrap();
        c.add_path(vec![p(60., 60.), p(70., 62.), p(65., 68.)])
            .unwrap();
        c.import_svg_design(br#"<svg xmlns="http://www.w3.org/2000/svg" width="300mm" height="300mm" viewBox="0 0 300 300"><path fill="none" stroke="black" d="M20 30 C21 50 27 28 30 34"/></svg>"#).unwrap();
        c.add_ellipse(100., 40., 30., 17.).unwrap();
        c.create_polygon(40., 80., 30., 17., c.vector_state().selection_epoch)
            .unwrap();
        c.create_star(90., 80., 30., 17., c.vector_state().selection_epoch)
            .unwrap();
        let font = c.list_fonts()[0].clone();
        c.add_text(
            TextSpec::new("AV", font, 12.),
            TextPlacement::Centered {
                center_x_mm: 80.,
                baseline_y_mm: 110.,
            },
        )
        .unwrap();
        c.import_bitmap(
            include_bytes!("../tests/fixtures/specs/draft/fixtures/UI-019/opaque-asymmetric.png"),
            BitmapImportOptions {
                width_mm: Some(15.),
            },
        )
        .unwrap();
        let doc = c.document().clone();
        let before = doc.metadata_json().unwrap();
        assert_eq!(doc.shapes.len(), 9);
        for shape in &doc.shapes {
            let (bounds, _) = local_box(shape, &mut Budget::default()).unwrap();
            assert!(bounds.right > bounds.left && bounds.bottom > bounds.top);
            selection_bounds(&doc, &[target(shape.id())]).unwrap();
        }
        box_close(
            local_box(&doc.shapes[0], &mut Budget::default()).unwrap().0,
            [10., 20., 30., 10.],
        );
        box_close(
            local_box(&doc.shapes[1], &mut Budget::default()).unwrap().0,
            [43., 40., 7., 9.],
        );
        box_close(
            local_box(&doc.shapes[2], &mut Budget::default()).unwrap().0,
            [60., 60., 10., 8.],
        );
        box_close(
            local_box(&doc.shapes[4], &mut Budget::default()).unwrap().0,
            [-15., -8.5, 30., 17.],
        );
        if let Shape::Bitmap { asset, .. } = &doc.shapes[8] {
            box_close(
                local_box(&doc.shapes[8], &mut Budget::default()).unwrap().0,
                [
                    0.,
                    0.,
                    f64::from(asset.info.pixel_width),
                    f64::from(asset.info.pixel_height),
                ],
            );
        }
        let text_before = local_box(&doc.shapes[7], &mut Budget::default()).unwrap().0;
        let mut text = doc.shapes[7].clone();
        if let Shape::Text { layout, .. } = &mut text {
            layout.advance_width_mm *= 100.;
            layout.ascent_mm *= 100.;
        }
        let expected = text_before.target().unwrap();
        box_close(
            local_box(&text, &mut Budget::default()).unwrap().0,
            [expected.x, expected.y, expected.width, expected.height],
        );
        assert_eq!(before, doc.metadata_json().unwrap());
        assert_reflection_stable(
            &doc,
            &doc.shapes
                .iter()
                .map(|s| target(s.id()))
                .collect::<Vec<_>>(),
        );
    }

    /// Studio (flip-units-2026-12.md §1): a flipped Text keeps its exact ink
    /// box, X/Y/W/H unchanged after Shift+H, Shift+V or both, and applying a
    /// flip twice returns the original matrix.
    #[test]
    fn flipped_text_keeps_its_exact_ink_box() {
        let mut c = Controller::new();
        let font = c.list_fonts()[0].clone();
        let id = c
            .add_text(
                TextSpec::new("Fg", font, 46.05),
                TextPlacement::Centered {
                    center_x_mm: 120.,
                    baseline_y_mm: 130.,
                },
            )
            .unwrap();
        let targets = [target(id)];
        let world = |c: &Controller| c.document().shapes[0].bounds();
        let transform = |c: &Controller| match &c.document().shapes[0] {
            Shape::Text { transform, .. } => *transform,
            _ => unreachable!(),
        };
        let (before, original) = (world(&c), transform(&c));
        let pivot = selection_bounds(c.document(), &targets).unwrap();
        // The pivot box is the ink box, not the advance box.
        for (a, e) in [pivot.x, pivot.y, pivot.width, pivot.height]
            .into_iter()
            .zip([before.0, before.1, before.2, before.3])
        {
            assert!((a - e).abs() < 1e-12, "{a} != {e}");
        }
        let assert_box = |c: &Controller| {
            let after = world(c);
            for (a, e) in [after.0, after.1, after.2, after.3]
                .into_iter()
                .zip([before.0, before.1, before.2, before.3])
            {
                assert!((a - e).abs() < 1e-9, "{a} != {e}");
            }
        };
        for axes in [
            &[FlipAxis::Horizontal][..],
            &[FlipAxis::Vertical],
            &[FlipAxis::Horizontal, FlipAxis::Vertical],
        ] {
            for &axis in axes {
                c.flip_targets(&targets, axis).unwrap();
                assert_box(&c);
            }
            assert_ne!(transform(&c), original);
            for &axis in axes {
                c.flip_targets(&targets, axis).unwrap();
            }
            let back = transform(&c);
            for (a, e) in [
                back.scale_x,
                back.skew_y,
                back.skew_x,
                back.scale_y,
                back.translate_x,
                back.translate_y,
            ]
            .into_iter()
            .zip([
                original.scale_x,
                original.skew_y,
                original.skew_x,
                original.scale_y,
                original.translate_x,
                original.translate_y,
            ]) {
                assert!((a - e).abs() < 1e-9, "{a} != {e}");
            }
        }
    }

    #[test]
    fn finite_padding_and_sampling_resource_guards_refuse_without_mutation() {
        let horizontal = Bounds::from_points([p(2., 3.), p(8., 3.)])
            .unwrap()
            .padded()
            .unwrap();
        box_close(horizontal, [2., 3., 6., 0.001]);
        box_close(
            Bounds::point(p(2., 3.)).unwrap().padded().unwrap(),
            [2., 3., 0., 0.],
        );
        assert!(Bounds::from_points([p(f64::NAN, 0.)]).is_err());
        assert!(
            Bounds {
                left: -f64::MAX,
                top: 0.,
                right: f64::MAX,
                bottom: 1.
            }
            .checked()
            .is_err()
        );
        assert!(
            Bounds {
                left: 0.,
                top: 0.,
                right: 1.,
                bottom: 1.
            }
            .projected(CurveTransform {
                scale_x: f64::MAX,
                skew_x: f64::MAX,
                ..Default::default()
            })
            .is_err()
        );
        let mut budget = Budget {
            points: MAX_DOCUMENT_LAYOUT_POINTS - 1,
        };
        let mut sampler = Sampler::new(p(0., 0.), &mut budget).unwrap();
        assert!(sampler.push(p(1., 1.)).is_err());
        let segment = CurveSegment::Cubic {
            control1: p(100000., 100000.),
            control2: p(-100000., -100000.),
            to: p(0., 0.),
        };
        assert!(
            sample_contour(
                p(0., 0.),
                &vec![segment; MAX_LAYOUT_POINTS / 2048 + 1],
                &mut Budget::default()
            )
            .is_err()
        );
        let mut doc = document(cubic(), shear());
        if let Shape::CurvePath { transform, .. } = &mut doc.shapes[0] {
            transform.scale_x = 0.;
        }
        let invalid_before = doc.clone();
        assert!(selection_bounds(&doc, &[target(doc.shapes[0].id())]).is_err());
        assert_eq!(doc, invalid_before);
    }
}
