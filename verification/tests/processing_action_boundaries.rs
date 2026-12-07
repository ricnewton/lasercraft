//! PS1: finite shared-action boundaries, not new compiler/geometry or adapter proof.
#[path = "processing_action_boundaries/seven_cells.rs"]
mod seven_cells;

use lasercraft::{
    device::DeviceOwner,
    material_context::{FillSettings, VectorOperation},
    session::{
        LiveReply, LiveRequest, NetworkServices, SessionDependencies, SessionHandle, SessionOwner,
    },
    text::FontRegistry,
};
use serde_json::{Value, json};
use std::path::PathBuf;
fn shape(id: u64) -> Value {
    json!({"kind":"shape","id":id})
}
fn group(id: u64) -> Value {
    json!({"kind":"group","id":id})
}
fn profile() -> Value {
    json!({"active_mode":"score","score":{"power_percent":11.,"speed_mm_s":21.,"passes":2},"cut":{"power_percent":31.,"speed_mm_s":41.,"passes":3}})
}
struct Fixture {
    _owner: SessionOwner,
    h: SessionHandle,
    a: u64,
    b: u64,
    c: u64,
    sentinel: u64,
    inner: u64,
    outer: u64,
    bitmap: [u64; 2],
}
impl Fixture {
    fn new() -> Self {
        let owner = SessionOwner::new_with_dependencies(SessionDependencies {
            device: DeviceOwner::new(None),
            fonts: FontRegistry::bundled(),
            network_services: NetworkServices::Disabled,
        })
        .unwrap();
        let h = owner.client();
        let a = h.add_rectangle(10., 20., 8., 9.).unwrap();
        let b = h.add_rectangle(30., 20., 8., 9.).unwrap();
        let c = h.add_rectangle(50., 20., 8., 9.).unwrap();
        let sentinel = h.add_rectangle(70., 20., 8., 9.).unwrap();
        let mut f = Self {
            _owner: owner,
            h,
            a,
            b,
            c,
            sentinel,
            inner: 0,
            outer: 0,
            bitmap: [0; 2],
        };
        for id in [a, b, c] {
            for (mode, power, speed, passes) in [("score", 11., 21., 2), ("cut", 31., 41., 3)] {
                f.ok("set_process_settings",json!({"id":id,"mode":mode,"settings":{"power_percent":power,"speed_mm_s":speed,"passes":passes}}));
            }
        }
        f.select(vec![shape(a)]);
        f.ok("set_targets_output",json!({"scope":{"canvas":"primary","target":"project_primary","mode":"laser_plane"},"targets":[shape(a)],"enabled":false,"expected_selection_epoch":f.epoch()}));
        f.select(vec![shape(a), shape(b)]);
        f.inner = f.ok(
            "group_targets",
            json!({"targets":[shape(a),shape(b)],"expected_selection_epoch":f.epoch()}),
        )["group_id"]
            .as_u64()
            .unwrap();
        f.select(vec![group(f.inner), shape(c)]);
        f.outer = f.ok(
            "group_targets",
            json!({"targets":[group(f.inner),shape(c)],"expected_selection_epoch":f.epoch()}),
        )["group_id"]
            .as_u64()
            .unwrap();
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../tests/fixtures/specs/draft/fixtures/UI-019/opaque-asymmetric.png");
        for i in 0..2 {
            f.ok("import_bitmap_file", json!({"path":path,"width_mm":10.}));
            f.bitmap[i] = f.h.document().shapes.last().unwrap().id();
        }
        f.ok("copy_processing_settings", json!({"targets":[shape(a)]}));
        f
    }
    fn epoch(&self) -> u64 {
        self.h.editor_snapshot().1.selection_epoch
    }
    fn req(&self, action: &str, args: Value) -> LiveRequest {
        let m = self.h.metadata();
        LiveRequest {
            action: action.into(),
            arguments: args,
            expected_document_id: Some(m.document_id),
            expected_revision: Some(m.revision),
            discard_document_id: None,
        }
    }
    fn call(&self, action: &str, args: Value) -> LiveReply {
        self.h.request(self.req(action, args))
    }
    fn ok(&self, action: &str, args: Value) -> Value {
        let r = self.call(action, args);
        assert!(r.ok, "{action}: {r:?}");
        r.result.unwrap()
    }
    fn select(&self, targets: Vec<Value>) {
        self.ok(
            "select_targets",
            json!({"targets":targets,"change":"replace","expected_selection_epoch":self.epoch()}),
        );
    }
    fn clipboard(&self) -> Value {
        self.ok("processing_clipboard_status", json!({}))
    }
    fn buffer_effect(&self) {
        let before = self.h.document();
        let status = self.clipboard();
        let generation = status["generation"].as_u64().unwrap();
        self.ok(
            "paste_processing_settings",
            json!({"targets":[shape(self.sentinel)],"expected_clipboard_generation":generation}),
        );
        let d = self.h.document();
        let p = d
            .processing_settings
            .iter()
            .find(|p| p.shape_id == self.sentinel)
            .unwrap();
        assert_eq!(p.active_operation, VectorOperation::Score);
        assert_eq!(json!(p.score.settings), profile()["score"]);
        assert!(!d.output_enabled(lasercraft::output::OutputScope::PRIMARY, self.sentinel));
        assert_eq!(self.clipboard(), status);
        self.ok("undo", json!({}));
        assert_eq!(self.h.document(), before);
    }
    fn refused_then(&self, request: LiveRequest, code: &str, good: Value) -> Value {
        let editor = self.h.editor_snapshot();
        let buffer = self.clipboard();
        let action = request.action.clone();
        let expected_query = (!action.starts_with("set_")).then(|| self.ok(&action, good.clone()));
        let r = self.h.request(request);
        assert!(!r.ok, "{action}: {r:?}");
        assert_eq!(r.code.as_deref(), Some(code), "{r:?}");
        assert_eq!(self.h.editor_snapshot(), editor);
        assert_eq!(self.clipboard(), buffer);
        let value = self.ok(&action, good);
        if let Some(expected) = expected_query {
            assert_eq!(value, expected);
        }
        self.buffer_effect();
        value
    }
    fn query_exact(&self, action: &str, args: Value, expected: Value) {
        let before = self.h.editor_snapshot();
        let b = self.clipboard();
        assert_eq!(self.ok(action, args), expected);
        assert_eq!(self.h.editor_snapshot(), before);
        assert_eq!(self.clipboard(), b);
    }
    fn fill_args(&self, settings: FillSettings) -> Value {
        json!({"shape_id":self.a,"settings":settings,"expected_selection_epoch":self.epoch()})
    }
}
#[test]
fn full_fill_and_nested_group_mode_literal_effects_and_refusal_recovery() {
    let f = Fixture::new();
    let settings = FillSettings {
        power_percent: 57.,
        speed_mm_s: 67.,
        passes: 4,
        density_lines_per_cm: 120,
        ..Default::default()
    };
    let before = f.h.document();
    let mut expected = before.clone();
    expected
        .processing_settings
        .iter_mut()
        .find(|p| p.shape_id == f.a)
        .unwrap()
        .fill
        .settings = settings.clone();
    expected
        .processing_settings
        .iter_mut()
        .find(|p| p.shape_id == f.a)
        .unwrap()
        .fill
        .origin = lasercraft::material_context::ProfileOrigin::Custom;
    f.ok("set_fill_settings", f.fill_args(settings.clone()));
    assert_eq!(f.h.document(), expected);
    for bad in [
        json!({"shape_id":f.a,"settings":null,"expected_selection_epoch":f.epoch()}),
        json!({"shape_id":f.a,"settings":{"power_percent":1.},"expected_selection_epoch":f.epoch()}),
        {
            let mut a = f.fill_args(settings.clone());
            a["extra"] = json!(1);
            a
        },
    ] {
        f.refused_then(
            f.req("set_fill_settings", bad),
            "invalid_arguments",
            f.fill_args(settings.clone()),
        );
    }
    for (id, settings_bad) in [
        (u64::MAX, settings.clone()),
        (f.bitmap[0], settings.clone()),
        (
            f.a,
            FillSettings {
                scan_angle_degrees: 181.,
                ..settings.clone()
            },
        ),
        (
            f.a,
            FillSettings {
                power_percent: 101.,
                ..settings.clone()
            },
        ),
    ] {
        let mut a = f.fill_args(settings_bad);
        a["shape_id"] = json!(id);
        f.refused_then(
            f.req("set_fill_settings", a),
            "validation_error",
            f.fill_args(settings.clone()),
        );
    }
    let old_epoch = f.epoch();
    f.select(vec![shape(f.a)]);
    f.select(vec![shape(f.b)]);
    assert_ne!(old_epoch, f.epoch());
    let mut stale = f.fill_args(settings.clone());
    stale["expected_selection_epoch"] = json!(old_epoch);
    f.refused_then(
        f.req("set_fill_settings", stale),
        "validation_error",
        f.fill_args(settings.clone()),
    );
    let mut expected = f.h.document();
    for p in &mut expected.processing_settings {
        if [f.a, f.b, f.c].contains(&p.shape_id) {
            p.active_operation = VectorOperation::Cut;
        }
    }
    let good = json!({"group_id":f.outer,"mode":"cut"});
    f.ok("set_group_processing_mode", good.clone());
    assert_eq!(f.h.document(), expected);
    for bad in [
        json!({"group_id":f.outer,"mode":null}),
        json!({"group_id":f.outer,"mode":"cut","extra":0}),
        json!({"group_id":f.outer}),
    ] {
        f.refused_then(
            f.req("set_group_processing_mode", bad),
            "invalid_arguments",
            good.clone(),
        );
    }
    for id in [u64::MAX, f.sentinel] {
        f.refused_then(
            f.req(
                "set_group_processing_mode",
                json!({"group_id":id,"mode":"cut"}),
            ),
            "validation_error",
            good.clone(),
        );
    }
}
#[test]
fn local_processing_queries_return_literal_uniform_mixed_and_engrave_values() {
    let f = Fixture::new();
    let expected = json!({"processing_settings":profile()});
    for (route, args) in [
        ("processing_settings", json!({"id":f.a})),
        ("group_processing_settings", json!({"group_id":f.outer})),
        (
            "targets_processing_settings",
            json!({"targets":[group(f.outer)]}),
        ),
    ] {
        f.query_exact(route, args, expected.clone());
    }
    f.ok(
        "set_process_settings",
        json!({"id":f.b,"mode":"cut","settings":{"power_percent":32.,"speed_mm_s":42.,"passes":4}}),
    );
    f.query_exact(
        "group_processing_settings",
        json!({"group_id":f.outer}),
        json!({"processing_settings":null}),
    );
    f.query_exact(
        "targets_processing_settings",
        json!({"targets":[shape(f.a),shape(f.b)]}),
        json!({"processing_settings":null}),
    );
    let targets = vec![shape(f.bitmap[0]), shape(f.bitmap[1])];
    let engrave = json!({"power_percent":7.,"speed_mm_s":37.,"passes":2,"density_lines_cm":60,"mode":"grayscale","adjust":{"brightness":0.,"contrast":0.,"gamma":1.,"invert":false,"sharpen":0.}});
    f.select(targets.clone());
    f.ok(
        "set_engrave_settings",
        json!({"targets":targets,"settings":engrave,"expected_selection_epoch":f.epoch()}),
    );
    f.query_exact(
        "common_engrave_settings",
        json!({"targets":targets}),
        json!({"engrave_settings":engrave}),
    );
    f.select(vec![shape(f.bitmap[1])]);
    f.ok("set_engrave_settings",json!({"targets":[shape(f.bitmap[1])],"settings":{"power_percent":8.,"speed_mm_s":38.,"passes":3,"density_lines_cm":60},"expected_selection_epoch":f.epoch()}));
    f.query_exact(
        "common_engrave_settings",
        json!({"targets":targets}),
        json!({"engrave_settings":null}),
    );
    let cases = [
        (
            "processing_settings",
            json!({"id":f.a}),
            json!({"id":u64::MAX}),
            "validation_error",
        ),
        (
            "group_processing_settings",
            json!({"group_id":f.inner}),
            json!({"group_id":u64::MAX}),
            "validation_error",
        ),
        (
            "targets_processing_settings",
            json!({"targets":[shape(f.a)]}),
            json!({"targets":[shape(f.a),shape(u64::MAX)]}),
            "validation_error",
        ),
        (
            "common_engrave_settings",
            json!({"targets":[shape(f.bitmap[0])]}),
            json!({"targets":[shape(f.bitmap[0]),shape(f.a)]}),
            "unsupported_raster",
        ),
    ];
    for (route, good, bad, code) in cases {
        f.refused_then(f.req(route, bad), code, good.clone());
        for malformed in [
            Value::Null,
            {
                let mut v = good.clone();
                v["unexpected"] = json!(true);
                v
            },
            json!({}),
        ] {
            f.refused_then(f.req(route, malformed), "invalid_arguments", good.clone());
        }
    }
    f.refused_then(
        f.req(
            "common_engrave_settings",
            json!({"targets":[shape(u64::MAX)]}),
        ),
        "invalid_raster",
        json!({"targets":[shape(f.bitmap[0])]}),
    );
}
#[test]
fn setters_refuse_captured_sources_while_queries_read_current_state() {
    let f = Fixture::new();
    let fill = FillSettings {
        power_percent: 57.,
        ..Default::default()
    };
    let routes = [
        ("set_fill_settings", f.fill_args(fill)),
        (
            "set_group_processing_mode",
            json!({"group_id":f.outer,"mode":"cut"}),
        ),
        ("group_processing_settings", json!({"group_id":f.outer})),
        (
            "common_engrave_settings",
            json!({"targets":[shape(f.bitmap[0])]}),
        ),
        (
            "targets_processing_settings",
            json!({"targets":[shape(f.a)]}),
        ),
        ("processing_settings", json!({"id":f.a})),
    ];
    let old = f.h.metadata();
    f.ok("rename_project", json!({"name":"actual-revision-advance"}));
    assert!(f.h.metadata().revision > old.revision);
    for (route, good) in &routes {
        let mut stale = f.req(route, good.clone());
        stale.expected_revision = Some(old.revision);
        if route.starts_with("set_") {
            f.refused_then(stale, "stale_revision", good.clone());
        } else {
            // These four read-only routes deliberately ignore optional envelope guards.
            let before = f.h.editor_snapshot();
            let buffer = f.clipboard();
            let got = f.h.request(stale);
            assert!(got.ok, "{got:?}");
            let expected = match *route {
                "common_engrave_settings" => {
                    json!({"engrave_settings":{"power_percent":1.,"speed_mm_s":80.,"passes":1,"density_lines_cm":60,"mode":"grayscale","adjust":{"brightness":0.,"contrast":0.,"gamma":1.,"invert":false,"sharpen":0.}}})
                }
                _ => {
                    let mut p = profile();
                    p["active_mode"] = json!("cut");
                    json!({"processing_settings":p})
                }
            };
            assert_eq!(got.result.unwrap(), expected);
            assert_eq!(f.h.editor_snapshot(), before);
            assert_eq!(f.clipboard(), buffer);
            f.query_exact(route, good.clone(), expected);
        }
    }
    let path = PathBuf::from(std::env::var_os("HOME").unwrap()).join("ps1-public-document.lcraft");
    f.ok("save_file", json!({"path":path}));
    assert!(f.h.action("new_document", json!({}), true).ok);
    f.ok("open_file", json!({"path":path}));
    assert_ne!(f.h.metadata().document_id, old.document_id);
    f.ok("set_processing_mode", json!({"id":f.a,"mode":"score"}));
    f.ok("copy_processing_settings", json!({"targets":[shape(f.a)]}));
    for (route, args) in routes {
        let mut good = args;
        if route == "set_fill_settings" {
            good["expected_selection_epoch"] = json!(f.epoch());
        }
        let mut stale = f.req(route, good.clone());
        stale.expected_document_id = Some(old.document_id.clone());
        if route.starts_with("set_") {
            f.refused_then(stale, "stale_revision", good);
        } else {
            let before = f.h.editor_snapshot();
            let buffer = f.clipboard();
            let got = f.h.request(stale);
            assert!(got.ok, "{got:?}");
            let expected = match route {
                "common_engrave_settings" => {
                    json!({"engrave_settings":{"power_percent":1.,"speed_mm_s":80.,"passes":1,"density_lines_cm":60,"mode":"grayscale","adjust":{"brightness":0.,"contrast":0.,"gamma":1.,"invert":false,"sharpen":0.}}})
                }
                _ => {
                    let mut p = profile();
                    p["active_mode"] = json!("cut");
                    json!({"processing_settings":p})
                }
            };
            assert_eq!(got.result.unwrap(), expected);
            assert_eq!(f.h.editor_snapshot(), before);
            assert_eq!(f.clipboard(), buffer);
            f.query_exact(route, good, expected);
        }
    }
}
