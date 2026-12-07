//! Actual independent MemoryPeer output + explicitly retired byte consumer.
use super::*;
use serde_json::json;
use sha2::{Digest, Sha256};
fn crc(bytes: &[u8]) -> u16 {
    let mut value = 0u16;
    for b in bytes {
        value ^= u16::from(*b);
        for _ in 0..8 {
            value = (value >> 1) ^ if value & 1 != 0 { 0xa001 } else { 0 };
        }
    }
    value
}
// Literal black-box framing copied from simulator/tests/support/framing_client.rs.
fn parity() -> Vec<u8> {
    let b=serde_json::to_vec(&json!({"method":"GET","url":"/v1/user/parity","params":{},"data":{"userID":"mk-guest","userKey":"bWFrZWJsb2NrLXh0b29s","timezone":"UTC","token":""},"timestamp":1,"transactionId":1})).unwrap();
    let mut r = vec![
        0xba,
        0xbe,
        (b.len() >> 16) as u8,
        (b.len() >> 8) as u8,
        b.len() as u8,
        4,
    ];
    r.extend(crc(&b).to_be_bytes());
    r.extend(crc(&r).to_be_bytes());
    r.extend(b);
    r
}
#[tokio::test]
async fn explicitly_closed_output_race_is_clean_but_open_output_failure_remains_error() {
    let path = std::env::var_os("CARGO_TARGET_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/reliability")
        })
        .join("bridge-output-close")
        .join(format!("{:032x}", rand::random::<u128>()));
    std::fs::create_dir_all(&path).unwrap();
    let mut host = SimulatorHost::new(Config {
        output: path.clone(),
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
    let mut receipts = vec![];
    let mut explicit_errors = vec![];
    for iteration in 0..65 {
        let peer = host
            .connect("550e8400-e29b-41d4-a716-446655440000", Role::Instruction)
            .unwrap();
        let old_generation = peer.generation();
        let connection = peer.connection_id();
        peer.send(parity()).await.unwrap();
        tokio::time::timeout(Duration::from_secs(3), async {
            while peer.pending_output_frames() == 0 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        let (left, right) = byte_pipe::pair();
        let closure = left.control.closure.clone();
        let explicit = iteration < 64;
        if explicit {
            closure.close();
        }
        let (_input, incoming) = flume::bounded(QUEUE);
        let (output, discard) = flume::bounded(QUEUE);
        drop(discard);
        let (wake, _woken) = flume::bounded(1);
        let result = tokio::time::timeout(
            Duration::from_secs(3),
            bridge_peer(
                peer,
                ConnectionRole::Instruction,
                incoming,
                output,
                closure,
                wake,
            ),
        )
        .await
        .unwrap();
        if explicit {
            if let Err(error) = &result {
                explicit_errors.push(error.clone());
            }
        } else {
            assert!(
                result.is_err(),
                "unexpected output consumer loss must remain error"
            );
            assert!(
                result
                    .as_ref()
                    .unwrap_err()
                    .contains("memory peer output connection")
            );
        }
        // The actual bridge closes/joins MemoryPeer on every result, including error.
        let mut next = host
            .connect("550e8400-e29b-41d4-a716-446655440000", Role::Instruction)
            .unwrap();
        assert!(next.generation() > old_generation);
        next.send(parity()).await.unwrap();
        let reply = tokio::time::timeout(Duration::from_secs(3), next.recv())
            .await
            .unwrap()
            .unwrap();
        let PeerOutput::Binary(raw) = reply else {
            panic!("next-owner parity refused")
        };
        let v: Value = serde_json::from_slice(&raw[10..]).unwrap();
        assert_eq!(v["code"], 0);
        assert_eq!(v["transactionId"], 1);
        next.close().await.unwrap();
        receipts.push(json!({"iteration":iteration,"explicit_closed":explicit,"connection":connection,"generation":old_generation,"result":format!("{result:?}"),"next_owner_parity":v}));
        drop((left, right));
    }
    host.shutdown().await.unwrap();
    fs_write(
        &path.join("receipts.json"),
        &json!({"source_sha256":format!("{:x}",Sha256::digest(include_bytes!("bridge_closed_output_tests.rs"))),"receipts":receipts,"explicit_close_errors":explicit_errors}),
    );
    assert!(
        explicit_errors.is_empty(),
        "explicit closed byte consumer misclassified: {explicit_errors:?}"
    );
}
fn fs_write(path: &std::path::Path, value: &Value) {
    std::fs::write(path, serde_json::to_vec_pretty(value).unwrap()).unwrap();
    eprintln!("Bridge output race evidence: {}", path.display());
}
