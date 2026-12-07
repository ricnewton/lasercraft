//! Frozen source-derived writes; acknowledgements/durability are modelled.
use lasercraft_simulator::model::Machine;
use serde_json::{Value, json};

use crate::support::framing_client;

#[tokio::test]
async fn paired_timeout_write_and_refusal_round_trip_over_retained_socket() {
    let mut simulator = framing_client::Simulator::spawn().await;
    simulator.admitted().await;
    let write = request(2);
    let id = simulator.next_id;
    let reply = simulator
        .instruction(
            "PUT",
            "/v1/device/configs",
            json!({}),
            write["data"].clone(),
        )
        .await;
    assert_eq!(framing_client::code(&reply), 0);
    assert_eq!(reply["transactionId"], id);
    let corpus: Value =
        serde_json::from_str(include_str!("fixtures/device-info-settings/corpus.json")).unwrap();
    let read_data = corpus["cases"][1]["request"]["data"].clone();
    let before = simulator
        .instruction("GET", "/v1/device/configs", json!({}), read_data.clone())
        .await;
    assert_eq!(framing_client::code(&before), 0);
    assert_eq!(before["data"]["purifierTimeout"], 45);
    assert_eq!(before["data"]["EXTPurifierTimeout"], 45);
    let mut invalid = write["data"].clone();
    invalid["kv"]["EXTPurifierTimeout"] = json!(46);
    let refused = simulator
        .instruction("PUT", "/v1/device/configs", json!({}), invalid)
        .await;
    assert_ne!(framing_client::code(&refused), 0);
    let after = simulator
        .instruction("GET", "/v1/device/configs", json!({}), read_data)
        .await;
    assert_eq!(framing_client::code(&after), 0);
    assert_eq!(after["data"], before["data"]);
}

fn request(index: usize) -> Value {
    let corpus: Value =
        serde_json::from_str(include_str!("fixtures/device-settings-writes/corpus.json")).unwrap();
    let mut request = corpus["cases"][index]["request"].clone();
    request["transactionId"] = json!(1);
    request["timestamp"] = json!(1);
    request
}
fn send(machine: &mut Machine, request: &Value, admitted: bool) -> Result<Value, String> {
    machine.instruction(request, admitted, &("settings-writes".into(), 1), false)
}
fn read(machine: &mut Machine) -> Value {
    let corpus: Value =
        serde_json::from_str(include_str!("fixtures/device-info-settings/corpus.json")).unwrap();
    let mut request = corpus["cases"][1]["request"].clone();
    request["transactionId"] = json!(2);
    request["timestamp"] = json!(1);
    send(machine, &request, true).unwrap()
}
fn refuses(machine: &mut Machine, request: &Value, admitted: bool) {
    let before = machine.state.clone();
    let snapshot = machine.snapshot();
    assert!(send(machine, request, admitted).is_err(), "{request}");
    assert_eq!(machine.state, before);
    assert_eq!(machine.snapshot(), snapshot);
}

#[test]
fn frozen_writes_change_only_intended_state_and_read_back_until_reset() {
    let mut machine = Machine::new("127.0.0.1");
    assert_eq!(machine.snapshot()["purifier_timeout_seconds"], 30);
    let mut expected = machine.state.clone();
    for index in 0..3 {
        assert_eq!(
            send(&mut machine, &request(index), true).unwrap(),
            json!({})
        );
        match index {
            0 => expected["air_assist"]["cut"] = json!(2),
            1 => expected["air_assist"]["score"] = json!(3),
            _ => expected["purifier_timeout_seconds"] = json!(45),
        }
        assert_eq!(machine.state, expected);
        assert_eq!(
            machine.snapshot()["purifier_timeout_seconds"],
            expected["purifier_timeout_seconds"]
        );
        let observed = read(&mut machine);
        assert_eq!(observed["airassistCut"], expected["air_assist"]["cut"]);
        assert_eq!(observed["airassistGrave"], expected["air_assist"]["score"]);
        assert_eq!(
            observed["purifierTimeout"],
            expected["purifier_timeout_seconds"]
        );
        assert_eq!(
            observed["EXTPurifierTimeout"],
            expected["purifier_timeout_seconds"]
        );
        assert_eq!(machine.state, expected);
    }
    for seconds in [1, 600] {
        let mut r = request(2);
        r["data"]["kv"] = json!({"purifierTimeout":seconds,"EXTPurifierTimeout":seconds});
        send(&mut machine, &r, true).unwrap();
        assert_eq!(read(&mut machine)["purifierTimeout"], seconds);
    }
    for level in [0, 4] {
        for (index, key) in [(0, "airassistCut"), (1, "airassistGrave")] {
            let mut r = request(index);
            r["data"]["kv"][key] = json!(level);
            send(&mut machine, &r, true).unwrap();
            assert_eq!(read(&mut machine)[key], level);
        }
    }
    machine.reset();
    let observed = read(&mut machine);
    assert_eq!(observed["purifierTimeout"], 30);
    assert_eq!(observed["EXTPurifierTimeout"], 30);
}

