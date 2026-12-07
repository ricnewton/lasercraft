//! Bounded public object-tree sequences with an independent recursive forest.
//! No production tree projection/planner builds the expected tree or history.
use lasercraft::{
    model::{Document, GroupMember, Shape},
    session::{LiveReply, LiveRequest, NetworkServices, SessionDependencies, SessionHandle},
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
    sync::Arc,
};

const LIMIT: usize = 20;
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Key {
    Shape { id: u64 },
    Group { id: u64 },
}
impl Key {
    fn id(self) -> u64 {
        match self {
            Self::Shape { id } | Self::Group { id } => id,
        }
    }
    fn group(self) -> bool {
        matches!(self, Self::Group { .. })
    }
}
#[derive(Clone, Debug, PartialEq, Serialize)]
struct Node {
    key: Key,
    name: Option<String>,
    rect: Option<[f64; 4]>,
    children: Vec<Node>,
}
type Forest = Vec<Node>;
fn keys(f: &[Node]) -> Vec<Key> {
    f.iter()
        .flat_map(|n| std::iter::once(n.key).chain(keys(&n.children)))
        .collect()
}
fn node(f: &[Node], key: Key) -> &Node {
    for n in f {
        if n.key == key {
            return n;
        }
        if keys(&n.children).contains(&key) {
            return node(&n.children, key);
        }
    }
    panic!("missing ledger key {key:?}")
}
fn node_mut(f: &mut [Node], key: Key) -> &mut Node {
    for n in f {
        if n.key == key {
            return n;
        }
        if keys(&n.children).contains(&key) {
            return node_mut(&mut n.children, key);
        }
    }
    panic!("missing mutable ledger key {key:?}")
}
fn parent(f: &[Node], key: Key, p: Option<u64>) -> Option<Option<u64>> {
    for n in f {
        if n.key == key {
            return Some(p);
        }
        if let Some(found) = parent(&n.children, key, Some(n.key.id())) {
            return Some(found);
        }
    }
    None
}
fn children_mut(f: &mut Forest, p: Option<u64>) -> &mut Forest {
    match p {
        Some(id) => &mut node_mut(f, Key::Group { id }).children,
        None => f,
    }
}
fn children(f: &[Node], p: Option<u64>) -> &[Node] {
    match p {
        Some(id) => &node(f, Key::Group { id }).children,
        None => f,
    }
}
fn take(f: &mut Forest, key: Key) -> Node {
    if let Some(i) = f.iter().position(|n| n.key == key) {
        return f.remove(i);
    }
    for n in f {
        if keys(&n.children).contains(&key) {
            return take(&mut n.children, key);
        }
    }
    panic!("missing removal {key:?}")
}
fn prune_empty(f: &mut Forest) {
    for n in f.iter_mut() {
        prune_empty(&mut n.children);
    }
    f.retain(|n| !n.key.group() || !n.children.is_empty());
}
fn siblings_mut(f: &mut Forest, key: Key) -> &mut Forest {
    let p = parent(f, key, None).unwrap();
    children_mut(f, p)
}
fn leaves(f: &[Node]) -> Vec<(u64, [f64; 4])> {
    f.iter()
        .flat_map(|n| {
            if let Some(rect) = n.rect {
                vec![(n.key.id(), rect)]
            } else {
                leaves(&n.children)
            }
        })
        .collect()
}
fn groups(f: &[Node]) -> BTreeMap<u64, Vec<Key>> {
    let mut result = BTreeMap::new();
    for n in f {
        if n.key.group() {
            assert!(!n.children.is_empty());
            assert!(
                result
                    .insert(n.key.id(), n.children.iter().map(|c| c.key).collect())
                    .is_none()
            );
            result.extend(groups(&n.children));
        }
    }
    result
}
fn names(f: &[Node]) -> BTreeMap<Key, String> {
    let mut result = BTreeMap::new();
    for n in f {
        if let Some(name) = &n.name {
            assert!(result.insert(n.key, name.clone()).is_none());
        }
        result.extend(names(&n.children));
    }
    result
}
fn key(m: GroupMember) -> Key {
    match m {
        GroupMember::Shape { id } => Key::Shape { id },
        GroupMember::Group { id } => Key::Group { id },
    }
}
fn check_document(actual: &Document, expected: &Forest) {
    let expected_keys = keys(expected);
    assert!(expected_keys.len() <= LIMIT);
    assert_eq!(
        expected_keys.iter().copied().collect::<BTreeSet<_>>().len(),
        expected_keys.len()
    );
    let mut actual_leaves = Vec::new();
    let mut seen = BTreeSet::new();
    for s in &actual.shapes {
        match s {
            Shape::Rectangle {
                id,
                x,
                y,
                width,
                height,
                reflection,
                ..
            } => {
                assert!(
                    *id > 0 && seen.insert(Key::Shape { id: *id }),
                    "duplicate actual shape"
                );
                assert!(!reflection.x && !reflection.y);
                actual_leaves.push((*id, [*x, *y, *width, *height]));
            }
            unexpected => panic!("unexpected shape {unexpected:?}"),
        }
    }
    assert_eq!(
        actual_leaves,
        leaves(expected),
        "literal geometry and DFS leaf/root order"
    );
    let mut actual_groups = BTreeMap::new();
    for g in &actual.groups {
        assert!(
            g.id > 0 && seen.insert(Key::Group { id: g.id }),
            "duplicate actual group"
        );
        assert!(!g.members.is_empty());
        assert!(
            actual_groups
                .insert(g.id, g.members.iter().copied().map(key).collect::<Vec<_>>())
                .is_none()
        );
    }
    let mut owners = BTreeMap::new();
    for (&g, members) in &actual_groups {
        for &m in members {
            assert!(seen.contains(&m));
            assert!(owners.insert(m, g).is_none(), "duplicate parent ownership");
        }
    }
    let mut root_order = Vec::new();
    for &(id, _) in &actual_leaves {
        let mut root = Key::Shape { id };
        let mut path = BTreeSet::new();
        while let Some(&p) = owners.get(&root) {
            assert!(path.insert(root), "ownership cycle");
            root = Key::Group { id: p };
        }
        if !root_order.contains(&root) {
            root_order.push(root);
        }
    }
    assert_eq!(
        root_order,
        expected.iter().map(|n| n.key).collect::<Vec<_>>()
    );
    // MUTATION_CONTROL: precise ownership/order must not be replaced by leaf-only checks.
    assert_eq!(
        actual_groups,
        groups(expected),
        "exact independently authored group edges/order"
    );
    assert_eq!(seen, expected_keys.into_iter().collect());
    let mut actual_names = BTreeMap::new();
    for n in &actual.object_names {
        let k = key(n.target);
        assert!(seen.contains(&k));
        assert!(actual_names.insert(k, n.name.clone()).is_none());
    }
    assert_eq!(
        actual_names,
        names(expected),
        "names follow typed identities through history/pruning"
    );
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
            m.revision.checked_sub(1).unwrap()
        } else {
            m.revision
        }),
        discard_document_id: None,
    })
}
fn success(h: &SessionHandle, action: &str, args: Value) -> Value {
    let r = request(h, action, args, false);
    assert!(r.ok, "{action}: {r:?}");
    r.result.unwrap()
}
#[cfg(target_os = "linux")]
fn resources() -> Value {
    json!({"fds":fs::read_dir("/proc/self/fd").unwrap().count(),"threads":fs::read_dir("/proc/self/task").unwrap().count(),"memory":fs::read_to_string("/proc/self/status").unwrap().lines().filter(|l|l.starts_with("VmRSS:")||l.starts_with("VmHWM:")).collect::<Vec<_>>(),"scope":"shared test process observation; no universal leak claim"})
}
#[cfg(not(target_os = "linux"))]
fn resources() -> Value {
    json!({"unavailable": "process counters need Linux /proc"})
}
#[derive(Clone, Debug, Serialize)]
enum Step {
    Add([f64; 4]),
    Group(usize),
    Ungroup(Key),
    Move {
        target: Key,
        parent: Option<u64>,
        before: Option<Key>,
    },
    Reorder {
        target: Key,
        operation: usize,
    },
    Rename {
        target: Key,
        name: String,
    },
    Delete(Key),
    Undo,
    Redo,
    Refuse {
        action: &'static str,
        args: Value,
        stale: bool,
    },
}
const ORDER: [&str; 4] = [
    "bring_to_front",
    "send_to_back",
    "bring_forward",
    "send_backward",
];
impl Step {
    fn wire(&self, f: &Forest) -> (&'static str, Value) {
        match self {
            Self::Add([x, y, w, h]) => ("add_rectangle", json!({"x":x,"y":y,"width":w,"height":h})),
            Self::Group(i) => ("group_targets", json!({"targets":[f[*i].key,f[*i+1].key]})),
            Self::Ungroup(k) => ("ungroup_targets", json!({"targets":[k]})),
            Self::Move {
                target,
                parent,
                before,
            } => (
                "move_objects",
                json!({"targets":[target],"parent_group_id":parent,"before":before}),
            ),
            Self::Reorder { target, operation } => (
                "reorder_targets",
                json!({"targets":[target],"operation":ORDER[*operation]}),
            ),
            Self::Rename { target, name } => {
                ("rename_object", json!({"target":target,"name":name}))
            }
            Self::Delete(k) => ("delete_targets", json!({"targets":[k]})),
            Self::Undo => ("undo", json!({})),
            Self::Redo => ("redo", json!({})),
            Self::Refuse { action, args, .. } => (action, args.clone()),
        }
    }
    fn apply(&self, f: &mut Forest, result: &Value) {
        match self {
            Self::Add(rect) => {
                let id = result["id"].as_u64().unwrap();
                assert!(id > 0 && !keys(f).contains(&Key::Shape { id }));
                f.push(Node {
                    key: Key::Shape { id },
                    name: None,
                    rect: Some(*rect),
                    children: vec![],
                });
            }
            Self::Group(i) => {
                let id = result["group_id"].as_u64().unwrap();
                assert!(id > 0 && !keys(f).contains(&Key::Group { id }));
                let children = f.drain(*i..*i + 2).collect();
                f.insert(
                    *i,
                    Node {
                        key: Key::Group { id },
                        name: None,
                        rect: None,
                        children,
                    },
                );
            }
            Self::Ungroup(k) => {
                let i = f.iter().position(|n| n.key == *k).unwrap();
                let n = f.remove(i);
                f.splice(i..i, n.children);
            }
            Self::Move {
                target,
                parent,
                before,
            } => {
                let n = take(f, *target);
                let destination = children_mut(f, *parent);
                let i = before
                    .map(|k| destination.iter().position(|n| n.key == k).unwrap())
                    .unwrap_or(destination.len());
                destination.insert(i, n);
                prune_empty(f);
            }
            Self::Reorder { target, operation } => {
                let siblings = siblings_mut(f, *target);
                let i = siblings.iter().position(|n| n.key == *target).unwrap();
                let j = match operation {
                    0 => siblings.len() - 1,
                    1 => 0,
                    2 => (i + 1).min(siblings.len() - 1),
                    3 => i.saturating_sub(1),
                    _ => unreachable!(),
                };
                let n = siblings.remove(i);
                siblings.insert(j, n);
            }
            Self::Rename { target, name } => {
                node_mut(f, *target).name = Some(name.trim().to_owned())
            }
            Self::Delete(k) => {
                assert_eq!(parent(f, *k, None), Some(None));
                take(f, *k);
            }
            Self::Undo | Self::Redo | Self::Refuse { .. } => unreachable!(),
        }
    }
}
fn moves(f: &Forest) -> Vec<(Key, Option<u64>)> {
    let all = keys(f);
    let parents = std::iter::once(None)
        .chain(all.iter().filter(|k| k.group()).map(|k| Some(k.id())))
        .collect::<Vec<_>>();
    let mut result = Vec::new();
    for &k in &all {
        let old = parent(f, k, None).unwrap();
        let subtree = keys(&node(f, k).children);
        for &p in &parents {
            if p != old
                && p.is_none_or(|id| {
                    k != Key::Group { id } && !subtree.contains(&Key::Group { id })
                })
            {
                result.push((k, p));
            }
        }
    }
    result
}
const PREFIX: [usize; 29] = [
    0, 0, 0, 0, 1, 1, 5, 5, 3, 4, 7, 8, 9, 11, 2, 15, 6, 10, 5, 7, 8, 12, 7, 12, 10, 8, 7, 5, 8,
];

