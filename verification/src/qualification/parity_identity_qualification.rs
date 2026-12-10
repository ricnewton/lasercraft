//! Explicit, one-shot parity then machine-info qualification from private JSON.
//!
//! The configuration supplies current owner credentials; this example never
//! discovers, logs, caches, retries, or persists them. The only command paths
//! are fixed by the library. No GUI, CLI, or MCP route calls this example.

#[cfg(target_os = "linux")]
use lasercraft_verification::support::private_qualification;

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("parity identity qualification needs Linux (private files through /proc)");
    std::process::exit(2);
}

#[cfg(target_os = "linux")]
fn main() {
    match unix::run() {
        Ok(outcome) => {
            println!("{}", outcome.summary);
            if let Some(warning) = outcome.storage_warning {
                eprintln!("parity identity qualification storage failed: {warning}");
            }
            if outcome.exit_code != 0 {
                std::process::exit(outcome.exit_code);
            }
        }
        Err(category) => {
            eprintln!("parity identity qualification failed: {category}");
            std::process::exit(1);
        }
    }
}

#[cfg(target_os = "linux")]
mod unix {
    use super::private_qualification::{
        RawReservation, output_state as shared_output_state, parse_pin, read_config,
    };
    use lasercraft::identity::project_public_identity;
    use lasercraft::parity::Credentials;
    use lasercraft::transport::{
        QualificationEndpoint, Stage, StageFailure, TwoStageCall, qualify_parity_identity_once,
    };
    use serde::Deserialize;
    use serde_json::{Value, json};
    use std::env;
    use std::net::{IpAddr, SocketAddr};
    use std::path::{Path, PathBuf};
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Config {
        ip: IpAddr,
        port: u16,
        leaf_sha256: String,
        origin: String,
        session_id: String,
        user_id: String,
        user_key: String,
        timezone: String,
        token: String,
        connect_timeout_ms: u64,
        io_timeout_ms: u64,
        overall_timeout_ms: u64,
        raw_output_path: Option<PathBuf>,
    }

    pub struct Outcome {
        pub summary: String,
        pub storage_warning: Option<&'static str>,
        pub exit_code: i32,
    }

