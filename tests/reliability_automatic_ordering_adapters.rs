//! Actual named CLI and MCP subprocesses; shared isolated SessionServer only.
#![cfg(unix)]
use lasercraft::{
    session::{
        LiveRequest, NetworkServices, SessionDependencies, SessionHandle, SessionMetadata,
        SessionServer,
    },
    text::FontRegistry,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
#[derive(Clone, Copy, Debug)]
enum Adapter {
    Cli,
    Mcp,
}
impl Adapter {
    fn binary(self) -> &'static str {
        match self {
            Self::Cli => env!("CARGO_BIN_EXE_lasercraft-cli"),
            Self::Mcp => env!("CARGO_BIN_EXE_lasercraft-mcp"),
        }
    }
    fn other(self) -> Self {
        match self {
            Self::Cli => Self::Mcp,
            Self::Mcp => Self::Cli,
        }
    }
}
struct ChildOwner(Child);
impl Drop for ChildOwner {
    fn drop(&mut self) {
        if self.0.try_wait().ok().flatten().is_none() {
            let _ = self.0.kill();
        }
        let _ = self.0.wait();
    }
}
fn hash_file(path: &Path) -> String {
    let mut f = File::open(path).unwrap();
    let mut h = Sha256::new();
    let mut b = [0; 65536];
    loop {
        let n = f.read(&mut b).unwrap();
        if n == 0 {
            break;
        }
        h.update(&b[..n]);
    }
    format!("{:x}", h.finalize())
}
struct Fixture {
    owner: lasercraft::session::SessionOwner,
    handle: SessionHandle,
    server: Option<SessionServer>,
    root: PathBuf,
    trace: File,
    count: usize,
    connector_calls: Arc<AtomicUsize>,
}
impl Fixture {
    fn new() -> Self {
        let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("adapter-auto-{:016x}", rand::random::<u64>()));
        for dir in ["home", "config", "data", "cache"] {
            fs::create_dir_all(root.join(dir)).unwrap();
        }
        struct NoNetwork(Arc<AtomicUsize>);
        impl lasercraft::transport::connector::ByteStreamConnector for NoNetwork {
            fn connect(
                &self,
                _: &lasercraft::transport::IdentityEndpoint,
                _: lasercraft::transport::ConnectionRole,
                _: Duration,
                _: Instant,
            ) -> Result<
                Box<dyn lasercraft::transport::connector::PendingByteStream>,
                lasercraft::transport::TransportError,
            > {
                self.0.fetch_add(1, Ordering::SeqCst);
                panic!("adapter reached device connector")
            }
        }
        let connector_calls = Arc::new(AtomicUsize::new(0));
        let handle_owner =
            lasercraft::session::SessionOwner::new_with_dependencies(SessionDependencies {
                device: lasercraft::device::DeviceOwner::new_with_connector(
                    None,
                    Arc::new(NoNetwork(connector_calls.clone())),
                ),
                fonts: FontRegistry::bundled(),
                network_services: NetworkServices::Disabled,
            })
            .unwrap();
        let handle = handle_owner.client();
        for (x, y, w, h) in [
            (10.0, 10.0, 50.0, 50.0),
            (20.0, 20.0, 10.0, 10.0),
            (100.0, 100.0, 10.0, 10.0),
        ] {
            handle.add_rectangle(x, y, w, h).unwrap();
        }
        for id in 1..=3 {
            {
                let (action, arguments) =
                    ("select_target", json!({"target":{"kind":"shape","id":id}}));
                let meta = handle.metadata();
                let reply = handle.request(LiveRequest {
                    action: action.into(),
                    arguments,
                    expected_document_id: Some(meta.document_id),
                    expected_revision: Some(meta.revision),
                    discard_document_id: None,
                });
                assert!(reply.ok, "{reply:?}");
            }
            for (action, arguments) in [
                (
                    "set_targets_vector_operation",
                    json!({"targets":[{"kind":"shape","id":id}],"operation":"cut","expected_selection_epoch":handle.editor_snapshot().1.selection_epoch}),
                ),
                (
                    "set_planning_keys",
                    json!({"targets":[{"kind":"shape","id":id}],"layer_id":1,"priority_id":id,"expected_selection_epoch":handle.editor_snapshot().1.selection_epoch}),
                ),
            ] {
                let meta = handle.metadata();
                let reply = handle.request(LiveRequest {
                    action: action.into(),
                    arguments,
                    expected_document_id: Some(meta.document_id),
                    expected_revision: Some(meta.revision),
                    discard_document_id: None,
                });
                assert!(reply.ok, "{reply:?}");
            }
        }
        let server = SessionServer::start(handle.clone(), None).unwrap();
        assert!(
            server
                .socket_path()
                .starts_with(std::env::var_os("XDG_RUNTIME_DIR").unwrap())
        );
        let trace = File::create(root.join("actions.jsonl")).unwrap();
        let mut f = Self {
            owner: handle_owner,
            handle,
            server: Some(server),
            root,
            trace,
            count: 0,
            connector_calls,
        };
        let sources = [
            (
                "test",
                include_bytes!("reliability_automatic_ordering_adapters.rs").as_slice(),
            ),
            ("session", include_bytes!("../src/session.rs").as_slice()),
            (
                "selection",
                include_bytes!("../src/process_preparation.rs").as_slice(),
            ),
            (
                "cli_args",
                include_bytes!("../src/bin/cli/args.rs").as_slice(),
            ),
            (
                "mcp",
                include_bytes!("../src/bin/lasercraft-mcp.rs").as_slice(),
            ),
            ("Cargo.lock", include_bytes!("../Cargo.lock").as_slice()),
        ]
        .into_iter()
        .map(|(n, b)| (n, format!("{:x}", Sha256::digest(b))))
        .collect::<std::collections::BTreeMap<_, _>>();
        f.record(json!({"event":"manifest","sources":sources,"cli_sha256":hash_file(Path::new(Adapter::Cli.binary())),"mcp_sha256":hash_file(Path::new(Adapter::Mcp.binary())),"session":f.handle.metadata(),"limits":"Named CLI and MCP tools/call; no native UI, transport execution, live-head or physical qualification"}));
        eprintln!("Automatic adapter evidence: {}", f.root.display());
        f
    }
    fn record(&mut self, value: Value) {
        writeln!(self.trace, "{value}").unwrap();
        self.trace.flush().unwrap();
    }
    fn run(
        &mut self,
        adapter: Adapter,
        args: &[String],
        input: &str,
    ) -> (bool, Vec<Value>, String) {
        self.count += 1;
        let prefix = self.root.join(format!("{:03}-{adapter:?}", self.count));
        let stdin = prefix.with_extension("input");
        let stdout = prefix.with_extension("stdout");
        let stderr = prefix.with_extension("stderr");
        fs::write(&stdin, input).unwrap();
        self.record(json!({"event":"invoke","adapter":format!("{adapter:?}"),"args":args,"stdin":stdin,"stdout":stdout,"stderr":stderr}));
        let mut command = Command::new(adapter.binary());
        command
            .arg("--socket")
            .arg(self.server.as_ref().unwrap().socket_path())
            .args(args)
            .env("HOME", self.root.join("home"))
            .env("XDG_CONFIG_HOME", self.root.join("config"))
            .env("XDG_DATA_HOME", self.root.join("data"))
            .env("XDG_CACHE_HOME", self.root.join("cache"))
            .env_remove("DISPLAY")
            .env_remove("WAYLAND_DISPLAY")
            .env_remove("DBUS_SESSION_BUS_ADDRESS")
            .stdin(File::open(&stdin).unwrap())
            .stdout(File::create(&stdout).unwrap())
            .stderr(File::create(&stderr).unwrap());
        let mut child = ChildOwner(command.spawn().unwrap());
        let deadline = Instant::now() + Duration::from_secs(15);
        let status = loop {
            if let Some(status) = child.0.try_wait().unwrap() {
                break status;
            }
            assert!(Instant::now() < deadline, "adapter watchdog {prefix:?}");
            thread::sleep(Duration::from_millis(2));
        };
        assert!(fs::metadata(&stdout).unwrap().len() < 8 * 1024 * 1024);
        let raw = fs::read_to_string(&stdout).unwrap();
        let errors = fs::read_to_string(&stderr).unwrap();
        let replies = raw
            .lines()
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect::<Vec<_>>();
        self.record(json!({"event":"exit","success":status.success(),"replies":replies,"metadata":self.handle.metadata()}));
        (status.success(), replies, raw + &errors)
    }
    fn mcp(&mut self, method: &str, params: Value) -> Value {
        let input = format!(
            "{}\n{}\n{}\n",
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"automatic-ordering-proof","version":"1"}}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":2,"method":method,"params":params})
        );
        let (success, replies, raw) = self.run(Adapter::Mcp, &[], &input);
        assert!(success, "{raw}");
        assert_eq!(replies.len(), 2, "{raw}");
        assert_eq!(replies[1]["id"], 2);
        replies[1].clone()
    }
    fn invoke(
        &mut self,
        adapter: Adapter,
        action: &str,
        args: Value,
        guard: Option<SessionMetadata>,
    ) -> Value {
        match adapter {
            Adapter::Cli => {
                let (group, name) = match action {
                    "document" => ("project", "show"),
                    "set_processing_ordering" => ("process", "set-ordering"),
                    "set_ordinary_process_context" => ("process", "set-context"),
                    "ordinary_process_context_status" => ("process", "context"),
                    "ordinary_process_estimate_status" => ("process", "estimate"),
                    "set_preparation_distance" => ("process", "set-distance"),
                    "prepare_ordinary_process" => ("process", "prepare"),
                    "begin_upload" => ("process", "upload"),
                    _ => panic!("unnamed fixture route"),
                };
                let mut command = Vec::new();
                if let Some(meta) = guard {
                    command.extend([
                        "--expected-document-id".into(),
                        meta.document_id,
                        "--expected-revision".into(),
                        meta.revision.to_string(),
                    ]);
                }
                command.extend([group.into(), name.into()]);
                if args != Value::Null {
                    command.push(args.to_string());
                }
                let (success, replies, raw) = self.run(adapter, &command, "");
                assert_eq!(replies.len(), 1, "{raw}");
                assert_eq!(success, replies[0]["ok"].as_bool().unwrap(), "{raw}");
                replies[0].clone()
            }
            Adapter::Mcp => {
                let mut args = if args.is_null() { json!({}) } else { args };
                if let Some(meta) = guard {
                    args["expected_document_id"] = json!(meta.document_id);
                    args["expected_revision"] = json!(meta.revision);
                }
                let raw = self.mcp("tools/call", json!({"name":action,"arguments":args}));
                assert!(raw.get("error").is_none(), "{raw}");
                let mut result = raw["result"]["structuredContent"].clone();
                assert!(result.is_object(), "{raw}");
                result["ok"] = json!(!raw["result"]["isError"].as_bool().unwrap());
                result
            }
        }
    }
    fn guarded(&mut self, a: Adapter, action: &str, args: Value) -> Value {
        self.invoke(a, action, args, Some(self.handle.metadata()))
    }
    fn finish(mut self) {
        assert_eq!(self.connector_calls.load(Ordering::SeqCst), 0);
        self.owner
            .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
            .unwrap();
        let path = self.server.as_ref().unwrap().socket_path().to_path_buf();
        drop(self.server.take());
        assert!(!path.exists());
        self.record(json!({"event":"finished","subprocesses":self.count,"connector_calls":0,"socket_removed":true}));
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        drop(self.server.take());
        let _ = self.owner.shutdown(lasercraft::session::SHUTDOWN_LIMIT);
    }
}
fn selection() -> Value {
    json!({"accessory_policy":"neutral_offline","material":{"kind":"unknown_without_detail"},"placement":{"kind":"document_coordinates"},"routing_start":{"kind":"offline_emitted","x_um":15000,"y_um":15000}})
}
fn ok(value: &Value) {
    assert_eq!(value["ok"], true, "{value}");
}
fn refused(value: &Value) {
    assert_eq!(value["ok"], false, "{value}");
}

