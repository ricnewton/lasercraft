//! PS3 finite real named-CLI/MCP refusal -> same-route recovery. No transport,
//! native, seeded corpus or independent default-profile correctness claim.
use super::*;
use lasercraft::{material_context::VectorOperation, model::Document};

fn setup(f: &Fixture, action: &str, args: Value) -> Value {
    let reply = f.s.action(action, args, true);
    assert!(reply.ok, "{reply:?}");
    reply.result.unwrap()
}
fn assert_document(actual: &Document, expected: &Document) {
    // Typed equality includes inactive profiles, origins, output, geometry,
    // ordering and all rectangle payloads; not serde-skipped Text layout.
    assert_eq!(actual, expected);
}
fn expected(before: &Document, route: &str, ids: &[u64], pass: u8) -> Document {
    let mut d = before.clone();
    for assignment in &mut d.processing_settings {
        if !ids.contains(&assignment.shape_id) {
            continue;
        }
        match route {
            "set_score_settings" => {
                assignment.score.settings.power_percent = 20. + f64::from(pass);
                assignment.score.settings.speed_mm_s = 80. + f64::from(pass);
            }
            "set_processing_mode" => {
                assignment.active_operation = if pass == 1 {
                    VectorOperation::Cut
                } else {
                    VectorOperation::Score
                }
            }
            "set_process_settings" => {
                assignment.cut.settings.power_percent = 40. + f64::from(pass);
                assignment.cut.settings.speed_mm_s = 22. + f64::from(pass);
                assignment.cut.settings.passes = 3 + pass;
            }
            "set_group_process_settings" => {
                assignment.score.settings.power_percent = 50. + f64::from(pass);
                assignment.score.settings.speed_mm_s = 42. + f64::from(pass);
                assignment.score.settings.passes = 5 + pass;
            }
            _ => unreachable!(),
        }
    }
    d
}
fn arguments(route: &str, id: u64, group: u64, pass: u8, invalid: bool) -> Value {
    let n = f64::from(pass);
    match route {
        "set_score_settings" => {
            json!({"id":id,"settings":{"power_percent":if invalid {101.} else {20.+n},"speed_mm_s":80.+n}})
        }
        "set_processing_mode" => {
            json!({"id":id,"mode":if invalid {"engrave"} else if pass==1 {"cut"} else {"score"}})
        }
        "set_process_settings" => {
            json!({"id":id,"mode":"cut","settings":{"power_percent":40.+n,"speed_mm_s":22.+n,"passes":if invalid {json!(1.5)} else {json!(3+pass)}}})
        }
        "set_group_process_settings" => {
            json!({"group_id":group,"mode":"score","settings":{"power_percent":50.+n,"speed_mm_s":if invalid {0.} else {42.+n},"passes":5+pass}})
        }
        _ => unreachable!(),
    }
}
#[test]
#[ignore = "requires explicitly built current CLI/MCP binaries; run with --include-ignored"]
fn four_processing_routes_refuse_real_stale_and_invalid_then_same_adapter_recovers() {
    let mut f = Fixture::new();
    let first = f.s.document().shapes[0].id();
    let second = f.s.add_rectangle(60., 10., 11., 12.).unwrap();
    let sentinel = f.s.add_rectangle(100., 60., 13., 14.).unwrap();
    for (i, id) in [first, second, sentinel].into_iter().enumerate() {
        let n = i as f64;
        setup(
            &f,
            "set_process_settings",
            json!({"id":id,"mode":"score","settings":{"power_percent":17.+n,"speed_mm_s":73.+n,"passes":3}}),
        );
        setup(
            &f,
            "set_process_settings",
            json!({"id":id,"mode":"cut","settings":{"power_percent":31.+n,"speed_mm_s":19.+n,"passes":2}}),
        );
    }
    let group = setup(
        &f,
        "group_targets",
        json!({"targets":[{"kind":"shape","id":first},{"kind":"shape","id":second}]}),
    )["group_id"]
        .as_u64()
        .unwrap();
    setup(
        &f,
        "set_targets_output",
        json!({"targets":[{"kind":"shape","id":second}],"scope":{"canvas":"primary","target":"project_primary","mode":"laser_plane"},"enabled":false}),
    );
    setup(
        &f,
        "select_target",
        json!({"target":{"kind":"group","id":group}}),
    );
    f.record(json!({"kind":"ps3_source","source_sha256":hash(include_bytes!("processing_recovery.rs")),"routes":["set_score_settings","set_processing_mode","set_process_settings","set_group_process_settings"],"adapters":["Cli","Mcp"],"setup":f.s.editor_snapshot(),"scope":"Literal changed profile values; complete typed before-payload preservation elsewhere; no independently derived defaults or Text layout"}));
    for adapter in [Adapter::Cli, Adapter::Mcp] {
        for route in [
            "set_score_settings",
            "set_processing_mode",
            "set_process_settings",
            "set_group_process_settings",
        ] {
            // Reset only through public guarded actions, avoiding a prior mode no-op.
            setup(
                &f,
                "set_processing_mode",
                json!({"id":first,"mode":"score"}),
            );
            let stale = f.request(route, arguments(route, first, group, 1, false), true);
            setup(
                &f,
                "rename_object",
                json!({"target":{"kind":"shape","id":sentinel},"name":format!("source-{adapter:?}-{route}")}),
            );
            for (pass, kind) in [(1, "captured-old-revision"), (2, "invalid-value")] {
                let before = f.s.editor_snapshot();
                let request = if pass == 1 {
                    stale.clone()
                } else {
                    f.request(route, arguments(route, first, group, pass, true), true)
                };
                let refused = f.call(adapter, request);
                assert_eq!(refused["ok"], false, "{refused}");
                if pass == 1 {
                    assert_eq!(refused["code"], "stale_revision");
                } else {
                    let code = if matches!(route, "set_processing_mode" | "set_process_settings") {
                        "invalid_arguments"
                    } else {
                        "validation_error"
                    };
                    assert_eq!(refused["code"], code, "{refused}");
                }
                assert_eq!(
                    f.s.editor_snapshot(),
                    before,
                    "refusal changed document/vector/metadata"
                );
                let ids = if route == "set_group_process_settings" {
                    vec![first, second]
                } else {
                    vec![first]
                };
                let literal = expected(&before.0, route, &ids, pass);
                let corrected = f.request(route, arguments(route, first, group, pass, false), true);
                let accepted = f.call(adapter, corrected);
                assert_eq!(accepted["ok"], true, "{accepted}");
                assert_eq!(accepted["result"]["changed"], true, "{accepted}");
                let after = f.s.editor_snapshot();
                assert_document(&after.0, &literal);
                assert_eq!(
                    after.1, before.1,
                    "parameter edit changed selection/hidden/canvas vector state"
                );
                assert_eq!(after.2.document_id, before.2.document_id);
                assert_eq!(after.2.revision, before.2.revision + 1);
                assert!(after.2.can_undo);
                assert!(!after.2.can_redo);
                assert!(f.s.undo());
                let undone = f.s.document();
                assert_document(&undone, &before.0);
                assert!(f.s.metadata().can_redo);
                assert!(f.s.redo());
                assert_document(&f.s.document(), &literal);
                // A wrong active/inactive value must fail this exact comparator.
                let mut wrong = literal.clone();
                wrong
                    .processing_settings
                    .iter_mut()
                    .find(|a| a.shape_id == first)
                    .unwrap()
                    .cut
                    .settings
                    .power_percent += 0.5;
                assert!(std::panic::catch_unwind(|| assert_document(&after.0, &wrong)).is_err());
                f.record(json!({"kind":"ps3_case","adapter":format!("{adapter:?}"),"route":route,"refusal_kind":kind,"before":before,"refused":refused,"accepted":accepted,"expected_document":literal,"actual":after,"actual_undo_document":undone,"actual_redo_document":f.s.document(),"wrong_retained_profile_value_rejected":true}));
            }
        }
    }
    f.record(json!({"kind":"ps3_complete","actual_adapter_calls":32,"refusals":16,"same_route_recoveries":16,"actual_undo_redo_pairs":16,"scope":"Four exact routes on both adapters, finite guarded recovery; no processing/device/native admission"}));
    f.finish();
}