#[test]
fn malformed_timeout_and_air_writes_are_atomic_refusals() {
    let mut machine = Machine::new("127.0.0.1");
    let base = request(2);
    let mut mutations = Vec::new();
    for value in [
        json!(-1),
        json!(0),
        json!(601),
        json!(1.5),
        json!("45"),
        Value::Null,
        json!(true),
    ] {
        let mut r = base.clone();
        r["data"]["kv"] = json!({"purifierTimeout":value,"EXTPurifierTimeout":value});
        mutations.push(r);
    }
    for kv in [
        json!({"purifierTimeout":45}),
        json!({"EXTPurifierTimeout":45}),
        json!({"purifierTimeout":45,"EXTPurifierTimeout":46}),
        json!({"purifierTimeout":45,"EXTPurifierTimeout":45,"extra":1}),
        json!({"airassistCut":2,"airassistGrave":3}),
        json!({"fillLightBrightness":50}),
        json!([]),
        Value::Null,
    ] {
        let mut r = base.clone();
        r["data"]["kv"] = kv;
        mutations.push(r);
    }
    for (key, value) in [
        ("method", json!("POST")),
        ("method", json!("GET")),
        ("params", json!({"extra":1})),
        ("params", Value::Null),
        ("transactionId", json!(65501)),
    ] {
        let mut r = base.clone();
        r[key] = value;
        mutations.push(r);
    }
    for field in ["alias", "type", "kv"] {
        let mut r = base.clone();
        r["data"].as_object_mut().unwrap().remove(field);
        mutations.push(r);
    }
    for field in ["alias", "type", "extra"] {
        let mut r = base.clone();
        r["data"][field] = json!("wrong");
        mutations.push(r);
    }
    for value in [
        json!(-1),
        json!(5),
        json!(1.5),
        json!("2"),
        Value::Null,
        json!(false),
    ] {
        let mut r = request(0);
        r["data"]["kv"]["airassistCut"] = value;
        mutations.push(r);
    }
    for r in mutations {
        refuses(&mut machine, &r, true);
    }
    refuses(&mut machine, &base, false);
}

#[test]
fn timeout_write_preserves_existing_operation_and_owner_reservations() {
    for state in ["WORK_STARTED", "WORK_PAUSED", "WORK_PREPARED"] {
        let mut machine = Machine::new("127.0.0.1");
        machine.state["status"] = json!(state);
        refuses(&mut machine, &request(2), true);
    }
    for field in ["marking", "automatic_distance", "firmware_plan"] {
        let mut machine = Machine::new("127.0.0.1");
        machine.state[field] = json!({"owner":["other",2]});
        refuses(&mut machine, &request(2), true);
    }
    let mut machine = Machine::new("127.0.0.1");
    machine.state["status"] = json!("WORK_FINISHED");
    machine.state["transfer"] = json!({"phase":"configured","owner":["other",2]});
    refuses(&mut machine, &request(2), true);
}

