//! Real-process repeat-job ownership and playback regression. Wire requests,
//! ZIP contents, and state assertions are independent of simulator internals.
use crate::support::framing_client;
use crate::support::repeat_client;

use framing_client::{ROOT, RoleError, code};
use repeat_client::{RepeatClient, archive, descriptor, inherited_default_archive};
use serde_json::{Value, json};
use std::{path::Path, time::Duration};
use tokio::time::{sleep, timeout};

fn description() -> Value {
    json!({"task_total":1,"t_0":{"cycle_num":1,"tool_type":"Laser","file_name":"1-laser_gcode.txt"}})
}

fn successful_distance_requests() -> Vec<Value> {
    let corpus: Value = serde_json::from_slice(
        &std::fs::read(Path::new(ROOT).join("tests/fixtures/protocol/vendor-distance-corpus.json"))
            .unwrap(),
    )
    .unwrap();
    corpus["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|case| case["name"] == "success")
        .unwrap()["requests"]
        .as_array()
        .unwrap()
        .clone()
}

async fn distance_and_marking(client: &mut RepeatClient) {
    assert_eq!(
        client
            .operator("move", json!({"x":100,"y":80,"units":"mm"}))
            .await["ok"],
        true
    );
    for item in successful_distance_requests() {
        let request = &item["request"];
        let reply = client
            .instruction(
                request["method"].as_str().unwrap(),
                request["url"].as_str().unwrap(),
                request["params"].clone(),
                request["data"].clone(),
            )
            .await;
        assert_eq!(code(&reply), 0, "{}: {reply}", item["stage"]);
    }
    assert!(client.state().await["automatic_distance"].is_null());
    for action in ["enter", "exit"] {
        let reply = client
            .instruction(
                "PUT",
                "/v1/peripheral/param",
                json!({"type":"calibrate_area"}),
                json!({"action":action}),
            )
            .await;
        assert_eq!(code(&reply), 0, "{reply}");
    }
}

async fn prepare(client: &mut RepeatClient, raw: &[u8]) {
    let negotiated = client.upload(raw).await;
    assert_eq!(code(&negotiated), 0);
    assert!(
        negotiated["data"]["packetsize"]
            .as_u64()
            .is_some_and(|size| size > 0)
    );
    client.sim.file_ws = Some(client.sim.role("file_stream").await);
    client.drain_upload(raw, true).await;
    client
        .sim
        .file_ws
        .take()
        .unwrap()
        .close(None)
        .await
        .unwrap();
    assert_eq!(code(&client.config().await), 0);
    client.event_type("WORK_PREPARED").await;
}

async fn finish(client: &mut RepeatClient) {
    assert_eq!(client.operator("start", json!({})).await["ok"], true);
    client.event_type("WORK_STARTED").await;
    assert_eq!(
        client.operator("advance", json!({"ms":10_000})).await["ok"],
        true
    );
    client.event_type("WORK_FINISHED").await;
    assert_eq!(client.state().await["status"], "WORK_FINISHED");
}

async fn distinct_jobs() {
    let mut client = RepeatClient::new().await;
    client.admitted().await;
    assert_eq!(
        client
            .operator("move", json!({"x":0,"y":0,"units":"mm"}))
            .await["ok"],
        true
    );
    let mut previous_id = 0;
    let mut receipts = Vec::new();
    let mut raw_receipts = Vec::new();
    let mut runtime_observations = Vec::new();
    for (index, x) in [2_u8, 5, 8].into_iter().enumerate() {
        let runtime = client
            .instruction("GET", "/v1/device/runtime-infos", json!({}), json!({}))
            .await;
        assert_eq!(code(&runtime), 0);
        runtime_observations
            .push(json!({"job":index + 1,"blocked":false,"runtime":runtime["data"]}));
        let config = client
            .instruction(
                "PUT",
                "/v1/device/configs",
                json!({}),
                json!({"alias":"config","type":"user","kv":{"airassistCut":index + 1}}),
            )
            .await;
        assert_eq!(code(&config), 0);
        if index == 1 {
            distance_and_marking(&mut client).await;
            assert_eq!(
                client
                    .operator("move", json!({"x":0,"y":0,"units":"mm"}))
                    .await["ok"],
                true
            );
        }
        let raw = archive(x, description());
        assert_eq!(code(&client.upload(&raw).await), 0);
        let cleared = client.state().await;
        assert_eq!(cleared["playback"]["available"], false);
        assert_eq!(cleared["playback"]["elapsed_ms"], 0);
        assert!(cleared["playback"]["id"].as_u64().unwrap() > previous_id);
        assert_eq!(
            client.operator("preview", json!({})).await["playback"]["segments"],
            json!([])
        );
        if client.sim.file_ws.is_none() {
            client.sim.file_ws = Some(client.sim.role("file_stream").await);
        }
        client.drain_upload(&raw, false).await;
        assert_eq!(code(&client.config().await), 0);
        client.event_type("WORK_PREPARED").await;
        let prepared = client.state().await;
        assert_eq!(prepared["playback"]["elapsed_ms"], 0);
        previous_id = prepared["playback"]["id"].as_u64().unwrap();
        let runtime = client
            .instruction("GET", "/v1/device/runtime-infos", json!({}), json!({}))
            .await;
        assert_eq!(code(&runtime), 0);
        runtime_observations
            .push(json!({"job":index + 1,"blocked":true,"runtime":runtime["data"]}));
        finish(&mut client).await;
        let finished = client.state().await;
        assert_eq!(finished["position_mm"], json!({"X":f64::from(x),"Y":0.0}));
        assert_eq!(
            finished["playback"]["elapsed_ms"],
            finished["playback"]["duration_ms"]
        );
        assert_eq!(
            std::fs::read(client.sim.out.join("last-transfer.bin")).unwrap(),
            raw
        );
        let receipt = client.sim.out.join(format!("repeat-job-{}.bin", index + 1));
        std::fs::write(&receipt, &raw).unwrap();
        receipts.push(receipt);
        raw_receipts.push(raw);
        for (receipt, expected) in receipts.iter().zip(&raw_receipts) {
            assert_eq!(
                std::fs::read(receipt).unwrap().as_slice(),
                expected.as_slice()
            );
        }
        if index == 0 {
            client
                .sim
                .file_ws
                .take()
                .unwrap()
                .close(None)
                .await
                .unwrap();
        }
    }
    assert_eq!(receipts.len(), 3);
    assert_eq!(runtime_observations.len(), 6);
    std::fs::write(
        client.sim.out.join("repeat-job-runtime.json"),
        serde_json::to_vec_pretty(&runtime_observations).unwrap(),
    )
    .unwrap();
    assert!(
        client
            .events
            .iter()
            .filter(|event| event["data"]["type"] == "WORK_FINISHED")
            .count()
            >= 3
    );
    let event_path = client.sim.out.join("repeat-job-events.json");
    std::fs::write(
        &event_path,
        serde_json::to_vec_pretty(&client.events).unwrap(),
    )
    .unwrap();
    client.sim.close().await;
}

#[tokio::test]
async fn repeat_distinct_jobs_reopen_then_reuse_file_socket() {
    distinct_jobs().await;
}

#[tokio::test]
async fn repeat_finished_owner_retirement_allows_new_client() {
    let mut client = RepeatClient::new().await;
    client.admitted().await;
    prepare(&mut client, &inherited_default_archive()).await;
    finish(&mut client).await;
    client.sim.ws.take().unwrap().close(None).await.unwrap();
    timeout(Duration::from_secs(3), async {
        while !client.state().await["transfer_phase"].is_null() {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("finished owner retirement deadline");
    client.sim.client = "new-client-after-finished-owner-retired".into();
    client.clear_pending();
    client.admitted().await;
    client.event_type("WORK_FINISHED").await;
    assert_eq!(client.state().await["status"], "WORK_FINISHED");
    assert_eq!(
        code(
            &client
                .instruction(
                    "PUT",
                    "/v1/device/configs",
                    json!({}),
                    json!({"alias":"config","type":"user","kv":{"airassistCut":2}})
                )
                .await
        ),
        0
    );
    distance_and_marking(&mut client).await;
    prepare(&mut client, &inherited_default_archive()).await;
    finish(&mut client).await;
    client.sim.close().await;
}

#[tokio::test]
async fn repeat_active_reservations_remain_exclusive_in_all_six_phases() {
    let mut client = RepeatClient::new().await;
    client.admitted().await;
    let raw = archive(2, description());
    let descriptor = descriptor(&raw);
    assert_eq!(code(&client.upload(&raw).await), 0);
    for phase in [
        "negotiated",
        "receiving",
        "complete",
        "configured",
        "running",
        "paused",
    ] {
        let before = client.state().await;
        let expected_transfer = if matches!(phase, "running" | "paused") {
            "configured"
        } else {
            phase
        };
        assert_eq!(
            before["transfer_phase"], expected_transfer,
            "actual state in {phase}: {before}"
        );
        if phase == "running" {
            assert_eq!(before["status"], "WORK_STARTED");
        }
        if phase == "paused" {
            assert_eq!(before["status"], "WORK_PAUSED");
        }
        assert_ne!(
            code(
                &client
                    .instruction(
                        "PUT",
                        "/v1/filetransfer/upload",
                        json!({}),
                        descriptor.clone()
                    )
                    .await
            ),
            0
        );
        assert_eq!(client.state().await, before, "upload changed {phase}");
        assert_ne!(
            code(
                &client
                    .instruction(
                        "PUT",
                        "/v1/device/configs",
                        json!({}),
                        json!({"alias":"config","type":"user","kv":{"airassistCut":4}})
                    )
                    .await
            ),
            0
        );
        assert_eq!(client.state().await, before, "config changed {phase}");
        let owner = std::mem::replace(&mut client.sim.client, "unrelated-instruction-owner".into());
        assert!(
            matches!(
                client.sim.try_role_typed("instruction").await,
                Err(RoleError::Http(409))
            ),
            "unrelated instruction was not rejected by HTTP 409 in {phase}"
        );
        assert!(
            matches!(
                client.sim.try_role_typed("file_stream").await,
                Err(RoleError::Http(409))
            ),
            "unrelated file was not rejected by HTTP 409 in {phase}"
        );
        client.sim.client = owner;
        match phase {
            "negotiated" => {
                client.sim.file_ws = Some(client.sim.role("file_stream").await);
                timeout(Duration::from_secs(2), async {
                    while client.state().await["transfer_phase"] != "receiving" {
                        sleep(Duration::from_millis(10)).await;
                    }
                })
                .await
                .expect("receiving deadline");
            }
            "receiving" => client.drain_upload(&raw, false).await,
            "complete" => assert_eq!(code(&client.config().await), 0),
            "configured" => assert_eq!(client.operator("start", json!({})).await["ok"], true),
            "running" => assert_eq!(client.operator("pause", json!({})).await["ok"], true),
            "paused" => {}
            _ => unreachable!(),
        }
    }
    assert_eq!(client.operator("stop", json!({})).await["ok"], true);
    assert_eq!(code(&client.upload(&raw).await), 0);
    client.sim.close().await;
}
