use super::*;
use lasercraft::{
    identity::ExpectedIdentity,
    parity::Credentials,
    transport::{
        ConnectionInterrupt, IoControl, QualificationEndpoint, TwoStageCall,
        connect_retained_expected_with_runtime,
    },
};
use std::{
    io::{Read, Write},
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};
static RUN: AtomicU64 = AtomicU64::new(0);
fn output() -> PathBuf {
    std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/reliability/sim-build")
        })
        .join("controlled-host-evidence")
        .join(format!(
            "{}-{}-{:016x}",
            std::process::id(),
            RUN.fetch_add(1, Ordering::SeqCst),
            rand::random::<u64>()
        ))
}
pub(super) fn harness() -> Harness {
    Harness::new_controlled(&output()).unwrap()
}
pub(super) fn endpoint() -> QualificationEndpoint {
    QualificationEndpoint {
        address: "127.0.0.1:28900".parse().unwrap(),
        session_id: "550e8400-e29b-41d4-a716-446655440000".into(),
        origin: "atomm://renderer".into(),
        leaf_sha256: [1; 32],
    }
}
pub(super) fn credentials() -> Credentials<'static> {
    Credentials {
        user_id: "mk-guest",
        user_key: "bWFrZWJsb2NrLXh0b29s",
        timezone: "UTC",
        token: "",
    }
}
pub(super) fn call() -> TwoStageCall {
    TwoStageCall {
        parity_timestamp_ms: 1,
        parity_transaction_id: 1,
        identity_timestamp_ms: 2,
        identity_transaction_id: 2,
        connect_timeout: Duration::from_secs(1),
        io_timeout: Duration::from_secs(1),
        overall_timeout: Duration::from_secs(3),
    }
}
pub(super) fn expected() -> ExpectedIdentity {
    ExpectedIdentity {
        machine_type: "M1 Ultra".into(),
        laser_power: 20.0,
        firmware: Some("m1-ultra-workflow-1".into()),
    }
}

