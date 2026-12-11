//! Independently retained disconnected outlines: closed contours, or the open
//! strokes of single-line text.
use crate::curves::{
    self, CurveBounds, CurveError, CurveGeometry, CurveProcessingPolyline, CurveSegment,
    CurveTransform,
};
use crate::model::Point;
use serde::{Deserialize, Serialize};
pub const MAX_CONTOURS: usize = 2048;
pub const MAX_OUTLINE_SEGMENTS: usize = 32768;
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutlineContour {
    pub start: Point,
    pub segments: Vec<CurveSegment>,
    pub closed: bool,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompoundOutline {
    pub contours: Vec<OutlineContour>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompiledContour {
    pub contour_index: u32,
    pub emitted_points: Vec<Point>,
    pub outline_length_mm: f64,
    pub curve_approximation: Option<crate::curves::CurveApproximation>,
    /// Whether the source contour was a hole, recorded when the bed edge cut
    /// an enclosing contour open, so its nesting can no longer be traced.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_hole: Option<bool>,
}
impl OutlineContour {
    pub fn canonical_source_geometry(&self) -> CurveGeometry {
        CurveGeometry {
            start: self.start,
            segments: self.segments.clone(),
        }
    }
    /// The segments, with the closing line a closed contour draws back to its start.
    fn closed_segments(&self) -> impl Iterator<Item = CurveSegment> + '_ {
        let closing = (self.closed && self.segments.last().is_some_and(|s| s.to() != self.start))
            .then_some(CurveSegment::Line { to: self.start });
        self.segments.iter().cloned().chain(closing)
    }
    fn geometry(&self) -> CurveGeometry {
        CurveGeometry {
            start: self.start,
            segments: self.closed_segments().collect(),
        }
    }
    pub fn independent_processing_polyline(
        &self,
        transform: CurveTransform,
    ) -> Result<CurveProcessingPolyline, CurveError> {
        curves::processing_polyline_contour(&self.geometry(), transform, ADAPTIVE)
    }
}
fn finite(p: Point) -> bool {
    p.x.is_finite() && p.y.is_finite()
}
fn union(a: CurveBounds, b: CurveBounds) -> Result<CurveBounds, CurveError> {
    let x = a.x.min(b.x);
    let y = a.y.min(b.y);
    let w = (a.x + a.width).max(b.x + b.width) - x;
    let h = (a.y + a.height).max(b.y + b.height) - y;
    if ![x, y, w, h].into_iter().all(f64::is_finite) {
        return Err(CurveError::Arithmetic);
    }
    Ok(CurveBounds {
        x,
        y,
        width: w,
        height: h,
    })
}
impl CompoundOutline {
    /// Whether every contour is closed, so the outline has an inside to fill;
    /// single-line text draws open strokes.
    pub fn is_closed(&self) -> bool {
        self.contours.iter().all(|c| c.closed)
    }
    pub fn validate(&self) -> Result<(), CurveError> {
        if self.contours.is_empty() || self.contours.len() > MAX_CONTOURS {
            return Err(CurveError::ResourceLimit);
        }
        let mut count = 0usize;
        for c in &self.contours {
            count = count
                .checked_add(c.segments.len())
                .ok_or(CurveError::ResourceLimit)?;
            if count > MAX_OUTLINE_SEGMENTS {
                return Err(CurveError::ResourceLimit);
            }
            if c.segments.is_empty() || !finite(c.start) {
                return Err(CurveError::InvalidGeometry);
            }
            let mut from = c.start;
            for s in &c.segments {
                let ok = match s {
                    CurveSegment::Line { to } => finite(*to),
                    CurveSegment::Quadratic { control, to } => finite(*control) && finite(*to),
                    CurveSegment::Cubic {
                        control1,
                        control2,
                        to,
                    } => finite(*control1) && finite(*control2) && finite(*to),
                    CurveSegment::Arc { .. } => {
                        curves::arc_validate(s, from)?;
                        true
                    }
                };
                if !ok {
                    return Err(CurveError::Arithmetic);
                }
                from = s.to();
            }
        }
        Ok(())
    }
    pub fn analytic_bounds(&self, transform: CurveTransform) -> Result<CurveBounds, CurveError> {
        self.validate()?;
        self.validated_bounds(transform)
    }
    fn validated_bounds(&self, transform: CurveTransform) -> Result<CurveBounds, CurveError> {
        transform.validate()?;
        let mut bounds = None;
        for c in &self.contours {
            let b = curves::contour_bounds(c.start, c.closed_segments(), transform)?;
            bounds = Some(match bounds {
                None => b,
                Some(a) => union(a, b)?,
            });
        }
        bounds.ok_or(CurveError::InvalidGeometry)
    }
    pub fn world_layout_contours(
        &self,
        transform: CurveTransform,
    ) -> Result<Vec<Vec<Point>>, CurveError> {
        self.analytic_bounds(transform)?;
        let mut total = 0usize;
        let mut result = Vec::with_capacity(self.contours.len());
        for c in &self.contours {
            let mut local = Vec::new();
            curves::layout_contour(c.start, c.closed_segments(), Some(&mut local))?;
            total = total
                .checked_add(local.len())
                .ok_or(CurveError::ResourceLimit)?;
            if total > curves::MAX_DOCUMENT_LAYOUT_POINTS {
                return Err(CurveError::ResourceLimit);
            }
            result.push(
                local
                    .into_iter()
                    .map(|p| transform.apply(p))
                    .collect::<Result<_, _>>()?,
            );
        }
        Ok(result)
    }
    /// The number of points `world_layout_contours` makes, with the same
    /// errors, without building them.
    pub fn layout_point_count(&self) -> Result<usize, CurveError> {
        self.validate()?;
        self.validated_bounds(CurveTransform::default())?;
        let mut total = 0usize;
        for c in &self.contours {
            total = total
                .checked_add(curves::layout_contour(c.start, c.closed_segments(), None)?.0)
                .ok_or(CurveError::ResourceLimit)?;
            if total > curves::MAX_DOCUMENT_LAYOUT_POINTS {
                return Err(CurveError::ResourceLimit);
            }
        }
        Ok(total)
    }
    pub fn svg_path(&self, transform: CurveTransform) -> Result<String, CurveError> {
        self.validate()?;
        let mut out = String::new();
        for c in &self.contours {
            let p = transform.apply(c.start)?;
            out.push_str(&format!("M{} {}", p.x, p.y));
            let mut from = c.start;
            for s in &c.segments {
                match s {
                    CurveSegment::Arc { .. } => out.push_str(&s.svg_command(from, transform)?),
                    CurveSegment::Line { to } => {
                        let p = transform.apply(*to)?;
                        out.push_str(&format!(" L{} {}", p.x, p.y));
                    }
                    CurveSegment::Quadratic { control, to } => {
                        let q = transform.apply(*control)?;
                        let p = transform.apply(*to)?;
                        out.push_str(&format!(" Q{} {} {} {}", q.x, q.y, p.x, p.y));
                    }
                    CurveSegment::Cubic {
                        control1,
                        control2,
                        to,
                    } => {
                        let a = transform.apply(*control1)?;
                        let b = transform.apply(*control2)?;
                        let p = transform.apply(*to)?;
                        out.push_str(&format!(
                            " C{} {} {} {} {} {}",
                            a.x, a.y, b.x, b.y, p.x, p.y
                        ));
                    }
                }
                from = s.to();
            }
            out.push_str(if c.closed { " Z " } else { " " });
        }
        Ok(out.trim_end().into())
    }
}
/// Glyph outlines are many small curves: sample each only as finely as needed.
const ADAPTIVE: curves::CurveSamplingPolicy = curves::CurveSamplingPolicy::AdaptiveV1;
pub fn processing_polylines(
    outline: &CompoundOutline,
    transform: CurveTransform,
) -> Result<Vec<CurveProcessingPolyline>, CurveError> {
    outline.validate()?;
    let mut total = 0usize;
    outline
        .contours
        .iter()
        .map(|c| {
            let sampled = curves::processing_polyline_contour(&c.geometry(), transform, ADAPTIVE)?;
            total += sampled.points_mm.len();
            if total > curves::MAX_PROCESSING_POINTS {
                return Err(CurveError::ResourceLimit);
            }
            Ok(sampled)
        })
        .collect()
}
/// The union of several filled outlines, each filled nonzero on its own, so
/// overlaps between parts merge whichever way their contours wind. Curves are
/// kept as curves.
pub fn weld(parts: &[CompoundOutline]) -> Result<CompoundOutline, CurveError> {
    use crate::path_ops::{BooleanOperation, combine, outline_path};
    let paths = parts
        .iter()
        .map(|part| outline_path(part, CurveTransform::default()))
        .collect::<Result<Vec<_>, _>>()?;
    let welded = combine(&paths, BooleanOperation::Union)?.remove(0);
    welded.validate()?;
    Ok(welded)
}
#[cfg(test)]
mod tests {
    use super::*;
    fn p(x: f64, y: f64) -> Point {
        Point { x, y }
    }
    #[test]
    fn all_line_closure_once_and_disconnected() {
        let c = OutlineContour {
            start: p(0., 0.),
            segments: vec![
                CurveSegment::Line { to: p(10., 0.) },
                CurveSegment::Line { to: p(10., 10.) },
            ],
            closed: true,
        };
        let mut explicit = c.clone();
        explicit.segments.push(CurveSegment::Line { to: c.start });
        let a = processing_polylines(
            &CompoundOutline {
                contours: vec![c.clone(), c],
            },
            CurveTransform::default(),
        )
        .unwrap();
        let b = processing_polylines(
            &CompoundOutline {
                contours: vec![explicit],
            },
            CurveTransform::default(),
        )
        .unwrap();
        assert_eq!(a.len(), 2);
        assert_eq!(a[0].points_mm, b[0].points_mm);
        assert_eq!(a[0].points_mm.len(), 4);
        assert_eq!(a[0].points_mm.first(), a[0].points_mm.last());
    }
    #[test]
    fn closed_curve_math_and_control_bounds() {
        let c = OutlineContour {
            start: p(10., 10.),
            segments: vec![CurveSegment::Quadratic {
                control: p(30., 50.),
                to: p(50., 10.),
            }],
            closed: true,
        };
        let o = CompoundOutline { contours: vec![c] };
        let b = o.analytic_bounds(CurveTransform::default()).unwrap();
        assert_eq!((b.x, b.y, b.width, b.height), (10., 10., 40., 20.));
        let points = processing_polylines(&o, CurveTransform::default()).unwrap();
        assert_eq!(points[0].points_mm.len(), 66);
        assert_eq!(points[0].points_mm[32], p(30., 30.));
        assert!(
            o.svg_path(CurveTransform::default())
                .unwrap()
                .ends_with('Z')
        );
    }
    #[test]
    fn weld_merges_parts_whichever_way_they_wind() {
        let square = |x: f64, clockwise: bool| {
            let mut corners = vec![p(x + 10., 0.), p(x + 10., 10.), p(x, 10.)];
            if clockwise {
                corners.reverse();
            }
            CompoundOutline {
                contours: vec![OutlineContour {
                    start: p(x, 0.),
                    segments: corners
                        .into_iter()
                        .map(|to| CurveSegment::Line { to })
                        .collect(),
                    closed: true,
                }],
            }
        };
        let welded = weld(&[square(0., false), square(5., true)]).unwrap();
        assert_eq!(welded.contours.len(), 1);
        let b = welded.analytic_bounds(CurveTransform::default()).unwrap();
        assert_eq!((b.x, b.y, b.width, b.height), (0., 0., 15., 10.));
        let apart = weld(&[square(0., false), square(20., true)]).unwrap();
        assert_eq!(apart.contours.len(), 2);
        assert!(weld(&[]).is_err());
    }
    #[test]
    fn processing_cap_is_aggregate() {
        // Sharp curves take the full 256 steps each, one point over the cap.
        let c = OutlineContour {
            start: p(1., 1.),
            segments: vec![
                CurveSegment::Quadratic {
                    control: p(2., 1000.),
                    to: p(4., 1.)
                };
                crate::curves::MAX_PROCESSING_POINTS / 256
            ],
            closed: true,
        };
        let o = CompoundOutline { contours: vec![c] };
        assert_eq!(
            processing_polylines(&o, CurveTransform::default()),
            Err(CurveError::ResourceLimit)
        );
        let malformed = CompoundOutline {
            contours: vec![OutlineContour {
                start: p(1., 1.),
                segments: vec![],
                closed: true,
            }],
        };
        assert!(malformed.validate().is_err());
    }
    /// Counting must give exactly the points, and the errors, flattening gives.
    #[test]
    fn layout_point_count_matches_flattening() {
        fn check(o: &CompoundOutline) -> bool {
            let flat = o
                .world_layout_contours(CurveTransform::default())
                .map(|c| c.iter().map(Vec::len).sum::<usize>());
            assert_eq!(o.layout_point_count(), flat, "{o:?}");
            for c in &o.contours {
                let g = c.geometry();
                assert_eq!(
                    curves::layout_point_count(&g),
                    curves::layout_polyline(&g).map(|p| p.len())
                );
            }
            flat.is_ok()
        }
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 11) as f64 / (1u64 << 53) as f64
        };
        let mut ok = 0;
        for _ in 0..3000 {
            let scale = [1e-4, 0.01, 1.0, 30.0, 1e5][(next() * 5.0) as usize];
            let point = |next: &mut dyn FnMut() -> f64, from: Point| {
                if next() < 0.15 {
                    from // coincident controls
                } else {
                    p((next() - 0.5) * scale, (next() - 0.5) * scale)
                }
            };
            let mut contours = vec![];
            for _ in 0..1 + (next() * 3.0) as usize {
                let start = point(&mut next, p(0., 0.));
                let mut from = start;
                let mut segments = vec![];
                for _ in 0..1 + (next() * 6.0) as usize {
                    let s = match (next() * 4.0) as usize {
                        0 => CurveSegment::Line {
                            to: point(&mut next, from),
                        },
                        1 => CurveSegment::Quadratic {
                            control: point(&mut next, from),
                            to: point(&mut next, from),
                        },
                        2 => CurveSegment::Cubic {
                            control1: point(&mut next, from),
                            control2: point(&mut next, from),
                            to: point(&mut next, from),
                        },
                        _ => {
                            let (rx, ry, rot) = (scale * next(), scale * next(), next() * 6.0);
                            let axis_u = p(rx * rot.cos(), rx * rot.sin());
                            let axis_v = p(-ry * rot.sin(), ry * rot.cos());
                            let (start_angle, sweep_angle) =
                                ((next() - 0.5) * 12.0, (next() - 0.5) * 12.0);
                            let at = |a: f64| {
                                let (s, c) = a.sin_cos();
                                p(
                                    axis_u.x.mul_add(c, axis_v.x * s),
                                    axis_u.y.mul_add(c, axis_v.y * s),
                                )
                            };
                            let center = p(from.x - at(start_angle).x, from.y - at(start_angle).y);
                            let end = at(start_angle + sweep_angle);
                            CurveSegment::Arc {
                                center,
                                axis_u,
                                axis_v,
                                start_angle,
                                sweep_angle,
                                to: p(center.x + end.x, center.y + end.y),
                            }
                        }
                    };
                    from = s.to();
                    segments.push(s);
                }
                contours.push(OutlineContour {
                    start,
                    segments,
                    closed: next() < 0.5,
                });
            }
            ok += check(&CompoundOutline { contours }) as usize;
        }
        assert!(ok > 1000, "{ok}");
        let fonts = crate::text::FontRegistry::standard();
        for font in fonts.list().iter().take(8) {
            for size in [2.0, 24.0, 300.0] {
                let spec = crate::text::TextSpec::new("Hag8 Q@&%, ok", font.clone(), size);
                assert!(check(&fonts.shape(&spec).unwrap().outline));
            }
        }
    }
}