    pub fn run() -> Result<Outcome, &'static str> {
        let mut args = env::args_os();
        let _program = args.next();
        let path = args
            .next()
            .ok_or("expected one private configuration path")?;
        if args.next().is_some() {
            return Err("expected one private configuration path");
        }
        run_path(Path::new(&path))
    }

    fn run_path(path: &Path) -> Result<Outcome, &'static str> {
        let config: Config = read_config(path)?;
        let pin = parse_pin(&config.leaf_sha256)?;
        let endpoint = QualificationEndpoint {
            address: SocketAddr::new(config.ip, config.port),
            session_id: config.session_id,
            origin: config.origin,
            leaf_sha256: pin,
        };
        let now_ms = u64::try_from(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|_| "system clock is before Unix epoch")?
                .as_millis(),
        )
        .map_err(|_| "system timestamp is out of range")?;
        let call = TwoStageCall {
            parity_timestamp_ms: now_ms,
            parity_transaction_id: 1,
            identity_timestamp_ms: now_ms
                .checked_add(1)
                .ok_or("system timestamp is out of range")?,
            identity_transaction_id: 2,
            connect_timeout: Duration::from_millis(config.connect_timeout_ms),
            io_timeout: Duration::from_millis(config.io_timeout_ms),
            overall_timeout: Duration::from_millis(config.overall_timeout_ms),
        };
        let credentials = Credentials {
            user_id: &config.user_id,
            user_key: &config.user_key,
            timezone: &config.timezone,
            token: &config.token,
        };
        // Reserving before the call ensures a bad destination cannot send a query.
        let reservation = config
            .raw_output_path
            .as_deref()
            .map(RawReservation::new)
            .transpose()?;
        let requested = config.raw_output_path.is_some();
        match qualify_parity_identity_once(&endpoint, credentials, call) {
            Ok(success) => {
                let storage_warning = save_raw(
                    reservation,
                    Some(&success.parity.reply),
                    Some(&success.identity.reply),
                )
                .err();
                let public = project_public_identity(&success.identity).unwrap_or_default();
                let summary = json!({
                    "status": "identity_response",
                    "phase": "identity",
                    "code": success.identity.code,
                    "machine_type": public.machine_type,
                    "firmware": public.firmware,
                    "laser_power": public.laser_power,
                    "raw_output": output_state(requested, true, storage_warning),
                });
                Ok(Outcome {
                    summary: serde_json::to_string(&summary)
                        .map_err(|_| "summary serialization failed")?,
                    storage_warning,
                    exit_code: i32::from(storage_warning.is_some()),
                })
            }
            Err(error) => {
                let has_reply = error.parity_reply().is_some() || error.identity_reply().is_some();
                let storage_warning =
                    save_raw(reservation, error.parity_reply(), error.identity_reply()).err();
                let status = failure_status(error.failure);
                let summary = json!({
                    "status": status,
                    "phase": phase_name(error.stage),
                    "code": device_code(error.failure),
                    "raw_output": output_state(requested, has_reply, storage_warning),
                });
                Ok(Outcome {
                    summary: serde_json::to_string(&summary)
                        .map_err(|_| "summary serialization failed")?,
                    storage_warning,
                    exit_code: if matches!(error.failure, StageFailure::DeviceCode(_)) {
                        2
                    } else {
                        1
                    },
                })
            }
        }
    }

    fn save_raw(
        reservation: Option<RawReservation>,
        parity: Option<&Value>,
        identity: Option<&Value>,
    ) -> Result<(), &'static str> {
        let Some(reservation) = reservation else {
            return Ok(());
        };
        if parity.is_none() && identity.is_none() {
            return Ok(());
        }
        let raw = serde_json::to_vec_pretty(&json!({"parity": parity, "identity": identity}))
            .map_err(|_| "raw response serialization failed")?;
        reservation.commit(&raw)
    }

    fn output_state(
        requested: bool,
        has_reply: bool,
        warning: Option<&'static str>,
    ) -> &'static str {
        if requested && !has_reply && warning.is_none() {
            "no_reply"
        } else {
            shared_output_state(requested, warning)
        }
    }

    fn phase_name(phase: Stage) -> &'static str {
        match phase {
            Stage::Parity => "parity",
            Stage::Identity => "identity",
        }
    }

    fn failure_status(failure: StageFailure) -> &'static str {
        match failure {
            StageFailure::DeviceCode(_) => "device_error",
            StageFailure::InvalidConfiguration | StageFailure::InvalidRequest => "invalid_request",
            StageFailure::IdentityMismatch => "identity_mismatch",
            StageFailure::DeviceNotIdle => "device_not_idle",
            StageFailure::HomingInterrupted => "homing_interrupted",
            StageFailure::Timeout => "timeout",
            StageFailure::Cancelled => "cancelled",
            StageFailure::WireIdExhausted => "wire_id_exhausted",
            StageFailure::Disconnected => "disconnected",
            StageFailure::Transport => "transport_error",
            StageFailure::WrongMessageType
            | StageFailure::OversizedMessage
            | StageFailure::TooManyUnsolicitedMessages
            | StageFailure::InvalidFrame => "invalid_response",
        }
    }

    fn device_code(failure: StageFailure) -> Option<i64> {
        match failure {
            StageFailure::DeviceCode(code) => Some(code),
            _ => None,
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
        use rustls::{ServerConfig, ServerConnection, StreamOwned};
        use sha2::{Digest, Sha256};
        use std::fs;
        use std::net::TcpListener;
        use std::os::unix::fs::PermissionsExt;
        use std::process::Command;
        use std::sync::{Arc, mpsc};
        use std::thread;
        use tungstenite::protocol::Message;

        const CERT: &[u8] = include_bytes!("../../../simulator/certs/localhost-cert.der");
        const KEY: &[u8] = include_bytes!("../../../simulator/certs/localhost-key.der");

        #[test]
        fn private_config_requires_all_credentials_and_output_path_is_preflighted() {
            let directory = env::temp_dir().join(format!(
                "lasercraft-parity-config-{}-{}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            fs::create_dir(&directory).unwrap();
            let path = directory.join("config.json");
            let base = json!({
                "ip": "127.0.0.1", "port": 1,
                "leaf_sha256": "ab".repeat(32),
                "origin": "atomm://renderer",
                "session_id": "550e8400-e29b-41d4-a716-446655440000",
                "user_id": "synthetic-user-canary",
                "user_key": "synthetic-key-canary",
                "timezone": "Etc/UTC", "token": "",
                "connect_timeout_ms": 100, "io_timeout_ms": 100,
                "overall_timeout_ms": 200,
            });
            fs::write(&path, serde_json::to_vec(&base).unwrap()).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
            assert!(read_config::<Config>(&path).is_ok());
            let mut missing = base.clone();
            missing.as_object_mut().unwrap().remove("user_key");
            fs::write(&path, serde_json::to_vec(&missing).unwrap()).unwrap();
            assert!(read_config::<Config>(&path).is_err());
            let mut invalid_output = base;
            invalid_output["raw_output_path"] = json!("relative.json");
            fs::write(&path, serde_json::to_vec(&invalid_output).unwrap()).unwrap();
            assert_eq!(
                run_path(&path).err(),
                Some("raw output path must be absolute")
            );
            fs::remove_dir_all(directory).unwrap();
        }

        #[test]
        fn private_output_contains_full_replies_but_summary_is_allowlisted() {
            let directory = env::temp_dir().join(format!(
                "lasercraft-parity-output-{}-{}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            fs::create_dir(&directory).unwrap();
            let path = directory.join("replies.json");
            let parity = json!({"data":{"sessionToken":"synthetic-session-canary"}});
            let identity = json!({"data":{"machineType":"synthetic model","firmware":{"package_version":"v1","accessory":"synthetic-accessory-canary"},"laserPower":20.0,"serial":"synthetic-serial-canary"}});
            save_raw(
                Some(RawReservation::new(&path).unwrap()),
                Some(&parity),
                Some(&identity),
            )
            .unwrap();
            let raw: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
            assert_eq!(raw["parity"], parity);
            assert_eq!(raw["identity"], identity);
            assert_eq!(
                fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
            assert_eq!(
                RawReservation::new(&path).err(),
                Some("raw output already exists")
            );
            let response = lasercraft::identity::IdentityResponse {
                reply: identity.clone(),
                code: 0,
                message: String::new(),
                data: identity["data"].clone(),
            };
            let public = json!(project_public_identity(&response).unwrap());
            assert_eq!(public["machine_type"], "synthetic model");
            assert_eq!(public["firmware"], "v1");
            assert_eq!(public["laser_power"], 20.0);
            assert!(!public.to_string().contains("synthetic-serial-canary"));
            assert!(!public.to_string().contains("synthetic-session-canary"));
            assert!(!public.to_string().contains("synthetic-accessory-canary"));
            fs::remove_dir_all(directory).unwrap();
        }

        fn crc16_arc(bytes: &[u8]) -> u16 {
            let mut crc = 0u16;
            for &byte in bytes {
                crc ^= u16::from(byte);
                for _ in 0..8 {
                    crc = if crc & 1 == 1 {
                        (crc >> 1) ^ 0xA001
                    } else {
                        crc >> 1
                    };
                }
            }
            crc
        }

        fn frame(body: &[u8]) -> Vec<u8> {
            let mut frame = vec![0xBA, 0xBE, 0, 0, 0, 4, 0, 0, 0, 0];
            frame[3..5].copy_from_slice(&(body.len() as u16).to_be_bytes());
            frame[6..8].copy_from_slice(&crc16_arc(body).to_be_bytes());
            let header_crc = crc16_arc(&frame[..8]);
            frame[8..10].copy_from_slice(&header_crc.to_be_bytes());
            frame.extend_from_slice(body);
            frame
        }

        fn fake_tls_server(
            parity_code: i64,
        ) -> (u16, mpsc::Receiver<Vec<u8>>, thread::JoinHandle<()>) {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let (sender, receiver) = mpsc::channel();
            let server = thread::spawn(move || {
                let (tcp, _) = listener.accept().unwrap();
                tcp.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
                tcp.set_write_timeout(Some(Duration::from_secs(2))).unwrap();
                let provider = Arc::new(rustls::crypto::ring::default_provider());
                let config = ServerConfig::builder_with_provider(provider)
                    .with_safe_default_protocol_versions()
                    .unwrap()
                    .with_no_client_auth()
                    .with_single_cert(
                        vec![CertificateDer::from(CERT.to_vec())],
                        PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(KEY.to_vec())),
                    )
                    .unwrap();
                let connection = ServerConnection::new(Arc::new(config)).unwrap();
                let Ok(mut ws) = tungstenite::accept(StreamOwned::new(connection, tcp)) else {
                    return;
                };
                let Ok(Message::Binary(first)) = ws.read() else {
                    return;
                };
                sender.send(first.to_vec()).unwrap();
                let parity = format!(
                    r#"{{"type":"response","transactionId":1,"code":{parity_code},"message":"synthetic-message-canary","data":{{"sessionToken":"synthetic-session-canary"}}}}"#
                );
                let _ = ws.send(Message::binary(frame(parity.as_bytes())));
                if parity_code == 0 {
                    let Ok(Message::Binary(second)) = ws.read() else {
                        return;
                    };
                    sender.send(second.to_vec()).unwrap();
                    let identity = br#"{"type":"response","transactionId":2,"code":0,"message":"ok","data":{"machineType":"synthetic model","firmware":{"package_version":"v1","accessory":"synthetic-accessory-canary"},"laserPower":20.0,"serial":"synthetic-serial-canary"}}"#;
                    let _ = ws.send(Message::binary(frame(identity)));
                }
                let _ = ws
                    .get_mut()
                    .sock
                    .set_read_timeout(Some(Duration::from_millis(80)));
                if let Ok(Message::Binary(extra)) = ws.read() {
                    let _ = sender.send(extra.to_vec());
                }
            });
            (port, receiver, server)
        }

        fn private_test_dir(label: &str) -> PathBuf {
            let directory = env::temp_dir().join(format!(
                "lasercraft-parity-{label}-{}-{}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            fs::create_dir(&directory).unwrap();
            fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
            directory
        }

        fn write_private_config(directory: &Path, port: u16, output: &Path) -> PathBuf {
            let config = directory.join("config.json");
            let contents = json!({
                "ip":"127.0.0.1", "port":port,
                "leaf_sha256":format!("{:x}", Sha256::digest(CERT)),
                "origin":"atomm://renderer",
                "session_id":"550e8400-e29b-41d4-a716-446655440000",
                "user_id":"synthetic-user-canary",
                "user_key":"synthetic-key-canary",
                "timezone":"Etc/UTC", "token":"synthetic-token-canary",
                "connect_timeout_ms":500, "io_timeout_ms":150,
                "overall_timeout_ms":700,
                "raw_output_path":output,
            });
            fs::write(&config, serde_json::to_vec(&contents).unwrap()).unwrap();
            fs::set_permissions(&config, fs::Permissions::from_mode(0o600)).unwrap();
            config
        }

        #[test]
        fn subprocess_child() {
            let Some(config) = env::var_os("LASERCRAFT_SYNTHETIC_QUALIFICATION_CONFIG") else {
                return;
            };
            let outcome = run_path(Path::new(&config)).unwrap();
            println!("SYNTHETIC_SUMMARY {}", outcome.summary);
        }

        fn run_in_subprocess(config: &Path) -> String {
            let output = Command::new(env::current_exe().unwrap())
                .arg("--exact")
                .arg("unix::tests::subprocess_child")
                .arg("--nocapture")
                .env("LASERCRAFT_SYNTHETIC_QUALIFICATION_CONFIG", config)
                .output()
                .unwrap();
            assert!(output.status.success(), "subprocess failed");
            let stdout = String::from_utf8(output.stdout).unwrap();
            let stderr = String::from_utf8(output.stderr).unwrap();
            for canary in [
                "synthetic-user-canary",
                "synthetic-key-canary",
                "synthetic-token-canary",
                "synthetic-session-canary",
                "synthetic-message-canary",
                "synthetic-serial-canary",
                "synthetic-accessory-canary",
            ] {
                assert!(!stdout.contains(canary));
                assert!(!stderr.contains(canary));
            }
            stdout
        }

        #[test]
        fn subprocess_success_and_refusal_are_private_and_send_at_most_two_requests() {
            for (parity_code, expected_requests, expected_status) in
                [(0, 2, "identity_response"), (406, 1, "device_error")]
            {
                let directory = private_test_dir("subprocess");
                let output = directory.join("raw.json");
                let (port, observed, server) = fake_tls_server(parity_code);
                let config = write_private_config(&directory, port, &output);
                let stdout = run_in_subprocess(&config);
                assert!(stdout.contains(expected_status));
                assert!(stdout.contains("SYNTHETIC_SUMMARY"));
                if parity_code == 0 {
                    assert!(stdout.contains("\"firmware\":\"v1\""));
                    assert!(stdout.contains("\"laser_power\":20.0"));
                }
                server.join().unwrap();
                let requests: Vec<_> = observed.try_iter().collect();
                assert_eq!(requests.len(), expected_requests);
                let first: Value = serde_json::from_slice(&requests[0][10..]).unwrap();
                assert_eq!(first["url"], "/v1/user/parity");
                if parity_code == 0 {
                    let second: Value = serde_json::from_slice(&requests[1][10..]).unwrap();
                    assert_eq!(second["url"], "/v1/device/machineInfo");
                }
                let raw: Value = serde_json::from_slice(&fs::read(&output).unwrap()).unwrap();
                assert_eq!(
                    raw["parity"]["data"]["sessionToken"],
                    "synthetic-session-canary"
                );
                assert_eq!(raw["identity"].is_null(), parity_code != 0);
                assert_eq!(
                    fs::metadata(&output).unwrap().permissions().mode() & 0o777,
                    0o600
                );
                fs::remove_dir_all(directory).unwrap();
            }
        }

        #[test]
        fn existing_raw_destination_rejects_before_opening_a_socket() {
            let directory = private_test_dir("preflight");
            let output = directory.join("raw.json");
            fs::write(&output, b"existing private evidence").unwrap();
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            let config =
                write_private_config(&directory, listener.local_addr().unwrap().port(), &output);
            assert_eq!(run_path(&config).err(), Some("raw output already exists"));
            assert_eq!(
                listener.accept().unwrap_err().kind(),
                std::io::ErrorKind::WouldBlock
            );
            assert_eq!(fs::read(&output).unwrap(), b"existing private evidence");
            fs::remove_dir_all(directory).unwrap();
        }
    }
}
