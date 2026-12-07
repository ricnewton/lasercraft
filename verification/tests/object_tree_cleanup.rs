//! Literal public Session cleanup transitions; no production reducer authors expectations.
use lasercraft::{
    model::{Document, GroupMember, Shape, ShapeGroup},
    session::{
        LiveReply, LiveRequest, NetworkServices, SessionDependencies, SessionHandle,
        SessionMetadata,
    },
    text::FontRegistry,
};
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::PathBuf,
};
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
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
fn key(m: GroupMember) -> K {
    match m {
        GroupMember::Shape { id } => s(id),
        GroupMember::Group { id } => g(id),
    }
}
#[derive(Clone, Debug, Serialize)]
struct Expected {
    leaves: Vec<(u64, [f64; 4])>,
    groups: BTreeMap<u64, Vec<K>>,
    names: Vec<(K, String)>,
}
fn oracle(d: &Document, e: &Expected) {
    let mut leaves = Vec::new();
    let mut leaf_ids = BTreeSet::new();
    for shape in &d.shapes {
        match shape {
            Shape::Rectangle {
                id,
                x,
                y,
                width,
                height,
                reflection,
                corners: _,
                transform,
            } => {
                assert!(transform.is_identity());
                assert!(*id > 0 && leaf_ids.insert(*id));
                assert!(!reflection.x && !reflection.y);
                leaves.push((*id, [*x, *y, *width, *height]));
            }
            other => panic!("unexpected shape {other:?}"),
        }
    }
    assert_eq!(leaves, e.leaves, "literal encounter order and geometry");
    let mut actual_groups = BTreeMap::new();
    let mut parents = BTreeSet::new();
    for group in &d.groups {
        assert!(group.id > 0 && !group.members.is_empty());
        let children = group.members.iter().copied().map(key).collect::<Vec<_>>();
        for child in &children {
            assert!(parents.insert(*child), "duplicate parent");
        }
        assert!(actual_groups.insert(group.id, children).is_none());
    }
    // MUTATION_CONTROL: cleanup must remove the exact obsolete wrappers.
    assert_eq!(
        actual_groups, e.groups,
        "literal cleanup ownership/order/universe"
    );
    let mut actual_names = BTreeMap::new();
    for entry in &d.object_names {
        assert!(
            actual_names
                .insert(key(entry.target), entry.name.clone())
                .is_none()
        );
    }
    assert_eq!(
        actual_names,
        e.names.iter().cloned().collect(),
        "exact typed names and orphan pruning"
    );
    let bindings = d
        .processing_settings
        .iter()
        .map(|v| v.shape_id)
        .collect::<BTreeSet<_>>();
    assert_eq!(bindings, leaf_ids);
    assert_eq!(bindings.len(), d.processing_settings.len());
}
struct F {
    owner: lasercraft::session::SessionOwner,
    h: SessionHandle,
    out: PathBuf,
    coords: BTreeMap<u64, [f64; 4]>,
    names: BTreeMap<K, String>,
    records: usize,
    closed: bool,
}
impl F {
    fn new() -> Self {
        let root = std::env::var_os("CARGO_TARGET_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/reliability")
            });
        let out = root.join(format!("object-cleanup-{:016x}", rand::random::<u64>()));
        fs::create_dir_all(&root).unwrap();
        fs::create_dir(&out).unwrap();
        let h_owner =
            lasercraft::session::SessionOwner::new_with_dependencies(SessionDependencies {
                device: lasercraft::device::DeviceOwner::new(None),
                fonts: FontRegistry::bundled(),
                network_services: NetworkServices::Disabled,
            })
            .unwrap();
        let h = h_owner.client();
        eprintln!(
            "cleanup_source_binding={}",
            json!({"test":std::thread::current().name(),"source_sha256":format!("{:x}",Sha256::digest(include_bytes!("object_tree_cleanup.rs"))),"controller_sha256":format!("{:x}",Sha256::digest(include_bytes!("../../src/controller.rs"))),"composition_sha256":format!("{:x}",Sha256::digest(include_bytes!("../../crates/model/src/composition.rs"))),"layer_ordering_sha256":format!("{:x}",Sha256::digest(include_bytes!("../../crates/model/src/layer_ordering.rs"))),"session_sha256":format!("{:x}",Sha256::digest(include_bytes!("../../src/session.rs"))),"lock_sha256":format!("{:x}",Sha256::digest(include_bytes!("../../Cargo.lock"))),"output":out,"scope":"literal cleanup/history regression; no transport or GUI"})
        );
        Self {
            owner: h_owner,
            h,
            out,
            coords: BTreeMap::new(),
            names: BTreeMap::new(),
            records: 0,
            closed: false,
        }
    }
    fn reply(&self, action: &str, args: Value) -> LiveReply {
        let m = self.h.metadata();
        self.h.request(LiveRequest {
            action: action.into(),
            arguments: args,
            expected_document_id: Some(m.document_id),
            expected_revision: Some(m.revision),
            discard_document_id: None,
        })
    }
    fn call(&self, action: &str, args: Value) -> Value {
        let r = self.reply(action, args);
        assert!(r.ok, "{action}: {r:?}");
        r.result.unwrap()
    }
    fn add(&mut self, x: f64) -> u64 {
        let rect = [x, 20., 5., 6.];
        let id = self.call("add_rectangle", json!({"x":x,"y":20,"width":5,"height":6}))["id"]
            .as_u64()
            .unwrap();
        assert!(self.coords.insert(id, rect).is_none());
        id
    }
    fn group(&self, targets: &[K]) -> u64 {
        self.call("group_targets", json!({"targets":targets}))["group_id"]
            .as_u64()
            .unwrap()
    }
    fn name(&mut self, target: K, name: &str) {
        assert_eq!(
            self.call("rename_object", json!({"target":target,"name":name}))["changed"],
            true
        );
        self.names.insert(target, name.trim().into());
    }
    fn expected(&self, order: &[u64], groups: &[(u64, Vec<K>)]) -> Expected {
        let members: BTreeMap<_, _> = groups.iter().cloned().collect();
        assert_eq!(members.len(), groups.len());
        let allowed = order
            .iter()
            .copied()
            .map(s)
            .chain(members.keys().copied().map(g))
            .collect::<BTreeSet<_>>();
        Expected {
            leaves: order.iter().map(|id| (*id, self.coords[id])).collect(),
            groups: members,
            names: self
                .names
                .iter()
                .filter(|(key, _)| allowed.contains(key))
                .map(|(k, v)| (*k, v.clone()))
                .collect(),
        }
    }
    fn check(&mut self, label: &str, e: &Expected) {
        let d = self.h.document();
        fs::write(
            self.out.join(format!("{:02}-{label}.json", self.records)),
            serde_json::to_vec_pretty(
                &json!({"label":label,"expected":e,"observed":d,"session":self.h.metadata()}),
            )
            .unwrap(),
        )
        .unwrap();
        self.records += 1;
        oracle(&d, e);
    }
    fn history(
        &mut self,
        label: &str,
        before_metadata: SessionMetadata,
        before: &Expected,
        after: &Expected,
    ) {
        let m = self.h.metadata();
        assert_eq!(m.revision, before_metadata.revision + 1);
        assert_eq!(m.document_id, before_metadata.document_id);
        self.check(label, after);
        assert_eq!(self.call("undo", json!({}))["changed"], true);
        assert!(self.h.metadata().can_redo);
        self.check(&format!("{label}-undo"), before);
        assert_eq!(self.call("redo", json!({}))["changed"], true);
        assert!(!self.h.metadata().can_redo);
        self.check(&format!("{label}-redo"), after);
    }
    fn edit(
        &mut self,
        label: &str,
        action: &str,
        args: Value,
        before: &Expected,
        after: &Expected,
    ) {
        self.check(&format!("{label}-before"), before);
        let m = self.h.metadata();
        self.call(action, args);
        self.history(label, m, before, after);
    }
    fn refusal(&mut self, label: &str, action: &str, args: Value, e: &Expected) {
        let m = self.h.metadata();
        let r = self.reply(action, args);
        assert!(!r.ok);
        assert_eq!(r.code.as_deref(), Some("validation_error"));
        assert_eq!(json!(r.session), json!(m));
        assert_eq!(json!(self.h.metadata()), json!(m));
        self.check(label, e);
    }
    fn finish(mut self) {
        self.owner
            .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
            .unwrap();
        fs::write(
            self.out.join("cleanup.json"),
            json!({"joined":true,"records":self.records}).to_string(),
        )
        .unwrap();
        self.closed = true;
    }
}
impl Drop for F {
    fn drop(&mut self) {
        if !self.closed {
            let _ = self.owner.shutdown(lasercraft::session::SHUTDOWN_LIMIT);
        }
    }
}
#[derive(Clone, Copy)]
struct Ids {
    a: u64,
    b: u64,
    c: u64,
    d: u64,
    e: u64,
    i: u64,
    m: u64,
    o: u64,
    w: u64,
}
fn hierarchy() -> (F, Ids) {
    let mut f = F::new();
    let a = f.add(10.);
    let b = f.add(30.);
    let c = f.add(50.);
    let d = f.add(70.);
    let e = f.add(90.);
    let i = f.group(&[s(a), s(b)]);
    let m = f.group(&[g(i), s(c)]);
    let o = f.group(&[g(m), s(d)]);
    let w = f.group(&[g(o), s(e)]);
    f.call(
        "move_objects",
        json!({"targets":[s(e)],"parent_group_id":null,"before":null}),
    );
    for (key, name) in [
        (s(a), "A"),
        (s(b), "B"),
        (s(c), "C"),
        (s(d), "D"),
        (s(e), "E"),
        (g(i), "inner"),
        (g(m), "middle"),
        (g(o), "outer"),
        (g(w), "wrapper"),
    ] {
        f.name(key, name);
    }
    let ids = Ids {
        a,
        b,
        c,
        d,
        e,
        i,
        m,
        o,
        w,
    };
    (f, ids)
}
fn initial(f: &F, k: Ids) -> Expected {
    f.expected(
        &[k.a, k.b, k.c, k.d, k.e],
        &[
            (k.i, vec![s(k.a), s(k.b)]),
            (k.m, vec![g(k.i), s(k.c)]),
            (k.o, vec![g(k.m), s(k.d)]),
            (k.w, vec![g(k.o)]),
        ],
    )
}
fn after_cd(f: &F, k: Ids) -> Expected {
    f.expected(
        &[k.a, k.b, k.e],
        &[(k.i, vec![s(k.a), s(k.b)]), (k.w, vec![g(k.i)])],
    )
}
#[test]
fn grouped_leaf_delete_cascades_new_singletons_preserves_old_unary_then_prunes_empty() {
    let (mut f, k) = hierarchy();
    let before = initial(&f, k);
    let cd = after_cd(&f, k);
    f.edit(
        "delete-C-D",
        "delete_targets",
        json!({"targets":[s(k.c),s(k.d)]}),
        &before,
        &cd,
    );
    f.refusal(
        "retired-middle-refusal",
        "ungroup_targets",
        json!({"targets":[g(k.m)]}),
        &cd,
    );
    let prior = cd.clone();
    let metadata = f.h.metadata();
    f.name(s(k.e), "E continued");
    let renamed = after_cd(&f, k);
    f.history("next-rename", metadata, &prior, &renamed);
    let b = f.expected(&[k.a, k.e], &[(k.w, vec![s(k.a)])]);
    f.edit(
        "delete-B",
        "delete_targets",
        json!({"targets":[s(k.b)]}),
        &renamed,
        &b,
    );
    let a = f.expected(&[k.e], &[]);
    f.edit(
        "delete-A",
        "delete_targets",
        json!({"targets":[s(k.a)]}),
        &b,
        &a,
    );
    f.refusal(
        "deleted-leaf-refusal",
        "delete_targets",
        json!({"targets":[s(k.b)]}),
        &a,
    );
    let m = f.h.metadata();
    let previous = a.clone();
    f.name(s(k.e), "E next");
    let next = f.expected(&[k.e], &[]);
    f.history("next-after-leaf-refusal", m, &previous, &next);
    f.finish();
}
#[test]
fn nested_ungroup_promotes_only_immediate_children_and_preserves_parent_names_and_redo() {
    let (mut f, k) = hierarchy();
    let before = initial(&f, k);
    let middle = f.expected(
        &[k.a, k.b, k.c, k.d, k.e],
        &[
            (k.i, vec![s(k.a), s(k.b)]),
            (k.o, vec![g(k.i), s(k.c), s(k.d)]),
            (k.w, vec![g(k.o)]),
        ],
    );
    f.edit(
        "ungroup-middle",
        "ungroup_targets",
        json!({"targets":[g(k.m)]}),
        &before,
        &middle,
    );
    let inner = f.expected(
        &[k.a, k.b, k.c, k.d, k.e],
        &[
            (k.o, vec![s(k.a), s(k.b), s(k.c), s(k.d)]),
            (k.w, vec![g(k.o)]),
        ],
    );
    f.edit(
        "ungroup-inner",
        "ungroup_targets",
        json!({"targets":[g(k.i)]}),
        &middle,
        &inner,
    );
    assert_eq!(f.call("undo", json!({}))["changed"], true);
    f.check("inner-undo-again", &middle);
    assert!(f.h.metadata().can_redo);
    f.refusal(
        "already-ungrouped-middle",
        "ungroup_targets",
        json!({"targets":[g(k.m)]}),
        &middle,
    );
    assert!(f.h.metadata().can_redo);
    let meta = f.h.metadata();
    assert_eq!(
        f.call("rename_object", json!({"target":s(k.a),"name":" A "}))["changed"],
        false
    );
    assert_eq!(json!(f.h.metadata()), json!(meta));
    assert_eq!(f.call("redo", json!({}))["changed"], true);
    f.check("redo-after-refusal-and-noop", &inner);
    assert_eq!(f.call("undo", json!({}))["changed"], true);
    let before_branch = middle.clone();
    let m = f.h.metadata();
    f.name(s(k.d), "D branch");
    let branch = f.expected(
        &[k.a, k.b, k.c, k.d, k.e],
        &[
            (k.i, vec![s(k.a), s(k.b)]),
            (k.o, vec![g(k.i), s(k.c), s(k.d)]),
            (k.w, vec![g(k.o)]),
        ],
    );
    f.check("changed-history-branch", &branch);
    assert_eq!(f.h.metadata().revision, m.revision + 1);
    assert_eq!(f.call("redo", json!({}))["changed"], false);
    f.check("redo-retired-by-branch", &branch);
    f.history("branch-roundtrip", m, &before_branch, &branch);
    f.finish();
}
#[test]
fn nonadjacent_root_grouping_keeps_encounter_order_at_last_selected_position() {
    let mut f = F::new();
    let a = f.add(10.);
    let b = f.add(30.);
    let c = f.add(50.);
    let d = f.add(70.);
    let e = f.add(90.);
    f.name(s(a), "A");
    f.name(s(c), "C");
    let flat = f.expected(&[a, b, c, d, e], &[]);
    let m = f.h.metadata();
    let ac = f.group(&[s(c), s(a)]);
    f.name(g(ac), "AC");
    // Name is a separate edit; first prove grouping before its name history.
    assert_eq!(f.call("undo", json!({}))["changed"], true);
    let grouped = f.expected(&[b, a, c, d, e], &[(ac, vec![s(a), s(c)])]);
    let mut unnamed = grouped.clone();
    unnamed.names.retain(|(key, _)| *key != g(ac));
    f.check("nonadjacent-group", &unnamed);
    assert_eq!(f.call("undo", json!({}))["changed"], true);
    f.check("nonadjacent-group-undo", &flat);
    assert_eq!(f.call("redo", json!({}))["changed"], true);
    f.check("nonadjacent-group-redo", &unnamed);
    assert_eq!(f.call("redo", json!({}))["changed"], true);
    f.check("nonadjacent-name-redo", &grouped);
    assert!(f.h.metadata().revision > m.revision);
    let m = f.h.metadata();
    let outer = f.group(&[s(e), g(ac)]);
    let nested = f.expected(
        &[b, d, a, c, e],
        &[(ac, vec![s(a), s(c)]), (outer, vec![g(ac), s(e)])],
    );
    f.history("nonadjacent-nested-group", m, &grouped, &nested);
    let promoted = f.expected(&[b, d, a, c, e], &[(outer, vec![s(a), s(c), s(e)])]);
    f.edit(
        "nested-ungroup-AC",
        "ungroup_targets",
        json!({"targets":[g(ac)]}),
        &nested,
        &promoted,
    );
    f.refusal(
        "retired-AC-refusal",
        "ungroup_targets",
        json!({"targets":[g(ac)]}),
        &promoted,
    );
    let previous = promoted.clone();
    let m = f.h.metadata();
    f.name(s(e), "E recovery");
    let after = f.expected(&[b, d, a, c, e], &[(outer, vec![s(a), s(c), s(e)])]);
    f.history("next-valid-edit", m, &previous, &after);
    f.finish();
}
#[test]
fn cleanup_oracle_rejects_valid_zombie_wrapper_with_identical_leaves() {
    let (mut f, k) = hierarchy();
    f.call("delete_targets", json!({"targets":[s(k.c),s(k.d)]}));
    let expected = after_cd(&f, k);
    f.check("valid-post-delete", &expected);
    let mut forged = f.h.document();
    forged
        .groups
        .iter_mut()
        .find(|group| group.id == k.w)
        .unwrap()
        .members = vec![GroupMember::Group { id: k.m }];
    forged.groups.push(ShapeGroup {
        id: k.m,
        members: vec![GroupMember::Group { id: k.i }],
    });
    forged.validate().unwrap();
    fs::write(
        f.out.join("valid-zombie-wrapper.json"),
        serde_json::to_vec_pretty(&forged).unwrap(),
    )
    .unwrap();
    assert!(
        std::panic::catch_unwind(|| oracle(&forged, &expected)).is_err(),
        "oracle accepted obsolete cleanup wrapper with unchanged leaves"
    );
    f.check("real-session-unchanged", &expected);
    f.finish();
}

