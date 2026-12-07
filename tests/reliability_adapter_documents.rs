//! Real subprocess adapters sharing an isolated SessionServer. Never launches
//! desktop or a device transport.
#![cfg(unix)]
use lasercraft::{
    session::{
        NetworkServices, SessionDependencies, SessionHandle, SessionMetadata, SessionServer,
    },
    text::FontRegistry,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
    process::{Child, Command},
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
struct Fixture {
    owner: lasercraft::session::SessionOwner,
    handle: SessionHandle,
    server: Option<SessionServer>,
    root: PathBuf,
    trace: File,
    invocations: usize,
}
impl Fixture {
    fn new() -> Self {
        let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("adapter-documents-{:016x}", rand::random::<u64>()));
        for dir in ["home", "config", "data", "cache"] {
            fs::create_dir_all(root.join(dir)).unwrap();
        }
        let fonts = FontRegistry::bundled();
        let handle_owner =
            lasercraft::session::SessionOwner::new_with_dependencies(SessionDependencies {
                device: lasercraft::device::DeviceOwner::new(None),
                fonts,
                network_services: NetworkServices::Disabled,
            })
            .unwrap();
        let handle = handle_owner.client();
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
            invocations: 0,
        };
        let hashes = [
            ("session.rs", include_bytes!("../src/session.rs").as_slice()),
            (
                "automation.rs",
                include_bytes!("../src/automation.rs").as_slice(),
            ),
            (
                "cli.rs",
                include_bytes!("../src/bin/lasercraft-cli.rs").as_slice(),
            ),
            (
                "mcp.rs",
                include_bytes!("../src/bin/lasercraft-mcp.rs").as_slice(),
            ),
            ("Cargo.lock", include_bytes!("../Cargo.lock").as_slice()),
            (
                "test.rs",
                include_bytes!("reliability_adapter_documents.rs").as_slice(),
            ),
        ]
        .into_iter()
        .map(|(name, bytes)| (name, format!("{:x}", Sha256::digest(bytes))))
        .collect::<std::collections::BTreeMap<_, _>>();
        f.record(json!({"event":"manifest","source_sha256":hashes,"cli":{"path":Adapter::Cli.binary(),"sha256":hash_file(Path::new(Adapter::Cli.binary()))},"mcp":{"path":Adapter::Mcp.binary(),"sha256":hash_file(Path::new(Adapter::Mcp.binary()))},"session":f.handle.metadata(),"socket":f.server.as_ref().unwrap().socket_path(),"limits":"CLI JSON stream and MCP tools/call subprocesses; single rectangle geometry/history/persistence; no GUI, device, TLS or crash durability proof"}));
        eprintln!("Adapter document evidence: {}", f.root.display());
        f
    }
    fn record(&mut self, v: Value) {
        writeln!(self.trace, "{v}").unwrap();
        self.trace.flush().unwrap();
    }
    fn invoke(&mut self, adapter: Adapter, commands: Vec<Value>) -> Vec<Value> {
        self.invocations += 1;
        let prefix = self
            .root
            .join(format!("{:03}-{adapter:?}", self.invocations));
        let input_path = prefix.with_extension("input.jsonl");
        let mut input = File::create(&input_path).unwrap();
        match adapter {
            Adapter::Cli => {
                for c in &commands {
                    writeln!(input, "{c}").unwrap();
                }
            }
            Adapter::Mcp => {
                writeln!(input,"{}",json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"reliability-adapter-documents","version":"1"}}})).unwrap();
                writeln!(
                    input,
                    "{}",
                    json!({"jsonrpc":"2.0","method":"notifications/initialized"})
                )
                .unwrap();
                for (i, c) in commands.iter().enumerate() {
                    let mut args = c["arguments"].as_object().unwrap().clone();
                    for key in [
                        "expected_document_id",
                        "expected_revision",
                        "discard_document_id",
                    ] {
                        if let Some(v) = c.get(key) {
                            args.insert(key.into(), v.clone());
                        }
                    }
                    writeln!(input,"{}",json!({"jsonrpc":"2.0","id":i+2,"method":"tools/call","params":{"name":c["action"],"arguments":args}})).unwrap();
                }
            }
        }
        drop(input);
        let stdout = prefix.with_extension("stdout.jsonl");
        let stderr = prefix.with_extension("stderr.txt");
        self.record(json!({"event":"invoke","adapter":format!("{adapter:?}"),"commands":commands,"input":input_path,"stdout":stdout,"stderr":stderr}));
        let mut command = Command::new(adapter.binary());
        command
            .arg("--socket")
            .arg(self.server.as_ref().unwrap().socket_path());
        if matches!(adapter, Adapter::Cli) {
            command.arg("stream");
        }
        command
            .env("HOME", self.root.join("home"))
            .env("XDG_CONFIG_HOME", self.root.join("config"))
            .env("XDG_DATA_HOME", self.root.join("data"))
            .env("XDG_CACHE_HOME", self.root.join("cache"))
            .env_remove("DISPLAY")
            .env_remove("WAYLAND_DISPLAY")
            .env_remove("DBUS_SESSION_BUS_ADDRESS");
        let mut child = ChildOwner(
            command
                .stdin(File::open(input_path).unwrap())
                .stdout(File::create(&stdout).unwrap())
                .stderr(File::create(&stderr).unwrap())
                .spawn()
                .unwrap(),
        );
        let deadline = Instant::now() + Duration::from_secs(15);
        let status = loop {
            if let Some(status) = child.0.try_wait().unwrap() {
                break status;
            }
            assert!(
                Instant::now() < deadline,
                "adapter infrastructure watchdog: {prefix:?}"
            );
            thread::sleep(Duration::from_millis(2));
        };
        assert!(status.success(), "{}", fs::read_to_string(&stderr).unwrap());
        let raw: Vec<Value> = fs::read_to_string(stdout)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        let replies = match adapter {
            Adapter::Cli => raw,
            Adapter::Mcp => {
                assert_eq!(raw.len(), commands.len() + 1);
                assert_eq!(raw[0]["id"], 1);
                raw.into_iter()
                    .skip(1)
                    .enumerate()
                    .map(|(i, r)| {
                        assert_eq!(r["id"], i + 2);
                        assert!(r.get("error").is_none(), "{r}");
                        let mut v = r["result"]["structuredContent"].clone();
                        assert!(v.is_object(), "{r}");
                        // Normalize only the public transport envelope; raw MCP
                        // isError and structuredContent remain in stdout evidence.
                        v["ok"] = json!(!r["result"]["isError"].as_bool().unwrap());
                        v
                    })
                    .collect()
            }
        };
        assert_eq!(replies.len(), commands.len());
        self.record(json!({"event":"replies","adapter":format!("{adapter:?}"),"replies":replies,"live_session":self.handle.metadata()}));
        replies
    }
    fn observe(&mut self, expected: &[(u64, [f64; 4])]) {
        for adapter in [Adapter::Cli, Adapter::Mcp] {
            let r = self.invoke(adapter, vec![json!({"action":"document","arguments":{}})]);
            assert_eq!(r[0]["ok"], true);
            assert_eq!(
                r[0]["session"]["session_id"],
                self.handle.metadata().session_id
            );
            assert_eq!(r[0]["result"]["document"]["groups"], json!([]));
            let shapes = r[0]["result"]["document"]["shapes"].as_array().unwrap();
            assert_eq!(shapes.len(), expected.len());
            let mut seen = std::collections::BTreeSet::new();
            for s in shapes {
                assert_eq!(s["kind"], "rectangle");
                let id = s["id"].as_u64().unwrap();
                assert!(seen.insert(id));
                let coords = expected.iter().find(|e| e.0 == id).unwrap().1;
                for (k, v) in ["x", "y", "width", "height"].into_iter().zip(coords) {
                    assert_eq!(s[k].as_f64(), Some(v));
                }
            }
        }
    }
    fn finish(&mut self) {
        let socket = self.server.as_ref().unwrap().socket_path().to_path_buf();
        drop(self.server.take());
        assert!(!socket.exists());
        self.owner
            .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
            .unwrap();
        self.record(json!({"event":"finished","subprocesses":self.invocations,"server_socket_removed":true}));
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        drop(self.server.take());
        let _ = self.owner.shutdown(lasercraft::session::SHUTDOWN_LIMIT);
    }
}
fn hash_file(path: &Path) -> String {
    format!("{:x}", Sha256::digest(fs::read(path).unwrap()))
}
fn request(action: &str, args: Value, m: &SessionMetadata) -> Value {
    json!({"action":action,"arguments":args,"expected_document_id":m.document_id,"expected_revision":m.revision})
}
fn ok(r: &Value) {
    assert_eq!(r["ok"], true, "{r}");
}

