//! Stateful public Controller playback, pinned independent parser/render evidence.
use lasercraft::{
    Controller,
    job::{MaterialCategory, PlanarJobContext, PlanarSetupProfile},
    model::{Document, Point, ProcessSettings, ProcessingAssignment, ProcessingMode, Shape},
    playback::{
        PlaybackCommand as C, PlaybackMode, PlaybackSnapshot, PlaybackTime, PlaybackTimeline,
    },
    score::PlanarTranslation,
    text::FontRegistry,
};
use rand::{Rng, SeedableRng, rngs::StdRng};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::Write,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
fn context() -> PlanarJobContext {
    PlanarJobContext {
        profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
        material_category: MaterialCategory::Plastic,
        translation: PlanarTranslation::explicit_offline(29.0, 0.0),
        manual_distance_mm: Some(10.0),
    }
}
fn job004_document() -> Document {
    let fixture: Value = serde_json::from_str(include_str!(
        "../../tests/fixtures/specs/draft/fixtures/JOB-004/score-cut-repeat.json"
    ))
    .unwrap();
    let mut d = Document::default();
    let vertices = fixture["objects"]["L"]["canvas"]["sourcePathVerticesMm"]
        .as_array()
        .unwrap();
    d.shapes.push(Shape::Path {
        id: 1,
        points: vertices
            .iter()
            .map(|point| Point {
                x: point[0].as_f64().unwrap(),
                y: point[1].as_f64().unwrap(),
            })
            .collect(),
        transform: Default::default(),
    });
    let bounds = &fixture["objects"]["C"]["canvas"]["boundsMm"];
    d.shapes.push(Shape::Rectangle {
        reflection: Default::default(),
        corners: Default::default(),
        transform: Default::default(),
        id: 2,
        x: bounds["x"].as_f64().unwrap(),
        y: bounds["y"].as_f64().unwrap(),
        width: bounds["width"].as_f64().unwrap(),
        height: bounds["height"].as_f64().unwrap(),
    });
    for (id, label, mode) in [
        (1, "L", ProcessingMode::Score),
        (2, "C", ProcessingMode::Cut),
    ] {
        let profile = &fixture["objects"][label]["displayedSettings"];
        let value = Some(ProcessSettings {
            power_percent: profile["powerPercent"].as_f64().unwrap(),
            speed_mm_s: profile["speedMmPerSecond"].as_f64().unwrap(),
            passes: profile["passes"].as_u64().unwrap() as u8,
            cut_options: Default::default(),
        });
        d.processing_settings.push(
            ProcessingAssignment {
                shape_id: id,
                active_mode: mode,
                score: if mode == ProcessingMode::Score {
                    value
                } else {
                    None
                },
                cut: if mode == ProcessingMode::Cut {
                    value
                } else {
                    None
                },
            }
            .into(),
        );
    }
    d
}
const TOTAL: f64 = 792.4311244550873;
const SPEEDS: [f64; 9] = [0.1, 0.2, 0.5, 1., 2., 5., 10., 20., 40.];
struct Corpus {
    parser: Value,
    render: Value,
}
impl Corpus {
    fn new() -> Self {
        Self {
            parser: serde_json::from_slice(include_bytes!(
                "../../tests/fixtures/specs/draft/fixtures/JOB-011/parser-observation.json"
            ))
            .unwrap(),
            render: serde_json::from_slice(include_bytes!(
                "../../tests/fixtures/specs/draft/fixtures/JOB-011/render-distance-reference.json"
            ))
            .unwrap(),
        }
    }
    fn verify(&self, t: &PlaybackTimeline) {
        assert_eq!(t.vertices.len(), 27);
        assert!((t.total_distance_mm - TOTAL).abs() < 1e-10);
        for ((v, p), r) in t
            .vertices
            .iter()
            .zip(self.parser["rows"].as_array().unwrap())
            .zip(self.render["rows"].as_array().unwrap())
        {
            assert_eq!(v.line_number, p["line"].as_u64().unwrap() as usize);
            assert_eq!(v.travel, p["G"] == "0");
            assert_eq!(v.style_token, p["power"].as_f64().unwrap());
            for (actual, i) in [(v.position.x, 0), (v.position.y, 1), (v.position.z, 2)] {
                assert_eq!(actual, r["storedPoint"][i].as_f64().unwrap());
            }
            assert!((v.cumulative_distance - r["viewerDistance"].as_f64().unwrap()).abs() < 1e-10);
        }
    }
    fn midpoint(&self, rng: &mut StdRng) -> (f64, [f64; 2]) {
        let rows = self.render["rows"].as_array().unwrap();
        let eligible: Vec<_> = (1..rows.len())
            .filter(|i| {
                rows[*i]["viewerDistance"].as_f64().unwrap()
                    - rows[*i - 1]["viewerDistance"].as_f64().unwrap()
                    > 1.
            })
            .collect();
        let i = eligible[rng.random_range(0..eligible.len())];
        let a = &rows[i - 1];
        let b = &rows[i];
        (
            (a["viewerDistance"].as_f64().unwrap() + b["viewerDistance"].as_f64().unwrap()) / 2.,
            [
                (a["storedPoint"][0].as_f64().unwrap() + b["storedPoint"][0].as_f64().unwrap())
                    / 2.,
                (a["storedPoint"][1].as_f64().unwrap() + b["storedPoint"][1].as_f64().unwrap())
                    / 2.,
            ],
        )
    }
}
struct ManualTime(Mutex<Instant>);
impl ManualTime {
    fn new() -> Self {
        Self(Mutex::new(Instant::now()))
    }
    fn advance(&self, duration: Duration) {
        let mut now = self.0.lock().unwrap();
        *now = now.checked_add(duration).unwrap();
    }
}
impl PlaybackTime for ManualTime {
    fn now(&self) -> Instant {
        *self.0.lock().unwrap()
    }
}
struct Run {
    c: Controller,
    time: Arc<ManualTime>,
    corpus: Corpus,
    trace: File,
    calls: usize,
    polls: usize,
}
impl Run {
    fn new(path: &std::path::Path, fonts: Arc<FontRegistry>) -> Self {
        fs::create_dir_all(path).unwrap();
        let mut c = Controller::with_fonts(fonts);
        c.load_json(&job004_document().to_json().unwrap()).unwrap();
        Self {
            c,
            time: Arc::new(ManualTime::new()),
            corpus: Corpus::new(),
            trace: File::create(path.join("trace.jsonl")).unwrap(),
            calls: 0,
            polls: 0,
        }
    }
    fn record(&mut self, v: Value) {
        writeln!(self.trace, "{v}").unwrap();
        self.trace.flush().unwrap();
    }
    fn state(&mut self) -> PlaybackSnapshot {
        self.polls += 1;
        self.c.get_prepared_preview().unwrap()
    }
    fn begin(&mut self) -> PlaybackSnapshot {
        self.calls += 1;
        let s = self
            .c
            .begin_prepared_preview_with_time(context(), self.time.clone())
            .unwrap();
        assert_eq!(s.mode, PlaybackMode::Artwork);
        assert!(!s.playing);
        assert_eq!(s.distance_mm, 0.);
        assert_eq!(s.speed_multiplier, 10.);
        assert!(!s.trajectory_visible);
        assert!(s.full_path_visible);
        assert_eq!(s.control_revision, 0);
        self.corpus
            .verify(&self.c.prepared_preview_local().unwrap().timeline);
        self.record(json!({"event":"begin","snapshot":s}));
        s
    }
    fn cmd(&mut self, command: C) -> Option<PlaybackSnapshot> {
        let s = self.state();
        self.calls += 1;
        let r = self
            .c
            .control_prepared_preview(&s.generation, s.control_revision, command)
            .unwrap();
        self.record(json!({"event":"control","generation":s.generation,"revision":s.control_revision,"command":command,"result":r}));
        r
    }
    fn path(&mut self) {
        self.cmd(C::ShowPath);
        assert_eq!(self.state().mode, PlaybackMode::Path);
    }
    fn reject(&mut self, command: C, generation: Option<&str>, revision: Option<u64>, code: &str) {
        let before = self.state();
        assert!(!before.playing);
        self.calls += 1;
        let r = self.c.control_prepared_preview(
            generation.unwrap_or(&before.generation),
            revision.unwrap_or(before.control_revision),
            command,
        );
        assert_eq!(r.unwrap_err().code, code);
        assert_eq!(self.state(), before);
        self.record(json!({"event":"refused","command":command,"code":code,"state":before}));
    }
    fn seek(&mut self, d: f64) {
        let s = self.cmd(C::Seek { distance_mm: d }).unwrap();
        assert_eq!(s.distance_mm, d);
        assert!(!s.playing);
        assert!(!s.full_path_visible);
    }
    fn check(&mut self, source: &[u8]) {
        assert_eq!(self.c.json().unwrap(), source);
        let local = self.c.prepared_preview_local().unwrap();
        self.corpus.verify(&local.timeline);
        assert!(!local.snapshot.machine_sequence_verified);
        assert!(!local.snapshot.device_acceptance_verified);
        assert_eq!(local.snapshot.projection, "planar_xy");
        assert!(!local.snapshot.playing);
    }
}
fn root() -> PathBuf {
    std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target"))
        .join("playback-sequences")
        .join(format!("batch-{:032x}", rand::random::<u128>()))
}
fn fonts() -> Arc<FontRegistry> {
    FontRegistry::bundled()
}
#[test]
fn playback_oracle_rejects_wrong_distance_and_position() {
    let mut f = Run::new(&root().join("oracle"), fonts());
    f.begin();
    let t = f.c.prepared_preview_local().unwrap().timeline;
    let mut wrong = (*t).clone();
    wrong.vertices[5].cumulative_distance += 1.;
    assert!(std::panic::catch_unwind(|| f.corpus.verify(&wrong)).is_err());
    let mut wrong = (*t).clone();
    wrong.vertices[5].position.x += 1.;
    assert!(std::panic::catch_unwind(|| f.corpus.verify(&wrong)).is_err());
}
#[test]
fn seeded_public_playback_workflows() {
    let count = std::env::var("LASERCRAFT_PLAYBACK_SEEDS")
        .map(|v| v.parse::<u64>().unwrap())
        .unwrap_or(1);
    assert!((1..=100).contains(&count));
    let root = root();
    fs::create_dir_all(&root).unwrap();
    let fonts = fonts();
    let mut totals = [0usize; 11];
    for seed in 0..count {
        let mut f = Run::new(&root.join(format!("seed-{seed:03}")), fonts.clone());
        let mut rng = StdRng::seed_from_u64(seed);
        let source = f.c.json().unwrap();
        f.record(json!({"event":"source","seed":seed,"test_sha256":format!("{:x}",Sha256::digest(include_bytes!("playback_sequences.rs"))),"playback_sha256":format!("{:x}",Sha256::digest(include_bytes!("../../src/playback.rs"))),"job004_sha256":format!("{:x}",Sha256::digest(include_bytes!("../../tests/fixtures/specs/draft/fixtures/JOB-004/score-cut-repeat.json"))),"parser_sha256":format!("{:x}",Sha256::digest(include_bytes!("../../tests/fixtures/specs/draft/fixtures/JOB-011/parser-observation.json"))),"render_sha256":format!("{:x}",Sha256::digest(include_bytes!("../../tests/fixtures/specs/draft/fixtures/JOB-011/render-distance-reference.json"))),"scope":"sameController; source-derived fixture; explicit controlled monotonic playback clock; no machine/native proof"}));
        f.begin();
        for step in 0..100 {
            let kind = if step < 11 {
                step
            } else {
                rng.random_range(0..11)
            };
            totals[kind] += 1;
            f.record(
                json!({"event":"before","step":step,"kind":kind,"calls":f.calls,"polls":f.polls}),
            );
            f.path();
            match kind {
                0 => {
                    f.cmd(C::ShowArtwork);
                    let s = f.state();
                    assert_eq!(s.mode, PlaybackMode::Artwork);
                    assert_eq!(s.distance_mm, 0.);
                    assert_eq!(s.speed_multiplier, 10.);
                    assert!(!s.trajectory_visible);
                    assert!(s.full_path_visible);
                    f.reject(C::Play, None, None, "invalid_preview_mode");
                    f.path();
                }
                1 => {
                    let (d, p) = f.corpus.midpoint(&mut rng);
                    f.seek(d);
                    let actual = f.state().position.unwrap();
                    assert!((actual.x - p[0]).abs() < 1e-8);
                    assert!((actual.y - p[1]).abs() < 1e-8);
                    assert_eq!(actual.z, 0.);
                }
                2 => {
                    let speed = SPEEDS[rng.random_range(0..SPEEDS.len())];
                    let before = f.state();
                    let s = f.cmd(C::SetSpeed { multiplier: speed }).unwrap();
                    assert_eq!(s.speed_multiplier, speed);
                    assert_eq!(s.distance_mm, before.distance_mm);
                    assert_eq!(
                        s.control_revision,
                        before.control_revision + u64::from(before.speed_multiplier != speed)
                    );
                }
                3 => {
                    let before = f.state();
                    let s = f
                        .cmd(C::SetTrajectory {
                            visible: !before.trajectory_visible,
                        })
                        .unwrap();
                    assert_eq!(s.trajectory_visible, !before.trajectory_visible);
                    assert_eq!(s.distance_mm, before.distance_mm);
                    assert_eq!(s.control_revision, before.control_revision + 1);
                }
                4 => {
                    f.seek(0.);
                    f.cmd(C::SetSpeed { multiplier: 1. });
                    let playing = f.cmd(C::Play).unwrap();
                    assert!(playing.playing);
                    assert_eq!(playing.distance_mm, 0.);
                    f.time.advance(Duration::from_millis(250));
                    assert_eq!(f.state().distance_mm, 15.);
                    f.cmd(C::SetSpeed { multiplier: 2. });
                    f.time.advance(Duration::from_millis(250));
                    let paused = f.cmd(C::Pause).unwrap();
                    assert_eq!(paused.distance_mm, 45.);
                    assert!(!paused.playing);
                    f.time.advance(Duration::from_secs(10));
                    assert_eq!(f.state(), paused);
                    f.cmd(C::Play);
                    f.time.advance(Duration::from_millis(125));
                    let paused = f.cmd(C::Pause).unwrap();
                    assert_eq!(paused.distance_mm, 60.);
                    assert!(!paused.playing);
                    f.seek(0.);
                }
                5 => {
                    for value in [-1., TOTAL + 1., f64::INFINITY, f64::NAN] {
                        f.reject(
                            C::Seek { distance_mm: value },
                            None,
                            None,
                            "validation_error",
                        );
                    }
                    f.reject(
                        C::SetSpeed { multiplier: 3. },
                        None,
                        None,
                        "validation_error",
                    );
                    f.seek(0.);
                }
                6 => {
                    f.reject(
                        C::Pause,
                        Some("stale-generation"),
                        None,
                        "stale_prepared_preview",
                    );
                    let revision = f.state().control_revision;
                    let visible = !f.state().trajectory_visible;
                    f.cmd(C::SetTrajectory { visible });
                    f.reject(C::Pause, None, Some(revision), "stale_prepared_preview");
                    f.seek(0.);
                }
                7 => {
                    let before = f.state();
                    let mut invalid = context();
                    invalid.manual_distance_mm = None;
                    f.calls += 1;
                    assert!(
                        f.c.begin_prepared_preview_with_time(invalid, f.time.clone())
                            .is_err()
                    );
                    assert_eq!(f.state(), before);
                    let new = f.begin();
                    assert_ne!(new.generation, before.generation);
                    f.reject(
                        C::ShowPath,
                        Some(&before.generation),
                        Some(before.control_revision),
                        "stale_prepared_preview",
                    );
                    f.path();
                }
                8 => {
                    let old = f.state();
                    f.calls += 2;
                    f.c.add_rectangle(100., 100., 2., 3.).unwrap();
                    assert!(f.c.get_prepared_preview().is_none());
                    assert!(f.c.undo());
                    assert!(f.c.get_prepared_preview().is_none());
                    assert_eq!(f.c.json().unwrap(), source);
                    f.calls += 1;
                    assert_eq!(
                        f.c.control_prepared_preview(
                            &old.generation,
                            old.control_revision,
                            C::Pause
                        )
                        .unwrap_err()
                        .code,
                        "no_prepared_preview"
                    );
                    let new = f.begin();
                    assert_ne!(new.generation, old.generation);
                    f.path();
                }
                9 => {
                    f.seek(TOTAL - 60.);
                    f.cmd(C::SetSpeed { multiplier: 1. });
                    f.cmd(C::Play);
                    f.time.advance(Duration::from_millis(999));
                    let before = f.state();
                    assert!(before.playing);
                    assert!((before.distance_mm - (TOTAL - 0.06)).abs() < 1e-10);
                    f.time.advance(Duration::from_millis(1));
                    let end = f.state();
                    f.record(json!({"event":"exact_end_observation","distance":end.distance_mm,"total":TOTAL,"remaining":TOTAL-end.distance_mm,"playing":end.playing}));
                    assert!(!end.playing, "exact end: {end:?}");
                    assert_eq!(end.distance_mm, TOTAL);
                    assert_eq!(end.position.unwrap().x, 0.);
                    f.time.advance(Duration::from_secs(50));
                    assert_eq!(f.state(), end);
                    let restarted = f.cmd(C::Play).unwrap();
                    assert!(restarted.playing);
                    assert_eq!(restarted.distance_mm, 0.);
                    f.time.advance(Duration::from_millis(100));
                    let paused = f.cmd(C::Pause).unwrap();
                    assert_eq!(paused.distance_mm, 6.);
                    assert!(!paused.playing);
                    f.seek(TOTAL);
                }
                10 => {
                    let old = f.state();
                    assert!(f.cmd(C::Close).is_none());
                    assert!(f.c.get_prepared_preview().is_none());
                    f.calls += 1;
                    assert_eq!(
                        f.c.control_prepared_preview(
                            &old.generation,
                            old.control_revision,
                            C::Play
                        )
                        .unwrap_err()
                        .code,
                        "no_prepared_preview"
                    );
                    let new = f.begin();
                    assert_ne!(new.generation, old.generation);
                    f.path();
                }
                _ => unreachable!(),
            };
            f.check(&source);
            let s = f.state();
            f.record(json!({"event":"after","step":step,"kind":kind,"snapshot":s,"calls":f.calls,"polls":f.polls}));
        }
        f.cmd(C::Close);
        assert!(f.c.get_prepared_preview().is_none());
        f.record(json!({"event":"complete","workflows":100,"calls":f.calls,"polls":f.polls}));
        eprintln!("Playback seed{seed}: {}", root.display());
    }
    fs::write(
        root.join("summary.json"),
        serde_json::to_vec_pretty(&json!({"seeds":count,"workflows":count*100,"classes":totals}))
            .unwrap(),
    )
    .unwrap();
}

