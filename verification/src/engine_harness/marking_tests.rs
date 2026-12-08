//! Bounded real engine marking sequences against the independent host. Public
//! Session actions only; no engine state setters, fabricated replies or motion.
use crate::engine_harness::{Harness, HarnessOptions};
use lasercraft::{
    device::{ConnectionState, IdentityState},
    session::{NetworkServices, SessionDependencies, SessionHandle},
    text::FontRegistry,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    path::PathBuf,
    thread,
    time::{Duration, Instant},
};

fn fixture() -> (
    Harness,
    SessionHandle,
    PathBuf,
    lasercraft::session::SessionOwner,
) {
    let output = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/reliability/air-build")
        })
        .join("marking-engine-host")
        .join(format!("{:032x}", rand::random::<u128>()));
    let harness = Harness::new_with_options(
        &output,
        HarnessOptions {
            studio_events: true,
        },
    )
    .unwrap();
    let (handle, handle_owner) = new_owner(&harness);
    connect(&handle);
    (harness, handle, output, handle_owner)
}
fn new_owner(harness: &Harness) -> (SessionHandle, lasercraft::session::SessionOwner) {
    let owner = lasercraft::session::SessionOwner::new_with_dependencies(SessionDependencies {
        device: lasercraft::device::DeviceOwner::new_with_connector(None, harness.connector()),
        fonts: FontRegistry::bundled(),
        network_services: NetworkServices::Disabled,
    })
    .unwrap();
    (owner.client(), owner)
}
fn connect(handle: &SessionHandle) {
    action(
        handle,
        "configure_guest_device",
        json!({"expected_connection_epoch":handle.device_connection_snapshot().epoch,"ip":"127.0.0.1","port":28900,"leaf_sha256":format!("{:x}",Sha256::digest(include_bytes!("../../../tests/fixtures/localhost-cert.der"))),"timezone":"UTC","expected_identity":{"machine_type":"M1 Ultra","laser_power":20.,"firmware":"m1-ultra-workflow-1"}}),
    );
    action(
        handle,
        "connect_device",
        json!({"expected_connection_epoch":handle.device_connection_snapshot().epoch}),
    );
    wait(handle, "connected", || {
        handle.device_connection_snapshot().state == ConnectionState::Connected
    });
}
fn action(handle: &SessionHandle, name: &str, args: Value) -> Value {
    let reply = handle.action(name, args, false);
    assert!(reply.ok, "{name}: {reply:?}");
    reply.result.unwrap()
}
fn wait(handle: &SessionHandle, label: &str, ready: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !ready() {
        assert!(
            Instant::now() < deadline,
            "{label}: {:?}; {:?}",
            handle.device_connection_snapshot(),
            handle.action("mark_area_status", json!({}), false)
        );
        thread::sleep(Duration::from_millis(1));
    }
}
fn status(handle: &SessionHandle) -> Value {
    action(handle, "mark_area_status", json!({}))
}
fn wait_status(handle: &SessionHandle, label: &str, ready: impl Fn(&Value) -> bool) -> Value {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let current = status(handle);
        if ready(&current) {
            return current;
        }
        assert!(
            Instant::now() < deadline,
            "{label}: {current}; {:?}",
            handle.device_connection_snapshot()
        );
        thread::sleep(Duration::from_millis(1));
    }
}
fn issue(handle: &SessionHandle, name: &str, extra: Value) -> Value {
    let current = status(handle);
    let mut args = extra;
    args["marking_id"] = current["marking"]["draft"]["id"].clone();
    args["expected_marking_revision"] = current["marking"]["marking_revision"].clone();
    action(handle, name, args)
}
fn open(handle: &SessionHandle, epoch: u64) {
    action(
        handle,
        "mark_area_open",
        json!({"expected_connection_epoch":epoch,"include_existing":true,"shape":"rectangle"}),
    );
    wait_status(handle, "guide", |s| {
        s["marking"]["draft"]["phase"] == "guide"
    });
}
fn start(handle: &SessionHandle) {
    issue(handle, "mark_area_start", json!({"shape":"rectangle"}));
    wait_status(handle, "collecting", |s| {
        s["marking"]["draft"]["phase"] == "collecting"
    });
}
fn point(harness: &Harness, handle: &SessionHandle, x: f64, y: f64, count: usize) -> Value {
    harness
        .operator(json!({"action":"vendor_mark_point","reported_x":x,"reported_y":y}))
        .unwrap();
    wait_status(handle, "point captured", |s| {
        s["marking"]["draft"]["temporary"]
            .as_array()
            .is_some_and(|p| p.len() == count)
            && s["marking"]["draft"]["warning"].is_null()
    })
}
fn retained_next_read(handle: &SessionHandle, epoch: u64) {
    assert_eq!(
        handle.device_connection_snapshot().state,
        ConnectionState::Connected
    );
    assert_eq!(handle.device_connection_snapshot().epoch, epoch);
    handle.refresh_device_settings_connected(epoch).unwrap();
    wait(handle, "same-owner next Settings read", || {
        handle.device_settings_snapshot().state == IdentityState::Succeeded
            && handle
                .device_settings_snapshot()
                .pending_operation
                .is_none()
    });
    assert_eq!(handle.device_connection_snapshot().epoch, epoch);
}
fn finish(mut harness: Harness, owner: &lasercraft::session::SessionOwner) {
    let handle = owner.client();
    action(&handle, "disconnect_device", json!({}));
    wait(&handle, "disconnected", || {
        handle.device_connection_snapshot().state == ConnectionState::Disconnected
    });
    owner.shutdown(lasercraft::session::SHUTDOWN_LIMIT).unwrap();
    let receipts = harness.close_connections().unwrap();
    assert_eq!(
        receipts.len(),
        1,
        "marking must reuse one instruction owner"
    );
    assert!(receipts[0].inbound_frames > 0);
    harness.shutdown().unwrap();
}

