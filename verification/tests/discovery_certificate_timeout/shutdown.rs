//! Shutdown while certificate observation is in real TLS I/O: the later
//! review and trust stages are closed. Uses 127.0.0.2, so it never shares the
//! parent tests' fixed loopback ports.
use super::{hash, owner};
use lasercraft::{device_discovery::DiscoveryPhase, session::SessionHandle};
use serde_json::{Value, json};
use std::{
    fs,
    net::UdpSocket,
    path::PathBuf,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};
fn root() -> PathBuf {
    let p = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/reliability"))
        .join("discovery-owner-boundaries")
        .join(format!("{:032x}", rand::random::<u128>()));
    fs::create_dir_all(&p).unwrap();
    p
}
fn terminal(s: &SessionHandle) {
    super::wait("discovery completion", || {
        s.device_discovery_snapshot().phase != DiscoveryPhase::Searching
    });
}
fn scan(s: &SessionHandle, epoch: u64) -> lasercraft::session::LiveReply {
    s.action(
        "discover_devices",
        json!({"expected_connection_epoch":epoch,"address":"127.0.0.1"}),
        false,
    )
}
// Independent V2 advertiser plus a real rustls server held before sending its
// certificate flight. All fixture threads have retained handles and explicit stop.
struct CertificatePeer {
    stop: Arc<std::sync::atomic::AtomicBool>,
    entered: std::sync::mpsc::Receiver<usize>,
    release: Option<std::sync::mpsc::SyncSender<()>>,
    udp: Option<thread::JoinHandle<()>>,
    tls: Option<thread::JoinHandle<std::io::Result<usize>>>,
}
impl CertificatePeer {
    fn start() -> Self {
        use aes::Aes256;
        use cbc::cipher::{BlockDecryptMut, BlockEncryptMut, KeyIvInit, block_padding::Pkcs7};
        use std::sync::{
            atomic::{AtomicBool, Ordering},
            mpsc,
        };
        fn key(s: &[u8]) -> [u8; 32] {
            let mut out = [0; 32];
            out[..s.len()].copy_from_slice(s);
            out
        }
        let udp = UdpSocket::bind("127.0.0.2:25353").unwrap();
        udp.set_read_timeout(Some(Duration::from_millis(80)))
            .unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.2:28900").unwrap();
        listener.set_nonblocking(true).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        let udp = thread::spawn(move || {
            let mut bytes = [0; 4096];
            while !stopping.load(Ordering::Acquire) {
                let Ok((n, peer)) = udp.recv_from(&mut bytes) else {
                    continue;
                };
                if n < 32 || !n.is_multiple_of(16) {
                    continue;
                }
                let Ok(raw) = cbc::Decryptor::<Aes256>::new(
                    &key(b"makeblockmakeblockmakeblock-2025").into(),
                    bytes[..16].into(),
                )
                .decrypt_padded_vec_mut::<Pkcs7>(&bytes[16..n]) else {
                    continue;
                };
                let Ok(v) = serde_json::from_slice::<Value>(&raw) else {
                    continue;
                };
                let reply = json!({"type":"deviceFind","method":"response","data":{"requestId":v["data"]["requestId"],"deviceIp":"127.0.0.2","ip":"127.0.0.2","deviceCode":"ZH009","deviceId":"certificate-boundary","deviceSn":"SYNTHETIC-CERTIFICATE-1","deviceName":"Boundary M1 Ultra","firmwareVersion":"unverified-boundary-1"}});
                let iv = [7u8; 16];
                let mut frame = iv.to_vec();
                frame.extend(
                    cbc::Encryptor::<Aes256>::new(
                        &key(b"makeblocsdbfjssjkkejqbcsdjfbqlla").into(),
                        &iv.into(),
                    )
                    .encrypt_padded_vec_mut::<Pkcs7>(&serde_json::to_vec(&reply).unwrap()),
                );
                let _ = udp.send_to(&frame, peer);
            }
        });
        let (entered, observed) = mpsc::sync_channel(1);
        let (release, resume) = mpsc::sync_channel(1);
        let stopping = stop.clone();
        let tls = thread::spawn(move || {
            use rustls::{
                ServerConfig, ServerConnection,
                pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer},
            };
            let end = Instant::now() + Duration::from_secs(15);
            let mut tcp = loop {
                if stopping.load(Ordering::Acquire) {
                    return Ok(0);
                }
                match listener.accept() {
                    Ok((tcp, _)) => {
                        break {
                            tcp.set_nonblocking(false).unwrap();
                            tcp
                        };
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        if Instant::now() >= end {
                            return Err(std::io::Error::new(
                                std::io::ErrorKind::TimedOut,
                                "fixture accept",
                            ));
                        }
                        thread::sleep(Duration::from_millis(2));
                    }
                    Err(e) => return Err(e),
                }
            };
            tcp.set_read_timeout(Some(Duration::from_secs(2)))?;
            tcp.set_write_timeout(Some(Duration::from_secs(2)))?;
            let config = ServerConfig::builder_with_provider(Arc::new(
                rustls::crypto::ring::default_provider(),
            ))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![CertificateDer::from(
                    include_bytes!("../../../simulator/certs/localhost-cert.der").to_vec(),
                )],
                PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(
                    include_bytes!("../../../simulator/certs/localhost-key.der").to_vec(),
                )),
            )
            .unwrap();
            let mut conn = ServerConnection::new(Arc::new(config)).unwrap();
            let mut received = 0;
            while !conn.wants_write() {
                let n = conn.read_tls(&mut tcp)?;
                if n == 0 {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::UnexpectedEof,
                        "TLS hello",
                    ));
                }
                received += n;
                conn.process_new_packets().map_err(std::io::Error::other)?;
            }
            entered.send(received).unwrap();
            let _ = resume.recv_timeout(Duration::from_secs(5));
            let mut sent = 0;
            while conn.wants_write() {
                sent += conn.write_tls(&mut tcp)?;
            }
            let _ = tcp.shutdown(std::net::Shutdown::Both);
            Ok(sent)
        });
        Self {
            stop,
            entered: observed,
            release: Some(release),
            udp: Some(udp),
            tls: Some(tls),
        }
    }
    fn release(&mut self) {
        if let Some(tx) = self.release.take() {
            let _ = tx.try_send(());
        }
    }
    fn finish(&mut self) -> (thread::Result<()>, thread::Result<std::io::Result<usize>>) {
        self.release();
        self.stop.store(true, std::sync::atomic::Ordering::Release);
        let tls = self.tls.take().unwrap().join();
        let udp = self.udp.take().unwrap().join();
        (udp, tls)
    }
}
impl Drop for CertificatePeer {
    fn drop(&mut self) {
        self.release();
        self.stop.store(true, std::sync::atomic::Ordering::Release);
        if let Some(t) = self.tls.take() {
            let _ = t.join();
        }
        if let Some(t) = self.udp.take() {
            let _ = t.join();
        }
    }
}
#[test]
fn shutdown_during_real_certificate_io_closes_later_review_and_trust_stages() {
    let output = root();
    eprintln!("Discovery certificate evidence: {}", output.display());
    let mut peer = CertificatePeer::start();
    let foreground = owner();
    let s = foreground.client();
    let epoch = s.device_connection_snapshot().epoch;
    let start = s.action(
        "discover_devices",
        json!({"expected_connection_epoch":epoch,"address":"127.0.0.2"}),
        false,
    );
    assert!(start.ok, "{start:?}");
    terminal(&s);
    let cached = s.device_discovery_snapshot();
    assert_eq!(cached.candidates.len(), 1);
    assert_eq!(
        cached.candidates[0].trust,
        lasercraft::device_discovery::DeviceTrust::Unverified
    );
    let args = json!({"candidate_id":cached.candidates[0].id,"expected_discovery_generation":cached.generation,"expected_connection_epoch":epoch});
    let client = s.clone();
    let original = args.clone();
    let caller = thread::spawn(move || client.action("select_discovered_device", original, false));
    let hello = peer.entered.recv_timeout(Duration::from_secs(5));
    // The owner shuts down on this thread; a watcher observes the closed
    // admission, then always releases the peer so shutdown can join.
    let watching = s.clone();
    let release = peer.release.take();
    let watcher = thread::spawn(move || {
        let end = Instant::now() + Duration::from_secs(2);
        let closed = loop {
            let r = scan(&watching, epoch);
            if r.code.as_deref() == Some("session_work_closed") || Instant::now() >= end {
                break r;
            }
            thread::yield_now();
        };
        if let Some(release) = release {
            let _ = release.try_send(());
        }
        closed
    });
    let shutdown = foreground.shutdown(lasercraft::session::SHUTDOWN_LIMIT);
    // Join both real callers and both owned fixture threads before asserting
    // observations; no cleanup can hide a detached scan.
    let closed = watcher.join().unwrap();
    let result = caller.join();
    let (udp, tls) = peer.finish();
    let reply = result.unwrap();
    let received = hello.unwrap();
    let sent = tls.unwrap().unwrap();
    udp.unwrap();
    fs::write(output.join("certificate-result.json"),serde_json::to_vec_pretty(&json!({"source_sha256":hash(include_bytes!("shutdown.rs")),"candidate":cached,"select_arguments":args,"client_hello_bytes":received,"certificate_flight_bytes":sent,"closed_admission_observation":closed,"select_completion":reply,"shutdown_result":format!("{shutdown:?}"),"connection_after":s.device_connection_snapshot(),"limits":"Accepted certificate IO finished after close signal; next review/config/connect stages refused. No rollback, no physicalTLS endpoint, no9s-timeout injection or fullenrollment claim."})).unwrap()).unwrap();
    assert!(received > 0 && sent > 0);
    assert_eq!(closed.code.as_deref(), Some("session_work_closed"));
    assert_eq!(shutdown, Ok(()));
    assert!(!reply.ok);
    assert_eq!(reply.code.as_deref(), Some("session_work_closed"));
    assert!(!s.device_connection_snapshot().configured);
    assert_eq!(s.device_discovery_snapshot(), cached);
    let status = s.action("device_discovery", json!({}), false);
    assert!(status.ok);
    assert_eq!(status.result.unwrap(), json!(cached));
    for (action, args) in [
        ("select_discovered_device", args),
        (
            "trust_discovered_device",
            json!({"review_id":"0".repeat(32),"expected_discovery_generation":cached.generation,"expected_connection_epoch":epoch}),
        ),
    ] {
        let r = s.action(action, args, false);
        assert_eq!(r.code.as_deref(), Some("session_work_closed"), "{r:?}");
    }
    foreground
        .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
        .unwrap();
}
