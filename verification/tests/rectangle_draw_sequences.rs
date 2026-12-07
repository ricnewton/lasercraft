//! Shared Rectangle gesture authority. No Session drag-update API or native UI proof.
use lasercraft::{
    composition::SelectionTarget,
    model::{Document, Point, Shape},
    session::{
        LiveReply, LiveRequest, NetworkServices, SessionDependencies, SessionHandle,
        SessionMetadata, ShapeDrawKind, ShapeDrawToken,
    },
    text::FontRegistry,
};
use rand::{Rng, SeedableRng, rngs::StdRng};
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::Write,
    path::PathBuf,
};
fn session() -> lasercraft::session::SessionOwner {
    lasercraft::session::SessionOwner::new_with_dependencies(SessionDependencies {
        device: lasercraft::device::DeviceOwner::new(None),
        fonts: FontRegistry::bundled(),
        network_services: NetworkServices::Disabled,
    })
    .unwrap()
}
#[derive(Clone, Debug, Serialize)]
struct Rect {
    id: u64,
    bounds: [f64; 4],
}
#[derive(Clone, Debug, Serialize)]
struct State {
    rects: Vec<Rect>,
    selected: Option<u64>,
}
#[derive(Clone, Debug, Serialize)]
struct Origin {
    document_id: String,
    revision: u64,
    selection_epoch: u64,
}
#[derive(Clone)]
struct Token {
    label: u64,
    value: ShapeDrawToken,
    origin: Origin,
}
struct Pending {
    token: Token,
    before: (
        Document,
        lasercraft::controller::VectorState,
        SessionMetadata,
    ),
}
#[derive(Clone, Copy, Debug, Serialize)]
enum Kind {
    Begin,
    Cancel,
    Finish,
    InvalidSize,
    InvalidBed,
    OldCancel,
    OldFinish,
    WrongCancelEllipse,
    WrongFinishEllipse,
    WrongFinishLine,
    BlockedMutation,
    BusyBegin,
    StaleDocument,
    StaleRevision,
    StaleSelection,
    Undo,
    Redo,
}
fn unchanged_geometry(
    before: &(
        Document,
        lasercraft::controller::VectorState,
        SessionMetadata,
    ),
    after: &(
        Document,
        lasercraft::controller::VectorState,
        SessionMetadata,
    ),
) {
    assert_eq!(after.0, before.0);
    assert_eq!(after.1, before.1);
    assert_eq!(after.2.document_id, before.2.document_id);
    assert_eq!(after.2.revision, before.2.revision);
    assert_eq!(after.2.can_undo, before.2.can_undo);
    assert_eq!(after.2.can_redo, before.2.can_redo);
}
fn check_document(actual: &Document, expected: &State) {
    assert_eq!(
        actual.shapes.iter().map(Shape::id).collect::<Vec<_>>(),
        expected.rects.iter().map(|r| r.id).collect::<Vec<_>>(),
        "ordered live identity ledger"
    );
    assert_eq!(
        actual
            .shapes
            .iter()
            .map(Shape::id)
            .collect::<BTreeSet<_>>()
            .len(),
        actual.shapes.len(),
        "duplicate live identity"
    );
    assert!(actual.shapes.len() <= 12);
    assert!(actual.groups.is_empty());
    for (shape, want) in actual.shapes.iter().zip(&expected.rects) {
        let Shape::Rectangle {
            id,
            reflection,
            x,
            y,
            width,
            height,
            ..
        } = shape
        else {
            panic!("not a Rectangle")
        };
        assert_eq!(*id, want.id);
        assert_eq!(
            [*x, *y, *width, *height],
            want.bounds,
            "literal drawing input, no production bounds helper"
        );
        assert!(!reflection.x && !reflection.y);
    }
}
fn check_selection(actual: &lasercraft::controller::VectorState, expected: &State) {
    let targets = expected
        .selected
        .map(|id| SelectionTarget::Shape { id })
        .into_iter()
        .collect::<Vec<_>>();
    assert_eq!(
        actual.selection_targets, targets,
        "exact ordered selection authority"
    );
    assert_eq!(
        actual.selection,
        expected.selected.map(|id| SelectionTarget::Shape { id })
    );
    assert_eq!(actual.selected_id, expected.selected);
    assert!(actual.active_vector.is_none());
}
struct Fixture {
    owner: lasercraft::session::SessionOwner,
    h: SessionHandle,
    path: PathBuf,
    trace: File,
    history: Vec<State>,
    cursor: usize,
    revision: u64,
    document_id: String,
    old_document: String,
    old_revision: u64,
    old_selection: u64,
    pending: Option<Pending>,
    last: Option<Token>,
    next_label: u64,
    begin_with_redo: usize,
    cancel_with_redo: usize,
    same_origin_replacements: usize,
}
impl Fixture {
    fn origin(&self) -> Origin {
        let s = self.h.editor_snapshot();
        Origin {
            document_id: s.2.document_id,
            revision: s.2.revision,
            selection_epoch: s.1.selection_epoch,
        }
    }
    fn request(&self, action: &str, arguments: Value) -> LiveReply {
        let m = self.h.metadata();
        self.h.request(LiveRequest {
            action: action.into(),
            arguments,
            expected_document_id: Some(m.document_id),
            expected_revision: Some(m.revision),
            discard_document_id: None,
        })
    }
    fn new(path: PathBuf) -> Self {
        fs::create_dir_all(&path).unwrap();
        let h_owner = session();
        let h = h_owner.client();
        let initial = h.metadata();
        let request = |action: &str, arguments: Value| {
            let m = h.metadata();
            h.request(LiveRequest {
                action: action.into(),
                arguments,
                expected_document_id: Some(m.document_id),
                expected_revision: Some(m.revision),
                discard_document_id: None,
            })
        };
        assert!(request("new_document", json!({})).ok);
        let old_revision = h.metadata().revision;
        let r = request(
            "add_rectangle",
            json!({"x":240,"y":230,"width":10,"height":10}),
        );
        assert!(r.ok);
        let id = r.result.unwrap()["id"].as_u64().unwrap();
        let target = json!({"kind":"shape","id":id});
        assert!(
            request(
                "select_targets",
                json!({"targets":[target],"change":"replace"})
            )
            .ok
        );
        let old_selection = h.editor_snapshot().1.selection_epoch;
        assert!(request("select_targets", json!({"targets":[],"change":"replace"})).ok);
        assert!(
            request(
                "select_targets",
                json!({"targets":[target],"change":"replace"})
            )
            .ok
        );
        assert_eq!(request("undo", json!({})).result.unwrap()["changed"], true);
        let m = h.metadata();
        assert_eq!(m.revision, initial.revision + 3);
        assert!(!m.dirty && !m.can_undo && m.can_redo);
        let trace = File::create(path.join("commands.jsonl")).unwrap();
        let f = Self {
            owner: h_owner,
            h,
            path,
            trace,
            history: vec![
                State {
                    rects: vec![],
                    selected: None,
                },
                State {
                    rects: vec![Rect {
                        id,
                        bounds: [240., 230., 10., 10.],
                    }],
                    selected: None,
                },
            ],
            cursor: 0,
            revision: m.revision,
            document_id: m.document_id,
            old_document: initial.document_id,
            old_revision,
            old_selection,
            pending: None,
            last: None,
            next_label: 0,
            begin_with_redo: 0,
            cancel_with_redo: 0,
            same_origin_replacements: 0,
        };
        f.check();
        f
    }
    fn record(&mut self, value: Value) {
        writeln!(self.trace, "{value}").unwrap();
        self.trace.flush().unwrap();
    }
    fn check(&self) {
        let (d, v, m) = self.h.editor_snapshot();
        let expected = &self.history[self.cursor];
        check_document(&d, expected);
        assert_eq!(m.document_id, self.document_id);
        assert_eq!(m.revision, self.revision);
        assert_eq!(m.can_undo, self.cursor > 0);
        assert_eq!(m.can_redo, self.cursor + 1 < self.history.len());
        assert_eq!(
            m.dirty,
            self.pending.is_some() || !expected.rects.is_empty(),
            "pending dirty indication separate from committed document/history"
        );
        check_selection(&v, expected);
        assert!(v.selection_epoch > self.old_selection);
    }
    fn execute(&mut self, index: usize, kind: Kind, rng: &mut StdRng) -> bool {
        let before = self.h.editor_snapshot();
        let prior_pending = self.pending.as_ref().map(|p| p.token.label);
        let mut wants_recovery = false;
        self.record(json!({"event":"before","index":index,"kind":kind,"pending":prior_pending,"last":self.last.as_ref().map(|t|json!({"label":t.label,"origin":t.origin,"opaque_debug":format!("{:?}",t.value)})),"before":before,"expected":self.history[self.cursor],"cursor":self.cursor,"history_len":self.history.len()}));
        let result = match kind {
            Kind::Begin => {
                assert!(self.pending.is_none());
                let origin = self.origin();
                let value = self
                    .h
                    .begin_shape_draw(
                        ShapeDrawKind::Rectangle,
                        &origin.document_id,
                        origin.revision,
                        origin.selection_epoch,
                    )
                    .unwrap();
                if let Some(old) = &self.last {
                    assert_ne!(value, old.value);
                    if old.origin.document_id == origin.document_id
                        && old.origin.revision == origin.revision
                        && old.origin.selection_epoch == origin.selection_epoch
                    {
                        self.same_origin_replacements += 1;
                    }
                }
                self.next_label += 1;
                let token = Token {
                    label: self.next_label,
                    value,
                    origin,
                };
                let details = json!({"label":token.label,"origin":token.origin,"opaque_debug":format!("{:?}",token.value)});
                self.pending = Some(Pending {
                    token,
                    before: before.clone(),
                });
                unchanged_geometry(&before, &self.h.editor_snapshot());
                if before.2.can_redo {
                    self.begin_with_redo += 1;
                }
                json!({"ok":true,"token":details})
            }
            Kind::Cancel => {
                let p = self.pending.take().unwrap();
                assert!(self.h.cancel_shape_draw(p.token.value.clone()));
                assert_eq!(
                    self.h.editor_snapshot(),
                    p.before,
                    "cancel restores exact pre-admission public editor state"
                );
                if before.2.can_redo {
                    self.cancel_with_redo += 1;
                }
                self.last = Some(p.token);
                json!({"cancelled":true})
            }
            Kind::Finish | Kind::InvalidSize | Kind::InvalidBed => {
                let p = self.pending.take().unwrap();
                let bounds = match kind {
                    Kind::InvalidSize => [20., 30., -2., 8.],
                    Kind::InvalidBed => [301., 10., 2., 2.],
                    _ => [
                        20. + 2. * f64::from(rng.random_range(0..80)),
                        20. + 2. * f64::from(rng.random_range(0..80)),
                        2. * f64::from(rng.random_range(1..11)),
                        2. * f64::from(rng.random_range(1..11)),
                    ],
                };
                let [x, y, width, height] = bounds;
                let finish = self
                    .h
                    .finish_shape_draw(p.token.value.clone(), x, y, width, height);
                let value = if matches!(kind, Kind::Finish) {
                    assert!(self.history[self.cursor].rects.len() < 12);
                    let id = finish.unwrap();
                    let mut next = self.history[self.cursor].clone();
                    assert!(next.rects.iter().all(|r| r.id != id));
                    next.rects.push(Rect { id, bounds });
                    next.selected = Some(id);
                    self.history.truncate(self.cursor + 1);
                    self.history.push(next);
                    self.cursor += 1;
                    self.revision += 1;
                    json!({"id":id})
                } else {
                    assert_eq!(finish.unwrap_err().code, "validation_error");
                    unchanged_geometry(&before, &self.h.editor_snapshot());
                    wants_recovery = true;
                    json!({"code":"validation_error","registration_consumed":true})
                };
                self.last = Some(p.token);
                json!({"bounds":bounds,"finish":value})
            }
            Kind::OldCancel | Kind::OldFinish => {
                let old = self.last.as_ref().unwrap();
                let value = if matches!(kind, Kind::OldCancel) {
                    assert!(!self.h.cancel_shape_draw(old.value.clone()));
                    json!({"cancelled":false})
                } else {
                    assert_eq!(
                        self.h
                            .finish_shape_draw(old.value.clone(), 20., 30., 12., 8.)
                            .unwrap_err()
                            .code,
                        "stale_draw"
                    );
                    json!({"code":"stale_draw"})
                };
                assert_eq!(self.h.editor_snapshot(), before);
                wants_recovery = true;
                json!({"old_label":old.label,"result":value})
            }
            Kind::WrongCancelEllipse | Kind::WrongFinishEllipse | Kind::WrongFinishLine => {
                let token = self.pending.as_ref().unwrap().token.value.clone();
                match kind {
                    Kind::WrongCancelEllipse => assert!(!self.h.cancel_ellipse_draw(token)),
                    Kind::WrongFinishEllipse => assert_eq!(
                        self.h
                            .finish_ellipse_draw(token, 20., 30., 12., 8.)
                            .unwrap_err()
                            .code,
                        "stale_draw"
                    ),
                    _ => assert_eq!(
                        self.h
                            .finish_line_draw(
                                token,
                                Point { x: 50., y: 60. },
                                Point { x: -20., y: 0. }
                            )
                            .unwrap_err()
                            .code,
                        "stale_draw"
                    ),
                };
                assert_eq!(self.h.editor_snapshot(), before);
                wants_recovery = true;
                json!({"wrong_kind_refused":true,"current_label":prior_pending})
            }
            Kind::BusyBegin => {
                let o = self.origin();
                assert_eq!(
                    self.h
                        .begin_shape_draw(
                            ShapeDrawKind::Rectangle,
                            &o.document_id,
                            o.revision,
                            o.selection_epoch
                        )
                        .unwrap_err(),
                    "Another edit is unfinished"
                );
                assert_eq!(self.h.editor_snapshot(), before);
                wants_recovery = true;
                json!({"error":"Another edit is unfinished"})
            }
            Kind::BlockedMutation => {
                let action = if rng.random_bool(0.5) {
                    "undo"
                } else {
                    "add_rectangle"
                };
                let args = if action == "undo" {
                    json!({})
                } else {
                    json!({"x":50,"y":60,"width":4,"height":8})
                };
                let reply = self.request(action, args);
                assert_eq!(reply.code.as_deref(), Some("unfinished_rectangle"));
                assert!(!reply.ok);
                assert_eq!(self.h.editor_snapshot(), before);
                wants_recovery = true;
                json!({"action":action,"reply":reply})
            }
            Kind::StaleDocument | Kind::StaleRevision | Kind::StaleSelection => {
                assert!(self.pending.is_none());
                let current = self.origin();
                let supplied = Origin {
                    document_id: if matches!(kind, Kind::StaleDocument) {
                        self.old_document.clone()
                    } else {
                        current.document_id
                    },
                    revision: if matches!(kind, Kind::StaleRevision) {
                        assert!(self.old_revision < current.revision);
                        self.old_revision
                    } else {
                        current.revision
                    },
                    selection_epoch: if matches!(kind, Kind::StaleSelection) {
                        self.old_selection
                    } else {
                        current.selection_epoch
                    },
                };
                assert_eq!(
                    self.h
                        .begin_shape_draw(
                            ShapeDrawKind::Rectangle,
                            &supplied.document_id,
                            supplied.revision,
                            supplied.selection_epoch
                        )
                        .unwrap_err(),
                    "Shape draw origin changed"
                );
                assert_eq!(self.h.editor_snapshot(), before);
                wants_recovery = true;
                json!({"supplied":supplied,"error":"Shape draw origin changed"})
            }
            Kind::Undo | Kind::Redo => {
                assert!(self.pending.is_none());
                let action = if matches!(kind, Kind::Undo) {
                    "undo"
                } else {
                    "redo"
                };
                let expected = if action == "undo" {
                    self.cursor > 0
                } else {
                    self.cursor + 1 < self.history.len()
                };
                let reply = self.request(action, json!({}));
                assert!(reply.ok);
                assert_eq!(reply.result.as_ref().unwrap()["changed"], expected);
                if expected {
                    if action == "undo" {
                        self.cursor -= 1;
                    } else {
                        self.cursor += 1;
                    }
                    self.revision += 1;
                } else {
                    assert_eq!(self.h.editor_snapshot(), before);
                }
                json!({"reply":reply})
            }
        };
        self.check();
        self.record(json!({"event":"after","index":index,"kind":kind,"result":result,"pending":self.pending.as_ref().map(|p|p.token.label),"expected":self.history[self.cursor],"cursor":self.cursor,"history_len":self.history.len(),"actual":self.h.editor_snapshot()}));
        wants_recovery
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        if let Some(p) = self.pending.take() {
            let _ = self.h.cancel_shape_draw(p.token.value);
        }
        let _ = self.owner.shutdown(lasercraft::session::SHUTDOWN_LIMIT);
    }
}
const PREFIX: [Kind; 40] = [
    Kind::Begin,
    Kind::BlockedMutation,
    Kind::Cancel,
    Kind::Begin,
    Kind::OldFinish,
    Kind::Cancel,
    Kind::Begin,
    Kind::OldCancel,
    Kind::Finish,
    Kind::OldFinish,
    Kind::Begin,
    Kind::WrongFinishLine,
    Kind::Finish,
    Kind::Begin,
    Kind::WrongFinishEllipse,
    Kind::Cancel,
    Kind::Begin,
    Kind::InvalidSize,
    Kind::Begin,
    Kind::Cancel,
    Kind::OldCancel,
    Kind::Begin,
    Kind::BusyBegin,
    Kind::Finish,
    Kind::Undo,
    Kind::Redo,
    Kind::StaleDocument,
    Kind::Begin,
    Kind::Cancel,
    Kind::StaleRevision,
    Kind::Begin,
    Kind::Cancel,
    Kind::StaleSelection,
    Kind::Begin,
    Kind::WrongCancelEllipse,
    Kind::Cancel,
    Kind::Begin,
    Kind::InvalidBed,
    Kind::Begin,
    Kind::Finish,
];
#[cfg(target_os = "linux")]
fn resources() -> Value {
    json!({"fds":fs::read_dir("/proc/self/fd").unwrap().count(),"tasks":fs::read_dir("/proc/self/task").unwrap().count(),"memory":fs::read_to_string("/proc/self/status").unwrap().lines().filter(|s|s.starts_with("VmRSS:")||s.starts_with("VmHWM:")).collect::<Vec<_>>(),"limit":"shared-process endpoint observations, not plateau proof"})
}
#[cfg(not(target_os = "linux"))]
fn resources() -> Value {
    json!({"unavailable": "process counters need Linux /proc"})
}
fn base() -> PathBuf {
    std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/reliability"))
        .join("rectangle-draw-sequences")
}
#[test]
fn draw_oracle_rejects_wrong_geometry_duplicate_identity_and_extra_commit() {
    let h_owner = session();
    let h = h_owner.client();
    let id = h.add_rectangle(20., 30., 12., 8.).unwrap();
    let expected = State {
        rects: vec![Rect {
            id,
            bounds: [20., 30., 12., 8.],
        }],
        selected: None,
    };
    let actual = h.document();
    check_document(&actual, &expected);
    for kind in 0..3 {
        let mut wrong = actual.clone();
        match kind {
            0 => {
                let Shape::Rectangle { width, .. } = &mut wrong.shapes[0] else {
                    unreachable!()
                };
                *width += 2.;
            }
            1 => wrong.shapes.push(wrong.shapes[0].clone()),
            _ => wrong.shapes.push(Shape::Rectangle {
                id: id + 1,
                reflection: Default::default(),
                corners: Default::default(),
                transform: Default::default(),
                x: 20.,
                y: 30.,
                width: 12.,
                height: 8.,
            }),
        };
        assert!(
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| check_document(
                &wrong, &expected
            )))
            .is_err(),
            "oracle accepted wrong geometry/duplicate identity/second commit"
        );
    }
    h_owner
        .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
        .unwrap();
}
#[test]
fn draw_selection_oracle_rejects_omitted_duplicate_stale_and_hidden_targets() {
    let h_owner = session();
    let h = h_owner.client();
    let id = h.add_rectangle(20., 30., 12., 8.).unwrap();
    let m = h.metadata();
    let reply = h.request(LiveRequest {
        action: "select_targets".into(),
        arguments: json!({"targets":[{"kind":"shape","id":id}],"change":"replace"}),
        expected_document_id: Some(m.document_id),
        expected_revision: Some(m.revision),
        discard_document_id: None,
    });
    assert!(reply.ok);
    let actual = h.editor_snapshot().1;
    let expected = State {
        rects: vec![Rect {
            id,
            bounds: [20., 30., 12., 8.],
        }],
        selected: Some(id),
    };
    check_selection(&actual, &expected);
    for kind in 0..3 {
        let mut wrong = actual.clone();
        match kind {
            0 => wrong.selection_targets.clear(),
            1 => wrong.selection_targets.push(SelectionTarget::Shape { id }),
            _ => wrong.selection_targets = vec![SelectionTarget::Shape { id: id + 1 }],
        }
        assert!(
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| check_selection(
                &wrong, &expected
            )))
            .is_err(),
            "selection oracle admitted omitted/duplicate/stale/hidden authority"
        );
    }
    h_owner
        .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
        .unwrap();
}
#[test]
fn pending_cancel_invalid_and_stale_tokens_preserve_actual_redo_payload() {
    let mut f = Fixture::new(base().join(format!("redo-content-{:032x}", rand::random::<u128>())));
    let mut rng = StdRng::seed_from_u64(0x5245444f);
    let mut command = 0;
    f.execute(command, Kind::Redo, &mut rng);
    command += 1;
    // The independent literal ledger has checked the initial setup payload.
    let original_document = f.h.document();
    f.execute(command, Kind::Undo, &mut rng);
    command += 1;
    let cases = [
        vec![Kind::Begin, Kind::BlockedMutation, Kind::Cancel],
        vec![Kind::Begin, Kind::InvalidSize],
        vec![Kind::Begin, Kind::InvalidBed],
        vec![Kind::Begin, Kind::WrongFinishLine, Kind::Cancel],
        vec![Kind::Begin, Kind::WrongFinishEllipse, Kind::Cancel],
        vec![Kind::Begin, Kind::WrongCancelEllipse, Kind::Cancel],
        vec![Kind::Begin, Kind::BusyBegin, Kind::Cancel],
        vec![
            Kind::Begin,
            Kind::Cancel,
            Kind::Begin,
            Kind::OldCancel,
            Kind::Cancel,
        ],
        vec![
            Kind::Begin,
            Kind::Cancel,
            Kind::Begin,
            Kind::OldFinish,
            Kind::Cancel,
        ],
    ];
    for (case, operations) in cases.into_iter().enumerate() {
        for kind in operations {
            f.execute(command, kind, &mut rng);
            command += 1;
        }
        assert!(f.pending.is_none());
        assert!(f.h.metadata().can_redo);
        f.execute(command, Kind::Redo, &mut rng);
        command += 1;
        assert_eq!(
            f.h.document(),
            original_document,
            "redo payload changed in literal case{case}"
        );
        f.execute(command, Kind::Undo, &mut rng);
        command += 1;
    }
    f.record(json!({"literal_redo_cases":9,"commands":command,"full_original_redo_document":original_document,"source_sha256":format!("{:x}",Sha256::digest(include_bytes!("rectangle_draw_sequences.rs")))}));
    f.owner
        .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
        .unwrap();
}
#[test]
fn seeded_shared_rectangle_draw_commands() {
    let count: u64 = std::env::var("LASERCRAFT_DRAW_SEQUENCE_SEEDS")
        .map(|s| s.parse().unwrap())
        .unwrap_or(1);
    let start: u64 = std::env::var("LASERCRAFT_DRAW_SEQUENCE_START_SEED")
        .map(|s| s.parse().unwrap())
        .unwrap_or(0);
    assert!((1..=100).contains(&count) && start < 100 && count <= 100 - start);
    let root = base().join(format!("batch-{:032x}", rand::random::<u128>()));
    fs::create_dir_all(&root).unwrap();
    eprintln!("Rectangle draw sequences: {}", root.display());
    fs::write(root.join("manifest.json"),serde_json::to_vec_pretty(&json!({"seeds":count,"start":start,"commands_per_seed":100,"setup_commands":6,"source_sha256":format!("{:x}",Sha256::digest(include_bytes!("rectangle_draw_sequences.rs"))),"session_sha256":format!("{:x}",Sha256::digest(include_bytes!("../../src/session.rs"))),"controller_sha256":format!("{:x}",Sha256::digest(include_bytes!("../../src/controller.rs"))),"lock_sha256":format!("{:x}",Sha256::digest(include_bytes!("../../Cargo.lock"))),"scope":"Rectangle admission/cancel/finish and kind guards; no shared drag-update API/no GPUI/ellipse-or-line creation. Private token clones only, never forged fields."})).unwrap()).unwrap();
    let mut totals = BTreeMap::<String, usize>::new();
    for index in start..start + count {
        let seed = 0x4452_4157_0000_0000 + index;
        let mut rng = StdRng::seed_from_u64(seed);
        let before = resources();
        let mut f = Fixture::new(root.join(format!("seed-{index:03}")));
        let mut recovery = false;
        let mut counts = BTreeMap::<String, usize>::new();
        for step in 0..100 {
            let proposed = PREFIX.get(step).copied().unwrap_or_else(|| {
                if f.pending.is_some() {
                    let choices = [
                        Kind::Cancel,
                        Kind::Finish,
                        Kind::InvalidSize,
                        Kind::InvalidBed,
                        Kind::OldCancel,
                        Kind::OldFinish,
                        Kind::WrongCancelEllipse,
                        Kind::WrongFinishEllipse,
                        Kind::WrongFinishLine,
                        Kind::BlockedMutation,
                        Kind::BusyBegin,
                    ];
                    choices[rng.random_range(0..choices.len())]
                } else {
                    let choices = [
                        Kind::Begin,
                        Kind::OldCancel,
                        Kind::OldFinish,
                        Kind::StaleDocument,
                        Kind::StaleRevision,
                        Kind::StaleSelection,
                        Kind::Undo,
                        Kind::Redo,
                    ];
                    choices[rng.random_range(0..choices.len())]
                }
            });
            let mut kind = proposed;
            if step >= PREFIX.len() && recovery {
                kind = if f.pending.is_some() {
                    if f.history[f.cursor].rects.len() < 12 && rng.random_bool(0.5) {
                        Kind::Finish
                    } else {
                        Kind::Cancel
                    }
                } else {
                    Kind::Begin
                };
            }
            if matches!(kind, Kind::Finish) && f.history[f.cursor].rects.len() >= 12 {
                kind = Kind::Cancel;
            }
            if step == 98 && f.pending.is_none() {
                kind = Kind::Begin;
            }
            if step == 98 && matches!(kind, Kind::InvalidSize | Kind::InvalidBed) {
                kind = Kind::Cancel;
            }
            if step == 99 {
                kind = if f.pending.is_some() {
                    Kind::Cancel
                } else {
                    Kind::Redo
                };
            }
            f.record(json!({"event":"grammar","step":step,"proposed":proposed,"emitted":kind,"recovery_required":recovery,"live_limit":12,"tail":"last2commands ensure valid authority recovery and no pending token; status/diagnostics not counted"}));
            recovery = f.execute(step, kind, &mut rng);
            *counts.entry(format!("{kind:?}")).or_default() += 1;
        }
        assert!(f.pending.is_none());
        assert!(
            f.begin_with_redo >= 2 && f.cancel_with_redo >= 2 && f.same_origin_replacements >= 2
        );
        f.owner
            .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
            .unwrap();
        let receipt = json!({"seed":seed,"index":index,"commands":100,"setup_commands":6,"class_counts":counts,"begin_with_redo":f.begin_with_redo,"cancel_with_redo":f.cancel_with_redo,"same_origin_replacements":f.same_origin_replacements,"final_history_cursor":f.cursor,"final_history_len":f.history.len(),"final_revision":f.revision,"current_origin":f.origin(),"old_document":f.old_document,"old_revision":f.old_revision,"old_selection":f.old_selection,"resources_before":before,"final_actual":f.h.editor_snapshot(),"final_expected":f.history[f.cursor]});
        for (k, v) in counts {
            *totals.entry(k).or_default() += v;
        }
        let path = f.path.clone();
        drop(f);
        fs::write(
            path.join("receipt.json"),
            serde_json::to_vec_pretty(
                &json!({"receipt":receipt,"resources_after_join_and_drop":resources()}),
            )
            .unwrap(),
        )
        .unwrap();
        println!("draw-seed {index:03} commands100");
    }
    fs::write(
        root.join("completed.json"),
        serde_json::to_vec_pretty(
            &json!({"seeds":count,"commands":count*100,"class_totals":totals}),
        )
        .unwrap(),
    )
    .unwrap();
}
