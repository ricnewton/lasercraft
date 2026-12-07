//! Independent real-process type-2 firmware transfer and outcome checks.
use crate::support::framing_client as client;
use client::{ROOT, Simulator, unpack, wire};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{path::Path, time::Duration};
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Message;

async fn source_command(sim: &mut Simulator, index: usize) -> Value {
    let corpus: Value = serde_json::from_slice(
        &std::fs::read(Path::new(ROOT).join("tests/fixtures/protocol/firmware-corpus.json"))
            .unwrap(),
    )
    .unwrap();
    let requests = &corpus["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["name"] == "exact instruction requests")
        .unwrap()["actual"];
    let request = &requests[index];
    sim.instruction(
        request["method"].as_str().unwrap(),
        request["url"].as_str().unwrap(),
        request["params"].clone(),
        request["data"].clone(),
    )
    .await
}

async fn transfer_and_apply(raw: &[u8], outcome: &str) {
    let mut sim = Simulator::spawn().await;
    sim.admitted().await;
    let old = sim.status().await["installed_firmware"].clone();
    let sha = format!("{:x}", Sha256::digest(raw));
    let md5 = format!("{:x}", md5::Md5::digest(raw));
    let target = "40.41.018.2020.01.ht4";
    let plan = json!({"content_id":"xTool-m1-ultra-firmware","size":raw.len(),
        "sha256":sha,"target_version":target});
    assert_eq!(sim.operator("firmware_plan", plan).await["ok"], true);
    assert_eq!(source_command(&mut sim, 0).await["code"], 0);
    let descriptor = json!({"filetype":2,"filename":"package.img","filesize":raw.len(),
        "digesttype":1,"digestdata":md5,"channel":1,"packetsize":1024});
    assert_eq!(
        sim.instruction("PUT", "/v1/filetransfer/upload", json!({}), descriptor)
            .await["code"],
        0
    );
    let mut socket = sim.role("file_stream").await;
    let mut covered = 0;
    let mut previous_start = raw.len();
    let mut windows = 0;
    loop {
        let msg = timeout(Duration::from_secs(15), socket.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let bytes = msg.into_data();
        let (kind, body) = unpack(&bytes);
        if kind == 4 {
            let finish: Value = serde_json::from_slice(body).unwrap();
            assert_eq!(finish["url"], "/v1/filetransfer/finish");
            assert_eq!(finish["data"], json!({"channel":1,"code":0}));
            break;
        }
        assert_eq!(kind, 33);
        assert_eq!(body.len(), 10);
        assert_eq!(&body[..2], &[1, 1]);
        let start = body[2..7]
            .iter()
            .fold(0_usize, |n, b| n * 256 + usize::from(*b));
        let count = body[7..10]
            .iter()
            .fold(0_usize, |n, b| n * 256 + usize::from(*b));
        assert!(count > 0 && count <= 512 * 1024);
        assert_eq!(
            start + count,
            previous_start,
            "windows must cover image once without overlap"
        );
        previous_start = start;
        covered += count;
        windows += 1;
        for offset in (start..start + count).step_by(1024) {
            let end = (offset + 1024).min(start + count);
            let mut packet = vec![0x81, 1];
            packet.extend_from_slice(&(offset as u64).to_be_bytes()[3..]);
            packet.extend_from_slice(&raw[offset..end]);
            socket
                .send(Message::Binary(wire(161, &packet).into()))
                .await
                .unwrap();
        }
    }
    assert_eq!(covered, raw.len());
    assert_eq!(previous_start, 0);
    assert!(windows > 2);
    let state = sim.status().await;
    assert_eq!(state["firmware_attempt"]["phase"], "staged");
    assert_eq!(state["firmware_attempt"]["staged_sha256"], sha);
    assert_eq!(state["firmware_attempt"]["staged_md5"], md5);
    assert_eq!(state["firmware_attempt"]["staged_size"], raw.len());
    assert_eq!(state["transfer_phase"], "complete");
    assert!(serde_json::to_vec(&state).unwrap().len() < 20_000);
    assert_eq!(
        std::fs::read(sim.out.join("last-transfer.bin")).unwrap(),
        raw
    );
    let token = state["firmware_attempt"]["token"].clone();
    assert_eq!(source_command(&mut sim, 1).await["code"], 0);
    socket.close(None).await.unwrap();
    sim.ws.take().unwrap().close(None).await.unwrap();
    assert_eq!(
        sim.operator("firmware_outcome", json!({"token":token,"result":outcome}))
            .await["ok"],
        true
    );
    let state = sim.status().await;
    assert_eq!(
        state["installed_firmware"],
        if outcome == "apply" {
            json!(target)
        } else {
            old
        }
    );
    assert_eq!(state["firmware_attempt"]["outcome"], outcome);
    assert_eq!(
        sim.operator("firmware_reboot", json!({"token":token}))
            .await["ok"],
        true
    );
    sim.admitted().await;
    let identity = sim
        .instruction("GET", "/v1/device/machineInfo", json!({}), json!({}))
        .await;
    assert_eq!(
        identity["data"]["firmware"]["package_version"],
        state["installed_firmware"]
    );
    sim.close().await;
}

#[tokio::test]
async fn large_opaque_image_applies_and_failed_image_keeps_old_version() {
    let raw: Vec<u8> = (0..2 * 1024 * 1024 + 17).map(|n| (n % 251) as u8).collect();
    transfer_and_apply(&raw, "apply").await;
    transfer_and_apply(&raw, "fail").await;
}

#[tokio::test]
#[ignore = "requires locally archived official package; simulator receives but never executes it"]
async fn official_package_is_received_as_opaque_bytes() {
    let raw = std::fs::read(
        Path::new(ROOT).join("firmware-archive/m1-ultra/xTool_M1Lite_40.41.018.2020.01.ht4.zip"),
    )
    .unwrap();
    assert_eq!(
        format!("{:x}", Sha256::digest(&raw)),
        "ba98ba22d85605e2a8da79088acf64bdf5ce2b231bcf2189303f94f9335f999f"
    );
    transfer_and_apply(&raw, "apply").await;
}
