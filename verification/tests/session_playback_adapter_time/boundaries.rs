//! Real adapter forms absent from the earlier elapsed journey. Begin alone is
//! typed/injected setup; controls/Get use actual named CLI and MCP executables.
use super::*;
#[test]
#[ignore = "explicit built CLI/MCP gate: cargo build -p lasercraft --no-default-features --bin lasercraft-cli --bin lasercraft-mcp"]
fn malformed_get_and_all_nine_speed_values_cross_both_real_adapters() {
    let mut f = Fixture::new();
    let editor = f.s.editor_snapshot();
    f.record(json!({"kind":"boundary_source","source_sha256":hash(include_bytes!("boundaries.rs")),"literal_speeds":[0.1,0.2,0.5,1.,2.,5.,10.,20.,40.],"limits":"AdapterGetmalformedobject only; scalar/arrayGet and null/stringseek representation covered separately by Sessionchild, not this toolhelper. No extra shape/native/device scope."}));
    for primary in [Adapter::Cli, Adapter::Mcp] {
        let other = primary.other();
        let initial = f.typed_begin(Clock::new());
        let bad = f.call(
            primary,
            f.request("get_prepared_preview", json!({"unexpected":true}), false),
        );
        assert_eq!(bad["ok"], false);
        assert_eq!(bad["code"], "invalid_arguments");
        assert_eq!(f.get(other), initial);
        assert_eq!(f.s.editor_snapshot(), editor);
        let mut previous = f.control(primary, &initial, json!({"kind":"show_path"}));
        for speed in [0.1, 0.2, 0.5, 1., 2., 5., 10., 20., 40.] {
            let actual = f.control(
                primary,
                &previous,
                json!({"kind":"set_speed","multiplier":speed}),
            );
            let mut expected = previous.clone();
            expected["speed_multiplier"] = json!(speed);
            expected["control_revision"] =
                json!(previous["control_revision"].as_u64().unwrap() + 1);
            f.record(json!({"kind":"literal_serialized_speed","adapter":format!("{primary:?}"),"before":previous,"literal_speed":speed,"expected":expected,"actual":actual}));
            assert_eq!(actual, expected);
            assert_eq!(f.get(other), actual);
            f.checkpoint(&actual, 0., 0., 0., false);
            assert_eq!(f.s.editor_snapshot(), editor);
            previous = actual;
        }
        assert_eq!(
            f.control(
                primary,
                &previous,
                json!({"kind":"set_speed","multiplier":40.})
            ),
            previous
        );
        assert!(
            f.control(primary, &previous, json!({"kind":"close"}))
                .is_null()
        );
        assert!(f.get(other).is_null());
        assert_eq!(f.s.editor_snapshot(), editor);
    }
    f.finish();
}
