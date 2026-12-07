//! Clipping mask journey: an image clipped by an ellipse through the command
//! API, processed to the in-memory simulator. Only the inside burns.
use crate::air_tests::{action, finish, fixture, prepare, upload_preview};
use serde_json::json;

#[test]
fn a_masked_image_burns_only_inside_its_mask_on_the_simulator() {
    let (harness, handle, output, owner) = fixture("raster");
    let (x, y, w, h) = handle.document().shapes[0].bounds();
    let image = handle.document().shapes[0].id();
    action(
        &handle,
        "add_ellipse",
        // The image's top-left black block; its black line on the right stays out.
        json!({"x":x,"y":y,"width":w / 2.,"height":h / 2.}),
    );
    let mask = handle.document().shapes[1].id();
    let targets = json!([{"kind":"shape","id":image},{"kind":"shape","id":mask}]);
    action(
        &handle,
        "make_clipping_mask",
        json!({"targets":targets,"mask":mask}),
    );
    let prepared = prepare(&handle);
    let preview = upload_preview(&handle, &output, &prepared);
    let burns: Vec<_> = preview
        .segments
        .iter()
        .filter(|segment| segment.laser && segment.power > 0.)
        .collect();
    assert!(!burns.is_empty());
    // The scan rows sit on a 1/60 cm pitch; allow one pitch either side.
    let slack = 10. / 60. + 1e-6;
    for segment in burns {
        for [px, py] in [segment.from, segment.to] {
            assert!(
                px >= x - slack
                    && px <= x + w / 2. + slack
                    && py >= y - slack
                    && py <= y + h / 2. + slack,
                "burn at {px},{py} outside the mask"
            );
        }
    }
    let state = harness.operator(json!({"action":"query"})).unwrap();
    assert_eq!(state["state"]["status"], "WORK_PREPARED", "{state}");
    finish(harness, &owner);
}
