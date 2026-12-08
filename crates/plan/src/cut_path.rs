//! Kerf offset, overcut and tabs for closed outlines (xTool Studio's Cut
//! options; Score has only the kerf offset), and the concentric loops of
//! Offset Fill. Open outlines keep their planned points unchanged. Polygon offsetting is `i_overlay`'s,
//! which merges, splits and drops offset fronts where they meet.
use crate::engraving_geometry::{self, contains_point};
use crate::job::PlanarJobError;
use crate::material_context::{FillSettings, OffsetDirection};
use crate::model::{CutOptions, Point, TabPlacement};
use crate::processing::{ProcessingError, ProcessingItem};
use crate::score::PlanarTranslation;
use crate::score::quantize;
use crate::vector_fill::{self, FillError, FillItem, FillMove, FillPhase};
use i_overlay::core::fill_rule::FillRule;
use i_overlay::float::simplify::SimplifyShape;
use i_overlay::mesh::float::outline::offset::OutlineOffset;
use i_overlay::mesh::float::style::{LineJoin, OutlineStyle};

/// Sharper corners than this miter ratio are bevelled, so an offset never
/// throws a corner point far from the outline.
const MITER_LIMIT: f64 = 4.0;
const EPSILON: f64 = 1e-9;

/// One G1 destination; `tab` marks a stretch cut at the tab power.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct CutStep {
    pub point: Point,
    pub tab: bool,
}

/// The start point and the moves of one pass over an outline.
#[derive(Debug)]
pub(crate) struct CutPath {
    pub start: Point,
    pub steps: Vec<CutStep>,
}

pub(crate) fn closed(points: &[Point]) -> bool {
    points.len() >= 4 && points.first() == points.last()
}

/// The pass of `points` that `item` cuts, with its Cut options applied.
/// Refuses a kerf offset that makes the outline vanish or split apart.
pub(crate) fn cut_path(
    item: &ProcessingItem,
    contour_index: Option<u32>,
    points: &[Point],
) -> Result<CutPath, PlanarJobError> {
    let invalid = || PlanarJobError::Processing(ProcessingError::InvalidDocument);
    let start = *points.first().ok_or_else(invalid)?;
    let options = &item.settings.cut_options;
    let plain = || CutPath {
        start,
        steps: points[1..]
            .iter()
            .map(|&point| CutStep { point, tab: false })
            .collect(),
    };
    if !options.active() || !closed(points) {
        return Ok(plain());
    }
    if !(options.kerf_enabled && options.kerf_distance_mm != 0.0) {
        return Ok(walk(points, options)?.unwrap_or_else(plain));
    }
    let area = twice_area(points);
    if area == 0.0 || !area.is_finite() {
        return Err(invalid());
    }
    let outward = if is_hole(item, contour_index, start) {
        -options.kerf_distance_mm
    } else {
        options.kerf_distance_mm
    };
    // Offset the outline as a filled polygon (positive area): outward grows
    // it, inward shrinks it. One shape must remain; any holes an outward
    // offset closes off are material that is cut away anyway.
    let mut polygon = path(points);
    if area < 0.0 {
        polygon.reverse();
    }
    let too_large = || PlanarJobError::KerfTooLarge {
        object_id: item.source.id(),
    };
    let shapes = [polygon].outline(&style(outward));
    let [shape] = shapes.as_slice() else {
        return Err(too_large());
    };
    let mut outline = shape
        .first()
        .and_then(|contour| ring(contour))
        .ok_or_else(too_large)?;
    if area < 0.0 {
        outline.reverse();
    }
    // Start the cut where the outline starts.
    let nearest = (0..outline.len() - 1)
        .min_by(|&i, &j| {
            let d = |p: Point| (p.x - start.x).hypot(p.y - start.y);
            d(outline[i]).total_cmp(&d(outline[j]))
        })
        .unwrap_or(0);
    outline.pop();
    outline.rotate_left(nearest);
    outline.push(outline[0]);
    walk(&outline, options)?.ok_or_else(too_large)
}

/// Miter joins, bevelled past `MITER_LIMIT`, offsetting by `outward` mm.
fn style(outward: f64) -> OutlineStyle<f64> {
    OutlineStyle::new(outward).line_join(LineJoin::Miter(2.0 * (1.0 / MITER_LIMIT).asin()))
}

/// A closed contour as an `i_overlay` path, without the repeated end point.
fn path(points: &[Point]) -> Vec<[f64; 2]> {
    points[..points.len() - 1]
        .iter()
        .map(|p| [p.x, p.y])
        .collect()
}

/// An `i_overlay` contour quantized and closed, clockwise on screen (a
/// positive shoelace area). `None` when quantizing leaves no area.
fn ring(contour: &[[f64; 2]]) -> Option<Vec<Point>> {
    let mut points = contour
        .iter()
        .map(|&[x, y]| {
            Some(Point {
                x: quantize(x).ok()?,
                y: quantize(y).ok()?,
            })
        })
        .collect::<Option<Vec<_>>>()?;
    points.dedup();
    while points.len() > 1 && points.first() == points.last() {
        points.pop();
    }
    points.push(*points.first()?);
    let area = twice_area(&points);
    if points.len() < 4 || area == 0.0 {
        return None;
    }
    if area < 0.0 {
        points.reverse();
    }
    Some(points)
}

fn twice_area(points: &[Point]) -> f64 {
    points
        .windows(2)
        .map(|e| e[0].x * e[1].y - e[1].x * e[0].y)
        .sum()
}

