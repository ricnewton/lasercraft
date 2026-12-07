use lasercraft::device_error::DeviceError::Refused;
use lasercraft::mark_area::{
    MarkAreaDraft, MarkAreaOperationKind, MarkAreaOutcome, MarkAreaPhase, MarkAreaProjection,
    MarkAreaRegion, MarkAreaStore, MarkingPoint, MarkingShape,
};

fn point(x_mm: f64, y_mm: f64) -> MarkingPoint {
    MarkingPoint { x_mm, y_mm }
}

fn open(store: &mut MarkAreaStore, id: &str) {
    open_mode(store, id, true);
}

fn open_mode(store: &mut MarkAreaStore, id: &str, include_existing: bool) {
    store
        .open_with_existing(
            MarkAreaDraft {
                id: id.into(),
                shape: MarkingShape::Rectangle,
                document_id: "document".into(),
                document_revision: 7,
                connection_epoch: 3,
                owner_generation: 4,
                owner_token: 5,
                phase: MarkAreaPhase::Starting,
                temporary: vec![],
                review_points: None,
                review_circle: None,
                review_shape: None,
                regions: vec![],
                selected_region_id: None,
                can_start: false,
                can_select_mode: false,
                can_undo: false,
                can_end: false,
                can_done: false,
                can_retire: false,
                last_sequence: 0,
                warning: None,
                error: None,
                pending_operation: None,
                next_operation: 1,
                last_completed_operation: None,
                pending_completion: None,
                exit_for_done: false,
                next_region: 1,
            },
            include_existing,
        )
        .unwrap();
    store.guide(id).unwrap();
}

fn start(store: &mut MarkAreaStore, id: &str, shape: MarkingShape) {
    store.start(id, shape).unwrap();
    assert_eq!(store.draft.as_ref().unwrap().phase, MarkAreaPhase::Starting);
    store.collecting(id).unwrap();
}

fn capture(store: &mut MarkAreaStore, id: &str, shape: MarkingShape, points: &[(f64, f64)]) -> u64 {
    if store.draft.as_ref().unwrap().phase == MarkAreaPhase::Guide {
        start(store, id, shape);
    } else {
        store.select_mode(id, shape).unwrap();
    }
    for &(x, y) in points {
        let seq = store.draft.as_ref().unwrap().last_sequence + 1;
        store.point(id, seq, x, y).unwrap();
    }
    let op = store.begin_end(id).unwrap();
    let watermark = store.draft.as_ref().unwrap().last_sequence;
    assert_eq!(
        store.finish_end(id, op, watermark).unwrap(),
        MarkAreaOutcome::RegionAdded
    );
    assert_eq!(store.draft.as_ref().unwrap().phase, MarkAreaPhase::Resuming);
    store.complete_resume(id, op, watermark).unwrap();
    assert_eq!(
        store.draft.as_ref().unwrap().phase,
        MarkAreaPhase::Collecting
    );
    op
}

fn done(store: &mut MarkAreaStore, id: &str) {
    let op = store.begin_done(id).unwrap();
    let watermark = store.draft.as_ref().unwrap().last_sequence;
    assert!(store.finish_done_boundary(id, op, watermark).unwrap());
    assert_eq!(store.draft.as_ref().unwrap().phase, MarkAreaPhase::Exiting);
    assert!(store.finish_exit(id).unwrap());
}

#[test]
fn incomplete_end_is_refused_without_discarding_points() {
    let mut store = MarkAreaStore::default();
    open(&mut store, "one");
    store.start("one", MarkingShape::Rectangle).unwrap();
    assert_eq!(
        store.point("one", 1, 10., 20.),
        Err(Refused("marking_phase"))
    );
    store.collecting("one").unwrap();
    store.point("one", 1, 10., 20.).unwrap();
    assert!(!store.draft.as_ref().unwrap().can_end);
    let before = store.clone();
    assert_eq!(store.begin_end("one"), Err(Refused("not_enough_points")));
    assert_eq!(store.begin_done("one"), Err(Refused("marking_phase")));
    assert_eq!(store, before);
    store.point("one", 2, 20., 30.).unwrap();
    assert!(store.draft.as_ref().unwrap().can_end);
    let op = store.begin_end("one").unwrap();
    assert_eq!(
        store.finish_end("one", op, 2).unwrap(),
        MarkAreaOutcome::RegionAdded
    );
    store.complete_resume("one", op, 2).unwrap();
    done(&mut store, "one");
    assert_eq!(
        store.overlays[0].points,
        vec![point(10., 20.), point(20., 30.)]
    );
}

