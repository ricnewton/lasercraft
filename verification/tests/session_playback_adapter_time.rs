//! Real CLI `api call` and MCP `tools/call` over a live SessionServer.
//! Only typed Begin injects time; serialized Begin keeps its ordinary System clock.
#![cfg(target_os = "linux")]
#[path = "session_playback_adapter_time/boundaries.rs"]
mod boundaries;
#[path = "session_playback_adapter_time/processing_five_tails.rs"]
mod processing_five_tails;
#[path = "session_playback_adapter_time/processing_recovery.rs"]
mod processing_recovery;

use lasercraft::{
    device::DeviceOwner,
    job::{MaterialCategory, PlanarJobContext, PlanarSetupProfile},
    playback::PlaybackTime,
    score::PlanarTranslation,
    session::{
        LiveRequest, NetworkServices, SessionDependencies, SessionHandle, SessionOwner,
        SessionServer,
    },
    text::FontRegistry,
};
use lasercraft_verification::evidence::RunDir;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::Write,
    os::unix::process::CommandExt,
    path::PathBuf,
    process::{Child, Command},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
fn hash(b: &[u8]) -> String {
    format!("{:x}", Sha256::digest(b))
}
fn target() -> PathBuf {
    std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target"))
}
struct Clock {
    base: Instant,
    ms: AtomicU64,
}
impl Clock {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            base: Instant::now(),
            ms: AtomicU64::new(0),
        })
    }
    fn advance(&self, ms: u64) {
        self.ms.fetch_add(ms, Ordering::SeqCst);
    }
}
impl PlaybackTime for Clock {
    fn now(&self) -> Instant {
        self.base + Duration::from_millis(self.ms.load(Ordering::SeqCst))
    }
}
fn context() -> PlanarJobContext {
    PlanarJobContext {
        profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
        material_category: MaterialCategory::Plastic,
        translation: PlanarTranslation::explicit_offline(0., 0.),
        manual_distance_mm: Some(10.),
    }
}
#[derive(Clone, Copy, Debug)]
enum Adapter {
    Cli,
    Mcp,
}
impl Adapter {
    fn other(self) -> Self {
        match self {
            Self::Cli => Self::Mcp,
            Self::Mcp => Self::Cli,
        }
    }
    fn binary(self) -> &'static str {
        match self {
            Self::Cli => "lasercraft-cli",
            Self::Mcp => "lasercraft-mcp",
        }
    }
}
// waitid WNOWAIT observes only this owned child without reaping its PID. Cleanup
// signals its freshly created process group before wait(), preventing PID reuse
// between exit observation and group cleanup. File I/O avoids pipe-fill deadlock.
struct Group(Option<Child>);
impl Group {
    fn finish(&mut self) -> std::process::ExitStatus {
        let child = self.0.as_ref().unwrap();
        let pid = child.id();
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            // SAFETY: zeroed siginfo_t is valid output storage; exact owned child
            // PID with WNOWAIT leaves lifecycle/reaping authority in this Group.
            let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
            let result = unsafe {
                libc::waitid(
                    libc::P_PID,
                    pid,
                    &mut info,
                    libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
                )
            };
            assert_eq!(result, 0, "waitid: {}", std::io::Error::last_os_error());
            if unsafe { info.si_pid() } != 0 {
                break;
            }
            assert!(Instant::now() < deadline, "adapter process watchdog");
            thread::sleep(Duration::from_millis(2));
        }
        // SAFETY: process_group(0) made this exact not-yet-reaped child its group
        // leader. No process lookup or owner-session process is targeted.
        unsafe { libc::kill(-(pid as i32), libc::SIGKILL) };
        self.0.take().unwrap().wait().unwrap()
    }
}
impl Drop for Group {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            unsafe { libc::kill(-(child.id() as i32), libc::SIGKILL) };
            let _ = child.wait();
        }
    }
}
struct Fixture {
    owner: SessionOwner,
    s: SessionHandle,
    server: Option<SessionServer>,
    root: RunDir,
    trace: File,
    pins: BTreeMap<String, (PathBuf, String)>,
    calls: usize,
}
impl Fixture {
    fn new() -> Self {
        let root = target()
            .join("session-playback-adapter-time")
            .join(format!("{:032x}", rand::random::<u128>()));
        let root = RunDir::create(root).unwrap();
        let owner = SessionOwner::new_with_dependencies(SessionDependencies {
            device: DeviceOwner::new(None),
            fonts: FontRegistry::bundled(),
            network_services: NetworkServices::Disabled,
        })
        .unwrap();
        let s = owner.client();
        let id = s.add_rectangle(0., 0., 30., 40.).unwrap();
        for (action, arguments) in [
            ("set_processing_mode", json!({"id":id,"mode":"score"})),
            (
                "set_score_settings",
                json!({"id":id,"settings":{"power_percent":20.,"speed_mm_s":80.}}),
            ),
        ] {
            let r = s.action(action, arguments, true);
            assert!(r.ok, "{r:?}");
        }
        let server = SessionServer::start(s.clone(), None).unwrap();
        let trace = File::create(root.join("trace.jsonl")).unwrap();
        let mut f = Self {
            owner,
            s,
            server: Some(server),
            root,
            trace,
            pins: BTreeMap::new(),
            calls: 0,
        };
        f.record(json!({"kind":"source_bindings","test":hash(include_bytes!("session_playback_adapter_time.rs")),"session":hash(include_bytes!("../../src/session.rs")),"automation":hash(include_bytes!("../../src/automation.rs")),"playback":hash(include_bytes!("../../src/playback.rs")),"cli":hash(include_bytes!("../../src/bin/lasercraft-cli.rs")),"cli_args":hash(include_bytes!("../../src/bin/cli/args.rs")),"mcp":hash(include_bytes!("../../src/bin/lasercraft-mcp.rs")),"scope":"Typed injected Begin, real namedCLI api call and MCP tools/call; no native/device"}));
        eprintln!("Playback adapter evidence: {}", f.root.display());
        f
    }
    fn record(&mut self, value: Value) {
        writeln!(self.trace, "{value}").unwrap();
        self.trace.flush().unwrap();
    }
    fn request(&self, name: &str, args: Value, guarded: bool) -> LiveRequest {
        let m = self.s.metadata();
        LiveRequest {
            action: name.into(),
            arguments: args,
            expected_document_id: guarded.then_some(m.document_id),
            expected_revision: guarded.then_some(m.revision),
            discard_document_id: None,
        }
    }
    fn pin(&mut self, a: Adapter) -> PathBuf {
        let name = a.binary();
        if let Some((p, _)) = self.pins.get(name) {
            return p.clone();
        }
        let source = std::env::var_os("LASERCRAFT_ADAPTER_BIN_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| target().join("debug"))
            .join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
        assert!(
            source.is_file(),
            "Build explicit current adapter binary {}",
            source.display()
        );
        fs::create_dir_all(self.root.join("binaries")).unwrap();
        let path = self
            .root
            .join("binaries")
            .join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
        fs::copy(&source, &path).unwrap();
        let mut mode = fs::metadata(&path).unwrap().permissions();
        mode.set_readonly(true);
        fs::set_permissions(&path, mode).unwrap();
        let sha = hash(&fs::read(&path).unwrap());
        self.record(json!({"kind":"binary_pin","source":source,"path":path,"sha256":sha}));
        self.pins.insert(name.into(), (path.clone(), sha));
        path
    }
    fn call(&mut self, a: Adapter, r: LiveRequest) -> Value {
        let binary = self.pin(a);
        self.calls += 1;
        let label = format!("{:03}-{a:?}", self.calls);
        let input = self.root.join(format!("{label}.in"));
        let output = self.root.join(format!("{label}.out"));
        let errors = self.root.join(format!("{label}.err"));
        let mut cmd = Command::new(&binary);
        cmd.arg("--socket")
            .arg(self.server.as_ref().unwrap().socket_path());
        let payload = match a {
            Adapter::Cli => {
                if let Some(id) = &r.expected_document_id {
                    cmd.args(["--expected-document-id", id]);
                }
                if let Some(rev) = r.expected_revision {
                    cmd.arg("--expected-revision").arg(rev.to_string());
                }
                cmd.args(["api", "call", &r.action, &r.arguments.to_string()]);
                String::new()
            }
            Adapter::Mcp => {
                let mut args = r.arguments.clone();
                if let Some(id) = &r.expected_document_id {
                    args["expected_document_id"] = json!(id);
                }
                if let Some(rev) = r.expected_revision {
                    args["expected_revision"] = json!(rev);
                }
                format!(
                    "{}\n{}\n{}\n",
                    json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"elapsed-playback-test","version":"1"}}}),
                    json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
                    json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":r.action,"arguments":args}})
                )
            }
        };
        fs::write(&input, payload).unwrap();
        self.record(json!({"kind":"adapter_request","index":self.calls,"adapter":format!("{a:?}"),"request":r}));
        let mut group = Group(Some(
            cmd.process_group(0)
                .stdin(File::open(input).unwrap())
                .stdout(File::create(&output).unwrap())
                .stderr(File::create(&errors).unwrap())
                .spawn()
                .unwrap(),
        ));
        let pid = group.0.as_ref().unwrap().id();
        let status = group.finish();
        assert!(
            fs::metadata(&output).unwrap().len() < 1024 * 1024,
            "reply resource limit"
        );
        let bytes = fs::read(&output).unwrap();
        assert!(bytes.ends_with(b"\n"), "incomplete adapter reply");
        let rows = String::from_utf8(bytes)
            .unwrap()
            .lines()
            .map(|s| serde_json::from_str::<Value>(s).unwrap())
            .collect::<Vec<_>>();
        let reply = match a {
            Adapter::Cli => {
                assert_eq!(rows.len(), 1);
                let ok = rows[0]["ok"].as_bool().unwrap();
                assert_eq!(
                    status.code(),
                    Some(if ok { 0 } else { 2 }),
                    "{}",
                    fs::read_to_string(errors).unwrap()
                );
                rows[0].clone()
            }
            Adapter::Mcp => {
                assert!(status.success(), "{}", fs::read_to_string(errors).unwrap());
                assert_eq!(rows.len(), 2);
                assert_eq!(rows[0]["id"], 1);
                assert_eq!(rows[1]["id"], 2);
                assert!(rows[1].get("error").is_none(), "{rows:?}");
                let mut v = rows[1]["result"]["structuredContent"].clone();
                v["ok"] = json!(!rows[1]["result"]["isError"].as_bool().unwrap());
                v
            }
        };
        self.record(json!({"kind":"adapter_reply","index":self.calls,"adapter":format!("{a:?}"),"pid":pid,"reaped":true,"exit":status.code(),"reply":reply}));
        reply
    }
    fn accepted(&mut self, a: Adapter, name: &str, args: Value, guarded: bool) -> Value {
        let r = self.call(a, self.request(name, args, guarded));
        assert_eq!(r["ok"], true, "{r}");
        r["result"]["prepared_preview"].clone()
    }
    fn get(&mut self, a: Adapter) -> Value {
        self.accepted(a, "get_prepared_preview", json!({}), false)
    }
    fn control(&mut self, a: Adapter, v: &Value, c: Value) -> Value {
        self.accepted(a,"control_prepared_preview",json!({"expected_generation":v["generation"],"expected_control_revision":v["control_revision"],"command":c}),true)
    }
    fn typed_begin(&mut self, c: Arc<Clock>) -> Value {
        let m = self.s.metadata();
        let r = self
            .s
            .begin_prepared_preview_with_time(&m.document_id, m.revision, context(), c);
        self.record(json!({"kind":"typed_injected_begin","reply":r}));
        assert!(r.ok, "{r:?}");
        r.result.unwrap()["prepared_preview"].clone()
    }
    fn refusal(&mut self, a: Adapter, v: &Value, code: &str) {
        let r=self.call(a,self.request("control_prepared_preview",json!({"expected_generation":v["generation"],"expected_control_revision":v["control_revision"],"command":{"kind":"close"}}),true));
        assert_eq!(r["ok"], false);
        assert_eq!(r["code"], code);
    }
    fn checkpoint(&mut self, v: &Value, d: f64, x: f64, y: f64, playing: bool) {
        check(v, d, x, y, playing);
        self.record(json!({"kind":"literal_checkpoint","actual":v,"literal":{"distance":d,"x":x,"y":y,"playing":playing}}));
    }
    fn finish(&mut self) {
        for (name, (path, sha)) in &self.pins {
            assert!(fs::metadata(path).unwrap().permissions().readonly());
            assert_eq!(&hash(&fs::read(path).unwrap()), sha, "{name} pin changed");
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        while self.server.as_ref().unwrap().active_clients() != 0 {
            assert!(
                Instant::now() < deadline,
                "attachment handler retirement watchdog"
            );
            thread::sleep(Duration::from_millis(2));
        }
        let socket = self.server.as_ref().unwrap().socket_path().to_path_buf();
        drop(self.server.take());
        assert!(!socket.exists());
        self.owner
            .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
            .unwrap();
        self.record(json!({"kind":"joined_cleanup","adapter_calls":self.calls,"binary_pins":self.pins,"attachment_removed":true,"active_clients_before_drop":0,"scope":"Actual process exits reaped and SessionServer dropped before foreground owner drain; no resource plateau claim"}));
    }
}
fn near(a: f64, b: f64) {
    assert!((a - b).abs() < 1e-9, "{a} != literal {b}");
}
fn check(v: &Value, d: f64, x: f64, y: f64, playing: bool) {
    near(v["total_distance_mm"].as_f64().unwrap(), 140.);
    near(v["distance_mm"].as_f64().unwrap(), d);
    near(v["position"]["x"].as_f64().unwrap(), x);
    near(v["position"]["y"].as_f64().unwrap(), y);
    assert_eq!(v["playing"], playing);
    assert_eq!(v["machine_sequence_verified"], false);
    assert_eq!(v["device_acceptance_verified"], false);
}
#[test]
fn real_cli_and_mcp_share_elapsed_model_stale_guards_close_and_recovery() {
    let mut f = Fixture::new();
    let document = serde_json::to_value(f.s.document()).unwrap();
    let metadata = serde_json::to_value(f.s.metadata()).unwrap();
    for primary in [Adapter::Cli, Adapter::Mcp] {
        let other = primary.other();
        let clock = Clock::new();
        let first = f.typed_begin(clock.clone());
        f.checkpoint(&first, 0., 0., 0., false);
        let path = f.control(primary, &first, json!({"kind":"show_path"}));
        let speed = f.control(primary, &path, json!({"kind":"set_speed","multiplier":1.}));
        let play = f.control(primary, &speed, json!({"kind":"play"}));
        assert_eq!(play["playing"], true);
        clock.advance(250);
        let at15 = f.get(primary);
        f.checkpoint(&at15, 15., 15., 0., true);
        assert_eq!(f.get(other), at15);
        f.refusal(primary, &path, "stale_prepared_preview");
        assert_eq!(f.get(other), at15);
        let visible = f.control(
            primary,
            &at15,
            json!({"kind":"set_trajectory","visible":true}),
        );
        clock.advance(250);
        let at30 = f.get(primary);
        f.checkpoint(&at30, 30., 30., 0., true);
        assert_eq!(at30["control_revision"], visible["control_revision"]);
        let paused = f.control(other, &at30, json!({"kind":"pause"}));
        f.checkpoint(&paused, 30., 30., 0., false);
        clock.advance(1000);
        assert_eq!(f.get(primary), paused);
        // Actual historical generation, replaced through the approved typed Begin.
        let nextclock = Clock::new();
        let replacement = f.typed_begin(nextclock.clone());
        assert_ne!(replacement["generation"], paused["generation"]);
        f.refusal(other, &paused, "stale_prepared_preview");
        assert_eq!(f.get(primary), replacement);
        let nextpath = f.control(other, &replacement, json!({"kind":"show_path"}));
        let nextspeed = f.control(
            primary,
            &nextpath,
            json!({"kind":"set_speed","multiplier":1.}),
        );
        f.control(primary, &nextspeed, json!({"kind":"play"}));
        nextclock.advance(250);
        let running = f.get(other);
        f.checkpoint(&running, 15., 15., 0., true);
        assert!(
            f.control(other, &running, json!({"kind":"close"}))
                .is_null()
        );
        assert!(f.get(primary).is_null());
        // The serialized Begin uses its existing System clock; no elapsed assertion
        // is credited to it. Both adapters must reject injected JSON fields.
        let normal = f.accepted(
            primary,
            "begin_prepared_preview",
            json!({"context":context()}),
            true,
        );
        f.checkpoint(&normal, 0., 0., 0., false);
        assert_eq!(normal["gcode_sha256"], first["gcode_sha256"]);
        let bad = f.call(
            primary,
            f.request(
                "begin_prepared_preview",
                json!({"context":context(),"clock":"controlled"}),
                true,
            ),
        );
        assert_eq!(bad["ok"], false);
        assert_eq!(bad["code"], "invalid_arguments");
        assert_eq!(f.get(other), normal);
        assert!(f.control(other, &normal, json!({"kind":"close"})).is_null());
        for field in ["distance", "position"] {
            let mut bad = at15.clone();
            if field == "distance" {
                bad["distance_mm"] = json!(16.);
            } else {
                bad["position"]["x"] = json!(16.);
            }
            assert!(std::panic::catch_unwind(|| check(&bad, 15., 15., 0., true)).is_err());
        }
        assert_eq!(serde_json::to_value(f.s.document()).unwrap(), document);
        assert_eq!(serde_json::to_value(f.s.metadata()).unwrap(), metadata);
    }
    f.finish();
}
