//! Bounded DXF import into the shared vector design candidate. DXF is Y-up and carries its
//! own units ($INSUNITS, millimetres when unset). Placement, IDs and history belong to the
//! controller, exactly as for SVG.

use crate::curves::{CHORD_TOLERANCE_MM, CurveSegment};
use crate::model::Point;
use crate::svg_import::{
    Affine, ImportWarnings, SvgDesignCandidate, SvgImportError, admit_leaves, arc_segments,
    arc_start, contour_leaves,
};
use dxf::{
    Block, Drawing, Vector,
    entities::{Entity, EntityType, Insert, Spline},
    enums::Units,
};
use std::{
    collections::{HashMap, HashSet},
    f64::consts::TAU,
};

pub const MAX_DXF_BYTES: usize = 16 * 1024 * 1024;
const MAX_BLOCK_DEPTH: usize = 16;
const MAX_ENTITY_VISITS: usize = 200_000;
const MAX_SPLINE_DEGREE: usize = 10;
/// Past this a spline is too large to import anyway.
const MAX_SPLINE_POINTS: usize = 262_144;
const TEXT: &str = "Text was skipped; convert text to outlines before importing";
const HIDDEN_LAYER: &str = "Objects on hidden or frozen layers were skipped";

/// Parse model-space geometry, expanding block references. Unsupported entities are
/// skipped with a note; only an unreadable file or exceeded limits refuse the import.
pub fn parse_dxf(bytes: &[u8]) -> Result<SvgDesignCandidate, SvgImportError> {
    if bytes.len() > MAX_DXF_BYTES {
        return Err(SvgImportError::TooLarge);
    }
    let drawing =
        Drawing::load(&mut std::io::Cursor::new(bytes)).map_err(|_| SvgImportError::Invalid)?;
    let frozen = frozen_layers(bytes);
    let mut warnings = ImportWarnings::default();
    if frozen.is_none() {
        warnings.note("Frozen layers could not be read, so objects on them were imported");
    }
    let mut import = DxfImport {
        blocks: drawing.blocks().map(|b| (b.name.as_str(), b)).collect(),
        hidden_layers: drawing
            .layers()
            .filter(|layer| !layer.is_layer_on)
            .map(|layer| layer.name.to_uppercase())
            .chain(frozen.into_iter().flatten())
            .collect(),
        warnings,
        leaves: Vec::new(),
        sampled_work: 0,
        visits: 0,
    };
    let mm = match drawing.header.default_drawing_units {
        Units::Unitless | Units::Millimeters => 1.0,
        Units::Centimeters => 10.0,
        Units::Decimeters => 100.0,
        Units::Meters => 1000.0,
        Units::Inches | Units::USSurveyInch => 25.4,
        Units::Feet | Units::USSurveyFeet => 304.8,
        Units::Mils => 0.0254,
        Units::Microns => 0.001,
        _ => {
            import
                .warnings
                .note("The drawing uses unusual units; millimetres were assumed");
            1.0
        }
    };
    // DXF is Y-up; the document is Y-down.
    let to_mm = Affine::scale(mm, -mm);
    for entity in drawing.entities() {
        import.entity(entity, to_mm, 0)?;
    }
    if import.leaves.is_empty() {
        return Err(SvgImportError::Empty);
    }
    Ok(SvgDesignCandidate {
        leaves: import.leaves,
        groups: Vec::new(),
        leaf_names: Default::default(),
        leaf_colours: Default::default(),
        warnings: import.warnings,
    })
}

struct DxfImport<'a> {
    blocks: HashMap<&'a str, &'a Block>,
    /// Upper-cased names of layers that are off or frozen.
    hidden_layers: HashSet<String>,
    warnings: ImportWarnings,
    leaves: Vec<crate::svg_import::SvgGeometry>,
    sampled_work: usize,
    visits: usize,
}

const BINARY_SENTINEL: &[u8] = b"AutoCAD Binary DXF\r\n\x1a\0";

/// Upper-cased names of frozen layers. The dxf crate drops the LAYER flags (code 70,
/// bit 1 = frozen), so the file's code pairs are scanned for them, ASCII or binary.
/// `None` when a binary file's pairs can't be read.
fn frozen_layers(bytes: &[u8]) -> Option<Vec<String>> {
    let pairs = match bytes.strip_prefix(BINARY_SENTINEL) {
        Some(body) => binary_pairs(body)?,
        None => {
            let text = String::from_utf8_lossy(bytes);
            let mut lines = text.lines().map(str::trim);
            let mut pairs = Vec::new();
            while let (Some(code), Some(value)) = (lines.next(), lines.next()) {
                if let Ok(code) = code.parse() {
                    pairs.push((code, value.to_owned()));
                }
            }
            pairs
        }
    };
    let mut frozen = Vec::new();
    let (mut in_layer, mut name, mut flags) = (false, String::new(), 0);
    for (code, value) in pairs.into_iter().chain([(0, String::new())]) {
        match code {
            0 => {
                if in_layer && flags & 1 != 0 {
                    frozen.push(name.to_uppercase());
                }
                (in_layer, flags) = (value == "LAYER", 0);
                name.clear();
            }
            2 if in_layer => name = value,
            70 if in_layer => flags = value.parse().unwrap_or(0),
            _ => {}
        }
    }
    Some(frozen)
}

