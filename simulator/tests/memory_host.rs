//! In-process host proof. Requests/expectations come from the pinned third
//! corpus; black-box framing helpers do not use simulator or app codecs.
use crate::support::framing_client;

use framing_client::{unpack, wire};
use lasercraft_simulator::{
    cli::Config,
    host::SimulatorHost,
    memory::{MemoryPeer, PeerOutput, Role},
};
use serde_json::{Value, json};
use std::{
    net::Ipv4Addr,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};
use tokio::time::timeout;

static RUN: AtomicU64 = AtomicU64::new(0);

fn host(studio_events: bool) -> (SimulatorHost, PathBuf) {
    let output = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/reliability/sim-build")
        })
        .join("memory-host-evidence")
        .join(format!(
            "{}-{}",
            std::process::id(),
            RUN.fetch_add(1, Ordering::SeqCst)
        ));
    // Process ids repeat across runs; start from an empty directory.
    let _ = std::fs::remove_dir_all(&output);
    std::fs::create_dir_all(&output).unwrap();
    let host = SimulatorHost::new(Config {
        output: output.clone(),
        lifetime: Some(60),
        port: 0,
        bind: Ipv4Addr::LOCALHOST,
        advertise: Ipv4Addr::LOCALHOST,
        automatic_network: false,
        discovery: false,
        multicast: false,
        studio_events,
        record_wire: true,
        gui: false,
        manual_clock: true,
    })
    .unwrap();
    (host, output)
}

fn corpus() -> Value {
    serde_json::from_str(include_str!("fixtures/device-info-settings/corpus.json")).unwrap()
}

fn parity() -> Value {
    json!({"method":"GET","url":"/v1/user/parity","params":{},"data":{
        "userID":"mk-guest","userKey":"bWFrZWJsb2NrLXh0b29s","timezone":"UTC","token":""
    }})
}

async fn send(peer: &MemoryPeer, mut request: Value, id: u64) {
    request["transactionId"] = json!(id);
    request["timestamp"] = json!(1);
    peer.send(wire(4, &serde_json::to_vec(&request).unwrap()))
        .await
        .unwrap();
}

async fn reply(peer: &mut MemoryPeer, id: u64) -> Value {
    timeout(Duration::from_secs(2), async {
        loop {
            let PeerOutput::Binary(raw) = peer.recv().await.expect("peer closed") else {
                panic!("unexpected close")
            };
            let (kind, body) = unpack(&raw);
            assert_eq!(kind, 4);
            let value: Value = serde_json::from_slice(body).unwrap();
            if value["type"] == "response" {
                assert_eq!(value["transactionId"], id);
                return value;
            }
        }
    })
    .await
    .expect("reply deadline")
}

async fn admit(peer: &mut MemoryPeer) {
    send(peer, parity(), 1).await;
    assert_eq!(reply(peer, 1).await["code"], 0);
}

async fn held(path: &std::path::Path, stage: &str) {
    // Observe the runtime's existing barrier receipt, never private host state.
    for _ in 0..100 {
        let trace = std::fs::read_to_string(path.join("trace.jsonl")).unwrap();
        if trace.lines().any(|line| {
            let event: Value = serde_json::from_str(line).unwrap();
            event["kind"] == "vendor_mark_held" && event["stage"] == stage
        }) {
            return;
        }
        tokio::task::yield_now().await;
    }
    panic!("requested gate was never reached");
}

