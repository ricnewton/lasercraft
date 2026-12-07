use crate::support::framing_client;

use framing_client::*;
use futures_util::{SinkExt, StreamExt};
use md5::Digest;
use serde_json::{Value, json};
use std::time::Duration;
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Message;

fn studio_config() -> Value {
    json!({"gcodeType":"combine","fileType":"normal","operate":"normal","zip":false})
}
fn frame_config() -> Value {
    serde_json::from_str(CONFIG).unwrap()
}
fn setter() -> Value {
    json!({"type":"Frame"})
}

#[tokio::test]
async fn both_frame_dialects_move_without_laser_and_recover() {
    let mut sim = Simulator::spawn().await;
    sim.admitted().await;
    assert_ne!(
        code(
            &sim.instruction(
                "PUT",
                "/v1/processing/upload/config",
                json!({}),
                frame_config()
            )
            .await
        ),
        0
    );
    for (name, studio) in [("asymmetric", false), ("square", true)] {
        if studio {
            let before = sim.status().await;
            for (method, params, data) in [
                ("GET", setter(), json!({})),
                ("PUT", json!({"type":"frame"}), json!({})),
                ("PUT", json!({"type":"Laser"}), json!({})),
                ("PUT", json!({"type":"Frame","extra":1}), json!({})),
                ("PUT", setter(), json!({"extra":1})),
            ] {
                assert_ne!(
                    code(
                        &sim.instruction(method, "/v1/processing/printToolType", params, data)
                            .await
                    ),
                    0
                );
                assert_eq!(sim.status().await, before);
            }
            let reply = sim
                .instruction("PUT", "/v1/processing/printToolType", setter(), json!({}))
                .await;
            assert_eq!((code(&reply), &reply["data"]), (0, &json!({})));
            let mut selected = sim.status().await;
            assert_eq!(selected["frame_preflight"], true);
            selected.as_object_mut().unwrap().remove("frame_preflight");
            let mut before = before;
            before.as_object_mut().unwrap().remove("frame_preflight");
            assert_eq!(selected, before);
        }
        let raw = fixture(if studio {
            "tests/fixtures/protocol/fixtures/studio-frame-20261015.gcode"
        } else {
            "tests/fixtures/framing/asymmetric.gcode"
        });
        sim.transfer(
            if studio {
                "tmp.gcode"
            } else {
                "tmpFrame.gcode"
            },
            &raw,
            None,
            studio,
        )
        .await;
        let before = sim.status().await;
        assert_eq!(before["transfer_phase"], "complete");
        assert_eq!(before["frame_preflight"], false);
        assert_eq!(before["playback"]["kind"], "frame");
        assert_eq!(before["playback"]["available"], true);
        let preview = sim
            .operator(
                "preview",
                json!({"id":before["playback"]["id"],"offset":0,"limit":100}),
            )
            .await["playback"]
            .clone();
        assert_eq!(
            preview["segments"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|s| s["rapid"] == false)
                .count(),
            4
        );
        assert!(
            preview["segments"]
                .as_array()
                .unwrap()
                .iter()
                .all(|s| s["laser"] == false && s["power"].as_f64() == Some(0.0)),
            "preview: {preview}"
        );
        let wrong = if studio {
            frame_config()
        } else {
            json!({"gcodeType":"combine","fileType":"normal","operate":"normal"})
        };
        let config = if studio {
            studio_config()
        } else {
            frame_config()
        };
        assert_ne!(
            code(
                &sim.instruction("PUT", "/v1/processing/upload/config", json!({}), wrong)
                    .await
            ),
            0
        );
        if studio {
            assert_ne!(
                code(
                    &sim.instruction(
                        "PUT",
                        "/v1/processing/upload/config",
                        json!({}),
                        json!({"gcodeType":"combine","fileType":"normal","operate":"normal"})
                    )
                    .await
                ),
                0
            );
        }
        assert_eq!(sim.status().await["transfer_phase"], "complete");
        assert_eq!(
            code(
                &sim.instruction("PUT", "/v1/processing/upload/config", json!({}), config)
                    .await
            ),
            0
        );
        assert_eq!(sim.status().await["status"], "WORK_PREPARED");
        assert_eq!(sim.status().await["task_id"], "SIMULATOR-TASK");
        assert_ne!(
            code(
                &sim.instruction("PUT", "/v1/processing/printToolType", setter(), json!({}))
                    .await
            ),
            0
        );
        assert_eq!(
            sim.operator("advance", json!({"ms":120_000})).await["state"]["status"],
            "WORK_PREPARED"
        );
        assert_eq!(
            sim.operator("start", json!({})).await["state"]["status"],
            "WORK_STARTED"
        );
        let running = sim.status().await;
        let preview = sim
            .operator(
                "preview",
                json!({"id":running["playback"]["id"],"offset":0,"limit":100}),
            )
            .await["playback"]
            .clone();
        let first = preview["segments"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["rapid"] == false)
            .unwrap();
        let middle = ((first["start_ms"].as_f64().unwrap() + first["end_ms"].as_f64().unwrap())
            / 2.0) as u64;
        assert!(middle < running["playback"]["duration_ms"].as_u64().unwrap());
        sim.operator("advance", json!({"ms":middle})).await;
        let at_middle = sim.status().await;
        assert_eq!(at_middle["status"], "WORK_STARTED");
        assert!(
            at_middle["position_mm"]["X"].as_f64().unwrap() > first["from"][0].as_f64().unwrap()
        );
        assert!(at_middle["position_mm"]["X"].as_f64().unwrap() < first["to"][0].as_f64().unwrap());
        let position = sim
            .instruction(
                "GET",
                "/v1/peripheral/param",
                json!({"type":"position"}),
                json!({"aix":"all","datatype":"absolute"}),
            )
            .await;
        assert_eq!(position["data"], at_middle["position_mm"]);
        assert_eq!(
            sim.operator("pause", json!({})).await["state"]["status"],
            "WORK_PAUSED"
        );
        sim.operator("advance", json!({"ms":5000})).await;
        assert_eq!(sim.status().await["position_mm"], at_middle["position_mm"]);
        assert_eq!(
            sim.operator("resume", json!({})).await["state"]["status"],
            "WORK_STARTED"
        );
        let finished = sim.operator("advance", json!({"ms":120_000})).await["state"].clone();
        assert_eq!(finished["status"], "WORK_FINISHED");
        let last = preview["segments"].as_array().unwrap().last().unwrap();
        assert_eq!(
            finished["position_mm"],
            json!({"X":last["to"][0],"Y":last["to"][1]})
        );
        let replay = sim.operator("start", json!({})).await["state"].clone();
        assert_eq!(replay["status"], "WORK_STARTED");
        assert_eq!(replay["playback"]["kind"], "frame");
        assert_eq!(replay["playback"]["elapsed_ms"], 0);
        if studio {
            assert_eq!(
                sim.operator("advance", json!({"ms":120_000})).await["state"]["status"],
                "WORK_FINISHED"
            );
            assert_eq!(
                code(
                    &sim.instruction(
                        "PUT",
                        "/v1/processing/state",
                        json!({"action":"stop"}),
                        json!({})
                    )
                    .await
                ),
                0
            );
            assert_eq!(sim.status().await["status"], "WORK_STOPED");
        } else {
            assert_eq!(
                sim.operator("stop", json!({})).await["state"]["status"],
                "WORK_STOPED"
            );
        }
        assert_eq!(sim.operator("start", json!({})).await["ok"], false);
        println!("framing dialect {name} passed");
    }
    let description = json!({"task_total":1,"t_0":{"cycle_num":1,"tool_type":"Laser","file_name":"1-laser_gcode.txt"}});
    sim.transfer(
        "tmp.gcode",
        b"M4 S100\nG1 X30 F600\n",
        Some(description),
        false,
    )
    .await;
    assert_eq!(
        code(
            &sim.instruction(
                "PUT",
                "/v1/processing/upload/config",
                json!({}),
                json!({"gcodeType":"combine","fileType":"normal","operate":"normal"})
            )
            .await
        ),
        0
    );
    assert_eq!(
        sim.operator("start", json!({})).await["state"]["status"],
        "WORK_STARTED"
    );
    assert_eq!(
        sim.operator("advance", json!({"ms":120_000})).await["state"]["status"],
        "WORK_FINISHED"
    );
    assert_eq!(sim.operator("start", json!({})).await["ok"], false);
    assert_ne!(
        code(
            &sim.instruction(
                "PUT",
                "/v1/processing/state",
                json!({"action":"stop"}),
                json!({})
            )
            .await
        ),
        0
    );
    sim.transfer(
        "tmpFrame.gcode",
        b"G0 X10 Y20 F6000\nM4 S100\nG1 X20 Y20 F6000\n",
        None,
        false,
    )
    .await;
    assert_eq!(sim.status().await["playback"]["available"], false);
    assert_ne!(
        code(
            &sim.instruction(
                "PUT",
                "/v1/processing/upload/config",
                json!({}),
                frame_config()
            )
            .await
        ),
        0
    );
    assert_eq!(sim.status().await["status"], "IDLE");
    assert_eq!(sim.operator("start", json!({})).await["ok"], false);
    sim.transfer(
        "tmpFrame.gcode",
        &fixture("tests/fixtures/framing/square.gcode"),
        None,
        false,
    )
    .await;
    assert_eq!(
        code(
            &sim.instruction(
                "PUT",
                "/v1/processing/upload/config",
                json!({}),
                frame_config()
            )
            .await
        ),
        0
    );
    assert_eq!(
        sim.operator("stop", json!({})).await["state"]["status"],
        "WORK_STOPED"
    );
    assert_eq!(sim.operator("start", json!({})).await["ok"], false);
    sim.close().await;
}

