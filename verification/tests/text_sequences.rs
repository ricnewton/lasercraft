//! Same-Session text source/draft lifecycle, fixed font; no native glyph-output claim.
use lasercraft::{
    composition::SelectionTarget as T,
    model::{Document, Shape},
    session::{LiveReply, LiveRequest, NetworkServices, SessionDependencies, SessionHandle},
    text::{FontFaceInput, FontRef, FontRegistry, TextPlacement, TextSpec},
};
use rand::{Rng, SeedableRng, rngs::StdRng};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
    sync::Arc,
};

/// Well-formed arguments, so a refusal reflects the pending-edit guard.
fn wellformed(action: &str) -> Value {
    let context = json!({"profile":"m1_ultra20_w_neutral_offline","material_category":"plastic","translation":{"x_offset_mm":0.0,"y_offset_mm":0.0,"provenance":"document_coordinates"},"manual_distance_mm":10.0});
    match action {
        "prepare_job" | "begin_prepared_preview" => json!({ "context": context }),
        "preview_processing_document" => json!({ "translation": context["translation"] }),
        "save_file" => json!({"path":"/nonexistent/lasercraft-guard-probe.json"}),
        "add_ellipse" => json!({"x":1,"y":1,"width":2,"height":2}),
        "create_rectangle" => {
            json!({"x":1,"y":1,"width":2,"height":2,"expected_selection_epoch":0})
        }
        "create_line" => {
            json!({"start":{"x":1,"y":1},"end_point":{"x":2,"y":2},"expected_selection_epoch":0})
        }
        "marking_begin" => json!({"expected_connection_epoch":1,"shape":"rectangle"}),
        _ => json!({}),
    }
}
const FONT: &str = "e82542aed8293f49fc83c4aaea566b1f6b4fc7a9ab5da11e6fb9bc0973b5324b";
fn fonts() -> Arc<FontRegistry> {
    let bytes = include_bytes!("../../crates/model/assets/fonts/Lato-Regular.ttf");
    assert_eq!(format!("{:x}", Sha256::digest(bytes)), FONT);
    Arc::new(
        FontRegistry::from_faces(vec![FontFaceInput {
            bytes: bytes.to_vec(),
            face_index: 0,
        }])
        .unwrap(),
    )
}
fn spec(text: &str, size: f64) -> TextSpec {
    TextSpec::new(
        text,
        FontRef {
            family: "Lato".into(),
            style: "Regular".into(),
            postscript_name: "Lato-Regular".into(),
            sha256: FONT.into(),
            face_index: 0,
        },
        size,
    )
}
#[derive(Clone)]
struct Expected {
    spec: TextSpec,
    /// Left-aligned text keeps its start through edits.
    left: f64,
    baseline: f64,
}
fn verify(d: &Document, l: &BTreeMap<u64, Expected>, sentinel: u64) {
    let mut ids = d.shapes.iter().map(Shape::id).collect::<Vec<_>>();
    ids.sort_unstable();
    let mut expected = l.keys().copied().chain([sentinel]).collect::<Vec<_>>();
    expected.sort_unstable();
    assert_eq!(ids, expected);
    for shape in &d.shapes {
        match shape {
            Shape::Text {
                id,
                spec,
                transform,
                layout,
            } => {
                let e = &l[id];
                assert_eq!(spec, &e.spec);
                assert_eq!(transform.skew_x, 0.);
                assert_eq!(transform.skew_y, 0.);
                assert!((transform.scale_x - e.spec.font_size_pt / 72.).abs() < 1e-12);
                assert!((transform.scale_y - e.spec.font_size_pt / 72.).abs() < 1e-12);
                assert!((transform.translate_y - e.baseline).abs() < 1e-9); // placement invariant, not an oracle for font advance/outline correctness
                assert!((transform.translate_x - e.left).abs() < 1e-9);
                assert!(layout.advance_width_mm > 0.);
            }
            Shape::Rectangle {
                id,
                x,
                y,
                width,
                height,
                ..
            } => {
                assert_eq!(*id, sentinel);
                assert_eq!([*x, *y, *width, *height], [10., 10., 5., 5.]);
            }
            other => panic!("unexpected {other:?}"),
        }
    }
}
#[derive(Clone)]
struct Guard {
    document: String,
    revision: u64,
    epoch: u64,
}
type FullSnapshot = (
    Document,
    lasercraft::controller::VectorState,
    lasercraft::session::SessionMetadata,
);
// Keep derived layout in the preservation oracle; project JSON intentionally omits it.
fn preserve_snapshot(snapshot: FullSnapshot) -> FullSnapshot {
    snapshot
}