#[test]
fn end_boundary_revalidates_and_retains_incomplete_points() {
    let mut store = MarkAreaStore::default();
    open(&mut store, "one");
    start(&mut store, "one", MarkingShape::Rectangle);
    store.point("one", 1, 10., 20.).unwrap();
    store.point("one", 2, 20., 30.).unwrap();
    let op = store.begin_end("one").unwrap();
    // Independently exercise the boundary's defensive validation, even though
    // ordinary adapters cannot remove points while this operation is pending.
    store.draft.as_mut().unwrap().temporary.pop();
    assert_eq!(
        store.finish_end("one", op, 2).unwrap(),
        MarkAreaOutcome::RetainedWarning
    );
    store.complete_resume("one", op, 2).unwrap();
    let draft = store.draft.as_ref().unwrap();
    assert_eq!(draft.temporary, vec![point(10., 20.)]);
    assert_eq!(draft.warning, Some("device.m1lite.not_enough_points"));
    assert!(!draft.can_done);
    store.point("one", 3, 30., 40.).unwrap();
    let op = store.begin_end("one").unwrap();
    store.finish_end("one", op, 3).unwrap();
    store.complete_resume("one", op, 3).unwrap();
    done(&mut store, "one");
    assert_eq!(store.overlays.len(), 1);
}

#[test]
fn queued_receipts_change_end_and_watermark_must_match_exactly() {
    let mut store = MarkAreaStore::default();
    open(&mut store, "one");
    start(&mut store, "one", MarkingShape::Rectangle);
    store.point("one", 1, 10., 20.).unwrap();
    store.point("one", 2, 30., 40.).unwrap();
    let op = store.begin_end("one").unwrap();
    store.point("one", 3, 35., 45.).unwrap(); // accepted before worker's End boundary
    let before = store.clone();
    assert_eq!(
        store.finish_end("one", op, 2),
        Err(Refused("marking_sequence"))
    );
    assert_eq!(store, before);
    assert_eq!(
        store.finish_end("one", op, 3).unwrap(),
        MarkAreaOutcome::RegionAdded
    );
    let region = &store.draft.as_ref().unwrap().regions[0];
    assert_eq!(region.points[1], point(35., 45.));
    assert_eq!(
        store.complete_resume("one", op, 2),
        Err(Refused("marking_sequence"))
    );
    store.complete_resume("one", op, 3).unwrap();
    assert_eq!(
        store.complete_resume("one", op, 3),
        Err(Refused("marking_operation_changed"))
    );
}

#[test]
fn all_four_descriptors_commit_only_after_acknowledged_done() {
    let mut store = MarkAreaStore::default();
    open(&mut store, "one");
    capture(
        &mut store,
        "one",
        MarkingShape::Rectangle,
        &[(10., 20.), (30., 40.)],
    );
    capture(
        &mut store,
        "one",
        MarkingShape::Circle,
        &[(100., 110.), (110., 100.), (120., 110.)],
    );
    capture(
        &mut store,
        "one",
        MarkingShape::Polygon,
        &[(40., 120.), (80., 120.), (90., 150.)],
    );
    capture(
        &mut store,
        "one",
        MarkingShape::Line,
        &[(120., 140.), (170., 170.)],
    );
    let regions = &store.draft.as_ref().unwrap().regions;
    assert_eq!(regions.len(), 4);
    assert!(matches!(
        regions[1].projection,
        MarkAreaProjection::FiniteCircle(_)
    ));
    assert_eq!(regions[2].points.first(), regions[2].points.last());
    assert_ne!(regions[3].points.first(), regions[3].points.last());
    assert!(store.overlays.is_empty());
    let op = store.begin_done("one").unwrap();
    let watermark = store.draft.as_ref().unwrap().last_sequence;
    assert!(store.finish_done_boundary("one", op, watermark).unwrap());
    assert!(store.overlays.is_empty());
    assert!(store.finish_exit("one").unwrap());
    assert_eq!(store.overlays.len(), 4);
}