fn choose(
    f: &Forest,
    rng: &mut StdRng,
    seed: u64,
    step: usize,
    retired: &BTreeSet<u64>,
    recover: bool,
) -> (usize, Step) {
    let all = keys(f);
    let group_keys = all
        .iter()
        .copied()
        .filter(|k| k.group())
        .collect::<Vec<_>>();
    let named = all
        .iter()
        .copied()
        .filter(|k| node(f, *k).name.is_some())
        .collect::<Vec<_>>();
    let roots = f
        .iter()
        .filter(|n| n.key.group())
        .map(|n| n.key)
        .collect::<Vec<_>>();
    let possible_moves = moves(f);
    let retired = retired
        .iter()
        .copied()
        .filter(|id| !group_keys.contains(&Key::Group { id: *id }))
        .collect::<Vec<_>>();
    let mut eligible = vec![7, 8, 11, 13];
    if all.len() < LIMIT {
        eligible.push(0);
    }
    if f.len() >= 2 && all.len() < LIMIT {
        eligible.push(1);
    }
    if !roots.is_empty() {
        eligible.push(2);
    }
    if !possible_moves.is_empty() {
        eligible.push(3);
    }
    if !all.is_empty() {
        eligible.extend([4, 5, 6, 10, 14]);
    }
    if !group_keys.is_empty() {
        eligible.push(9);
    }
    if !named.is_empty() {
        eligible.push(12);
    }
    if !retired.is_empty() {
        eligible.push(15);
    }
    let kind = if step < PREFIX.len() {
        PREFIX[step]
    } else if recover || step == 99 {
        if all.len() < LIMIT { 0 } else { 5 }
    } else {
        eligible[rng.random_range(0..eligible.len())]
    };
    let pick = |items: &[Key], rng: &mut StdRng| items[rng.random_range(0..items.len())];
    let operation = match kind {
        0 => Step::Add([
            rng.random_range(5..150) as f64,
            rng.random_range(5..150) as f64,
            rng.random_range(1..15) as f64,
            rng.random_range(1..15) as f64,
        ]),
        1 => Step::Group(if step < PREFIX.len() {
            0
        } else {
            rng.random_range(0..f.len() - 1)
        }),
        2 => Step::Ungroup(pick(&roots, rng)),
        3 => {
            let (target, p) = if step < PREFIX.len() {
                (
                    leaves(f)
                        .first()
                        .map(|(id, _)| Key::Shape { id: *id })
                        .unwrap(),
                    None,
                )
            } else {
                possible_moves[rng.random_range(0..possible_moves.len())]
            };
            let siblings = children(f, p);
            let before = if step < PREFIX.len() || siblings.is_empty() || rng.random_bool(0.5) {
                None
            } else {
                Some(siblings[rng.random_range(0..siblings.len())].key)
            };
            Step::Move {
                target,
                parent: p,
                before,
            }
        }
        4 => Step::Reorder {
            target: if step < PREFIX.len() {
                f[0].key
            } else {
                pick(&all, rng)
            },
            operation: if step < PREFIX.len() {
                0
            } else {
                rng.random_range(0..4)
            },
        },
        5 => {
            let target = if step == 6 {
                roots[0]
            } else if step == 7 {
                Key::Shape { id: leaves(f)[0].0 }
            } else {
                pick(&all, rng)
            };
            Step::Rename {
                target,
                name: format!("  name-{seed}-{step}-α  "),
            }
        }
        6 => Step::Delete(if step < PREFIX.len() {
            f.last().unwrap().key
        } else {
            f[rng.random_range(0..f.len())].key
        }),
        7 => Step::Undo,
        8 => Step::Redo,
        9 => {
            let target = *group_keys
                .iter()
                .find(|k| keys(&node(f, **k).children).iter().any(|n| n.group()))
                .unwrap_or(&group_keys[0]);
            let descendant = keys(&node(f, target).children)
                .into_iter()
                .find(|k| k.group())
                .unwrap_or(target);
            Step::Refuse {
                action: "move_objects",
                args: json!({"targets":[target],"parent_group_id":descendant.id(),"before":null}),
                stale: false,
            }
        }
        10 => Step::Refuse {
            action: "rename_object",
            args: json!({"target":pick(&all,rng),"name":"bad\nname"}),
            stale: false,
        },
        11 => Step::Refuse {
            action: "rename_object",
            args: json!({"target":all.first().copied().unwrap_or(Key::Shape{id:u64::MAX}),"name":"stale"}),
            stale: true,
        },
        12 => {
            let target = pick(&named, rng);
            Step::Rename {
                target,
                name: format!(" {} ", node(f, target).name.as_ref().unwrap()),
            }
        }
        13 => Step::Refuse {
            action: "rename_object",
            args: json!({"target":{"kind":"shape","id":u64::MAX},"name":"missing"}),
            stale: false,
        },
        14 => {
            let target = pick(&all, rng);
            Step::Refuse {
                action: "move_objects",
                args: json!({"targets":[target],"parent_group_id":parent(f,target,None).unwrap(),"before":target}),
                stale: false,
            }
        }
        15 => Step::Refuse {
            action: "ungroup_targets",
            args: json!({"targets":[{"kind":"group","id":retired[0]}]}),
            stale: false,
        },
        _ => unreachable!(),
    };
    (kind, operation)
}
#[test]
fn ownership_oracle_rejects_valid_reparenting_that_preserves_flat_leaf_order() {
    let h_owner = session(&fonts());
    let h = h_owner.client();
    let mut f = Forest::new();
    for x in [10., 30., 50., 70.] {
        let op = Step::Add([x, 10., 5., 5.]);
        let (a, v) = op.wire(&f);
        let r = success(&h, a, v);
        op.apply(&mut f, &r);
    }
    for i in [0, 1] {
        let op = Step::Group(i);
        let (a, v) = op.wire(&f);
        let r = success(&h, a, v);
        op.apply(&mut f, &r);
    }
    check_document(&h.document(), &f);
    let mut forged = h.document();
    let left = f[0].key.id();
    let right = f[1].key.id();
    let moved = forged
        .groups
        .iter_mut()
        .find(|g| g.id == right)
        .unwrap()
        .members
        .remove(0);
    forged
        .groups
        .iter_mut()
        .find(|g| g.id == left)
        .unwrap()
        .members
        .push(moved);
    // This remains a valid forest and keeps the same flat shape order/geometry.
    forged.validate().unwrap();
    assert!(
        std::panic::catch_unwind(|| check_document(&forged, &f)).is_err(),
        "oracle accepted wrong ownership with unchanged flat leaves"
    );
    h_owner
        .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
        .unwrap();
}
#[test]
fn seeded_object_tree_history_sequences() {
    let count: u64 = std::env::var("LASERCRAFT_OBJECT_TREE_SEQUENCE_SEEDS")
        .map(|v| v.parse().unwrap())
        .unwrap_or(1);
    let start: u64 = std::env::var("LASERCRAFT_OBJECT_TREE_SEQUENCE_START_SEED")
        .map(|v| v.parse().unwrap())
        .unwrap_or(0);
    assert!(count > 0 && count <= 100 && start + count <= 100);
    let root = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/reliability"))
        .join("object-tree-sequences")
        .join(format!("batch-{:032x}", rand::random::<u128>()));
    fs::create_dir_all(&root).unwrap();
    let before = resources();
    let fonts = fonts();
    let manifest = json!({"seeds":count,"start_seed":start,"operations_per_seed":100,"node_limit":LIMIT,"source_sha256":format!("{:x}",Sha256::digest(include_bytes!("object_tree_sequences.rs"))),"lock_sha256":format!("{:x}",Sha256::digest(include_bytes!("../../../Cargo.lock"))),"controller_sha256":format!("{:x}",Sha256::digest(include_bytes!("../../../src/controller.rs"))),"layer_ordering_sha256":format!("{:x}",Sha256::digest(include_bytes!("../../../crates/model/src/layer_ordering.rs"))),"session_sha256":format!("{:x}",Sha256::digest(include_bytes!("../../../src/session.rs"))),"scope":"single-sheet rectangle forest; root-adjacent group/nest, root ungroup/delete, single-node move/reorder, names/history; no settings/visibility/clipboard/persistence/GUI/transport proof","before":before});
    fs::write(
        root.join("manifest.json"),
        serde_json::to_vec_pretty(&manifest).unwrap(),
    )
    .unwrap();
    eprintln!("Object tree sequence batch: {}", root.display());
    for seed in start..start + count {
        let path = root.join(format!("seed-{seed:03}.jsonl"));
        let mut trace = File::create(path).unwrap();
        let h_owner = session(&fonts);
        let h = h_owner.client();
        let mut rng = StdRng::seed_from_u64(seed);
        let mut history = vec![Forest::new()];
        let mut cursor = 0;
        let mut retired = BTreeSet::new();
        let mut recovery = false;
        writeln!(trace,"{}",json!({"seed":seed,"operations":100,"before":resources(),"generator":"StdRng frozen Cargo.lock; first29operations forced"})).unwrap();
        for index in 0..100 {
            let old = history[cursor].clone();
            let (kind, step) = choose(&old, &mut rng, seed, index, &retired, recovery);
            let (action, args) = step.wire(&old);
            let metadata = h.metadata();
            writeln!(trace,"{}",json!({"seed":seed,"step":index,"phase":"before","kind":kind,"operation":step,"action":action,"arguments":args,"expected":old,"history_cursor":cursor,"recovery_of_previous_refusal":recovery})).unwrap();
            trace.flush().unwrap();
            let stale = matches!(step, Step::Refuse { stale: true, .. });
            let reply = request(&h, action, args, stale);
            let mut next = old.clone();
            let changed;
            match &step {
                Step::Refuse { .. } => {
                    assert!(!reply.ok, "{step:?}: {reply:?}");
                    assert_eq!(
                        reply.code.as_deref(),
                        Some(if stale {
                            "stale_revision"
                        } else {
                            "validation_error"
                        })
                    );
                    assert_eq!(json!(reply.session), json!(metadata));
                    assert_eq!(json!(h.metadata()), json!(metadata));
                    changed = false;
                    recovery = true;
                }
                Step::Undo => {
                    assert!(reply.ok, "{reply:?}");
                    changed = cursor > 0;
                    assert_eq!(reply.result.as_ref().unwrap()["changed"], changed);
                    cursor = cursor.saturating_sub(1);
                    recovery = false;
                }
                Step::Redo => {
                    assert!(reply.ok, "{reply:?}");
                    changed = cursor + 1 < history.len();
                    assert_eq!(reply.result.as_ref().unwrap()["changed"], changed);
                    if changed {
                        cursor += 1;
                    }
                    recovery = false;
                }
                _ => {
                    assert!(reply.ok, "{step:?}: {reply:?}");
                    step.apply(&mut next, reply.result.as_ref().unwrap());
                    changed = next != old;
                    if matches!(
                        step,
                        Step::Move { .. }
                            | Step::Reorder { .. }
                            | Step::Rename { .. }
                            | Step::Delete(_)
                    ) {
                        assert_eq!(
                            reply.result.as_ref().unwrap()["changed"],
                            changed,
                            "{step:?}"
                        );
                    }
                    if changed {
                        history.truncate(cursor + 1);
                        history.push(next);
                        cursor += 1;
                    }
                    recovery = false;
                }
            }
            let expected = &history[cursor];
            for g in groups(&old).keys() {
                if !groups(expected).contains_key(g) {
                    retired.insert(*g);
                }
            }
            let actual = h.document();
            writeln!(trace,"{}",json!({"seed":seed,"step":index,"phase":"observed","ok":reply.ok,"code":reply.code,"actual_shapes":actual.shapes,"actual_groups":actual.groups,"actual_names":actual.object_names})).unwrap();
            trace.flush().unwrap();
            check_document(&actual, expected);
            let after = h.metadata();
            assert_eq!(after.can_undo, cursor > 0);
            assert_eq!(after.can_redo, cursor + 1 < history.len());
            assert_eq!(after.revision, metadata.revision + u64::from(changed));
            writeln!(trace,"{}",json!({"seed":seed,"step":index,"kind":kind,"result":"passed","changed":changed,"expected":expected,"history_cursor":cursor,"history_len":history.len(),"node_count":keys(expected).len(),"group_count":groups(expected).len(),"named_count":names(expected).len()})).unwrap();
            trace.flush().unwrap();
        }
        h_owner
            .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
            .unwrap();
        drop(h);
        drop(h_owner);
        writeln!(
            trace,
            "{}",
            json!({"seed":seed,"result":"complete","after":resources()})
        )
        .unwrap();
    }
    fs::write(
        root.join("after.json"),
        serde_json::to_vec_pretty(&resources()).unwrap(),
    )
    .unwrap();
}
