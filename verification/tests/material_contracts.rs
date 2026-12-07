//! Material-family contracts through explicit offline Session dependencies and
//! real attached CLI/MCP processes. No online provider or owner data is used.
use lasercraft::{
    material_catalogue::{RecipeKey, Thickness},
    output::OutputScope,
    platform::UnixStream,
    session::{LiveRequest, NetworkServices, SessionDependencies, SessionHandle, SessionServer},
    text::FontRegistry,
};
use lasercraft_verification::evidence::RunDir;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{Read, Write},
    path::PathBuf,
    process::{Child, Command},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn session() -> lasercraft::session::SessionOwner {
    lasercraft::session::SessionOwner::new_with_dependencies(SessionDependencies {
        device: lasercraft::device::DeviceOwner::new(None),
        fonts: FontRegistry::bundled(),
        network_services: NetworkServices::Disabled,
    })
    .unwrap()
}
fn target() -> PathBuf {
    std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target"))
}
struct Fixture {
    h: SessionHandle,
    owner: lasercraft::session::SessionOwner,
    root: RunDir,
    trace: File,
    calls: usize,
    adapter_pins: BTreeMap<String, (PathBuf, String)>,
}
impl Fixture {
    fn new(label: &str) -> Self {
        let root = target()
            .join("material-contracts")
            .join(format!("{label}-{:032x}", rand::random::<u128>()));
        let root = RunDir::create(root).unwrap();
        let trace = File::create(root.join("actions.jsonl")).unwrap();
        let h_owner = session();
        let mut f = Self {
            h: h_owner.client(),
            owner: h_owner,
            root,
            trace,
            calls: 0,
            adapter_pins: BTreeMap::new(),
        };
        f.record(
            json!({"event":"source","session":hash(include_bytes!("../../src/session.rs")),
            "automation":hash(include_bytes!("../../src/automation.rs")),
            "material_sync":hash(include_bytes!("../../src/session/material_sync.rs")),
            "fixture":hash(include_bytes!("../../tests/fixtures/material-context/birch1137.json")),
            "scope":"NetworkServices Disabled; explicit fonts; no application restoration"}),
        );
        f
    }
    fn record(&mut self, value: Value) {
        writeln!(self.trace, "{value}").unwrap();
        self.trace.flush().unwrap();
    }
    fn req(&self, action: &str, arguments: Value, guarded: bool) -> LiveRequest {
        let meta = self.h.metadata();
        LiveRequest {
            action: action.into(),
            arguments,
            expected_document_id: guarded.then_some(meta.document_id),
            expected_revision: guarded.then_some(meta.revision),
            discard_document_id: None,
        }
    }
    fn call(&mut self, action: &str, args: Value, guarded: bool) -> Value {
        let request = self.req(action, args, guarded);
        let reply = self.h.request(request.clone());
        self.calls += 1;
        self.record(json!({"event":"engine","request":request,"reply":reply}));
        serde_json::to_value(reply).unwrap()
    }
    fn ok(&mut self, action: &str, args: Value, guarded: bool) -> Value {
        let r = self.call(action, args, guarded);
        assert_eq!(r["ok"], true, "{action}: {r}");
        r["result"].clone()
    }
    fn source(&self) -> PathBuf {
        // Original captured record bytes are input. Expectations below are
        // literal settings, IDs and transaction properties, never a compiler oracle.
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
        let manifest = json!({"source":"pinned single-record test subset","app_version":"1.9.11","extension_version":"1.9.36",
            "started_at_utc":"2026-10-10T00:00:00Z","finished_at_utc":"2026-10-10T00:00:01Z",
            "request":{"device":"ZH009","powers":["20"],"pageSize":100},"list_url":"https://example.invalid/list",
            "detail_url_template":"https://example.invalid/{id}","list_total":1,"official_ids":[1137],
            "pages":[{"page":1,"count":1,"sha256":hash(&list)}],
            "details":{"1137":{"sha256":hash(&detail),"machine_paras":10,"channel":"xtool"}},"failures":{},"complete_for_query":true});
        fs::write(
            source.join("manifest.json"),
            serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();
        source
    }
    fn import(&mut self) -> Value {
        let source = self.source();
        let cache = self.root.join("catalogue.json");
        self.ok(
            "import_material_catalogue",
            json!({"source_path":source,"cache_path":cache}),
            false,
        )
    }
    fn finish(&mut self) {
        self.owner
            .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
            .unwrap();
        assert!(!self.h.job().material_download.running);
        self.record(json!({"event":"finished","calls":self.calls,"limits":"No pending online provider: this is not blocking-provider shutdown proof"}));
        eprintln!("Material contracts: {}", self.root.display());
    }
}
fn key(operation: &str) -> RecipeKey {
    RecipeKey {
        material_id: 1137,
        device_code: "ZH009".into(),
        head_code: "LASER".into(),
        laser_source_code: Some("blue".into()),
        laser_power_code: "20".into(),
        processing_mode: "LASER_PLANE".into(),
        processing_type: operation.into(),
        thickness: Thickness::SourceDecimal("3".into()),
        plan_type: None,
    }
}
fn canvas(f: &Fixture, digest: &Value) -> Value {
    let (_, state, _) = f.h.editor_snapshot();
    json!({"scope":OutputScope::PRIMARY,"material_choice":{"kind":"catalogue","material_id":1137},
        "explicit_variants":[{"operation":"score","variant_id":1087245,"recipe_key":key("VECTOR_ENGRAVING")},
            {"operation":"fill","variant_id":1087246,"recipe_key":key("FILL_VECTOR_ENGRAVING")},
            {"operation":"cut","variant_id":1087248,"recipe_key":key("VECTOR_CUTTING")}],
        "expected_catalogue_sha256":digest,"expected_selection_epoch":state.selection_epoch,
        "expected_context_fingerprint":f.h.document().material_context_fingerprint()})
}
#[test]
fn public_query_boundaries_preserve_source_and_recover_after_every_refusal() {
    let mut f = Fixture::new("bounds");
    assert_eq!(f.h.editor().catalogue_digest, None);
    assert_eq!(
        f.ok("material_catalogue_status", json!({}), false),
        json!({"loaded":false})
    );
    let absent = f.call("search_materials", json!({"limit":1}), false);
    assert_eq!(absent["code"], "catalogue_not_loaded");
    let loaded = f.import();
    let digest = loaded["snapshot_sha256"].clone();
    assert_eq!(
        Some(f.h.editor().catalogue_digest.clone()),
        Some(digest.as_str().map(str::to_owned))
    );
    let before = f.h.document();
    let meta = f.h.metadata();
    let mut invalid = vec![
        ("material_catalogue_status", json!({"extra":true})),
        ("search_materials", json!({"limit":0})),
        ("search_materials", json!({"limit":51})),
        ("search_materials", json!({"offset":10001,"limit":1})),
        (
            "search_materials",
            json!({"query":"é".repeat(101),"limit":1}),
        ),
        (
            "search_materials",
            json!({"query":"Birch","limit":1,"extra":true}),
        ),
        ("material_recipes", json!({"material_id":-1,"limit":1})),
        ("material_recipes", json!({"material_id":1137,"limit":0})),
        ("material_recipes", json!({"material_id":1137,"limit":21})),
        (
            "material_recipes",
            json!({"material_id":1137,"offset":100001,"limit":1}),
        ),
        (
            "material_summary",
            json!({"material_id":1137,"expected_snapshot_sha256":"0".repeat(63)}),
        ),
        (
            "material_summary",
            json!({"material_id":1137,"expected_snapshot_sha256":"g".repeat(64)}),
        ),
        ("load_material_catalogue", json!({"path":""})),
        (
            "import_material_catalogue",
            json!({"source_path":"","cache_path":"unused"}),
        ),
    ];
    for filter in [
        "category_code",
        "subcategory_code",
        "device_code",
        "head_code",
        "laser_source_code",
        "laser_power_code",
        "processing_mode",
        "processing_type",
    ] {
        for value in [String::new(), "x".repeat(129)] {
            let mut args = json!({"limit":1});
            args[filter] = json!(value);
            invalid.push(("search_materials", args));
        }
    }
    for (action, args) in invalid {
        let r = f.call(action, args, false);
        assert_eq!(r["ok"], false, "{r}");
        assert_eq!(r["code"], "invalid_arguments", "{r}");
        assert_eq!(f.h.document(), before);
        assert_eq!(f.h.metadata(), meta);
        assert_eq!(
            Some(f.h.editor().catalogue_digest.clone()),
            Some(digest.as_str().map(str::to_owned))
        );
        let next = f.ok(
            "search_materials",
            json!({"query":"BIRCH","limit":1}),
            false,
        );
        assert_eq!(next["total"], 1);
        assert_eq!(next["materials"][0]["id"], 1137);
    }
    for args in [
        json!({"limit":50,"offset":10000}),
        json!({"limit":1,"query":"é".repeat(100)}),
        json!({"limit":1,"head_code":"x".repeat(128)}),
    ] {
        let page = f.ok("search_materials", args, false);
        assert_eq!(page["materials"], json!([]));
    }
    let recipes = f.ok(
        "material_recipes",
        json!({"material_id":1137,"offset":100000,"limit":20}),
        false,
    );
    assert_eq!(recipes["total"], 10);
    assert_eq!(recipes["recipes"], json!([]));
    let stale = f.call(
        "material_summary",
        json!({"material_id":1137,"expected_snapshot_sha256":"0".repeat(64)}),
        false,
    );
    assert_eq!(stale["code"], "stale_catalogue");
    let summary = f.ok(
        "material_summary",
        json!({"material_id":1137,"expected_snapshot_sha256":digest}),
        false,
    );
    assert_eq!(summary["material"]["id"], 1137);
    assert!(serde_json::to_vec(&summary).unwrap().len() < 64 * 1024);
    f.finish();
}
#[test]
fn public_cache_corruption_and_write_refusal_leave_live_state_and_next_load_usable() {
    let mut f = Fixture::new("storage");
    let loaded = f.import();
    let digest = loaded["snapshot_sha256"].clone();
    let cache = f.root.join("catalogue.json");
    let original = fs::read(&cache).unwrap();
    let meta = f.h.metadata();
    let doc = f.h.document();
    let blocked = f.root.join("occupied");
    fs::create_dir(&blocked).unwrap();
    fs::write(blocked.join("keep"), b"independent sentinel").unwrap();
    let source = f.root.join("source");
    let refused = f.call(
        "import_material_catalogue",
        json!({"source_path":source,"cache_path":blocked}),
        false,
    );
    assert_eq!(refused["ok"], false);
    assert_eq!(refused["code"], "catalogue_import_error");
    assert_eq!(fs::read(&cache).unwrap(), original);
    assert_eq!(
        fs::read(blocked.join("keep")).unwrap(),
        b"independent sentinel"
    );
    let bad = f.root.join("corrupt.json");
    let mut corrupt: Value = serde_json::from_slice(&original).unwrap();
    corrupt["snapshot_sha256"] = json!("0".repeat(64));
    fs::write(&bad, serde_json::to_vec(&corrupt).unwrap()).unwrap();
    for path in [bad, f.root.join("missing.json")] {
        assert_eq!(
            f.call("load_material_catalogue", json!({"path":path}), false)["code"],
            "catalogue_load_error"
        );
        assert_eq!(f.h.metadata(), meta);
        assert_eq!(f.h.document(), doc);
        assert_eq!(
            f.ok("material_catalogue_status", json!({}), false)["snapshot_sha256"],
            digest
        );
        assert_eq!(
            f.ok("load_material_catalogue", json!({"path":cache}), false)["snapshot_sha256"],
            digest
        );
    }
    fs::remove_dir_all(source).unwrap();
    f.finish();
    let mut fresh = Fixture::new("cache-reopen");
    assert_eq!(
        fresh.ok("load_material_catalogue", json!({"path":cache}), false)["snapshot_sha256"],
        digest
    );
    assert_eq!(
        fresh.ok(
            "material_recipes",
            json!({"material_id":1137,"limit":20}),
            false
        )["total"],
        10
    );
    fresh.finish();
}

#[derive(Clone, Copy, Debug)]
enum Adapter {
    Cli,
    Mcp,
}
struct ChildGuard(Child);
impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
impl Fixture {
    fn adapter_pin(&mut self, name: &str) -> (PathBuf, String) {
        if let Some(pin) = self.adapter_pins.get(name) {
            return pin.clone();
        }
        let source = std::env::var_os("LASERCRAFT_ADAPTER_BIN_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| target().join("debug"))
            .join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
        assert!(
            source.is_file(),
            "Build explicit adapter binary: {}",
            source.display()
        );
        let directory = self.root.join("binaries");
        fs::create_dir_all(&directory).unwrap();
        let binary = directory.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
        // Independent copies survive later source-binary rebuilds. copy retains
        // executable mode; readonly removes writes without changing execute bits.
        fs::copy(&source, &binary).unwrap();
        let mut permissions = fs::metadata(&binary).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&binary, permissions).unwrap();
        let digest = hash(&fs::read(&binary).unwrap());
        self.record(json!({"event":"adapter_pin","source":source,"binary":binary,"sha256":digest}));
        let pin = (binary, digest);
        self.adapter_pins.insert(name.into(), pin.clone());
        pin
    }
    fn verify_adapter_pins(&mut self) {
        let pins = self.adapter_pins.clone();
        assert_eq!(pins.len(), 2);
        for (name, (binary, expected)) in pins {
            assert!(fs::metadata(&binary).unwrap().permissions().readonly());
            let actual = hash(&fs::read(&binary).unwrap());
            assert_eq!(actual, expected, "private {name} pin changed");
            self.record(json!({"event":"adapter_pin_verified","binary":binary,"sha256":actual}));
        }
    }
    fn adapter(&mut self, server: &SessionServer, adapter: Adapter, request: LiveRequest) -> Value {
        let name = match adapter {
            Adapter::Cli => "lasercraft-cli",
            Adapter::Mcp => "lasercraft-mcp",
        };
        let (bin, binary_sha256) = self.adapter_pin(name);
        let input = match adapter {
            Adapter::Cli => format!("{}\n", serde_json::to_string(&request).unwrap()),
            Adapter::Mcp => {
                let mut args = request.arguments.clone();
                if let Some(id) = &request.expected_document_id {
                    args["expected_document_id"] = json!(id);
                }
                if let Some(rev) = request.expected_revision {
                    args["expected_revision"] = json!(rev);
                }
                format!(
                    "{}\n{}\n{}\n",
                    json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"material-contract","version":"1"}}}),
                    json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
                    json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":request.action,"arguments":args}})
                )
            }
        };
        self.calls += 1;
        let prefix = format!("{:03}-{adapter:?}", self.calls);
        let stdin = self.root.join(format!("{prefix}.in"));
        let stdout = self.root.join(format!("{prefix}.out"));
        let stderr = self.root.join(format!("{prefix}.err"));
        fs::write(&stdin, input).unwrap();
        self.record(json!({"event":"adapter_start","adapter":format!("{adapter:?}"),"binary":bin,"sha256":binary_sha256,"request":request}));
        let mut cmd = Command::new(&bin);
        cmd.arg("--socket").arg(server.socket_path());
        if matches!(adapter, Adapter::Cli) {
            cmd.arg("stream");
        }
        let mut child = ChildGuard(
            cmd.stdin(File::open(stdin).unwrap())
                .stdout(File::create(&stdout).unwrap())
                .stderr(File::create(&stderr).unwrap())
                .spawn()
                .unwrap(),
        );
        let deadline = Instant::now() + Duration::from_secs(15);
        let status = loop {
            if let Some(s) = child.0.try_wait().unwrap() {
                break s;
            }
            assert!(Instant::now() < deadline, "adapter watchdog");
            thread::sleep(Duration::from_millis(2));
        };
        assert!(status.success(), "{}", fs::read_to_string(stderr).unwrap());
        assert!(fs::metadata(&stdout).unwrap().len() < 1024 * 1024);
        let rows: Vec<Value> = fs::read_to_string(stdout)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        let result = match adapter {
            Adapter::Cli => {
                assert_eq!(rows.len(), 1);
                rows[0].clone()
            }
            Adapter::Mcp => {
                assert_eq!(rows.len(), 2);
                assert_eq!(rows[1]["id"], 2);
                assert!(rows[1].get("error").is_none(), "{rows:?}");
                let mut r = rows[1]["result"]["structuredContent"].clone();
                r["ok"] = json!(!rows[1]["result"]["isError"].as_bool().unwrap());
                r
            }
        };
        self.record(json!({"event":"adapter_result","reply":result}));
        result
    }
}
#[test]
fn cli_and_mcp_share_exact_material_guards_history_and_shutdown_recovery() {
    for primary in [Adapter::Cli, Adapter::Mcp] {
        let other = match primary {
            Adapter::Cli => Adapter::Mcp,
            Adapter::Mcp => Adapter::Cli,
        };
        let mut f = Fixture::new("adapters");
        let server = SessionServer::start(f.h.clone(), None).unwrap();
        let source = f.source();
        let cache = f.root.join("catalogue.json");
        let imported = f.adapter(
            &server,
            primary,
            f.req(
                "import_material_catalogue",
                json!({"source_path":source,"cache_path":cache}),
                false,
            ),
        );
        assert_eq!(imported["ok"], true, "{imported}");
        let digest = imported["result"]["snapshot_sha256"].clone();
        let a = f.h.add_rectangle(10., 10., 20., 20.).unwrap();
        let b = f.h.add_rectangle(40., 10., 20., 20.).unwrap();
        f.ok("select_targets", json!({"targets":[{"kind":"shape","id":a}],"change":"replace","expected_selection_epoch":f.h.editor_snapshot().1.selection_epoch}), true);
        let before = f.h.document();
        for (action, args) in [
            ("load_material_catalogue", json!({"path":cache})),
            ("material_catalogue_status", json!({})),
            (
                "material_summary",
                json!({"material_id":1137,"expected_snapshot_sha256":digest}),
            ),
            (
                "search_materials",
                json!({"query":"Birch","recent":true,"limit":1}),
            ),
            ("material_recipes", json!({"material_id":1137,"limit":20})),
            (
                "canvas_material_state",
                json!({"scope":OutputScope::PRIMARY}),
            ),
        ] {
            let r = f.adapter(&server, primary, f.req(action, args, false));
            assert_eq!(r["ok"], true, "{r}");
        }
        let mut recipe = json!({"targets":[{"kind":"shape","id":a}],"expected_catalogue_sha256":digest,"recipe_key":key("VECTOR_CUTTING"),"variant_id":1087248,"expected_selection_epoch":f.h.editor_snapshot().1.selection_epoch});
        recipe["expected_catalogue_sha256"] = json!("0".repeat(64));
        let r = f.adapter(
            &server,
            primary,
            f.req("apply_material_recipe", recipe.clone(), true),
        );
        assert_eq!(r["ok"], false);
        assert_eq!(f.h.document(), before);
        recipe["expected_catalogue_sha256"] = digest.clone();
        let r = f.adapter(
            &server,
            primary,
            f.req("apply_material_recipe", recipe, true),
        );
        assert_eq!(r["ok"], true, "{r}");
        let actual = f.h.document();
        let binding = actual
            .processing_settings
            .iter()
            .find(|v| v.shape_id == a)
            .unwrap();
        assert_eq!(
            (
                binding.cut.settings.power_percent,
                binding.cut.settings.speed_mm_s,
                binding.cut.settings.passes
            ),
            (90., 6., 1)
        );
        let shared = f.adapter(&server, other, f.req("document", json!({}), false));
        assert_eq!(
            shared["result"]["document"],
            serde_json::to_value(&actual).unwrap()
        );
        let args = canvas(&f, &digest);
        let before_preview = f.h.document();
        let r = f.adapter(
            &server,
            primary,
            f.req("preview_canvas_material", args.clone(), true),
        );
        assert_eq!(r["ok"], true, "{r}");
        assert_eq!(f.h.document(), before_preview);
        let stale = f.req("apply_canvas_material", args.clone(), true);
        let r = f.adapter(&server, primary, stale.clone());
        assert_eq!(r["ok"], true, "{r}");
        let applied = f.h.document();
        for id in [a, b] {
            let v = applied
                .processing_settings
                .iter()
                .find(|v| v.shape_id == id)
                .unwrap();
            assert_eq!(
                (v.score.settings.power_percent, v.score.settings.speed_mm_s),
                (50., 75.)
            );
            assert_eq!(
                (v.cut.settings.power_percent, v.cut.settings.speed_mm_s),
                (90., 6.)
            );
            assert_eq!(
                (
                    v.fill.settings.power_percent,
                    v.fill.settings.speed_mm_s,
                    v.fill.settings.density_lines_per_cm
                ),
                (40., 200., 100)
            );
        }
        assert_eq!(f.adapter(&server, other, stale)["ok"], false);
        assert_eq!(f.h.document(), applied);
        let current = canvas(&f, &digest);
        let r = f.adapter(
            &server,
            other,
            f.req("preview_canvas_material", current, true),
        );
        assert_eq!(r["ok"], true, "{r}");
        assert_eq!(
            f.adapter(&server, other, f.req("undo", json!({}), true))["ok"],
            true
        );
        assert_eq!(f.h.document(), before_preview);
        assert_eq!(
            f.adapter(&server, primary, f.req("redo", json!({}), true))["ok"],
            true
        );
        assert_eq!(f.h.document(), applied);
        let mut idle = UnixStream::connect(server.socket_path()).unwrap();
        idle.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let handshake = f.req("material_catalogue_status", json!({}), false);
        writeln!(idle, "{}", serde_json::to_string(&handshake).unwrap()).unwrap();
        let mut accepted_reply = Vec::new();
        loop {
            let mut byte = [0];
            assert_eq!(idle.read(&mut byte).unwrap(), 1);
            if byte[0] == b'\n' {
                break;
            }
            accepted_reply.push(byte[0]);
            assert!(accepted_reply.len() < 64 * 1024);
        }
        assert_eq!(
            serde_json::from_slice::<Value>(&accepted_reply).unwrap()["ok"],
            true
        );
        let path = server.socket_path().to_owned();
        let (tx, rx) = mpsc::channel();
        let owner = thread::spawn(move || {
            drop(server);
            tx.send(()).unwrap();
        });
        rx.recv_timeout(Duration::from_secs(2))
            .expect("owned server shutdown");
        owner.join().unwrap();
        assert_eq!(idle.read(&mut [0]).unwrap(), 0);
        assert!(!path.exists());
        f.finish();
        let fresh = SessionServer::start(f.h.clone(), None).unwrap();
        assert_eq!(
            f.adapter(
                &fresh,
                other,
                f.req("material_catalogue_status", json!({}), false)
            )["result"]["snapshot_sha256"],
            digest
        );
        drop(fresh);
        f.verify_adapter_pins();
    }
}
