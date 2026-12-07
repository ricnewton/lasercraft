//! Actual public search publication after a catalogue
//! replacement while either provider stage is held. No HTTP timeout claim.
use lasercraft::{
    device::DeviceOwner,
    material_catalogue::{Catalogue, CatalogueCache},
    material_provider::{MaterialCancellation, MaterialProvider, MaterialRequest},
    output::OutputScope,
    session::{LiveRequest, NetworkServices, SessionDependencies, SessionHandle, SessionOwner},
    text::FontRegistry,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};

#[derive(Clone, Copy, Debug)]
enum Stage {
    Page,
    Taxonomy,
}
struct Provider {
    stage: Stage,
    hold: AtomicBool,
    arrived: mpsc::SyncSender<()>,
    resume: Mutex<mpsc::Receiver<()>>,
    calls: Mutex<Vec<MaterialRequest>>,
}
impl MaterialProvider for Provider {
    fn request(
        &self,
        request: &MaterialRequest,
        _: &MaterialCancellation,
    ) -> Result<Vec<u8>, String> {
        self.calls.lock().unwrap().push(request.clone());
        let selected = matches!(
            (self.stage, request),
            (Stage::Page, MaterialRequest::Page { .. })
                | (Stage::Taxonomy, MaterialRequest::Taxonomy)
        );
        if selected && self.hold.swap(false, Ordering::SeqCst) {
            self.arrived.send(()).map_err(|e| e.to_string())?;
            self.resume
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(5))
                .map_err(|e| format!("test hold infrastructure watchdog: {e}"))?;
        }
        // Literal independent provider bytes, never production expected-output generation.
        Ok(match request {
            MaterialRequest::Page { .. } => br#"{"code":0,"data":{"pagination":{"total":1,"current":1,"pageSize":1},"materials":[{"id":7,"channel":"xtool","name":{"en":"Independent page"},"thickness":3}]}}"#.to_vec(),
            MaterialRequest::Taxonomy => br#"{"code":0,"data":[{"code":"Wood","name":{"en":"Wood"},"children":[]}]}"#.to_vec(),
            MaterialRequest::Detail { .. } => return Err("Unexpected detail request in page fixture".into()),
        })
    }
}
// Scope unwinding must release the provider before scoped thread joining.
struct Release(Option<mpsc::SyncSender<()>>);
impl Release {
    fn send(&mut self) {
        if let Some(tx) = self.0.take() {
            let _ = tx.try_send(());
        }
    }
}
impl Drop for Release {
    fn drop(&mut self) {
        self.send();
    }
}
fn owner(provider: Arc<Provider>) -> SessionOwner {
    SessionOwner::new_with_dependencies_and_material_provider(
        SessionDependencies {
            device: DeviceOwner::new(None),
            fonts: FontRegistry::bundled(),
            network_services: NetworkServices::Disabled,
        },
        provider,
    )
    .unwrap()
}
fn ok(h: &SessionHandle, action: &str, args: Value) -> Value {
    let reply = h.request(request(action, args));
    assert!(reply.ok, "{action}: {reply:?}");
    reply.result.unwrap()
}
fn request(action: &str, arguments: Value) -> LiveRequest {
    LiveRequest {
        action: action.into(),
        arguments,
        expected_document_id: None,
        expected_revision: None,
        discard_document_id: None,
    }
}
fn page(search: &str) -> MaterialRequest {
    MaterialRequest::Page {
        search: search.into(),
        category: None,
        subcategory: None,
        offset: 0,
        limit: 1,
    }
}
fn cache(path: PathBuf, id: i64) {
    let mut catalogue: Catalogue = serde_json::from_str(include_str!(
        "../../tests/fixtures/material-context/birch1137.json"
    ))
    .unwrap();
    let record = &mut catalogue.materials[0];
    record.id = id;
    record.raw_list["id"] = json!(id);
    record.raw_detail["id"] = json!(id);
    record.source_list_sha256 = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&record.raw_list).unwrap())
    );
    record.source_detail_sha256 = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&record.raw_detail).unwrap())
    );
    catalogue.provenance.material_count = 1;
    catalogue.provenance.recipe_count = catalogue.variants(id).unwrap().len();
    CatalogueCache::new(path).replace(&catalogue).unwrap();
}

