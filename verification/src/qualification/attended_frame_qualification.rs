//! Bounded headless frame-and-Stop harness. `inspect` is offline only.
//! `run` requires an explicit private guest profile and local attended review.
//! This harness does not claim physical framing qualification or verified rest.
#![cfg(unix)]

use lasercraft_verification::support::private_qualification;

use lasercraft::{
    device::{ConnectionState, GuestProfileSetup, IdentityState, RuntimeSnapshot},
    frame_attempt::{FrameAttemptSnapshot, FrameAttemptStage, FrameCandidateSummary},
    frame_job::prepare_frame_job,
    frame_position::{FramePositionSnapshot, FramePositionState},
    framing::{FramePlanInput, prepare_frame_plan},
    identity::ExpectedIdentity,
    model::{Document, Shape},
    session::{LocalPhysicalUploadChecks, SessionHandle},
    upload::{FrameOutcome, FramePhase},
};
use private_qualification::{RawReservation, read_config};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    env,
    io::{self, Write},
    os::fd::RawFd,
    path::Path,
    thread,
    time::{Duration, Instant},
};

const POSITION_WAIT: Duration = Duration::from_secs(30);
const IDENTITY_WAIT: Duration = Duration::from_secs(30);
const FRAME_WAIT: Duration = Duration::from_secs(120);
const STOP_WAIT: Duration = Duration::from_secs(20);
const PERMIT_LIFETIME: Duration = Duration::from_secs(120);
const POLL: Duration = Duration::from_millis(100);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RunConfig {
    guest: GuestProfileSetup,
    speed_mm_s: u16,
    expected_runtime_mode: String,
    expected_runtime_sub_mode: Option<String>,
    physical: PhysicalReadiness,
}

#[derive(Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct PhysicalReadiness {
    known_origin_and_homing: String,
    unchanged_setup_and_accessories: bool,
    baseplate_and_riser_ready: bool,
    extraction_ready: bool,
    independent_stop_access_ready: bool,
    complete_commanded_travel_reviewed: bool,
    full_frame_area_and_clamps_clear: bool,
    key_and_cover_ready: bool,
    independent_stop_method: String,
    exclusive_job_ownership: bool,
    current_operator_attendance: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InspectArgs {
    speed_mm_s: u16,
    return_xy_mm: [f64; 2],
}

#[derive(serde::Serialize)]
struct Receipt<'a> {
    result: &'static str,
    setup_sha256: &'a str,
    candidate: &'a FrameCandidateSummary,
    position: &'a FramePositionSnapshot,
    initial_attempt: &'a FrameAttemptSnapshot,
    latest_attempt: &'a FrameAttemptSnapshot,
    stop_requested: bool,
    stop_command_accepted: bool,
    transfer_cancelled: bool,
    stop_acknowledged: bool,
    /// The last Stop (and transfer cancel) the owner refused before sending
    /// anything. A Stop that was sent but never answered shows in the
    /// attempt's outcome instead.
    stop_refused_before_send: Option<&'a str>,
    operator_confirmed_rest: bool,
    cleanup: &'a str,
    note: &'static str,
}

fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn protocol_stop_acknowledged(stage: FrameAttemptStage, outcome: Option<FrameOutcome>) -> bool {
    stage == FrameAttemptStage::Terminal
        && outcome == Some(FrameOutcome::StopAcknowledgedExecutionUnverified)
}

fn active_attempt_error(attempt_id: u64, stop_method: &str, reason: &str) -> String {
    let message = format!(
        "frame attempt {attempt_id} may still be active; if motion is ongoing, use the independent Stop method `{stop_method}`. {reason}"
    );
    eprintln!("{message}");
    message
}

fn square_document() -> Document {
    let mut document = Document::default();
    document.shapes.push(Shape::Rectangle {
        reflection: Default::default(),
        corners: Default::default(),
        transform: Default::default(),
        id: 1,
        x: 50.0,
        y: 50.0,
        width: 10.0,
        height: 10.0,
    });
    document
}

