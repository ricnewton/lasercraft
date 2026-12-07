use lasercraft::application_storage::lease::ApplicationLease;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

fn directory() -> PathBuf {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target/firmware-storage-lease-tests")
        .join(format!(
            "{}-{:032x}",
            std::process::id(),
            rand::random::<u128>()
        ));
    std::fs::create_dir_all(&path).unwrap();
    path
}

fn child(path: &Path, available: bool) {
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "firmware_storage_lease::lease_subprocess",
            "--nocapture",
        ])
        .env("LASERCRAFT_LEASE_TEST_DATABASE", path)
        .env(
            "LASERCRAFT_LEASE_TEST_AVAILABLE",
            if available { "yes" } else { "no" },
        )
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "child failed: {} {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn lease_subprocess() {
    let Some(path) = std::env::var_os("LASERCRAFT_LEASE_TEST_DATABASE") else {
        return;
    };
    let result = ApplicationLease::acquire(Path::new(&path));
    let expected = std::env::var("LASERCRAFT_LEASE_TEST_AVAILABLE").unwrap() == "yes";
    assert_eq!(result.is_ok(), expected, "{result:?}");
}

#[test]
fn separate_processes_cannot_acquire_until_last_arc_drops() {
    let dir = directory();
    let database = dir.join("library.sqlite3");
    let lease = Arc::new(ApplicationLease::acquire(&database).unwrap());
    assert_eq!(
        lease.database(),
        database
            .canonicalize()
            .unwrap_or(database.clone())
            .as_path()
    );
    let worker = Arc::clone(&lease);
    child(&database, false);
    drop(lease);
    child(&database, false);
    drop(worker);
    assert!(dir.join("library.sqlite3.owner.lock").is_file());
    child(&database, true);
    std::fs::remove_dir_all(dir).unwrap();
}

#[cfg(unix)]
#[test]
fn parent_aliases_share_lock_and_database_or_lock_aliases_are_rejected() {
    use std::os::unix::fs::symlink;
    let dir = directory();
    let real = dir.join("real");
    std::fs::create_dir(&real).unwrap();
    let alias = dir.join("alias");
    symlink(&real, &alias).unwrap();
    let database = real.join("library.sqlite3");
    let lease = ApplicationLease::acquire(&database).unwrap();
    assert_eq!(
        lease.database(),
        real.canonicalize().unwrap().join("library.sqlite3")
    );
    child(&alias.join("library.sqlite3"), false);
    drop(lease);
    std::fs::write(&database, []).unwrap();
    symlink(&database, dir.join("symlink.sqlite3")).unwrap();
    assert!(ApplicationLease::acquire(&dir.join("symlink.sqlite3")).is_err());
    std::fs::hard_link(&database, dir.join("hard.sqlite3")).unwrap();
    assert!(ApplicationLease::acquire(&database).is_err());
    assert!(ApplicationLease::acquire(&dir.join("hard.sqlite3")).is_err());
    std::fs::remove_file(dir.join("hard.sqlite3")).unwrap();
    let lock = real.join("library.sqlite3.owner.lock");
    std::fs::remove_file(&lock).unwrap();
    symlink(&database, &lock).unwrap();
    assert!(ApplicationLease::acquire(&database).is_err());
    std::fs::remove_file(&lock).unwrap();
    std::fs::hard_link(&database, &lock).unwrap();
    assert!(ApplicationLease::acquire(&database).is_err());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn application_startup_subprocess() {
    let Ok(mode) = std::env::var("LASERCRAFT_APPLICATION_LEASE_TEST") else {
        return;
    };
    let database = lasercraft::application_storage::application_path().unwrap();
    let owner = if mode == "synthetic" {
        lasercraft::session::SessionOwner::new_application_with_synthetic_upload(
            lasercraft::device::SyntheticLoopbackCapability {
                address: "127.0.0.1:28900".parse().unwrap(),
                leaf_sha256: lasercraft::identity::simulator_leaf_pin(),
            },
        )
        .unwrap()
    } else {
        lasercraft::session::SessionOwner::new_application().unwrap()
    };
    let handle = owner.client();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while handle.firmware_catalogue_status().worker_running {
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let retained = handle.clone();
    drop(handle);
    drop(owner);
    child(&database, false);
    drop(retained);
    loop {
        if ApplicationLease::acquire(&database).is_ok() {
            break;
        }
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    child(&database, true);
}

#[test]
fn normal_and_synthetic_application_startup_keep_lease_after_cache_worker_finishes() {
    for mode in ["normal", "synthetic"] {
        let dir = directory();
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "firmware_storage_lease::application_startup_subprocess",
                "--nocapture",
            ])
            .env("LASERCRAFT_APPLICATION_LEASE_TEST", mode)
            .env("XDG_DATA_HOME", dir.join("data"))
            .env("XDG_CONFIG_HOME", dir.join("config"))
            .env("HOME", &dir)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{} {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
}
