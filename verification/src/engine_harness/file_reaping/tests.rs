use super::*;
use lasercraft::{
    identity::ExpectedIdentity,
    parity::Credentials,
    transport::{
        ConnectionInterrupt, QualificationEndpoint, RetainedInstructionSession, TwoStageCall,
        connect_retained_expected_with_connector,
    },
};
use sha2::{Digest, Sha256};
fn harness() -> Harness {
    let path = std::env::var_os("CARGO_TARGET_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/reliability")
        })
        .join("file-reaping")
        .join(format!("{:032x}", rand::random::<u128>()));
    eprintln!("File reaping evidence: {}", path.display());
    Harness::new(&path).unwrap()
}
fn endpoint() -> QualificationEndpoint {
    QualificationEndpoint {
        address: "127.0.0.1:28900".parse().unwrap(),
        session_id: "550e8400-e29b-41d4-a716-446655440000".into(),
        origin: "atomm://renderer".into(),
        leaf_sha256: Sha256::digest(include_bytes!(
            "../../../../simulator/certs/localhost-cert.der"
        ))
        .into(),
    }
}
fn admit(h: &Harness) -> RetainedInstructionSession {
    connect_retained_expected_with_connector(
        &endpoint(),
        Credentials {
            user_id: "mk-guest",
            user_key: "bWFrZWJsb2NrLXh0b29s",
            timezone: "UTC",
            token: "",
        },
        TwoStageCall {
            parity_timestamp_ms: 1,
            parity_transaction_id: 1,
            identity_timestamp_ms: 2,
            identity_transaction_id: 2,
            connect_timeout: Duration::from_secs(1),
            io_timeout: Duration::from_secs(1),
            overall_timeout: Duration::from_secs(3),
        },
        Instant::now(),
        &ConnectionInterrupt::new(),
        Some(&ExpectedIdentity {
            machine_type: "M1 Ultra".into(),
            laser_power: 20.,
            firmware: Some("m1-ultra-workflow-1".into()),
        }),
        h.connector(),
    )
    .unwrap()
    .0
}
fn raw_file(h: &Harness) -> Result<Box<dyn ByteStream>, TransportError> {
    let e = endpoint();
    h.connector()
        .connect(
            &IdentityEndpoint {
                address: e.address,
                server_name: "localhost".into(),
                session_id: e.session_id,
                origin: e.origin,
                leaf_sha256: e.leaf_sha256,
            },
            ConnectionRole::File,
            Duration::from_secs(1),
            Instant::now() + Duration::from_secs(3),
        )?
        .establish(
            Duration::from_secs(1),
            Instant::now() + Duration::from_secs(3),
        )
}
fn wait(mut f: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(5);
    while !f() {
        assert!(
            Instant::now() < end,
            "file reap test infrastructure watchdog"
        );
        thread::yield_now();
    }
}
fn reap_one(h: &Harness) -> PeerReceipt {
    let mut result = None;
    wait(|| {
        let r = h.reap_closed_file_connections().unwrap();
        if !r.receipts.is_empty() {
            assert_eq!(r.receipts.len(), 1);
            assert_eq!(r.remaining_file_workers, 0);
            result = Some(r.receipts[0].clone());
            true
        } else {
            false
        }
    });
    result.unwrap()
}
fn hook() -> (BarrierHook, Receiver<()>, Sender<()>) {
    let (tx, rx) = flume::bounded(1);
    let (release, released) = flume::bounded(1);
    ((tx, released), rx, release)
}
#[test]
fn finished_file_reaping_preserves_instruction_active_file_and_delayed_thread_tail() {
    let mut h = harness();
    let mut instruction = admit(&h);
    let (hook, entered, release) = hook();
    *h.connector.file_tail_hook.lock().unwrap() = Some(hook);
    let file = raw_file(&h).unwrap();
    let r = h.reap_closed_file_connections().unwrap();
    assert!(r.receipts.is_empty());
    assert_eq!(r.remaining_file_workers, 1);
    drop(file);
    entered.recv_timeout(Duration::from_secs(3)).unwrap();
    let r = h.reap_closed_file_connections().unwrap();
    assert!(r.receipts.is_empty());
    assert_eq!(r.remaining_file_workers, 1);
    {
        let workers = h.connector.workers.lock().unwrap();
        let f = workers
            .iter()
            .find(|w| w.role == ConnectionRole::File)
            .unwrap();
        assert!(f.task.as_ref().is_some_and(|t| !t.is_finished()));
    }
    assert_eq!(
        instruction.read_identity(3, Instant::now()).unwrap().code,
        0
    );
    release.send(()).unwrap();
    let receipt = reap_one(&h);
    assert_eq!(receipt.role, ConnectionRole::File);
    assert_eq!(h.connector.workers.lock().unwrap().len(), 1);
    assert!(
        h.reap_closed_file_connections()
            .unwrap()
            .receipts
            .is_empty()
    );
    assert_eq!(
        instruction.read_identity(4, Instant::now()).unwrap().code,
        0
    );
    drop(instruction);
    assert_eq!(h.close_connections().unwrap().len(), 1);
    h.shutdown().unwrap();
}
#[test]
fn canceled_notification_and_delayed_actor_keep_reservation_receipt_exactly_once() {
    let mut h = harness();
    let mut instruction = admit(&h);
    drop(raw_file(&h).unwrap());
    wait(|| {
        h.connector
            .workers
            .lock()
            .unwrap()
            .iter()
            .filter(|w| w.role == ConnectionRole::File)
            .all(|w| w.task.as_ref().is_some_and(|t| t.is_finished()))
    });
    let (hook, entered, release) = hook();
    *h.connector.reap_hook.lock().unwrap() = Some(hook);
    assert!(
        h.reap_files_with_timeout(Duration::from_millis(5))
            .unwrap_err()
            .contains("reservation retained")
    );
    entered.recv_timeout(Duration::from_secs(3)).unwrap();
    assert!(
        h.connector
            .mailbox
            .lock()
            .unwrap()
            .batch
            .as_ref()
            .unwrap()
            .result
            .is_none()
    );
    assert!(raw_file(&h).is_err());
    assert_eq!(
        instruction.read_identity(3, Instant::now()).unwrap().code,
        0
    );
    release.send(()).unwrap();
    wait(|| {
        h.connector
            .mailbox
            .lock()
            .unwrap()
            .batch
            .as_ref()
            .unwrap()
            .result
            .is_some()
    });
    let ready = h
        .connector
        .mailbox
        .lock()
        .unwrap()
        .batch
        .as_ref()
        .unwrap()
        .ready
        .clone();
    ready.recv_timeout(Duration::from_secs(3)).unwrap();
    drop(ready); // Lose the only unit notification; result still owned by mailbox.
    let r = h.reap_closed_file_connections().unwrap();
    assert_eq!(r.receipts.len(), 1);
    assert_eq!(r.remaining_file_workers, 0);
    assert!(
        h.reap_closed_file_connections()
            .unwrap()
            .receipts
            .is_empty()
    );
    drop(instruction);
    assert_eq!(h.close_connections().unwrap().len(), 1);
    h.shutdown().unwrap();
}
#[test]
fn teardown_consumes_unclaimed_mailbox_and_joins_remaining_instruction() {
    let h = harness();
    let instruction = admit(&h);
    drop(raw_file(&h).unwrap());
    wait(|| {
        h.connector
            .workers
            .lock()
            .unwrap()
            .iter()
            .filter(|w| w.role == ConnectionRole::File)
            .all(|w| w.task.as_ref().is_some_and(|t| t.is_finished()))
    });
    let (hook, entered, release) = hook();
    *h.connector.reap_hook.lock().unwrap() = Some(hook);
    assert!(h.reap_files_with_timeout(Duration::from_millis(5)).is_err());
    entered.recv_timeout(Duration::from_secs(3)).unwrap();
    let (started, start) = flume::bounded(1);
    let (done, result) = flume::bounded(1);
    let task = thread::spawn(move || {
        started.send(()).unwrap();
        let r = h.close_connections();
        done.send(()).unwrap();
        (h, r)
    });
    start.recv().unwrap();
    assert!(result.recv_timeout(Duration::from_millis(20)).is_err());
    release.send(()).unwrap();
    let (mut h, joined) = task.join().unwrap();
    let joined = joined.unwrap();
    assert_eq!(joined.len(), 2);
    assert_eq!(
        joined
            .iter()
            .filter(|r| r.role == ConnectionRole::File)
            .count(),
        1
    );
    assert!(h.connector.mailbox.lock().unwrap().batch.is_none());
    drop(instruction);
    h.shutdown().unwrap();
}
#[test]
fn same_instruction_accepts_100_file_lifetimes_with_bounded_receipts() {
    let mut h = harness();
    let mut instruction = admit(&h);
    let mut seen = std::collections::BTreeSet::new();
    for i in 0..100 {
        drop(raw_file(&h).unwrap());
        let r = reap_one(&h);
        assert!(seen.insert(r.connection_id));
        assert_eq!(r.generation, 1);
        assert_eq!(h.connector.workers.lock().unwrap().len(), 1);
        assert!(h.connector.mailbox.lock().unwrap().batch.is_none());
        assert_eq!(
            instruction
                .read_identity(3 + i, Instant::now())
                .unwrap()
                .code,
            0
        );
    }
    assert_eq!(seen.len(), 100);
    drop(instruction);
    let r = h.close_connections().unwrap();
    assert_eq!(r.len(), 1);
    assert_eq!(r[0].role, ConnectionRole::Instruction);
    h.shutdown().unwrap();
}