#[test]
fn cli_and_mcp_share_document_guards_history_and_file_recovery() {
    let mut f = Fixture::new();
    let mut expected = Vec::new();
    f.observe(&expected);
    for adapter in [Adapter::Cli, Adapter::Mcp] {
        let before = f.handle.metadata();
        let r = f.invoke(
            adapter,
            vec![request(
                "add_rectangle",
                json!({"x":10,"y":20,"width":30,"height":40}),
                &before,
            )],
        );
        ok(&r[0]);
        let id = r[0]["result"]["id"].as_u64().unwrap();
        expected.push((id, [10., 20., 30., 40.]));
        f.observe(&expected);
        let current = f.handle.metadata();
        let r = f.invoke(
            adapter,
            vec![
                request(
                    "set_bounds",
                    json!({"id":id,"x":10,"y":20,"width":-1,"height":40}),
                    &current,
                ),
                request(
                    "set_bounds",
                    json!({"id":id,"x":11,"y":22,"width":33,"height":44}),
                    &current,
                ),
            ],
        );
        assert_eq!(r[0]["ok"], false);
        assert_eq!(r[0]["code"], "validation_error");
        assert_eq!(r[0]["session"], json!(current));
        ok(&r[1]);
        expected.last_mut().unwrap().1 = [11., 22., 33., 44.];
        f.observe(&expected);
        let current = f.handle.metadata();
        let r = f.invoke(
            adapter,
            vec![
                request("delete", json!({"id":id}), &before),
                request("undo", json!({}), &current),
            ],
        );
        assert_eq!(r[0]["code"], "stale_revision");
        assert_eq!(r[0]["session"], json!(current));
        ok(&r[1]);
        expected.last_mut().unwrap().1 = [10., 20., 30., 40.];
        f.observe(&expected);
        let r = f.invoke(
            adapter,
            vec![request("redo", json!({}), &f.handle.metadata())],
        );
        ok(&r[0]);
        expected.last_mut().unwrap().1 = [11., 22., 33., 44.];
        f.observe(&expected);
        let path = f.root.join(format!("{adapter:?}.xcs"));
        let current = f.handle.metadata();
        let r = f.invoke(
            adapter,
            vec![request("save_file", json!({"path":path}), &current)],
        );
        ok(&r[0]);
        assert!(!f.handle.metadata().dirty);
        assert!(path.exists());
        let malformed = f.root.join("invalid.xcs");
        fs::write(&malformed, b"not a project").unwrap();
        let current = f.handle.metadata();
        let r = f.invoke(
            adapter,
            vec![
                request("open_file", json!({"path":malformed}), &current),
                request("open_file", json!({"path":path}), &current),
            ],
        );
        assert_eq!(r[0]["ok"], false);
        assert_eq!(r[0]["code"], "invalid_project");
        assert_eq!(r[0]["session"], json!(current));
        ok(&r[1]);
        f.observe(&expected);
    }
    f.finish();
}
