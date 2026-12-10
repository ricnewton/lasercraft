//! Explicit, bounded read-only qualification of one retained instruction socket.
//! The owner profile stays private; only allowlisted observations reach the
//! exclusive 0600 output file. Root operates the real device separately.

#[cfg(target_os = "linux")]
use lasercraft_verification::support::private_qualification;

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("retained qualification needs Linux (private files through /proc)");
    std::process::exit(1);
}

#[cfg(target_os = "linux")]
fn main() {
    match unix::run() {
        Ok((status, phase, evidence, code)) => {
            println!("status={status} phase={phase} evidence={evidence}");
            std::process::exit(code);
        }
        Err(category) => {
            eprintln!("retained qualification failed: {category}");
            std::process::exit(1);
        }
    }
}

#[cfg(target_os = "linux")]
mod unix {
    use super::private_qualification::{RawReservation, read_config};
    use lasercraft::ErrorCode;
    use lasercraft::machine::Machine;
    use lasercraft::{
        device::{
            ConnectionState, DeviceService, GuestProfileSetup, IdentityObservation, IdentityState,
            PrivateIdentityProfile, PublicFailure, RuntimeObservation,
        },
        identity::PublicIdentity,
        runtime::PublicRuntime,
    };
    use serde::Serialize;
    use std::{
        env,
        path::Path,
        thread,
        time::{Duration, Instant},
    };

    const PRODUCTION_TIMING: Timing = Timing {
        idle: Duration::from_secs(10),
        total: Duration::from_secs(75),
        cleanup_reserve: Duration::from_secs(9),
        operation_reserve: Duration::from_secs(8),
    };

    #[derive(Clone, Copy)]
    struct Timing {
        idle: Duration,
        total: Duration,
        cleanup_reserve: Duration,
        operation_reserve: Duration,
    }

    #[derive(Clone, Copy, Serialize)]
    struct PublicError {
        step: &'static str,
        phase: &'static str,
        kind: &'static str,
        device_code: Option<i64>,
    }

    impl PublicError {
        fn local(step: &'static str, kind: &'static str) -> Self {
            Self {
                step,
                phase: step,
                kind,
                device_code: None,
            }
        }

        fn observed(step: &'static str, failure: Option<&PublicFailure>) -> Self {
            match failure {
                Some(failure) => Self {
                    step,
                    phase: failure.phase,
                    kind: failure.kind,
                    device_code: failure.device_code,
                },
                None => Self::local(step, "disconnected"),
            }
        }
    }

    #[derive(Serialize)]
    struct Evidence {
        mode: &'static str,
        status: &'static str,
        phase: &'static str,
        admission_identity: Option<PublicIdentity>,
        refreshed_identity: Option<PublicIdentity>,
        runtime_identity: Option<PublicIdentity>,
        runtime: Option<PublicRuntime>,
        idle_periods_completed: u8,
        error: Option<PublicError>,
        cleanup: &'static str,
        final_connection_state: ConnectionState,
        elapsed_ms: u64,
    }

    impl Evidence {
        fn new() -> Self {
            Self {
                mode: "explicit_retained_read_only_qualification",
                status: "incomplete",
                phase: "connect",
                admission_identity: None,
                refreshed_identity: None,
                runtime_identity: None,
                runtime: None,
                idle_periods_completed: 0,
                error: None,
                cleanup: "pending",
                final_connection_state: ConnectionState::Disconnected,
                elapsed_ms: 0,
            }
        }
    }

