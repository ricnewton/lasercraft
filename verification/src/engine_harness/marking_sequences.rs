//! Deterministic bounded marking sequences with an independent geometry ledger.
//! Session actions only; no engine state setters, fabricated replies or motion.
//! Covers REL-008 (mark, Cancel, mark again with framing between) and REL-010
//! (markings and Distance shared across sheets and materials). Set
//! LASERCRAFT_MARKING_SEQUENCE_SEEDS for a longer soak.
use crate::engine_harness::{Harness, HarnessOptions};
use lasercraft::{
    device::{ConnectionState, IdentityState, SyntheticLoopbackCapability},
    session::{NetworkServices, SessionDependencies, SessionHandle},
    text::FontRegistry,
    transport::ConnectionRole,
    upload::{FrameOutcome, FramePhase},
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
        .join("marking-sequences")
        .join(format!("{:032x}", rand::random::<u128>()));
    let harness = Harness::new_with_options(
        &output,
        HarnessOptions {
            studio_events: true,
        },
    )
    .unwrap();
    let handle_owner =
        lasercraft::session::SessionOwner::new_with_dependencies(SessionDependencies {
            device: lasercraft::device::DeviceOwner::new_with_connector_and_synthetic_loopback(
                None,
                harness.connector(),
                SyntheticLoopbackCapability {
                    address: "127.0.0.1:28900".parse().unwrap(),
                    leaf_sha256: Sha256::digest(include_bytes!(
                        "../../../tests/fixtures/localhost-cert.der"
                    ))
                    .into(),
                },
            ),
            fonts: FontRegistry::bundled(),
            network_services: NetworkServices::Disabled,
        })
        .unwrap();
    let handle = handle_owner.client();
    action(
        &handle,
        "configure_guest_device",
        json!({"expected_connection_epoch":handle.device_connection_snapshot().epoch,"ip":"127.0.0.1","port":28900,"leaf_sha256":format!("{:x}",Sha256::digest(include_bytes!("../../../tests/fixtures/localhost-cert.der"))),"timezone":"UTC","expected_identity":{"machine_type":"M1 Ultra","laser_power":20.,"firmware":"m1-ultra-workflow-1"}}),
    );
    action(
        &handle,
        "connect_device",
        json!({"expected_connection_epoch":handle.device_connection_snapshot().epoch}),
    );
    wait(&handle, "connected", || {
        handle.device_connection_snapshot().state == ConnectionState::Connected
    });
    (harness, handle, output, handle_owner)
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
    let instruction: Vec<_> = receipts
        .iter()
        .filter(|r| r.role == ConnectionRole::Instruction)
        .collect();
    assert_eq!(
        instruction.len(),
        1,
        "marking and framing must reuse one instruction owner"
    );
    assert!(instruction[0].inbound_frames > 0);
    harness.shutdown().unwrap();
}

