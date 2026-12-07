//! Bounded native-style ordering of already staged Float32 contours in one bucket.
//!
//! The caller owns layer/priority grouping, source records, coordinate staging,
//! output translation, and policy selection. It routes bounded finite staged
//! polylines; source subdivision and device behavior are outside this module.

use std::collections::{HashSet, VecDeque};

const SIDE: usize = 2000;
const CELLS: usize = SIDE * SIDE;
const EPSILON: f32 = 0.001;
const MAX_COST: f32 = 1_000_000_000.0;
const MAX_REGIONS: usize = 8192;
const MAX_POINTS_PER_CONTOUR: usize = 65_537;
const MAX_BUCKET_POINTS: usize = 262_144;
const MAX_DDA_WORK: usize = 16_777_216;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlanningPoint {
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct PlanningContour<'a> {
    pub source_index: usize,
    pub points: &'a [PlanningPoint],
}

/// The retained predicate subtracts staged endpoints in Float32, then widens
/// the absolute per-axis differences for an inclusive threshold comparison.
pub fn is_closed(points: &[PlanningPoint]) -> bool {
    let Some((first, last)) = points.first().zip(points.last()) else {
        return false;
    };
    points.len() >= 2
        && ((first.x - last.x) as f64).abs() <= f64::from(EPSILON)
        && ((first.y - last.y) as f64).abs() <= f64::from(EPSILON)
}

