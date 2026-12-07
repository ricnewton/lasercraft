//! Independent frozen original-consumer corpus; no production app dependency.
use lasercraft_simulator::model::Machine;
use serde_json::{Value, json};

fn corpus() -> Value {
    serde_json::from_str(include_str!("fixtures/device-info-settings/corpus.json")).unwrap()
}
fn envelope(request: &Value) -> Value {
    let mut request = request.clone();
    request["transactionId"] = json!(1);
    request["timestamp"] = json!(1);
    request
}
fn read(machine: &mut Machine, request: &Value, admitted: bool) -> Result<Value, String> {
    machine.instruction(request, admitted, &("settings-test".into(), 1), false)
}

#[test]
fn frozen_device_info_reads_match_and_leave_full_model_unchanged() {
    let mut machine = Machine::new("127.0.0.1");
    let corpus = corpus();
    let before = machine.state.clone();
    let snapshot = machine.snapshot();
    for case in corpus["cases"].as_array().unwrap() {
        let request = envelope(&case["request"]);
        assert!(read(&mut machine, &request, false).is_err());
        for _ in 0..2 {
            assert_eq!(
                read(&mut machine, &request, true).unwrap(),
                case["response"]
            );
            assert_eq!(machine.state, before);
            assert_eq!(machine.snapshot(), snapshot);
        }
    }
}

#[test]
fn settings_share_air_assist_and_task_state_including_zero() {
    let mut machine = Machine::new("127.0.0.1");
    let request = envelope(&corpus()["cases"][1]["request"]);
    machine
        .operator(&json!({"action":"air_assist","state":"off","cut":0,"score":3}))
        .unwrap();
    // Model setup only: no claim that a protocol transfer was performed here.
    machine.state["transfer"] = json!({"phase":"configured","task_id":"SETTINGS-TASK"});
    machine.state["status"] = json!("WORK_PAUSED");
    let before = machine.state.clone();
    let settings = read(&mut machine, &request, true).unwrap();
    let mut pair = request.clone();
    pair["data"]["kv"] = json!(["airassistCut", "airassistGrave"]);
    let narrow = read(&mut machine, &pair, true).unwrap();
    assert_eq!(settings["airassistCut"], 0);
    assert_eq!(settings["airassistGrave"], 3);
    assert_eq!(settings["airassistCut"], narrow["airassistCut"]);
    assert_eq!(settings["airassistGrave"], narrow["airassistGrave"]);
    pair["data"]["kv"] = json!(["taskId"]);
    assert_eq!(settings["taskId"], "SETTINGS-TASK");
    assert_eq!(
        settings["taskId"],
        read(&mut machine, &pair, true).unwrap()["taskId"]
    );
    assert_eq!(machine.state, before);
    machine.reset();
    assert_eq!(
        read(&mut machine, &request, true).unwrap(),
        corpus()["cases"][1]["response"]
    );
}

#[test]
fn malformed_device_info_reads_and_unknown_writes_are_atomic_refusals() {
    let mut machine = Machine::new("127.0.0.1");
    let before = machine.state.clone();
    for case in corpus()["cases"].as_array().unwrap() {
        let base = envelope(&case["request"]);
        let mut mutations = Vec::new();
        for method in ["POST", "PUT", "DELETE"] {
            let mut r = base.clone();
            r["method"] = json!(method);
            mutations.push(r);
        }
        for (key, value) in [
            ("params", json!({"extra":1})),
            ("params", Value::Null),
            ("data", json!({"extra":1})),
            ("data", Value::Null),
            ("transactionId", json!(65501)),
            ("timestamp", json!(-1)),
        ] {
            let mut r = base.clone();
            r[key] = value;
            mutations.push(r);
        }
        let mut extra = base.clone();
        extra["extra"] = json!(1);
        mutations.push(extra);
        if base["url"] == "/v1/device/configs" {
            for field in ["alias", "type", "kv"] {
                let mut r = base.clone();
                r["data"].as_object_mut().unwrap().remove(field);
                mutations.push(r);
            }
            let mut r = base.clone();
            r["data"]["extra"] = json!(1);
            mutations.push(r);
            let mut r = base.clone();
            r["data"]["kv"].as_array_mut().unwrap().reverse();
            mutations.push(r);
            let mut r = base.clone();
            r["data"]["kv"][0] = json!("unknown");
            mutations.push(r);
            let mut r = base.clone();
            r["data"]["kv"][0] = json!("purifierTimeout");
            mutations.push(r);
            for value in [json!("config-other"), json!(false)] {
                let mut r = base.clone();
                r["data"]["alias"] = value;
                mutations.push(r);
            }
            let mut r = base.clone();
            r["method"] = json!("PUT");
            r["data"]["kv"] = json!({"fillLightBrightness":100});
            mutations.push(r);
        }
        for request in mutations {
            assert!(read(&mut machine, &request, true).is_err(), "{request}");
            assert_eq!(machine.state, before);
        }
    }
}