#[test]
fn axis_circle_warns_but_diagonal_nonfinite_circle_is_retained_without_json_nan() {
    let mut store = MarkAreaStore::default();
    open(&mut store, "one");
    start(&mut store, "one", MarkingShape::Circle);
    for (seq, x, y) in [(1, 10., 10.), (2, 10., 20.), (3, 10., 30.)] {
        store.point("one", seq, x, y).unwrap();
    }
    let op = store.begin_end("one").unwrap();
    assert_eq!(
        store.finish_end("one", op, 3).unwrap(),
        MarkAreaOutcome::RetainedWarning
    );
    store.complete_resume("one", op, 3).unwrap();
    let draft = store.draft.as_ref().unwrap();
    assert_eq!(draft.warning, Some("device.m1lite.same_line_points3"));
    assert!(draft.regions.is_empty());
    assert_eq!(draft.temporary.len(), 3);
    for _ in 0..3 {
        store.undo("one").unwrap();
    }
    for (seq, x, y) in [(4, 0., 0.), (5, 1., 1.), (6, 2., 2.)] {
        store.point("one", seq, x, y).unwrap();
    }
    let op = store.begin_end("one").unwrap();
    assert_eq!(
        store.finish_end("one", op, 6).unwrap(),
        MarkAreaOutcome::RegionAdded
    );
    store.complete_resume("one", op, 6).unwrap();
    let region = &store.draft.as_ref().unwrap().regions[0];
    assert!(matches!(
        region.projection,
        MarkAreaProjection::NonFiniteCircle
    ));
    assert!(
        region
            .points
            .iter()
            .all(|p| p.x_mm.is_finite() && p.y_mm.is_finite())
    );
    let json = serde_json::to_string(&store).unwrap();
    assert!(json.contains("non_finite_circle"));
    assert!(!json.contains("NaN") && !json.contains("Infinity"));
    assert!(!store.draft.as_ref().unwrap().can_done);
    assert_eq!(store.begin_done("one"), Err(Refused("no_completed_region")));
}

#[test]
fn zero_width_rectangle_and_duplicate_line_are_source_accepted_paths() {
    let mut store = MarkAreaStore::default();
    open(&mut store, "one");
    capture(
        &mut store,
        "one",
        MarkingShape::Rectangle,
        &[(10., 20.), (10., 40.)],
    );
    assert!(matches!(
        store.draft.as_ref().unwrap().regions[0].projection,
        MarkAreaProjection::FinitePath
    ));
    // Nonadjacent return to the first point survives adjacent duplicate suppression.
    store.select_mode("one", MarkingShape::Line).unwrap();
    store.point("one", 3, 10., 10.).unwrap();
    store.point("one", 4, 20., 20.).unwrap();
    store.point("one", 5, 10., 10.).unwrap();
    let op = store.begin_end("one").unwrap();
    assert_eq!(
        store.finish_end("one", op, 5).unwrap(),
        MarkAreaOutcome::RegionAdded
    );
    store.complete_resume("one", op, 5).unwrap();
    let line = &store.draft.as_ref().unwrap().regions[1];
    assert_eq!(line.points, vec![point(10., 10.), point(10., 10.)]);
    assert!(matches!(line.projection, MarkAreaProjection::FinitePath));
}

#[test]
fn new_open_preloads_last_descriptor_and_cancel_preserves_confirmed_set() {
    let mut store = MarkAreaStore::default();
    open(&mut store, "first");
    capture(
        &mut store,
        "first",
        MarkingShape::Line,
        &[(1., 2.), (3., 4.)],
    );
    done(&mut store, "first");
    let committed = store.overlays.clone();
    let revision = store.overlay_revision;
    open(&mut store, "second");
    let draft = store.draft.as_ref().unwrap();
    assert_eq!(draft.regions, committed);
    assert_eq!(
        draft.selected_region_id.as_deref(),
        Some(committed[0].id.as_str())
    );
    assert_eq!(draft.shape, MarkingShape::Line);
    assert_eq!(draft.review_shape, Some(MarkingShape::Line));
    store.start("second", MarkingShape::Rectangle).unwrap();
    store.collecting("second").unwrap();
    store.point("second", 1, 10., 20.).unwrap();
    assert_eq!(
        store.begin_exit("second", false, false),
        Err(Refused("discard_confirmation_required"))
    );
    store.begin_exit("second", false, true).unwrap();
    assert!(!store.finish_exit("second").unwrap());
    assert_eq!(store.overlays, committed);
    assert_eq!(store.overlay_revision, revision);
}

