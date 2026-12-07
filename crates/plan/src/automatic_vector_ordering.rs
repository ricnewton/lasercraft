//! Opt-in polygon routing over explicitly supplied emitted-grid geometry.
//!
//! This modelled software policy is independent of the pinned native raster
//! planner. Coordinates are integer micrometres, not physical motion authority.
//! The caller must qualify source-to-grid mapping, settings and source freshness.
//! This module neither quantizes curves nor emits jobs. Input order is the stable
//! output encounter order. ClosedPolygon declares an implicit last-to-first edge.
use sha2::{Digest, Sha256};
use std::collections::HashSet;

pub const PLANNER_REVISION: &str = "strict_polygon_nearby_v1";
pub const MAX_COORDINATE_UM: i64 = 1_000_000_000;
pub const MAX_CONTOURS: usize = 256;
pub const MAX_VERTICES: usize = 4096;
pub const MAX_SEGMENT_CHECKS: usize = 4_000_000;
pub const MAX_PASSES: u32 = 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GridPoint {
    pub x_um: i64,
    pub y_um: i64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    Score,
    Cut,
    Fill,
    Raster,
}
#[derive(Clone, Debug)]
pub enum Geometry {
    /// Unique consecutive vertices, without a repeated closing endpoint. The
    /// explicit shape contract supplies the final closing edge.
    ClosedPolygon(Vec<GridPoint>),
    Open(Vec<GridPoint>),
    Curve,
}
#[derive(Clone, Debug)]
pub struct Contour {
    pub source_id: u64,
    pub contour_index: u32,
    /// Opaque digest of complete settings; never inferred from route position.
    pub settings_fingerprint: [u8; 32],
    pub operation: Operation,
    pub passes: u32,
    pub geometry: Geometry,
}
#[derive(Clone, Debug)]
pub struct PlanInput {
    /// Opaque caller binding (e.g. document/revision/placement). Hashing it does
    /// not validate its truth or confer device authority.
    pub source_fingerprint: [u8; 32],
    pub start: GridPoint,
    pub contours: Vec<Contour>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    Empty,
    ResourceLimit,
    CoordinateRange,
    DuplicateSourceContour,
    InconsistentSourceSettings,
    InvalidPasses,
    UnsupportedOperation,
    OpenContour,
    CurvedContour,
    DegenerateContour,
    SelfIntersection,
    BoundaryIntersection,
    DependencyCycle,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Visit {
    input_index: usize,
    entry_index: usize,
    source_id: u64,
    contour_index: u32,
    settings_fingerprint: [u8; 32],
    operation: Operation,
    passes: u32,
    /// Closed, forward traversal; the first vertex is repeated exactly once.
    points: Vec<GridPoint>,
}
impl Visit {
    pub fn input_index(&self) -> usize {
        self.input_index
    }
    pub fn entry_index(&self) -> usize {
        self.entry_index
    }
    pub fn source_id(&self) -> u64 {
        self.source_id
    }
    pub fn contour_index(&self) -> u32 {
        self.contour_index
    }
    pub fn settings_fingerprint(&self) -> &[u8; 32] {
        &self.settings_fingerprint
    }
    pub fn operation(&self) -> Operation {
        self.operation
    }
    /// All passes must finish contiguously in this same forward direction before
    /// moving to the next visit; the pure plan does not execute them.
    pub fn passes(&self) -> u32 {
        self.passes
    }
    pub fn points(&self) -> &[GridPoint] {
        &self.points
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    input_fingerprint: [u8; 32],
    visits: Vec<Visit>,
    /// (inner input index, enclosing input index), including transitive nesting.
    dependencies: Vec<(usize, usize)>,
    end: GridPoint,
    #[cfg(test)]
    dependency_edge_visits: usize,
}
impl Plan {
    pub fn input_fingerprint(&self) -> &[u8; 32] {
        &self.input_fingerprint
    }
    pub fn visits(&self) -> &[Visit] {
        &self.visits
    }
    pub fn dependencies(&self) -> &[(usize, usize)] {
        &self.dependencies
    }
    pub fn end(&self) -> GridPoint {
        self.end
    }
}

fn validate_point(p: GridPoint) -> Result<(), Refusal> {
    if !(-MAX_COORDINATE_UM..=MAX_COORDINATE_UM).contains(&p.x_um)
        || !(-MAX_COORDINATE_UM..=MAX_COORDINATE_UM).contains(&p.y_um)
    {
        Err(Refusal::CoordinateRange)
    } else {
        Ok(())
    }
}
fn orient(a: GridPoint, b: GridPoint, c: GridPoint) -> i128 {
    let (dx, dy) = (
        i128::from(b.x_um) - i128::from(a.x_um),
        i128::from(b.y_um) - i128::from(a.y_um),
    );
    dx * (i128::from(c.y_um) - i128::from(a.y_um)) - dy * (i128::from(c.x_um) - i128::from(a.x_um))
}
fn squared(a: GridPoint, b: GridPoint) -> i128 {
    let dx = i128::from(a.x_um) - i128::from(b.x_um);
    let dy = i128::from(a.y_um) - i128::from(b.y_um);
    dx * dx + dy * dy
}
fn on_segment(a: GridPoint, b: GridPoint, p: GridPoint) -> bool {
    orient(a, b, p) == 0
        && (a.x_um.min(b.x_um)..=a.x_um.max(b.x_um)).contains(&p.x_um)
        && (a.y_um.min(b.y_um)..=a.y_um.max(b.y_um)).contains(&p.y_um)
}
fn intersects(a: GridPoint, b: GridPoint, c: GridPoint, d: GridPoint) -> bool {
    let (ab_c, ab_d, cd_a, cd_b) = (
        orient(a, b, c),
        orient(a, b, d),
        orient(c, d, a),
        orient(c, d, b),
    );
    (ab_c.signum() * ab_d.signum() < 0 && cd_a.signum() * cd_b.signum() < 0)
        || on_segment(a, b, c)
        || on_segment(a, b, d)
        || on_segment(c, d, a)
        || on_segment(c, d, b)
}
fn spend(remaining: &mut usize) -> Result<(), Refusal> {
    *remaining = remaining.checked_sub(1).ok_or(Refusal::ResourceLimit)?;
    Ok(())
}
fn validate_polygon(points: &[GridPoint], remaining: &mut usize) -> Result<(), Refusal> {
    if points.len() < 3 {
        return Err(Refusal::DegenerateContour);
    }
    for &p in points {
        validate_point(p)?;
    }
    let n = points.len();
    let mut area = 0i128;
    for i in 0..n {
        let (a, b, c) = (points[i], points[(i + 1) % n], points[(i + 2) % n]);
        if a == b {
            return Err(Refusal::DegenerateContour);
        }
        area += i128::from(a.x_um) * i128::from(b.y_um) - i128::from(a.y_um) * i128::from(b.x_um);
        // Adjacent edges may share their endpoint, but must not backtrack.
        let forward_dot = (i128::from(b.x_um) - i128::from(a.x_um))
            * (i128::from(c.x_um) - i128::from(b.x_um))
            + (i128::from(b.y_um) - i128::from(a.y_um)) * (i128::from(c.y_um) - i128::from(b.y_um));
        if orient(a, b, c) == 0 && forward_dot < 0 {
            return Err(Refusal::SelfIntersection);
        }
        for j in i + 1..n {
            if j == i + 1 || (i == 0 && j == n - 1) {
                continue;
            }
            spend(remaining)?;
            if intersects(a, b, points[j], points[(j + 1) % n]) {
                return Err(Refusal::SelfIntersection);
            }
        }
    }
    if area == 0 {
        return Err(Refusal::DegenerateContour);
    }
    Ok(())
}
// Used only after proving simple polygons and excluding every boundary contact.
fn contains(points: &[GridPoint], p: GridPoint) -> bool {
    let mut winding = 0;
    for i in 0..points.len() {
        let (a, b) = (points[i], points[(i + 1) % points.len()]);
        if a.y_um <= p.y_um && b.y_um > p.y_um && orient(a, b, p) > 0 {
            winding += 1;
        }
        if a.y_um > p.y_um && b.y_um <= p.y_um && orient(a, b, p) < 0 {
            winding -= 1;
        }
    }
    winding != 0
}
fn fingerprint(input: &PlanInput, polygons: &[&[GridPoint]]) -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update(PLANNER_REVISION.as_bytes());
    hash.update(input.source_fingerprint);
    hash.update(input.start.x_um.to_le_bytes());
    hash.update(input.start.y_um.to_le_bytes());
    hash.update((input.contours.len() as u64).to_le_bytes());
    for (contour, points) in input.contours.iter().zip(polygons) {
        hash.update(contour.source_id.to_le_bytes());
        hash.update(contour.contour_index.to_le_bytes());
        hash.update(contour.settings_fingerprint);
        hash.update([if contour.operation == Operation::Score {
            0
        } else {
            1
        }]);
        hash.update(contour.passes.to_le_bytes());
        hash.update((points.len() as u64).to_le_bytes());
        for p in *points {
            hash.update(p.x_um.to_le_bytes());
            hash.update(p.y_um.to_le_bytes());
        }
    }
    hash.finalize().into()
}

/// Complete plan or typed refusal, with no partial result or input mutation.
/// The coordinate/point caps bound every i128 arithmetic operation, including
/// shoelace sums. Segment comparison work has a separate hard cap.
pub fn plan(input: &PlanInput) -> Result<Plan, Refusal> {
    if input.contours.is_empty() {
        return Err(Refusal::Empty);
    }
    if input.contours.len() > MAX_CONTOURS {
        return Err(Refusal::ResourceLimit);
    }
    validate_point(input.start)?;
    let mut polygons = Vec::with_capacity(input.contours.len());
    let mut sources = HashSet::new();
    let mut total = 0usize;
    let mut remaining = MAX_SEGMENT_CHECKS;
    for (index, contour) in input.contours.iter().enumerate() {
        if !sources.insert((contour.source_id, contour.contour_index)) {
            return Err(Refusal::DuplicateSourceContour);
        }
        if input.contours[..index].iter().any(|previous| {
            previous.source_id == contour.source_id
                && (previous.settings_fingerprint != contour.settings_fingerprint
                    || previous.operation != contour.operation
                    || previous.passes != contour.passes)
        }) {
            return Err(Refusal::InconsistentSourceSettings);
        }
        if contour.passes == 0 || contour.passes > MAX_PASSES {
            return Err(Refusal::InvalidPasses);
        }
        if !matches!(contour.operation, Operation::Score | Operation::Cut) {
            return Err(Refusal::UnsupportedOperation);
        }
        let points = match &contour.geometry {
            Geometry::ClosedPolygon(points) => points.as_slice(),
            Geometry::Open(_) => return Err(Refusal::OpenContour),
            Geometry::Curve => return Err(Refusal::CurvedContour),
        };
        total = total
            .checked_add(points.len())
            .ok_or(Refusal::ResourceLimit)?;
        if total > MAX_VERTICES {
            return Err(Refusal::ResourceLimit);
        }
        validate_polygon(points, &mut remaining)?;
        polygons.push(points);
    }
    let mut dependencies = Vec::new();
    for i in 0..polygons.len() {
        for j in i + 1..polygons.len() {
            let (a, b) = (polygons[i], polygons[j]);
            for ai in 0..a.len() {
                for bi in 0..b.len() {
                    spend(&mut remaining)?;
                    if intersects(a[ai], a[(ai + 1) % a.len()], b[bi], b[(bi + 1) % b.len()]) {
                        return Err(Refusal::BoundaryIntersection);
                    }
                }
            }
            if input.contours[i].operation == Operation::Cut
                && input.contours[j].operation == Operation::Cut
            {
                if contains(a, b[0]) {
                    dependencies.push((j, i));
                } else if contains(b, a[0]) {
                    dependencies.push((i, j));
                }
            }
        }
    }
    // Build eligibility once. Each dependency is released exactly once, not
    // repeatedly scanned for every candidate at every routing step.
    let mut prerequisites = vec![0usize; polygons.len()];
    let mut dependents = vec![Vec::new(); polygons.len()];
    for &(inner, outer) in &dependencies {
        prerequisites[outer] += 1;
        dependents[inner].push(outer);
    }
    #[cfg(test)]
    let mut dependency_edge_visits = 0;
    let mut done = vec![false; polygons.len()];
    let mut visits = Vec::with_capacity(polygons.len());
    let mut current = input.start;
    for _ in 0..polygons.len() {
        let scores_remain = input
            .contours
            .iter()
            .enumerate()
            .any(|(i, c)| !done[i] && c.operation == Operation::Score);
        let mut best = None;
        for (i, points) in polygons.iter().enumerate() {
            if done[i]
                || (scores_remain && input.contours[i].operation != Operation::Score)
                || prerequisites[i] != 0
            {
                continue;
            }
            for (entry, &point) in points.iter().enumerate() {
                let candidate = (squared(current, point), i, entry);
                if best.is_none_or(|previous| candidate < previous) {
                    best = Some(candidate);
                }
            }
        }
        let (_, i, entry) = best.ok_or(Refusal::DependencyCycle)?;
        let source = &input.contours[i];
        let points: Vec<_> = (0..=polygons[i].len())
            .map(|step| polygons[i][(entry + step) % polygons[i].len()])
            .collect();
        current = points[0];
        visits.push(Visit {
            input_index: i,
            entry_index: entry,
            source_id: source.source_id,
            contour_index: source.contour_index,
            settings_fingerprint: source.settings_fingerprint,
            operation: source.operation,
            passes: source.passes,
            points,
        });
        done[i] = true;
        for &outer in &dependents[i] {
            prerequisites[outer] -= 1;
            #[cfg(test)]
            {
                dependency_edge_visits += 1;
            }
        }
    }
    Ok(Plan {
        input_fingerprint: fingerprint(input, &polygons),
        visits,
        dependencies,
        end: current,
        #[cfg(test)]
        dependency_edge_visits,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn p(x: i64, y: i64) -> GridPoint {
        GridPoint { x_um: x, y_um: y }
    }
    fn polygon(id: u64, points: &[(i64, i64)]) -> Contour {
        Contour {
            source_id: id,
            contour_index: 0,
            settings_fingerprint: [id as u8; 32],
            operation: Operation::Cut,
            passes: 1,
            geometry: Geometry::ClosedPolygon(points.iter().map(|&(x, y)| p(x, y)).collect()),
        }
    }
    fn rect(id: u64, x: i64, y: i64, w: i64, h: i64) -> Contour {
        polygon(id, &[(x, y), (x + w, y), (x + w, y + h), (x, y + h)])
    }
    fn input(start: GridPoint, contours: Vec<Contour>) -> PlanInput {
        PlanInput {
            source_fingerprint: [7; 32],
            start,
            contours,
        }
    }
    fn ids(plan: &Plan) -> Vec<u64> {
        plan.visits().iter().map(Visit::source_id).collect()
    }
    #[test]
    fn four_pieces_finish_lower_cluster_before_top_and_inner_before_outer() {
        // Independent literal synthetic layout in micrometres, no owner fixture.
        let source = input(
            p(15_000, 15_000),
            vec![
                rect(1, 10_000, 237_000, 126_000, 30_000),
                rect(2, 10_000, 10_000, 70_000, 35_000),
                rect(3, 20_000, 20_000, 10_000, 10_000),
                rect(4, 90_000, 10_000, 30_000, 35_000),
            ],
        );
        let result = plan(&source).unwrap();
        assert_eq!(ids(&result), [3, 2, 4, 1]);
        assert_eq!(result.dependencies(), &[(2, 1)]);
        assert_eq!(
            result
                .visits()
                .iter()
                .map(Visit::entry_index)
                .collect::<Vec<_>>(),
            [0, 0, 0, 1]
        );
        assert_eq!(result.end(), p(136_000, 237_000));
    }
    #[test]
    fn nested_contours_keep_all_passes_with_each_visit() {
        let mut source = input(
            p(0, 0),
            vec![
                rect(1, 0, 0, 100, 100),
                rect(2, 10, 10, 80, 80),
                rect(3, 20, 20, 60, 60),
            ],
        );
        source.contours[0].passes = 3;
        source.contours[1].passes = 2;
        source.contours[2].passes = 4;
        let result = plan(&source).unwrap();
        assert_eq!(ids(&result), [3, 2, 1]);
        assert_eq!(result.dependencies(), &[(1, 0), (2, 0), (2, 1)]);
        assert_eq!(
            result
                .visits()
                .iter()
                .map(Visit::passes)
                .collect::<Vec<_>>(),
            [4, 2, 3]
        );
        for visit in result.visits() {
            assert_eq!(visit.points().len(), 5);
            assert_eq!(visit.points().first(), visit.points().last());
            assert_eq!(visit.settings_fingerprint(), &[visit.source_id() as u8; 32]);
        }
    }
    #[test]
    fn concave_bounding_box_is_not_containment() {
        let source = input(
            p(5, 4),
            vec![
                polygon(
                    1,
                    &[
                        (0, 0),
                        (10, 0),
                        (10, 2),
                        (2, 2),
                        (2, 8),
                        (10, 8),
                        (10, 10),
                        (0, 10),
                    ],
                ),
                rect(2, 5, 4, 1, 1),
            ],
        );
        let result = plan(&source).unwrap();
        assert!(result.dependencies().is_empty());
        assert_eq!(ids(&result), [2, 1]);
    }
    #[test]
    fn score_precedes_cut_and_endpoint_carries_across_phase() {
        let mut score = rect(3, 100, 100, 5, 5);
        score.operation = Operation::Score;
        let result = plan(&input(
            p(0, 0),
            vec![rect(1, 0, 0, 5, 5), rect(2, 110, 100, 5, 5), score],
        ))
        .unwrap();
        assert_eq!(ids(&result), [3, 2, 1]);
        assert_eq!(result.visits()[0].operation(), Operation::Score);
    }
    #[test]
    fn equal_cost_uses_encounter_then_vertex_and_rotation_preserves_winding() {
        let source = input(
            p(0, 0),
            vec![
                polygon(9, &[(-2, 1), (-2, -1), (-4, -1), (-4, 1)]),
                rect(1, 2, -1, 2, 2),
            ],
        );
        let result = plan(&source).unwrap();
        assert_eq!(ids(&result), [9, 1]);
        assert_eq!(result.visits()[0].entry_index(), 0);
        let rotated = plan(&input(p(10, 10), vec![rect(1, 0, 0, 10, 10)])).unwrap();
        assert_eq!(
            rotated.visits()[0].points(),
            &[p(10, 10), p(0, 10), p(0, 0), p(10, 0), p(10, 10)]
        );
    }
    #[test]
    fn boundary_touch_cross_overlap_and_self_cross_refuse_without_mutation() {
        for other in [
            rect(2, 10, 0, 5, 5),
            rect(2, 5, 5, 10, 10),
            rect(2, 0, 0, 10, 10),
            rect(2, 10, 10, 5, 5),
        ] {
            let source = input(p(0, 0), vec![rect(1, 0, 0, 10, 10), other]);
            assert_eq!(plan(&source), Err(Refusal::BoundaryIntersection));
            assert_eq!(source.contours.len(), 2);
        }
        let bow = polygon(1, &[(0, 0), (10, 10), (0, 10), (10, 0)]);
        assert_eq!(
            plan(&input(p(0, 0), vec![bow])),
            Err(Refusal::SelfIntersection)
        );
        let backtrack = polygon(1, &[(0, 0), (10, 0), (-10, 0), (-10, 10)]);
        assert_eq!(
            plan(&input(p(0, 0), vec![backtrack])),
            Err(Refusal::SelfIntersection)
        );
    }
    #[test]
    fn grid_collapse_and_unsupported_inputs_have_explicit_refusals() {
        // These are already-emitted-grid failures, not a source rounding proof.
        let collapsed = polygon(1, &[(0, 0), (0, 0), (1, 1)]);
        assert_eq!(
            plan(&input(p(0, 0), vec![collapsed])),
            Err(Refusal::DegenerateContour)
        );
        let mut c = rect(1, 0, 0, 10, 10);
        c.geometry = Geometry::Open(vec![p(0, 0), p(1, 1)]);
        assert_eq!(
            plan(&input(p(0, 0), vec![c.clone()])),
            Err(Refusal::OpenContour)
        );
        c.geometry = Geometry::Curve;
        assert_eq!(plan(&input(p(0, 0), vec![c])), Err(Refusal::CurvedContour));
        for operation in [Operation::Fill, Operation::Raster] {
            let mut c = rect(1, 0, 0, 10, 10);
            c.operation = operation;
            assert_eq!(
                plan(&input(p(0, 0), vec![c])),
                Err(Refusal::UnsupportedOperation)
            );
        }
    }
    #[test]
    fn identity_passes_and_resource_limits_are_checked() {
        let c = rect(1, 0, 0, 10, 10);
        assert_eq!(plan(&input(p(0, 0), vec![])), Err(Refusal::Empty));
        assert_eq!(
            plan(&input(p(0, 0), vec![c.clone(); MAX_CONTOURS + 1])),
            Err(Refusal::ResourceLimit)
        );
        assert_eq!(
            plan(&input(p(0, 0), vec![c.clone(), c.clone()])),
            Err(Refusal::DuplicateSourceContour)
        );
        let mut second = rect(1, 20, 0, 10, 10);
        second.contour_index = 1;
        second.settings_fingerprint = [9; 32];
        assert_eq!(
            plan(&input(p(0, 0), vec![c.clone(), second])),
            Err(Refusal::InconsistentSourceSettings)
        );
        for passes in [0, MAX_PASSES + 1] {
            let mut bad = c.clone();
            bad.passes = passes;
            assert_eq!(
                plan(&input(p(0, 0), vec![bad])),
                Err(Refusal::InvalidPasses)
            );
        }
        assert_eq!(
            plan(&input(p(MAX_COORDINATE_UM + 1, 0), vec![c.clone()])),
            Err(Refusal::CoordinateRange)
        );
        let mut huge = c;
        huge.geometry = Geometry::ClosedPolygon(vec![p(0, 0); MAX_VERTICES + 1]);
        assert_eq!(
            plan(&input(p(0, 0), vec![huge])),
            Err(Refusal::ResourceLimit)
        );
    }
    #[test]
    fn exact_one_micrometre_clearance_and_coordinate_extremes_remain_valid() {
        let source = input(
            p(-MAX_COORDINATE_UM, -MAX_COORDINATE_UM),
            vec![
                rect(1, -MAX_COORDINATE_UM, -MAX_COORDINATE_UM, 10, 10),
                rect(2, -MAX_COORDINATE_UM + 11, -MAX_COORDINATE_UM, 10, 10),
                rect(3, MAX_COORDINATE_UM - 10, MAX_COORDINATE_UM - 10, 10, 10),
            ],
        );
        assert_eq!(ids(&plan(&source).unwrap()), [1, 2, 3]);
    }

    #[test]
    fn segment_work_budget_refuses_a_large_simple_perimeter() {
        // Four straight sides with redundant forward collinear vertices. This
        // is simple and within the point cap, but exceeds the pair-work cap.
        let mut points = Vec::new();
        for n in 0..1024 {
            points.push(p(n, 0));
        }
        for n in 0..1024 {
            points.push(p(1024, n));
        }
        for n in 0..1024 {
            points.push(p(1024 - n, 1024));
        }
        for n in 0..1024 {
            points.push(p(0, 1024 - n));
        }
        let mut contour = rect(1, 0, 0, 1, 1);
        contour.geometry = Geometry::ClosedPolygon(points);
        assert_eq!(
            plan(&input(p(0, 0), vec![contour])),
            Err(Refusal::ResourceLimit)
        );
    }

    #[test]
    fn maximum_nested_set_releases_each_dependency_once() {
        let contours = (0..MAX_CONTOURS)
            .map(|k| {
                rect(
                    k as u64 + 1,
                    k as i64,
                    k as i64,
                    1000 - 2 * k as i64,
                    1000 - 2 * k as i64,
                )
            })
            .collect();
        let result = plan(&input(p(0, 0), contours)).unwrap();
        assert_eq!(
            ids(&result),
            (1..=MAX_CONTOURS as u64).rev().collect::<Vec<_>>()
        );
        assert_eq!(
            result.dependencies().len(),
            MAX_CONTOURS * (MAX_CONTOURS - 1) / 2
        );
        assert_eq!(result.dependency_edge_visits, result.dependencies().len());
    }

    #[test]
    fn binding_covers_start_source_settings_passes_operation_geometry_and_encounter() {
        let original = input(
            p(0, 0),
            vec![rect(1, 10, 10, 10, 10), rect(2, 40, 10, 10, 10)],
        );
        let expected = plan(&original).unwrap();
        assert_eq!(plan(&original).unwrap(), expected);
        let mut variants = Vec::new();
        let mut v = original.clone();
        v.start = p(1, 0);
        variants.push(v);
        let mut v = original.clone();
        v.source_fingerprint[0] ^= 1;
        variants.push(v);
        let mut v = original.clone();
        v.contours[0].settings_fingerprint[0] ^= 1;
        variants.push(v);
        let mut v = original.clone();
        v.contours[0].passes = 2;
        variants.push(v);
        let mut v = original.clone();
        v.contours[0].operation = Operation::Score;
        variants.push(v);
        let mut v = original.clone();
        v.contours[0] = rect(1, 11, 10, 10, 10);
        variants.push(v);
        let mut v = original.clone();
        v.contours.swap(0, 1);
        variants.push(v);
        let mut v = original.clone();
        v.contours[0].contour_index = 1;
        variants.push(v);
        for variant in variants {
            assert_ne!(
                plan(&variant).unwrap().input_fingerprint(),
                expected.input_fingerprint()
            );
        }
    }
}
