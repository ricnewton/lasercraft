//! Clip planned output to the bed.
//!
//! Objects may hang off the bed (the document page). Only the part on the bed
//! is burned: outlines are cut at the bed edge into open pieces, and Fill and
//! Engrave rows that lie off the bed are left out. Engrave and Fill still need
//! room beside each row to speed up and slow down, so a row that reaches a
//! side edge is still refused by the job's bed check with that advice.

use crate::model::{Document, Point};
use crate::score::PlanarTranslation;

/// The bed in emitted (job) coordinates: world coordinates minus the job's
/// planar translation, limited to both the page and the machine bed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BedRect {
    pub min_x: f64,
    pub min_y: f64,
    pub max_x: f64,
    pub max_y: f64,
}

impl BedRect {
    pub fn for_document(document: &Document, translation: PlanarTranslation) -> Self {
        let bed = crate::job::MACHINE_BED_MM;
        // Emitted points are quantized to micrometres. Round the edges inward
        // to that grid so a clipped point never lands just past the bed.
        let inward_min = |v: f64| (v * 1000.0).ceil() / 1000.0;
        let inward_max = |v: f64| (v * 1000.0).floor() / 1000.0;
        Self {
            min_x: inward_min(-translation.x_offset_mm),
            min_y: inward_min(-translation.y_offset_mm),
            max_x: inward_max(document.width_mm.min(bed) - translation.x_offset_mm),
            max_y: inward_max(document.height_mm.min(bed) - translation.y_offset_mm),
        }
    }

    pub fn contains(&self, p: Point) -> bool {
        p.x >= self.min_x && p.x <= self.max_x && p.y >= self.min_y && p.y <= self.max_y
    }

    pub fn contains_y(&self, y: f64) -> bool {
        y >= self.min_y && y <= self.max_y
    }

    fn snap(&self, p: Point) -> Point {
        let q = |v: f64| (v * 1000.0).round() / 1000.0;
        Point {
            x: q(p.x).clamp(self.min_x, self.max_x),
            y: q(p.y).clamp(self.min_y, self.max_y),
        }
    }

    /// Liang–Barsky: the parameter range of segment `a`→`b` inside the bed.
    fn clip_segment(&self, a: Point, b: Point) -> Option<(f64, f64)> {
        let (dx, dy) = (b.x - a.x, b.y - a.y);
        let mut t0: f64 = 0.0;
        let mut t1: f64 = 1.0;
        for (p, q) in [
            (-dx, a.x - self.min_x),
            (dx, self.max_x - a.x),
            (-dy, a.y - self.min_y),
            (dy, self.max_y - a.y),
        ] {
            if p == 0.0 {
                if q < 0.0 {
                    return None;
                }
            } else {
                let r = q / p;
                if p < 0.0 {
                    t0 = t0.max(r);
                } else {
                    t1 = t1.min(r);
                }
            }
        }
        (t0 <= t1).then_some((t0, t1))
    }
}

/// The pieces of a polyline that lie on the bed, or `None` when it lies
/// entirely on the bed and needs no change. A closed polyline cut by an edge
/// keeps its start and end joined when both are on the bed.
pub fn clip_polyline(points: &[Point], bed: BedRect) -> Option<Vec<Vec<Point>>> {
    if points.iter().all(|&p| bed.contains(p)) {
        return None;
    }
    let mut pieces: Vec<Vec<Point>> = Vec::new();
    let mut current: Vec<Point> = Vec::new();
    let lerp = |a: Point, b: Point, t: f64| Point {
        x: a.x + (b.x - a.x) * t,
        y: a.y + (b.y - a.y) * t,
    };
    let push = |piece: &mut Vec<Point>, p: Point| {
        if piece.last() != Some(&p) {
            piece.push(p);
        }
    };
    for pair in points.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        match bed.clip_segment(a, b) {
            Some((t0, t1)) => {
                let start = if t0 == 0.0 {
                    a
                } else {
                    bed.snap(lerp(a, b, t0))
                };
                let end = if t1 == 1.0 {
                    b
                } else {
                    bed.snap(lerp(a, b, t1))
                };
                if t0 > 0.0 && !current.is_empty() {
                    pieces.push(std::mem::take(&mut current));
                }
                push(&mut current, start);
                push(&mut current, end);
                if t1 < 1.0 {
                    pieces.push(std::mem::take(&mut current));
                }
            }
            None => {
                if !current.is_empty() {
                    pieces.push(std::mem::take(&mut current));
                }
            }
        }
    }
    if !current.is_empty() {
        pieces.push(current);
    }
    pieces.retain(|piece| piece.len() >= 2);
    let closed = points.len() > 2 && points.first() == points.last();
    if closed
        && pieces.len() > 1
        && bed.contains(points[0])
        && pieces[0].first() == points.first()
        && pieces.last().and_then(|p| p.last()) == points.last()
    {
        let first = pieces.remove(0);
        let last = pieces.last_mut().expect("more than one piece");
        last.extend(first.into_iter().skip(1));
    }
    Some(pieces)
}

