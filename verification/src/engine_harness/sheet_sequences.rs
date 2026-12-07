//! Public sheet operations checked against an input-authored sheet/history ledger.
//! No production Design, Controller reducer or observed Document builds expectations.
use lasercraft::{
    model::{Document, Shape},
    session::{LiveReply, LiveRequest, NetworkServices, SessionDependencies, SessionHandle},
    text::FontRegistry,
};
use rand::{Rng, SeedableRng, rngs::StdRng};
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fs::{self, File},
    io::Write,
    path::PathBuf,
    sync::Arc,
};
const LIMIT: usize = 8;
type Score = [f64; 3];
const INITIAL: Score = [1., 20., 1.];
#[derive(Clone, Debug, PartialEq, Serialize)]
struct Rect {
    id: u64,
    bounds: [f64; 4],
    score: Score,
}
#[derive(Clone, Debug, PartialEq, Serialize)]
struct Artwork {
    rects: Vec<Rect>,
    defaults: Score,
}
impl Default for Artwork {
    fn default() -> Self {
        Self {
            rects: vec![],
            defaults: INITIAL,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Serialize)]
struct Sheet {
    id: u64,
    name: String,
    history: Vec<Artwork>,
    cursor: usize,
}
impl Sheet {
    fn now(&self) -> &Artwork {
        &self.history[self.cursor]
    }
}
#[derive(Clone, Debug, PartialEq, Serialize)]
struct Ledger {
    sheets: Vec<Sheet>,
    active: u64,
    deleted: Option<(usize, Sheet)>,
}
impl Ledger {
    fn index(&self, id: u64) -> usize {
        self.sheets.iter().position(|s| s.id == id).unwrap()
    }
    fn active(&self) -> &Sheet {
        &self.sheets[self.index(self.active)]
    }
    fn active_mut(&mut self) -> &mut Sheet {
        let i = self.index(self.active);
        &mut self.sheets[i]
    }
    fn count(&self) -> usize {
        self.sheets.iter().map(|s| s.now().rects.len()).sum()
    }
    fn clear_redo(&mut self) {
        for s in &mut self.sheets {
            s.history.truncate(s.cursor + 1);
        }
        if let Some((_, s)) = &mut self.deleted {
            s.history.truncate(s.cursor + 1);
        }
    }
    fn edit(&mut self, next: Artwork) {
        self.clear_redo();
        let s = self.active_mut();
        s.history.push(next);
        s.cursor += 1;
    }
    fn name(&self, base: String) -> String {
        if !self.sheets.iter().any(|s| s.name == base) {
            return base;
        }
        for n in 2..100 {
            let candidate = format!("{base} {n}");
            if !self.sheets.iter().any(|s| s.name == candidate) {
                return candidate;
            }
        }
        panic!("bounded names exhausted")
    }
}
fn fonts() -> Arc<FontRegistry> {
    FontRegistry::bundled()
}
fn session(fonts: &Arc<FontRegistry>) -> lasercraft::session::SessionOwner {
    lasercraft::session::SessionOwner::new_with_dependencies(SessionDependencies {
        device: lasercraft::device::DeviceOwner::new(None),
        fonts: fonts.clone(),
        network_services: NetworkServices::Disabled,
    })
    .unwrap()
}
fn request(h: &SessionHandle, action: &str, args: Value, stale: bool) -> LiveReply {
    let m = h.metadata();
    h.request(LiveRequest {
        action: action.into(),
        arguments: args,
        expected_document_id: Some(m.document_id),
        expected_revision: Some(if stale {
            m.revision.saturating_sub(1)
        } else {
            m.revision
        }),
        discard_document_id: None,
    })
}
fn initial(h: &SessionHandle) -> Ledger {
    let r = request(h, "list_sheets", json!({}), false);
    assert!(r.ok);
    let v = r.result.unwrap();
    assert_eq!(v["sheets"].as_array().unwrap().len(), 1);
    let id = v["active_sheet_id"].as_u64().unwrap();
    assert!(id > 0);
    Ledger {
        sheets: vec![Sheet {
            id,
            name: "Sheet 1".into(),
            history: vec![Artwork::default()],
            cursor: 0,
        }],
        active: id,
        deleted: None,
    }
}
fn check_document(d: &Document, a: &Artwork) {
    let mut observed = vec![];
    for shape in &d.shapes {
        match shape {
            Shape::Rectangle {
                id,
                x,
                y,
                width,
                height,
                reflection,
                ..
            } => {
                assert!(!reflection.x && !reflection.y);
                let p = d.vector_assignment(*id).unwrap();
                assert_eq!(
                    p.active_operation,
                    lasercraft::material_context::VectorOperation::Score,
                    "per-sheet active processing mode"
                );
                observed.push(Rect {
                    id: *id,
                    bounds: [*x, *y, *width, *height],
                    score: [
                        p.score.settings.power_percent,
                        p.score.settings.speed_mm_s,
                        f64::from(p.score.settings.passes),
                    ],
                });
            }
            other => panic!("unexpected shape {other:?}"),
        }
    }
    assert_eq!(
        observed, a.rects,
        "per-sheet literal geometry/Score association"
    );
    assert_eq!(d.processing_settings.len(), a.rects.len());
    assert!(d.groups.is_empty());
    assert_eq!(
        observed.iter().map(|r| r.id).collect::<BTreeSet<_>>().len(),
        observed.len()
    );
}
fn check(h: &SessionHandle, l: &Ledger) {
    let (m, actual) = h.try_sheet_overview().expect("uncontended public overview");
    check_overview(&m, &actual, l);
    let r = request(h, "list_sheets", json!({}), false);
    assert!(r.ok);
    assert_eq!(
        r.result.unwrap()["can_recover_deleted_sheet"],
        l.deleted.is_some()
    );
}
fn check_overview(
    m: &lasercraft::session::SessionMetadata,
    actual: &[(lasercraft::controller::SheetSummary, Document)],
    l: &Ledger,
) {
    assert_eq!(m.active_sheet_id, l.active);
    assert!(l.sheets.len() <= LIMIT && l.count() <= LIMIT);
    assert_eq!(actual.len(), l.sheets.len());
    assert_eq!(
        l.sheets.iter().map(|s| s.id).collect::<BTreeSet<_>>().len(),
        l.sheets.len()
    );
    for ((summary, d), s) in actual.iter().zip(&l.sheets) {
        assert_eq!(
            (
                summary.id,
                summary.name.as_str(),
                summary.active,
                summary.shape_count
            ),
            (s.id, s.name.as_str(), s.id == l.active, s.now().rects.len()),
            "sheet universe/order/name/active/count"
        );
        check_document(d, s.now());
    }
    assert_eq!(m.can_undo, l.active().cursor > 0, "active-sheet Undo scope");
    assert_eq!(
        m.can_redo,
        l.active().cursor + 1 < l.active().history.len(),
        "active-sheet Redo scope"
    );
}
#[derive(Clone, Debug, Serialize)]
enum Op {
    AddSheet,
    Duplicate(u64),
    Switch(u64),
    Rename(u64, String),
    Move(u64, usize),
    Delete(u64),
    Restore,
    Rect([f64; 4]),
    Score(u64, Score),
    Undo,
    Redo,
    Refuse {
        action: &'static str,
        args: Value,
        code: &'static str,
        stale: bool,
    },
}
impl Op {
    fn wire(&self) -> (&'static str, Value) {
        match self {
            Self::AddSheet => ("add_sheet", json!({})),
            Self::Duplicate(id) => ("duplicate_sheet", json!({"sheet_id":id})),
            Self::Switch(id) => ("switch_sheet", json!({"sheet_id":id})),
            Self::Rename(id, n) => ("rename_sheet", json!({"sheet_id":id,"name":n})),
            Self::Move(id, i) => ("move_sheet", json!({"sheet_id":id,"destination_index":i})),
            Self::Delete(id) => (
                "delete_sheet",
                json!({"sheet_id":id,"confirm_populated":true}),
            ),
            Self::Restore => ("recover_deleted_sheet", json!({})),
            Self::Rect([x, y, w, h]) => {
                ("add_rectangle", json!({"x":x,"y":y,"width":w,"height":h}))
            }
            Self::Score(id, [p, s, n]) => (
                "set_process_settings",
                json!({"id":id,"mode":"score","settings":{"power_percent":p,"speed_mm_s":s,"passes":*n as u8}}),
            ),
            Self::Undo => ("undo", json!({})),
            Self::Redo => ("redo", json!({})),
            Self::Refuse { action, args, .. } => (action, args.clone()),
        }
    }
    fn apply(&self, l: &mut Ledger, result: &Value) -> bool {
        let before = l.clone();
        match self {
            Self::AddSheet | Self::Duplicate(_) => {
                let (at, a, name) = if let Self::Duplicate(id) = self {
                    let i = l.index(*id);
                    (
                        i + 1,
                        l.sheets[i].now().clone(),
                        l.name(format!("{} copy", l.sheets[i].name)),
                    )
                } else {
                    (
                        l.sheets.len(),
                        Artwork {
                            rects: vec![],
                            defaults: l.active().now().defaults,
                        },
                        l.name(format!("Sheet {}", l.sheets.len() + 1)),
                    )
                };
                let id = result["active_sheet_id"].as_u64().unwrap();
                assert!(
                    id > 0
                        && !l.sheets.iter().any(|s| s.id == id)
                        && l.deleted.as_ref().is_none_or(|(_, s)| s.id != id)
                );
                l.sheets.insert(
                    at,
                    Sheet {
                        id,
                        name,
                        history: vec![a],
                        cursor: 0,
                    },
                );
                l.active = id;
                l.clear_redo();
            }
            Self::Switch(id) => l.active = *id,
            Self::Rename(id, n) => {
                let i = l.index(*id);
                let n = n.trim();
                if l.sheets[i].name != n {
                    l.sheets[i].name = n.into();
                    l.clear_redo();
                }
            }
            Self::Move(id, j) => {
                let i = l.index(*id);
                if i != *j {
                    let s = l.sheets.remove(i);
                    l.sheets.insert(*j, s);
                    l.clear_redo();
                }
            }
            Self::Delete(id) => {
                let i = l.index(*id);
                let s = l.sheets.remove(i);
                l.deleted = Some((i, s));
                if l.active == *id {
                    l.active = l.sheets[i.min(l.sheets.len() - 1)].id;
                }
                l.clear_redo();
            }
            Self::Restore => {
                let (i, s) = l.deleted.take().unwrap();
                l.active = s.id;
                l.sheets.insert(i.min(l.sheets.len()), s);
                l.clear_redo();
            }
            Self::Rect(bounds) => {
                let mut a = l.active().now().clone();
                let id = result["id"].as_u64().unwrap();
                assert!(id > 0 && !a.rects.iter().any(|r| r.id == id));
                a.rects.push(Rect {
                    id,
                    bounds: *bounds,
                    score: a.defaults,
                });
                l.edit(a);
            }
            Self::Score(id, score) => {
                let mut a = l.active().now().clone();
                let r = a.rects.iter_mut().find(|r| r.id == *id).unwrap();
                if r.score != *score {
                    r.score = *score;
                    a.defaults = *score;
                    l.edit(a);
                }
            }
            Self::Undo => {
                let s = l.active_mut();
                s.cursor = s.cursor.saturating_sub(1);
            }
            Self::Redo => {
                let s = l.active_mut();
                s.cursor = (s.cursor + 1).min(s.history.len() - 1);
            }
            Self::Refuse { .. } => {}
        }
        *l != before
    }
}
fn choose(l: &Ledger, rng: &mut StdRng, seed: u64, step: usize, recover: bool) -> Op {
    if recover || step == 99 {
        return Op::Rename(l.active, format!("Recovered-{seed}-{step}"));
    }
    let mut kinds = vec![2, 3, 4, 10, 11, 12];
    let active = l.active();
    if active.cursor > 0
        && l.count() - active.now().rects.len() + active.history[active.cursor - 1].rects.len()
            <= LIMIT
    {
        kinds.push(8);
    }
    if active.cursor + 1 < active.history.len()
        && l.count() - active.now().rects.len() + active.history[active.cursor + 1].rects.len()
            <= LIMIT
    {
        kinds.push(9);
    }
    if l.sheets.len() < LIMIT {
        kinds.push(0);
        if l.sheets
            .iter()
            .any(|s| l.count() + s.now().rects.len() <= LIMIT && s.name.chars().count() <= 40)
        {
            kinds.push(1);
        }
    }
    if l.sheets.len() > 1 {
        kinds.push(5);
    }
    if l.deleted.as_ref().is_some_and(|(_, s)| {
        l.sheets.len() < LIMIT
            && l.count() + s.now().rects.len() <= LIMIT
            && s.name.chars().count() <= 40
    }) {
        kinds.push(6);
    }
    if l.count() < LIMIT {
        kinds.push(7);
    }
    if !l.active().now().rects.is_empty() {
        kinds.push(13);
    }
    // A short fixed qualification prefix, then seeded selection from valid inputs.
    let prefix = [7, 13, 0, 7, 13, 1, 8, 2, 9, 3, 4, 5, 6, 10, 3, 11, 3, 12];
    let k = if step < prefix.len() && kinds.contains(&prefix[step]) {
        prefix[step]
    } else {
        kinds[rng.random_range(0..kinds.len())]
    };
    let target = l.sheets[rng.random_range(0..l.sheets.len())].id;
    match k {
        0 => Op::AddSheet,
        1 => {
            let eligible = l
                .sheets
                .iter()
                .filter(|s| {
                    l.count() + s.now().rects.len() <= LIMIT && s.name.chars().count() <= 40
                })
                .collect::<Vec<_>>();
            Op::Duplicate(eligible[rng.random_range(0..eligible.len())].id)
        }
        2 => Op::Switch(target),
        3 => Op::Rename(target, format!("  Name-{seed}-{step}-α  ")),
        4 => Op::Move(target, rng.random_range(0..l.sheets.len())),
        5 => Op::Delete(target),
        6 => Op::Restore,
        7 => Op::Rect([10. + step as f64, 20. + seed as f64, 5., 6.]),
        8 => Op::Undo,
        9 => Op::Redo,
        10 => Op::Refuse {
            action: "rename_sheet",
            args: json!({"sheet_id":target,"name":"stale"}),
            code: "stale_revision",
            stale: true,
        },
        11 => Op::Refuse {
            action: "rename_sheet",
            args: json!({"sheet_id":target,"name":"   "}),
            code: "invalid_sheet",
            stale: false,
        },
        12 => Op::Refuse {
            action: "move_sheet",
            args: json!({"sheet_id":target,"destination_index":l.sheets.len()}),
            code: "invalid_sheet",
            stale: false,
        },
        13 => {
            let rs = &l.active().now().rects;
            Op::Score(
                rs[rng.random_range(0..rs.len())].id,
                [10. + (step % 80) as f64, 40. + (seed % 100) as f64, 2.],
            )
        }
        _ => unreachable!(),
    }
}
#[cfg(target_os = "linux")]
fn resources() -> Value {
    json!({"fds":fs::read_dir("/proc/self/fd").unwrap().count(),"threads":fs::read_dir("/proc/self/task").unwrap().count(),"memory":fs::read_to_string("/proc/self/status").unwrap().lines().filter(|l|l.starts_with("VmRSS:")||l.starts_with("VmHWM:")).collect::<Vec<_>>(),"limits":"shared process samples, no leak or performance proof"})
}
#[cfg(not(target_os = "linux"))]
fn resources() -> Value {
    json!({"unavailable": "process counters need Linux /proc"})
}
#[test]
fn seeded_public_sheet_history_sequences() {
    let count: u64 = std::env::var("LASERCRAFT_SHEET_SEQUENCE_SEEDS")
        .map(|s| s.parse().unwrap())
        .unwrap_or(1);
    assert!(count > 0 && count <= 100);
    let root = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/reliability"))
        .join("sheet-sequences")
        .join(format!("batch-{:032x}", rand::random::<u128>()));
    fs::create_dir_all(&root).unwrap();
    let manifest = json!({"seeds":count,"operations_per_seed":100,"live_sheet_limit":LIMIT,"live_rectangle_limit":LIMIT,"source_sha256":format!("{:x}",Sha256::digest(include_bytes!("sheet_sequences.rs"))),"session_sha256":format!("{:x}",Sha256::digest(include_bytes!("../../../src/session.rs"))),"session_sheets_sha256":format!("{:x}",Sha256::digest(include_bytes!("../../../src/session/sheets.rs"))),"controller_sheets_sha256":format!("{:x}",Sha256::digest(include_bytes!("../../../src/controller/sheets.rs"))),"controller_sha256":format!("{:x}",Sha256::digest(include_bytes!("../../../src/controller.rs"))),"automation_sheets_sha256":format!("{:x}",Sha256::digest(include_bytes!("../../../src/automation/sheets.rs"))),"model_sha256":format!("{:x}",Sha256::digest(include_bytes!("../../../crates/model/src/model.rs"))),"material_context_sha256":format!("{:x}",Sha256::digest(include_bytes!("../../../crates/model/src/material_context.rs"))),"lock_sha256":format!("{:x}",Sha256::digest(include_bytes!("../../../Cargo.lock"))),"before":resources(),"scope":"public Session; rectangle geometry, Score/default copying, sheet structure and sheet-scoped artwork history; no markings/Distance/storage/GUI/CLI/MCP/device proof"});
    fs::write(
        root.join("manifest.json"),
        serde_json::to_vec_pretty(&manifest).unwrap(),
    )
    .unwrap();
    eprintln!("Sheet sequence batch: {}", root.display());
    let fonts = fonts();
    for seed in 0..count {
        let h_owner = session(&fonts);
        let h = h_owner.client();
        let mut l = initial(&h);
        let mut rng = StdRng::seed_from_u64(seed);
        let mut trace = File::create(root.join(format!("seed-{seed:03}.jsonl"))).unwrap();
        writeln!(trace,"{}",json!({"seed":seed,"operations":100,"before":resources(),"generator":"StdRng pinned Cargo.lock; conditional fixed prefix then seeded eligible operations, final valid action"})).unwrap();
        let mut recovery = false;
        check(&h, &l);
        for step in 0..100 {
            let op = choose(&l, &mut rng, seed, step, recovery);
            let (action, args) = op.wire();
            let before = h.metadata();
            writeln!(trace,"{}",json!({"seed":seed,"step":step,"phase":"before","op":op,"expected":l,"session":before,"next_after_refusal":recovery})).unwrap();
            trace.flush().unwrap();
            let r = request(
                &h,
                action,
                args,
                matches!(op, Op::Refuse { stale: true, .. }),
            );
            let mut changed = false;
            if let Op::Refuse { code, .. } = &op {
                assert!(!r.ok, "expected {code}: {r:?}");
                assert_eq!(r.code.as_deref(), Some(*code));
                assert_eq!(r.session, before);
                recovery = true;
            } else {
                assert!(r.ok, "seed{seed} step{step} {op:?}: {r:?}");
                changed = op.apply(&mut l, r.result.as_ref().unwrap());
                if !matches!(op, Op::Rect(_)) {
                    assert_eq!(
                        r.result.as_ref().unwrap()["changed"],
                        changed,
                        "changed result {op:?}"
                    );
                }
                assert_eq!(r.session.revision, before.revision + u64::from(changed));
                recovery = false;
            }
            check(&h, &l);
            let actual = h.try_sheet_overview().unwrap();
            writeln!(trace,"{}",json!({"seed":seed,"step":step,"phase":"passed","op":op,"changed":changed,"expected":l,"observed":actual,"reply":r})).unwrap();
        }
        h_owner
            .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
            .unwrap();
        writeln!(
            trace,
            "{}",
            json!({"seed":seed,"complete":true,"joined":true,"after":resources()})
        )
        .unwrap();
    }
    fs::write(
        root.join("after.json"),
        serde_json::to_vec_pretty(&resources()).unwrap(),
    )
    .unwrap();
}
#[test]
fn sheet_oracle_rejects_inactive_setting_leak_with_identical_geometry_and_active_sheet() {
    let fonts = fonts();
    let h_owner = session(&fonts);
    let h = h_owner.client();
    let mut l = initial(&h);
    for op in [
        Op::Rect([10., 20., 5., 6.]),
        Op::Score(1, [33., 72., 2.]),
        Op::AddSheet,
        Op::Rect([30., 40., 5., 6.]),
    ] {
        // Shape IDs are obtained from Add's public result; Score uses that literal
        // first fixture result below rather than relying on allocator prediction.
        let op = if matches!(op, Op::Score(..)) {
            Op::Score(l.active().now().rects[0].id, [33., 72., 2.])
        } else {
            op
        };
        let (a, args) = op.wire();
        let r = request(&h, a, args, false);
        assert!(r.ok, "{r:?}");
        op.apply(&mut l, r.result.as_ref().unwrap());
        check(&h, &l);
    }
    let (m, mut actual) = h.try_sheet_overview().unwrap();
    let inactive = actual.iter_mut().find(|(s, _)| !s.active).unwrap();
    inactive.1.processing_settings[0]
        .score
        .settings
        .power_percent = 34.;
    inactive.1.validate().unwrap();
    assert!(
        std::panic::catch_unwind(|| check_overview(&m, &actual, &l)).is_err(),
        "oracle accepted inactive settings contamination with unchanged geometry"
    );
    h_owner
        .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
        .unwrap();
}

#[test]
fn sheet_history_navigation_refusal_and_recovery_boundaries() {
    let fonts = fonts();
    let h_owner = session(&fonts);
    let h = h_owner.client();
    let mut l = initial(&h);
    fn run(h: &SessionHandle, l: &mut Ledger, op: Op) {
        let before = h.metadata();
        let (action, args) = op.wire();
        let r = request(h, action, args, false);
        assert!(r.ok, "{op:?}: {r:?}");
        let changed = op.apply(l, r.result.as_ref().unwrap());
        assert_eq!(r.session.revision, before.revision + u64::from(changed));
        check(h, l);
    }
    fn refused(h: &SessionHandle, l: &Ledger, action: &str, args: Value, code: &str) {
        let before = h.metadata();
        let r = request(h, action, args, false);
        assert!(!r.ok, "{r:?}");
        assert_eq!(r.code.as_deref(), Some(code));
        assert_eq!(r.session, before);
        check(h, l);
    }
    let a = l.active;
    refused(
        &h,
        &l,
        "delete_sheet",
        json!({"sheet_id":a,"confirm_populated":true}),
        "last_sheet",
    );
    run(&h, &mut l, Op::Rename(a, "Body".into()));
    run(&h, &mut l, Op::Rect([10., 20., 5., 6.]));
    let id = l.active().now().rects[0].id;
    run(&h, &mut l, Op::Score(id, [33., 72., 2.]));
    let roundtrip_start = h.metadata();
    run(&h, &mut l, Op::AddSheet);
    let b = l.active;
    run(&h, &mut l, Op::Rect([30., 40., 5., 6.]));
    let bid = l.active().now().rects[0].id;
    run(&h, &mut l, Op::Score(bid, [44., 100., 3.]));
    run(&h, &mut l, Op::Switch(a));
    let before = h.metadata();
    let stale = h.request(LiveRequest {
        action: "rename_sheet".into(),
        arguments: json!({"sheet_id":a,"name":"old-A"}),
        expected_document_id: Some(roundtrip_start.document_id),
        expected_revision: Some(roundtrip_start.revision),
        discard_document_id: None,
    });
    assert_eq!(stale.code.as_deref(), Some("stale_revision"));
    assert!(!stale.ok);
    assert_eq!(stale.session, before);
    check(&h, &l);
    run(&h, &mut l, Op::Score(id, [55., 130., 4.]));
    run(&h, &mut l, Op::Undo);
    run(&h, &mut l, Op::Switch(b));
    run(&h, &mut l, Op::Switch(a));
    assert!(h.metadata().can_redo);
    refused(
        &h,
        &l,
        "rename_sheet",
        json!({"sheet_id":a,"name":"   "}),
        "invalid_sheet",
    );
    run(&h, &mut l, Op::Rename(a, "  Body  ".into()));
    assert!(h.metadata().can_redo);
    run(&h, &mut l, Op::Redo);
    run(&h, &mut l, Op::Undo);
    // A changed structure operation clears another parked sheet's redo.
    run(&h, &mut l, Op::Switch(b));
    run(&h, &mut l, Op::Rename(b, "Lid".into()));
    run(&h, &mut l, Op::Switch(a));
    assert!(!h.metadata().can_redo);
    refused(
        &h,
        &l,
        "delete_sheet",
        json!({"sheet_id":a}),
        "confirmation_required",
    );
    run(&h, &mut l, Op::Rect([50., 60., 5., 6.])); // A's future default is33, B's remains44.
    run(&h, &mut l, Op::Delete(a));
    assert_eq!(l.active, b);
    run(&h, &mut l, Op::Rect([70., 80., 5., 6.]));
    run(&h, &mut l, Op::Restore);
    assert_eq!(l.active, a);
    run(&h, &mut l, Op::Undo);
    run(&h, &mut l, Op::Redo); // Restored A history still works.
    run(&h, &mut l, Op::Duplicate(b));
    assert!(!h.metadata().can_undo);
    let clone = l.active;
    run(&h, &mut l, Op::Score(bid, [66., 160., 2.]));
    run(&h, &mut l, Op::Switch(b)); // copy-by-value isolation
    refused(
        &h,
        &l,
        "switch_sheet",
        json!({"sheet_id":u64::MAX}),
        "invalid_sheet",
    );
    run(&h, &mut l, Op::Move(clone, 0));
    h_owner
        .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
        .unwrap();
}

#[test]
fn sheet_oracle_rejects_inactive_mode_flip_with_score_block_unchanged() {
    let fonts = fonts();
    let h_owner = session(&fonts);
    let h = h_owner.client();
    let mut l = initial(&h);
    for op in [Op::Rect([10., 20., 5., 6.]), Op::AddSheet] {
        let (action, args) = op.wire();
        let r = request(&h, action, args, false);
        assert!(r.ok, "{r:?}");
        op.apply(&mut l, r.result.as_ref().unwrap());
        check(&h, &l);
    }
    let (m, mut actual) = h.try_sheet_overview().unwrap();
    let inactive = actual.iter_mut().find(|(s, _)| !s.active).unwrap();
    let original_score = inactive.1.processing_settings[0].score.clone();
    let original_shapes = inactive.1.shapes.clone();
    inactive.1.processing_settings[0].active_operation =
        lasercraft::material_context::VectorOperation::Cut;
    inactive.1.validate().unwrap();
    assert_eq!(inactive.1.processing_settings[0].score, original_score);
    assert_eq!(inactive.1.shapes, original_shapes);
    assert!(
        std::panic::catch_unwind(|| check_overview(&m, &actual, &l)).is_err(),
        "oracle accepted inactive Cut mode with unchanged Score block and geometry"
    );
    check(&h, &l); // Forged public snapshot never mutates the live Session.
    h_owner
        .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
        .unwrap();
}
