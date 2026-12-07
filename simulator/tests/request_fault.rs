//! Independent host regression for bounded owner-scoped route fault selection.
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
    let output = base.join("request-fault-evidence").join(format!(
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
#[tokio::test]
async fn selected_occurrence_ignores_other_routes_and_fires_once_with_owner_receipt() {
    let (mut host, path) = fixture();
    let mut peer = admit(&mut host).await;
    let armed = host.operator(&json!({"action":"request_fault","kind":"malformed","route":"/v1/device/machineInfo","occurrence":2})).await.unwrap()["request_fault"].clone();
    send(&peer, request("/v1/device/runtime-infos"), 2).await;
    reply(&mut peer, 2).await;
    send(&peer, request("/v1/device/machineInfo"), 3).await;
    reply(&mut peer, 3).await;
    assert!(
        !events(&path)
            .iter()
            .any(|e| e["kind"] == "request_fault_fired")
    );
    send(&peer, request("/v1/device/machineInfo"), 4).await;
    let PeerOutput::Binary(raw) = tokio::time::timeout(Duration::from_secs(2), peer.recv())
        .await
        .unwrap()
        .unwrap()
    else {
        panic!("expected malformed binary")
    };
    let (kind, body) = unpack(&raw);
    assert_eq!(kind, 4);
    assert!(serde_json::from_slice::<Value>(body).is_err());
    send(&peer, request("/v1/device/machineInfo"), 5).await;
    reply(&mut peer, 5).await;
    let log = events(&path);
    let fired: Vec<_> = log
        .iter()
        .filter(|e| e["kind"] == "request_fault_fired")
        .collect();
    assert_eq!(fired.len(), 1);
    assert_eq!(fired[0]["activation"], armed["activation"]);
    assert_eq!(fired[0]["transaction_id"], 4);
    assert_eq!(fired[0]["connection"], peer.connection_id());
    assert_eq!(fired[0]["generation"], peer.generation());
    // The old unselected fault still targets the next instruction.
    host.operator(&json!({"action":"fault","kind":"refuse"}))
        .await
        .unwrap();
    send(&peer, request("/v1/device/machineInfo"), 6).await;
    let PeerOutput::Binary(raw) = tokio::time::timeout(Duration::from_secs(2), peer.recv())
        .await
        .unwrap()
        .unwrap()
    else {
        panic!("reply")
    };
    let (_, body) = unpack(&raw);
    assert_eq!(serde_json::from_slice::<Value>(body).unwrap()["code"], -1);
    peer.close().await.unwrap();
    host.shutdown().await.unwrap();
}
#[tokio::test]
async fn selected_fault_cannot_cross_owner_generation_and_rejects_invalid_or_conflicting_activation()
 {
    let (mut host, path) = fixture();
    let command =
        json!({"action":"request_fault","kind":"disconnect","route":"/v1/device/runtime-infos"});
    assert!(host.operator(&command).await.is_err());
    let peer = admit(&mut host).await;
    for invalid in [
        json!({"occurrence":0}),
        json!({"occurrence":33}),
        json!({"occurrence":1.5}),
        json!({"kind":"unsupported-fault"}),
        json!({"kind":"late","route":"/v1/device/machineInfo"}),
        json!({"kind":"wrong-id","route":"/v1/peripheral/list"}),
        json!({"route":"x"}),
        json!({"extra":true}),
    ] {
        let mut bad = command.clone();
        bad.as_object_mut()
            .unwrap()
            .extend(invalid.as_object().unwrap().clone());
        assert!(
            host.operator(&bad).await.is_err(),
            "accepted invalid fault: {bad}"
        );
    }
    let armed = host.operator(&command).await.unwrap()["request_fault"].clone();
    assert!(host.operator(&command).await.is_err());
    assert!(
        host.operator(&json!({"action":"fault","kind":"refuse"}))
            .await
            .is_err()
    );
    peer.close().await.unwrap();
    let mut next = admit(&mut host).await;
    assert_eq!(next.generation(), 2);
    send(&next, request("/v1/device/runtime-infos"), 2).await;
    reply(&mut next, 2).await;
    let log = events(&path);
    assert!(!log.iter().any(|e| e["kind"] == "request_fault_fired"));
    assert!(
        log.iter()
            .any(|e| e["kind"] == "request_fault_discarded"
                && e["activation"] == armed["activation"])
    );
    let again = host.operator(&command).await.unwrap()["request_fault"].clone();
    assert!(again["activation"].as_u64() > armed["activation"].as_u64());
    send(&next, request("/v1/device/runtime-infos"), 3).await;
    assert!(matches!(
        tokio::time::timeout(Duration::from_secs(2), next.recv())
            .await
            .unwrap(),
        Some(PeerOutput::Close(_)) | None
    ));
    next.close().await.unwrap();
    host.shutdown().await.unwrap();
}

#[tokio::test]
async fn placement_wrong_id_is_supported_once_with_exact_receipt_and_next_request() {
    let (mut host, path) = fixture();
    let mut peer = admit(&mut host).await;
    let armed = host
        .operator(
            &json!({"action":"request_fault","kind":"wrong-id","route":"/v1/peripheral/param"}),
        )
        .await
        .unwrap()["request_fault"]
        .clone();
    send(&peer, request("/v1/device/runtime-infos"), 40).await;
    reply(&mut peer, 40).await;
    assert!(
        !events(&path)
            .iter()
            .any(|e| e["kind"] == "request_fault_fired")
    );
    let placement = json!({"method":"GET","url":"/v1/peripheral/param","params":{"type":"workhead_ID"},"data":{"action":"get"}});
    send(&peer, placement.clone(), 42).await;
    reply(&mut peer, 43).await; // The independently injected response changes only correlation.
    send(&peer, placement, 44).await;
    reply(&mut peer, 44).await;
    let log = events(&path);
    let fired: Vec<_> = log
        .iter()
        .filter(|e| e["kind"] == "request_fault_fired")
        .collect();
    assert_eq!(fired.len(), 1);
    assert_eq!(fired[0]["activation"], armed["activation"]);
    assert_eq!(fired[0]["transaction_id"], 42);
    assert_eq!(fired[0]["connection"], peer.connection_id());
    assert_eq!(fired[0]["generation"], peer.generation());
    peer.close().await.unwrap();
    host.shutdown().await.unwrap();
}

#[tokio::test]
async fn malformed_fault_replacement_retirement_and_rearm_receipts() {
    const ROUTE: &str = "/v1/device/runtime-infos";

    let (mut host, path) = fixture();

    let first = admit(&mut host).await;
    assert_eq!(first.connection_id(), 1);
    assert_eq!(first.generation(), 1);

    assert_eq!(
        host.operator(&json!({
            "action": "request_fault",
            "kind": "malformed",
            "route": ROUTE,
            "occurrence": 1
        }))
        .await,
        Ok(json!({
            "ok": true,
            "request_fault": {
                "activation": 1,
                "fault_kind": "malformed",
                "route": ROUTE,
                "occurrence": 1,
                "connection": 1,
                "generation": 1,
                "semantics": "modelled"
            }
        }))
    );

    // A valid replacement must neither replace activation 1 nor consume an
    // activation number.
    assert_eq!(
        host.operator(&json!({
            "action": "request_fault",
            "kind": "malformed",
            "route": "/v1/peripheral/param",
            "occurrence": 2
        }))
        .await,
        Err("conflicting fault already armed".to_owned())
    );

    // Reviewer-added malformed activation while the original remains armed:
    // parsing refusal must not consume an activation or replace its owner.
    assert_eq!(
        host.operator(&json!({
            "action": "request_fault",
            "kind": "malformed",
            "route": ROUTE,
            "occurrence": 0
        }))
        .await,
        Err("request fault occurrence".to_owned())
    );

    // Retire activation 1 without firing it; close joins that retirement.
    first.close().await.unwrap();

    let mut second = admit(&mut host).await;
    assert_eq!(second.connection_id(), 2);
    assert_eq!(second.generation(), 2);

    // The retired generation's malformed fault must not leak into its
    // replacement before a new fault is armed.
    send(&second, request(ROUTE), 2).await;
    reply(&mut second, 2).await;

    assert_eq!(
        host.operator(&json!({
            "action": "request_fault",
            "kind": "malformed",
            "route": ROUTE,
            "occurrence": 1
        }))
        .await,
        Ok(json!({
            "ok": true,
            "request_fault": {
                "activation": 2,
                "fault_kind": "malformed",
                "route": ROUTE,
                "occurrence": 1,
                "connection": 2,
                "generation": 2,
                "semantics": "modelled"
            }
        }))
    );

    send(&second, request(ROUTE), 3).await;
    let PeerOutput::Binary(raw) = tokio::time::timeout(Duration::from_secs(2), second.recv())
        .await
        .unwrap()
        .unwrap()
    else {
        panic!("unexpected close instead of malformed reply")
    };
    let (kind, body) = unpack(&raw);
    assert_eq!(kind, 4);
    assert!(
        serde_json::from_slice::<Value>(body).is_err(),
        "activation 2 must produce invalid JSON"
    );

    // The malformed response is one-shot and must not corrupt correlation or
    // successful processing of the next identical request.
    send(&second, request(ROUTE), 4).await;
    reply(&mut second, 4).await;

    // Activation 2 has fired, so this retirement must not emit another
    // request_fault_discarded receipt.
    second.close().await.unwrap();
    host.shutdown().await.unwrap();

    let trace = events(&path);
    let receipts: Vec<Value> = trace
        .iter()
        .filter(|event| {
            event["kind"]
                .as_str()
                .is_some_and(|kind| kind.starts_with("request_fault_"))
        })
        .map(|event| {
            json!({
                "kind": event["kind"],
                "activation": event["activation"],
                "fault_kind": event["fault_kind"],
                "route": event["route"],
                "occurrence": event["occurrence"],
                "connection": event["connection"],
                "generation": event["generation"],
                "reason": event["reason"],
                "transaction_id": event["transaction_id"],
                "semantics": event["semantics"]
            })
        })
        .collect();

    let expected = vec![
        json!({
            "kind": "request_fault_armed",
            "activation": 1,
            "fault_kind": "malformed",
            "route": ROUTE,
            "occurrence": 1,
            "connection": 1,
            "generation": 1,
            "reason": null,
            "transaction_id": null,
            "semantics": "modelled"
        }),
        json!({
            "kind": "request_fault_discarded",
            "activation": 1,
            "fault_kind": null,
            "route": null,
            "occurrence": null,
            "connection": 1,
            "generation": 1,
            "reason": "owner_retired",
            "transaction_id": null,
            "semantics": "modelled"
        }),
        json!({
            "kind": "request_fault_armed",
            "activation": 2,
            "fault_kind": "malformed",
            "route": ROUTE,
            "occurrence": 1,
            "connection": 2,
            "generation": 2,
            "reason": null,
            "transaction_id": null,
            "semantics": "modelled"
        }),
        json!({
            "kind": "request_fault_fired",
            "activation": 2,
            "fault_kind": "malformed",
            "route": ROUTE,
            "occurrence": null,
            "connection": 2,
            "generation": 2,
            "reason": null,
            "transaction_id": 3,
            "semantics": "modelled"
        }),
    ];
    assert_eq!(receipts, expected);

    // Single negative-control mutation: attribute the firing to retired
    // generation 1. The same finalized-trace oracle must reject it.
    let mut negative_control = receipts;
    negative_control[3]["generation"] = json!(1);
    let rejected = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        assert_eq!(negative_control, expected);
    }));
    assert!(
        rejected.is_err(),
        "trace oracle accepted a stale-generation firing"
    );
}