    pub fn run() -> Result<(&'static str, &'static str, &'static str, i32), &'static str> {
        let args: Vec<_> = env::args_os().skip(1).collect();
        match args.as_slice() {
            [profile, output] => {
                run_paths(Path::new(profile), Path::new(output), PRODUCTION_TIMING)
            }
            [flag, profile, output] if flag == "--guest" => run_paths_mode(
                Path::new(profile),
                Path::new(output),
                PRODUCTION_TIMING,
                true,
            ),
            _ => Err("expected [--guest] private PROFILE and new OUTPUT paths"),
        }
    }

    fn run_paths(
        profile_path: &Path,
        output_path: &Path,
        timing: Timing,
    ) -> Result<(&'static str, &'static str, &'static str, i32), &'static str> {
        run_paths_mode(profile_path, output_path, timing, false)
    }

    fn run_paths_mode(
        profile_path: &Path,
        output_path: &Path,
        timing: Timing,
        guest: bool,
    ) -> Result<(&'static str, &'static str, &'static str, i32), &'static str> {
        if !profile_path.is_absolute() || !output_path.is_absolute() {
            return Err("PROFILE and OUTPUT paths must be absolute");
        }
        // Explicit mode selection: never fall back to an unbound legacy profile.
        let controller_owner = if guest {
            let setup: GuestProfileSetup = read_config(profile_path)?;
            let controller_owner = lasercraft::device::DeviceOwner::new(None);
            let controller = controller_owner.client();
            controller.configure_guest(setup, 0).map_err(|e| e.code())?;
            controller_owner
        } else {
            lasercraft::device::DeviceOwner::new(Some(
                PrivateIdentityProfile::load(profile_path)
                    .map_err(|_| "Private identity profile is invalid")?,
            ))
        };
        let controller = controller_owner.client();
        let reservation = RawReservation::new(output_path)?;
        let began = Instant::now();
        let deadline = began.checked_add(timing.total).ok_or("deadline overflow")?;
        let work_deadline = deadline
            .checked_sub(timing.cleanup_reserve)
            .ok_or("invalid deadline")?;
        let mut evidence = Evidence::new();
        let result = sequence(&controller, &mut evidence, timing, work_deadline);
        match result {
            Ok(()) => {
                evidence.status = "complete";
                evidence.phase = "disconnect";
            }
            Err(error) => {
                evidence.status = "failed";
                evidence.phase = error.step;
                evidence.error = Some(error);
            }
        }
        let cleanup = controller_owner.shutdown(timing.cleanup_reserve);
        evidence.cleanup = if cleanup.is_ok() {
            "completed"
        } else {
            "timeout"
        };
        evidence.final_connection_state = controller.connection_snapshot().state;
        evidence.elapsed_ms = millis(began.elapsed());
        if cleanup.is_err() && evidence.status == "complete" {
            evidence.status = "failed";
            evidence.phase = "cleanup";
            evidence.error = Some(PublicError::local("cleanup", "shutdown_timeout"));
        }
        if Instant::now() > deadline && evidence.status == "complete" {
            evidence.status = "failed";
            evidence.phase = "deadline";
            evidence.error = Some(PublicError::local("deadline", "deadline_exceeded"));
        }
        let bytes =
            serde_json::to_vec_pretty(&evidence).map_err(|_| "evidence serialization failed")?;
        let saved = reservation.commit(&bytes).is_ok();
        let code = if evidence.status == "complete" {
            0
        } else if evidence
            .error
            .as_ref()
            .and_then(|error| error.device_code)
            .is_some()
        {
            2
        } else {
            1
        };
        Ok((
            evidence.status,
            evidence.phase,
            if saved { "saved" } else { "failed" },
            if saved { code } else { 1 },
        ))
    }

    fn sequence(
        controller: &DeviceService,
        evidence: &mut Evidence,
        timing: Timing,
        work_deadline: Instant,
    ) -> Result<(), PublicError> {
        require_budget(work_deadline, timing.operation_reserve, "connect")?;
        controller
            .connect()
            .map_err(|kind| PublicError::local("connect", kind.code()))?;
        let (epoch, admission) = wait_connected(controller, work_deadline)?;
        evidence.admission_identity = Some(admission.identity);

        hold_idle(
            controller,
            epoch,
            timing.idle,
            work_deadline,
            "idle_after_connect",
        )?;
        evidence.idle_periods_completed = 1;
        require_budget(work_deadline, timing.operation_reserve, "identity")?;
        let pending = controller
            .refresh_connected(epoch)
            .map_err(|kind| PublicError::local("identity", kind.code()))?;
        let attempt = pending
            .attempt_id
            .ok_or_else(|| PublicError::local("identity", "invalid_state"))?;
        let identity = wait_identity(controller, epoch, attempt, work_deadline)?;
        evidence.refreshed_identity = Some(identity.identity);

        hold_idle(
            controller,
            epoch,
            timing.idle,
            work_deadline,
            "idle_after_identity",
        )?;
        evidence.idle_periods_completed = 2;
        require_budget(work_deadline, timing.operation_reserve, "runtime")?;
        let pending = controller
            .refresh_runtime_connected(epoch)
            .map_err(|kind| PublicError::local("runtime", kind.code()))?;
        let attempt = pending
            .attempt_id
            .ok_or_else(|| PublicError::local("runtime", "invalid_state"))?;
        let runtime = wait_runtime(controller, epoch, attempt, work_deadline)?;
        evidence.runtime_identity = Some(runtime.identity);
        evidence.runtime = Some(runtime.runtime);

        hold_idle(
            controller,
            epoch,
            timing.idle,
            work_deadline,
            "idle_after_runtime",
        )?;
        evidence.idle_periods_completed = 3;
        let disconnecting = controller
            .disconnect()
            .map_err(|kind| PublicError::local("disconnect", kind.code()))?;
        if disconnecting.state != ConnectionState::Disconnecting {
            return Err(PublicError::observed(
                "disconnect",
                disconnecting.last_error.as_ref(),
            ));
        }
        Ok(())
    }

    fn require_budget(
        work_deadline: Instant,
        needed: Duration,
        phase: &'static str,
    ) -> Result<(), PublicError> {
        if Instant::now()
            .checked_add(needed)
            .is_none_or(|needed_until| needed_until > work_deadline)
        {
            Err(PublicError::local(phase, "deadline_exceeded"))
        } else {
            Ok(())
        }
    }

    fn wait_connected(
        controller: &DeviceService,
        work_deadline: Instant,
    ) -> Result<(u64, IdentityObservation), PublicError> {
        loop {
            let connection = controller.connection_snapshot();
            match connection.state {
                ConnectionState::Connected => {
                    let identity = controller.snapshot();
                    return identity
                        .last_success
                        .map(|value| (connection.epoch, value))
                        .ok_or_else(|| PublicError::local("connect", "invalid_response"));
                }
                ConnectionState::Failed | ConnectionState::Disconnected => {
                    return Err(PublicError::observed(
                        "connect",
                        connection.last_error.as_ref(),
                    ));
                }
                ConnectionState::Connecting
                | ConnectionState::Disconnecting
                | ConnectionState::Unconfigured => {}
            }
            pause(work_deadline, "connect")?;
        }
    }

    fn wait_identity(
        controller: &DeviceService,
        epoch: u64,
        attempt: u64,
        work_deadline: Instant,
    ) -> Result<IdentityObservation, PublicError> {
        loop {
            let snapshot = controller.snapshot();
            if snapshot.attempt_id != Some(attempt)
                || controller.connection_snapshot().epoch != epoch
            {
                return Err(PublicError::local("identity", "connection_changed"));
            }
            match snapshot.state {
                IdentityState::Succeeded => {
                    return snapshot
                        .last_success
                        .ok_or_else(|| PublicError::local("identity", "invalid_response"));
                }
                IdentityState::Failed => {
                    return Err(PublicError::observed(
                        "identity",
                        snapshot.last_error.as_ref(),
                    ));
                }
                IdentityState::Pending => {}
                IdentityState::Idle | IdentityState::Unconfigured => {
                    return Err(PublicError::local("identity", "invalid_state"));
                }
            }
            pause(work_deadline, "identity")?;
        }
    }

    fn wait_runtime(
        controller: &DeviceService,
        epoch: u64,
        attempt: u64,
        work_deadline: Instant,
    ) -> Result<RuntimeObservation, PublicError> {
        loop {
            let snapshot = controller.runtime_snapshot();
            if snapshot.attempt_id != Some(attempt)
                || controller.connection_snapshot().epoch != epoch
            {
                return Err(PublicError::local("runtime", "connection_changed"));
            }
            match snapshot.state {
                IdentityState::Succeeded => {
                    return snapshot
                        .last_success
                        .ok_or_else(|| PublicError::local("runtime", "invalid_response"));
                }
                IdentityState::Failed => {
                    return Err(PublicError::observed(
                        "runtime",
                        snapshot.last_error.as_ref(),
                    ));
                }
                IdentityState::Pending => {}
                IdentityState::Idle | IdentityState::Unconfigured => {
                    return Err(PublicError::local("runtime", "invalid_state"));
                }
            }
            pause(work_deadline, "runtime")?;
        }
    }

    fn hold_idle(
        controller: &DeviceService,
        epoch: u64,
        duration: Duration,
        work_deadline: Instant,
        phase: &'static str,
    ) -> Result<(), PublicError> {
        require_budget(work_deadline, duration, phase)?;
        let end = Instant::now()
            .checked_add(duration)
            .ok_or_else(|| PublicError::local(phase, "deadline_exceeded"))?;
        loop {
            let snapshot = controller.connection_snapshot();
            if snapshot.state != ConnectionState::Connected || snapshot.epoch != epoch {
                return Err(PublicError::observed(phase, snapshot.last_error.as_ref()));
            }
            if Instant::now() >= end {
                return if Instant::now() <= work_deadline {
                    Ok(())
                } else {
                    Err(PublicError::local(phase, "deadline_exceeded"))
                };
            }
            thread::sleep(
                end.saturating_duration_since(Instant::now())
                    .min(Duration::from_millis(20)),
            );
        }
    }

    fn pause(deadline: Instant, phase: &'static str) -> Result<(), PublicError> {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(PublicError::local(phase, "deadline_exceeded"));
        }
        thread::sleep(left.min(Duration::from_millis(20)));
        Ok(())
    }

    fn millis(duration: Duration) -> u64 {
        u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
        use rustls::{ServerConfig, ServerConnection, StreamOwned};
        use serde_json::{Value, json};
        use sha2::{Digest, Sha256};
        use std::fs;
        use std::io::Write;
        use std::net::TcpListener;
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
        use std::path::PathBuf;
        use std::sync::Arc;
        use std::time::{SystemTime, UNIX_EPOCH};
        use tungstenite::Message;

        const CERT: &[u8] = include_bytes!("../../../simulator/certs/localhost-cert.der");
        const KEY: &[u8] = include_bytes!("../../../simulator/certs/localhost-key.der");
        const SECRET: &str = "private-qualification-canary";
        const FAST: Timing = Timing {
            idle: Duration::from_millis(25),
            total: Duration::from_secs(5),
            cleanup_reserve: Duration::from_secs(1),
            operation_reserve: Duration::from_millis(500),
        };

        #[derive(Clone, Copy)]
        enum Scenario {
            Success,
            ParityRefusal,
            RuntimeIdentityRefusal,
            DropDuringIdle,
            OutputRace,
        }

        struct PrivateFolder(PathBuf);

        impl PrivateFolder {
            fn new() -> Self {
                let name = format!(
                    "lasercraft-retained-example-{}-{}",
                    std::process::id(),
                    SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .unwrap()
                        .as_nanos()
                );
                let path = env::temp_dir().join(name);
                fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
                Self(path)
            }

            fn profile(&self, port: u16, pin: String) -> PathBuf {
                let path = self.0.join("profile.json");
                let body = json!({
                    "ip":"127.0.0.1", "port":port, "leaf_sha256":pin,
                    "origin":"atomm://renderer", "user_id":SECRET,
                    "user_key":SECRET, "timezone":"Etc/UTC", "token":SECRET
                });
                fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(&path)
                    .unwrap()
                    .write_all(body.to_string().as_bytes())
                    .unwrap();
                path
            }
        }

        impl Drop for PrivateFolder {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }

        fn crc(bytes: &[u8]) -> u16 {
            let mut value = 0u16;
            for byte in bytes {
                value ^= u16::from(byte.reverse_bits()) << 8;
                for _ in 0..8 {
                    value = if value & 0x8000 != 0 {
                        (value << 1) ^ 0x8005
                    } else {
                        value << 1
                    };
                }
            }
            value.reverse_bits()
        }

        fn frame(body: &Value) -> Vec<u8> {
            let body = serde_json::to_vec(body).unwrap();
            let mut frame = vec![0xba, 0xbe, 0, 0, 0, 4, 0, 0, 0, 0];
            frame[3..5].copy_from_slice(&(body.len() as u16).to_be_bytes());
            frame[6..8].copy_from_slice(&crc(&body).to_be_bytes());
            let header_crc = crc(&frame[..8]);
            frame[8..10].copy_from_slice(&header_crc.to_be_bytes());
            frame.extend(body);
            frame
        }

        fn server(
            scenario: Scenario,
            race_path: Option<PathBuf>,
        ) -> (u16, thread::JoinHandle<Vec<String>>) {
            server_with_model(scenario, race_path, "synthetic model")
        }

        fn server_with_model(
            scenario: Scenario,
            race_path: Option<PathBuf>,
            model: &'static str,
        ) -> (u16, thread::JoinHandle<Vec<String>>) {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let worker = thread::spawn(move || {
                let (tcp, _) = listener.accept().unwrap();
                tcp.set_read_timeout(Some(Duration::from_secs(4))).unwrap();
                tcp.set_write_timeout(Some(Duration::from_secs(4))).unwrap();
                let config = ServerConfig::builder_with_provider(Arc::new(
                    rustls::crypto::ring::default_provider(),
                ))
                .with_protocol_versions(&[&rustls::version::TLS13])
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(
                    vec![CertificateDer::from(CERT.to_vec())],
                    PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(KEY.to_vec())),
                )
                .unwrap();
                let mut ws = tungstenite::accept(StreamOwned::new(
                    ServerConnection::new(Arc::new(config)).unwrap(),
                    tcp,
                ))
                .unwrap();
                let mut urls = Vec::new();
                for stage in 0..5 {
                    let Ok(Message::Binary(request)) = ws.read() else {
                        break;
                    };
                    let body: Value = serde_json::from_slice(&request[10..]).unwrap();
                    assert_eq!(body["transactionId"], stage + 1);
                    urls.push(body["url"].as_str().unwrap().to_owned());
                    let code = if (matches!(scenario, Scenario::ParityRefusal) && stage == 0)
                        || (matches!(scenario, Scenario::RuntimeIdentityRefusal) && stage == 3)
                    {
                        -2
                    } else {
                        0
                    };
                    let data = match stage {
                        0 => json!({"sessionToken":SECRET}),
                        1..=3 => {
                            json!({"machineType":model, "firmware":{"package_version":"v1"},
                            "laserPower":20.0,"serial":SECRET})
                        }
                        _ => json!({"curMode":{"mode":"P_IDLE","subMode":"","taskId":SECRET},
                            "cpuTemp":36.0,"devTime":SECRET}),
                    };
                    let response = json!({"type":"response","transactionId":stage+1,
                        "code":code,"message":SECRET,"data":data});
                    ws.send(Message::binary(frame(&response))).unwrap();
                    if stage == 0 && matches!(scenario, Scenario::OutputRace) {
                        fs::write(race_path.as_ref().unwrap(), b"occupied").unwrap();
                    }
                    if code != 0 || (stage == 1 && matches!(scenario, Scenario::DropDuringIdle)) {
                        return urls;
                    }
                }
                let _ = ws
                    .get_mut()
                    .sock
                    .set_read_timeout(Some(Duration::from_millis(100)));
                if let Ok(Message::Binary(extra)) = ws.read() {
                    let body: Value = serde_json::from_slice(&extra[10..]).unwrap();
                    urls.push(body["url"].as_str().unwrap().to_owned());
                }
                urls
            });
            (port, worker)
        }

        fn run_scenario(
            scenario: Scenario,
        ) -> (
            Value,
            Vec<String>,
            (&'static str, &'static str, &'static str, i32),
        ) {
            let folder = PrivateFolder::new();
            let output = folder.0.join("evidence.json");
            let (port, server) = server(scenario, Some(output.clone()));
            let pin = format!("{:x}", Sha256::digest(CERT));
            let profile = folder.profile(port, pin);
            let result = run_paths(&profile, &output, FAST).unwrap();
            let urls = server.join().unwrap();
            let evidence = if output.exists() && !matches!(scenario, Scenario::OutputRace) {
                assert_eq!(
                    fs::metadata(&output).unwrap().permissions().mode() & 0o777,
                    0o600
                );
                let bytes = fs::read(&output).unwrap();
                let content = String::from_utf8(bytes).unwrap();
                assert!(!content.contains(SECRET));
                assert!(!content.contains(profile.to_string_lossy().as_ref()));
                assert!(!content.contains(output.to_string_lossy().as_ref()));
                serde_json::from_str(&content).unwrap()
            } else {
                Value::Null
            };
            if matches!(scenario, Scenario::OutputRace) {
                assert_eq!(fs::read(&output).unwrap(), b"occupied");
            }
            (evidence, urls, result)
        }

        #[test]
        fn success_uses_one_socket_five_requests_three_idle_periods_and_private_public_evidence() {
            let (evidence, urls, result) = run_scenario(Scenario::Success);
            assert_eq!(result, ("complete", "disconnect", "saved", 0));
            assert_eq!(
                urls,
                [
                    "/v1/user/parity",
                    "/v1/device/machineInfo",
                    "/v1/device/machineInfo",
                    "/v1/device/machineInfo",
                    "/v1/device/runtime-infos"
                ]
            );
            assert_eq!(evidence["idle_periods_completed"], 3);
            assert_eq!(
                evidence["admission_identity"]["machine_type"],
                "synthetic model"
            );
            assert_eq!(evidence["refreshed_identity"]["firmware"], "v1");
            assert_eq!(evidence["runtime"]["mode"], "P_IDLE");
            assert_eq!(evidence["cleanup"], "completed");
            assert_eq!(evidence["final_connection_state"], "disconnected");
        }

        #[test]
        fn refusal_or_peer_loss_stops_without_fallback_and_preserves_partial_public_state() {
            for (scenario, count) in [
                (Scenario::ParityRefusal, 1),
                (Scenario::RuntimeIdentityRefusal, 4),
                (Scenario::DropDuringIdle, 2),
            ] {
                let (evidence, urls, result) = run_scenario(scenario);
                assert_eq!(urls.len(), count);
                assert_eq!(result.0, "failed");
                let expected_phase = match scenario {
                    Scenario::ParityRefusal => "connect",
                    Scenario::RuntimeIdentityRefusal => "runtime",
                    Scenario::DropDuringIdle => {
                        // EOF may race with publication of the admission
                        // result; either first observed phase is valid.
                        assert!(matches!(result.1, "connect" | "idle_after_connect"));
                        result.1
                    }
                    _ => unreachable!(),
                };
                assert_eq!(result.1, expected_phase);
                assert_eq!(result.2, "saved");
                assert_eq!(evidence["status"], "failed");
                assert_eq!(evidence["cleanup"], "completed");
                assert_eq!(
                    evidence["admission_identity"].is_null(),
                    result.1 == "connect"
                );
                assert_eq!(evidence["runtime"], Value::Null);
                if count == 4 {
                    assert_eq!(evidence["refreshed_identity"]["firmware"], "v1");
                    assert_eq!(evidence["error"]["device_code"], -2);
                    assert_eq!(evidence["error"]["phase"], "identity");
                }
            }
        }

        #[test]
        fn deadline_cleans_up_and_output_race_reports_observed_success() {
            let folder = PrivateFolder::new();
            let output = folder.0.join("evidence.json");
            let (port, server) = server(Scenario::Success, None);
            let profile = folder.profile(port, format!("{:x}", Sha256::digest(CERT)));
            let tiny = Timing {
                idle: Duration::from_millis(400),
                total: Duration::from_millis(700),
                cleanup_reserve: Duration::from_millis(250),
                operation_reserve: Duration::from_millis(100),
            };
            let result = run_paths(&profile, &output, tiny).unwrap();
            assert_eq!(result.0, "failed");
            assert_eq!(result.2, "saved");
            let evidence: Value = serde_json::from_slice(&fs::read(&output).unwrap()).unwrap();
            assert_eq!(evidence["cleanup"], "completed");
            assert_eq!(evidence["runtime"], Value::Null);
            assert!(server.join().unwrap().len() <= 2);

            let (_evidence, urls, race) = run_scenario(Scenario::OutputRace);
            assert_eq!(urls.len(), 5);
            assert_eq!(race, ("complete", "disconnect", "failed", 1));
        }

        #[test]
        fn guest_mode_preserves_expected_identity_and_read_only_sequence() {
            for firmware in ["v1", "wrong-version"] {
                let folder = PrivateFolder::new();
                let output = folder.0.join("evidence.json");
                let (port, server) = server_with_model(Scenario::Success, None, "M1 Ultra");
                let input = folder.0.join("guest.json");
                let setup = json!({"ip":"127.0.0.1", "port":port,
                    "leaf_sha256":format!("{:x}", Sha256::digest(CERT)), "timezone":"Etc/UTC",
                    "expected_identity":{"machine_type":"M1 Ultra","laser_power":20.0,"firmware":firmware}});
                fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(&input)
                    .unwrap()
                    .write_all(setup.to_string().as_bytes())
                    .unwrap();
                let result = run_paths_mode(&input, &output, FAST, true).unwrap();
                let evidence_bytes = fs::read(&output).unwrap();
                let evidence: Value = serde_json::from_slice(&evidence_bytes).unwrap();
                let urls = server.join().unwrap();
                assert_eq!(evidence["cleanup"], "completed");
                assert!(!String::from_utf8(evidence_bytes).unwrap().contains(SECRET));
                if firmware == "v1" {
                    assert_eq!(result, ("complete", "disconnect", "saved", 0));
                    assert_eq!(urls.len(), 5);
                    assert_eq!(evidence["idle_periods_completed"], 3);
                } else {
                    assert_eq!(result.0, "failed");
                    assert_eq!(urls, ["/v1/user/parity", "/v1/device/machineInfo"]);
                    assert_eq!(evidence["error"]["kind"], "identity_mismatch");
                    assert_eq!(evidence["runtime"], Value::Null);
                }
            }
        }

        #[test]
        fn existing_output_rejects_before_network() {
            let folder = PrivateFolder::new();
            let output = folder.0.join("evidence.json");
            fs::write(&output, b"occupied").unwrap();
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            let profile = folder.profile(
                listener.local_addr().unwrap().port(),
                format!("{:x}", Sha256::digest(CERT)),
            );
            assert_eq!(
                run_paths(&profile, &output, FAST).unwrap_err(),
                "raw output already exists"
            );
            assert_eq!(
                listener.accept().unwrap_err().kind(),
                std::io::ErrorKind::WouldBlock
            );
            assert_eq!(fs::read(&output).unwrap(), b"occupied");
        }
    }
}
