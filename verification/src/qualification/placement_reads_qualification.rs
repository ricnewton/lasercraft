//! Private one-attempt guest placement observation. Run only after review.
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
        Ok((status, phase, saved, code)) => {
            println!("status={status} phase={phase} evidence={saved}");
            std::process::exit(code);
        }
        Err(category) => {
            eprintln!("placement qualification failed: {category}");
            std::process::exit(1);
        }
    }
}

#[cfg(target_os = "linux")]
mod unix {
    use super::private_qualification::{RawReservation, parse_pin, read_config};
    use lasercraft::{
        device::GuestProfileSetup,
        parity::Credentials,
        transport::{
            ConnectionInterrupt, PlacementEvidence, PlacementPhase, QualificationEndpoint, Stage,
            StageFailure, TwoStageCall, connect_retained_expected,
        },
    };
    use serde_json::{Value, json};
    use std::{
        env,
        fs::File,
        io::Read,
        net::SocketAddr,
        path::Path,
        time::{Duration, Instant, SystemTime, UNIX_EPOCH},
    };
    const TOTAL: Duration = Duration::from_secs(20);
    const CLEANUP_RESERVE: Duration = Duration::from_secs(2);
    // Six capped raw replies (admission identity, refreshed identity, four reads).
    // Parsing and reserializing JSON can expand short numeric lexemes: allow
    // 32 output bytes per input byte (above serde_json's finite-number spelling
    // bound), plus duplicated calibration strings and fixed projection overhead.
    // Compact JSON avoids indentation growth for nested replies.
    pub(super) const MAX_EVIDENCE_BYTES: usize = 32 * 6 * 65_545 + 2 * 1_024 + 16_384;

