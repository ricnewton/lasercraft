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
const EDGE_ON: &str = "Shapes standing edge-on to the top view were skipped";

/// Parse model-space geometry, expanding block references. Unsupported entities are
/// skipped with a note; only an unreadable file or exceeded limits refuse the import.
pub fn parse_dxf(bytes: &[u8]) -> Result<SvgDesignCandidate, SvgImportError> {
    if bytes.len() > MAX_DXF_BYTES {
        return Err(SvgImportError::TooLarge);
    }
    let drawing =
        Drawing::load(&mut std::io::Cursor::new(bytes)).map_err(|_| SvgImportError::Invalid)?;
    let mut import = DxfImport {
        blocks: drawing.blocks().map(|b| (b.name.as_str(), b)).collect(),
        hidden_layers: drawing
            .layers()
            .filter(|layer| !layer.is_layer_on)
            .map(|layer| layer.name.to_uppercase())
            .chain(frozen_layers(bytes))
            .collect(),
        warnings: ImportWarnings::default(),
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
        leaf_operations: Default::default(),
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

/// Upper-cased names of frozen layers. The dxf crate drops the LAYER flags (code 70,
/// bit 1 = frozen), so the file's code pairs are scanned for them.
fn frozen_layers(bytes: &[u8]) -> Vec<String> {
    let mut frozen = Vec::new();
    let (mut in_layer, mut name, mut flags) = (false, String::new(), 0);
    let mut pair = |code: i32, value: &str| match code {
        0 => {
            if in_layer && flags & 1 != 0 {
                frozen.push(name.to_uppercase());
            }
            (in_layer, flags) = (value == "LAYER", 0);
            name.clear();
        }
        2 if in_layer => value.clone_into(&mut name),
        70 if in_layer => flags = value.parse().unwrap_or(0),
        _ => {}
    };
    if let Some(body) = bytes.strip_prefix(BINARY_SENTINEL) {
        binary_pairs(body, &mut pair);
    } else {
        let text = String::from_utf8_lossy(bytes);
        let mut lines = text.lines().map(str::trim);
        while let (Some(code), Some(value)) = (lines.next(), lines.next()) {
            pair(code.parse().unwrap_or(-1), value);
        }
    }
    frozen
}

const BINARY_SENTINEL: &[u8] = b"AutoCAD Binary DXF\r\n\x1a\0";

/// Feed the text and short-integer code pairs of a binary DXF to `pair`, stopping at the
/// end or at the first malformed pair. R13 and later write two-byte codes.
fn binary_pairs(mut body: &[u8], pair: &mut impl FnMut(i32, &str)) -> Option<()> {
    fn take<'b>(body: &mut &'b [u8], n: usize) -> Option<&'b [u8]> {
        let (head, rest) = body.split_at_checked(n)?;
        *body = rest;
        Some(head)
    }
    let short = |b: &[u8]| i16::from_le_bytes([b[0], b[1]]);
    let wide = body.starts_with(&[0, 0]);
    loop {
        let code = match *take(&mut body, if wide { 2 } else { 1 })? {
            [low, high] => i32::from(short(&[low, high])),
            [255] => i32::from(short(take(&mut body, 2)?)),
            [code] => i32::from(code),
            _ => return None,
        };
        let size = match dxf::ExpectedType::new(code)? {
            dxf::ExpectedType::Str => {
                let end = body.iter().position(|&b| b == 0)?;
                pair(
                    code,
                    &String::from_utf8_lossy(&take(&mut body, end + 1)?[..end]),
                );
                continue;
            }
            dxf::ExpectedType::Short => {
                pair(code, &short(take(&mut body, 2)?).to_string());
                continue;
            }
            dxf::ExpectedType::Boolean if wide => 1,
            dxf::ExpectedType::Boolean => 2,
            dxf::ExpectedType::Integer => 4,
            dxf::ExpectedType::Long | dxf::ExpectedType::Double => 8,
            dxf::ExpectedType::Binary => 1 + usize::from(*body.first()?),
        };
        take(&mut body, size)?;
    }
}

fn point(p: &dxf::Point) -> Point {
    Point { x: p.x, y: p.y }
}