fn aggregate_data() -> Value {
    let corpus: Value =
        serde_json::from_str(include_str!("fixtures/device-info-settings/corpus.json")).unwrap();
    corpus["cases"][1]["request"]["data"].clone()
}
async fn raw_settings(simulator: &mut framing_client::Simulator, method: &str, data: Value) {
    use futures_util::SinkExt;
    let request = json!({"method":method,"url":"/v1/device/configs","params":{},"data":data,
        "timestamp":1700000000123_u64,"transactionId":simulator.next_id});
    simulator.next_id += 1;
    simulator
        .ws
        .as_mut()
        .unwrap()
        .send(tokio_tungstenite::tungstenite::Message::Binary(
            framing_client::wire(4, &serde_json::to_vec(&request).unwrap()).into(),
        ))
        .await
        .unwrap();
}
async fn next_response(simulator: &mut framing_client::Simulator) -> Value {
    use futures_util::StreamExt;
    use tokio_tungstenite::tungstenite::Message;
    loop {
        match simulator
            .ws
            .as_mut()
            .unwrap()
            .next()
            .await
            .expect("socket closed")
            .unwrap()
        {
            Message::Binary(bytes) => {
                let (_, body) = framing_client::unpack(&bytes);
                let value: Value = serde_json::from_slice(body).unwrap();
                if value["type"] == "response" {
                    return value;
                }
                assert_eq!(value["type"], "event");
            }
            Message::Ping(_) | Message::Pong(_) => {}
            other => panic!("unexpected held socket message: {other:?}"),
        }
    }
}
async fn wait_phase(simulator: &framing_client::Simulator, phase: &str) -> Value {
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        loop {
            let state = simulator.operator("query", json!({})).await["state"].clone();
            if state["settings_fault"]["phase"] == phase {
                return state;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap()
}
async fn assert_closed_without_ack(simulator: &mut framing_client::Simulator, seconds: u64) {
    use futures_util::StreamExt;
    use tokio_tungstenite::tungstenite::Message;
    tokio::time::timeout(std::time::Duration::from_secs(seconds), async {
        loop {
            match simulator.ws.as_mut().unwrap().next().await {
                Some(Ok(Message::Binary(bytes))) => {
                    let (_, body) = framing_client::unpack(&bytes);
                    let value: Value = serde_json::from_slice(body).unwrap();
                    assert_eq!(value["type"], "event", "unexpected ACK: {value}");
                }
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                other => panic!("unexpected close message: {other:?}"),
            }
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn settings_faults_survive_preflight_and_invalid_write_and_are_one_shot() {
    let mut simulator = framing_client::Simulator::spawn().await;
    assert_eq!(
        simulator
            .operator("settings_fault", json!({"kind":"refuse_write"}))
            .await["ok"],
        false
    );
    simulator.admitted().await;
    let armed = simulator
        .operator("settings_fault", json!({"kind":"refuse_write"}))
        .await;
    assert_eq!(armed["ok"], true);
    assert_eq!(
        simulator.operator("fault", json!({"kind":"refuse"})).await["ok"],
        false
    );
    assert_eq!(
        simulator
            .operator("settings_fault", json!({"kind":"hold_write_ack"}))
            .await["ok"],
        false
    );
    assert_eq!(
        simulator
            .instruction("GET", "/v1/device/configs", json!({}), aggregate_data())
            .await["code"],
        0
    );
    let mut invalid = request(2)["data"].clone();
    invalid["kv"]["EXTPurifierTimeout"] = json!(46);
    assert_ne!(
        simulator
            .instruction("PUT", "/v1/device/configs", json!({}), invalid)
            .await["code"],
        0
    );
    assert_eq!(
        simulator.operator("query", json!({})).await["state"]["settings_fault"],
        armed["settings_fault"]
    );
    assert_ne!(
        simulator
            .instruction(
                "PUT",
                "/v1/device/configs",
                json!({}),
                request(2)["data"].clone()
            )
            .await["code"],
        0
    );
    let state = simulator.operator("query", json!({})).await["state"].clone();
    assert_eq!(state["purifier_timeout_seconds"], 30);
    assert!(state["settings_fault"].is_null());
    assert_eq!(
        simulator
            .instruction(
                "PUT",
                "/v1/device/configs",
                json!({}),
                request(2)["data"].clone()
            )
            .await["code"],
        0
    );
    assert_eq!(
        simulator.operator("query", json!({})).await["state"]["purifier_timeout_seconds"],
        45
    );
}

#[tokio::test]
async fn settings_disconnect_faults_target_write_and_post_ack_readback() {
    for kind in ["disconnect_after_write", "disconnect_readback"] {
        let mut simulator = framing_client::Simulator::spawn().await;
        simulator.admitted().await;
        assert_eq!(
            simulator
                .operator("settings_fault", json!({"kind":kind}))
                .await["ok"],
            true
        );
        assert_eq!(
            simulator
                .instruction("GET", "/v1/device/configs", json!({}), aggregate_data())
                .await["code"],
            0
        );
        if kind == "disconnect_readback" {
            assert_eq!(
                simulator
                    .instruction(
                        "PUT",
                        "/v1/device/configs",
                        json!({}),
                        request(2)["data"].clone()
                    )
                    .await["code"],
                0
            );
            assert_eq!(
                simulator.operator("query", json!({})).await["state"]["settings_fault"]["phase"],
                "readback"
            );
            raw_settings(&mut simulator, "GET", aggregate_data()).await;
        } else {
            raw_settings(&mut simulator, "PUT", request(2)["data"].clone()).await;
        }
        assert_closed_without_ack(&mut simulator, 2).await;
        let state = simulator.operator("query", json!({})).await["state"].clone();
        assert_eq!(state["purifier_timeout_seconds"], 45);
        assert!(state["settings_fault"].is_null());
    }
}

#[tokio::test]
async fn settings_hold_release_timeout_and_retirement_are_bounded() {
    let mut simulator = framing_client::Simulator::spawn().await;
    simulator.admitted().await;
    let armed = simulator
        .operator("settings_fault", json!({"kind":"hold_write_ack"}))
        .await;
    let token = armed["settings_fault"]["token"].as_u64().unwrap();
    raw_settings(&mut simulator, "PUT", request(2)["data"].clone()).await;
    assert_eq!(
        wait_phase(&simulator, "holding").await["purifier_timeout_seconds"],
        45
    );
    assert!(
        tokio::time::timeout(
            std::time::Duration::from_millis(50),
            next_response(&mut simulator)
        )
        .await
        .is_err()
    );
    assert_eq!(
        simulator
            .operator("settings_release", json!({"token":token+1}))
            .await["ok"],
        false
    );
    assert_eq!(
        simulator
            .operator("settings_release", json!({"token":token}))
            .await["ok"],
        true
    );
    let reply = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        next_response(&mut simulator),
    )
    .await
    .unwrap();
    assert_eq!(reply["code"], 0);
    assert_eq!(
        simulator
            .operator("settings_release", json!({"token":token}))
            .await["ok"],
        false
    );
    simulator
        .operator("settings_fault", json!({"kind":"hold_write_ack"}))
        .await;
    raw_settings(&mut simulator, "PUT", request(2)["data"].clone()).await;
    wait_phase(&simulator, "holding").await;
    assert_closed_without_ack(&mut simulator, 7).await;
    assert!(simulator.operator("query", json!({})).await["state"]["settings_fault"].is_null());
    simulator.ws.take();
    simulator.admitted().await;
    assert_eq!(
        simulator
            .operator("settings_release", json!({"token":token}))
            .await["ok"],
        false
    );
    simulator
        .operator("settings_fault", json!({"kind":"hold_write_ack"}))
        .await;
    raw_settings(&mut simulator, "PUT", request(2)["data"].clone()).await;
    let held = wait_phase(&simulator, "holding").await;
    simulator.ws.take();
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert_eq!(
        simulator
            .operator(
                "settings_release",
                json!({"token":held["settings_fault"]["token"]})
            )
            .await["ok"],
        false
    );
    assert!(simulator.operator("query", json!({})).await["state"]["settings_fault"].is_null());
    simulator.admitted().await;
    simulator
        .operator("settings_fault", json!({"kind":"hold_write_ack"}))
        .await;
    raw_settings(&mut simulator, "PUT", request(2)["data"].clone()).await;
    let held = wait_phase(&simulator, "holding").await;
    let reset = simulator.operator("reset", json!({})).await;
    assert_eq!(reset["ok"], true);
    assert_eq!(reset["state"]["purifier_timeout_seconds"], 30);
    assert!(reset["state"]["settings_fault"].is_null());
    assert_eq!(
        simulator
            .operator(
                "settings_release",
                json!({"token":held["settings_fault"]["token"]})
            )
            .await["ok"],
        false
    );
}

#[tokio::test]
async fn settings_fault_unresponsive_peer_retires_and_shutdown_discards_gate() {
    let mut simulator = framing_client::Simulator::spawn().await;
    simulator.admitted().await;
    simulator
        .operator("settings_fault", json!({"kind":"disconnect_after_write"}))
        .await;
    raw_settings(&mut simulator, "PUT", request(2)["data"].clone()).await;
    // Keep the socket alive without polling: no WebSocket close acknowledgement is sent.
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let trace =
                std::fs::read_to_string(simulator.out.join("trace.jsonl")).unwrap_or_default();
            if trace
                .lines()
                .filter_map(|line| serde_json::from_str::<Value>(line).ok())
                .any(|event| event["kind"] == "disconnect" && event["role"] == "instruction")
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    let _unresponsive_old_socket = simulator.ws.take();
    simulator.admitted().await;
    assert_eq!(
        simulator
            .operator("settings_fault", json!({"kind":"hold_write_ack"}))
            .await["ok"],
        true
    );
    assert_eq!(simulator.operator("shutdown", json!({})).await["ok"], true);
    let result = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            if let Ok(bytes) = std::fs::read(simulator.out.join("result.json"))
                && let Ok(result) = serde_json::from_slice::<Value>(&bytes)
            {
                break result;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    assert!(result["settings_fault"].is_null());
    assert_eq!(result["purifier_timeout_seconds"], 45);
}