fn inspect(args: InspectArgs) -> Result<(), String> {
    let document = square_document();
    let plan = prepare_frame_plan(
        &document,
        FramePlanInput {
            document_id: "offline-square-inspection",
            revision: 0,
            selected_ids: &[1],
            speed_mm_s: args.speed_mm_s,
            return_xy_mm: args.return_xy_mm,
            position_observation_sha256: &"0".repeat(64),
            position_observed_at_ms: 1,
            connection_epoch: 1,
        },
    )
    .map_err(|error| error.to_string())?;
    let job = prepare_frame_job(&plan).map_err(|error| error.to_string())?;
    let output = json!({
        "mode": "offline_inspection_only",
        "observation_note": "placeholder metadata only; not a machine observation",
        "bounds_mm": plan.bounds(),
        "corners_mm": plan.corners(),
        "speed_mm_s": plan.speed_mm_s(),
        "power": job.power(),
        "cycle_count": job.cycle_count(),
        "return_xy_mm": plan.return_xy_mm(),
        "plan_sha256": job.plan_sha256(),
        "gcode_sha256": job.gcode_sha256(),
        "max_coordinate_error_mm": job.max_coordinate_error_mm(),
        "gcode": String::from_utf8(job.gcode_bytes().to_vec()).map_err(|_| "frame output is not UTF-8")?
    });
    println!(
        "{}",
        serde_json::to_string_pretty(&output).map_err(|e| e.to_string())?
    );
    Ok(())
}

fn action(handle: &SessionHandle, name: &str, arguments: Value) -> Result<Value, String> {
    let reply = handle.action(name, arguments, false);
    reply.result.ok_or_else(|| {
        format!(
            "{name}: {}: {}",
            reply.code.unwrap_or_default(),
            reply.error.unwrap_or_default()
        )
    })
}

fn validate_run_config(config: &RunConfig) -> Result<(), String> {
    if !(80..=180).contains(&config.speed_mm_s) {
        return Err("speed_mm_s must be explicitly set from 80 through 180".into());
    }
    if config.expected_runtime_mode.is_empty() || config.expected_runtime_mode.len() > 80 {
        return Err("expected runtime mode must be explicit and bounded".into());
    }
    let physical = &config.physical;
    if physical.known_origin_and_homing.trim().is_empty()
        || physical.known_origin_and_homing.len() > 512
        || !physical.unchanged_setup_and_accessories
        || !physical.baseplate_and_riser_ready
        || !physical.extraction_ready
        || !physical.independent_stop_access_ready
        || !physical.complete_commanded_travel_reviewed
        || !physical.full_frame_area_and_clamps_clear
        || !physical.key_and_cover_ready
        || physical.independent_stop_method.trim().is_empty()
        || physical.independent_stop_method.len() > 512
        || !physical.exclusive_job_ownership
        || !physical.current_operator_attendance
    {
        return Err("operator physical-readiness attestations are incomplete".into());
    }
    Ok(())
}

fn physical_checks(physical: &PhysicalReadiness) -> LocalPhysicalUploadChecks {
    LocalPhysicalUploadChecks {
        unchanged_setup: physical.unchanged_setup_and_accessories,
        attended: physical.current_operator_attendance,
        cover_and_key: physical.key_and_cover_ready,
        baseplate_and_riser: physical.baseplate_and_riser_ready,
        extraction: physical.extraction_ready,
        stop_access: physical.independent_stop_access_ready,
    }
}

fn pause(deadline: Instant, interval: Duration) -> Result<(), String> {
    if Instant::now() >= deadline {
        return Err("bounded wait expired".into());
    }
    thread::sleep(interval.min(deadline.saturating_duration_since(Instant::now())));
    Ok(())
}

fn wait_connected(handle: &SessionHandle, deadline: Instant) -> Result<u64, String> {
    loop {
        let connection = handle.device_connection_snapshot();
        match connection.state {
            ConnectionState::Connected => return Ok(connection.epoch),
            ConnectionState::Connecting => pause(deadline, POLL)?,
            _ => return Err(format!("connection failed: {:?}", connection.last_error)),
        }
    }
}

