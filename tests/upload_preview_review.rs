//! Offline shared preparation journey. No device connection is configured.
use lasercraft::{
    job::{MaterialCategory, PlanarJobContext, PlanarSetupProfile},
    job_archive::build_single_laser_archive,
    playback::PlaybackCommand,
    score::PlanarTranslation,
    session::{LiveRequest, SessionHandle},
    transport::upload_session::CompletionPolicy,
};
use serde_json::json;
use sha2::{Digest, Sha256};

fn request(
    handle: &SessionHandle,
    action: &str,
    arguments: serde_json::Value,
) -> lasercraft::session::LiveReply {
    let metadata = handle.metadata();
    handle.request(LiveRequest {
        action: action.into(),
        arguments,
        expected_document_id: Some(metadata.document_id),
        expected_revision: Some(metadata.revision),
        discard_document_id: None,
    })
}
fn context() -> PlanarJobContext {
    PlanarJobContext {
        profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
        material_category: MaterialCategory::Wood,
        translation: PlanarTranslation::explicit_offline(29., -7.),
        manual_distance_mm: Some(10.),
    }
}

#[test]
fn curved_svg_multiple_passes_bind_shared_preview_and_unqualified_begin() {
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let imported = request(
        &handle,
        "import_svg_design",
        json!({"svg":
        include_str!("svg_ordinary_fixtures/styled-cut.svg")}),
    );
    assert!(imported.ok, "{:?}", imported.error);
    let id = imported.result.unwrap()["shape_ids"][1].as_u64().unwrap();
    assert!(
        request(
            &handle,
            "set_processing_mode",
            json!({"id":id,"mode":"cut"})
        )
        .ok
    );
    assert!(
        request(
            &handle,
            "set_process_settings",
            json!({"id":id,"mode":"cut",
        "settings":{"power_percent":2.0,"speed_mm_s":16.0,"passes":2}})
        )
        .ok
    );
    let metadata = handle.metadata();
    let began = request(
        &handle,
        "begin_prepared_preview",
        json!({"context":context()}),
    );
    assert!(began.ok, "{:?}", began.error);
    let response = began.result.unwrap()["prepared_preview"].clone();
    let candidate = handle
        .prepare_upload(&metadata.document_id, metadata.revision, context())
        .unwrap();
    let local = handle.try_prepared_preview_data().unwrap().unwrap();
    assert_eq!(response["generation"], local.snapshot.generation);
    assert_eq!(response["gcode_sha256"], candidate.gcode_sha256);
    assert_eq!(local.snapshot.context, candidate.context);
    assert_eq!(local.summary.gcode_sha256, candidate.gcode_sha256);
    assert!(
        local
            .timeline
            .vertices
            .iter()
            .any(|vertex| vertex.pass_index == Some(1))
    );
    assert!(local.timeline.vertices.iter().any(|vertex| vertex.travel));
    assert!(local.timeline.vertices.iter().any(|vertex| !vertex.travel));
    let job = handle
        .prepare_job_snapshot(&metadata.document_id, metadata.revision, context())
        .unwrap();
    assert_eq!(
        format!("{:x}", Sha256::digest(job.job.gcode.as_bytes())),
        candidate.gcode_sha256
    );
    let archive = build_single_laser_archive(job.job.gcode.as_bytes()).unwrap();
    assert_eq!(
        format!("{:x}", Sha256::digest(&archive.zip_bytes)),
        candidate.archive_sha256
    );
    // Block offsets affect raw motion, while the viewer restores normalized artwork positions.
    assert!((local.timeline.vertices[0].position.x - 111.254).abs() < 0.001);
    assert!((local.timeline.vertices[0].position.y - 127.49).abs() < 0.001);
    assert!(job.job.gcode.contains("G0X82.254Y134.49"));
    assert!(job.job.gcode.contains("blockConfig"));
    let generation = local.snapshot.generation.clone();
    let revision = local.snapshot.control_revision;
    let path = request(
        &handle,
        "control_prepared_preview",
        json!({"expected_generation":generation,
        "expected_control_revision":revision,"command":PlaybackCommand::ShowPath}),
    );
    assert!(path.ok, "{:?}", path.error);
    let fresh = handle.prepared_preview_data().unwrap();
    assert_eq!(fresh.snapshot.generation, generation);
    assert_eq!(fresh.snapshot.control_revision, revision + 1);
    let controls = [
        PlaybackCommand::SetTrajectory { visible: false },
        PlaybackCommand::SetSpeed { multiplier: 2.0 },
        PlaybackCommand::Seek {
            distance_mm: fresh.snapshot.total_distance_mm / 2.0,
        },
        PlaybackCommand::Play,
        PlaybackCommand::Pause,
        PlaybackCommand::ShowArtwork,
    ];
    for command in controls {
        let current = handle.prepared_preview_data().unwrap();
        let reply = request(
            &handle,
            "control_prepared_preview",
            json!({
                "expected_generation": current.snapshot.generation,
                "expected_control_revision": current.snapshot.control_revision,
                "command": command,
            }),
        );
        assert!(reply.ok, "{:?}", reply.error);
    }
    assert_eq!(
        handle.prepared_preview_data().unwrap().snapshot.generation,
        generation
    );
    let stale = request(
        &handle,
        "control_prepared_preview",
        json!({"expected_generation":generation,
        "expected_control_revision":revision,"command":PlaybackCommand::Play}),
    );
    assert_eq!(stale.code.as_deref(), Some("stale_prepared_preview"));
    let result = handle.begin_upload(
        &candidate.candidate_id,
        &metadata.document_id,
        metadata.revision,
        handle.device_connection_snapshot().epoch,
        CompletionPolicy::Configure,
    );
    assert_eq!(result.unwrap_err().code, "upload_not_qualified");
}

