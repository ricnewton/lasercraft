//! Qualified worker-proposed adversarial cases. Real Session workflows below;
//! cloned snapshot mutations are explicitly semantic contract probes. Expected
//! legacy levels are literal policy facts; uploaded bytes are decoded only by the
//! simulator observer. No engine cfg(test) setters or production codec oracle.
use crate::engine_harness::Harness;
use lasercraft::{
    accessory_policy::ProcessAccessoryPolicy,
    device::{ConnectionState, IdentityState, SyntheticLoopbackCapability},
    job::{HeadAirAssist, HeadAirAssistLevels},
    process_preparation::{
        OrdinaryProcessSelection, ProcessMaterialSelection, ProcessPlacementSelection,
    },
    session::{NetworkServices, OrdinaryProcessPrepared, SessionDependencies, SessionHandle},
    text::FontRegistry,
    transport::upload_session::CompletionPolicy,
    upload_attempt::UploadAttemptOutcome,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
    thread,
    time::{Duration, Instant},
};
static RUN: AtomicU64 = AtomicU64::new(0);

fn fixture(
    kind: &str,
) -> (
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
        .join("air-adversarial-host")
        .join(format!(
            "{}-{}-{:032x}-{kind}",
            std::process::id(),
            RUN.fetch_add(1, Ordering::SeqCst),
            rand::random::<u128>()
        ));
    let harness = Harness::new(&output).unwrap();
    let pin: [u8; 32] = Sha256::digest(include_bytes!(
        "../../../simulator/certs/localhost-cert.der"
    ))
    .into();
    let handle_owner =
        lasercraft::session::SessionOwner::new_with_dependencies(SessionDependencies {
            device: lasercraft::device::DeviceOwner::new_with_connector_and_synthetic_loopback(
                None,
                harness.connector(),
                SyntheticLoopbackCapability {
                    address: "127.0.0.1:28900".parse().unwrap(),
                    leaf_sha256: pin,
                },
            ),
            fonts: FontRegistry::bundled(),
            network_services: NetworkServices::Disabled,
        })
        .unwrap();
    let handle = handle_owner.client();
    if kind == "raster" {
        action(
            &handle,
            "import_bitmap_file",
            json!({"path":PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../tests/fixtures/specs/draft/fixtures/UI-019/opaque-asymmetric.png")}),
        );
    } else {
        handle.add_rectangle(10., 10., 2., 2.).unwrap();
        let (document, vector, _) = handle.editor_snapshot();
        action(
            &handle,
            "set_vector_operation",
            json!({"shape_id":document.shapes[0].id(), "operation":kind, "expected_selection_epoch":vector.selection_epoch}),
        );
    }
    action(
        &handle,
        "set_preparation_distance",
        json!({"value_mm":10.,"expected_preparation_revision":0}),
    );
    let meta = handle.metadata();
    handle
        .set_ordinary_process_context(
            &meta.document_id,
            meta.revision,
            OrdinaryProcessSelection {
                routing_start: None,
                accessory_policy: ProcessAccessoryPolicy::NeutralOffline,
                material: ProcessMaterialSelection::UnknownWithoutDetail {},
                placement: ProcessPlacementSelection::DocumentCoordinates {},
            },
            0,
        )
        .unwrap();
    action(
        &handle,
        "configure_guest_device",
        json!({"expected_connection_epoch":handle.device_connection_snapshot().epoch,"ip":"127.0.0.1","port":28900,"leaf_sha256":format!("{:x}",Sha256::digest(include_bytes!("../../../simulator/certs/localhost-cert.der"))),"timezone":"UTC","expected_identity":{"machine_type":"M1 Ultra","laser_power":20.,"firmware":"m1-ultra-workflow-1"}}),
    );
    connect(&handle);
    (harness, handle, output, handle_owner)
}
fn action(handle: &SessionHandle, name: &str, args: Value) {
    let reply = handle.action(name, args, false);
    assert!(reply.ok, "{name}: {reply:?}");
}
fn wait(handle: &SessionHandle, label: &str, ready: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !ready() {
        assert!(
            Instant::now() < deadline,
            "{label}: {:?}, {:?}, {:?}",
            handle.device_connection_snapshot(),
            handle.device_settings_snapshot(),
            handle.upload_status()
        );
        thread::sleep(Duration::from_millis(1));
    }
}
fn connect(handle: &SessionHandle) {
    action(
        handle,
        "connect_device",
        json!({"expected_connection_epoch":handle.device_connection_snapshot().epoch}),
    );
    wait(handle, "connect", || {
        handle.device_connection_snapshot().state == ConnectionState::Connected
    });
}
fn disconnect(handle: &SessionHandle) {
    action(handle, "disconnect_device", json!({}));
    wait(handle, "disconnect", || {
        handle.device_connection_snapshot().state == ConnectionState::Disconnected
    });
}
fn prepare(handle: &SessionHandle) -> OrdinaryProcessPrepared {
    let meta = handle.metadata();
    let status = handle.ordinary_process_context_status();
    handle
        .prepare_ordinary_process(
            &meta.document_id,
            meta.revision,
            status.selection_revision,
            status.preparation_distance.revision,
        )
        .unwrap()
}
fn refresh(handle: &SessionHandle) {
    handle
        .refresh_device_settings_connected(handle.device_connection_snapshot().epoch)
        .unwrap();
    wait(handle, "settings", || {
        handle.device_settings_snapshot().state == IdentityState::Succeeded
            && handle
                .device_settings_snapshot()
                .pending_operation
                .is_none()
    });
}
fn upload_preview(
    handle: &SessionHandle,
    output: &std::path::Path,
    prepared: &OrdinaryProcessPrepared,
) -> lasercraft_simulator::toolpath::Preview {
    let candidate = &prepared.candidate;
    handle
        .begin_upload(
            &candidate.candidate_id,
            &candidate.document_id,
            candidate.revision,
            handle.device_connection_snapshot().epoch,
            CompletionPolicy::Configure,
        )
        .unwrap();
    wait(handle, "configured upload", || {
        handle.upload_status().is_some_and(|s| s.outcome.is_some())
    });
    assert_eq!(
        handle.upload_status().unwrap().outcome,
        Some(UploadAttemptOutcome::Configured)
    );
    let raw = std::fs::read(output.join("last-transfer.bin")).unwrap();
    assert_eq!(
        format!("{:x}", Sha256::digest(&raw)),
        prepared.candidate.archive_sha256
    );
    lasercraft_simulator::toolpath::Preview::from_transfer(&raw).unwrap()
}
fn upload_observed(
    handle: &SessionHandle,
    output: &std::path::Path,
    prepared: &OrdinaryProcessPrepared,
    expected: u8,
    expected_kind: lasercraft_simulator::toolpath::LaserBlockKind,
) {
    let preview = upload_preview(handle, output, prepared);
    assert!(!preview.air_assist_blocks.is_empty());
    assert!(
        preview
            .segments
            .iter()
            .any(|segment| segment.requested_legacy_air_level == Some(expected))
    );
    assert!(
        preview
            .air_assist_blocks
            .iter()
            .all(|b| b.requested_legacy_level == Some(expected) && b.kind == expected_kind)
    );
}
fn finish(mut harness: Harness, owner: &lasercraft::session::SessionOwner) {
    let handle = owner.client();
    disconnect(&handle);
    owner.shutdown(lasercraft::session::SHUTDOWN_LIMIT).unwrap();
    let receipts = harness.close_connections().unwrap();
    assert!(!receipts.is_empty());
    assert!(
        receipts
            .iter()
            .all(|r| r.inbound_frames > 0 && r.outbound_frames > 0)
    );
    harness.shutdown().unwrap();
}

#[test]
fn identical_value_replacement_retires_candidate_and_same_bytes_reprepare_succeeds() {
    let (harness, handle, output, owner) = fixture("score");
    harness
        .operator(json!({"action":"air_assist","state":"on","cut":4,"score":1}))
        .unwrap();
    let first = prepare(&handle);
    let old = first
        .candidate
        .ordinary_process_binding
        .as_ref()
        .unwrap()
        .observed_head_air
        .as_ref()
        .unwrap();
    let before = handle.device_settings_snapshot();
    assert!(old.is_current(&before));
    refresh(&handle); // No operator mutation: same settings, genuine replacement read.
    let replacement = handle.device_settings_snapshot();
    assert_ne!(before.attempt_id, replacement.attempt_id);
    assert_eq!(
        before.last_success.as_ref().unwrap().settings,
        replacement.last_success.as_ref().unwrap().settings
    );
    assert!(!old.is_current(&replacement));
    assert_eq!(
        handle
            .begin_upload(
                &first.candidate.candidate_id,
                &first.candidate.document_id,
                first.candidate.revision,
                handle.device_connection_snapshot().epoch,
                CompletionPolicy::Configure
            )
            .unwrap_err()
            .code,
        "stale_ordinary_process_context"
    );
    assert!(handle.upload_status().is_none());
    let next = prepare(&handle);
    assert_ne!(next.candidate.candidate_id, first.candidate.candidate_id);
    assert_eq!(next.candidate.gcode_sha256, first.candidate.gcode_sha256);
    upload_observed(
        &handle,
        &output,
        &next,
        1,
        lasercraft_simulator::toolpath::LaserBlockKind::Vector,
    );
    finish(harness, &owner);
}

#[test]
fn a_v2_air_pump_gets_studio_flow_beside_the_original_level() {
    let (harness, handle, output, owner) = fixture("cut");
    harness
        .operator(json!({"action":"air_assist","state":"on","cut":4,"score":1}))
        .unwrap();
    harness
        .operator(json!({"action":"air_pump_v2","firmware":"V1.0.4"}))
        .unwrap();
    refresh(&handle);
    let prepared = prepare(&handle);
    let binding = prepared
        .candidate
        .ordinary_process_binding
        .as_ref()
        .unwrap()
        .observed_head_air
        .as_ref()
        .unwrap();
    assert!(binding.air_pump_v2);
    let preview = upload_preview(&handle, &output, &prepared);
    assert!(!preview.air_assist_blocks.is_empty());
    assert!(
        preview
            .air_assist_blocks
            .iter()
            .all(|b| { b.requested_legacy_level == Some(4) && b.requested_v2_flow == Some(3900) })
    );
    finish(harness, &owner);
}

#[test]
fn observed_off_and_explicit_zero_stay_distinct_through_public_prepare_and_upload() {
    let (harness, handle, output, owner) = fixture("cut");
    harness
        .operator(json!({"action":"air_assist","state":"off","cut":4,"score":1}))
        .unwrap();
    let off = prepare(&handle);
    assert_eq!(
        off.candidate
            .ordinary_process_binding
            .as_ref()
            .unwrap()
            .observed_head_air
            .as_ref()
            .unwrap()
            .requested,
        HeadAirAssist::Off
    );
    let preview = upload_preview(&handle, &output, &off);
    assert!(!preview.air_assist_blocks.is_empty());
    assert!(
        preview
            .air_assist_blocks
            .iter()
            .all(|b| b.requested_legacy_level.is_none())
    );
    harness.operator(json!({"action":"stop"})).unwrap();
    // Configure-only upload retires its owner; use the public reconnect flow
    // rather than mistaking that lifecycle contract for an air binding failure.
    disconnect(&handle);
    assert_eq!(harness.close_connections().unwrap().len(), 2);
    connect(&handle);
    harness
        .operator(json!({"action":"air_assist","state":"on","cut":0,"score":0}))
        .unwrap();
    refresh(&handle);
    let zero = prepare(&handle);
    assert_eq!(
        zero.candidate
            .ordinary_process_binding
            .as_ref()
            .unwrap()
            .observed_head_air
            .as_ref()
            .unwrap()
            .requested,
        HeadAirAssist::Levels(HeadAirAssistLevels { cut: 0, score: 0 })
    );
    assert_ne!(off.candidate.gcode_sha256, zero.candidate.gcode_sha256);
    upload_observed(
        &handle,
        &output,
        &zero,
        0,
        lasercraft_simulator::toolpath::LaserBlockKind::Vector,
    );
    finish(harness, &owner);
}

#[test]
fn public_snapshot_contract_matrix_refuses_unknown_and_preserves_full_observation_binding() {
    use lasercraft::accessory_settings::{AirAssistState, Observed};
    use lasercraft::device::{DeviceSettingsSnapshot, PendingOperation, PublicFailure};
    use lasercraft::device_error::DeviceError::Refused;
    use lasercraft::process_preparation::ObservedHeadAirBinding;
    let (harness, handle, _, owner) = fixture("cut");
    harness
        .operator(json!({"action":"air_assist","state":"on","cut":4,"score":1}))
        .unwrap();
    prepare(&handle);
    let base = handle.device_settings_snapshot();
    let epoch = base.connection_epoch;
    let binding = ObservedHeadAirBinding::from_snapshot(&base, epoch).unwrap();
    // These clone mutations exercise public value semantics, not controller
    // reachability. The base itself came from a genuine successful Settings read.
    let assert_unavailable = |snapshot: DeviceSettingsSnapshot| {
        assert_eq!(
            ObservedHeadAirBinding::from_snapshot(&snapshot, epoch),
            Err(Refused("process_air_unavailable"))
        );
        assert!(!binding.is_current(&snapshot));
    };
    for state in [
        IdentityState::Unconfigured,
        IdentityState::Idle,
        IdentityState::Pending,
        IdentityState::Failed,
    ] {
        let mut changed = base.clone();
        changed.state = state;
        assert_unavailable(changed);
    }
    let mut changed = base.clone();
    changed.configured = false;
    assert_unavailable(changed);
    let mut changed = base.clone();
    changed.connection_epoch += 1;
    assert_unavailable(changed);
    let mut changed = base.clone();
    changed.attempt_id = None;
    assert_unavailable(changed);
    let mut changed = base.clone();
    changed.last_success = None;
    assert_unavailable(changed);
    let mut changed = base.clone();
    changed.last_error = Some(PublicFailure {
        phase: "settings",
        kind: "refused",
        device_code: Some(-1),
    });
    assert_unavailable(changed);
    let mut changed = base.clone();
    changed.last_success.as_mut().unwrap().accessories = None;
    assert_unavailable(changed);
    for state in [Observed::Missing, Observed::Absent, Observed::Invalid] {
        let mut changed = base.clone();
        changed
            .last_success
            .as_mut()
            .unwrap()
            .accessories
            .as_mut()
            .unwrap()
            .state = state;
        assert_unavailable(changed);
    }
    for level in [
        Observed::Missing,
        Observed::Absent,
        Observed::Invalid,
        Observed::Value(5),
        Observed::Value(255),
    ] {
        for cut in [true, false] {
            let mut changed = base.clone();
            let settings = &mut changed.last_success.as_mut().unwrap().settings;
            if cut {
                settings.airassist_cut = level.clone();
            } else {
                settings.airassist_grave = level.clone();
            }
            assert_unavailable(changed);
        }
    }
    for state in [AirAssistState::On, AirAssistState::Off] {
        let mut changed = base.clone();
        let accessories = changed
            .last_success
            .as_mut()
            .unwrap()
            .accessories
            .as_mut()
            .unwrap();
        accessories.state = Observed::Value(state);
        accessories.v2_source_predicate = Some(true);
        assert!(
            ObservedHeadAirBinding::from_snapshot(&changed, epoch)
                .unwrap()
                .air_pump_v2
        );
        changed
            .last_success
            .as_mut()
            .unwrap()
            .accessories
            .as_mut()
            .unwrap()
            .v2_source_predicate = None;
        assert_unavailable(changed);
    }
    let mut off_without_levels = base.clone();
    let observation = off_without_levels.last_success.as_mut().unwrap();
    observation.settings.airassist_cut = Observed::Missing;
    observation.settings.airassist_grave = Observed::Invalid;
    let accessories = observation.accessories.as_mut().unwrap();
    accessories.state = Observed::Value(AirAssistState::Off);
    accessories.head_air_enabled = Some(false);
    accessories.cut_level = Observed::Missing;
    accessories.score_level = Observed::Invalid;
    accessories.complete_head_air_levels = false;
    assert_eq!(
        ObservedHeadAirBinding::from_snapshot(&off_without_levels, epoch)
            .unwrap()
            .requested,
        HeadAirAssist::Off
    );
    let mut changed = base.clone();
    changed.attempt_id = Some(base.attempt_id.unwrap() + 1);
    assert!(!binding.is_current(&changed));
    let mut changed = base.clone();
    changed.last_success.as_mut().unwrap().observed_at_ms += 1;
    assert!(!binding.is_current(&changed));
    let mut changed = base.clone();
    changed.last_success.as_mut().unwrap().settings.beep_enable = Observed::Invalid;
    assert!(!binding.is_current(&changed));
    let mut changed = base.clone();
    changed
        .last_success
        .as_mut()
        .unwrap()
        .accessories
        .as_mut()
        .unwrap()
        .cut_level = Observed::Value(0);
    assert_eq!(
        ObservedHeadAirBinding::from_snapshot(&changed, epoch)
            .unwrap()
            .requested,
        binding.requested
    );
    assert!(
        !binding.is_current(&changed),
        "full observation equality includes accessory display fields"
    );
    // pending_operation is connection-wide. A Runtime read need not invalidate
    // a successful unchanged Settings observation; actual Settings state Pending
    // is refused above. This is not evidence of a controller race.
    let mut changed = base.clone();
    changed.pending_operation = Some(PendingOperation::Runtime);
    assert!(binding.is_current(&changed));
    finish(harness, &owner);
}