fn wait_identity_runtime(
    handle: &SessionHandle,
    expected: &ExpectedIdentity,
    expected_mode: &str,
    expected_sub_mode: Option<&str>,
    epoch: u64,
    deadline: Instant,
) -> Result<RuntimeSnapshot, String> {
    let started = Instant::now();
    while started.elapsed() < IDENTITY_WAIT {
        let connection = handle.device_connection_snapshot();
        if connection.state != ConnectionState::Connected || connection.epoch != epoch {
            return Err("connection changed during identity/runtime review".into());
        }
        let identity = handle.device_identity_snapshot();
        if identity.state == IdentityState::Failed {
            return Err(format!("identity read failed: {:?}", identity.last_error));
        }
        if identity.state == IdentityState::Succeeded {
            let observed = identity
                .last_success
                .as_ref()
                .ok_or("identity snapshot omitted its observation")?;
            if !expected.matches(&observed.identity) {
                return Err("device identity differs from explicit expected identity".into());
            }
            let pending = handle
                .refresh_runtime_connected(epoch)
                .map_err(|error| format!("{}: {}", error.code, error.message))?;
            let attempt = pending
                .attempt_id
                .ok_or("runtime read attempt ID is unavailable")?;
            loop {
                let connection = handle.device_connection_snapshot();
                if connection.state != ConnectionState::Connected || connection.epoch != epoch {
                    return Err("connection changed during runtime observation".into());
                }
                let runtime = handle.device_runtime_snapshot();
                if runtime.attempt_id != Some(attempt) {
                    return Err("runtime observation attempt changed".into());
                }
                match runtime.state {
                    IdentityState::Succeeded => {
                        let observed = runtime
                            .last_success
                            .as_ref()
                            .ok_or("runtime snapshot omitted its observation")?;
                        if !expected.matches(&observed.identity)
                            || observed.runtime.mode.as_deref() != Some(expected_mode)
                            || observed.runtime.sub_mode.as_deref() != expected_sub_mode
                        {
                            return Err(
                                "runtime mode or identity differs from reviewed values".into()
                            );
                        }
                        return Ok(runtime);
                    }
                    IdentityState::Pending => pause(deadline, POLL)?,
                    _ => return Err(format!("runtime read failed: {:?}", runtime.last_error)),
                }
            }
        }
        pause(deadline, POLL)?;
    }
    Err("bounded identity read wait expired".into())
}

fn wait_position(
    handle: &SessionHandle,
    epoch: u64,
    deadline: Instant,
) -> Result<FramePositionSnapshot, String> {
    let pending = handle
        .refresh_frame_position(epoch)
        .map_err(|error| format!("{}: {}", error.code, error.message))?;
    let attempt = pending
        .attempt_id
        .ok_or("position read attempt ID is unavailable")?;
    loop {
        let connection = handle.device_connection_snapshot();
        if connection.state != ConnectionState::Connected || connection.epoch != epoch {
            return Err("connection changed during position observation".into());
        }
        let snapshot = handle.frame_position_status();
        if snapshot.attempt_id != Some(attempt) {
            return Err("position observation attempt changed".into());
        }
        match snapshot.state {
            FramePositionState::Available => {
                let observation = snapshot
                    .observation
                    .as_ref()
                    .ok_or("position result omitted its observation")?;
                if !observation.fresh
                    || !observation.current_binding
                    || observation.connection_epoch != epoch
                {
                    return Err("position observation is stale or has a changed binding".into());
                }
                return Ok(snapshot);
            }
            FramePositionState::Pending => pause(deadline, POLL)?,
            FramePositionState::Failed | FramePositionState::Absent => {
                return Err(format!("position read failed: {:?}", snapshot.last_error));
            }
        }
    }
}

fn terminal_token(prompt: &str, expected: &str, timeout: Duration) -> Result<(), String> {
    if unsafe { libc::isatty(libc::STDIN_FILENO) } != 1 {
        return Err("run requires an interactive terminal".into());
    }
    if unsafe { libc::tcflush(libc::STDIN_FILENO, libc::TCIFLUSH) } != 0 {
        return Err("could not flush stale terminal input".into());
    }
    print!("{prompt}");
    io::stdout().flush().map_err(|error| error.to_string())?;
    let deadline = Instant::now() + timeout;
    let mut line = Vec::with_capacity(expected.len() + 1);
    loop {
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .ok_or("operator confirmation timed out")?;
        if let Some(value) = poll_line(libc::STDIN_FILENO, &mut line, remaining)? {
            if value == expected {
                return Ok(());
            }
            return Err("operator confirmation did not match".into());
        }
    }
}