/// A contour inside an odd number of the object's other closed contours is a hole.
fn is_hole(item: &ProcessingItem, contour_index: Option<u32>, point: Point) -> bool {
    let Some(contours) = &item.contours else {
        return false;
    };
    if let Some(hole) = contours
        .iter()
        .find(|c| Some(c.contour_index) == contour_index)
        .and_then(|c| c.source_hole)
    {
        return hole;
    }
    is_hole_among(
        contours
            .iter()
            .map(|c| (c.contour_index, c.emitted_points.as_slice())),
        contour_index,
        point,
    )
}

/// Whether `point` of contour `index` lies inside an odd number of the other
/// closed contours.
pub(crate) fn is_hole_among<'a>(
    contours: impl Iterator<Item = (u32, &'a [Point])>,
    index: Option<u32>,
    point: Point,
) -> bool {
    contours
        .filter(|&(i, points)| Some(i) != index && closed(points))
        .filter(|&(_, points)| contains_point(points, point))
        .count()
        % 2
        == 1
}

/// Offset Fill (Studio): concentric closed loops one line pitch apart. Ring
/// `k` is the whole region (holes included) offset inward by `k` pitches, so
/// fronts round holes merge and split as the material between them allows,
/// until nothing is left. Every loop runs clockwise on screen, starting at
/// its top-left vertex. Inside to Outside ends on the outline itself; Outside
/// to Inside starts on it.
pub(crate) fn offset_fill(
    shape: &crate::model::Shape,
    settings: &FillSettings,
    translation: PlanarTranslation,
) -> Result<FillItem, FillError> {
    vector_fill::check_settings(settings, translation)?;
    let region = engraving_geometry::engraving_region(
        shape,
        settings.engraving_style,
        settings.outline_width_mm,
    )?;
    let contours = engraving_geometry::region_contours(&region)?
        .into_iter()
        .map(|contour| {
            let mut points = contour
                .iter()
                .map(|p| {
                    Ok(Point {
                        x: quantize(p.x - translation.x_offset_mm)?,
                        y: quantize(p.y - translation.y_offset_mm)?,
                    })
                })
                .collect::<Result<Vec<_>, crate::score::ScoreError>>()
                .map_err(|_| FillError::Arithmetic)?;
            points.dedup();
            if !closed(&points) {
                return Err(FillError::Geometry);
            }
            Ok(points)
        })
        .collect::<Result<Vec<_>, _>>()?;
    // The region as the scan fill sees it (nonzero winding), outer contours
    // with a positive area and holes negative, as `i_overlay` offsets them.
    let source = contours
        .iter()
        .map(|c| path(c))
        .collect::<Vec<_>>()
        .simplify_shape(FillRule::NonZero);
    let pitch = 10. / f64::from(settings.density_lines_per_cm);
    let mut loops: Vec<(u32, Vec<Point>)> = Vec::new();
    let mut records = 0;
    for depth in 0u32.. {
        if records > 65_536 {
            return Err(FillError::Resource);
        }
        // Ring 0 is the region's own boundary, where overlaps have merged.
        let rings = match depth {
            0 => source.clone(),
            _ => source.outline(&style(-f64::from(depth) * pitch)),
        };
        let mut ring_loops: Vec<Vec<Point>> = rings
            .iter()
            .flatten()
            .filter_map(|contour| ring(contour))
            .collect();
        if ring_loops.is_empty() {
            break;
        }
        for points in &mut ring_loops {
            let first = (0..points.len() - 1)
                .min_by(|&i, &j| {
                    (points[i].x, points[i].y)
                        .partial_cmp(&(points[j].x, points[j].y))
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
                .unwrap_or(0);
            points.pop();
            points.rotate_left(first);
            points.push(points[0]);
            records += points.len() + 1;
        }
        loops.extend(ring_loops.into_iter().map(|l| (depth, l)));
    }
    // Stable sorts keep contour order within one depth.
    match settings.offset_fill_direction {
        OffsetDirection::InToOut => loops.sort_by_key(|&(depth, _)| std::cmp::Reverse(depth)),
        OffsetDirection::OutToIn => loops.sort_by_key(|&(depth, _)| depth),
    }
    let mut moves = Vec::with_capacity(records + 1);
    let mut processing_length_mm = 0.;
    for (index, (_, points)) in loops.iter().enumerate() {
        let row = index as u32;
        if index == 0 {
            moves.push(FillMove::new(points[0], FillPhase::Approach, row));
        }
        moves.push(FillMove::new(points[0], FillPhase::Travel, row));
        for edge in points.windows(2) {
            moves.push(FillMove::new(edge[1], FillPhase::Powered, row));
            processing_length_mm += (edge[1].x - edge[0].x).hypot(edge[1].y - edge[0].y);
        }
    }
    if !processing_length_mm.is_finite() {
        return Err(FillError::Arithmetic);
    }
    Ok(FillItem {
        source_id: shape.id(),
        operation: crate::material_context::VectorOperation::Fill,
        settings: settings.clone(),
        translation,
        pixel_width: 0,
        pixel_height: loops.len() as u32,
        pitch_mm: pitch,
        overscan_mm: 0.,
        moves,
        processing_length_mm,
    })
}

/// More tabs than this on one outline is refused before any are made.
const MAX_TABS: f64 = 10_000.0;

/// Walk a closed outline once, then on past the start by the overcut, marking
/// the tab stretches centred on evenly spaced points. `None` for an outline
/// too short to walk. Linear in the edges plus the tabs.
fn walk(outline: &[Point], options: &CutOptions) -> Result<Option<CutPath>, PlanarJobError> {
    let lengths: Vec<f64> = outline
        .windows(2)
        .map(|e| (e[1].x - e[0].x).hypot(e[1].y - e[0].y))
        .collect();
    let perimeter: f64 = lengths.iter().sum();
    if !perimeter.is_finite() || perimeter < 0.01 {
        return Ok(None);
    }
    let half = options.tab_size_mm / 2.0;
    let count = match options.tab_placement {
        _ if !options.tabs_enabled => 0.0,
        TabPlacement::Count => f64::from(options.tab_count),
        TabPlacement::Spacing => (perimeter / options.tab_spacing_mm).round().max(1.0),
    };
    if count > MAX_TABS {
        return Err(PlanarJobError::OutputTooLarge);
    }
    let spacing = perimeter / count;
    let centres: Vec<f64> = (0..count as usize)
        .map(|k| (k as f64 + 0.5) * spacing)
        .collect();
    // The centres are evenly spaced, so only the nearest one can hold `s`.
    let in_tab = |s: f64| {
        if count == 0.0 {
            return false;
        }
        let u = s.rem_euclid(perimeter);
        let nearest = ((u / spacing) - 0.5).round();
        let d = (u - (nearest + 0.5) * spacing).abs();
        d.min(perimeter - d) < half
    };
    let end = perimeter
        + if options.overcut_enabled {
            options.overcut_mm
        } else {
            0.0
        };
    let laps = (end / perimeter).ceil() as usize;
    let mut boundaries: Vec<f64> = (0..laps)
        .flat_map(|lap| {
            centres.iter().flat_map(move |c| {
                let base = c + lap as f64 * perimeter;
                [base - half, base + half]
            })
        })
        .collect();
    boundaries.sort_by(f64::total_cmp);
    let interpolate = |a: Point, b: Point, t: f64| -> Option<Point> {
        Some(Point {
            x: quantize(a.x + (b.x - a.x) * t).ok()?,
            y: quantize(a.y + (b.y - a.y) * t).ok()?,
        })
    };
    let mut steps = Vec::new();
    let mut at = 0.0;
    // The next boundary not yet passed: boundaries are visited once, in order.
    let mut next = 0;
    'laps: for lap in 0..laps {
        let mut edge_start = lap as f64 * perimeter;
        for (i, &length) in lengths.iter().enumerate() {
            if edge_start >= end - EPSILON {
                break 'laps;
            }
            let (a, b) = (outline[i], outline[i + 1]);
            let edge_end = edge_start + length;
            let stop = edge_end.min(end);
            while let Some(&x) = boundaries.get(next).filter(|&&x| x < stop - EPSILON) {
                next += 1;
                if x <= at + EPSILON {
                    continue;
                }
                let Some(point) = interpolate(a, b, (x - edge_start) / length) else {
                    return Ok(None);
                };
                steps.push(CutStep {
                    point,
                    tab: in_tab((at + x) / 2.0),
                });
                at = x;
            }
            let point = if stop < edge_end {
                let Some(point) = interpolate(a, b, (stop - edge_start) / length) else {
                    return Ok(None);
                };
                point
            } else {
                b
            };
            if stop > at + EPSILON {
                steps.push(CutStep {
                    point,
                    tab: in_tab((at + stop) / 2.0),
                });
                at = stop;
            }
            edge_start = edge_end;
        }
    }
    Ok(Some(CutPath {
        start: outline[0],
        steps,
    }))
}

#[cfg(test)]
mod tests {
    use crate::compound::{CompoundOutline, OutlineContour};
    use crate::curves::CurveSegment;
    use crate::job::{
        MaterialCategory, PlanarJobContext, PlanarSetupProfile, prepare_ordinary_planar_job,
        prepare_planar_job,
    };
    use crate::material_context::{FillSettings, FillType, OffsetDirection, VectorOperation};
    use crate::model::{
        CutOptions, Document, Point, ProcessSettings, ProcessingAssignment, ProcessingMode, Shape,
        TabPlacement,
    };
    use crate::score::PlanarTranslation;

    #[test]
    fn closely_spaced_tabs_on_a_dense_outline_walk_in_linear_time() {
        // 32,768 vertices on a 100 mm circle with a tab every millimetre.
        let n = 32_768;
        let outline: Vec<Point> = (0..=n)
            .map(|k| {
                let angle = (k % n) as f64 * std::f64::consts::TAU / n as f64;
                Point {
                    x: 150.0 + 100.0 * angle.cos(),
                    y: 150.0 + 100.0 * angle.sin(),
                }
            })
            .collect();
        let options = CutOptions {
            tabs_enabled: true,
            tab_placement: TabPlacement::Spacing,
            tab_spacing_mm: 1.0,
            ..CutOptions::OFF
        };
        let started = std::time::Instant::now();
        let path = super::walk(&outline, &options).unwrap().unwrap();
        assert!(
            started.elapsed().as_secs_f64() < 1.0,
            "{:?}",
            started.elapsed()
        );
        let tabs = path
            .steps
            .windows(2)
            .filter(|pair| pair[1].tab && !pair[0].tab)
            .count();
        assert!((627..=629).contains(&tabs), "{tabs}");
        // Over 10,000 tabs on one outline is refused before any are made.
        let huge: Vec<Point> = [(0., 0.), (3000., 0.), (3000., 3000.), (0., 3000.), (0., 0.)]
            .map(|(x, y)| Point { x, y })
            .to_vec();
        assert!(matches!(
            super::walk(&huge, &options),
            Err(crate::job::PlanarJobError::OutputTooLarge)
        ));
    }

    fn job(shape: Shape, cut_options: CutOptions) -> String {
        let (document, context) = prepare(shape, cut_options);
        motion(&document, context)
    }

    /// The motion of every element of the job for `document`.
    fn motion(document: &Document, context: PlanarJobContext) -> String {
        let ordinary = prepare_ordinary_planar_job(document, context).unwrap();
        if !matches!(document.shapes[0], Shape::Outline { .. }) {
            // A compound outline is one element in the diagnostic route.
            let diagnostic = prepare_planar_job(document, context).unwrap();
            assert_eq!(ordinary.gcode, diagnostic.gcode);
        }
        let lines = ordinary.gcode.lines().count();
        assert_eq!(
            ordinary.motion_line_metadata.last().unwrap().line_number as usize,
            lines
                - ordinary
                    .gcode
                    .lines()
                    .rev()
                    .position(|l| l == "# motion_end")
                    .unwrap()
                - 1
        );
        ordinary
            .gcode
            .split("\"useOffset\":true}\n")
            .skip(1)
            .map(|element| element.split("# motion_end").next().unwrap())
            .collect()
    }

    fn prepare(shape: Shape, cut_options: CutOptions) -> (Document, PlanarJobContext) {
        let document = Document {
            processing_settings: vec![
                ProcessingAssignment {
                    shape_id: shape.id(),
                    active_mode: ProcessingMode::Cut,
                    score: None,
                    cut: Some(ProcessSettings {
                        power_percent: 1.0,
                        speed_mm_s: 16.0,
                        passes: 1,
                        cut_options,
                    }),
                }
                .into(),
            ],
            shapes: vec![shape],
            ..Document::default()
        }
        .with_vector_bindings();
        let context = PlanarJobContext {
            profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
            material_category: MaterialCategory::Wood,
            translation: PlanarTranslation::document_coordinates(),
            manual_distance_mm: Some(3.0),
        };
        (document, context)
    }

    /// The 50.831 mm square of the Studio cut samples
    /// (lasercraft-research:notes/docs/research/studio-ui/cut-fill-bitmap-2026-12.md §1).
    fn square() -> Shape {
        Shape::Rectangle {
            corners: Default::default(),
            reflection: Default::default(),
            transform: Default::default(),
            id: 1,
            x: 34.926,
            y: 47.659,
            width: 50.831,
            height: 50.832,
        }
    }

    fn kerf(distance: f64) -> CutOptions {
        CutOptions {
            kerf_enabled: true,
            kerf_distance_mm: distance,
            ..CutOptions::OFF
        }
    }

    #[test]
    fn plain_cut_matches_studio() {
        assert_eq!(
            job(square(), CutOptions::OFF),
            "G0X34.926Y47.659\nG0Z3.000\nG0X34.926Y47.659\nG1X85.757Y47.659S10F960\nG1X85.757Y98.491\nG1X34.926Y98.491\nG1X34.926Y47.659\n"
        );
        // Disabled options keep their values and change nothing.
        let disabled = CutOptions {
            kerf_distance_mm: 0.4,
            overcut_mm: 1.0,
            tab_count: 5,
            ..CutOptions::OFF
        };
        assert_eq!(job(square(), disabled), job(square(), CutOptions::OFF));
    }

    #[test]
    fn kerf_moves_an_outer_outline_outward_for_positive_values() {
        assert_eq!(
            job(square(), kerf(0.2)),
            "G0X34.726Y47.459\nG0Z3.000\nG0X34.726Y47.459\nG1X85.957Y47.459S10F960\nG1X85.957Y98.691\nG1X34.726Y98.691\nG1X34.726Y47.459\n"
        );
        assert_eq!(
            job(square(), kerf(-0.2)),
            "G0X35.126Y47.859\nG0Z3.000\nG0X35.126Y47.859\nG1X85.557Y47.859S10F960\nG1X85.557Y98.291\nG1X35.126Y98.291\nG1X35.126Y47.859\n"
        );
    }

    fn rectangle(width: f64, height: f64) -> Shape {
        Shape::Rectangle {
            corners: Default::default(),
            reflection: Default::default(),
            transform: Default::default(),
            id: 1,
            x: 10.0,
            y: 10.0,
            width,
            height,
        }
    }

    #[test]
    fn focus_offset_adds_to_the_distance_and_stays_in_range() {
        let focus = |focus_offset_mm| CutOptions {
            focus_offset_mm,
            ..CutOptions::OFF
        };
        // Studio's single-step focus descent: Distance 3 + 3 gives Z 6.
        assert!(job(square(), focus(3.0)).contains("\nG0Z6.000\n"));
        assert!(job(square(), focus(-3.0)).contains("\nG0Z0.000\n"));
        let refused = crate::job::PlanarJobError::FocusOutOfRange { object_id: 1 };
        let (document, mut context) = prepare(square(), focus(-3.5));
        assert_eq!(
            prepare_ordinary_planar_job(&document, context).unwrap_err(),
            refused
        );
        context.manual_distance_mm = Some(25.0);
        let (document, _) = prepare(square(), focus(8.5));
        assert_eq!(
            prepare_ordinary_planar_job(&document, context).unwrap_err(),
            refused
        );
        assert!(refused.to_string().contains("0 to 33 mm"));
        // Stepwise descent: every pass's Z must be in range, the last included.
        let (mut document, context) = prepare(
            square(),
            CutOptions {
                focus_step_mm: 12.0,
                ..focus(1.0)
            },
        );
        document.processing_settings[0].cut.settings.passes = 4;
        assert_eq!(
            prepare_ordinary_planar_job(&document, context).unwrap_err(),
            refused
        );
        document.processing_settings[0].cut.settings.passes = 2;
        let gcode = prepare_ordinary_planar_job(&document, context)
            .unwrap()
            .gcode;
        assert!(gcode.contains("\nG0Z4.000\n") && gcode.contains("\nG0Z16.000\n"));
        let mut context = context;
        // An offset needs a Distance to add to.
        context.manual_distance_mm = None;
        assert_eq!(
            prepare_planar_job(&document, context).unwrap_err(),
            crate::job::PlanarJobError::InvalidContext
        );
    }

    #[test]
    fn kerf_that_collapses_or_inverts_a_contour_is_refused() {
        let refused = crate::job::PlanarJobError::KerfTooLarge { object_id: 1 };
        for (shape, distance) in [
            (rectangle(1.0, 1.0), -0.5),
            (rectangle(1.0, 1.0), -0.6),
            (rectangle(0.3, 10.0), -0.2),
        ] {
            let (document, context) = prepare(shape, kerf(distance));
            let error = prepare_ordinary_planar_job(&document, context).unwrap_err();
            assert_eq!(error, refused, "{distance}");
            assert!(
                error
                    .to_string()
                    .starts_with("Kerf offset is too large for this shape (object #1)")
            );
            assert_eq!(prepare_planar_job(&document, context).unwrap_err(), refused);
        }
        assert_eq!(
            job(rectangle(10.0, 10.0), kerf(-0.2)),
            "G0X10.2Y10.2\nG0Z3.000\nG0X10.2Y10.2\nG1X19.8Y10.2S10F960\nG1X19.8Y19.8\nG1X10.2Y19.8\nG1X10.2Y10.2\n"
        );
        // Outward kerf never collapses an outer outline.
        job(rectangle(0.3, 10.0), kerf(0.2));
    }

    /// An acute corner's outward kerf is bevelled, not refused, even though
    /// the bevel passes nearer the tip than the kerf distance.
    #[test]
    fn kerf_bevels_an_acute_corner() {
        let p = |x, y| Point { x, y };
        let shape = Shape::Path {
            id: 1,
            points: vec![p(50., 50.), p(70., 51.), p(50., 52.), p(50., 50.)],
            transform: Default::default(),
        };
        let motion = job(shape, kerf(0.1));
        let points: Vec<Point> = motion
            .lines()
            .skip(2)
            .filter_map(|l| {
                let (x, rest) = l.split_once('X')?.1.split_once('Y')?;
                let y = rest.split('S').next()?;
                Some(p(x.parse().ok()?, y.parse().ok()?))
            })
            .collect();
        // Starts beside the outline's start; the tip is cut off within the
        // miter limit (4 x 0.1 mm) instead of spiking 4 mm out, and every
        // corner keeps the kerf distance from the outline.
        assert_eq!(points[0], p(50.005, 49.9), "{motion}");
        let tip = points.iter().map(|q| q.x).fold(f64::MIN, f64::max);
        assert!(tip > 70.3 && tip <= 70.4, "{motion}");
        let outline = [p(50., 50.), p(70., 51.), p(50., 52.), p(50., 50.)];
        for q in &points {
            let gap = outline
                .windows(2)
                .map(|e| crate::engraving_geometry::segment_distance(*q, e[0], e[1]))
                .fold(f64::MAX, f64::min);
            assert!(gap > 0.099, "{q:?} {gap}: {motion}");
        }
        assert_eq!(points.first(), points.last(), "{motion}");
    }

    #[test]
    fn overcut_runs_on_along_the_first_side() {
        let options = CutOptions {
            overcut_enabled: true,
            overcut_mm: 1.0,
            ..CutOptions::OFF
        };
        assert_eq!(
            job(square(), options),
            "G0X34.926Y47.659\nG0Z3.000\nG0X34.926Y47.659\nG1X85.757Y47.659S10F960\nG1X85.757Y98.491\nG1X34.926Y98.491\nG1X34.926Y47.659\nG1X35.926Y47.659\n"
        );
    }

    #[test]
    fn tabs_are_zero_power_stretches_between_break_point_markers() {
        // Studio's sample: 2 tabs of 0.5 mm at 0 %, kerf +0.2 and overcut 0.5.
        // The tabs are centred a quarter and three quarters round the loop,
        // at the far corners from the start.
        let options = CutOptions {
            overcut_enabled: true,
            tabs_enabled: true,
            ..kerf(0.2)
        };
        assert_eq!(
            job(square(), options),
            "G0X34.726Y47.459\nG0Z3.000\nG0X34.726Y47.459\n\
             G1X85.707Y47.459S10F960\n\
             # breakPointStart\nG0X85.707Y47.459\nG1X85.957Y47.459S0F960\nG1X85.957Y47.71\n# breakPointEnd\n\
             G0X85.957Y47.71\nG1X85.957Y98.691S10F960\n\
             G1X34.975Y98.691\n\
             # breakPointStart\nG0X34.975Y98.691\nG1X34.726Y98.691S0F960\nG1X34.726Y98.44\n# breakPointEnd\n\
             G0X34.726Y98.44\nG1X34.726Y47.459S10F960\n\
             G1X35.226Y47.459\n"
        );
        // By spacing: about one tab per 100 mm of a 204.9 mm loop gives two.
        let spaced = CutOptions {
            tab_placement: TabPlacement::Spacing,
            tab_count: 7,
            ..options
        };
        assert_eq!(job(square(), spaced), job(square(), options));
    }

    #[test]
    fn kerf_moves_holes_the_other_way_and_leaves_open_paths() {
        let contour = |x0: f64, x1: f64| OutlineContour {
            start: Point { x: x0, y: x0 },
            segments: [(x1, x0), (x1, x1), (x0, x1), (x0, x0)]
                .map(|(x, y)| CurveSegment::Line { to: Point { x, y } })
                .to_vec(),
            closed: true,
        };
        let shape = Shape::Outline {
            id: 1,
            outline: CompoundOutline {
                contours: vec![contour(10.0, 30.0), contour(15.0, 25.0)],
            },
            transform: Default::default(),
        };
        let motion = job(shape, kerf(0.5));
        let xs: Vec<f64> = motion
            .lines()
            .filter_map(|l| l.split_once('X')?.1.split_once('Y')?.0.parse().ok())
            .collect();
        for expected in [9.5, 30.5, 15.5, 24.5] {
            assert!(xs.contains(&expected), "{expected}: {motion}");
        }
        for unexpected in [10.0, 30.0, 15.0, 25.0, 14.5, 25.5] {
            assert!(!xs.contains(&unexpected), "{unexpected}: {motion}");
        }
        let open = Shape::Path {
            id: 1,
            points: vec![Point { x: 10.0, y: 10.0 }, Point { x: 30.0, y: 12.0 }],
            transform: Default::default(),
        };
        let options = CutOptions {
            overcut_enabled: true,
            tabs_enabled: true,
            ..kerf(0.5)
        };
        assert_eq!(job(open.clone(), options), job(open, CutOptions::OFF));
    }

    #[test]
    fn kerf_on_a_dense_contour_prepares_quickly() {
        // 32,768 vertices on a 100 mm circle: clearance checking must not be
        // quadratic in the vertex count.
        let n = 32_768;
        let at = |k: usize| {
            let angle = k as f64 * std::f64::consts::TAU / n as f64;
            Point {
                x: 150.0 + 100.0 * angle.cos(),
                y: 150.0 + 100.0 * angle.sin(),
            }
        };
        let shape = Shape::Outline {
            id: 1,
            outline: CompoundOutline {
                contours: vec![OutlineContour {
                    start: at(0),
                    segments: (1..=n)
                        .map(|k| CurveSegment::Line { to: at(k % n) })
                        .collect(),
                    closed: true,
                }],
            },
            transform: Default::default(),
        };
        let (document, context) = prepare(shape, kerf(-0.2));
        let started = std::time::Instant::now();
        let prepared = prepare_ordinary_planar_job(&document, context).unwrap();
        let elapsed = started.elapsed();
        assert!(
            prepared.gcode.contains("G1X249.8Y150"),
            "{}",
            &prepared.gcode[..2000]
        );
        assert!(elapsed.as_secs_f64() < 3.0, "{elapsed:?}");
    }

    #[test]
    fn kerf_offset_cannot_push_a_cut_off_the_bed() {
        let edge = Shape::Rectangle {
            corners: Default::default(),
            reflection: Default::default(),
            transform: Default::default(),
            id: 1,
            x: 0.0,
            y: 10.0,
            width: 20.0,
            height: 20.0,
        };
        job(edge.clone(), CutOptions::OFF);
        let document = Document {
            processing_settings: vec![
                ProcessingAssignment {
                    shape_id: 1,
                    active_mode: ProcessingMode::Cut,
                    score: None,
                    cut: Some(ProcessSettings {
                        cut_options: kerf(0.3),
                        ..crate::model::DEFAULT_CUT_PROCESS_SETTINGS
                    }),
                }
                .into(),
            ],
            shapes: vec![edge],
            ..Document::default()
        }
        .with_vector_bindings();
        let context = PlanarJobContext {
            profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
            material_category: MaterialCategory::Wood,
            translation: PlanarTranslation::document_coordinates(),
            manual_distance_mm: Some(3.0),
        };
        assert_eq!(
            prepare_ordinary_planar_job(&document, context).unwrap_err(),
            crate::job::PlanarJobError::OutsideBed {
                object_id: 1,
                overrun_um: 300,
                scan: false
            }
        );
    }

    fn offset_fill(shape: Shape, direction: OffsetDirection) -> String {
        let (mut document, context) = prepare(shape, CutOptions::OFF);
        let binding = &mut document.processing_settings[0];
        binding.active_operation = VectorOperation::Fill;
        binding.fill.settings = FillSettings {
            density_lines_per_cm: 10,
            fill_type: FillType::Offset,
            offset_fill_direction: direction,
            ..FillSettings::default()
        };
        motion(&document, context)
    }

    /// Studio's Offset Fill of the 50.831 mm square at 10 lines/cm
    /// (lasercraft-research:notes/docs/research/studio-ui/cut-fill-bitmap-2026-12.md §2): 26 clockwise
    /// loops 1 mm apart, from a 0.83 mm square at the centre to the outline.
    #[test]
    fn offset_fill_cuts_concentric_loops_from_the_centre_out() {
        let motion = offset_fill(square(), OffsetDirection::InToOut);
        assert!(
            motion.starts_with(
                "G0X59.926Y72.659\nG0Z3.000\nG0X59.926Y72.659\nG1X60.757Y72.659S10F4800\nG1X60.757Y73.491\nG1X59.926Y73.491\nG1X59.926Y72.659\nG0X58.926Y71.659\nG1X61.757Y71.659S10F4800\n"
            ),
            "{motion}"
        );
        assert!(
            motion.ends_with(
                "G0X34.926Y47.659\nG1X85.757Y47.659S10F4800\nG1X85.757Y98.491\nG1X34.926Y98.491\nG1X34.926Y47.659\n"
            ),
            "{motion}"
        );
        let starts: Vec<&str> = motion.lines().filter(|l| l.starts_with("G0X")).collect();
        assert_eq!(starts.len(), 27, "approach and 26 loops");
        let sides: Vec<f64> = motion
            .lines()
            .filter(|l| l.ends_with("F4800"))
            .zip(&starts[1..])
            .map(|(cut, start)| {
                let x = |l: &str| -> f64 {
                    l[l.find('X').unwrap() + 1..l.find('Y').unwrap()]
                        .parse()
                        .unwrap()
                };
                ((x(cut) - x(start)) * 1000.).round() / 1000.
            })
            .collect();
        assert_eq!(sides.first(), Some(&0.831));
        assert!(
            sides.windows(2).all(|w| ((w[1] - w[0]) - 2.).abs() < 1e-9),
            "{sides:?}"
        );
        assert_eq!(sides.last(), Some(&50.831));
        // Outside to Inside cuts the same loops in the opposite order.
        let reversed = offset_fill(square(), OffsetDirection::OutToIn);
        assert!(reversed.starts_with(
            "G0X34.926Y47.659\nG0Z3.000\nG0X34.926Y47.659\nG1X85.757Y47.659S10F4800\n"
        ));
        assert!(reversed.ends_with("G0X59.926Y72.659\nG1X60.757Y72.659S10F4800\nG1X60.757Y73.491\nG1X59.926Y73.491\nG1X59.926Y72.659\n"));
    }

    /// Rings round a hole and inside the outline close in on each other and
    /// end where they meet; nothing is cut inside the hole.
    #[test]
    fn offset_fill_loops_hole_and_outline_separately() {
        let contour = |x0: f64, x1: f64, clockwise: bool| {
            let corners = if clockwise {
                [(x1, x0), (x1, x1), (x0, x1), (x0, x0)]
            } else {
                [(x0, x1), (x1, x1), (x1, x0), (x0, x0)]
            };
            OutlineContour {
                start: Point { x: x0, y: x0 },
                segments: corners
                    .map(|(x, y)| CurveSegment::Line { to: Point { x, y } })
                    .to_vec(),
                closed: true,
            }
        };
        let shape = Shape::Outline {
            id: 1,
            outline: CompoundOutline {
                contours: vec![contour(10.0, 30.0, true), contour(18.0, 22.0, false)],
            },
            transform: Default::default(),
        };
        let motion = offset_fill(shape, OffsetDirection::InToOut);
        let mut corners: Vec<f64> = motion
            .lines()
            .skip(2)
            .filter(|l| l.starts_with("G0X"))
            .map(|l| {
                let (x, y) = l[3..].split_once('Y').unwrap();
                assert_eq!(x, y);
                x.parse().unwrap()
            })
            .collect();
        // Outline loops at 10..13 and hole loops at 18..15: at 4 mm the
        // material between them is used up.
        corners.sort_by(f64::total_cmp);
        assert_eq!(corners, [10., 11., 12., 13., 15., 16., 17., 18.]);
        // Every loop runs clockwise on screen: right along its top side first.
        for line in motion.lines().filter(|l| l.ends_with("F4800")) {
            let (x, y) = line[3..line.find('S').unwrap()].split_once('Y').unwrap();
            let (x, y): (f64, f64) = (x.parse().unwrap(), y.parse().unwrap());
            assert!(x > y, "{line}");
        }
    }

    /// The loops Offset Fill cuts in an outline of axis-aligned rectangles
    /// `[x0, y0, x1, y1]`, the first the outer contour, the rest holes
    /// (or, with `holes` false, more outer contours).
    fn offset_fill_loops(rectangles: &[[f64; 4]]) -> Vec<Vec<Point>> {
        rectangle_loops(rectangles, true)
    }
    fn rectangle_loops(rectangles: &[[f64; 4]], holes: bool) -> Vec<Vec<Point>> {
        let contours = rectangles
            .iter()
            .enumerate()
            .map(|(i, &[x0, y0, x1, y1])| {
                let corners = if i == 0 || !holes {
                    [(x1, y0), (x1, y1), (x0, y1), (x0, y0)]
                } else {
                    [(x0, y1), (x1, y1), (x1, y0), (x0, y0)]
                };
                OutlineContour {
                    start: Point { x: x0, y: y0 },
                    segments: corners
                        .map(|(x, y)| CurveSegment::Line { to: Point { x, y } })
                        .to_vec(),
                    closed: true,
                }
            })
            .collect();
        let shape = Shape::Outline {
            id: 1,
            outline: CompoundOutline { contours },
            transform: Default::default(),
        };
        let point = |line: &str| {
            let end = line.find('S').unwrap_or(line.len());
            let (x, y) = line[3..end].split_once('Y').unwrap();
            Point {
                x: x.parse().unwrap(),
                y: y.parse().unwrap(),
            }
        };
        let mut loops: Vec<Vec<Point>> = Vec::new();
        for line in offset_fill(shape, OffsetDirection::InToOut).lines() {
            if line.starts_with("G0X") {
                loops.push(vec![point(line)]);
            } else if line.starts_with("G1X") {
                loops.last_mut().unwrap().push(point(line));
            }
        }
        loops.retain(|l| l.len() > 1);
        // The job starts each loop nearest the head; compare loops from their
        // lowest corner.
        for l in &mut loops {
            if l.len() > 2 && l.first() == l.last() {
                l.pop();
                let k = (0..l.len())
                    .min_by(|&a, &b| (l[a].x, l[a].y).partial_cmp(&(l[b].x, l[b].y)).unwrap())
                    .unwrap();
                l.rotate_left(k);
                l.push(l[0]);
            }
        }
        loops
    }

    /// Overlapping contours are cut as the one region they fill: no outline
    /// edge runs across the overlap.
    #[test]
    fn offset_fill_cuts_the_outline_of_overlapping_contours_once() {
        let loops = rectangle_loops(&[[10., 10., 30., 30.], [20., 20., 40., 40.]], false);
        let p = |x, y| Point { x, y };
        assert!(
            loops.contains(&vec![
                p(10., 10.),
                p(30., 10.),
                p(30., 20.),
                p(40., 20.),
                p(40., 40.),
                p(20., 40.),
                p(20., 30.),
                p(10., 30.),
                p(10., 10.),
            ]),
            "{loops:?}"
        );
        // Neither square's own outline is cut.
        assert!(
            !loops
                .iter()
                .any(|l| l.contains(&p(30., 30.)) || l.contains(&p(20., 20.))),
            "{loops:?}"
        );
    }

    /// Distance between the segments `a`–`b` and `c`–`d`: zero where they
    /// cross or touch.
    fn segments_distance(a: Point, b: Point, c: Point, d: Point) -> f64 {
        use crate::engraving_geometry::segment_distance;
        let cross =
            |o: Point, p: Point, q: Point| (p.x - o.x) * (q.y - o.y) - (p.y - o.y) * (q.x - o.x);
        let (d1, d2) = (cross(c, d, a), cross(c, d, b));
        let (d3, d4) = (cross(a, b, c), cross(a, b, d));
        if d1 * d2 < 0.0 && d3 * d4 < 0.0 {
            return 0.0;
        }
        segment_distance(a, c, d)
            .min(segment_distance(b, c, d))
            .min(segment_distance(c, a, b))
            .min(segment_distance(d, a, b))
    }

    /// Every loop that is not an outline contour itself keeps at least a
    /// pitch (1 mm here) from every contour along its whole length: no
    /// segment crosses or grazes a hole.
    fn assert_loops_clear(rectangles: &[[f64; 4]]) -> Vec<Vec<Point>> {
        let loops = offset_fill_loops(rectangles);
        let edges: Vec<(Point, Point)> = rectangles
            .iter()
            .flat_map(|&[x0, y0, x1, y1]| {
                let p = |x, y| Point { x, y };
                [
                    (p(x0, y0), p(x1, y0)),
                    (p(x1, y0), p(x1, y1)),
                    (p(x1, y1), p(x0, y1)),
                    (p(x0, y1), p(x0, y0)),
                ]
            })
            .collect();
        let is_contour = |l: &[Point]| {
            rectangles.iter().any(|&[x0, y0, x1, y1]| {
                l.iter()
                    .all(|p| (p.x == x0 || p.x == x1) && (p.y == y0 || p.y == y1))
            })
        };
        for points in loops.iter().filter(|l| !is_contour(l)) {
            for segment in points.windows(2) {
                for &(c, d) in &edges {
                    let gap = segments_distance(segment[0], segment[1], c, d);
                    assert!(gap >= 1. - 0.002, "{segment:?} {gap} from {c:?}-{d:?}");
                }
            }
        }
        loops
    }

    /// A hole close to one outer edge: the first ring cannot run between
    /// them, so it bends round the hole, and the rings still fill the rest of
    /// the shape down to its centre without any segment crossing the hole.
    #[test]
    fn offset_fill_rings_bend_round_a_hole_near_an_edge() {
        let loops = assert_loops_clear(&[[10., 10., 30., 30.], [18., 10.5, 22., 12.]]);
        assert_eq!(loops.len(), 10, "{loops:?}");
        let p = |x, y| Point { x, y };
        assert!(
            loops.contains(&vec![
                p(11., 11.),
                p(17., 11.),
                p(17., 13.),
                p(23., 13.),
                p(23., 11.),
                p(29., 11.),
                p(29., 29.),
                p(11., 29.),
                p(11., 11.),
            ]),
            "{loops:?}"
        );
        // The last ring before the centre vanishes.
        assert_eq!(
            loops[0],
            [
                p(18., 20.),
                p(22., 20.),
                p(22., 22.),
                p(18., 22.),
                p(18., 20.)
            ]
        );
    }

    /// Separate holes' rings grow towards each other, merge into one ring
    /// round both once they meet, and never cross the neighbouring hole.
    #[test]
    fn offset_fill_hole_loops_stay_clear_of_neighbouring_holes() {
        let loops = assert_loops_clear(&[
            [20., 20., 120., 120.],
            [40., 60., 44., 64.],
            [48., 60., 52., 64.],
        ]);
        let bounds = |l: &Vec<Point>| crate::engraving_geometry::point_bounds(l);
        // One ring round each hole, then one round both 2 mm out.
        assert!(loops.iter().any(|l| bounds(l) == [39., 59., 45., 65.]));
        assert!(loops.iter().any(|l| bounds(l) == [47., 59., 53., 65.]));
        assert!(loops.iter().any(|l| bounds(l) == [38., 58., 54., 66.]));
    }
}
