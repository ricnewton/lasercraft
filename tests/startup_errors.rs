//! The desktop app refuses unsafe or invalid startup state with a plain error,
//! no panic and no leftover control socket. The cases use Unix permissions.
#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn has_control_socket(dir: &Path) -> bool {
    fs::read_dir(dir).unwrap().flatten().any(|entry| {
        let path = entry.path();
        path.file_name().is_some_and(|name| name == "control.sock")
            || (path.is_dir() && has_control_socket(&path))
    })
}

fn run_case(case: &str) {
    let base = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("startup-errors")
        .join(case);
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(&base).unwrap();
    let runtime = base.join(if case == "long-runtime" {
        "r".repeat(90)
    } else {
        "runtime".into()
    });
    fs::create_dir_all(&runtime).unwrap();
    let mode = if case == "insecure-runtime" {
        0o777
    } else {
        0o700
    };
    fs::set_permissions(&runtime, fs::Permissions::from_mode(mode)).unwrap();

    let mut command = Command::new(env!("CARGO_BIN_EXE_lasercraft"));
    for key in ["DISPLAY", "WAYLAND_DISPLAY", "DBUS_SESSION_BUS_ADDRESS"] {
        command.env_remove(key);
    }
    for (key, folder) in [
        ("HOME", "home"),
        ("XDG_CONFIG_HOME", "config"),
        ("XDG_DATA_HOME", "data"),
        ("XDG_CACHE_HOME", "cache"),
    ] {
        let dir = base.join(folder);
        fs::create_dir_all(&dir).unwrap();
        command.env(key, dir);
    }
    command.env("XDG_RUNTIME_DIR", &runtime);
    if case == "invalid-profile" {
        let profile = base.join("invalid.json");
        fs::write(&profile, "{}").unwrap();
        fs::set_permissions(&profile, fs::Permissions::from_mode(0o600)).unwrap();
        command.arg("--simulator-profile").arg(profile);
    }

    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(15);
    while child.try_wait().unwrap().is_none() {
        if Instant::now() >= deadline {
            let _ = child.kill();
            panic!("{case}: lasercraft did not exit");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let output = child.wait_with_output().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{case}: {stderr}");
    assert!(
        stderr.contains("could not start:") && !stderr.contains("panicked"),
        "{case}: {stderr}"
    );
    assert!(!has_control_socket(&runtime), "{case}: control socket left");
}

#[test]
fn insecure_runtime_directory_is_refused() {
    run_case("insecure-runtime");
}

#[test]
fn overlong_runtime_directory_is_refused() {
    run_case("long-runtime");
}

#[test]
fn invalid_simulator_profile_is_refused() {
    run_case("invalid-profile");
}
