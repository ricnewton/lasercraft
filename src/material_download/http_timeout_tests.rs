//! Real local HTTPS boundary; no remote service, shortened deadline or mock HTTP.
use super::*;
use rustls::{
    ServerConfig, ServerConnection, StreamOwned,
    pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer},
};
use std::{
    io::{Read, Write},
    net::{Shutdown, TcpListener, TcpStream},
    sync::{Arc, Mutex},
    thread::{self, JoinHandle},
};

const ROOT_CERT: &[u8] = include_bytes!("../../simulator/certs/localhost-cert.der");
const CERT: &[u8] = include_bytes!("../../tests/fixtures/material-http-leaf.der");
const KEY: &[u8] = include_bytes!("../../tests/fixtures/material-http-key.der");
const HEALTHY: &[u8] = b"{\"ok\":true}";

#[derive(Clone, Copy, Debug)]
enum Reply {
    HoldHeaders,
    HoldBody,
    Healthy,
}
struct Peer {
    url: String,
    stop: Arc<AtomicBool>,
    socket: Arc<Mutex<Option<TcpStream>>>,
    release: Option<mpsc::Sender<()>>,
    task: Option<JoinHandle<Result<Vec<u8>, String>>>,
}
impl Peer {
    fn new(reply: Reply) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let config = Arc::new(
            ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
                .with_protocol_versions(&[&rustls::version::TLS12])
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(
                    vec![CertificateDer::from(CERT.to_vec())],
                    PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(KEY.to_vec())),
                )
                .unwrap(),
        );
        let stop = Arc::new(AtomicBool::new(false));
        let socket = Arc::new(Mutex::new(None));
        let (release, released) = mpsc::channel();
        let owned_stop = stop.clone();
        let owned_socket = socket.clone();
        let task = thread::spawn(move || -> Result<Vec<u8>, String> {
            let end = Instant::now() + Duration::from_secs(25);
            let tcp = loop {
                if owned_stop.load(Ordering::SeqCst) || Instant::now() >= end {
                    return Err("fixture accept cancelled/watchdog".into());
                }
                match listener.accept() {
                    Ok((tcp, _)) => break tcp,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::park_timeout(Duration::from_millis(2))
                    }
                    Err(e) => return Err(e.to_string()),
                }
            };
            tcp.set_nonblocking(false).map_err(|e| e.to_string())?;
            tcp.set_read_timeout(Some(Duration::from_secs(5)))
                .map_err(|e| e.to_string())?;
            tcp.set_write_timeout(Some(Duration::from_secs(5)))
                .map_err(|e| e.to_string())?;
            *owned_socket.lock().unwrap() = Some(tcp.try_clone().map_err(|e| e.to_string())?);
            let mut stream = StreamOwned::new(
                ServerConnection::new(config).map_err(|e| e.to_string())?,
                tcp,
            );
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                if request.len() >= 8192 {
                    return Err("fixture request headers too large".into());
                }
                let mut byte = [0];
                stream.read_exact(&mut byte).map_err(|e| e.to_string())?;
                request.push(byte[0]);
            }
            let headers = std::str::from_utf8(&request).map_err(|e| e.to_string())?;
            let length = headers
                .lines()
                .find_map(|line| {
                    line.to_ascii_lowercase()
                        .strip_prefix("content-length:")
                        .map(str::trim)
                        .map(str::to_owned)
                })
                .map(|v| v.parse::<usize>())
                .transpose()
                .map_err(|e| e.to_string())?
                .unwrap_or(0);
            if length > 1024 {
                return Err("fixture request body too large".into());
            }
            let mut body = vec![0; length];
            stream.read_exact(&mut body).map_err(|e| e.to_string())?;
            request.extend(body);
            if !matches!(reply, Reply::HoldHeaders) {
                write!(stream,"HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n",HEALTHY.len()).map_err(|e|e.to_string())?;
                stream
                    .write_all(if matches!(reply, Reply::HoldBody) {
                        &HEALTHY[..6]
                    } else {
                        HEALTHY
                    })
                    .map_err(|e| e.to_string())?;
                stream.flush().map_err(|e| e.to_string())?;
            }
            if !matches!(reply, Reply::Healthy) {
                // Only the test caller releases this after online_request returns.
                // Watchdog expiry is a fixture failure, never expected HTTP timeout.
                released
                    .recv_timeout(Duration::from_secs(25))
                    .map_err(|e| format!("fixture release watchdog: {e}"))?;
            }
            Ok(request)
        });
        Self {
            url: format!("https://localhost:{port}/material"),
            stop,
            socket,
            release: Some(release),
            task: Some(task),
        }
    }
    fn finish(mut self) -> Result<Vec<u8>, String> {
        if let Some(release) = self.release.take() {
            let _ = release.send(());
        }
        self.task
            .take()
            .unwrap()
            .join()
            .map_err(|_| "fixture worker panic".to_string())?
    }
}
impl Drop for Peer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(release) = self.release.take() {
            let _ = release.send(());
        }
        if let Some(socket) = self.socket.lock().unwrap().as_ref() {
            let _ = socket.shutdown(Shutdown::Both);
        }
        if let Some(task) = self.task.take() {
            let _ = task.join();
        }
    }
}

