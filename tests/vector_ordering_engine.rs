use lasercraft::vector_ordering::{
    ContourVisit, PlanningContour, PlanningError, PlanningMode, PlanningPoint, is_closed,
    plan_bucket, traversal_indices,
};

fn p(x: f32, y: f32) -> PlanningPoint {
    PlanningPoint { x, y }
}

fn rectangle(x0: f32, y0: f32, x1: f32, y1: f32) -> [PlanningPoint; 5] {
    [p(x0, y0), p(x1, y0), p(x1, y1), p(x0, y1), p(x0, y0)]
}

fn line<'a>(source_index: usize, points: &'a [PlanningPoint]) -> PlanningContour<'a> {
    PlanningContour {
        source_index,
        points,
    }
}

fn closed<'a>(source_index: usize, points: &'a [PlanningPoint]) -> PlanningContour<'a> {
    PlanningContour {
        source_index,
        points,
    }
}

fn fixture_order(path: &str, first: &str, second: &str) {
    let actual = std::fs::read_to_string(
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/evidence/studio-discovery/"
        )
        .to_owned()
            + path,
    )
    .unwrap();
    let first_pos = actual.find(first).expect("first original segment");
    let second_pos = actual.find(second).expect("second original segment");
    assert!(
        first_pos < second_pos,
        "retained original has unexpected order"
    );
}

#[test]
fn retained_mode_only_nested_originals_match_order_and_entries() {
    let outer = rectangle(100.0, 100.0, 140.0, 140.0);
    let inner = rectangle(110.0, 110.0, 120.0, 120.0);
    let contours = [closed(17, &outer), closed(41, &inner)];
    assert_eq!(
        plan_bucket(PlanningMode::Default, &contours).unwrap(),
        [
            ContourVisit {
                source_index: 17,
                entry_index: 0
            },
            ContourVisit {
                source_index: 41,
                entry_index: 0
            }
        ]
    );
    assert_eq!(
        plan_bucket(PlanningMode::InsideFirst, &contours).unwrap(),
        [
            ContourVisit {
                source_index: 41,
                entry_index: 0
            },
            ContourVisit {
                source_index: 17,
                entry_index: 0
            }
        ]
    );
    fixture_order(
        "native-inside-first-20261016/inside/generated.txt",
        "G0X81Y110",
        "G0X71Y100",
    );
    fixture_order(
        "native-inside-first-20261016/default/generated.txt",
        "G0X71Y100",
        "G0X81Y110",
    );
}

#[test]
fn retained_priority_controls_are_separate_bucket_responsibility() {
    let a = [p(180.0, 100.0), p(200.0, 100.0)];
    let b = [p(50.0, 50.0), p(70.0, 50.0)];
    let same_key = [line(8, &a), line(3, &b)];
    assert_eq!(
        plan_bucket(PlanningMode::Default, &same_key).unwrap(),
        [
            ContourVisit {
                source_index: 3,
                entry_index: 0
            },
            ContourVisit {
                source_index: 8,
                entry_index: 0
            }
        ]
    );
    fixture_order(
        "native-priority-reverse-20261016/generated.txt",
        "G0X21Y50",
        "G0X151Y100",
    );
    fixture_order(
        "native-priority-20261016/generated.txt",
        "G0X151Y100",
        "G0X21Y50",
    );
    fixture_order(
        "native-layer-priority-20261016/generated.txt",
        "G0X151Y100",
        "G0X21Y50",
    );
    assert_eq!(
        plan_bucket(PlanningMode::Default, &[line(8, &a)]).unwrap()[0].source_index,
        8
    );
    assert_eq!(
        plan_bucket(PlanningMode::Default, &[line(3, &b)]).unwrap()[0].source_index,
        3
    );
}

