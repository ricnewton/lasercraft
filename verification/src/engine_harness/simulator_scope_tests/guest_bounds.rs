//! Public Session guest schema/value bounds; typed controller tests are supporting,
//! not substituted evidence. No TLS/physical endpoint qualification.
use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

struct CountingConnector {
    inner: Arc<dyn ByteStreamConnector>,
    calls: Arc<AtomicUsize>,
}
impl ByteStreamConnector for CountingConnector {
    fn connect(
        &self,
        endpoint: &IdentityEndpoint,
        role: ConnectionRole,
        timeout: Duration,
        deadline: Instant,
    ) -> Result<Box<dyn PendingByteStream>, TransportError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.inner.connect(endpoint, role, timeout, deadline)
    }
    fn connect_with_time(
        &self,
        endpoint: &IdentityEndpoint,
        role: ConnectionRole,
        timeout: Duration,
        deadline: Instant,
        time: Arc<dyn TransportTime>,
    ) -> Result<Box<dyn PendingByteStream>, TransportError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.inner
            .connect_with_time(endpoint, role, timeout, deadline, time)
    }
}
fn setup_owner(h: &Harness, calls: Arc<AtomicUsize>) -> SessionOwner {
    let mut runtime = h.transport_runtime();
    runtime.connector = Arc::new(CountingConnector {
        inner: runtime.connector,
        calls,
    });
    SessionOwner::new_with_dependencies(SessionDependencies {
        device: DeviceOwner::new_with_runtime(None, runtime),
        fonts: FontRegistry::bundled(),
        network_services: NetworkServices::Disabled,
    })
    .unwrap()
}
fn baseline(epoch: u64) -> Value {
    json!({"expected_connection_epoch":epoch,"ip":"127.0.0.1","port":28900,"leaf_sha256":hash(include_bytes!("../../../../simulator/certs/localhost-cert.der")),"timezone":"UTC","expected_identity":{"machine_type":"M1 Ultra","laser_power":20.0,"firmware":"m1-ultra-workflow-1"}})
}
fn edit(base: &Value, key: &str, value: Value) -> Value {
    let mut result = base.clone();
    if let Some(nested) = key.strip_prefix("expected_identity.") {
        result["expected_identity"][nested] = value;
    } else {
        result[key] = value;
    }
    result
}
fn project(s: &SessionHandle) -> Value {
    json!({"editor":s.editor_snapshot(),"connection":s.device_connection_snapshot(),"identity":s.device_identity_snapshot(),"runtime":s.device_runtime_snapshot(),"settings":s.device_settings_snapshot(),"cached_simulator_address":s.configured_simulator_address().map(|a|a.to_string()),"simulator_authorized":s.simulator_authorized()})
}
#[test]
fn public_guest_bounds_refuse_atomically_accept_literal_edges_then_connect_same_owner() {
    let out = output("guest-bounds");
    let mut h = Harness::new_controlled(&out).unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let foreground = setup_owner(&h, calls.clone());
    let s = foreground.client();
    s.add_rectangle(10., 20., 30., 40.).unwrap();
    s.add_rectangle(70., 80., 5., 6.).unwrap();
    let redo = s.document();
    assert!(s.action("undo", json!({}), false).ok);
    let editor = s.editor_snapshot();
    assert!(editor.2.can_redo);
    let now = h.clock().unwrap().now();
    // Keep a valid existing profile while refusing replacements; no connector
    // call is permitted during any local configuration, accepted or refused.
    let installed = s.action("configure_guest_device", baseline(0), false);
    assert!(installed.ok, "{installed:?}");
    assert_eq!(s.device_connection_snapshot().epoch, 1);
    let base = baseline(1);
    let cases = vec![
        ("port-zero", "port", json!(0), "invalid_guest_profile"),
        ("port-over-u16", "port", json!(65536), "invalid_arguments"),
        ("port-negative", "port", json!(-1), "invalid_arguments"),
        ("port-fraction", "port", json!(1.5), "invalid_arguments"),
        (
            "pin-63",
            "leaf_sha256",
            json!("a".repeat(63)),
            "invalid_guest_profile",
        ),
        (
            "pin-65",
            "leaf_sha256",
            json!("a".repeat(65)),
            "invalid_guest_profile",
        ),
        (
            "pin-nonhex-64",
            "leaf_sha256",
            json!("g".repeat(64)),
            "invalid_guest_profile",
        ),
        (
            "pin-allzero",
            "leaf_sha256",
            json!("0".repeat(64)),
            "invalid_guest_profile",
        ),
        (
            "timezone-empty",
            "timezone",
            json!(""),
            "invalid_guest_profile",
        ),
        (
            "timezone-65",
            "timezone",
            json!("A".repeat(65)),
            "invalid_guest_profile",
        ),
        (
            "timezone-space",
            "timezone",
            json!("Europe London"),
            "invalid_guest_profile",
        ),
        (
            "timezone-unicode",
            "timezone",
            json!("日本"),
            "invalid_guest_profile",
        ),
        (
            "machine-empty",
            "expected_identity.machine_type",
            json!(""),
            "invalid_guest_profile",
        ),
        (
            "machine-other",
            "expected_identity.machine_type",
            json!("M1 Other"),
            "invalid_guest_profile",
        ),
        (
            "power-zero",
            "expected_identity.laser_power",
            json!(0),
            "invalid_guest_profile",
        ),
        (
            "power-negative",
            "expected_identity.laser_power",
            json!(-1),
            "invalid_guest_profile",
        ),
        (
            "power-other",
            "expected_identity.laser_power",
            json!(10),
            "invalid_guest_profile",
        ),
        (
            "power-near20",
            "expected_identity.laser_power",
            json!(20.0001),
            "invalid_guest_profile",
        ),
        (
            "power-null-not-number",
            "expected_identity.laser_power",
            Value::Null,
            "invalid_arguments",
        ),
        (
            "power-string-not-number",
            "expected_identity.laser_power",
            json!("NaN"),
            "invalid_arguments",
        ),
        (
            "firmware-empty",
            "expected_identity.firmware",
            json!(""),
            "invalid_guest_profile",
        ),
        (
            "firmware-81",
            "expected_identity.firmware",
            json!("F".repeat(81)),
            "invalid_guest_profile",
        ),
        (
            "nested-unknown-field",
            "expected_identity.extra",
            json!(1),
            "invalid_arguments",
        ),
        (
            "unspecified-ip",
            "ip",
            json!("0.0.0.0"),
            "invalid_guest_profile",
        ),
        (
            "multicast-ip",
            "ip",
            json!("224.0.0.1"),
            "invalid_guest_profile",
        ),
    ];
    let mut rows = Vec::new();
    for (label, key, value, code) in cases {
        let before = project(&s);
        let typed = s.editor_snapshot();
        let wire = fs::read(out.join("wire.jsonl")).unwrap();
        let args = edit(&base, key, value);
        let reply = s.action("configure_guest_device", args.clone(), false);
        let after = project(&s);
        rows.push(json!({"kind":"refused","case":label,"arguments":args,"expected_code":code,"reply":reply,"before":before,"after":after,"connector_calls":calls.load(Ordering::SeqCst),"wire_bytes":wire.len(),"wire_sha256":hash(&wire)}));
        fs::write(
            out.join("guest-bounds-ledger.json"),
            serde_json::to_vec_pretty(&rows).unwrap(),
        )
        .unwrap();
        assert!(!reply.ok, "{label}: {reply:?}");
        assert_eq!(reply.code.as_deref(), Some(code), "{label}");
        assert_eq!(after, before, "{label}");
        assert_eq!(s.editor_snapshot(), typed, "{label}: typed editor");
        assert_eq!(fs::read(out.join("wire.jsonl")).unwrap(), wire);
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert_eq!(h.clock().unwrap().now(), now);
    }
    let positive = vec![
        ("port-one", "port", json!(1)),
        ("port-max-u16", "port", json!(65535)),
        ("timezone-one", "timezone", json!("U")),
        ("timezone-64", "timezone", json!("A".repeat(64))),
        ("timezone-allowed-ascii", "timezone", json!("A_Z/0-+")),
        ("firmware-one", "expected_identity.firmware", json!("F")),
        (
            "firmware-80",
            "expected_identity.firmware",
            json!("F".repeat(80)),
        ),
        ("firmware-null", "expected_identity.firmware", Value::Null),
        (
            "pin-uppercase",
            "leaf_sha256",
            json!(base["leaf_sha256"].as_str().unwrap().to_ascii_uppercase()),
        ),
    ];
    for (label, key, value) in positive {
        let previous = s.device_connection_snapshot().epoch;
        let args = edit(&baseline(previous), key, value);
        let reply = s.action("configure_guest_device", args.clone(), false);
        let connection = s.device_connection_snapshot();
        rows.push(json!({"kind":"accepted","case":label,"arguments":args,"reply":reply,"connection":connection,"connector_calls":calls.load(Ordering::SeqCst)}));
        fs::write(
            out.join("guest-bounds-ledger.json"),
            serde_json::to_vec_pretty(&rows).unwrap(),
        )
        .unwrap();
        assert!(reply.ok, "{label}: {reply:?}");
        assert_eq!(connection.epoch, previous + 1);
        assert!(connection.configured);
        assert_eq!(connection.state, ConnectionState::Disconnected);
        assert_eq!(connection.profile_mode, ProfileMode::Guest);
        assert_eq!(s.editor_snapshot(), editor);
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert!(fs::read(out.join("wire.jsonl")).unwrap().is_empty());
        assert_eq!(h.clock().unwrap().now(), now);
    }
    let epoch = s.device_connection_snapshot().epoch;
    let restored = s.action("configure_guest_device", baseline(epoch), false);
    assert!(restored.ok, "{restored:?}");
    assert_eq!(s.device_connection_snapshot().epoch, epoch + 1);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    connect(&s);
    let idle_receipt = idle(&h);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(s.editor_snapshot(), editor);
    assert!(!s.simulator_authorized());
    assert!(s.configured_simulator_address().is_none());
    assert!(s.action("redo", json!({}), false).ok);
    assert_eq!(s.document(), redo);
    assert!(s.action("undo", json!({}), false).ok);
    assert_eq!(s.document(), editor.0);
    let connected = project(&s);
    drop(foreground);
    let joined = retire(&h, &out, "guest-bounds");
    assert_eq!(joined.len(), 1);
    finish(&mut h, &out, 1);
    fs::write(out.join("guest-bounds-result.json"),serde_json::to_vec_pretty(&json!({"source_sha256":hash(include_bytes!("guest_bounds.rs")),"ledger_rows":rows.len(),"refusals":25,"accepted_boundaries":9,"initial_configuration":installed,"final_configuration":restored,"final_connected":connected,"connector_calls":calls.load(Ordering::SeqCst),"idle_receipt":idle_receipt,"actual_redo_document":redo,"limits":"Public Session configure route, actual independent MemoryPeer WS/parity/identity; no realTLS or physical endpoint qualification. Edge ports/timezones/firmware were local configurations only, then normal pinned endpoint restored before connect. JSON cannot encode NaN/Infinity; null/string are type refusal, not numeric nonfinite admission. Projection/typed editor preservation and actualRedo payload, not hiddenprofile field introspection/allprivatehistory. No CLI/MCP/native/concurrentBusy/shutdown or time-deadline claim."})).unwrap()).unwrap();
}
