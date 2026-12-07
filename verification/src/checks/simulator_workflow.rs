//! Offline shared-controller cut against an independently launched loopback simulator.
//! Run inside a private network namespace with a fresh 0700 XDG_RUNTIME_DIR.
//! Arguments: absolute simulator guest.json, absolute gate file under the repo,
//! optional scenario (finish, controller-stop, operator-stop, fault-*).
//! The gate lets separate CLI/MCP processes inspect the configured live socket.
#![cfg(unix)]

use lasercraft::{
    device::{ConnectionState, GuestProfileSetup, SyntheticLoopbackCapability},
    job::{MaterialCategory, PlanarJobContext, PlanarSetupProfile},
    score::PlanarTranslation,
    session::{SessionHandle, SessionServer},
    transport::upload_session::CompletionPolicy,
    upload_attempt::UploadAttemptOutcome,
};
use serde_json::{Value, json};
use std::{
    env, fs,
    io::{BufRead, BufReader, Write},
    net::{IpAddr, SocketAddr, TcpStream},
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

const SQUARE: &str = include_str!("../../../tests/fixtures/first-cut/square.svg");
const POLL: Duration = Duration::from_millis(50);

fn action(handle: &SessionHandle, name: &str, args: Value) -> Result<Value, String> {
    let reply = handle.action(name, args, false);
    reply.result.ok_or_else(|| {
        format!(
            "{name}: {}: {}",
            reply.code.unwrap_or_default(),
            reply.error.unwrap_or_default()
        )
    })
}

fn wait(
    deadline: Instant,
    name: &str,
    mut check: impl FnMut() -> Result<bool, String>,
) -> Result<(), String> {
    loop {
        if check()? {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(format!("{name} timed out"));
        }
        thread::sleep(POLL);
    }
}

fn pin(input: &str) -> Result<[u8; 32], String> {
    if input.len() != 64 {
        return Err("simulator certificate pin length".into());
    }
    let mut result = [0u8; 32];
    for (index, byte) in result.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&input[index * 2..index * 2 + 2], 16)
            .map_err(|_| "simulator certificate pin hex")?;
    }
    Ok(result)
}

fn private_runtime() -> Result<PathBuf, String> {
    let path = PathBuf::from(env::var_os("XDG_RUNTIME_DIR").ok_or("XDG_RUNTIME_DIR required")?);
    let metadata = fs::symlink_metadata(&path).map_err(|e| e.to_string())?;
    if !path.is_absolute()
        || !metadata.is_dir()
        || metadata.file_type().is_symlink()
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.permissions().mode() & 0o777 != 0o700
    {
        return Err("isolated real 0700 XDG_RUNTIME_DIR required".into());
    }
    Ok(path)
}

fn operator(port: u16, request: Value) -> Result<Value, String> {
    let mut socket = TcpStream::connect_timeout(
        &SocketAddr::from(([127, 0, 0, 1], port)),
        Duration::from_secs(3),
    )
    .map_err(|e| e.to_string())?;
    socket
        .set_read_timeout(Some(Duration::from_secs(3)))
        .map_err(|e| e.to_string())?;
    socket
        .write_all(
            serde_json::to_string(&request)
                .map_err(|e| e.to_string())?
                .as_bytes(),
        )
        .map_err(|e| e.to_string())?;
    socket.write_all(b"\n").map_err(|e| e.to_string())?;
    let mut line = String::new();
    BufReader::new(socket)
        .read_line(&mut line)
        .map_err(|e| e.to_string())?;
    let reply: Value = serde_json::from_str(&line).map_err(|e| e.to_string())?;
    if reply["ok"] != true {
        return Err(format!("simulator operator refused: {}", reply["error"]));
    }
    Ok(reply["state"].clone())
}

fn emit(value: Value) -> Result<(), String> {
    println!(
        "{}",
        serde_json::to_string(&value).map_err(|e| e.to_string())?
    );
    std::io::stdout().flush().map_err(|e| e.to_string())
}