#[test]
fn deleting_grouped_leaves_revisits_an_older_unary_parent_after_its_child_becomes_empty() {
    let mut f = F::new();
    let a = f.add(10.);
    let b = f.add(30.);
    let c = f.add(50.);
    let parent = f.group(&[s(a), s(b), s(c)]);
    let child = f.group(&[s(a), s(b)]);
    f.call(
        "move_objects",
        json!({"targets":[s(c)],"parent_group_id":null,"before":null}),
    );
    for (key, name) in [
        (s(a), "A"),
        (s(b), "B"),
        (s(c), "C"),
        (g(parent), "older parent"),
        (g(child), "younger child"),
    ] {
        f.name(key, name);
    }
    // This public setup deliberately puts the ancestor first in storage. The
    // expected tree below is literal; storage order is only a cleanup boundary.
    assert_eq!(
        f.h.document()
            .groups
            .iter()
            .map(|g| g.id)
            .collect::<Vec<_>>(),
        vec![parent, child]
    );
    let before = f.expected(
        &[a, b, c],
        &[(parent, vec![g(child)]), (child, vec![s(a), s(b)])],
    );
    let after = f.expected(&[c], &[]);
    f.edit(
        "delete-A-B-fixed-point",
        "delete_targets",
        json!({"targets":[s(a),s(b)]}),
        &before,
        &after,
    );
    f.refusal(
        "empty-ancestor-retired",
        "ungroup_targets",
        json!({"targets":[g(parent)]}),
        &after,
    );
    let metadata = f.h.metadata();
    f.name(s(c), "C recovery");
    let renamed = f.expected(&[c], &[]);
    f.history("next-after-empty-chain", metadata, &after, &renamed);
    f.finish();
}
