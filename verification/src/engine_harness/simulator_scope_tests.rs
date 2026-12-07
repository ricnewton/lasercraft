//! CT2: cached discovered address and live simulator authority are different
//! typed projections. Real WS/application bytes reach the independent host;
//! capability cases do not qualify real TLS or physical-device admission.
#[path = "simulator_scope_tests/guest_bounds.rs"]
mod guest_bounds;

use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use lasercraft::{
    device::{
        ConnectionState, DeviceOwner, PrivateIdentityProfile, ProfileMode,
        SyntheticLoopbackCapability,
    },
    device_discovery::MemoryDiscovery,
    session::{NetworkServices, SessionDependencies, SessionHandle, SessionOwner},
    text::FontRegistry,
};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{fs, net::SocketAddr, path::PathBuf};

const ADDRESS: &str = "127.0.0.1:28900";
fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn pin() -> [u8; 32] {
    Sha256::digest(include_bytes!("../../../tests/fixtures/localhost-cert.der")).into()
}
fn wait(label: &str, mut ready: impl FnMut() -> bool) {
    let end = Instant::now() + JOIN_TIMEOUT;
    while !ready() {
        assert!(Instant::now() < end, "scope watchdog: {label}");
        thread::sleep(Duration::from_millis(1));
    }
}
fn output(label: &str) -> PathBuf {
    let p = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/reliability"))
        .join("simulator-scope-snapshots")
        .join(format!("{label}-{:032x}", rand::random::<u128>()));
    fs::create_dir_all(&p).unwrap();
    eprintln!("Simulator scope evidence: {}", p.display());
    p
}
fn owner(
    h: &Harness,
    cap: Option<SyntheticLoopbackCapability>,
    private: Option<PrivateIdentityProfile>,
    discovery: &Arc<MemoryDiscovery>,
) -> SessionOwner {
    let runtime = h.transport_runtime();
    let device = match cap {
        Some(cap) => DeviceOwner::new_with_runtime_and_synthetic_loopback(private, runtime, cap),
        None => DeviceOwner::new_with_runtime(private, runtime),
    }
    .with_discovery(discovery.network());
    SessionOwner::new_with_dependencies(SessionDependencies {
        device,
        fonts: FontRegistry::bundled(),
        network_services: NetworkServices::Enabled,
    })
    .unwrap()
}
fn action(s: &SessionHandle, name: &str, args: Value) -> Value {
    let reply = s.action(name, args, false);
    assert!(reply.ok, "{name}: {reply:?}");
    reply.result.unwrap()
}
fn configure(s: &SessionHandle) {
    action(
        s,
        "configure_guest_device",
        json!({"expected_connection_epoch":s.device_connection_snapshot().epoch,"ip":"127.0.0.1","port":28900,"leaf_sha256":hash(include_bytes!("../../../tests/fixtures/localhost-cert.der")),"timezone":"UTC","expected_identity":{"machine_type":"M1 Ultra","laser_power":20.0,"firmware":"m1-ultra-workflow-1"}}),
    );
}
fn connect(s: &SessionHandle) {
    action(
        s,
        "connect_device",
        json!({"expected_connection_epoch":s.device_connection_snapshot().epoch}),
    );
    wait("Connected", || {
        s.device_connection_snapshot().state == ConnectionState::Connected
    });
}
fn projection(s: &SessionHandle) -> Value {
    json!({"document":s.document(),"metadata":s.metadata(),"connection":s.device_connection_snapshot(),"identity":s.device_identity_snapshot(),"runtime":s.device_runtime_snapshot()})
}
fn idle(h: &Harness) -> Value {
    wait("exact current Instruction idle byte read", || {
        let w = h.connector.workers.lock().unwrap();
        w.len() == 1 && w[0].client_read_probe.active().is_some()
    });
    let w = h.connector.workers.lock().unwrap();
    let probe = w[0].client_read_probe.active().unwrap();
    json!({"connection":w[0].key.0,"generation":w[0].key.1,"read_generation":probe.0,"deadline":format!("{:?}",probe.1)})
}
fn check_pair(actual: (Option<SocketAddr>, bool), address: Option<&str>, authorized: bool) {
    assert_eq!(actual, (address.map(|s| s.parse().unwrap()), authorized));
}
fn observe(
    s: &SessionHandle,
    h: &Harness,
    out: &std::path::Path,
    label: &str,
    address: Option<&str>,
    authorized: bool,
    ledger: &mut Vec<Value>,
) {
    let before = projection(s);
    let prefix = fs::read(out.join("wire.jsonl")).unwrap();
    let now = h.clock().unwrap().now();
    for _ in 0..16 {
        check_pair(
            (s.configured_simulator_address(), s.simulator_authorized()),
            address,
            authorized,
        );
    }
    let after = projection(s);
    let after_prefix = fs::read(out.join("wire.jsonl")).unwrap();
    ledger.push(json!({"label":label,"expected_address":address,"expected_authorized":authorized,"observed_address":s.configured_simulator_address().map(|a|a.to_string()),"observed_authorized":s.simulator_authorized(),"before":before,"after":after,"wire_prefix_bytes":prefix.len(),"wire_prefix_sha256":hash(&prefix),"after_wire_prefix_bytes":after_prefix.len(),"after_wire_prefix_sha256":hash(&after_prefix),"read_pairs":16}));
    fs::write(
        out.join("scope-ledger.json"),
        serde_json::to_vec_pretty(ledger).unwrap(),
    )
    .unwrap();
    assert_eq!(before, after, "getter changed captured public state");
    assert_eq!(prefix, after_prefix, "getter caused application wire");
    assert_eq!(h.clock().unwrap().now(), now, "getter advanced clock");
}
fn retire(h: &Harness, out: &std::path::Path, label: &str) -> Vec<PeerReceipt> {
    wait(
        "passive production byte closure and finished bridge",
        || {
            let workers = h.connector.workers.lock().unwrap();
            !workers.is_empty()
                && workers.iter().all(|w| {
                    w.closure.is_closed()
                        && w.task.as_ref().is_some_and(thread::JoinHandle::is_finished)
                })
        },
    );
    let before=h.connector.workers.lock().unwrap().iter().map(|w|json!({"connection":w.key.0,"generation":w.key.1,"closed":w.closure.is_closed(),"bridge_finished":w.task.as_ref().unwrap().is_finished()})).collect::<Vec<_>>();
    fs::write(
        out.join(format!("passive-retirement-{label}.json")),
        serde_json::to_vec_pretty(&before).unwrap(),
    )
    .unwrap();
    let receipts = h.close_connections().unwrap();
    assert_eq!(receipts.len(), before.len());
    assert_eq!(h.clock().unwrap().active_timers(), 0);
    receipts
}
fn finish(h: &mut Harness, out: &std::path::Path, owners: usize) {
    h.shutdown().unwrap();
    let bytes = fs::read(out.join("wire.jsonl")).unwrap();
    assert!(bytes.ends_with(b"\n"));
    let summary: Value =
        serde_json::from_slice(&fs::read(out.join("wire-summary.json")).unwrap()).unwrap();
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
        assert_eq!(summary[field], 0, "{field}");
    }
    let rows: Vec<Value> = bytes
        .split(|b| *b == b'\n')
        .filter(|b| !b.is_empty())
        .map(|line| serde_json::from_slice(line).unwrap())
        .collect();
    let mut requests = std::collections::BTreeMap::<u64, Vec<Value>>::new();
    for (index, row) in rows.iter().enumerate() {
        assert_eq!(row["seq"], index + 1);
        assert_eq!(row["payload_type"], "binary");
        let raw = STANDARD
            .decode(row["payload_base64"].as_str().unwrap())
            .unwrap();
        assert_eq!(row["size"], raw.len());
        assert_eq!(row["sha256"], hash(&raw));
        let body = if raw.starts_with(&[0xba, 0xbe]) {
            &raw[10..]
        } else {
            &raw[..]
        };
        let v: Value = serde_json::from_slice(body).unwrap();
        if row["direction"] == "client → simulator" {
            assert_eq!(v["method"], "GET");
            requests
                .entry(row["connection"].as_u64().unwrap())
                .or_default()
                .push(v);
        }
    }
    assert_eq!(requests.len(), owners);
    for messages in requests.values() {
        assert_eq!(
            messages
                .iter()
                .map(|m| m["url"].as_str().unwrap())
                .collect::<Vec<_>>(),
            vec!["/v1/user/parity", "/v1/device/machineInfo"]
        );
    }
    assert_eq!(summary["recorded_bytes"], bytes.len());
    for field in [
        "attempted_frames",
        "recorded_frames",
        "last_recorded_sequence",
    ] {
        assert_eq!(summary[field], rows.len());
    }
    assert!(bytes.len() as u64 <= summary["budget_bytes"].as_u64().unwrap());
    assert!(h.clock().unwrap().infrastructure_failures().is_empty());
    assert_eq!(h.clock().unwrap().active_timers(), 0);
    fs::write(out.join("scope-final.json"),serde_json::to_vec_pretty(&json!({"owners":owners,"outgoing_requests":requests,"wire_sha256":hash(&bytes),"frames":rows.len(),"source_sha256":hash(include_bytes!("simulator_scope_tests.rs")),"scope":"Real independent MemoryPeer WS frames; no actual TLS/CRC/physical/native qualification."})).unwrap()).unwrap();
}
/// The literal device that answers discovery on 127.0.0.1.
fn literal_device() -> Arc<MemoryDiscovery> {
    MemoryDiscovery::device(
        "127.0.0.1:25353".parse().unwrap(),
        json!({"deviceIp":"127.0.0.1","ip":"127.0.0.1","deviceCode":"ZH009","deviceId":"lasercraft-simulator","deviceSn":"SIMULATOR-M1-ULTRA-0001","deviceName":"Literal CT2 simulator","firmwareVersion":"m1-ultra-workflow-1"}),
    )
}
fn discover(s: &SessionHandle) -> Value {
    let epoch = s.device_connection_snapshot().epoch;
    action(
        s,
        "discover_devices",
        json!({"address":"127.0.0.1","expected_connection_epoch":epoch}),
    );
    wait("completed public discovery", || {
        s.device_discovery_snapshot().phase
            != lasercraft::device_discovery::DiscoveryPhase::Searching
    });
    let scan = s.device_discovery_snapshot();
    assert_eq!(
        scan.phase,
        lasercraft::device_discovery::DiscoveryPhase::Complete
    );
    assert_eq!(scan.candidates.len(), 1);
    assert_eq!(
        scan.candidates[0].trust,
        lasercraft::device_discovery::DeviceTrust::KnownSimulator
    );
    json!({"candidate_id":scan.candidates[0].id,"expected_discovery_generation":scan.generation,"expected_connection_epoch":epoch})
}
#[test]
fn discovered_cached_endpoint_survives_disconnect_and_owner_drop_while_live_authority_does_not() {
    let out = output("network");
    let mut h = Harness::new_controlled(&out).unwrap();
    let network = literal_device();
    let foreground = owner(&h, None, None, &network);
    let s = foreground.client();
    let mut ledger = Vec::new();
    observe(&s, &h, &out, "unconfigured", None, false, &mut ledger);
    let selected = discover(&s);
    observe(&s, &h, &out, "discovered-only", None, false, &mut ledger);
    let activation = h.hold_output(true).unwrap();
    action(&s, "select_discovered_device", selected);
    let held = h.held_output_receipt(activation).unwrap();
    assert_eq!(
        s.device_connection_snapshot().state,
        ConnectionState::Connecting
    );
    observe(
        &s,
        &h,
        &out,
        "selected-parity-held",
        Some(ADDRESS),
        false,
        &mut ledger,
    );
    fs::write(out.join("held-connect.json"),serde_json::to_vec_pretty(&json!({"activation":held.activation,"connection":held.connection_id,"generation":held.generation,"bytes":held.bytes})).unwrap()).unwrap();
    h.hold_output(false).unwrap();
    wait("selected Connected", || {
        s.device_connection_snapshot().state == ConnectionState::Connected
    });
    let ready = idle(&h);
    observe(
        &s,
        &h,
        &out,
        "selected-connected",
        Some(ADDRESS),
        true,
        &mut ledger,
    );
    action(&s, "disconnect_device", json!({}));
    wait("Disconnected", || {
        s.device_connection_snapshot().state == ConnectionState::Disconnected
    });
    let first = retire(&h, &out, "disconnect");
    observe(
        &s,
        &h,
        &out,
        "selected-disconnected",
        Some(ADDRESS),
        false,
        &mut ledger,
    );
    drop(foreground);
    observe(
        &s,
        &h,
        &out,
        "selected-foreground-dropped",
        Some(ADDRESS),
        false,
        &mut ledger,
    );
    let fresh = owner(&h, None, None, &network);
    let next = fresh.client();
    observe(
        &next,
        &h,
        &out,
        "fresh-owner-unconfigured",
        None,
        false,
        &mut ledger,
    );
    let selected = discover(&next);
    action(&next, "select_discovered_device", selected);
    wait("new owner Connected", || {
        next.device_connection_snapshot().state == ConnectionState::Connected
    });
    idle(&h);
    observe(
        &next,
        &h,
        &out,
        "fresh-discovered-connected",
        Some(ADDRESS),
        true,
        &mut ledger,
    );
    drop(fresh);
    let second = retire(&h, &out, "new-owner-drop");
    assert!(second[0].connection_id > first[0].connection_id);
    observe(
        &next,
        &h,
        &out,
        "fresh-foreground-dropped",
        Some(ADDRESS),
        false,
        &mut ledger,
    );
    let packets: Vec<_> = network
        .take_requests()
        .into_iter()
        .filter(|(target, _)| target.port() == 25353)
        .map(|(_, frame)| json!({"request":lasercraft::device_discovery::decode_request(&frame),"request_sha256":hash(&frame)}))
        .collect();
    assert_eq!(packets.len(), 2);
    fs::write(
        out.join("discovery-receipts.json"),
        serde_json::to_vec_pretty(&json!({"packets":packets,"first_idle":ready})).unwrap(),
    )
    .unwrap();
    finish(&mut h, &out, 2);
}
#[test]
fn guest_scope_table_requires_live_matching_authority_and_never_invents_discovered_address() {
    let out = output("scope-table");
    let mut h = Harness::new_controlled(&out).unwrap();
    let mut ledger = Vec::new();
    for (case, cap, private, authorized) in [
        ("plain-guest", None, false, false),
        (
            "matching-synthetic",
            Some(SyntheticLoopbackCapability {
                address: ADDRESS.parse().unwrap(),
                leaf_sha256: pin(),
            }),
            false,
            true,
        ),
        (
            "wrong-capability-pin",
            Some(SyntheticLoopbackCapability {
                address: ADDRESS.parse().unwrap(),
                leaf_sha256: [17; 32],
            }),
            false,
            false,
        ),
        (
            "wrong-capability-address",
            Some(SyntheticLoopbackCapability {
                address: "127.0.0.2:28900".parse().unwrap(),
                leaf_sha256: pin(),
            }),
            false,
            false,
        ),
        (
            "private-profile-even-matching-cap",
            Some(SyntheticLoopbackCapability {
                address: ADDRESS.parse().unwrap(),
                leaf_sha256: pin(),
            }),
            true,
            false,
        ),
    ] {
        let profile = if private {
            use std::os::unix::fs::PermissionsExt;
            let path = out.join("synthetic-private-profile.json");
            fs::write(&path,serde_json::to_vec(&json!({"ip":"127.0.0.1","port":28900,"leaf_sha256":hash(include_bytes!("../../../tests/fixtures/localhost-cert.der")),"origin":"atomm://renderer","user_id":"mk-guest","user_key":"bWFrZWJsb2NrLXh0b29s","timezone":"UTC","token":""})).unwrap()).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
            Some(PrivateIdentityProfile::load(&path).unwrap())
        } else {
            None
        };
        let foreground = owner(&h, cap, profile, &literal_device());
        let s = foreground.client();
        if !private {
            observe(
                &s,
                &h,
                &out,
                &format!("{case}-unconfigured"),
                None,
                false,
                &mut ledger,
            );
            configure(&s);
        }
        assert_eq!(
            s.device_connection_snapshot().profile_mode,
            if private {
                ProfileMode::Private
            } else {
                ProfileMode::Guest
            }
        );
        observe(
            &s,
            &h,
            &out,
            &format!("{case}-configured"),
            None,
            false,
            &mut ledger,
        );
        connect(&s);
        let ready = idle(&h);
        assert_eq!(
            s.device_connection_snapshot().state,
            ConnectionState::Connected
        );
        observe(
            &s,
            &h,
            &out,
            &format!("{case}-authentic-connected"),
            None,
            authorized,
            &mut ledger,
        );
        drop(foreground);
        retire(&h, &out, case);
        observe(
            &s,
            &h,
            &out,
            &format!("{case}-owner-dropped"),
            None,
            false,
            &mut ledger,
        );
        fs::write(
            out.join(format!("idle-{case}.json")),
            serde_json::to_vec_pretty(&ready).unwrap(),
        )
        .unwrap();
    }
    finish(&mut h, &out, 5);
}
#[test]
fn scope_ledger_oracle_rejects_cached_address_and_live_authority_conflation() {
    use std::panic::{AssertUnwindSafe, catch_unwind};
    assert!(
        catch_unwind(AssertUnwindSafe(|| check_pair(
            (Some(ADDRESS.parse().unwrap()), true),
            Some(ADDRESS),
            false
        )))
        .is_err()
    );
    assert!(
        catch_unwind(AssertUnwindSafe(|| check_pair(
            (None, false),
            Some(ADDRESS),
            false
        )))
        .is_err()
    );
    assert!(
        catch_unwind(AssertUnwindSafe(|| check_pair(
            (Some(ADDRESS.parse().unwrap()), true),
            None,
            true
        )))
        .is_err()
    );
}
