//! Event-aware black-box client for repeated processing jobs. The shared
//! framing client intentionally discards unsolicited instruction events.
use crate::support::framing_client::{Simulator, code, unpack, wire};
use futures_util::{SinkExt, StreamExt};
use md5::Digest;
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    io::{Cursor, Write},
    time::Duration,
};
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Message;
use zip::{ZipWriter, write::SimpleFileOptions};

pub(crate) const CONFIG: &str = r#"{"gcodeType":"combine","fileType":"normal","operate":"normal"}"#;

pub(crate) struct RepeatClient {
    pub(crate) sim: Simulator,
    pub(crate) events: Vec<Value>,
    pending: VecDeque<Value>,
    event_shape: Value,
}

impl RepeatClient {
    pub(crate) async fn new() -> Self {
        let sim = Simulator::spawn_with_studio_events(true).await;
        let corpus: Value = serde_json::from_slice(&crate::support::framing_client::fixture(
            "tests/fixtures/protocol/events-source-corpus.json",
        ))
        .unwrap();
        Self {
            sim,
            events: Vec::new(),
            pending: VecDeque::new(),
            event_shape: corpus["fixtures"]["idle_event"].clone(),
        }
    }

    pub(crate) async fn admitted(&mut self) {
        self.sim.ws = Some(self.sim.role("instruction").await);
        let reply = self.instruction("GET", "/v1/user/parity", json!({}), json!({
            "userID":"mk-guest", "userKey":"bWFrZWJsb2NrLXh0b29s", "timezone":"UTC", "token":""
        })).await;
        assert_eq!(code(&reply), 0, "{reply}");
    }

    async fn receive(&mut self) -> Value {
        let msg = timeout(Duration::from_secs(5), self.sim.ws.as_mut().unwrap().next())
            .await
            .unwrap()
            .expect("instruction closed")
            .unwrap();
        let data = msg.into_data();
        let (kind, body) = unpack(&data);
        assert_eq!(kind, 4);
        let value: Value = serde_json::from_slice(body).unwrap();
        if value["type"] == "request" {
            let actual = value.as_object().unwrap();
            let expected = self.event_shape.as_object().unwrap();
            assert_eq!(
                actual.keys().collect::<Vec<_>>(),
                expected.keys().collect::<Vec<_>>()
            );
            assert_eq!(value["params"], json!({}));
            let mut data_keys: Vec<_> = value["data"]
                .as_object()
                .unwrap()
                .keys()
                .map(String::as_str)
                .collect();
            data_keys.sort_unstable();
            assert_eq!(data_keys, ["info", "level", "module", "type"]);
            assert_eq!(value["data"]["level"], "notice");
            assert!(value["transactionId"].is_u64() && value["timestamp"].is_u64());
            assert!(matches!(
                (value["method"].as_str(), value["url"].as_str()),
                (Some("REPORT"), Some("/work/mode")) | (Some("NOTIFY"), Some("/laser_head/status"))
            ));
            self.events.push(value.clone());
            self.pending.push_back(value.clone());
        }
        value
    }

    pub(crate) async fn instruction(
        &mut self,
        method: &str,
        route: &str,
        params: Value,
        data: Value,
    ) -> Value {
        let id = self.sim.next_id;
        self.sim.next_id += 1;
        let request = json!({"method":method,"url":route,"params":params,"data":data,
            "timestamp":1_700_000_000_123_u64,"transactionId":id});
        self.sim
            .ws
            .as_mut()
            .unwrap()
            .send(Message::Binary(
                wire(4, &serde_json::to_vec(&request).unwrap()).into(),
            ))
            .await
            .unwrap();
        loop {
            let reply = self.receive().await;
            if reply["type"] == "response" {
                assert_eq!(reply["transactionId"], id);
                assert!(reply["message"].is_string());
                return reply;
            }
        }
    }

    pub(crate) async fn event_type(&mut self, event: &str) -> Value {
        timeout(Duration::from_secs(5), async {
            loop {
                while let Some(value) = self.pending.pop_front() {
                    if value["data"]["type"] == event {
                        return value;
                    }
                }
                self.receive().await;
            }
        })
        .await
        .expect("event deadline")
    }