pub fn polyline_length(points: &[Point]) -> f64 {
    points
        .windows(2)
        .map(|e| (e[1].x - e[0].x).hypot(e[1].y - e[0].y))
        .sum()
}

/// Cut the planned vector runs at the bed edge. The planner samples runs
/// from the source shapes again, so they are clipped here as well.
pub fn clip_vector_plan(
    plan: &mut crate::vector_planning::VectorExecutionPlan,
    items: &[crate::prepared_processing::PreparedItem],
    bed: BedRect,
) {
    if plan
        .runs
        .iter()
        .all(|run| run.emitted_points.iter().all(|&p| bed.contains(p)))
    {
        return;
    }
    let mut runs = Vec::with_capacity(plan.runs.len());
    for run in std::mem::take(&mut plan.runs) {
        match clip_polyline(&run.emitted_points, bed) {
            None => runs.push(run),
            Some(pieces) => runs.extend(pieces.into_iter().map(|emitted_points| {
                crate::vector_planning::VectorRun {
                    outline_length_mm: polyline_length(&emitted_points),
                    emitted_points,
                    ..run.clone()
                }
            })),
        }
    }
    plan.total_outline_length_mm = runs.iter().map(|run| run.outline_length_mm).sum();
    plan.total_processing_length_mm = runs
        .iter()
        .map(|run| {
            let item = &items[plan.records[run.record_index].source_item_index];
            run.outline_length_mm * f64::from(item.passes())
        })
        .sum();
    plan.runs = runs;
}

/// Leave out Fill scan lines (or offset rings) that burn nothing on the bed.
/// A line that burns partly on the bed is kept whole: its run-up beside the
/// artwork cannot be cut short, so the job's bed check decides it. Returns
/// false when no line is left.
pub fn clip_fill_rows(item: &mut crate::vector_fill::FillItem, bed: BedRect) -> bool {
    use crate::vector_fill::FillPhase;
    let burns_on_bed = |moves: &[crate::vector_fill::FillMove]| {
        moves.windows(2).any(|pair| {
            pair[1].phase == FillPhase::Powered
                && bed
                    .clip_segment(pair[0].destination_mm, pair[1].destination_mm)
                    .is_some()
        })
    };
    let mut rows = Vec::new();
    let mut index = 0;
    while index < item.moves.len() {
        let row = item.moves[index].row_index;
        let end = item.moves[index..]
            .iter()
            .position(|m| m.row_index != row)
            .map_or(item.moves.len(), |n| index + n);
        rows.push(index..end);
        index = end;
    }
    let kept_rows: Vec<_> = rows
        .into_iter()
        .filter(|row| burns_on_bed(&item.moves[row.clone()]))
        .collect();
    if kept_rows.iter().map(|row| row.len()).sum::<usize>() == item.moves.len() {
        return true;
    }
    let mut kept: Vec<_> = kept_rows
        .into_iter()
        .flat_map(|row| item.moves[row].iter().cloned())
        .collect();
    if let Some(first) = kept.first_mut() {
        first.phase = FillPhase::Approach;
    }
    let mut length = 0.0;
    for pair in kept.windows(2) {
        if pair[1].phase == FillPhase::Powered {
            let (a, b) = (pair[0].destination_mm, pair[1].destination_mm);
            length += (b.x - a.x).hypot(b.y - a.y);
        }
    }
    item.moves = kept;
    item.processing_length_mm = length;
    !item.moves.is_empty()
}

