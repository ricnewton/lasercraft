//! Public Session processing clipboard sequences; no OS clipboard or network.
use lasercraft::{
    Controller,
    composition::SelectionTarget as T,
    material_catalogue::{RecipeKey, Thickness},
    material_context::{
        FillSettings, ProfileOrigin, RecipeProvenance, RetainedProfile, VectorAssignment,
        VectorOperation as Op,
    },
    model::{Document, ProcessSettings},
    output::OutputScope,
    session::{LiveRequest, NetworkServices, SessionDependencies, SessionHandle},
    text::FontRegistry,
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
fn fonts() -> Arc<FontRegistry> {
    FontRegistry::bundled()
}
fn origin(i: usize, cut: bool) -> ProfileOrigin {
    match i % 3 {
        0 => ProfileOrigin::Custom,
        1 => ProfileOrigin::SoftwareDefault,
        _ => ProfileOrigin::OfficialRecipe {
            provenance: Box::new(RecipeProvenance {
                recipe_key: RecipeKey {
                    material_id: 12,
                    device_code: "ZH009".into(),
                    head_code: "LASER".into(),
                    laser_source_code: Some("blue".into()),
                    laser_power_code: "20".into(),
                    processing_mode: "LASER_PLANE".into(),
                    processing_type: if cut {
                        "VECTOR_CUTTING"
                    } else {
                        "VECTOR_ENGRAVING"
                    }
                    .into(),
                    thickness: Thickness::SourceDecimal("3".into()),
                    plan_type: None,
                },
                variant_id: 2,
                catalogue_snapshot_sha256: "1".repeat(64),
                source_manifest_sha256: "2".repeat(64),
                source_detail_sha256: "3".repeat(64),
                recipe_sha256: "4".repeat(64),
                excluded_by_device_projection: vec!["synthetic-retained-note".into()],
            }),
        },
    }
}
#[derive(Clone)]
struct Expected {
    profile: VectorAssignment,
    output: bool,
}
#[derive(Clone)]
struct Buffer {
    operation: Op,
    profile: RetainedProfile<ProcessSettings>,
    output: bool,
}
fn verify(d: &Document, l: &BTreeMap<u64, Expected>, geometry: &[lasercraft::model::Shape]) {
    assert_eq!(d.shapes, geometry);
    assert_eq!(d.processing_settings.len(), l.len());
    let mut ids = d
        .processing_settings
        .iter()
        .map(|p| p.shape_id)
        .collect::<Vec<_>>();
    ids.sort_unstable();
    assert_eq!(ids, l.keys().copied().collect::<Vec<_>>());
    for b in &d.processing_settings {
        let e = &l[&b.shape_id];
        assert_eq!(b, &e.profile);
        assert_eq!(d.output_enabled(OutputScope::PRIMARY, b.shape_id), e.output);
    }
}
fn fixture(fonts: Arc<FontRegistry>) -> (Document, BTreeMap<u64, Expected>, u64) {
    let mut c = Controller::with_fonts(fonts);
    let mut l = BTreeMap::new();
    for i in 0..10 {
        let id = c.add_rectangle(10. + i as f64 * 12., 20., 8., 9.).unwrap();
        let p = VectorAssignment {
            shape_id: id,
            layer: 1,
            follow_layer: true,
            active_operation: if i < 4 {
                Op::Score
            } else if i < 8 {
                Op::Cut
            } else {
                Op::Fill
            },
            foil: VectorAssignment::defaults(id).foil,
            score: RetainedProfile {
                settings: ProcessSettings {
                    power_percent: 11. + i as f64,
                    speed_mm_s: 21. + i as f64,
                    passes: 2,
                    cut_options: Default::default(),
                },
                origin: origin(i, false),
            },
            cut: RetainedProfile {
                settings: ProcessSettings {
                    power_percent: 31. + i as f64,
                    speed_mm_s: 41. + i as f64,
                    passes: 3,
                    cut_options: Default::default(),
                },
                origin: origin(i, true),
            },
            fill: RetainedProfile {
                settings: FillSettings {
                    power_percent: 51. + i as f64,
                    speed_mm_s: 61. + i as f64,
                    passes: 4,
                    ..Default::default()
                },
                origin: ProfileOrigin::Custom,
            },
        };
        l.insert(
            id,
            Expected {
                profile: p,
                output: i % 2 == 0,
            },
        );
    }
    c.import_bitmap(
        include_bytes!("../../tests/fixtures/specs/draft/fixtures/UI-019/opaque-asymmetric.png"),
        lasercraft::raster::BitmapImportOptions {
            width_mm: Some(10.),
        },
    )
    .unwrap();
    let bitmap = c.document().shapes.last().unwrap().id();
    let mut d = c.document().clone();
    d.processing_settings = l.values().map(|x| x.profile.clone()).collect();
    d.output_scopes = vec![lasercraft::output::OutputScopeState {
        scope: OutputScope::PRIMARY,
        disabled_shape_ids: l
            .iter()
            .filter_map(|(id, e)| (!e.output).then_some(*id))
            .collect(),
    }];
    (d, l, bitmap)
}
fn targets(ids: &[u64]) -> Value {
    json!(
        ids.iter()
            .map(|id| T::Shape { id: *id })
            .collect::<Vec<_>>()
    )
}
struct Run {
    owner: lasercraft::session::SessionOwner,
    h: SessionHandle,
    l: BTreeMap<u64, Expected>,
    geometry: Vec<lasercraft::model::Shape>,
    bitmap: u64,
    buffer: Option<Buffer>,
    generation: u64,
    trace: File,
    calls: u64,
    main_document: String,
    foreign_document: String,
    foreign_shape: u64,
}
impl Run {
    fn new(dir: &Path, fonts: Arc<FontRegistry>) -> Self {
        fs::create_dir_all(dir).unwrap();
        let (d, l, bitmap) = fixture(fonts.clone());
        let h_owner =
            lasercraft::session::SessionOwner::new_with_dependencies(SessionDependencies {
                device: lasercraft::device::DeviceOwner::new(None),
                fonts,
                network_services: NetworkServices::Disabled,
            })
            .unwrap();
        let h = h_owner.client();
        let project = dir.join("fixture.lcraft");
        fs::write(&project, lasercraft::project::encode_project(&d).unwrap()).unwrap();
        h.open_file(project.to_str().unwrap(), false).unwrap();
        let main_document = h.metadata().document_id;
        let mut f = Self {
            owner: h_owner,
            h,
            l,
            geometry: d.shapes,
            bitmap,
            buffer: None,
            generation: 0,
            trace: File::create(dir.join("trace.jsonl")).unwrap(),
            calls: 0,
            main_document,
            foreign_document: String::new(),
            foreign_shape: 0,
        };
        f.ok("new_project", json!({}));
        let mut foreign = Controller::with_fonts(
            f.h.submit_clipboard_context()
                .wait()
                .unwrap()
                .unwrap()
                .fonts,
        );
        f.foreign_shape = foreign.add_rectangle(5., 6., 7., 8.).unwrap();
        let mut d = foreign.document().clone();
        d.material_contexts = vec![lasercraft::material_context::MaterialContext {
            material: Some(lasercraft::material_context::MaterialIdentity {
                id: 13,
                name: "Synthetic incompatible material".into(),
                category: "wood".into(),
                catalogue_snapshot_sha256: "1".repeat(64),
                source_manifest_sha256: "2".repeat(64),
                source_detail_sha256: "3".repeat(64),
            }),
            defaults: Some(VectorAssignment::defaults(0)),
            ..Default::default()
        }];
        f.h.load_json(&serde_json::to_vec(&d).unwrap(), false)
            .unwrap();
        f.foreign_document = f.h.metadata().document_id;
        f.ok("switch_project", json!({"document_id":f.main_document}));
        f.check();
        f
    }
    fn record(&mut self, v: Value) {
        writeln!(self.trace, "{v}").unwrap();
        self.trace.flush().unwrap();
    }
    fn req(&self, a: &str, args: Value) -> LiveRequest {
        let m = self.h.metadata();
        LiveRequest {
            action: a.into(),
            arguments: args,
            expected_document_id: Some(m.document_id),
            expected_revision: Some(m.revision),
            discard_document_id: None,
        }
    }
    fn send(&mut self, r: LiveRequest) -> lasercraft::session::LiveReply {
        let out = self.h.request(r.clone());
        self.calls += 1;
        self.record(json!({"event":"request","request":r,"reply":out}));
        out
    }
    fn ok(&mut self, a: &str, args: Value) -> Value {
        let r = self.send(self.req(a, args));
        assert!(r.ok, "{r:?}");
        r.result.unwrap()
    }
    fn epoch(&self) -> u64 {
        self.h.editor_snapshot().1.selection_epoch
    }
    fn status(&mut self) -> Value {
        self.ok("processing_clipboard_status", json!({}))
    }
    fn snapshot(&self) -> Value {
        let (d, v, m) = self.h.editor_snapshot();
        json!({"document":d,"vector":v,"metadata":m})
    }
    fn check(&self) {
        verify(&self.h.document(), &self.l, &self.geometry);
    }
    fn args(&self, ids: &[u64]) -> Value {
        json!({"targets":targets(ids)})
    }
    fn paste_args(&self, ids: &[u64]) -> Value {
        let mut v = self.args(ids);
        v["expected_clipboard_generation"] = json!(self.generation);
        v
    }
    fn copy(&mut self, ids: &[u64]) {
        let before = self.snapshot();
        let r = self.ok("copy_processing_settings", self.args(ids));
        let e = &self.l[&ids[0]];
        let p = match e.profile.active_operation {
            Op::Score => e.profile.score.clone(),
            Op::Cut => e.profile.cut.clone(),
            Op::Fill | Op::Foil | Op::Info => panic!("invalid oracle copy"),
        };
        self.buffer = Some(Buffer {
            operation: e.profile.active_operation,
            profile: p,
            output: e.output,
        });
        self.generation += 1;
        assert_eq!(r["clipboard_status"]["generation"], self.generation);
        assert_eq!(self.snapshot(), before);
        let b = self.buffer.as_ref().unwrap();
        self.record(json!({"event":"expected_buffer","generation":self.generation,"operation":b.operation,"profile":b.profile,"output":b.output}));
    }
    fn paste(&mut self, ids: &[u64]) -> Vec<u64> {
        let b = self.buffer.clone().unwrap();
        let selection = self.h.editor_snapshot().1;
        let before = self.l.clone();
        let revision = self.h.metadata().revision;
        let result = self.ok("paste_processing_settings", self.paste_args(ids));
        let mut eligible: Vec<_> = ids
            .iter()
            .copied()
            .filter(|id| *id != self.bitmap)
            .collect();
        eligible.sort_unstable();
        eligible.dedup();
        for id in &eligible {
            let e = self.l.get_mut(id).unwrap();
            e.profile.active_operation = b.operation;
            match b.operation {
                Op::Score => e.profile.score = b.profile.clone(),
                Op::Cut => e.profile.cut = b.profile.clone(),
                Op::Fill | Op::Foil | Op::Info => unreachable!(),
            };
            e.output = b.output;
        }
        assert_eq!(result["applied_ids"], json!(eligible));
        let skipped = ids.contains(&self.bitmap);
        assert_eq!(
            result["status"],
            if skipped { "partial" } else { "complete" }
        );
        assert_eq!(
            result["skipped"],
            if skipped {
                json!([{"id":self.bitmap,"reason":"unsupported_bitmap"}])
            } else {
                json!([])
            }
        );
        let changed = eligible.iter().any(|id| {
            self.l[id].profile != before[id].profile || self.l[id].output != before[id].output
        });
        assert_eq!(result["changed"], changed);
        assert_eq!(
            self.h.metadata().revision,
            revision + u64::from(!eligible.is_empty())
        );
        assert_eq!(self.h.editor_snapshot().1, selection);
        self.check();
        eligible
    }
    fn reject(&mut self, r: LiveRequest, code: &str) {
        let before = self.snapshot();
        let status = self.status();
        let reply = self.send(r);
        assert!(!reply.ok, "{reply:?}");
        assert_eq!(reply.code.as_deref(), Some(code));
        assert_eq!(self.snapshot(), before);
        assert_eq!(self.status(), status);
        self.check();
    }
    fn set_output(&mut self, id: u64, value: bool) {
        self.ok(
            "set_targets_output",
            json!({"scope":OutputScope::PRIMARY,"targets":targets(&[id]),"enabled":value}),
        );
        self.l.get_mut(&id).unwrap().output = value;
        self.check();
    }
    fn set_settings(&mut self, id: u64, mut p: ProcessSettings) {
        let mode = self.l[&id].profile.active_operation;
        let old = match mode {
            Op::Score => self.l[&id].profile.score.settings,
            Op::Cut => self.l[&id].profile.cut.settings,
            _ => unreachable!(),
        };
        if p == old {
            p.power_percent = if p.power_percent == 79. { 78. } else { 79. };
        }
        self.ok(
            "set_targets_process_settings",
            json!({"targets":targets(&[id]),"mode":mode,"settings":p}),
        );
        let e = self.l.get_mut(&id).unwrap();
        let profile = match mode {
            Op::Score => &mut e.profile.score,
            Op::Cut => &mut e.profile.cut,
            _ => unreachable!(),
        };
        profile.settings = p;
        profile.origin = ProfileOrigin::Custom;
        self.check();
    }
    fn history(&mut self, before: BTreeMap<u64, Expected>, eligible: &[u64]) {
        let after = self.l.clone();
        self.ok("undo", json!({}));
        self.l = before;
        self.check();
        assert_eq!(
            self.h.editor_snapshot().1.selection_targets,
            eligible
                .iter()
                .map(|id| T::Shape { id: *id })
                .collect::<Vec<_>>()
        );
        self.ok("redo", json!({}));
        self.l = after;
        self.check();
        assert_eq!(
            self.h.editor_snapshot().1.selection_targets,
            eligible
                .iter()
                .map(|id| T::Shape { id: *id })
                .collect::<Vec<_>>()
        );
        assert_eq!(self.status()["generation"], self.generation);
    }
}
fn root() -> PathBuf {
    std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target"))
        .join("processing-settings-sequences")
        .join(format!("batch-{:032x}", rand::random::<u128>()))
}
#[test]
fn profile_oracle_detects_inactive_origin_and_output_corruption() {
    let (d, l, _) = fixture(fonts());
    let mut wrong = d.clone();
    wrong.processing_settings[0].cut.origin = ProfileOrigin::SoftwareDefault;
    assert!(std::panic::catch_unwind(|| verify(&wrong, &l, &d.shapes)).is_err());
    let mut wrong = d.clone();
    wrong.output_scopes[0].disabled_shape_ids.push(1);
    assert!(std::panic::catch_unwind(|| verify(&wrong, &l, &d.shapes)).is_err());
    let mut wrong = d.clone();
    wrong.processing_settings[1] = wrong.processing_settings[0].clone();
    assert!(std::panic::catch_unwind(|| verify(&wrong, &l, &d.shapes)).is_err());
}
#[test]
fn seeded_processing_settings_workflows() {
    let count = std::env::var("LASERCRAFT_PROCESSING_SETTINGS_SEEDS")
        .map(|s| s.parse::<u64>().unwrap())
        .unwrap_or(1);
    assert!((1..=100).contains(&count));
    let root = root();
    let fonts = fonts();
    let mut totals = [0usize; 12];
    for seed in 0..count {
        let mut f = Run::new(&root.join(format!("seed-{seed:03}")), fonts.clone());
        let mut rng = StdRng::seed_from_u64(seed);
        f.record(json!({"event":"source","seed":seed,"test_sha256":format!("{:x}",Sha256::digest(include_bytes!("processing_settings_sequences.rs"))),"scope":"sameSession; explicit fixed fonts and Disabled network; in-memory processing clipboard"}));
        let ids = f.l.keys().copied().collect::<Vec<_>>();
        for step in 0..100 {
            let kind = if step < 12 {
                step
            } else {
                rng.random_range(0..12)
            };
            totals[kind] += 1;
            let source = ids[rng.random_range(0..8)];
            let dest = ids[8 + rng.random_range(0..2)];
            f.record(
                json!({"event":"workflow","step":step,"kind":kind,"source":source,"dest":dest}),
            );
            f.copy(&[source]);
            match kind {
                0 => {
                    let before = f.l.clone();
                    let eligible = f.paste(&[dest]);
                    f.history(before, &eligible);
                }
                1 => {
                    f.set_settings(
                        source,
                        ProcessSettings {
                            power_percent: rng.random_range(1..80) as f64,
                            speed_mm_s: rng.random_range(5..100) as f64,
                            passes: 2,
                            cut_options: Default::default(),
                        },
                    );
                    f.set_output(source, !f.l[&source].output);
                    f.paste(&[dest]);
                }
                2 => {
                    let before = f.l.clone();
                    let eligible = f.paste(&[f.bitmap, dest, dest]);
                    f.history(before, &eligible);
                    let snapshot = f.snapshot();
                    f.paste(&[f.bitmap]);
                    assert_eq!(f.snapshot(), snapshot);
                }
                3 => {
                    f.paste(&ids[8..10]);
                    f.copy(&ids[8..10]);
                    f.paste(&[dest]);
                }
                4 => {
                    let old = f.paste_args(&[dest]);
                    f.copy(&[source]);
                    let r = f.req("paste_processing_settings", old);
                    f.reject(r, "clipboard_changed");
                    f.paste(&[dest]);
                }
                5 => {
                    f.ok(
                        "select_targets",
                        json!({"targets":targets(&[dest]),"change":"replace"}),
                    );
                    let mut old = f.paste_args(&[dest]);
                    let old_epoch = f.epoch();
                    old["expected_selection_epoch"] = json!(old_epoch);
                    f.ok("select_targets",json!({"targets":targets(&[source]),"change":"replace","expected_selection_epoch":old_epoch}));
                    assert!(f.epoch() > old_epoch);
                    let r = f.req("paste_processing_settings", old);
                    f.reject(r, "selection_changed");
                    f.paste(&[dest]);
                }
                6 => {
                    let r = f.req("paste_processing_settings", f.paste_args(&[dest]));
                    f.set_output(dest, !f.l[&dest].output);
                    f.reject(r, "stale_revision");
                    f.paste(&[dest]);
                }
                7 => {
                    for targets in [vec![], vec![u64::MAX], vec![f.bitmap]] {
                        let r = f.req("copy_processing_settings", f.args(&targets));
                        f.reject(r, "validation_error");
                        f.paste(&[dest]);
                    }
                }
                8 => {
                    f.ok("set_vector_operation",json!({"shape_id":dest,"operation":"fill","expected_selection_epoch":f.epoch()}));
                    f.l.get_mut(&dest).unwrap().profile.active_operation = Op::Fill;
                    f.check();
                    let r = f.req("copy_processing_settings", f.args(&[dest]));
                    f.reject(r, "validation_error");
                    f.paste(&[dest]);
                }
                9 => {
                    f.paste(&[dest]);
                    let before = f.l.clone();
                    let revision = f.h.metadata().revision;
                    let eligible = f.paste(&[dest]);
                    assert_eq!(f.h.metadata().revision, revision + 1);
                    f.history(before, &eligible);
                    assert_eq!(f.h.metadata().revision, revision + 3);
                }
                10 => {
                    let r = f.req("copy_processing_settings", f.args(&[ids[2], ids[6]]));
                    f.reject(r, "validation_error");
                    f.paste(&[dest]);
                }
                11 => {
                    f.ok("switch_project", json!({"document_id":f.foreign_document}));
                    let before = f.snapshot();
                    let status = f.status();
                    let r = f.req(
                        "paste_processing_settings",
                        f.paste_args(&[f.foreign_shape]),
                    );
                    let reply = f.send(r);
                    assert!(!reply.ok);
                    assert_eq!(reply.code.as_deref(), Some("validation_error"));
                    assert_eq!(f.snapshot(), before);
                    assert_eq!(f.status(), status);
                    f.ok("switch_project", json!({"document_id":f.main_document}));
                    f.check();
                    f.paste(&[dest]);
                }
                _ => unreachable!(),
            };
            f.check();
            assert_eq!(f.status()["generation"], f.generation);
            f.record(json!({"event":"complete_workflow","step":step,"generation":f.generation,"calls":f.calls}));
        }
        f.owner
            .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
            .unwrap();
        f.record(
            json!({"event":"complete","workflows":100,"calls":f.calls,"generation":f.generation}),
        );
        eprintln!("Processing settings seed{seed}: {}", root.display());
    }
    fs::write(
        root.join("summary.json"),
        serde_json::to_vec_pretty(&json!({"seeds":count,"workflows":count*100,"classes":totals}))
            .unwrap(),
    )
    .unwrap();
}
