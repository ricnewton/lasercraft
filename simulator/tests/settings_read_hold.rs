//! Independent host regression for owner-scoped aggregate Settings read hold.
use crate::support::framing_client;
use framing_client::{unpack, wire};
use lasercraft_simulator::{
    cli::Config,
    host::SimulatorHost,
    memory::{MemoryPeer, PeerOutput, Role},
};
use serde_json::{Value, json};
use std::{net::Ipv4Addr, path::PathBuf, time::Duration};

fn fixture() -> (SimulatorHost, PathBuf) {
    let base = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/reliability/sim-build")
        });
    let output = base.join("settings-read-hold-evidence").join(format!(
        "{}-{:016x}",
        std::process::id(),
        rand::random::<u64>()
    ));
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
        studio_events: false,
        record_wire: true,
        gui: false,
        manual_clock: true,
    })
    .unwrap();
    (host, output)
}
async fn send(peer: &MemoryPeer, mut request: Value, id: u64) {
    request["transactionId"] = json!(id);
    request["timestamp"] = json!(1);
    peer.send(wire(4, &serde_json::to_vec(&request).unwrap()))
        .await
        .unwrap();
}
async fn reply(peer: &mut MemoryPeer, id: u64) {
    let PeerOutput::Binary(raw) = tokio::time::timeout(Duration::from_secs(2), peer.recv())
        .await
        .unwrap()
        .unwrap()
    else {
        panic!("unexpected close")
    };
    let (kind, body) = unpack(&raw);
    assert_eq!(kind, 4);
    let response: Value = serde_json::from_slice(body).unwrap();
    assert_eq!(response["transactionId"], id);
    assert_eq!(response["code"], 0);
}
async fn admit(host: &mut SimulatorHost) -> MemoryPeer {
    let mut peer = host.connect("selected-owner", Role::Instruction).unwrap();
    send(&peer,json!({"method":"GET","url":"/v1/user/parity","params":{},"data":{"userID":"mk-guest","userKey":"bWFrZWJsb2NrLXh0b29s","timezone":"UTC","token":""}}),1).await;
    reply(&mut peer, 1).await;
    peer
}
fn request(route: &str) -> Value {
    json!({"method":"GET","url":route,"params":{},"data":{}})
}
fn events(path: &std::path::Path) -> Vec<Value> {
    std::fs::read_to_string(path.join("trace.jsonl"))
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

fn settings() -> Value {
    json!({"method":"GET","url":"/v1/device/configs","params":{},"data":{"alias":"config","type":"user","kv":["fillLightBrightness","purifierTimeout","workingMode","flameLevelHLSelect","airassistCut","airassistGrave","EXTPurifierTimeout","purifierSpeed","purifierBlockAlarm","beepEnable","taskId","adsorptionMatAutoControl","isAbnormalShakingMachine","flameLevel1ValueH","flameLevel1ValueL"]}})
}
async fn arm(host: &mut SimulatorHost) -> Value {
    host.operator(&json!({"action":"settings_read_hold"}))
        .await
        .unwrap()["settings_read_hold"]
        .clone()
}
async fn held(host: &mut SimulatorHost) -> Value {
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let q = host.operator(&json!({"action":"query"})).await.unwrap();
            if q["state"]["settings_read_hold"]["phase"] == "held" {
                break q["state"]["settings_read_hold"].clone();
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap()
}
#[tokio::test]
async fn held_exact_read_ignores_polling_releases_once_and_records_owner() {
    let (mut host, path) = fixture();
    assert!(
        host.operator(&json!({"action":"settings_read_hold"}))
            .await
            .is_err()
    );
    let mut peer = admit(&mut host).await;
    let armed = arm(&mut host).await;
    for command in [
        json!({"action":"settings_read_hold"}),
        json!({"action":"fault","kind":"late"}),
        json!({"action":"request_fault","kind":"disconnect","route":"/v1/device/configs"}),
    ] {
        assert!(host.operator(&command).await.is_err());
    }
    send(&peer, request("/v1/device/runtime-infos"), 2).await;
    reply(&mut peer, 2).await;
    assert_eq!(
        host.operator(&json!({"action":"query"})).await.unwrap()["state"]["settings_read_hold"]["phase"],
        "armed"
    );
    send(&peer, settings(), 3).await;
    let gate = held(&mut host).await;
    assert_eq!(gate["activation"], armed["activation"]);
    assert_eq!(gate["transaction_id"], 3);
    assert_eq!(gate["connection"], peer.connection_id());
    assert_eq!(gate["generation"], peer.generation());
    let release = json!({"action":"settings_read_release","activation":armed["activation"]});
    host.operator(&release).await.unwrap();
    reply(&mut peer, 3).await;
    assert!(host.operator(&release).await.is_err());
    send(&peer, settings(), 4).await;
    reply(&mut peer, 4).await;
    for kind in [
        "settings_read_hold_armed",
        "settings_read_hold_fired",
        "settings_read_hold_released",
        "settings_read_hold_completed",
    ] {
        let rows: Vec<_> = events(&path)
            .into_iter()
            .filter(|e| e["kind"] == kind)
            .collect();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["activation"], armed["activation"]);
    }
    peer.close().await.unwrap();
    host.shutdown().await.unwrap();
}
#[tokio::test]
async fn owner_close_retires_held_read_and_old_release_cannot_release_new_owner() {
    let (mut host, path) = fixture();
    let peer = admit(&mut host).await;
    let old = arm(&mut host).await;
    send(&peer, settings(), 2).await;
    held(&mut host).await;
    peer.close().await.unwrap();
    // The held getter was cancelled, not completed with a late successful reply.
    for line in std::fs::read_to_string(path.join("wire.jsonl"))
        .unwrap()
        .lines()
    {
        use base64::Engine as _;
        let row: Value = serde_json::from_str(line).unwrap();
        if row["direction"] != "simulator → client" {
            continue;
        }
        let raw = base64::engine::general_purpose::STANDARD
            .decode(row["payload_base64"].as_str().unwrap())
            .unwrap();
        let (kind, body) = unpack(&raw);
        if kind == 4 {
            let response: Value = serde_json::from_slice(body).unwrap();
            assert_ne!(response["transactionId"], 2, "cancelled getter replied");
        }
    }
    let mut next = admit(&mut host).await;
    let new = arm(&mut host).await;
    assert_ne!(old["generation"], new["generation"]);
    assert_ne!(old["activation"], new["activation"]);
    send(&next, settings(), 2).await;
    let gate = held(&mut host).await;
    assert!(
        host.operator(&json!({"action":"settings_read_release","activation":old["activation"]}))
            .await
            .is_err()
    );
    assert_eq!(
        host.operator(&json!({"action":"query"})).await.unwrap()["state"]["settings_read_hold"],
        gate
    );
    host.operator(&json!({"action":"settings_read_release","activation":new["activation"]}))
        .await
        .unwrap();
    reply(&mut next, 2).await;
    assert!(
        events(&path)
            .iter()
            .any(|e| e["kind"] == "settings_read_hold_discarded"
                && e["activation"] == old["activation"]
                && e["reason"] == "owner_retired")
    );
    next.close().await.unwrap();
    host.shutdown().await.unwrap();
}
#[tokio::test]
async fn shutdown_discards_armed_and_held_gates() {
    for holding in [false, true] {
        let (mut host, path) = fixture();
        let peer = admit(&mut host).await;
        let old = arm(&mut host).await;
        if holding {
            send(&peer, settings(), 2).await;
            held(&mut host).await;
        }
        host.shutdown().await.unwrap();
        assert!(
            events(&path)
                .iter()
                .any(|e| e["kind"] == "settings_read_hold_discarded"
                    && e["activation"] == old["activation"])
        );
        assert!(
            host.operator(&json!({"action":"query"})).await.unwrap()["state"]["settings_read_hold"]
                .is_null()
        );
        drop(peer);
    }
}

#[tokio::test(start_paused = true)]
async fn deadline_discards_held_owner_without_an_orphan_timer() {
    let (mut host, path) = fixture();
    let mut peer = admit(&mut host).await;
    let armed = arm(&mut host).await;
    send(&peer, settings(), 2).await;
    held(&mut host).await;
    tokio::time::advance(Duration::from_secs(30)).await;
    assert!(matches!(
        peer.recv().await,
        Some(PeerOutput::Close(_)) | None
    ));
    assert!(
        host.operator(&json!({"action":"settings_read_release","activation":armed["activation"]}))
            .await
            .is_err()
    );
    assert!(
        events(&path)
            .iter()
            .any(|e| e["kind"] == "settings_read_hold_discarded"
                && e["activation"] == armed["activation"]
                && e["reason"] == "deadline")
    );
    assert_eq!(
        peer.close().await.unwrap_err(),
        "modelled settings read hold retired"
    );
    host.shutdown().await.unwrap();
}

#[tokio::test]
async fn reset_retirement_remains_error_even_after_explicit_close() {
    let (mut host, path) = fixture();
    let peer = admit(&mut host).await;
    let armed = arm(&mut host).await;
    send(&peer, settings(), 2).await;
    held(&mut host).await;
    host.operator(&json!({"action":"reset"})).await.unwrap();
    assert_eq!(
        peer.close().await.unwrap_err(),
        "modelled settings read hold retired"
    );
    let discarded = events(&path)
        .into_iter()
        .find(|e| {
            e["kind"] == "settings_read_hold_discarded" && e["activation"] == armed["activation"]
        })
        .unwrap();
    assert_eq!(discarded["reason"], "reset");
    let mut next = admit(&mut host).await;
    send(&next, settings(), 2).await;
    reply(&mut next, 2).await;
    next.close().await.unwrap();
    host.shutdown().await.unwrap();
}