fn poll_line(fd: RawFd, line: &mut Vec<u8>, timeout: Duration) -> Result<Option<String>, String> {
    let millis = timeout.as_millis().min(250).try_into().unwrap_or(250);
    let mut descriptor = libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    let ready = unsafe { libc::poll(&mut descriptor, 1, millis) };
    if ready < 0 {
        return Err("terminal poll failed".into());
    }
    if ready == 0 {
        return Ok(None);
    }
    let mut byte = 0u8;
    let count = unsafe { libc::read(fd, (&mut byte as *mut u8).cast(), 1) };
    if count != 1 {
        return Err("terminal input closed".into());
    }
    if byte == b'\n' {
        if line.last() == Some(&b'\r') {
            line.pop();
        }
        return String::from_utf8(std::mem::take(line))
            .map(Some)
            .map_err(|_| "terminal input was not UTF-8".into());
    }
    if line.len() >= 512 {
        return Err("terminal line exceeds size limit".into());
    }
    line.push(byte);
    Ok(None)
}

fn run(config: RunConfig, setup_hash: String, output: Option<&Path>) -> Result<(), String> {
    validate_run_config(&config)?;
    let reservation = output
        .map(RawReservation::new)
        .transpose()
        .map_err(str::to_owned)?;
    let mut capture_receipt = None;
    let identity = config.guest.expected_identity.clone();
    let handle_owner = lasercraft::session::SessionOwner::new().map_err(|e| e.to_string())?;
    let handle = handle_owner.client();
    let result = run_attended(
        &handle,
        &config,
        &identity,
        &setup_hash,
        reservation.is_some(),
        &mut capture_receipt,
    );
    let cleanup = handle_owner.shutdown(lasercraft::session::SHUTDOWN_LIMIT);
    if let Err(error) = cleanup {
        eprintln!("session owner cleanup failed: {error:?}");
    }
    if let (Some(reservation), Some(receipt)) = (reservation, capture_receipt) {
        let report = receipt
            .wait_timeout(Duration::from_secs(3))
            .map_err(|_| "frame private evidence unavailable after owner shutdown")?;
        let bytes = report
            .to_bounded_json()
            .map_err(|_| "frame private evidence encoding exceeded its cap")?;
        reservation.commit(&bytes).map_err(str::to_owned)?;
        eprintln!(
            "Private frame evidence saved: {} records, incomplete={}, SHA-256 {}",
            report.records.len(),
            report.evidence_incomplete,
            hash(&bytes)
        );
    }
    result
}