#[test]
fn exact_16_worker_boundary_is_explicit_and_reaping_restores_capacity() {
    let mut h = harness();
    let mut instruction = admit(&h);
    for expected in 1..=15 {
        drop(raw_file(&h).unwrap());
        wait(|| {
            h.connector
                .workers
                .lock()
                .unwrap()
                .iter()
                .filter(|w| {
                    w.role == ConnectionRole::File
                        && w.task.as_ref().is_some_and(|t| t.is_finished())
                })
                .count()
                == expected
        });
        // Keep all completed workers/receipts to exercise the exact cap, but
        // certify host slot retirement separately from OS thread completion.
        wait(|| counts(&h) == (1, expected));
    }
    assert_eq!(h.connector.workers.lock().unwrap().len(), 16);
    let error = raw_file(&h).err().unwrap();
    assert!(format!("{error:?}").contains("bridge worker limit"));
    let r = h.reap_closed_file_connections().unwrap();
    assert_eq!(r.receipts.len(), 15);
    assert_eq!(r.remaining_file_workers, 0);
    assert_eq!(
        instruction.read_identity(3, Instant::now()).unwrap().code,
        0
    );
    drop(raw_file(&h).unwrap());
    drop(instruction);
    assert_eq!(h.close_connections().unwrap().len(), 2);
    h.shutdown().unwrap();
}
#[test]
fn unexpected_worker_error_is_sticky_and_admission_fails_closed() {
    use std::io::Write;
    let mut h = harness();
    let instruction = admit(&h);
    let mut file = raw_file(&h).unwrap();
    file.write_all(b"not-an-http-request\r\n\r\n").unwrap();
    file.flush().unwrap();
    wait(|| {
        h.connector
            .workers
            .lock()
            .unwrap()
            .iter()
            .filter(|w| w.role == ConnectionRole::File)
            .all(|w| w.task.as_ref().is_some_and(|t| t.is_finished()))
    });
    let first = h.reap_closed_file_connections().unwrap_err();
    eprintln!("Expected sticky File error: {first}");
    assert_eq!(h.reap_closed_file_connections().unwrap_err(), first);
    assert!(raw_file(&h).is_err());
    assert_eq!(h.connector.workers.lock().unwrap().len(), 2);
    drop(file);
    drop(instruction);
    let error = h.close_connections().unwrap_err();
    assert!(error.contains(&first));
    assert!(h.shutdown().is_err());
}
fn counts(h: &Harness) -> (usize, usize) {
    let (reply, response) = flume::bounded(1);
    h.connector
        .commands
        .send(Command::OwnedCounts { reply })
        .unwrap();
    response.recv_timeout(Duration::from_secs(3)).unwrap()
}
#[test]
fn orphan_connect_responses_remain_accounted_and_bounded_until_teardown() {
    let mut h = harness();
    let instruction = admit(&h);
    for expected in 1..=15 {
        let (left, right) = byte_pipe::pair();
        let (reply, response) = flume::bounded(1);
        drop(response);
        h.connector
            .commands
            .send(Command::Connect {
                client: endpoint().session_id,
                role: ConnectionRole::File,
                closure: left.control.closure.clone(),
                server_wake: right.control.read_wake.clone(),
                output_gate: h.connector.output_gate.clone(),
                reply,
            })
            .unwrap();
        drop((left, right));
        wait(|| counts(&h).1 == expected);
    }
    assert_eq!(counts(&h), (1, 15));
    assert_eq!(h.connector.workers.lock().unwrap().len(), 1);
    let error = raw_file(&h).err().unwrap();
    assert!(format!("{error:?}").contains("actor peer/completion limit"));
    assert_eq!(counts(&h), (1, 15));
    drop(instruction);
    let receipts = h.close_connections().unwrap();
    assert_eq!(receipts.len(), 16);
    assert_eq!(
        receipts
            .iter()
            .filter(|r| r.role == ConnectionRole::File)
            .count(),
        15
    );
    assert_eq!(counts(&h), (0, 0));
    let mut next = admit(&h);
    assert_eq!(next.read_identity(3, Instant::now()).unwrap().code, 0);
    drop(next);
    assert_eq!(h.close_connections().unwrap().len(), 1);
    h.shutdown().unwrap();
}