fn known_material(handle: &SessionHandle, output: &std::path::Path) {
    use lasercraft::material_catalogue::{Catalogue, CatalogueCache};
    let mut catalogue: Catalogue = serde_json::from_str(include_str!(
        "../../../tests/fixtures/material-context/birch1137.json"
    ))
    .unwrap();
    catalogue.provenance.material_count = 1;
    catalogue.provenance.recipe_count = catalogue.materials[0].raw_detail["machineParas"]
        .as_array()
        .unwrap()
        .len();
    let digest = catalogue.snapshot_sha256().unwrap();
    let path = output.join("material-catalogue.json");
    CatalogueCache::new(path.clone())
        .replace(&catalogue)
        .unwrap();
    action(handle, "load_material_catalogue", json!({"path":path}));
    let state = action(
        handle,
        "canvas_material_state",
        json!({"scope":lasercraft::output::OutputScope::PRIMARY}),
    );
    let variants: Vec<_> = [("score",1087245,"VECTOR_ENGRAVING"),("fill",1087246,"FILL_VECTOR_ENGRAVING"),("cut",1087248,"VECTOR_CUTTING")].into_iter().map(|(operation,id,processing_type)| json!({
        "operation":operation,"variant_id":id,"recipe_key":{
            "material_id":1137,"device_code":"ZH009","head_code":"LASER",
            "laser_source_code":"blue","laser_power_code":"20","processing_mode":"LASER_PLANE",
            "processing_type":processing_type,"thickness":{"source_decimal":"3"},"plan_type":null
        }
    })).collect();
    action(
        handle,
        "apply_canvas_material",
        json!({
            "scope":lasercraft::output::OutputScope::PRIMARY,"material_choice":{"kind":"catalogue","material_id":1137},
            "explicit_variants":variants,"expected_catalogue_sha256":digest,
            "expected_selection_epoch":state["selection_epoch"],"expected_context_fingerprint":state["context_fingerprint"]
        }),
    );
}