struct Run {
    owner: lasercraft::session::SessionOwner,
    h: SessionHandle,
    fonts: Arc<FontRegistry>,
    l: BTreeMap<u64, Expected>,
    sentinel: u64,
    dir: PathBuf,
    trace: File,
    requests: u64,
    typed: u64,
}
impl Run {
    fn new(dir: &Path, fonts: Arc<FontRegistry>) -> Self {
        fs::create_dir_all(dir).unwrap();
        let h_owner =
            lasercraft::session::SessionOwner::new_with_dependencies(SessionDependencies {
                device: lasercraft::device::DeviceOwner::new(None),
                fonts: fonts.clone(),
                network_services: NetworkServices::Disabled,
            })
            .unwrap();
        let h = h_owner.client();
        let mut f = Self {
            owner: h_owner,
            h,
            fonts,
            l: BTreeMap::new(),
            sentinel: 0,
            dir: dir.into(),
            trace: File::create(dir.join("trace.jsonl")).unwrap(),
            requests: 0,
            typed: 0,
        };
        let r = f.ok(
            "add_rectangle",
            json!({"x":10.,"y":10.,"width":5.,"height":5.}),
        );
        f.sentinel = r["id"].as_u64().unwrap();
        for (text, center, baseline) in [("HELLO", 100., 80.), ("AV O8 i", 180., 120.)] {
            let s = spec(text, 36.);
            let r=f.ok("add_text",json!({"spec":s,"placement":{"center_x_mm":center,"baseline_y_mm":baseline},"expected_selection_epoch":f.guard().epoch}));
            let id = r["id"].as_u64().unwrap();
            let left =
                f.h.document()
                    .shapes
                    .iter()
                    .find_map(|shape| match shape {
                        Shape::Text {
                            id: text,
                            transform,
                            layout,
                            ..
                        } if *text == id => {
                            let left = transform.translate_x;
                            assert!(
                                (left + layout.advance_width_mm * transform.scale_x / 2. - center)
                                    .abs()
                                    < 1e-9
                            );
                            Some(left)
                        }
                        _ => None,
                    })
                    .unwrap();
            f.l.insert(
                id,
                Expected {
                    spec: s,
                    left,
                    baseline,
                },
            );
        }
        f.check();
        f
    }
    fn record(&mut self, v: Value) {
        writeln!(self.trace, "{v}").unwrap();
        self.trace.flush().unwrap();
    }
    fn guard(&self) -> Guard {
        let (_, v, m) = self.h.editor_snapshot();
        Guard {
            document: m.document_id,
            revision: m.revision,
            epoch: v.selection_epoch,
        }
    }
    fn snapshot(&self) -> FullSnapshot {
        preserve_snapshot(self.h.editor_snapshot())
    }
    fn req(&self, a: &str, args: Value) -> LiveRequest {
        let g = self.guard();
        LiveRequest {
            action: a.into(),
            arguments: args,
            expected_document_id: Some(g.document),
            expected_revision: Some(g.revision),
            discard_document_id: None,
        }
    }
    fn send(&mut self, r: LiveRequest) -> LiveReply {
        let reply = self.h.request(r.clone());
        self.requests += 1;
        self.record(json!({"event":"request","request":r,"reply":reply}));
        reply
    }
    fn ok(&mut self, a: &str, args: Value) -> Value {
        let r = self.send(self.req(a, args));
        assert!(r.ok, "{r:?}");
        r.result.unwrap()
    }
    fn check(&self) {
        verify(&self.h.document(), &self.l, self.sentinel);
    }
    fn select(&mut self, id: u64) {
        self.ok(
            "select_targets",
            json!({"targets":[T::Shape{id}],"change":"replace"}),
        );
    }
    fn set(&mut self, id: u64, s: TextSpec) {
        self.select(id);
        let old = self.l[&id].spec.clone();
        let r = self.ok(
            "set_text",
            json!({"id":id,"spec":s,"expected_selection_epoch":self.guard().epoch}),
        );
        assert_eq!(r["changed"], old != s);
        self.l.get_mut(&id).unwrap().spec = s;
        self.check();
    }
    fn reject(&mut self, r: LiveRequest, code: &str) {
        let before = self.snapshot();
        let reply = self.send(r);
        assert!(!reply.ok, "{reply:?}");
        assert_eq!(reply.code.as_deref(), Some(code));
        assert_eq!(self.snapshot(), before);
        self.check();
    }
    fn pending(&mut self, on: bool, g: &Guard) -> Result<(), String> {
        let r = self
            .h
            .set_text_edit_pending(on, &g.document, g.revision, g.epoch);
        self.typed += 1;
        self.record(json!({"event":"pending","on":on,"document":g.document,"revision":g.revision,"epoch":g.epoch,"result":r}));
        r
    }
    fn preview(&mut self, g: &Guard, id: u64, s: TextSpec) -> Result<(Document, u64), String> {
        let e = &self.l[&id];
        let r = self.h.preview_text(
            (&g.document, g.revision, g.epoch),
            Some(id),
            s.clone(),
            TextPlacement::Centered {
                center_x_mm: e.left,
                baseline_y_mm: e.baseline,
            },
        );
        self.typed += 1;
        self.record(json!({"event":"preview","id":id,"spec":s,"document":g.document,"revision":g.revision,"epoch":g.epoch,"ok":r.is_ok(),"error":r.as_ref().err()}));
        r
    }
    fn released(&mut self) {
        // Reaching ordinary argument validation proves the pending-draft gate
        // has actually cleared; this is not successful job preparation.
        let request = self.req("prepare_job", json!({}));
        self.reject(request, "invalid_arguments");
    }
    fn history(&mut self, before: BTreeMap<u64, Expected>) {
        let after = self.l.clone();
        self.ok("undo", json!({}));
        self.l = before;
        self.check();
        self.ok("redo", json!({}));
        self.l = after;
        self.check();
    }
}
fn root() -> PathBuf {
    std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target"))
        .join("text-sequences")
        .join(format!("batch-{:032x}", rand::random::<u128>()))
}
#[test]
fn source_oracle_rejects_wrong_text_placement_and_duplicate_identity() {
    let f = Run::new(&root().join("oracle"), fonts());
    let d = f.h.document();
    let mut wrong = d.clone();
    if let Shape::Text { spec, .. } = &mut wrong.shapes[1] {
        spec.text = "wrong source".into();
    }
    assert!(std::panic::catch_unwind(|| verify(&wrong, &f.l, f.sentinel)).is_err());
    let mut wrong = d.clone();
    if let Shape::Text { transform, .. } = &mut wrong.shapes[1] {
        transform.translate_y += 1.;
    }
    assert!(std::panic::catch_unwind(|| verify(&wrong, &f.l, f.sentinel)).is_err());
    let mut wrong = d.clone();
    wrong.shapes[2] = wrong.shapes[1].clone();
    assert!(std::panic::catch_unwind(|| verify(&wrong, &f.l, f.sentinel)).is_err());
}
#[test]
fn seeded_text_draft_workflows() {
    let count = std::env::var("LASERCRAFT_TEXT_SEEDS")
        .map(|s| s.parse::<u64>().unwrap())
        .unwrap_or(1);
    assert!((1..=100).contains(&count));
    let root = root();
    let fonts = fonts();
    let mut totals = [0usize; 10];
    for seed in 0..count {
        let mut f = Run::new(&root.join(format!("seed-{seed:03}")), fonts.clone());
        let mut rng = StdRng::seed_from_u64(seed);
        let ids = f.l.keys().copied().collect::<Vec<_>>();
        f.record(json!({"event":"source","seed":seed,"font_sha256":FONT,"test_sha256":format!("{:x}",Sha256::digest(include_bytes!("text_sequences.rs"))),"scope":"sameSession; literal source/font/size/placement ledger; no arbitrary glyph/native proof"}));
        for step in 0..100 {
            let kind = if step < 10 {
                step
            } else {
                rng.random_range(0..10)
            };
            totals[kind] += 1;
            let id = ids[rng.random_range(0..2)];
            let words = ["A", "B", "HELLO", "AV O8 i", "AB", "LASER", "X", "Y"];
            let next = spec(
                words[rng.random_range(0..words.len())],
                [12., 24., 36., 72.][rng.random_range(0..4)],
            );
            f.select(id);
            f.record(json!({"event":"workflow","step":step,"kind":kind,"id":id,"next":next}));
            match kind {
                0 => {
                    let before = f.l.clone();
                    let mut s = next.clone();
                    if s == f.l[&id].spec {
                        s.text.push('A');
                    }
                    f.set(id, s);
                    f.history(before);
                }
                1 => {
                    let g = f.guard();
                    let source_before = f.snapshot();
                    f.pending(true, &g).unwrap();
                    let before = f.snapshot();
                    let (d, preview_id) = f.preview(&g, id, next.clone()).unwrap();
                    assert_eq!(preview_id, id);
                    let mut l = f.l.clone();
                    l.get_mut(&id).unwrap().spec = next.clone();
                    verify(&d, &l, f.sentinel);
                    assert_eq!(f.snapshot(), before);
                    f.pending(false, &g).unwrap();
                    assert_eq!(f.snapshot(), source_before);
                    f.released();
                    f.set(id, next.clone());
                }
                2 => {
                    for action in [
                        "prepare_job",
                        "begin_prepared_preview",
                        "save_file",
                        "new_document",
                    ] {
                        f.select(id);
                        let g = f.guard();
                        let before = f.snapshot();
                        f.pending(true, &g).unwrap();
                        let path = f.dir.join("blocked.lcraft");
                        let mut args = wellformed(action);
                        if action == "save_file" {
                            args = json!({ "path": path });
                        }
                        let r = f.req(action, args);
                        f.reject(r, "unfinished_text");
                        assert!(!path.exists());
                        f.pending(false, &g).unwrap();
                        assert_eq!(f.snapshot(), before);
                        f.released();
                        f.set(id, next.clone());
                    }
                }
                3 => {
                    let g = f.guard();
                    let old = f.req(
                        "set_text",
                        json!({"id":id,"spec":next,"expected_selection_epoch":g.epoch}),
                    );
                    f.pending(true, &g).unwrap();
                    let mut remote = next.clone();
                    remote.text.push('R');
                    f.set(id, remote);
                    f.reject(old, "stale_revision");
                    f.released();
                    let before = f.snapshot();
                    assert_eq!(f.pending(true, &g).unwrap_err(), "Text edit origin changed");
                    assert_eq!(f.snapshot(), before);
                    assert_eq!(
                        f.preview(&g, id, next.clone()).unwrap_err(),
                        "Text preview origin changed"
                    );
                    assert_eq!(f.snapshot(), before);
                    f.set(id, next.clone());
                }
                4 => {
                    let g = f.guard();
                    let old = f.req(
                        "set_text",
                        json!({"id":id,"spec":next,"expected_selection_epoch":g.epoch}),
                    );
                    let other = if id == ids[0] { ids[1] } else { ids[0] };
                    f.select(other);
                    assert!(f.guard().epoch > g.epoch);
                    f.reject(old, "selection_changed");
                    f.set(id, next.clone());
                }
                5 => {
                    let old = f.guard();
                    f.pending(true, &old).unwrap();
                    let mut remote = next.clone();
                    remote.text.push('S');
                    f.set(id, remote);
                    let fresh = f.guard();
                    f.pending(true, &fresh).unwrap();
                    let before = f.snapshot();
                    assert_eq!(
                        f.pending(false, &old).unwrap_err(),
                        "Text edit registration changed"
                    );
                    assert_eq!(f.snapshot(), before);
                    let r = f.req("prepare_job", wellformed("prepare_job"));
                    f.reject(r, "unfinished_text");
                    f.pending(false, &fresh).unwrap();
                    f.released();
                    f.set(id, next.clone());
                }
                6 => {
                    let mut missing = next.clone();
                    missing.font = FontRef {
                        family: "Papyrus".into(),
                        postscript_name: String::new(),
                        sha256: "0".repeat(64),
                        ..missing.font
                    };
                    for (bad, code) in [
                        (spec("tab\tstop", 36.), "unsupported_text"),
                        (spec("A", 0.), "invalid_document"),
                        (spec("A", 1001.), "invalid_document"),
                        (missing, "font_unavailable"),
                    ] {
                        f.select(id);
                        let r = f.req(
                            "set_text",
                            json!({"id":id,"spec":bad,"expected_selection_epoch":f.guard().epoch}),
                        );
                        f.reject(r, code);
                        f.set(id, next.clone());
                    }
                }
                7 => {
                    let before = f.snapshot();
                    let same = f.l[&id].spec.clone();
                    f.set(id, same);
                    assert_eq!(f.snapshot(), before);
                    f.set(id, next.clone());
                }
                8 => {
                    let path = f.dir.join("text.lcraft");
                    f.ok("save_file", json!({"path":path}));
                    let bytes = fs::read(&path).unwrap();
                    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(&bytes)).unwrap();
                    let container: Value =
                        serde_json::from_reader(archive.by_name("document.json").unwrap()).unwrap();
                    assert_eq!(container["sheets"].as_array().unwrap().len(), 1);
                    let stored = container["sheets"][0]["document"].clone();
                    for shape in stored["shapes"].as_array().unwrap() {
                        assert!(shape.get("layout").is_none());
                    }
                    let decoded = lasercraft::design::decode_design(&bytes, &f.fonts).unwrap();
                    assert_eq!(decoded.sheets.len(), 1);
                    verify(&decoded.sheets[0].document, &f.l, f.sentinel);
                    let mut invalid = stored.clone();
                    let index = invalid["shapes"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .position(|s| s["id"] == id)
                        .unwrap();
                    invalid["shapes"][index]["spec"]["font"] = json!({"family":"Papyrus"});
                    let mut r = f.req("load_json", json!({"document":invalid}));
                    r.discard_document_id = Some(f.guard().document);
                    f.reject(r, "font_unavailable");
                    assert_eq!(fs::read(&path).unwrap(), bytes);
                    let mut r = f.req("open_file", json!({"path":path}));
                    r.discard_document_id = Some(f.guard().document);
                    let reply = f.send(r);
                    assert!(reply.ok, "{reply:?}");
                    f.check();
                    f.set(id, next.clone());
                }
                9 => {
                    let before = f.l.clone();
                    let dx = if rng.random::<bool>() { 3. } else { -3. };
                    let dy = if rng.random::<bool>() { 2. } else { -2. };
                    f.ok("translate_targets",json!({"targets":[T::Shape{id}],"delta_x":dx,"delta_y":dy,"expected_selection_epoch":f.guard().epoch}));
                    let e = f.l.get_mut(&id).unwrap();
                    e.left += dx;
                    e.baseline += dy;
                    f.check();
                    f.history(before);
                    f.set(id, next.clone());
                }
                _ => unreachable!(),
            };
            f.check();
            f.record(json!({"event":"complete_workflow","step":step,"requests":f.requests,"typed":f.typed}));
        }
        f.owner
            .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
            .unwrap();
        f.record(json!({"event":"complete","workflows":100,"requests":f.requests,"typed":f.typed}));
        eprintln!("Text seed{seed}: {}", root.display());
    }
    fs::write(
        root.join("summary.json"),
        serde_json::to_vec_pretty(&json!({"seeds":count,"workflows":count*100,"classes":totals}))
            .unwrap(),
    )
    .unwrap();
}

#[test]
fn preservation_snapshot_detects_unserialized_layout_mutation() {
    let f = Run::new(&root().join("layout-oracle"), fonts());
    let before = f.h.editor_snapshot();
    let mut after = before.clone();
    if let Shape::Text { layout, .. } = &mut after.0.shapes[1] {
        layout.advance_width_mm += 1.;
    } else {
        panic!("text fixture");
    }
    assert_ne!(preserve_snapshot(before), preserve_snapshot(after));
}