#[test]
fn unchanged_guide_cancel_preserves_committed_regions_without_confirmation() {
    let mut store = MarkAreaStore::default();
    open(&mut store, "first");
    capture(
        &mut store,
        "first",
        MarkingShape::Line,
        &[(1., 2.), (3., 4.)],
    );
    done(&mut store, "first");
    store.overlays[0].selected = false;
    let committed = store.overlays.clone();
    let revision = store.overlay_revision;
    open(&mut store, "second");
    assert!(store.draft.as_ref().unwrap().regions[0].selected);
    store.begin_exit("second", false, false).unwrap();
    assert!(!store.finish_exit("second").unwrap());
    assert_eq!(store.overlays, committed);
    assert_eq!(store.overlay_revision, revision);
}

#[test]
fn guide_cancel_requires_confirmation_for_staged_deletion_even_when_empty() {
    let mut store = MarkAreaStore::default();
    open(&mut store, "first");
    capture(
        &mut store,
        "first",
        MarkingShape::Line,
        &[(1., 2.), (3., 4.)],
    );
    done(&mut store, "first");
    let committed = store.overlays.clone();
    open(&mut store, "second");
    store.delete_region("second", &committed[0].id).unwrap();
    assert_eq!(
        store.begin_exit("second", false, false),
        Err(Refused("discard_confirmation_required"))
    );
    assert_eq!(store.draft.as_ref().unwrap().phase, MarkAreaPhase::Guide);
    store.begin_exit("second", false, true).unwrap();
    assert!(!store.finish_exit("second").unwrap());
    assert_eq!(store.overlays, committed);
}

#[test]
fn empty_done_refuses_without_replacing_preloaded_set() {
    let mut store = MarkAreaStore::default();
    open(&mut store, "first");
    capture(
        &mut store,
        "first",
        MarkingShape::Rectangle,
        &[(1., 2.), (3., 4.)],
    );
    done(&mut store, "first");
    let revision = store.overlay_revision;
    open(&mut store, "second");
    assert_eq!(store.draft.as_ref().unwrap().regions.len(), 1);
    store
        .delete_region(
            "second",
            &store.draft.as_ref().unwrap().regions[0].id.clone(),
        )
        .unwrap();
    store.start("second", MarkingShape::Rectangle).unwrap();
    store.collecting("second").unwrap();
    assert!(!store.draft.as_ref().unwrap().can_done);
    let before = store.clone();
    assert_eq!(
        store.begin_done("second"),
        Err(Refused("no_completed_region"))
    );
    assert_eq!(store, before);
    store.begin_exit("second", false, true).unwrap();
    store.finish_exit("second").unwrap();
    assert_eq!(store.overlays.len(), 1);
    assert_eq!(store.overlay_revision, revision);
}

#[test]
fn late_done_point_blocks_exit_and_preserves_capture_after_resume() {
    let mut store = MarkAreaStore::default();
    open(&mut store, "one");
    capture(
        &mut store,
        "one",
        MarkingShape::Rectangle,
        &[(50., 60.), (70., 80.)],
    );
    let op = store.begin_done("one").unwrap();
    store.point("one", 3, 10., 20.).unwrap();
    let before = store.clone();
    assert_eq!(
        store.finish_done_boundary("one", op, 2),
        Err(Refused("marking_sequence"))
    );
    assert_eq!(store, before);
    assert!(!store.finish_done_boundary("one", op, 3).unwrap());
    assert_eq!(store.draft.as_ref().unwrap().phase, MarkAreaPhase::Resuming);
    assert_eq!(store.finish_exit("one"), Err(Refused("marking_phase")));
    store.complete_resume("one", op, 3).unwrap();
    let draft = store.draft.as_ref().unwrap();
    assert_eq!(draft.temporary, vec![point(10., 20.)]);
    assert_eq!(
        draft.last_completed_operation.unwrap().outcome,
        MarkAreaOutcome::DoneBlocked
    );
    assert_eq!(
        draft.last_completed_operation.unwrap().kind,
        MarkAreaOperationKind::Done
    );
    assert!(!draft.can_done);
    store.point("one", 4, 30., 40.).unwrap();
    let end = store.begin_end("one").unwrap();
    store.finish_end("one", end, 4).unwrap();
    store.complete_resume("one", end, 4).unwrap();
    assert_eq!(store.draft.as_ref().unwrap().regions.len(), 2);
}

