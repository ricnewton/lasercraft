//! Finite public Session visualization-clock boundaries, not machine time.
//! Literal rectangle perimeter is authored independently of the compiler/parser.
#[path = "session_playback_time/boundaries.rs"]
mod boundaries;

use lasercraft::{
    device::DeviceOwner,
    job::{MaterialCategory, PlanarJobContext, PlanarSetupProfile},
    playback::PlaybackTime,
    score::PlanarTranslation,
    session::{
        LiveReply, LiveRequest, NetworkServices, SessionDependencies, SessionHandle, SessionOwner,
        ShapeDrawKind,
    },
    text::FontRegistry,
};
use serde_json::{Value, json};
use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
fn record(kind: &str, value: Value) {
    use std::io::Write;
    let base = std::env::var_os("CARGO_TARGET_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/reliability")
        });
    let dir = base
        .join("session-playback-time")
        .join(std::process::id().to_string());
    std::fs::create_dir_all(&dir).unwrap();
    let thread = std::thread::current();
    let name = thread.name().unwrap_or("unnamed").replace("::", "-");
    let path = dir.join(format!("{name}.jsonl"));
    let mut out = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .unwrap();
    writeln!(out, "{}", json!({"kind":kind,"value":value})).unwrap();
}

struct Clock {
    base: Instant,
    millis: AtomicU64,
}
impl Clock {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            base: Instant::now(),
            millis: AtomicU64::new(0),
        })
    }
    fn advance(&self, ms: u64) {
        self.millis.fetch_add(ms, Ordering::SeqCst);
    }
}
impl PlaybackTime for Clock {
    fn now(&self) -> Instant {
        self.base + Duration::from_millis(self.millis.load(Ordering::SeqCst))
    }
}
fn context() -> PlanarJobContext {
    PlanarJobContext {
        profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
        material_category: MaterialCategory::Plastic,
        translation: PlanarTranslation::explicit_offline(0., 0.),
        manual_distance_mm: Some(10.),
    }
}
fn fixture() -> (SessionOwner, SessionHandle) {
    use sha2::{Digest, Sha256};
    record(
        "source_bindings",
        json!({
        "test":format!("{:x}",Sha256::digest(include_bytes!("session_playback_time.rs"))),
        "session":format!("{:x}",Sha256::digest(include_bytes!("../../src/session.rs"))),
        "automation":format!("{:x}",Sha256::digest(include_bytes!("../../src/automation.rs"))),
        "playback":format!("{:x}",Sha256::digest(include_bytes!("../../src/playback.rs")))}),
    );
    let owner = SessionOwner::new_with_dependencies(SessionDependencies {
        device: DeviceOwner::new(None),
        fonts: FontRegistry::bundled(),
        network_services: NetworkServices::Disabled,
    })
    .unwrap();
    let s = owner.client();
    let id = s.add_rectangle(0., 0., 30., 40.).unwrap();
    ok(action(
        &s,
        "set_processing_mode",
        json!({"id":id,"mode":"score"}),
        true,
    ));
    ok(action(
        &s,
        "set_score_settings",
        json!({"id":id,"settings":{"power_percent":20.,"speed_mm_s":80.}}),
        true,
    ));
    (owner, s)
}
fn action(s: &SessionHandle, name: &str, args: Value, guarded: bool) -> LiveReply {
    let m = s.metadata();
    s.request(LiveRequest {
        action: name.into(),
        arguments: args,
        expected_document_id: guarded.then_some(m.document_id),
        expected_revision: guarded.then_some(m.revision),
        discard_document_id: None,
    })
}
fn ok(r: LiveReply) -> Value {
    record("accepted_reply", serde_json::to_value(&r).unwrap());
    assert!(r.ok, "{r:?}");
    r.result.unwrap()
}
fn refused(r: LiveReply, code: &str) {
    record("refused_reply", serde_json::to_value(&r).unwrap());
    assert!(!r.ok, "{r:?}");
    assert_eq!(r.code.as_deref(), Some(code), "{r:?}");
}
fn begin(s: &SessionHandle, c: Arc<dyn PlaybackTime>) -> Value {
    let m = s.metadata();
    ok(s.begin_prepared_preview_with_time(&m.document_id,m.revision,context(),c))["prepared_preview"].clone()
}
fn get(s: &SessionHandle) -> Value {
    ok(action(s, "get_prepared_preview", json!({}), false))["prepared_preview"].clone()
}
fn control(s: &SessionHandle, previous: &Value, command: Value) -> Value {
    ok(action(
        s,
        "control_prepared_preview",
        json!({"expected_generation":previous["generation"],
        "expected_control_revision":previous["control_revision"],"command":command}),
        true,
    ))["prepared_preview"]
        .clone()
}
fn command(s: &SessionHandle, kind: &str) -> Value {
    control(s, &get(s), json!({"kind":kind}))
}
fn near(actual: f64, expected: f64) {
    assert!(
        (actual - expected).abs() < 1e-9,
        "{actual} != literal {expected}"
    );
}
fn checkpoint(v: &Value, d: f64, x: f64, y: f64, playing: bool) {
    near(v["total_distance_mm"].as_f64().unwrap(), 140.);
    near(v["distance_mm"].as_f64().unwrap(), d);
    near(v["position"]["x"].as_f64().unwrap(), x);
    near(v["position"]["y"].as_f64().unwrap(), y);
    near(v["position"]["z"].as_f64().unwrap(), 0.);
    assert_eq!(v["playing"], playing);
    assert_eq!(v["machine_sequence_verified"], false);
    assert_eq!(v["device_acceptance_verified"], false);
    record(
        "literal_checkpoint",
        json!({"actual":v,"literal":{"distance":d,"x":x,"y":y,"playing":playing}}),
    );
}
fn preserved(s: &SessionHandle, doc: &Value, meta: &Value) {
    assert_eq!(serde_json::to_value(s.document()).unwrap(), *doc);
    assert_eq!(serde_json::to_value(s.metadata()).unwrap(), *meta);
}
#[test]
fn guarded_elapsed_controls_follow_literal_perimeter_and_preserve_history() {
    let (owner, s) = fixture();
    let clock = Clock::new();
    let doc = serde_json::to_value(s.document()).unwrap();
    let meta = serde_json::to_value(s.metadata()).unwrap();
    let first = begin(&s, clock.clone());
    assert_eq!(first["mode"], "artwork");
    checkpoint(&first, 0., 0., 0., false);
    let path = control(&s, &first, json!({"kind":"show_path"}));
    let speed = control(&s, &path, json!({"kind":"set_speed","multiplier":1.}));
    let play = control(&s, &speed, json!({"kind":"play"}));
    clock.advance(250);
    // Genuine captured earlier control revision while the same model is playing.
    refused(
        action(
            &s,
            "control_prepared_preview",
            json!({"expected_generation":path["generation"],
        "expected_control_revision":path["control_revision"],"command":{"kind":"close"}}),
            true,
        ),
        "stale_prepared_preview",
    );
    refused(
        action(
            &s,
            "control_prepared_preview",
            json!({"expected_generation":play["generation"],
        "expected_control_revision":play["control_revision"],"command":{"kind":"set_speed","multiplier":3.}}),
            true,
        ),
        "validation_error",
    );
    refused(
        action(
            &s,
            "control_prepared_preview",
            json!({"expected_generation":play["generation"],
        "expected_control_revision":play["control_revision"],"command":{"kind":"pause","extra":true}}),
            true,
        ),
        "invalid_arguments",
    );
    let at15 = get(&s);
    checkpoint(&at15, 15., 15., 0., true);
    assert_eq!(at15["control_revision"], play["control_revision"]);
    let visible = control(&s, &at15, json!({"kind":"set_trajectory","visible":true}));
    clock.advance(250);
    checkpoint(&get(&s), 30., 30., 0., true);
    let pause = control(&s, &visible, json!({"kind":"pause"}));
    checkpoint(&pause, 30., 30., 0., false);
    clock.advance(1000);
    assert_eq!(get(&s), pause);
    let fast = control(&s, &pause, json!({"kind":"set_speed","multiplier":2.}));
    control(&s, &fast, json!({"kind":"play"}));
    clock.advance(250);
    checkpoint(&get(&s), 60., 30., 30., true);
    let seek = control(&s, &get(&s), json!({"kind":"seek","distance_mm":100.}));
    checkpoint(&seek, 100., 0., 40., false);
    clock.advance(1000);
    assert_eq!(get(&s), seek);
    let artwork = command(&s, "show_artwork");
    assert_eq!(artwork["mode"], "artwork");
    checkpoint(&artwork, 0., 0., 0., false);
    assert_eq!(artwork["speed_multiplier"], 10.);
    assert_eq!(artwork["trajectory_visible"], false);
    command(&s, "show_path");
    control(&s, &get(&s), json!({"kind":"set_speed","multiplier":1.}));
    command(&s, "play");
    clock.advance(1000);
    checkpoint(&get(&s), 60., 30., 30., true);
    clock.advance(1334);
    checkpoint(&get(&s), 140., 0., 0., false);
    checkpoint(&command(&s, "play"), 0., 0., 0., true);
    assert!(command(&s, "close").is_null());
    assert!(get(&s).is_null());
    preserved(&s, &doc, &meta);
    owner.shutdown(lasercraft::session::SHUTDOWN_LIMIT).unwrap();
}
#[test]
fn begin_uses_common_source_pending_edit_and_strict_serialized_guards() {
    let (owner, s) = fixture();
    let clock = Clock::new();
    let first = begin(&s, clock.clone());
    let m = s.metadata();
    let old_doc = m.document_id.clone();
    let old_revision = m.revision;
    let draw = s
        .begin_shape_draw(
            ShapeDrawKind::Rectangle,
            &m.document_id,
            m.revision,
            s.editor_snapshot().1.selection_epoch,
        )
        .unwrap();
    let rejected = Clock::new();
    let weak = Arc::downgrade(&rejected);
    refused(
        s.begin_prepared_preview_with_time(&m.document_id, m.revision, context(), rejected.clone()),
        "unfinished_rectangle",
    );
    drop(rejected);
    assert!(weak.upgrade().is_none());
    refused(
        action(&s, "get_prepared_preview", json!({}), false),
        "unfinished_rectangle",
    );
    assert!(s.cancel_shape_draw(draw));
    assert_eq!(get(&s), first);
    let mut invalid = context();
    invalid.manual_distance_mm = None;
    refused(
        s.begin_prepared_preview_with_time(&m.document_id, m.revision, invalid, clock.clone()),
        "validation_error",
    );
    assert_eq!(get(&s), first);
    // JSON never accepts a trusted provider or any other new field.
    refused(
        action(
            &s,
            "begin_prepared_preview",
            json!({"context":context(),"clock":"controlled"}),
            true,
        ),
        "invalid_arguments",
    );
    assert_eq!(get(&s), first);
    let normal = ok(action(
        &s,
        "begin_prepared_preview",
        json!({"context":context()}),
        true,
    ))["prepared_preview"]
        .clone();
    assert_eq!(normal["gcode_sha256"], first["gcode_sha256"]);
    checkpoint(&normal, 0., 0., 0., false);
    // Actual source revision captured before a real edit; stale Begin cannot replace its current viewer.
    s.add_rectangle(50., 60., 5., 7.).unwrap();
    assert!(get(&s).is_null());
    let current = begin(&s, clock.clone());
    refused(
        s.begin_prepared_preview_with_time(&old_doc, old_revision, context(), clock.clone()),
        "stale_revision",
    );
    assert_eq!(get(&s), current);
    let next = begin(&s, clock);
    assert_ne!(next["generation"], current["generation"]);
    refused(
        action(
            &s,
            "control_prepared_preview",
            json!({"expected_generation":current["generation"],
        "expected_control_revision":current["control_revision"],"command":{"kind":"show_path"}}),
            true,
        ),
        "stale_prepared_preview",
    );
    assert_eq!(get(&s), next);
    command(&s, "show_path");
    command(&s, "close");
    owner.shutdown(lasercraft::session::SHUTDOWN_LIMIT).unwrap();
}
#[test]
fn exact_provider_lifetime_follows_model_not_session_worker_owner() {
    let (owner, s) = fixture();
    let a = Clock::new();
    let wa = Arc::downgrade(&a);
    begin(&s, a.clone());
    drop(a);
    assert!(wa.upgrade().is_some());
    let b = Clock::new();
    let wb = Arc::downgrade(&b);
    begin(&s, b.clone());
    drop(b);
    assert!(wa.upgrade().is_none());
    assert!(wb.upgrade().is_some());
    command(&s, "close");
    assert!(wb.upgrade().is_none());
    let c = Clock::new();
    let wc = Arc::downgrade(&c);
    begin(&s, c.clone());
    drop(c);
    s.add_rectangle(100., 100., 5., 5.).unwrap();
    assert!(get(&s).is_null());
    assert!(wc.upgrade().is_none());
    let d = Clock::new();
    let wd = Arc::downgrade(&d);
    begin(&s, d.clone());
    drop(d);
    owner.shutdown(lasercraft::session::SHUTDOWN_LIMIT).unwrap();
    assert!(wd.upgrade().is_some());
    drop(owner);
    let state = command(&s, "show_path");
    assert_eq!(state["mode"], "path");
    let retained = wd.upgrade().unwrap();
    control(&s, &state, json!({"kind":"set_speed","multiplier":1.}));
    command(&s, "play");
    retained.advance(250);
    let running = get(&s);
    near(running["distance_mm"].as_f64().unwrap(), 15.);
    assert_eq!(running["playing"], true);
    drop(retained);
    assert!(wd.upgrade().is_some());
    drop(s);
    assert!(wd.upgrade().is_none());
}
#[test]
fn literal_checkpoint_oracle_rejects_wrong_geometry_and_distance() {
    let (_owner, s) = fixture();
    let clock = Clock::new();
    begin(&s, clock);
    let good = get(&s);
    checkpoint(&good, 0., 0., 0., false);
    for field in ["distance", "position"] {
        let mut bad = good.clone();
        if field == "distance" {
            bad["distance_mm"] = json!(1.);
        } else {
            bad["position"]["x"] = json!(1.);
        }
        assert!(std::panic::catch_unwind(|| checkpoint(&bad, 0., 0., 0., false)).is_err());
    }
}
