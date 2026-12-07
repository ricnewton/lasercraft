//! Fixture-local execution bytes. Readonly copies plus final identity/hash checks
//! are operational evidence, not adversarial replace-and-restore or exec-FD custody.
use super::json;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
};
#[derive(Clone)]
struct Pin {
    source: PathBuf,
    path: PathBuf,
    sha256: String,
    bytes: u64,
    dev: u64,
    ino: u64,
}
pub(super) struct Launch {
    pub path: PathBuf,
    pub sha256: String,
    pub invocation: usize,
}
pub(super) struct AdapterPins {
    root: PathBuf,
    pins: BTreeMap<String, Pin>,
    attempted: usize,
    reaped: usize,
    finalized: bool,
}
impl AdapterPins {
    pub(super) fn new(root: &Path) -> Self {
        fs::create_dir(root.join("adapter-binary-pins")).unwrap();
        Self {
            root: root.to_path_buf(),
            pins: BTreeMap::new(),
            attempted: 0,
            reaped: 0,
            finalized: false,
        }
    }
    fn copy_source(&mut self, name: &str, source: &Path) -> Result<(), String> {
        if self.finalized || self.pins.contains_key(name) || self.pins.len() >= 2 {
            return Err("binary pin fixture closed, duplicate or full".into());
        }
        if Path::new(name).file_name().and_then(|n| n.to_str()) != Some(name) {
            return Err("invalid binary basename".into());
        }
        let original = fs::symlink_metadata(source).map_err(|e| e.to_string())?;
        if !original.file_type().is_file() || original.permissions().mode() & 0o111 == 0 {
            return Err(format!(
                "build explicit executable before adapter test: {}",
                source.display()
            ));
        }
        let path = self.root.join("adapter-binary-pins").join(name);
        if fs::symlink_metadata(&path).is_ok() {
            return Err("binary pin path already exists".into());
        }
        let bytes = fs::copy(source, &path).map_err(|e| e.to_string())?;
        let mut permissions = fs::metadata(&path)
            .map_err(|e| e.to_string())?
            .permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&path, permissions).map_err(|e| e.to_string())?;
        let metadata = fs::symlink_metadata(&path).map_err(|e| e.to_string())?;
        if !metadata.file_type().is_file()
            || !metadata.permissions().readonly()
            || (metadata.dev(), metadata.ino()) == (original.dev(), original.ino())
        {
            return Err("binary pin is not independent readonly regular copy".into());
        }
        let sha256 = format!(
            "{:x}",
            Sha256::digest(fs::read(&path).map_err(|e| e.to_string())?)
        );
        self.pins.insert(
            name.into(),
            Pin {
                source: source.to_path_buf(),
                path,
                sha256,
                bytes,
                dev: metadata.dev(),
                ino: metadata.ino(),
            },
        );
        let rows=self.pins.iter().map(|(name,p)|json!({"name":name,"source":p.source,"path":p.path,"sha256":p.sha256,"bytes":p.bytes,"readonly":true,"dev":p.dev,"ino":p.ino})).collect::<Vec<_>>();
        fs::write(
            self.root.join("adapter-binaries-initial.json"),
            serde_json::to_vec_pretty(&rows).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())
    }
    pub(super) fn begin(&mut self, name: &str) -> Launch {
        assert!(!self.finalized, "binary pin fixture already finalized");
        if !self.pins.contains_key(name) {
            assert!(
                matches!(name, "lasercraft-cli" | "lasercraft-mcp"),
                "unregistered adapter executable"
            );
            let executable = std::env::current_exe().unwrap();
            let source = executable.parent().unwrap().parent().unwrap().join(name);
            self.copy_source(name, &source).unwrap();
        }
        self.attempted += 1;
        let pin = &self.pins[name];
        Launch {
            path: pin.path.clone(),
            sha256: pin.sha256.clone(),
            invocation: self.attempted,
        }
    }
    pub(super) fn reaped(&mut self) {
        self.reaped += 1;
    }
    pub(super) fn verify(&mut self) -> Result<(), String> {
        if self.finalized {
            return Err("binary pin fixture already finalized".into());
        }
        self.finalized = true;
        if self.attempted != self.reaped {
            return Err("adapter invocation did not finish/reap".into());
        }
        let mut rows = Vec::new();
        for (name, pin) in &self.pins {
            let metadata = fs::symlink_metadata(&pin.path).map_err(|e| e.to_string())?;
            if !metadata.file_type().is_file()
                || !metadata.permissions().readonly()
                || metadata.permissions().mode() & 0o111 == 0
                || (metadata.dev(), metadata.ino()) != (pin.dev, pin.ino)
            {
                return Err(format!("{name} pin identity/permissions changed"));
            }
            let final_sha256 = format!(
                "{:x}",
                Sha256::digest(fs::read(&pin.path).map_err(|e| e.to_string())?)
            );
            if final_sha256 != pin.sha256 || metadata.len() != pin.bytes {
                return Err(format!("{name} pinned bytes changed"));
            }
            rows.push(json!({"name":name,"source":pin.source,"path":pin.path,"initial_sha256":pin.sha256,"final_sha256":final_sha256,"bytes":pin.bytes,"readonly":true,"executable":true,"dev":pin.dev,"ino":pin.ino}));
        }
        fs::write(self.root.join("adapter-binaries-final.json"),serde_json::to_vec_pretty(&json!({"verification_complete":true,"attempted_invocations":self.attempted,"reaped_invocations":self.reaped,"pins":rows})).map_err(|e|e.to_string())?).map_err(|e|e.to_string())
    }
}
#[test]
fn source_replacement_does_not_change_executed_pin_and_pin_tampering_fails_final_verification() {
    let root = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/reliability"))
        .join("adapter-pin-helper")
        .join(format!("{:032x}", rand::random::<u128>()));
    fs::create_dir_all(&root).unwrap();
    let original = b"#!/bin/sh\nprintf '%s\\n' '{\"value\":\"original\"}'\n";
    let changed = b"#!/bin/sh\nprintf '%s\\n' '{\"value\":\"changed\"}'\n";
    let source = root.join("source");
    fs::write(&source, original).unwrap();
    fs::set_permissions(&source, fs::Permissions::from_mode(0o755)).unwrap();
    let positive = root.join("positive");
    fs::create_dir(&positive).unwrap();
    let mut pins = AdapterPins::new(&positive);
    pins.copy_source("pin-probe", &source).unwrap();
    fs::write(&source, changed).unwrap();
    let replies = super::invoke(&mut pins, "pin-probe", "unused", &[], &positive);
    assert_eq!(replies, vec![json!({"value":"original"})]);
    pins.verify().unwrap();
    let negative = root.join("negative");
    fs::create_dir(&negative).unwrap();
    let mut tampered = AdapterPins::new(&negative);
    tampered.copy_source("pin-probe", &source).unwrap();
    let path = tampered.pins["pin-probe"].path.clone();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(&path, original).unwrap();
    let mut permissions = fs::metadata(&path).unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&path, permissions).unwrap();
    let failure = tampered.verify().unwrap_err();
    assert!(failure.contains("pinned bytes changed"), "{failure}");
    assert!(!negative.join("adapter-binaries-final.json").exists());
    fs::write(root.join("helper-result.json"),serde_json::to_vec_pretty(&json!({"source_changed_after_copy":true,"executed_pin":replies,"tamper_rejected":failure,"failed_final_receipt_absent":true,"source_sha256":format!("{:x}",Sha256::digest(include_bytes!("adapter_pins.rs")))})).unwrap()).unwrap();
    eprintln!("Adapter pin helper evidence: {}", root.display());
}
