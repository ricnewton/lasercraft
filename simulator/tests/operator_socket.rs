//! The standalone runtime's operator JSON line interface, one in-memory
//! connection per request (the operator connection closes after each line).
//! The process-level operator command is in the multi_adapter target.
use crate::support::framing_client::Simulator;
use serde_json::Value;
use std::process::Command;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

async fn request(sim: &Simulator, line: &[u8]) -> Value {
    let mut stream = sim.runtime.connect_operator();
    stream.write_all(line).await.unwrap();
    stream.write_all(b"\n").await.unwrap();
    let mut data = Vec::new();
    BufReader::new(stream.take(1_048_577))
        .read_until(b'\n', &mut data)
        .await
        .unwrap();
    assert_eq!(data.last(), Some(&b'\n'), "operator reply incomplete");
    serde_json::from_slice(&data).unwrap()
}

async fn query(sim: &Simulator) -> Value {
    request(sim, br#"{"action":"query"}"#).await
}

#[test]
fn operator_commands_have_help() {
    let output = Command::new(env!("CARGO_BIN_EXE_lasercraft-simulator"))
        .args(["operator", "--help"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let help = String::from_utf8_lossy(&output.stdout);
    for line in help.lines().filter(|line| line.starts_with("  ")) {
        let mut words = line.split_whitespace();
        let Some(command) = words.next() else {
            continue;
        };
        if command.starts_with('-') || command == "help" {
            continue;
        }
        assert!(words.next().is_some(), "no help for {command}: {help}");
    }
}

#[tokio::test]
async fn query_defaults() {
    let sim = Simulator::spawn().await;
    let reply = query(&sim).await;
    assert_eq!(reply["ok"].as_bool(), Some(true));
    let state = &reply["state"];
    assert_eq!(state["status"].as_str(), Some("IDLE"));
    assert_eq!(state["position_mm"]["X"].as_f64(), Some(10.0));
    assert_eq!(state["position_mm"]["Y"].as_f64(), Some(20.0));
    assert_eq!(state["distance_mm"].as_f64(), Some(23.0));
    assert_eq!(state["interlock"].as_bool(), Some(true));
    assert_eq!(state["playback"]["available"].as_bool(), Some(false));
    assert!(state["version"].as_str().is_some());
}

#[tokio::test]
async fn move_updates_and_range_refusal_preserves_position() {
    let sim = Simulator::spawn().await;
    let position = |reply: &Value| {
        let p = &reply["state"]["position_mm"];
        (p["X"].as_f64().unwrap(), p["Y"].as_f64().unwrap())
    };

    assert_eq!(position(&query(&sim).await), (10.0, 20.0));

    let moved = request(
        &sim,
        br#"{"action":"move","units":"mm","x":50.5,"y":100.25}"#,
    )
    .await;
    assert_eq!(moved["ok"].as_bool(), Some(true));
    assert_eq!(position(&query(&sim).await), (50.5, 100.25));

    for bad in [
        br#"{"action":"move","units":"mm","x":301.0,"y":0.0}"#.as_slice(),
        br#"{"action":"move","units":"mm","x":-1.0,"y":0.0}"#.as_slice(),
    ] {
        let refused = request(&sim, bad).await;
        assert_eq!(refused["ok"].as_bool(), Some(false));
        assert_eq!(position(&query(&sim).await), (50.5, 100.25));
    }
}

#[tokio::test]
async fn malformed_request_followed_by_valid_request() {
    let sim = Simulator::spawn().await;
    let bad = request(&sim, b"{this is not valid json}").await;
    assert_eq!(bad["ok"].as_bool(), Some(false));
    assert!(bad["error"].as_str().is_some());

    let good = query(&sim).await;
    assert_eq!(good["ok"].as_bool(), Some(true));
    assert_eq!(good["state"]["status"].as_str(), Some("IDLE"));
}

#[tokio::test]
async fn unprepared_start_refusal() {
    let sim = Simulator::spawn().await;
    let refused = request(&sim, br#"{"action":"start"}"#).await;
    assert_eq!(refused["ok"].as_bool(), Some(false));
    assert_eq!(query(&sim).await["state"]["status"].as_str(), Some("IDLE"));
}
