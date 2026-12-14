//! Corner markers for the bed photo: four squares, engraved on scrap, at
//! the bed's corners, so a photo of the bed places itself with no clicks.
//! Each is a black square with a white window holding one to four dots that
//! say which corner it is: one top-left, two top-right, three bottom-right
//! and four bottom-left. The markers' centres are the corners of `area`.
use crate::bed_photo::{BedPhoto, BedRect, well_formed};
use crate::model::Point;
use std::collections::{HashMap, HashSet};

/// A marker's side, its window's and its dots', in mm.
const SIDE: f64 = 36.0;
const WINDOW: f64 = 24.0;
const DOT: f64 = 5.0;
/// Dot centres from the marker's centre, used in this order.
const DOTS: [(f64, f64); 4] = [(-5., -5.), (5., -5.), (5., 5.), (-5., 5.)];
/// The markers' centres from the bed's edges.
const INSET: f64 = 22.0;
/// How much darker than its surroundings a pixel is to count as ink.
const CONTRAST: u64 = 16;

/// The bed rectangle the markers' centres mark on a `width` × `height` bed.
pub fn area(width_mm: f64, height_mm: f64) -> BedRect {
    BedRect {
        x: INSET,
        y: INSET,
        width: width_mm - 2.0 * INSET,
        height: height_mm - 2.0 * INSET,
    }
}

fn centres(width_mm: f64, height_mm: f64) -> [Point; 4] {
    let (l, t, r, b) = (INSET, INSET, width_mm - INSET, height_mm - INSET);
    [(l, t), (r, t), (r, b), (l, b)].map(|(x, y)| Point { x, y })
}

/// The markers as an SVG of the whole bed, in mm, set to engrave: lay scrap
/// at the bed's corners and engrave them in place.
pub fn svg(width_mm: f64, height_mm: f64) -> String {
    let mut body = String::new();
    let (s, w, m) = (SIDE, WINDOW, (SIDE - WINDOW) / 2.0);
    for (n, c) in centres(width_mm, height_mm).iter().enumerate() {
        let (x, y) = (c.x - s / 2.0, c.y - s / 2.0);
        body += &format!(
            r#"<path data-operation="engrave" d="M{x} {y}h{s}v{s}h-{s}ZM{} {}v{w}h{w}v-{w}Z"/>"#,
            x + m,
            y + m
        );
        for (dx, dy) in &DOTS[..=n] {
            body += &format!(
                r#"<rect data-operation="engrave" x="{}" y="{}" width="{DOT}" height="{DOT}"/>"#,
                c.x + dx - DOT / 2.0,
                c.y + dy - DOT / 2.0
            );
        }
    }
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{width_mm}mm" height="{height_mm}mm" viewBox="0 0 {width_mm} {height_mm}" fill="#000">{body}</svg>"##
    )
}

/// Whether the markers ink the bed point `p`; tests draw marker photos with it.
pub fn inked(width_mm: f64, height_mm: f64, p: Point) -> bool {
    let within = |half: f64, x: f64, y: f64| x.abs() <= half && y.abs() <= half;
    centres(width_mm, height_mm)
        .iter()
        .enumerate()
        .any(|(n, c)| {
            let (x, y) = (p.x - c.x, p.y - c.y);
            (within(SIDE / 2.0, x, y) && !within(WINDOW / 2.0, x, y))
                || DOTS[..=n]
                    .iter()
                    .any(|(dx, dy)| within(DOT / 2.0, x - dx, y - dy))
        })
}

impl BedPhoto {
    /// Place the photo by its corner markers on a `width` × `height` bed;
    /// false, and unchanged, unless all four are found.
    pub fn place_by_markers(&mut self, width_mm: f64, height_mm: f64) -> bool {
        let info = &self.asset.info;
        let Some(corners) = self
            .asset
            .asset()
            .ok()
            .and_then(|a| find(info.pixel_width, info.pixel_height, a.rgba_bytes()))
        else {
            return false;
        };
        let before = (self.corners, self.area);
        (self.corners, self.area) = (Some(corners), area(width_mm, height_mm));
        if self.validate().is_err() {
            (self.corners, self.area) = before;
            return false;
        }
        true
    }
}

/// A connected run of ink or of paper.
#[derive(Clone, Copy)]
struct Blob {
    count: usize,
    sum: (f64, f64),
    min: (usize, usize),
    max: (usize, usize),
    edge: bool,
}

impl Blob {
    fn inside(&self, outer: &Blob) -> bool {
        self.min.0 > outer.min.0
            && self.min.1 > outer.min.1
            && self.max.0 < outer.max.0
            && self.max.1 < outer.max.1
    }
}

