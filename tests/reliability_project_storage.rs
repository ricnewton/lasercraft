//! Actual filesystem refusal boundaries through public Session requests.
//! No GUI/device transport is started.
#![cfg(unix)]
use lasercraft::{
    device::DeviceOwner,
    session::{
        LiveReply, LiveRequest, NetworkServices, SessionDependencies, SessionHandle, SessionOwner,
    },
    text::FontRegistry,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    io::{Cursor, Read},
    path::{Path, PathBuf},
};

struct Fixture {
    owner: SessionOwner,
    handle: SessionHandle,
    root: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("project-storage-{:016x}", rand::random::<u64>()));
        fs::create_dir(&root).unwrap();
        let owner = SessionOwner::new_with_dependencies(SessionDependencies {
            device: DeviceOwner::new(None),
            fonts: FontRegistry::bundled(),
            network_services: NetworkServices::Disabled,
        })
        .unwrap();
        let handle = owner.client();
        eprintln!(
            "storage_source_binding={}",
            json!({
            "test_sha256":format!("{:x}",Sha256::digest(include_bytes!("reliability_project_storage.rs"))),
            "session_sha256":format!("{:x}",Sha256::digest(include_bytes!("../src/session.rs"))),
            "automation_sha256":format!("{:x}",Sha256::digest(include_bytes!("../src/automation.rs"))),
            "io_sha256":format!("{:x}",Sha256::digest(include_bytes!("../crates/model/src/io.rs"))),
            "lock_sha256":format!("{:x}",Sha256::digest(include_bytes!("../Cargo.lock"))),
            "root":root,"scope":"actual reserve/final-rename failures; no injected write/sync/crash failure"})
        );
        Self {
            owner,
            handle,
            root,
        }
    }
    fn request(&self, action: &str, arguments: Value) -> LiveReply {
        let m = self.handle.metadata();
        self.handle.request(LiveRequest {
            action: action.into(),
            arguments,
            expected_document_id: Some(m.document_id),
            expected_revision: Some(m.revision),
            discard_document_id: None,
        })
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.owner.shutdown(lasercraft::session::SHUTDOWN_LIMIT);
    }
}