#[test]
fn named_cli_and_mcp_share_automatic_candidates_strict_guards_and_recovery() {
    let mut f = Fixture::new();
    for adapter in [Adapter::Cli, Adapter::Mcp] {
        let prior = f.handle.metadata();
        ok(&f.guarded(
            adapter,
            "set_processing_ordering",
            json!({"ordering":"auto_contained_nearby"}),
        ));
        let document = f.invoke(adapter.other(), "document", Value::Null, None);
        ok(&document);
        assert!(document.to_string().contains("auto_contained_nearby"));
        let context = f.invoke(
            adapter,
            "ordinary_process_context_status",
            Value::Null,
            None,
        );
        ok(&context);
        let mut status = context["result"].clone();
        ok(&f.guarded(adapter,"set_preparation_distance",json!({"value_mm":10.0,"expected_preparation_revision":status["preparation_distance"]["revision"]})));
        let context = f.invoke(
            adapter.other(),
            "ordinary_process_context_status",
            Value::Null,
            None,
        );
        ok(&context);
        status = context["result"].clone();
        let revision = status["selection_revision"].clone();
        for bad in [
            json!({"kind":"offline_emitted","x_um":1}),
            json!({"kind":"offline_emitted","x_um":1000000001i64,"y_um":0}),
            json!({"kind":"offline_emitted","x_um":1.5,"y_um":0}),
            json!({"kind":"observed_head"}),
            json!({"kind":"offline_emitted","x_um":1,"y_um":0,"extra":true}),
        ] {
            let mut value = selection();
            value["routing_start"] = bad;
            refused(&f.guarded(
                adapter,
                "set_ordinary_process_context",
                json!({"selection":value,"expected_selection_revision":revision}),
            ));
        }
        let after = f.invoke(
            adapter.other(),
            "ordinary_process_context_status",
            Value::Null,
            None,
        );
        ok(&after);
        assert_eq!(after["result"]["selection_revision"], revision);
        refused(&f.guarded(
            adapter,
            "set_processing_ordering",
            json!({"ordering":"auto_contained_nearby","extra":true}),
        ));
        refused(&f.guarded(
            adapter,
            "set_processing_ordering",
            json!({"ordering":"unknown"}),
        ));
        let mut missing = selection();
        missing.as_object_mut().unwrap().remove("routing_start");
        refused(&f.guarded(
            adapter,
            "set_ordinary_process_context",
            json!({"selection":missing,"expected_selection_revision":revision}),
        ));
        refused(&f.guarded(adapter, "set_ordinary_process_context", json!({"selection":selection(),"expected_selection_revision":revision.as_u64().unwrap()+1})));
        refused(&f.invoke(
            adapter,
            "set_ordinary_process_context",
            json!({"selection":selection(),"expected_selection_revision":revision}),
            None,
        ));
        let selected = f.guarded(
            adapter,
            "set_ordinary_process_context",
            json!({"selection":selection(),"expected_selection_revision":revision}),
        );
        ok(&selected);
        let mut args = json!({"expected_selection_revision":selected["result"]["selection_revision"],"expected_preparation_revision":selected["result"]["preparation_distance"]["revision"]});
        refused(&f.guarded(
            adapter,
            "prepare_ordinary_process",
            json!({"expected_selection_revision":selected["result"]["selection_revision"],"expected_preparation_revision":selected["result"]["preparation_distance"]["revision"].as_u64().unwrap()+1}),
        ));
        let mut stale = prior;
        stale.revision = stale.revision.saturating_sub(1);
        refused(&f.invoke(
            adapter,
            "prepare_ordinary_process",
            args.clone(),
            Some(stale),
        ));
        let current = args["expected_selection_revision"].as_u64().unwrap();
        args["expected_selection_revision"] = json!(current + 1);
        refused(&f.guarded(adapter, "prepare_ordinary_process", args.clone()));
        args["expected_selection_revision"] = json!(current);
        let prepared = f.guarded(adapter, "prepare_ordinary_process", args.clone());
        ok(&prepared);
        let candidate = &prepared["result"]["candidate"];
        assert_eq!(
            candidate["ordinary_process_binding"]["automatic_ordering"]["visits"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v["source_id"].as_u64().unwrap())
                .collect::<Vec<_>>(),
            [2, 1, 3]
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        let estimate = loop {
            let value = f.invoke(
                adapter,
                "ordinary_process_estimate_status",
                Value::Null,
                None,
            );
            ok(&value);
            if value["result"]["state"] != "pending" {
                break value;
            }
            assert!(
                Instant::now() < deadline,
                "estimate remained pending: {value}"
            );
            thread::sleep(Duration::from_millis(2));
        };
        assert_eq!(estimate["result"]["state"], "ready", "{estimate}");
        assert_eq!(
            estimate["result"]["binding"]["candidate"]["candidate_id"],
            candidate["candidate_id"]
        );
        let upload=f.guarded(adapter,"begin_upload",json!({"candidate_id":candidate["candidate_id"],"expected_connection_epoch":f.handle.device_connection_snapshot().epoch,"completion_policy":"configure"}));
        refused(&upload);
        assert_eq!(upload["code"], "upload_not_qualified");
        assert!(f.handle.upload_status().is_none());
        let other = f.guarded(adapter.other(), "prepare_ordinary_process", args);
        ok(&other);
        assert_eq!(
            other["result"]["candidate"]["gcode_sha256"],
            candidate["gcode_sha256"]
        );
        assert_eq!(
            other["result"]["candidate"]["ordinary_process_binding"]["automatic_ordering"]["input_sha256"],
            candidate["ordinary_process_binding"]["automatic_ordering"]["input_sha256"]
        );
        ok(&f.guarded(
            adapter,
            "set_processing_ordering",
            json!({"ordering":"stable_layer_priority"}),
        ));
        let context = f.invoke(
            adapter,
            "ordinary_process_context_status",
            Value::Null,
            None,
        );
        ok(&context);
        let manual=f.guarded(adapter,"prepare_ordinary_process",json!({"expected_selection_revision":context["result"]["selection_revision"],"expected_preparation_revision":context["result"]["preparation_distance"]["revision"]}));
        ok(&manual);
        assert!(
            manual["result"]["candidate"]["ordinary_process_binding"]
                .get("automatic_ordering")
                .is_none()
        );
    }
    let tools = f.mcp("tools/list", json!({}));
    let tools = tools["result"]["tools"].as_array().unwrap();
    let ordering = tools
        .iter()
        .find(|t| t["name"] == "set_processing_ordering")
        .unwrap();
    assert!(
        ordering["inputSchema"]["properties"]["ordering"]["enum"]
            .as_array()
            .unwrap()
            .contains(&json!("auto_contained_nearby"))
    );
    let context = tools
        .iter()
        .find(|t| t["name"] == "set_ordinary_process_context")
        .unwrap();
    let schema = &context["inputSchema"]["properties"]["selection"]["anyOf"][0]["properties"]["routing_start"]
        ["anyOf"][0]["oneOf"][0];
    assert_eq!(schema["properties"]["kind"]["const"], "offline_emitted");
    assert_eq!(schema["additionalProperties"], false);
    assert_eq!(schema["properties"]["x_um"]["maximum"], 1000000000i64);
    let (success, _, help) = f.run(
        Adapter::Cli,
        &["process".into(), "set-context".into(), "--help".into()],
        "",
    );
    assert!(success);
    assert!(help.contains("micrometres") && help.contains("observed_head is unsupported"));
    for args in [
        vec!["process", "set-context"],
        vec!["process", "set-ordering", "{not-json}"],
        vec!["process", "set-context", "--unknown"],
    ] {
        let (success, _, _) = f.run(
            Adapter::Cli,
            &args.into_iter().map(String::from).collect::<Vec<_>>(),
            "",
        );
        assert!(!success);
    }
    f.finish();
}
