//! Explicit one-shot runtime qualification using an existing private device profile.
#[cfg(target_os = "linux")]
use lasercraft_verification::support::private_qualification;

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("needs Linux (private files through /proc)");
    std::process::exit(1);
}

#[cfg(target_os = "linux")]
fn main() {
    match unix::run() {
        Ok((summary, code)) => {
            println!("{summary}");
            std::process::exit(code);
        }
        Err(category) => {
            eprintln!("runtime qualification failed: {category}");
            std::process::exit(1);
        }
    }
}

#[cfg(target_os = "linux")]
mod unix {
    use super::private_qualification::{RawReservation, output_state, parse_pin, read_config};
    use lasercraft::{
        identity::project_public_identity,
        parity::Credentials,
        transport::{
            QualificationEndpoint, RuntimeCall, RuntimePhase, StageFailure, TwoStageCall,
            qualify_runtime_once,
        },
    };
    use serde::Deserialize;
    use serde_json::{Value, json};
    use std::{
        env,
        fs::File,
        io::Read,
        net::{IpAddr, SocketAddr},
        path::Path,
        time::{Duration, SystemTime, UNIX_EPOCH},
    };

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Config {
        ip: IpAddr,
        port: u16,
        leaf_sha256: String,
        origin: String,
        user_id: String,
        user_key: String,
        timezone: String,
        token: String,
    }
    pub fn run() -> Result<(Value, i32), &'static str> {
        let args: Vec<_> = env::args_os().skip(1).collect();
        if args.len() != 2 {
            return Err("expected private profile and new raw output path");
        }
        run_paths(Path::new(&args[0]), Path::new(&args[1]))
    }
    fn run_paths(profile: &Path, raw: &Path) -> Result<(Value, i32), &'static str> {
        let config: Config = read_config(profile)?;
        let pin = parse_pin(&config.leaf_sha256)?;
        let mut bytes = [0u8; 16];
        File::open("/dev/urandom")
            .and_then(|mut f| f.read_exact(&mut bytes))
            .map_err(|_| "random unavailable")?;
        bytes[6] = (bytes[6] & 0x0f) | 0x40;
        bytes[8] = (bytes[8] & 0x3f) | 0x80;
        let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        let session_id = format!(
            "{}-{}-{}-{}-{}",
            &hex[..8],
            &hex[8..12],
            &hex[12..16],
            &hex[16..20],
            &hex[20..]
        );
        let endpoint = QualificationEndpoint {
            address: SocketAddr::new(config.ip, config.port),
            session_id,
            origin: config.origin,
            leaf_sha256: pin,
        };
        let now = u64::try_from(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|_| "clock unavailable")?
                .as_millis(),
        )
        .map_err(|_| "clock out of range")?;
        let call = RuntimeCall {
            admission: TwoStageCall {
                parity_timestamp_ms: now,
                parity_transaction_id: 1,
                identity_timestamp_ms: now.checked_add(1).ok_or("clock out of range")?,
                identity_transaction_id: 2,
                connect_timeout: Duration::from_secs(3),
                io_timeout: Duration::from_secs(3),
                overall_timeout: Duration::from_secs(8),
            },
            runtime_timestamp_ms: now.checked_add(2).ok_or("clock out of range")?,
            runtime_transaction_id: 3,
        };
        let reservation = RawReservation::new(raw)?;
        let result = qualify_runtime_once(
            &endpoint,
            Credentials {
                user_id: &config.user_id,
                user_key: &config.user_key,
                timezone: &config.timezone,
                token: &config.token,
            },
            call,
        );
        let (mut summary, raw_reply, exit) = match result {
            Ok(success) => (
                json!({"status":"runtime_response","phase":"runtime","code":0,
                "identity":project_public_identity(&success.admission.identity),"runtime":success.runtime.public()}),
                Some(
                    json!({"parity":success.admission.parity.reply,"identity":success.admission.identity.reply,"runtime":success.runtime.reply()}),
                ),
                0,
            ),
            Err(error) => {
                let phase = match error.phase {
                    RuntimePhase::Parity => "parity",
                    RuntimePhase::Identity => "identity",
                    RuntimePhase::Runtime => "runtime",
                };
                let (status, code) = match error.failure {
                    StageFailure::DeviceCode(code) => ("device_error", Some(code)),
                    StageFailure::InvalidConfiguration | StageFailure::InvalidRequest => {
                        ("invalid_request", None)
                    }
                    StageFailure::Timeout => ("timeout", None),
                    StageFailure::Disconnected => ("disconnected", None),
                    StageFailure::Transport => ("transport_error", None),
                    _ => ("invalid_response", None),
                };
                let has_reply = error.parity_reply().is_some()
                    || error.identity_reply().is_some()
                    || error.runtime_reply().is_some();
                (json!({"status":status,"phase":phase,"code":code}),
                 has_reply.then(||json!({"parity":error.parity_reply(),"identity":error.identity_reply(),"runtime":error.runtime_reply()})), if code.is_some(){2}else{1})
            }
        };
        let warning = if let Some(raw_reply) = raw_reply {
            let bytes = serde_json::to_vec_pretty(&raw_reply)
                .map_err(|_| "response serialization failed")?;
            let warning = reservation.commit(&bytes).err();
            summary["raw_output"] = json!(output_state(true, warning));
            warning
        } else {
            summary["raw_output"] = json!("no_reply");
            None
        };
        Ok((summary, if warning.is_some() { 1 } else { exit }))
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
        use std::path::PathBuf;
        use std::process::Command;
        use std::sync::Arc;
        use std::thread;
        use tungstenite::Message;

        const CERT: &[u8] = include_bytes!("../../../simulator/certs/localhost-cert.der");
        const KEY: &[u8] = include_bytes!("../../../simulator/certs/localhost-key.der");
        const CANARIES: [&str; 9] = [
            "synthetic-user-canary",
            "synthetic-key-canary",
            "synthetic-token-canary",
            "synthetic-session-canary",
            "synthetic-message-canary",
            "synthetic-serial-canary",
            "synthetic-task-canary",
            "synthetic-alarm-canary",
            "synthetic-time-canary",
        ];

        #[derive(Clone, Copy)]
        enum Scenario {
            Success,
            ParityRefusal,
            IdentityRefusal,
            RuntimeRefusal,
            RuntimeTimeout,
            WrongPin,
            StorageRace,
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

        fn frame(body: &Value) -> Vec<u8> {
            let body = serde_json::to_vec(body).unwrap();
            let mut frame = vec![0xba, 0xbe, 0, 0, 0, 4, 0, 0, 0, 0];
            frame[3..5].copy_from_slice(&(body.len() as u16).to_be_bytes());
            frame[6..8].copy_from_slice(&crc16_arc(&body).to_be_bytes());
            let header_crc = crc16_arc(&frame[..8]);
            frame[8..10].copy_from_slice(&header_crc.to_be_bytes());
            frame.extend(body);
            frame
        }

        fn reply(id: u64, code: i64, data: Value) -> Value {
            json!({"type":"response","transactionId":id,"code":code,
                "message":"synthetic-message-canary","data":data})
        }

        fn fake_tls_server(
            scenario: Scenario,
            output_race: Option<PathBuf>,
        ) -> (u16, thread::JoinHandle<Vec<Vec<u8>>>) {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let server = thread::spawn(move || {
                let (tcp, _) = listener.accept().unwrap();
                tcp.set_read_timeout(Some(Duration::from_secs(4))).unwrap();
                tcp.set_write_timeout(Some(Duration::from_secs(4))).unwrap();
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
                    return Vec::new();
                };
                let mut requests = Vec::new();
                for stage in 0..3 {
                    let Ok(Message::Binary(bytes)) = ws.read() else {
                        break;
                    };
                    requests.push(bytes.to_vec());
                    if stage == 2 && matches!(scenario, Scenario::RuntimeTimeout) {
                        thread::sleep(Duration::from_millis(3_200));
                        break;
                    }
                    let (code, data) = match stage {
                        0 => (
                            if matches!(scenario, Scenario::ParityRefusal) {
                                406
                            } else {
                                0
                            },
                            json!({"sessionToken":"synthetic-session-canary"}),
                        ),
                        1 => (
                            if matches!(scenario, Scenario::IdentityRefusal) {
                                -2
                            } else {
                                0
                            },
                            json!({"machineType":"synthetic model",
                                "firmware":{"package_version":"v1"},
                                "laserPower":20.0,"serial":"synthetic-serial-canary"}),
                        ),
                        _ => (
                            if matches!(scenario, Scenario::RuntimeRefusal) {
                                -6
                            } else {
                                0
                            },
                            json!({"devTime":"synthetic-time-canary",
                                "curMode":{"mode":"P_IDLE","subMode":"",
                                "taskId":"synthetic-task-canary"},"cpuTemp":36,
                                "alarmInfo":{"desc":"synthetic-alarm-canary"}}),
                        ),
                    };
                    if stage == 2
                        && let Some(path) = &output_race
                    {
                        fs::write(path, b"existing output").unwrap();
                    }
                    let _ = ws.send(Message::binary(frame(&reply(stage + 1, code, data))));
                    if code != 0 {
                        break;
                    }
                }
                let _ = ws
                    .get_mut()
                    .sock
                    .set_read_timeout(Some(Duration::from_millis(80)));
                if let Ok(Message::Binary(extra)) = ws.read() {
                    requests.push(extra.to_vec());
                }
                requests
            });
            (port, server)
        }

        fn private_dir(label: &str) -> PathBuf {
            let path = env::temp_dir().join(format!(
                "lasercraft-runtime-{label}-{}-{}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            fs::create_dir(&path).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
            path
        }

        fn write_profile(directory: &Path, port: u16, pin: String, origin: &str) -> PathBuf {
            let profile = directory.join("profile.json");
            let contents = json!({
                "ip":"127.0.0.1","port":port,"leaf_sha256":pin,
                "origin":origin,"user_id":"synthetic-user-canary",
                "user_key":"synthetic-key-canary","timezone":"Etc/UTC",
                "token":"synthetic-token-canary"
            });
            fs::write(&profile, serde_json::to_vec(&contents).unwrap()).unwrap();
            fs::set_permissions(&profile, fs::Permissions::from_mode(0o600)).unwrap();
            profile
        }

        #[test]
        fn subprocess_child() {
            let (Some(profile), Some(raw)) = (
                env::var_os("LASERCRAFT_SYNTHETIC_RUNTIME_PROFILE"),
                env::var_os("LASERCRAFT_SYNTHETIC_RUNTIME_OUTPUT"),
            ) else {
                return;
            };
            match run_paths(Path::new(&profile), Path::new(&raw)) {
                Ok((summary, code)) => println!(
                    "SYNTHETIC_RUNTIME {}",
                    json!({"summary":summary,"exit_code":code})
                ),
                Err(category) => println!("SYNTHETIC_RUNTIME {}", json!({"error":category})),
            }
        }

        fn run_in_subprocess(profile: &Path, raw: &Path) -> Value {
            let output = Command::new(env::current_exe().unwrap())
                .arg("--exact")
                .arg("unix::tests::subprocess_child")
                .arg("--nocapture")
                .env("LASERCRAFT_SYNTHETIC_RUNTIME_PROFILE", profile)
                .env("LASERCRAFT_SYNTHETIC_RUNTIME_OUTPUT", raw)
                .output()
                .unwrap();
            assert!(output.status.success());
            let stdout = String::from_utf8(output.stdout).unwrap();
            let stderr = String::from_utf8(output.stderr).unwrap();
            for canary in CANARIES {
                assert!(
                    !stdout.contains(canary),
                    "stdout contained a private canary"
                );
                assert!(
                    !stderr.contains(canary),
                    "stderr contained a private canary"
                );
            }
            let profile_path = profile.to_string_lossy();
            let raw_path = raw.to_string_lossy();
            assert!(!stdout.contains(profile_path.as_ref()));
            assert!(!stderr.contains(profile_path.as_ref()));
            assert!(!stdout.contains(raw_path.as_ref()));
            assert!(!stderr.contains(raw_path.as_ref()));
            let marker = stdout.split_once("SYNTHETIC_RUNTIME ").unwrap().1;
            serde_json::from_str(marker.lines().next().unwrap()).unwrap()
        }

        fn request_url(bytes: &[u8]) -> String {
            serde_json::from_slice::<Value>(&bytes[10..]).unwrap()["url"]
                .as_str()
                .unwrap()
                .to_owned()
        }

        #[test]
        fn synthetic_subprocess_stops_at_each_stage_and_preserves_private_partial_replies() {
            for (scenario, expected_count, status, phase, device_code) in [
                (Scenario::Success, 3, "runtime_response", "runtime", Some(0)),
                (
                    Scenario::ParityRefusal,
                    1,
                    "device_error",
                    "parity",
                    Some(406),
                ),
                (
                    Scenario::IdentityRefusal,
                    2,
                    "device_error",
                    "identity",
                    Some(-2),
                ),
                (
                    Scenario::RuntimeRefusal,
                    3,
                    "device_error",
                    "runtime",
                    Some(-6),
                ),
                (Scenario::RuntimeTimeout, 3, "timeout", "runtime", None),
            ] {
                let directory = private_dir("stages");
                let raw = directory.join("raw.json");
                let (port, server) = fake_tls_server(scenario, None);
                let profile = write_profile(
                    &directory,
                    port,
                    format!("{:x}", Sha256::digest(CERT)),
                    "atomm://renderer",
                );
                let outcome = run_in_subprocess(&profile, &raw);
                let summary = &outcome["summary"];
                assert_eq!(summary["status"], status);
                assert_eq!(summary["phase"], phase);
                assert_eq!(summary["code"], json!(device_code));
                assert_eq!(summary["raw_output"], "saved");
                assert_eq!(
                    outcome["exit_code"],
                    if matches!(scenario, Scenario::Success) {
                        0
                    } else if device_code.is_some() {
                        2
                    } else {
                        1
                    }
                );
                if matches!(scenario, Scenario::Success) {
                    assert_eq!(summary["identity"]["machine_type"], "synthetic model");
                    assert_eq!(summary["identity"]["firmware"], "v1");
                    assert_eq!(summary["runtime"]["mode"], "P_IDLE");
                    assert_eq!(summary["runtime"]["cpu_temperature_raw"], 36.0);
                }
                let requests = server.join().unwrap();
                assert_eq!(requests.len(), expected_count);
                assert_eq!(request_url(&requests[0]), "/v1/user/parity");
                if expected_count > 1 {
                    assert_eq!(request_url(&requests[1]), "/v1/device/machineInfo");
                }
                if expected_count > 2 {
                    assert_eq!(request_url(&requests[2]), "/v1/device/runtime-infos");
                }
                let saved: Value = serde_json::from_slice(&fs::read(&raw).unwrap()).unwrap();
                assert!(!saved["parity"].is_null());
                assert_eq!(saved["identity"].is_null(), expected_count < 2);
                assert_eq!(
                    saved["runtime"].is_null(),
                    expected_count < 3 || matches!(scenario, Scenario::RuntimeTimeout)
                );
                assert_eq!(
                    fs::metadata(&raw).unwrap().permissions().mode() & 0o777,
                    0o600
                );
                assert_eq!(
                    saved["parity"]["data"]["sessionToken"],
                    "synthetic-session-canary"
                );
                fs::remove_dir_all(directory).unwrap();
            }
        }

        #[test]
        fn wrong_pin_and_invalid_private_inputs_send_zero_application_requests() {
            let directory = private_dir("preflight");
            let raw = directory.join("raw.json");
            let (port, server) = fake_tls_server(Scenario::WrongPin, None);
            let profile = write_profile(&directory, port, "aa".repeat(32), "atomm://renderer");
            let outcome = run_in_subprocess(&profile, &raw);
            assert_eq!(outcome["summary"]["phase"], "parity");
            assert_eq!(outcome["summary"]["raw_output"], "no_reply");
            assert!(server.join().unwrap().is_empty());
            assert!(!raw.exists());

            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            let port = listener.local_addr().unwrap().port();
            let invalid = write_profile(
                &directory,
                port,
                format!("{:x}", Sha256::digest(CERT)),
                "https://wrong-origin",
            );
            let rejected = run_in_subprocess(&invalid, &raw);
            assert_eq!(rejected["summary"]["status"], "invalid_request");
            assert_eq!(
                listener.accept().unwrap_err().kind(),
                std::io::ErrorKind::WouldBlock
            );
            assert!(!raw.exists());
            fs::write(&raw, b"existing output").unwrap();
            let rejected = run_in_subprocess(&invalid, &raw);
            assert_eq!(rejected["error"], "raw output already exists");
            assert_eq!(
                listener.accept().unwrap_err().kind(),
                std::io::ErrorKind::WouldBlock
            );
            assert_eq!(fs::read(&raw).unwrap(), b"existing output");
            fs::remove_dir_all(directory).unwrap();
        }

        #[test]
        fn storage_race_reports_network_success_without_overwriting_existing_output() {
            let directory = private_dir("storage-race");
            let raw = directory.join("raw.json");
            let (port, server) = fake_tls_server(Scenario::StorageRace, Some(raw.clone()));
            let profile = write_profile(
                &directory,
                port,
                format!("{:x}", Sha256::digest(CERT)),
                "atomm://renderer",
            );
            let outcome = run_in_subprocess(&profile, &raw);
            assert_eq!(outcome["summary"]["status"], "runtime_response");
            assert_eq!(outcome["summary"]["raw_output"], "failed");
            assert_eq!(outcome["exit_code"], 1);
            assert_eq!(server.join().unwrap().len(), 3);
            assert_eq!(fs::read(&raw).unwrap(), b"existing output");
            assert_eq!(fs::read_dir(&directory).unwrap().count(), 2); // profile + occupied output
            fs::remove_dir_all(directory).unwrap();
        }
    }
}
