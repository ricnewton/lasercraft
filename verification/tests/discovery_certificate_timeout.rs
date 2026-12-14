//! Actual stalled certificate observation and same-candidate public recovery.
//! Literal UDP identity advertises an unverified model; TLS/WS and application
//! replies come from the independent simulator runtime. No production codec or
//! expected-output generator is used. System scan/review clocks are unchanged.
#[path = "discovery_certificate_timeout/shutdown.rs"]
mod shutdown;
use aes::Aes256;
use cbc::cipher::{BlockDecryptMut, BlockEncryptMut, KeyIvInit, block_padding::Pkcs7};
use lasercraft::{
    device::{ConnectionState, DeviceOwner, IdentityState},
    device_discovery::{DeviceTrust, DiscoveryPhase},
    session::{NetworkServices, SessionDependencies, SessionHandle, SessionOwner},
    text::FontRegistry,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Read},
    net::{Ipv4Addr, TcpListener, UdpSocket},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn key(raw: &[u8]) -> [u8; 32] {
    let mut out = [0; 32];
    out[..raw.len()].copy_from_slice(raw);
    out
}
fn wait(label: &str, mut ready: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(8);
    while !ready() {
        assert!(Instant::now() < end, "infrastructure watchdog: {label}");
        thread::sleep(Duration::from_millis(2));
    }
}
fn advertise(
    socket: UdpSocket,
    stopping: Arc<AtomicBool>,
    recorded: Arc<Mutex<Vec<Value>>>,
) -> Result<(), String> {
    let mut bytes = [0u8; 4096];
    while !stopping.load(Ordering::Acquire) {
        let (n, peer) = match socket.recv_from(&mut bytes) {
            Ok(x) => x,
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                continue;
            }
            Err(e) => return Err(e.to_string()),
        };
        if n < 32 || !n.is_multiple_of(16) {
            return Err("unexpected discovery frame boundary".into());
        }
        let raw = cbc::Decryptor::<Aes256>::new(
            &key(b"makeblockmakeblockmakeblock-2025").into(),
            bytes[..16].into(),
        )
        .decrypt_padded_vec_mut::<Pkcs7>(&bytes[16..n])
        .map_err(|e| e.to_string())?;
        let v: Value = serde_json::from_slice(&raw).map_err(|e| e.to_string())?;
        if v["type"] != "deviceFind"
            || v["method"] != "request"
            || v["data"]["version"] != "1.0"
            || v["data"]["clientType"] != "atomnClient"
            || !peer.ip().is_loopback()
        {
            return Err("unexpected literal discovery request".into());
        }
        let id = v["data"]["requestId"]
            .as_u64()
            .filter(|x| *x <= u32::MAX as u64)
            .ok_or("request identity")?;
        let reply = json!({"type":"deviceFind","method":"response","data":{"requestId":id,"deviceIp":"127.0.0.1","ip":"127.0.0.1","deviceCode":"ZH009","deviceId":"CERTIFICATE-STALL-FIXTURE","deviceSn":"SYNTHETIC-CERTIFICATE-STALL-0001","deviceName":"Certificate stall fixture","firmwareVersion":"m1-ultra-workflow-1"}});
        let iv = [19u8; 16];
        let mut answer = iv.to_vec();
        answer.extend(
            cbc::Encryptor::<Aes256>::new(
                &key(b"makeblocsdbfjssjkkejqbcsdjfbqlla").into(),
                &iv.into(),
            )
            .encrypt_padded_vec_mut::<Pkcs7>(&serde_json::to_vec(&reply).unwrap()),
        );
        socket.send_to(&answer, peer).map_err(|e| e.to_string())?;
        let mut rows = recorded.lock().unwrap();
        if rows.len() >= 8 {
            return Err("unexpected request budget".into());
        }
        rows.push(json!({"request":v,"request_sha256":hash(&bytes[..n]),"reply":reply,"reply_sha256":hash(&answer),"peer":peer.to_string()}));
    }
    Ok(())
}
type Joined = thread::Result<Result<(), String>>;

