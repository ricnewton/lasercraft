//! Local material transactions remain separate from worker ownership. Provider
//! callbacks never perform network access or reenter Session. No private State.
use lasercraft::{
    device::DeviceOwner,
    io::ProjectPersistence,
    material_catalogue::{RecipeKey, Thickness},
    material_provider::{MaterialCancellation, MaterialProvider, MaterialRequest},
    model::{Document, Shape},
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
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};
fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
struct NoNetworkProvider(Arc<AtomicUsize>);
impl MaterialProvider for NoNetworkProvider {
    fn request(&self, _: &MaterialRequest, _: &MaterialCancellation) -> Result<Vec<u8>, String> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Err("Unexpected provider admission; no external network exists".into())
    }
}
fn dependencies() -> SessionDependencies {
    SessionDependencies {
        device: DeviceOwner::new(None),
        fonts: FontRegistry::bundled(),
        network_services: NetworkServices::Disabled,
    }
}
struct Fixture {
    owner: Option<SessionOwner>,
    h: SessionHandle,
    root: PathBuf,
    calls: Arc<AtomicUsize>,
    ids: [u64; 2],
}
impl Fixture {
    fn new(persistence: Option<Arc<dyn ProjectPersistence>>) -> Self {
        let root = std::env::var_os("CARGO_TARGET_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/reliability")
            })
            .join("material-service-closure")
            .join(format!("{:032x}", rand::random::<u128>()));
        fs::create_dir_all(&root).unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let owner = if let Some(persistence) = persistence {
            SessionOwner::new_with_dependencies_and_project_persistence(dependencies(), persistence)
        } else {
            SessionOwner::new_with_dependencies_and_material_provider(
                dependencies(),
                Arc::new(NoNetworkProvider(calls.clone())),
            )
        }
        .unwrap();
        let h = owner.client();
        let a = h.add_rectangle(20., 30., 7., 9.).unwrap();
        let b = h.add_rectangle(70., 80., 11., 13.).unwrap();
        let f = Self {
            owner: Some(owner),
            h,
            root,
            calls,
            ids: [a, b],
        };
        f.ok("select_targets",json!({"targets":[{"kind":"shape","id":a}],"change":"replace","expected_selection_epoch":f.h.editor_snapshot().1.selection_epoch}),true);
        fs::write(f.root.join("source-bindings.json"),serde_json::to_vec_pretty(&json!({
            "test":hash(include_bytes!("material_service_closure.rs")),"fixture":hash(include_bytes!("../../tests/fixtures/material-context/birch1137.json")),
            "session":hash(include_bytes!("../../src/session.rs")),"controller":hash(include_bytes!("../../src/controller.rs")),"scope":"public local/Recent/cached detail and captured guards after explicit service close/foreground Owner destruction; no HTTP/native/device authority"
        })).unwrap()).unwrap();
        eprintln!("Material closure evidence: {}", f.root.display());
        f
    }
    fn request(&self, action: &str, args: Value, guarded: bool) -> LiveRequest {
        let m = self.h.metadata();
        LiveRequest {
            action: action.into(),
            arguments: args,
            expected_document_id: guarded.then_some(m.document_id),
            expected_revision: guarded.then_some(m.revision),
            discard_document_id: None,
        }
    }
    fn ok(&self, a: &str, args: Value, guarded: bool) -> Value {
        let r = self.h.request(self.request(a, args, guarded));
        assert!(r.ok, "{a}: {r:?}");
        r.result.unwrap()
    }
    fn source(&self) -> PathBuf {
        let c: Value = serde_json::from_slice(include_bytes!(
            "../../tests/fixtures/material-context/birch1137.json"
        ))
        .unwrap();
        let raw = &c["materials"][0];
        let source = self.root.join("source");
        fs::create_dir_all(source.join("list")).unwrap();
        fs::create_dir_all(source.join("detail")).unwrap();
        let list=serde_json::to_vec(&json!({"code":0,"data":{"pagination":{"total":1,"current":1,"pageSize":100},"materials":[raw["raw_list"]]}})).unwrap();
        let detail = serde_json::to_vec(&json!({"code":0,"data":raw["raw_detail"]})).unwrap();
        fs::write(source.join("list/0001.json"), &list).unwrap();
        fs::write(source.join("detail/1137.json"), &detail).unwrap();
        let manifest = json!({"source":"pinned single-record test subset","app_version":"1.9.11","extension_version":"1.9.36","started_at_utc":"2026-10-10T00:00:00Z","finished_at_utc":"2026-10-10T00:00:01Z","request":{"device":"ZH009","powers":["20"],"pageSize":100},"list_url":"https://example.invalid/list","detail_url_template":"https://example.invalid/{id}","list_total":1,"official_ids":[1137],"pages":[{"page":1,"count":1,"sha256":hash(&list)}],"details":{"1137":{"sha256":hash(&detail),"machine_paras":10,"channel":"xtool"}},"failures":{},"complete_for_query":true});
        fs::write(
            source.join("manifest.json"),
            serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();
        source
    }
    fn import(&self) -> String {
        self.ok(
            "import_material_catalogue",
            json!({"source_path":self.source(),"cache_path":self.root.join("cache.json")}),
            false,
        )["snapshot_sha256"]
            .as_str()
            .unwrap()
            .to_owned()
    }
    fn snapshot(&self) -> Value {
        let (d, v, m) = self.h.editor_snapshot();
        check_geometry(&d, &self.ids);
        json!({"document":d,"vector":v,"metadata":m,"digest":Some(self.h.editor().catalogue_digest.clone()),"preferences":self.h.preferences(),"canvas":self.ok("canvas_material_state",json!({"scope":OutputScope::PRIMARY}),false)})
    }
    fn canvas(&self, digest: &str) -> Value {
        let v = self.ok(
            "canvas_material_state",
            json!({"scope":OutputScope::PRIMARY}),
            false,
        );
        json!({"scope":OutputScope::PRIMARY,"material_choice":{"kind":"catalogue","material_id":1137},"explicit_variants":[
            {"operation":"score","variant_id":1087245,"recipe_key":key("VECTOR_ENGRAVING")},
            {"operation":"fill","variant_id":1087246,"recipe_key":key("FILL_VECTOR_ENGRAVING")},
            {"operation":"cut","variant_id":1087248,"recipe_key":key("VECTOR_CUTTING")}],"expected_catalogue_sha256":digest,"expected_selection_epoch":v["selection_epoch"],"expected_context_fingerprint":v["context_fingerprint"]})
    }
    fn queries(&self, digest: &str) {
        let before = self.snapshot();
        assert_eq!(
            Some(self.h.editor().catalogue_digest.clone()),
            Some(Some(digest.to_owned()))
        );
        assert_eq!(
            self.ok("material_catalogue_status", json!({}), false)["snapshot_sha256"],
            digest
        );
        assert_eq!(
            self.ok(
                "material_summary",
                json!({"material_id":1137,"expected_snapshot_sha256":digest}),
                false
            )["material"]["id"],
            1137
        );
        let recent = self.ok("search_materials", json!({"recent":true,"limit":10}), false);
        assert_eq!(recent["total"], 1);
        assert_eq!(recent["materials"][0]["id"], 1137);
        let cached = self.ok(
            "material_recipes",
            json!({"material_id":1137,"limit":20}),
            false,
        );
        assert_eq!(cached["total"], 10);
        assert_eq!(
            self.snapshot(),
            before,
            "cached queries changed captured editor state"
        );
        assert_eq!(
            self.calls.load(Ordering::SeqCst),
            0,
            "cached path fell through to provider"
        );
    }
    fn local_lifecycle(&self) {
        let before = self.snapshot();
        let digest = self.import();
        assert_eq!(
            self.h.document(),
            serde_json::from_value::<Document>(before["document"].clone()).unwrap()
        );
        let imported = self.snapshot();
        assert_eq!(
            imported["metadata"], before["metadata"],
            "import changed editor revision/dirty/history"
        );
        assert_eq!(
            imported["vector"], before["vector"],
            "import changed selection state"
        );
        assert_eq!(
            self.ok(
                "load_material_catalogue",
                json!({"path":self.root.join("cache.json")}),
                false
            )["snapshot_sha256"],
            digest
        );
        self.queries(&digest);
        // Closed service admission still distinguishes an uncached detail or
        // online search from cached/Recent local browsing.
        for (a, args) in [
            ("material_recipes", json!({"material_id":99999,"limit":1})),
            ("search_materials", json!({"recent":false,"limit":10})),
        ] {
            let old = self.snapshot();
            let r = self.h.request(self.request(a, args, false));
            assert_eq!(r.code.as_deref(), Some("session_work_closed"), "{r:?}");
            assert_eq!(self.snapshot(), old);
            self.queries(&digest);
        }
        let a = self.ids[0];
        let recipe = json!({"targets":[{"kind":"shape","id":a}],"expected_catalogue_sha256":digest,"recipe_key":key("VECTOR_CUTTING"),"variant_id":1087248,"expected_selection_epoch":self.h.editor_snapshot().1.selection_epoch});
        let before_recipe = self.h.document();
        self.ok("apply_material_recipe", recipe, true);
        let recipe_doc = self.h.document();
        let row = serde_json::to_value(&recipe_doc).unwrap()["processing_settings"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["shape_id"] == a)
            .unwrap()
            .clone();
        assert_eq!(row["cut"]["settings"]["power_percent"], 90.);
        assert_eq!(row["cut"]["settings"]["speed_mm_s"], 6.);
        assert_eq!(row["cut"]["settings"]["passes"], 1);
        self.ok("undo", json!({}), true);
        assert_eq!(self.h.document(), before_recipe);
        assert!(self.h.metadata().can_redo);
        let before_preview = self.snapshot();
        let args = self.canvas(&digest);
        let preview = self.ok("preview_canvas_material", args.clone(), true);
        literal_bindings(&preview, &self.ids);
        assert_eq!(self.snapshot(), before_preview);
        let mut invalid = args.clone();
        invalid["unknown_member"] = json!(true);
        let r = self
            .h
            .request(self.request("preview_canvas_material", invalid, true));
        assert_eq!(r.code.as_deref(), Some("invalid_arguments"));
        assert_eq!(self.snapshot(), before_preview);
        literal_bindings(&self.ok("preview_canvas_material", args, true), &self.ids);
        assert_eq!(self.snapshot(), before_preview);
        self.ok("redo", json!({}), true);
        assert_eq!(
            self.h.document(),
            recipe_doc,
            "preview refusal lost actual Redo payload"
        );
        let before_canvas = self.h.document();
        let captured = self.request("apply_canvas_material", self.canvas(&digest), true);
        let applied = self.h.request(captured.clone());
        assert!(applied.ok, "{applied:?}");
        let full = self.h.document();
        literal_bindings(applied.result.as_ref().unwrap(), &self.ids);
        let previous = self.snapshot();
        let stale = self.h.request(captured);
        assert_eq!(stale.code.as_deref(), Some("stale_revision"));
        assert_eq!(self.snapshot(), previous);
        literal_bindings(
            &self.ok("preview_canvas_material", self.canvas(&digest), true),
            &self.ids,
        );
        assert_eq!(self.snapshot(), previous);
        self.ok("undo", json!({}), true);
        assert_eq!(self.h.document(), before_canvas);
        self.ok("redo", json!({}), true);
        assert_eq!(self.h.document(), full);
        self.queries(&digest);
        assert_eq!(self.calls.load(Ordering::SeqCst), 0);
        fs::write(self.root.join("lifecycle.json"),serde_json::to_vec_pretty(&json!({"initial":before,"after_import":imported,"recipe_document":recipe_doc,"applied_document":full,"final":self.snapshot(),"provider_calls":0,"limits":"Captured public state and actual specified UndoRedo, no independent active-default purity assertion"})).unwrap()).unwrap();
    }
}
fn key(processing_type: &str) -> RecipeKey {
    RecipeKey {
        material_id: 1137,
        device_code: "ZH009".into(),
        head_code: "LASER".into(),
        laser_source_code: Some("blue".into()),
        laser_power_code: "20".into(),
        processing_mode: "LASER_PLANE".into(),
        processing_type: processing_type.into(),
        thickness: Thickness::SourceDecimal("3".into()),
        plan_type: None,
    }
}
fn check_geometry(d: &Document, ids: &[u64; 2]) {
    assert_eq!(d.shapes.len(), 2);
    for (shape, (id, expected)) in d
        .shapes
        .iter()
        .zip(ids.iter().zip([[20., 30., 7., 9.], [70., 80., 11., 13.]]))
    {
        match shape {
            Shape::Rectangle {
                id: actual,
                x,
                y,
                width,
                height,
                ..
            } => {
                assert_eq!(actual, id);
                assert_eq!([*x, *y, *width, *height], expected);
            }
            other => panic!("Unexpected material fixture geometry: {other:?}"),
        }
    }
}
fn literal_bindings(v: &Value, ids: &[u64; 2]) {
    let rows = v["bindings"].as_array().unwrap();
    assert_eq!(
        rows.iter()
            .map(|r| r["shape_id"].as_u64().unwrap())
            .collect::<Vec<_>>(),
        ids.to_vec()
    );
    for r in rows {
        for (slot, power, speed) in [("score", 50., 75.), ("cut", 90., 6.), ("fill", 40., 200.)] {
            assert_eq!(r[slot]["settings"]["power_percent"], power);
            assert_eq!(r[slot]["settings"]["speed_mm_s"], speed);
            assert_eq!(r[slot]["settings"]["passes"], 1);
        }
        assert_eq!(r["fill"]["settings"]["density_lines_per_cm"], 100);
    }
}
#[test]
fn closed_work_keeps_cached_and_local_material_transactions_with_original_guards() {
    let f = Fixture::new(None);
    f.owner
        .as_ref()
        .unwrap()
        .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
        .unwrap();
    f.local_lifecycle();
    f.owner
        .as_ref()
        .unwrap()
        .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
        .unwrap();
}
#[test]
fn destroyed_foreground_owner_leaves_local_material_client_but_no_provider_admission() {
    let mut f = Fixture::new(None);
    drop(f.owner.take());
    f.local_lifecycle();
}
#[test]
fn local_closure_geometry_oracle_rejects_valid_wrong_coordinate() {
    let f = Fixture::new(None);
    let mut wrong = f.h.document();
    if let Shape::Rectangle { x, .. } = &mut wrong.shapes[0] {
        *x += 1.;
    }
    assert!(std::panic::catch_unwind(|| check_geometry(&wrong, &f.ids)).is_err());
    f.owner
        .as_ref()
        .unwrap()
        .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
        .unwrap();
}