/// The code pairs of a binary DXF body (after the sentinel), with values as text.
/// Codes are two bytes from R13 and one byte (255 escapes a two-byte code) before.
fn binary_pairs(mut body: &[u8]) -> Option<Vec<(i32, String)>> {
    fn take<'b>(body: &mut &'b [u8], count: usize) -> Option<&'b [u8]> {
        let (head, tail) = body.split_at_checked(count)?;
        *body = tail;
        Some(head)
    }
    fn number<const N: usize>(body: &mut &[u8]) -> Option<[u8; N]> {
        take(body, N)?.try_into().ok()
    }
    // The first pair is 0/SECTION: a second zero byte means two-byte codes.
    let wide = body.get(1) == Some(&0);
    let mut pairs = Vec::new();
    while !body.is_empty() {
        let code = if wide {
            i32::from(i16::from_le_bytes(number(&mut body)?))
        } else {
            match take(&mut body, 1)?[0] {
                255 => i32::from(i16::from_le_bytes(number(&mut body)?)),
                code => i32::from(code),
            }
        };
        let value = match code {
            0..=9
            | 100..=102
            | 105
            | 300..=309
            | 320..=369
            | 390..=399
            | 410..=419
            | 430..=439
            | 470..=481
            | 999
            | 1000..=1009 => {
                let end = body.iter().position(|&b| b == 0)?;
                let text = String::from_utf8_lossy(&body[..end]).into_owned();
                body = &body[end + 1..];
                text
            }
            10..=59 | 110..=149 | 210..=239 | 460..=469 | 1010..=1059 => {
                f64::from_le_bytes(number(&mut body)?).to_string()
            }
            60..=79 | 170..=179 | 270..=289 | 370..=389 | 400..=409 | 1060..=1070 => {
                i16::from_le_bytes(number(&mut body)?).to_string()
            }
            90..=99 | 420..=429 | 440..=459 | 1071 => {
                i32::from_le_bytes(number(&mut body)?).to_string()
            }
            160..=169 => i64::from_le_bytes(number(&mut body)?).to_string(),
            290..=299 => take(&mut body, if wide { 1 } else { 2 })?[0].to_string(),
            310..=319 => {
                let length = take(&mut body, 1)?[0];
                take(&mut body, usize::from(length))?;
                String::new()
            }
            _ => return None,
        };
        pairs.push((code, value));
    }
    Some(pairs)
}

fn point(p: &dxf::Point) -> Point {
    Point { x: p.x, y: p.y }
}

const TILTED: &str = "Objects drawn on tilted planes were flattened onto the XY plane";
const EDGE_ON: &str = "Objects drawn edge-on to the XY plane were skipped";

/// 2D entities live in their object coordinate system (OCS), given by the DXF
/// arbitrary axis algorithm from the extrusion direction. The result maps OCS
/// X/Y into world X/Y, which is what is seen looking down on the drawing: a -Z
/// extrusion mirrors X, a tilted one squashes circles into ellipses. `None`
/// means the plane is edge-on and draws nothing in XY.
fn ocs(normal: &Vector) -> Option<Affine> {
    let length = (normal.x * normal.x + normal.y * normal.y + normal.z * normal.z).sqrt();
    if !length.is_finite() || length == 0.0 {
        return Some(Affine::IDENTITY);
    }
    let n = [normal.x / length, normal.y / length, normal.z / length];
    if n[2].abs() < 1e-9 {
        return None;
    }
    let cross = |a: [f64; 3], b: [f64; 3]| {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    };
    let world = if n[0].abs() < 1.0 / 64.0 && n[1].abs() < 1.0 / 64.0 {
        [0.0, 1.0, 0.0]
    } else {
        [0.0, 0.0, 1.0]
    };
    let ax = cross(world, n);
    let ax_length = (ax[0] * ax[0] + ax[1] * ax[1] + ax[2] * ax[2]).sqrt();
    let ax = [ax[0] / ax_length, ax[1] / ax_length, ax[2] / ax_length];
    let ay = cross(n, ax);
    Some(Affine {
        a: ax[0],
        b: ax[1],
        c: ay[0],
        d: ay[1],
        e: 0.0,
        f: 0.0,
    })
}

/// True when the extrusion is neither +Z nor -Z.
fn tilted(normal: &Vector) -> bool {
    normal.x.abs() > 1e-9 || normal.y.abs() > 1e-9
}

impl<'a> DxfImport<'a> {
    /// The entity's object coordinates placed in `affine`, noting a tilted
    /// plane, or `None` (noted) when the plane is edge-on.
    fn placed(&mut self, affine: Affine, normal: &Vector) -> Option<Affine> {
        let Some(ocs) = ocs(normal) else {
            self.warnings.note(EDGE_ON);
            return None;
        };
        if tilted(normal) {
            self.warnings.note(TILTED);
        }
        affine.compose(ocs).ok()
    }

    /// Charge one unit of work: every entity and every block placement counts, so arrays
    /// of empty blocks cannot loop unbounded.
    fn visit(&mut self) -> Result<(), SvgImportError> {
        self.visits += 1;
        if self.visits > MAX_ENTITY_VISITS {
            return Err(SvgImportError::TooLarge);
        }
        Ok(())
    }

