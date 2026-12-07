//! Trace a bitmap into vector contours with `vtracer`. Contours are in the
//! bitmap's own pixel frame, so giving them the bitmap's transform lands them
//! exactly on the image.
use crate::compound::{CompoundOutline, MAX_CONTOURS, MAX_OUTLINE_SEGMENTS, OutlineContour};
use crate::curves::CurveSegment;
use crate::model::Point;
use crate::raster::RasterAsset;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use vtracer::{Clustering, ColorImage, Config, FitMode, PointF64, ir::PathCmd};

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum TraceMode {
    /// The edges of the dark areas, as one filled compound path.
    #[default]
    Outline,
    /// Lines along the middle of the dark strokes, as open paths.
    Centerline,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct TraceOptions {
    pub mode: TraceMode,
    /// Pixels darker than this (0–255) are traced; transparency counts as white.
    pub threshold: u8,
    /// Trace the light areas instead of the dark ones.
    pub invert: bool,
    /// Ignore spots smaller than this many pixels across (0–64).
    #[schemars(range(max = 64))]
    pub ignore_spots_px: u32,
    /// Fit smooth curves; off keeps straight edges. Outline mode only.
    pub smooth: bool,
    /// Bends sharper than this many degrees (0–180) stay corners when smoothing.
    #[schemars(range(max = 180))]
    pub corner_angle_degrees: u16,
}
impl Default for TraceOptions {
    fn default() -> Self {
        Self {
            mode: TraceMode::Outline,
            threshold: 128,
            invert: false,
            ignore_spots_px: 4,
            smooth: true,
            corner_angle_degrees: 60,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum TraceError {
    #[error("Trace settings are out of range")]
    InvalidOptions,
    #[error("Nothing to trace at this threshold; try another threshold or invert")]
    NothingFound,
    #[error("The trace has too much detail; ignore larger spots or change the threshold")]
    TooDetailed,
}
impl crate::ErrorCode for TraceError {
    fn code(&self) -> &'static str {
        match self {
            Self::InvalidOptions => "invalid_trace_options",
            Self::NothingFound => "trace_empty",
            Self::TooDetailed => "trace_too_detailed",
        }
    }
}

/// Trace `asset` into contours in its pixel frame (one unit per pixel, origin
/// at the top-left corner). Outline contours are closed, with holes wound
/// opposite to their outer edge so nonzero and even-odd fill agree.
/// Images are capped at [`crate::raster::MAX_PIXELS`] (4 MP), so no
/// downsampling is needed: a full 4 MP trace takes under a second, which is
/// still too slow for a UI thread, so the desktop app runs it in the background.
pub fn trace(asset: &RasterAsset, options: TraceOptions) -> Result<CompoundOutline, TraceError> {
    if options.ignore_spots_px > 64 || options.corner_angle_degrees > 180 {
        return Err(TraceError::InvalidOptions);
    }
    let (w, h) = (
        asset.info().pixel_width as usize,
        asset.info().pixel_height as usize,
    );
    // Threshold here (alpha over white, invert), then hand vtracer a pure
    // black-and-white image so its own cut-off cannot disagree.
    let foreground: Vec<bool> = asset
        .rgba_bytes()
        .as_chunks::<4>()
        .0
        .iter()
        .map(|&[r, g, b, a]| {
            let luma = (299 * u32::from(r) + 587 * u32::from(g) + 114 * u32::from(b)) / 1000;
            let grey = (luma * u32::from(a) + 255 * (255 - u32::from(a))) / 255;
            (grey < u32::from(options.threshold)) != options.invert
        })
        .collect();
    let image = ColorImage {
        pixels: foreground
            .iter()
            .flat_map(|&on| if on { [0, 0, 0, 255] } else { [255; 4] })
            .collect(),
        width: w,
        height: h,
    };
    let pipeline = Config {
        clustering: Clustering::Binary,
        filter_speckle: options.ignore_spots_px as usize,
        mode: if options.smooth {
            FitMode::Spline
        } else {
            FitMode::Polygon
        },
        corner_threshold: i32::from(options.corner_angle_degrees),
        optimize: 0,
        path_precision: None,
        ..Config::default()
    }
    .build()
    .map_err(|_| TraceError::InvalidOptions)?;
    let contours = match options.mode {
        TraceMode::Outline => pipeline
            .run(&image)
            .map_err(|_| TraceError::NothingFound)?
            .shapes
            .iter()
            .flat_map(|shape| &shape.path.subpaths)
            .filter_map(|subpath| outline_contour(&subpath.commands))
            .collect(),
        TraceMode::Centerline => {
            // The segmentation drops the ignored spots; thin what is left.
            let mut on = vec![false; w * h];
            let segmentation = pipeline
                .segment(&image)
                .map_err(|_| TraceError::NothingFound)?;
            for layer in &segmentation.layers {
                let mask = &layer.mask;
                for y in 0..mask.height() {
                    for x in 0..mask.width() {
                        if mask.image.get_pixel(x, y) {
                            on[(y + mask.offset.y as usize) * w + x + mask.offset.x as usize] =
                                true;
                        }
                    }
                }
            }
            centerlines(on, w, h, options.ignore_spots_px as usize)
        }
    };
    let outline = CompoundOutline { contours };
    if outline.contours.is_empty() {
        return Err(TraceError::NothingFound);
    }
    let segments: usize = outline.contours.iter().map(|c| c.segments.len()).sum();
    if outline.contours.len() > MAX_CONTOURS || segments > MAX_OUTLINE_SEGMENTS {
        return Err(TraceError::TooDetailed);
    }
    Ok(outline)
}

fn point(p: PointF64) -> Point {
    Point { x: p.x, y: p.y }
}

fn outline_contour(commands: &[PathCmd]) -> Option<OutlineContour> {
    let Some(PathCmd::MoveTo(start)) = commands.first() else {
        return None;
    };
    let segments: Vec<CurveSegment> = commands[1..]
        .iter()
        .filter_map(|c| match *c {
            PathCmd::LineTo(to) => Some(CurveSegment::Line { to: point(to) }),
            PathCmd::CubicTo(c1, c2, to) => Some(CurveSegment::Cubic {
                control1: point(c1),
                control2: point(c2),
                to: point(to),
            }),
            PathCmd::MoveTo(_) | PathCmd::Close => None,
        })
        .collect();
    (!segments.is_empty()).then(|| OutlineContour {
        start: point(*start),
        segments,
        closed: true,
    })
}

/// Zhang–Suen thinning, then each skeleton run between ends and junctions as
/// one simplified polyline through pixel centres. Runs shorter than
/// `min_length` pixels are dropped as noise.
fn centerlines(mut on: Vec<bool>, w: usize, h: usize, min_length: usize) -> Vec<OutlineContour> {
    let at = |on: &[bool], x: usize, y: usize, dx: isize, dy: isize| {
        let (x, y) = (x.wrapping_add_signed(dx), y.wrapping_add_signed(dy));
        x < w && y < h && on[y * w + x]
    };
    // Clockwise from north: P2..P9 in Zhang–Suen's naming.
    const RING: [(isize, isize); 8] = [
        (0, -1),
        (1, -1),
        (1, 0),
        (1, 1),
        (0, 1),
        (-1, 1),
        (-1, 0),
        (-1, -1),
    ];
    // A pixel's fate depends only on its 3×3 neighbourhood and the step, so
    // only pixels next to a removal, or not yet tried in both steps since
    // their last neighbour change, are rechecked. Full sweeps would be O(n³)
    // on a solid square; this work list is about linear in the pixels.
    let mut fails = vec![0u8; w * h];
    let mut queued = vec![false; w * h];
    let mut work: Vec<usize> = (0..w * h).filter(|&i| on[i]).collect();
    for step in [0, 1].into_iter().cycle() {
        if work.is_empty() {
            break;
        }
        let (remove, keep): (Vec<usize>, Vec<usize>) = work.iter().partition(|&&i| {
            let n = RING.map(|(dx, dy)| at(&on, i % w, i / w, dx, dy));
            let count = n.iter().filter(|&&v| v).count();
            let rises = (0..8).filter(|&k| !n[k] && n[(k + 1) % 8]).count();
            let (p2, p4, p6, p8) = (n[0], n[2], n[4], n[6]);
            (2..=6).contains(&count)
                && rises == 1
                && if step == 0 {
                    !(p2 && p4 && p6) && !(p4 && p6 && p8)
                } else {
                    !(p2 && p4 && p8) && !(p2 && p6 && p8)
                }
        });
        for &i in &remove {
            on[i] = false;
        }
        work.clear();
        for i in keep {
            fails[i] += 1;
            if fails[i] < 2 {
                queued[i] = true;
                work.push(i);
            }
        }
        for i in remove {
            for (dx, dy) in RING {
                if at(&on, i % w, i / w, dx, dy) {
                    let j = (i / w).wrapping_add_signed(dy) * w + (i % w).wrapping_add_signed(dx);
                    fails[j] = 0;
                    if !std::mem::replace(&mut queued[j], true) {
                        work.push(j);
                    }
                }
            }
        }
        for &i in &work {
            queued[i] = false;
        }
    }
    let live: Vec<usize> = (0..w * h).filter(|&i| on[i]).collect();
    // Skeleton neighbours: side neighbours, and corner neighbours that no
    // shared side neighbour already joins (so staircases don't form loops).
    let links = |i: usize| -> Vec<usize> {
        let (x, y) = (i % w, i / w);
        RING.iter()
            .filter(|&&(dx, dy)| {
                at(&on, x, y, dx, dy)
                    && (dx == 0 || dy == 0 || !(at(&on, x, y, dx, 0) || at(&on, x, y, 0, dy)))
            })
            .map(|&(dx, dy)| y.wrapping_add_signed(dy) * w + x.wrapping_add_signed(dx))
            .collect()
    };
    let key = |a: usize, b: usize| (a.min(b), a.max(b));
    let mut seen = HashSet::new();
    let mut runs = Vec::new();
    // First from ends and junctions, then whatever is left: closed loops.
    for loops in [false, true] {
        for &start in &live {
            let starts = links(start);
            if (starts.len() == 2) != loops {
                continue;
            }
            for next in starts {
                if !seen.insert(key(start, next)) {
                    continue;
                }
                let (mut path, mut prev) = (vec![start, next], start);
                loop {
                    let cur = *path.last().unwrap();
                    let l = links(cur);
                    let Some(&n) = l.iter().find(|&&n| n != prev).filter(|_| l.len() == 2) else {
                        break;
                    };
                    if !seen.insert(key(cur, n)) {
                        break;
                    }
                    path.push(n);
                    prev = cur;
                }
                runs.push(path);
            }
        }
    }
    runs.into_iter()
        .filter(|run| run.len() >= min_length.max(2))
        .map(|run| {
            let closed = run.len() > 3 && run.first() == run.last();
            let points: Vec<Point> = run
                .iter()
                .map(|&i| Point {
                    x: (i % w) as f64 + 0.5,
                    y: (i / w) as f64 + 0.5,
                })
                .collect();
            let mut points = simplify(&points, 0.75);
            if closed {
                points.pop();
            }
            OutlineContour {
                start: points[0],
                segments: points[1..]
                    .iter()
                    .map(|&to| CurveSegment::Line { to })
                    .collect(),
                closed,
            }
        })
        .collect()
}

/// Douglas–Peucker: keep the fewest points within `tolerance` of the run.
fn simplify(points: &[Point], tolerance: f64) -> Vec<Point> {
    let mut keep = vec![false; points.len()];
    keep[0] = true;
    keep[points.len() - 1] = true;
    let mut stack = vec![(0, points.len() - 1)];
    while let Some((a, b)) = stack.pop() {
        let (p, q) = (points[a], points[b]);
        let (dx, dy) = (q.x - p.x, q.y - p.y);
        let length = dx.hypot(dy);
        let distance = |r: Point| {
            if length == 0. {
                (r.x - p.x).hypot(r.y - p.y)
            } else {
                ((r.x - p.x) * dy - (r.y - p.y) * dx).abs() / length
            }
        };
        let far = (a + 1..b)
            .map(|i| (i, distance(points[i])))
            .filter(|&(_, d)| d > tolerance)
            .max_by(|x, y| x.1.total_cmp(&y.1));
        if let Some((i, _)) = far {
            keep[i] = true;
            stack.extend([(a, i), (i, b)]);
        }
    }
    points
        .iter()
        .zip(keep)
        .filter_map(|(&p, k)| k.then_some(p))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A black ring (outer radius 30, inner 15) on white, centred in 80×60.
    fn ring() -> std::sync::Arc<RasterAsset> {
        let image = image::RgbaImage::from_fn(80, 60, |x, y| {
            let d = (f64::from(x) + 0.5 - 40.).hypot(f64::from(y) + 0.5 - 30.);
            image::Rgba(if (15.0..=29.0).contains(&d) {
                [0, 0, 0, 255]
            } else {
                [255; 4]
            })
        });
        let mut png = std::io::Cursor::new(Vec::new());
        image.write_to(&mut png, image::ImageFormat::Png).unwrap();
        crate::raster::decode_png(png.get_ref()).unwrap()
    }
    fn area(c: &OutlineContour) -> f64 {
        let mut points = vec![c.start];
        points.extend(c.segments.iter().map(CurveSegment::to));
        points
            .iter()
            .zip(points.iter().cycle().skip(1))
            .map(|(a, b)| a.x * b.y - b.x * a.y)
            .sum::<f64>()
            / 2.
    }
    fn bounds(c: &OutlineContour) -> crate::curves::CurveBounds {
        CompoundOutline {
            contours: vec![c.clone()],
        }
        .analytic_bounds(Default::default())
        .unwrap()
    }

    #[test]
    fn outline_of_a_ring_has_an_outer_edge_and_an_opposite_hole() {
        let outline = trace(&ring(), TraceOptions::default()).unwrap();
        assert_eq!(outline.contours.len(), 2);
        let (outer, hole) = if area(&outline.contours[0]).abs() > area(&outline.contours[1]).abs() {
            (&outline.contours[0], &outline.contours[1])
        } else {
            (&outline.contours[1], &outline.contours[0])
        };
        assert!(
            area(outer) * area(hole) < 0.,
            "hole must wind the other way"
        );
        let (o, i) = (bounds(outer), bounds(hole));
        for (got, want) in [
            (o.x, 11.),
            (o.y, 1.),
            (o.width, 58.),
            (o.height, 58.),
            (i.x, 25.),
            (i.y, 15.),
            (i.width, 30.),
            (i.height, 30.),
        ] {
            assert!((got - want).abs() < 1.5, "{got} vs {want}");
        }
        // Inverted, the white areas trace: the background with the ring cut
        // out, plus the disc inside the ring.
        let inverted = trace(
            &ring(),
            TraceOptions {
                invert: true,
                smooth: false,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(inverted.contours.len(), 3);
        // Nothing is darker than 0.
        assert_eq!(
            trace(
                &ring(),
                TraceOptions {
                    threshold: 0,
                    ..Default::default()
                }
            ),
            Err(TraceError::NothingFound)
        );
    }

    #[test]
    fn centerline_of_a_ring_is_one_closed_loop_along_its_middle() {
        let outline = trace(
            &ring(),
            TraceOptions {
                mode: TraceMode::Centerline,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(outline.contours.len(), 1);
        let line = &outline.contours[0];
        assert!(line.closed);
        for p in std::iter::once(line.start).chain(line.segments.iter().map(CurveSegment::to)) {
            let r = (p.x - 40.).hypot(p.y - 30.);
            assert!((r - 22.).abs() < 2.5, "{r}");
        }
    }

    #[test]
    fn centerline_of_a_bar_is_one_open_line() {
        let image = image::RgbaImage::from_fn(40, 20, |x, y| {
            image::Rgba(if (5..35).contains(&x) && (8..13).contains(&y) {
                [0, 0, 0, 255]
            } else {
                [255; 4]
            })
        });
        let mut png = std::io::Cursor::new(Vec::new());
        image.write_to(&mut png, image::ImageFormat::Png).unwrap();
        let asset = crate::raster::decode_png(png.get_ref()).unwrap();
        let outline = trace(
            &asset,
            TraceOptions {
                mode: TraceMode::Centerline,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(outline.contours.len(), 1);
        let line = &outline.contours[0];
        assert!(!line.closed);
        assert_eq!(line.segments.len(), 1);
        let end = line.segments[0].to();
        assert!((line.start.y - 10.5).abs() < 1. && (end.y - 10.5).abs() < 1.);
        assert!((line.start.x - end.x).abs() > 20.);
    }

    #[test]
    fn centerline_thinning_of_a_large_solid_area_is_fast() {
        // Full sweeps per pass took about 11 s here; the work list about 0.2 s.
        let n = 1024;
        let started = std::time::Instant::now();
        centerlines(vec![true; n * n], n, n, 4);
        assert!(started.elapsed() < std::time::Duration::from_secs(3));
    }
}
