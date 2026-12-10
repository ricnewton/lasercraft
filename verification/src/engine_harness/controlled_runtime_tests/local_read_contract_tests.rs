//! CT4 exact live Runtime read versus retained cache after foreground OwnerDrop.
use super::*;
use lasercraft::device_error::DeviceError::Refused;
use lasercraft::machine::Machine;
#[test]
fn actual_runtime_cache_survives_owner_drop_without_live_admission() {
    let path = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/reliability"))
        .join("ct4-runtime")
        .join(format!("{:032x}", rand::random::<u128>()));
    let mut h = Harness::new_controlled(&path).unwrap();
    let device = lasercraft::device::DeviceOwner::new_with_runtime(None, h.transport_runtime());
    let c = device.client();
    let foreground = lasercraft::session::SessionOwner::new_with_dependencies(
        lasercraft::session::SessionDependencies {
            device,
            fonts: lasercraft::text::FontRegistry::bundled(),
            network_services: lasercraft::session::NetworkServices::Disabled,
        },
    )
    .unwrap();
    let s = foreground.client();
    assert_eq!(
        admission_review(&s).unwrap_err(),
        Refused("runtime_read_required")
    );
    c.configure_guest(
        GuestProfileSetup {
            ip: "127.0.0.1".parse().unwrap(),
            port: 28900,
            leaf_sha256: format!(
                "{:x}",
                Sha256::digest(include_bytes!(
                    "../../../../simulator/certs/localhost-cert.der"
                ))
            ),
            timezone: "UTC".into(),
            expected_identity: expected(),
        },
        0,
    )
    .unwrap();
    c.connect().unwrap();
    until(|| c.connection_snapshot().state == ConnectionState::Connected);
    wait_client_read(&h);
    let epoch = c.connection_snapshot().epoch;
    s.refresh_runtime_connected(epoch).unwrap();
    h.advance(Duration::from_millis(100)).unwrap();
    until(|| c.connection_snapshot().pending_operation.is_none());
    let live = admission_review(&s).unwrap();
    assert!(live.current_binding && live.fresh);
    assert_eq!(live.connection_epoch, epoch);
    assert_eq!(live.runtime.mode.as_deref(), Some("P_IDLE"));
    let cached = s.device_runtime_snapshot();
    assert_eq!(
        cached
            .last_success
            .as_ref()
            .unwrap()
            .runtime
            .mode
            .as_deref(),
        Some("P_IDLE")
    );
    drop(foreground);
    let after = s.device_runtime_snapshot();
    assert_eq!(after.last_success, cached.last_success);
    let retired = admission_review(&s);
    assert_eq!(
        retired.as_ref().unwrap_err(),
        &Refused("runtime_read_required")
    );
    let before_wire = std::fs::read(path.join("wire.jsonl")).unwrap();
    let refusal = s.refresh_runtime_connected(epoch).unwrap_err();
    assert_eq!(refusal.code, "device_shutting_down");
    assert_eq!(std::fs::read(path.join("wire.jsonl")).unwrap(), before_wire);
    until(|| {
        h.connector
            .workers
            .lock()
            .unwrap()
            .iter()
            .all(|w| w.closure.is_closed() && w.task.as_ref().unwrap().is_finished())
    });
    let joined = h.close_connections().unwrap();
    assert_eq!(joined.len(), 1);
    assert_eq!(h.clock().unwrap().active_timers(), 0);
    assert!(h.clock().unwrap().infrastructure_failures().is_empty());
    h.shutdown().unwrap();
    let bytes = std::fs::read(path.join("wire.jsonl")).unwrap();
    assert!(bytes.ends_with(b"\n"));
    let all: Vec<Value> = bytes
        .split(|b| *b == b'\n')
        .filter(|b| !b.is_empty())
        .map(|b| serde_json::from_slice(b).unwrap())
        .collect();
    let summary: Value =
        serde_json::from_slice(&std::fs::read(path.join("wire-summary.json")).unwrap()).unwrap();
    for field in ["recording_enabled", "finalized"] {
        assert_eq!(summary[field], true);
    }
    assert_eq!(summary["capture_failed"], false);
    for field in [
        "dropped_frames",
        "write_errors",
        "flush_errors",
        "serialization_errors",
        "cap_dropped_frames",
        "summary_write_errors",
        "trace_io_errors",
        "post_finish_frames",
    ] {
        assert_eq!(summary[field], 0);
    }
    for field in [
        "attempted_frames",
        "recorded_frames",
        "last_recorded_sequence",
    ] {
        assert_eq!(summary[field], all.len());
    }
    assert_eq!(summary["recorded_bytes"], bytes.len());
    let mut routes = vec![];
    for (i, row) in all.iter().enumerate() {
        assert_eq!(row["seq"], i + 1);
        let raw = STANDARD
            .decode(row["payload_base64"].as_str().unwrap())
            .unwrap();
        assert_eq!(row["size"], raw.len());
        assert_eq!(row["sha256"], format!("{:x}", Sha256::digest(&raw)));
        if row["direction"] == "client → simulator" {
            let (_, body) = lasercraft_simulator::wire::decode(&raw).unwrap();
            let request = lasercraft_simulator::wire::parse(body).unwrap();
            assert_eq!(request["method"], "GET");
            routes.push(request["url"].as_str().unwrap().to_owned());
        }
    }
    assert_eq!(
        routes,
        vec![
            "/v1/user/parity",
            "/v1/device/machineInfo",
            "/v1/device/machineInfo",
            "/v1/device/runtime-infos"
        ]
    );
    std::fs::write(path.join("ct4-review.json"),serde_json::to_vec_pretty(&json!({"live":format!("{live:?}"),"retired":format!("{retired:?}"),"cached_before":cached,"cached_after":after,"refusal":refusal.code,"routes":routes,"joined":joined.len(),"scope":"actual retained Runtime and cache; no expiry/TLS/native proof"})).unwrap()).unwrap();
    eprintln!("CT4 Runtime evidence {}", path.display());
}