    fn entity(
        &mut self,
        entity: &'a Entity,
        affine: Affine,
        depth: usize,
    ) -> Result<(), SvgImportError> {
        self.visit()?;
        if entity.common.is_in_paper_space || !entity.common.is_visible {
            return Ok(());
        }
        // Block members on layer 0 take the layer of their INSERT, already checked.
        let layer = &entity.common.layer;
        if !(depth > 0 && layer == "0") && self.hidden_layers.contains(&layer.to_uppercase()) {
            self.warnings.note(HIDDEN_LAYER);
            return Ok(());
        }
        let contour = match &entity.specific {
            EntityType::Line(line) => Some((
                point(&line.p1),
                vec![CurveSegment::Line {
                    to: point(&line.p2),
                }],
                affine,
            )),
            EntityType::Circle(circle) => {
                let (c, r) = (point(&circle.center), circle.radius);
                let (u, v) = (Point { x: r, y: 0.0 }, Point { x: 0.0, y: r });
                let start = arc_start(c, u, v, 0.0);
                self.placed(affine, &circle.normal)
                    .map(|placed| (start, arc_segments(c, u, v, 0.0, TAU, Some(start)), placed))
            }
            EntityType::Arc(arc) => {
                let (c, r) = (point(&arc.center), arc.radius);
                let (u, v) = (Point { x: r, y: 0.0 }, Point { x: 0.0, y: r });
                let start = arc.start_angle.to_radians();
                let sweep = match (arc.end_angle - arc.start_angle).rem_euclid(360.0) {
                    0.0 => TAU,
                    degrees => degrees.to_radians(),
                };
                self.placed(affine, &arc.normal).map(|placed| {
                    (
                        arc_start(c, u, v, start),
                        arc_segments(c, u, v, start, sweep, None),
                        placed,
                    )
                })
            }
            EntityType::Ellipse(ellipse) if ocs(&ellipse.normal).is_none() => {
                self.warnings.note(EDGE_ON);
                None
            }
            EntityType::Ellipse(ellipse) => {
                // Centre and major axis are world coordinates; the minor axis is
                // the unit normal crossed with the major axis. Looking down on
                // the drawing keeps the X/Y of both axes.
                if tilted(&ellipse.normal) {
                    self.warnings.note(TILTED);
                }
                let c = point(&ellipse.center);
                let (n, m) = (&ellipse.normal, &ellipse.major_axis);
                let length = (n.x * n.x + n.y * n.y + n.z * n.z).sqrt();
                let ratio = ellipse.minor_axis_ratio / length;
                let u = Point { x: m.x, y: m.y };
                let v = Point {
                    x: (n.y * m.z - n.z * m.y) * ratio,
                    y: (n.z * m.x - n.x * m.z) * ratio,
                };
                let start = ellipse.start_parameter;
                let sweep = match (ellipse.end_parameter - start).rem_euclid(TAU) {
                    s if !(1e-12..=TAU - 1e-12).contains(&s) => TAU,
                    s => s,
                };
                let first = arc_start(c, u, v, start);
                let end = (sweep == TAU).then_some(first);
                Some((first, arc_segments(c, u, v, start, sweep, end), affine))
            }
            EntityType::LwPolyline(polyline) => {
                let vertices: Vec<_> = polyline
                    .vertices
                    .iter()
                    .map(|v| (Point { x: v.x, y: v.y }, v.bulge))
                    .collect();
                let placed = self.placed(affine, &polyline.extrusion_direction);
                placed.and_then(|placed| {
                    bulge_polyline(&vertices, polyline.is_closed())
                        .map(|(start, segments)| (start, segments, placed))
                })
            }
            EntityType::Polyline(polyline) => {
                let vertices: Vec<_> = polyline
                    .vertices()
                    .map(|v| (point(&v.location), v.bulge))
                    .collect();
                // 3D polylines and meshes are in world coordinates already;
                // only 2D polylines live in their extrusion's OCS.
                let world = polyline.is_3d_polyline()
                    || polyline.is_3d_polygon_mesh()
                    || polyline.is_polyface_mesh();
                let placed = if world {
                    Some(affine)
                } else {
                    self.placed(affine, &polyline.normal)
                };
                placed.and_then(|placed| {
                    bulge_polyline(&vertices, polyline.is_closed())
                        .map(|(start, segments)| (start, segments, placed))
                })
            }
            EntityType::Spline(spline) => match spline_points(
                spline,
                affine.a.hypot(affine.b).max(affine.c.hypot(affine.d)),
            ) {
                Some(points) => Some((
                    points[0],
                    points[1..]
                        .iter()
                        .map(|&to| CurveSegment::Line { to })
                        .collect(),
                    affine,
                )),
                None => {
                    self.warnings.note("Some damaged splines were skipped");
                    None
                }
            },
            EntityType::Insert(insert) => {
                self.insert(insert, affine, depth)?;
                None
            }
            EntityType::Text(_)
            | EntityType::MText(_)
            | EntityType::ArcAlignedText(_)
            | EntityType::RText(_)
            | EntityType::Attribute(_) => {
                self.warnings.note(TEXT);
                None
            }
            EntityType::RotatedDimension(_)
            | EntityType::RadialDimension(_)
            | EntityType::DiameterDimension(_)
            | EntityType::AngularThreePointDimension(_)
            | EntityType::OrdinateDimension(_)
            | EntityType::Leader(_)
            | EntityType::Tolerance(_) => {
                self.warnings.note("Dimensions and leaders were skipped");
                None
            }
            EntityType::Image(_) => {
                self.warnings
                    .note("Images were skipped; import them with Import image");
                None
            }
            // Templates, construction geometry and sequence markers draw nothing to cut.
            EntityType::AttributeDefinition(_)
            | EntityType::ModelPoint(_)
            | EntityType::Ray(_)
            | EntityType::XLine(_)
            | EntityType::Seqend(_)
            | EntityType::Vertex(_) => None,
            _ => {
                self.warnings
                    .note("Some other DXF objects without cut lines were skipped");
                None
            }
        };
        if let Some((start, segments, affine)) = contour {
            let leaves = contour_leaves(start, segments, affine, &mut self.warnings)?;
            admit_leaves(&mut self.leaves, &mut self.sampled_work, leaves)?;
        }
        Ok(())
    }