struct EventControl(Sender<()>);
impl IoControl for EventControl {
    fn interrupt(&self) -> io::Result<()> {
        let _ = self.0.try_send(());
        Ok(())
    }
    fn set_read_timeout(&self, _: Option<Duration>) -> io::Result<()> {
        Ok(())
    }
    fn set_write_timeout(&self, _: Option<Duration>) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn paused_timer_never_auto_advances_and_fires_only_at_explicit_deadline() {
    let mut harness = harness();
    let clock = harness.clock().unwrap();
    let registrations = clock.observe_registrations().unwrap();
    let start = clock.now();
    let (sent, fired) = flume::bounded(1);
    let lease = clock
        .arm_interrupt(
            start + Duration::from_secs(1),
            IoControlHandle::new(Arc::new(EventControl(sent))),
        )
        .unwrap();
    let registered = registrations.recv_timeout(JOIN_TIMEOUT).unwrap();
    assert_eq!(registered.deadline, start + Duration::from_secs(1));
    assert!(matches!(
        fired.recv_timeout(Duration::from_millis(20)),
        Err(flume::RecvTimeoutError::Timeout)
    ));
    assert_eq!(clock.now(), start);
    assert_eq!(
        harness.advance(Duration::from_millis(999)).unwrap(),
        (start + Duration::from_millis(999), 999)
    );
    assert!(fired.try_recv().is_err());
    assert_eq!(
        harness.advance(Duration::from_millis(1)).unwrap(),
        (start + Duration::from_secs(1), 1000)
    );
    fired.recv_timeout(JOIN_TIMEOUT).unwrap();
    drop(lease);
    assert_eq!(clock.active_timers(), 0);
    harness.shutdown().unwrap();
}

#[test]
fn controlled_read_timeout_does_not_close_pipe_and_accepted_data_still_reads() {
    let mut harness = harness();
    let clock = harness.clock().unwrap();
    let registrations = clock.observe_registrations().unwrap();
    let start = clock.now();
    let (mut left, mut right) = byte_pipe::pair();
    left.bind_time(Some(clock.clone()));
    right.bind_time(Some(clock.clone()));
    left.handle()
        .set_read_timeout(Some(Duration::from_millis(10)))
        .unwrap();
    let (done, result) = flume::bounded(1);
    let task = thread::spawn(move || {
        let observed = left.read(&mut [0]);
        let _ = done.send((left, observed));
    });
    let registered = registrations.recv_timeout(JOIN_TIMEOUT).unwrap();
    assert_eq!(registered.deadline, start + Duration::from_millis(10));
    assert!(matches!(
        result.recv_timeout(Duration::from_millis(20)),
        Err(flume::RecvTimeoutError::Timeout)
    ));
    harness.advance(Duration::from_millis(9)).unwrap();
    assert!(result.try_recv().is_err());
    harness.advance(Duration::from_millis(1)).unwrap();
    let (mut left, observed) = result.recv_timeout(JOIN_TIMEOUT).unwrap();
    assert_eq!(observed.unwrap_err().kind(), io::ErrorKind::TimedOut);
    task.join().unwrap();
    right.write_all(b"x").unwrap();
    let mut byte = [0];
    left.read_exact(&mut byte).unwrap();
    assert_eq!(byte, *b"x");
    drop(left);
    drop(right);
    assert_eq!(clock.active_timers(), 0);
    harness.shutdown().unwrap();
}

#[test]
fn controlled_admission_uses_real_wire_and_idle_timeout_preserves_owner() {
    let mut harness = harness();
    let clock = harness.clock().unwrap();
    let registrations = clock.observe_registrations().unwrap();
    let interrupt = ConnectionInterrupt::new();
    let (mut session, identity) = connect_retained_expected_with_runtime(
        &endpoint(),
        credentials(),
        call(),
        clock.now(),
        &interrupt,
        Some(&expected()),
        harness.transport_runtime(),
    )
    .unwrap();
    assert_eq!(identity.code, 0);
    assert_eq!(
        harness
            .operator(serde_json::json!({"action":"query"}))
            .unwrap()["state"]["clock_ms"],
        0
    );
    let read = harness.connector.workers.lock().unwrap()[0]
        .client_reads
        .clone();
    let read_deadline = clock.now() + Duration::from_millis(100);
    let (done, result) = flume::bounded(1);
    let worker = thread::spawn(move || {
        let observed = session.poll_idle(Duration::from_millis(100));
        let _ = done.send((session, observed));
    });
    let bound = Instant::now() + JOIN_TIMEOUT;
    while read.load(Ordering::SeqCst) == 0 {
        assert!(Instant::now() < bound);
        thread::yield_now();
    }
    while registrations.recv_timeout(JOIN_TIMEOUT).unwrap().deadline != read_deadline {}
    harness.advance(Duration::from_millis(100)).unwrap();
    let (session, observed) = result.recv_timeout(JOIN_TIMEOUT).unwrap();
    observed.unwrap();
    worker.join().unwrap();
    drop(session);
    assert_eq!(harness.close_connections().unwrap().len(), 1);
    harness.shutdown().unwrap();
}

#[test]
fn controlled_startup_failure_releases_auto_advance_inhibitor() {
    let path = output();
    std::fs::create_dir_all(&path).unwrap();
    std::fs::write(path.join("trace.jsonl"), b"existing").unwrap();
    assert!(Harness::new_controlled(&path).is_err());
}

#[test]
fn controlled_harness_drop_joins_timers_and_releases_auto_advance_inhibitor() {
    let harness = harness();
    let clock = harness.clock().unwrap();
    let registrations = clock.observe_registrations().unwrap();
    let (sent, fired) = flume::bounded(1);
    let lease = clock
        .arm_interrupt(
            clock.now() + Duration::from_secs(60),
            IoControlHandle::new(Arc::new(EventControl(sent))),
        )
        .unwrap();
    registrations.recv_timeout(JOIN_TIMEOUT).unwrap();
    drop(harness);
    assert_eq!(clock.active_timers(), 0);
    assert!(fired.try_recv().is_err());
    drop(lease);
    assert!(clock.infrastructure_failures().is_empty());
    assert!(
        clock
            .arm_interrupt(
                clock.now() + Duration::from_secs(1),
                IoControlHandle::new(Arc::new(EventControl(flume::bounded(1).0))),
            )
            .is_err()
    );
}

#[test]
fn controlled_full_queue_write_timeout_uses_same_clock_without_closing_pipe() {
    let mut harness = harness();
    let clock = harness.clock().unwrap();
    let registrations = clock.observe_registrations().unwrap();
    let start = clock.now();
    let (mut left, mut right) = byte_pipe::pair();
    left.bind_time(Some(clock.clone()));
    right.bind_time(Some(clock.clone()));
    for _ in 0..32 {
        left.write_all(b"x").unwrap();
    }
    left.handle()
        .set_write_timeout(Some(Duration::from_millis(10)))
        .unwrap();
    let (done, result) = flume::bounded(1);
    let task = thread::spawn(move || {
        let observed = left.write(b"y");
        let _ = done.send((left, observed));
    });
    assert_eq!(
        registrations.recv_timeout(JOIN_TIMEOUT).unwrap().deadline,
        start + Duration::from_millis(10)
    );
    // Hold longer in real time than this product timeout: a hidden system wait
    // would expire and fail this assertion, even without advancing the driver.
    assert!(matches!(
        result.recv_timeout(Duration::from_millis(20)),
        Err(flume::RecvTimeoutError::Timeout)
    ));
    harness.advance(Duration::from_millis(9)).unwrap();
    assert!(result.try_recv().is_err());
    harness.advance(Duration::from_millis(1)).unwrap();
    let (mut left, observed) = result.recv_timeout(JOIN_TIMEOUT).unwrap();
    assert_eq!(observed.unwrap_err().kind(), io::ErrorKind::TimedOut);
    task.join().unwrap();
    for _ in 0..32 {
        let mut byte = [0];
        right.read_exact(&mut byte).unwrap();
        assert_eq!(byte, *b"x");
    }
    left.write_all(b"z").unwrap();
    let mut byte = [0];
    right.read_exact(&mut byte).unwrap();
    assert_eq!(byte, *b"z");
    drop(left);
    drop(right);
    harness.shutdown().unwrap();
}

pub(super) fn wait_client_read(harness: &Harness) {
    let read = harness.connector.workers.lock().unwrap()[0]
        .client_reads
        .clone();
    let bound = Instant::now() + JOIN_TIMEOUT;
    while read.load(Ordering::SeqCst) == 0 {
        assert!(
            Instant::now() < bound,
            "client did not register a byte-read wait"
        );
        thread::yield_now();
    }
}

#[test]
fn controlled_admission_timeout_and_cancellation_have_receipts_and_next_owner_recovery() {
    for cancel in [false, true] {
        let mut harness = harness();
        let clock = harness.clock().unwrap();
        let activation = harness.hold_output(true).unwrap();
        let runtime = harness.transport_runtime();
        let interrupt = ConnectionInterrupt::new();
        let stopping = interrupt.clone();
        let accepted = clock.now();
        let (done, result) = flume::bounded(1);
        let worker = thread::spawn(move || {
            let observed = connect_retained_expected_with_runtime(
                &endpoint(),
                credentials(),
                call(),
                accepted,
                &stopping,
                Some(&expected()),
                runtime,
            );
            let _ = done.send(observed);
        });
        let held = harness.held_output_receipt(activation).unwrap();
        assert_eq!(held.role, ConnectionRole::Instruction);
        assert!(held.bytes > 10);
        wait_client_read(&harness);
        if cancel {
            interrupt.cancel();
        } else {
            harness.advance(Duration::from_millis(999)).unwrap();
            assert!(
                result.try_recv().is_err(),
                "admission read expired before its registered one-second deadline"
            );
            harness.advance(Duration::from_millis(1)).unwrap();
        }
        let observed = result.recv_timeout(JOIN_TIMEOUT).unwrap();
        let Err(error) = observed else {
            panic!("held admission unexpectedly succeeded")
        };
        assert_eq!(
            error.failure,
            if cancel {
                lasercraft::transport::StageFailure::Cancelled
            } else {
                lasercraft::transport::StageFailure::Timeout
            }
        );
        worker.join().unwrap();
        let first = harness.close_connections().unwrap();
        assert_eq!(first.len(), 1);
        assert_eq!(held.connection_id, first[0].connection_id);
        assert_eq!(held.generation, first[0].generation);
        assert_eq!(first[0].inbound_frames, 1);
        harness.hold_output(false).unwrap();
        let (mut next, _) = connect_retained_expected_with_runtime(
            &endpoint(),
            credentials(),
            call(),
            clock.now(),
            &ConnectionInterrupt::new(),
            Some(&expected()),
            harness.transport_runtime(),
        )
        .unwrap();
        // Broader controlled operations remain explicitly refused before send.
        assert_eq!(
            next.read_identity(3, clock.now()).unwrap_err().failure,
            lasercraft::transport::StageFailure::InvalidConfiguration
        );
        drop(next);
        let second = harness.close_connections().unwrap();
        assert_eq!(second[0].generation, first[0].generation + 1);
        assert_eq!(second[0].inbound_frames, 2);
        harness.shutdown().unwrap();
    }
}

#[test]
fn controlled_missing_pong_expires_at_eleven_seconds_then_reconnects() {
    let mut harness = harness();
    let clock = harness.clock().unwrap();
    let (mut session, _) = connect_retained_expected_with_runtime(
        &endpoint(),
        credentials(),
        call(),
        clock.now(),
        &ConnectionInterrupt::new(),
        Some(&expected()),
        harness.transport_runtime(),
    )
    .unwrap();
    harness.advance(Duration::from_secs(3)).unwrap();
    let activation = harness.hold_output(true).unwrap();
    session.poll_idle(Duration::ZERO).unwrap();
    let held = harness.held_output_receipt(activation).unwrap();
    assert!(held.bytes > 10);
    harness.advance(Duration::from_millis(10999)).unwrap();
    // The outstanding ping is still pending and must not be duplicated.
    session.poll_idle(Duration::ZERO).unwrap();
    harness.advance(Duration::from_millis(1)).unwrap();
    assert_eq!(
        session.poll_idle(Duration::ZERO).unwrap_err().failure,
        lasercraft::transport::StageFailure::Timeout
    );
    drop(session);
    let first = harness.close_connections().unwrap();
    assert_eq!(held.connection_id, first[0].connection_id);
    assert_eq!(held.generation, first[0].generation);
    assert_eq!(first[0].inbound_frames, 3);
    harness.hold_output(false).unwrap();
    let (next, _) = connect_retained_expected_with_runtime(
        &endpoint(),
        credentials(),
        call(),
        clock.now(),
        &ConnectionInterrupt::new(),
        Some(&expected()),
        harness.transport_runtime(),
    )
    .unwrap();
    drop(next);
    let second = harness.close_connections().unwrap();
    assert_eq!(second[0].generation, first[0].generation + 1);
    assert_eq!(second[0].inbound_frames, 2);
    harness.shutdown().unwrap();
}

#[test]
fn controlled_connector_rejects_other_clock_arcs_and_implicit_system_fallback() {
    let mut harness = harness();
    let clock = harness.clock().unwrap();
    let endpoint = endpoint();
    let identity = IdentityEndpoint {
        address: endpoint.address,
        server_name: "127.0.0.1".into(),
        session_id: endpoint.session_id,
        origin: endpoint.origin,
        leaf_sha256: endpoint.leaf_sha256,
    };
    assert!(
        harness
            .connector()
            .connect(
                &identity,
                ConnectionRole::Instruction,
                Duration::from_secs(1),
                clock.now() + Duration::from_secs(1)
            )
            .is_err()
    );
    assert!(
        harness
            .connector()
            .connect_with_time(
                &identity,
                ConnectionRole::Instruction,
                Duration::from_secs(1),
                clock.now() + Duration::from_secs(1),
                Arc::new(SystemTransportTime)
            )
            .is_err()
    );
    let pending = harness
        .connector()
        .connect_with_time(
            &identity,
            ConnectionRole::Instruction,
            Duration::from_secs(1),
            clock.now() + Duration::from_secs(1),
            clock,
        )
        .unwrap();
    assert!(
        pending
            .establish_with_time(
                Duration::from_secs(1),
                Instant::now() + Duration::from_secs(1),
                Arc::new(SystemTransportTime)
            )
            .is_err()
    );
    assert_eq!(harness.close_connections().unwrap()[0].inbound_frames, 0);
    harness.shutdown().unwrap();
}

#[test]
fn unread_hold_receipt_from_retired_owner_cannot_satisfy_next_activation() {
    let mut harness = harness();
    let clock = harness.clock().unwrap();
    let first_activation = harness.hold_output(true).unwrap();
    let connect = |runtime, clock: Arc<ControlledTime>, interrupt: ConnectionInterrupt| {
        thread::spawn(move || {
            connect_retained_expected_with_runtime(
                &endpoint(),
                credentials(),
                call(),
                clock.now(),
                &interrupt,
                Some(&expected()),
                runtime,
            )
        })
    };
    let first_stop = ConnectionInterrupt::new();
    let first = connect(
        harness.transport_runtime(),
        clock.clone(),
        first_stop.clone(),
    );
    // Observe queue occupancy without consuming the old receipt.
    let deadline = Instant::now() + JOIN_TIMEOUT;
    while harness.connector.output_gate.receipts.is_empty() {
        assert!(
            Instant::now() < deadline,
            "first held output was not observed"
        );
        thread::yield_now();
    }
    first_stop.cancel();
    assert!(first.join().unwrap().is_err());
    let retired = harness.close_connections().unwrap();
    assert_eq!(retired.len(), 1);
    assert!(!harness.connector.output_gate.receipts.is_empty());

    let second_activation = harness.hold_output(true).unwrap();
    assert!(second_activation > first_activation);
    assert!(harness.held_output_receipt(first_activation).is_err());
    let second_stop = ConnectionInterrupt::new();
    let second = connect(harness.transport_runtime(), clock, second_stop.clone());
    let held = harness.held_output_receipt(second_activation).unwrap();
    assert_eq!(held.activation, second_activation);
    assert_eq!(held.generation, retired[0].generation + 1);
    assert_ne!(held.connection_id, retired[0].connection_id);
    assert_eq!(held.role, ConnectionRole::Instruction);
    second_stop.cancel();
    assert!(second.join().unwrap().is_err());
    let next = harness.close_connections().unwrap();
    assert_eq!(next[0].connection_id, held.connection_id);
    assert_eq!(next[0].generation, held.generation);
    harness.shutdown().unwrap();
}

#[test]
fn repeated_settings_reads_do_not_require_diagnostic_receipt_consumption() {
    let mut harness = harness();
    let clock = harness.clock().unwrap();
    let (mut owner, _) = connect_retained_expected_with_runtime(
        &endpoint(),
        credentials(),
        call(),
        clock.now(),
        &ConnectionInterrupt::new(),
        Some(&expected()),
        harness.transport_runtime(),
    )
    .unwrap();
    // Three exchanges plus several I/O/deadline leases per read exceed the old
    // 128 cumulative diagnostic slots without accumulating live work.
    for timestamp in 10..42 {
        let result = owner.read_device_settings(timestamp, clock.now()).unwrap();
        assert_eq!(
            result.evidence().projection().unwrap().airassist_cut,
            lasercraft::accessory_settings::Observed::Value(4)
        );
    }
    assert!(clock.infrastructure_failures().is_empty());
    drop(owner);
    let receipts = harness.close_connections().unwrap();
    assert_eq!(receipts.len(), 1);
    assert_eq!(receipts[0].inbound_frames, 2 + 32 * 3);
    harness.advance(Duration::from_millis(1)).unwrap();
    assert_eq!(clock.active_timers(), 0);
    harness.shutdown().unwrap();
}