// Include directories and exact file bytes: an orphan sibling temp changes this snapshot.
fn disk(root: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
    fn visit(root: &Path, path: &Path, result: &mut BTreeMap<PathBuf, Option<Vec<u8>>>) {
        for entry in fs::read_dir(path).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            let kind = entry.file_type().unwrap();
            assert!(!kind.is_symlink());
            let relative = path.strip_prefix(root).unwrap().to_path_buf();
            if kind.is_dir() {
                result.insert(relative, None);
                visit(root, &path, result);
            } else {
                result.insert(relative, Some(fs::read(path).unwrap()));
            }
        }
    }
    let mut result = BTreeMap::new();
    visit(root, root, &mut result);
    result
}
fn assert_rectangle_archive(path: &Path, id: u64, coords: [f64; 4]) {
    // Independent ZIP/JSON inspection; no production decoder/expected-byte generator.
    let mut zip = zip::ZipArchive::new(Cursor::new(fs::read(path).unwrap())).unwrap();
    let mut bytes = Vec::new();
    zip.by_name("document.json")
        .unwrap()
        .read_to_end(&mut bytes)
        .unwrap();
    let design: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(design["format"], "lasercraft-design");
    assert_eq!(design["sheets"].as_array().unwrap().len(), 1);
    let shapes = design["sheets"][0]["document"]["shapes"]
        .as_array()
        .unwrap();
    assert_eq!(shapes.len(), 1);
    assert_eq!(shapes[0]["kind"], "rectangle");
    assert_eq!(shapes[0]["id"], id);
    for (key, expected) in ["x", "y", "width", "height"].into_iter().zip(coords) {
        assert_eq!(shapes[0][key].as_f64(), Some(expected));
    }
}
fn exercise(reservation_failure: bool) {
    let f = Fixture::new();
    let original = f.root.join("original.xcs");
    let id = f.handle.add_rectangle(10., 20., 30., 40.).unwrap();
    assert!(f.request("save_file", json!({"path":original})).ok);
    let original_bytes = fs::read(&original).unwrap();
    assert_rectangle_archive(&original, id, [10., 20., 30., 40.]);
    let saved_document = f.handle.document();
    f.handle.set_bounds(id, 11., 22., 33., 44.).unwrap();
    let dirty_document = f.handle.document();
    let collision = f.root.join("collision");
    let destination = if reservation_failure {
        fs::write(&collision, b"parent is a regular file; preserve me").unwrap();
        collision.join("child.xcs")
    } else {
        fs::create_dir(&collision).unwrap();
        fs::write(
            collision.join("sentinel"),
            b"existing destination directory",
        )
        .unwrap();
        collision.clone()
    };
    let before_disk = disk(&f.root);
    let before_meta = json!(f.handle.metadata());
    assert_eq!(before_meta["path"], original.to_str().unwrap());
    assert_eq!(before_meta["dirty"], true);
    let failed = f.request("save_file", json!({"path":destination}));
    assert!(!failed.ok, "{failed:?}");
    assert_eq!(failed.code.as_deref(), Some("file_error"));
    assert_eq!(json!(failed.session), before_meta);
    assert_eq!(json!(f.handle.metadata()), before_meta);
    assert_eq!(f.handle.document(), dirty_document);
    assert_eq!(
        disk(&f.root),
        before_disk,
        "failed SaveAs left disk effects or an orphan temp"
    );
    assert_eq!(fs::read(&original).unwrap(), original_bytes);
    eprintln!(
        "filesystem_refusal={}",
        json!({"phase":if reservation_failure {"temporary_reservation_parent_not_directory"} else {"final_rename_file_over_directory"},"code":failed.code,"error":failed.error,"disk_unchanged":true,"metadata_unchanged":true})
    );

    // History authority survives the failed SaveAs, including the original save baseline.
    assert!(f.request("undo", json!({})).ok);
    assert_eq!(f.handle.document(), saved_document);
    assert!(!f.handle.metadata().dirty);
    assert!(f.handle.metadata().can_redo);
    assert!(f.request("redo", json!({})).ok);
    assert_eq!(f.handle.document(), dirty_document);
    assert!(f.handle.metadata().dirty);
    assert_eq!(disk(&f.root), before_disk);

    // Refusals must not even replace an existing valid regular destination.
    let retry = f.root.join("retry.xcs");
    fs::write(&retry, &original_bytes).unwrap();
    let guarded_disk = disk(&f.root);
    let current = f.handle.metadata();
    let stale = f.handle.request(LiveRequest {
        action: "save_file".into(),
        arguments: json!({"path":retry}),
        expected_document_id: Some(current.document_id.clone()),
        expected_revision: Some(current.revision - 1),
        discard_document_id: None,
    });
    assert_eq!(stale.code.as_deref(), Some("stale_revision"));
    assert_eq!(json!(stale.session), json!(current));
    let invalid = f.request("save_file", json!({"path":retry,"unexpected":true}));
    assert_eq!(invalid.code.as_deref(), Some("invalid_arguments"));
    assert_eq!(json!(invalid.session), json!(current));
    assert_eq!(f.handle.document(), dirty_document);
    assert_eq!(disk(&f.root), guarded_disk);

    let success = f.request("save_file", json!({"path":retry}));
    assert!(success.ok, "{success:?}");
    let after = f.handle.metadata();
    assert_eq!(after.session_id, current.session_id);
    assert_eq!(after.document_id, current.document_id);
    assert_eq!(after.path.as_deref(), retry.to_str());
    assert_eq!(after.revision, current.revision + 1);
    assert!(!after.dirty);
    assert_eq!(after.can_undo, current.can_undo);
    assert_eq!(after.can_redo, current.can_redo);
    assert_eq!(f.handle.document(), dirty_document);
    assert_rectangle_archive(&retry, id, [11., 22., 33., 44.]);
    let mut expected_disk = guarded_disk;
    expected_disk.insert(PathBuf::from("retry.xcs"), Some(fs::read(&retry).unwrap()));
    assert_eq!(disk(&f.root), expected_disk);
    assert_eq!(fs::read(&original).unwrap(), original_bytes);
    assert_ne!(fs::read(&retry).unwrap(), original_bytes);
    f.owner
        .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
        .unwrap();
}
#[test]
fn save_as_parent_file_collision_preserves_disk_state_history_and_retries() {
    exercise(true);
}
#[test]
fn save_as_final_directory_collision_reaps_temp_preserves_state_and_retries() {
    exercise(false);
}

