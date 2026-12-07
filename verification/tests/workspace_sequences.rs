//! Seeded project lifecycle workflows; independent in-memory and saved-file ledgers.
use lasercraft::{
    application_storage::{self, SavedWorkspace},
    model::{Document, Shape},
    session::{LiveRequest, NetworkServices, ProjectTab, SessionDependencies, SessionHandle},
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
type Geometry = BTreeMap<u64, [f64; 4]>;
#[derive(Clone)]
struct Project {
    id: String,
    path: Option<String>,
    geometry: Geometry,
    saved: Geometry,
}
fn session(fonts: &Arc<FontRegistry>) -> lasercraft::session::SessionOwner {
    lasercraft::session::SessionOwner::new_with_dependencies(SessionDependencies {
        device: lasercraft::device::DeviceOwner::new(None),
        fonts: fonts.clone(),
        network_services: NetworkServices::Disabled,
    })
    .unwrap()
}
fn fonts() -> Arc<FontRegistry> {
    FontRegistry::bundled()
}
fn check_document(doc: &Document, expected: &Geometry) {
    assert!(doc.groups.is_empty());
    assert_eq!(doc.shapes.len(), expected.len());
    let mut actual = BTreeMap::new();
    for shape in &doc.shapes {
        match shape {
            Shape::Rectangle {
                id,
                x,
                y,
                width,
                height,
                ..
            } => {
                assert!(actual.insert(*id, [*x, *y, *width, *height]).is_none());
            }
            other => panic!("unexpected shape {other:?}"),
        }
    }
    assert_eq!(&actual, expected);
}
fn check_tabs(actual: &[ProjectTab], projects: &[Project], active: &str) {
    assert_eq!(actual.len(), projects.len());
    for (a, p) in actual.iter().zip(projects) {
        assert_eq!(a.document_id, p.id);
        assert_eq!(a.path, p.path);
        assert_eq!(a.dirty, p.geometry != p.saved);
        assert_eq!(a.active, p.id == active);
    }
    assert_eq!(actual.iter().filter(|t| t.active).count(), 1);
}
struct Run {
    owner: lasercraft::session::SessionOwner,
    h: SessionHandle,
    projects: Vec<Project>,
    active: String,
    disk: BTreeMap<String, (Geometry, Vec<u8>)>,
    root: PathBuf,
    trace: File,
    actions: usize,
}
impl Run {
    fn new(root: PathBuf, fonts: &Arc<FontRegistry>) -> Self {
        fs::create_dir_all(&root).unwrap();
        let h_owner = session(fonts);
        let h = h_owner.client();
        let active = h.metadata().document_id;
        Self {
            owner: h_owner,
            projects: vec![Project {
                id: active.clone(),
                path: None,
                geometry: Geometry::new(),
                saved: Geometry::new(),
            }],
            active,
            h,
            disk: BTreeMap::new(),
            trace: File::create(root.join("trace.jsonl")).unwrap(),
            root,
            actions: 0,
        }
    }
    fn record(&mut self, v: Value) {
        writeln!(self.trace, "{v}").unwrap();
        self.trace.flush().unwrap();
    }
    fn request(
        &mut self,
        action: &str,
        args: Value,
        discard: bool,
        stale: bool,
    ) -> lasercraft::session::LiveReply {
        let meta = self.h.metadata();
        let request = LiveRequest {
            action: action.into(),
            arguments: args,
            expected_document_id: Some(if stale {
                "wrong-document".into()
            } else {
                meta.document_id.clone()
            }),
            expected_revision: Some(meta.revision),
            discard_document_id: discard.then_some(meta.document_id),
        };
        let reply = self.h.request(request.clone());
        self.actions += 1;
        self.record(json!({"event":"action","request":request,"reply":reply}));
        reply
    }
    fn ok(&mut self, action: &str, args: Value, discard: bool) {
        let r = self.request(action, args, discard, false);
        assert!(r.ok, "{r:?}");
    }
    fn index(&self) -> usize {
        self.projects
            .iter()
            .position(|p| p.id == self.active)
            .unwrap()
    }
    fn add(&mut self, rng: &mut StdRng) {
        let rect = [
            rng.random_range(1..200) as f64,
            rng.random_range(1..200) as f64,
            rng.random_range(1..30) as f64,
            rng.random_range(1..30) as f64,
        ];
        let reply = self.request(
            "add_rectangle",
            json!({"x":rect[0],"y":rect[1],"width":rect[2],"height":rect[3]}),
            false,
            false,
        );
        assert!(reply.ok, "{reply:?}");
        let id = reply.result.unwrap()["id"]
            .as_u64()
            .expect("returned rectangle identity");
        let i = self.index();
        assert!(self.projects[i].geometry.insert(id, rect).is_none());
    }
    fn save(&mut self) {
        let i = self.index();
        let path = self.projects[i].path.clone().unwrap_or_else(|| {
            self.root
                .join(format!("{}.lcraft", self.active))
                .to_str()
                .unwrap()
                .into()
        });
        self.ok("save_file", json!({"path":path}), false);
        let p = &mut self.projects[i];
        p.saved = p.geometry.clone();
        p.path = Some(path.clone());
        self.disk
            .insert(path.clone(), (p.saved.clone(), fs::read(path).unwrap()));
    }
    fn check(&self) {
        check_tabs(&self.h.project_tabs(), &self.projects, &self.active);
        check_document(&self.h.document(), &self.projects[self.index()].geometry);
        for (path, (_, bytes)) in &self.disk {
            assert_eq!(
                fs::read(path).unwrap(),
                *bytes,
                "unexpected disk mutation {path}"
            );
        }
    }
    fn refusal(&mut self, action: &str, args: Value, code: Option<&str>, stale: bool) {
        let before = serde_json::to_value(self.h.metadata()).unwrap();
        let doc = self.h.document();
        let r = self.request(action, args, false, stale);
        assert!(!r.ok, "{r:?}");
        if let Some(code) = code {
            assert_eq!(r.code.as_deref(), Some(code));
        }
        assert_eq!(serde_json::to_value(self.h.metadata()).unwrap(), before);
        assert_eq!(self.h.document(), doc);
        self.check();
    }
    fn restore(&mut self, fonts: &Arc<FontRegistry>) {
        let paths: Vec<_> = self
            .projects
            .iter()
            .filter_map(|p| p.path.clone())
            .collect();
        let active_path = self.projects[self.index()].path.clone();
        let recipe = SavedWorkspace {
            paths: paths.clone(),
            active_path: active_path.clone(),
            ..Default::default()
        };
        let db = self.root.join("workspace.sqlite3");
        application_storage::save_workspace(&db, &recipe).unwrap();
        assert_eq!(application_storage::saved_workspace(&db).unwrap(), recipe);
        let invalid = SavedWorkspace {
            paths: vec!["relative".into()],
            ..Default::default()
        };
        assert!(application_storage::save_workspace(&db, &invalid).is_err());
        assert_eq!(application_storage::saved_workspace(&db).unwrap(), recipe);
        let fresh_owner = session(fonts);
        let fresh = fresh_owner.client();
        assert!(fresh.restore_saved_workspace(&recipe).unwrap().is_empty());
        let tabs = fresh.project_tabs();
        if paths.is_empty() {
            assert_eq!(tabs.len(), 1);
            assert!(fresh.document().shapes.is_empty());
            assert!(fresh.metadata().path.is_none());
        } else {
            assert_eq!(
                tabs.iter()
                    .map(|t| t.path.clone().unwrap())
                    .collect::<Vec<_>>(),
                paths
            );
            assert!(tabs.iter().all(|t| !t.dirty));
            assert_eq!(
                fresh.metadata().path,
                active_path.or_else(|| paths.last().cloned())
            );
            for tab in tabs {
                let meta = fresh.metadata();
                let r = fresh.request(LiveRequest {
                    action: "switch_project".into(),
                    arguments: json!({"document_id":tab.document_id}),
                    expected_document_id: Some(meta.document_id),
                    expected_revision: Some(meta.revision),
                    discard_document_id: None,
                });
                assert!(r.ok);
                check_document(&fresh.document(), &self.disk[tab.path.as_ref().unwrap()].0);
            }
        }
        self.record(json!({"event":"restore","recipe":recipe,"fresh_tabs":fresh.project_tabs(),"counted_as":"one checkpoint workflow; assertions and inspections excluded"}));
        fresh_owner
            .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
            .unwrap();
        self.check();
    }
}
fn root() -> PathBuf {
    std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../target"))
        .join("workspace-sequences")
        .join(format!("batch-{:032x}", rand::random::<u128>()))
}
#[test]
fn workspace_oracle_rejects_wrong_order_and_saved_geometry() {
    let fonts = fonts();
    let h_owner = session(&fonts);
    let h = h_owner.client();
    let first = h.metadata();
    assert!(
        h.request(LiveRequest {
            action: "new_project".into(),
            arguments: json!({}),
            expected_document_id: Some(first.document_id.clone()),
            expected_revision: Some(first.revision),
            discard_document_id: None
        })
        .ok
    );
    let active = h.metadata().document_id;
    let expected = vec![
        Project {
            id: first.document_id,
            path: None,
            geometry: Geometry::new(),
            saved: Geometry::new(),
        },
        Project {
            id: active.clone(),
            path: None,
            geometry: Geometry::new(),
            saved: Geometry::new(),
        },
    ];
    let tabs = h.project_tabs();
    check_tabs(&tabs, &expected, &active);
    let mut wrong = tabs.clone();
    wrong.reverse();
    assert!(
        std::panic::catch_unwind(|| check_tabs(&wrong, &expected, &active)).is_err(),
        "oracle accepted reversed tab order"
    );
    let mut wrong = tabs.clone();
    wrong[1].active = false;
    assert!(
        std::panic::catch_unwind(|| check_tabs(&wrong, &expected, &active)).is_err(),
        "oracle accepted missing active tab"
    );
    let mut ledger = Geometry::new();
    ledger.insert(77, [1., 2., 3., 4.]);
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| check_document(
            &h.document(),
            &ledger
        )))
        .is_err(),
        "oracle accepted missing saved geometry"
    );
    h_owner
        .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
        .unwrap();
}
#[cfg(target_os = "linux")]
fn resources() -> Value {
    json!({"fds":fs::read_dir("/proc/self/fd").unwrap().count(),"threads":fs::read_dir("/proc/self/task").unwrap().count()})
}
#[cfg(not(target_os = "linux"))]
fn resources() -> Value {
    json!({"unavailable": "process counters need Linux /proc"})
}
#[test]
fn seeded_workspace_lifecycle() {
    let seeds = std::env::var("LASERCRAFT_WORKSPACE_SEEDS")
        .map(|s| s.parse::<u64>().unwrap())
        .unwrap_or(1);
    assert!((1..=100).contains(&seeds));
    let root = root();
    fs::create_dir_all(&root).unwrap();
    let fonts = fonts();
    let mut totals = [0usize; 10];
    for seed in 0..seeds {
        let mut f = Run::new(root.join(format!("seed-{seed:03}")), &fonts);
        let mut rng = StdRng::seed_from_u64(seed);
        f.record(json!({"event":"source","seed":seed,"source_sha256":format!("{:x}",Sha256::digest(include_bytes!("workspace_sequences.rs"))),"session_sha256":format!("{:x}",Sha256::digest(include_bytes!("../../src/session.rs"))),"workspace_sha256":format!("{:x}",Sha256::digest(include_bytes!("../../src/session/workspace.rs"))),"logical_workflows":100,"limits":"no native/adapters/crash durability; max3tabs; rectangles"}));
        for step in 0..100 {
            let kind = if step < 10 {
                step
            } else {
                rng.random_range(0..10)
            };
            totals[kind] += 1;
            f.record(json!({"event":"before","seed":seed,"step":step,"kind":kind,"active":f.active,"tabs":f.h.project_tabs(),"actions":f.actions}));
            match kind {
                0 => f.add(&mut rng),
                1 => f.save(),
                2 => {
                    if f.projects.len() < 3 {
                        f.ok("new_project", json!({}), false);
                        f.active = f.h.metadata().document_id;
                        f.projects.push(Project {
                            id: f.active.clone(),
                            path: None,
                            geometry: Geometry::new(),
                            saved: Geometry::new(),
                        });
                    } else {
                        let id = f.projects[(f.index() + 1) % f.projects.len()].id.clone();
                        f.ok("switch_project", json!({"document_id":id}), false);
                        f.active = id;
                    }
                }
                3 => {
                    let id = f.projects[rng.random_range(0..f.projects.len())].id.clone();
                    f.ok("switch_project", json!({"document_id":id}), false);
                    f.active = id;
                }
                4 => {
                    let bad = f.root.join("invalid.lcraft");
                    fs::write(&bad, b"invalid synthetic project").unwrap();
                    f.refusal("open_project", json!({"path":bad}), None, false);
                    assert_eq!(fs::read(bad).unwrap(), b"invalid synthetic project");
                }
                5 => f.refusal(
                    "save_file",
                    json!({"path":f.root.join("stale.lcraft")}),
                    Some("stale_revision"),
                    true,
                ),
                6 => {
                    if f.projects[f.index()].geometry == f.projects[f.index()].saved {
                        f.add(&mut rng);
                    }
                    f.refusal("close_project", json!({}), Some("unsaved_changes"), false);
                }
                7 => {
                    f.save();
                    f.add(&mut rng);
                    let i = f.index();
                    let closed = f.projects[i].clone();
                    let path = closed.path.clone().unwrap();
                    f.ok("close_project", json!({}), true);
                    f.projects.remove(i);
                    if f.projects.is_empty() {
                        f.active = f.h.metadata().document_id;
                        f.projects.push(Project {
                            id: f.active.clone(),
                            path: None,
                            geometry: Geometry::new(),
                            saved: Geometry::new(),
                        });
                    }
                    f.ok("open_project", json!({"path":path}), false);
                    f.active = f.h.metadata().document_id;
                    f.projects.push(Project {
                        id: f.active.clone(),
                        path: Some(path),
                        geometry: closed.saved.clone(),
                        saved: closed.saved,
                    });
                }
                8 => f.restore(&fonts),
                9 => {
                    let invalid = f.root.join("directory.lcraft");
                    fs::create_dir_all(&invalid).unwrap();
                    f.refusal("save_file", json!({"path":invalid}), None, false);
                }
                _ => unreachable!(),
            };
            f.check();
            f.record(json!({"event":"after","seed":seed,"step":step,"kind":kind,"actions":f.actions,"tabs":f.h.project_tabs(),"resources":resources()}));
        }
        f.owner
            .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
            .unwrap();
        f.record(json!({"event":"complete","operations":100,"actions":f.actions,"file_count":f.disk.len(),"resources":resources()}));
        eprintln!("Workspace seed{seed}: {}", f.root.display());
    }
    fs::write(
        root.join("summary.json"),
        serde_json::to_vec_pretty(
            &json!({"seeds":seeds,"operations":seeds*100,"class_counts":totals}),
        )
        .unwrap(),
    )
    .unwrap();
    eprintln!("Workspace sequence evidence: {}", root.display());
}
