//! Finite local processing actions after actual foreground-owner destruction.
//! No OS clipboard, provider/network, device execution or native UI claim.
use lasercraft::{
    Controller,
    composition::SelectionTarget,
    device::DeviceOwner,
    material_context::{FillSettings, VectorOperation},
    model::ProcessSettings,
    output::OutputScope,
    session::{LiveRequest, NetworkServices, SessionDependencies, SessionHandle, SessionOwner},
    text::FontRegistry,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, fs, path::PathBuf};

const ROUTES: [&str; 24] = [
    "set_vector_operation",
    "set_targets_vector_operation",
    "set_fill_settings",
    "patch_targets_fill_settings",
    "set_object_state",
    "set_engrave_settings",
    "common_engrave_settings",
    "targets_processing_settings",
    "targets_output_state",
    "set_targets_output",
    "set_targets_processing_mode",
    "set_targets_process_settings",
    "patch_targets_process_settings",
    "copy_processing_settings",
    "paste_processing_settings",
    "set_planning_keys",
    "set_processing_ordering",
    "group_processing_settings",
    "set_group_processing_mode",
    "set_group_process_settings",
    "set_score_settings",
    "processing_settings",
    "set_processing_mode",
    "set_process_settings",
];
struct Fixture {
    h: SessionHandle,
    root: PathBuf,
    seen: BTreeSet<String>,
    trace: Vec<Value>,
    a: u64,
    b: u64,
    bitmap: u64,
    group: u64,
}
impl Fixture {
    fn new() -> Self {
        let fonts = FontRegistry::bundled();
        let mut c = Controller::with_fonts(fonts.clone());
        let a = c.add_rectangle(20., 30., 7., 9.).unwrap();
        let b = c.add_rectangle(70., 80., 11., 13.).unwrap();
        let group = c
            .group_targets(&[
                SelectionTarget::Shape { id: a },
                SelectionTarget::Shape { id: b },
            ])
            .unwrap()
            .group_id;
        c.import_bitmap(
            include_bytes!(
                "../../tests/fixtures/specs/draft/fixtures/UI-019/opaque-asymmetric.png"
            ),
            lasercraft::raster::BitmapImportOptions {
                width_mm: Some(10.),
            },
        )
        .unwrap();
        let bitmap = c.document().shapes.last().unwrap().id();
        let root = std::env::var_os("CARGO_TARGET_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/reliability")
            })
            .join("processing-owner-drop")
            .join(format!("{:032x}", rand::random::<u128>()));
        fs::create_dir_all(&root).unwrap();
        let source = root.join("authored.lcraft");
        fs::write(&source, c.project_bytes().unwrap()).unwrap();
        let owner = SessionOwner::new_with_dependencies(SessionDependencies {
            device: DeviceOwner::new(None),
            fonts,
            network_services: NetworkServices::Disabled,
        })
        .unwrap();
        let h = owner.client();
        h.open_file(source.to_str().unwrap(), false).unwrap();
        let before = h.editor_snapshot();
        drop(owner);
        assert_eq!(h.editor_snapshot(), before);
        eprintln!("Processing owner-drop evidence: {}", root.display());
        Self {
            h,
            root,
            seen: BTreeSet::new(),
            trace: Vec::new(),
            a,
            b,
            bitmap,
            group,
        }
    }
    fn request(&self, action: &str, args: Value) -> LiveRequest {
        let m = self.h.metadata();
        LiveRequest {
            action: action.into(),
            arguments: args,
            expected_document_id: Some(m.document_id),
            expected_revision: Some(m.revision),
            discard_document_id: None,
        }
    }
    fn call(&mut self, action: &str, args: Value) -> Value {
        let request = self.request(action, args);
        let snapshot = self.h.editor_snapshot();
        let mut stale = request.clone();
        stale.expected_revision = Some(snapshot.2.revision + 1);
        let refused = self.h.request(stale);
        let current_query = matches!(
            action,
            "common_engrave_settings"
                | "targets_processing_settings"
                | "targets_output_state"
                | "group_processing_settings"
                | "processing_settings"
        );
        if current_query {
            assert!(
                refused.ok,
                "current-value query has no captured revision authority: {action}"
            );
        } else {
            assert!(!refused.ok, "{action}: stale envelope accepted");
            assert_eq!(refused.code.as_deref(), Some("stale_revision"), "{action}");
        }
        assert_eq!(
            self.h.editor_snapshot(),
            snapshot,
            "{action}: stale-envelope probe changed editor"
        );
        let accepted = self.h.request(request.clone());
        self.trace
            .push(json!({"action":action,"request":request,"stale_envelope_reply":refused,"accepted":accepted}));
        fs::write(
            self.root.join("trace.json"),
            serde_json::to_vec_pretty(&self.trace).unwrap(),
        )
        .unwrap();
        assert!(accepted.ok, "{action}: {accepted:?}");
        if current_query {
            assert_eq!(
                accepted.result, refused.result,
                "{action}: current query changed with ignored envelope"
            );
        }

        if ROUTES.contains(&action) {
            self.seen.insert(action.into());
        }
        accepted.result.unwrap()
    }
    fn edit(&mut self, action: &str, args: Value) -> Value {
        let before = self.h.document();
        let r = self.call(action, args);
        assert_eq!(r["changed"], true, "{action}");
        let after = self.h.document();
        assert_ne!(after, before, "{action}");
        assert!(self.h.undo());
        assert_eq!(self.h.document(), before, "{action}: Undo");
        assert!(self.h.redo());
        assert_eq!(self.h.document(), after, "{action}: Redo");
        r
    }
    fn query(&mut self, action: &str, args: Value) -> Value {
        let before = self.h.editor_snapshot();
        let r = self.call(action, args);
        assert_eq!(
            self.h.editor_snapshot(),
            before,
            "{action}: query changed editor"
        );
        r
    }
    fn select(&mut self, ids: &[u64]) -> Value {
        let targets = json!(
            ids.iter()
                .map(|id| SelectionTarget::Shape { id: *id })
                .collect::<Vec<_>>()
        );
        let r = self.h.request(self.request(
            "select_targets",
            json!({"targets":targets,"change":"replace"}),
        ));
        assert!(r.ok, "{r:?}");
        targets
    }
    fn epoch(&self) -> u64 {
        self.h.editor_snapshot().1.selection_epoch
    }
    fn profile(&self, id: u64, op: VectorOperation, score: ProcessSettings, cut: ProcessSettings) {
        let d = self.h.document();
        let p = d.vector_assignment(id).unwrap();
        assert_eq!(p.active_operation, op);
        assert_eq!(p.score.settings, score);
        assert_eq!(p.cut.settings, cut);
    }
}
fn settings(p: f64, s: f64, n: u8) -> ProcessSettings {
    ProcessSettings {
        power_percent: p,
        speed_mm_s: s,
        passes: n,
        cut_options: Default::default(),
    }
}
#[test]
fn surviving_local_client_executes_all_processing_routes_after_owner_drop() {
    let mut f = Fixture::new();
    let a = f.a;
    let b = f.b;
    let bitmap = f.bitmap;
    let group = f.group;
    let geometry =
        f.h.document()
            .shapes
            .iter()
            .map(|s| (s.id(), s.bounds()))
            .collect::<Vec<_>>();
    f.select(&[a]);
    f.edit(
        "set_vector_operation",
        json!({"shape_id":a,"operation":"fill","expected_selection_epoch":f.epoch()}),
    );
    assert_eq!(
        f.h.document()
            .vector_assignment(a)
            .unwrap()
            .active_operation,
        VectorOperation::Fill
    );
    let fill = FillSettings {
        power_percent: 11.,
        speed_mm_s: 22.,
        passes: 2,
        ..Default::default()
    };
    f.edit(
        "set_fill_settings",
        json!({"shape_id":a,"settings":fill,"expected_selection_epoch":f.epoch()}),
    );
    assert_eq!(
        f.h.document().vector_assignment(a).unwrap().fill.settings,
        fill
    );
    let targets = f.select(&[a, b]);
    f.edit(
        "set_targets_vector_operation",
        json!({"targets":targets,"operation":"fill","expected_selection_epoch":f.epoch()}),
    );
    for id in [a, b] {
        assert_eq!(
            f.h.document()
                .vector_assignment(id)
                .unwrap()
                .active_operation,
            VectorOperation::Fill
        );
    }
    let targets = f.select(&[a, b]);
    f.edit("patch_targets_fill_settings",json!({"targets":targets,"patch":{"power_percent":35.},"expected_selection_epoch":f.epoch()}));
    for id in [a, b] {
        assert_eq!(
            f.h.document()
                .vector_assignment(id)
                .unwrap()
                .fill
                .settings
                .power_percent,
            35.
        );
    }
    assert_eq!(
        f.h.document()
            .vector_assignment(a)
            .unwrap()
            .fill
            .settings
            .speed_mm_s,
        22.
    );
    f.call("set_object_state", json!({"targets":targets,"hidden":true}));
    assert_eq!(f.h.document().hidden_shape_ids, vec![a, b]);
    f.call(
        "set_object_state",
        json!({"targets":targets,"hidden":false}),
    );
    assert!(f.h.document().hidden_shape_ids.is_empty());
    let raster = f.select(&[bitmap]);
    let engrave = json!({"power_percent":12.,"speed_mm_s":85.,"passes":2,"density_lines_cm":60,"mode":"grayscale","adjust":{"brightness":0.,"contrast":0.,"gamma":1.,"invert":false,"sharpen":0.}});
    f.edit(
        "set_engrave_settings",
        json!({"targets":raster,"settings":engrave,"expected_selection_epoch":f.epoch()}),
    );
    assert_eq!(
        f.query("common_engrave_settings", json!({"targets":raster}))["engrave_settings"],
        engrave
    );
    let targets = f.select(&[a, b]);
    // The legacy Score/Cut-only setter correctly refuses active Fill. Switch
    // through the explicit vector-operation route first; keep retained Fill.
    f.edit(
        "set_targets_vector_operation",
        json!({"targets":targets,"operation":"score","expected_selection_epoch":f.epoch()}),
    );
    f.edit(
        "set_targets_processing_mode",
        json!({"targets":targets,"mode":"cut","expected_selection_epoch":f.epoch()}),
    );
    for id in [a, b] {
        assert_eq!(
            f.h.document()
                .vector_assignment(id)
                .unwrap()
                .active_operation,
            VectorOperation::Cut
        );
    }
    f.edit(
        "set_targets_process_settings",
        json!({"targets":targets,"mode":"cut","settings":settings(31.,41.,3)}),
    );
    f.edit(
        "patch_targets_process_settings",
        json!({"targets":targets,"mode":"cut","patch":{"power_percent":37.}}),
    );
    let aggregate = f.query("targets_processing_settings", json!({"targets":targets}));
    assert_eq!(aggregate["processing_settings"]["active_mode"], "cut");
    assert_eq!(
        aggregate["processing_settings"]["cut"],
        json!(settings(37., 41., 3))
    );
    f.edit(
        "set_targets_output",
        json!({"scope":OutputScope::PRIMARY,"targets":targets,"enabled":false}),
    );
    assert_eq!(
        f.query(
            "targets_output_state",
            json!({"scope":OutputScope::PRIMARY,"targets":targets})
        )["state"],
        "off"
    );
    f.edit(
        "set_planning_keys",
        json!({"targets":targets,"layer_id":-2,"priority_id":7}),
    );
    for assignment in &f.h.document().planning_assignments {
        assert_eq!((assignment.layer_id, assignment.priority_id), (-2, 7));
    }
    assert_eq!(f.h.document().planning_assignments.len(), 2);
    // Stable vector ordering applies only to enabled vector outlines. Keep one
    // authored rectangle enabled and explicitly exclude the bitmap output.
    f.edit("set_targets_output", json!({"scope":OutputScope::PRIMARY,"targets":[{"kind":"shape","id":bitmap}],"enabled":false}));
    f.edit(
        "set_targets_output",
        json!({"scope":OutputScope::PRIMARY,"targets":[{"kind":"shape","id":a}],"enabled":true}),
    );
    f.edit(
        "set_processing_ordering",
        json!({"ordering":"stable_layer_priority"}),
    );
    assert_eq!(
        serde_json::to_value(f.h.document().processing_ordering).unwrap(),
        "stable_layer_priority"
    );
    f.edit(
        "set_targets_output",
        json!({"scope":OutputScope::PRIMARY,"targets":[{"kind":"shape","id":a}],"enabled":false}),
    );
    f.edit(
        "set_group_processing_mode",
        json!({"group_id":group,"mode":"score"}),
    );
    f.edit(
        "set_group_process_settings",
        json!({"group_id":group,"mode":"score","settings":settings(4.,24.,2)}),
    );
    let g = f.query("group_processing_settings", json!({"group_id":group}));
    assert_eq!(
        g["processing_settings"]["score"],
        json!(settings(4., 24., 2))
    );
    for id in [a, b] {
        f.profile(
            id,
            VectorOperation::Score,
            settings(4., 24., 2),
            settings(37., 41., 3),
        );
    }
    f.edit(
        "set_score_settings",
        json!({"id":a,"settings":{"power_percent":7.,"speed_mm_s":27.}}),
    );
    f.edit(
        "set_process_settings",
        json!({"id":a,"mode":"cut","settings":settings(9.,29.,4)}),
    );
    f.edit("set_processing_mode", json!({"id":a,"mode":"cut"}));
    f.profile(
        a,
        VectorOperation::Cut,
        settings(7., 27., 2),
        settings(9., 29., 4),
    );
    assert_eq!(
        f.query("processing_settings", json!({"id":a}))["processing_settings"]["cut"],
        json!(settings(9., 29., 4))
    );
    let source = f.select(&[a]);
    let before_copy = f.h.document();
    let copied = f.call(
        "copy_processing_settings",
        json!({"targets":source,"expected_selection_epoch":f.epoch()}),
    );
    assert_eq!(f.h.document(), before_copy);
    let generation = copied["clipboard_status"]["generation"].as_u64().unwrap();
    assert!(generation > 0);
    let destination = f.select(&[b]);
    let before_paste = f.h.document();
    f.call("paste_processing_settings",json!({"targets":destination,"expected_selection_epoch":f.epoch(),"expected_clipboard_generation":generation}));
    f.profile(
        b,
        VectorOperation::Cut,
        settings(4., 24., 2),
        settings(9., 29., 4),
    );
    assert!(!f.h.document().output_enabled(OutputScope::PRIMARY, b));
    let pasted = f.h.document();
    assert!(f.h.undo());
    assert_eq!(f.h.document(), before_paste);
    assert!(f.h.redo());
    assert_eq!(f.h.document(), pasted);
    assert_eq!(
        f.h.document()
            .shapes
            .iter()
            .map(|s| (s.id(), s.bounds()))
            .collect::<Vec<_>>(),
        geometry
    );
    assert_eq!(
        f.h.document()
            .shapes
            .iter()
            .find(|s| s.id() == a)
            .unwrap()
            .bounds(),
        (20., 30., 7., 9.)
    );
    assert_eq!(
        f.h.document()
            .shapes
            .iter()
            .find(|s| s.id() == b)
            .unwrap()
            .bounds(),
        (70., 80., 11., 13.)
    );
    assert_eq!(f.seen, ROUTES.into_iter().map(String::from).collect());
    fs::write(f.root.join("complete.json"),serde_json::to_vec_pretty(&json!({"routes":f.seen,"owner_dropped_before_routes":true,"source_sha256":format!("{:x}",Sha256::digest(include_bytes!("processing_owner_drop.rs"))),"requests":f.trace.len(),"limits":"Finite local state/history; no independent glyph/raster geometry or OS clipboard/native/device/providerIO/resource plateau proof"})).unwrap()).unwrap();
}