fn run(profile_path: &Path, gate: &Path, scenario: &str) -> Result<(), String> {
    private_runtime()?;
    if !matches!(
        scenario,
        "finish"
            | "adapter-controls"
            | "controller-stop"
            | "operator-stop"
            | "fault-disconnect"
            | "fault-refuse"
            | "fault-late"
            | "fault-wrong-id"
    ) {
        return Err("unsupported scenario".into());
    }
    if !profile_path.is_absolute() || !gate.is_absolute() || gate.exists() {
        return Err("absolute guest profile and fresh gate path required".into());
    }
    let profile_bytes = fs::read(profile_path).map_err(|e| e.to_string())?;
    if profile_bytes.len() > 4096 {
        return Err("guest profile too large".into());
    }
    let profile: GuestProfileSetup =
        serde_json::from_slice(&profile_bytes).map_err(|e| e.to_string())?;
    if profile.ip != IpAddr::from([127, 0, 0, 1]) {
        return Err("simulator guest profile must use exact 127.0.0.1".into());
    }
    let ready: Value = serde_json::from_slice(
        &fs::read(profile_path.with_file_name("ready.json")).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    if ready["port"] != profile.port
        || ready["guest_profile"] != profile_path.to_string_lossy().as_ref()
    {
        return Err("simulator ready/profile mismatch".into());
    }
    let operator_port: u16 = ready["operator_port"]
        .as_u64()
        .and_then(|value| value.try_into().ok())
        .ok_or("invalid operator port")?;
    let capability = SyntheticLoopbackCapability {
        address: SocketAddr::new(profile.ip, profile.port),
        leaf_sha256: pin(&profile.leaf_sha256)?,
    };
    let handle_owner = lasercraft::session::SessionOwner::new_with_synthetic_upload(capability)
        .map_err(|e| e.to_string())?;
    let handle = handle_owner.client();
    let server = SessionServer::start(handle.clone(), None).map_err(|e| e.to_string())?;
    let result = workflow(&handle, &server, &profile, operator_port, gate, scenario);
    let cleanup = handle_owner.shutdown(lasercraft::session::SHUTDOWN_LIMIT);
    if cleanup.is_err() {
        return Err("device controller shutdown failed".into());
    }
    result
}

fn workflow(
    handle: &SessionHandle,
    server: &SessionServer,
    profile: &GuestProfileSetup,
    operator_port: u16,
    gate: &Path,
    scenario: &str,
) -> Result<(), String> {
    emit(json!({"event":"socket","path":server.socket_path()}))?;
    let imported = action(handle, "import_svg_design", json!({"svg":SQUARE}))?;
    let ids = imported["shape_ids"]
        .as_array()
        .ok_or("import omitted IDs")?;
    if ids.len() != 1 {
        return Err("square fixture did not import exactly one shape".into());
    }
    let id = ids[0].as_u64().ok_or("invalid imported ID")?;
    action(handle, "set_processing_mode", json!({"id":id,"mode":"cut"}))?;
    action(
        handle,
        "set_process_settings",
        json!({"id":id,"mode":"cut",
        "settings":{"power_percent":2.0,"speed_mm_s":30.0,"passes":1}}),
    )?;
    let context = PlanarJobContext {
        profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
        material_category: MaterialCategory::Wood,
        translation: PlanarTranslation::document_coordinates(),
        manual_distance_mm: Some(3.0),
    };
    let metadata = handle.metadata();
    let candidate = handle
        .prepare_upload(&metadata.document_id, metadata.revision, context)
        .map_err(|e| format!("prepare_upload: {}: {}", e.code, e.message))?;
    let setup = json!({
        "ip": profile.ip,
        "port": profile.port,
        "leaf_sha256": &profile.leaf_sha256,
        "timezone": &profile.timezone,
        "expected_identity": &profile.expected_identity,
        "expected_connection_epoch": handle.device_connection_snapshot().epoch,
    });
    action(handle, "configure_guest_device", setup)?;
    action(handle, "connect_device", json!({}))?;
    wait(Instant::now() + Duration::from_secs(12), "connect", || {
        let state = handle.device_connection_snapshot();
        match state.state {
            ConnectionState::Connected => Ok(true),
            ConnectionState::Connecting => Ok(false),
            _ => Err(format!("connect failed: {:?}", state.last_error)),
        }
    })?;
    let epoch = handle.device_connection_snapshot().epoch;
    let first = handle
        .begin_upload(
            &candidate.candidate_id,
            &metadata.document_id,
            metadata.revision,
            epoch,
            CompletionPolicy::SimulatedCut,
        )
        .map_err(|e| format!("begin_upload: {}: {}", e.code, e.message))?;
    wait(
        Instant::now() + Duration::from_secs(20),
        "configured",
        || {
            let status = handle.upload_status().ok_or("upload status disappeared")?;
            if status.attempt_id != first.attempt_id {
                return Err("upload attempt changed".into());
            }
            if let Some(outcome) = status.outcome
                && outcome != UploadAttemptOutcome::Configured
            {
                return Err(format!("upload failed: {outcome:?} {:?}", status.error));
            }
            let processing = action(handle, "processing_status", json!({}))?;
            Ok(processing["state"] == "prepared")
        },
    )?;
    let configured = action(handle, "processing_status", json!({}))?;
    if configured["state"] != "prepared"
        || configured["simulated"] != true
        || !configured["elapsed"].is_null()
    {
        return Err("configuration was mistaken for simulated completion".into());
    }
    emit(
        json!({"event":"configured_wait","socket":server.socket_path(),
                "attempt_id":first.attempt_id,"epoch":epoch,"processing":configured}),
    )?;
    wait(
        Instant::now() + Duration::from_secs(120),
        "external attachment gate",
        || Ok(gate.exists()),
    )?;
    if let Some(kind) = scenario.strip_prefix("fault-") {
        if !matches!(kind, "disconnect" | "refuse" | "late" | "wrong-id") {
            return Err("unsupported fault scenario".into());
        }
        operator(operator_port, json!({"action":"fault","kind":kind}))?;
        wait(
            Instant::now() + Duration::from_secs(12),
            "fault terminal",
            || Ok(action(handle, "processing_status", json!({}))?["state"] == "unknown"),
        )?;
        let terminal = action(handle, "processing_status", json!({}))?;
        if terminal["error"].is_null() {
            return Err("fault lacked processing error".into());
        }
        emit(json!({"event":"terminal","scenario":scenario,
                    "socket":server.socket_path(),"processing":terminal}))?;
        thread::sleep(Duration::from_secs(2));
        action(handle, "disconnect_device", json!({}))?;
        operator(operator_port, json!({"action":"reset"}))?;
        if kind == "late" {
            // The injected handler holds the old instruction role for ten
            // seconds even after reset closes its socket.
            thread::sleep(Duration::from_secs(11));
        }
        action(handle, "connect_device", json!({}))?;
        wait(
            Instant::now() + Duration::from_secs(12),
            "reconnect",
            || {
                let state = handle.device_connection_snapshot();
                match state.state {
                    ConnectionState::Connected => Ok(true),
                    ConnectionState::Connecting => Ok(false),
                    _ => Err(format!("reconnect failed: {:?}", state.last_error)),
                }
            },
        )?;
        emit(json!({"event":"recovered","scenario":scenario,
                    "socket":server.socket_path(),
                    "connection":action(handle,"device_connection",json!({}))?}))?;
        thread::sleep(Duration::from_secs(2));
        return Ok(());
    }
    let state = operator(operator_port, json!({"action":"start"}))?;
    if state["status"] != "WORK_STARTED" {
        return Err("operator Start did not enter work".into());
    }
    wait(Instant::now() + Duration::from_secs(10), "working", || {
        Ok(action(handle, "processing_status", json!({}))?["state"] == "working")
    })?;
    let observed_working = action(handle, "processing_status", json!({}))?;
    if observed_working["elapsed"]["basis"] != "host_monotonic_since_first_working_including_pauses"
        || !observed_working["elapsed"]["elapsed_ms"].is_u64()
    {
        return Err("working lacks qualified host elapsed observation".into());
    }
    if scenario == "adapter-controls" {
        emit(json!({"event":"working", "socket":server.socket_path(),
            "processing":action(handle,"processing_status",json!({}))?}))?;
        wait(
            Instant::now() + Duration::from_secs(60),
            "external Stop",
            || Ok(action(handle, "processing_status", json!({}))?["state"] == "stopped"),
        )?;
        emit(
            json!({"event":"terminal","scenario":scenario,"socket":server.socket_path(),
            "processing":action(handle,"processing_status",json!({}))?}),
        )?;
        thread::sleep(Duration::from_secs(2));
        return Ok(());
    }
    if scenario == "controller-stop" {
        action(
            handle,
            "processing_command",
            json!({"attempt_id":first.attempt_id,
            "expected_connection_epoch":epoch,"command":"stop"}),
        )?;
        wait(Instant::now() + Duration::from_secs(10), "stopped", || {
            Ok(action(handle, "processing_status", json!({}))?["state"] == "stopped")
        })?;
        emit(
            json!({"event":"terminal","scenario":scenario,"socket":server.socket_path(),
                    "processing":action(handle,"processing_status",json!({}))?}),
        )?;
        thread::sleep(Duration::from_secs(2));
        return Ok(());
    }
    if scenario == "operator-stop" {
        if operator(operator_port, json!({"action":"stop"}))?["status"] != "WORK_STOPED" {
            return Err("operator Stop did not stop work".into());
        }
        wait(
            Instant::now() + Duration::from_secs(10),
            "interrupted",
            || Ok(action(handle, "processing_status", json!({}))?["state"] == "interrupted"),
        )?;
        emit(
            json!({"event":"terminal","scenario":scenario,"socket":server.socket_path(),
                    "processing":action(handle,"processing_status",json!({}))?}),
        )?;
        thread::sleep(Duration::from_secs(2));
        return Ok(());
    }
    if scenario != "finish" {
        return Err("unsupported scenario".into());
    }
    action(
        handle,
        "processing_command",
        json!({"attempt_id":first.attempt_id,"expected_connection_epoch":epoch,"command":"pause"}),
    )?;
    wait(Instant::now() + Duration::from_secs(10), "paused", || {
        Ok(action(handle, "processing_status", json!({}))?["state"] == "paused")
    })?;
    let paused = action(handle, "processing_status", json!({}))?;
    let before = paused["elapsed"]["elapsed_ms"]
        .as_u64()
        .ok_or("paused elapsed missing")?;
    wait(
        Instant::now() + Duration::from_secs(5),
        "paused host elapsed advances",
        || {
            let current = action(handle, "processing_status", json!({}))?;
            Ok(current["state"] == "paused"
                && current["elapsed"]["elapsed_ms"]
                    .as_u64()
                    .is_some_and(|value| value > before))
        },
    )?;
    if operator(operator_port, json!({"action":"resume"}))?["status"] != "WORK_STARTED" {
        return Err("operator resume did not restore work".into());
    }
    wait(Instant::now() + Duration::from_secs(10), "resumed", || {
        Ok(action(handle, "processing_status", json!({}))?["state"] == "working")
    })?;
    let state = operator(operator_port, json!({"action":"advance","ms":10000}))?;
    if state["status"] != "WORK_FINISHED" {
        return Err("simulator did not finish after virtual clock advance".into());
    }
    wait(Instant::now() + Duration::from_secs(10), "finished", || {
        Ok(action(handle, "processing_status", json!({}))?["state"] == "finished")
    })?;
    emit(json!({"event":"finished","socket":server.socket_path(),
                "processing":action(handle,"processing_status",json!({}))?}))?;
    thread::sleep(Duration::from_secs(2)); // Retain attachment briefly for final CLI/MCP read.
    Ok(())
}

fn main() {
    let args: Vec<_> = env::args_os().skip(1).collect();
    if !(args.len() == 2 || args.len() == 3) {
        eprintln!(
            "usage: simulator_workflow ABSOLUTE_SIMULATOR_GUEST_JSON ABSOLUTE_FRESH_GATE_FILE [SCENARIO]"
        );
        std::process::exit(2);
    }
    let scenario = args.get(2).and_then(|arg| arg.to_str()).unwrap_or("finish");
    if let Err(error) = run(Path::new(&args[0]), Path::new(&args[1]), scenario) {
        eprintln!("simulator workflow failed: {error}");
        std::process::exit(1);
    }
}
