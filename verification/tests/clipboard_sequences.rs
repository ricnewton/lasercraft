//! In-memory clipboard workflows through public Session controllers, never OS clipboard.
// Samples /proc/self for descriptor, task and memory counts.
#![cfg(target_os = "linux")]
use lasercraft::{
    clipboard::{ClipboardFragment, CutReceipt, PastePlacement},
    composition::SelectionTarget as T,
    model::{Document, GroupMember, Point, Shape},
    session::{
        LiveReply, LiveRequest, NativeClipboardCapture, NetworkServices, SessionDependencies,
        SessionHandle,
    },
    text::FontRegistry,
};
use rand::{Rng, SeedableRng, rngs::StdRng};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::Write,
    path::PathBuf,
    sync::Arc,
};
#[derive(Clone, Default)]
struct Ledger {
    shapes: BTreeMap<u64, [f64; 4]>,
    order: Vec<u64>,
    groups: BTreeMap<u64, [u64; 2]>,
}
fn verify(doc: &Document, l: &Ledger) {
    assert_eq!(doc.shapes.len(), l.shapes.len());
    assert_eq!(
        doc.shapes.iter().map(Shape::id).collect::<Vec<_>>(),
        l.order
    );
    for s in &doc.shapes {
        match s {
            Shape::Rectangle {
                id,
                x,
                y,
                width,
                height,
                ..
            } => assert_eq!(l.shapes.get(id), Some(&[*x, *y, *width, *height])),
            other => panic!("unexpected {other:?}"),
        }
    }
    let groups: BTreeMap<_, _> = doc
        .groups
        .iter()
        .map(|g| (g.id, g.members.clone()))
        .collect();
    assert_eq!(groups.len(), doc.groups.len());
    assert_eq!(
        groups,
        l.groups
            .iter()
            .map(|(id, ids)| (
                *id,
                ids.iter()
                    .map(|id| GroupMember::Shape { id: *id })
                    .collect::<Vec<_>>()
            ))
            .collect()
    );
}
fn fonts() -> Arc<FontRegistry> {
    FontRegistry::bundled()
}
fn session(fonts: Arc<FontRegistry>) -> lasercraft::session::SessionOwner {
    lasercraft::session::SessionOwner::new_with_dependencies(SessionDependencies {
        device: lasercraft::device::DeviceOwner::new(None),
        fonts,
        network_services: NetworkServices::Disabled,
    })
    .unwrap()
}
struct Run {
    h: SessionHandle,
    owner: lasercraft::session::SessionOwner,
    l: Ledger,
    source: u64,
    selected: Vec<T>,
    trace: File,
    calls: usize,
    cleanup_calls: usize,
}
impl Run {
    fn new(path: &std::path::Path, fonts: Arc<FontRegistry>) -> Self {
        fs::create_dir_all(path).unwrap();
        let h_owner = session(fonts);
        let mut f = Self {
            h: h_owner.client(),
            owner: h_owner,
            l: Ledger::default(),
            source: 0,
            selected: vec![],
            trace: File::create(path.join("trace.jsonl")).unwrap(),
            calls: 0,
            cleanup_calls: 0,
        };
        let a = f.add([20., 20., 10., 7.]);
        let b = f.add([40., 25., 8., 9.]);
        f.add([130., 150., 6., 5.]);
        f.select(vec![T::Shape { id: a }, T::Shape { id: b }]);
        let r = f.ok(
            "group_targets",
            json!({"targets":f.selected,"expected_selection_epoch":f.epoch()}),
        );
        let id = r["group_id"].as_u64().unwrap();
        f.l.groups.insert(id, [a, b]);
        f.source = id;
        f.selected = vec![T::Group { id }];
        f.check();
        f
    }
    fn record(&mut self, v: Value) {
        writeln!(self.trace, "{v}").unwrap();
        self.trace.flush().unwrap();
    }
    fn req(&self, action: &str, args: Value) -> LiveRequest {
        let m = self.h.metadata();
        LiveRequest {
            action: action.into(),
            arguments: args,
            expected_document_id: Some(m.document_id),
            expected_revision: Some(m.revision),
            discard_document_id: None,
        }
    }
    fn call(&mut self, action: &str, args: Value) -> LiveReply {
        let request = self.req(action, args);
        let r = self.h.request(request.clone());
        self.calls += 1;
        self.record(json!({"event":"action","request":request,"reply":r}));
        r
    }
    fn ok(&mut self, action: &str, args: Value) -> Value {
        let r = self.call(action, args);
        assert!(r.ok, "{r:?}");
        r.result.unwrap()
    }
    fn epoch(&self) -> u64 {
        self.h.editor_snapshot().1.selection_epoch
    }
    fn snapshot(&self) -> Value {
        let (d, v, m) = self.h.editor_snapshot();
        json!({"document":d,"vector":v,"metadata":m})
    }
    fn check(&self) {
        verify(&self.h.document(), &self.l);
        assert_eq!(self.h.editor_snapshot().1.selection_targets, self.selected);
    }
    fn add(&mut self, rect: [f64; 4]) -> u64 {
        let r = self.ok(
            "add_rectangle",
            json!({"x":rect[0],"y":rect[1],"width":rect[2],"height":rect[3]}),
        );
        let id = r["id"].as_u64().unwrap();
        self.l.shapes.insert(id, rect);
        self.l.order.push(id);
        self.selected = vec![T::Shape { id }];
        id
    }
    fn select(&mut self, targets: Vec<T>) {
        self.ok(
            "select_targets",
            json!({"targets":targets,"change":"replace","expected_selection_epoch":self.epoch()}),
        );
        self.selected = targets;
    }
    fn capture(&mut self, cut: bool) -> NativeClipboardCapture {
        self.select(vec![T::Group { id: self.source }]);
        let before = self.snapshot();
        let m = self.h.metadata();
        let c = self
            .h
            .submit_capture_clipboard(
                cut,
                (m.document_id, m.revision),
                self.selected.clone(),
                self.epoch(),
            )
            .wait()
            .expect("native capture is applied")
            .unwrap();
        self.calls += 1;
        assert_eq!(self.snapshot(), before);
        self.record(json!({"event":"capture","cut":cut,"content_id":c.fragment.content_id(),"encoded_sha256":format!("{:x}",Sha256::digest(c.fragment.encode().unwrap())),"receipt":c.cut}));
        c
    }
    fn paste(
        &mut self,
        fragment: &ClipboardFragment,
        placement: PastePlacement,
        delta: [f64; 2],
        source: [u64; 2],
        geometry: [[f64; 4]; 2],
    ) -> u64 {
        let context = self.h.submit_clipboard_context().wait().unwrap().unwrap();
        let request = self.req(
            "paste_fragment",
            json!({"path":"","placement":placement,"expected_guard":context.guard}),
        );
        let r = self
            .h
            .submit_clipboard(
                lasercraft::session::IntoCommandRequest::into_command_request(request).unwrap(),
                Some(fragment.clone()),
            )
            .wait()
            .expect("native paste is applied");
        self.calls += 1;
        self.record(json!({"event":"paste","placement":placement,"reply":r}));
        assert!(r.ok, "{r:?}");
        let v = r.result.unwrap();
        assert_eq!(v["delta"], json!({"x":delta[0],"y":delta[1]}));
        let ids: Vec<u64> = serde_json::from_value(v["shape_ids"].clone()).unwrap();
        let groups: Vec<u64> = serde_json::from_value(v["group_ids"].clone()).unwrap();
        assert_eq!(ids.len(), 2);
        assert_eq!(groups.len(), 1);
        assert_ne!(ids[0], ids[1]);
        assert!(ids.iter().all(|id| !self.l.shapes.contains_key(id)));
        assert!(!self.l.groups.contains_key(&groups[0]));
        let selected: BTreeSet<u64> = self
            .selected
            .iter()
            .flat_map(|t| match t {
                T::Shape { id } => vec![*id],
                T::Group { id } => self.l.groups[id].to_vec(),
            })
            .collect();
        let at = self
            .l
            .order
            .iter()
            .rposition(|id| selected.contains(id))
            .map_or(self.l.order.len(), |i| i + 1);
        for i in 0..2 {
            let mut rect = geometry[i];
            rect[0] += delta[0];
            rect[1] += delta[1];
            self.l.shapes.insert(ids[i], rect);
        }
        self.l.order.splice(at..at, ids.clone());
        self.l.groups.insert(groups[0], [ids[0], ids[1]]);
        self.selected = vec![T::Group { id: groups[0] }];
        assert_eq!(v["selection_targets"], json!(self.selected));
        assert_ne!(source[0], source[1]);
        self.check();
        groups[0]
    }
    fn base(&self) -> ([u64; 2], [[f64; 4]; 2]) {
        let ids = self.l.groups[&self.source];
        (ids, [self.l.shapes[&ids[0]], self.l.shapes[&ids[1]]])
    }
    fn remove_source(&mut self, t: &CutReceipt) {
        let ids = self.l.groups[&self.source];
        self.ok(
            "commit_cut_fragment",
            json!({"ticket":t.ticket,"digest":t.digest}),
        );
        self.l.groups.remove(&self.source);
        for id in ids {
            self.l.shapes.remove(&id);
            self.l.order.retain(|v| *v != id);
        }
        self.selected = vec![];
        self.check();
    }
    fn rejected_commit(&mut self, t: &CutReceipt, digest: &str) {
        let before = self.snapshot();
        let r = self.call(
            "commit_cut_fragment",
            json!({"ticket":t.ticket,"digest":digest}),
        );
        assert!(!r.ok, "{r:?}");
        assert_eq!(self.snapshot(), before);
        self.check();
    }
    fn cut_recover(&mut self) {
        let c = self.capture(true);
        let (ids, geometry) = self.base();
        self.remove_source(c.cut.as_ref().unwrap());
        self.source = self.paste(
            &c.fragment,
            PastePlacement::Ordinary,
            [0., 0.],
            ids,
            geometry,
        );
    }
    fn cleanup(&mut self) {
        let before = self.calls;
        let groups: Vec<_> = self
            .l
            .groups
            .keys()
            .copied()
            .filter(|id| *id != self.source)
            .collect();
        if !groups.is_empty() {
            self.select(groups.iter().map(|id| T::Group { id: *id }).collect());
            self.ok(
                "delete_targets",
                json!({"targets":self.selected,"expected_selection_epoch":self.epoch()}),
            );
            for group in groups {
                for id in self.l.groups.remove(&group).unwrap() {
                    self.l.shapes.remove(&id);
                    self.l.order.retain(|v| *v != id);
                }
            }
            self.selected = vec![];
        }
        self.select(vec![T::Group { id: self.source }]);
        self.cleanup_calls += self.calls - before;
        assert_eq!(self.l.groups.len(), 1);
        assert_eq!(self.l.shapes.len(), 3);
        self.check();
    }
}
#[test]
fn clipboard_oracle_rejects_reversed_leaves_wrong_group_and_missing_shape() {
    let path = base().join("oracle");
    let f = Run::new(&path, fonts());
    let mut wrong = f.l.clone();
    wrong.order.swap(0, 1);
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| verify(
            &f.h.document(),
            &wrong
        )))
        .is_err()
    );
    let mut wrong = f.l.clone();
    wrong.groups.get_mut(&f.source).unwrap().swap(0, 1);
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| verify(
            &f.h.document(),
            &wrong
        )))
        .is_err()
    );
    let mut wrong = f.l.clone();
    wrong.shapes.remove(&wrong.order[0]);
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| verify(
            &f.h.document(),
            &wrong
        )))
        .is_err()
    );
    f.owner
        .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
        .unwrap();
}
fn base() -> PathBuf {
    std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target"))
        .join("clipboard-sequences")
        .join(format!("batch-{:032x}", rand::random::<u128>()))
}
#[test]
fn seeded_same_session_clipboard_workflows() {
    let count = std::env::var("LASERCRAFT_CLIPBOARD_SEEDS")
        .map(|v| v.parse::<u64>().unwrap())
        .unwrap_or(1);
    assert!((1..=100).contains(&count));
    let root = base();
    fs::create_dir_all(&root).unwrap();
    let fonts = fonts();
    let mut totals = [0usize; 10];
    for seed in 0..count {
        let mut f = Run::new(&root.join(format!("seed-{seed:03}")), fonts.clone());
        let mut rng = StdRng::seed_from_u64(seed);
        f.record(json!({"event":"source","seed":seed,"source_sha256":format!("{:x}",Sha256::digest(include_bytes!("clipboard_sequences.rs"))),"session_sha256":format!("{:x}",Sha256::digest(include_bytes!("../../src/session.rs"))),"clipboard_sha256":format!("{:x}",Sha256::digest(include_bytes!("../../src/clipboard.rs"))),"scope":"sameSession; flatgroup2rectangles+sentinel; no systemclipboard"}));
        for step in 0..100 {
            f.cleanup();
            let kind = if step < 10 {
                step
            } else {
                rng.random_range(0..10)
            };
            totals[kind] += 1;
            f.record(json!({"event":"before","step":step,"kind":kind,"calls":f.calls,"cleanup_calls":f.cleanup_calls}));
            match kind {
                0 => {
                    let c = f.capture(false);
                    let (ids, g) = f.base();
                    f.paste(&c.fragment, PastePlacement::Ordinary, [4., 4.], ids, g);
                    f.paste(&c.fragment, PastePlacement::Ordinary, [8., 8.], ids, g);
                }
                1 => {
                    let c = f.capture(false);
                    let (ids, g) = f.base();
                    let x = rng.random_range(60..100) as f64;
                    let y = rng.random_range(60..100) as f64;
                    f.paste(
                        &c.fragment,
                        PastePlacement::Pointer {
                            position: Point { x, y },
                        },
                        [x - 20., y - 20.],
                        ids,
                        g,
                    );
                }
                2 => {
                    let c = f.capture(true);
                    let t = c.cut.unwrap();
                    f.rejected_commit(&t, "wrong-digest");
                    f.rejected_commit(&t, &t.digest);
                    f.cut_recover();
                }
                3 => {
                    let c = f.capture(true);
                    let t = c.cut.unwrap();
                    let before = f.snapshot();
                    f.ok("cancel_cut_fragment", json!({"ticket":t.ticket}));
                    assert_eq!(f.snapshot(), before);
                    f.rejected_commit(&t, &t.digest);
                    let c = f.capture(false);
                    let (ids, g) = f.base();
                    f.paste(&c.fragment, PastePlacement::Ordinary, [4., 4.], ids, g);
                }
                4 => {
                    let c = f.capture(false);
                    let old = f.h.submit_clipboard_context().wait().unwrap().unwrap();
                    f.select(vec![]);
                    f.select(vec![T::Group { id: f.source }]);
                    let before = f.snapshot();
                    let r =
                        f.h.submit_clipboard(lasercraft::session::IntoCommandRequest::into_command_request(f.req("paste_fragment", json!({"path":"","placement":PastePlacement::Ordinary,"expected_guard":old.guard}))).unwrap(), Some(c.fragment.clone())).wait()
                        .unwrap();
                    f.calls += 1;
                    f.record(json!({"event":"stale_guard","reply":r}));
                    assert!(!r.ok);
                    assert_eq!(f.snapshot(), before);
                    let (ids, g) = f.base();
                    f.paste(&c.fragment, PastePlacement::Ordinary, [4., 4.], ids, g);
                }
                5 => {
                    let m = f.h.metadata();
                    let stale = (m.document_id, m.revision.saturating_sub(1));
                    let before = f.snapshot();
                    let r =
                        f.h.submit_capture_clipboard(false, stale, f.selected.clone(), f.epoch())
                            .wait()
                            .unwrap();
                    f.calls += 1;
                    assert_eq!(r.err().unwrap().code, "stale_revision");
                    assert_eq!(f.snapshot(), before);
                    let c = f.capture(false);
                    let (ids, g) = f.base();
                    f.paste(&c.fragment, PastePlacement::Ordinary, [4., 4.], ids, g);
                }
                6 => {
                    let c = f.capture(false);
                    let bytes = c.fragment.encode().unwrap();
                    let before = f.snapshot();
                    for invalid in [
                        b"malformed clipboard".to_vec(),
                        bytes[..bytes.len() / 2].to_vec(),
                    ] {
                        assert!(ClipboardFragment::decode(&invalid, &fonts).is_err());
                        assert_eq!(f.snapshot(), before);
                    }
                    let decoded = ClipboardFragment::decode(&bytes, &fonts).unwrap();
                    let (ids, g) = f.base();
                    f.paste(&decoded, PastePlacement::Ordinary, [4., 4.], ids, g);
                }
                7 => {
                    let c = f.capture(true);
                    let t = c.cut.unwrap();
                    let before = f.l.clone();
                    let source = f.source;
                    f.ok("translate_targets",json!({"targets":f.selected,"delta_x":1.,"delta_y":0.,"expected_selection_epoch":f.epoch()}));
                    f.ok("undo", json!({}));
                    f.l = before;
                    f.source = source;
                    f.selected = vec![T::Group { id: source }];
                    f.check();
                    f.rejected_commit(&t, &t.digest);
                    f.cut_recover();
                }
                8 => {
                    let c = f.capture(false);
                    let before = f.l.clone();
                    let before_selected = f.selected.clone();
                    let (ids, g) = f.base();
                    f.paste(&c.fragment, PastePlacement::Ordinary, [4., 4.], ids, g);
                    let after = f.l.clone();
                    let after_selected = f.selected.clone();
                    f.ok("undo", json!({}));
                    f.l = before;
                    f.selected = before_selected;
                    f.check();
                    f.ok("redo", json!({}));
                    f.l = after;
                    f.selected = after_selected;
                    f.check();
                }
                9 => {
                    let old = f.capture(true);
                    let new = f.capture(true);
                    let ot = old.cut.unwrap();
                    f.rejected_commit(&ot, &ot.digest);
                    let (ids, g) = f.base();
                    let t = new.cut.unwrap();
                    f.remove_source(&t);
                    f.rejected_commit(&t, &t.digest);
                    f.source = f.paste(&new.fragment, PastePlacement::Ordinary, [0., 0.], ids, g);
                }
                _ => unreachable!(),
            };
            f.check();
            f.record(json!({"event":"after","step":step,"kind":kind,"calls":f.calls,"cleanup_calls":f.cleanup_calls,"shapes":f.l.shapes.len(),"groups":f.l.groups.len(),"fds":fs::read_dir("/proc/self/fd").unwrap().count(),"threads":fs::read_dir("/proc/self/task").unwrap().count()}));
        }
        f.cleanup();
        f.owner
            .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
            .unwrap();
        f.record(json!({"event":"complete","workflows":100,"calls":f.calls,"cleanup_calls":f.cleanup_calls,"remaining_shapes":3,"remaining_groups":1}));
        eprintln!("Clipboard seed{seed}: {}", root.display());
    }
    fs::write(
        root.join("summary.json"),
        serde_json::to_vec_pretty(&json!({"seeds":count,"workflows":count*100,"classes":totals}))
            .unwrap(),
    )
    .unwrap();
}