#[test]
fn poisoned_mailbox_refuses_admission_without_mutable_state_recovery() {
    let mut h = harness();
    let instruction = admit(&h);
    let mailbox = h.connector.mailbox.clone();
    assert!(
        thread::spawn(move || {
            let _guard = mailbox.lock().unwrap();
            panic!("intentional mailbox poison");
        })
        .join()
        .is_err()
    );
    assert!(raw_file(&h).is_err());
    assert!(
        h.reap_closed_file_connections()
            .unwrap_err()
            .contains("poisoned")
    );
    drop(instruction);
    assert!(h.close_connections().unwrap_err().contains("poisoned"));
    assert!(h.shutdown().is_err());
}

#[test]
fn undelivered_reap_request_resolves_owned_mailbox_as_error() {
    let mut h = harness();
    let instruction = admit(&h);
    drop(raw_file(&h).unwrap());
    wait(|| {
        h.connector
            .workers
            .lock()
            .unwrap()
            .iter()
            .filter(|w| w.role == ConnectionRole::File)
            .all(|w| w.task.as_ref().is_some_and(|t| t.is_finished()))
    });
    h.stop.send(true).unwrap();
    h.runtime.take().unwrap().join().unwrap().unwrap();
    let error = h.reap_closed_file_connections().unwrap_err();
    assert!(error.contains("send file reap"));
    assert!(
        h.connector
            .mailbox
            .lock()
            .unwrap()
            .batch
            .as_ref()
            .unwrap()
            .result
            .as_ref()
            .is_some_and(|r| r.is_err())
    );
    drop(instruction);
    assert!(h.close_connections().is_err());
    assert!(h.shutdown().is_ok());
}