/// The unit normal of an extrusion direction, if it has one.
fn unit(normal: &Vector) -> Option<[f64; 3]> {
    let length = (normal.x * normal.x + normal.y * normal.y + normal.z * normal.z).sqrt();
    (length.is_finite() && length > 0.0)
        .then(|| [normal.x / length, normal.y / length, normal.z / length])
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

/// 2D entities live in their object coordinate system, whose axes follow from the
/// extrusion direction by the DXF arbitrary axis algorithm and which sits `elevation`
/// along it. Seen from above it projects onto XY; `None` when it is edge-on.
fn ocs(normal: &Vector, elevation: f64) -> Option<Affine> {
    let n = unit(normal)?;
    let world = if n[0].abs() < 1.0 / 64.0 && n[1].abs() < 1.0 / 64.0 {
        [0.0, 1.0, 0.0]
    } else {
        [0.0, 0.0, 1.0]
    };
    let x = cross(world, n);
    let length = x[0].hypot(x[1]).hypot(x[2]);
    let x = x.map(|v| v / length);
    let y = cross(n, x);
    let affine = Affine {
        a: x[0],
        b: x[1],
        c: y[0],
        d: y[1],
        e: elevation * n[0],
        f: elevation * n[1],
    };
    // Nearly edge-on planes would cut as slivers far thinner than the beam.
    (n[2].abs() > 1e-6).then_some(affine)
}

impl<'a> DxfImport<'a> {
    /// Charge one unit of work: every entity and every block placement counts, so arrays
    /// of empty blocks cannot loop unbounded.
    fn visit(&mut self) -> Result<(), SvgImportError> {
        self.visits += 1;
        if self.visits > MAX_ENTITY_VISITS {
            return Err(SvgImportError::TooLarge);
        }
        Ok(())
    }

    /// `affine` after the entity's object coordinate system, or `None` with a note.
    fn plane(&mut self, affine: Affine, normal: &Vector, elevation: f64) -> Option<Affine> {
        let placed = ocs(normal, elevation).and_then(|ocs| affine.compose(ocs).ok());
        if placed.is_none() {
            self.warnings.note(EDGE_ON);
        }
        placed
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
                self.plane(affine, &circle.normal, circle.center.z)
                    .map(|affine| (start, arc_segments(c, u, v, 0.0, TAU, Some(start)), affine))
            }
            EntityType::Arc(arc) => {
                let (c, r) = (point(&arc.center), arc.radius);
                let (u, v) = (Point { x: r, y: 0.0 }, Point { x: 0.0, y: r });
                let start = arc.start_angle.to_radians();
                let sweep = match (arc.end_angle - arc.start_angle).rem_euclid(360.0) {
                    0.0 => TAU,
                    degrees => degrees.to_radians(),
                };
                self.plane(affine, &arc.normal, arc.center.z).map(|affine| {
                    (
                        arc_start(c, u, v, start),
                        arc_segments(c, u, v, start, sweep, None),
                        affine,
                    )
                })
            }
            EntityType::Ellipse(ellipse) => {
                let c = point(&ellipse.center);
                let u = Point {
                    x: ellipse.major_axis.x,
                    y: ellipse.major_axis.y,
                };
                // Centre and axes are in world space: the minor axis is the normal crossed
                // with the major axis, and both are seen from above.
                let Some(n) = unit(&ellipse.normal).filter(|n| n[2].abs() > 1e-6) else {
                    self.warnings.note(EDGE_ON);
                    return Ok(());
                };
                let (m, ratio) = (&ellipse.major_axis, ellipse.minor_axis_ratio);
                let minor = cross(n, [m.x, m.y, m.z]);
                let v = Point {
                    x: minor[0] * ratio,
                    y: minor[1] * ratio,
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
                let elevation = entity.common.elevation;
                bulge_polyline(&vertices, polyline.is_closed()).and_then(|(start, segments)| {
                    self.plane(affine, &polyline.extrusion_direction, elevation)
                        .map(|affine| (start, segments, affine))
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
                bulge_polyline(&vertices, polyline.is_closed()).and_then(|(start, segments)| {
                    if world {
                        return Some((start, segments, affine));
                    }
                    self.plane(affine, &polyline.normal, polyline.location.z)
                        .map(|affine| (start, segments, affine))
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
        let Some(affine) = self.plane(affine, &insert.extrusion_direction, insert.location.z)
        else {
            return Ok(());
        };
        let rows = insert.row_count.max(1) as usize;
        let columns = insert.column_count.max(1) as usize;
        for row in 0..rows {
            for column in 0..columns {
                self.visit()?;
                let placed = affine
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
    /// The binary DXF (R13 and later) form of an ASCII DXF.
    fn binary(ascii: &str) -> Vec<u8> {
        let mut out = BINARY_SENTINEL.to_vec();
        let mut lines = ascii.lines();
        while let (Some(code), Some(value)) = (lines.next(), lines.next()) {
            let code: i16 = code.trim().parse().unwrap();
            out.extend(code.to_le_bytes());
            match dxf::ExpectedType::new(code.into()).unwrap() {
                dxf::ExpectedType::Str => out.extend(value.bytes().chain([0])),
                dxf::ExpectedType::Short => out.extend(value.parse::<i16>().unwrap().to_le_bytes()),
                dxf::ExpectedType::Integer => {
                    out.extend(value.parse::<i32>().unwrap().to_le_bytes())
                }
                dxf::ExpectedType::Double => {
                    out.extend(value.parse::<f64>().unwrap().to_le_bytes())
                }
                dxf::ExpectedType::Boolean => out.push(value.parse().unwrap()),
                _ => unreachable!(),
            }
        }
        out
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
        // The same drawing saved as binary DXF keeps its frozen layer hidden too.
        for bytes in [input.as_bytes().to_vec(), binary(&input)] {
            let design = parse_dxf(&bytes).unwrap();
            // The visible line and the block's layer-0 line from the visible INSERT.
            assert_eq!(design.leaves.len(), 2);
            assert_eq!(
                design.warnings.messages(),
                vec![format!("{HIDDEN_LAYER} (4)")]
            );
        }
        let only_hidden = String::from_utf8(dxf("", "", &LINE.replace("8\n0\n", "8\nOFF\n")))
            .unwrap()
            .replacen("0\nENDSEC\n", &format!("0\nENDSEC\n{tables}"), 1);
        assert_eq!(
            parse_dxf(only_hidden.as_bytes()),
            Err(SvgImportError::Empty)
        );
    }

    #[test]
    fn tilted_and_mirrored_planes_are_seen_from_above() {
        // A radius 10 circle, 5 up a plane tilted about X (normal 0, 0.6, 0.8): its
        // OCS Y axis is (0, 0.8, -0.6), so it looks 20 x 16, centred 3 up in Y.
        let tilted = "0\nCIRCLE\n8\n0\n10\n0\n20\n0\n30\n5\n40\n10\n210\n0\n220\n0.6\n230\n0.8\n";
        let design = parse_dxf(&dxf("", "", tilted)).unwrap();
        assert!(close(bounds(&design.leaves), (-10.0, -11.0, 10.0, 5.0)));
        // A world-space ellipse on that plane: its minor axis is (0, 8, -6) / 2.
        let ellipse = "0\nELLIPSE\n8\n0\n10\n0\n20\n0\n11\n10\n21\n0\n\
            210\n0\n220\n0.6\n230\n0.8\n40\n0.5\n41\n0\n42\n6.283185307179586\n";
        let design = parse_dxf(&dxf("", "", ellipse)).unwrap();
        assert!(close(bounds(&design.leaves), (-10.0, -4.0, 10.0, 4.0)));
        // A -Z extrusion mirrors X.
        let mirrored = "0\nCIRCLE\n8\n0\n10\n10\n20\n0\n40\n10\n210\n0\n220\n0\n230\n-1\n";
        let design = parse_dxf(&dxf("", "", mirrored)).unwrap();
        assert!(close(bounds(&design.leaves), (-20.0, -10.0, 0.0, 10.0)));
        // A circle standing edge-on is skipped with a note, not imported or refused.
        let edge_on =
            format!("{LINE}0\nCIRCLE\n8\n0\n10\n0\n20\n0\n40\n10\n210\n1\n220\n0\n230\n0\n");
        let design = parse_dxf(&dxf("", "", &edge_on)).unwrap();
        assert_eq!(design.leaves.len(), 1);
        assert_eq!(design.warnings.messages(), vec![EDGE_ON]);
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