fn run_attended(
    handle: &SessionHandle,
    config: &RunConfig,
    expected_identity: &ExpectedIdentity,
    setup_hash: &str,
    capture_requested: bool,
    capture_receipt: &mut Option<lasercraft::private_frame_evidence::PrivateFrameReceipt>,
) -> Result<(), String> {
    let initial_epoch = handle.device_connection_snapshot().epoch;
    let guest = &config.guest;
    action(
        handle,
        "configure_guest_device",
        json!({
            "ip": guest.ip,
            "port": guest.port,
            "leaf_sha256": &guest.leaf_sha256,
            "timezone": &guest.timezone,
            "expected_identity": expected_identity,
            "expected_connection_epoch": initial_epoch
        }),
    )?;
    action(handle, "connect_device", json!({}))?;
    let connect_deadline = Instant::now() + IDENTITY_WAIT;
    let epoch = wait_connected(handle, connect_deadline)?;
    let _runtime = wait_identity_runtime(
        handle,
        expected_identity,
        &config.expected_runtime_mode,
        config.expected_runtime_sub_mode.as_deref(),
        epoch,
        Instant::now() + IDENTITY_WAIT,
    )?;

    // One trusted position refresh on the same retained owner; no retry or reconnect.
    let position = wait_position(handle, epoch, Instant::now() + POSITION_WAIT)?;
    let observation = position
        .observation
        .as_ref()
        .ok_or("position result omitted its observation")?;

    let shape_id = handle.add_rectangle(50.0, 50.0, 10.0, 10.0)?;
    let metadata = handle.metadata();
    let selected_ids = [shape_id];
    let candidate = handle
        .prepare_observed_frame_candidate(
            &metadata.document_id,
            metadata.revision,
            &selected_ids,
            config.speed_mm_s,
            &observation.observation_id,
            epoch,
        )
        .map_err(|error| format!("{}: {}", error.code, error.message))?;
    let document = handle.document();
    let plan = prepare_frame_plan(
        &document,
        FramePlanInput {
            document_id: &metadata.document_id,
            revision: metadata.revision,
            selected_ids: &selected_ids,
            speed_mm_s: config.speed_mm_s,
            return_xy_mm: observation.xy_mm,
            position_observation_sha256: &observation.parsed_response_sha256,
            position_observed_at_ms: observation.observed_at_ms,
            connection_epoch: epoch,
        },
    )
    .map_err(|error| error.to_string())?;
    let job = prepare_frame_job(&plan).map_err(|error| error.to_string())?;
    if candidate.plan_sha256 != plan.plan_sha256()
        || candidate.gcode_sha256 != job.gcode_sha256()
        || candidate.position_observation_id.as_deref() != Some(&observation.observation_id)
    {
        return Err("candidate does not match retained observation and offline rendering".into());
    }
    let preview = json!({
        "mode": "attended_frame_candidate_review",
        "candidate": &candidate,
        "position_observation": observation,
        "physical_readiness_attestation": &config.physical,
        "power": job.power(),
        "cycle_count": job.cycle_count(),
        "native_template_approach": ["G0 F9600", "M4 S0", "G90", "G0 Z0", "G0XminYmin", "G0Z0.000", "G0XminYmin"],
        "corners_mm": plan.corners(),
        "return_xy_mm": plan.return_xy_mm(),
        "gcode": String::from_utf8(job.gcode_bytes().to_vec()).map_err(|_| "frame output is not UTF-8")?,
        "physical_sequence_verified": false,
        "qualification_note": "review preview only; no verified homing, units, physical alignment, firmware execution or rest"
    });
    println!(
        "{}",
        serde_json::to_string_pretty(&preview).map_err(|error| error.to_string())?
    );
    let token = format!(
        "FRAME {} {}",
        candidate.candidate_id, candidate.gcode_sha256
    );
    terminal_token(
        &format!("After physical checks, type `{token}` to arm exactly this candidate: "),
        &token,
        Duration::from_secs(120),
    )?;

    // Recheck the explicit physical facts and retained epoch immediately before local arming.
    validate_run_config(config)?;
    let connection = handle.device_connection_snapshot();
    if connection.state != ConnectionState::Connected || connection.epoch != epoch {
        return Err(format!(
            "connection changed before frame arm: {}",
            serde_json::to_string(&connection).map_err(|error| error.to_string())?
        ));
    }
    let metadata = handle.metadata();
    if metadata.document_id != candidate.document_id || metadata.revision != candidate.revision {
        return Err("document changed after frame candidate review".into());
    }
    // Mint the actual local review only after the exact-candidate terminal
    // confirmation. This does not refresh the original runtime or position.
    let review = handle
        .review_frame_physical_now(
            &candidate.candidate_id,
            epoch,
            setup_hash,
            physical_checks(&config.physical),
            config.physical.complete_commanded_travel_reviewed,
        )
        .map_err(|error| format!("{}: {}", error.code, error.message))?;
    if capture_requested {
        *capture_receipt = Some(
            handle
                .arm_reviewed_frame_captured(review, PERMIT_LIFETIME)
                .map_err(|error| format!("{}: {}", error.code, error.message))?,
        );
    } else {
        handle
            .arm_reviewed_frame(review, PERMIT_LIFETIME)
            .map_err(|error| format!("{}: {}", error.code, error.message))?;
    }
    let initial = handle
        .begin_frame(
            &candidate.candidate_id,
            &metadata.document_id,
            metadata.revision,
            epoch,
        )
        .map_err(|error| format!("{}: {}", error.code, error.message))?;
    eprintln!(
        "Frame attempt {} accepted on epoch {}. Type `STOP {}` to request Stop once configuration is pending. A deadline also requests Stop once; neither ACK nor terminal state proves physical rest.",
        initial.attempt_id, initial.connection_epoch, initial.attempt_id
    );
    let run_deadline = Instant::now() + FRAME_WAIT;
    let mut stop_requested = false;
    let mut stop_command_accepted = false;
    let mut transfer_cancelled = false;
    let mut stop_refusal: Option<String> = None;
    let mut line = Vec::with_capacity(64);
    let mut latest = handle.frame_status().ok_or_else(|| {
        active_attempt_error(
            initial.attempt_id,
            &config.physical.independent_stop_method,
            "frame attempt snapshot is unavailable; outcome unknown",
        )
    })?;
    let mut terminal_deadline = None;
    let mut last_progress_key: Option<(
        FrameAttemptStage,
        Option<FramePhase>,
        Option<FrameOutcome>,
    )> = None;
    loop {
        if latest.attempt_id != initial.attempt_id
            || latest.connection_epoch != epoch
            || latest.candidate.candidate_id != candidate.candidate_id
        {
            return Err(active_attempt_error(
                initial.attempt_id,
                &config.physical.independent_stop_method,
                "frame attempt identity changed while observing",
            ));
        }
        let progress_key = (
            latest.stage,
            latest.progress.as_ref().map(|progress| progress.phase),
            latest
                .progress
                .as_ref()
                .and_then(|progress| progress.outcome),
        );
        if last_progress_key != Some(progress_key) {
            if let Some(progress) = &latest.progress {
                eprintln!(
                    "frame attempt {} stage={:?} phase={:?} outcome={:?} sent_bytes={} covered_bytes={} config_ack_observed={} stop_requested={}",
                    latest.attempt_id,
                    latest.stage,
                    progress.phase,
                    progress.outcome,
                    progress.sent_bytes,
                    progress.covered_bytes,
                    progress.config_observed,
                    progress.stop_requested
                );
            } else {
                eprintln!(
                    "frame attempt {} stage={:?} phase=unobserved outcome=unobserved",
                    latest.attempt_id, latest.stage
                );
            }
            last_progress_key = Some(progress_key);
        }
        if latest.stage == FrameAttemptStage::Terminal {
            break;
        }
        if terminal_deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            break;
        }
        let mut should_stop = !stop_requested && Instant::now() >= run_deadline;
        if !stop_requested {
            match poll_line(libc::STDIN_FILENO, &mut line, POLL) {
                Ok(Some(command)) if command == format!("STOP {}", initial.attempt_id) => {
                    should_stop = true;
                }
                Ok(Some(_)) => eprintln!("Ignoring unrecognized frame command."),
                Ok(None) => (),
                Err(error) => {
                    eprintln!("terminal control input failed ({error}); requesting one Stop");
                    should_stop = true;
                }
            }
        }
        if should_stop {
            // Stop is only admitted once configuration is pending; during the
            // transfer the same request cancels the transfer instead. Only an
            // admitted request latches, so a refused Stop keeps listening and
            // the deadline Stop is tried again.
            match handle.stop_frame(initial.attempt_id, epoch) {
                Ok(_) => stop_command_accepted = true,
                Err(stop) => match handle.cancel_frame_transfer(initial.attempt_id, epoch) {
                    Ok(_) => transfer_cancelled = true,
                    Err(cancel) => {
                        let refusal = format!(
                            "stop {}: {}; transfer cancel {}: {}",
                            stop.code, stop.message, cancel.code, cancel.message
                        );
                        if stop_refusal.as_ref() != Some(&refusal) {
                            eprintln!(
                                "Stop was refused before sending ({refusal}); still listening."
                            );
                        }
                        stop_refusal = Some(refusal);
                    }
                },
            }
            if stop_command_accepted || transfer_cancelled {
                stop_requested = true;
                terminal_deadline = Some(Instant::now() + STOP_WAIT);
            }
        }
        pause(Instant::now() + POLL, POLL)?;
        latest = handle.frame_status().ok_or_else(|| {
            active_attempt_error(
                initial.attempt_id,
                &config.physical.independent_stop_method,
                "frame attempt snapshot is unavailable; outcome unknown",
            )
        })?;
    }
    let terminal = latest.stage == FrameAttemptStage::Terminal;
    let stop_acknowledged = latest
        .progress
        .as_ref()
        .is_some_and(|progress| protocol_stop_acknowledged(latest.stage, progress.outcome));
    let rest_token = format!("REST {}", initial.attempt_id);
    let operator_confirmed_rest = terminal
        && terminal_token(
            &format!("After direct visual confirmation of physical rest, type `{rest_token}`: "),
            &rest_token,
            Duration::from_secs(180),
        )
        .is_ok();
    let remote_unknown = latest
        .progress
        .as_ref()
        .is_some_and(|progress| progress.outcome == Some(FrameOutcome::RemoteOutcomeUnknown));
    let result = if remote_unknown {
        "remote_outcome_unknown"
    } else if terminal {
        "terminal_observed"
    } else {
        "unknown_after_bounded_wait"
    };
    let receipt = Receipt {
        result,
        setup_sha256: setup_hash,
        candidate: &candidate,
        position: &position,
        initial_attempt: &initial,
        latest_attempt: &latest,
        stop_requested,
        stop_command_accepted,
        transfer_cancelled,
        stop_acknowledged,
        stop_refused_before_send: stop_refusal.as_deref(),
        operator_confirmed_rest,
        cleanup: "owner shutdown follows receipt emission",
        note: "configuration/Stop acknowledgement, transfer progress, and terminal state do not prove physical rest or firmware framing qualification",
    };
    println!(
        "{}",
        serde_json::to_string_pretty(&receipt).map_err(|e| e.to_string())?
    );
    if !terminal {
        return Err(active_attempt_error(
            initial.attempt_id,
            &config.physical.independent_stop_method,
            "frame outcome remains unknown; inspect the machine directly",
        ));
    }
    if !operator_confirmed_rest {
        return Err(active_attempt_error(
            initial.attempt_id,
            &config.physical.independent_stop_method,
            "physical rest was not confirmed",
        ));
    }
    if remote_unknown {
        return Err("physical rest confirmed, but protocol outcome remains unknown; inspect the receipt before another attempt".into());
    }

    Ok(())
}