    pub(crate) fn clear_pending(&mut self) {
        self.pending.clear();
    }
    pub(crate) async fn state(&self) -> Value {
        self.sim.status().await
    }
    pub(crate) async fn operator(&self, action: &str, args: Value) -> Value {
        self.sim.operator(action, args).await
    }
    pub(crate) async fn upload(&mut self, raw: &[u8]) -> Value {
        self.instruction("PUT", "/v1/filetransfer/upload", json!({}), descriptor(raw))
            .await
    }
    pub(crate) async fn config(&mut self) -> Value {
        self.instruction(
            "PUT",
            "/v1/processing/upload/config",
            serde_json::from_str(CONFIG).unwrap(),
            json!({}),
        )
        .await
    }

    pub(crate) async fn drain_upload(&mut self, raw: &[u8], require_half_first: bool) {
        let ws = self.sim.file_ws.as_mut().expect("file socket");
        let mut first = true;
        loop {
            let msg = timeout(Duration::from_secs(5), ws.next())
                .await
                .unwrap()
                .expect("file socket closed")
                .unwrap();
            let data = msg.into_data();
            let (kind, body) = unpack(&data);
            if kind == 4 {
                let finish: Value = serde_json::from_slice(body).unwrap();
                assert_eq!(finish["url"], "/v1/filetransfer/finish");
                assert_eq!(finish["data"], json!({"channel":1,"code":0}));
                break;
            }
            assert_eq!(kind, 33);
            assert!(body.len() >= 10 && body[..2] == [1, 1]);
            let offset = body[2..7]
                .iter()
                .fold(0_usize, |n, b| n * 256 + usize::from(*b));
            let count = body[7..10]
                .iter()
                .fold(0_usize, |n, b| n * 256 + usize::from(*b));
            assert!(
                count > 0
                    && offset
                        .checked_add(count)
                        .is_some_and(|end| end <= raw.len())
            );
            if first && require_half_first {
                assert_eq!(offset, raw.len() / 2, "inherited transfer window order");
            }
            first = false;
            for position in (offset..offset + count).step_by(1024) {
                let end = (position + 1024).min(offset + count);
                let mut packet = vec![0x81, 0x01];
                packet.extend_from_slice(&(position as u64).to_be_bytes()[3..]);
                packet.extend_from_slice(&raw[position..end]);
                ws.send(Message::Binary(wire(161, &packet).into()))
                    .await
                    .unwrap();
            }
        }
        assert!(
            !require_half_first || !first,
            "inherited transfer finished without requesting a window"
        );
        assert_eq!(
            std::fs::read(self.sim.out.join("last-transfer.bin")).unwrap(),
            raw
        );
    }
}

pub(crate) fn descriptor(raw: &[u8]) -> Value {
    json!({"filetype":1,"filename":"tmp.gcode","filesize":raw.len(),"digesttype":1,
        "digestdata":format!("{:x}", md5::Md5::digest(raw)),"channel":1,"packetsize":1_048_576})
}

pub(crate) fn archive(x: u8, description: Value) -> Vec<u8> {
    archive_with_gcode(
        format!("G21\nG90\nM3S100\nG1X{x}Y0F60\nM5\n").as_bytes(),
        description,
    )
}

pub(crate) fn inherited_default_archive() -> Vec<u8> {
    archive_with_gcode(b"G0 X0 Y0\nG1 X2 Y2\n", json!({}))
}

fn archive_with_gcode(gcode: &[u8], description: Value) -> Vec<u8> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    zip.start_file("describe.json", SimpleFileOptions::default())
        .unwrap();
    zip.write_all(serde_json::to_string(&description).unwrap().as_bytes())
        .unwrap();
    zip.start_file("1-laser_gcode.txt", SimpleFileOptions::default())
        .unwrap();
    zip.write_all(gcode).unwrap();
    zip.finish().unwrap().into_inner()
}
