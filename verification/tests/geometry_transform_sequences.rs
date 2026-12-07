//! Four flat rectangles: independent integer geometry/history, not all geometry/UI.
use lasercraft::{
    model::{Document, Shape},
    session::{LiveReply, LiveRequest, NetworkServices, SessionDependencies, SessionHandle},
    text::FontRegistry,
};
use rand::{Rng, SeedableRng, rngs::StdRng};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::Write,
    path::PathBuf,
};
type Rects = [[f64; 4]; 4];
const INITIAL: Rects = [
    [70., 60., 8., 12.],
    [120., 110., 10., 16.],
    [190., 160., 16., 8.],
    [240., 230., 8., 10.],
];
fn session() -> lasercraft::session::SessionOwner {
    lasercraft::session::SessionOwner::new_with_dependencies(SessionDependencies {
        device: lasercraft::device::DeviceOwner::new(None),
        fonts: FontRegistry::bundled(),
        network_services: NetworkServices::Disabled,
    })
    .unwrap()
}
fn projection(document: &Document) -> Value {
    let mut value = json!(document);
    for shape in value["shapes"].as_array_mut().unwrap() {
        for key in ["x", "y", "width", "height"] {
            shape.as_object_mut().unwrap().remove(key);
        }
    }
    value
}
fn check_document(document: &Document, ids: &[u64; 4], rectangles: &Rects, properties: &Value) {
    let actual_ids = document.shapes.iter().map(Shape::id).collect::<Vec<_>>();
    assert_eq!(
        actual_ids, ids,
        "exact unique identity/order; no replacement or duplicate"
    );
    assert_eq!(
        ids.iter().collect::<std::collections::BTreeSet<_>>().len(),
        4
    );
    for (shape, expected) in document.shapes.iter().zip(rectangles) {
        let Shape::Rectangle {
            x,
            y,
            width,
            height,
            ..
        } = shape
        else {
            panic!("unexpected geometry kind")
        };
        assert_eq!(
            [*x, *y, *width, *height],
            *expected,
            "input-authored exact coordinate oracle"
        );
    }
    assert_eq!(
        projection(document),
        *properties,
        "all nongeometry fields/reflection/settings/order preserved"
    );
    assert_eq!(rectangles[3], INITIAL[3], "untouched sentinel ledger");
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
enum Kind {
    Translate,
    Resize,
    Left,
    Right,
    Top,
    Bottom,
    HCenter,
    VCenter,
    Undo,
    Redo,
    NoopTranslate,
    NoopAlignLeft,
    StaleRevision,
    OldDocument,
    StaleSelection,
    InvalidSize,
    DuplicateTarget,
    Malformed,
}
impl Kind {
    fn refusal(self) -> bool {
        matches!(
            self,
            Self::StaleRevision
                | Self::OldDocument
                | Self::StaleSelection
                | Self::InvalidSize
                | Self::DuplicateTarget
                | Self::Malformed
        )
    }
}
const RANDOM: [Kind; 17] = [
    Kind::Translate,
    Kind::Resize,
    Kind::Left,
    Kind::Right,
    Kind::Top,
    Kind::Bottom,
    Kind::HCenter,
    Kind::VCenter,
    Kind::Undo,
    Kind::Redo,
    Kind::NoopTranslate,
    Kind::StaleRevision,
    Kind::OldDocument,
    Kind::StaleSelection,
    Kind::InvalidSize,
    Kind::DuplicateTarget,
    Kind::Malformed,
];
const PREFIX: [Kind; 26] = [
    Kind::Left,
    Kind::Translate,
    Kind::Undo,
    Kind::NoopAlignLeft,
    Kind::NoopTranslate,
    Kind::InvalidSize,
    Kind::NoopAlignLeft,
    Kind::StaleRevision,
    Kind::NoopTranslate,
    Kind::OldDocument,
    Kind::NoopAlignLeft,
    Kind::StaleSelection,
    Kind::NoopTranslate,
    Kind::Redo,
    Kind::Resize,
    Kind::Right,
    Kind::Top,
    Kind::Bottom,
    Kind::HCenter,
    Kind::VCenter,
    Kind::DuplicateTarget,
    Kind::Translate,
    Kind::Malformed,
    Kind::Translate,
    Kind::Undo,
    Kind::Redo,
];
struct Fixture {
    owner: lasercraft::session::SessionOwner,
    h: SessionHandle,
    path: PathBuf,
    trace: File,
    ids: [u64; 4],
    targets: Value,
    properties: Value,
    history: Vec<Rects>,
    cursor: usize,
    revision: u64,
    document_id: String,
    old_document_id: String,
    old_revision: u64,
    old_selection_epoch: u64,
    no_op_with_redo: usize,
    refusals_with_redo: usize,
}
impl Fixture {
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
        let r = request("new_document", json!({}));
        assert!(r.ok, "{r:?}");
        assert_ne!(h.metadata().document_id, initial.document_id);
        let mut ids = vec![];
        for [x, y, width, height] in INITIAL {
            let r = request(
                "add_rectangle",
                json!({"x":x,"y":y,"width":width,"height":height}),
            );
            assert!(r.ok, "{r:?}");
            ids.push(r.result.unwrap()["id"].as_u64().unwrap());
        }
        let ids: [u64; 4] = ids.try_into().unwrap();
        let targets = json!([{"kind":"shape","id":ids[2]},{"kind":"shape","id":ids[0]},{"kind":"shape","id":ids[1]}]);
        let selected = request(
            "select_targets",
            json!({"targets":targets,"change":"replace"}),
        );
        assert!(selected.ok);
        let old_selection_epoch = h.editor_snapshot().1.selection_epoch;
        let r = request(
            "select_targets",
            json!({"targets":[{"kind":"shape","id":ids[0]}],"change":"replace"}),
        );
        assert!(r.ok);
        let r = request(
            "select_targets",
            json!({"targets":targets,"change":"replace"}),
        );
        assert!(r.ok);
        assert!(h.editor_snapshot().1.selection_epoch > old_selection_epoch);
        let metadata = h.metadata();
        assert_eq!(metadata.revision, initial.revision + 5);
        let properties = projection(&h.document());
        let trace = File::create(path.join("commands.jsonl")).unwrap();
        let f = Self {
            owner: h_owner,
            h,
            path,
            trace,
            ids,
            targets,
            properties,
            history: vec![INITIAL],
            cursor: 0,
            revision: metadata.revision,
            document_id: metadata.document_id,
            old_document_id: initial.document_id,
            old_revision: metadata.revision,
            old_selection_epoch,
            no_op_with_redo: 0,
            refusals_with_redo: 0,
        };
        f.check();
        f
    }
    fn record(&mut self, value: Value) {
        writeln!(self.trace, "{value}").unwrap();
        self.trace.flush().unwrap();
    }
    fn check(&self) {
        let (document, selection, metadata) = self.h.editor_snapshot();
        check_document(
            &document,
            &self.ids,
            &self.history[self.cursor],
            &self.properties,
        );
        assert_eq!(metadata.document_id, self.document_id);
        assert_eq!(
            metadata.revision, self.revision,
            "exact accepted-edit/history revision"
        );
        assert!(
            metadata.can_undo,
            "four setup additions remain below bounded transform history"
        );
        assert_eq!(metadata.can_redo, self.cursor + 1 < self.history.len());
        assert_eq!(
            json!(selection.selection_targets),
            self.targets,
            "ordered cohort preserved; sentinel not selected"
        );
        assert!(selection.selection_epoch > self.old_selection_epoch);
    }
    fn execute(&mut self, step: usize, kind: Kind, rng: &mut StdRng) {
        let before = self.h.editor_snapshot();
        let current = self.history[self.cursor];
        let mut next = current;
        let epoch = before.1.selection_epoch;
        let reference = json!({"kind":"shape","id":self.ids[1]});
        let action;
        let mut args;
        let mut document = self.document_id.clone();
        let mut revision = self.revision;
        let mut refusal = None;
        match kind {
            Kind::Translate | Kind::NoopTranslate | Kind::Malformed => {
                action = "translate_targets";
                let mut delta = [0., 0.];
                if !matches!(kind, Kind::NoopTranslate) {
                    for axis in 0..2 {
                        let preferred = if rng.random_bool(0.5) { 2. } else { -2. };
                        delta[axis] = [preferred, -preferred, 0.]
                            .into_iter()
                            .find(|d| {
                                current[..3].iter().all(|r| {
                                    r[axis] + d >= 20. && r[axis] + r[axis + 2] + d <= 280.
                                }) && current[1][axis] + d >= 40.
                                    && current[1][axis] + d <= 240.
                            })
                            .unwrap();
                    }
                }
                for rectangle in &mut next[..3] {
                    rectangle[0] += delta[0];
                    rectangle[1] += delta[1];
                }
                args = json!({"targets":self.targets,"delta_x":delta[0],"delta_y":delta[1],"expected_selection_epoch":epoch});
                if matches!(kind, Kind::Malformed) {
                    args["extra"] = json!(true);
                    refusal = Some("invalid_arguments");
                }
            }
            Kind::Resize | Kind::InvalidSize => {
                action = "set_bounds";
                let i = rng.random_range(0..3);
                let rectangle = if matches!(kind, Kind::InvalidSize) {
                    [current[i][0], current[i][1], -2., current[i][3]]
                } else {
                    [
                        60. + 2. * f64::from(rng.random_range(0..60)),
                        50. + 2. * f64::from(rng.random_range(0..50)),
                        2. * f64::from(rng.random_range(3..11)),
                        2. * f64::from(rng.random_range(3..11)),
                    ]
                };
                next[i] = rectangle;
                let [x, y, width, height] = rectangle;
                args = json!({"id":self.ids[i],"x":x,"y":y,"width":width,"height":height});
                if matches!(kind, Kind::InvalidSize) {
                    refusal = Some("validation_error");
                }
            }
            Kind::Left
            | Kind::Right
            | Kind::Top
            | Kind::Bottom
            | Kind::HCenter
            | Kind::VCenter
            | Kind::NoopAlignLeft => {
                let r = current[1];
                action = "align_targets";
                let mode = match kind {
                    Kind::Right => "right",
                    Kind::Top => "top",
                    Kind::Bottom => "bottom",
                    Kind::HCenter => "horizontal_center",
                    Kind::VCenter => "vertical_center",
                    _ => "left",
                };
                for rectangle in &mut next[..3] {
                    match kind {
                        Kind::Right => rectangle[0] = r[0] + r[2] - rectangle[2],
                        Kind::Top => rectangle[1] = r[1],
                        Kind::Bottom => rectangle[1] = r[1] + r[3] - rectangle[3],
                        Kind::HCenter => rectangle[0] = r[0] + r[2] / 2. - rectangle[2] / 2.,
                        Kind::VCenter => rectangle[1] = r[1] + r[3] / 2. - rectangle[3] / 2.,
                        _ => rectangle[0] = r[0],
                    };
                }
                args = json!({"targets":self.targets,"relative_to":{"target":reference},"mode":mode,"expected_selection_epoch":epoch});
                if matches!(kind, Kind::NoopAlignLeft) {
                    assert_eq!(next, current, "forced already-aligned no-op with live Redo");
                    assert!(before.2.can_redo);
                }
            }
            Kind::Undo => {
                assert!(self.cursor > 0);
                action = "undo";
                args = json!({});
                next = self.history[self.cursor - 1];
            }
            Kind::Redo => {
                action = "redo";
                args = json!({});
                if self.cursor + 1 < self.history.len() {
                    next = self.history[self.cursor + 1];
                }
            }
            Kind::StaleRevision | Kind::OldDocument | Kind::StaleSelection => {
                action = "translate_targets";
                args = json!({"targets":self.targets,"delta_x":2,"delta_y":2,"expected_selection_epoch":epoch});
                if matches!(kind, Kind::StaleSelection) {
                    args["expected_selection_epoch"] = json!(self.old_selection_epoch);
                    refusal = Some("selection_changed");
                } else {
                    if matches!(kind, Kind::OldDocument) {
                        document = self.old_document_id.clone();
                    } else {
                        assert!(self.old_revision < self.revision);
                        revision = self.old_revision;
                    }
                    refusal = Some("stale_revision");
                }
            }
            Kind::DuplicateTarget => {
                action = "align_targets";
                args = json!({"targets":[{"kind":"shape","id":self.ids[0]},{"kind":"shape","id":self.ids[0]}],"relative_to":{"target":{"kind":"shape","id":self.ids[0]}},"mode":"left"});
                refusal = Some("validation_error");
            }
        }
        let request = LiveRequest {
            action: action.into(),
            arguments: args,
            expected_document_id: Some(document),
            expected_revision: Some(revision),
            discard_document_id: None,
        };
        self.record(json!({"event":"before","step":step,"kind":kind,"request":request,"expected_before":current,"cursor":self.cursor,"history_len":self.history.len(),"old_revision":self.old_revision,"old_document_id":self.old_document_id,"old_selection_epoch":self.old_selection_epoch,"before":before}));
        let reply: LiveReply = self.h.request(request);
        let mut changed = false;
        if let Some(code) = refusal {
            assert!(!reply.ok, "refusal unexpectedly admitted {reply:?}");
            assert_eq!(reply.code.as_deref(), Some(code));
            assert_eq!(
                self.h.editor_snapshot(),
                before,
                "complete public editor state/history/reflection on refusal"
            );
            if before.2.can_redo {
                self.refusals_with_redo += 1;
            }
        } else {
            assert!(reply.ok, "{action}: {reply:?}");
            changed = match kind {
                Kind::Undo => {
                    self.cursor -= 1;
                    true
                }
                Kind::Redo => {
                    let available = self.cursor + 1 < self.history.len();
                    if available {
                        self.cursor += 1;
                    }
                    available
                }
                _ => {
                    let changed = next != current;
                    if changed {
                        self.history.truncate(self.cursor + 1);
                        self.history.push(next);
                        self.cursor += 1;
                    }
                    changed
                }
            };
            if let Some(actual) = reply.result.as_ref().and_then(|r| r.get("changed")) {
                assert_eq!(actual, &json!(changed), "changed/no-op result");
            }
            if changed {
                self.revision += 1;
            } else {
                assert_eq!(
                    self.h.editor_snapshot(),
                    before,
                    "no-op must retain complete editor state and Redo"
                );
                if before.2.can_redo {
                    self.no_op_with_redo += 1;
                }
            }
            if !matches!(kind, Kind::Undo | Kind::Redo) {
                assert_eq!(
                    self.h.editor_snapshot().1,
                    before.1,
                    "geometry edits preserve ephemeral selection"
                );
            }
        }
        self.check();
        self.record(json!({"event":"after","step":step,"kind":kind,"reply":reply,"changed":changed,"expected":self.history[self.cursor],"cursor":self.cursor,"history_len":self.history.len(),"metadata":self.h.metadata()}));
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.owner.shutdown(lasercraft::session::SHUTDOWN_LIMIT);
    }
}
#[cfg(target_os = "linux")]
fn resources() -> Value {
    json!({"fds":fs::read_dir("/proc/self/fd").unwrap().count(),"tasks":fs::read_dir("/proc/self/task").unwrap().count(),"memory":fs::read_to_string("/proc/self/status").unwrap().lines().filter(|s|s.starts_with("VmRSS:")||s.starts_with("VmHWM:")).collect::<Vec<_>>(),"limit":"finite shared-process points, not allocation/plateau proof"})
}
#[cfg(not(target_os = "linux"))]
fn resources() -> Value {
    json!({"unavailable": "process counters need Linux /proc"})
}
fn base() -> PathBuf {
    std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/reliability"))
        .join("geometry-transform-sequences")
}
#[test]
fn geometry_oracle_rejects_wrong_coordinates_duplicate_identity_and_property_loss() {
    let mut f = Fixture::new(base().join(format!("negative-{:032x}", rand::random::<u128>())));
    let actual = f.h.document();
    check_document(&actual, &f.ids, &INITIAL, &f.properties);
    for kind in 0..3 {
        let mut bad = actual.clone();
        match kind {
            0 => {
                let Shape::Rectangle { x, .. } = &mut bad.shapes[0] else {
                    unreachable!()
                };
                *x += 1.;
            }
            1 => bad.shapes[1] = bad.shapes[0].clone(),
            _ => {
                let Shape::Rectangle { reflection, .. } = &mut bad.shapes[2] else {
                    unreachable!()
                };
                reflection.x = true;
            }
        }
        assert!(
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| check_document(
                &bad,
                &f.ids,
                &INITIAL,
                &f.properties
            )))
            .is_err(),
            "oracle accepted corrupt geometry/identity/property"
        );
    }
    f.record(json!({"oracle_negative_controls":3,"source_sha256":format!("{:x}",Sha256::digest(include_bytes!("geometry_transform_sequences.rs")))}));
    f.owner
        .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
        .unwrap();
}
#[test]
fn seeded_public_rectangle_transform_commands() {
    let count: u64 = std::env::var("LASERCRAFT_GEOMETRY_SEQUENCE_SEEDS")
        .map(|s| s.parse().unwrap())
        .unwrap_or(1);
    let start: u64 = std::env::var("LASERCRAFT_GEOMETRY_SEQUENCE_START_SEED")
        .map(|s| s.parse().unwrap())
        .unwrap_or(0);
    assert!((1..=100).contains(&count) && start < 100 && count <= 100 - start);
    let root = base().join(format!("batch-{:032x}", rand::random::<u128>()));
    fs::create_dir_all(&root).unwrap();
    eprintln!("Geometry transform sequences: {}", root.display());
    fs::write(root.join("manifest.json"),serde_json::to_vec_pretty(&json!({"seeds":count,"start":start,"commands_per_seed":100,"setup_commands_per_seed":8,"source_sha256":format!("{:x}",Sha256::digest(include_bytes!("geometry_transform_sequences.rs"))),"session_sha256":format!("{:x}",Sha256::digest(include_bytes!("../../src/session.rs"))),"controller_sha256":format!("{:x}",Sha256::digest(include_bytes!("../../src/controller.rs"))),"automation_sha256":format!("{:x}",Sha256::digest(include_bytes!("../../src/automation.rs"))),"lock_sha256":format!("{:x}",Sha256::digest(include_bytes!("../../Cargo.lock"))),"scope":"4flatrectangles,3targetcohort+sentinel; literalinteger edits/history; no distribution/rotation/scale/other-shapes/native/transport"})).unwrap()).unwrap();
    let mut totals = BTreeMap::<String, usize>::new();
    for index in start..start + count {
        let seed = 0x4745_4f4d_0000_0000 + index;
        let mut rng = StdRng::seed_from_u64(seed);
        let before = resources();
        let mut f = Fixture::new(root.join(format!("seed-{index:03}")));
        let mut recover = false;
        let mut counts = BTreeMap::<String, usize>::new();
        for step in 0..100 {
            let proposed = PREFIX
                .get(step)
                .copied()
                .unwrap_or_else(|| RANDOM[rng.random_range(0..RANDOM.len())]);
            let kind = if recover && step >= PREFIX.len() {
                Kind::Translate
            } else if matches!(proposed, Kind::Undo) && f.cursor == 0 {
                Kind::NoopTranslate
            } else if step == 99 && proposed.refusal() {
                Kind::Translate
            } else {
                proposed
            };
            f.record(json!({"event":"grammar","step":step,"proposed":proposed,"emitted":kind,"required_next_valid":recover,"boundary":"Undo emitted only above four-addition baseline; final refusal avoided to retain sameSession next-action proof"}));
            f.execute(step, kind, &mut rng);
            *counts.entry(format!("{kind:?}")).or_default() += 1;
            recover = kind.refusal();
        }
        assert!(!recover);
        assert!(f.no_op_with_redo >= 4);
        assert!(f.refusals_with_redo >= 4);
        f.owner
            .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
            .unwrap();
        let receipt = json!({"seed":seed,"index":index,"commands":100,"setup_commands":8,"class_counts":counts,"noops_with_redo":f.no_op_with_redo,"refusals_with_redo":f.refusals_with_redo,"final_history_cursor":f.cursor,"final_history_len":f.history.len(),"final_revision":f.revision,"document":f.document_id,"ids":f.ids,"old_document":f.old_document_id,"old_revision":f.old_revision,"old_selection_epoch":f.old_selection_epoch,"resources_before":before});
        for (key, n) in counts {
            *totals.entry(key).or_default() += n;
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
        println!("geometry-seed {index:03} commands100");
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