#[test]
fn selection_and_deletion_during_capture_do_not_touch_temporary_shape() {
    let mut store = MarkAreaStore::default();
    open(&mut store, "one");
    capture(
        &mut store,
        "one",
        MarkingShape::Line,
        &[(10., 10.), (20., 20.)],
    );
    capture(
        &mut store,
        "one",
        MarkingShape::Rectangle,
        &[(30., 30.), (40., 40.)],
    );
    let ids: Vec<_> = store
        .draft
        .as_ref()
        .unwrap()
        .regions
        .iter()
        .map(|r| r.id.clone())
        .collect();
    store.point("one", 5, 50., 50.).unwrap();
    let temporary = store.draft.as_ref().unwrap().temporary.clone();
    store.select("one", &ids[0]).unwrap();
    store.delete_region("one", &ids[1]).unwrap();
    let draft = store.draft.as_ref().unwrap();
    assert_eq!(draft.temporary, temporary);
    assert_eq!(draft.shape, MarkingShape::Rectangle);
    assert_eq!(draft.selected_region_id.as_deref(), Some(ids[0].as_str()));
    assert_eq!(draft.regions.len(), 1);
}

#[test]
fn point_budget_and_repeated_failure_do_not_mutate_unrelated_state() {
    let mut store = MarkAreaStore::default();
    open(&mut store, "one");
    start(&mut store, "one", MarkingShape::Polygon);
    for seq in 1..=256_u64 {
        store
            .point("one", seq, seq as f64, (seq % 2) as f64)
            .unwrap();
    }
    let before = store.clone();
    assert_eq!(
        store.point("one", 257, 257., 2.),
        Err(Refused("marking_point_limit"))
    );
    assert_eq!(store, before);
    store.fail("one", "exit_timeout".into());
    let before = store.clone();
    store.fail("one", "exit_timeout".into());
    assert_eq!(store, before);
}

#[test]
fn coordinate_and_sequence_rejections_leave_capture_atomic() {
    let mut store = MarkAreaStore::default();
    open(&mut store, "one");
    start(&mut store, "one", MarkingShape::Rectangle);
    store.point("one", 1, 10.04, 20.06).unwrap();
    let before = store.clone();
    for (x, y) in [(f64::NAN, 1.), (1., f64::INFINITY)] {
        assert_eq!(
            store.point("one", 2, x, y),
            Err(Refused("marking_coordinate"))
        );
        assert_eq!(store, before);
    }
    assert_eq!(
        store.point("one", 1, 30., 40.),
        Err(Refused("marking_sequence"))
    );
    assert_eq!(store, before);
    assert_eq!(store.draft.as_ref().unwrap().temporary[0], point(10., 20.1));
}

#[test]
fn projection_serialization_is_tagged_and_finite() {
    let region = MarkAreaRegion {
        id: "x".into(),
        shape: MarkingShape::Line,
        points: vec![point(1., 2.), point(1., 2.)],
        selected: true,
        projection: MarkAreaProjection::FinitePath,
    };
    let value = serde_json::to_value(region).unwrap();
    assert_eq!(value["projection"]["kind"], "finite_path");
}

#[test]
fn clear_all_overlays_is_atomic_revision_guarded_and_refuses_active_draft() {
    let mut store = MarkAreaStore::default();
    open(&mut store, "one");
    capture(
        &mut store,
        "one",
        MarkingShape::Rectangle,
        &[(10., 20.), (30., 40.)],
    );
    capture(
        &mut store,
        "one",
        MarkingShape::Line,
        &[(50., 60.), (70., 80.)],
    );
    done(&mut store, "one");
    let revision = store.overlay_revision;
    let original = store.overlays.clone();
    assert_eq!(
        store.clear_overlays(revision - 1),
        Err(Refused("overlay_changed"))
    );
    assert_eq!(store.overlays, original);
    open(&mut store, "two");
    assert_eq!(
        store.clear_overlays(revision),
        Err(Refused("marking_active"))
    );
    assert_eq!(store.overlays, original);
    store.begin_exit("two", false, true).unwrap();
    store.finish_exit("two").unwrap();
    assert!(store.clear_overlays(revision).is_ok());
    assert!(store.overlays.is_empty());
    assert_eq!(store.overlay_revision, revision + 1);
}

