#![cfg(unix)]
use lasercraft::session::SessionServer;
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    path::PathBuf,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
};
struct Peer {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    mcp: bool,
    attached: bool,
    seq: u64,
}
impl Peer {
    fn new(mcp: bool, socket: Option<&str>) -> Self {
        let mut command = Command::new(if mcp {
            env!("CARGO_BIN_EXE_lasercraft-mcp")
        } else {
            env!("CARGO_BIN_EXE_lasercraft-cli")
        });
        if let Some(s) = socket {
            command.args(["--socket", s]);
        }
        if !mcp {
            command.arg("stream");
        }
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap();
        let input = child.stdin.take().unwrap();
        let output = BufReader::new(child.stdout.take().unwrap());
        let mut peer = Self {
            child,
            input,
            output,
            mcp,
            attached: socket.is_some(),
            seq: 0,
        };
        if mcp {
            peer.exchange(json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"clipboard-test","version":"1"}}}));
            writeln!(
                peer.input,
                "{}",
                json!({"jsonrpc":"2.0","method":"notifications/initialized"})
            )
            .unwrap();
            peer.input.flush().unwrap();
        }
        peer
    }
    fn exchange(&mut self, value: Value) -> Value {
        writeln!(self.input, "{value}").unwrap();
        self.input.flush().unwrap();
        let mut line = String::new();
        assert!(self.output.read_line(&mut line).unwrap() > 0);
        serde_json::from_str(&line).unwrap()
    }
    fn call(&mut self, action: &str, mut args: Value, guard: Option<(&str, u64)>) -> Value {
        self.seq += 1;
        let raw = if self.mcp {
            if let Some((id, rev)) = guard {
                args["expected_document_id"] = json!(id);
                args["expected_revision"] = json!(rev);
            }
            self.exchange(json!({"jsonrpc":"2.0","id":self.seq,"method":"tools/call","params":{"name":action,"arguments":args}}))
        } else {
            let mut command = json!({"action":action,"arguments":args});
            if let Some((id, rev)) = guard {
                command["expected_document_id"] = json!(id);
                command["expected_revision"] = json!(rev);
            }
            self.exchange(command)
        };
        if self.mcp {
            let result = raw["result"]["structuredContent"].clone();
            assert!(!result.is_null(), "{raw}");
            if raw["result"]["isError"] == false {
                if self.attached {
                    json!({"ok":true,"result":result["result"],"session":result["session"]})
                } else {
                    json!({"ok":true,"result":result})
                }
            } else {
                result
            }
        } else {
            raw
        }
    }
    fn ok(&mut self, action: &str, args: Value, guard: Option<(&str, u64)>) -> Value {
        let reply = self.call(action, args, guard);
        assert_eq!(reply["ok"], true, "{reply}");
        reply["result"].clone()
    }
}
impl Drop for Peer {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
fn path(label: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/clipboard-process-proof");
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(format!("{}-{label}.clip", std::process::id()))
}
fn targets() -> Value {
    json!([{"kind":"shape","id":1}])
}
fn standalone(mcp: bool) {
    let file = path(if mcp { "mcp" } else { "cli" });
    let _ = std::fs::remove_file(&file);
    let mut p = Peer::new(mcp, None);
    p.ok("import_bitmap_file",json!({"path":format!("{}/tests/fixtures/specs/draft/fixtures/UI-019/opaque-asymmetric.png",env!("CARGO_MANIFEST_DIR"))}),None);
    let before = p.ok("document", json!({}), None);
    let copy = p.ok(
        "copy_fragment",
        json!({"targets":targets(),"path":file,"replace":false}),
        None,
    );
    assert!(copy["bytes"].as_u64().unwrap() > 100);
    let original = std::fs::read(&file).unwrap();
    assert_eq!(copy["digest"], lasercraft::raster::sha256(&original));
    assert_ne!(
        p.call(
            "copy_fragment",
            json!({"targets":targets(),"path":file,"replace":false}),
            None
        )["ok"],
        true
    );
    let cut = p.ok(
        "prepare_cut_fragment",
        json!({"targets":targets(),"path":file,"replace":true}),
        None,
    );
    assert_eq!(p.ok("document", json!({}), None), before);
    p.ok(
        "commit_cut_fragment",
        json!({"ticket":cut["cut"]["ticket"],"digest":cut["digest"]}),
        None,
    );
    assert_eq!(
        p.ok("document", json!({}), None)["document"]["shapes"],
        json!([])
    );
    p.ok("undo", json!({}), None);
    assert_ne!(
        p.call(
            "commit_cut_fragment",
            json!({"ticket":cut["cut"]["ticket"],"digest":cut["digest"]}),
            None
        )["ok"],
        true
    );
    let guard = p.ok("clipboard_guard", json!({}), None);
    let pasted = p.ok(
        "paste_fragment",
        json!({"path":file,"placement":{"mode":"ordinary"},"expected_guard":guard}),
        None,
    );
    assert_eq!(pasted["shape_ids"].as_array().unwrap().len(), 1);
    assert_ne!(
        p.call(
            "paste_fragment",
            json!({"path":file,"placement":{"mode":"ordinary"},"expected_guard":guard}),
            None
        )["ok"],
        true
    );
    let dangling = p.ok(
        "prepare_cut_fragment",
        json!({"targets":targets(),"path":file,"replace":true}),
        None,
    );
    drop(p);
    let mut fresh = Peer::new(mcp, None);
    assert_ne!(
        fresh.call(
            "commit_cut_fragment",
            json!({"ticket":dangling["cut"]["ticket"],"digest":dangling["digest"]}),
            None
        )["ok"],
        true
    );
    let guard = fresh.ok("clipboard_guard", json!({}), None);
    fresh.ok(
        "paste_fragment",
        json!({"path":file,"placement":{"mode":"ordinary"},"expected_guard":guard}),
        None,
    );
    std::fs::remove_file(file).unwrap();
}
#[test]
fn standalone_cli_bitmap_file_two_phase_and_session_death() {
    standalone(false)
}
#[test]
fn standalone_mcp_bitmap_file_two_phase_and_session_death() {
    standalone(true)
}
#[test]
fn attached_cli_mcp_share_session_ticket_and_refuse_stale_revision() {
    let h_owner = lasercraft::session::SessionOwner::new().unwrap();
    let h = h_owner.client();
    let notifications = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = notifications.clone();
    let server = SessionServer::start_with_notifier(
        h.clone(),
        Some(std::sync::Arc::new(move || {
            counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        })),
    )
    .unwrap();
    let socket = server.socket_path().to_str().unwrap();
    let file = path("attached");
    let _ = std::fs::remove_file(&file);
    let mut cli = Peer::new(false, Some(socket));
    let empty = h.metadata();
    cli.ok("import_bitmap_file",json!({"path":format!("{}/tests/fixtures/specs/draft/fixtures/UI-019/opaque-asymmetric.png",env!("CARGO_MANIFEST_DIR"))}),Some((&empty.document_id,empty.revision)));
    let meta = h.metadata();
    let before = h.document();
    let receipt = cli.ok(
        "prepare_cut_fragment",
        json!({"targets":targets(),"path":file,"replace":false}),
        Some((&meta.document_id, meta.revision)),
    );
    drop(cli);
    assert_eq!(h.document(), before);
    let mut mcp = Peer::new(true, Some(socket));
    let list = mcp.exchange(json!({"jsonrpc":"2.0","id":25,"method":"tools/list"}));
    for action in [
        "copy_fragment",
        "prepare_cut_fragment",
        "commit_cut_fragment",
        "cancel_cut_fragment",
        "paste_fragment",
        "clipboard_guard",
    ] {
        let t = list["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == action)
            .unwrap();
        assert!(
            t["inputSchema"]["required"]
                .as_array()
                .unwrap()
                .contains(&json!("expected_revision"))
        );
    }
    let args = json!({"ticket":receipt["cut"]["ticket"],"digest":receipt["digest"]});
    assert_ne!(
        mcp.call(
            "commit_cut_fragment",
            args.clone(),
            Some((&meta.document_id, meta.revision + 1))
        )["ok"],
        true
    );
    assert_eq!(h.document(), before);
    mcp.ok(
        "commit_cut_fragment",
        args,
        Some((&meta.document_id, meta.revision)),
    );
    assert!(h.document().shapes.is_empty());
    let now = h.metadata();
    let guard = mcp.ok(
        "clipboard_guard",
        json!({}),
        Some((&now.document_id, now.revision)),
    );
    let mut cli = Peer::new(false, Some(socket));
    cli.ok(
        "paste_fragment",
        json!({"path":file,"placement":{"mode":"ordinary"},"expected_guard":guard}),
        Some((&now.document_id, now.revision)),
    );
    assert_eq!(h.document(), before);
    assert!(notifications.load(std::sync::atomic::Ordering::SeqCst) >= 4);
    assert!(h.undo());
    assert!(h.document().shapes.is_empty());
    std::fs::remove_file(file).unwrap();
}
#[test]
fn large_bitmap_file_transport_exceeds_json_record_budget_without_large_responses() {
    let png_path = path("large-input").with_extension("png");
    let mut pixels = vec![0u8; 1024 * 1024 * 3];
    let mut seed = 17u32;
    for pixel in &mut pixels {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        *pixel = seed as u8;
    }
    let mut bytes = vec![];
    {
        let mut encoder = png::Encoder::new(&mut bytes, 1024, 1024);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        encoder
            .write_header()
            .unwrap()
            .write_image_data(&pixels)
            .unwrap();
    }
    assert!(bytes.len() > lasercraft::automation::MAX_LINE_BYTES);
    std::fs::write(&png_path, &bytes).unwrap();
    for mcp in [false, true] {
        let file = path(if mcp { "large-mcp" } else { "large-cli" });
        let _ = std::fs::remove_file(&file);
        let mut peer = Peer::new(mcp, None);
        peer.ok(
            "import_bitmap_file",
            json!({"path":png_path,"width_mm":40}),
            None,
        );
        let exported = peer.ok(
            "copy_fragment",
            json!({"targets":targets(),"path":file,"replace":false}),
            None,
        );
        assert!(
            exported["bytes"].as_u64().unwrap() > lasercraft::automation::MAX_LINE_BYTES as u64
        );
        assert!(serde_json::to_vec(&exported).unwrap().len() < 1024);
        let guard = peer.ok("clipboard_guard", json!({}), None);
        peer.ok(
            "paste_fragment",
            json!({"path":file,"placement":{"mode":"ordinary"},"expected_guard":guard}),
            None,
        );
        std::fs::remove_file(file).unwrap();
    }
    std::fs::remove_file(png_path).unwrap();
}
