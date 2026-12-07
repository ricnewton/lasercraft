//! Smart nesting journey: two triangles and a square nested compactly into a
//! small area through the command API, processed to the in-memory simulator.
//! Every burn lands inside the area, half the spacing in from its edges.
use crate::air_tests::{action, finish, fixture, prepare, upload_preview};
use serde_json::json;

#[test]
fn compact_nesting_burns_every_part_inside_the_nesting_area_on_the_simulator() {
    let (harness, handle, output, owner) = fixture("score");
    for x in [100., 200.] {
        action(
            &handle,
            "add_path",
            json!({"points":[{"x":x,"y":150},{"x":x + 40.,"y":150},{"x":x,"y":190},{"x":x,"y":150}]}),
        );
    }
    let targets: Vec<_> = handle
        .document()
        .shapes
        .iter()
        .map(|shape| json!({"kind":"shape","id":shape.id()}))
        .collect();
    let reply = handle.action(
        "nest_targets",
        json!({"targets":targets,"area":{"x":30,"y":40,"width":50,"height":50},"mode":"compact","rotate":true}),
        false,
    );
    assert!(reply.ok, "{reply:?}");
    assert_eq!(reply.result.unwrap()["unplaced"], json!([]));
    let prepared = prepare(&handle);
    let preview = upload_preview(&handle, &output, &prepared);
    let burns: Vec<_> = preview
        .segments
        .iter()
        .filter(|segment| segment.laser && segment.power > 0.)
        .collect();
    assert!(!burns.is_empty());
    // The two triangles (40 mm legs) and the 2 mm square need the three
    // outlines: their boxes would not fit 50 × 50 together.
    let (mut left, mut right) = (f64::MAX, f64::MIN);
    for segment in burns {
        for [x, y] in [segment.from, segment.to] {
            assert!(
                (30.5 - 1e-3..=79.5 + 1e-3).contains(&x)
                    && (40.5 - 1e-3..=89.5 + 1e-3).contains(&y),
                "burn at {x},{y} outside the nesting area"
            );
            (left, right) = (left.min(x), right.max(x));
        }
    }
    assert!(right - left > 40., "{left}..{right}");
    let state = harness.operator(json!({"action":"query"})).unwrap();
    assert_eq!(state["state"]["status"], "WORK_PREPARED", "{state}");
    finish(harness, &owner);
}