#[test]
fn clear_all_overlays_refuses_revision_exhaustion_without_mutation() {
    let mut store = MarkAreaStore::default();
    open(&mut store, "one");
    capture(
        &mut store,
        "one",
        MarkingShape::Rectangle,
        &[(10., 20.), (30., 40.)],
    );
    done(&mut store, "one");
    store.overlay_revision = u64::MAX;
    let before = store.clone();
    assert_eq!(
        store.clear_overlays(u64::MAX),
        Err(Refused("overlay_revision_limit"))
    );
    assert_eq!(store, before);
}

#[test]
fn extreme_display_coordinates_warn_without_losing_capture_or_boundary_sequence() {
    let mut store = MarkAreaStore::default();
    open(&mut store, "one");
    start(&mut store, "one", MarkingShape::Rectangle);
    store.point("one", 1, 85.56, -0.82).unwrap();
    store.point("one", 2, 1_000_000.1, 40.).unwrap();
    let draft = store.draft.as_ref().unwrap();
    assert_eq!(draft.temporary, vec![point(85.6, -0.8)]);
    assert_eq!(draft.warning, Some("point_outside_display_range"));
    assert_eq!(draft.last_sequence, 2);
    // A rounded duplicate clears the warning without adding a point.
    store.point("one", 3, 85.56, -0.82).unwrap();
    assert!(store.draft.as_ref().unwrap().warning.is_none());
    store.point("one", 4, 300.1, 40.).unwrap();
    let op = store.begin_end("one").unwrap();
    store.point("one", 5, -1_000_000.1, 40.).unwrap();
    assert_eq!(
        store.finish_end("one", op, 5).unwrap(),
        MarkAreaOutcome::RegionAdded
    );
    store.complete_resume("one", op, 5).unwrap();
    done(&mut store, "one");
    assert_eq!(
        store.overlays[0].points,
        vec![point(85.6, -0.8), point(300.1, 40.)]
    );
}

#[test]
fn signed_first_and_backwards_points_are_preserved_through_done_and_reopen() {
    let mut store = MarkAreaStore::default();
    open(&mut store, "observed");
    start(&mut store, "observed", MarkingShape::Rectangle);
    assert_eq!(
        store.begin_done("observed"),
        Err(Refused("no_completed_region"))
    );
    store.point("observed", 1, 85.56, -0.82).unwrap();
    assert_eq!(
        store.draft.as_ref().unwrap().temporary,
        vec![point(85.6, -0.8)]
    );
    assert!(!store.draft.as_ref().unwrap().can_end);
    let before = store.clone();
    assert_eq!(
        store.begin_end("observed"),
        Err(Refused("not_enough_points"))
    );
    assert_eq!(store, before);
    store.point("observed", 2, 180., 100.).unwrap();
    assert!(store.draft.as_ref().unwrap().can_end);
    // The next physical point replaces the second corner, even backwards and
    // outside the bed. It never replaces or discards the first corner.
    store.point("observed", 3, 75., -1.32).unwrap();
    let expected = vec![point(85.6, -0.8), point(75., -1.3)];
    assert_eq!(store.draft.as_ref().unwrap().temporary, expected);
    assert!(store.draft.as_ref().unwrap().warning.is_none());
    let op = store.begin_end("observed").unwrap();
    assert_eq!(
        store.finish_end("observed", op, 3).unwrap(),
        MarkAreaOutcome::RegionAdded
    );
    store.complete_resume("observed", op, 3).unwrap();
    done(&mut store, "observed");
    assert_eq!(store.overlays[0].points, expected);
    open(&mut store, "reopened");
    assert_eq!(
        store.draft.as_ref().unwrap().review_points.as_ref(),
        Some(&expected)
    );
    assert_eq!(store.draft.as_ref().unwrap().regions[0].points, expected);
    store.begin_exit("reopened", false, true).unwrap();
    store.finish_exit("reopened").unwrap();
    assert_eq!(store.overlays[0].points, expected);
}