#[test]
#[ignore = "real default HTTPS deadline: two 15-second stalled responses; run explicitly in isolated local-network wrapper"]
fn default_https_deadline_covers_headers_and_body_then_same_agent_recovers() {
    let production = online_agent();
    assert!(production.config().https_only());
    assert!(production.config().proxy().is_none());
    assert_eq!(production.config().max_redirects(), 0);
    assert_eq!(
        production.config().timeouts().global,
        Some(Duration::from_secs(15))
    );
    let agent: ureq::Agent = online_agent_builder()
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .root_certs(ureq::tls::RootCerts::new_with_certs(&[
                    ureq::tls::Certificate::from_der(ROOT_CERT),
                ]))
                .build(),
        )
        .build()
        .into();
    assert_eq!(
        agent.config().timeouts().global,
        production.config().timeouts().global
    );
    assert_eq!(
        agent.config().timeouts().recv_response,
        production.config().timeouts().recv_response
    );
    assert_eq!(
        agent.config().timeouts().recv_body,
        production.config().timeouts().recv_body
    );
    assert_eq!(
        agent.config().https_only(),
        production.config().https_only()
    );
    assert!(agent.config().proxy().is_none());
    assert_eq!(
        agent.config().max_redirects(),
        production.config().max_redirects()
    );
    for phase in [Reply::HoldHeaders, Reply::HoldBody] {
        let peer = Peer::new(phase);
        let body = matches!(phase, Reply::HoldBody).then(|| json!({"q":"synthetic"}));
        let at = Instant::now();
        let result = online_request(&agent, &peer.url, body.as_ref());
        let elapsed = at.elapsed();
        let request = peer.finish(); // release/join before any result assertion
        let request =
            request.unwrap_or_else(|error| panic!("fixture: {error}; client: {result:?}"));
        let error = result.unwrap_err();
        assert!(
            error.contains("timeout: global"),
            "{phase:?}: {error}; elapsed={elapsed:?}"
        );
        assert!(
            error.starts_with(if matches!(phase, Reply::HoldHeaders) {
                "Material request failed:"
            } else {
                "Material response failed:"
            }),
            "{error}"
        );
        assert!(
            elapsed >= Duration::from_secs(14),
            "premature nondefault timeout: {elapsed:?}"
        );
        assert!(request.starts_with(if body.is_some() {
            b"POST /material HTTP/1.1\r\n"
        } else {
            b"GET /material HTTP/1.1\r\n"
        }));
        if body.is_some() {
            assert!(request.ends_with(b"{\"q\":\"synthetic\"}"));
        }
        let next = Peer::new(Reply::Healthy);
        let healthy = online_request(&agent, &next.url, None);
        let next_request = next.finish();
        assert!(
            next_request
                .unwrap()
                .starts_with(b"GET /material HTTP/1.1\r\n")
        );
        assert_eq!(healthy.unwrap(), HEALTHY);
        eprintln!(
            "default-material-https phase={phase:?} deadline=15s elapsed_ms={} real_global_timeout=true healthy_same_agent=true joined=true",
            elapsed.as_millis()
        );
    }
}