fn main() {
    let result = (|| -> Result<(), String> {
        let args: Vec<_> = env::args_os().skip(1).collect();
        match args.first().and_then(|value| value.to_str()) {
            Some("inspect") if args.len() == 2 => {
                let args: InspectArgs = serde_json::from_str(
                    args[1].to_str().ok_or("inspect input must be UTF-8")?,
                )
                .map_err(|_| "inspect takes inline JSON: {speed_mm_s,return_xy_mm}")?;
                inspect(args)
            }
            Some("run") if args.len() == 2 || args.len() == 3 => {
                let path = Path::new(&args[1]);
                if !path.is_absolute() {
                    return Err("CONFIG path must be absolute".into());
                }
                let config: RunConfig = read_config(path).map_err(str::to_owned)?;
                validate_run_config(&config)?;
                let canonical = serde_json::to_vec(&json!({
                    "guest": {
                        "ip": config.guest.ip,
                        "port": config.guest.port,
                        "leaf_sha256": &config.guest.leaf_sha256,
                        "timezone": &config.guest.timezone,
                        "expected_identity": &config.guest.expected_identity,
                    },
                    "speed_mm_s": config.speed_mm_s,
                    "expected_runtime_mode": &config.expected_runtime_mode,
                    "expected_runtime_sub_mode": &config.expected_runtime_sub_mode,
                    "physical": &config.physical
                }))
                .map_err(|error| error.to_string())?;
                run(config, hash(&canonical), args.get(2).map(Path::new))
            }
            _ => Err("usage: attended_frame_qualification inspect '{\"speed_mm_s\":100,\"return_xy_mm\":[50,50]}' | run /absolute/private-frame-config.json [/absolute/private-evidence.json]".into()),
        }
    })();
    if let Err(error) = result {
        eprintln!("attended frame qualification: {error}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn explicit_config() -> Value {
        json!({
            "guest": {"ip":"127.0.0.1", "port":28900, "leaf_sha256":"ab".repeat(32), "timezone":"Europe/London", "expected_identity":{"machine_type":"M1 Ultra", "laser_power":20.0, "firmware":null}},
            "speed_mm_s":100, "expected_runtime_mode":"P_IDLE", "expected_runtime_sub_mode":null,
            "physical": {
                "known_origin_and_homing":"Explicitly inspected original origin and homing",
                "unchanged_setup_and_accessories":true,
                "baseplate_and_riser_ready":true,
                "extraction_ready":true,
                "independent_stop_access_ready":true,
                "complete_commanded_travel_reviewed":true,
                "full_frame_area_and_clamps_clear":true,
                "key_and_cover_ready":true,
                "independent_stop_method":"Accessible physical Stop",
                "exclusive_job_ownership":true,
                "current_operator_attendance":true
            }
        })
    }

    #[test]
    fn new_physical_declarations_are_required_not_inferred_from_legacy_fields() {
        for field in [
            "unchanged_setup_and_accessories",
            "baseplate_and_riser_ready",
            "extraction_ready",
            "independent_stop_access_ready",
            "complete_commanded_travel_reviewed",
        ] {
            let mut missing = explicit_config();
            missing["physical"].as_object_mut().unwrap().remove(field);
            assert!(
                serde_json::from_value::<RunConfig>(missing).is_err(),
                "missing {field}"
            );
            let mut refused = explicit_config();
            refused["physical"][field] = json!(false);
            let config: RunConfig = serde_json::from_value(refused).unwrap();
            assert!(validate_run_config(&config).is_err(), "false {field}");
        }
        let mut unknown = explicit_config();
        unknown["physical"]["guess_readiness"] = json!(true);
        assert!(serde_json::from_value::<RunConfig>(unknown).is_err());
    }

    #[test]
    fn six_checks_map_only_explicit_fields_and_travel_remains_separate() {
        let mut config: RunConfig = serde_json::from_value(explicit_config()).unwrap();
        validate_run_config(&config).unwrap();
        let checks = physical_checks(&config.physical);
        assert!(
            checks.unchanged_setup
                && checks.attended
                && checks.cover_and_key
                && checks.baseplate_and_riser
                && checks.extraction
                && checks.stop_access
        );
        config.physical.unchanged_setup_and_accessories = false;
        config.physical.current_operator_attendance = false;
        config.physical.key_and_cover_ready = false;
        config.physical.baseplate_and_riser_ready = false;
        config.physical.extraction_ready = false;
        config.physical.independent_stop_access_ready = false;
        let checks = physical_checks(&config.physical);
        assert!(
            !checks.unchanged_setup
                && !checks.attended
                && !checks.cover_and_key
                && !checks.baseplate_and_riser
                && !checks.extraction
                && !checks.stop_access
        );
        assert!(config.physical.complete_commanded_travel_reviewed);
        let serialized = serde_json::to_value(&config.physical).unwrap();
        assert_eq!(serialized["unchanged_setup_and_accessories"], false);
        assert_eq!(serialized["complete_commanded_travel_reviewed"], true);
    }

    #[test]
    fn stop_acknowledgement_requires_terminal_protocol_outcome() {
        assert!(!protocol_stop_acknowledged(
            FrameAttemptStage::Queued,
            Some(FrameOutcome::StopAcknowledgedExecutionUnverified)
        ));
        assert!(protocol_stop_acknowledged(
            FrameAttemptStage::Terminal,
            Some(FrameOutcome::StopAcknowledgedExecutionUnverified)
        ));
        assert!(!protocol_stop_acknowledged(
            FrameAttemptStage::Terminal,
            Some(FrameOutcome::RemoteOutcomeUnknown)
        ));
    }
}