#[tokio::test]
async fn plain_tmp_gcode_requires_same_owner_frame_preflight() {
    let mut sim = Simulator::spawn().await;
    sim.admitted().await;
    let raw = fixture("tests/fixtures/protocol/fixtures/studio-frame-20261015.gcode");
    assert_eq!(
        code(
            &sim.instruction("PUT", "/v1/processing/printToolType", setter(), json!({}))
                .await
        ),
        0
    );
    assert_eq!(sim.status().await["frame_preflight"], true);
    sim.ws.take().unwrap().close(None).await.unwrap();
    sim.admitted().await;
    assert_eq!(sim.status().await["frame_preflight"], false);
    let descriptor = json!({"filetype":1,"filename":"tmp.gcode","filesize":raw.len(),"digesttype":1,
        "digestdata":format!("{:x}", md5::Md5::digest(&raw)),"channel":1,"packetsize":1_048_576});
    assert_eq!(
        code(
            &sim.instruction("PUT", "/v1/filetransfer/upload", json!({}), descriptor)
                .await
        ),
        0
    );
    sim.file_ws = Some(sim.role("file_stream").await);
    let ws = sim.file_ws.as_mut().unwrap();
    loop {
        let next = timeout(Duration::from_secs(5), ws.next()).await.unwrap();
        if next.is_none() || matches!(next, Some(Ok(Message::Close(_)))) {
            break;
        }
        let message = next.unwrap().unwrap();
        let data = message.into_data();
        let (kind, body) = unpack(&data);
        assert_eq!(kind, 33, "unexpected unowned transfer message");
        assert_eq!(&body[..2], &[1, 1]);
        let offset = body[2..7]
            .iter()
            .fold(0_usize, |n, b| n * 256 + usize::from(*b));
        let count = body[7..10]
            .iter()
            .fold(0_usize, |n, b| n * 256 + usize::from(*b));
        assert!(count > 0 && offset + count <= raw.len());
        let mut packet = vec![0x81, 0x01];
        packet.extend_from_slice(&body[2..7]);
        packet.extend_from_slice(&raw[offset..offset + count]);
        ws.send(Message::Binary(wire(161, &packet).into()))
            .await
            .unwrap();
    }
    assert_eq!(sim.status().await["playback"]["available"], false);
    sim.close().await;
}

