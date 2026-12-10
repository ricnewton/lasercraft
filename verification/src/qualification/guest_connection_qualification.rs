//! Explicit, one-attempt guest parity/identity qualification; no runtime or jobs.
//! Root alone runs real qualification after review. Tests use local synthetic TLS.
#[cfg(target_os = "linux")]
use lasercraft_verification::support::private_qualification;

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("guest qualification needs Linux (private files through /proc)");
    std::process::exit(1);
}
#[cfg(target_os = "linux")]
fn main() {
    match unix::run() {
        Ok((status, phase, saved, code)) => {
            println!("status={status} phase={phase} evidence={saved}");
            std::process::exit(code);
        }
        Err(category) => {
            eprintln!("guest qualification failed: {category}");
            std::process::exit(1);
        }
    }
}
#[cfg(target_os = "linux")]
mod unix {
    use super::private_qualification::{RawReservation, read_config};
    use lasercraft::machine::Machine;
    use lasercraft::{
        ErrorCode,
        device::{ConnectionState, DeviceService, GuestProfileSetup, ProfileMode, PublicFailure},
        identity::PublicIdentity,
    };
    use serde::Serialize;
    use std::{
        env,
        path::Path,
        thread,
        time::{Duration, Instant},
    };

    const TOTAL: Duration = Duration::from_secs(30);
    const CLEANUP_RESERVE: Duration = Duration::from_secs(9);
    const MAX_RESULT_BYTES: usize = 4096;
    #[derive(Serialize)]
    struct Evidence {
        mode: &'static str,
        status: &'static str,
        phase: &'static str,
        profile_mode: ProfileMode,
        admission_identity: Option<PublicIdentity>,
        accepted_epoch: Option<u64>,
        accepted_attempt: Option<u64>,
        error: Option<PublicFailure>,
        cleanup: &'static str,
        final_connection_state: ConnectionState,
        elapsed_ms: u64,
    }
    pub fn run() -> Result<(&'static str, &'static str, &'static str, i32), &'static str> {
        let args: Vec<_> = env::args_os().skip(1).collect();
        if args.len() != 2 {
            return Err("expected private GUEST_INPUT and new OUTPUT paths");
        }
        run_paths(Path::new(&args[0]), Path::new(&args[1]), TOTAL)
    }
    fn local(phase: &'static str, kind: &'static str) -> PublicFailure {
        PublicFailure {
            phase,
            kind,
            device_code: None,
        }
    }
    fn run_paths(
        input: &Path,
        output: &Path,
        total: Duration,
    ) -> Result<(&'static str, &'static str, &'static str, i32), &'static str> {
        if !input.is_absolute() || !output.is_absolute() {
            return Err("GUEST_INPUT and OUTPUT paths must be absolute");
        }
        // Strict GuestProfileSetup, not the legacy credential-bearing profile.
        let setup: GuestProfileSetup = read_config(input)?;
        // Exclusive0600 reservation must succeed before any possible network I/O.
        let reservation = RawReservation::new(output)?;
        let began = Instant::now();
        let deadline = began.checked_add(total).ok_or("deadline overflow")?;
        let work_deadline = deadline
            .checked_sub(CLEANUP_RESERVE)
            .ok_or("invalid deadline")?;
        let controller_owner = lasercraft::device::DeviceOwner::new(None);
        let controller = controller_owner.client();
        let mut evidence = Evidence {
            mode: "explicit_guest_connection_qualification",
            status: "failed",
            phase: "configure",
            profile_mode: ProfileMode::Unconfigured,
            admission_identity: None,
            accepted_epoch: None,
            accepted_attempt: None,
            error: None,
            cleanup: "pending",
            final_connection_state: ConnectionState::Unconfigured,
            elapsed_ms: 0,
        };
        let result = controller
            .configure_guest(setup, 0)
            .map_err(|kind| local("configure", kind.code()))
            .and_then(|configured| {
                evidence.profile_mode = configured.profile_mode;
                sequence(&controller, &mut evidence, work_deadline)
            });
        match result {
            Ok(()) => {
                evidence.status = "complete";
                evidence.phase = "disconnect";
            }
            Err(error) => {
                evidence.phase = error.phase;
                evidence.error = Some(error);
            }
        }
        // Every path after controller creation reaches bounded socket-drop acknowledgement.
        let cleanup = controller_owner.shutdown(CLEANUP_RESERVE);
        evidence.cleanup = if cleanup.is_ok() {
            "completed"
        } else {
            "failed"
        };
        evidence.final_connection_state = controller.connection_snapshot().state;
        evidence.elapsed_ms = u64::try_from(began.elapsed().as_millis()).unwrap_or(u64::MAX);
        if cleanup.is_err() {
            evidence.status = "failed";
            evidence.phase = "cleanup";
            evidence.error = Some(local("cleanup", "shutdown_timeout"));
        } else if Instant::now() > deadline {
            evidence.status = "failed";
            evidence.phase = "deadline";
            evidence.error = Some(local("deadline", "deadline_exceeded"));
        }
        let bytes =
            serde_json::to_vec_pretty(&evidence).map_err(|_| "result serialization failed")?;
        if bytes.len() > MAX_RESULT_BYTES {
            return Err("result exceeds size limit");
        }
        let saved = reservation.commit(&bytes).is_ok();
        let code = if !saved || evidence.status != "complete" {
            if evidence
                .error
                .as_ref()
                .and_then(|e| e.device_code)
                .is_some()
            {
                2
            } else {
                1
            }
        } else {
            0
        };
        Ok((
            evidence.status,
            evidence.phase,
            if saved { "saved" } else { "failed" },
            code,
        ))
    }
    fn sequence(
        controller: &DeviceService,
        evidence: &mut Evidence,
        deadline: Instant,
    ) -> Result<(), PublicFailure> {
        if Instant::now() >= deadline {
            return Err(local("connect", "deadline_exceeded"));
        }
        let accepted = controller
            .connect()
            .map_err(|kind| local("connect", kind.code()))?; // Exactly one attempt.
        evidence.accepted_epoch = Some(accepted.epoch);
        evidence.accepted_attempt = accepted.attempt_id;
        loop {
            let snapshot = controller.connection_snapshot();
            if Some(snapshot.epoch) != evidence.accepted_epoch
                || snapshot.attempt_id != evidence.accepted_attempt
            {
                return Err(local("connect", "connection_changed"));
            }
            match snapshot.state {
                ConnectionState::Connected => {
                    evidence.admission_identity = Some(
                        controller
                            .snapshot()
                            .last_success
                            .ok_or_else(|| local("identity", "invalid_response"))?
                            .identity,
                    );
                    break;
                }
                ConnectionState::Connecting => {}
                _ => {
                    return Err(snapshot
                        .last_error
                        .unwrap_or_else(|| local("connect", "disconnected")));
                }
            }
            pause(deadline, "connect")?;
        }
        controller
            .disconnect()
            .map_err(|kind| local("disconnect", kind.code()))?;
        loop {
            let snapshot = controller.connection_snapshot();
            match snapshot.state {
                ConnectionState::Disconnected => return Ok(()),
                ConnectionState::Disconnecting => {}
                _ => {
                    return Err(snapshot
                        .last_error
                        .unwrap_or_else(|| local("disconnect", "invalid_state")));
                }
            }
            pause(deadline, "disconnect")?;
        }
    }
    fn pause(deadline: Instant, phase: &'static str) -> Result<(), PublicFailure> {
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .ok_or_else(|| local(phase, "deadline_exceeded"))?;
        thread::sleep(remaining.min(Duration::from_millis(10)));
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
        use serde_json::{Value, json};
        use sha2::{Digest, Sha256};
        use std::{
            fs,
            net::TcpListener,
            os::unix::fs::PermissionsExt,
            path::PathBuf,
            sync::{Arc, mpsc},
            time::{SystemTime, UNIX_EPOCH},
        };
        use tungstenite::Message;
        const CERT: &[u8] = include_bytes!("../../../simulator/certs/localhost-cert.der");
        const KEY: &[u8] = include_bytes!("../../../simulator/certs/localhost-key.der");
        struct Directory(PathBuf);
        impl Directory {
            fn new() -> Self {
                let path = env::temp_dir().join(format!(
                    "lc-guest-{}-{}",
                    std::process::id(),
                    SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .unwrap()
                        .as_nanos()
                ));
                fs::create_dir(&path).unwrap();
                fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
                Self(path)
            }
        }
        impl Drop for Directory {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        fn config(port: u16) -> Value {
            json!({"ip":"127.0.0.1","port":port,"leaf_sha256":format!("{:x}",Sha256::digest(CERT)),"timezone":"Europe/London","expected_identity":{"machine_type":"M1 Ultra","laser_power":20.0,"firmware":"test-v1"}})
        }
        fn write(path: &Path, value: &Value) {
            fs::write(path, serde_json::to_vec(value).unwrap()).unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
        }
        fn crc(bytes: &[u8]) -> u16 {
            let mut crc = 0u16;
            for &b in bytes {
                crc ^= u16::from(b);
                for _ in 0..8 {
                    crc = if crc & 1 != 0 {
                        (crc >> 1) ^ 0xa001
                    } else {
                        crc >> 1
                    };
                }
            }
            crc
        }
        fn frame(value: Value) -> Vec<u8> {
            let body = serde_json::to_vec(&value).unwrap();
            let mut result = vec![0xba, 0xbe, 0, 0, 0, 4, 0, 0, 0, 0];
            result[3..5].copy_from_slice(&(body.len() as u16).to_be_bytes());
            result[6..8].copy_from_slice(&crc(&body).to_be_bytes());
            let header = crc(&result[..8]);
            result[8..10].copy_from_slice(&header.to_be_bytes());
            result.extend(body);
            result
        }
        fn server(
            parity: i64,
            mismatch: bool,
            collision: Option<PathBuf>,
            hold_parity: bool,
        ) -> (
            u16,
            mpsc::Receiver<Value>,
            mpsc::Receiver<String>,
            thread::JoinHandle<()>,
        ) {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let (tx, rx) = mpsc::channel();
            let (uri_tx, uri_rx) = mpsc::channel();
            let handle = thread::spawn(move || {
                let (tcp, _) = listener.accept().unwrap();
                if let Some(path) = collision {
                    fs::write(path, b"occupied").unwrap();
                }
                tcp.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
                tcp.set_write_timeout(Some(Duration::from_secs(2))).unwrap();
                let config = rustls::ServerConfig::builder_with_provider(Arc::new(
                    rustls::crypto::ring::default_provider(),
                ))
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(
                    vec![CertificateDer::from(CERT.to_vec())],
                    PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(KEY.to_vec())),
                )
                .unwrap();
                let conn = rustls::ServerConnection::new(Arc::new(config)).unwrap();
                #[allow(clippy::result_large_err)] // Tungstenite fixes the callback error type.
                let capture = move |request: &tungstenite::handshake::server::Request, response| {
                    uri_tx.send(request.uri().to_string()).unwrap();
                    Ok(response)
                };
                let Ok(mut ws) =
                    tungstenite::accept_hdr(rustls::StreamOwned::new(conn, tcp), capture)
                else {
                    return;
                };
                for id in 1..=2 {
                    let Ok(Message::Binary(bytes)) = ws.read() else {
                        return;
                    };
                    tx.send(serde_json::from_slice(&bytes[10..]).unwrap())
                        .unwrap();
                    if hold_parity {
                        // Deliberately hold admission until the runner cancels the socket.
                        while let Ok(Message::Binary(bytes)) = ws.read() {
                            tx.send(serde_json::from_slice(&bytes[10..]).unwrap())
                                .unwrap();
                        }
                        return;
                    }
                    let data = if id == 1 {
                        json!({"sessionToken":"private-session-canary"})
                    } else {
                        json!({"machineType":if mismatch {"wrong"} else {"M1 Ultra"},"laserPower":20.0,"firmware":{"package_version":"test-v1"},"serial":"private-serial-canary"})
                    };
                    ws.send(Message::binary(frame(json!({"type":"response","transactionId":id,"code":if id==1 {parity} else {0},"message":"private-message-canary","data":data})))).unwrap();
                    if parity != 0 {
                        break;
                    }
                }
                if let Ok(Message::Binary(bytes)) = ws.read() {
                    tx.send(serde_json::from_slice(&bytes[10..]).unwrap())
                        .unwrap();
                }
            });
            (port, rx, uri_rx, handle)
        }
        #[test]
        fn synthetic_guest_success_refusal_mismatch_exact_sequence_and_private_output() {
            let mut uuids = Vec::new();
            for (parity, mismatch, count, status) in [
                (0, false, 2, "complete"),
                (0, false, 2, "complete"),
                (406, false, 1, "failed"),
                (0, true, 2, "failed"),
            ] {
                let d = Directory::new();
                let input = d.0.join("guest.json");
                let output = d.0.join("result.json");
                let (port, rx, uri_rx, peer) = server(parity, mismatch, None, false);
                write(&input, &config(port));
                let result = run_paths(&input, &output, TOTAL).unwrap();
                assert_eq!(result.0, status);
                assert_eq!(result.2, "saved");
                peer.join().unwrap();
                let requests: Vec<_> = rx.try_iter().collect();
                assert_eq!(requests.len(), count);
                assert_eq!(requests[0]["url"], "/v1/user/parity");
                assert_eq!(requests[0]["data"]["userID"], "mk-guest");
                assert_eq!(requests[0]["data"]["userKey"], "bWFrZWJsb2NrLXh0b29s");
                assert_eq!(requests[0]["data"]["token"], "");
                if count == 2 {
                    assert_eq!(requests[1]["url"], "/v1/device/machineInfo");
                }
                let uri = uri_rx.recv().unwrap();
                let uuid = uri.split("id=").nth(1).unwrap();
                assert_eq!(uuid.len(), 36);
                assert_eq!(&uuid[14..15], "4");
                uuids.push(uuid.to_owned());
                let bytes = fs::read(&output).unwrap();
                assert!(bytes.len() <= MAX_RESULT_BYTES);
                let result: Value = serde_json::from_slice(&bytes).unwrap();
                assert_eq!(result["cleanup"], "completed");
                assert_eq!(result["final_connection_state"], "disconnected");
                assert_eq!(result["profile_mode"], "guest");
                if parity == 406 {
                    assert_eq!(result["error"]["device_code"], 406);
                } else if mismatch {
                    assert_eq!(result["error"]["kind"], "identity_mismatch");
                } else {
                    assert_eq!(result["admission_identity"]["firmware"], "test-v1");
                }
                let text = String::from_utf8(bytes).unwrap();
                for canary in [
                    "127.0.0.1",
                    "leaf_sha256",
                    "private-session-canary",
                    "private-serial-canary",
                    "private-message-canary",
                    "mk-guest",
                ] {
                    assert!(!text.contains(canary));
                }
                assert_eq!(
                    fs::metadata(&output).unwrap().permissions().mode() & 0o777,
                    0o600
                );
            }
            assert_ne!(uuids[0], uuids[1]);
        }
        #[test]
        fn existing_output_and_strict_private_input_reject_before_socket() {
            let d = Directory::new();
            let input = d.0.join("guest.json");
            let output = d.0.join("result.json");
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            let valid = config(listener.local_addr().unwrap().port());
            write(&input, &valid);
            fs::write(&output, b"existing").unwrap();
            assert_eq!(
                run_paths(&input, &output, TOTAL).err(),
                Some("raw output already exists")
            );
            assert_eq!(fs::read(&output).unwrap(), b"existing");
            fs::remove_file(&output).unwrap();
            for key in ["user_id", "user_key", "token", "origin", "session_id"] {
                let mut invalid = valid.clone();
                invalid[key] = json!("private-canary");
                write(&input, &invalid);
                assert!(run_paths(&input, &output, TOTAL).is_err());
            }
            write(&input, &valid);
            fs::set_permissions(&input, fs::Permissions::from_mode(0o644)).unwrap();
            assert_eq!(
                run_paths(&input, &output, TOTAL).err(),
                Some("configuration must have private permissions")
            );
            write(&input, &valid);
            let link = d.0.join("link");
            std::os::unix::fs::symlink(&input, &link).unwrap();
            assert_eq!(
                run_paths(&link, &output, TOTAL).err(),
                Some("configuration must be a regular file")
            );
            fs::write(&input, vec![b'x'; 16_385]).unwrap();
            assert_eq!(
                run_paths(&input, &output, TOTAL).err(),
                Some("configuration exceeds size limit")
            );
            assert_eq!(
                listener.accept().err().unwrap().kind(),
                std::io::ErrorKind::WouldBlock
            );
        }
        #[test]
        fn storage_collision_reports_network_outcome_without_overwriting() {
            let d = Directory::new();
            let input = d.0.join("guest.json");
            let output = d.0.join("result.json");
            let (port, rx, _uri, peer) = server(0, false, Some(output.clone()), false);
            write(&input, &config(port));
            let result = run_paths(&input, &output, TOTAL).unwrap();
            assert_eq!(result, ("complete", "disconnect", "failed", 1));
            peer.join().unwrap();
            assert_eq!(rx.try_iter().count(), 2);
            assert_eq!(fs::read(&output).unwrap(), b"occupied");
        }
        #[test]
        fn exhausted_work_budget_still_shuts_down_without_connecting() {
            let d = Directory::new();
            let input = d.0.join("guest.json");
            let output = d.0.join("result.json");
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            write(&input, &config(listener.local_addr().unwrap().port()));
            assert_eq!(
                run_paths(&input, &output, CLEANUP_RESERVE).unwrap(),
                ("failed", "connect", "saved", 1)
            );
            let result: Value = serde_json::from_slice(&fs::read(&output).unwrap()).unwrap();
            assert_eq!(result["cleanup"], "completed");
            assert_eq!(result["error"]["kind"], "deadline_exceeded");
            assert_eq!(
                listener.accept().err().unwrap().kind(),
                std::io::ErrorKind::WouldBlock
            );
        }
        #[test]
        fn held_peer_work_timeout_cancels_once_and_completes_shutdown() {
            let d = Directory::new();
            let input = d.0.join("guest.json");
            let output = d.0.join("result.json");
            let (port, rx, _uri, peer) = server(0, false, None, true);
            write(&input, &config(port));
            let began = Instant::now();
            assert_eq!(
                run_paths(
                    &input,
                    &output,
                    CLEANUP_RESERVE + Duration::from_millis(200)
                )
                .unwrap(),
                ("failed", "connect", "saved", 1)
            );
            peer.join().unwrap();
            assert!(began.elapsed() < Duration::from_secs(2));
            assert_eq!(rx.try_iter().count(), 1);
            let result: Value = serde_json::from_slice(&fs::read(&output).unwrap()).unwrap();
            assert_eq!(result["error"]["kind"], "deadline_exceeded");
            assert_eq!(result["cleanup"], "completed");
            assert_eq!(result["final_connection_state"], "disconnected");
        }
    }
}
