//! Attached backend marking fixture host. No GUI, device or point injection.
#![cfg(unix)]

use lasercraft::{
    device::{GuestProfileSetup, SyntheticLoopbackCapability},
    session::SessionServer,
};
use serde_json::json;
use std::{
    env, fs, io,
    net::{IpAddr, SocketAddr},
    path::Path,
};

fn pin(hex: &str) -> Result<[u8; 32], String> {
    if hex.len() != 64 {
        return Err("invalid pin length".into());
    }
    let mut bytes = [0u8; 32];
    for (i, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).map_err(|_| "invalid pin hex")?;
    }
    Ok(bytes)
}

fn run() -> Result<(), String> {
    let path = env::args()
        .nth(1)
        .ok_or("absolute guest profile path required")?;
    let path = Path::new(&path);
    if !path.is_absolute() {
        return Err("absolute guest profile path required".into());
    }
    let profile: GuestProfileSetup =
        serde_json::from_slice(&fs::read(path).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
    let ready: serde_json::Value = serde_json::from_slice(
        &fs::read(path.with_file_name("ready.json")).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    if profile.ip != IpAddr::from([127, 0, 0, 1])
        || ready["port"] != profile.port
        || ready["guest_profile"] != path.to_string_lossy().as_ref()
    {
        return Err("simulator readiness/profile mismatch".into());
    }
    let mut capability = SyntheticLoopbackCapability {
        address: SocketAddr::new(profile.ip, profile.port),
        leaf_sha256: pin(&profile.leaf_sha256)?,
    };
    let mode = env::args().nth(2).unwrap_or_default();
    if mode == "wrong-capability-pin" {
        capability.leaf_sha256[0] ^= 0xff;
    } else if !mode.is_empty() && mode != "no-capability" {
        return Err("unsupported mode".into());
    }
    let owner = if mode == "no-capability" {
        lasercraft::session::SessionOwner::new().map_err(|e| e.to_string())?
    } else {
        lasercraft::session::SessionOwner::new_with_synthetic_upload(capability)
            .map_err(|e| e.to_string())?
    };
    let handle = owner.client();
    let server = SessionServer::start(handle.clone(), None).map_err(|e| e.to_string())?;
    println!("{}", json!({"socket":server.socket_path(),"profile":path}));
    let mut line = String::new();
    let _ = io::stdin()
        .read_line(&mut line)
        .map_err(|e| e.to_string())?;
    owner
        .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
        .map_err(|e| format!("{e:?}"))?;
    drop(server);
    Ok(())
}

fn main() {
    if let Err(error) = run() {
        eprintln!("simulator marking server: {error}");
        std::process::exit(1);
    }
}