/// The photo pixels of the four markers' centres, in `area`'s corner order
/// (top-left, top-right, bottom-right, bottom-left), when all four show.
///
/// Ink is what is clearly darker than the pixels around it, so uneven light
/// doesn't matter. A marker is a window of paper enclosed by one ring of ink
/// and holding one to four dots, its parts in marker-like proportions.
pub fn find(width: u32, height: u32, rgba: &[u8]) -> Option<[Point; 4]> {
    let (w, h) = (width as usize, height as usize);
    if w < 16 || h < 16 || rgba.len() < w * h * 4 {
        return None;
    }
    let gray: Vec<u64> = rgba
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| (299 * u64::from(p[0]) + 587 * u64::from(p[1]) + 114 * u64::from(p[2])) / 1000)
        .collect();
    // Sums of the pixels above and left of each point, for local means.
    let mut sums = vec![0u64; (w + 1) * (h + 1)];
    for y in 0..h {
        let mut row = 0;
        for x in 0..w {
            row += gray[y * w + x];
            sums[(y + 1) * (w + 1) + x + 1] = sums[y * (w + 1) + x + 1] + row;
        }
    }
    let r = (w.max(h) / 16).max(4);
    let ink: Vec<bool> = (0..w * h)
        .map(|i| {
            let (x, y) = (i % w, i / w);
            let (x0, x1, y0, y1) = (
                x.saturating_sub(r),
                (x + r + 1).min(w),
                y.saturating_sub(r),
                (y + r + 1).min(h),
            );
            let at = |x: usize, y: usize| sums[y * (w + 1) + x];
            let total = at(x1, y1) + at(x0, y0) - at(x1, y0) - at(x0, y1);
            (gray[i] + CONTRAST) * ((x1 - x0) * (y1 - y0)) as u64 <= total
        })
        .collect();

    // Ink joins diagonally and paper doesn't, so a ring of ink always
    // encloses its window.
    const STEPS: [(isize, isize); 8] = [
        (1, 0),
        (-1, 0),
        (0, 1),
        (0, -1),
        (1, 1),
        (1, -1),
        (-1, 1),
        (-1, -1),
    ];
    let mut label = vec![u32::MAX; w * h];
    let mut blobs = Vec::new();
    let mut stack = Vec::new();
    for start in 0..w * h {
        if label[start] != u32::MAX {
            continue;
        }
        let (id, dark) = (blobs.len() as u32, ink[start]);
        let mut blob = Blob {
            count: 0,
            sum: (0., 0.),
            min: (w, h),
            max: (0, 0),
            edge: false,
        };
        label[start] = id;
        stack.push(start);
        while let Some(i) = stack.pop() {
            let (x, y) = (i % w, i / w);
            blob.count += 1;
            blob.sum.0 += x as f64 + 0.5;
            blob.sum.1 += y as f64 + 0.5;
            blob.min = (blob.min.0.min(x), blob.min.1.min(y));
            blob.max = (blob.max.0.max(x), blob.max.1.max(y));
            blob.edge |= x == 0 || y == 0 || x == w - 1 || y == h - 1;
            for (dx, dy) in &STEPS[..if dark { 8 } else { 4 }] {
                let (nx, ny) = (x.wrapping_add_signed(*dx), y.wrapping_add_signed(*dy));
                let j = ny.wrapping_mul(w).wrapping_add(nx);
                if nx < w && ny < h && label[j] == u32::MAX && ink[j] == dark {
                    label[j] = id;
                    stack.push(j);
                }
            }
        }
        blobs.push(blob);
    }

    // The ink blobs touching each paper blob.
    let mut touching = HashSet::new();
    for i in 0..w * h {
        for j in [i + 1, i + w] {
            if (j == i + 1 && (i + 1) % w == 0) || j >= w * h || ink[i] == ink[j] {
                continue;
            }
            let (paper, dark) = if ink[i] { (j, i) } else { (i, j) };
            touching.insert((label[paper], label[dark]));
        }
    }
    let mut around: HashMap<u32, Vec<&Blob>> = HashMap::new();
    for (paper, dark) in touching {
        around.entry(paper).or_default().push(&blobs[dark as usize]);
    }

    // The largest marker with each number of dots.
    let mut best: [Option<(usize, Point)>; 4] = [None; 4];
    for (paper, darks) in around {
        let window = &blobs[paper as usize];
        let (inner, outer): (Vec<&Blob>, Vec<&Blob>) =
            darks.into_iter().partition(|d| d.inside(window));
        let (&[ring], false) = (&outer[..], window.edge || window.count < 20) else {
            continue;
        };
        let dots = inner
            .iter()
            .filter(|d| d.count * 40 >= window.count)
            .count();
        let parts = || inner.iter().copied().chain([window, ring]);
        let filled: usize = parts().map(|b| b.count).sum();
        let open = (filled - ring.count) as f64 / filled as f64;
        let (bw, bh) = (ring.max.0 - ring.min.0 + 1, ring.max.1 - ring.min.1 + 1);
        if ring.edge
            || !(1..=4).contains(&dots)
            || !(0.25..0.65).contains(&open)
            || bw > 3 * bh
            || bh > 3 * bw
            || filled * 20 < bw * bh * 9
        {
            continue;
        }
        let centre = Point {
            x: parts().map(|b| b.sum.0).sum::<f64>() / filled as f64,
            y: parts().map(|b| b.sum.1).sum::<f64>() / filled as f64,
        };
        let slot = &mut best[dots - 1];
        if slot.is_none_or(|(size, _)| size < filled) {
            *slot = Some((filled, centre));
        }
    }
    let [Some(a), Some(b), Some(c), Some(d)] = best else {
        return None;
    };
    let corners = [a.1, b.1, c.1, d.1];
    well_formed(&corners).then_some(corners)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bed_photo::Homography;

    const BED: f64 = 300.0;

    fn p(x: f64, y: f64) -> Point {
        Point { x, y }
    }

    /// A `w` × `h` photo of a bed with the markers, its corners seen at
    /// `quad`, lit by `light` (0–1 across the photo), blurred and noisy.
    fn photo(w: usize, h: usize, quad: [Point; 4], light: impl Fn(f64) -> f64) -> Vec<u8> {
        let bed = [p(0., 0.), p(BED, 0.), p(BED, BED), p(0., BED)];
        let to_bed = Homography::between(quad, bed).unwrap();
        let mut sharp = vec![0f64; w * h];
        for (i, value) in sharp.iter_mut().enumerate() {
            let (x, y) = ((i % w) as f64, (i / w) as f64);
            for (sx, sy) in [(0.25, 0.25), (0.75, 0.25), (0.25, 0.75), (0.75, 0.75)] {
                let b = to_bed.apply(p(x + sx, y + sy)).unwrap();
                *value += 0.25
                    * if !(0.0..BED).contains(&b.x) || !(0.0..BED).contains(&b.y) {
                        60.
                    } else if inked(BED, BED, b) {
                        30.
                    } else {
                        210.
                    };
            }
        }
        let mut seed = 7u32;
        let mut rgba = Vec::with_capacity(w * h * 4);
        for i in 0..w * h {
            let (x, y) = (i % w, i / w);
            let (x0, x1, y0, y1) = (x.max(1) - 1, (x + 2).min(w), y.max(1) - 1, (y + 2).min(h));
            let near: Vec<f64> = (y0..y1)
                .flat_map(|y| (x0..x1).map(move |x| (x, y)))
                .map(|(x, y)| sharp[y * w + x])
                .collect();
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            let noise = f64::from((seed >> 16) % 21) - 10.;
            let v = near.iter().sum::<f64>() / near.len() as f64 * light(x as f64 / w as f64);
            let v = (v + noise).clamp(0., 255.) as u8;
            rgba.extend([v, v, v, 255]);
        }
        rgba
    }

    fn assert_found(found: Option<[Point; 4]>, quad: [Point; 4], tolerance: f64) {
        let bed = [p(0., 0.), p(BED, 0.), p(BED, BED), p(0., BED)];
        let to_photo = Homography::between(bed, quad).unwrap();
        let found = found.expect("all four markers found");
        for (found, centre) in found.iter().zip(centres(BED, BED)) {
            let want = to_photo.apply(centre).unwrap();
            assert!(
                (found.x - want.x).hypot(found.y - want.y) < tolerance,
                "{found:?} is not near {want:?}"
            );
        }
    }

    #[test]
    fn markers_are_found_in_a_straight_photo() {
        let quad = [p(50., 40.), p(750., 40.), p(750., 740.), p(50., 740.)];
        let rgba = photo(800, 780, quad, |_| 1.0);
        assert_found(find(800, 780, &rgba), quad, 1.5);
    }

    #[test]
    fn markers_are_found_in_perspective_and_uneven_light() {
        // Taken from in front and above: the far edge is shorter and the
        // photo darkens to the right.
        let quad = [p(180., 60.), p(820., 80.), p(960., 690.), p(40., 700.)];
        let rgba = photo(1000, 750, quad, |x| 1.05 - 0.5 * x);
        assert_found(find(1000, 750, &rgba), quad, 3.0);
    }

    #[test]
    fn a_photo_without_all_four_markers_finds_none() {
        let quad = [p(50., 40.), p(750., 40.), p(750., 740.), p(50., 740.)];
        let mut rgba = photo(800, 780, quad, |_| 1.0);
        assert!(find(800, 780, &vec![180; 800 * 780 * 4]).is_none());
        // Paper over the bottom-left marker.
        for y in 640..760 {
            for x in 30..160 {
                rgba[(y * 800 + x) * 4..][..3].copy_from_slice(&[210; 3]);
            }
        }
        assert!(find(800, 780, &rgba).is_none());
    }

    #[test]
    fn the_marker_drawing_matches_the_marker_shapes() {
        let svg = svg(BED, BED);
        let design = crate::svg_import::parse_svg_design(svg.as_bytes()).unwrap();
        // A ring per marker and 1 + 2 + 3 + 4 dots.
        assert_eq!(design.leaves.len(), 14);
        assert!(inked(BED, BED, p(INSET - 15., INSET)));
        assert!(!inked(BED, BED, p(INSET, INSET)));
        assert!(inked(BED, BED, p(INSET - 5., INSET - 5.)));
        assert!(!inked(BED, BED, p(INSET + 5., INSET - 5.)));
        assert!(inked(BED, BED, p(BED - INSET + 5., INSET - 5.)));
    }
}
