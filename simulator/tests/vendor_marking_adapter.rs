//! Vendor marking against the independent simulator runtime. Requests come from
//! the pinned Studio corpus.

use crate::support::framing_client;

use framing_client::{ROOT, Simulator, Socket, code, operator_line, unpack, wire};
use futures_util::{SinkExt, StreamExt};
use md5::Digest;
use serde_json::{Value, json};
use std::{
    path::Path,
    time::{Duration, Instant},
};
use tokio::time::{sleep, timeout};
use tokio_tungstenite::tungstenite::Message;

/// Waits below poll simulator state; this only bounds a hang, so it is generous
/// enough for a fully loaded 4-core machine.
const HANG_GUARD: Duration = Duration::from_secs(20);
struct Vendor {
    sim: Simulator,
    template: Value,
    events: Vec<Value>,
}
impl Vendor {
    async fn new(enabled: bool) -> Self {
        let mut vendor = Self::new_unadmitted(enabled).await;
        vendor.sim.admitted().await;
        vendor
    }
    async fn new_unadmitted(enabled: bool) -> Self {
        let sim = Simulator::spawn_with_studio_events(enabled).await;
        let corpus: Value =
            serde_json::from_slice(
                &std::fs::read(Path::new(ROOT).join(
                    "tests/fixtures/evidence/simulator-vendor-marking-contract-01/corpus.json",
                ))
                .unwrap(),
            )
            .unwrap();
        let template = corpus["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|case| case["name"] == "open exact exit then enter")
            .unwrap()["actual"][1]
            .clone();
        Self {
            sim,
            template,
            events: Vec::new(),
        }
    }
    async fn receive(&mut self) -> Value {
        let msg = timeout(HANG_GUARD, self.sim.ws.as_mut().unwrap().next())
            .await
            .unwrap()
            .expect("instruction closed")
            .unwrap();
        let data = msg.into_data();
        let (kind, body) = unpack(&data);
        assert_eq!(kind, 4);
        let value: Value = serde_json::from_slice(body).unwrap();
        if value["type"] != "response" {
            self.events.push(value.clone());
        }
        value
    }
    async fn send(&mut self, mut request: Value) -> u64 {
        let id = self.sim.next_id;
        self.sim.next_id += 1;
        request["timestamp"] = json!(1_700_000_000_123_u64);
        request["transactionId"] = json!(id);
        self.sim
            .ws
            .as_mut()
            .unwrap()
            .send(Message::Binary(
                wire(4, &serde_json::to_vec(&request).unwrap()).into(),
            ))
            .await
            .unwrap();
        id
    }
    async fn send_raw(&mut self, request: &Value) {
        self.sim
            .ws
            .as_mut()
            .unwrap()
            .send(Message::Binary(
                wire(4, &serde_json::to_vec(request).unwrap()).into(),
            ))
            .await
            .unwrap();
    }
    // One overall deadline and frame budget cover unsolicited Studio events.
    // A different response ID is a failure, never a response to skip/retry.
    async fn response(&mut self, id: &Value) -> Value {
        timeout(HANG_GUARD, async {
            for _ in 0..128 {
                let reply = self.receive().await;
                if reply["type"] == "response" {
                    assert_eq!(&reply["transactionId"], id, "{reply}");
                    return reply;
                }
            }
            panic!("response exceeded128 inbound frames");
        })
        .await
        .expect("correlated response exceeded overall4s deadline")
    }
    async fn request(&mut self, request: Value) -> (Value, Value) {
        let mut request = request;
        let id = self.send(request.clone()).await;
        request["timestamp"] = json!(1_700_000_000_123_u64);
        request["transactionId"] = json!(id);
        let reply = self.response(&json!(id)).await;
        (request, reply)
    }
    async fn request_exact(&mut self, request: Value) -> Value {
        let id = request["transactionId"].clone();
        self.send_raw(&request).await;
        self.response(&id).await
    }
    async fn mark(&mut self, action: &str) -> (Value, Value) {
        let mut request = self.template.clone();
        request["data"] = json!({"action":action});
        self.request(request).await
    }
    async fn begin(&mut self) -> Vec<Value> {
        let mut exchanges = Vec::new();
        for action in ["exit", "enter"] {
            let (request, reply) = self.mark(action).await;
            assert_eq!(code(&reply), 0, "{reply}");
            exchanges.push(json!({"request":request,"reply":reply}));
        }
        exchanges
    }
    async fn point(&mut self, x: f64, y: f64) -> Value {
        assert_eq!(
            self.sim
                .operator("move", json!({"x":x,"y":y,"units":"mm"}))
                .await["ok"],
            true
        );
        assert_eq!(
            self.sim.operator("vendor_mark_point", json!({})).await["ok"],
            true
        );
        loop {
            let frame = self.receive().await;
            if frame["data"]["type"] == "MODE_CHANGE" && frame["data"]["module"] == "LASER_HEAD" {
                assert_eq!(frame["data"]["info"], json!({"x":x,"y":y}));
                return frame;
            }
        }
    }
    async fn instruction(
        &mut self,
        method: &str,
        route: &str,
        params: Value,
        data: Value,
    ) -> Value {
        self.request(json!({"method":method,"url":route,"params":params,"data":data}))
            .await
            .1
    }
    async fn refused(&mut self, request: Value) -> (Value, Value) {
        let before = self.sim.status().await;
        let sent = self.sent_points();
        let exchange = self.request(request).await;
        assert_ne!(code(&exchange.1), 0, "{:?}", exchange.1);
        assert_eq!(self.sim.status().await, before);
        assert_eq!(self.sent_points(), sent);
        exchange
    }
    fn sent_points(&self) -> usize {
        std::fs::read_to_string(self.sim.out.join("trace.jsonl"))
            .unwrap_or_default()
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .filter(|entry| entry["kind"] == "vendor_mark_point_sent")
            .count()
    }
    async fn held(&self, stage: &str) {
        let deadline = Instant::now() + HANG_GUARD;
        loop {
            let held = std::fs::read_to_string(self.sim.out.join("trace.jsonl"))
                .unwrap_or_default()
                .lines()
                .filter_map(|line| serde_json::from_str::<Value>(line).ok())
                .any(|entry| entry["kind"] == "vendor_mark_held" && entry["stage"] == stage);
            if held {
                return;
            }
            assert!(Instant::now() < deadline, "held stage {stage} not reached");
            sleep(Duration::from_millis(10)).await;
        }
    }
    async fn reconnect(&mut self) {
        if let Some(mut ws) = self.sim.ws.take() {
            let _ = ws.close(None).await;
        }
        if let Some(mut ws) = self.sim.file_ws.take() {
            let _ = ws.close(None).await;
        }
        // Sending Close does not wait for the simulator to retire the old
        // instruction owner, so a new upgrade can still meet it (409) on a
        // slow runner. Wait for the old owner to go before admitting again.
        let end = Instant::now() + HANG_GUARD;
        let ws = loop {
            match self.sim.try_role_typed("instruction").await {
                Ok(ws) => break ws,
                Err(framing_client::RoleError::Http(409)) if Instant::now() < end => {
                    sleep(Duration::from_millis(10)).await;
                }
                Err(error) => panic!("simulator role upgrade: {error:?}"),
            }
        };
        self.sim.ws = Some(ws);
        self.sim.admitted_on_current().await;
    }
    async fn reset(&mut self) {
        assert_eq!(self.sim.operator("reset", json!({})).await["ok"], true);
        self.reconnect().await;
    }
    async fn close(&mut self) {
        self.sim.close().await;
    }
}

fn mark_request(template: &Value, action: &str) -> Value {
    let mut request = template.clone();
    request["data"] = json!({"action":action});
    request
}
fn firmware_bytes() -> Vec<u8> {
    b"\x00\xffSIMULATOR-ONLY opaque non-ZIP/non-UTF8 firmware\x80".repeat(90)
}
fn firmware_requests() -> [Value; 2] {
    let corpus: Value = serde_json::from_slice(
        &std::fs::read(Path::new(ROOT).join("tests/fixtures/protocol/firmware-corpus.json"))
            .unwrap(),
    )
    .unwrap();
    let actual = &corpus["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "exact instruction requests")
        .unwrap()["actual"];
    [actual[0].clone(), actual[1].clone()]
}
async fn plan_firmware(v: &Vendor) {
    let bytes = firmware_bytes();
    assert_eq!(
        v.sim
            .operator(
                "firmware_plan",
                json!({"content_id":"xTool-m1-ultra-firmware",
        "size":bytes.len(),"sha256":format!("{:x}",sha2::Sha256::digest(&bytes)),
        "target_version":"40.41.018.2020.01.ht4"})
            )
            .await["ok"],
        true
    );
}
async fn ready_firmware(v: &mut Vendor) {
    assert_eq!(code(&v.request(firmware_requests()[0].clone()).await.1), 0);
}
async fn transfer_firmware(v: &mut Vendor) {
    let bytes = firmware_bytes();
    let descriptor = json!({"filetype":2,"filename":"package.img","filesize":bytes.len(),
        "digesttype":1,"digestdata":format!("{:x}",md5::Md5::digest(&bytes)),
        "channel":1,"packetsize":1024});
    assert_eq!(
        code(
            &v.instruction("PUT", "/v1/filetransfer/upload", json!({}), descriptor)
                .await
        ),
        0
    );
    v.sim.file_ws = Some(v.sim.role("file_stream").await);
    for _ in 0..2 {
        let frame = timeout(HANG_GUARD, v.sim.file_ws.as_mut().unwrap().next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let data = frame.into_data();
        let (kind, body) = unpack(&data);
        assert_eq!(kind, 33);
        let offset = body[2..7]
            .iter()
            .fold(0_usize, |n, b| n * 256 + usize::from(*b));
        let count = body[7..10]
            .iter()
            .fold(0_usize, |n, b| n * 256 + usize::from(*b));
        assert!(count > 0 && offset + count <= bytes.len());
        let mut at = offset;
        while at < offset + count {
            let end = (at + 1024).min(offset + count);
            let mut ack = vec![0x81, 0x01];
            ack.extend_from_slice(&(at as u64).to_be_bytes()[3..]);
            ack.extend_from_slice(&bytes[at..end]);
            v.sim
                .file_ws
                .as_mut()
                .unwrap()
                .send(Message::Binary(wire(161, &ack).into()))
                .await
                .unwrap();
            at = end;
        }
    }
    let finish = timeout(HANG_GUARD, v.sim.file_ws.as_mut().unwrap().next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let finish_data = finish.into_data();
    let (kind, body) = unpack(&finish_data);
    assert_eq!(kind, 4);
    let finish: Value = serde_json::from_slice(body).unwrap();
    assert_eq!(finish["data"], json!({"channel":1,"code":0}));
}
async fn upgrade_firmware(v: &mut Vendor) {
    assert_eq!(code(&v.request(firmware_requests()[1].clone()).await.1), 0);
}
async fn stage_firmware(v: &mut Vendor) -> u64 {
    plan_firmware(v).await;
    ready_firmware(v).await;
    transfer_firmware(v).await;
    let token = v.sim.status().await["firmware_attempt"]["token"]
        .as_u64()
        .unwrap();
    upgrade_firmware(v).await;
    token
}
async fn refused_operator(v: &Vendor, action: &str, args: Value) {
    let before = v.sim.status().await;
    assert_eq!(v.sim.operator(action, args).await["ok"], false);
    assert_eq!(v.sim.status().await, before);
}
async fn close_socket(socket: &mut Option<Socket>) {
    if let Some(mut ws) = socket.take() {
        let _ = ws.close(None).await;
    }
}

async fn expect_role_closed(ws: &mut Socket) {
    loop {
        let message = timeout(HANG_GUARD, ws.next()).await.unwrap();
        match message {
            None | Some(Err(_)) | Some(Ok(Message::Close(_))) => return,
            Some(Ok(_)) => (),
        }
    }
}

#[tokio::test]
async fn disconnect_during_held_reply_releases_owner() {
    let mut v = Vendor::new(true).await;
    assert_eq!(
        v.sim
            .operator("vendor_mark_hold", json!({"stage":"reply","enabled":true}))
            .await["ok"],
        true
    );
    v.send(mark_request(&v.template, "enter")).await;
    v.held("reply").await;
    close_socket(&mut v.sim.ws).await;
    let deadline = Instant::now() + HANG_GUARD;
    loop {
        match v.sim.try_role("instruction").await {
            Ok(ws) => {
                v.sim.ws = Some(ws);
                break;
            }
            Err(_) => {
                assert!(Instant::now() < deadline, "replacement owner deadline");
                sleep(Duration::from_millis(25)).await;
            }
        }
    }
    assert!(v.sim.status().await["marking"].is_null());
    assert_eq!(
        v.sim
            .operator("vendor_mark_hold", json!({"stage":"reply","enabled":false}))
            .await["ok"],
        true
    );
    let reply = v
        .instruction(
            "GET",
            "/v1/user/parity",
            json!({}),
            json!({
                "userID":"mk-guest","userKey":"bWFrZWJsb2NrLXh0b29s","timezone":"UTC","token":""
            }),
        )
        .await;
    assert_eq!(code(&reply), 0);
    v.close().await;
}

#[tokio::test]
async fn queued_point_exit_reenter_and_file_cleanup() {
    let mut v = Vendor::new(true).await;
    v.begin().await;
    let token = v.sim.status().await["marking"]["attempt_token"]
        .as_u64()
        .unwrap();
    assert_eq!(
        v.sim
            .operator("vendor_mark_hold", json!({"stage":"point","enabled":true}))
            .await["ok"],
        true
    );
    let operator = v.sim.runtime.connect_operator();
    let pending =
        tokio::spawn(async move { operator_line(operator, "vendor_mark_point", json!({})).await });
    v.held("point").await;
    v.mark("exit").await;
    v.mark("enter").await;
    let new = v.sim.status().await["marking"]["attempt_token"]
        .as_u64()
        .unwrap();
    assert!(new > token);
    assert_eq!(
        v.sim
            .operator("vendor_mark_hold", json!({"stage":"point","enabled":false}))
            .await["ok"],
        true
    );
    assert_eq!(pending.await.unwrap()["ok"], false);
    assert_eq!(v.sent_points(), 0);
    assert_eq!(v.sim.status().await["marking"]["attempt_token"], new);
    v.sim.file_ws = Some(v.sim.role("file_stream").await);
    close_socket(&mut v.sim.file_ws).await;
    assert_eq!(v.sim.status().await["marking"]["attempt_token"], new);
    v.point(11.1234, 22.4321).await;
    assert_eq!(v.sent_points(), 1);
    assert_eq!(
        v.sim
            .operator("vendor_mark_hold", json!({"stage":"point","enabled":true}))
            .await["ok"],
        true
    );
    let operator = v.sim.runtime.connect_operator();
    let pending =
        tokio::spawn(async move { operator_line(operator, "vendor_mark_point", json!({})).await });
    v.held("point").await;
    v.reconnect().await;
    assert_eq!(pending.await.unwrap()["ok"], false);
    assert!(v.sim.status().await["marking"].is_null());
    v.begin().await;
    assert!(
        v.sim.status().await["marking"]["attempt_token"]
            .as_u64()
            .unwrap()
            > new
    );
    assert_eq!(
        v.sim
            .operator("vendor_mark_hold", json!({"stage":"point","enabled":false}))
            .await["ok"],
        true
    );
    v.point(30.0, 40.0).await;
    assert_eq!(v.sent_points(), 2);
    v.close().await;
}

#[tokio::test]
async fn pending_reply_abort_reset_and_nonreused_tokens() {
    let mut v = Vendor::new(true).await;
    assert_eq!(
        v.sim
            .operator("vendor_mark_hold", json!({"stage":"reply","enabled":true}))
            .await["ok"],
        true
    );
    v.send(mark_request(&v.template, "enter")).await;
    v.held("reply").await;
    let token = v.sim.status().await["marking"]["attempt_token"]
        .as_u64()
        .unwrap();
    assert_eq!(
        v.sim.operator("vendor_mark_abort", json!({})).await["ok"],
        true
    );
    expect_role_closed(v.sim.ws.as_mut().unwrap()).await;
    assert_eq!(
        v.sim
            .operator("vendor_mark_hold", json!({"stage":"reply","enabled":false}))
            .await["ok"],
        true
    );
    v.reconnect().await;
    v.begin().await;
    let next = v.sim.status().await["marking"]["attempt_token"]
        .as_u64()
        .unwrap();
    assert!(next > token);
    assert_eq!(
        v.sim
            .operator("vendor_mark_hold", json!({"stage":"point","enabled":true}))
            .await["ok"],
        true
    );
    let operator = v.sim.runtime.connect_operator();
    let pending =
        tokio::spawn(async move { operator_line(operator, "vendor_mark_point", json!({})).await });
    v.held("point").await;
    v.reset().await;
    assert_eq!(pending.await.unwrap()["ok"], false);
    v.begin().await;
    assert!(
        v.sim.status().await["marking"]["attempt_token"]
            .as_u64()
            .unwrap()
            > next
    );
    v.mark("exit").await;
    assert_eq!(
        v.sim
            .operator("vendor_mark_hold", json!({"stage":"reply","enabled":true}))
            .await["ok"],
        true
    );
    v.send(mark_request(&v.template, "enter")).await;
    sleep(Duration::from_millis(40)).await;
    assert_eq!(v.sim.operator("reset", json!({})).await["ok"], true);
    expect_role_closed(v.sim.ws.as_mut().unwrap()).await;
    v.reconnect().await;
    v.begin().await;
    assert!(!v.sim.status().await["marking"].is_null());
    v.close().await;
}

#[tokio::test]
async fn startup_idle_cannot_cross_enter_acknowledgement() {
    let mut v = Vendor::new_unadmitted(true).await;
    v.sim.ws = Some(v.sim.role("instruction").await);
    assert_eq!(
        v.sim
            .operator(
                "vendor_mark_hold",
                json!({"stage":"startup","enabled":true})
            )
            .await["ok"],
        true
    );
    let parity = json!({"method":"GET","url":"/v1/user/parity","params":{},"data":{
        "userID":"mk-guest","userKey":"bWFrZWJsb2NrLXh0b29s","timezone":"UTC","token":""
    },"timestamp":1700000000123_u64,"transactionId":1});
    v.send_raw(&parity).await;
    v.held("startup").await;
    let mut enter = mark_request(&v.template, "enter");
    enter["timestamp"] = json!(1700000000123_u64);
    enter["transactionId"] = json!(1000);
    v.send_raw(&enter).await;
    assert_eq!(
        v.sim
            .operator(
                "vendor_mark_hold",
                json!({"stage":"startup","enabled":false})
            )
            .await["ok"],
        true
    );
    let mut replies = Vec::new();
    while replies.len() < 2 {
        let value = v.receive().await;
        if value["type"] == "response" {
            replies.push(value);
        }
    }
    assert_eq!(replies[0]["transactionId"], 1);
    assert_eq!(replies[1]["transactionId"], 1000);
    assert!(replies.iter().all(|r| code(r) == 0));
    let start = v.events.len();
    v.point(1.0, 2.0).await;
    assert!(!v.events[start..].iter().any(|e| e["url"] == "/work/mode"));
    assert!(!v.sim.status().await["marking"].is_null());
    v.close().await;
}

#[tokio::test]
async fn disabled_vendor_enter_refuses_without_mutation() {
    let mut v = Vendor::new(false).await;
    let before = v.sim.status().await;
    assert_eq!(code(&v.mark("exit").await.1), 0);
    v.refused(v.template.clone()).await;
    assert_eq!(v.sim.status().await, before);
    v.close().await;
}

#[tokio::test]
async fn exact_admission_refusal_and_operator_types() {
    let mut v = Vendor::new_unadmitted(true).await;
    v.sim.ws = Some(v.sim.role("instruction").await);
    v.refused(v.template.clone()).await;
    v.reconnect().await;
    let template = v.template.clone();
    let mut bad = Vec::new();
    for method in ["GET", "POST", "DELETE"] {
        let mut r = template.clone();
        r["method"] = json!(method);
        bad.push(r);
    }
    for (key, value) in [
        ("url", json!("/peripheral/calibrate_area")),
        ("params", json!({})),
        ("params", json!({"type":"calibrate_area","extra":1})),
        ("params", json!([])),
        ("params", Value::Null),
        ("data", json!([])),
        ("data", Value::Null),
        ("data", json!({})),
        ("data", json!({"action":"enter","shape":"RECT"})),
    ] {
        let mut r = template.clone();
        r[key] = value;
        bad.push(r);
    }
    for action in [
        json!("end"),
        json!("cancel"),
        json!("ENTER"),
        json!(""),
        json!(true),
        json!(1),
        json!([]),
        json!({}),
    ] {
        let mut r = template.clone();
        r["data"] = json!({"action":action});
        bad.push(r);
    }
    for request in bad {
        v.refused(request).await;
    }
    for (key, value) in [
        ("timestamp", json!(true)),
        ("timestamp", json!(-1)),
        ("transactionId", json!(65501)),
        ("transactionId", json!(65510)),
    ] {
        let before = v.sim.status().await;
        let mut request = template.clone();
        request["timestamp"] = json!(1700000000123_u64);
        request["transactionId"] = json!(v.sim.next_id);
        v.sim.next_id += 1;
        request[key] = value;
        assert_ne!(code(&v.request_exact(request).await), 0);
        assert_eq!(v.sim.status().await, before);
    }
    // Queue a genuine independent Studio event before sending the malformed
    // numeric request. A trace receipt proves enqueue order; no timing guess.
    let studio_trace = v.sim.out.join("trace.jsonl");
    let studio_events = || {
        std::fs::read_to_string(&studio_trace)
            .unwrap()
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .filter(|entry| entry["kind"] == "studio_event_sent")
            .count()
    };
    let previous_events = studio_events();
    assert_eq!(
        v.sim.operator("advance", json!({"ms":100})).await["ok"],
        true
    );
    let queued_deadline = Instant::now() + HANG_GUARD;
    while studio_events() == previous_events {
        assert!(
            Instant::now() < queued_deadline,
            "Studio event was not queued"
        );
        tokio::task::yield_now().await;
    }
    let before = v.sim.status().await;
    let mut huge_request = template.clone();
    huge_request["timestamp"] = json!(1700000000123_u64);
    huge_request["transactionId"] = json!(v.sim.next_id);
    v.sim.next_id += 1;
    let huge_body = huge_request.to_string().replace(
        "\"timestamp\":1700000000123",
        &format!("\"timestamp\":1{}", "0".repeat(400)),
    );
    assert_ne!(huge_body, huge_request.to_string());
    let received_events_before = v.events.len();
    v.sim
        .ws
        .as_mut()
        .unwrap()
        .send(Message::Binary(wire(4, huge_body.as_bytes()).into()))
        .await
        .unwrap();
    // The independent decoder preserves sibling transactionId for an
    // oversized numeric literal and refuses it before domain mutation.
    let huge_reply = v.response(&huge_request["transactionId"]).await;
    let evidence = v.sim.out.join("overflow-number-response.json");
    std::fs::write(&evidence, serde_json::to_vec_pretty(&json!({"request_body":huge_body,"expected_id":huge_request["transactionId"],"unsolicited_before_response":v.events[received_events_before..],"response":huge_reply,"queued_event_count_before":previous_events,"queued_event_count_after":studio_events()})).unwrap()).unwrap();
    println!("overflow-number evidence: {}", evidence.display());
    assert!(
        v.events.len() > received_events_before,
        "queued Studio event was not consumed before response"
    );
    assert_ne!(code(&huge_reply), 0);
    assert_eq!(v.sim.status().await, before);
    let mut extra = template.clone();
    extra["extra"] = json!(1);
    v.refused(extra).await;
    for id in [0_u64, 65_500] {
        let mut request = template.clone();
        request["timestamp"] = json!(1700000000123_u64);
        request["transactionId"] = json!(id);
        assert_eq!(code(&v.request_exact(request).await), 0);
        assert_eq!(code(&v.mark("exit").await.1), 0);
    }
    for value in [
        json!(true),
        json!(false),
        Value::Null,
        json!("1"),
        json!([]),
        json!({}),
        json!(-1),
        json!(301),
    ] {
        refused_operator(&v, "move", json!({"x":value,"y":2,"units":"mm"})).await;
    }
    refused_operator(&v, "vendor_mark_point", json!({})).await;
    v.begin().await;
    refused_operator(&v, "vendor_mark_point", json!({"extra":1})).await;
    for args in [
        json!({"stage":"other","enabled":true}),
        json!({"stage":"point","enabled":1}),
        json!({"stage":[],"enabled":true}),
    ] {
        refused_operator(&v, "vendor_mark_hold", args).await;
    }
    let before = v.sim.status().await;
    v.sim.client.push_str("-other");
    assert!(v.sim.try_role("instruction").await.is_err());
    assert!(v.sim.try_role("file_stream").await.is_err());
    v.sim.client.truncate(v.sim.client.len() - 6);
    assert_eq!(v.sim.status().await, before);
    for bad in [
        json!(true),
        json!(-1),
        json!(65511),
        json!("secret-sentinel"),
        json!({}),
        json!([]),
    ] {
        let mut request = template.clone();
        request["timestamp"] = json!(1700000000123_u64);
        request["transactionId"] = bad;
        v.send_raw(&request).await;
        expect_role_closed(v.sim.ws.as_mut().unwrap()).await;
        v.reconnect().await;
        assert!(v.sim.status().await["marking"].is_null());
        v.begin().await;
    }
    let trace = std::fs::read_to_string(v.sim.out.join("trace.jsonl")).unwrap();
    assert!(!trace.contains("secret-sentinel"));
    v.close().await;
}

#[tokio::test]
async fn active_vendor_marking_excludes_mutators_and_model_adapters() {
    let mut v = Vendor::new(true).await;
    v.begin().await;
    let requests = [
        (
            "PUT",
            "/simulator/marking/v1",
            json!({"action":"begin"}),
            json!({"schema":"lasercraft.simulator.marking.v1","marking_id":"x","shape":"rectangle"}),
        ),
        (
            "PUT",
            "/simulator/marking/v2",
            json!({"action":"begin"}),
            json!({"schema":"lasercraft.simulator.marking.v2","marking_id":"x","shape":"circle"}),
        ),
        (
            "PUT",
            "/simulator/automatic-distance/v1",
            json!({"action":"inspect"}),
            json!({"schema":"lasercraft.simulator.automatic-distance.v1","attempt_id":"x"}),
        ),
        (
            "PUT",
            "/v1/laser-head/parameter",
            json!({"canOpenGap":false}),
            json!({"action":"go_to","waitTime":2000,"f":8400,"x":83.5,"y":80}),
        ),
        (
            "PUT",
            "/v1/filetransfer/upload",
            json!({}),
            json!({"filetype":1,"filename":"tmpFrame.gcode","filesize":1,"digesttype":1,"digestdata":"0".repeat(32),"channel":1,"packetsize":1024}),
        ),
        (
            "PUT",
            "/v1/processing/upload/config",
            json!({"gcodeType":"combine","fileType":"normal","operate":"normal"}),
            json!({}),
        ),
        (
            "PUT",
            "/v1/processing/state",
            json!({"action":"pause"}),
            json!({}),
        ),
        (
            "PUT",
            "/v1/device/configs",
            json!({}),
            json!({"alias":"config","type":"user","kv":{"airassistCut":2}}),
        ),
    ];
    for (method, route, params, data) in requests {
        v.refused(json!({"method":method,"url":route,"params":params,"data":data}))
            .await;
    }
    for (action, args) in [
        (
            "firmware_plan",
            json!({"content_id":"xTool-m1-ultra-firmware","size":1,"sha256":"0".repeat(64),"target_version":"40.41.018.2020.01.ht4"}),
        ),
        ("start", json!({})),
        ("mark_point", json!({})),
        ("mark_point_mailbox_overflow", json!({})),
        ("mark_unknown_event_flood", json!({})),
        ("fault", json!({"kind":"mark-wrong-id"})),
    ] {
        refused_operator(&v, action, args).await;
    }
    v.mark("exit").await;
    for (route, version, shape) in [
        ("/simulator/marking/v1", "v1", "rectangle"),
        ("/simulator/marking/v2", "v2", "circle"),
    ] {
        assert_eq!(code(&v.instruction("PUT",route,json!({"action":"begin"}),json!({
            "schema":format!("lasercraft.simulator.marking.{version}"),"marking_id":"legacy","shape":shape
        })).await),0);
        v.refused(v.template.clone()).await;
        v.refused(mark_request(&v.template, "exit")).await;
        v.reset().await;
    }
    v.close().await;
}

#[tokio::test]
async fn competing_transfer_processing_distance_and_firmware_reservations() {
    let mut v = Vendor::new(true).await;
    let raw = b"G1 X1 Y1\n".repeat(150);
    let descriptor = json!({"filetype":1,"filename":"tmpFrame.gcode","filesize":raw.len(),
        "digesttype":1,"digestdata":format!("{:x}",md5::Md5::digest(&raw)),"channel":1,"packetsize":1024});
    async fn blocked(v: &mut Vendor) {
        v.refused(v.template.clone()).await;
        let before = v.sim.status().await;
        assert_eq!(code(&v.mark("exit").await.1), 0);
        assert_eq!(v.sim.status().await, before);
    }
    assert_eq!(
        code(
            &v.instruction("PUT", "/v1/filetransfer/upload", json!({}), descriptor)
                .await
        ),
        0
    );
    blocked(&mut v).await;
    v.sim.file_ws = Some(v.sim.role("file_stream").await);
    let first = timeout(HANG_GUARD, v.sim.file_ws.as_mut().unwrap().next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(unpack(&first.into_data()).0, 33);
    let mut partial = vec![0x81, 0x01];
    partial.extend_from_slice(&0_u64.to_be_bytes()[3..]);
    partial.push(raw[0]);
    v.sim
        .file_ws
        .as_mut()
        .unwrap()
        .send(Message::Binary(wire(161, &partial).into()))
        .await
        .unwrap();
    blocked(&mut v).await;
    v.reset().await;
    v.sim
        .transfer("tmp.gcode", b"G1 X1 Y1\n", Some(json!({})), false)
        .await;
    blocked(&mut v).await;
    assert_eq!(
        code(
            &v.instruction(
                "PUT",
                "/v1/processing/upload/config",
                json!({"gcodeType":"combine","fileType":"normal","operate":"normal"}),
                json!({})
            )
            .await
        ),
        0
    );
    for action in ["query", "start", "pause", "resume"] {
        assert_eq!(v.sim.operator(action, json!({})).await["ok"], true);
        blocked(&mut v).await;
    }
    assert_eq!(v.sim.operator("stop", json!({})).await["ok"], true);
    let stopped = v.sim.status().await;
    assert_eq!(stopped["status"], "WORK_STOPED");
    assert_eq!(stopped["transfer_phase"], "configured");
    assert_eq!(code(&v.mark("enter").await.1), 0);
    let collecting = v.sim.status().await;
    assert!(!collecting["marking"].is_null());
    for key in ["status", "transfer_phase", "task_id"] {
        assert_eq!(collecting[key], stopped[key]);
    }
    assert_eq!(code(&v.mark("exit").await.1), 0);
    assert_eq!(v.sim.status().await, stopped);
    v.reset().await;
    for vendor in [false, true] {
        assert_eq!(
            v.sim
                .operator("move", json!({"x":100,"y":80,"units":"mm"}))
                .await["ok"],
            true
        );
        if vendor {
            assert_eq!(
                code(
                    &v.instruction(
                        "PUT",
                        "/v1/laser-head/parameter",
                        json!({"canOpenGap":false}),
                        json!({"action":"go_to","waitTime":2000,"f":8400,"x":83.5,"y":80})
                    )
                    .await
                ),
                0
            );
        } else {
            assert_eq!(code(&v.instruction("PUT","/simulator/automatic-distance/v1",json!({"action":"inspect"}),
                json!({"schema":"lasercraft.simulator.automatic-distance.v1","attempt_id":"mark"})).await),0);
        }
        blocked(&mut v).await;
        v.reset().await;
    }
    plan_firmware(&v).await;
    blocked(&mut v).await;
    ready_firmware(&mut v).await;
    blocked(&mut v).await;
    transfer_firmware(&mut v).await;
    blocked(&mut v).await;
    upgrade_firmware(&mut v).await;
    blocked(&mut v).await;
    v.reconnect().await;
    blocked(&mut v).await;
    let token = v.sim.status().await["firmware_attempt"]["token"]
        .as_u64()
        .unwrap();
    assert_eq!(
        v.sim
            .operator("firmware_outcome", json!({"token":token,"result":"apply"}))
            .await["ok"],
        true
    );
    v.begin().await;
    refused_operator(&v, "firmware_reboot", json!({"token":token})).await;
    v.close().await;
}

#[tokio::test]
async fn firmware_reboot_window_refuses_enter_without_losing_new_owner() {
    let mut v = Vendor::new(true).await;
    let token = stage_firmware(&mut v).await;
    assert_eq!(
        v.sim
            .operator("firmware_outcome", json!({"token":token,"result":"apply"}))
            .await["ok"],
        true
    );
    let operator = v.sim.runtime.connect_operator();
    let pending = tokio::spawn(async move {
        operator_line(operator, "firmware_reboot", json!({"token":token})).await
    });
    expect_role_closed(v.sim.ws.as_mut().unwrap()).await;
    close_socket(&mut v.sim.ws).await;
    let deadline = Instant::now() + HANG_GUARD;
    loop {
        match v.sim.try_role("instruction").await {
            Ok(ws) => {
                v.sim.ws = Some(ws);
                break;
            }
            Err(_) => {
                assert!(Instant::now() < deadline);
                sleep(Duration::from_millis(10)).await;
            }
        }
    }
    assert_eq!(v.sim.status().await["firmware_rebooting"], true);
    assert_eq!(
        code(
            &v.instruction(
                "GET",
                "/v1/user/parity",
                json!({}),
                json!({
                    "userID":"mk-guest","userKey":"bWFrZWJsb2NrLXh0b29s","timezone":"UTC","token":""
                })
            )
            .await
        ),
        0
    );
    v.refused(v.template.clone()).await;
    let before = v.sim.status().await;
    assert_eq!(code(&v.mark("exit").await.1), 0);
    assert_eq!(v.sim.status().await, before);
    close_socket(&mut v.sim.file_ws).await;
    assert_eq!(pending.await.unwrap()["ok"], true);
    v.reconnect().await;
    v.begin().await;
    v.close().await;
}

#[tokio::test]
async fn reset_file_drain_blocks_new_owner_until_cleanup() {
    let mut v = Vendor::new(true).await;
    v.begin().await;
    v.sim.file_ws = Some(v.sim.role("file_stream").await);
    let operator = v.sim.runtime.connect_operator();
    let pending = tokio::spawn(async move { operator_line(operator, "reset", json!({})).await });
    expect_role_closed(v.sim.ws.as_mut().unwrap()).await;
    close_socket(&mut v.sim.ws).await;
    assert!(
        v.sim.try_role("instruction").await.is_err(),
        "new owner admitted while paired file drains"
    );
    close_socket(&mut v.sim.file_ws).await;
    assert_eq!(pending.await.unwrap()["ok"], true);
    v.reconnect().await;
    v.begin().await;
    assert!(!v.sim.status().await["marking"].is_null());
    v.close().await;
}

#[tokio::test]
async fn reported_edge_point_preserves_model_position_and_marking_owner() {
    let mut v = Vendor::new(true).await;
    v.begin().await;
    let before = v.sim.status().await;
    for args in [
        json!({"reported_x":88.76}),
        json!({"reported_x":88.76,"reported_y":"-1.34"}),
        json!({"reported_x":88.76,"reported_y":-1001.}),
    ] {
        refused_operator(&v, "vendor_mark_point", args).await;
    }
    assert_eq!(
        v.sim
            .operator(
                "vendor_mark_point",
                json!({"reported_x":88.76,"reported_y":-1.34})
            )
            .await["ok"],
        true
    );
    loop {
        let frame = v.receive().await;
        if frame["data"]["type"] == "MODE_CHANGE" {
            assert_eq!(frame["url"], "/laser_head/value");
            assert_eq!(frame["data"]["info"], json!({"x":88.76,"y":-1.34}));
            break;
        }
    }
    let after = v.sim.status().await;
    assert_eq!(before["position_mm"], after["position_mm"]);
    assert_eq!(before["marking"]["token"], after["marking"]["token"]);
    v.point(80., 20.).await;
    assert_eq!(code(&v.mark("exit").await.1), 0);
    v.begin().await;
    v.point(90., 30.).await;
    assert_eq!(code(&v.mark("exit").await.1), 0);
}
