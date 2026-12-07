//! Exact file-route refusal/recovery; process custody copied from the established adapter fixture.
#![cfg(target_os = "linux")]
use lasercraft::{
    device::DeviceOwner,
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
#[derive(Clone, Copy, Debug)]
enum Adapter {
    Cli,
    Mcp,
}
impl Adapter {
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
    s: SessionHandle,
    server: Option<SessionServer>,
    root: RunDir,
    trace: File,
    pins: BTreeMap<String, (PathBuf, String)>,
    calls: usize,
}
impl Fixture {
    fn new() -> (Self, SessionOwner) {
        let root = target()
            .join("import-svg-file-boundaries")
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
            s,
            server: Some(server),
            root,
            trace,
            pins: BTreeMap::new(),
            calls: 0,
        };
        f.record(json!({"kind":"source_bindings","test":hash(include_bytes!("import_svg_file_boundaries.rs")),"session":hash(include_bytes!("../../src/session.rs")),"automation":hash(include_bytes!("../../src/automation.rs")),"io":hash(include_bytes!("../../crates/model/src/io.rs")),"scope":"Exact SVG file route on real attached CLI/MCP; offline fonts/device; no native."}));
        eprintln!("SVG file adapter evidence: {}", f.root.display());
        (f, owner)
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
        self.record(json!({"kind":"joined_cleanup","adapter_calls":self.calls,"binary_pins":self.pins,"attachment_removed":true,"active_clients_before_drop":0,"scope":"Actual process exits reaped and SessionServer dropped after foreground owner drop; no resource plateau claim"}));
    }
}
use lasercraft::model::{Document, GroupMember, MAX_FILE_BYTES, Shape};
const VALID: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="40mm" height="40mm" viewBox="0 0 40 40" fill="none" stroke="black"><rect x="0" y="0" width="10" height="20"/><rect x="20" y="10" width="8" height="6"/></svg>"#;
const PARTIAL: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="40mm" height="40mm" viewBox="0 0 40 40" fill="none" stroke="black"><rect x="0" y="0" width="10" height="20"/><use href="#missing"/></svg>"##;
fn literal_import(before: &Document, after: &Document, ids: &[u64], center: f64) {
    assert_eq!(ids.len(), 2);
    assert_ne!(ids[0], ids[1]);
    assert_eq!(after.shapes.len(), before.shapes.len() + 2);
    assert_eq!(
        &after.shapes[..before.shapes.len()],
        before.shapes.as_slice()
    );
    let expected = [
        [center - 14., center - 10., 10., 20.],
        [center + 6., center, 8., 6.],
    ];
    for (i, shape) in after.shapes[before.shapes.len()..].iter().enumerate() {
        let Shape::Rectangle {
            id,
            x,
            y,
            width,
            height,
            reflection,
            corners: _,
            transform,
        } = shape
        else {
            panic!("expected literal rectangle")
        };
        assert!(transform.is_identity());
        assert_eq!(*id, ids[i]);
        assert_eq!([*x, *y, *width, *height], expected[i]);
        assert_eq!(*reflection, Default::default());
    }
    assert_eq!(after.groups.len(), before.groups.len() + 1);
    assert_eq!(
        &after.groups[..before.groups.len()],
        before.groups.as_slice()
    );
    assert_eq!(
        after.groups.last().unwrap().members,
        vec![
            GroupMember::Shape { id: ids[0] },
            GroupMember::Shape { id: ids[1] }
        ]
    );
    // Existing inactive/active profile payloads are preserved; new defaults are
    // deliberately not derived from the production initializer as an oracle.
    for binding in &before.processing_settings {
        assert_eq!(
            after
                .processing_settings
                .iter()
                .find(|b| b.shape_id == binding.shape_id),
            Some(binding)
        );
    }
}
#[test]
#[ignore = "requires explicitly built current CLI/MCP binaries; run with --include-ignored"]
fn file_import_refuses_exact_file_failures_then_recovers_through_each_adapter() {
    for adapter in [Adapter::Cli, Adapter::Mcp] {
        let (mut f, owner) = Fixture::new();
        let mut owner = Some(owner);
        let first = f.s.document().shapes[0].id();
        let path = f.root.join("input.svg");
        let sentinel = f.root.join("untouched.svg");
        fs::write(&sentinel, b"unrelated file must remain byte exact").unwrap();
        let sentinel_bytes = fs::read(&sentinel).unwrap();
        // Keep a real Redo entry at the first refusal, not merely false flags.
        assert!(
            f.s.action(
                "rename_object",
                json!({"target":{"kind":"shape","id":first},"name":"temporary name"}),
                true
            )
            .ok
        );
        assert!(f.s.undo());
        assert!(f.s.metadata().can_redo);
        for (i, label) in [
            "missing-file",
            "oversized-file",
            "partial-malformed-design",
            "captured-old-source",
            "after-owner-drop",
        ]
        .into_iter()
        .enumerate()
        {
            match label {
                "missing-file" => assert!(!path.exists()),
                "oversized-file" => {
                    File::create(&path)
                        .unwrap()
                        .set_len((MAX_FILE_BYTES + 1) as u64)
                        .unwrap();
                }
                "partial-malformed-design" | "after-owner-drop" => {
                    fs::write(&path, PARTIAL).unwrap()
                }
                "captured-old-source" => fs::write(&path, VALID).unwrap(),
                _ => unreachable!(),
            }
            let request = f.request(
                "import_design_file",
                json!({"path":path,"unit_profile":"svg96"}),
                true,
            );
            if label == "captured-old-source" {
                let old = request.expected_revision.unwrap();
                assert!(f.s.action("rename_object",json!({"target":{"kind":"shape","id":first},"name":"public change retires captured import revision"}),true).ok);
                assert_eq!(f.s.metadata().revision, old + 1);
            }
            if label == "after-owner-drop" {
                drop(owner.take());
                f.record(json!({"kind":"foreground_owner_dropped","services":"owner_closed","local_import":"remains supported"}));
            }
            let before = f.s.editor_snapshot();
            let bytes = fs::read(&path).ok();
            let refused = f.call(adapter, request.clone());
            let code = match label {
                "missing-file" | "oversized-file" => "file_error",
                "captured-old-source" => "stale_revision",
                _ => "validation_error",
            };
            assert_eq!(refused["ok"], false, "{refused}");
            assert_eq!(refused["code"], code, "{refused}");
            assert_eq!(
                f.s.editor_snapshot(),
                before,
                "refusal changed editor/history"
            );
            assert_eq!(fs::read(&path).ok(), bytes, "refusal changed input file");
            assert_eq!(fs::read(&sentinel).unwrap(), sentinel_bytes);
            f.record(json!({"kind":"refusal_checkpoint","label":label,"request":request,"reply":refused,"before":before,"after":f.s.editor_snapshot(),"input_bytes":bytes.as_ref().map(Vec::len),"input_sha256":bytes.as_ref().map(|b|hash(b))}));
            fs::write(&path, VALID).unwrap();
            let accepted = f.call(
                adapter,
                f.request(
                    "import_design_file",
                    json!({"path":path,"unit_profile":"svg96"}),
                    true,
                ),
            );
            assert_eq!(accepted["ok"], true, "{accepted}");
            let ids = accepted["result"]["shape_ids"]
                .as_array()
                .unwrap()
                .iter()
                .map(|x| x.as_u64().unwrap())
                .collect::<Vec<_>>();
            let after = f.s.editor_snapshot();
            let center = 150. + 4. * i as f64;
            literal_import(&before.0, &after.0, &ids, center);
            assert_eq!(
                accepted["result"]["group_id"],
                json!(after.0.groups.last().unwrap().id)
            );
            assert_eq!(after.2.document_id, before.2.document_id);
            assert_eq!(after.2.revision, before.2.revision + 1);
            assert!(after.2.can_undo && !after.2.can_redo);
            assert_eq!(fs::read(&path).unwrap(), VALID.as_bytes());
            assert!(f.s.undo());
            let undone = f.s.document();
            assert_eq!(undone, before.0);
            assert!(f.s.redo());
            assert_eq!(f.s.document(), after.0);
            assert_eq!(fs::read(&sentinel).unwrap(), sentinel_bytes);
            f.record(json!({"kind":"recovery_checkpoint","label":label,"reply":accepted,"before":before,"after":after,"literal_center":center,"undo_document":undone,"redo_document":f.s.document(),"input_sha256":hash(&fs::read(&path).unwrap()),"history":"actual direct Undo/Redo"}));
            if i == 0 {
                let mut wrong = after.0.clone();
                if let Shape::Rectangle { width, .. } = &mut wrong.shapes[before.0.shapes.len()] {
                    *width += 1.;
                }
                assert!(
                    std::panic::catch_unwind(|| literal_import(&before.0, &wrong, &ids, center))
                        .is_err()
                );
                f.record(
                    json!({"kind":"oracle_negative","mutation":"imported width+1","rejected":true}),
                );
            }
        }
        assert!(owner.is_none());
        assert_eq!(f.calls, 10);
        f.finish();
    }
}