#[test]
fn all_finished_handles_are_joined_and_errors_cached_before_fail_closed() {
    use std::io::Write;
    let mut h = harness();
    let instruction = admit(&h);
    let mut first = raw_file(&h).unwrap();
    first.write_all(b"invalid-http\r\n\r\n").unwrap();
    first.flush().unwrap();
    wait(|| {
        h.connector
            .workers
            .lock()
            .unwrap()
            .iter()
            .filter(|w| w.role == ConnectionRole::File)
            .all(|w| w.task.as_ref().is_some_and(|t| t.is_finished()))
    });
    let (gate, entered, release) = hook();
    *h.connector.file_tail_hook.lock().unwrap() = Some(gate);
    drop(raw_file(&h).unwrap());
    entered.recv_timeout(Duration::from_secs(3)).unwrap();
    drop(release);
    wait(|| {
        h.connector
            .workers
            .lock()
            .unwrap()
            .iter()
            .filter(|w| w.role == ConnectionRole::File)
            .all(|w| w.task.as_ref().is_some_and(|t| t.is_finished()))
    });
    assert!(h.reap_closed_file_connections().is_err());
    {
        let workers = h.connector.workers.lock().unwrap();
        let files = workers
            .iter()
            .filter(|w| w.role == ConnectionRole::File)
            .collect::<Vec<_>>();
        assert_eq!(files.len(), 2);
        assert!(files.iter().all(|w| w.task.is_none()));
        assert!(
            files.iter().all(|w| w.joined.is_some()),
            "every taken finished handle must have its joined result cached"
        );
        assert!(files.iter().any(|w| {
            w.joined
                .as_ref()
                .unwrap()
                .as_ref()
                .unwrap_err()
                .contains("httparse")
        }));
        assert!(files.iter().any(|w| {
            w.joined
                .as_ref()
                .unwrap()
                .as_ref()
                .unwrap_err()
                .contains("panicked")
        }));
    }
    drop(first);
    drop(instruction);
    let error = h.close_connections().unwrap_err();
    assert!(error.contains("httparse") && error.contains("panicked"));
    assert!(h.shutdown().is_err());
}

#[test]
fn os_worker_exit_does_not_certify_host_file_slot_retirement() {
    let mut h = harness();
    let mut instruction = admit(&h);
    let (gate, entered, release) = hook();
    h.connector.mailbox.lock().unwrap().cleanup_hook = Some(gate);
    drop(raw_file(&h).unwrap());
    entered.recv_timeout(Duration::from_secs(3)).unwrap();
    wait(|| {
        h.connector
            .workers
            .lock()
            .unwrap()
            .iter()
            .filter(|worker| worker.role == ConnectionRole::File)
            .all(|worker| worker.task.as_ref().is_some_and(|task| task.is_finished()))
    });
    assert_eq!(
        counts(&h),
        (2, 0),
        "host File bridge still owns its unretired peer"
    );
    let refused = raw_file(&h).err().unwrap();
    assert!(format!("{refused:?}").contains("role order or ownership"));
    release.send(()).unwrap();
    wait(|| counts(&h) == (1, 1));
    drop(raw_file(&h).unwrap());
    wait(|| counts(&h) == (1, 2));
    assert_eq!(
        instruction.read_identity(3, Instant::now()).unwrap().code,
        0
    );
    drop(instruction);
    let receipts = h.close_connections().unwrap();
    assert_eq!(receipts.len(), 3);
    assert_eq!(
        receipts
            .iter()
            .filter(|r| r.role == ConnectionRole::File)
            .count(),
        2
    );
    h.shutdown().unwrap();
}