/// Reconstruct the selected source traversal without changing its input.
pub fn traversal_indices(
    points: &[PlanningPoint],
    entry_index: usize,
) -> Result<Vec<usize>, PlanningError> {
    validate_points(points)?;
    let count = points.len();
    if entry_index >= count {
        return Err(PlanningError::UnsupportedGeometry);
    }
    if entry_index == 0 {
        return Ok((0..count).collect());
    }
    if entry_index == count - 1 {
        return Ok((0..count).rev().collect());
    }
    if !is_closed(points) {
        return Err(PlanningError::UnsupportedGeometry);
    }
    let mut result = Vec::with_capacity(count);
    for step in 0..=count {
        let index = (step + entry_index) % count;
        if index != 0 {
            result.push(index);
        }
    }
    if result.len() != count {
        return Err(PlanningError::AmbiguousTopology);
    }
    Ok(result)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlanningMode {
    Default,
    InsideFirst,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ContourVisit {
    pub source_index: usize,
    pub entry_index: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlanningError {
    UnsupportedGeometry,
    InvalidCoordinate,
    ResourceLimit,
    AmbiguousTopology,
    DistanceLimit,
}

#[derive(Clone, Copy)]
struct Pixel {
    x: usize,
    y: usize,
}

impl Pixel {
    fn index(self) -> usize {
        self.x * SIDE + self.y
    }
}

#[derive(Clone, Copy)]
struct Fit {
    source_min: PlanningPoint,
    source_max: PlanningPoint,
    target_min: PlanningPoint,
    target_max: PlanningPoint,
}

/// Plans one pre-grouped bucket. Failure has no mutation or partial result.
pub fn plan_bucket(
    mode: PlanningMode,
    contours: &[PlanningContour<'_>],
) -> Result<Vec<ContourVisit>, PlanningError> {
    validate(contours)?;
    let mut seed = PlanningPoint { x: 0.0, y: 0.0 };
    let mut order = Vec::with_capacity(contours.len());
    if mode == PlanningMode::Default {
        let candidates: Vec<_> = (0..contours.len()).collect();
        route(contours, &candidates, &mut seed, &mut order)?;
    } else {
        inside_first(contours, &mut seed, &mut order)?;
    }
    if order.len() != contours.len() {
        return Err(PlanningError::AmbiguousTopology);
    }
    let mut seen = vec![false; contours.len()];
    for visit in &order {
        let position = contours
            .iter()
            .position(|item| item.source_index == visit.source_index)
            .ok_or(PlanningError::AmbiguousTopology)?;
        if seen[position] || visit.entry_index >= contours[position].points.len() {
            return Err(PlanningError::AmbiguousTopology);
        }
        seen[position] = true;
    }
    if seen.iter().any(|visited| !visited) {
        return Err(PlanningError::AmbiguousTopology);
    }
    Ok(order)
}

fn validate(contours: &[PlanningContour<'_>]) -> Result<(), PlanningError> {
    if contours.is_empty() || contours.len() >= 1000 {
        return Err(PlanningError::ResourceLimit);
    }
    let mut source_ids = HashSet::with_capacity(contours.len());
    let mut total_points = 0usize;
    for contour in contours {
        if !source_ids.insert(contour.source_index) {
            return Err(PlanningError::UnsupportedGeometry);
        }
        validate_points(contour.points)?;
        total_points = total_points
            .checked_add(contour.points.len())
            .ok_or(PlanningError::ResourceLimit)?;
        if total_points > MAX_BUCKET_POINTS {
            return Err(PlanningError::ResourceLimit);
        }
    }
    Ok(())
}

fn validate_points(points: &[PlanningPoint]) -> Result<(), PlanningError> {
    if points.len() < 2 {
        return Err(PlanningError::UnsupportedGeometry);
    }
    if points.len() > MAX_POINTS_PER_CONTOUR {
        return Err(PlanningError::ResourceLimit);
    }
    for point in points {
        if !point.x.is_finite()
            || !point.y.is_finite()
            || point.x <= -999_999.0
            || point.x >= 999_999.0
            || point.y <= -999_999.0
            || point.y >= 999_999.0
        {
            return Err(PlanningError::InvalidCoordinate);
        }
    }
    if points.iter().all(|point| *point == points[0]) {
        return Err(PlanningError::UnsupportedGeometry);
    }
    Ok(())
}

fn squared(a: PlanningPoint, b: PlanningPoint) -> Result<f32, PlanningError> {
    let dx = a.x - b.x;
    let dy = a.y - b.y;
    let value = dx * dx + dy * dy;
    if !value.is_finite() {
        return Err(PlanningError::DistanceLimit);
    }
    Ok(value)
}

fn nearest(
    contour: &PlanningContour<'_>,
    seed: PlanningPoint,
) -> Result<(f32, usize, PlanningPoint), PlanningError> {
    let p = contour.points;
    if !is_closed(p) {
        let first = squared(seed, p[0])?;
        let last_index = p.len() - 1;
        let last = squared(seed, p[last_index])?;
        if first < last {
            Ok((first, 0, p[last_index]))
        } else {
            Ok((last, last_index, p[0]))
        }
    } else {
        let mut best = (MAX_COST, 0, p[0]);
        for (entry, &point) in p.iter().enumerate() {
            let cost = squared(seed, point)?;
            if cost < best.0 {
                best = (cost, entry, point);
            }
        }
        Ok(best)
    }
}

fn route(
    contours: &[PlanningContour<'_>],
    candidates: &[usize],
    seed: &mut PlanningPoint,
    visits: &mut Vec<ContourVisit>,
) -> Result<(), PlanningError> {
    let mut chosen = vec![false; candidates.len()];
    for _ in candidates {
        let mut best: Option<(usize, f32, usize, PlanningPoint)> = None;
        for (slot, &index) in candidates.iter().enumerate() {
            if chosen[slot] {
                continue;
            }
            let (cost, entry, next) = nearest(&contours[index], *seed)?;
            if cost < MAX_COST && best.is_none_or(|(_, previous, _, _)| cost < previous) {
                best = Some((slot, cost, entry, next));
            }
        }
        let (slot, _, entry, next) = best.ok_or(PlanningError::DistanceLimit)?;
        chosen[slot] = true;
        *seed = next;
        visits.push(ContourVisit {
            source_index: contours[candidates[slot]].source_index,
            entry_index: entry,
        });
    }
    Ok(())
}

fn fit(contours: &[PlanningContour<'_>]) -> Result<Fit, PlanningError> {
    let mut xmin = 999_999.0_f32;
    let mut xmax = -999_999.0_f32;
    let mut ymin = 999_999.0_f32;
    let mut ymax = -999_999.0_f32;
    for contour in contours {
        for p in contour.points {
            xmin = xmin.min(p.x);
            xmax = xmax.max(p.x);
            ymin = ymin.min(p.y);
            ymax = ymax.max(p.y);
        }
    }
    xmax += EPSILON;
    ymax += EPSILON;
    let width = xmax - xmin;
    let height = ymax - ymin;
    let ratio = width / height;
    if !ratio.is_finite() || ratio <= 0.0 {
        return Err(PlanningError::InvalidCoordinate);
    }
    let lx = 1997.0_f32;
    let ly = 1997.0_f32;
    let ax = (lx - 2.0).abs() + EPSILON;
    let ay = (ly - 2.0).abs() + EPSILON;
    let cx = (lx + 2.0) * 0.5;
    let cy = (ly + 2.0) * 0.5;
    let (tx0, tx1, ty0, ty1) = if ax / ay <= ratio {
        let half = (ax / ratio) * 0.5;
        (2.0, lx, cy - half, cy + half)
    } else {
        let half = (ay * ratio) * 0.5;
        (cx - half, cx + half, 2.0, ly)
    };
    let target_max = PlanningPoint {
        x: tx1 + EPSILON,
        y: ty1 + EPSILON,
    };
    if [tx0, ty0, target_max.x, target_max.y]
        .iter()
        .any(|value| !value.is_finite() || *value < 0.0 || *value >= SIDE as f32)
    {
        return Err(PlanningError::InvalidCoordinate);
    }
    Ok(Fit {
        source_min: PlanningPoint { x: xmin, y: ymin },
        source_max: PlanningPoint { x: xmax, y: ymax },
        target_min: PlanningPoint { x: tx0, y: ty0 },
        target_max,
    })
}

fn pixel(x: f32, y: f32) -> Result<Pixel, PlanningError> {
    if !x.is_finite()
        || !y.is_finite()
        || x < 0.0
        || y < 0.0
        || x >= SIDE as f32
        || y >= SIDE as f32
    {
        return Err(PlanningError::InvalidCoordinate);
    }
    Ok(Pixel {
        x: x.trunc() as usize,
        y: y.trunc() as usize,
    })
}

fn map_point(p: PlanningPoint, fit: Fit) -> Result<Pixel, PlanningError> {
    let tx = (p.x - fit.source_min.x) / (fit.source_max.x - fit.source_min.x);
    let ty = (p.y - fit.source_min.y) / (fit.source_max.y - fit.source_min.y);
    let x = ((1.0 - tx) * fit.target_min.x + tx * fit.target_max.x) + 0.5;
    let y = ((1.0 - ty) * fit.target_min.y + ty * fit.target_max.y) + 0.5;
    pixel(x, y)
}

fn ink_segment(grid: &mut [bool], a: Pixel, b: Pixel) -> Result<(), PlanningError> {
    let count = a.x.abs_diff(b.x).max(a.y.abs_diff(b.y));
    if count == 0 {
        return Ok(());
    }
    for step in 0..=count {
        let t = (step as f32) / (count as f32);
        let x = ((a.x as f32 * (1.0 - t) + 0.5) + b.x as f32 * t).trunc();
        let y = ((a.y as f32 * (1.0 - t) + 0.5) + b.y as f32 * t).trunc();
        grid[pixel(x, y)?.index()] = true;
    }
    Ok(())
}

struct Components {
    ids: Vec<u32>,
    ink: Vec<bool>,
    seeds: Vec<Pixel>,
}

fn components(grid: &[bool]) -> Result<Components, PlanningError> {
    let mut ids = vec![u32::MAX; CELLS];
    let mut ink = Vec::new();
    let mut seeds = Vec::new();
    let mut queue = VecDeque::new();
    for x in 0..SIDE {
        for y in 0..SIDE {
            let index = x * SIDE + y;
            if ids[index] != u32::MAX {
                continue;
            }
            if ink.len() >= MAX_REGIONS {
                return Err(PlanningError::ResourceLimit);
            }
            let value = grid[index];
            let id = ink.len() as u32;
            ids[index] = id;
            ink.push(value);
            seeds.push(Pixel { x, y });
            queue.push_back(Pixel { x, y });
            while let Some(current) = queue.pop_front() {
                let x0 = current.x.saturating_sub(1);
                let x1 = (current.x + 1).min(SIDE - 1);
                let y0 = current.y.saturating_sub(1);
                let y1 = (current.y + 1).min(SIDE - 1);
                for nx in x0..=x1 {
                    for ny in y0..=y1 {
                        if !value && nx != current.x && ny != current.y {
                            continue;
                        }
                        let next = nx * SIDE + ny;
                        if ids[next] == u32::MAX && grid[next] == value {
                            ids[next] = id;
                            queue.push_back(Pixel { x: nx, y: ny });
                        }
                    }
                }
            }
        }
    }
    Ok(Components { ids, ink, seeds })
}

fn relations(ids: &[u32]) -> Vec<(usize, usize)> {
    let mut seen = HashSet::new();
    let mut pairs = Vec::new();
    for y in 0..SIDE {
        for x in 0..SIDE {
            let a = ids[x * SIDE + y] as usize;
            for neighbor in [
                (x + 1 < SIDE).then_some((x + 1) * SIDE + y),
                (y + 1 < SIDE).then_some(x * SIDE + y + 1),
            ]
            .into_iter()
            .flatten()
            {
                let b = ids[neighbor] as usize;
                if a != b && seen.insert((a.min(b), a.max(b))) {
                    pairs.push((a, b));
                }
            }
        }
    }
    pairs
}

fn inside_first(
    contours: &[PlanningContour<'_>],
    route_seed: &mut PlanningPoint,
    visits: &mut Vec<ContourVisit>,
) -> Result<(), PlanningError> {
    let fitted = fit(contours)?;
    let mut starts = Vec::with_capacity(contours.len());
    let mut mapped_contours = Vec::with_capacity(contours.len());
    let mut dda_work = 0usize;
    for contour in contours {
        let mapped: Vec<_> = contour
            .points
            .iter()
            .map(|&p| map_point(p, fitted))
            .collect::<Result<_, _>>()?;
        let mut has_visible_chord = false;
        for pair in mapped.windows(2) {
            let span = pair[0]
                .x
                .abs_diff(pair[1].x)
                .max(pair[0].y.abs_diff(pair[1].y));
            if span == 0 {
                continue;
            }
            has_visible_chord = true;
            dda_work = dda_work
                .checked_add(span + 1)
                .ok_or(PlanningError::ResourceLimit)?;
            if dda_work > MAX_DDA_WORK {
                return Err(PlanningError::ResourceLimit);
            }
        }
        if !has_visible_chord {
            return Err(PlanningError::UnsupportedGeometry);
        }
        starts.push(mapped[0]);
        mapped_contours.push(mapped);
    }
    let mut grid = vec![false; CELLS];
    for mapped in &mapped_contours {
        for pair in mapped.windows(2) {
            if pair[0].index() == pair[1].index() {
                continue;
            }
            ink_segment(&mut grid, pair[0], pair[1])?;
        }
    }
    let first = components(&grid)?;
    let second = components(&grid)?;
    if second.ink.first() != Some(&false)
        || second.seeds.first().is_none_or(|p| p.x != 0 || p.y != 0)
    {
        return Err(PlanningError::AmbiguousTopology);
    }
    // The two native scans use the same clear4/ink8 partition, while retaining
    // distinct label meanings. Distances are shortest orthogonal component hops
    // from every border component, with clear=0 and ink=1 initial values.
    let first_pairs = relations(&first.ids);
    let mut neighbors = vec![Vec::new(); first.ink.len()];
    for (a, b) in first_pairs {
        neighbors[a].push(b);
        neighbors[b].push(a);
    }
    let mut distances = vec![u32::MAX; first.ink.len()];
    let mut queue = VecDeque::new();
    for x in 0..SIDE {
        for index in [x * SIDE, x * SIDE + SIDE - 1, x, (SIDE - 1) * SIDE + x] {
            let id = first.ids[index] as usize;
            let initial = u32::from(first.ink[id]);
            if initial < distances[id] {
                distances[id] = initial;
                queue.push_back(id);
            }
        }
    }
    while let Some(id) = queue.pop_front() {
        for &next in &neighbors[id] {
            let proposed = distances[id].saturating_add(1);
            if proposed < distances[next] {
                distances[next] = proposed;
                queue.push_back(next);
            }
        }
    }
    let mut groups = vec![Vec::new(); second.ink.len()];
    for (source, start) in starts.into_iter().enumerate() {
        groups[second.ids[start.index()] as usize].push(source);
    }
    let mut children = vec![Vec::new(); groups.len()];
    let mut parents = vec![None; groups.len()];
    for (a, b) in relations(&second.ids) {
        let da = distances[first.ids[second.seeds[a].index()] as usize];
        let db = distances[first.ids[second.seeds[b].index()] as usize];
        if da == u32::MAX || db == u32::MAX {
            return Err(PlanningError::AmbiguousTopology);
        }
        let (parent, child) = if da < db { (a, b) } else { (b, a) };
        if parents[child].replace(parent).is_some() {
            return Err(PlanningError::AmbiguousTopology);
        }
        children[parent].push(child);
    }
    if parents[0].is_some() {
        return Err(PlanningError::AmbiguousTopology);
    }
    let mut state = vec![0_u8; groups.len()];
    emit_region(
        0, contours, &groups, &children, route_seed, visits, &mut state, 0,
    )?;
    if state.iter().any(|&value| value != 2) {
        return Err(PlanningError::AmbiguousTopology);
    }
    Ok(())
}

// Keep traversal inputs explicit: the topology and emitted route are distinct state.
#[allow(clippy::too_many_arguments)]
fn emit_region(
    region: usize,
    contours: &[PlanningContour<'_>],
    groups: &[Vec<usize>],
    children: &[Vec<usize>],
    route_seed: &mut PlanningPoint,
    visits: &mut Vec<ContourVisit>,
    state: &mut [u8],
    depth: usize,
) -> Result<(), PlanningError> {
    if depth >= 512 {
        return Err(PlanningError::ResourceLimit);
    }
    if state[region] != 0 {
        return Err(PlanningError::AmbiguousTopology);
    }
    state[region] = 1;
    if children[region]
        .iter()
        .any(|&child| groups[child].is_empty())
    {
        for &child in &children[region] {
            emit_region(
                child,
                contours,
                groups,
                children,
                route_seed,
                visits,
                state,
                depth + 1,
            )?;
        }
    } else {
        let representatives: Vec<_> = children[region]
            .iter()
            .map(|&child| groups[child][0])
            .collect();
        let mut sibling_seed = PlanningPoint { x: 0.0, y: 0.0 };
        let mut sibling_visits = Vec::new();
        route(
            contours,
            &representatives,
            &mut sibling_seed,
            &mut sibling_visits,
        )?;
        for sibling in sibling_visits {
            let child = children[region]
                .iter()
                .copied()
                .find(|&candidate| {
                    contours[groups[candidate][0]].source_index == sibling.source_index
                })
                .ok_or(PlanningError::AmbiguousTopology)?;
            emit_region(
                child,
                contours,
                groups,
                children,
                route_seed,
                visits,
                state,
                depth + 1,
            )?;
        }
    }
    route(contours, &groups[region], route_seed, visits)?;
    state[region] = 2;
    Ok(())
}

#[cfg(test)]
mod source_contract_tests {
    use super::*;

    #[test]
    fn rounded_dda_marks_half_cell_without_supercover() {
        let mut grid = vec![false; CELLS];
        ink_segment(&mut grid, Pixel { x: 0, y: 0 }, Pixel { x: 2, y: 1 }).unwrap();
        assert!(grid[Pixel { x: 1, y: 1 }.index()]);
        assert!(!grid[Pixel { x: 1, y: 0 }.index()]);
        assert_eq!(grid.iter().filter(|&&value| value).count(), 3);
    }

    #[test]
    fn ink_diagonals_connect_but_clear_diagonals_do_not() {
        let mut clear = vec![false; CELLS];
        clear[Pixel { x: 5, y: 5 }.index()] = true;
        clear[Pixel { x: 6, y: 6 }.index()] = true;
        let ink_map = components(&clear).unwrap();
        assert_eq!(
            ink_map.ids[Pixel { x: 5, y: 5 }.index()],
            ink_map.ids[Pixel { x: 6, y: 6 }.index()]
        );
        let mut ink = vec![true; CELLS];
        ink[Pixel { x: 5, y: 5 }.index()] = false;
        ink[Pixel { x: 6, y: 6 }.index()] = false;
        let clear_map = components(&ink).unwrap();
        assert_ne!(
            clear_map.ids[Pixel { x: 5, y: 5 }.index()],
            clear_map.ids[Pixel { x: 6, y: 6 }.index()]
        );
    }

    #[test]
    fn relation_keeps_first_orientation_and_deduplicates_undirected_pair() {
        let mut ids = vec![1_u32; CELLS];
        ids[Pixel { x: 0, y: 0 }.index()] = 2;
        let pairs = relations(&ids);
        assert_eq!(pairs, vec![(2, 1)]);
    }

    #[test]
    fn empty_region_keeps_original_child_order_through_postorder() {
        let far = [
            PlanningPoint { x: 50.0, y: 0.0 },
            PlanningPoint { x: 51.0, y: 0.0 },
        ];
        let near = [
            PlanningPoint { x: 1.0, y: 0.0 },
            PlanningPoint { x: 2.0, y: 0.0 },
        ];
        let contours = [
            PlanningContour {
                source_index: 5,
                points: &far,
            },
            PlanningContour {
                source_index: 7,
                points: &near,
            },
        ];
        let groups = vec![vec![], vec![], vec![1], vec![0]];
        let children = vec![vec![1, 2], vec![3], vec![], vec![]];
        let mut seed = PlanningPoint { x: 0.0, y: 0.0 };
        let mut visits = Vec::new();
        let mut state = vec![0; 4];
        emit_region(
            0,
            &contours,
            &groups,
            &children,
            &mut seed,
            &mut visits,
            &mut state,
            0,
        )
        .unwrap();
        assert_eq!(
            visits
                .iter()
                .map(|visit| visit.source_index)
                .collect::<Vec<_>>(),
            [5, 7]
        );
    }

    #[test]
    fn sibling_representatives_start_at_zero_while_emission_keeps_shared_seed() {
        let far = [
            PlanningPoint { x: 10.0, y: 0.0 },
            PlanningPoint { x: 11.0, y: 0.0 },
        ];
        let near = [
            PlanningPoint { x: 1.0, y: 0.0 },
            PlanningPoint { x: 2.0, y: 0.0 },
        ];
        let contours = [
            PlanningContour {
                source_index: 5,
                points: &far,
            },
            PlanningContour {
                source_index: 7,
                points: &near,
            },
        ];
        let groups = vec![vec![], vec![0], vec![1]];
        let children = vec![vec![1, 2], vec![], vec![]];
        let mut representative_seed = PlanningPoint { x: 0.0, y: 0.0 };
        let mut representative_visits = Vec::new();
        route(
            &contours,
            &[0, 1],
            &mut representative_seed,
            &mut representative_visits,
        )
        .unwrap();
        assert_eq!(
            representative_visits[0],
            ContourVisit {
                source_index: 7,
                entry_index: 0
            }
        );
        let mut seed = PlanningPoint { x: 100.0, y: 0.0 };
        let mut visits = Vec::new();
        emit_region(
            0,
            &contours,
            &groups,
            &children,
            &mut seed,
            &mut visits,
            &mut [0; 3],
            0,
        )
        .unwrap();
        assert_eq!(
            visits[0],
            ContourVisit {
                source_index: 7,
                entry_index: 1
            }
        );
        assert_eq!(
            visits[1],
            ContourVisit {
                source_index: 5,
                entry_index: 0
            }
        );
        assert_eq!(seed, far[1]);
    }
}