#[test]
fn done_boundary_and_exit_revalidate_nonempty_completed_regions() {
    let mut store = MarkAreaStore::default();
    open(&mut store, "one");
    capture(
        &mut store,
        "one",
        MarkingShape::Rectangle,
        &[(1., 2.), (3., 4.)],
    );
    let op = store.begin_done("one").unwrap();
    store.draft.as_mut().unwrap().regions.clear();
    assert!(!store.finish_done_boundary("one", op, 2).unwrap());
    store.complete_resume("one", op, 2).unwrap();
    assert_eq!(
        store.draft.as_ref().unwrap().phase,
        MarkAreaPhase::Collecting
    );
    assert_eq!(
        store.draft.as_ref().unwrap().warning,
        Some("no_completed_region")
    );
    assert!(!store.draft.as_ref().unwrap().can_done);

    capture(
        &mut store,
        "one",
        MarkingShape::Rectangle,
        &[(1., 2.), (3., 4.)],
    );
    let op = store.begin_done("one").unwrap();
    assert!(store.finish_done_boundary("one", op, 4).unwrap());
    store.draft.as_mut().unwrap().regions.clear();
    let before = store.clone();
    assert_eq!(
        store.finish_exit("one"),
        Err(Refused("no_completed_region"))
    );
    assert_eq!(store, before);
}

#[test]
fn done_finishes_current_points_at_final_watermark_without_an_end_operation() {
    let mut store = MarkAreaStore::default();
    open(&mut store, "direct");
    start(&mut store, "direct", MarkingShape::Rectangle);
    store.point("direct", 1, 85.56, -0.82).unwrap();
    store.point("direct", 2, 180., 100.).unwrap();
    assert!(store.draft.as_ref().unwrap().can_done);
    let op = store.begin_done("direct").unwrap();
    assert_eq!(
        store
            .draft
            .as_ref()
            .unwrap()
            .pending_operation
            .unwrap()
            .kind,
        MarkAreaOperationKind::Done
    );
    store.point("direct", 3, 75., -1.32).unwrap();
    let before = store.clone();
    assert_eq!(
        store.finish_done_boundary("direct", op, 2),
        Err(Refused("marking_sequence"))
    );
    assert_eq!(store, before);
    assert!(store.finish_done_boundary("direct", op, 3).unwrap());
    assert!(store.overlays.is_empty());
    assert_eq!(
        store.draft.as_ref().unwrap().regions[0].points,
        vec![point(85.6, -0.8), point(75., -1.3)]
    );
    assert!(store.finish_exit("direct").unwrap());
    assert_eq!(store.overlays.len(), 1);
    assert_eq!(store.overlays[0].points[1], point(75., -1.3));
}

#[test]
fn direct_done_supports_each_shape_without_accumulating_an_extra_operation() {
    for (shape, points) in [
        (MarkingShape::Rectangle, vec![(1., 2.), (3., 4.)]),
        (
            MarkingShape::Circle,
            vec![(10., 20.), (20., 10.), (30., 20.)],
        ),
        (MarkingShape::Polygon, vec![(1., 2.), (3., 2.), (3., 4.)]),
        (MarkingShape::Line, vec![(1., 2.), (3., 4.)]),
    ] {
        let mut store = MarkAreaStore::default();
        open(&mut store, "direct");
        start(&mut store, "direct", shape);
        for (i, (x, y)) in points.iter().copied().enumerate() {
            store.point("direct", i as u64 + 1, x, y).unwrap();
        }
        assert!(store.draft.as_ref().unwrap().can_done);
        done(&mut store, "direct");
        assert_eq!(store.overlays.len(), 1);
        assert_eq!(store.overlays[0].shape, shape);
        if shape == MarkingShape::Polygon {
            assert_eq!(
                store.overlays[0].points.first(),
                store.overlays[0].points.last()
            );
        }
    }
}

