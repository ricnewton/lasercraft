//! Private one-attempt guest accessory-settings observation. Run only after review.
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
            eprintln!("accessory settings qualification failed: {category}");
            std::process::exit(1);
        }
    }
}

#[cfg(target_os = "linux")]
mod unix {
    use super::private_qualification::{RawReservation, parse_pin, read_config};
    use lasercraft::{
        accessory_settings::AccessorySettings,
        device::GuestProfileSetup,
        parity::Credentials,
        transport::{
            ConnectionInterrupt, QualificationEndpoint, SettingsEvidence, SettingsPhase, Stage,
            StageFailure, TwoStageCall, connect_retained_expected,
        },
    };
    use serde_json::{Value, json};
    use sha2::{Digest, Sha256};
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
    const MAX_EVIDENCE_BYTES: usize = 32 * 4 * 65_545 + 16_384;

    pub fn run() -> Result<(&'static str, &'static str, &'static str, i32), &'static str> {
        let args: Vec<_> = env::args_os().skip(1).collect();
        if args.len() != 2 {
            return Err("expected private GUEST_INPUT and new OUTPUT paths");
        }
        run_paths(Path::new(&args[0]), Path::new(&args[1]))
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
    fn phase(p: SettingsPhase) -> &'static str {
        match p {
            SettingsPhase::Identity => "identity",
            SettingsPhase::Configs => "configs",
            SettingsPhase::State => "state",
        }
    }
    fn private_reply(reply: &Value) -> Value {
        let digest = serde_json::to_vec(reply)
            .ok()
            .map(|bytes| format!("{:x}", Sha256::digest(bytes)));
        json!({"transaction_id":reply.get("transactionId"),
            "raw_reply_sha256":digest,"raw_reply":reply})
    }
    fn completion(projection: &AccessorySettings) -> (bool, bool) {
        let observation_complete =
            projection.complete_head_air_levels && projection.v2_source_predicate.is_some();
        let legacy_candidate_complete =
            observation_complete && projection.v2_source_predicate == Some(false);
        (observation_complete, legacy_candidate_complete)
    }
    fn raw(evidence: &SettingsEvidence) -> Value {
        let identity = evidence.identity().map(|r| private_reply(&r.reply));
        let reads: Vec<Value> = [SettingsPhase::Configs, SettingsPhase::State]
            .into_iter()
            .filter_map(|p| {
                evidence
                    .read(p)
                    .and_then(|r| r.successful_reply())
                    .map(|reply| json!({"phase":phase(p), "reply":private_reply(reply)}))
            })
            .collect();
        let projection = evidence.projection();
        let (observation_complete, candidate_complete) = projection
            .as_ref()
            .map(completion)
            .unwrap_or((false, false));
        json!({"identity":identity,"reads":reads,"projection":projection,
            "exchange_complete":identity.is_some() && reads.len()==2,
            "observation_complete":observation_complete,
            "legacy_candidate_complete":candidate_complete,
            "physical_qualification":"unassessed"})
    }

    fn run_paths(
        input: &Path,
        output: &Path,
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
        let started_at_ms = timestamp()?;
        let began = Instant::now();
        let deadline = began.checked_add(TOTAL).ok_or("deadline overflow")?;
        let work_deadline = deadline
            .checked_sub(CLEANUP_RESERVE)
            .ok_or("invalid deadline")?;
        let interrupt = ConnectionInterrupt::new();
        let mut evidence = json!({"schema_version":1,"mode":"explicit_guest_accessory_settings_observation",
            "association":{"ip":setup.ip,"port":setup.port,"session_id":endpoint.session_id,
                "leaf_sha256":pin.iter().map(|b| format!("{b:02x}")).collect::<String>(),
                "expected_identity":setup.expected_identity},
            "observation_started_at_ms":started_at_ms,"observation_completed_at_ms":null,
            "status":"failed","phase":"admission","admission_identity":null,
            "settings":null,"error":null,"cleanup":"pending","elapsed_ms":0});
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
            match connect_retained_expected(
                &endpoint,
                Credentials {
                    user_id: "mk-guest",
                    user_key: "bWFrZWJsb2NrLXh0b29s",
                    timezone: &setup.timezone,
                    token: "",
                },
                call,
                Instant::now(),
                &interrupt,
                Some(&setup.expected_identity),
            ) {
                Ok((mut session, admission_identity)) => {
                    evidence["admission_identity"] = private_reply(&admission_identity.reply);
                    current_phase = "identity";
                    if Instant::now() < work_deadline {
                        let read_timestamp = timestamp()?;
                        evidence["read_started_at_ms"] = json!(read_timestamp);
                        match session.read_accessory_settings(read_timestamp, Instant::now()) {
                            Ok(result) => {
                                evidence["settings"] = raw(result.evidence());
                                status = if evidence["settings"]["observation_complete"] == true {
                                    "exchange_complete"
                                } else {
                                    "incomplete_observation"
                                };
                                current_phase = "state";
                                code = if status == "exchange_complete" { 0 } else { 2 };
                            }
                            Err(error) => {
                                current_phase = phase(error.phase);
                                evidence["error"] = failure(error.failure);
                                evidence["settings"] = raw(error.partial_evidence());
                                if matches!(error.failure, StageFailure::DeviceCode(_)) {
                                    code = 2;
                                }
                            }
                        }
                        evidence["read_completed_at_ms"] = json!(timestamp()?);
                    } else {
                        evidence["error"] = json!({"kind":"deadline_exceeded"});
                    }
                    drop(session);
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
    #[cfg(test)]
    mod tests {
        use super::completion;
        use lasercraft::accessory_settings::project_settings;
        use serde_json::json;

        #[test]
        fn writer_completion_accepts_observed_absent_v2_key_but_not_missing_container() {
            let configs = json!({"airassistCut":4.0,"airassistGrave":1e0});
            let state = json!({"state":"on"});
            let absent =
                project_settings(&json!({"firmware":{"accessories":{}}}), &configs, &state);
            assert_eq!(completion(&absent), (true, true));
            let missing = project_settings(&json!({"firmware":{}}), &configs, &state);
            assert_eq!(completion(&missing), (false, false));
            let malformed =
                project_settings(&json!({"firmware":{"accessories":null}}), &configs, &state);
            assert_eq!(completion(&malformed), (false, false));
            let v2 = project_settings(
                &json!({"firmware":{"accessories":{"airassistV2_app":{}}}}),
                &configs,
                &state,
            );
            assert_eq!(completion(&v2), (true, false));
            let bad_level = project_settings(
                &json!({"firmware":{"accessories":{}}}),
                &json!({"airassistCut":"4","airassistGrave":1}),
                &state,
            );
            assert_eq!(completion(&bad_level), (false, false));
        }
    }
}