/// Whiten Engrave pixels whose scan row or powered span lies off the bed, so
/// they are neither burned nor travelled over. `origin` is the image's world
/// origin; `bed` is in world coordinates here (no translation).
pub fn whiten_off_bed_pixels(
    pixels: &mut [u8],
    width: u32,
    origin: Point,
    pitch_mm: f64,
    bed: BedRect,
) -> bool {
    let width = width as usize;
    if width == 0 {
        return false;
    }
    let mut changed = false;
    for (row_index, row) in pixels.chunks_exact_mut(width).enumerate() {
        let y = origin.y + row_index as f64 * pitch_mm;
        let row_on_bed = bed.contains_y(y);
        for (column, value) in row.iter_mut().enumerate() {
            let left = origin.x + column as f64 * pitch_mm;
            let right = left + pitch_mm;
            let on_bed = row_on_bed && left >= bed.min_x && right <= bed.max_x + 1e-9;
            if !on_bed && *value != 255 {
                *value = 255;
                changed = true;
            }
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    const BED: BedRect = BedRect {
        min_x: 0.0,
        min_y: 0.0,
        max_x: 300.0,
        max_y: 300.0,
    };

    fn p(x: f64, y: f64) -> Point {
        Point { x, y }
    }

    #[test]
    fn polyline_on_the_bed_is_unchanged() {
        assert_eq!(
            clip_polyline(&[p(1., 1.), p(299., 1.), p(299., 299.)], BED),
            None
        );
    }

    #[test]
    fn rectangle_off_the_right_edge_becomes_one_open_piece() {
        // Clockwise from the top-left corner, which is on the bed.
        let rect = [
            p(250., 10.),
            p(350., 10.),
            p(350., 60.),
            p(250., 60.),
            p(250., 10.),
        ];
        let pieces = clip_polyline(&rect, BED).unwrap();
        assert_eq!(
            pieces,
            vec![vec![p(300., 60.), p(250., 60.), p(250., 10.), p(300., 10.)]]
        );
    }

    #[test]
    fn rectangle_starting_off_the_bed_keeps_one_piece() {
        let rect = [
            p(-50., 10.),
            p(50., 10.),
            p(50., 60.),
            p(-50., 60.),
            p(-50., 10.),
        ];
        let pieces = clip_polyline(&rect, BED).unwrap();
        assert_eq!(
            pieces,
            vec![vec![p(0., 10.), p(50., 10.), p(50., 60.), p(0., 60.)]]
        );
    }

    #[test]
    fn polyline_crossing_off_and_back_splits() {
        let line = [p(10., 10.), p(10., 350.), p(20., 350.), p(20., 10.)];
        let pieces = clip_polyline(&line, BED).unwrap();
        assert_eq!(
            pieces,
            vec![
                vec![p(10., 10.), p(10., 300.)],
                vec![p(20., 300.), p(20., 10.)]
            ]
        );
    }

    #[test]
    fn polyline_entirely_off_the_bed_has_no_pieces() {
        let line = [p(310., 10.), p(350., 10.)];
        assert_eq!(clip_polyline(&line, BED), Some(vec![]));
    }

    #[test]
    fn clipped_points_round_onto_the_bed() {
        let translated = BedRect::for_document(
            &Document::default(),
            PlanarTranslation::explicit_offline(0.0004, 0.0),
        );
        assert_eq!(translated.min_x, 0.0);
        assert!(translated.max_x <= 300.0 - 0.0004);
        let pieces = clip_polyline(&[p(1., 1.), p(400., 1.000_3)], translated).unwrap();
        let end = *pieces[0].last().unwrap();
        assert!(end.x + 0.0004 <= 300.0);
        assert_eq!(end.x, translated.max_x);
    }

    #[test]
    fn pixels_off_the_bed_are_whitened() {
        let mut pixels = vec![0u8; 4 * 2];
        // Four 1 mm columns from x = 298: the last two are off the bed. The
        // second row is at y = 301, below it.
        assert!(whiten_off_bed_pixels(
            &mut pixels,
            4,
            p(298., 300.),
            1.0,
            BED
        ));
        assert_eq!(pixels, vec![0, 0, 255, 255, 255, 255, 255, 255]);
    }
}
