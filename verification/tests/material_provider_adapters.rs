//! Actual attached adapters with a raw synthetic material provider; no HTTP or owner data.
use lasercraft::{
    material_provider::{MaterialCancellation, MaterialProvider, MaterialRequest},
    session::{LiveRequest, NetworkServices, SessionDependencies, SessionHandle, SessionServer},
    text::FontRegistry,
};
use lasercraft_verification::evidence::RunDir;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::Write,
    path::PathBuf,
    process::{Child, Command},
    sync::{Arc, Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};
fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn session(provider: Arc<dyn MaterialProvider>) -> lasercraft::session::SessionOwner {
    lasercraft::session::SessionOwner::new_with_dependencies_and_material_provider(
        SessionDependencies {
            device: lasercraft::device::DeviceOwner::new(None),
            fonts: FontRegistry::bundled(),
            network_services: NetworkServices::Disabled,
        },
        provider,
    )
    .unwrap()
}
fn target() -> PathBuf {
    std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target"))
}
struct Fixture {
    h: SessionHandle,
    root: RunDir,
    trace: File,
    calls: usize,
    adapter_pins: BTreeMap<String, (PathBuf, String)>,
}
impl Fixture {
    fn new(
        label: &str,
        provider: Arc<dyn MaterialProvider>,
    ) -> (Self, lasercraft::session::SessionOwner) {
        let root = target()
            .join("material-provider-adapters")
            .join(format!("{label}-{:032x}", rand::random::<u128>()));
        let root = RunDir::create(root).unwrap();
        let trace = File::create(root.join("actions.jsonl")).unwrap();
        let h_owner = session(provider);
        let mut f = Self {
            h: h_owner.client(),
            root,
            trace,
            calls: 0,
            adapter_pins: BTreeMap::new(),
        };
        f.record(
            json!({"event":"source","session":hash(include_bytes!("../../src/session.rs")),
            "automation":hash(include_bytes!("../../src/automation.rs")),
            "material_sync":hash(include_bytes!("../../src/session/material_sync.rs")),
            "test_source":hash(include_bytes!("material_provider_adapters.rs")),
            "scope":"NetworkServices Disabled; explicit fonts; no application restoration"}),
        );
        (f, h_owner)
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
    fn finish(&mut self, owner: &lasercraft::session::SessionOwner) {
        owner.shutdown(lasercraft::session::SHUTDOWN_LIMIT).unwrap();
        assert!(!self.h.job().material_download.running);
        self.record(json!({"event":"finished","calls":self.calls,"limits":"Injected cooperative provider only; no actual HTTP/native qualification"}));
        eprintln!("Material contracts: {}", self.root.display());
    }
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
        assert_eq!(pins.len(), 1);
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

fn raw(request: &MaterialRequest) -> Vec<u8> {
    serde_json::to_vec(&match request {
        MaterialRequest::Detail { material_id } => json!({"code":0,"data":{"id":material_id,"channel":"xtool","name":{"en":"Independent material"},"thickness":3,"machineParas":[]}}),
        MaterialRequest::Page { offset, limit, .. } => json!({"code":0,"data":{"pagination":{"total":1,"current":offset/limit+1,"pageSize":limit},"materials":[{"id":7,"channel":"xtool","name":{"en":"Independent material"},"thickness":3}]}}),
        MaterialRequest::Taxonomy => json!({"code":0,"data":[{"code":"Wood","name":{"en":"Wood"},"children":[]}]}),
    }).unwrap()
}
struct Provider {
    calls: Mutex<Vec<MaterialRequest>>,
    entered: mpsc::SyncSender<i64>,
}
impl MaterialProvider for Provider {
    fn request(
        &self,
        request: &MaterialRequest,
        cancel: &MaterialCancellation,
    ) -> Result<Vec<u8>, String> {
        self.calls.lock().unwrap().push(request.clone());
        if let MaterialRequest::Detail { material_id } = request {
            if *material_id == 8 {
                return Ok(b"{malformed".to_vec());
            }
            if [10, 11].contains(material_id) {
                self.entered.send(*material_id).unwrap();
                cancel.wait_cancelled();
                // Deliberate late success: shared engine must suppress publication.
            }
        }
        Ok(raw(request))
    }
}
fn run(adapter: Adapter) {
    let (entered, arrivals) = mpsc::sync_channel(1);
    let provider = Arc::new(Provider {
        calls: Mutex::new(vec![]),
        entered,
    });
    let (mut f, mut session_owner) = Fixture::new(&format!("{adapter:?}"), provider.clone());
    let server = SessionServer::start(f.h.clone(), None).unwrap();
    let original = f.h.document();
    for id in [7, 9, 10, 11, 12] {
        let bytes = raw(&MaterialRequest::Detail { material_id: id });
        fs::write(f.root.join(format!("synthetic-detail-{id}.json")), &bytes).unwrap();
        f.record(json!({"event":"synthetic_raw_pin","material_id":id,"sha256":hash(&bytes)}));
    }
    let r = f.adapter(
        &server,
        adapter,
        f.req("search_materials", json!({"offset":30,"limit":50}), false),
    );
    assert_eq!(r["code"], "invalid_arguments");
    assert!(provider.calls.lock().unwrap().is_empty());
    let page = f.adapter(
        &server,
        adapter,
        f.req("search_materials", json!({"limit":10}), false),
    );
    assert_eq!(page["ok"], true, "{page}");
    assert_eq!(page["result"]["total"], 1);
    assert_eq!(
        *provider.calls.lock().unwrap(),
        vec![
            MaterialRequest::Page {
                search: String::new(),
                category: None,
                subcategory: None,
                offset: 0,
                limit: 10
            },
            MaterialRequest::Taxonomy
        ]
    );
    for (id, expected) in [(7, true), (8, false), (9, true)] {
        let before = f.h.editor().catalogue_digest.clone();
        let r = f.adapter(
            &server,
            adapter,
            f.req(
                "material_recipes",
                json!({"material_id":id,"limit":1}),
                false,
            ),
        );
        assert_eq!(r["ok"], expected, "{r}");
        if expected {
            assert_eq!(r["result"]["material_id"], id);
        } else {
            assert_eq!(r["code"], "material_unavailable");
            assert_eq!(f.h.editor().catalogue_digest.clone(), before);
        }
    }
    for (id, shutdown) in [(11, false), (10, true)] {
        let before = f.h.editor().catalogue_digest.clone();
        let owner = f.h.clone();
        let request = f.req(
            "material_recipes",
            json!({"material_id":id,"limit":1}),
            false,
        );
        let reply = thread::scope(|scope| {
            let task = scope.spawn(|| f.adapter(&server, adapter, request));
            assert_eq!(arrivals.recv_timeout(Duration::from_secs(5)).unwrap(), id);
            assert!(owner.job().material_download.running);
            if shutdown {
                session_owner
                    .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
                    .unwrap();
            } else {
                assert!(owner.cancel_material_browse());
            }
            task.join().unwrap()
        });
        assert_eq!(
            reply["code"],
            if shutdown {
                "session_work_closed"
            } else {
                "material_request_cancelled"
            }
        );
        assert_eq!(f.h.editor().catalogue_digest.clone(), before);
        assert!(!f.h.job().material_download.running);
    }
    assert_eq!(f.h.document(), original);
    let count = provider.calls.lock().unwrap().len();
    let refused = f.adapter(
        &server,
        adapter,
        f.req(
            "material_recipes",
            json!({"material_id":12,"limit":1}),
            false,
        ),
    );
    assert_eq!(refused["code"], "session_work_closed");
    assert_eq!(provider.calls.lock().unwrap().len(), count);
    f.record(json!({"event":"provider_receipts","requests":*provider.calls.lock().unwrap(),"page_bytes_sha256":hash(&raw(&MaterialRequest::Page {search:String::new(),category:None,subcategory:None,offset:0,limit:10}))}));
    let path = server.socket_path().to_owned();
    drop(server);
    assert!(!path.exists());
    f.finish(&session_owner);
    let fresh_owner = session(provider.clone());
    f.h = fresh_owner.client();
    session_owner = fresh_owner;
    let fresh = SessionServer::start(f.h.clone(), None).unwrap();
    let recovered = f.adapter(
        &fresh,
        adapter,
        f.req(
            "material_recipes",
            json!({"material_id":12,"limit":1}),
            false,
        ),
    );
    assert_eq!(recovered["ok"], true, "{recovered}");
    assert_eq!(recovered["result"]["material_id"], 12);
    assert_eq!(
        *provider.calls.lock().unwrap(),
        vec![
            MaterialRequest::Page {
                search: String::new(),
                category: None,
                subcategory: None,
                offset: 0,
                limit: 10
            },
            MaterialRequest::Taxonomy,
            MaterialRequest::Detail { material_id: 7 },
            MaterialRequest::Detail { material_id: 8 },
            MaterialRequest::Detail { material_id: 9 },
            MaterialRequest::Detail { material_id: 11 },
            MaterialRequest::Detail { material_id: 10 },
            MaterialRequest::Detail { material_id: 12 }
        ]
    );
    f.record(json!({"event":"provider_final_receipts","requests":*provider.calls.lock().unwrap()}));
    drop(fresh);
    f.finish(&session_owner);
    f.verify_adapter_pins();
}
#[test]
fn cli_material_provider_publication_cancellation_and_recovery() {
    run(Adapter::Cli);
}
#[test]
fn mcp_material_provider_publication_cancellation_and_recovery() {
    run(Adapter::Mcp);
}
