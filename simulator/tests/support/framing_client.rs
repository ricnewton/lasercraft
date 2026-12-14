//! Shared black-box client for the standalone simulator runtime, run
//! in-process over in-memory streams: TLS, WebSocket and the operator line
//! protocol are real, but no port is bound. Wire and expectations here are
//! independent of the simulator's protocol/model code.

use futures_util::{SinkExt, StreamExt};
use lasercraft_simulator::{cli::Config, runtime::InProcessRuntime};
use md5::Digest;
use rustls::{
    ClientConfig, DigitallySignedStruct, Error, SignatureScheme,
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::{CryptoProvider, verify_tls12_signature, verify_tls13_signature},
    pki_types::{CertificateDer, ServerName, UnixTime},
};
use serde_json::{Value, json};
use sha2::Sha256;
use std::{
    io::{Cursor, Write},
    net::Ipv4Addr,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream},
    time::{sleep, timeout},
};
use tokio_rustls::TlsConnector;
use tokio_tungstenite::{
    WebSocketStream, client_async,
    tungstenite::{Message, client::IntoClientRequest},
};
use zip::{ZipWriter, write::SimpleFileOptions};

static RUN: AtomicU64 = AtomicU64::new(0);
pub(crate) const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/..");
pub(crate) const CONFIG: &str = r#"{"gcodeType":"frame","fileType":"txt","zip":false}"#;
pub(crate) type Socket = WebSocketStream<tokio_rustls::client::TlsStream<DuplexStream>>;

#[derive(Debug)]
pub(crate) enum RoleError {
    Http(u16),
    Other(String),
}

#[derive(Debug)]
pub(crate) struct PinnedCertificate {
    pub(crate) der: Vec<u8>,
    pub(crate) provider: Arc<CryptoProvider>,
}