    /// A block reference: location, rotation and scale about the block base point,
    /// repeated over its rows and columns.
    fn insert(
        &mut self,
        insert: &Insert,
        affine: Affine,
        depth: usize,
    ) -> Result<(), SvgImportError> {
        if depth >= MAX_BLOCK_DEPTH {
            return Err(SvgImportError::TooLarge);
        }
        let Some(&block) = self.blocks.get(insert.name.as_str()) else {
            self.warnings
                .note("Some block references point to missing blocks and were skipped");
            return Ok(());
        };
        let Some(base) = self.placed(affine, &insert.extrusion_direction) else {
            return Ok(());
        };
        let rows = insert.row_count.max(1) as usize;
        let columns = insert.column_count.max(1) as usize;
        for row in 0..rows {
            for column in 0..columns {
                self.visit()?;
                let placed = base
                    .compose(Affine::translate(insert.location.x, insert.location.y))
                    .and_then(|a| a.compose(Affine::rotate(insert.rotation.to_radians())))
                    .and_then(|a| {
                        a.compose(Affine::translate(
                            column as f64 * insert.column_spacing,
                            row as f64 * insert.row_spacing,
                        ))
                    })
                    .and_then(|a| {
                        a.compose(Affine::scale(insert.x_scale_factor, insert.y_scale_factor))
                    })
                    .and_then(|a| {
                        a.compose(Affine::translate(-block.base_point.x, -block.base_point.y))
                    });
                let Ok(placed) = placed else {
                    self.warnings
                        .note("Zero-length or degenerate shapes were skipped");
                    return Ok(());
                };
                for entity in &block.entities {
                    self.entity(entity, placed, depth + 1)?;
                }
            }
        }
        Ok(())
    }
}

/// Straight segments and bulge arcs between polyline vertices. A bulge is the tangent of
/// a quarter of the included angle, positive counter-clockwise.
fn bulge_polyline(vertices: &[(Point, f64)], closed: bool) -> Option<(Point, Vec<CurveSegment>)> {
    let &(start, _) = vertices.first()?;
    let count = if closed {
        vertices.len()
    } else {
        vertices.len() - 1
    };
    let mut segments = Vec::with_capacity(count);
    for index in 0..count {
        let (from, bulge) = vertices[index];
        let to = vertices[(index + 1) % vertices.len()].0;
        if bulge == 0.0 || !bulge.is_finite() || from == to {
            segments.push(CurveSegment::Line { to });
            continue;
        }
        let angle = 4.0 * bulge.atan();
        let (dx, dy) = (to.x - from.x, to.y - from.y);
        // The centre sits off the chord midpoint along its left normal.
        let offset = 0.5 / (angle / 2.0).tan();
        let center = Point {
            x: (from.x + to.x) / 2.0 - dy * offset,
            y: (from.y + to.y) / 2.0 + dx * offset,
        };
        let radius = (from.x - center.x).hypot(from.y - center.y);
        let (u, v) = (Point { x: radius, y: 0.0 }, Point { x: 0.0, y: radius });
        let start_angle = (from.y - center.y).atan2(from.x - center.x);
        segments.extend(arc_segments(center, u, v, start_angle, angle, Some(to)));
    }
    Some((start, segments))
}