#[test]
fn clock_is_retained_exactly_and_released_on_replace_close_and_source_change() {
    let mut c = Controller::with_fonts(fonts());
    c.load_json(&job004_document().to_json().unwrap()).unwrap();
    let first = Arc::new(ManualTime::new());
    let weak = Arc::downgrade(&first);
    c.begin_prepared_preview_with_time(context(), first.clone())
        .unwrap();
    assert_eq!(Arc::strong_count(&first), 2);
    let refused = Arc::new(ManualTime::new());
    let mut invalid = context();
    invalid.manual_distance_mm = None;
    assert_eq!(
        c.begin_prepared_preview_with_time(invalid, refused.clone())
            .unwrap_err()
            .code,
        "validation_error"
    );
    assert_eq!(Arc::strong_count(&refused), 1);
    assert_eq!(Arc::strong_count(&first), 2);
    drop(first);
    assert!(weak.upgrade().is_some());
    let next = Arc::new(ManualTime::new());
    let s = c
        .begin_prepared_preview_with_time(context(), next.clone())
        .unwrap();
    assert!(weak.upgrade().is_none());
    assert_eq!(Arc::strong_count(&next), 2);
    c.control_prepared_preview(&s.generation, s.control_revision, C::Close)
        .unwrap();
    assert_eq!(Arc::strong_count(&next), 1);
    c.begin_prepared_preview_with_time(context(), next.clone())
        .unwrap();
    c.load_json(&Document::default().to_json().unwrap())
        .unwrap();
    assert!(c.get_prepared_preview().is_none());
    assert_eq!(Arc::strong_count(&next), 1);
}