#[test]
fn marking_negative_backward_points_done_cancel_repeat_and_sheet_retention() {
    let (harness, handle, output, owner) = fixture();
    known_material(&handle, &output);
    let epoch = handle.device_connection_snapshot().epoch;
    retained_next_read(&handle, epoch);
    action(
        &handle,
        "set_preparation_distance",
        json!({"value_mm":10.,"expected_preparation_revision":handle.ordinary_process_context_status().preparation_distance.revision}),
    );
    let distance = handle
        .ordinary_process_context_status()
        .preparation_distance;
    for cycle in 0..3 {
        let prior = status(&handle)["marking"]["overlays"].clone();
        open(&handle, epoch);
        start(&handle);
        let first = point(&harness, &handle, 85.56, -0.82, 1);
        assert_eq!(
            first["marking"]["draft"]["temporary"],
            json!([{"x_mm":85.6,"y_mm":-0.8}])
        );
        assert_eq!(first["marking"]["draft"]["can_end"], false);
        assert_eq!(first["marking"]["draft"]["can_done"], false);
        if cycle == 1 {
            issue(&handle, "mark_area_cancel", json!({"discard":true}));
            let exited = wait_status(&handle, "cancelled", |s| s["marking"]["draft"].is_null());
            assert_eq!(exited["marking"]["overlays"], prior);
        } else {
            let second = point(&harness, &handle, 75., -1.32, 2);
            assert_eq!(
                second["marking"]["draft"]["temporary"],
                json!([{"x_mm":85.6,"y_mm":-0.8},{"x_mm":75.,"y_mm":-1.3}])
            );
            if cycle == 0 {
                issue(&handle, "mark_area_end", json!({}));
                wait_status(&handle, "End region retained", |s| {
                    s["marking"]["draft"]["last_completed_operation"]["outcome"] == "region_added"
                });
            }
            issue(&handle, "mark_area_done", json!({}));
            let exited = wait_status(&handle, "Done confirmed", |s| {
                s["marking"]["draft"].is_null()
            });
            assert_eq!(
                exited["marking"]["overlays"].as_array().unwrap().len(),
                prior.as_array().unwrap().len() + 1
            );
        }
        retained_next_read(&handle, epoch);
    }
    let retained = status(&handle)["marking"]["overlays"].clone();
    let first_sheet = handle.metadata().active_sheet_id;
    action(&handle, "add_sheet", json!({}));
    assert_ne!(handle.metadata().active_sheet_id, first_sheet);
    assert_eq!(status(&handle)["marking"]["overlays"], retained);
    assert_eq!(
        handle
            .ordinary_process_context_status()
            .preparation_distance
            .value_mm,
        distance.value_mm
    );
    action(&handle, "switch_sheet", json!({"sheet_id":first_sheet}));
    assert_eq!(status(&handle)["marking"]["overlays"], retained);
    assert_eq!(
        handle
            .ordinary_process_context_status()
            .preparation_distance
            .value_mm,
        distance.value_mm
    );
    open(&handle, epoch);
    issue(&handle, "mark_area_cancel", json!({"discard":true}));
    wait_status(&handle, "guide Cancel", |s| s["marking"]["draft"].is_null());
    assert_eq!(status(&handle)["marking"]["overlays"], retained);
    retained_next_read(&handle, epoch);
    let context = action(
        &handle,
        "canvas_material_state",
        json!({"scope":lasercraft::output::OutputScope::PRIMARY}),
    );
    action(
        &handle,
        "apply_canvas_material",
        json!({
            "scope":lasercraft::output::OutputScope::PRIMARY,"material_choice":{"kind":"unknown"},
            "explicit_variants":[],"expected_catalogue_sha256":null,
            "expected_selection_epoch":context["selection_epoch"],"expected_context_fingerprint":context["context_fingerprint"]
        }),
    );
    assert_eq!(
        handle
            .ordinary_process_context_status()
            .preparation_distance
            .value_mm,
        None
    );
    action(
        &handle,
        "set_preparation_distance",
        json!({"value_mm":7.,"expected_preparation_revision":handle.ordinary_process_context_status().preparation_distance.revision}),
    );
    action(&handle, "add_sheet", json!({}));
    assert_eq!(
        handle
            .ordinary_process_context_status()
            .preparation_distance
            .value_mm,
        None
    );
    action(
        &handle,
        "set_preparation_distance",
        json!({"value_mm":8.,"expected_preparation_revision":handle.ordinary_process_context_status().preparation_distance.revision}),
    );
    assert_eq!(
        handle
            .ordinary_process_context_status()
            .preparation_distance
            .value_mm,
        Some(8.)
    );
    assert_eq!(status(&handle)["marking"]["overlays"], retained);
    retained_next_read(&handle, epoch);
    finish(harness, &owner);
}