#[test]
fn open_endpoint_ties_and_contour_ties_use_source_encounter_order() {
    let a = [p(-1.0, 0.0), p(1.0, 0.0)];
    let b = [p(0.0, -1.0), p(0.0, 1.0)];
    let visits = plan_bucket(PlanningMode::Default, &[line(90, &a), line(10, &b)]).unwrap();
    assert_eq!(
        visits[0],
        ContourVisit {
            source_index: 90,
            entry_index: 1
        }
    );
    assert_eq!(visits[1].source_index, 10);
}

#[test]
fn invalid_input_rejects_without_changing_source_points() {
    let bad = [p(0.0, 0.0), p(f32::NAN, 1.0)];
    assert_eq!(
        plan_bucket(PlanningMode::Default, &[line(1, &bad)]),
        Err(PlanningError::InvalidCoordinate)
    );
    assert_eq!(bad[0], p(0.0, 0.0));
    assert!(bad[1].x.is_nan());
    let duplicate = [p(0.0, 0.0), p(0.0, 0.0)];
    assert_eq!(
        plan_bucket(PlanningMode::InsideFirst, &[line(1, &duplicate)]),
        Err(PlanningError::UnsupportedGeometry)
    );
}

#[test]
fn every_selection_needs_cost_below_native_bound() {
    let near = [p(1.0, 0.0), p(2.0, 0.0)];
    let far = [p(40_000.0, 0.0), p(40_001.0, 0.0)];
    assert_eq!(
        plan_bucket(PlanningMode::Default, &[line(2, &near), line(4, &far)]),
        Err(PlanningError::DistanceLimit)
    );
    // A remote endpoint is harmless if the near endpoint can be selected.
    let one_far_endpoint = [p(1.0, 0.0), p(40_000.0, 0.0)];
    assert_eq!(
        plan_bucket(PlanningMode::Default, &[line(2, &one_far_endpoint)]).unwrap(),
        [ContourVisit {
            source_index: 2,
            entry_index: 0
        }]
    );
}

#[test]
fn rectangle_entry_and_winding_are_selected_from_exact_vertices() {
    let clockwise = [
        p(140.0, 140.0),
        p(100.0, 140.0),
        p(100.0, 100.0),
        p(140.0, 100.0),
        p(140.0, 140.0),
    ];
    let counterclockwise = [
        p(140.0, 140.0),
        p(140.0, 100.0),
        p(100.0, 100.0),
        p(100.0, 140.0),
        p(140.0, 140.0),
    ];
    for points in [&clockwise, &counterclockwise] {
        assert_eq!(
            plan_bucket(PlanningMode::Default, &[closed(8, points)]).unwrap(),
            [ContourVisit {
                source_index: 8,
                entry_index: 2
            }]
        );
    }
}

#[test]
fn duplicate_ids_and_bucket_cardinality_fail_at_boundary() {
    let a = [p(1.0, 1.0), p(2.0, 1.0)];
    assert_eq!(
        plan_bucket(PlanningMode::Default, &[line(7, &a), line(7, &a)]),
        Err(PlanningError::UnsupportedGeometry)
    );
    let many = vec![line(1, &a); 1000];
    assert_eq!(
        plan_bucket(PlanningMode::Default, &many),
        Err(PlanningError::ResourceLimit)
    );
    let within_limit: Vec<_> = (0..999).map(|source| line(source, &a)).collect();
    assert_eq!(
        plan_bucket(PlanningMode::Default, &within_limit)
            .unwrap()
            .len(),
        999
    );
}

#[test]
fn staged_closure_is_axiswise_inclusive_after_f32_subtraction() {
    let threshold = 0.001_f32;
    let above = f32::from_bits(threshold.to_bits() + 1);
    assert!(is_closed(&[p(0.0, 0.0), p(threshold, threshold)]));
    assert!(!is_closed(&[p(0.0, 0.0), p(above, 0.0)]));
    assert!(!is_closed(&[p(0.0, 0.0)]));
    assert!(is_closed(&[p(10_000.0, 0.0), p(10_000.001, 0.0)]));
    assert!(!is_closed(&[p(10_000.0, 0.0), p(10_000.002, 0.0)]));
}