    pub fn run() -> Result<(&'static str, &'static str, &'static str, i32), &'static str> {
        let args: Vec<_> = env::args_os().skip(1).collect();
        if args.len() != 2 {
            return Err("expected private GUEST_INPUT and new OUTPUT paths");
        }
        run_paths(Path::new(&args[0]), Path::new(&args[1]), TOTAL)
    }
    fn timestamp() -> Result<u64, &'static str> {
        u64::try_from(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|_| "clock unavailable")?
                .as_millis(),
        )
        .map_err(|_| "clock out of range")
    }
    fn session_uuid() -> Result<String, &'static str> {
        let mut bytes = [0u8; 16];
        File::open("/dev/urandom")
            .and_then(|mut f| f.read_exact(&mut bytes))
            .map_err(|_| "random unavailable")?;
        bytes[6] = (bytes[6] & 0x0f) | 0x40;
        bytes[8] = (bytes[8] & 0x3f) | 0x80;
        let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        Ok(format!(
            "{}-{}-{}-{}-{}",
            &hex[..8],
            &hex[8..12],
            &hex[12..16],
            &hex[16..20],
            &hex[20..]
        ))
    }
    fn failure(f: StageFailure) -> Value {
        match f {
            StageFailure::DeviceCode(code) => json!({"kind":"device_code","code":code}),
            _ => json!({"kind":format!("{f:?}")}),
        }
    }
    fn phase(phase: PlacementPhase) -> &'static str {
        match phase {
            PlacementPhase::Identity => "identity",
            PlacementPhase::InstalledHead => "installed_head",
            PlacementPhase::AbsoluteHeadPosition => "absolute_head_position",
            PlacementPhase::LaserPointOne => "laser_point_one",
            PlacementPhase::LaserPointTwo => "laser_point_two",
        }
    }
    fn raw(evidence: &PlacementEvidence) -> Value {
        let entries: Vec<Value> = [
            PlacementPhase::InstalledHead,
            PlacementPhase::AbsoluteHeadPosition,
            PlacementPhase::LaserPointOne,
            PlacementPhase::LaserPointTwo,
        ]
        .into_iter()
        .filter_map(|p| {
            evidence
                .read(p)
                .and_then(|r| r.successful_reply())
                .map(|reply| {
                    let candidate = match p {
                        PlacementPhase::InstalledHead => {
                            json!(evidence.read(p).and_then(|r| r.installed_head()))
                        }
                        PlacementPhase::AbsoluteHeadPosition => {
                            json!(evidence.read(p).and_then(|r| r.absolute_position()))
                        }
                        _ => json!(evidence.read(p).and_then(|r| r.calibration_value())),
                    };
                    json!({"phase":phase(p), "transaction_id":reply.get("transactionId"),
                        "raw_reply":reply, "candidate":candidate})
                })
        })
        .collect();
        let complete = entries.len() == 4;
        let candidate_complete = complete
            && entries.iter().all(|entry| {
                let candidate = &entry["candidate"];
                if candidate.is_null() {
                    return false;
                }
                match entry["phase"].as_str() {
                    Some("installed_head") => {
                        ["driving", "drived", "driving_lock", "driving_error"]
                            .iter()
                            .all(|k| !candidate[*k].is_null())
                    }
                    Some("absolute_head_position") => {
                        ["x", "y", "z"].iter().all(|k| !candidate[*k].is_null())
                    }
                    _ => !candidate["candidate_xyz"].is_null(),
                }
            });
        json!({"refreshed_identity_raw":evidence.identity().map(|i| &i.reply),
            "reads":entries, "exchange_complete":complete,
            "candidate_complete":candidate_complete, "physical_qualification":"unassessed"})
    }
    pub(super) fn run_paths(
        input: &Path,
        output: &Path,
        total: Duration,
    ) -> Result<(&'static str, &'static str, &'static str, i32), &'static str> {
        if !input.is_absolute() || !output.is_absolute() {
            return Err("paths must be absolute");
        }
        let setup: GuestProfileSetup = read_config(input)?;
        if setup.port == 0
            || !setup.expected_identity.validate()
            || setup.expected_identity.machine_type != "M1 Ultra"
            || setup.expected_identity.laser_power != 20.0
            || !(1..=64).contains(&setup.timezone.len())
            || !setup
                .timezone
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"/_-+".contains(&b))
        {
            return Err("invalid guest configuration");
        }
        let pin = parse_pin(&setup.leaf_sha256)?;
        let endpoint = QualificationEndpoint {
            address: SocketAddr::new(setup.ip, setup.port),
            session_id: session_uuid()?,
            origin: "atomm://renderer".into(),
            leaf_sha256: pin,
        };
        let reservation = RawReservation::new(output)?;
        let observation_started_at_ms = timestamp()?;
        let began = Instant::now();
        let deadline = began.checked_add(total).ok_or("deadline overflow")?;
        let work_deadline = deadline
            .checked_sub(CLEANUP_RESERVE)
            .ok_or("invalid deadline")?;
        let interrupt = ConnectionInterrupt::new();
        let mut evidence = json!({"schema_version":1,
            "mode":"explicit_guest_placement_observation",
            "association":{"ip":setup.ip,"port":setup.port,
                "leaf_sha256":pin.iter().map(|byte| format!("{byte:02x}")).collect::<String>(),
                "expected_identity":setup.expected_identity},
            "observation_started_at_ms":observation_started_at_ms,
            "observation_completed_at_ms":null,
            "status":"failed", "phase":"admission", "admission_identity_raw":null,
            "placement":null, "error":null, "cleanup":"pending", "elapsed_ms":0});
        let mut status = "failed";
        let mut current_phase = "admission";
        let mut code = 1;
        if Instant::now() < work_deadline {
            let now = timestamp()?;
            let call = TwoStageCall {
                parity_timestamp_ms: now,
                parity_transaction_id: 1,
                identity_timestamp_ms: now.checked_add(1).ok_or("clock out of range")?,
                identity_transaction_id: 2,
                connect_timeout: Duration::from_secs(3),
                io_timeout: Duration::from_secs(3),
                overall_timeout: Duration::from_secs(8),
            };
            let accepted = Instant::now();
            match connect_retained_expected(
                &endpoint,
                Credentials {
                    user_id: "mk-guest",
                    user_key: "bWFrZWJsb2NrLXh0b29s",
                    timezone: &setup.timezone,
                    token: "",
                },
                call,
                accepted,
                &interrupt,
                Some(&setup.expected_identity),
            ) {
                Ok((mut session, admission_identity)) => {
                    evidence["admission_identity_raw"] = json!(admission_identity.reply);
                    current_phase = "identity";
                    if Instant::now() < work_deadline {
                        let placement_timestamp = timestamp()?;
                        let placement_accepted = Instant::now();
                        match session.read_placement(placement_timestamp, placement_accepted) {
                            Ok(result) => {
                                evidence["placement"] = raw(result.evidence());
                                status = "exchange_complete";
                                current_phase = "laser_point_two";
                                code = 0;
                            }
                            Err(error) => {
                                current_phase = phase(error.phase);
                                evidence["error"] = failure(error.failure);
                                evidence["placement"] = raw(error.partial_evidence());
                                if matches!(error.failure, StageFailure::DeviceCode(_)) {
                                    code = 2;
                                }
                            }
                        }
                    } else {
                        evidence["error"] = json!({"kind":"deadline_exceeded"});
                    }
                    drop(session); // Socket cleanup precedes evidence serialization and commit.
                }
                Err(error) => {
                    current_phase = match error.stage {
                        Stage::Parity => "parity",
                        Stage::Identity => "identity",
                    };
                    evidence["error"] = failure(error.failure);
                    if matches!(error.failure, StageFailure::DeviceCode(_)) {
                        code = 2;
                    }
                }
            }
        } else {
            evidence["error"] = json!({"kind":"deadline_exceeded"});
        }
        evidence["cleanup"] = json!("completed");
        evidence["observation_completed_at_ms"] = json!(timestamp()?);
        if Instant::now() > deadline {
            status = "failed";
            current_phase = "deadline";
            code = 1;
            evidence["error"] = json!({"kind":"deadline_exceeded"});
        }
        evidence["status"] = json!(status);
        evidence["phase"] = json!(current_phase);
        evidence["elapsed_ms"] =
            json!(u64::try_from(began.elapsed().as_millis()).unwrap_or(u64::MAX));
        let bytes = serde_json::to_vec(&evidence).map_err(|_| "evidence serialization failed")?;
        if bytes.len() > MAX_EVIDENCE_BYTES {
            return Err("evidence exceeds size limit");
        }
        let saved = reservation.commit(&bytes).is_ok();
        Ok((
            status,
            current_phase,
            if saved { "saved" } else { "failed" },
            if saved { code } else { 1 },
        ))
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::unix::run_paths;
    use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
    use serde_json::{Value, json};
    use sha2::{Digest, Sha256};
    use std::{
        fs,
        net::TcpListener,
        os::unix::fs::PermissionsExt,
        path::PathBuf,
        sync::Arc,
        thread,
        time::{Duration, SystemTime, UNIX_EPOCH},
    };
    use tungstenite::Message;
    const CERT: &[u8] = include_bytes!("../../../simulator/certs/localhost-cert.der");
    const KEY: &[u8] = include_bytes!("../../../simulator/certs/localhost-key.der");
    struct Dir(PathBuf);
    impl Dir {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "placement-evidence-{}-{}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn input(port: u16) -> Value {
        json!({"ip":"127.0.0.1","port":port,
            "leaf_sha256":format!("{:x}",Sha256::digest(CERT)),"timezone":"Europe/London",
            "expected_identity":{"machine_type":"M1 Ultra","laser_power":20.0,"firmware":"test-v1"}})
    }
    fn write(path: &std::path::Path, value: &Value) {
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
        frame_body(&serde_json::to_vec(&value).unwrap())
    }
    fn frame_body(body: &[u8]) -> Vec<u8> {
        assert!(body.len() <= u16::MAX as usize);
        let mut result = vec![0xba, 0xbe, 0, 0, 0, 4, 0, 0, 0, 0];
        result[3..5].copy_from_slice(&(body.len() as u16).to_be_bytes());
        result[6..8].copy_from_slice(&crc(body).to_be_bytes());
        let header_crc = crc(&result[..8]);
        result[8..10].copy_from_slice(&header_crc.to_be_bytes());
        result.extend_from_slice(body);
        result
    }
    fn peer(
        listener: TcpListener,
        fault_at: Option<u64>,
        race_output: Option<PathBuf>,
    ) -> thread::JoinHandle<Vec<Value>> {
        let race = race_output.is_some();
        let output = race_output.unwrap_or_default();
        thread::spawn(move || {
            let (tcp, _) = listener.accept().unwrap();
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
            let mut ws = tungstenite::accept(rustls::StreamOwned::new(conn, tcp)).unwrap();
            let mut requests = Vec::new();
            for id in 1..=7 {
                let Message::Binary(bytes) = ws.read().unwrap() else {
                    panic!("expected binary");
                };
                let request: Value = serde_json::from_slice(&bytes[10..]).unwrap();
                assert_eq!(request["transactionId"], id);
                requests.push(request);
                let data = match id {
                    1 => json!({"sessionToken":""}),
                    2 | 3 => json!({"machineType":"M1 Ultra","laserPower":20.0,
                        "firmware":{"package_version":"test-v1"},
                        "private": "I".repeat(20_000)}),
                    4 => json!({"private":format!("raw-canary{}", "H".repeat(59_900))}),
                    5 => json!({"X":"unsupported", "private":"P".repeat(59_900)}),
                    _ => json!({"value":"unknown", "private":"C".repeat(59_900)}),
                };
                let mut data = data;
                if fault_at == Some(0) && id >= 2 {
                    data.as_object_mut().unwrap().remove("private");
                    data["numeric_extension"] = serde_json::from_str::<Value>(&format!(
                        "[{}]",
                        vec!["1e15"; 4_000].join(",")
                    ))
                    .unwrap();
                }
                if race && id == 3 {
                    fs::write(&output, b"occupied").unwrap();
                }
                let code = if Some(id) == fault_at { 406 } else { 0 };
                let response = json!({"type":"response","transactionId":id,
                    "code":code,"message":"private-message-canary","data":data});
                let reply = if fault_at == Some(0) && id >= 2 {
                    // Keep short number lexemes on the wire: Value would normalize
                    // these before encoding and conceal the expansion regression.
                    let body = serde_json::to_string(&response)
                        .unwrap()
                        .replace("1000000000000000.0", "1e15");
                    frame_body(body.as_bytes())
                } else {
                    frame(response)
                };
                ws.send(Message::binary(reply)).unwrap();
                if code != 0 {
                    break;
                }
            }
            ws.get_mut()
                .sock
                .set_read_timeout(Some(Duration::from_millis(300)))
                .unwrap();
            assert!(ws.read().is_err());
            requests
        })
    }
    #[test]
    fn bounded_private_snapshot_supports_evidence_larger_than_config() {
        use super::private_qualification::{read_config, read_private_bytes};
        let dir = Dir::new();
        let path = dir.0.join("large-evidence.json");
        let bytes = serde_json::to_vec(&json!({"raw":"x".repeat(20_000)})).unwrap();
        fs::write(&path, &bytes).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(read_config::<Value>(&path).is_err());
        assert_eq!(
            read_private_bytes(&path, bytes.len() as u64).unwrap(),
            bytes
        );
        assert!(read_private_bytes(&path, bytes.len() as u64 - 1).is_err());
        assert!(read_private_bytes(&path, 0).is_err());
        assert!(read_private_bytes(&path, u64::MAX).is_err());
        let link = dir.0.join("evidence-link.json");
        std::os::unix::fs::symlink(&path, &link).unwrap();
        assert!(read_private_bytes(&link, 30_000).is_err());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(read_private_bytes(&path, 30_000).is_err());
    }

    #[test]
    fn guest_harness_saves_private_raw_observations_after_cleanup() {
        let dir = Dir::new();
        let config = dir.0.join("guest.json");
        let output = dir.0.join("result.json");
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        write(&config, &input(port));
        let peer = peer(listener, None, None);
        let outcome = run_paths(&config, &output, Duration::from_secs(20)).unwrap();
        assert_eq!(
            outcome,
            ("exchange_complete", "laser_point_two", "saved", 0)
        );
        let requests = peer.join().unwrap();
        assert_eq!(requests.len(), 7);
        let bytes = fs::read(&output).unwrap();
        assert!(bytes.len() > 262_144);
        assert!(bytes.len() <= super::unix::MAX_EVIDENCE_BYTES);
        assert_eq!(
            fs::metadata(&output).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let value: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(value["schema_version"], 1);
        assert_eq!(
            value["association"],
            json!({
                "ip":"127.0.0.1", "port":port,
                "leaf_sha256":format!("{:x}",Sha256::digest(CERT)),
                "expected_identity":input(port)["expected_identity"]
            })
        );
        let started = value["observation_started_at_ms"].as_u64().unwrap();
        let completed = value["observation_completed_at_ms"].as_u64().unwrap();
        assert!(started > 0 && started <= completed);
        assert!(
            completed
                <= SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_millis() as u64
        );
        assert_eq!(value["cleanup"], "completed");
        assert_eq!(value["placement"]["exchange_complete"], true);
        assert_eq!(value["placement"]["candidate_complete"], false);
        assert!(String::from_utf8(bytes).unwrap().contains("raw-canary"));
    }
    #[test]
    fn numeric_reply_expansion_retains_all_six_raw_observations() {
        let dir = Dir::new();
        let config = dir.0.join("guest.json");
        let output = dir.0.join("numeric.json");
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        write(&config, &input(listener.local_addr().unwrap().port()));
        let server = peer(listener, Some(0), None);
        assert_eq!(
            run_paths(&config, &output, Duration::from_secs(20)).unwrap(),
            ("exchange_complete", "laser_point_two", "saved", 0)
        );
        assert_eq!(server.join().unwrap().len(), 7);
        let bytes = fs::read(output).unwrap();
        assert!(bytes.len() > 6 * 65_545 + 2 * 1_024 + 16_384);
        assert!(bytes.len() <= super::unix::MAX_EVIDENCE_BYTES);
        let value: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(value["placement"]["reads"].as_array().unwrap().len(), 4);
    }
    #[test]
    fn partial_failure_and_output_race_preserve_private_evidence_or_existing_file() {
        let dir = Dir::new();
        let config = dir.0.join("guest.json");
        let output = dir.0.join("partial.json");
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        write(&config, &input(listener.local_addr().unwrap().port()));
        let server = peer(listener, Some(6), None);
        assert_eq!(
            run_paths(&config, &output, Duration::from_secs(20)).unwrap(),
            ("failed", "laser_point_one", "saved", 2)
        );
        assert_eq!(server.join().unwrap().len(), 6);
        let bytes = fs::read(&output).unwrap();
        let evidence: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(evidence["cleanup"], "completed");
        assert_eq!(evidence["error"]["code"], 406);
        assert_eq!(evidence["placement"]["exchange_complete"], false);
        assert_eq!(evidence["placement"]["reads"].as_array().unwrap().len(), 2);
        assert!(String::from_utf8(bytes).unwrap().contains("raw-canary"));

        let output = dir.0.join("race.json");
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        write(&config, &input(listener.local_addr().unwrap().port()));
        let server = peer(listener, None, Some(output.clone()));
        assert_eq!(
            run_paths(&config, &output, Duration::from_secs(20)).unwrap(),
            ("exchange_complete", "laser_point_two", "failed", 1)
        );
        assert_eq!(server.join().unwrap().len(), 7);
        assert_eq!(fs::read(&output).unwrap(), b"occupied");
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 3);
    }
    #[test]
    fn strict_input_and_existing_output_fail_before_network() {
        let dir = Dir::new();
        let config = dir.0.join("guest.json");
        let output = dir.0.join("result.json");
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let mut value = input(listener.local_addr().unwrap().port());
        value["expected_identity"] = Value::Null;
        write(&config, &value);
        assert!(run_paths(&config, &output, Duration::from_secs(20)).is_err());
        write(&config, &input(listener.local_addr().unwrap().port()));
        fs::write(&output, b"existing").unwrap();
        assert_eq!(
            run_paths(&config, &output, Duration::from_secs(20)).err(),
            Some("raw output already exists")
        );
        assert_eq!(fs::read(&output).unwrap(), b"existing");
        assert_eq!(
            listener.accept().err().unwrap().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }
}
