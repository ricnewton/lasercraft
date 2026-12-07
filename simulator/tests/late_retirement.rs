//! Independent host regression for cancellation of a delayed instruction reply.
use crate::support::framing_client;
use framing_client::{unpack, wire};
use lasercraft_simulator::{
    cli::Config,
    host::SimulatorHost,
    memory::{MemoryPeer, PeerOutput, Role},
};
use serde_json::{Value, json};
use std::{net::Ipv4Addr, path::PathBuf, time::Duration};

struct Inhibit {
    stop: Option<std::sync::mpsc::Sender<()>>,
    task: Option<tokio::task::JoinHandle<()>>,
}
impl Inhibit {
    fn new() -> Self {
        let (stop, held) = std::sync::mpsc::channel::<()>();
        let task = tokio::task::spawn_blocking(move || {
            let _ = held.recv();
        });
        Self {
            stop: Some(stop),
            task: Some(task),
        }
    }
    async fn finish(mut self) {
        self.stop.take();
        self.task.take().unwrap().await.unwrap();
    }
}
impl Drop for Inhibit {
    fn drop(&mut self) {
        self.stop.take();
    }
}
async fn watchdog<T>(future: impl std::future::Future<Output = T>) -> Result<T, &'static str> {
    let (cancel, held) = std::sync::mpsc::channel::<()>();
    let (expired, expiry) = tokio::sync::oneshot::channel();
    let timer = tokio::task::spawn_blocking(move || {
        if held.recv_timeout(Duration::from_secs(2)).is_err() {
            let _ = expired.send(());
        }
    });
    let result = tokio::select! {result=future=>Ok(result),_=expiry=>Err("real infrastructure watchdog; product clock did not advance")};
    drop(cancel);
    timer.await.unwrap();
    result
}
fn fixture() -> (SimulatorHost, PathBuf) {
    let base = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/reliability/sim-build")
        });
    let output = base.join("late-retirement-evidence").join(format!(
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
    let PeerOutput::Binary(raw) = watchdog(peer.recv()).await.unwrap().unwrap() else {
        panic!("unexpected close")
    };
    let (kind, body) = unpack(&raw);
    assert_eq!(kind, 4);
    let response: Value = serde_json::from_slice(body).unwrap();
    assert_eq!(response["transactionId"], id);
    assert_eq!(response["code"], 0);
}
async fn delayed(host: &mut SimulatorHost, path: &std::path::Path) -> MemoryPeer {
    let mut peer = host.connect("late-owner", Role::Instruction).unwrap();
    send(&peer,json!({"method":"GET","url":"/v1/user/parity","params":{},"data":{"userID":"mk-guest","userKey":"bWFrZWJsb2NrLXh0b29s","timezone":"UTC","token":""}}),1).await;
    reply(&mut peer, 1).await;
    host.operator(&json!({"action":"fault","kind":"late"}))
        .await
        .unwrap();
    send(
        &peer,
        json!({"method":"GET","url":"/v1/device/machineInfo","params":{},"data":{}}),
        2,
    )
    .await;
    // The host consumes the selector while servicing this instruction. One
    // actor round and yield observe its first pending await, without time advance.
    watchdog(async {
        loop {
            let state = host.operator(&json!({"action":"query"})).await.unwrap();
            let trace = std::fs::read_to_string(path.join("trace.jsonl")).unwrap();
            if state["state"]["fault"].is_null()
                && trace.lines().any(|line| {
                    let event: Value = serde_json::from_str(line).unwrap();
                    event["kind"] == "instruction_delay_started" && event["transaction_id"] == 2
                })
            {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(peer.pending_output_frames(), 0);
    peer
}
#[tokio::test(start_paused = true)]
async fn late_reply_owner_close_joins_without_advancing_time_and_next_owner_admits() {
    let inhibit = Inhibit::new();
    let (mut host, path) = fixture();
    let peer = delayed(&mut host, &path).await;
    let connection = peer.connection_id();
    let before = tokio::time::Instant::now();
    let closed = watchdog(peer.close()).await;
    assert_eq!(tokio::time::Instant::now(), before);
    closed.expect("delay must cancel on owner close").unwrap();
    let trace = std::fs::read_to_string(path.join("trace.jsonl")).unwrap();
    assert!(trace.lines().any(|line| {
        let event: Value = serde_json::from_str(line).unwrap();
        event["kind"] == "instruction_delay_cancelled"
            && event["connection"] == connection
            && event["transaction_id"] == 2
            && event["generation"] == 1
    }));
    let mut next = host.connect("late-owner", Role::Instruction).unwrap();
    assert_eq!(next.generation(), 2);
    send(&next,json!({"method":"GET","url":"/v1/user/parity","params":{},"data":{"userID":"mk-guest","userKey":"bWFrZWJsb2NrLXh0b29s","timezone":"UTC","token":""}}),1).await;
    reply(&mut next, 1).await;
    watchdog(next.close()).await.unwrap().unwrap();
    watchdog(host.shutdown()).await.unwrap().unwrap();
    inhibit.finish().await;
}
#[tokio::test(start_paused = true)]
async fn late_reply_host_shutdown_joins_without_advancing_time() {
    let inhibit = Inhibit::new();
    let (mut host, path) = fixture();
    let _peer = delayed(&mut host, &path).await;
    let before = tokio::time::Instant::now();
    watchdog(host.shutdown())
        .await
        .expect("shutdown must cancel delayed instruction")
        .unwrap();
    assert_eq!(tokio::time::Instant::now(), before);
    inhibit.finish().await;
}
#[tokio::test(start_paused = true)]
async fn live_late_reply_preserves_full_ten_second_delay() {
    let inhibit = Inhibit::new();
    let (mut host, path) = fixture();
    let mut peer = delayed(&mut host, &path).await;
    tokio::time::advance(Duration::from_millis(9999)).await;
    tokio::task::yield_now().await;
    assert_eq!(peer.pending_output_frames(), 0);
    tokio::time::advance(Duration::from_millis(1)).await;
    reply(&mut peer, 2).await;
    watchdog(peer.close()).await.unwrap().unwrap();
    watchdog(host.shutdown()).await.unwrap().unwrap();
    inhibit.finish().await;
}