#[test]
fn atomic_review_snapshot_detects_external_candidate_replacement_with_same_hash() {
    let gui_owner = lasercraft::session::SessionOwner::new().unwrap();
    let gui = gui_owner.client();
    gui.add_rectangle(10., 20., 30., 40.).unwrap();
    let external = gui.clone();
    let metadata = gui.metadata();
    let started = request(&gui, "begin_prepared_preview", json!({"context":context()}));
    assert!(started.ok);
    let first = gui
        .prepare_upload(&metadata.document_id, metadata.revision, context())
        .unwrap();
    let before = gui.job().upload_review();
    assert_eq!(before.0.document_id, metadata.document_id);
    assert_eq!(before.1.as_ref(), Some(&first));
    let second = external
        .prepare_upload(&metadata.document_id, metadata.revision, context())
        .unwrap();
    assert_ne!(first.candidate_id, second.candidate_id);
    assert_eq!(first.gcode_sha256, second.gcode_sha256);
    let after = gui.job().upload_review();
    assert_eq!(after.0.revision, metadata.revision);
    assert_eq!(after.1.as_ref(), Some(&second));
    assert_eq!(
        after.2.unwrap().snapshot.generation,
        before.2.unwrap().snapshot.generation
    );
    let rejected = gui
        .begin_upload(
            &first.candidate_id,
            &metadata.document_id,
            metadata.revision,
            gui.device_connection_snapshot().epoch,
            CompletionPolicy::Configure,
        )
        .unwrap_err();
    assert_eq!(rejected.code, "stale_upload_candidate");
}

#[test]
fn manual_signed_offsets_keep_viewer_normalized_and_begin_gated() {
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    handle.add_rectangle(50., 60., 10., 10.).unwrap();
    let metadata = handle.metadata();
    let manual = PlanarJobContext {
        profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
        material_category: MaterialCategory::Wood,
        translation: PlanarTranslation::explicit_offline(28.461, -0.812),
        manual_distance_mm: Some(26.2),
    };
    let began = request(&handle, "begin_prepared_preview", json!({"context":manual}));
    assert!(began.ok, "{:?}", began.error);
    let candidate = handle
        .prepare_upload(&metadata.document_id, metadata.revision, manual)
        .unwrap();
    let preview = handle.prepared_preview_data().unwrap();
    let job = handle
        .prepare_job_snapshot(&metadata.document_id, metadata.revision, manual)
        .unwrap();
    assert_eq!(preview.snapshot.context, manual);
    assert_eq!(candidate.context, manual);
    assert_eq!(preview.summary.gcode_sha256, candidate.gcode_sha256);
    assert_eq!(
        format!("{:x}", Sha256::digest(job.job.gcode.as_bytes())),
        candidate.gcode_sha256
    );
    assert!((preview.timeline.vertices[0].position.x - 50.).abs() < 0.001);
    assert!((preview.timeline.vertices[0].position.y - 60.).abs() < 0.001);
    assert!(
        job.job.gcode.contains("G0X21.539Y60.812"),
        "{}",
        job.job.gcode
    );
    let rejected = handle
        .begin_upload(
            &candidate.candidate_id,
            &metadata.document_id,
            metadata.revision,
            handle.device_connection_snapshot().epoch,
            CompletionPolicy::Configure,
        )
        .unwrap_err();
    assert_eq!(rejected.code, "upload_not_qualified");
}