struct Fixture {
    out: PathBuf,
    stop: Arc<AtomicBool>,
    advertiser: Option<JoinHandle<Result<(), String>>>,
    simulator: Option<JoinHandle<Result<(), String>>>,
    receipts: Arc<Mutex<Vec<Value>>>,
}
impl Fixture {
    fn new() -> Self {
        let out = std::env::var_os("CARGO_TARGET_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/reliability")
            })
            .join("discovery-certificate-timeout")
            .join(format!("{:032x}", rand::random::<u128>()));
        fs::create_dir_all(&out).unwrap();
        eprintln!("Discovery certificate timeout evidence: {}", out.display());
        let socket = UdpSocket::bind("127.0.0.1:25353").unwrap();
        socket
            .set_read_timeout(Some(Duration::from_millis(60)))
            .unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let receipts = Arc::new(Mutex::new(Vec::new()));
        let stopping = stop.clone();
        let recorded = receipts.clone();
        let advertiser = thread::Builder::new()
            .name("certificate-timeout-advertiser".into())
            .spawn(move || advertise(socket, stopping, recorded))
            .unwrap();
        // Own the first thread before any later endpoint/simulator setup.
        Self {
            out,
            stop,
            advertiser: Some(advertiser),
            simulator: None,
            receipts,
        }
    }
    fn start_simulator(&mut self) {
        let config = lasercraft_simulator::cli::Config {
            output: self.out.join("simulator"),
            lifetime: Some(60),
            port: 28900,
            bind: Ipv4Addr::LOCALHOST,
            advertise: Ipv4Addr::LOCALHOST,
            automatic_network: false,
            discovery: false,
            multicast: false,
            studio_events: false,
            record_wire: true,
            gui: false,
            manual_clock: true,
        };
        let (ready, started) = mpsc::sync_channel(1);
        let stopping = self.stop.clone();
        let simulator = thread::Builder::new()
            .name("certificate-timeout-simulator".into())
            .spawn(move || {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|e| e.to_string())?;
                rt.block_on(lasercraft_simulator::runtime::run(config, stopping, ready))
            })
            .unwrap();
        self.simulator = Some(simulator);
        started.recv_timeout(Duration::from_secs(8)).unwrap();
    }
    fn packets(&self) -> Vec<Value> {
        self.receipts.lock().unwrap().clone()
    }
    fn wire(&self) -> Vec<u8> {
        fs::read(self.out.join("simulator/wire.jsonl")).unwrap()
    }
    fn finish(&mut self) -> (Joined, Joined) {
        self.stop.store(true, Ordering::Release);
        let a = self.advertiser.take().unwrap().join();
        let s = self.simulator.take().unwrap().join();
        (a, s)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(a) = self.advertiser.take() {
            let _ = a.join();
        }
        if let Some(s) = self.simulator.take() {
            let _ = s.join();
        }
    }
}
fn owner() -> SessionOwner {
    SessionOwner::new_with_dependencies(SessionDependencies {
        device: DeviceOwner::new(None),
        fonts: FontRegistry::bundled(),
        network_services: NetworkServices::Enabled,
    })
    .unwrap()
}
fn snapshot(h: &SessionHandle) -> Value {
    json!({"document":h.document(),"metadata":h.metadata(),"discovery":h.device_discovery_snapshot(),"connection":h.device_connection_snapshot(),"identity":h.device_identity_snapshot(),"runtime":h.device_runtime_snapshot(),"simulator_authorized":h.simulator_authorized()})
}
fn search(h: &SessionHandle) -> Value {
    let epoch = h.device_connection_snapshot().epoch;
    let admitted = h.action(
        "discover_devices",
        json!({"address":"127.0.0.1","expected_connection_epoch":epoch}),
        false,
    );
    assert!(admitted.ok, "{admitted:?}");
    wait("scan Complete", || {
        h.device_discovery_snapshot().phase != DiscoveryPhase::Searching
    });
    let scan = h.device_discovery_snapshot();
    assert_eq!(scan.phase, DiscoveryPhase::Complete);
    assert_eq!(scan.candidates.len(), 1);
    let c = &scan.candidates[0];
    assert_eq!(c.device_id, "CERTIFICATE-STALL-FIXTURE");
    assert_eq!(c.serial, "SYNTHETIC-CERTIFICATE-STALL-0001");
    assert_eq!(c.trust, DeviceTrust::Unverified);
    json!({"candidate_id":c.id,"expected_discovery_generation":scan.generation,"expected_connection_epoch":epoch})
}
fn trust(select: &Value, review: &Value) -> Value {
    json!({"review_id":review["review_id"],"expected_discovery_generation":select["expected_discovery_generation"],"expected_connection_epoch":select["expected_connection_epoch"]})
}
fn finalized_capture(path: &Path) -> Vec<Value> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let bytes = fs::read(path.join("wire.jsonl")).unwrap();
    assert!(bytes.ends_with(b"\n"));
    let summary: Value =
        serde_json::from_slice(&fs::read(path.join("wire-summary.json")).unwrap()).unwrap();
    for key in ["recording_enabled", "finalized"] {
        assert_eq!(summary[key], true, "{key}");
    }
    assert_eq!(summary["capture_failed"], false);
    for key in [
        "dropped_frames",
        "write_errors",
        "flush_errors",
        "serialization_errors",
        "cap_dropped_frames",
        "summary_write_errors",
        "trace_io_errors",
        "post_finish_frames",
    ] {
        assert_eq!(summary[key], 0, "{key}");
    }
    let rows: Vec<Value> = bytes
        .split(|x| *x == b'\n')
        .filter(|x| !x.is_empty())
        .map(|x| serde_json::from_slice(x).unwrap())
        .collect();
    for (i, row) in rows.iter().enumerate() {
        assert_eq!(row["seq"], i + 1);
        assert_eq!(row["payload_type"], "binary");
        let raw = STANDARD
            .decode(row["payload_base64"].as_str().unwrap())
            .unwrap();
        assert_eq!(row["size"], raw.len());
        assert_eq!(row["sha256"], hash(&raw));
    }
    assert_eq!(summary["recorded_bytes"], bytes.len());
    assert!(summary["budget_bytes"].as_u64().unwrap() >= bytes.len() as u64);
    for k in [
        "attempted_frames",
        "recorded_frames",
        "last_recorded_sequence",
    ] {
        assert_eq!(summary[k], rows.len(), "{k}");
    }
    rows
}
// A recording reader lets rustls' independent TLS acceptor establish that the
// complete actual ClientHello arrived, across arbitrary read boundaries. It
// never constructs a server connection or writes any response/certificate.
struct RecordingRead<'a> {
    tcp: &'a mut std::net::TcpStream,
    bytes: &'a mut Vec<u8>,
}
impl Read for RecordingRead<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.tcp.read(buf)?;
        if self.bytes.len() + n > 65536 {
            return Err(io::Error::other("ClientHello fixture byte budget"));
        }
        self.bytes.extend_from_slice(&buf[..n]);
        Ok(n)
    }
}
struct Stall {
    stop: Arc<AtomicBool>,
    task: Option<JoinHandle<Result<Value, String>>>,
    hello: mpsc::Receiver<Value>,
}
impl Stall {
    fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:28900").unwrap();
        listener.set_nonblocking(true).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        let (tx, hello) = mpsc::sync_channel(1);
        let task = thread::Builder::new().name("certificate-stall".into()).spawn(move || {
            let end = Instant::now() + Duration::from_secs(10);
            let (mut tcp, peer) = loop {
                if stopping.load(Ordering::Acquire) {return Err("stopped before accept".into());}
                if Instant::now() >= end {return Err("stall accept watchdog".into());}
                match listener.accept() {
                    Ok(x) => break x,
                    Err(e) if e.kind()==io::ErrorKind::WouldBlock => thread::sleep(Duration::from_millis(2)),
                    Err(e) => return Err(e.to_string()),
                }
            };
            tcp.set_read_timeout(Some(Duration::from_millis(60))).map_err(|e|e.to_string())?;
            let mut acceptor = rustls::server::Acceptor::default();
            let mut bytes = Vec::new();
            let received = loop {
                if stopping.load(Ordering::Acquire) {return Err("stopped before complete ClientHello".into());}
                if Instant::now() >= end {return Err("ClientHello watchdog".into());}
                match acceptor.read_tls(&mut RecordingRead {tcp:&mut tcp,bytes:&mut bytes}) {
                    Ok(0) => return Err("EOF before complete ClientHello".into()),
                    Ok(_) => {},
                    Err(e) if matches!(e.kind(),io::ErrorKind::WouldBlock|io::ErrorKind::TimedOut) => continue,
                    Err(e) => return Err(e.to_string()),
                }
                match acceptor.accept() {
                    Ok(Some(accepted)) => break json!({"complete_client_hello":true,"signature_schemes":accepted.client_hello().signature_schemes().len(),"cipher_suites":accepted.client_hello().cipher_suites().len()}),
                    Ok(None) => {},
                    Err((e,_)) => return Err(e.to_string()),
                }
            };
            use base64::{Engine, engine::general_purpose::STANDARD};
            let receipt=json!({"peer":peer.to_string(),"hello":received,"client_bytes":bytes.len(),"client_sha256":hash(&bytes),"client_base64":STANDARD.encode(&bytes),"server_bytes_sent":0});
            tx.send(receipt.clone()).map_err(|e|e.to_string())?;
            while !stopping.load(Ordering::Acquire) {
                if Instant::now() >= end {return Err("stall held-open watchdog".into());}
                thread::sleep(Duration::from_millis(2));
            }
            tcp.shutdown(std::net::Shutdown::Both).map_err(|e|e.to_string())?;
            Ok(receipt)
        }).unwrap();
        Self {
            stop,
            task: Some(task),
            hello,
        }
    }
    fn finish(&mut self) -> thread::Result<Result<Value, String>> {
        self.stop.store(true, Ordering::Release);
        self.task.take().unwrap().join()
    }
}
impl Drop for Stall {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(task) = self.task.take() {
            let _ = task.join();
        }
    }
}
struct Selecting {
    stop: Arc<AtomicBool>,
    task: Option<JoinHandle<lasercraft::session::LiveReply>>,
}
impl Drop for Selecting {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(task) = self.task.take() {
            let _ = task.join();
        }
    }
}
#[test]
fn observed_client_hello_stalls_then_same_candidate_review_and_trust_recovers() {
    let mut fixture = Fixture::new();
    let mut stall = Stall::new();
    let foreground = owner();
    let s = foreground.client();
    s.add_rectangle(10., 20., 30., 40.).unwrap();
    s.add_rectangle(70., 80., 5., 6.).unwrap();
    let redo_document = s.document();
    assert!(s.action("undo", json!({}), false).ok);
    let before = snapshot(&s);
    let select = search(&s);
    let admitted = snapshot(&s);
    let client = s.clone();
    let args = select.clone();
    let (done, finished) = mpsc::sync_channel(1);
    let started = Instant::now();
    let mut caller = Selecting {
        stop: stall.stop.clone(),
        task: Some(
            thread::Builder::new()
                .name("public-select-certificate".into())
                .spawn(move || {
                    let reply = client.action("select_discovered_device", args, false);
                    let _ = done.send(reply.clone());
                    reply
                })
                .unwrap(),
        ),
    };
    let hello = stall.hello.recv_timeout(Duration::from_secs(5));
    let result = finished.recv_timeout(Duration::from_secs(8));
    let elapsed = started.elapsed();
    // Endpoint was held open until the public call replied; there is no fixture
    // EOF, release, certificate or shutdown signal that could cause refusal.
    let remained_held = !stall.stop.load(Ordering::Acquire);
    let after = snapshot(&s);
    let endpoint = stall.finish();
    let joined = caller.task.take().unwrap().join();
    // Always join the real caller and stall endpoint before asserting results.
    let hello = hello.unwrap();
    let endpoint = endpoint.unwrap().unwrap();
    let joined = joined.unwrap();
    let result = result.unwrap();
    fs::write(fixture.out.join("stall-result.json"),serde_json::to_vec_pretty(&json!({"select":select,"hello":hello,"endpoint":endpoint,"reply":result,"before":admitted,"after":after,"endpoint_remained_held_until_reply":remained_held,"elapsed_us_observed":elapsed.as_micros()})).unwrap()).unwrap();
    assert_eq!(json!(result), json!(joined));
    assert!(!result.ok);
    assert_eq!(
        result.code.as_deref(),
        Some("certificate_observation_failed")
    );
    assert_eq!(after, admitted);
    assert!(remained_held);
    assert_eq!(hello, endpoint);
    assert_eq!(hello["hello"]["complete_client_hello"], true);
    assert!(hello["client_bytes"].as_u64().unwrap() > 0);
    assert_eq!(hello["server_bytes_sent"], 0);
    assert!(fixture.simulator.is_none());
    assert!(!s.device_connection_snapshot().configured);
    assert!(!s.simulator_authorized());
    // Same candidate ID, generation and connection epoch, without rediscovery.
    fixture.start_simulator();
    let selected = s.action("select_discovered_device", select.clone(), false);
    assert!(selected.ok, "{selected:?}");
    let review = selected.result.as_ref().unwrap()["connection_review"].clone();
    assert_eq!(
        review["certificate_sha256"],
        hash(include_bytes!("../../simulator/certs/localhost-cert.der"))
    );
    assert_eq!(
        review["discovery_generation"],
        select["expected_discovery_generation"]
    );
    assert_eq!(
        review["connection_epoch"],
        select["expected_connection_epoch"]
    );
    assert!(fixture.wire().is_empty());
    let connected = s.action("trust_discovered_device", trust(&select, &review), false);
    assert!(connected.ok, "{connected:?}");
    wait("same candidate Connected", || {
        s.device_connection_snapshot().state == ConnectionState::Connected
    });
    assert!(s.action("refresh_device_identity", json!({}), false).ok);
    wait("actual retained identity", || {
        s.device_identity_snapshot().state == IdentityState::Succeeded
    });
    assert_eq!(json!(s.document()), before["document"]);
    assert_eq!(json!(s.metadata()), before["metadata"]);
    assert_eq!(s.device_discovery_snapshot().candidates.len(), 1);
    assert_eq!(fixture.packets().len(), 1);
    assert!(s.action("redo", json!({}), false).ok);
    assert_eq!(s.document(), redo_document);
    assert!(s.action("undo", json!({}), false).ok);
    assert_eq!(json!(s.document()), before["document"]);
    foreground
        .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
        .unwrap();
    let (advertiser, simulator) = fixture.finish();
    let advertiser = advertiser.unwrap();
    let simulator = simulator.unwrap();
    advertiser.unwrap();
    simulator.unwrap();
    let capture = finalized_capture(&fixture.out.join("simulator"));
    use base64::{Engine, engine::general_purpose::STANDARD};
    let messages: Vec<_> = capture
        .iter()
        .map(|row| {
            let raw = STANDARD
                .decode(row["payload_base64"].as_str().unwrap())
                .unwrap();
            let body = if raw.starts_with(&[0xba, 0xbe]) {
                &raw[10..]
            } else {
                &raw
            };
            (row, serde_json::from_slice::<Value>(body).unwrap())
        })
        .collect();
    let requests: Vec<_> = messages
        .iter()
        .filter(|(row, _)| row["direction"] == "client → simulator")
        .collect();
    assert_eq!(requests.len(), 3);
    for ((request, message), route) in requests.iter().zip([
        "/v1/user/parity",
        "/v1/device/machineInfo",
        "/v1/device/machineInfo",
    ]) {
        assert_eq!(message["url"], route);
        assert_eq!(message["method"], "GET");
        assert_eq!(request["connection"], requests[0].0["connection"]);
        let replies: Vec<_> = messages
            .iter()
            .filter(|(row, m)| {
                row["direction"] == "simulator → client"
                    && row["connection"] == request["connection"]
                    && m["type"] == "response"
                    && m["transactionId"] == message["transactionId"]
            })
            .collect();
        assert_eq!(replies.len(), 1);
        assert_eq!(replies[0].1["code"], 0);
        assert!(replies[0].0["seq"].as_u64().unwrap() > request["seq"].as_u64().unwrap());
    }
    fs::write(fixture.out.join("result.json"),serde_json::to_vec_pretty(&json!({"source_sha256":hash(include_bytes!("discovery_certificate_timeout.rs")),"elapsed_us_observed":elapsed.as_micros(),"same_candidate_select":select,"review":review,"trusted":connected,"udp_receipts":fixture.packets(),"final_frames":capture.len(),"limits":"Real complete ClientHello with zero server writes held until refusal; observed elapsed only, no isolated3sIO versus5s overall/exactdeadline/TLS-body/expiry proof. No hidden review-cache inspection, physical qualification, native adapter or full connection family claim."})).unwrap()).unwrap();
}
