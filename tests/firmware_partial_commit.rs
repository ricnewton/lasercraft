//! Component/durable composition proof, not a real-process or physical transport test.
use lasercraft::{
    application_storage::{firmware_receipt, lease::ApplicationLease},
    firmware::{parse_latest, verify_reader},
    firmware_update::{self, Attempt, Binding, DurablePhase, Phase, Receipt},
    identity::ExpectedIdentity,
    transport::upload_session::FirmwareInitiation,
    upload::{UploadIdentity, UploadOrigin},
    upload_io::{PendingBinaryWrite, PendingBinaryWriteError, PendingBinaryWriteState},
};
use md5::{Digest, Md5};
use std::{
    io::{self, Read, Write},
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tungstenite::{
    WebSocket,
    protocol::{Role, WebSocketConfig},
};

#[derive(Default)]
struct Wire {
    bytes: Vec<u8>,
    writes: usize,
    flushes: usize,
}
struct PrefixThenFailure(Arc<Mutex<Wire>>);
impl Read for PrefixThenFailure {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        Err(io::ErrorKind::WouldBlock.into())
    }
}
impl Write for PrefixThenFailure {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let mut wire = self.0.lock().unwrap();
        wire.writes += 1;
        match wire.writes {
            1 => {
                // Include some masked application bytes, not only a WS header.
                assert!(bytes.len() > 32);
                wire.bytes.extend_from_slice(&bytes[..32]);
                Ok(32)
            }
            2 => Err(io::ErrorKind::WouldBlock.into()),
            _ => Err(io::ErrorKind::BrokenPipe.into()),
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.lock().unwrap().flushes += 1;
        Ok(())
    }
}