impl ServerCertVerifier for PinnedCertificate {
    fn verify_server_cert(
        &self,
        cert: &CertificateDer<'_>,
        chain: &[CertificateDer<'_>],
        name: &ServerName<'_>,
        _ocsp: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        if cert.as_ref() == self.der
            && chain.is_empty()
            && name == &ServerName::try_from("localhost").unwrap()
        {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(Error::General("unexpected simulator certificate".into()))
        }
    }
    fn verify_tls12_signature(
        &self,
        msg: &[u8],
        cert: &CertificateDer<'_>,
        sig: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        verify_tls12_signature(
            msg,
            cert,
            sig,
            &self.provider.signature_verification_algorithms,
        )
    }
    fn verify_tls13_signature(
        &self,
        msg: &[u8],
        cert: &CertificateDer<'_>,
        sig: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        verify_tls13_signature(
            msg,
            cert,
            sig,
            &self.provider.signature_verification_algorithms,
        )
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

fn crc(bytes: &[u8]) -> u16 {
    let mut value = 0_u16;
    for byte in bytes {
        value ^= u16::from(*byte);
        for _ in 0..8 {
            value = (value >> 1) ^ if value & 1 != 0 { 0xa001 } else { 0 };
        }
    }
    value
}

pub(crate) fn wire(kind: u8, body: &[u8]) -> Vec<u8> {
    assert!(body.len() < 1 << 24);
    let mut out = vec![
        0xba,
        0xbe,
        (body.len() >> 16) as u8,
        (body.len() >> 8) as u8,
        body.len() as u8,
        kind,
    ];
    out.extend_from_slice(&(if kind == 161 { 0 } else { crc(body) }).to_be_bytes());
    out.extend_from_slice(&crc(&out).to_be_bytes());
    out.extend_from_slice(body);
    out
}

pub(crate) fn unpack(frame: &[u8]) -> (u8, &[u8]) {
    assert!(frame.len() >= 10 && frame[..2] == [0xba, 0xbe]);
    assert_eq!(
        usize::from(frame[2]) << 16 | usize::from(frame[3]) << 8 | usize::from(frame[4]),
        frame.len() - 10
    );
    assert_eq!(crc(&frame[..8]), u16::from_be_bytes([frame[8], frame[9]]));
    let kind = frame[5];
    assert_eq!(
        u16::from_be_bytes([frame[6], frame[7]]),
        if kind == 161 { 0 } else { crc(&frame[10..]) }
    );
    (kind, &frame[10..])
}

pub(crate) struct Simulator {
    pub(crate) runtime: InProcessRuntime,
    pub(crate) out: PathBuf,
    pub(crate) client: String,
    pub(crate) ws: Option<Socket>,
    pub(crate) file_ws: Option<Socket>,
    pub(crate) next_id: u64,
}

impl Simulator {
    pub(crate) async fn spawn() -> Self {
        Self::spawn_with_studio_events(false).await
    }

    pub(crate) async fn spawn_with_studio_events(studio_events: bool) -> Self {
        Self::spawn_options(studio_events, false, false).await
    }

    pub(crate) async fn spawn_realtime_recorded() -> Self {
        Self::spawn_options(true, true, true).await
    }

    async fn spawn_options(studio_events: bool, realtime: bool, record_wire: bool) -> Self {
        let out = Path::new(ROOT)
            .join("target/simulator-framing-tests")
            .join(format!(
                "{}-{}-{}",
                std::process::id(),
                RUN.fetch_add(1, Ordering::SeqCst),
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
        std::fs::create_dir_all(out.parent().unwrap()).unwrap();
        let runtime = InProcessRuntime::start(Config {
            output: out.clone(),
            lifetime: Some(90),
            port: 0,
            bind: Ipv4Addr::LOCALHOST,
            advertise: Ipv4Addr::LOCALHOST,
            automatic_network: false,
            discovery: false,
            multicast: false,
            studio_events,
            record_wire,
            gui: false,
            manual_clock: !realtime,
        })
        .unwrap();
        let ready: Value =
            serde_json::from_slice(&std::fs::read(out.join("ready.json")).unwrap()).unwrap();
        let profile: Value =
            serde_json::from_slice(&std::fs::read(out.join("guest.json")).unwrap()).unwrap();
        assert_eq!(profile["ip"], "127.0.0.1");
        assert_eq!(profile["port"], ready["port"]);
        let cert =
            std::fs::read(Path::new(ROOT).join("simulator/certs/localhost-cert.der")).unwrap();
        assert_eq!(
            profile["leaf_sha256"],
            format!("{:x}", Sha256::digest(cert))
        );
        Self {
            runtime,
            out,
            client: format!("framing-{}", RUN.fetch_add(1, Ordering::SeqCst)),
            ws: None,
            file_ws: None,
            next_id: 1,
        }
    }

    pub(crate) async fn role(&self, role: &str) -> Socket {
        self.try_role(role).await.expect("simulator role upgrade")
    }

    pub(crate) async fn try_role(&self, role: &str) -> Result<Socket, String> {
        self.try_role_typed(role)
            .await
            .map_err(|error| match error {
                RoleError::Http(status) => format!("HTTP handshake rejection: {status}"),
                RoleError::Other(message) => message,
            })
    }

    pub(crate) async fn try_role_typed(&self, role: &str) -> Result<Socket, RoleError> {
        let cert =
            std::fs::read(Path::new(ROOT).join("simulator/certs/localhost-cert.der")).unwrap();
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let verifier = Arc::new(PinnedCertificate {
            der: cert,
            provider: provider.clone(),
        });
        let config = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .dangerous()
            .with_custom_certificate_verifier(verifier)
            .with_no_client_auth();
        let tls = TlsConnector::from(Arc::new(config));
        let stream = self.runtime.connect_device();
        let tls = timeout(
            Duration::from_secs(5),
            tls.connect(ServerName::try_from("localhost").unwrap(), stream),
        )
        .await
        .map_err(|error| RoleError::Other(error.to_string()))?
        .map_err(|error| RoleError::Other(error.to_string()))?;
        let uri = format!(
            "wss://localhost:28900/websocket?function={role}&id={}",
            self.client
        );
        let mut request = uri.into_client_request().unwrap();
        request
            .headers_mut()
            .insert("Origin", "atomm://renderer".parse().unwrap());
        timeout(Duration::from_secs(5), client_async(request, tls))
            .await
            .map_err(|error| RoleError::Other(error.to_string()))?
            .map_err(|error| match error {
                tokio_tungstenite::tungstenite::Error::Http(response) => {
                    RoleError::Http(response.status().as_u16())
                }
                other => RoleError::Other(other.to_string()),
            })
            .map(|pair| pair.0)
    }

    pub(crate) async fn admitted(&mut self) {
        self.ws = Some(self.role("instruction").await);
        self.admitted_on_current().await;
    }

    /// Admit the instruction socket already in `ws`.
    pub(crate) async fn admitted_on_current(&mut self) {
        let reply = self
            .instruction(
                "GET",
                "/v1/user/parity",
                json!({}),
                json!({
            "userID":"mk-guest","userKey":"bWFrZWJsb2NrLXh0b29s","timezone":"UTC","token":""}),
            )
            .await;
        assert_eq!(reply["code"], 0);
    }

    pub(crate) async fn instruction(
        &mut self,
        method: &str,
        route: &str,
        params: Value,
        data: Value,
    ) -> Value {
        // The captured upload/config call carries its config in `params`; the
        // test call sites pass the config as the fourth argument for clarity.
        let (params, data) = if route == "/v1/processing/upload/config" {
            (data, params)
        } else {
            (params, data)
        };
        let request = json!({"method":method,"url":route,"params":params,"data":data,
            "timestamp":1700000000123_u64,"transactionId":self.next_id});
        self.next_id += 1;
        let ws = self.ws.as_mut().unwrap();
        ws.send(Message::Binary(
            wire(4, serde_json::to_vec(&request).unwrap().as_slice()).into(),
        ))
        .await
        .unwrap();
        loop {
            let msg = timeout(Duration::from_secs(5), ws.next())
                .await
                .unwrap()
                .expect("instruction closed")
                .unwrap();
            let data = msg.into_data();
            let (kind, body) = unpack(&data);
            assert_eq!(kind, 4);
            let reply: Value = serde_json::from_slice(body).unwrap();
            if reply["type"] == "response" {
                assert!(reply["message"].is_string());
                return reply;
            }
        }
    }

    pub(crate) async fn operator(&self, action: &str, args: Value) -> Value {
        operator_line(self.runtime.connect_operator(), action, args).await
    }

    pub(crate) async fn status(&self) -> Value {
        self.operator("query", json!({})).await["state"].clone()
    }

    pub(crate) async fn transfer(
        &mut self,
        filename: &str,
        gcode: &[u8],
        description: Option<Value>,
        plain: bool,
    ) {
        let raw = if filename == "tmp.gcode" && !plain {
            let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
            zip.start_file("describe.json", SimpleFileOptions::default())
                .unwrap();
            zip.write_all(
                serde_json::to_string(&description.unwrap_or(json!({})))
                    .unwrap()
                    .as_bytes(),
            )
            .unwrap();
            zip.start_file("1-laser_gcode.txt", SimpleFileOptions::default())
                .unwrap();
            zip.write_all(gcode).unwrap();
            zip.finish().unwrap().into_inner()
        } else {
            gcode.to_vec()
        };
        let descriptor = json!({"filetype":1,"filename":filename,"filesize":raw.len(),"digesttype":1,
            "digestdata":format!("{:x}", md5::Md5::digest(&raw)),"channel":1,"packetsize":1_048_576});
        let reply = self
            .instruction("PUT", "/v1/filetransfer/upload", json!({}), descriptor)
            .await;
        assert_eq!(reply["code"], 0, "{reply}");
        assert!(reply["data"]["packetsize"].as_u64().unwrap() > 0);
        self.file_ws = Some(self.role("file_stream").await);
        let ws = self.file_ws.as_mut().unwrap();
        let mut first = true;
        loop {
            let msg = timeout(Duration::from_secs(5), ws.next())
                .await
                .unwrap()
                .expect("transfer closed")
                .unwrap();
            let data = msg.into_data();
            let (kind, body) = unpack(&data);
            if kind == 4 {
                let finish: Value = serde_json::from_slice(body).unwrap();
                assert_eq!(finish["url"], "/v1/filetransfer/finish");
                assert_eq!(finish["data"], json!({"channel":1,"code":0}));
                break;
            }
            assert_eq!(kind, 33);
            assert_eq!(&body[..2], &[1, 1]);
            let offset = body[2..7]
                .iter()
                .fold(0_usize, |n, b| n * 256 + usize::from(*b));
            let count = body[7..10]
                .iter()
                .fold(0_usize, |n, b| n * 256 + usize::from(*b));
            assert!(count > 0 && offset + count <= raw.len());
            if first {
                assert_eq!(offset, raw.len() / 2);
                first = false;
            }
            let mut packet = vec![0x81, 0x01];
            packet.extend_from_slice(&body[2..7]);
            packet.extend_from_slice(&raw[offset..offset + count]);
            ws.send(Message::Binary(wire(161, &packet).into()))
                .await
                .unwrap();
        }
        assert_eq!(
            std::fs::read(self.out.join("last-transfer.bin")).unwrap(),
            raw
        );
        ws.close(None).await.unwrap();
        self.file_ws = None;
    }

    pub(crate) async fn close(&mut self) {
        if let Some(mut ws) = self.file_ws.take() {
            let _ = ws.close(None).await;
        }
        if let Some(mut ws) = self.ws.take() {
            let _ = ws.close(None).await;
        }
        let reply = self.operator("shutdown", json!({})).await;
        assert_eq!(reply["ok"], true);
        let deadline = Instant::now() + Duration::from_secs(5);
        while !self.runtime.is_finished() {
            assert!(Instant::now() < deadline, "simulator shutdown timeout");
            sleep(Duration::from_millis(5)).await;
        }
        self.runtime.join().unwrap();
    }
}

/// One operator request line and its reply over `stream`.
pub(crate) async fn operator_line(mut stream: DuplexStream, action: &str, args: Value) -> Value {
    let mut input = json!({"action":action});
    input
        .as_object_mut()
        .unwrap()
        .extend(args.as_object().unwrap().clone());
    stream
        .write_all(&serde_json::to_vec(&input).unwrap())
        .await
        .unwrap();
    stream.write_all(b"\n").await.unwrap();
    let mut reply = Vec::new();
    timeout(
        Duration::from_secs(5),
        BufReader::new(stream).read_until(b'\n', &mut reply),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(reply.last(), Some(&b'\n'));
    serde_json::from_slice(&reply).unwrap()
}

pub(crate) fn fixture(relative: &str) -> Vec<u8> {
    std::fs::read(Path::new(ROOT).join(relative)).unwrap()
}
pub(crate) fn code(reply: &Value) -> i64 {
    reply["code"].as_i64().unwrap()
}