/// Frames the design, then either lets the frame finish or stops it.
fn frame(harness: &Harness, handle: &SessionHandle, epoch: u64, stop: bool) {
    use lasercraft::frame_position::FramePositionState;
    handle.refresh_frame_position(epoch).unwrap();
    wait(handle, "position available", || {
        handle.frame_position_status().state == FramePositionState::Available
            && handle
                .device_connection_snapshot()
                .pending_operation
                .is_none()
    });
    let observed = handle.frame_position_status().observation.unwrap();
    let meta = handle.metadata();
    let candidate = handle
        .prepare_observed_whole_design_frame_candidate(
            &meta.document_id,
            meta.revision,
            80,
            &observed.observation_id,
            epoch,
        )
        .unwrap();
    let attempt = handle
        .begin_frame(
            &candidate.candidate_id,
            &meta.document_id,
            meta.revision,
            epoch,
        )
        .unwrap();
    let phase = |phase| {
        move || {
            handle
                .frame_status()
                .and_then(|s| s.progress)
                .is_some_and(|p| p.phase == phase)
        }
    };
    wait(
        handle,
        "frame configured",
        phase(FramePhase::ConfigurationAcknowledgedExecutionUnknown),
    );
    harness.operator(json!({"action":"start"})).unwrap();
    wait(handle, "frame working", phase(FramePhase::SimulatedWorking));
    if stop {
        handle.stop_frame(attempt.attempt_id, epoch).unwrap();
    } else {
        harness
            .operator(json!({"action":"advance","ms":60000}))
            .unwrap();
    }
    wait(handle, "frame finished", || {
        handle
            .device_connection_snapshot()
            .pending_operation
            .is_none()
    });
    assert_eq!(
        handle.frame_status().unwrap().progress.unwrap().outcome,
        Some(if stop {
            FrameOutcome::StopAcknowledgedIdleObserved
        } else {
            FrameOutcome::SimulatedCompleted
        })
    );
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

#[cfg(target_os = "linux")]
fn resource_snapshot() -> Value {
    json!({"fds":std::fs::read_dir("/proc/self/fd").unwrap().count(),
        "tasks":std::fs::read_dir("/proc/self/task").unwrap().count(),
        "status":std::fs::read_to_string("/proc/self/status").unwrap().lines().filter(|l| l.starts_with("VmRSS:") || l.starts_with("VmHWM:")).collect::<Vec<_>>()})
}
#[cfg(not(target_os = "linux"))]
fn resource_snapshot() -> Value {
    json!({"unavailable": "process counters need Linux /proc"})
}

#[test]
fn deterministic_marking_sequences() {
    use std::io::Write;
    let seeds: u64 = std::env::var("LASERCRAFT_MARKING_SEQUENCE_SEEDS")
        .unwrap_or_else(|_| "1".into())
        .parse()
        .unwrap();
    let operations: usize = std::env::var("LASERCRAFT_MARKING_SEQUENCE_OPERATIONS")
        .unwrap_or_else(|_| "100".into())
        .parse()
        .unwrap();
    assert!((1..=100).contains(&seeds) && (10..=100).contains(&operations));
    for seed in 0..seeds {
        let before = resource_snapshot();
        let (harness, handle, output, owner) = fixture();
        let mut trace = std::fs::File::create(output.join("sequence.jsonl")).unwrap();
        writeln!(
            trace,
            "{}",
            json!({"seed":seed,"operations":operations,"before":before})
        )
        .unwrap();
        let epoch = handle.device_connection_snapshot().epoch;
        retained_next_read(&handle, epoch);
        known_material(&handle, &output);
        let mut known = true;
        let mut distance = Some(10.);
        action(
            &handle,
            "set_preparation_distance",
            json!({"value_mm":10.,"expected_preparation_revision":handle.ordinary_process_context_status().preparation_distance.revision}),
        );
        let mut random = seed.wrapping_add(0x9e3779b97f4a7c15);
        let mut phase = 0; // 0 closed, 1 guide, 2 collecting
        let mut temporary: Vec<Value> = Vec::new();
        let mut expected: Vec<Vec<Value>> = Vec::new();
        let mut region_ids: Vec<String> = Vec::new();
        for index in 0..operations {
            random = random
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let choice = (random >> 32) as usize;
            let operation = match phase {
                0 if choice.is_multiple_of(9) => "sheet",
                0 if choice % 9 == 1 => "unknown",
                0 if choice % 9 == 2 && !known => "known",
                0 if choice % 9 == 3 => "measure",
                0 if choice % 9 == 4 => "frame",
                0 => "begin",
                1 if choice.is_multiple_of(4) => "cancel",
                1 if choice % 4 == 1 => "stray",
                1 => "start",
                _ if temporary.len() == 2 => {
                    if choice.is_multiple_of(4) {
                        "cancel"
                    } else {
                        "done"
                    }
                }
                _ if choice.is_multiple_of(5) => "cancel",
                _ => "point",
            };
            writeln!(trace,"{}",json!({"index":index,"operation":operation,"random":random,"expected_phase":phase,"expected_points":temporary,"expected_regions":expected})).unwrap();
            trace.flush().unwrap();
            match operation {
                "begin" => {
                    open(&handle, epoch);
                    phase = 1;
                }
                "start" => {
                    start(&handle);
                    phase = 2;
                }
                "point" => {
                    // Literal signed, backwards and edge positions; independent
                    // of production geometry code.
                    const POINTS: [(f64, f64); 6] = [
                        (85.6, -0.8),
                        (75., -1.3),
                        (0., 0.),
                        (-2., -3.),
                        (300., 300.),
                        (150.5, 0.1),
                    ];
                    let mut next = POINTS[choice / 5 % POINTS.len()];
                    if temporary.last() == Some(&json!({"x_mm":next.0,"y_mm":next.1})) {
                        next = POINTS[(choice / 5 + 1) % POINTS.len()];
                    }
                    let (x, y) = next;
                    temporary.push(json!({"x_mm":x,"y_mm":y}));
                    point(&harness, &handle, x, y, temporary.len());
                }
                "cancel" => {
                    issue(&handle, "mark_area_cancel", json!({"discard":true}));
                    wait_status(&handle, "sequence Cancel", |s| {
                        s["marking"]["draft"].is_null()
                    });
                    temporary.clear();
                    phase = 0;
                    retained_next_read(&handle, epoch);
                }
                "done" => {
                    issue(&handle, "mark_area_done", json!({}));
                    wait_status(&handle, "sequence Done", |s| {
                        s["marking"]["draft"].is_null()
                    });
                    expected.push(std::mem::take(&mut temporary));
                    phase = 0;
                    retained_next_read(&handle, epoch);
                }
                "frame" => {
                    // A new sheet starts empty; give the active one artwork.
                    handle.add_rectangle(10., 10., 20., 20.).unwrap();
                    frame(&harness, &handle, epoch, choice.is_multiple_of(2));
                    retained_next_read(&handle, epoch);
                }
                "stray" => {
                    // A device report before Start is not a marking point.
                    let _ = harness.operator(
                        json!({"action":"vendor_mark_point","reported_x":5.,"reported_y":5.}),
                    );
                }
                "sheet" => {
                    action(&handle, "add_sheet", json!({}));
                    if !known {
                        distance = None;
                    }
                }
                "unknown" => {
                    let context = action(
                        &handle,
                        "canvas_material_state",
                        json!({"scope":lasercraft::output::OutputScope::PRIMARY}),
                    );
                    action(
                        &handle,
                        "apply_canvas_material",
                        json!({"scope":lasercraft::output::OutputScope::PRIMARY,"material_choice":{"kind":"unknown"},"explicit_variants":[],"expected_catalogue_sha256":null,"expected_selection_epoch":context["selection_epoch"],"expected_context_fingerprint":context["context_fingerprint"]}),
                    );
                    if known {
                        distance = None;
                    }
                    known = false;
                }
                "known" => {
                    // A new material may restore its qualified cached Distance. That
                    // restoration is separately covered; reset our ledger by an
                    // explicit new manual measurement in this sequence operation.
                    known_material(&handle, &output);
                    known = true;
                    action(
                        &handle,
                        "set_preparation_distance",
                        json!({"value_mm":10.,"expected_preparation_revision":handle.ordinary_process_context_status().preparation_distance.revision}),
                    );
                    distance = Some(10.);
                }
                "measure" => {
                    action(
                        &handle,
                        "set_preparation_distance",
                        json!({"value_mm":7.,"expected_preparation_revision":handle.ordinary_process_context_status().preparation_distance.revision}),
                    );
                    distance = Some(7.);
                }
                _ => unreachable!(),
            }
            let current = status(&handle);
            let overlays = current["marking"]["overlays"].as_array().unwrap();
            assert_eq!(overlays.len(), expected.len(), "seed {seed} step {index}");
            for (region, points) in overlays.iter().zip(&expected) {
                assert_eq!(region["points"], json!(points), "seed {seed} step {index}");
                assert_eq!(region["shape"], "rectangle");
            }
            for (region, id) in overlays.iter().zip(&region_ids) {
                assert_eq!(region["id"], *id);
            }
            region_ids = overlays
                .iter()
                .map(|v| v["id"].as_str().unwrap().to_owned())
                .collect();
            if phase == 0 {
                assert!(current["marking"]["draft"].is_null());
            } else {
                assert_eq!(
                    current["marking"]["draft"]["phase"],
                    if phase == 1 { "guide" } else { "collecting" }
                );
                assert_eq!(current["marking"]["draft"]["temporary"], json!(temporary));
            }
            assert_eq!(
                handle
                    .ordinary_process_context_status()
                    .preparation_distance
                    .value_mm,
                distance,
                "Distance seed {seed} step {index}"
            );
            assert_eq!(handle.device_connection_snapshot().epoch, epoch);
            assert_eq!(
                handle.device_connection_snapshot().state,
                ConnectionState::Connected
            );
            writeln!(
                trace,
                "{}",
                json!({"index":index,"result":"passed","observed":current})
            )
            .unwrap();
            trace.flush().unwrap();
        }
        if phase != 0 {
            issue(&handle, "mark_area_cancel", json!({"discard":true}));
            wait_status(&handle, "final cleanup Cancel", |s| {
                s["marking"]["draft"].is_null()
            });
        }
        retained_next_read(&handle, epoch);
        finish(harness, &owner);
        writeln!(trace,"{}",json!({"seed":seed,"result":"complete","after":resource_snapshot(),"joined_instruction_owners":1})).unwrap();
    }
}
