//! PBR01-04 finite public Session gaps; existing elapsed/shape corpus stays separate.
use super::*;
fn binding() {
    use sha2::{Digest, Sha256};
    record(
        "boundary_source",
        json!({"source_sha256":format!("{:x}",Sha256::digest(include_bytes!("boundaries.rs")))}),
    );
}
fn unchanged_control_refusal(s: &SessionHandle, command: Value, code: &str) {
    let before = get(s);
    let editor = s.editor_snapshot();
    let reply = action(
        s,
        "control_prepared_preview",
        json!({"expected_generation":before["generation"],"expected_control_revision":before["control_revision"],"command":command}),
        true,
    );
    record(
        "boundary_control_refusal",
        json!({"command":command,"before":before,"reply":reply,"after":get(s),"editor_before":editor,"editor_after":s.editor_snapshot()}),
    );
    refused(reply, code);
    assert_eq!(get(s), before);
    assert_eq!(s.editor_snapshot(), editor);
}
#[test]
fn malformed_get_and_invalid_seek_or_mode_preserve_viewer_then_valid_controls_recover() {
    binding();
    let (owner, s) = fixture();
    let clock = Clock::new();
    let current = begin(&s, clock);
    let editor = s.editor_snapshot();
    for arguments in [json!({"unexpected":true}), json!(1), json!([])] {
        let reply = action(&s, "get_prepared_preview", arguments.clone(), false);
        record(
            "malformed_get",
            json!({"arguments":arguments,"reply":reply,"expected":current}),
        );
        refused(reply, "invalid_arguments");
        assert_eq!(get(&s), current);
        assert_eq!(s.editor_snapshot(), editor);
    }
    assert_eq!(
        ok(action(&s, "get_prepared_preview", Value::Null, false))["prepared_preview"],
        current
    );
    for c in [
        json!({"kind":"play"}),
        json!({"kind":"pause"}),
        json!({"kind":"seek","distance_mm":1.}),
        json!({"kind":"set_speed","multiplier":1.}),
        json!({"kind":"set_trajectory","visible":true}),
    ] {
        unchanged_control_refusal(&s, c, "invalid_preview_mode");
    }
    let mut path = command(&s, "show_path");
    checkpoint(&path, 0., 0., 0., false);
    for (value, code) in [
        (json!(-1.), "validation_error"),
        (json!(140.001), "validation_error"),
        (Value::Null, "invalid_arguments"),
        (json!("NaN"), "invalid_arguments"),
        (json!("Infinity"), "invalid_arguments"),
    ] {
        unchanged_control_refusal(&s, json!({"kind":"seek","distance_mm":value}), code);
        path = control(&s, &path, json!({"kind":"seek","distance_mm":0.}));
        checkpoint(&path, 0., 0., 0., false);
    }
    let end = control(&s, &path, json!({"kind":"seek","distance_mm":140.}));
    checkpoint(&end, 140., 0., 0., false);
    let recovered = control(&s, &end, json!({"kind":"seek","distance_mm":15.}));
    checkpoint(&recovered, 15., 15., 0., false);
    assert_eq!(s.editor_snapshot(), editor);
    command(&s, "close");
    assert!(get(&s).is_null());
    owner.shutdown(lasercraft::session::SHUTDOWN_LIMIT).unwrap();
}
#[test]
fn literal_nine_serialized_speeds_preserve_other_viewer_fields_and_noop_revision() {
    binding();
    let (owner, s) = fixture();
    begin(&s, Clock::new());
    let editor = s.editor_snapshot();
    let mut previous = command(&s, "show_path");
    for speed in [0.1, 0.2, 0.5, 1., 2., 5., 10., 20., 40.] {
        let actual = control(
            &s,
            &previous,
            json!({"kind":"set_speed","multiplier":speed}),
        );
        let mut expected = previous.clone();
        expected["speed_multiplier"] = json!(speed);
        expected["control_revision"] = json!(previous["control_revision"].as_u64().unwrap() + 1);
        record(
            "literal_serialized_speed",
            json!({"before":previous,"literal_speed":speed,"expected":expected,"actual":actual}),
        );
        assert_eq!(actual, expected);
        assert_eq!(get(&s), actual);
        checkpoint(&actual, 0., 0., 0., false);
        assert_eq!(s.editor_snapshot(), editor);
        previous = actual;
    }
    assert_eq!(
        control(&s, &previous, json!({"kind":"set_speed","multiplier":40.})),
        previous
    );
    command(&s, "close");
    owner.shutdown(lasercraft::session::SHUTDOWN_LIMIT).unwrap();
}
#[test]
fn new_typed_and_serialized_begin_after_owner_drop_replace_clock_and_remain_controllable() {
    binding();
    let (owner, s) = fixture();
    let editor = s.editor_snapshot();
    let old = Clock::new();
    let old_weak = Arc::downgrade(&old);
    let previous = begin(&s, old.clone());
    drop(old);
    drop(owner);
    assert!(old_weak.upgrade().is_some());
    let next = Clock::new();
    let next_weak = Arc::downgrade(&next);
    let fresh = begin(&s, next.clone());
    assert!(old_weak.upgrade().is_none());
    assert_ne!(fresh["generation"], previous["generation"]);
    assert_eq!(fresh["gcode_sha256"], previous["gcode_sha256"]);
    checkpoint(&fresh, 0., 0., 0., false);
    let path = command(&s, "show_path");
    let speed = control(&s, &path, json!({"kind":"set_speed","multiplier":1.}));
    control(&s, &speed, json!({"kind":"play"}));
    next.advance(250);
    checkpoint(&get(&s), 15., 15., 0., true);
    drop(next);
    assert!(next_weak.upgrade().is_some());
    command(&s, "close");
    assert!(next_weak.upgrade().is_none());
    let system = ok(action(
        &s,
        "begin_prepared_preview",
        json!({"context":context()}),
        true,
    ))["prepared_preview"]
        .clone();
    checkpoint(&system, 0., 0., 0., false);
    assert_eq!(system["gcode_sha256"], fresh["gcode_sha256"]);
    assert_ne!(system["generation"], fresh["generation"]);
    command(&s, "show_path");
    command(&s, "close");
    assert!(get(&s).is_null());
    assert_eq!(s.editor_snapshot(), editor);
    record(
        "new_begin_after_owner_drop",
        json!({"previous":previous,"typed_fresh":fresh,"serialized_system":system,"old_clock_released":true,"new_clock_released_after_close":true,"scope":"NewBeginafterOwnerDrop via typedprovider and serializedSystem, literal140mm/15mm timeline; no worker/deviceclock or native proof."}),
    );
}