#[test]
fn partial_commit_failure_preserves_durable_uncertainty_without_resubmission() {
    let directory = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!(
        "target/firmware-partial-commit-{}",
        rand::random::<u64>()
    ));
    std::fs::create_dir_all(&directory).unwrap();
    let database = directory.join("library.sqlite3");
    let lease = ApplicationLease::acquire(&database).unwrap();
    let raw = b"component firmware image";
    let mut package = parse_latest(include_bytes!(
        "../tests/fixtures/evidence/firmware-research-20261021/latest-response.json"
    ))
    .unwrap()
    .unwrap();
    package.size = raw.len() as u64;
    package.md5 = format!("{:x}", Md5::digest(raw));
    let target = package.application_version.clone().unwrap();
    let image = Arc::new(verify_reader(&package, &raw[..], |_, _| true).unwrap());
    let binding = Binding {
        attempt_id: 1,
        profile_generation: 1,
        owner_token: 1,
        connection_epoch: 1,
    };
    let expected = ExpectedIdentity {
        machine_type: "M1 Ultra".into(),
        laser_power: 20.0,
        firmware: Some(lasercraft::identity::SIMULATOR_FIRMWARE.into()),
    };
    let mut attempt =
        Attempt::new(image, binding, expected.firmware.clone().unwrap(), target).unwrap();
    let receipt = Receipt::prepared(
        attempt.snapshot(),
        "127.0.0.1:28900".parse().unwrap(),
        lasercraft::identity::simulator_leaf_pin(),
        expected,
    )
    .unwrap();
    firmware_receipt::reserve(lease.database(), &receipt).unwrap();
    attempt.ready_acknowledged(binding).unwrap();
    attempt.record_chunk_written(binding, 0, raw.len()).unwrap();
    attempt.transfer_finished(binding).unwrap();
    let (commit_bytes, _) = firmware_update::commit(10, 11).unwrap();
    let payload_len = commit_bytes.len();
    let expected_prefix = commit_bytes[..16].to_vec();
    let wire = Arc::new(Mutex::new(Wire::default()));
    let mut socket = WebSocket::from_raw_socket(
        PrefixThenFailure(wire.clone()),
        Role::Client,
        Some(WebSocketConfig::default().write_buffer_size(0)),
    );
    let mut writer = PendingBinaryWrite::new(
        UploadOrigin {
            identity: UploadIdentity {
                attempt: binding.attempt_id,
                connection_epoch: binding.connection_epoch,
                channel: 1,
            },
            token: 1,
        },
        commit_bytes,
        Instant::now() + Duration::from_secs(5),
    )
    .unwrap();
    firmware_receipt::commit_barrier(lease.database(), &receipt.id).unwrap();
    assert_eq!(
        firmware_receipt::load(lease.database())
            .unwrap()
            .unwrap()
            .phase,
        DurablePhase::CommitMayHaveBeenSent
    );
    assert_eq!(wire.lock().unwrap().writes, 0);
    attempt.commit_started(binding).unwrap();
    assert_eq!(
        writer.poll(&mut socket, Instant::now()).unwrap(),
        PendingBinaryWriteState::Flushing
    );
    {
        let wire = wire.lock().unwrap();
        assert_eq!(wire.writes, 2);
        assert_eq!(wire.bytes.len(), 32);
        assert!(wire.bytes.len() < payload_len);
        // Decode the mask/header to prove this prefix belongs to the actual
        // binary commit frame, while remaining deliberately incomplete.
        assert_eq!(wire.bytes[0], 0x82);
        assert_ne!(wire.bytes[1] & 0x80, 0);
        let mask_start = match wire.bytes[1] & 0x7f {
            126 => 4,
            127 => 10,
            _ => 2,
        };
        let payload_start = mask_start + 4;
        let decoded: Vec<u8> = wire.bytes[payload_start..payload_start + 16]
            .iter()
            .enumerate()
            .map(|(i, byte)| byte ^ wire.bytes[mask_start + i % 4])
            .collect();
        assert_eq!(decoded, expected_prefix);
    }
    let error = PendingBinaryWriteError::Io(io::ErrorKind::BrokenPipe);
    assert_eq!(writer.poll(&mut socket, Instant::now()), Err(error));
    assert_eq!(writer.state(), PendingBinaryWriteState::Failed);
    let counts = {
        let w = wire.lock().unwrap();
        (w.writes, w.flushes, w.bytes.clone())
    };
    for _ in 0..3 {
        assert_eq!(writer.poll(&mut socket, Instant::now()), Err(error));
    }
    {
        let w = wire.lock().unwrap();
        assert_eq!((w.writes, w.flushes, w.bytes.clone()), counts);
    }
    drop(socket); // Required owner retirement after a partial failed write.
    attempt.interrupt(binding, false).unwrap();
    assert_eq!(attempt.snapshot().phase, Phase::OutcomeUnknown);
    assert!(attempt.commit_started(binding).is_err());
    let persisted = firmware_receipt::load(lease.database()).unwrap().unwrap();
    assert_eq!(persisted.phase, DurablePhase::CommitMayHaveBeenSent);
    drop(attempt);
    drop(lease);
    let lease = ApplicationLease::acquire(&database).unwrap();
    let reloaded = firmware_receipt::load(lease.database()).unwrap().unwrap();
    assert_eq!(reloaded, persisted);
    let fresh = Binding {
        attempt_id: 2,
        profile_generation: 2,
        owner_token: 2,
        connection_epoch: 2,
    };
    let mut restored = FirmwareInitiation::restore_for_recovery(&reloaded, fresh).unwrap();
    assert_eq!(restored.attempt.snapshot().phase, Phase::OutcomeUnknown);
    assert!(restored.attempt.blocks_device_work());
    assert!(restored.attempt.ready_acknowledged(fresh).is_err());
    assert!(restored.attempt.commit_started(fresh).is_err());
    assert!(restored.attempt.accept_identity(fresh).is_err());
    assert!(firmware_receipt::resolve_without_commit(lease.database(), &receipt.id).is_err());
    drop(restored);
    drop(lease);
    std::fs::remove_dir_all(directory).unwrap();
}
