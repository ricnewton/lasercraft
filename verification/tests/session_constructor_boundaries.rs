//! Exact named foreground constructors, exercised in per-case child HOME/XDG
//! roots. No injected dependencies, private business-state seeding, HTTP calls or
//! device profile. Proc observations concern this test process only.
// Inspects /proc/self/task and /proc/self/fd.
#![cfg(target_os = "linux")]
#![cfg(target_os = "linux")]
use lasercraft::{
    application_storage::{self, lease::ApplicationLease},
    device::ConnectionState,
    model::Shape,
    session::SessionOwner,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};
fn hash(b: &[u8]) -> String {
    format!("{:x}", Sha256::digest(b))
}
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize)]
struct ServiceThread {
    tid: u32,
    start_ticks: u64,
    name: String,
}
fn disappearing(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::NotFound || error.raw_os_error() == Some(libc::ESRCH)
}
fn threads() -> BTreeSet<ServiceThread> {
    let mut result = BTreeSet::new();
    for entry in fs::read_dir("/proc/self/task").unwrap() {
        let entry = entry.unwrap();
        let tid = entry.file_name().to_str().unwrap().parse().unwrap();
        let stat = match fs::read_to_string(entry.path().join("stat")) {
            Ok(stat) => stat,
            Err(error) if disappearing(&error) => continue,
            Err(error) => panic!("cannot inspect own task {tid}: {error}"),
        };
        let left = stat.find('(').expect("own task stat comm");
        let right = stat.rfind(')').expect("own task stat comm end");
        let name = &stat[left + 1..right];
        if [
            "process-cancell",
            "firmware-servic",
            "workspace-save",
            "ordinary-proce",
        ]
        .iter()
        .any(|prefix| name.starts_with(prefix))
        {
            result.insert(ServiceThread {
                tid,
                start_ticks: stat[right + 1..]
                    .split_whitespace()
                    .nth(19)
                    .unwrap()
                    .parse()
                    .unwrap(),
                name: name.into(),
            });
        }
    }
    result
}
fn private_fds(root: &Path) -> Vec<String> {
    let mut result = Vec::new();
    for entry in fs::read_dir("/proc/self/fd").unwrap() {
        let entry = entry.unwrap();
        let target = match fs::read_link(entry.path()) {
            Ok(target) => target,
            Err(error) if disappearing(&error) => continue,
            Err(error) => panic!("cannot inspect own descriptor: {error}"),
        };
        if target.starts_with(root) {
            result.push(target.to_string_lossy().into_owned());
        }
    }
    result.sort();
    result
}
fn retired(
    expected: &BTreeSet<ServiceThread>,
) -> (BTreeSet<ServiceThread>, BTreeSet<ServiceThread>) {
    let immediate = threads();
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        let current = threads();
        if &current == expected {
            return (immediate, current);
        }
        assert!(
            Instant::now() < end,
            "owned service threads did not return to baseline: {current:?} expected {expected:?}"
        );
        thread::sleep(Duration::from_millis(2));
    }
}
fn local_operation(owner: &SessionOwner) -> Value {
    let h = owner.client();
    let before = h.metadata();
    assert!(h.document().shapes.is_empty());
    let id = h.add_rectangle(12., 23., 34., 45.).unwrap();
    let authored = h.document();
    assert_eq!(authored.shapes.len(), 1);
    match authored.shapes[0] {
        Shape::Rectangle {
            id: actual,
            x,
            y,
            width,
            height,
            ..
        } => {
            assert_eq!(actual, id);
            assert_eq!((x, y, width, height), (12., 23., 34., 45.));
        }
        ref other => panic!("new local rectangle kind: {other:?}"),
    }
    let changed = h.metadata();
    assert_eq!(changed.document_id, before.document_id);
    assert_eq!(changed.revision, before.revision + 1);
    assert!(changed.dirty && changed.can_undo && !changed.can_redo);
    assert_eq!(
        h.device_connection_snapshot().state,
        ConnectionState::Unconfigured
    );
    assert!(!h.simulator_authorized());
    assert!(h.action("undo", json!({}), false).ok);
    assert!(h.document().shapes.is_empty());
    assert!(h.action("redo", json!({}), false).ok);
    assert_eq!(h.document(), authored);
    json!({"before":before,"authored":authored,"after_edit":changed,"after_redo":h.metadata(),"connection":h.device_connection_snapshot()})
}
fn stop(owner: SessionOwner) {
    owner.shutdown(lasercraft::session::SHUTDOWN_LIMIT).unwrap();
    drop(owner);
}
fn child_case(case: &str, root: &Path) {
    let database = application_storage::application_path().unwrap();
    assert!(database.starts_with(root));
    fs::create_dir_all(database.parent().unwrap()).unwrap();
    // Exact new(), not new_with_dependencies, also qualifies the service-thread
    // observation: one live cleanup worker must be seen before owner Drop.
    let baseline = threads();
    let warm = SessionOwner::new().unwrap();
    let end = Instant::now() + Duration::from_secs(5);
    let warm_threads = loop {
        let t = threads();
        if t.len() > baseline.len() {
            break t;
        }
        assert!(Instant::now() < end);
        thread::sleep(Duration::from_millis(2));
    };
    assert_eq!(warm_threads.len(), baseline.len() + 1);
    let warm_operation = local_operation(&warm);
    stop(warm);
    let warm_retired = retired(&baseline);
    let sentinel = b"CT3 independently authored invalid SQLite; preserve these bytes\n";
    let held = match case {
        "lease-held" => Some(ApplicationLease::acquire(&database).unwrap()),
        "invalid-store" => {
            fs::write(&database, sentinel).unwrap();
            None
        }
        _ => panic!("unknown constructor case"),
    };
    let before_bytes = fs::read(&database).ok();
    let before_fds = private_fds(root);
    let before_threads = threads();
    let result = SessionOwner::new_application();
    // An unexpected success still drains before the refusal assertion below.
    let constructor_error = match result {
        Err(e) => Some(e.to_string()),
        Ok(owner) => {
            stop(owner);
            None
        }
    };
    let after_bytes = fs::read(&database).ok();
    let after_fds = private_fds(root);
    let failed_retired = retired(&before_threads);
    let lease_while_held = if held.is_some() {
        Some(
            ApplicationLease::acquire(&database)
                .map(drop)
                .map_err(|e| e.to_string()),
        )
    } else {
        None
    };
    drop(held);
    let free_after_failure = ApplicationLease::acquire(&database)
        .map(drop)
        .map_err(|e| e.to_string());
    let receipt = json!({"case":case,"constructor":"SessionOwner::new_application","error":constructor_error,"before_bytes":before_bytes.as_deref().map(hash),"after_bytes":after_bytes.as_deref().map(hash),"before_private_fds":before_fds,"after_private_fds":after_fds,"before_service_threads":before_threads,"immediate_after_failure":failed_retired.0,"eventual_after_failure":failed_retired.1,"lease_probe_while_external_guard_held":lease_while_held,"lease_probe_after_guard_release":free_after_failure,"warm_named_new_live_threads":warm_threads,"warm_named_new_retirement":warm_retired,"warm_named_new_operation":warm_operation});
    fs::write(
        root.join("failure-receipt.json"),
        serde_json::to_vec_pretty(&receipt).unwrap(),
    )
    .unwrap();
    let error = constructor_error
        .as_deref()
        .expect("named application constructor unexpectedly admitted invalid authority/store");
    assert!(
        if case == "lease-held" {
            error.contains("already owned or cannot be locked")
        } else {
            error.contains("not a database")
        },
        "unexpected refusal: {error}"
    );
    assert_eq!(
        before_bytes, after_bytes,
        "refused startup mutated application database"
    );
    assert_eq!(
        before_fds, after_fds,
        "failed constructor retained private storage descriptor"
    );
    assert!(
        free_after_failure.is_ok(),
        "failed constructor retained its own application lease"
    );
    if let Some(probe) = lease_while_held {
        assert!(
            probe.is_err(),
            "failed startup released someone else's held lease"
        );
    }
    if case == "invalid-store" {
        assert_eq!(after_bytes.as_deref(), Some(sentinel.as_slice()));
        fs::remove_file(&database).unwrap();
    }
    // Same process and exact named methods, after the failure. No fabricated
    // storage success/reset of a surviving client: failed construction returned
    // no client; only this test-owned invalid file is explicitly removed.
    let plain = SessionOwner::new().unwrap();
    let plain_operation = local_operation(&plain);
    stop(plain);
    retired(&baseline);
    let application = SessionOwner::new_application().unwrap();
    let application_operation = local_operation(&application);
    let held_by_success = ApplicationLease::acquire(&database)
        .map(drop)
        .map_err(|e| e.to_string());
    assert!(held_by_success.is_err());
    stop(application);
    let final_retired = retired(&baseline);
    let final_lease = ApplicationLease::acquire(&database)
        .map(drop)
        .map_err(|e| e.to_string());
    assert!(final_lease.is_ok());
    assert!(database.is_file());
    assert_eq!(
        application_storage::saved_workspace(&database).unwrap(),
        application_storage::SavedWorkspace::default()
    );
    fs::write(root.join("recovery-receipt.json"),serde_json::to_vec_pretty(&json!({"case":case,"plain_named_new":plain_operation,"application_named_new":application_operation,"lease_while_successful_application_alive":held_by_success,"lease_after_successful_owner_drop":final_lease,"final_service_threads_immediate":final_retired.0,"final_service_threads_eventual":final_retired.1,"final_private_fds":private_fds(root),"source_hashes":{"test":hash(include_bytes!("session_constructor_boundaries.rs")),"owner":hash(include_bytes!("../../src/session/owner.rs")),"lease":hash(include_bytes!("../../src/application_storage/lease.rs"))},"limits":"Named new() success only: no safe public failure injection for random/spawn failure. OS service-thread retirement plus source Drop joins, not independent join receipt or leak plateau. Empty app DB means no remembered device/HTTP call. No hidden worker or network admission counters."})).unwrap()).unwrap();
}
struct Child(Option<std::process::Child>);
impl Drop for Child {
    fn drop(&mut self) {
        if let Some(child) = self.0.as_mut() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}
#[test]
fn exact_application_constructor_refusals_release_partial_custody_and_named_construction_recovers()
{
    if let Ok(case) = std::env::var("LASERCRAFT_CONSTRUCTOR_BOUNDARY_CASE") {
        let root = PathBuf::from(std::env::var_os("LASERCRAFT_CONSTRUCTOR_BOUNDARY_ROOT").unwrap());
        child_case(&case, &root);
        return;
    }
    let base = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/reliability"))
        .join("session-constructor-boundaries")
        .join(format!("{:032x}", rand::random::<u128>()));
    fs::create_dir_all(&base).unwrap();
    eprintln!("Session constructor boundary evidence: {}", base.display());
    for case in ["lease-held", "invalid-store"] {
        let root = base.join(case);
        for folder in ["home", "data", "config", "cache", "runtime"] {
            fs::create_dir_all(root.join(folder)).unwrap();
        }
        let mut child=Child(Some(Command::new(std::env::current_exe().unwrap()).args(["--exact","exact_application_constructor_refusals_release_partial_custody_and_named_construction_recovers","--nocapture"]).env("LASERCRAFT_CONSTRUCTOR_BOUNDARY_CASE",case).env("LASERCRAFT_CONSTRUCTOR_BOUNDARY_ROOT",&root).env("HOME",root.join("home")).env("XDG_DATA_HOME",root.join("data")).env("XDG_CONFIG_HOME",root.join("config")).env("XDG_CACHE_HOME",root.join("cache")).stdin(Stdio::null()).stdout(fs::File::create(root.join("stdout.log")).unwrap()).stderr(fs::File::create(root.join("stderr.log")).unwrap()).spawn().unwrap()));
        let end = Instant::now() + Duration::from_secs(30);
        let status = loop {
            if let Some(status) = child.0.as_mut().unwrap().try_wait().unwrap() {
                break status;
            }
            assert!(
                Instant::now() < end,
                "constructor child infrastructure watchdog: {}",
                root.display()
            );
            thread::sleep(Duration::from_millis(5));
        };
        let mut reaped = child.0.take().unwrap();
        reaped.wait().unwrap();
        assert!(
            status.success(),
            "constructor boundary child failed: {}",
            root.display()
        );
    }
}
