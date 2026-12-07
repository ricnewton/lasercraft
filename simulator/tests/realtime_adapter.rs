//! Real wall-clock playback through an independent TLS/WebSocket ZIP transfer.
//! This is modelled simulator behavior, not physical-device timing evidence.
use crate::support::framing_client;

use framing_client::Simulator;
use serde_json::{Value, json};
use std::time::Duration;
use tokio::time::sleep;

#[tokio::test]
async fn wall_clock_motion_pause_resume_and_status_filter() {
    let mut sim = Simulator::spawn_realtime_recorded().await;
    let ready: Value =
        serde_json::from_slice(&std::fs::read(sim.out.join("ready.json")).unwrap()).unwrap();
    assert_eq!(ready["clock_mode"], "realtime");
    assert_eq!(sim.status().await["distance_mm"].as_f64(), Some(23.0));
    sim.admitted().await;
    assert_eq!(
        sim.operator("move", json!({"x":0,"y":0,"units":"mm"}))
            .await["ok"],
        true
    );
    sim.transfer(
        "tmp.gcode",
        b"G21\nG90\nG0X0Y0\nM3S100\nG1X2Y0F60\nM5\n",
        Some(json!({"task_total":1,"t_0":{
            "cycle_num":1,"tool_type":"Laser","file_name":"1-laser_gcode.txt"
        }})),
        false,
    )
    .await;
    let configured = sim
        .instruction(
            "PUT",
            "/v1/processing/upload/config",
            json!({}),
            json!({"gcodeType":"combine","fileType":"normal","operate":"normal"}),
        )
        .await;
    assert_eq!(configured["code"], 0, "{configured}");
    let prepared = sim.status().await;
    assert_eq!(prepared["playback"]["available"], true, "{prepared}");
    assert!(prepared["playback"].get("segments").is_none(), "{prepared}");
    let preview = sim.operator("preview", json!({})).await;
    assert_eq!(preview["playback"]["id"], prepared["playback"]["id"]);
    assert_eq!(preview["playback"]["segments"].as_array().unwrap().len(), 1);
    // 2 s at the feed, plus 1 ms to speed up and slow down at 1 mm/s.
    assert_eq!(prepared["playback"]["duration_ms"], 2001);
    sleep(Duration::from_millis(250)).await;
    assert_eq!(sim.status().await["status"], "WORK_PREPARED");
    assert_eq!(sim.operator("start", json!({})).await["ok"], true);
    sleep(Duration::from_millis(500)).await;
    let moving = sim.status().await;
    let x = moving["position_mm"]["X"].as_f64().unwrap();
    assert!(x > 0.1 && x < 1.5, "wall-clock movement: {moving}");
    assert_eq!(sim.operator("pause", json!({})).await["ok"], true);
    let paused = sim.status().await;
    sleep(Duration::from_millis(400)).await;
    let still = sim.status().await;
    assert_eq!(
        still["playback"]["elapsed_ms"],
        paused["playback"]["elapsed_ms"]
    );
    assert_eq!(still["position_mm"], paused["position_mm"]);
    assert_eq!(still["status"], "WORK_PAUSED");
    assert_eq!(sim.operator("resume", json!({})).await["ok"], true);
    let mut final_state = Value::Null;
    for _ in 0..40 {
        final_state = sim.status().await;
        if final_state["status"] == "WORK_FINISHED" {
            break;
        }
        sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(final_state["status"], "WORK_FINISHED", "{final_state}");
    assert_eq!(final_state["position_mm"], json!({"X":2.0,"Y":0.0}));
    assert_eq!(final_state["playback"]["elapsed_ms"], 2001);
    // Model state and protocol notifications are published on separate tasks.
    // Completion of the former is not a barrier for the latter's observer log.
    let logs = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let logs = sim.operator("log", json!({"cursor":0})).await;
            if logs["entries"]
                .as_array()
                .unwrap()
                .iter()
                .any(|row| row["detail"].as_str().unwrap().contains("WORK_FINISHED"))
            {
                break logs;
            }
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("completed model did not publish WORK_FINISHED");
    assert!(logs["status_suppressed"].as_u64().unwrap() > 5, "{logs}");
    let entries = logs["entries"].as_array().unwrap();
    assert!(
        !entries
            .iter()
            .any(|row| row["detail"].as_str().unwrap().contains("MODE_REPORT")),
        "{logs}"
    );
    assert!(
        entries
            .iter()
            .any(|row| row["detail"].as_str().unwrap().contains("WORK_FINISHED")),
        "{logs}"
    );
    // No operator advance: all progression above comes from the real process clock.
    sim.close().await;
}