/// Flatten a (rational) B-spline by de Boor evaluation, bisecting each span until the
/// curve keeps within `CHORD_TOLERANCE_MM` of its chords after `scale`, or follow its fit
/// points when it has no control points.
fn spline_points(spline: &Spline, scale: f64) -> Option<Vec<Point>> {
    let control = &spline.control_points;
    if control.is_empty() {
        let fit: Vec<_> = spline.fit_points.iter().map(point).collect();
        return (fit.len() >= 2).then_some(fit);
    }
    let degree = usize::try_from(spline.degree_of_curve).ok()?;
    let knots = &spline.knot_values;
    let n = control.len();
    if !(1..=MAX_SPLINE_DEGREE).contains(&degree) || n <= degree || knots.len() != n + degree + 1 {
        return None;
    }
    let weight = |i: usize| match spline.weight_values.len() == n {
        true => spline.weight_values[i],
        false => 1.0,
    };
    let homogeneous: Vec<[f64; 3]> = (0..n)
        .map(|i| {
            let w = weight(i);
            [control[i].x * w, control[i].y * w, w]
        })
        .collect();
    let spans: Vec<usize> = (degree..n).filter(|&k| knots[k + 1] > knots[k]).collect();
    let first = *spans.first()?;
    let evaluate = |k: usize, t: f64| -> Point {
        let mut d: Vec<[f64; 3]> = homogeneous[k - degree..=k].to_vec();
        for r in 1..=degree {
            for j in (r..=degree).rev() {
                let i = j + k - degree;
                let denominator = knots[i + degree + 1 - r] - knots[i];
                let alpha = if denominator == 0.0 {
                    0.0
                } else {
                    (t - knots[i]) / denominator
                };
                let previous = d[j - 1];
                for (value, before) in d[j].iter_mut().zip(previous) {
                    *value = (1.0 - alpha) * before + alpha * *value;
                }
            }
        }
        let [x, y, w] = d[degree];
        Point { x: x / w, y: y / w }
    };
    let tolerance = CHORD_TOLERANCE_MM / scale;
    let mut points = vec![evaluate(first, knots[first])];
    for k in spans {
        let (mut t0, mut pending) = (knots[k], vec![(knots[k + 1], evaluate(k, knots[k + 1]), 0)]);
        while let Some((t1, p1, depth)) = pending.pop() {
            let p0 = points[points.len() - 1];
            let tm = (t0 + t1) / 2.0;
            let pm = evaluate(k, tm);
            // Split at least twice, so an S-shaped span cannot pass on its midpoint alone.
            let off = (pm.x - (p0.x + p1.x) / 2.0).hypot(pm.y - (p0.y + p1.y) / 2.0);
            let fine = depth >= 2 && off <= tolerance;
            if degree > 1 && depth < 16 && !fine && points.len() < MAX_SPLINE_POINTS {
                pending.extend([(t1, p1, depth + 1), (tm, pm, depth + 1)]);
            } else {
                points.push(p1);
                t0 = t1;
            }
        }
    }
    Some(points)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::svg_import::SvgGeometry;

    /// A minimal ASCII DXF with the given header variables and entities.
    fn dxf(header: &str, blocks: &str, entities: &str) -> Vec<u8> {
        let mut text = String::from("0\nSECTION\n2\nHEADER\n9\n$ACADVER\n1\nAC1015\n");
        text.push_str(header);
        text.push_str("0\nENDSEC\n");
        if !blocks.is_empty() {
            text.push_str("0\nSECTION\n2\nBLOCKS\n");
            text.push_str(blocks);
            text.push_str("0\nENDSEC\n");
        }
        text.push_str("0\nSECTION\n2\nENTITIES\n");
        text.push_str(entities);
        text.push_str("0\nENDSEC\n0\nEOF\n");
        text.into_bytes()
    }
    const LINE: &str = "0\nLINE\n8\n0\n10\n0\n20\n0\n11\n10\n21\n5\n";

    fn bounds(leaves: &[SvgGeometry]) -> (f64, f64, f64, f64) {
        let mut b = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
        for leaf in leaves {
            let points = match leaf {
                SvgGeometry::Path { points_mm } => points_mm.clone(),
                SvgGeometry::CurvePath { geometry } => {
                    crate::curves::layout_polyline(geometry).unwrap()
                }
                SvgGeometry::Rectangle { .. } | SvgGeometry::Outline { .. } => unreachable!(),
            };
            for p in points {
                b = (b.0.min(p.x), b.1.min(p.y), b.2.max(p.x), b.3.max(p.y));
            }
        }
        b
    }
    fn close(a: (f64, f64, f64, f64), b: (f64, f64, f64, f64)) -> bool {
        [(a.0, b.0), (a.1, b.1), (a.2, b.2), (a.3, b.3)]
            .iter()
            .all(|(x, y)| (x - y).abs() < 1e-3)
    }

    #[test]
    fn line_flips_y_and_defaults_to_millimetres() {
        let design = parse_dxf(&dxf("", "", LINE)).unwrap();
        assert_eq!(
            design.leaves,
            vec![SvgGeometry::Path {
                points_mm: vec![Point { x: 0.0, y: -0.0 }, Point { x: 10.0, y: -5.0 }]
            }]
        );
        assert!(design.warnings.is_empty());
    }

    #[test]
    fn insunits_scale_inches_and_centimetres() {
        for (units, factor) in [("1", 25.4), ("5", 10.0), ("4", 1.0), ("0", 1.0)] {
            let header = format!("9\n$INSUNITS\n70\n{units}\n");
            let design = parse_dxf(&dxf(&header, "", LINE)).unwrap();
            assert!(close(
                bounds(&design.leaves),
                (0.0, -5.0 * factor, 10.0 * factor, 0.0)
            ));
        }
    }

    #[test]
    fn circle_arc_and_ellipse_become_closed_or_open_curves() {
        let entities = "0\nCIRCLE\n8\n0\n10\n50\n20\n50\n40\n10\n\
            0\nARC\n8\n0\n10\n0\n20\n0\n40\n10\n50\n0\n51\n90\n\
            0\nELLIPSE\n8\n0\n10\n100\n20\n0\n11\n20\n21\n0\n40\n0.5\n41\n0\n42\n6.283185307179586\n";
        let design = parse_dxf(&dxf("", "", entities)).unwrap();
        assert_eq!(design.leaves.len(), 3);
        for leaf in &design.leaves {
            let SvgGeometry::CurvePath { geometry } = leaf else {
                panic!("curve expected")
            };
            geometry.validate().unwrap();
        }
        assert!(close(
            bounds(&design.leaves[..1]),
            (40.0, -60.0, 60.0, -40.0)
        ));
        // Quarter arc from 0 to 90 degrees, counter-clockwise in Y-up space.
        assert!(close(bounds(&design.leaves[1..2]), (0.0, -10.0, 10.0, 0.0)));
        assert!(close(
            bounds(&design.leaves[2..]),
            (80.0, -10.0, 120.0, 10.0)
        ));
        let SvgGeometry::CurvePath { geometry } = &design.leaves[0] else {
            unreachable!()
        };
        assert_eq!(geometry.segments.last().unwrap().to(), geometry.start);
    }

    #[test]
    fn polylines_with_bulges_become_arcs() {
        // A closed 20 x 10 slot: two straight sides and two half-circle ends.
        let entities = "0\nLWPOLYLINE\n8\n0\n90\n4\n70\n1\n\
            10\n0\n20\n0\n42\n0\n10\n20\n20\n0\n42\n1\n10\n20\n20\n10\n42\n0\n10\n0\n20\n10\n42\n1\n";
        let design = parse_dxf(&dxf("", "", entities)).unwrap();
        let SvgGeometry::CurvePath { geometry } = &design.leaves[0] else {
            panic!("curve expected")
        };
        geometry.validate().unwrap();
        assert_eq!(geometry.segments.last().unwrap().to(), geometry.start);
        assert!(close(bounds(&design.leaves), (-5.0, -10.0, 25.0, 0.0)));
        // An open old-style POLYLINE of straight vertices is a path.
        let polyline = "0\nPOLYLINE\n8\n0\n66\n1\n10\n0\n20\n0\n30\n0\n\
            0\nVERTEX\n8\n0\n10\n0\n20\n0\n0\nVERTEX\n8\n0\n10\n5\n20\n0\n\
            0\nVERTEX\n8\n0\n10\n5\n20\n5\n0\nSEQEND\n8\n0\n";
        let design = parse_dxf(&dxf("", "", polyline)).unwrap();
        assert!(
            matches!(&design.leaves[..], [SvgGeometry::Path { points_mm }] if points_mm.len() == 3)
        );
    }

    #[test]
    fn splines_are_flattened_through_their_curve() {
        // A clamped cubic with four control points is one Bezier span.
        let entities = "0\nSPLINE\n8\n0\n70\n8\n71\n3\n72\n8\n73\n4\n\
            40\n0\n40\n0\n40\n0\n40\n0\n40\n1\n40\n1\n40\n1\n40\n1\n\
            10\n0\n20\n0\n30\n0\n10\n0\n20\n10\n30\n0\n10\n10\n20\n10\n30\n0\n10\n10\n20\n0\n30\n0\n";
        let design = parse_dxf(&dxf("", "", entities)).unwrap();
        let SvgGeometry::Path { points_mm } = &design.leaves[0] else {
            panic!("path expected")
        };
        assert_eq!(points_mm.first(), Some(&Point { x: 0.0, y: -0.0 }));
        assert_eq!(points_mm.last(), Some(&Point { x: 10.0, y: -0.0 }));
        // The Bezier midpoint is (5, 7.5).
        let peak = points_mm.iter().map(|p| -p.y).fold(0.0, f64::max);
        assert!((peak - 7.5).abs() < 1e-9);
    }

    #[test]
    fn large_splines_keep_within_the_chord_tolerance() {
        // One cubic Bezier span a metre across.
        let entities = "0\nSPLINE\n8\n0\n70\n8\n71\n3\n72\n8\n73\n4\n\
            40\n0\n40\n0\n40\n0\n40\n0\n40\n1\n40\n1\n40\n1\n40\n1\n\
            10\n0\n20\n0\n30\n0\n10\n0\n20\n1000\n30\n0\n10\n1000\n20\n1000\n30\n0\n10\n1000\n20\n0\n30\n0\n";
        let design = parse_dxf(&dxf("", "", entities)).unwrap();
        let SvgGeometry::Path { points_mm } = &design.leaves[0] else {
            panic!("path expected")
        };
        let gap = |p: Point| {
            points_mm
                .windows(2)
                .map(|s| {
                    let (dx, dy) = (s[1].x - s[0].x, s[1].y - s[0].y);
                    let t = (((p.x - s[0].x) * dx + (p.y - s[0].y) * dy) / (dx * dx + dy * dy))
                        .clamp(0.0, 1.0);
                    (p.x - s[0].x - t * dx).hypot(p.y - s[0].y - t * dy)
                })
                .fold(f64::MAX, f64::min)
        };
        for i in 0..=1000 {
            let t = f64::from(i) / 1000.0;
            let curve = Point {
                x: 1000.0 * (3.0 * t * t - 2.0 * t * t * t),
                y: -3000.0 * t * (1.0 - t),
            };
            assert!(gap(curve) <= CHORD_TOLERANCE_MM, "{t} {}", gap(curve));
        }
    }

    #[test]
    fn block_inserts_apply_base_point_scale_rotation_and_location() {
        let blocks = "0\nBLOCK\n8\n0\n2\nSQUARE\n70\n0\n10\n1\n20\n1\n30\n0\n3\nSQUARE\n\
            0\nLWPOLYLINE\n8\n0\n90\n4\n70\n1\n10\n1\n20\n1\n10\n3\n20\n1\n10\n3\n20\n3\n10\n1\n20\n3\n\
            0\nENDBLK\n8\n0\n";
        let entities = "0\nINSERT\n8\n0\n2\nSQUARE\n10\n100\n20\n50\n41\n2\n42\n2\n50\n90\n\
            0\nINSERT\n8\n0\n2\nMISSING\n10\n0\n20\n0\n";
        let design = parse_dxf(&dxf("", blocks, entities)).unwrap();
        assert_eq!(design.leaves.len(), 1);
        // Base (1,1) moves to (100,50); the 2x2 square scales to 4x4 and turns 90 degrees.
        assert!(close(bounds(&design.leaves), (96.0, -54.0, 100.0, -50.0)));
        assert_eq!(
            design.warnings.messages(),
            vec!["Some block references point to missing blocks and were skipped"]
        );
    }

    #[test]
    fn off_and_frozen_layers_are_skipped_including_their_block_references() {
        // OFF is off (negative colour), FROZEN is frozen (flag 1); "0" is on.
        let tables = "0\nSECTION\n2\nTABLES\n0\nTABLE\n2\nLAYER\n70\n3\n\
            0\nLAYER\n2\n0\n70\n0\n62\n7\n6\nCONTINUOUS\n\
            0\nLAYER\n2\nOFF\n70\n0\n62\n-7\n6\nCONTINUOUS\n\
            0\nLAYER\n2\nFrozen\n70\n1\n62\n7\n6\nCONTINUOUS\n\
            0\nENDTAB\n0\nENDSEC\n";
        let blocks = "0\nBLOCK\n8\n0\n2\nB\n70\n0\n10\n0\n20\n0\n30\n0\n3\nB\n\
            0\nLINE\n8\n0\n10\n0\n20\n0\n11\n1\n21\n1\n\
            0\nLINE\n8\nOFF\n10\n0\n20\n0\n11\n2\n21\n2\n\
            0\nENDBLK\n8\n0\n";
        let entities = format!(
            "{LINE}{}{}0\nINSERT\n8\n0\n2\nB\n10\n0\n20\n0\n0\nINSERT\n8\nOFF\n2\nB\n10\n0\n20\n0\n",
            LINE.replace("8\n0\n", "8\nOFF\n"),
            LINE.replace("8\n0\n", "8\nfrozen\n"),
        );
        let input = String::from_utf8(dxf("", blocks, &entities))
            .unwrap()
            .replacen("0\nENDSEC\n", &format!("0\nENDSEC\n{tables}"), 1);
        let design = parse_dxf(input.as_bytes()).unwrap();
        // The visible line and the block's layer-0 line from the visible INSERT.
        assert_eq!(design.leaves.len(), 2);
        assert_eq!(
            design.warnings.messages(),
            vec![format!("{HIDDEN_LAYER} (4)")]
        );
        let only_hidden = String::from_utf8(dxf("", "", &LINE.replace("8\n0\n", "8\nOFF\n")))
            .unwrap()
            .replacen("0\nENDSEC\n", &format!("0\nENDSEC\n{tables}"), 1);
        assert_eq!(
            parse_dxf(only_hidden.as_bytes()),
            Err(SvgImportError::Empty)
        );
    }

    /// The same text DXF as binary (R13+: two-byte codes).
    fn binary(text: &str) -> Vec<u8> {
        let mut out = BINARY_SENTINEL.to_vec();
        let mut lines = text.lines();
        while let (Some(code), Some(value)) = (lines.next(), lines.next()) {
            let code: i16 = code.trim().parse().unwrap();
            out.extend(code.to_le_bytes());
            match code {
                10..=59 | 210..=239 => out.extend(value.parse::<f64>().unwrap().to_le_bytes()),
                60..=79 | 170..=179 | 280..=289 | 370..=389 => {
                    out.extend(value.parse::<i16>().unwrap().to_le_bytes())
                }
                90..=99 => out.extend(value.parse::<i32>().unwrap().to_le_bytes()),
                _ => {
                    out.extend(value.as_bytes());
                    out.push(0);
                }
            }
        }
        out
    }

    #[test]
    fn frozen_layers_are_skipped_in_binary_dxf_too() {
        let tables = "0\nSECTION\n2\nTABLES\n0\nTABLE\n2\nLAYER\n70\n2\n\
            0\nLAYER\n2\n0\n70\n0\n62\n7\n6\nCONTINUOUS\n\
            0\nLAYER\n2\nFrozen\n70\n1\n62\n7\n6\nCONTINUOUS\n\
            0\nENDTAB\n0\nENDSEC\n";
        let entities = format!("{LINE}{}", LINE.replace("8\n0\n", "8\nfrozen\n"));
        let text = String::from_utf8(dxf("", "", &entities)).unwrap().replacen(
            "0\nENDSEC\n",
            &format!("0\nENDSEC\n{tables}"),
            1,
        );
        let ascii = parse_dxf(text.as_bytes()).unwrap();
        let binary = parse_dxf(&binary(&text)).unwrap();
        assert_eq!(binary.leaves.len(), 1);
        assert_eq!(binary.leaves, ascii.leaves);
        assert_eq!(binary.warnings.messages(), vec![HIDDEN_LAYER.to_owned()]);
    }

    #[test]
    fn tilted_circles_import_as_the_ellipse_seen_from_above() {
        // Normal tilted 60 degrees from Z about X: the circle is squashed in Y by cos 60.
        let (sin, cos) = (60f64.to_radians().sin(), 60f64.to_radians().cos());
        let circle = format!(
            "0\nCIRCLE\n8\n0\n10\n0\n20\n0\n30\n0\n40\n10\n210\n0\n220\n{}\n230\n{cos}\n",
            -sin
        );
        let design = parse_dxf(&dxf("", "", &circle)).unwrap();
        let (x0, y0, x1, y1) = bounds(&design.leaves);
        assert!((x1 - x0 - 20.0).abs() < 0.05, "{x0} {x1}");
        assert!((y1 - y0 - 20.0 * cos).abs() < 0.05, "{y0} {y1}");
        assert!(
            design.warnings.messages().iter().any(|m| m == TILTED),
            "{:?}",
            design.warnings.messages()
        );
        // The same tilt on an ellipse squashes its minor axis the same way.
        let ellipse = format!(
            "0\nELLIPSE\n8\n0\n10\n0\n20\n0\n30\n0\n11\n10\n21\n0\n31\n0\n\
             210\n0\n220\n{}\n230\n{cos}\n40\n1\n41\n0\n42\n{}\n",
            -sin,
            std::f64::consts::TAU
        );
        let (x0, y0, x1, y1) = bounds(&parse_dxf(&dxf("", "", &ellipse)).unwrap().leaves);
        assert!((x1 - x0 - 20.0).abs() < 0.05, "{x0} {x1}");
        assert!((y1 - y0 - 20.0 * cos).abs() < 0.05, "{y0} {y1}");
        // Edge-on, a circle draws nothing from above and is skipped with a note.
        let edge_on = "0\nCIRCLE\n8\n0\n10\n0\n20\n0\n30\n0\n40\n10\n210\n1\n220\n0\n230\n0\n";
        assert_eq!(parse_dxf(&dxf("", "", edge_on)), Err(SvgImportError::Empty));
    }

    #[test]
    fn a_3d_polyline_keeps_its_world_coordinates_whatever_its_extrusion() {
        // Flag 8 = 3D polyline; its vertices are world points, so the tilted
        // extrusion must not squash or mirror them.
        let polyline = "0\nPOLYLINE\n8\n0\n66\n1\n70\n8\n210\n0\n220\n-0.8\n230\n0.6\n\
            0\nVERTEX\n8\n0\n10\n0\n20\n0\n30\n0\n70\n32\n\
            0\nVERTEX\n8\n0\n10\n10\n20\n20\n30\n0\n70\n32\n\
            0\nSEQEND\n8\n0\n";
        let design = parse_dxf(&dxf("", "", polyline)).unwrap();
        assert!(close(bounds(&design.leaves), (0.0, -20.0, 10.0, 0.0)));
        assert!(design.warnings.messages().is_empty());
    }

    #[test]
    fn huge_arrays_of_empty_blocks_are_refused_quickly() {
        let blocks =
            "0\nBLOCK\n8\n0\n2\nEMPTY\n70\n0\n10\n0\n20\n0\n30\n0\n3\nEMPTY\n0\nENDBLK\n8\n0\n";
        let entities = format!(
            "{LINE}0\nINSERT\n8\n0\n2\nEMPTY\n10\n0\n20\n0\n70\n32767\n71\n32767\n44\n1\n45\n1\n"
        );
        let started = std::time::Instant::now();
        assert_eq!(
            parse_dxf(&dxf("", blocks, &entities)),
            Err(SvgImportError::TooLarge)
        );
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
    }

    #[test]
    fn unsupported_entities_are_counted_not_refused() {
        let entities = format!(
            "{LINE}0\nTEXT\n8\n0\n10\n0\n20\n0\n40\n2\n1\nHello\n0\nTEXT\n8\n0\n10\n0\n20\n0\n40\n2\n1\nWorld\n"
        );
        let design = parse_dxf(&dxf("", "", &entities)).unwrap();
        assert_eq!(design.leaves.len(), 1);
        assert_eq!(design.warnings.messages(), vec![format!("{TEXT} (2)")]);
        let only_text = "0\nTEXT\n8\n0\n10\n0\n20\n0\n40\n2\n1\nHello\n";
        assert_eq!(
            parse_dxf(&dxf("", "", only_text)),
            Err(SvgImportError::Empty)
        );
        assert_eq!(parse_dxf(b"not a dxf"), Err(SvgImportError::Invalid));
    }
}