#[test]
fn invalid_drained_circle_keeps_current_points_editable_and_old_overlays_intact() {
    let mut store = MarkAreaStore::default();
    open(&mut store, "old");
    capture(
        &mut store,
        "old",
        MarkingShape::Rectangle,
        &[(1., 2.), (3., 4.)],
    );
    done(&mut store, "old");
    let old = store.overlays.clone();
    open_mode(&mut store, "replace", false);
    start(&mut store, "replace", MarkingShape::Circle);
    for (seq, x, y) in [(1, 0., 0.), (2, 10., 10.), (3, 20., 0.)] {
        store.point("replace", seq, x, y).unwrap();
    }
    assert!(store.draft.as_ref().unwrap().can_done);
    let op = store.begin_done("replace").unwrap();
    store.point("replace", 4, 20., 20.).unwrap();
    assert!(!store.finish_done_boundary("replace", op, 4).unwrap());
    store.complete_resume("replace", op, 4).unwrap();
    let draft = store.draft.as_ref().unwrap();
    assert_eq!(draft.phase, MarkAreaPhase::Collecting);
    assert_eq!(draft.temporary.len(), 3);
    assert!(draft.regions.is_empty());
    assert!(!draft.can_done);
    assert_eq!(store.overlays, old);
    store.point("replace", 5, 20., 0.).unwrap();
    done(&mut store, "replace");
    assert_eq!(store.overlays.len(), 1);
    assert_eq!(store.overlays[0].shape, MarkingShape::Circle);
}

#[test]
fn replacement_is_staged_until_done_and_explicit_append_keeps_previous_region() {
    let mut store = MarkAreaStore::default();
    open(&mut store, "old");
    capture(
        &mut store,
        "old",
        MarkingShape::Rectangle,
        &[(1., 2.), (3., 4.)],
    );
    done(&mut store, "old");
    let old = store.overlays.clone();
    open_mode(&mut store, "cancel-guide", false);
    assert!(store.draft.as_ref().unwrap().regions.is_empty());
    store.begin_exit("cancel-guide", false, false).unwrap();
    store.finish_exit("cancel-guide").unwrap();
    assert_eq!(store.overlays, old);
    open_mode(&mut store, "cancel-capture", false);
    capture(
        &mut store,
        "cancel-capture",
        MarkingShape::Rectangle,
        &[(10., 20.), (30., 40.)],
    );
    store.begin_exit("cancel-capture", false, true).unwrap();
    store.finish_exit("cancel-capture").unwrap();
    assert_eq!(store.overlays, old);
    open_mode(&mut store, "failed", false);
    capture(
        &mut store,
        "failed",
        MarkingShape::Rectangle,
        &[(10., 20.), (30., 40.)],
    );
    let op = store.begin_done("failed").unwrap();
    assert!(store.finish_done_boundary("failed", op, 2).unwrap());
    store.fail("failed", "exit_ack_lost".into());
    assert_eq!(store.overlays, old);
    store.enable_retire("failed");
    store.retire_failed("failed", true).unwrap();
    open_mode(&mut store, "replace", false);
    capture(
        &mut store,
        "replace",
        MarkingShape::Rectangle,
        &[(10., 20.), (30., 40.)],
    );
    done(&mut store, "replace");
    assert_eq!(store.overlays.len(), 1);
    assert_eq!(
        store.overlays[0].points,
        vec![point(10., 20.), point(30., 40.)]
    );
    let replacement = store.overlays[0].clone();
    open_mode(&mut store, "append", true);
    capture(
        &mut store,
        "append",
        MarkingShape::Rectangle,
        &[(50., 60.), (70., 80.)],
    );
    done(&mut store, "append");
    assert_eq!(store.overlays.len(), 2);
    assert_eq!(store.overlays[0].points, replacement.points);
    assert_eq!(
        store.overlays[1].points,
        vec![point(50., 60.), point(70., 80.)]
    );
}

#[test]
fn done_drained_points_at_region_limit_stay_editable() {
    let mut store = MarkAreaStore::default();
    open(&mut store, "limit");
    capture(
        &mut store,
        "limit",
        MarkingShape::Rectangle,
        &[(1., 2.), (3., 4.)],
    );
    let region = store.draft.as_ref().unwrap().regions[0].clone();
    store.draft.as_mut().unwrap().regions = vec![region; 256];
    let op = store.begin_done("limit").unwrap();
    store.point("limit", 3, 10., 20.).unwrap();
    store.point("limit", 4, 30., 40.).unwrap();
    assert!(!store.finish_done_boundary("limit", op, 4).unwrap());
    store.complete_resume("limit", op, 4).unwrap();
    let draft = store.draft.as_ref().unwrap();
    assert_eq!(draft.phase, MarkAreaPhase::Collecting);
    assert_eq!(draft.temporary, vec![point(10., 20.), point(30., 40.)]);
    assert_eq!(draft.warning, Some("marking_region_limit"));
    assert!(store.overlays.is_empty());
}
