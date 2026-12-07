//! Property tests for geometry, alignment, units, path ordering and save/load.
//!
//! Case counts stay modest so the suite is quick; set PROPTEST_CASES for a
//! deeper local run.
use lasercraft::{
    Controller,
    alignment::{AlignTo, AlignmentMode, DistributeAxis, DistributeSpacing},
    app_preferences::DisplayUnits,
    automatic_vector_ordering as auto,
    composition::{SelectionTarget as T, TargetBounds},
    controller::SelectionChange,
    curves::CurveTransform,
    flip::FlipAxis,
    model::{Document, Point, Shape},
    svg_import::{self, SvgGeometry, SvgUnitProfile},
    vector_ordering::{self, PlanningContour, PlanningMode, PlanningPoint},
};
use proptest::prelude::*;
use std::collections::HashMap;

fn config() -> ProptestConfig {
    ProptestConfig {
        cases: std::env::var("PROPTEST_CASES")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(64),
        // Shrunk failures are printed; integration tests have no source
        // directory proptest can find for regression files.
        failure_persistence: None,
        ..ProptestConfig::default()
    }
}

fn close(a: f64, b: f64, tolerance: f64) -> bool {
    (a - b).abs() <= tolerance
}

fn bounds_close(a: TargetBounds, b: TargetBounds, tolerance: f64) -> bool {
    close(a.x, b.x, tolerance)
        && close(a.y, b.y, tolerance)
        && close(a.width, b.width, tolerance)
        && close(a.height, b.height, tolerance)
}

// ---------------------------------------------------------------------------
// Documents built through the controller

#[derive(Clone, Copy, Debug)]
enum Kind {
    Rectangle,
    Ellipse,
    Line,
    Polygon,
    Star,
    Path,
}

#[derive(Clone, Copy, Debug)]
struct Spec {
    kind: Kind,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

fn kind() -> impl Strategy<Value = Kind> {
    prop_oneof![
        Just(Kind::Rectangle),
        Just(Kind::Ellipse),
        Just(Kind::Line),
        Just(Kind::Polygon),
        Just(Kind::Star),
        Just(Kind::Path),
    ]
}

/// Shapes stay in the middle of the 300 mm page so any rotation or flip about
/// the selection centre keeps them on the page.
fn spec(kind: impl Strategy<Value = Kind>) -> impl Strategy<Value = Spec> {
    (
        kind,
        110.0..170.0f64,
        110.0..170.0f64,
        1.0..20.0f64,
        1.0..20.0f64,
    )
        .prop_map(|(kind, x, y, width, height)| Spec {
            kind,
            x,
            y,
            width,
            height,
        })
}

fn add(c: &mut Controller, s: Spec) -> u64 {
    let epoch = c.vector_state().selection_epoch;
    let id = match s.kind {
        Kind::Rectangle => c
            .create_rectangle(s.x, s.y, s.width, s.height, Default::default(), epoch)
            .unwrap(),
        Kind::Ellipse => c.add_ellipse(s.x, s.y, s.width, s.height).unwrap(),
        Kind::Line => c
            .create_line(
                Point { x: s.x, y: s.y },
                Point {
                    x: s.width,
                    y: s.height,
                },
                epoch,
            )
            .unwrap(),
        Kind::Polygon => c
            .create_polygon(s.x, s.y, s.width, s.height, epoch)
            .unwrap(),
        Kind::Star => c.create_star(s.x, s.y, s.width, s.height, epoch).unwrap(),
        Kind::Path => c
            .add_path(vec![
                Point { x: s.x, y: s.y },
                Point {
                    x: s.x + s.width,
                    y: s.y,
                },
                Point {
                    x: s.x + s.width / 2.0,
                    y: s.y + s.height,
                },
                Point { x: s.x, y: s.y },
            ])
            .unwrap(),
    };
    c.select_targets(Vec::new(), SelectionChange::Replace)
        .unwrap();
    id
}

fn build(specs: &[Spec]) -> (Controller, Vec<T>) {
    let mut c = Controller::new();
    let targets = specs
        .iter()
        .map(|s| T::Shape {
            id: add(&mut c, *s),
        })
        .collect();
    (c, targets)
}

/// World points that pin a shape's placement and orientation.
fn world_points(shape: &Shape) -> Vec<Point> {
    let points = match shape {
        Shape::Rectangle { .. } => shape.world_rectangle_corners().map(|p| p.to_vec()),
        Shape::Line { .. } => shape.world_line_endpoints().map(|p| p.to_vec()),
        Shape::Path { .. } => shape.world_path_points(),
        _ => {
            // Retained primitives keep a local frame: map three local points.
            let t = shape.transform();
            [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0)]
                .into_iter()
                .map(|(x, y)| t.apply(Point { x, y }).map_err(|e| e.to_string().into()))
                .collect()
        }
    };
    points.unwrap()
}

