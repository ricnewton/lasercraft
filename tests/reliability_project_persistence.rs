//! Explicit staged persistence faults beneath the public guarded Session save path.
#![cfg(unix)]
use lasercraft::{
    device::DeviceOwner,
    io::{FilesystemProjectPersistence, ProjectPersistence, StagedProjectWrite},
    session::{
        LiveReply, LiveRequest, NetworkServices, SessionDependencies, SessionHandle, SessionOwner,
    },
    text::FontRegistry,
};
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, Cursor, Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Fault {
    Prefix,
    SyncBefore,
    SyncAfter,
    Commit,
}
#[derive(Clone, Debug, Serialize)]
struct Receipt {
    stage: usize,
    phase: &'static str,
    bytes: usize,
}
#[derive(Default)]
struct Observed {
    fault: Option<Fault>,
    stages: usize,
    receipts: Vec<Receipt>,
}
#[derive(Default)]
struct Adapter(Arc<Mutex<Observed>>);
impl Adapter {
    fn arm(&self, fault: Fault) {
        self.0.lock().unwrap().fault = Some(fault);
    }
    fn receipts(&self) -> Vec<Receipt> {
        self.0.lock().unwrap().receipts.clone()
    }
    fn stages(&self) -> usize {
        self.0.lock().unwrap().stages
    }
    fn record(&self, stage: usize, phase: &'static str, bytes: usize) {
        let mut state = self.0.lock().unwrap();
        assert!(state.receipts.len() < 128, "bounded test receipt capacity");
        state.receipts.push(Receipt {
            stage,
            phase,
            bytes,
        });
    }
}
struct Stage {
    inner: Option<Box<dyn StagedProjectWrite>>,
    adapter: Adapter,
    id: usize,
    path: PathBuf,
    fault: Option<Fault>,
    written: usize,
}
fn injected() -> io::Error {
    io::Error::other("injected staged persistence fault")
}
fn entries(parent: &Path) -> BTreeSet<PathBuf> {
    fs::read_dir(parent)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect()
}
impl ProjectPersistence for Adapter {
    fn begin(&self, target: &Path) -> io::Result<Box<dyn StagedProjectWrite>> {
        let parent = target.parent().unwrap();
        let before = entries(parent);
        let inner = FilesystemProjectPersistence.begin(target)?;
        let after = entries(parent);
        let new = after.difference(&before).cloned().collect::<Vec<_>>();
        assert_eq!(new.len(), 1, "real backend must own one new sibling stage");
        let (id, fault) = {
            let mut state = self.0.lock().unwrap();
            state.stages += 1;
            (state.stages, state.fault.take())
        };
        self.record(id, "begin", 0);
        Ok(Box::new(Stage {
            inner: Some(inner),
            adapter: Adapter(self.0.clone()),
            id,
            path: new[0].clone(),
            fault,
            written: 0,
        }))
    }
}
impl Write for Stage {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.fault == Some(Fault::Prefix) && self.written > 0 {
            self.adapter.record(self.id, "write_fault", self.written);
            return Err(injected());
        }
        let offered = if self.fault == Some(Fault::Prefix) {
            &bytes[..bytes.len().min(13)]
        } else {
            bytes
        };
        let n = self.inner.as_mut().unwrap().write(offered)?;
        self.written += n;
        self.adapter.record(self.id, "write", n);
        if self.fault == Some(Fault::Prefix) {
            assert!(n > 0 && n < bytes.len());
            assert_eq!(fs::read(&self.path).unwrap(), offered[..n]);
            self.adapter.record(self.id, "actual_prefix_verified", n);
        }
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.inner.as_mut().unwrap().flush()
    }
}
impl StagedProjectWrite for Stage {
    fn sync_all(&mut self) -> io::Result<()> {
        self.adapter.record(self.id, "sync_enter", self.written);
        assert_eq!(fs::metadata(&self.path).unwrap().len(), self.written as u64);
        if self.fault == Some(Fault::SyncBefore) {
            self.adapter
                .record(self.id, "sync_before_fault", self.written);
            return Err(injected());
        }
        self.inner.as_mut().unwrap().sync_all()?;
        self.adapter.record(self.id, "sync_done", self.written);
        if self.fault == Some(Fault::SyncAfter) {
            self.adapter
                .record(self.id, "sync_after_fault", self.written);
            return Err(injected());
        }
        Ok(())
    }
    fn commit(mut self: Box<Self>) -> io::Result<()> {
        self.adapter.record(self.id, "commit_enter", self.written);
        if self.fault == Some(Fault::Commit) {
            self.adapter
                .record(self.id, "commit_before_rename_fault", self.written);
            return Err(injected());
        }
        self.inner.take().unwrap().commit()?;
        self.adapter.record(self.id, "commit_done", self.written);
        Ok(())
    }
}
impl Drop for Stage {
    fn drop(&mut self) {
        drop(self.inner.take());
        assert!(
            !self.path.exists(),
            "real stage Drop left temporary artifact"
        );
        self.adapter.record(self.id, "drop_reaped", self.written);
    }
}
struct Fixture {
    owner: SessionOwner,
    handle: SessionHandle,
    adapter: Arc<Adapter>,
    root: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("staged-save-{:016x}", rand::random::<u64>()));
        fs::create_dir(&root).unwrap();
        let adapter = Arc::new(Adapter::default());
        let owner = SessionOwner::new_with_dependencies_and_project_persistence(
            SessionDependencies {
                device: DeviceOwner::new(None),
                fonts: FontRegistry::bundled(),
                network_services: NetworkServices::Disabled,
            },
            adapter.clone(),
        )
        .unwrap();
        let handle = owner.client();
        eprintln!(
            "persistence_source_binding={}",
            json!({
            "test_sha256":format!("{:x}",Sha256::digest(include_bytes!("reliability_project_persistence.rs"))),
            "io_sha256":format!("{:x}",Sha256::digest(include_bytes!("../crates/model/src/io.rs"))),
            "automation_sha256":format!("{:x}",Sha256::digest(include_bytes!("../src/automation.rs"))),
            "session_sha256":format!("{:x}",Sha256::digest(include_bytes!("../src/session.rs"))),
            "lock_sha256":format!("{:x}",Sha256::digest(include_bytes!("../Cargo.lock"))),
            "root":root,"scope":"actual staged byte writes and pre-rename faults; best-effort cleanup, no crash durability"})
        );
        Self {
            owner,
            handle,
            adapter,
            root,
        }
    }
    fn request(&self, name: &str, arguments: Value) -> LiveReply {
        let m = self.handle.metadata();
        self.handle.request(LiveRequest {
            action: name.into(),
            arguments,
            expected_document_id: Some(m.document_id),
            expected_revision: Some(m.revision),
            discard_document_id: None,
        })
    }
    fn save(&self, path: &Path) {
        let r = self.request("save_file", json!({"path":path}));
        assert!(r.ok, "{r:?}");
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.owner.shutdown(lasercraft::session::SHUTDOWN_LIMIT);
    }
}
fn disk(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fs::read_dir(root)
        .unwrap()
        .map(|e| {
            let p = e.unwrap().path();
            assert!(p.is_file());
            (
                p.strip_prefix(root).unwrap().to_path_buf(),
                fs::read(p).unwrap(),
            )
        })
        .collect()
}
fn rectangle(path: &Path, id: u64, x: f64) {
    let mut zip = zip::ZipArchive::new(Cursor::new(fs::read(path).unwrap())).unwrap();
    let mut bytes = Vec::new();
    zip.by_name("document.json")
        .unwrap()
        .read_to_end(&mut bytes)
        .unwrap();
    let d: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(d["format"], "lasercraft-design");
    assert_eq!(d["sheets"].as_array().unwrap().len(), 1);
    let shapes = d["sheets"][0]["document"]["shapes"].as_array().unwrap();
    assert_eq!(shapes.len(), 1);
    assert_eq!(shapes[0]["kind"], "rectangle");
    assert_eq!(shapes[0]["id"], id);
    for (k, v) in [("x", x), ("y", 20.), ("width", 30.), ("height", 40.)] {
        assert_eq!(shapes[0][k].as_f64(), Some(v));
    }
}
fn fault_vertical(fault: Fault) {
    let f = Fixture::new();
    let original = f.root.join("original.xcs");
    let target = f.root.join("target.xcs");
    let id = f.handle.add_rectangle(10., 20., 30., 40.).unwrap();
    f.save(&original);
    let saved = f.handle.document();
    let original_bytes = fs::read(&original).unwrap();
    fs::write(&target, b"prior destination bytes").unwrap();
    f.handle.set_bounds(id, 11., 20., 30., 40.).unwrap();
    let edited = f.handle.document();
    let before = json!(f.handle.metadata());
    let before_disk = disk(&f.root);
    let before_stages = f.adapter.stages();
    f.adapter.arm(fault);
    let result = f.request("save_file", json!({"path":target}));
    assert!(!result.ok);
    assert_eq!(result.code.as_deref(), Some("file_error"));
    assert!(
        result
            .error
            .unwrap()
            .contains("injected staged persistence fault")
    );
    assert_eq!(json!(result.session), before);
    assert_eq!(json!(f.handle.metadata()), before);
    assert_eq!(f.handle.document(), edited);
    assert_eq!(disk(&f.root), before_disk);
    assert_eq!(
        f.adapter.stages(),
        before_stages + 1,
        "no fallback after fault"
    );
    let receipts = f
        .adapter
        .receipts()
        .into_iter()
        .filter(|e| e.stage == before_stages + 1)
        .collect::<Vec<_>>();
    let phases = receipts
        .iter()
        .map(|e| e.phase)
        .filter(|p| *p != "write")
        .collect::<Vec<_>>();
    let delegated: usize = receipts
        .iter()
        .filter(|r| r.phase == "write")
        .map(|r| r.bytes)
        .sum();
    assert!(delegated > 0);
    assert_eq!(phases.first(), Some(&"begin"));
    assert_eq!(phases.last(), Some(&"drop_reaped"));
    match fault {
        Fault::Prefix => {
            assert_eq!(
                phases,
                vec![
                    "begin",
                    "actual_prefix_verified",
                    "write_fault",
                    "drop_reaped"
                ]
            );
            assert!(delegated <= 13);
        }
        Fault::SyncBefore => assert_eq!(
            phases,
            vec!["begin", "sync_enter", "sync_before_fault", "drop_reaped"]
        ),
        Fault::SyncAfter => assert_eq!(
            phases,
            vec![
                "begin",
                "sync_enter",
                "sync_done",
                "sync_after_fault",
                "drop_reaped"
            ]
        ),
        Fault::Commit => assert_eq!(
            phases,
            vec![
                "begin",
                "sync_enter",
                "sync_done",
                "commit_enter",
                "commit_before_rename_fault",
                "drop_reaped"
            ]
        ),
    }
    assert!(f.request("undo", json!({})).ok);
    assert_eq!(f.handle.document(), saved);
    assert!(!f.handle.metadata().dirty);
    assert!(f.request("redo", json!({})).ok);
    assert_eq!(f.handle.document(), edited);
    assert!(f.handle.metadata().dirty);
    assert_eq!(disk(&f.root), before_disk);
    let m = f.handle.metadata();
    f.save(&target);
    let after = f.handle.metadata();
    assert_eq!(after.session_id, m.session_id);
    assert_eq!(after.document_id, m.document_id);
    assert_eq!(after.revision, m.revision + 1);
    assert_eq!(after.path.as_deref(), target.to_str());
    assert!(!after.dirty);
    assert_eq!((after.can_undo, after.can_redo), (m.can_undo, m.can_redo));
    assert_eq!(f.handle.document(), edited);
    assert_eq!(f.adapter.stages(), before_stages + 2);
    rectangle(&target, id, 11.);
    assert_eq!(fs::read(&original).unwrap(), original_bytes);
    let mut expected = before_disk;
    expected.insert(PathBuf::from("target.xcs"), fs::read(&target).unwrap());
    assert_eq!(disk(&f.root), expected);
    let success = f
        .adapter
        .receipts()
        .into_iter()
        .filter(|e| e.stage == before_stages + 2)
        .map(|e| e.phase)
        .filter(|p| *p != "write")
        .collect::<Vec<_>>();
    assert_eq!(
        success,
        vec![
            "begin",
            "sync_enter",
            "sync_done",
            "commit_enter",
            "commit_done",
            "drop_reaped"
        ]
    );
    eprintln!(
        "staged_fault_receipts={}",
        json!({"fault":format!("{fault:?}"),"failed":receipts,"retry":success,"disk_preserved":true,"scope":"pre-rename faults only"})
    );
}
#[test]
fn short_write_prefix_then_error_is_reaped_without_commit_and_next_save_succeeds() {
    fault_vertical(Fault::Prefix);
}
#[test]
fn sync_before_delegate_fault_reaps_complete_stage_and_next_save_succeeds() {
    fault_vertical(Fault::SyncBefore);
}
#[test]
fn sync_after_real_sync_fault_reaps_stage_before_commit_and_next_save_succeeds() {
    fault_vertical(Fault::SyncAfter);
}
#[test]
fn commit_refusal_after_real_write_sync_preserves_target_and_next_save_succeeds() {
    fault_vertical(Fault::Commit);
}
#[test]
fn stale_and_invalid_save_requests_never_begin_persistence() {
    let f = Fixture::new();
    let target = f.root.join("target.xcs");
    fs::write(&target, b"sentinel").unwrap();
    f.handle.add_rectangle(10., 20., 30., 40.).unwrap();
    let m = f.handle.metadata();
    let before = disk(&f.root);
    let document = f.handle.document();
    let stale = f.handle.request(LiveRequest {
        action: "save_file".into(),
        arguments: json!({"path":target}),
        expected_document_id: Some(m.document_id.clone()),
        expected_revision: Some(m.revision - 1),
        discard_document_id: None,
    });
    assert_eq!(stale.code.as_deref(), Some("stale_revision"));
    assert_eq!(json!(stale.session), json!(m));
    assert_eq!(disk(&f.root), before);
    assert_eq!(f.adapter.stages(), 0);
    let invalid = f.request("save_file", json!({"path":target,"unexpected":true}));
    assert_eq!(invalid.code.as_deref(), Some("invalid_arguments"));
    assert_eq!(json!(invalid.session), json!(m));
    assert_eq!(disk(&f.root), before);
    assert_eq!(f.handle.document(), document);
    let invalid_path = f.request("save_file", json!({"path":""}));
    assert_eq!(invalid_path.code.as_deref(), Some("file_error"));
    assert_eq!(json!(invalid_path.session), json!(m));
    assert_eq!(disk(&f.root), before);
    assert!(f.adapter.receipts().is_empty());
    f.save(&target);
    assert_eq!(f.adapter.stages(), 1);
}
#[test]
fn new_and_reactivated_projects_retain_the_same_persistence_backend() {
    let f = Fixture::new();
    let first = f.root.join("first.xcs");
    let second = f.root.join("second.xcs");
    let a = f.handle.add_rectangle(10., 20., 30., 40.).unwrap();
    f.save(&first);
    let first_meta = f.handle.metadata();
    assert!(f.request("new_project", json!({})).ok);
    let b = f.handle.add_rectangle(50., 20., 30., 40.).unwrap();
    let before = json!(f.handle.metadata());
    let before_disk = disk(&f.root);
    f.adapter.arm(Fault::Commit);
    let failed = f.request("save_file", json!({"path":second}));
    assert_eq!(failed.code.as_deref(), Some("file_error"));
    assert_eq!(json!(failed.session), before);
    assert_eq!(f.adapter.stages(), 2);
    assert_eq!(disk(&f.root), before_disk);
    f.save(&second);
    assert_eq!(f.adapter.stages(), 3);
    rectangle(&second, b, 50.);
    assert!(
        f.request(
            "switch_project",
            json!({"document_id":first_meta.document_id})
        )
        .ok
    );
    f.handle.set_bounds(a, 12., 20., 30., 40.).unwrap();
    f.adapter.arm(Fault::SyncAfter);
    let snapshot = disk(&f.root);
    let metadata = json!(f.handle.metadata());
    let refused = f.request("save_file", json!({"path":first}));
    assert_eq!(refused.code.as_deref(), Some("file_error"));
    assert_eq!(json!(refused.session), metadata);
    assert_eq!(f.adapter.stages(), 4);
    assert_eq!(disk(&f.root), snapshot);
    f.save(&first);
    assert_eq!(f.adapter.stages(), 5);
    rectangle(&first, a, 12.);
    rectangle(&second, b, 50.);
}