#[test]
fn held_page_or_taxonomy_rejects_replaced_catalogue_then_fresh_queries_recover() {
    for stage in [Stage::Page, Stage::Taxonomy] {
        let base = std::env::var_os("CARGO_TARGET_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/reliability")
            });
        let root = base
            .join("material-search-publication")
            .join(format!("{:032x}", rand::random::<u128>()));
        fs::create_dir_all(&root).unwrap();
        let old_path = root.join("old.json");
        let new_path = root.join("replacement.json");
        cache(old_path.clone(), 1137);
        cache(new_path.clone(), 1138);
        let (entered, arrived) = mpsc::sync_channel(1);
        let (resume, released) = mpsc::sync_channel(1);
        let provider = Arc::new(Provider {
            stage,
            hold: AtomicBool::new(true),
            arrived: entered,
            resume: Mutex::new(released),
            calls: Mutex::new(vec![]),
        });
        let owner = owner(provider.clone());
        let h = owner.client();
        h.add_rectangle(1., 2., 3., 4.).unwrap();
        h.add_rectangle(10., 20., 5., 6.).unwrap();
        let redo = h.document();
        assert!(h.undo());
        let editor = h.editor_snapshot();
        assert!(editor.2.can_redo);
        let old_digest =
            ok(&h, "load_material_catalogue", json!({"path":old_path}))["snapshot_sha256"].clone();
        // Every observation/error is asserted only after provider release + caller join.
        let (activation, installed, result) = thread::scope(|scope| {
            let caller = h.clone();
            let task = scope.spawn(move || {
                caller.request(request(
                    "search_materials",
                    json!({"query":"held","limit":1}),
                ))
            });
            let mut release = Release(Some(resume));
            let activation = arrived.recv_timeout(Duration::from_secs(5));
            let installed = activation
                .as_ref()
                .ok()
                .map(|_| h.request(request("load_material_catalogue", json!({"path":new_path}))));
            release.send();
            let result = task.join();
            (activation, installed, result)
        });
        assert!(
            activation.is_ok(),
            "{stage:?}: actual provider stage did not arrive"
        );
        let installed = installed.unwrap();
        assert!(installed.ok, "{installed:?}");
        let new_digest = installed.result.unwrap()["snapshot_sha256"].clone();
        assert_ne!(old_digest, new_digest);
        let late = result.unwrap();
        assert_eq!(
            late.code.as_deref(),
            Some("material_catalogue_changed"),
            "{stage:?}: {late:?}"
        );
        assert!(!h.job().material_download.running);
        assert_eq!(
            Some(h.editor().catalogue_digest.clone()),
            Some(Some(new_digest.as_str().unwrap().into()))
        );
        assert_eq!(h.editor_snapshot(), editor);
        assert_eq!(
            *provider.calls.lock().unwrap(),
            vec![page("held"), MaterialRequest::Taxonomy]
        );
        let summary = ok(
            &h,
            "material_summary",
            json!({"material_id":1138,"expected_snapshot_sha256":new_digest}),
        );
        assert_eq!(summary["material"]["id"], 1138);

        let valid = json!({"scope":OutputScope::PRIMARY});
        let expected_canvas = ok(&h, "canvas_material_state", valid.clone());
        for bad in [
            json!({"scope":{"canvas":"secondary","target":"project_primary","mode":"laser_plane"}}),
            json!({"scope":OutputScope::PRIMARY,"extra":true}),
        ] {
            let refused = h.request(request("canvas_material_state", bad));
            assert_eq!(refused.code.as_deref(), Some("invalid_arguments"));
            assert_eq!(h.editor_snapshot(), editor);
            assert_eq!(
                Some(h.editor().catalogue_digest.clone()),
                Some(Some(new_digest.as_str().unwrap().into()))
            );
            assert_eq!(
                ok(&h, "canvas_material_state", valid.clone()),
                expected_canvas
            );
        }
        assert_eq!(
            *provider.calls.lock().unwrap(),
            vec![page("held"), MaterialRequest::Taxonomy]
        );
        let fresh = ok(&h, "search_materials", json!({"query":"fresh","limit":1}));
        assert_eq!(fresh["source"], "online");
        assert_eq!(fresh["snapshot_sha256"], new_digest);
        assert_eq!(fresh["materials"][0]["id"], 7);
        assert_eq!(
            *provider.calls.lock().unwrap(),
            vec![
                page("held"),
                MaterialRequest::Taxonomy,
                page("fresh"),
                MaterialRequest::Taxonomy
            ]
        );
        assert_eq!(h.editor_snapshot(), editor);
        // Execute the genuine pre-request Redo payload, not only its availability flag.
        assert!(h.redo());
        assert_eq!(h.document(), redo);
        assert!(h.undo());
        assert_eq!(h.document(), editor.0);
        owner.shutdown(lasercraft::session::SHUTDOWN_LIMIT).unwrap();
        drop(h);
        drop(owner);
        fs::remove_dir_all(root).unwrap();
    }
}
