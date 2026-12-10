//! The simulator's real-socket lane: independent discovery and TLS checks in
//! a fresh, disposable network namespace, and the standalone process with its
//! operator command.
#![cfg(target_os = "linux")]
#[allow(dead_code)]
#[path = "support/framing_client.rs"]
mod framing_client;
use aes::cipher::{BlockDecryptMut, KeyIvInit, block_padding::Pkcs7};
use framing_client::PinnedCertificate;
use futures_util::{SinkExt, StreamExt};
use rustls::{ClientConfig, pki_types::ServerName};
use serde_json::{Value, json};
use std::{
    os::unix::fs::PermissionsExt,
    path::Path,
    process::{Command, Stdio},
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    net::{TcpStream, UdpSocket},
    time::{sleep, timeout},
};
use tokio_rustls::TlsConnector;
use tokio_tungstenite::{
    client_async,
    tungstenite::{Message, client::IntoClientRequest},
};
const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/..");
struct Reap(std::process::Child);
impl Drop for Reap {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
fn ip(args: &[&str]) -> Vec<u8> {
    let output = Command::new("ip").args(args).output().unwrap();
    assert!(output.status.success(), "ip {args:?}: {:?}", output.stderr);
    output.stdout
}
/// Probe in a throwaway user and network namespace whether the kernel can
/// create `dummy` links (the module may be absent or not loadable).
fn dummy_links_available() -> bool {
    Command::new("unshare")
        .args(["-Urn", "ip", "link", "add", "probe0", "type", "dummy"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}
fn corpus(name: &str) -> Value {
    serde_json::from_slice(
        &std::fs::read(Path::new(ROOT).join("tests/fixtures/protocol").join(name)).unwrap(),
    )
    .unwrap()
}
#[test]
fn default_multi_adapter_discovery() {
    if let Ok(baseline) = std::env::var("LASERCRAFT_MULTI_ADAPTER_PARENT_NETNS") {
        assert_ne!(
            std::fs::read_link("/proc/self/ns/net")
                .unwrap()
                .to_str()
                .unwrap(),
            baseline
        );
        let interfaces: Value = serde_json::from_slice(&ip(&["-j", "link", "show"])).unwrap();
        assert_eq!(
            interfaces.as_array().unwrap().len(),
            1,
            "fresh namespace required"
        );
        assert_eq!(interfaces[0]["ifname"], "lo");
        tokio::runtime::Runtime::new().unwrap().block_on(child());
        return;
    }
    if !dummy_links_available() {
        assert!(
            std::env::var_os("LASERCRAFT_REQUIRE_DUMMY_LINKS").is_none(),
            "dummy network links are required here; run `sudo modprobe dummy`"
        );
        eprintln!(
            "skipping default_multi_adapter_discovery: dummy network links are unavailable \
             (run `sudo modprobe dummy`)"
        );
        return;
    }
    let out = Path::new(ROOT).join("target").join(format!(
        "multi-adapter-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&out).expect("fresh private output directory");
    for name in ["home", "runtime", "tmp", "config", "cache", "data"] {
        std::fs::create_dir(out.join(name)).unwrap();
        std::fs::set_permissions(out.join(name), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let mut command = Command::new("unshare");
    command
        .args(["-Urnpf", "--kill-child", "--"])
        .arg(std::env::current_exe().unwrap())
        .args(["--exact", "default_multi_adapter_discovery", "--nocapture"])
        .env(
            "LASERCRAFT_MULTI_ADAPTER_PARENT_NETNS",
            std::fs::read_link("/proc/self/ns/net").unwrap(),
        )
        .env("LASERCRAFT_MULTI_ADAPTER_OUT", &out)
        .env("HOME", out.join("home"))
        .env("XDG_RUNTIME_DIR", out.join("runtime"))
        .env("XDG_CONFIG_HOME", out.join("config"))
        .env("XDG_CACHE_HOME", out.join("cache"))
        .env("XDG_DATA_HOME", out.join("data"))
        .env("TMPDIR", out.join("tmp"))
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("DBUS_SESSION_BUS_ADDRESS")
        .stdin(Stdio::null());
    let mut process = Reap(command.spawn().unwrap());
    let deadline = Instant::now() + Duration::from_secs(45);
    // unshare owns a private PID namespace; --kill-child terminates its init
    // when the supervisor dies, and init exit retires every namespace process.
    let status = loop {
        if let Some(status) = process.0.try_wait().unwrap() {
            break Some(status);
        }
        if Instant::now() >= deadline {
            break None;
        }
        std::thread::sleep(Duration::from_millis(25));
    };
    if status.is_none() {
        process.0.kill().unwrap();
    }
    let reaped = process.0.wait().unwrap();
    std::fs::write(
        out.join("parent-result.json"),
        serde_json::to_vec_pretty(&json!({
            "completed_before_deadline":status.is_some(),"child_success":reaped.success(),
            "private_pid_namespace":true,"leader_reaped":true
        }))
        .unwrap(),
    )
    .unwrap();
    assert!(
        status.is_some_and(|s| s.success()),
        "private multi-adapter child failed or timed out: {status:?}"
    );
}

async fn child() {
    ip(&["link", "set", "lo", "up"]);
    for index in [1, 2] {
        let name = format!("simtest{index}");
        ip(&["link", "add", &name, "type", "dummy"]);
        for host in [1, 2] {
            ip(&[
                "addr",
                "add",
                &format!("10.71.{index}.{host}/24"),
                "dev",
                &name,
            ]);
        }
        ip(&["link", "set", &name, "multicast", "on", "up"]);
    }
    assert!(ip(&["route", "show", "default"]).is_empty());
    let out = std::path::PathBuf::from(std::env::var_os("LASERCRAFT_MULTI_ADAPTER_OUT").unwrap())
        .join("simulator");
    let mut process = Reap(
        Command::new(env!("CARGO_BIN_EXE_lasercraft-simulator"))
            .args(["--cli", "--lifetime", "30", "--output"])
            .arg(&out)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    let ready: Value = loop {
        if let Ok(bytes) = std::fs::read(out.join("ready.json"))
            && let Ok(v) = serde_json::from_slice(&bytes)
        {
            break v;
        }
        assert!(
            process.0.try_wait().unwrap().is_none(),
            "simulator exited before ready"
        );
        assert!(Instant::now() < deadline, "simulator readiness timeout");
        sleep(Duration::from_millis(50)).await;
    };
    assert_eq!(ready["bind_address"], "0.0.0.0");
    assert_eq!(ready["port"], 28900);
    let discovery = corpus("discovery-corpus.json");
    let identity = corpus("identity-corpus.json");
    let hex = discovery["request_hex"].as_str().unwrap().as_bytes();
    let request: Vec<u8> = hex
        .as_chunks::<2>()
        .0
        .iter()
        .map(|p| u8::from_str_radix(std::str::from_utf8(p).unwrap(), 16).unwrap())
        .collect();
    let mut key = [0u8; 32];
    let source_key = discovery["request"]["data"]["key"]
        .as_str()
        .unwrap()
        .as_bytes();
    key[..source_key.len()].copy_from_slice(source_key);
    let mut checks = vec!["default startup without address or default route".to_owned()];
    for (index, address) in ["10.71.1.1", "10.71.2.1", "127.0.0.1"].iter().enumerate() {
        // Retain each socket so its port cannot be reused by a later endpoint.
        // A delayed duplicate reply must not qualify a different discovery route.
        let mut sockets = Vec::new();
        for target in [
            (*address, 25353),
            (*address, 25454),
            ("224.0.0.251", 5353),
            ("224.0.0.252", 5354),
            ("239.0.1.251", 25353),
            ("239.0.1.252", 25354),
        ] {
            let socket = std::net::UdpSocket::bind((*address, 0)).unwrap();
            socket2::SockRef::from(&socket)
                .set_multicast_if_v4(&address.parse().unwrap())
                .unwrap();
            socket.set_nonblocking(true).unwrap();
            sockets.push(UdpSocket::from_std(socket).unwrap());
            let socket = sockets.last().unwrap();
            socket.send_to(&request, target).await.unwrap();
            let mut bytes = [0u8; 4096];
            let (len, peer) = timeout(Duration::from_secs(2), socket.recv_from(&mut bytes))
                .await
                .expect("discovery response timeout")
                .unwrap();
            assert!(len > 16);
            let iv: [u8; 16] = bytes[..16].try_into().unwrap();
            let body = cbc::Decryptor::<aes::Aes256>::new(&key.into(), &iv.into())
                .decrypt_padded_mut::<Pkcs7>(&mut bytes[16..len])
                .unwrap();
            let response: Value = serde_json::from_slice(body).unwrap();
            assert_eq!(response["data"]["deviceIp"], *address);
            assert_eq!(response["data"]["ip"], *address);
            assert_eq!(peer.ip().to_string(), *address);
            checks.push(format!(
                "{target:?} via {address}: reachable discovery address"
            ));
        }
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let config = ClientConfig::builder_with_provider(provider.clone())
            .with_safe_default_protocol_versions()
            .unwrap()
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(PinnedCertificate {
                der: std::fs::read(Path::new(ROOT).join("simulator/certs/localhost-cert.der"))
                    .unwrap(),
                provider,
            }))
            .with_no_client_auth();
        let tcp = timeout(
            Duration::from_secs(3),
            TcpStream::connect((*address, 28900)),
        )
        .await
        .unwrap()
        .unwrap();
        let tls = timeout(
            Duration::from_secs(3),
            TlsConnector::from(Arc::new(config))
                .connect(ServerName::try_from("localhost").unwrap(), tcp),
        )
        .await
        .unwrap()
        .unwrap();
        let mut request =
            format!("wss://{address}:28900/websocket?id=adapter-{index}&function=instruction")
                .into_client_request()
                .unwrap();
        request
            .headers_mut()
            .insert("Origin", "atomm://renderer".parse().unwrap());
        let (mut ws, _) = timeout(Duration::from_secs(3), client_async(request, tls))
            .await
            .unwrap()
            .unwrap();
        let mut reply = Value::Null;
        for (ident, template) in [
            &identity["valid_guest_requests"][0],
            &identity["machine_request"],
        ]
        .iter()
        .enumerate()
        {
            let mut request = (*template).clone();
            request["transactionId"] = json!(ident + 1);
            request["timestamp"] = json!(1700000000123_u64);
            ws.send(Message::Binary(
                framing_client::wire(4, &serde_json::to_vec(&request).unwrap()).into(),
            ))
            .await
            .unwrap();
            timeout(Duration::from_secs(3), async {
                loop {
                    let msg = ws.next().await.unwrap().unwrap().into_data();
                    let (kind, body) = framing_client::unpack(&msg);
                    assert_eq!(kind, 4);
                    reply = serde_json::from_slice(body).unwrap();
                    if reply["type"] == "response" {
                        break;
                    }
                }
            })
            .await
            .unwrap();
            assert_eq!(reply["transactionId"], ident + 1);
            assert_eq!(reply["code"], 0, "{reply}");
        }
        assert_eq!(reply["data"]["ip"]["wlan0-ip"], *address);
        checks.push(format!(
            "machineInfo uses accepted socket address {address}"
        ));
        ws.close(None).await.unwrap();
    }
    assert_eq!(checks.len(), 22);
    std::fs::write(
        out.join("checks.json"),
        serde_json::to_vec_pretty(&checks).unwrap(),
    )
    .unwrap();
    assert!(
        Command::new("kill")
            .args(["-TERM", &process.0.id().to_string()])
            .status()
            .unwrap()
            .success()
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(status) = process.0.try_wait().unwrap() {
            assert!(status.success());
            break;
        }
        assert!(Instant::now() < deadline, "simulator shutdown timeout");
        sleep(Duration::from_millis(25)).await;
    }
}

/// The standalone process and its `operator` command over the real operator
/// socket: output to a reader that already went away exits cleanly, like
/// `query | head -0`.
#[test]
fn operator_output_to_a_closed_pipe_exits_cleanly() {
    let out = Path::new(ROOT).join(format!(
        "target/operator-socket-tests/{}-{:016x}",
        std::process::id(),
        rand::random::<u64>()
    ));
    std::fs::create_dir_all(out.parent().unwrap()).unwrap();
    let mut process = Reap(
        Command::new(env!("CARGO_BIN_EXE_lasercraft-simulator"))
            .args(["--cli", "--loopback", "--port", "0", "--no-discovery"])
            .args(["--manual-clock", "--lifetime", "60", "--output"])
            .arg(&out)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(15);
    while std::fs::read(out.join("ready.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .is_none()
    {
        assert!(process.0.try_wait().unwrap().is_none(), "simulator exited");
        assert!(Instant::now() < deadline, "simulator readiness timeout");
        std::thread::sleep(Duration::from_millis(20));
    }
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let output = Command::new(env!("CARGO_BIN_EXE_lasercraft-simulator"))
        .arg("operator")
        .arg("--ready")
        .arg(out.join("ready.json"))
        .arg("query")
        .stdin(Stdio::null())
        .stdout(writer)
        .stderr(Stdio::piped())
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{:?}: {stderr}", output.status);
    assert!(!stderr.contains("panicked"), "{stderr}");
}