#[tokio::test(start_paused = true)]
async fn saturated_output_shutdown_reports_abort_and_releases_peer() {
    let (mut host, _) = host(false);
    let mut peer = host.connect("saturated", Role::Instruction).unwrap();
    admit(&mut peer).await;
    for id in 2..50 {
        send(&peer, corpus()["cases"][1]["request"].clone(), id).await;
    }
    for _ in 0..100 {
        if peer.pending_output_frames() == 32 && peer.pending_output_sends() > 0 {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert_eq!(
        peer.pending_output_frames(),
        32,
        "backpressure was never reached"
    );
    assert!(
        peer.pending_output_sends() > 0,
        "no send reached backpressure"
    );
    assert!(
        host.shutdown()
            .await
            .unwrap_err()
            .contains("remaining tasks aborted")
    );
    assert!(peer.send(wire(4, b"{}")).await.is_err());
    assert_eq!(
        peer.pending_output_sends(),
        0,
        "aborted send leaked its receipt"
    );
    // Already queued observations may be drained, then receive must terminate.
    for _ in 0..32 {
        assert!(matches!(peer.recv().await, Some(PeerOutput::Binary(_))));
    }
    assert_eq!(
        timeout(Duration::from_secs(1), peer.recv()).await.unwrap(),
        None
    );
    assert!(
        peer.close()
            .await
            .unwrap_err()
            .contains("peer task aborted")
    );
}

#[tokio::test(start_paused = true)]
async fn oversized_memory_frame_retires_owner_before_next_read() {
    let (mut host, _) = host(false);
    let mut peer = host.connect("oversize", Role::Instruction).unwrap();
    admit(&mut peer).await;
    assert_eq!(
        peer.send(vec![0; 1_048_587]).await.unwrap_err(),
        "binary limit"
    );
    assert_eq!(
        timeout(Duration::from_secs(1), peer.recv()).await.unwrap(),
        None
    );
    peer.close().await.unwrap();
    let mut next = host.connect("oversize", Role::Instruction).unwrap();
    admit(&mut next).await;
    next.close().await.unwrap();
    host.shutdown().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn host_shutdown_and_drop_deliver_memory_eof() {
    for drop_host in [false, true] {
        let (mut host, _) = host(false);
        let mut peer = host.connect("eof", Role::Instruction).unwrap();
        let receive = peer.recv();
        tokio::pin!(receive);
        tokio::select! {
            biased;
            _ = &mut receive => panic!("idle live peer must wait for input"),
            _ = tokio::task::yield_now() => {}
        }
        if !drop_host {
            host.shutdown().await.unwrap();
        }
        drop(host);
        assert_eq!(
            timeout(Duration::from_secs(1), receive)
                .await
                .expect("host termination must wake receive"),
            None
        );
    }
}

#[tokio::test(start_paused = true)]
async fn corpus_reads_use_admission_wire_and_next_owner_generation() {
    let (mut host, _) = host(false);
    assert!(host.connect("one", Role::FileStream).is_err());
    let mut peer = host.connect("one", Role::Instruction).unwrap();
    assert!(host.connect("one", Role::Instruction).is_err());
    assert!(host.connect("other", Role::Instruction).is_err());
    assert!(host.connect("one", Role::FileStream).is_err());
    send(&peer, corpus()["cases"][1]["request"].clone(), 2).await;
    assert_eq!(reply(&mut peer, 2).await["code"], -1);
    admit(&mut peer).await;
    let file = host.connect("one", Role::FileStream).unwrap();
    assert!(host.connect("one", Role::FileStream).is_err());
    assert_eq!(file.generation(), peer.generation());
    file.close().await.unwrap();
    for (index, case) in corpus()["cases"].as_array().unwrap().iter().enumerate() {
        let id = index as u64 + 3;
        send(&peer, case["request"].clone(), id).await;
        let actual = reply(&mut peer, id).await;
        assert_eq!(actual["code"], 0);
        assert_eq!(actual["data"], case["response"]);
    }
    let generation = peer.generation();
    let connection = peer.connection_id();
    peer.close().await.unwrap();
    let mut next = host.connect("one", Role::Instruction).unwrap();
    assert_eq!(next.generation(), generation + 1);
    assert!(next.connection_id() > connection);
    admit(&mut next).await;
    send(&next, corpus()["cases"][1]["request"].clone(), 20).await;
    assert_eq!(
        reply(&mut next, 20).await["data"],
        corpus()["cases"][1]["response"]
    );
    next.close().await.unwrap();
    host.shutdown().await.unwrap();
    assert!(host.connect("one", Role::Instruction).is_err());
}

#[tokio::test(start_paused = true)]
async fn gated_reply_is_reached_and_peer_close_retires_before_reuse() {
    let (mut host, path) = host(true);
    let mut peer = host.connect("gated", Role::Instruction).unwrap();
    admit(&mut peer).await;
    host.operator(&json!({"action":"vendor_mark_hold","stage":"reply","enabled":true}))
        .await
        .unwrap();
    let corpus: Value = serde_json::from_str(include_str!(
        "../../tests/fixtures/evidence/simulator-vendor-marking-contract-01/corpus.json"
    ))
    .unwrap();
    let enter = corpus["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|case| case["name"] == "open exact exit then enter")
        .unwrap()["actual"][1]
        .clone();
    send(&peer, enter, 2).await;
    held(&path, "reply").await;
    assert!(
        !host.operator(&json!({"action":"query"})).await.unwrap()["state"]["marking"].is_null()
    );
    peer.close().await.unwrap();
    assert!(host.operator(&json!({"action":"query"})).await.unwrap()["state"]["marking"].is_null());
    host.operator(&json!({"action":"vendor_mark_hold","stage":"reply","enabled":false}))
        .await
        .unwrap();
    let mut next = host.connect("gated", Role::Instruction).unwrap();
    admit(&mut next).await;
    next.close().await.unwrap();
    host.shutdown().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn tokio_deadlines_and_model_clock_are_independently_controlled() {
    let (mut host, _) = host(false);
    let mut peer = host.connect("clock", Role::Instruction).unwrap();
    admit(&mut peer).await;
    let fault = host
        .operator(&json!({"action":"settings_fault","kind":"hold_write_ack"}))
        .await
        .unwrap();
    assert_eq!(fault["settings_fault"]["phase"], "armed");
    host.operator(&json!({"action":"advance","ms":1000}))
        .await
        .unwrap();
    let state = host.operator(&json!({"action":"query"})).await.unwrap();
    assert_eq!(state["state"]["clock_ms"], 1000);
    assert!(!state["state"]["settings_fault"].is_null());
    tokio::time::advance(Duration::from_secs(31)).await;
    let state = host.operator(&json!({"action":"query"})).await.unwrap();
    assert!(state["state"]["settings_fault"].is_null());
    assert_eq!(state["state"]["clock_ms"], 1000);
    peer.close().await.unwrap();
    host.shutdown().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn malformed_frame_closes_then_next_owner_can_read() {
    let (mut host, _) = host(false);
    let mut peer = host.connect("malformed", Role::Instruction).unwrap();
    let mut raw = wire(4, b"{}");
    raw[8] ^= 1;
    peer.send(raw).await.unwrap();
    assert_eq!(
        peer.recv().await,
        Some(PeerOutput::Close("simulator protocol refusal"))
    );
    assert!(peer.close().await.unwrap_err().contains("header CRC"));
    let mut next = host.connect("malformed", Role::Instruction).unwrap();
    admit(&mut next).await;
    next.close().await.unwrap();
    host.shutdown().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn dropped_instruction_peer_closes_paired_file_and_allows_next_owner() {
    let (mut host, _) = host(false);
    let mut peer = host.connect("drop", Role::Instruction).unwrap();
    admit(&mut peer).await;
    let generation = peer.generation();
    let mut file = host.connect("drop", Role::FileStream).unwrap();
    drop(peer);
    assert_eq!(
        file.recv().await,
        Some(PeerOutput::Close("simulator owner retired"))
    );
    file.close().await.unwrap();
    let mut next = host.connect("drop", Role::Instruction).unwrap();
    assert_eq!(next.generation(), generation + 1);
    admit(&mut next).await;
    send(&next, corpus()["cases"][1]["request"].clone(), 2).await;
    assert_eq!(reply(&mut next, 2).await["code"], 0);
    next.close().await.unwrap();
    host.shutdown().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn explicit_peer_close_joins_blocked_output_and_next_owner_recovers() {
    let (mut host, _) = host(false);
    let mut peer = host.connect("close-output", Role::Instruction).unwrap();
    admit(&mut peer).await;
    let old = peer.generation();
    for id in 2..50 {
        send(&peer, corpus()["cases"][1]["request"].clone(), id).await;
    }
    for _ in 0..100 {
        if peer.pending_output_frames() == 32 && peer.pending_output_sends() > 0 {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert_eq!(peer.pending_output_frames(), 32);
    assert!(peer.pending_output_sends() > 0);
    peer.close().await.unwrap();
    let mut next = host.connect("close-output", Role::Instruction).unwrap();
    assert!(next.generation() > old);
    admit(&mut next).await;
    send(&next, corpus()["cases"][1]["request"].clone(), 2).await;
    assert_eq!(reply(&mut next, 2).await["code"], 0);
    next.close().await.unwrap();
    host.shutdown().await.unwrap();
}

// Literal model requests use the existing black-box test framing, not app or
// simulator codecs/reducers. Only the held reply retirement is under test.
async fn held_distance_probe(host: &mut SimulatorHost, client: &str) -> MemoryPeer {
    host.operator(&json!({"action":"move","units":"mm","x":100,"y":80}))
        .await
        .unwrap();
    host.operator(&json!({"action":"auto_hold","enabled":true}))
        .await
        .unwrap();
    let mut peer = host.connect(client, Role::Instruction).unwrap();
    admit(&mut peer).await;
    for (id, action, extra) in [
        (2, "inspect", json!({})),
        (3, "attitude", json!({})),
        (
            4,
            "touch_move",
            json!({"target_mm":{"x":83.5,"y":80.0},"wait_time_ms":2000,"feed_mm_min":8400}),
        ),
    ] {
        let mut data = json!({"schema":"lasercraft.simulator.automatic-distance.v1","attempt_id":"hold-lifecycle"});
        data.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        send(&peer,json!({"method":"PUT","url":"/simulator/automatic-distance/v1","params":{"action":action},"data":data}),id).await;
        assert_eq!(reply(&mut peer, id).await["code"], 0);
    }
    send(&peer,json!({"method":"PUT","url":"/simulator/automatic-distance/v1","params":{"action":"probe"},"data":{"schema":"lasercraft.simulator.automatic-distance.v1","attempt_id":"hold-lifecycle"}}),5).await;
    for _ in 0..100 {
        if host.operator(&json!({"action":"query"})).await.unwrap()["state"]["automatic_distance"]["stage"]
            == "return_absolute"
        {
            assert_eq!(peer.pending_output_frames(), 0);
            return peer;
        }
        tokio::task::yield_now().await;
    }
    panic!("independent host probe not held");
}
#[tokio::test(start_paused = true)]
async fn held_model_probe_explicit_close_is_normal_no_time_advance_and_next_owner_reads() {
    let (mut host, path) = host(false);
    let peer = held_distance_probe(&mut host, "hold-lifecycle").await;
    let generation = peer.generation();
    let at = tokio::time::Instant::now();
    peer.close().await.unwrap();
    assert_eq!(tokio::time::Instant::now(), at);
    let trace = std::fs::read_to_string(path.join("trace.jsonl")).unwrap();
    assert!(trace.lines().any(|r| {
        let r: Value = serde_json::from_str(r).unwrap();
        r["kind"] == "distance_probe_retired"
            && r["generation"] == generation
            && r["attempt_id"] == "hold-lifecycle"
    }));
    let mut next = host.connect("hold-lifecycle", Role::Instruction).unwrap();
    assert!(next.generation() > generation);
    admit(&mut next).await;
    send(&next, corpus()["cases"][1]["request"].clone(), 2).await;
    assert_eq!(reply(&mut next, 2).await["code"], 0);
    next.close().await.unwrap();
    host.shutdown().await.unwrap();
}
#[tokio::test(start_paused = true)]
async fn held_model_probe_real_deadline_remains_an_error() {
    let (mut host, _) = host(false);
    let mut peer = held_distance_probe(&mut host, "hold-deadline").await;
    tokio::time::advance(Duration::from_secs(16)).await;
    assert_eq!(
        peer.recv().await,
        Some(PeerOutput::Close("simulator protocol refusal"))
    );
    assert!(
        peer.close()
            .await
            .unwrap_err()
            .contains("held probe deadline")
    );
    host.shutdown().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn held_vendor_probe_explicit_close_is_normal_but_model_expiry_is_error() {
    for expiry in [false, true] {
        let (mut host, _) = host(false);
        host.operator(&json!({"action":"move","units":"mm","x":100,"y":80}))
            .await
            .unwrap();
        host.operator(&json!({"action":"auto_hold","enabled":true}))
            .await
            .unwrap();
        let mut peer = host.connect("vendor-hold", Role::Instruction).unwrap();
        admit(&mut peer).await;
        let corpus: Value = serde_json::from_str(include_str!(
            "../../tests/fixtures/protocol/vendor-distance-corpus.json"
        ))
        .unwrap();
        let requests = corpus["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == "success")
            .unwrap()["requests"]
            .as_array()
            .unwrap();
        for (index, request) in requests.iter().take(4).enumerate() {
            let id = index as u64 + 2;
            send(&peer, request["request"].clone(), id).await;
            if index < 3 {
                assert_eq!(reply(&mut peer, id).await["code"], 0);
            }
        }
        let mut reached = false;
        for _ in 0..100 {
            if host.operator(&json!({"action":"query"})).await.unwrap()["state"]["automatic_distance"]
                ["stage"]
                == "return_absolute"
            {
                reached = true;
                break;
            }
            tokio::task::yield_now().await;
        }
        assert!(reached);
        assert_eq!(peer.pending_output_frames(), 0);
        if expiry {
            host.operator(&json!({"action":"advance","ms":15000}))
                .await
                .unwrap();
            assert_eq!(
                peer.recv().await,
                Some(PeerOutput::Close("simulator owner retired"))
            );
            assert!(peer.close().await.unwrap_err().contains("vendor Distance"));
        } else {
            let at = tokio::time::Instant::now();
            peer.close().await.unwrap();
            assert_eq!(tokio::time::Instant::now(), at);
        }
        host.shutdown().await.unwrap();
    }
}

#[tokio::test(start_paused = true)]
async fn held_probe_receipts_bind_real_transaction_and_release_once() {
    let (mut host, path) = host(false);
    let mut peer = held_distance_probe(&mut host, "receipt-owner").await;
    let generation = peer.generation();
    host.operator(&json!({"action":"auto_hold","enabled":false}))
        .await
        .unwrap();
    assert_eq!(reply(&mut peer, 5).await["code"], 0);
    peer.close().await.unwrap();
    host.shutdown().await.unwrap();
    let rows = std::fs::read_to_string(path.join("trace.jsonl"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .collect::<Vec<_>>();
    let held = rows
        .iter()
        .filter(|row| row["kind"] == "distance_probe_held")
        .collect::<Vec<_>>();
    let released = rows
        .iter()
        .filter(|row| row["kind"] == "distance_probe_released")
        .collect::<Vec<_>>();
    assert_eq!(held.len(), 1);
    assert_eq!(released.len(), 1);
    for row in [held[0], released[0]] {
        assert_eq!(row["generation"], generation);
        assert_eq!(row["attempt_id"], "hold-lifecycle");
        assert_eq!(row["transaction_id"], 5);
        assert_eq!(row["vendor"], false);
    }
    assert_eq!(held[0]["connection"], released[0]["connection"]);
}
