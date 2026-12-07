//! Snapping through the shared commands: `snap_position` over the CLI, and the
//! snapping toggle and ruler guides as session preferences.
use lasercraft::session::SessionOwner;
use serde_json::json;

use crate::support::adapters::invoke;

#[test]
fn cli_snaps_a_dragged_box_to_objects_guides_and_the_grid() {
    let snap =
        |arguments: serde_json::Value| json!({"action":"snap_position","arguments":arguments});
    let messages = [
        json!({"action":"add_rectangle","arguments":{"x":91.04,"y":150,"width":20,"height":20}}),
        json!({"action":"add_rectangle","arguments":{"x":20,"y":20,"width":8,"height":10}}),
        // Studio's drag table at 4 px of 0.34 mm: 1.36 mm snaps, 1.70 mm does not.
        snap(
            json!({"targets":[{"kind":"shape","id":2}],"x":89.68,"y":20,"width":8,"height":10,"tolerance_mm":1.36}),
        ),
        snap(
            json!({"targets":[{"kind":"shape","id":2}],"x":89.34,"y":20,"width":8,"height":10,"tolerance_mm":1.36}),
        ),
        // A point snaps to a guide, and to the grid where nothing else is near.
        snap(json!({"x":64.8,"y":200.4,"tolerance_mm":0.5,"grid_mm":5,
            "guides":[{"orientation":"horizontal","position":200}]})),
        // The moving rectangle never snaps to itself.
        snap(
            json!({"targets":[{"kind":"shape","id":2}],"x":20.3,"y":20.3,"width":8,"height":10,"tolerance_mm":1}),
        ),
        snap(json!({"x":1,"y":1,"tolerance_mm":-1})),
        json!({"action":"document"}),
    ];
    let r = invoke(env!("CARGO_BIN_EXE_lasercraft-cli"), &["stream"], &messages);
    let result = |i: usize| &r[i]["result"];
    assert!(
        (result(2)["x"].as_f64().unwrap() - 91.04).abs() < 1e-9,
        "{r:?}"
    );
    assert_eq!(result(2)["lines"][0]["orientation"], "vertical");
    assert_eq!(result(3)["delta_x"], 0.0);
    assert_eq!(result(3)["lines"], json!([]));
    assert_eq!(
        (result(4)["x"].as_f64(), result(4)["y"].as_f64()),
        (Some(65.), Some(200.))
    );
    assert_eq!(
        (result(5)["delta_x"].as_f64(), result(5)["delta_y"].as_f64()),
        (Some(0.), Some(0.))
    );
    assert_eq!(r[6]["ok"], false);
    assert_eq!(r[6]["code"], "invalid_arguments");
    // Reading never edits.
    assert_eq!(result(7)["document"]["shapes"].as_array().unwrap().len(), 2);
}

#[test]
fn snapping_persists_and_guides_stay_in_the_session() {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "snapping-{}-{:x}",
        std::process::id(),
        rand::random::<u64>()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("preferences.json");
    let owner = SessionOwner::new_with_preferences(path.clone()).unwrap();
    let handle = owner.client();
    let preferences = handle.preferences();
    assert!(preferences.snapping.objects && !preferences.snapping.grid);
    assert!(preferences.guides.is_empty());
    let act = |name: &str, arguments: serde_json::Value| {
        let reply = handle.action(name, arguments, false);
        assert!(reply.ok, "{name}: {reply:?}");
        reply.result.unwrap()
    };
    let result = act("set_snapping", json!({"objects": false, "grid": true}));
    assert_eq!(result["snapping"], json!({"objects": false, "grid": true}));
    assert_eq!(
        act("set_appearance", json!({"appearance": "dark"}))["appearance"],
        "dark"
    );
    let guides = json!([{"orientation":"vertical","position":12.5},{"orientation":"horizontal","position":40.0}]);
    assert_eq!(
        act("set_guides", json!({"guides": guides}))["guides"],
        guides
    );
    assert_eq!(act("application_preferences", json!({}))["guides"], guides);
    let refused = handle.action(
        "set_guides",
        json!({"guides":[{"orientation":"diagonal","position":1}]}),
        false,
    );
    assert!(!refused.ok);
    // The design is untouched: guides are never objects.
    assert!(handle.document().shapes.is_empty());
    drop(owner);
    // A new session keeps the toggle and starts without guides, as Studio does.
    let restarted = SessionOwner::new_with_preferences(path).unwrap();
    let preferences = restarted.client().preferences();
    assert!(!preferences.snapping.objects && preferences.snapping.grid);
    assert!(preferences.guides.is_empty());
    assert_eq!(
        preferences.appearance,
        lasercraft::app_preferences::Appearance::Dark
    );
    drop(restarted);
    std::fs::remove_dir_all(dir).unwrap();
}
