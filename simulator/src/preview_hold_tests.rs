//! Actual loopback operator TCP tests; independent model setup, no production codec.
use super::operator_reply_tests::{model_host, tcp_call, tcp_held};
use super::*;
use crate::operator_reply_hold::ReplyHold;
fn install(shared: &Shared, x: f64) -> u64 {
    let source = format!(
        "G21\nG90\nG0 X{x} Y20\nM3 S1000\nG1 X{} Y20 F600\nG1 X{} Y30\nM5\n",
        x + 10.,
        x + 10.
    );
    let mut s = shared.state.lock().unwrap();
    s.machine
        .install_preview(crate::toolpath::Preview::from_transfer(source.as_bytes()));
    s.machine.preview_snapshot(0, 1024)["id"].as_u64().unwrap()
}
#[tokio::test]
async fn actual_tcp_final_page_keeps_old_success_after_model_replacement_and_next_read_recovers() {
    let mut host = model_host();
    let shared = host.shared.clone();
    let sink = shared.clone();
    let hold = Arc::new(ReplyHold::new(true, move |v| {
        sink.event("operator_reply_fixture", v)
    }));
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();
    let (tx, mut rx) = tokio::sync::oneshot::channel();
    let h = hold.clone();
    let sh = shared.clone();
    let server = tokio::spawn(async move {
        let mut tasks = tokio::task::JoinSet::new();
        loop {
            tokio::select! {_=&mut rx=>break,r=listener.accept()=>{let(s,_)=r.unwrap();let h=h.clone();let sh=sh.clone();tasks.spawn(async move{operator_connection(Box::new(s),&sh,&h).await});},r=tasks.join_next(),if !tasks.is_empty()=>{r.unwrap().unwrap().unwrap();}}
        }
        h.close();
        while let Some(r) = tasks.join_next().await {
            r.unwrap().unwrap();
        }
    });
    let old = install(&shared, 20.);
    let arm = tcp_call(
        addr,
        json!({"action":"operator_reply_arm","target":"preview_final","deadline_ms":4000}),
    )
    .await;
    assert_eq!(arm["ok"], true);
    // Nonfinal success and stale-ID refusal cannot consume the armed final-page slot.
    assert_eq!(
        tcp_call(
            addr,
            json!({"action":"preview","id":old,"offset":0,"limit":1})
        )
        .await["ok"],
        true
    );
    assert_eq!(
        tcp_call(
            addr,
            json!({"action":"preview","id":old+99,"offset":2,"limit":1})
        )
        .await["ok"],
        false
    );
    let expected = shared.state.lock().unwrap().machine.preview_snapshot(2, 1);
    let client = tokio::spawn(tcp_call(
        addr,
        json!({"action":"preview","id":old,"offset":2,"limit":1}),
    ));
    let request = tcp_held(addr, "preview").await;
    assert!(!client.is_finished());
    let new = install(&shared, 100.);
    assert_ne!(new, old);
    assert_eq!(
        tcp_call(addr, json!({"action":"query"})).await["state"]["playback"]["id"],
        new
    );
    assert_eq!(tcp_call(addr,json!({"action":"operator_reply_release","activation":arm["activation"],"request_id":request,"outcome":"original"})).await["ok"],true);
    let reply = client.await.unwrap();
    assert_eq!(reply, json!({"ok":true,"playback":expected}));
    let q = tcp_call(addr, json!({"action":"operator_reply_query"})).await;
    let receipt = q["receipts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["request_id"] == request && r["phase"] == "received")
        .unwrap();
    assert_eq!(receipt["preview_id"], old);
    assert_eq!(receipt["offset"], 2);
    assert_eq!(receipt["total_segments"], 3);
    assert_eq!(
        receipt["response_sha256"],
        format!("{:x}", Sha256::digest(serde_json::to_vec(&reply).unwrap()))
    );
    assert_eq!(
        tcp_call(
            addr,
            json!({"action":"preview","id":new,"offset":0,"limit":1024})
        )
        .await["playback"]["segments"][1]["to"],
        json!([110., 20.])
    );
    // A fresh hold is not releasable by the prior activation/request pair.
    let next = tcp_call(
        addr,
        json!({"action":"operator_reply_arm","target":"preview_final","deadline_ms":4000}),
    )
    .await;
    let pending = tokio::spawn(tcp_call(
        addr,
        json!({"action":"preview","id":new,"offset":0,"limit":1024}),
    ));
    let _ = tcp_held(addr, "preview").await;
    assert_ne!(next["activation"], arm["activation"]);
    assert_eq!(tcp_call(addr,json!({"action":"operator_reply_release","activation":arm["activation"],"request_id":request,"outcome":"original"})).await["ok"],false);
    assert_eq!(
        tcp_call(addr, json!({"action":"operator_reply_reset"})).await["ok"],
        true
    );
    assert_eq!(pending.await.unwrap()["ok"], false);
    let expiry = tcp_call(
        addr,
        json!({"action":"operator_reply_arm","target":"preview_final","deadline_ms":100}),
    )
    .await;
    assert_eq!(expiry["ok"], true);
    let expired = tokio::spawn(tcp_call(
        addr,
        json!({"action":"preview","id":new,"offset":0,"limit":1024}),
    ));
    let _ = tcp_held(addr, "preview").await;
    assert_eq!(expired.await.unwrap()["ok"], false);
    let q = tcp_call(addr, json!({"action":"operator_reply_query"})).await;
    assert!(
        q["receipts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["activation"] == expiry["activation"] && r["phase"] == "expired")
    );
    assert_eq!(
        tcp_call(
            addr,
            json!({"action":"operator_reply_arm","target":"preview_final","deadline_ms":4000})
        )
        .await["ok"],
        true
    );
    let pending = tokio::spawn(tcp_call(
        addr,
        json!({"action":"preview","id":new,"offset":0,"limit":1024}),
    ));
    let _ = tcp_held(addr, "preview").await;
    tx.send(()).unwrap();
    server.await.unwrap();
    assert_eq!(pending.await.unwrap()["ok"], false);
    host.shutdown().await.unwrap();
}