#[test]
fn open_polyline_uses_final_endpoint_and_reverses_every_vertex() {
    let points = [p(10.0, 0.0), p(7.0, 2.0), p(4.0, 1.0), p(1.0, 0.0)];
    let visit = plan_bucket(PlanningMode::Default, &[line(5, &points)]).unwrap()[0];
    assert_eq!(visit.entry_index, 3);
    assert_eq!(
        traversal_indices(&points, visit.entry_index).unwrap(),
        [3, 2, 1, 0]
    );
    assert_eq!(traversal_indices(&points, 0).unwrap(), [0, 1, 2, 3]);
    assert_eq!(
        traversal_indices(&points, 1),
        Err(PlanningError::UnsupportedGeometry)
    );
}

#[test]
fn closed_search_reaches_vertices_beyond_rectangle_and_reconstructs_seam() {
    let hexagon = [
        p(10.0, 10.0),
        p(20.0, 10.0),
        p(25.0, 15.0),
        p(20.0, 20.0),
        p(1.0, 1.0),
        p(10.0, 10.0),
    ];
    let visit = plan_bucket(PlanningMode::Default, &[closed(8, &hexagon)]).unwrap()[0];
    assert_eq!(visit.entry_index, 4);
    assert_eq!(traversal_indices(&hexagon, 4).unwrap(), [4, 5, 1, 2, 3, 4]);
    let near_seam = [p(0.0005, 0.0), p(1.0, 0.0), p(1.0, 1.0), p(0.0, 0.0)];
    assert!(is_closed(&near_seam));
    assert_eq!(traversal_indices(&near_seam, 1).unwrap(), [1, 2, 3, 1]);
    assert_eq!(traversal_indices(&near_seam, 3).unwrap(), [3, 2, 1, 0]);
}

#[test]
fn inside_first_accepts_general_polygon_with_collapsed_individual_grid_chord() {
    let outer = [
        p(0.0, 0.0),
        p(0.0001, 0.0),
        p(20.0, 0.0),
        p(20.0, 20.0),
        p(0.0, 20.0),
        p(0.0, 0.0),
    ];
    let inner = [p(5.0, 5.0), p(10.0, 5.0), p(7.5, 10.0), p(5.0, 5.0)];
    assert_eq!(
        plan_bucket(
            PlanningMode::InsideFirst,
            &[closed(1, &outer), closed(2, &inner)]
        )
        .unwrap()
        .iter()
        .map(|v| v.source_index)
        .collect::<Vec<_>>(),
        [2, 1]
    );
}

#[test]
fn point_and_dda_caps_reject_atomically() {
    let short = [p(0.0, 0.0), p(1.0, 1.0)];
    let long = vec![p(0.0, 0.0); 65_538];
    assert_eq!(
        plan_bucket(PlanningMode::Default, &[line(1, &long)]),
        Err(PlanningError::ResourceLimit)
    );
    let large_valid: Vec<_> = (0..65_537).map(|i| p(i as f32 / 100.0, 0.0)).collect();
    let over_total: Vec<_> = (0..5)
        .map(|i| PlanningContour {
            source_index: i,
            points: &large_valid,
        })
        .collect();
    assert_eq!(
        plan_bucket(PlanningMode::Default, &over_total),
        Err(PlanningError::ResourceLimit)
    );
    let zigzag: Vec<_> = (0..10_000)
        .map(|i| {
            if i % 2 == 0 {
                p(0.0, 0.0)
            } else {
                p(100.0, 100.0)
            }
        })
        .collect();
    assert_eq!(
        plan_bucket(
            PlanningMode::InsideFirst,
            &[line(1, &zigzag), line(2, &short)]
        ),
        Err(PlanningError::ResourceLimit)
    );
}
