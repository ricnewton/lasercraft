//! Independent literal discovery frames into the actual public Session
//! discovery scanner over the in-memory discovery network. The test closes
//! each search window, so nothing depends on the 1.6 s UDP collection time.
//! No production codec, generic fault hook or private State mutation.

#[path = "public_discovery_admission/refresh.rs"]
mod refresh;
use aes::Aes256;
use base64::{Engine, engine::general_purpose::STANDARD};
use cbc::cipher::{
    BlockDecryptMut, BlockEncryptMut, KeyIvInit,
    block_padding::{NoPadding, Pkcs7},
};
use lasercraft::{
    device::DeviceOwner,
    device_discovery::{DeviceTrust, DiscoveryPhase, DiscoverySnapshot, MemoryDiscovery},
    session::{NetworkServices, SessionDependencies, SessionHandle, SessionOwner},
    text::FontRegistry,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fs,
    io::Write,
    net::{Ipv4Addr, SocketAddr},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};
const FIRMWARE: &str = "m1-ultra-workflow-1";
fn hash(b: &[u8]) -> String {
    format!("{:x}", Sha256::digest(b))
}
fn key(raw: &[u8]) -> [u8; 32] {
    let mut k = [0; 32];
    k[..raw.len()].copy_from_slice(raw);
    k
}
fn encode(raw: &[u8]) -> Vec<u8> {
    let iv = [29u8; 16];
    let mut frame = iv.to_vec();
    frame.extend(
        cbc::Encryptor::<Aes256>::new(&key(b"makeblocsdbfjssjkkejqbcsdjfbqlla").into(), &iv.into())
            .encrypt_padded_vec_mut::<Pkcs7>(raw),
    );
    frame
}
fn frame(v: &Value, size: Option<usize>) -> Vec<u8> {
    let mut raw = serde_json::to_vec(v).unwrap();
    if let Some(size) = size {
        assert!(raw.len() < size - 17);
        raw.resize(size - 17, b' ');
    }
    let result = encode(&raw);
    if let Some(size) = size {
        assert_eq!(result.len(), size);
    }
    result
}
fn response(id: u64, ip: u8, name: &str, identity: &str, serial: &str, firmware: &str) -> Value {
    let address = format!("127.0.0.{ip}");
    json!({"type":"deviceFind","method":"response","data":{"requestId":id,"deviceIp":address,"ip":address,"deviceCode":"ZH009","deviceId":identity,"deviceSn":serial,"deviceName":name,"firmwareVersion":firmware}})
}
fn known(id: u64, ip: u8, name: &str, firmware: &str) -> Value {
    response(
        id,
        ip,
        name,
        "lasercraft-simulator",
        "SIMULATOR-M1-ULTRA-0001",
        firmware,
    )
}
struct NoTransport(Arc<AtomicUsize>);
impl lasercraft::transport::connector::ByteStreamConnector for NoTransport {
    fn connect(
        &self,
        _: &lasercraft::transport::IdentityEndpoint,
        _: lasercraft::transport::ConnectionRole,
        _: Duration,
        _: Instant,
    ) -> Result<
        Box<dyn lasercraft::transport::connector::PendingByteStream>,
        lasercraft::transport::TransportError,
    > {
        self.0.fetch_add(1, Ordering::SeqCst);
        Err(lasercraft::transport::TransportError::Disconnected)
    }
}
fn owner(sources: &Sources) -> (SessionOwner, Arc<AtomicUsize>) {
    let count = Arc::new(AtomicUsize::new(0));
    let owner = SessionOwner::new_with_dependencies(SessionDependencies {
        device: DeviceOwner::new_with_connector(None, Arc::new(NoTransport(count.clone())))
            .with_discovery(sources.network.network()),
        fonts: FontRegistry::bundled(),
        network_services: NetworkServices::Enabled,
    })
    .unwrap();
    (owner, count)
}
struct Search {
    id: u64,
    generation: u64,
    started: Instant,
}
struct Sources {
    out: PathBuf,
    network: Arc<MemoryDiscovery>,
    receipts: Vec<Value>,
    receipt_file: fs::File,
}
impl Sources {
    fn new(label: &str) -> Self {
        let out = std::env::var_os("CARGO_TARGET_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/reliability")
            })
            .join("public-discovery-admission")
            .join(format!("{label}-{:032x}", rand::random::<u128>()));
        fs::create_dir_all(&out).unwrap();
        eprintln!("Public discovery admission evidence: {}", out.display());
        let receipt_file = fs::File::create(out.join("send-receipts.jsonl")).unwrap();
        Self {
            out,
            receipt_file,
            network: MemoryDiscovery::new(),
            receipts: Vec::new(),
        }
    }
    fn begin(&self, s: &SessionHandle, label: &str, primary: u8) -> Search {
        let epoch = s.device_connection_snapshot().epoch;
        let started = Instant::now();
        let reply = s.action(
            "discover_devices",
            json!({"address":format!("127.0.0.{primary}"),"expected_connection_epoch":epoch}),
            false,
        );
        assert!(reply.ok, "{reply:?}");
        let generation = reply.result.unwrap()["generation"].as_u64().unwrap();
        let (destination, bytes) = self.network.request(Duration::from_secs(3)).unwrap();
        assert_eq!(
            destination,
            format!("127.0.0.{primary}:25353").parse().unwrap()
        );
        // The same request also goes to the second discovery port.
        let (second, copy) = self.network.request(Duration::from_secs(3)).unwrap();
        assert_eq!(second.port(), 25454);
        assert_eq!(copy, bytes);
        let n = bytes.len();
        let raw = cbc::Decryptor::<Aes256>::new(
            &key(b"makeblockmakeblockmakeblock-2025").into(),
            bytes[..16].into(),
        )
        .decrypt_padded_vec_mut::<Pkcs7>(&bytes[16..n])
        .unwrap();
        let request: Value = serde_json::from_slice(&raw).unwrap();
        assert_eq!(request["type"], "deviceFind");
        assert_eq!(request["method"], "request");
        assert_eq!(request["data"]["clientType"], "atomnClient");
        let id = request["data"]["requestId"].as_u64().unwrap();
        assert!(id <= u32::MAX as u64);
        fs::write(self.out.join(format!("{label}-request.json")),serde_json::to_vec_pretty(&json!({"request":request,"raw_base64":STANDARD.encode(&bytes[..n]),"raw_sha256":hash(&bytes[..n]),"destination":destination.to_string(),"generation":generation,"elapsed_since_action_ms":started.elapsed().as_millis()})).unwrap()).unwrap();
        Search {
            id,
            generation,
            started,
        }
    }
    fn send(&mut self, search: &Search, ip: u8, label: &str, raw: Vec<u8>, decoded: Option<Value>) {
        let source = SocketAddr::from((Ipv4Addr::new(127, 0, 0, ip), 25353));
        let before = search.started.elapsed().as_micros();
        let sent = raw.len();
        self.network.reply(source, raw.clone());
        self.receipts.push(json!({"label":label,"current_request_id":search.id,"generation":search.generation,"source":source.to_string(),"sent_bytes":sent,"sent_base64":STANDARD.encode(&raw),"sent_sha256":hash(&raw),"decoded_fixture":decoded,"send_started_us_from_action":before,"send_completed_us_from_action":search.started.elapsed().as_micros()}));
        assert!(self.receipts.len() <= 300);
        serde_json::to_writer(&mut self.receipt_file, self.receipts.last().unwrap()).unwrap();
        self.receipt_file.write_all(b"\n").unwrap();
    }
    fn value(&mut self, search: &Search, ip: u8, label: &str, value: Value, size: Option<usize>) {
        let raw = frame(&value, size);
        self.send(search, ip, label, raw, Some(value));
    }
    /// Closes the search window and waits for the result.
    fn complete(&self, s: &SessionHandle, search: &Search, label: &str) -> DiscoverySnapshot {
        self.network.close_window();
        self.complete_open(s, search, label)
    }
    /// Waits with the window open, so only the scanner's own datagram budget
    /// can end the search.
    fn complete_open(&self, s: &SessionHandle, search: &Search, label: &str) -> DiscoverySnapshot {
        let end = Instant::now() + Duration::from_secs(5);
        loop {
            let scan = s.device_discovery_snapshot();
            if scan.phase != DiscoveryPhase::Searching {
                fs::write(self.out.join(format!("{label}-result.json")),serde_json::to_vec_pretty(&json!({"elapsed_from_action_ms":search.started.elapsed().as_millis(),"snapshot":scan})).unwrap()).unwrap();
                fs::write(
                    self.out.join("send-receipts.json"),
                    serde_json::to_vec_pretty(&self.receipts).unwrap(),
                )
                .unwrap();
                assert_eq!(scan.phase, DiscoveryPhase::Complete);
                assert_eq!(scan.generation, search.generation);
                assert!(scan.error.is_none());
                return scan;
            }
            assert!(Instant::now() < end, "scan completion watchdog");
        }
    }
}
struct Expected {
    ip: u8,
    name: String,
    identity: String,
    serial: String,
    firmware: String,
    trust: DeviceTrust,
}
fn expected_known(ip: u8, name: &str, fw: &str) -> Expected {
    Expected {
        ip,
        name: name.into(),
        identity: "lasercraft-simulator".into(),
        serial: "SIMULATOR-M1-ULTRA-0001".into(),
        firmware: fw.into(),
        trust: if fw == FIRMWARE {
            DeviceTrust::KnownSimulator
        } else {
            DeviceTrust::Unverified
        },
    }
}
fn check(scan: &DiscoverySnapshot, expected: &[Expected]) {
    assert_eq!(scan.candidates.len(), expected.len());
    let mut ids = BTreeSet::new();
    for (c, e) in scan.candidates.iter().zip(expected) {
        assert_eq!(c.address, Ipv4Addr::new(127, 0, 0, e.ip));
        assert_eq!(c.name, e.name);
        assert_eq!(c.device_code, "ZH009");
        assert_eq!(c.device_id, e.identity);
        assert_eq!(c.serial, e.serial);
        assert_eq!(c.firmware, e.firmware);
        assert_eq!(c.trust, e.trust);
        assert!(!c.id.is_empty() && ids.insert(c.id.clone()));
    }
}
fn unchanged(
    s: &SessionHandle,
    document: &lasercraft::model::Document,
    metadata: &lasercraft::session::SessionMetadata,
    count: &AtomicUsize,
) {
    assert_eq!(&s.document(), document);
    assert_eq!(&s.metadata(), metadata);
    assert_eq!(count.load(Ordering::SeqCst), 0);
    assert!(!s.simulator_authorized());
    assert!(s.configured_simulator_address().is_none());
    assert!(!s.device_connection_snapshot().configured);
}
#[test]
fn actual_prior_search_and_invalid_frames_are_ignored_before_current_valid_dedup_and_recovery() {
    let mut sources = Sources::new("parser");
    let (foreground, count) = owner(&sources);
    let s = foreground.client();
    s.add_rectangle(1., 2., 3., 4.).unwrap();
    let document = s.document();
    let metadata = s.metadata();
    let a = sources.begin(&s, "A", 2);
    let old = known(a.id, 2, "Captured old A", "unverified-route");
    let old_raw = frame(&old, None);
    sources.send(&a, 2, "A-current-low", old_raw.clone(), Some(old));
    sources.value(
        &a,
        3,
        "A-higher-duplicate",
        known(a.id, 3, "Higher A", FIRMWARE),
        None,
    );
    let first = sources.complete(&s, &a, "A");
    check(
        &first,
        &[expected_known(2, "Captured old A", "unverified-route")],
    );
    unchanged(&s, &document, &metadata, &count);
    let b = sources.begin(&s, "B", 2);
    assert_ne!(
        a.id, b.id,
        "random search IDs collided; stale fixture not actuated"
    );
    sources.send(&b, 2, "captured-prior-A-replay", old_raw, None);
    let mut mismatch = response(b.id, 12, "BAD-advertised", "BAD-11", "BAD-11", "bad");
    sources.value(&b, 11, "sender-advertised-mismatch", mismatch.clone(), None);
    mismatch = response(b.id, 13, "BAD-secondary-ip", "BAD-13", "BAD-13", "bad");
    mismatch["data"]["ip"] = json!("127.0.0.14");
    sources.value(&b, 13, "secondary-ip-mismatch", mismatch, None);
    sources.send(
        &b,
        15,
        "valid-CBC-malformed-JSON",
        encode(b"{malformed-json"),
        None,
    );
    let iv = [29u8; 16];
    let mut bad_padding = iv.to_vec();
    bad_padding.extend(
        cbc::Encryptor::<Aes256>::new(&key(b"makeblocsdbfjssjkkejqbcsdjfbqlla").into(), &iv.into())
            .encrypt_padded_vec_mut::<NoPadding>(&[0; 16]),
    );
    assert!(
        cbc::Decryptor::<Aes256>::new(
            &key(b"makeblocsdbfjssjkkejqbcsdjfbqlla").into(),
            bad_padding[..16].into()
        )
        .decrypt_padded_vec_mut::<Pkcs7>(&bad_padding[16..])
        .is_err()
    );
    sources.send(&b, 16, "bad-PKCS7-padding", bad_padding, None);
    sources.send(&b, 17, "31-byte-short", vec![0; 31], None);
    sources.value(
        &b,
        18,
        "4112-byte-overlarge-valid-JSON",
        response(b.id, 18, "BAD-overlarge", "BAD-18", "BAD-18", "bad"),
        Some(4112),
    );
    sources.value(
        &b,
        19,
        "257-byte-name",
        response(b.id, 19, &"x".repeat(257), "BAD-19", "BAD-19", "bad"),
        None,
    );
    sources.value(
        &b,
        3,
        "B-current-higher-first",
        known(b.id, 3, "Higher B", FIRMWARE),
        None,
    );
    sources.value(
        &b,
        2,
        "4096-byte-current-lower",
        known(b.id, 2, "Current B", "unverified-route"),
        Some(4096),
    );
    sources.value(
        &b,
        4,
        "different-identity-same-name",
        response(b.id, 4, "Current B", "OTHER", "OTHER-SERIAL", "other-1"),
        None,
    );
    sources.value(
        &b,
        3,
        "B-higher-duplicate-again",
        known(b.id, 3, "Higher B", FIRMWARE),
        None,
    );
    let current = sources.complete(&s, &b, "B");
    let expected = [
        expected_known(2, "Current B", "unverified-route"),
        Expected {
            ip: 4,
            name: "Current B".into(),
            identity: "OTHER".into(),
            serial: "OTHER-SERIAL".into(),
            firmware: "other-1".into(),
            trust: DeviceTrust::Unverified,
        },
    ];
    check(&current, &expected);
    unchanged(&s, &document, &metadata, &count);
    // Corrupt returned copies only: same route/identity but stale A name, and a
    // transfer of higher-route trust must both be caught by this literal oracle.
    use std::panic::{AssertUnwindSafe, catch_unwind};
    let mut stale = current.clone();
    stale.candidates[0].name = "Captured old A".into();
    assert!(catch_unwind(AssertUnwindSafe(|| check(&stale, &expected))).is_err());
    let mut trust = current.clone();
    trust.candidates[0].trust = DeviceTrust::KnownSimulator;
    assert!(catch_unwind(AssertUnwindSafe(|| check(&trust, &expected))).is_err());
    let c = sources.begin(&s, "C", 2);
    sources.value(
        &c,
        2,
        "next-valid-recovery",
        known(c.id, 2, "Recovery", FIRMWARE),
        None,
    );
    let recovered = sources.complete(&s, &c, "C");
    check(&recovered, &[expected_known(2, "Recovery", FIRMWARE)]);
    unchanged(&s, &document, &metadata, &count);
    foreground
        .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
        .unwrap();
    fs::write(sources.out.join("summary.json"),serde_json::to_vec_pretty(&json!({"A":first,"B":current,"C":recovered,"send_count":sources.receipts.len(),"source_sha256":hash(include_bytes!("public_discovery_admission.rs")),"limits":"Fixture sends/order observed, not packet receive trace. Two arbitrary requestIDs genuinely captured; no synthetic future IDs. No trust/connect/physical authority claim. Overlarge4112-byte datagram may be truncated by4097-byte scanner buffer; no isolated parser-branch claim."})).unwrap()).unwrap();
}
#[test]
fn public_scan_quota_caps_candidates_but_still_replaces_preferred_route_at_capacity() {
    let mut sources = Sources::new("quota");
    let (foreground, count) = owner(&sources);
    let s = foreground.client();
    let doc = s.document();
    let meta = s.metadata();
    let search = sources.begin(&s, "quota", 10);
    for index in 0..64u8 {
        let ip = index + 10;
        let value = if index == 0 {
            known(search.id, ip, "Higher capacity route", FIRMWARE)
        } else {
            response(
                search.id,
                ip,
                &format!("Device-{index:02}"),
                &format!("QUOTA-{index:02}"),
                &format!("SERIAL-{index:02}"),
                "quota-1",
            )
        };
        sources.value(&search, ip, "initial-64", value, None);
    }
    sources.value(
        &search,
        74,
        "65th-distinct-rejected",
        response(search.id, 74, "EXCESS", "EXCESS", "EXCESS", "quota-1"),
        None,
    );
    sources.value(
        &search,
        2,
        "preferred-duplicate-at-capacity",
        known(
            search.id,
            2,
            "Preferred capacity route",
            "preferred-unverified",
        ),
        None,
    );
    for _ in 0..190 {
        sources.send(
            &search,
            10,
            "quota-invalid-short-counts-datagram",
            vec![0; 31],
            None,
        );
    }
    assert_eq!(sources.receipts.len(), 256);
    // The window stays open: only the 256-datagram budget ends this search.
    let result = sources.complete_open(&s, &search, "quota");
    let mut expected = vec![expected_known(
        2,
        "Preferred capacity route",
        "preferred-unverified",
    )];
    for index in 1..64u8 {
        expected.push(Expected {
            ip: index + 10,
            name: format!("Device-{index:02}"),
            identity: format!("QUOTA-{index:02}"),
            serial: format!("SERIAL-{index:02}"),
            firmware: "quota-1".into(),
            trust: DeviceTrust::Unverified,
        });
    }
    check(&result, &expected);
    unchanged(&s, &doc, &meta, &count);
    foreground
        .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
        .unwrap();
    fs::write(sources.out.join("summary.json"),serde_json::to_vec_pretty(&json!({"result":result,"sends":sources.receipts.len(),"source_sha256":hash(include_bytes!("public_discovery_admission.rs")),"proof":"The search window was never closed, so only the scanner's 256-datagram budget could complete the search."})).unwrap()).unwrap();
}