fn same_geometry(a: &Document, b: &Document, tolerance: f64) -> Result<(), TestCaseError> {
    prop_assert_eq!(a.shapes.len(), b.shapes.len());
    for (left, right) in a.shapes.iter().zip(&b.shapes) {
        prop_assert_eq!(left.id(), right.id());
        prop_assert_eq!(std::mem::discriminant(left), std::mem::discriminant(right));
        let (l, r) = (world_points(left), world_points(right));
        prop_assert_eq!(l.len(), r.len());
        for (p, q) in l.iter().zip(&r) {
            prop_assert!(
                close(p.x, q.x, tolerance) && close(p.y, q.y, tolerance),
                "shape {} moved: {:?} vs {:?}",
                left.id(),
                p,
                q
            );
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Transforms

fn affine() -> impl Strategy<Value = kurbo::Affine> {
    (
        -180.0..180.0f64,
        0.1..10.0f64,
        0.1..10.0f64,
        -500.0..500.0f64,
        -500.0..500.0f64,
    )
        .prop_map(|(degrees, sx, sy, tx, ty)| {
            kurbo::Affine::translate((tx, ty))
                * kurbo::Affine::rotate(degrees.to_radians())
                * kurbo::Affine::scale_non_uniform(sx, sy)
        })
}

fn point() -> impl Strategy<Value = Point> {
    (-500.0..500.0f64, -500.0..500.0f64).prop_map(|(x, y)| Point { x, y })
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn transforms_compose_and_invert(a in affine(), b in affine(), p in point()) {
        let (ta, tb) = (
            CurveTransform::from_affine(a).unwrap(),
            CurveTransform::from_affine(b).unwrap(),
        );
        let composed = CurveTransform::from_affine(a * b).unwrap().apply(p).unwrap();
        let stepwise = ta.apply(tb.apply(p).unwrap()).unwrap();
        prop_assert!(close(composed.x, stepwise.x, 1e-6) && close(composed.y, stepwise.y, 1e-6));
        let back = CurveTransform::from_affine(a.inverse())
            .unwrap()
            .apply(ta.apply(p).unwrap())
            .unwrap();
        prop_assert!(close(back.x, p.x, 1e-6) && close(back.y, p.y, 1e-6));
        let identity = CurveTransform::default().apply(p).unwrap();
        prop_assert_eq!(identity, p);
    }

    #[test]
    fn translating_moves_bounds_and_translating_back_restores(
        specs in prop::collection::vec(spec(kind()), 1..5),
        dx in -60.0..60.0f64,
        dy in -60.0..60.0f64,
    ) {
        let (mut c, targets) = build(&specs);
        let before = c.document().clone();
        let start = c.targets_bounds(&targets).unwrap();
        c.translate_targets(&targets, dx, dy).unwrap();
        let moved = c.targets_bounds(&targets).unwrap();
        let expected = TargetBounds { x: start.x + dx, y: start.y + dy, ..start };
        prop_assert!(bounds_close(moved, expected, 1e-9), "{:?} != {:?}", moved, expected);
        c.translate_targets(&targets, -dx, -dy).unwrap();
        same_geometry(&before, c.document(), 1e-9)?;
    }

    #[test]
    fn rotating_a_shape_and_back_restores_it(
        s in spec(kind()),
        degrees in -720.0..720.0f64,
    ) {
        let (mut c, targets) = build(&[s]);
        let before = c.document().clone();
        let start = c.targets_bounds(&targets).unwrap();
        c.rotate_targets(&targets, degrees).unwrap();
        c.rotate_targets(&targets, -degrees).unwrap();
        // A single shape's rotation centre moves with its bounds, so only a
        // centrally symmetric shape returns exactly to its own centre.
        if matches!(s.kind, Kind::Rectangle | Kind::Ellipse | Kind::Line) {
            same_geometry(&before, c.document(), 1e-6)?;
        } else {
            let end = c.targets_bounds(&targets).unwrap();
            prop_assert!(close(end.width, start.width, 1e-6) && close(end.height, start.height, 1e-6));
        }
    }

    #[test]
    fn four_quarter_turns_restore_any_selection(
        specs in prop::collection::vec(spec(kind()), 1..5),
    ) {
        let (mut c, targets) = build(&specs);
        let before = c.document().clone();
        let start = c.targets_bounds(&targets).unwrap();
        c.rotate_targets(&targets, 90.0).unwrap();
        let quarter = c.targets_bounds(&targets).unwrap();
        // A quarter turn about the bounds centre swaps width and height.
        prop_assert!(close(quarter.width, start.height, 1e-6));
        prop_assert!(close(quarter.height, start.width, 1e-6));
        for _ in 0..3 {
            c.rotate_targets(&targets, 90.0).unwrap();
        }
        same_geometry(&before, c.document(), 1e-6)?;
    }

    #[test]
    fn scaling_to_bounds_and_back_restores(
        specs in prop::collection::vec(spec(kind()), 1..5),
        sx in 0.25..2.0f64,
        sy in 0.25..2.0f64,
    ) {
        let (mut c, targets) = build(&specs);
        let before = c.document().clone();
        let start = c.targets_bounds(&targets).unwrap();
        prop_assume!(start.width > 0.0 && start.height > 0.0);
        let wanted = TargetBounds {
            x: 50.0,
            y: 60.0,
            width: (start.width * sx).min(200.0),
            height: (start.height * sy).min(200.0),
        };
        c.set_targets_bounds(&targets, wanted).unwrap();
        prop_assert!(bounds_close(c.targets_bounds(&targets).unwrap(), wanted, 1e-6));
        c.set_targets_bounds(&targets, start).unwrap();
        prop_assert!(bounds_close(c.targets_bounds(&targets).unwrap(), start, 1e-6));
        same_geometry(&before, c.document(), 1e-6)?;
    }

    #[test]
    fn flipping_twice_is_identity(
        specs in prop::collection::vec(spec(kind()), 1..5),
        rotate in prop::option::of(-180.0..180.0f64),
        vertical in any::<bool>(),
    ) {
        let (mut c, targets) = build(&specs);
        if let Some(degrees) = rotate {
            c.rotate_targets(&targets, degrees).unwrap();
        }
        let before = c.document().clone();
        let frame = |c: &Controller| {
            lasercraft::flip_bounds::selection_bounds(c.document(), &targets).unwrap()
        };
        let start = frame(&c);
        let axis = if vertical { FlipAxis::Vertical } else { FlipAxis::Horizontal };
        prop_assert!(c.flip_targets(&targets, axis).unwrap());
        // One flip mirrors about the centre of the frame it reports, so that
        // frame stays where it was.
        prop_assert!(bounds_close(frame(&c), start, 1e-6));
        prop_assert!(c.flip_targets(&targets, axis).unwrap());
        same_geometry(&before, c.document(), 1e-6)?;
        for (a, b) in before.shapes.iter().zip(&c.document().shapes) {
            if let (
                Shape::Rectangle { reflection: a, .. },
                Shape::Rectangle { reflection: b, .. },
            ) = (a, b)
            {
                prop_assert_eq!(a, b);
            }
        }
    }

    #[test]
    fn reflecting_twice_about_a_fixed_pivot_is_identity(
        specs in prop::collection::vec(spec(kind()), 1..5),
        px in 140.0..160.0f64,
        py in 140.0..160.0f64,
        vertical in any::<bool>(),
    ) {
        let (c, targets) = build(&specs);
        let pivot = Point { x: px, y: py };
        let axis = if vertical { FlipAxis::Vertical } else { FlipAxis::Horizontal };
        let once = lasercraft::flip::reflected_document(c.document(), &targets, pivot, axis).unwrap();
        let twice = lasercraft::flip::reflected_document(&once, &targets, pivot, axis).unwrap();
        same_geometry(c.document(), &twice, 1e-9)?;
    }
}

// ---------------------------------------------------------------------------
// Align and distribute

fn mode() -> impl Strategy<Value = AlignmentMode> {
    prop_oneof![
        Just(AlignmentMode::Left),
        Just(AlignmentMode::Right),
        Just(AlignmentMode::Top),
        Just(AlignmentMode::Bottom),
        Just(AlignmentMode::HorizontalCenter),
        Just(AlignmentMode::VerticalCenter),
        Just(AlignmentMode::Center),
    ]
}

/// Aligned X and Y (edge or centre) of a mode; None for an axis it leaves alone.
fn aligned(mode: AlignmentMode, b: TargetBounds) -> (Option<f64>, Option<f64>) {
    let (cx, cy) = (b.x + b.width / 2.0, b.y + b.height / 2.0);
    match mode {
        AlignmentMode::Left => (Some(b.x), None),
        AlignmentMode::Right => (Some(b.x + b.width), None),
        AlignmentMode::HorizontalCenter => (Some(cx), None),
        AlignmentMode::Top => (None, Some(b.y)),
        AlignmentMode::Bottom => (None, Some(b.y + b.height)),
        AlignmentMode::VerticalCenter => (None, Some(cy)),
        AlignmentMode::Center => (Some(cx), Some(cy)),
    }
}

fn on_anchor(
    mode: AlignmentMode,
    b: TargetBounds,
    old: TargetBounds,
    anchor: TargetBounds,
) -> Result<(), TestCaseError> {
    let (got, want) = (aligned(mode, b), aligned(mode, anchor));
    for (got, want, now, before) in [(got.0, want.0, b.x, old.x), (got.1, want.1, b.y, old.y)] {
        match (got, want) {
            (Some(got), Some(want)) => {
                prop_assert!(close(got, want, 1e-8), "{:?}: {} != {}", mode, got, want)
            }
            // The axis the mode does not align stays put.
            _ => prop_assert!(close(now, before, 1e-9)),
        }
    }
    prop_assert!(close(b.width, old.width, 1e-9) && close(b.height, old.height, 1e-9));
    Ok(())
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn every_kind_aligns_to_the_selection_anchor(
        specs in prop::collection::vec(spec(kind()), 2..6),
        grouped in any::<bool>(),
        mode in mode(),
    ) {
        let (mut c, mut targets) = build(&specs);
        if grouped && targets.len() >= 3 {
            // Group the first two so one target is a group that moves as one.
            let group = c.group_targets(&targets[..2]).unwrap();
            targets = std::iter::once(T::Group { id: group.group_id })
                .chain(targets[2..].iter().copied())
                .collect();
        }
        let before: Vec<_> = targets
            .iter()
            .map(|t| c.targets_bounds(&[*t]).unwrap())
            .collect();
        let selection = c.targets_bounds(&targets).unwrap();
        c.align_targets(&targets, AlignTo::Selection, mode).unwrap();
        for (target, old) in targets.iter().zip(&before) {
            on_anchor(mode, c.targets_bounds(&[*target]).unwrap(), *old, selection)?;
        }
        // Aligning to the selection bounds keeps the aligned edge (or centre)
        // of the whole selection where it was.
        let after = c.targets_bounds(&targets).unwrap();
        on_anchor(mode, after, after, selection)?;
        // Repeating the same alignment changes nothing.
        let settled = c.document().clone();
        prop_assert!(!c.align_targets(&targets, AlignTo::Selection, mode).unwrap());
        prop_assert_eq!(&settled, c.document());
    }

    #[test]
    fn alignment_to_a_key_object_or_the_bed(
        specs in prop::collection::vec(spec(kind()), 2..6),
        key in any::<prop::sample::Index>(),
        mode in mode(),
    ) {
        let (mut c, targets) = build(&specs);
        let before: Vec<_> = targets.iter().map(|t| c.targets_bounds(&[*t]).unwrap()).collect();
        let key = targets[key.index(targets.len())];
        let key_bounds = c.targets_bounds(&[key]).unwrap();
        c.align_targets(&targets, AlignTo::Target(key), mode).unwrap();
        prop_assert_eq!(c.targets_bounds(&[key]).unwrap(), key_bounds);
        for (target, old) in targets.iter().zip(&before) {
            on_anchor(mode, c.targets_bounds(&[*target]).unwrap(), *old, key_bounds)?;
        }
        // Centre on the bed: every shape fits, whatever its size.
        let placed: Vec<_> = targets.iter().map(|t| c.targets_bounds(&[*t]).unwrap()).collect();
        let bed = TargetBounds { x: 0.0, y: 0.0, width: 300.0, height: 300.0 };
        // Edges land within the 1e-9 mm settling inset of the bed.
        c.align_targets(&targets, AlignTo::Bed, mode).unwrap();
        for (target, old) in targets.iter().zip(&placed) {
            on_anchor(mode, c.targets_bounds(&[*target]).unwrap(), *old, bed)?;
        }
    }

    #[test]
    fn distribution_spaces_every_kind_evenly_between_the_outer_ones(
        specs in prop::collection::vec(spec(kind()), 3..7),
        vertical in any::<bool>(),
        centers in any::<bool>(),
    ) {
        let (mut c, targets) = build(&specs);
        let span = |b: TargetBounds| if vertical { (b.y, b.height, b.x) } else { (b.x, b.width, b.y) };
        let key = |s: (f64, f64, f64)| if centers { s.0 + s.1 / 2.0 } else { s.0 };
        let before: Vec<_> = targets.iter().map(|t| span(c.targets_bounds(&[*t]).unwrap())).collect();
        c.distribute_targets(
            &targets,
            if vertical { DistributeAxis::Vertical } else { DistributeAxis::Horizontal },
            if centers { DistributeSpacing::Centers } else { DistributeSpacing::Gaps },
        )
        .unwrap();
        let after: Vec<_> = targets.iter().map(|t| span(c.targets_bounds(&[*t]).unwrap())).collect();
        // Sizes and the other axis never change.
        for (a, b) in before.iter().zip(&after) {
            prop_assert!(close(a.1, b.1, 1e-9));
            prop_assert!(close(a.2, b.2, 1e-9));
        }
        // Original order (stable on ties) is kept along the axis; the first
        // object stays put.
        let mut order: Vec<_> = (0..targets.len()).collect();
        order.sort_by(|&i, &j| key(before[i]).total_cmp(&key(before[j])));
        prop_assert!(close(key(after[order[0]]), key(before[order[0]]), 1e-9));
        let steps: Vec<_> = order
            .windows(2)
            .map(|w| {
                if centers {
                    key(after[w[1]]) - key(after[w[0]])
                } else {
                    after[w[1]].0 - (after[w[0]].0 + after[w[0]].1)
                }
            })
            .collect();
        for step in &steps {
            prop_assert!(close(*step, steps[0], 1e-9), "unequal spacing {:?}", steps);
        }
    }
}

/// Found by the selection-anchor property: centring a group a second time
/// used to fail with "not representable" because the selection centre had
/// moved by a rounding error.
#[test]
fn repeating_a_group_alignment_is_a_no_op() {
    let specs = [61.306420438042416, 145.9848617867567, 60.0].map(|y| Spec {
        kind: Kind::Rectangle,
        x: 60.0,
        y,
        width: 1.0,
        height: 1.0,
    });
    let (mut c, targets) = build(&specs);
    let group = c.group_targets(&targets[..2]).unwrap().group_id;
    let targets = [T::Group { id: group }, targets[2]];
    c.align_targets(&targets, AlignTo::Selection, AlignmentMode::VerticalCenter)
        .unwrap();
    let aligned = c.document().clone();
    assert!(
        !c.align_targets(&targets, AlignTo::Selection, AlignmentMode::VerticalCenter)
            .unwrap()
    );
    assert_eq!(c.document(), &aligned);
}

// ---------------------------------------------------------------------------
// Units

fn svg_rectangle_width(width: &str, profile: SvgUnitProfile) -> f64 {
    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{width}" viewBox="0 0 100 100" fill="none" stroke="#000"><rect x="0" y="0" width="100" height="100"/></svg>"##
    );
    match &svg_import::parse_svg_design_with_profile(svg.as_bytes(), profile)
        .unwrap()
        .leaves[0]
    {
        SvgGeometry::Rectangle {
            width_mm,
            height_mm,
            ..
        } => {
            assert_eq!(width_mm, height_mm);
            *width_mm
        }
        other => panic!("expected a rectangle, got {other:?}"),
    }
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn displayed_lengths_parse_back_within_half_a_display_step(mm in -1000.0..1000.0f64) {
        for (units, step) in [(DisplayUnits::Mm, 0.01), (DisplayUnits::In, 0.001 * 25.4)] {
            let shown = units.parse_length(&units.format_length(mm)).unwrap();
            prop_assert!(close(shown, mm, step / 2. + 1e-9));
        }
    }

    #[test]
    fn svg_root_units_agree_on_physical_size(mm in 1.0..300.0f64) {
        let expected = [
            (format!("{mm}mm"), SvgUnitProfile::Studio72),
            (format!("{}cm", mm / 10.0), SvgUnitProfile::Studio72),
            (format!("{}in", mm / 25.4), SvgUnitProfile::Studio72),
            (format!("{}px", mm / 25.4 * 96.0), SvgUnitProfile::Svg96),
            (format!("{}", mm / 25.4 * 96.0), SvgUnitProfile::Svg96),
            (format!("{}px", mm / 25.4 * 72.0), SvgUnitProfile::Studio72),
        ];
        for (width, profile) in expected {
            let got = svg_rectangle_width(&width, profile);
            prop_assert!(close(got, mm, 1e-9 * mm), "{} under {:?} gave {}", width, profile, got);
        }
    }
}

// ---------------------------------------------------------------------------
// Path ordering

fn planning_contour() -> impl Strategy<Value = (Vec<PlanningPoint>, bool)> {
    (
        prop::collection::vec((0.0..300.0f32, 0.0..300.0f32), 2..7),
        any::<bool>(),
    )
        .prop_filter_map("contour needs two distinct points", |(raw, closed)| {
            let mut points: Vec<_> = raw
                .into_iter()
                .map(|(x, y)| PlanningPoint { x, y })
                .collect();
            if points.iter().all(|p| *p == points[0]) {
                return None;
            }
            if closed {
                points.push(points[0]);
            }
            Some((points, closed))
        })
}

/// A square ring at grid cell `cell`, optionally holding a smaller square.
fn nested_squares() -> impl Strategy<Value = Vec<(usize, u32, bool)>> {
    prop::collection::vec((0..16usize, 2_000..4_000u32, any::<bool>()), 1..10).prop_map(
        |mut cells| {
            cells.sort_by_key(|c| c.0);
            cells.dedup_by_key(|c| c.0);
            cells
        },
    )
}

fn square(cx: i64, cy: i64, half: i64) -> Vec<auto::GridPoint> {
    [(-1, -1), (1, -1), (1, 1), (-1, 1)]
        .into_iter()
        .map(|(sx, sy)| auto::GridPoint {
            x_um: cx + sx * half,
            y_um: cy + sy * half,
        })
        .collect()
}

fn check_bucket(
    mode: PlanningMode,
    contours: &[(Vec<PlanningPoint>, bool)],
    offset: usize,
) -> Result<(), TestCaseError> {
    let inputs: Vec<_> = contours
        .iter()
        .enumerate()
        .map(|(i, (points, _))| PlanningContour {
            source_index: i,
            points,
        })
        .collect();
    let plan = vector_ordering::plan_bucket(mode, &inputs).unwrap();
    prop_assert_eq!(plan.len(), inputs.len());
    let mut seen = vec![false; inputs.len()];
    for visit in &plan {
        prop_assert!(!std::mem::replace(&mut seen[visit.source_index], true));
        let (points, closed) = &contours[visit.source_index];
        if !closed {
            prop_assert!(visit.entry_index == 0 || visit.entry_index == points.len() - 1);
        }
        let route = vector_ordering::traversal_indices(points, visit.entry_index).unwrap();
        prop_assert_eq!(route[0], visit.entry_index);
        prop_assert_eq!(route.len(), points.len());
        if visit.entry_index == 0 || visit.entry_index == points.len() - 1 {
            let mut sorted = route.clone();
            sorted.sort();
            prop_assert_eq!(sorted, (0..points.len()).collect::<Vec<_>>());
        } else {
            // A closed loop entered mid-way returns to its entry vertex.
            prop_assert_eq!(*route.last().unwrap(), visit.entry_index);
            prop_assert!((1..points.len()).all(|i| route.contains(&i)));
        }
    }
    // Same input, same plan; relabelling sources does not change the route.
    prop_assert_eq!(&vector_ordering::plan_bucket(mode, &inputs).unwrap(), &plan);
    let relabelled: Vec<_> = inputs
        .iter()
        .map(|c| PlanningContour {
            source_index: c.source_index + offset * 1000,
            points: c.points,
        })
        .collect();
    let again = vector_ordering::plan_bucket(mode, &relabelled).unwrap();
    prop_assert_eq!(
        again
            .iter()
            .map(|v| (v.source_index - offset * 1000, v.entry_index))
            .collect::<Vec<_>>(),
        plan.iter()
            .map(|v| (v.source_index, v.entry_index))
            .collect::<Vec<_>>()
    );
    Ok(())
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn nearest_first_plans_visit_every_contour_once_and_are_stable(
        contours in prop::collection::vec(planning_contour(), 1..10),
        offset in 0..1000usize,
    ) {
        check_bucket(PlanningMode::Default, &contours, offset)?;
    }
}

proptest! {
    #![proptest_config(config())]

    // Inside-first planning floods a 2000 x 2000 grid several times per call,
    // which takes seconds per case in unoptimised test builds, so this is a
    // stress gate: run it with `-- --ignored`.
    #[test]
    #[ignore]
    fn inside_first_plans_visit_every_contour_once_and_are_stable(
        contours in prop::collection::vec(planning_contour(), 1..10),
        offset in 0..1000usize,
    ) {
        check_bucket(PlanningMode::InsideFirst, &contours, offset)?;
    }
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn automatic_plans_visit_every_contour_once_inside_first(
        cells in nested_squares(),
        start_x in 0..40_000i64,
        start_y in 0..40_000i64,
    ) {
        let mut contours = Vec::new();
        let mut nested = Vec::new();
        for (cell, half, inner) in &cells {
            let (cx, cy) = ((*cell % 4) as i64 * 10_000 + 5_000, (*cell / 4) as i64 * 10_000 + 5_000);
            let outer = contours.len();
            for (index, half) in std::iter::once(*half as i64)
                .chain(inner.then_some(*half as i64 / 2))
                .enumerate()
            {
                contours.push(auto::Contour {
                    source_id: *cell as u64 + 1,
                    contour_index: index as u32,
                    settings_fingerprint: [7; 32],
                    operation: auto::Operation::Cut,
                    passes: 1,
                    geometry: auto::Geometry::ClosedPolygon(square(cx, cy, half)),
                });
            }
            if *inner {
                nested.push((outer + 1, outer));
            }
        }
        let input = auto::PlanInput {
            source_fingerprint: [1; 32],
            start: auto::GridPoint { x_um: start_x, y_um: start_y },
            contours,
        };
        let plan = auto::plan(&input).unwrap();
        prop_assert_eq!(plan.visits().len(), input.contours.len());
        let position: HashMap<usize, usize> = plan
            .visits()
            .iter()
            .enumerate()
            .map(|(order, visit)| (visit.input_index(), order))
            .collect();
        prop_assert_eq!(position.len(), input.contours.len());
        let mut dependencies = plan.dependencies().to_vec();
        dependencies.sort();
        nested.sort();
        prop_assert_eq!(&dependencies, &nested);
        for (inner, outer) in &nested {
            prop_assert!(position[inner] < position[outer], "outer cut before its inner cut");
        }
        for visit in plan.visits() {
            let points = visit.points();
            prop_assert_eq!(points.len(), 5);
            prop_assert_eq!(points.first(), points.last());
            let source = &input.contours[visit.input_index()];
            prop_assert_eq!(
                (visit.source_id(), visit.contour_index()),
                (source.source_id, source.contour_index)
            );
        }
        prop_assert_eq!(plan.end(), plan.visits().last().unwrap().points()[0]);
        prop_assert_eq!(&auto::plan(&input).unwrap(), &plan);
    }
}

// ---------------------------------------------------------------------------
// Save and load

proptest! {
    #![proptest_config(config())]

    #[test]
    fn saved_documents_load_back_identically(
        specs in prop::collection::vec(spec(kind()), 0..8),
        rotate in prop::option::of(-180.0..180.0f64),
        group in any::<bool>(),
        flip in any::<bool>(),
        planning in prop::option::of((-5..5i32, -5..5i32)),
        name in prop::option::of("[A-Za-z][A-Za-z0-9 ]{0,10}[A-Za-z0-9]"),
    ) {
        let (mut c, targets) = build(&specs);
        if !targets.is_empty() {
            if let Some(degrees) = rotate {
                c.rotate_targets(&targets[..1], degrees).unwrap();
            }
            if flip {
                c.flip_targets(&targets, FlipAxis::Horizontal).unwrap();
            }
            if let Some((layer, priority)) = planning {
                c.set_planning_keys(&targets[..1], layer, priority).unwrap();
            }
            if let Some(name) = &name {
                c.rename_object(targets[0], name).unwrap();
            }
        }
        if group && targets.len() >= 2 {
            c.group_targets(&targets[..2]).unwrap();
        }
        let document = c.document().clone();
        let saved = c.json().unwrap();
        prop_assert_eq!(&Document::from_json(&saved).unwrap(), &document);
        let mut reopened = Controller::new();
        reopened.load_json(&saved).unwrap();
        prop_assert_eq!(reopened.document(), &document);
        prop_assert_eq!(reopened.json().unwrap(), saved);
    }

    #[test]
    fn exported_svg_rectangles_import_at_the_same_size(
        rects in prop::collection::vec(spec(Just(Kind::Rectangle)), 1..5),
    ) {
        let (c, _) = build(&rects);
        let svg = c.document().svg().unwrap();
        let imported = svg_import::parse_svg_design(svg.as_bytes()).unwrap();
        prop_assert_eq!(imported.leaves.len(), rects.len());
        for (leaf, r) in imported.leaves.iter().zip(&rects) {
            let SvgGeometry::Rectangle { x_mm, y_mm, width_mm, height_mm } = leaf else {
                return Err(TestCaseError::fail(format!("expected a rectangle, got {leaf:?}")));
            };
            prop_assert!(close(*x_mm, r.x, 1e-9) && close(*y_mm, r.y, 1e-9));
            prop_assert!(close(*width_mm, r.width, 1e-9) && close(*height_mm, r.height, 1e-9));
        }
    }
}