#[tokio::test]
async fn rejected_legacy_frame_can_be_replaced_after_new_preflight() {
    let mut sim = Simulator::spawn().await;
    sim.admitted().await;
    assert_eq!(
        code(
            &sim.instruction("PUT", "/v1/processing/printToolType", setter(), json!({}))
                .await
        ),
        0
    );
    sim.transfer(
        "tmp.gcode",
        b"M3 S100\nG4 P1\nM5\nG1 X10 F600\n",
        None,
        true,
    )
    .await;
    let rejected = sim.status().await;
    assert_eq!(rejected["transfer_phase"], "complete");
    assert_eq!(rejected["playback"]["available"], false);
    assert_ne!(
        code(
            &sim.instruction(
                "PUT",
                "/v1/processing/upload/config",
                json!({}),
                studio_config()
            )
            .await
        ),
        0
    );
    assert_eq!(
        code(
            &sim.instruction("PUT", "/v1/processing/printToolType", setter(), json!({}))
                .await
        ),
        0
    );
    sim.transfer(
        "tmp.gcode",
        &fixture("tests/fixtures/protocol/fixtures/studio-frame-20261015.gcode"),
        None,
        true,
    )
    .await;
    let reply = sim
        .instruction(
            "PUT",
            "/v1/processing/upload/config",
            json!({}),
            studio_config(),
        )
        .await;
    assert_eq!(
        code(&reply),
        0,
        "reply: {reply}, state: {}",
        sim.status().await
    );
    assert_eq!(sim.status().await["playback"]["kind"], "frame");
    sim.close().await;
}