#[test]
fn marking_held_point_is_retired_by_cancel_and_next_mark_reuses_owner() {
    let (harness, handle, output, owner) = fixture();
    let epoch = handle.device_connection_snapshot().epoch;
    open(&handle, epoch);
    start(&handle);
    let prior = status(&handle)["marking"]["overlays"].clone();
    harness
        .operator(json!({"action":"vendor_mark_hold","stage":"point","enabled":true}))
        .unwrap();
    thread::scope(|scope| {
        let held = scope.spawn(|| {
            harness
                .operator(json!({"action":"vendor_mark_point","reported_x":-0.4,"reported_y":12.}))
        });
        wait(&handle, "host captured held point", || {
            std::fs::read_to_string(output.join("trace.jsonl"))
                .unwrap_or_default()
                .lines()
                .any(|line| {
                    serde_json::from_str::<Value>(line).is_ok_and(|event| {
                        event["kind"] == "vendor_mark_held" && event["stage"] == "point"
                    })
                })
        });
        issue(&handle, "mark_area_cancel", json!({"discard":true}));
        wait_status(&handle, "cancel despite queued point", |s| {
            s["marking"]["draft"].is_null()
        });
        let result = held.join().unwrap();
        assert!(
            result.is_err(),
            "retired point must not be delivered: {result:?}"
        );
    });
    harness
        .operator(json!({"action":"vendor_mark_hold","stage":"point","enabled":false}))
        .unwrap();
    assert!(
        std::fs::read_to_string(output.join("trace.jsonl"))
            .unwrap()
            .lines()
            .any(|line| serde_json::from_str::<Value>(line)
                .is_ok_and(|event| event["kind"] == "vendor_mark_point_dropped"))
    );
    assert_eq!(status(&handle)["marking"]["overlays"], prior);
    retained_next_read(&handle, epoch);
    open(&handle, epoch);
    start(&handle);
    assert_eq!(status(&handle)["marking"]["draft"]["temporary"], json!([]));
    point(&harness, &handle, 10., 20., 1);
    let points = point(&harness, &handle, 30., 40., 2);
    assert_eq!(
        points["marking"]["draft"]["temporary"],
        json!([{"x_mm":10.,"y_mm":20.},{"x_mm":30.,"y_mm":40.}])
    );
    issue(&handle, "mark_area_done", json!({}));
    let done = wait_status(&handle, "next Done", |s| s["marking"]["draft"].is_null());
    assert_eq!(done["marking"]["overlays"].as_array().unwrap().len(), 1);
    retained_next_read(&handle, epoch);
    finish(harness, &owner);
}

#[test]
fn marking_host_abort_preserves_confirmed_regions_and_recovers_after_reconnect() {
    let (harness, handle, _output, owner) = fixture();
    let epoch = handle.device_connection_snapshot().epoch;
    open(&handle, epoch);
    start(&handle);
    point(&harness, &handle, 10., 20., 1);
    point(&harness, &handle, 30., 40., 2);
    issue(&handle, "mark_area_done", json!({}));
    let confirmed = wait_status(&handle, "initial Done", |s| s["marking"]["draft"].is_null())["marking"]["overlays"].clone();
    open(&handle, epoch);
    start(&handle);
    point(&harness, &handle, -2., -3., 1);
    harness
        .operator(json!({"action":"vendor_mark_abort"}))
        .unwrap();
    wait(&handle, "host aborted owner", || {
        handle.device_connection_snapshot().state == ConnectionState::Disconnected
    });
    assert_eq!(status(&handle)["marking"]["overlays"], confirmed);
    wait_status(&handle, "failed draft can retire", |s| {
        s["marking"]["draft"]["can_retire"] == true
    });
    issue(&handle, "mark_area_cancel", json!({"discard":true}));
    wait_status(&handle, "failed draft retired", |s| {
        s["marking"]["draft"].is_null()
    });
    action(&handle, "disconnect_device", json!({}));
    let receipts = harness.close_connections().unwrap();
    assert_eq!(receipts.len(), 1);
    action(
        &handle,
        "connect_device",
        json!({"expected_connection_epoch":handle.device_connection_snapshot().epoch}),
    );
    wait(&handle, "reconnected after abort", || {
        handle.device_connection_snapshot().state == ConnectionState::Connected
    });
    let recovered = handle.device_connection_snapshot().epoch;
    assert_ne!(recovered, epoch);
    open(&handle, recovered);
    start(&handle);
    assert_eq!(status(&handle)["marking"]["draft"]["temporary"], json!([]));
    point(&harness, &handle, 50., 60., 1);
    point(&harness, &handle, 70., 80., 2);
    issue(&handle, "mark_area_done", json!({}));
    let done = wait_status(&handle, "recovered Done", |s| {
        s["marking"]["draft"].is_null()
    });
    assert_eq!(done["marking"]["overlays"].as_array().unwrap().len(), 2);
    for field in ["id", "points", "projection", "shape"] {
        assert_eq!(done["marking"]["overlays"][0][field], confirmed[0][field]);
    }
    assert_eq!(done["marking"]["overlays"][0]["selected"], false);
    assert_eq!(done["marking"]["overlays"][1]["selected"], true);
    retained_next_read(&handle, recovered);
    finish(harness, &owner);
}

