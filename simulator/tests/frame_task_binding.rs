//! Modelled simulator extension, not physical firmware parity. Independent
//! process/wire checks for task-bound frames and retained instruction sessions.
use crate::support::framing_client;

use framing_client::*;
use futures_util::StreamExt;
use serde_json::{Value, json};
use std::time::Duration;
use tokio::time::timeout;

const TASK: &str = "9F5C822E-2C17-4D36-BA98-BC8E8F374A01";

async fn mode_event(sim: &mut Simulator, token: &str) -> Value {
    timeout(Duration::from_secs(5), async {
        loop {
            let message = sim.ws.as_mut().unwrap().next().await.unwrap().unwrap();
            let bytes = message.into_data();
            let (kind, body) = unpack(&bytes);
            assert_eq!(kind, 4);
            let event: Value = serde_json::from_slice(body).unwrap();
            if event["url"] == "/work/mode" && event["data"]["type"] == token {
                return event["data"]["info"].clone();
            }
        }
    })
    .await
    .expect("missing work mode event")
}

#[tokio::test]
async fn bounded_frame_uuid_survives_start_finish_idle_and_retained_session() {
    let mut sim = Simulator::spawn_with_studio_events(true).await;
    sim.admitted().await;
    sim.transfer(
        "tmpFrame.gcode",
        &fixture("tests/fixtures/framing/square.gcode"),
        None,
        false,
    )
    .await;
    let mut config = json!({"gcodeType":"frame","fileType":"txt","zip":false,"taskId":TASK});
    let before = sim.status().await;
    for invalid in [
        Value::Null,
        json!(12),
        json!(""),
        json!("SIMULATOR-TASK"),
        json!("9f5c822e-2c17-3d36-ba98-bc8e8f374a01"),
        json!("9f5c822e-2c17-4d36-7a98-bc8e8f374a01"),
        json!(format!("{TASK}x")),
    ] {
        config["taskId"] = invalid;
        assert_ne!(
            code(
                &sim.instruction(
                    "PUT",
                    "/v1/processing/upload/config",
                    json!({}),
                    config.clone()
                )
                .await
            ),
            0
        );
        assert_eq!(sim.status().await, before);
    }
    config["taskId"] = json!(TASK);
    for (key, invalid) in [
        ("gcodeType", json!("combine")),
        ("fileType", json!("normal")),
        ("zip", json!(true)),
        ("filename", json!("tmp.gcode")),
        ("operate", json!("normal")),
    ] {
        let mut wrong = config.clone();
        wrong[key] = invalid;
        assert_ne!(
            code(
                &sim.instruction("PUT", "/v1/processing/upload/config", json!({}), wrong)
                    .await
            ),
            0
        );
        assert_eq!(sim.status().await, before);
    }
    assert_eq!(
        code(
            &sim.instruction("PUT", "/v1/processing/upload/config", json!({}), config)
                .await
        ),
        0
    );
    assert_eq!(sim.status().await["task_id"], TASK);
    let inspect =
        json!({"schema":"lasercraft.simulator.automatic-distance.v1","attempt_id":"after-frame"});
    let busy = sim.status().await;
    assert_ne!(
        code(
            &sim.instruction(
                "PUT",
                "/simulator/automatic-distance/v1",
                json!({"action":"inspect"}),
                inspect.clone()
            )
            .await
        ),
        0
    );
    assert_eq!(sim.status().await, busy);
    assert_eq!(sim.operator("start", json!({})).await["ok"], true);
    let started = mode_event(&mut sim, "WORK_STARTED").await;
    assert_eq!(started["taskId"], TASK);
    assert_eq!(started["mode"], "Work");
    assert_eq!(started["subMode"], "working");
    assert_eq!(
        sim.operator("advance", json!({"ms":120_000})).await["ok"],
        true
    );
    let finished = mode_event(&mut sim, "WORK_FINISHED").await;
    assert_eq!(finished["taskId"], TASK);
    assert_eq!(finished["mode"], "P_WORK_DONE");
    let idle = sim
        .instruction("GET", "/v1/device/runtime-infos", json!({}), json!({}))
        .await;
    assert_eq!(code(&idle), 0);
    assert_eq!(idle["data"]["curMode"]["mode"], "P_IDLE");
    assert_eq!(idle["data"]["curMode"]["taskId"], TASK);
    // Same instruction session remains live after natural completion and idle
    // polling; exact identity also persists in settings queries.
    let task = sim
        .instruction(
            "GET",
            "/v1/device/configs",
            json!({}),
            json!({"alias":"config","type":"user","kv":["taskId"]}),
        )
        .await;
    assert_eq!(code(&task), 0);
    assert_eq!(task["data"]["taskId"], TASK);
    assert_eq!(
        sim.operator("move", json!({"x":100,"y":80,"units":"mm"}))
            .await["ok"],
        true
    );
    for (action, extra) in [
        ("inspect", json!({})),
        ("attitude", json!({})),
        (
            "touch_move",
            json!({"target_mm":{"x":83.5,"y":80},"wait_time_ms":2000,"feed_mm_min":8400}),
        ),
        ("probe", json!({})),
        (
            "return_absolute",
            json!({"target_mm":{"x":100,"y":80},"wait_time_ms":1000,"feed_mm_min":8400}),
        ),
        ("status", json!({})),
    ] {
        let mut data = inspect.clone();
        data.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let reply = sim
            .instruction(
                "PUT",
                "/simulator/automatic-distance/v1",
                json!({"action":action}),
                data,
            )
            .await;
        assert_eq!(code(&reply), 0, "post-frame {action}: {reply}");
    }
    let measured = sim.status().await;
    assert!(measured["automatic_distance"].is_null());
    assert_eq!(measured["position_mm"], json!({"X":100.0,"Y":80.0}));
    assert_eq!(measured["task_id"], TASK);
    sim.close().await;
}