#[tokio::test]
async fn stop_revokes_studio_rearm_before_late_chunks_or_config() {
    let mut sim = Simulator::spawn().await;
    sim.admitted().await;
    let raw = fixture("tests/fixtures/protocol/fixtures/studio-frame-20261015.gcode");
    assert_eq!(
        code(
            &sim.instruction("PUT", "/v1/processing/printToolType", setter(), json!({}))
                .await
        ),
        0
    );
    sim.transfer("tmp.gcode", &raw, None, true).await;
    let reply = sim
        .instruction(
            "PUT",
            "/v1/processing/upload/config",
            json!({}),
            studio_config(),
        )
        .await;
    assert_eq!(
        code(&reply),
        0,
        "reply: {reply}, state: {}",
        sim.status().await
    );
    assert_eq!(
        sim.operator("start", json!({})).await["state"]["status"],
        "WORK_STARTED"
    );
    assert_eq!(
        sim.operator("advance", json!({"ms":120_000})).await["state"]["status"],
        "WORK_FINISHED"
    );
    assert_eq!(
        code(
            &sim.instruction("PUT", "/v1/processing/printToolType", setter(), json!({}))
                .await
        ),
        0
    );
    let descriptor = json!({"filetype":1,"filename":"tmp.gcode","filesize":raw.len(),"digesttype":1,
        "digestdata":format!("{:x}", md5::Md5::digest(&raw)),"channel":1,"packetsize":1_048_576});
    assert_eq!(
        code(
            &sim.instruction("PUT", "/v1/filetransfer/upload", json!({}), descriptor)
                .await
        ),
        0
    );
    sim.file_ws = Some(sim.role("file_stream").await);
    let msg = timeout(Duration::from_secs(5), sim.file_ws.as_mut().unwrap().next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let data = msg.into_data();
    let (kind, body) = unpack(&data);
    assert_eq!((kind, &body[..2]), (33, &[1, 1][..]));
    assert_eq!(sim.status().await["transfer_phase"], "receiving");
    assert_eq!(
        code(
            &sim.instruction(
                "PUT",
                "/v1/processing/state",
                json!({"action":"stop"}),
                json!({})
            )
            .await
        ),
        0
    );
    let stopped = sim.status().await;
    assert_eq!(stopped["status"], "WORK_STOPED");
    assert_eq!(stopped["transfer_phase"], Value::Null);
    assert_eq!(stopped["playback"]["available"], false);
    let offset = body[2..7]
        .iter()
        .fold(0_usize, |n, b| n * 256 + usize::from(*b));
    let count = body[7..10]
        .iter()
        .fold(0_usize, |n, b| n * 256 + usize::from(*b));
    let mut packet = vec![0x81, 0x01];
    packet.extend_from_slice(&body[2..7]);
    packet.extend_from_slice(&raw[offset..offset + count]);
    let ws = sim.file_ws.as_mut().unwrap();
    let _ = ws.send(Message::Binary(wire(161, &packet).into())).await;
    let next = timeout(Duration::from_secs(5), ws.next()).await.unwrap();
    assert!(
        next.is_none() || matches!(next, Some(Ok(Message::Close(_)))),
        "late chunk was accepted"
    );
    assert_ne!(
        code(
            &sim.instruction(
                "PUT",
                "/v1/processing/upload/config",
                json!({}),
                studio_config()
            )
            .await
        ),
        0
    );
    assert_eq!(sim.operator("start", json!({})).await["ok"], false);
    assert_eq!(sim.status().await["status"], "WORK_STOPED");
    sim.close().await;
}