/// REL-009: restarting the app after End, or while Done or Cancel waits on
/// the device, never loses a confirmed area, and the restarted app marks again.
#[test]
#[cfg_attr(windows, ignore = "Windows saved marked project, see #95")]
fn restart_during_each_completion_step_keeps_confirmed_areas() {
    for step in ["mark_area_end", "mark_area_done", "mark_area_cancel"] {
        let (mut harness, handle, output, owner) = fixture();
        let path = output.join("marked.lcraft");
        handle.add_rectangle(1., 2., 3., 4.).unwrap();
        action(&handle, "save_file", json!({"path":path}));
        let epoch = handle.device_connection_snapshot().epoch;
        open(&handle, epoch);
        start(&handle);
        point(&harness, &handle, 10., 20., 1);
        point(&harness, &handle, 30., 40., 2);
        issue(&handle, "mark_area_done", json!({}));
        let confirmed = wait_status(&handle, "first area", |s| s["marking"]["draft"].is_null())
            ["marking"]["overlays"]
            .clone();
        open(&handle, epoch);
        start(&handle);
        point(&harness, &handle, 50., 60., 1);
        point(&harness, &handle, 70., 80., 2);
        harness
            .operator(json!({"action":"vendor_mark_hold","stage":"reply","enabled":true}))
            .unwrap();
        let extra = if step == "mark_area_cancel" {
            json!({"discard":true})
        } else {
            json!({})
        };
        issue(&handle, step, extra);
        if step == "mark_area_end" {
            // End is local: the region waits in the draft until Done.
            wait_status(&handle, "End finished", |s| {
                s["marking"]["draft"]["last_completed_operation"]["kind"] == "end"
            });
        } else {
            wait(&handle, "device holds the reply", || {
                std::fs::read_to_string(output.join("trace.jsonl"))
                    .unwrap_or_default()
                    .lines()
                    .any(|line| {
                        serde_json::from_str::<Value>(line).is_ok_and(|event| {
                            event["kind"] == "vendor_mark_held" && event["stage"] == "reply"
                        })
                    })
            });
        }

        // What the app saves when it closes, then a fresh app restores it.
        let path = std::fs::canonicalize(&path)
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        let workspace = lasercraft::application_storage::SavedWorkspace {
            paths: vec![path.clone()],
            active_path: Some(path),
            marked_geometry: handle.workspace_marked_geometry(),
        };
        drop(handle);
        drop(owner);
        harness
            .operator(json!({"action":"vendor_mark_hold","stage":"reply","enabled":false}))
            .unwrap();
        harness.close_connections().unwrap();
        let (restarted, restarted_owner) = new_owner(&harness);
        assert!(
            restarted
                .restore_saved_workspace(&workspace)
                .unwrap()
                .is_empty()
        );
        let restored = status(&restarted);
        assert!(restored["marking"]["draft"].is_null(), "{step}: {restored}");
        let overlays = restored["marking"]["overlays"].as_array().unwrap();
        assert!(!overlays.is_empty(), "{step}: confirmed area lost");
        assert_eq!(overlays[0]["points"], confirmed[0]["points"], "{step}");

        connect(&restarted);
        let epoch = restarted.device_connection_snapshot().epoch;
        open(&restarted, epoch);
        start(&restarted);
        point(&harness, &restarted, 90., 100., 1);
        point(&harness, &restarted, 110., 120., 2);
        issue(&restarted, "mark_area_done", json!({}));
        let done = wait_status(&restarted, "mark after restart", |s| {
            s["marking"]["draft"].is_null()
        });
        let overlays = done["marking"]["overlays"].as_array().unwrap();
        assert_eq!(overlays[0]["points"], confirmed[0]["points"], "{step}");
        assert_eq!(
            overlays.last().unwrap()["points"],
            json!([{"x_mm":90.,"y_mm":100.},{"x_mm":110.,"y_mm":120.}]),
            "{step}"
        );
        retained_next_read(&restarted, epoch);
        action(&restarted, "disconnect_device", json!({}));
        restarted_owner
            .shutdown(lasercraft::session::SHUTDOWN_LIMIT)
            .unwrap();
        harness.close_connections().unwrap();
        harness.shutdown().unwrap();
    }
}
