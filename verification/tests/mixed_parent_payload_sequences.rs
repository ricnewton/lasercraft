//! Finite mixed-parent topology with independently authored per-leaf payloads.
use lasercraft::{
    model::{Document, GroupMember, ProcessSettings, Shape},
    session::{
        LiveReply, LiveRequest, NetworkServices, SessionDependencies, SessionHandle, ShapeDrawKind,
        ShapeDrawToken,
    },
    text::FontRegistry,
};
use rand::{Rng, SeedableRng, rngs::StdRng};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::Write,
    path::PathBuf,
};
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum K {
    Shape { id: u64 },
    Group { id: u64 },
}
fn s(id: u64) -> K {
    K::Shape { id }
}
fn g(id: u64) -> K {
    K::Group { id }
}
fn key(k: GroupMember) -> K {
    match k {
        GroupMember::Shape { id } => s(id),
        GroupMember::Group { id } => g(id),
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
enum Phase {
    Base,
    Mixed,
    Promoted,
}
#[derive(Clone, Debug, Serialize)]
struct State {
    phase: Phase,
    mixed: Option<u64>,
    selection: Vec<K>,
}
#[derive(Clone, Debug, Serialize)]
struct Leaf {
    id: u64,
    bounds: [f64; 4],
    cut: bool,
    settings: ProcessSettings,
    enabled: bool,
    layer: i32,
    priority: i32,
    name: String,
}
struct Entry {
    before: State,
    after: State,
    before_doc: Document,
    after_doc: Document,
}
fn session() -> lasercraft::session::SessionOwner {
    lasercraft::session::SessionOwner::new_with_dependencies(SessionDependencies {
        device: lasercraft::device::DeviceOwner::new(None),
        fonts: FontRegistry::bundled(),
        network_services: NetworkServices::Disabled,
    })
    .unwrap()
}
fn header(d: &Document) -> Value {
    let mut v = json!(d);
    for k in [
        "shapes",
        "groups",
        "object_names",
        "processing_settings",
        "planning_assignments",
        "output_scopes",
    ] {
        v.as_object_mut().unwrap().remove(k);
    }
    v
}
struct F {
    owner: lasercraft::session::SessionOwner,
    h: SessionHandle,
    path: PathBuf,
    trace: File,
    leaves: Vec<Leaf>,
    i: u64,
    o: u64,
    p: u64,
    state: State,
    history: Vec<Entry>,
    cursor: usize,
    revision: u64,
    document: String,
    old_document: String,
    old_revision: u64,
    old_epoch: u64,
    last_mixed: Option<u64>,
    bindings: BTreeMap<u64, Value>,
    header: Value,
    pending: Option<ShapeDrawToken>,
    pending_before: Option<Value>,
    setup: usize,
}
impl F {
    fn request(&self, a: &str, args: Value) -> LiveReply {
        let m = self.h.metadata();
        self.h.request(LiveRequest {
            action: a.into(),
            arguments: args,
            expected_document_id: Some(m.document_id),
            expected_revision: Some(m.revision),
            discard_document_id: None,
        })
    }
    fn setup_call(&mut self, a: &str, args: Value) -> Value {
        self.setup += 1;
        let r = self.request(a, args);
        assert!(r.ok, "{a}: {r:?}");
        r.result.unwrap()
    }
    fn new(path: PathBuf, index: u64) -> Self {
        fs::create_dir_all(&path).unwrap();
        let h_owner = session();
        let h = h_owner.client();
        let initial = h.metadata();
        let trace = File::create(path.join("commands.jsonl")).unwrap();
        let mut f = Self {
            owner: h_owner,
            h,
            path,
            trace,
            leaves: vec![],
            i: 0,
            o: 0,
            p: 0,
            state: State {
                phase: Phase::Base,
                mixed: None,
                selection: vec![],
            },
            history: vec![],
            cursor: 0,
            revision: 0,
            document: String::new(),
            old_document: initial.document_id,
            old_revision: 0,
            old_epoch: 0,
            last_mixed: None,
            bindings: BTreeMap::new(),
            header: Value::Null,
            pending: None,
            pending_before: None,
            setup: 0,
        };
        f.setup_call("new_document", json!({}));
        for n in 0..6 {
            let bounds = [
                20. + 20. * n as f64,
                20. + 10. * n as f64,
                5. + n as f64,
                6. + n as f64,
            ];
            let [x, y, width, height] = bounds;
            let id = f.setup_call(
                "add_rectangle",
                json!({"x":x,"y":y,"width":width,"height":height}),
            )["id"]
                .as_u64()
                .unwrap();
            f.leaves.push(Leaf {
                id,
                bounds,
                cut: n % 2 == 0,
                settings: ProcessSettings {
                    power_percent: (n + 2 + (index % 3) as usize) as f64,
                    speed_mm_s: (21 + n) as f64,
                    passes: 1 + (n % 3) as u8,
                    cut_options: Default::default(),
                },
                enabled: n % 2 != (index % 2) as usize,
                layer: n as i32 * 2,
                priority: -(n as i32 + 1),
                name: format!("leaf-{n}-{index}"),
            });
        }
        for leaf in f.leaves.clone() {
            let targets = vec![s(leaf.id)];
            let mode = if leaf.cut { "cut" } else { "score" };
            f.setup_call(
                "rename_object",
                json!({"target":s(leaf.id),"name":leaf.name}),
            );
            f.setup_call(
                "set_targets_process_settings",
                json!({"targets":targets,"mode":mode,"settings":leaf.settings}),
            );
            f.setup_call(
                "set_targets_processing_mode",
                json!({"targets":targets,"mode":mode}),
            );
            f.setup_call("set_targets_output",json!({"targets":targets,"scope":{"canvas":"primary","target":"project_primary","mode":"laser_plane"},"enabled":leaf.enabled}));
            f.setup_call(
                "set_planning_keys",
                json!({"targets":targets,"layer_id":leaf.layer,"priority_id":leaf.priority}),
            );
        }
        let ids = f.ids();
        f.i = f.setup_call("group_targets", json!({"targets":[s(ids[0]),s(ids[1])]}))["group_id"]
            .as_u64()
            .unwrap();
        f.setup_call("rename_object", json!({"target":g(f.i),"name":"inner"}));
        f.o = f.setup_call("group_targets", json!({"targets":[g(f.i),s(ids[2])]}))["group_id"]
            .as_u64()
            .unwrap();
        f.setup_call("rename_object", json!({"target":g(f.o),"name":"outer"}));
        f.p = f.setup_call("group_targets", json!({"targets":[s(ids[3]),s(ids[4])]}))["group_id"]
            .as_u64()
            .unwrap();
        f.setup_call(
            "rename_object",
            json!({"target":g(f.p),"name":"other-parent"}),
        );
        let desired = f.desired();
        f.setup_call(
            "select_targets",
            json!({"targets":desired,"change":"replace"}),
        );
        f.old_epoch = f.h.editor_snapshot().1.selection_epoch;
        f.setup_call("select_targets", json!({"targets":[],"change":"replace"}));
        f.setup_call(
            "select_targets",
            json!({"targets":desired,"change":"replace"}),
        );
        f.state.selection = desired;
        let meta = f.h.metadata();
        f.revision = meta.revision;
        f.old_revision = meta.revision;
        f.document = meta.document_id;
        let doc = f.h.document();
        f.header = header(&doc);
        f.bindings = doc
            .processing_settings
            .iter()
            .map(|a| (a.shape_id, json!(a)))
            .collect();
        assert_eq!(f.setup, 46);
        f.check();
        f
    }
    fn ids(&self) -> [u64; 6] {
        self.leaves
            .iter()
            .map(|l| l.id)
            .collect::<Vec<_>>()
            .try_into()
            .unwrap()
    }
    fn desired(&self) -> Vec<K> {
        match self.state.phase {
            Phase::Base => vec![s(self.ids()[3]), g(self.i)],
            Phase::Mixed => vec![g(self.i)],
            Phase::Promoted => vec![g(self.state.mixed.unwrap())],
        }
    }
    fn graph(&self, state: &State) -> (Vec<u64>, BTreeMap<u64, Vec<K>>) {
        let [a, b, c, d, e, z] = self.ids();
        match state.phase {
            Phase::Base => (
                vec![a, b, c, d, e, z],
                BTreeMap::from([
                    (self.i, vec![s(a), s(b)]),
                    (self.o, vec![g(self.i), s(c)]),
                    (self.p, vec![s(d), s(e)]),
                ]),
            ),
            Phase::Mixed => (
                vec![c, a, b, d, e, z],
                BTreeMap::from([
                    (self.i, vec![s(a), s(b)]),
                    (state.mixed.unwrap(), vec![g(self.i), s(d)]),
                ]),
            ),
            Phase::Promoted => (
                vec![c, a, b, d, e, z],
                BTreeMap::from([(state.mixed.unwrap(), vec![s(a), s(b), s(d)])]),
            ),
        }
    }
    fn oracle(&self, doc: &Document, state: &State) {
        let (order, groups) = self.graph(state);
        assert_eq!(
            doc.shapes.iter().map(Shape::id).collect::<Vec<_>>(),
            order,
            "literal flat encounter order, not caller target order"
        );
        let actual = doc
            .groups
            .iter()
            .map(|group| {
                (
                    group.id,
                    group.members.iter().copied().map(key).collect::<Vec<_>>(),
                )
            })
            .collect::<BTreeMap<_, _>>();
        assert_eq!(actual.len(), doc.groups.len());
        assert_eq!(
            actual, groups,
            "exact parent edges/order and retired wrapper universe"
        );
        let mut owners = BTreeSet::new();
        for group in &doc.groups {
            for member in &group.members {
                assert!(owners.insert(key(*member)), "duplicate parent");
            }
        }
        assert_eq!(header(doc), self.header);
        let assignments = doc
            .processing_settings
            .iter()
            .map(|a| (a.shape_id, a))
            .collect::<BTreeMap<_, _>>();
        assert_eq!(assignments.len(), 6);
        assert_eq!(doc.processing_settings.len(), 6);
        let planning = doc
            .planning_assignments
            .iter()
            .map(|p| (p.shape_id, (p.layer_id, p.priority_id)))
            .collect::<BTreeMap<_, _>>();
        assert_eq!(planning.len(), 6);
        assert_eq!(doc.planning_assignments.len(), 6);
        for leaf in &self.leaves {
            let shape = doc.shapes.iter().find(|s| s.id() == leaf.id).unwrap();
            let Shape::Rectangle {
                x,
                y,
                width,
                height,
                reflection,
                ..
            } = shape
            else {
                panic!("leaf changed kind")
            };
            assert_eq!([*x, *y, *width, *height], leaf.bounds);
            assert!(!reflection.x && !reflection.y);
            let binding = assignments[&leaf.id];
            assert_eq!(
                json!(binding.active_operation),
                json!(if leaf.cut { "cut" } else { "score" }),
                "literal activeoperation, not merely inactive settings block"
            );
            let active = if leaf.cut {
                binding.cut.settings
            } else {
                binding.score.settings
            };
            assert_eq!(
                active, leaf.settings,
                "input-authored perleaf mode/settings identity"
            );
            assert_eq!(
                json!(binding),
                self.bindings[&leaf.id],
                "full leaf profile/provenance preservation after declared settings verified"
            );
            assert_eq!(planning[&leaf.id], (leaf.layer, leaf.priority));
        }
        let mut disabled = self
            .leaves
            .iter()
            .filter(|l| !l.enabled)
            .map(|l| l.id)
            .collect::<Vec<_>>();
        disabled.sort_unstable();
        assert_eq!(doc.output_scopes.len(), 1);
        assert_eq!(
            json!(doc.output_scopes[0].scope),
            json!({"canvas":"primary","target":"project_primary","mode":"laser_plane"})
        );
        assert_eq!(
            doc.output_scopes[0].disabled_shape_ids, disabled,
            "literal output assignment identity"
        );
        let mut names = self
            .leaves
            .iter()
            .map(|l| (s(l.id), l.name.clone()))
            .collect::<BTreeMap<_, _>>();
        for (id, name) in [
            (self.i, "inner"),
            (self.o, "outer"),
            (self.p, "other-parent"),
        ] {
            if groups.contains_key(&id) {
                names.insert(g(id), name.into());
            }
        }
        let actual_names = doc
            .object_names
            .iter()
            .map(|n| (key(n.target), n.name.clone()))
            .collect::<BTreeMap<_, _>>();
        assert_eq!(actual_names.len(), doc.object_names.len());
        assert_eq!(actual_names, names, "exact names and orphan pruning");
    }
    fn check(&self) {
        let (d, v, m) = self.h.editor_snapshot();
        self.oracle(&d, &self.state);
        assert_eq!(m.document_id, self.document);
        assert_eq!(m.revision, self.revision);
        assert!(m.can_undo);
        assert_eq!(m.can_redo, self.cursor < self.history.len());
        assert_eq!(json!(v.selection_targets), json!(self.state.selection));
        let primary = if self.state.selection.len() == 1 {
            Some(self.state.selection[0])
        } else {
            None
        };
        assert_eq!(json!(v.selection), json!(primary));
        let selected = match primary {
            Some(K::Shape { id }) => Some(id),
            _ => None,
        };
        assert_eq!(v.selected_id, selected);
        assert!(v.active_vector.is_none());
        assert!(v.selection_epoch > self.old_epoch);
    }
    fn record(&mut self, v: Value) {
        writeln!(self.trace, "{v}").unwrap();
        self.trace.flush().unwrap();
    }
    fn execute(&mut self, step: usize, kind: Kind) {
        let before = self.h.editor_snapshot();
        let before_state = self.state.clone();
        let [a, _, _, d, _, _] = self.ids();
        let epoch = before.1.selection_epoch;
        self.record(json!({"event":"before","step":step,"kind":kind,"expected_state":self.state,"observed":before,"cursor":self.cursor,"history_len":self.history.len()}));
        let mut edit = false;
        let result = match kind {
            Kind::Select => {
                let desired = self.desired();
                let r = self.request(
                    "select_targets",
                    json!({"targets":desired,"change":"replace"}),
                );
                assert!(r.ok);
                self.state.selection = desired;
                json!(r)
            }
            Kind::GroupMixed => {
                assert_eq!(self.state.phase, Phase::Base);
                assert_eq!(self.state.selection, self.desired());
                let r = self.request(
                    "group_targets",
                    json!({"targets":[s(d),s(a),g(self.i),s(d)],"expected_selection_epoch":epoch}),
                );
                assert!(r.ok, "{r:?}");
                let mixed = r.result.as_ref().unwrap()["group_id"].as_u64().unwrap();
                self.last_mixed = Some(mixed);
                self.state = State {
                    phase: Phase::Mixed,
                    mixed: Some(mixed),
                    selection: vec![g(mixed)],
                };
                edit = true;
                json!(r)
            }
            Kind::UngroupInner => {
                assert_eq!(self.state.phase, Phase::Mixed);
                assert_eq!(self.state.selection, self.desired());
                let r = self.request(
                    "ungroup_targets",
                    json!({"targets":[g(self.i)],"expected_selection_epoch":epoch}),
                );
                assert!(r.ok, "{r:?}");
                assert_eq!(
                    r.result.as_ref().unwrap()["removed_group_ids"],
                    json!([self.i])
                );
                self.state.phase = Phase::Promoted;
                self.state.selection = vec![s(self.ids()[0]), s(self.ids()[1])];
                edit = true;
                json!(r)
            }
            Kind::Undo | Kind::Redo => {
                let action = if matches!(kind, Kind::Undo) {
                    "undo"
                } else {
                    "redo"
                };
                let changed = if action == "undo" {
                    self.cursor > 0
                } else {
                    self.cursor < self.history.len()
                };
                assert!(
                    action != "undo" || changed,
                    "never undo across unmodeled setup"
                );
                let r = self.request(action, json!({}));
                assert!(r.ok);
                assert_eq!(r.result.as_ref().unwrap()["changed"], changed);
                if changed {
                    if action == "undo" {
                        self.cursor -= 1;
                        self.state = self.history[self.cursor].before.clone();
                        assert_eq!(self.h.document(), self.history[self.cursor].before_doc);
                    } else {
                        self.state = self.history[self.cursor].after.clone();
                        assert_eq!(self.h.document(), self.history[self.cursor].after_doc);
                        self.cursor += 1;
                    }
                    self.revision += 1;
                } else {
                    assert_eq!(self.h.editor_snapshot(), before);
                }
                json!(r)
            }
            Kind::Noop => {
                let r = self.request(
                    "rename_object",
                    json!({"target":s(a),"name":format!(" {} ",self.leaves[0].name)}),
                );
                assert!(r.ok);
                assert_eq!(r.result.as_ref().unwrap()["changed"], false);
                assert_eq!(self.h.editor_snapshot(), before);
                json!(r)
            }
            Kind::BeginPending => {
                assert!(self.pending.is_none());
                let m = self.h.metadata();
                let t = self
                    .h
                    .begin_shape_draw(ShapeDrawKind::Rectangle, &m.document_id, m.revision, epoch)
                    .unwrap();
                self.pending = Some(t);
                self.pending_before = Some(json!(before));
                assert_eq!(self.h.editor_snapshot(), before);
                json!({"admitted":true})
            }
            Kind::CancelPending => {
                assert!(self.h.cancel_shape_draw(self.pending.take().unwrap()));
                assert_eq!(
                    json!(self.h.editor_snapshot()),
                    self.pending_before.take().unwrap()
                );
                json!({"cancelled":true})
            }
            Kind::StaleRevision
            | Kind::StaleDocument
            | Kind::StaleSelection
            | Kind::Retired
            | Kind::AncestorOne
            | Kind::Blocked => {
                let (action, args, code) = match kind {
                    Kind::StaleRevision | Kind::StaleDocument => (
                        "rename_object",
                        json!({"target":s(a),"name":"must-not-publish"}),
                        "stale_revision",
                    ),
                    Kind::StaleSelection => (
                        "ungroup_targets",
                        json!({"targets":self.state.selection,"expected_selection_epoch":self.old_epoch}),
                        "selection_changed",
                    ),
                    Kind::Retired => {
                        let id = match self.state.phase {
                            Phase::Base => self.last_mixed.unwrap(),
                            Phase::Mixed => self.o,
                            Phase::Promoted => self.i,
                        };
                        assert!(!self.graph(&self.state).1.contains_key(&id));
                        (
                            "ungroup_targets",
                            json!({"targets":[g(id)]}),
                            "validation_error",
                        )
                    }
                    Kind::AncestorOne => {
                        let parent = if self.state.phase == Phase::Base {
                            self.o
                        } else {
                            self.state.mixed.unwrap()
                        };
                        (
                            "group_targets",
                            json!({"targets":[g(parent),s(a),g(parent)]}),
                            "validation_error",
                        )
                    }
                    _ => {
                        assert!(self.pending.is_some());
                        (
                            "ungroup_targets",
                            json!({"targets":[g(self.i)]}),
                            "unfinished_rectangle",
                        )
                    }
                };
                let m = self.h.metadata();
                let r = self.h.request(LiveRequest {
                    action: action.into(),
                    arguments: args,
                    expected_document_id: Some(if matches!(kind, Kind::StaleDocument) {
                        self.old_document.clone()
                    } else {
                        m.document_id
                    }),
                    expected_revision: Some(if matches!(kind, Kind::StaleRevision) {
                        assert!(self.old_revision < m.revision);
                        self.old_revision
                    } else {
                        m.revision
                    }),
                    discard_document_id: None,
                });
                assert!(!r.ok, "{r:?}");
                assert_eq!(r.code.as_deref(), Some(code));
                assert_eq!(
                    self.h.editor_snapshot(),
                    before,
                    "full payload/history/selection refusal atomicity"
                );
                json!(r)
            }
        };
        if edit {
            self.revision += 1;
            self.oracle(&self.h.document(), &self.state);
            self.history.truncate(self.cursor);
            self.history.push(Entry {
                before: before_state,
                after: self.state.clone(),
                before_doc: before.0,
                after_doc: self.h.document(),
            });
            self.cursor += 1;
        }
        self.check();
        self.record(json!({"event":"after","step":step,"kind":kind,"result":result,"expected_state":self.state,"observed":self.h.editor_snapshot(),"cursor":self.cursor,"history_len":self.history.len()}));
    }
}
impl Drop for F {
    fn drop(&mut self) {
        if let Some(t) = self.pending.take() {
            let _ = self.h.cancel_shape_draw(t);
        }
        let _ = self.owner.shutdown(lasercraft::session::SHUTDOWN_LIMIT);
    }
}
#[derive(Clone, Copy, Debug, Serialize)]
enum Kind {
    GroupMixed,
    UngroupInner,
    Select,
    Undo,
    Redo,
    Noop,
    StaleRevision,
    StaleDocument,
    StaleSelection,
    Retired,
    AncestorOne,
    BeginPending,
    Blocked,
    CancelPending,
}
const PREFIX: [Kind; 29] = [
    Kind::GroupMixed,
    Kind::Undo,
    Kind::StaleRevision,
    Kind::Noop,
    Kind::Redo,
    Kind::Select,
    Kind::StaleSelection,
    Kind::UngroupInner,
    Kind::Undo,
    Kind::BeginPending,
    Kind::Blocked,
    Kind::CancelPending,
    Kind::Redo,
    Kind::Undo,
    Kind::Retired,
    Kind::Redo,
    Kind::Retired,
    Kind::Undo,
    Kind::AncestorOne,
    Kind::Redo,
    Kind::Undo,
    Kind::Undo,
    Kind::GroupMixed,
    Kind::Select,
    Kind::UngroupInner,
    Kind::Undo,
    Kind::Redo,
    Kind::StaleDocument,
    Kind::Undo,
];
fn base() -> PathBuf {
    std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/reliability"))
        .join("mixed-parent-payload")
}
#[cfg(target_os = "linux")]
fn resources() -> Value {
    json!({"fds":fs::read_dir("/proc/self/fd").unwrap().count(),"tasks":fs::read_dir("/proc/self/task").unwrap().count(),"memory":fs::read_to_string("/proc/self/status").unwrap().lines().filter(|s|s.starts_with("VmRSS:")||s.starts_with("VmHWM:")).collect::<Vec<_>>(),"limit":"finite shared-process points, not plateau/allocator proof"})
}
#[cfg(not(target_os = "linux"))]
fn resources() -> Value {
    json!({"unavailable": "process counters need Linux /proc"})
}
#[test]
fn oracle_rejects_valid_extra_wrapper_lost_settings_and_wrong_output() {
    let mut f = F::new(
        base().join(format!("negative-{:032x}", rand::random::<u128>())),
        0,
    );
    f.execute(0, Kind::GroupMixed);
    let actual = f.h.document();
    for case in 0..3 {
        let mut bad = actual.clone();
        match case {
            0 => {
                let id = bad.groups.iter().map(|g| g.id).max().unwrap() + 1;
                let root = bad
                    .groups
                    .iter_mut()
                    .find(|g| g.id == f.state.mixed.unwrap())
                    .unwrap();
                root.members[0] = GroupMember::Group { id };
                bad.groups.push(lasercraft::model::ShapeGroup {
                    id,
                    members: vec![GroupMember::Group { id: f.i }],
                });
            }
            1 => {
                let index = bad
                    .processing_settings
                    .iter()
                    .position(|p| p.shape_id == f.ids()[0])
                    .unwrap();
                bad.processing_settings[index].cut.settings.power_percent += 1.;
            }
            _ => {
                let disabled = &mut bad.output_scopes[0].disabled_shape_ids;
                let source = disabled[0];
                let target = f.leaves.iter().find(|l| l.enabled).unwrap().id;
                disabled.retain(|id| *id != source);
                disabled.push(target);
                disabled.sort_unstable();
            }
        }
        let decoded = Document::from_json(&bad.to_json().unwrap()).unwrap();
        assert!(
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f.oracle(&decoded, &f.state)))
                .is_err(),
            "oracle admitted topology/payload corruption with flat order unchanged"
        );
    }
    f.owner
        .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
        .unwrap();
}
#[test]
fn seeded_public_mixed_parent_payload_commands() {
    let count: u64 = std::env::var("LASERCRAFT_COMPOSITION_SEQUENCE_SEEDS")
        .map(|s| s.parse().unwrap())
        .unwrap_or(1);
    let start: u64 = std::env::var("LASERCRAFT_COMPOSITION_SEQUENCE_START_SEED")
        .map(|s| s.parse().unwrap())
        .unwrap_or(0);
    assert!((1..=100).contains(&count) && start < 100 && count <= 100 - start);
    let root = base().join(format!("batch-{:032x}", rand::random::<u128>()));
    fs::create_dir_all(&root).unwrap();
    eprintln!("Mixed-parent payload sequences: {}", root.display());
    fs::write(root.join("manifest.json"),serde_json::to_vec_pretty(&json!({"seeds":count,"start":start,"commands_per_seed":100,"setup_commands":46,"source_sha256":format!("{:x}",Sha256::digest(include_bytes!("mixed_parent_payload_sequences.rs"))),"session_sha256":format!("{:x}",Sha256::digest(include_bytes!("../../src/session.rs"))),"controller_sha256":format!("{:x}",Sha256::digest(include_bytes!("../../src/controller.rs"))),"composition_sha256":format!("{:x}",Sha256::digest(include_bytes!("../../crates/model/src/composition.rs"))),"lock_sha256":format!("{:x}",Sha256::digest(include_bytes!("../../Cargo.lock"))),"scope":"6literal leaves/twolevels: mixedparentnormalize+innerungroup with distinctmode/settings/output/planning/name lineage; notgenericforest/native/maxdepth"})).unwrap()).unwrap();
    let mut totals = BTreeMap::<String, usize>::new();
    for index in start..start + count {
        let seed = 0x434f4d5000000000 + index;
        let mut rng = StdRng::seed_from_u64(seed);
        let before_resources = resources();
        let mut f = F::new(root.join(format!("seed-{index:03}")), index);
        let mut counts = BTreeMap::<String, usize>::new();
        let mut recovery = false;
        for step in 0..100 {
            let options = [
                Kind::GroupMixed,
                Kind::UngroupInner,
                Kind::Select,
                Kind::Undo,
                Kind::Redo,
                Kind::Noop,
                Kind::StaleRevision,
                Kind::StaleDocument,
                Kind::StaleSelection,
                Kind::Retired,
                Kind::AncestorOne,
                Kind::BeginPending,
            ];
            let proposed = PREFIX
                .get(step)
                .copied()
                .unwrap_or_else(|| options[rng.random_range(0..options.len())]);
            let mut kind = proposed;
            if step >= PREFIX.len() {
                if f.pending.is_none() && recovery {
                    kind = if f.cursor > 0 {
                        Kind::Undo
                    } else if f.cursor < f.history.len() {
                        Kind::Redo
                    } else {
                        Kind::Noop
                    };
                }
                if f.pending.is_some() {
                    kind = Kind::CancelPending;
                } else if matches!(kind, Kind::GroupMixed) && f.state.phase != Phase::Base
                    || matches!(kind, Kind::UngroupInner) && f.state.phase != Phase::Mixed
                {
                    kind = Kind::Undo;
                    if f.cursor == 0 {
                        kind = Kind::Noop;
                    }
                } else if (matches!(kind, Kind::GroupMixed | Kind::UngroupInner)
                    && f.state.selection != f.desired())
                    || (matches!(kind, Kind::StaleSelection)
                        && !f
                            .state
                            .selection
                            .iter()
                            .any(|t| matches!(t, K::Group { .. })))
                {
                    kind = Kind::Select;
                } else if matches!(kind, Kind::Undo) && f.cursor == 0 {
                    kind = Kind::Noop;
                }
                if step == 99
                    && matches!(
                        kind,
                        Kind::BeginPending
                            | Kind::StaleRevision
                            | Kind::StaleDocument
                            | Kind::StaleSelection
                            | Kind::Retired
                            | Kind::AncestorOne
                    )
                {
                    kind = if f.cursor > 0 { Kind::Undo } else { Kind::Noop };
                }
            }
            f.record(json!({"event":"grammar","step":step,"proposed":proposed,"emitted":kind,"guard":"threefinite phases; typedDrawToken cancelled beforeother commands; Undo never crosses setup"}));
            f.execute(step, kind);
            recovery = matches!(
                kind,
                Kind::StaleRevision
                    | Kind::StaleDocument
                    | Kind::StaleSelection
                    | Kind::Retired
                    | Kind::AncestorOne
                    | Kind::Blocked
            );
            *counts.entry(format!("{kind:?}")).or_default() += 1;
        }
        assert!(f.pending.is_none());
        f.owner
            .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
            .unwrap();
        let receipt = json!({"index":index,"seed":seed,"commands":100,"setup_commands":f.setup,"class_counts":counts,"leaves":f.leaves,"inner":f.i,"outer":f.o,"other":f.p,"final_state":f.state,"final_actual":f.h.editor_snapshot(),"cursor":f.cursor,"history_len":f.history.len(),"old_revision":f.old_revision,"old_epoch":f.old_epoch,"old_document":f.old_document,"resources_before":before_resources});
        for (k, v) in counts {
            *totals.entry(k).or_default() += v;
        }
        let path = f.path.clone();
        drop(f);
        let mut receipt = receipt;
        receipt["resources_after_join_and_drop"] = resources();
        fs::write(
            path.join("receipt.json"),
            serde_json::to_vec_pretty(&receipt).unwrap(),
        )
        .unwrap();
        println!("composition-seed {index:03} commands100");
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
