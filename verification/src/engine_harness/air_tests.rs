//! Engine actions through real byte transport into the independent host. Expected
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

pub(crate) fn fixture(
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
        .join("air-engine-host")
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
pub(crate) fn action(handle: &SessionHandle, name: &str, args: Value) {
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
pub(crate) fn prepare(handle: &SessionHandle) -> OrdinaryProcessPrepared {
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
pub(crate) fn upload_preview(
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
pub(crate) fn finish(mut harness: Harness, owner: &lasercraft::session::SessionOwner) {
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
fn ordinary_uncached_air_read_uploads_all_operations_to_independent_observer() {
    for kind in ["cut", "score", "fill", "raster"] {
        let (harness, handle, output, owner) = fixture(kind);
        assert!(handle.device_settings_snapshot().last_success.is_none());
        harness
            .operator(json!({"action":"air_assist","state":"on","cut":4,"score":1}))
            .unwrap();
        let prepared = prepare(&handle);
        let settings = handle.device_settings_snapshot();
        let binding = prepared
            .candidate
            .ordinary_process_binding
            .as_ref()
            .unwrap()
            .observed_head_air
            .as_ref()
            .unwrap();
        assert_eq!(settings.state, IdentityState::Succeeded);
        assert_eq!(Some(binding.settings_attempt_id), settings.attempt_id);
        assert_eq!(
            binding.connection_epoch,
            handle.device_connection_snapshot().epoch
        );
        assert_eq!(
            binding.requested,
            HeadAirAssist::Levels(HeadAirAssistLevels { cut: 4, score: 1 })
        );
        upload_observed(
            &handle,
            &output,
            &prepared,
            if kind == "cut" { 4 } else { 1 },
            if matches!(kind, "fill" | "raster") {
                lasercraft_simulator::toolpath::LaserBlockKind::Bitmap
            } else {
                lasercraft_simulator::toolpath::LaserBlockKind::Vector
            },
        );
        finish(harness, &owner);
    }
}

#[test]
fn ordinary_replaced_air_observation_refuses_old_candidate_and_uploads_new_levels() {
    let (harness, handle, output, owner) = fixture("score");
    let first = prepare(&handle);
    harness
        .operator(json!({"action":"air_assist","state":"on","cut":2,"score":3}))
        .unwrap();
    refresh(&handle);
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
    assert_ne!(first.candidate.candidate_id, next.candidate.candidate_id);
    assert_ne!(first.candidate.gcode_sha256, next.candidate.gcode_sha256);
    assert_eq!(
        next.candidate
            .ordinary_process_binding
            .as_ref()
            .unwrap()
            .observed_head_air
            .as_ref()
            .unwrap()
            .requested,
        HeadAirAssist::Levels(HeadAirAssistLevels { cut: 2, score: 3 })
    );
    upload_observed(
        &handle,
        &output,
        &next,
        3,
        lasercraft_simulator::toolpath::LaserBlockKind::Vector,
    );
    finish(harness, &owner);
}

#[test]
fn ordinary_failed_settings_read_invalidates_candidate_and_reconnect_prepares_again() {
    let (harness, handle, output, owner) = fixture("fill");
    let first = prepare(&handle);
    let epoch = handle.device_connection_snapshot().epoch;
    harness
        .operator(json!({"action":"fault","kind":"disconnect"}))
        .unwrap();
    handle.refresh_device_settings_connected(epoch).unwrap();
    wait(&handle, "settings read disconnect", || {
        handle.device_connection_snapshot().state == ConnectionState::Failed
    });
    assert!(handle.device_settings_snapshot().last_success.is_none());
    assert_eq!(
        handle
            .begin_upload(
                &first.candidate.candidate_id,
                &first.candidate.document_id,
                first.candidate.revision,
                epoch,
                CompletionPolicy::Configure
            )
            .unwrap_err()
            .code,
        "stale_ordinary_process_context"
    );
    assert!(handle.upload_status().is_none());
    disconnect(&handle);
    assert!(!harness.close_connections().unwrap().is_empty());
    harness
        .operator(json!({"action":"fault","kind":null}))
        .unwrap();
    harness
        .operator(json!({"action":"air_assist","state":"on","cut":2,"score":3}))
        .unwrap();
    connect(&handle);
    assert_ne!(handle.device_connection_snapshot().epoch, epoch);
    assert!(handle.device_settings_snapshot().last_success.is_none());
    let next = prepare(&handle);
    assert_eq!(
        next.candidate
            .ordinary_process_binding
            .as_ref()
            .unwrap()
            .observed_head_air
            .as_ref()
            .unwrap()
            .connection_epoch,
        handle.device_connection_snapshot().epoch
    );
    upload_observed(
        &handle,
        &output,
        &next,
        3,
        lasercraft_simulator::toolpath::LaserBlockKind::Bitmap,
    );
    finish(harness, &owner);
}

#[test]
fn ordinary_mixed_air_upload_preserves_cut_and_engraving_levels_per_block() {
    use lasercraft_simulator::toolpath::LaserBlockKind::{Bitmap, Vector};
    let (harness, handle, output, owner) = fixture("cut");
    for (index, operation) in ["score", "fill"].into_iter().enumerate() {
        let shape = handle
            .add_rectangle(20. + 10. * index as f64, 10., 2., 2.)
            .unwrap();
        let (_, selection, _) = handle.editor_snapshot();
        action(
            &handle,
            "set_vector_operation",
            json!({"shape_id":shape,
            "operation":operation,"expected_selection_epoch":selection.selection_epoch}),
        );
    }
    action(
        &handle,
        "import_bitmap_file",
        json!({"path":PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../tests/fixtures/specs/draft/fixtures/UI-019/opaque-asymmetric.png")}),
    );
    harness
        .operator(json!({"action":"air_assist","state":"on","cut":4,"score":1}))
        .unwrap();
    let prepared = prepare(&handle);
    let preview = upload_preview(&handle, &output, &prepared);
    assert_eq!(preview.air_assist_blocks.len(), 4);
    assert_eq!(
        preview
            .air_assist_blocks
            .iter()
            .filter(|b| b.kind == Vector && b.requested_legacy_level == Some(4))
            .count(),
        1
    );
    assert_eq!(
        preview
            .air_assist_blocks
            .iter()
            .filter(|b| b.kind == Vector && b.requested_legacy_level == Some(1))
            .count(),
        1
    );
    assert_eq!(
        preview
            .air_assist_blocks
            .iter()
            .filter(|b| b.kind == Bitmap && b.requested_legacy_level == Some(1))
            .count(),
        2
    );
    for (index, block) in preview.air_assist_blocks.iter().enumerate() {
        let powered: Vec<_> = preview
            .segments
            .iter()
            .filter(|segment| segment.block_index == Some(index) && segment.laser)
            .collect();
        assert!(!powered.is_empty(), "block must exercise powered motion");
        assert!(
            powered
                .iter()
                .all(|segment| segment.requested_legacy_air_level == block.requested_legacy_level),
            "air request must precede the first powered segment and cover the whole block"
        );
    }
    finish(harness, &owner);
}

#[test]
fn ordinary_air_off_and_enabled_zero_remain_distinct_in_uploaded_commands() {
    for (state, expected) in [("off", None), ("on", Some(0))] {
        let (harness, handle, output, owner) = fixture("cut");
        harness
            .operator(json!({"action":"air_assist","state":state,"cut":0,"score":0}))
            .unwrap();
        let prepared = prepare(&handle);
        let preview = upload_preview(&handle, &output, &prepared);
        assert_eq!(preview.air_assist_blocks.len(), 1);
        assert_eq!(
            preview.air_assist_blocks[0].requested_legacy_level,
            expected
        );
        assert!(
            preview
                .segments
                .iter()
                .filter(|segment| segment.block_index == Some(0))
                .all(|segment| segment.requested_legacy_air_level == expected)
        );
        finish(harness, &owner);
    }
}
