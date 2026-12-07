//! Public material authority boundaries, using captured requests and a real save
//! callback as a Session-lock receipt. No private state or network services.
use lasercraft::{
    device::DeviceOwner,
    io::{FilesystemProjectPersistence, ProjectPersistence, StagedProjectWrite},
    material_catalogue::{Catalogue, CatalogueCache, Thickness},
    output::OutputScope,
    session::{LiveRequest, NetworkServices, SessionDependencies, SessionHandle, SessionOwner},
    text::FontRegistry,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, mpsc},
    thread,
    time::Duration,
};

struct Fixture {
    owner: SessionOwner,
    h: SessionHandle,
    root: PathBuf,
    cache: PathBuf,
    digest: Option<String>,
    ids: [u64; 2],
}
fn sha(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
impl Fixture {
    fn new(backend: Arc<dyn ProjectPersistence>, loaded: bool) -> Self {
        let root = std::env::var_os("CARGO_TARGET_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/reliability")
            })
            .join("material-authority-boundaries")
            .join(format!("{:032x}", rand::random::<u128>()));
        fs::create_dir_all(&root).unwrap();
        let owner = SessionOwner::new_with_dependencies_and_project_persistence(
            SessionDependencies {
                device: DeviceOwner::new(None),
                fonts: FontRegistry::bundled(),
                network_services: NetworkServices::Disabled,
            },
            backend,
        )
        .unwrap();
        let h = owner.client();
        let a = h.add_rectangle(20., 30., 7., 9.).unwrap();
        let b = h.add_rectangle(70., 80., 11., 13.).unwrap();
        let cache = root.join("catalogue.json");
        let mut catalogue: Catalogue = serde_json::from_slice(include_bytes!(
            "../../tests/fixtures/material-context/birch1137.json"
        ))
        .unwrap();
        catalogue.provenance.material_count = 1;
        catalogue.provenance.recipe_count = catalogue.materials[0].raw_detail["machineParas"]
            .as_array()
            .unwrap()
            .len();
        // Cache writer is setup only. Expected preview settings below are literal
        // third-corpus values, never derived from its decoder/projector.
        CatalogueCache::new(cache.clone())
            .replace(&catalogue)
            .unwrap();
        let mut f = Self {
            owner,
            h,
            root,
            cache,
            digest: None,
            ids: [a, b],
        };
        if loaded {
            f.load();
        }
        f.select(a);
        fs::write(f.root.join("source-bindings.json"), serde_json::to_vec_pretty(&json!({
            "test":sha(include_bytes!("material_authority_boundaries.rs")),
            "fixture":sha(include_bytes!("../../tests/fixtures/material-context/birch1137.json")),
            "session":sha(include_bytes!("../../src/session.rs")),
            "controller":sha(include_bytes!("../../src/controller.rs")),
            "automation":sha(include_bytes!("../../src/automation.rs")),
            "scope":"finite public Session preview and nonblocking digest; explicit foreground Owner, fonts, Disabled services; no native/HTTP/device proof"
        })).unwrap()).unwrap();
        eprintln!("Material authority evidence: {}", f.root.display());
        f
    }
    fn request(&self, action: &str, arguments: Value) -> LiveRequest {
        let m = self.h.metadata();
        LiveRequest {
            action: action.into(),
            arguments,
            expected_document_id: Some(m.document_id),
            expected_revision: Some(m.revision),
            discard_document_id: None,
        }
    }
    fn ok(&self, action: &str, args: Value) -> Value {
        let r = self.h.request(self.request(action, args));
        assert!(r.ok, "{action}: {r:?}");
        r.result.unwrap()
    }
    fn select(&self, id: u64) {
        self.ok("select_targets",json!({"targets":[{"kind":"shape","id":id}],"change":"replace","expected_selection_epoch":self.h.editor_snapshot().1.selection_epoch}));
    }
    fn load(&mut self) {
        self.digest = Some(
            self.ok("load_material_catalogue", json!({"path":self.cache}))["snapshot_sha256"]
                .as_str()
                .unwrap()
                .to_owned(),
        );
    }
    fn preview_request(&self) -> LiveRequest {
        let state = self.ok(
            "canvas_material_state",
            json!({"scope":OutputScope::PRIMARY}),
        );
        let choices=[("score","VECTOR_ENGRAVING",1087245), ("fill","FILL_VECTOR_ENGRAVING",1087246), ("cut","VECTOR_CUTTING",1087248)].into_iter().map(|(operation,processing_type,variant_id)|json!({
            "operation":operation,"variant_id":variant_id,"recipe_key":{"material_id":1137,"device_code":"ZH009","head_code":"LASER","laser_source_code":"blue","laser_power_code":"20","processing_mode":"LASER_PLANE","processing_type":processing_type,"thickness":Thickness::SourceDecimal("3".into()),"plan_type":null}
        })).collect::<Vec<_>>();
        self.request("preview_canvas_material",json!({"scope":OutputScope::PRIMARY,"material_choice":{"kind":"catalogue","material_id":1137},"explicit_variants":choices,"expected_catalogue_sha256":self.digest,"expected_selection_epoch":state["selection_epoch"],"expected_context_fingerprint":state["context_fingerprint"]}))
    }
    fn snapshot(&self) -> Value {
        let (document, vector, metadata) = self.h.editor_snapshot();
        json!({"document":document,"vector":vector,"metadata":metadata,"digest":Some(self.h.editor().catalogue_digest.clone()),"preferences":self.h.preferences(),"canvas":self.ok("canvas_material_state",json!({"scope":OutputScope::PRIMARY}))})
    }
    fn valid_preview(&self) -> Value {
        let before = self.snapshot();
        let r = self.h.request(self.preview_request());
        assert!(r.ok, "{r:?}");
        let result = r.result.unwrap();
        check_preview(&result, &self.ids);
        assert_eq!(
            self.snapshot(),
            before,
            "preview changed captured public document/vector/metadata/preferences/canvas state"
        );
        result
    }
    fn refusal_then_preview(
        &self,
        label: &str,
        old: LiveRequest,
        code: &str,
        message: Option<&str>,
    ) {
        let before = self.snapshot();
        let r = self.h.request(old.clone());
        assert!(!r.ok, "{label}: {r:?}");
        assert_eq!(r.code.as_deref(), Some(code), "{label}: {r:?}");
        if let Some(message) = message {
            assert!(
                r.error.as_deref().unwrap_or("").contains(message),
                "{label}: {r:?}"
            );
        }
        assert_eq!(
            self.snapshot(),
            before,
            "{label}: refusal changed public state or Redo"
        );
        self.valid_preview();
        fs::write(self.root.join(format!("{label}.json")),serde_json::to_vec_pretty(&json!({"captured_request":old,"refusal":r,"before":before,"after":self.snapshot(),"next_valid_preview":true})).unwrap()).unwrap();
    }
    fn finish(&self) {
        self.owner
            .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
            .unwrap();
    }
}
// Literal observable result oracle; input IDs come only from public add results.
fn check_preview(v: &Value, ids: &[u64; 2]) {
    let rows = v["bindings"].as_array().expect("preview bindings");
    assert_eq!(
        rows.iter()
            .map(|r| r["shape_id"].as_u64().unwrap())
            .collect::<Vec<_>>(),
        ids.to_vec()
    );
    for row in rows {
        assert_eq!(row["score"]["settings"]["power_percent"], 50.);
        assert_eq!(row["score"]["settings"]["speed_mm_s"], 75.);
        assert_eq!(row["score"]["settings"]["passes"], 1);
        assert_eq!(row["cut"]["settings"]["power_percent"], 90.);
        assert_eq!(row["cut"]["settings"]["speed_mm_s"], 6.);
        assert_eq!(row["cut"]["settings"]["passes"], 1);
        assert_eq!(row["fill"]["settings"]["power_percent"], 40.);
        assert_eq!(row["fill"]["settings"]["speed_mm_s"], 200.);
        assert_eq!(row["fill"]["settings"]["passes"], 1);
        assert_eq!(row["fill"]["settings"]["density_lines_per_cm"], 100);
    }
}
#[test]
fn public_preview_rejects_captured_revision_selection_context_catalogue_and_document_authorities() {
    let mut f = Fixture::new(Arc::new(FilesystemProjectPersistence), true);
    let first = f.valid_preview();
    let old = f.preview_request();
    f.h.add_rectangle(150., 160., 3., 4.).unwrap();
    let redo_document = f.h.document();
    f.ok("undo", json!({})); // Same geometry, genuinely later revision and real Redo.
    assert!(f.h.metadata().can_redo);
    f.refusal_then_preview("captured_revision", old, "stale_revision", None);
    let old = f.preview_request();
    f.select(f.ids[1]);
    f.select(f.ids[0]); // Same selected target, genuinely later epoch.
    assert!(f.h.metadata().can_redo);
    f.refusal_then_preview(
        "captured_selection",
        old,
        "validation_error",
        Some("Material context or selection changed"),
    );
    f.ok("redo", json!({}));
    assert_eq!(
        f.h.document(),
        redo_document,
        "preview refusals must preserve actual Redo payload"
    );
    f.ok("undo", json!({}));
    f.select(f.ids[0]);
    let mut old = f.preview_request();
    let mut apply = old.clone();
    apply.action = "apply_canvas_material".into();
    assert!(f.h.request(apply).ok);
    let fresh = f.preview_request();
    old.arguments["expected_selection_epoch"] = fresh.arguments["expected_selection_epoch"].clone();
    let m = f.h.metadata();
    old.expected_document_id = Some(m.document_id);
    old.expected_revision = Some(m.revision);
    f.refusal_then_preview(
        "captured_context",
        old,
        "validation_error",
        Some("Material context or selection changed"),
    );
    let old = f.preview_request();
    let mut changed: Catalogue = serde_json::from_slice(include_bytes!(
        "../../tests/fixtures/material-context/birch1137.json"
    ))
    .unwrap();
    changed.provenance.material_count = 1;
    changed.provenance.recipe_count = changed.materials[0].raw_detail["machineParas"]
        .as_array()
        .unwrap()
        .len();
    changed
        .provenance
        .extension_version
        .push_str("-independent-replacement");
    let replacement = f.root.join("replacement.json");
    CatalogueCache::new(replacement.clone())
        .replace(&changed)
        .unwrap();
    let next = f.ok("load_material_catalogue", json!({"path":replacement}))["snapshot_sha256"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_ne!(Some(next.clone()), f.digest);
    f.digest = Some(next);
    f.refusal_then_preview(
        "captured_catalogue",
        old,
        "validation_error",
        Some("Catalogue changed"),
    );
    let old = f.preview_request();
    assert!(f.h.action("new_document", json!({}), true).ok);
    assert_ne!(
        f.h.metadata().document_id,
        old.expected_document_id.clone().unwrap()
    );
    f.ids = [
        f.h.add_rectangle(20., 30., 7., 9.).unwrap(),
        f.h.add_rectangle(70., 80., 11., 13.).unwrap(),
    ];
    f.select(f.ids[0]);
    f.refusal_then_preview("captured_document", old, "stale_revision", None);
    // Qualify the literal response oracle with a valid decoded response whose
    // exact setting or identity was corrupted; no production source mutation.
    let mut wrong = first.clone();
    wrong["bindings"][0]["cut"]["settings"]["power_percent"] = json!(91.);
    let old_ids = first["bindings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["shape_id"].as_u64().unwrap())
        .collect::<Vec<_>>();
    let old_ids = [old_ids[0], old_ids[1]];
    assert!(std::panic::catch_unwind(|| check_preview(&wrong, &old_ids)).is_err());
    let mut duplicate = first;
    duplicate["bindings"][1]["shape_id"] = duplicate["bindings"][0]["shape_id"].clone();
    assert!(std::panic::catch_unwind(|| check_preview(&duplicate, &old_ids)).is_err());
    f.finish();
}

struct SaveGate {
    entered: mpsc::SyncSender<()>,
    release: Mutex<mpsc::Receiver<()>>,
}
impl ProjectPersistence for SaveGate {
    fn begin(&self, path: &Path) -> io::Result<Box<dyn StagedProjectWrite>> {
        self.entered
            .send(())
            .map_err(|_| io::Error::other("observer closed"))?;
        self.release
            .lock()
            .map_err(|_| io::Error::other("gate poisoned"))?
            .recv_timeout(Duration::from_secs(5))
            .map_err(|_| io::Error::other("infrastructure gate watchdog"))?;
        FilesystemProjectPersistence.begin(path)
    }
}
#[test]
fn public_digest_distinguishes_unloaded_busy_and_loaded_then_recovers_after_actual_save_lock() {
    let (entered, arrivals) = mpsc::sync_channel(1);
    let (release, released) = mpsc::sync_channel(1);
    let mut f = Fixture::new(
        Arc::new(SaveGate {
            entered,
            release: Mutex::new(released),
        }),
        false,
    );
    assert_eq!(f.h.editor().catalogue_digest, None);
    for loaded in [false, true] {
        if loaded {
            f.load();
        }
        let expected = Some(f.digest.clone());
        let before = f.h.document();
        let req = f.request(
            "save_file",
            json!({"path":f.root.join(if loaded{"loaded.lcraft"}else{"unloaded.lcraft"})}),
        );
        let caller = f.h.clone();
        let saving = thread::spawn(move || caller.request(req));
        let receipt = arrivals.recv_timeout(Duration::from_secs(2));
        let caller = f.h.clone();
        let (done, result) = mpsc::sync_channel(1);
        let observing = thread::spawn(move || {
            let _ = done.send(Some(caller.editor().catalogue_digest.clone()));
        });
        // An accidental blocking accessor is bounded by this external watchdog.
        // Always release and join both callers before asserting, including red.
        let observed = result.recv_timeout(Duration::from_secs(1));
        let _ = release.try_send(());
        let saved = saving.join();
        let observer_join = observing.join();
        assert!(
            receipt.is_ok(),
            "real save never entered configured backend"
        );
        assert_eq!(
            observed.unwrap(),
            expected,
            "a held Session still publishes the digest it last released"
        );
        let saved = saved.unwrap();
        observer_join.unwrap();
        assert!(saved.ok, "{saved:?}");
        assert_eq!(f.h.document(), before);
        assert_eq!(Some(f.h.editor().catalogue_digest.clone()), expected);
        let status = f.ok("material_catalogue_status", json!({}));
        assert_eq!(status["loaded"], loaded);
        if loaded {
            assert_eq!(status["snapshot_sha256"], f.digest.clone().unwrap());
        }
        assert!(
            fs::read_dir(&f.root).unwrap().all(|e| !e
                .unwrap()
                .file_name()
                .to_string_lossy()
                .contains(".tmp-"))
        );
    }
    f.finish();
}
