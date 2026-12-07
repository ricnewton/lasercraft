//! The read-only `measure` command: between points, and between shapes' bounds.
use lasercraft::{Controller, automation::run_action};
use serde_json::json;

#[test]
fn measure_reports_points_and_shape_centres_without_editing() {
    let mut c = Controller::new();
    let a = c.add_rectangle(10., 10., 20., 10.).unwrap();
    let b = c.add_rectangle(60., 50., 10., 20.).unwrap();
    let before = c.document().clone();

    let points = run_action(
        &mut c,
        "measure",
        json!({"from":{"x":10,"y":20},"to":{"x":13,"y":16}}),
    )
    .unwrap();
    assert_eq!(points["distance"], json!(5.));
    assert_eq!(
        (points["dx"].clone(), points["dy"].clone()),
        (json!(3.), json!(-4.))
    );
    assert!((points["angle_degrees"].as_f64().unwrap() - 53.130_102).abs() < 1e-5);
    assert!(points.get("gap").is_none());

    // Centres (20, 15) and (65, 60); clear space 30 mm across and 30 mm down.
    let shapes = run_action(&mut c, "measure", json!({"ids":[a,b]})).unwrap();
    assert_eq!(
        (shapes["dx"].clone(), shapes["dy"].clone()),
        (json!(45.), json!(45.))
    );
    assert!((shapes["distance"].as_f64().unwrap() - 45. * 2f64.sqrt()).abs() < 1e-9);
    assert_eq!(shapes["angle_degrees"], json!(-45.));
    assert_eq!(shapes["gap"], json!({"x":30.,"y":30.}));

    assert!(run_action(&mut c, "measure", json!({"ids":[a,999]})).is_err());
    assert!(run_action(&mut c, "measure", json!({"from":{"x":1,"y":2}})).is_err());
    assert_eq!(c.document(), &before);
}