#[test]
fn save_as_symlinked_parent_failure_and_retry_bind_the_real_file_without_retargeting_link() {
    use std::os::unix::{fs::MetadataExt, fs::symlink};
    let f = Fixture::new();
    let real = f.root.join("real");
    fs::create_dir(&real).unwrap();
    let alias = f.root.join("alias");
    symlink(&real, &alias).unwrap();
    let alias_inode = fs::symlink_metadata(&alias).unwrap().ino();
    let original = real.join("original.xcs");
    let id = f.handle.add_rectangle(10., 20., 30., 40.).unwrap();
    assert!(f.request("save_file", json!({"path":original})).ok);
    let original_bytes = fs::read(&original).unwrap();
    let saved = f.handle.document();
    f.handle.set_bounds(id, 15., 25., 35., 45.).unwrap();
    let edited = f.handle.document();
    let collision = real.join("collision.xcs");
    fs::create_dir(&collision).unwrap();
    fs::write(collision.join("sentinel"), b"real directory remains intact").unwrap();
    let before_disk = disk(&real);
    let before_meta = json!(f.handle.metadata());
    let refused = f.request("save_file", json!({"path":alias.join("collision.xcs")}));
    assert_eq!(refused.code.as_deref(), Some("file_error"));
    assert!(!refused.ok);
    assert_eq!(json!(refused.session), before_meta);
    assert_eq!(json!(f.handle.metadata()), before_meta);
    assert_eq!(f.handle.document(), edited);
    assert_eq!(disk(&real), before_disk);
    assert_eq!(fs::symlink_metadata(&alias).unwrap().ino(), alias_inode);
    assert_eq!(fs::read_link(&alias).unwrap(), real);
    assert_eq!(
        fs::read(alias.join("original.xcs")).unwrap(),
        original_bytes
    );
    assert!(f.request("undo", json!({})).ok);
    assert_eq!(f.handle.document(), saved);
    assert!(!f.handle.metadata().dirty);
    assert!(f.request("redo", json!({})).ok);
    assert_eq!(f.handle.document(), edited);
    assert!(f.handle.metadata().dirty);
    assert_eq!(disk(&real), before_disk);

    // The current revision authorizes this save. A path alias is not a stale revision.
    let current = f.handle.metadata();
    let retry = alias.join("original.xcs");
    let saved_alias = f.request("save_file", json!({"path":retry}));
    assert!(saved_alias.ok, "{saved_alias:?}");
    let after = f.handle.metadata();
    assert_eq!(after.session_id, current.session_id);
    assert_eq!(after.document_id, current.document_id);
    assert_eq!(after.path.as_deref(), retry.to_str());
    assert_eq!(after.revision, current.revision + 1);
    assert!(!after.dirty);
    assert_eq!(after.can_undo, current.can_undo);
    assert_eq!(after.can_redo, current.can_redo);
    assert_eq!(f.handle.document(), edited);
    assert_eq!(fs::symlink_metadata(&alias).unwrap().ino(), alias_inode);
    assert_eq!(fs::read_link(&alias).unwrap(), real);
    assert_rectangle_archive(&original, id, [15., 25., 35., 45.]);
    assert_eq!(fs::read(&retry).unwrap(), fs::read(&original).unwrap());
    assert_ne!(fs::read(&original).unwrap(), original_bytes);
    let mut expected_disk = before_disk;
    expected_disk.insert(
        PathBuf::from("original.xcs"),
        Some(fs::read(&original).unwrap()),
    );
    assert_eq!(disk(&real), expected_disk);
    let mut root_entries = fs::read_dir(&f.root)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect::<Vec<_>>();
    root_entries.sort();
    assert_eq!(root_entries, vec!["alias", "real"]);
    eprintln!(
        "alias_save_receipt={}",
        json!({"refusal_code":refused.code,
        "refusal_error":refused.error,"real_target_updated":true,"alias_inode_unchanged":true,
        "path":after.path,"revision":after.revision,"scope":"symlinked parent; not final-component symlink or concurrent retargeting"})
    );
    f.owner
        .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
        .unwrap();
}
