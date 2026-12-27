use super::*;
use crate::session::SHUTDOWN_LIMIT;
use std::sync::mpsc;

fn profile() -> PrivateIdentityProfile {
    PrivateIdentityProfile {
        ip: "127.0.0.1".parse().unwrap(),
        port: 28900,
        leaf_sha256: "ab".repeat(32),
        origin: "atomm://renderer".into(),
        user_id: "synthetic-user-canary".into(),
        user_key: "synthetic-key-canary".into(),
        timezone: "UTC".into(),
        token: String::new(),
        expected_identity: None,
        mode: ProfileMode::Private,
        detect_module: false,
    }
}

#[test]
fn controlled_connection_uses_clock_admission_and_refuses_unconverted_reads() {
    struct FixedClock(Instant);
    impl crate::transport::time::TransportTime for FixedClock {
        fn now(&self) -> Instant {
            self.0
        }
        fn is_system(&self) -> bool {
            false
        }
        fn arm_interrupt(
            &self,
            _: Instant,
            _: crate::transport::IoControlHandle,
        ) -> Result<crate::transport::time::DeadlineLease, crate::transport::TransportError>
        {
            panic!("refused connect must not arm timer")
        }
    }
    struct CheckDeadline {
        now: Instant,
        calls: std::sync::atomic::AtomicUsize,
    }
    impl ByteStreamConnector for CheckDeadline {
        fn connect(
            &self,
            _: &crate::transport::IdentityEndpoint,
            _: crate::transport::ConnectionRole,
            _: Duration,
            _: Instant,
        ) -> Result<
            Box<dyn crate::transport::connector::PendingByteStream>,
            crate::transport::TransportError,
        > {
            panic!("must use explicit clock")
        }
        fn connect_with_time(
            &self,
            _: &crate::transport::IdentityEndpoint,
            _: crate::transport::ConnectionRole,
            _: Duration,
            deadline: Instant,
            time: Arc<dyn crate::transport::time::TransportTime>,
        ) -> Result<
            Box<dyn crate::transport::connector::PendingByteStream>,
            crate::transport::TransportError,
        > {
            assert_eq!(time.now(), self.now);
            assert_eq!(deadline, self.now + Duration::from_secs(8));
            self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Err(crate::transport::TransportError::Cancelled)
        }
    }
    let now = Instant::now() + Duration::from_secs(86400);
    let connector = Arc::new(CheckDeadline {
        now,
        calls: std::sync::atomic::AtomicUsize::new(0),
    });
    let controller_owner = crate::device::DeviceOwner::new_with_runtime(
        Some(profile()),
        crate::transport::TransportRuntime {
            connector: connector.clone(),
            time: Arc::new(FixedClock(now)),
        },
    );
    let controller = controller_owner.client();
    assert_eq!(
        controller.refresh().unwrap_err(),
        Refused("controlled_time_operation_unsupported")
    );
    assert_eq!(
        controller.refresh_runtime().unwrap_err(),
        Refused("controlled_time_operation_unsupported")
    );
    assert_eq!(
        controller.refresh_settings_connected(0).unwrap_err(),
        Refused("connection_changed")
    );
    assert_eq!(
        controller.refresh_hardware_position(0).unwrap_err(),
        Refused("connection_changed")
    );
    assert_eq!(connector.calls.load(std::sync::atomic::Ordering::SeqCst), 0);
    controller.connect().unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    while controller.connection_snapshot().state != ConnectionState::Failed {
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
    controller_owner.shutdown(SHUTDOWN_LIMIT).unwrap();
    assert_eq!(connector.calls.load(std::sync::atomic::Ordering::SeqCst), 1);
}

struct RefusingConnector {
    calls: Mutex<Vec<(SocketAddr, String)>>,
}

impl ByteStreamConnector for RefusingConnector {
    fn connect(
        &self,
        endpoint: &crate::transport::IdentityEndpoint,
        role: crate::transport::ConnectionRole,
        _connect_timeout: Duration,
        _deadline: Instant,
    ) -> Result<
        Box<dyn crate::transport::connector::PendingByteStream>,
        crate::transport::TransportError,
    > {
        assert_eq!(role, crate::transport::ConnectionRole::Instruction);
        self.calls
            .lock()
            .push((endpoint.address, endpoint.session_id.clone()));
        Err(crate::transport::TransportError::Cancelled)
    }
}

#[test]
fn failed_retained_owner_projects_disconnecting_before_owner_stopped_and_recovers() {
    let connector = Arc::new(RefusingConnector {
        calls: Mutex::new(Vec::new()),
    });
    let owner = crate::device::DeviceOwner::new_with_connector(Some(profile()), connector.clone());
    let controller = owner.client();
    let _receiver = seed_connected(&controller);
    let work = controller.retained_work().unwrap();
    let interrupt = controller
        .state
        .lock()
        .owner
        .as_ref()
        .unwrap()
        .interrupt
        .clone();
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let retiring = controller.clone();
    work.reserve(owner_work::WorkerKind::Connection, interrupt)
        .unwrap()
        .spawn(move || {
            retiring.connection_lost(1, PublicFailure::internal("retirement_projection_test"));
            entered_tx.send(()).unwrap();
            // Gate the actual owned worker after failure publication, before
            // owner_stopped. No blocking or reentrant IoControl callback.
            let released = release_rx.recv_timeout(Duration::from_secs(5));
            retiring.owner_stopped(1);
            released.map_err(|_| Refused("test_gate_timeout"))
        })
        .unwrap();
    let entered = entered_rx.recv_timeout(Duration::from_secs(2));
    let held = controller.connection_snapshot();
    let raw_owner_retained = controller.state.lock().owner.is_some();
    let blocked = controller.connect();
    // Cleanup and real next public admission precede every assertion.
    let released = release_tx.send(());
    let joined = work.wait_until(Instant::now() + Duration::from_secs(2));
    let terminal = controller.connection_snapshot();
    let next = controller.connect();
    let next_joined = work.wait_until(Instant::now() + Duration::from_secs(2));
    let next_terminal = controller.connection_snapshot();
    eprintln!(
        "retirement_projection: held={held:?}, raw_owner={raw_owner_retained}, blocked={blocked:?}, joined={joined:?}, terminal={terminal:?}, next={next:?}, next_joined={next_joined:?}"
    );
    assert!(entered.is_ok() && released.is_ok());
    assert_eq!(joined, Ok(()));
    assert!(raw_owner_retained);
    assert_eq!(held.state, ConnectionState::Disconnecting);
    assert_eq!(held.pending_operation, Some(PendingOperation::Disconnect));
    assert_eq!(
        held.last_error.as_ref().unwrap().kind,
        "retirement_projection_test"
    );
    assert_eq!(blocked.unwrap_err(), crate::device_error::DeviceError::Busy);
    assert_eq!(terminal.state, ConnectionState::Failed);
    assert_eq!(terminal.pending_operation, None);
    assert_eq!(next.unwrap().state, ConnectionState::Connecting);
    assert_eq!(next_joined, Ok(()));
    assert_eq!(next_terminal.epoch, 2);
    assert_eq!(connector.calls.lock().len(), 1);
    owner.shutdown(SHUTDOWN_LIMIT).unwrap();
}

#[test]
fn shutdown_waits_for_actual_retained_worker_tail() {
    let connector = Arc::new(RefusingConnector {
        calls: Mutex::new(Vec::new()),
    });
    let controller_owner =
        crate::device::DeviceOwner::new_with_connector(Some(profile()), connector);
    let mut controller = controller_owner.client();
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let release_rx = Mutex::new(release_rx);
    controller.set_retirement_hook(Arc::new(move || {
        entered_tx.send(()).unwrap();
        release_rx
            .lock()
            .recv_timeout(Duration::from_secs(5))
            .unwrap();
    }));
    controller.connect().unwrap();
    entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(controller.state.lock().owner.is_none());
    let released = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let releaser = {
        let released = released.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            released.store(true, std::sync::atomic::Ordering::SeqCst);
            release_tx.send(()).unwrap();
        })
    };
    assert!(controller_owner.shutdown(SHUTDOWN_LIMIT).is_ok());
    assert!(
        released.load(std::sync::atomic::Ordering::SeqCst),
        "shutdown reported success before retained worker tail finished"
    );
    releaser.join().unwrap();
}

fn blocked_retained_tail() -> (
    DeviceOwner,
    DeviceService,
    mpsc::Sender<()>,
    Arc<RefusingConnector>,
) {
    let connector = Arc::new(RefusingConnector {
        calls: Mutex::new(Vec::new()),
    });
    let controller_owner =
        crate::device::DeviceOwner::new_with_connector(Some(profile()), connector.clone());
    let mut controller = controller_owner.client();
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let release_rx = Mutex::new(release_rx);
    controller.set_retirement_hook(Arc::new(move || {
        entered_tx.send(()).unwrap();
        release_rx
            .lock()
            .recv_timeout(Duration::from_secs(5))
            .unwrap();
    }));
    controller.connect().unwrap();
    entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    (controller_owner, controller, release_tx, connector)
}

#[test]
fn retained_worker_public_terminal_state_allows_next_connect_without_retry() {
    let (controller_owner, mut controller, release, connector) = blocked_retained_tail();
    let retiring = controller.connection_snapshot();
    assert_eq!(retiring.state, ConnectionState::Disconnecting);
    assert_eq!(
        retiring.pending_operation,
        Some(PendingOperation::Disconnect)
    );
    assert_eq!(controller.connect(), Err(DeviceError::Busy));
    assert_eq!(
        controller.configure_guest(guest_setup(), retiring.epoch),
        Err(DeviceError::Busy)
    );
    assert_eq!(
        controller
            .connect_discovered_configured("127.0.0.1:28900".parse().unwrap(), retiring.epoch),
        Err(DeviceError::Busy)
    );
    assert_eq!(controller.refresh(), Err(DeviceError::Busy));
    assert_eq!(controller.refresh_runtime(), Err(DeviceError::Busy));
    assert_eq!(
        controller.probe_firmware(crate::firmware_update::Binding {
            attempt_id: 1,
            profile_generation: 1,
            owner_token: 1,
            connection_epoch: retiring.epoch,
        }),
        Err(DeviceError::Busy)
    );
    assert_eq!(
        connector.calls.lock().len(),
        1,
        "retirement admitted new network work"
    );
    assert_eq!(
        controller.disconnect().unwrap().state,
        ConnectionState::Disconnecting
    );
    release.send(()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    while controller.connection_snapshot().state == ConnectionState::Disconnecting {
        assert!(
            Instant::now() < deadline,
            "worker did not publish terminal state"
        );
        std::thread::yield_now();
    }
    controller.set_retirement_hook(Arc::new(|| {}));
    assert_eq!(
        controller.connect().unwrap().state,
        ConnectionState::Connecting
    );
    assert!(controller_owner.shutdown(SHUTDOWN_LIMIT).is_ok());
    assert_eq!(controller.retained_work().unwrap().worker_count(), 0);
}

#[test]
fn retained_worker_timeout_keeps_handle_and_shutdown_retry_joins() {
    let (controller_owner, controller, release, _) = blocked_retained_tail();
    assert_eq!(
        controller_owner.shutdown_until(Instant::now() + Duration::from_millis(30)),
        Err(Refused("shutdown_timeout"))
    );
    assert_eq!(controller.retained_work().unwrap().worker_count(), 1);
    assert_eq!(controller.connect(), Err(Refused("device_shutting_down")));
    release.send(()).unwrap();
    assert!(controller_owner.shutdown(SHUTDOWN_LIMIT).is_ok());
    assert_eq!(controller.retained_work().unwrap().worker_count(), 0);
    assert!(controller_owner.shutdown(SHUTDOWN_LIMIT).is_ok());
}

#[test]
fn retained_worker_final_external_drop_drains_without_owner_cycle() {
    let (controller_owner, controller, release, _) = blocked_retained_tail();
    let RetainedRuntime::External(weak) = &controller.retained_runtime else {
        unreachable!()
    };
    let weak = weak.clone();
    assert_eq!(weak.strong_count(), 1, "clients cannot own custody");
    let watched = weak.clone();
    let observer = std::thread::spawn(move || {
        let end = Instant::now() + Duration::from_secs(2);
        loop {
            if watched.upgrade().is_some_and(|work| work.is_closed()) {
                break;
            }
            assert!(Instant::now() < end);
            std::thread::yield_now();
        }
        assert!(
            watched.strong_count() > 0,
            "external owner must retain custody while draining"
        );
        release.send(()).unwrap();
    });
    drop(controller_owner);
    observer.join().unwrap();
    assert!(weak.upgrade().is_none());
    assert_eq!(controller.connect(), Err(Refused("device_owner_closed")));
}

#[test]
fn retained_worker_spawn_failure_releases_registration_for_next_attempt() {
    let connector = Arc::new(RefusingConnector {
        calls: Mutex::new(Vec::new()),
    });
    let controller_owner =
        crate::device::DeviceOwner::new_with_connector(Some(profile()), connector.clone());
    let controller = controller_owner.client();
    controller.retained_work().unwrap().fail_next_spawn();
    assert_eq!(controller.connect(), Err(Refused("worker_unavailable")));
    assert!(controller.state.lock().owner.is_none());
    assert_eq!(controller.retained_work().unwrap().worker_count(), 0);
    assert!(connector.calls.lock().is_empty());
    controller.connect().unwrap();
    controller
        .retained_work()
        .unwrap()
        .wait_until(Instant::now() + Duration::from_secs(2))
        .unwrap();
    assert_eq!(connector.calls.lock().len(), 1);
    controller.connect().unwrap();
    controller
        .retained_work()
        .unwrap()
        .wait_until(Instant::now() + Duration::from_secs(2))
        .unwrap();
    assert_eq!(connector.calls.lock().len(), 2);
    assert!(controller_owner.shutdown(SHUTDOWN_LIMIT).is_ok());
}

#[test]
fn retained_worker_panic_fail_stops_and_is_reported_after_join() {
    struct PanicConnector;
    impl ByteStreamConnector for PanicConnector {
        fn connect(
            &self,
            _: &crate::transport::IdentityEndpoint,
            _: crate::transport::ConnectionRole,
            _: Duration,
            _: Instant,
        ) -> Result<
            Box<dyn crate::transport::connector::PendingByteStream>,
            crate::transport::TransportError,
        > {
            panic!("injected retained connector panic")
        }
    }
    let controller_owner =
        crate::device::DeviceOwner::new_with_connector(Some(profile()), Arc::new(PanicConnector));
    let controller = controller_owner.client();
    controller.connect().unwrap();
    assert_eq!(
        controller
            .retained_work()
            .unwrap()
            .wait_until(Instant::now() + Duration::from_secs(2)),
        Err(Refused("worker_panicked"))
    );
    assert!(controller.state.lock().closing);
    assert!(controller.state.lock().owner.is_none());
    let failed = controller.connection_snapshot();
    assert_eq!(failed.state, ConnectionState::Failed);
    assert_eq!(failed.last_error.unwrap().kind, "worker_panicked");
    assert_eq!(
        controller_owner.shutdown(SHUTDOWN_LIMIT),
        Err(Refused("worker_panicked"))
    );
    assert_eq!(controller.retained_work().unwrap().worker_count(), 0);
    assert!(controller.connect().is_err());
}

#[test]
fn retained_worker_failed_spawn_cleanup_remains_owned_until_hook_returns() {
    let controller_owner = crate::device::DeviceOwner::new_with_connector(
        Some(profile()),
        Arc::new(RefusingConnector {
            calls: Mutex::new(Vec::new()),
        }),
    );
    let mut controller = controller_owner.client();
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let release_rx = Mutex::new(release_rx);
    controller.set_retirement_hook(Arc::new(move || {
        entered_tx.send(()).unwrap();
        release_rx
            .lock()
            .recv_timeout(Duration::from_secs(5))
            .unwrap();
    }));
    controller.retained_work().unwrap().fail_next_spawn();
    let starting = controller.clone();
    let thread = std::thread::spawn(move || starting.connect());
    entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(controller.state.lock().owner.is_none());
    let result = controller_owner.shutdown_until(Instant::now() + Duration::from_millis(30));
    release_tx.send(()).unwrap();
    assert_eq!(result, Err(Refused("shutdown_timeout")));
    assert_eq!(thread.join().unwrap(), Err(Refused("worker_unavailable")));
    assert!(controller_owner.shutdown(SHUTDOWN_LIMIT).is_ok());
}

#[test]
fn shutdown_completes_after_a_panic_under_device_state() {
    let controller_owner = crate::device::DeviceOwner::new(None);
    let controller = controller_owner.client();
    let state = controller.state.clone();
    assert!(
        std::thread::spawn(move || {
            let _guard = state.lock();
            panic!("injected panic under device state");
        })
        .join()
        .is_err()
    );
    assert!(controller_owner.shutdown(SHUTDOWN_LIMIT).is_ok());
    assert_eq!(controller.retained_work().unwrap().worker_count(), 0);
    assert!(controller.retained_work().unwrap().is_closed());
}

#[test]
fn retained_worker_post_retirement_hook_panic_is_joined_and_fail_stops_once() {
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let observed = calls.clone();
    let controller_owner = crate::device::DeviceOwner::new_with_connector(
        Some(profile()),
        Arc::new(RefusingConnector {
            calls: Mutex::new(Vec::new()),
        }),
    );
    let mut controller = controller_owner.client();
    controller.set_retirement_hook(Arc::new(move || {
        observed.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        panic!("injected post-owner-stopped retirement hook panic");
    }));
    controller.connect().unwrap();
    assert_eq!(
        controller
            .retained_work()
            .unwrap()
            .wait_until(Instant::now() + Duration::from_secs(2)),
        Err(Refused("worker_panicked"))
    );
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(controller.retained_work().unwrap().worker_count(), 0);
    let failed = controller.connection_snapshot();
    assert_eq!(failed.state, ConnectionState::Failed);
    assert_eq!(failed.last_error.unwrap().kind, "worker_panicked");
    assert!(controller.state.lock().owner.is_none());
    assert!(controller.retained_work_closed());
    assert_eq!(
        controller_owner.shutdown(SHUTDOWN_LIMIT),
        Err(Refused("worker_panicked"))
    );
    assert_eq!(
        controller_owner.shutdown(SHUTDOWN_LIMIT),
        Err(Refused("worker_panicked"))
    );
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
}

#[test]
fn retained_worker_shutdown_state_contention_respects_deadline() {
    let connector = Arc::new(RefusingConnector {
        calls: Mutex::new(Vec::new()),
    });
    let controller_owner = crate::device::DeviceOwner::new_with_connector(None, connector.clone());
    let controller = controller_owner.client();
    let state = controller.state.lock();
    let began = Instant::now();
    assert_eq!(
        controller_owner.shutdown_until(began + Duration::from_millis(30)),
        Err(Refused("shutdown_timeout"))
    );
    assert!(began.elapsed() < Duration::from_secs(1));
    drop(state);
    assert_eq!(controller.refresh(), Err(Refused("device_shutting_down")));
    assert_eq!(
        controller.refresh_runtime(),
        Err(Refused("device_shutting_down"))
    );
    assert_eq!(
        controller.probe_firmware(crate::firmware_update::Binding {
            attempt_id: 1,
            profile_generation: 1,
            owner_token: 1,
            connection_epoch: 0,
        }),
        Err(Refused("device_shutting_down"))
    );
    assert_eq!(
        controller.connect_discovered_configured("127.0.0.1:28900".parse().unwrap(), 0),
        Err(Refused("device_shutting_down"))
    );
    assert!(connector.calls.lock().is_empty());
    assert_eq!(
        controller.configure_guest(guest_setup(), 0),
        Err(Refused("device_shutting_down"))
    );
    assert!(controller_owner.shutdown(SHUTDOWN_LIMIT).is_ok());
}

#[test]
fn injected_connector_handles_disconnected_reads_without_fallback_or_authority() {
    let connector = Arc::new(RefusingConnector {
        calls: Mutex::new(Vec::new()),
    });
    let controller_owner =
        crate::device::DeviceOwner::new_with_connector(Some(profile()), connector.clone());
    let controller = controller_owner.client();
    assert!(controller.synthetic_loopback.is_none());
    assert!(
        controller
            .state
            .lock()
            .network_simulator_authority
            .is_none()
    );
    controller.refresh().unwrap();
    let identity = wait_terminal(&controller);
    assert_eq!(identity.state, IdentityState::Failed);
    assert_eq!(identity.last_error.unwrap().kind, "cancelled");
    controller.refresh_runtime().unwrap();
    let runtime = wait_runtime_terminal(&controller);
    assert_eq!(runtime.state, IdentityState::Failed);
    assert_eq!(runtime.last_error.unwrap().kind, "cancelled");
    let calls = connector.calls.lock();
    assert_eq!(calls.len(), 2);
    assert!(
        calls
            .iter()
            .all(|(address, _)| *address == SocketAddr::new(profile().ip, profile().port))
    );
    assert_ne!(calls[0].1, calls[1].1);
    controller_owner.shutdown(SHUTDOWN_LIMIT).unwrap();
}

#[test]
fn injected_connector_is_reused_by_retained_connection_retries_and_clones() {
    let connector = Arc::new(RefusingConnector {
        calls: Mutex::new(Vec::new()),
    });
    let controller_owner =
        crate::device::DeviceOwner::new_with_connector(Some(profile()), connector.clone());
    let mut controller = controller_owner.client();
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let release_rx = Mutex::new(release_rx);
    controller.set_retirement_hook(Arc::new(move || {
        entered_tx.send(()).unwrap();
        release_rx
            .lock()
            .recv_timeout(Duration::from_secs(5))
            .unwrap();
    }));
    for attempt in [controller.clone(), controller.clone()] {
        attempt.connect().unwrap();
        entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(
            attempt.connection_snapshot().state,
            ConnectionState::Disconnecting
        );
        assert_eq!(attempt.connect(), Err(DeviceError::Busy));
        release_tx.send(()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let snapshot = attempt.connection_snapshot();
            if snapshot.state == ConnectionState::Failed {
                assert_eq!(snapshot.last_error.as_ref().unwrap().kind, "cancelled");
                break;
            }
            assert!(
                Instant::now() < deadline,
                "connection worker did not retire"
            );
            std::thread::yield_now();
        }
    }
    let calls = connector.calls.lock();
    assert_eq!(calls.len(), 2);
    assert_ne!(calls[0].1, calls[1].1);
    assert_eq!(controller.connection_snapshot().epoch, 2);
    controller_owner.shutdown(SHUTDOWN_LIMIT).unwrap();
}

#[test]
fn firmware_install_capability_matches_backend_scope_and_connection() {
    let mut guest = profile();
    guest.mode = ProfileMode::Guest;
    guest.leaf_sha256 = crate::identity::simulator_leaf_pin()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    guest.expected_identity = Some(ExpectedIdentity {
        machine_type: "M1 Ultra".into(),
        laser_power: 20.0,
        firmware: Some(crate::identity::SIMULATOR_FIRMWARE.into()),
    });
    let cap = SyntheticLoopbackCapability {
        address: SocketAddr::new(guest.ip, guest.port),
        leaf_sha256: guest.pin().unwrap(),
    };
    let controller_owner =
        crate::device::DeviceOwner::new_with_synthetic_loopback(Some(guest), cap);
    let mut controller = controller_owner.client();
    let _receiver = seed_connected(&controller);
    let epoch = controller.connection_snapshot().epoch;
    assert!(controller.firmware_install_supported(epoch));
    assert!(!controller.firmware_install_supported(epoch + 1));
    controller.synthetic_loopback = None;
    assert!(!controller.firmware_install_supported(epoch));
    controller.synthetic_loopback = Some(cap);
    controller.state.lock().connection.state = ConnectionState::Disconnected;
    assert!(!controller.firmware_install_supported(epoch));
}

fn wait_terminal(controller: &DeviceService) -> IdentitySnapshot {
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    loop {
        let snapshot = controller.snapshot();
        if snapshot.state != IdentityState::Pending {
            return snapshot;
        }
        assert!(std::time::Instant::now() < deadline);
        std::thread::yield_now();
    }
}

fn wait_runtime_terminal(controller: &DeviceService) -> RuntimeSnapshot {
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    loop {
        let snapshot = controller.runtime_snapshot();
        if snapshot.state != IdentityState::Pending {
            return snapshot;
        }
        assert!(std::time::Instant::now() < deadline);
        std::thread::yield_now();
    }
}

fn public_identity() -> PublicIdentity {
    PublicIdentity {
        machine_type: Some("synthetic model".into()),
        firmware: Some("v1".into()),
        laser_power: Some(20.0),
    }
}

fn public_runtime() -> PublicRuntime {
    PublicRuntime {
        mode: Some("P_IDLE".into()),
        sub_mode: Some(String::new()),
        cpu_temperature_raw: Some(36.0),
    }
}

fn seed_connected(controller: &DeviceService) -> mpsc::Receiver<OwnerCommand> {
    let (sender, receiver) = mpsc::sync_channel(1);
    let mut state = controller.state.lock();
    state.connection.state = ConnectionState::Connected;
    state.connection.epoch = 1;
    state.connection.attempt_id = Some(1);
    state.connection.connected_at_ms = Some(123);
    state.next_attempt = 1;
    state.next_owner_token = 1;
    state.plant_owner(1, sender);
    receiver
}

fn network_simulator_identity() -> PublicIdentity {
    PublicIdentity {
        machine_type: Some("M1 Ultra".into()),
        firmware: Some(crate::identity::SIMULATOR_FIRMWARE.into()),
        laser_power: Some(20.0),
    }
}

#[test]
fn trusted_device_saves_only_admitted_guest_and_retains_pin_after_failure() {
    let directory = std::path::PathBuf::from("target")
        .join(format!("trusted-admission-{}", rand::random::<u64>()));
    let database = directory.join("library.sqlite3");
    let controller_owner = crate::device::DeviceOwner::new(None);
    let controller = controller_owner.client();
    controller
        .restore_remembered_device(database.clone())
        .unwrap();
    controller.configure_guest(guest_setup(), 0).unwrap();
    assert!(
        crate::application_storage::trusted_devices(&database)
            .unwrap()
            .profiles
            .is_empty()
    );
    let _receiver = admit_network_simulator_for_test(&controller, network_simulator_identity());
    let saved = crate::application_storage::trusted_devices(&database).unwrap();
    assert_eq!(saved.profiles.len(), 1);
    assert_eq!(saved.profiles[0].leaf_sha256, guest_setup().leaf_sha256);
    assert!(!controller.simulator_authorized());
    controller.owner_stopped(37);
    assert_eq!(
        controller
            .state
            .lock()
            .profile
            .as_ref()
            .unwrap()
            .leaf_sha256,
        guest_setup().leaf_sha256
    );
    assert_eq!(
        crate::application_storage::trusted_devices(&database)
            .unwrap()
            .profiles
            .len(),
        1
    );
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn remembered_simulator_saves_only_after_verified_admission() {
    let directory = std::path::PathBuf::from("target")
        .join(format!("remembered-test-{}", rand::random::<u64>()));
    std::fs::create_dir_all(&directory).unwrap();
    let database = directory.join("library.sqlite3");
    let controller_owner = crate::device::DeviceOwner::new(None);
    let controller = controller_owner.client();
    controller
        .restore_remembered_simulator(database.clone())
        .unwrap();
    let address = "127.0.0.1:28900".parse().unwrap();
    controller
        .configure_discovered_simulator(address, 0)
        .unwrap();
    assert_eq!(
        crate::application_storage::remembered_simulator(&database).unwrap(),
        None
    );
    let _receiver = admit_network_simulator_for_test(&controller, network_simulator_identity());
    assert_eq!(
        crate::application_storage::remembered_simulator(&database).unwrap(),
        Some(address)
    );
    controller.owner_stopped(37);
    // A rejected identity must not replace the last verified endpoint.
    controller
        .configure_discovered_simulator(
            "127.0.0.2:28900".parse().unwrap(),
            controller.connection_snapshot().epoch,
        )
        .unwrap();
    let mut wrong = network_simulator_identity();
    wrong.firmware = Some("wrong".into());
    let _receiver = admit_network_simulator_for_test(&controller, wrong);
    assert_eq!(
        crate::application_storage::remembered_simulator(&database).unwrap(),
        Some(address)
    );
    controller.owner_stopped(37);
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn remembered_simulator_rejects_invalid_endpoint_without_connecting() {
    let directory = std::path::PathBuf::from("target")
        .join(format!("remembered-test-{}", rand::random::<u64>()));
    std::fs::create_dir_all(&directory).unwrap();
    let database = directory.join("library.sqlite3");
    crate::application_storage::save_remembered_simulator(
        &database,
        "127.0.0.1:1234".parse().unwrap(),
    )
    .unwrap();
    let controller_owner = crate::device::DeviceOwner::new(None);
    let controller = controller_owner.client();
    assert!(controller.restore_remembered_simulator(database).is_err());
    assert!(!controller.connection_snapshot().configured);
    assert!(!controller.simulator_authorized());
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn remembered_simulator_recovers_from_malformed_saved_endpoint() {
    let directory = std::path::PathBuf::from("target")
        .join(format!("remembered-test-{}", rand::random::<u64>()));
    std::fs::create_dir_all(&directory).unwrap();
    let database = directory.join("library.sqlite3");
    let address = "127.0.0.1:28900".parse().unwrap();
    crate::application_storage::save_remembered_simulator(&database, address).unwrap();
    rusqlite::Connection::open(&database)
        .unwrap()
        .execute(
            "UPDATE settings SET value='invalid' WHERE key='remembered_simulator'",
            [],
        )
        .unwrap();
    let controller_owner = crate::device::DeviceOwner::new(None);
    let controller = controller_owner.client();
    assert!(
        controller
            .restore_remembered_simulator(database.clone())
            .is_err()
    );
    controller
        .configure_discovered_simulator(address, 0)
        .unwrap();
    let _receiver = admit_network_simulator_for_test(&controller, network_simulator_identity());
    assert_eq!(
        crate::application_storage::remembered_simulator(&database).unwrap(),
        Some(address)
    );
    controller.owner_stopped(37);
    std::fs::remove_dir_all(directory).unwrap();
}

// Drive only the post-TLS admission boundary; no test connects to this LAN IP.
fn admit_network_simulator_for_test(
    controller: &DeviceService,
    identity: PublicIdentity,
) -> mpsc::Receiver<OwnerCommand> {
    let (sender, receiver) = mpsc::sync_channel(1);
    let flight = {
        let mut state = controller.state.lock();
        state.connection.epoch += 1;
        state.connection.state = ConnectionState::Connecting;
        state.plant_owner(37, sender);
        let flight = InFlight {
            kind: PendingOperation::Connect,
            generation: state.generation,
            attempt_id: 1,
            owner_token: Some(37),
            epoch: state.connection.epoch,
        };
        state.in_flight = Some(flight);
        flight
    };
    assert!(controller.connected_admitted(flight, identity, 123));
    receiver
}

#[test]
fn vendor_marking_accepts_pinned_real_guest_and_rejects_stale_or_wrong_identity() {
    let controller_owner = crate::device::DeviceOwner::new(None);
    let controller = controller_owner.client();
    controller.configure_guest(guest_setup(), 0).unwrap();
    let endpoint = {
        let state = controller.state.lock();
        prepare_read(state.profile.as_ref().unwrap()).unwrap().0
    };
    assert!(!controller.current_vendor_marking_endpoint_authorized(&endpoint));
    let _receiver = admit_network_simulator_for_test(&controller, network_simulator_identity());
    assert!(!controller.simulator_authorized());
    assert!(controller.current_vendor_marking_endpoint_authorized(&endpoint));
    let mut wrong = endpoint.clone();
    wrong.leaf_sha256 = [0; 32];
    assert!(!controller.current_vendor_marking_endpoint_authorized(&wrong));
    wrong = endpoint.clone();
    wrong.address.set_port(1234);
    assert!(!controller.current_vendor_marking_endpoint_authorized(&wrong));
    {
        let mut state = controller.state.lock();
        state
            .identity
            .last_success
            .as_mut()
            .unwrap()
            .identity
            .laser_power = Some(10.0);
    }
    assert!(!controller.current_vendor_marking_endpoint_authorized(&endpoint));
    controller.disconnect().unwrap();
    assert!(!controller.current_vendor_marking_endpoint_authorized(&endpoint));
    controller.owner_stopped(37);
}

#[test]
fn discovered_simulator_authority_requires_admission_and_revokes_on_disconnect() {
    let controller_owner = crate::device::DeviceOwner::new(None);
    let controller = controller_owner.client();
    let address = "192.0.2.12:28900".parse().unwrap();
    controller
        .configure_discovered_simulator(address, 0)
        .unwrap();
    assert!(!controller.simulator_authorized());
    let _receiver = admit_network_simulator_for_test(&controller, network_simulator_identity());
    assert!(controller.simulator_authorized());
    let epoch = controller.connection_snapshot().epoch;
    assert_eq!(
        controller.configure_discovered_simulator(address, epoch),
        Err(DeviceError::Busy)
    );
    controller.disconnect().unwrap();
    assert!(!controller.simulator_authorized());
    assert!(
        controller
            .state
            .lock()
            .network_simulator_authority
            .is_none()
    );
    controller.owner_stopped(37);
    // Reconnecting the same selected profile needs a fresh admitted owner.
    let _new_receiver = admit_network_simulator_for_test(&controller, network_simulator_identity());
    assert!(controller.simulator_authorized());
    controller.owner_stopped(37);
    assert!(!controller.simulator_authorized());
}

#[test]
fn discovered_simulator_authority_rejects_profile_and_owner_binding_changes() {
    let controller_owner = crate::device::DeviceOwner::new(None);
    let controller = controller_owner.client();
    controller
        .configure_discovered_simulator("192.0.2.12:28900".parse().unwrap(), 0)
        .unwrap();
    let _receiver = admit_network_simulator_for_test(&controller, network_simulator_identity());
    let mut state = controller.state.lock();
    assert!(DeviceService::network_simulator_authorized(&state));
    state.connection.epoch += 1;
    assert!(!DeviceService::network_simulator_authorized(&state));
    state.connection.epoch -= 1;
    state.generation += 1;
    assert!(!DeviceService::network_simulator_authorized(&state));
    state.generation -= 1;
    state.owner.as_mut().unwrap().token += 1;
    assert!(!DeviceService::network_simulator_authorized(&state));
    state.owner.as_mut().unwrap().token -= 1;
    state.retiring_owner = Some(37);
    assert!(!DeviceService::network_simulator_authorized(&state));
    state.retiring_owner = None;
    let original_pin = state.profile.as_ref().unwrap().leaf_sha256.clone();
    Arc::get_mut(state.profile.as_mut().unwrap())
        .unwrap()
        .leaf_sha256 = "ab".repeat(32);
    assert!(!DeviceService::network_simulator_authorized(&state));
    Arc::get_mut(state.profile.as_mut().unwrap())
        .unwrap()
        .leaf_sha256 = original_pin;
    Arc::get_mut(state.profile.as_mut().unwrap()).unwrap().ip = "192.0.2.13".parse().unwrap();
    assert!(!DeviceService::network_simulator_authorized(&state));
    Arc::get_mut(state.profile.as_mut().unwrap()).unwrap().ip = "192.0.2.12".parse().unwrap();
    Arc::get_mut(state.profile.as_mut().unwrap())
        .unwrap()
        .expected_identity
        .as_mut()
        .unwrap()
        .firmware = Some("other".into());
    assert!(!DeviceService::network_simulator_authorized(&state));
}

#[test]
fn discovered_simulator_rejects_mismatched_identity_and_ordinary_profile_reconfiguration() {
    let controller_owner = crate::device::DeviceOwner::new(None);
    let controller = controller_owner.client();
    let address = "192.0.2.12:28900".parse().unwrap();
    controller
        .configure_discovered_simulator(address, 0)
        .unwrap();
    let mut identity = network_simulator_identity();
    identity.firmware = Some("other".into());
    let _receiver = admit_network_simulator_for_test(&controller, identity);
    assert!(!controller.simulator_authorized());
    controller.disconnect().unwrap();
    controller.owner_stopped(37);
    let epoch = controller.connection_snapshot().epoch;
    let setup = GuestProfileSetup {
        ip: address.ip(),
        port: address.port(),
        timezone: "UTC".into(),
        leaf_sha256: controller
            .state
            .lock()
            .profile
            .as_ref()
            .unwrap()
            .leaf_sha256
            .clone(),
        expected_identity: ExpectedIdentity {
            machine_type: "M1 Ultra".into(),
            laser_power: 20.0,
            firmware: Some(crate::identity::SIMULATOR_FIRMWARE.into()),
        },
    };
    controller.configure_guest(setup, epoch).unwrap();
    let _second_receiver =
        admit_network_simulator_for_test(&controller, network_simulator_identity());
    assert!(
        !controller.simulator_authorized(),
        "known metadata alone is not a discovery selection"
    );
}

#[test]
fn discovered_simulator_configuration_rejects_stale_epoch_and_invalid_endpoint() {
    let controller_owner = crate::device::DeviceOwner::new(None);
    let controller = controller_owner.client();
    for address in [
        "0.0.0.0:28900",
        "255.255.255.255:28900",
        "239.0.1.251:28900",
        "[::1]:28900",
        "192.0.2.12:12345",
    ] {
        assert_eq!(
            controller.configure_discovered_simulator(address.parse().unwrap(), 0),
            Err(Refused("invalid_simulator_endpoint"))
        );
    }
    let address = "192.0.2.12:28900".parse().unwrap();
    assert_eq!(
        controller.configure_discovered_simulator(address, 1),
        Err(Refused("connection_changed"))
    );
    assert!(!controller.connection_snapshot().configured);
    controller
        .configure_discovered_simulator(address, 0)
        .unwrap();
    assert_eq!(
        controller.configure_discovered_simulator(address, 0),
        Err(Refused("connection_changed"))
    );
    assert_eq!(
        controller.connect_expected(0),
        Err(Refused("connection_changed"))
    );
    let state = controller.state.lock();
    assert!(state.owner.is_none());
    assert!(state.in_flight.is_none());
}

#[test]
fn disconnected_selection_cancel_invalidates_queued_connect_without_starting_worker() {
    let controller_owner = crate::device::DeviceOwner::new(None);
    let controller = controller_owner.client();
    let selected = controller
        .configure_discovered_simulator("192.0.2.12:28900".parse().unwrap(), 0)
        .unwrap();
    let cancelled = controller.disconnect().unwrap();
    assert!(cancelled.epoch > selected.epoch);
    assert_eq!(
        controller.connect_expected(selected.epoch),
        Err(Refused("connection_changed"))
    );
    assert_eq!(controller.disconnect().unwrap().epoch, cancelled.epoch);
    assert!(controller.state.lock().owner.is_none());
}

#[test]
fn rejected_disconnect_preserves_selection_epoch_and_authority() {
    for (connection_state, configured, pending, expected_error) in [
        (
            ConnectionState::Connected,
            false,
            false,
            "device_not_configured",
        ),
        (ConnectionState::Disconnected, true, true, "device_busy"),
        (ConnectionState::Failed, true, true, "device_busy"),
        (ConnectionState::Connected, true, false, "device_busy"),
        (ConnectionState::Disconnected, true, false, "epoch_limit"),
    ] {
        let controller_owner = crate::device::DeviceOwner::new(None);
        let controller = controller_owner.client();
        controller
            .configure_discovered_simulator("192.0.2.12:28900".parse().unwrap(), 0)
            .unwrap();
        let _receiver = admit_network_simulator_for_test(&controller, network_simulator_identity());
        let (before, authority_owner, flight) = {
            let mut state = controller.state.lock();
            state.connection.state = connection_state;
            state.connection.configured = configured;
            state.owner = None;
            if expected_error == "epoch_limit" {
                state.connection.epoch = u64::MAX;
            }
            let epoch = state.connection.epoch;
            state
                .network_simulator_selection
                .as_mut()
                .unwrap()
                .configured_epoch = epoch;
            state.in_flight = pending.then_some(InFlight {
                kind: PendingOperation::Identity,
                generation: state.generation,
                attempt_id: 7,
                owner_token: None,
                epoch,
            });
            (
                state.connection.clone(),
                state.network_simulator_authority.unwrap().owner,
                state.in_flight,
            )
        };
        assert_eq!(
            controller.disconnect().map_err(|e| e.code()),
            Err(expected_error)
        );
        let state = controller.state.lock();
        assert_eq!(state.connection, before);
        assert_eq!(state.in_flight, flight);
        assert!(state.network_simulator_authority.unwrap().owner == authority_owner);
        assert_eq!(
            state.network_simulator_selection.unwrap().configured_epoch,
            before.epoch
        );
        drop(state);
        controller.release_fakes_for_test();
    }
}

#[test]
fn discovered_loopback_uses_network_admission_and_revokes_before_open() {
    let address = "127.0.0.1:28900".parse().unwrap();
    let controller_owner = crate::device::DeviceOwner::new(None);
    let controller = controller_owner.client();
    controller
        .configure_discovered_simulator(address, 0)
        .unwrap();
    let _receiver = admit_network_simulator_for_test(&controller, network_simulator_identity());
    let endpoint = {
        let state = controller.state.lock();
        prepare_read(state.profile.as_ref().unwrap()).unwrap().0
    };
    assert!(matches!(
        controller.current_simulator_endpoint_admission(&endpoint),
        Some(GuestAdmission::KnownNetworkSimulator)
    ));
    // A matching startup capability does not downgrade discovery admission.
    let mut both = controller.clone();
    both.synthetic_loopback = Some(SyntheticLoopbackCapability {
        address,
        leaf_sha256: crate::identity::simulator_leaf_pin(),
    });
    assert!(matches!(
        both.current_simulator_endpoint_admission(&endpoint),
        Some(GuestAdmission::KnownNetworkSimulator)
    ));
    controller.disconnect().unwrap();
    assert!(
        controller
            .current_simulator_endpoint_admission(&endpoint)
            .is_none()
    );
    let startup_owner = crate::device::DeviceOwner::new_with_synthetic_loopback(
        None,
        SyntheticLoopbackCapability {
            address,
            leaf_sha256: crate::identity::simulator_leaf_pin(),
        },
    );
    let startup = startup_owner.client();
    assert!(matches!(
        startup.current_simulator_endpoint_admission(&endpoint),
        Some(GuestAdmission::Synthetic)
    ));
}

#[test]
fn accepted_reconnect_clears_runtime_success_and_anchor_before_worker_result() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let mut setup = guest_setup();
    setup.port = address.port();
    let controller_owner = crate::device::DeviceOwner::new(None);
    let controller = controller_owner.client();
    controller.configure_guest(setup, 0).unwrap();
    let identity = IdentityObservation {
        observed_at_ms: u64::MAX,
        identity: public_identity(),
    };
    let old_failure = PublicFailure::internal("previous_runtime_failure");
    {
        let mut state = controller.state.lock();
        state.identity.last_success = Some(identity.clone());
        state.runtime.state = IdentityState::Succeeded;
        state.runtime.last_success = Some(RuntimeObservation {
            observed_at_ms: u64::MAX,
            identity: public_identity(),
            runtime: public_runtime(),
        });
        state.runtime.last_error = Some(old_failure.clone());
        state.runtime_anchor = Some((
            InFlight {
                kind: PendingOperation::Runtime,
                generation: state.generation,
                attempt_id: 1,
                owner_token: Some(1),
                epoch: state.connection.epoch,
            },
            PlacementClock::at(u64::MAX, Instant::now()),
        ));
    }
    // This owned loopback server closes at TCP accept: no device or TLS
    // exchange is needed to inspect new-connection cache invalidation.
    let server = std::thread::spawn(move || {
        drop(listener.accept().unwrap());
    });
    controller.connect().unwrap();
    {
        let state = controller.state.lock();
        assert!(state.runtime.last_success.is_none());
        assert!(state.runtime_anchor.is_none());
        assert_eq!(state.runtime.last_error, Some(old_failure));
        assert_eq!(state.identity.last_success, Some(identity));
    }
    server.join().unwrap();
    controller_owner.shutdown(SHUTDOWN_LIMIT).unwrap();
}

#[test]
fn retained_placement_digest_binds_all_replies_and_dynamic_ids_without_raw_summary() {
    let mono = Instant::now();
    let clock = PlacementClock::at(1_000_000, mono);
    let complete = PlacementClock::at(1_000_001, mono + Duration::from_millis(1));
    let replies = RetainedPlacementRecord::replies_for_test(19);
    let baseline = RetainedPlacementRecord::for_test(clock, complete, replies.clone());
    let head = ReviewedInstalledHead {
        driving: 3,
        drived: 41,
        driving_lock: 1,
        driving_error: 0,
    };
    assert!(baseline.verified(head, complete).is_ok());
    for index in 0..5 {
        let mut changed = replies.clone();
        changed[index]["unprojected_field"] = serde_json::json!("private-canary");
        let record = RetainedPlacementRecord::for_test(clock, complete, changed);
        assert_ne!(record.digest, baseline.digest, "reply{index}");
        assert!(!format!("{:?}", record.summary).contains("private-canary"));
        let public = serde_json::to_string(&record.summary).unwrap();
        assert!(
            !public.contains("127.0.0.1")
                && !public.contains(&"ab".repeat(32))
                && !public.contains("unprojected_field")
        );
    }
    let new_ids = RetainedPlacementRecord::for_test(
        clock,
        complete,
        RetainedPlacementRecord::replies_for_test(24),
    );
    assert_ne!(new_ids.digest, baseline.digest);
    assert!(new_ids.verified(head, complete).is_ok());
}
fn frame_for_retained_test(record: &RetainedPlacementRecord) -> FramePositionRecord {
    FramePositionRecord::from_reply(
        record
            .success
            .evidence()
            .read(PlacementPhase::AbsoluteHeadPosition)
            .unwrap()
            .successful_reply()
            .unwrap(),
        FramePositionContext {
            observation_id: record.summary.observation_id.clone(),
            observed_at_ms: record.anchor.wall_ms,
            connection_epoch: record.owner.epoch,
            generation: record.owner.generation,
            owner_token: record.owner.owner_token,
            started_at: record.anchor.monotonic,
        },
        record.completed.monotonic,
    )
    .unwrap()
}
#[test]
fn retained_placement_obsolete_completion_cannot_revive_cleared_or_newer_bundle() {
    let controller_owner = crate::device::DeviceOwner::new(None);
    let controller = controller_owner.client();
    let (_owner, receiver) = controller.seed_guest_placement_owner_for_test();
    controller.refresh_frame_position(1).unwrap();
    let first = receiver._receiver.recv().unwrap();
    let record = RetainedPlacementRecord::for_test(
        PlacementClock::at(first.accepted_wall_ms.unwrap(), first.accepted_at),
        PlacementClock::now().unwrap(),
        RetainedPlacementRecord::replies_for_test(19),
    );
    assert!(controller.frame_position_complete_bundle(
        first.flight,
        Ok((frame_for_retained_test(&record), Some(record.clone())))
    ));
    controller.refresh_frame_position(1).unwrap();
    let second = receiver._receiver.recv().unwrap();
    assert!(controller.state.lock().retained_placement_record.is_none());
    assert!(!controller.frame_position_complete_bundle(
        first.flight,
        Ok((frame_for_retained_test(&record), Some(record.clone())))
    ));
    assert!(controller.state.lock().retained_placement_record.is_none());
    let current = RetainedPlacementRecord::for_test(
        PlacementClock::at(second.accepted_wall_ms.unwrap(), second.accepted_at),
        PlacementClock::now().unwrap(),
        RetainedPlacementRecord::replies_for_test(24),
    );
    assert!(controller.frame_position_complete_bundle(
        second.flight,
        Ok((frame_for_retained_test(&current), Some(current.clone())))
    ));
    assert!(!controller.frame_position_complete_bundle(
        first.flight,
        Ok((frame_for_retained_test(&record), Some(record)))
    ));
    assert!(Arc::ptr_eq(
        controller
            .state
            .lock()
            .retained_placement_record
            .as_ref()
            .unwrap(),
        &current
    ));
    controller.disconnect().unwrap();
    assert!(controller.state.lock().retained_placement_record.is_none());
}
#[test]
fn retained_placement_projection_refuses_missing_head_and_invalid_calibration() {
    let mono = Instant::now();
    let clock = PlacementClock::at(1_000_000, mono);
    let complete = PlacementClock::at(1_000_001, mono + Duration::from_millis(1));
    let head = ReviewedInstalledHead {
        driving: 3,
        drived: 41,
        driving_lock: 1,
        driving_error: 0,
    };
    for (index, data, code) in [
        (
            1,
            serde_json::json!({"driving":3,"drived":41,"drivingError":0}),
            "invalid_placement_head",
        ),
        (
            3,
            serde_json::json!({"value":"unparsed"}),
            "invalid_placement_calibration",
        ),
        (
            4,
            serde_json::json!({"value":"X3 Y4 Z5"}),
            "invalid_placement_calibration",
        ),
    ] {
        let mut replies = RetainedPlacementRecord::replies_for_test(19);
        replies[index]["data"] = data;
        let record = RetainedPlacementRecord::for_test(clock, complete, replies);
        assert_eq!(
            record.verified(head, complete).err().map(|e| e.code()),
            Some(code)
        );
    }
    let mut record = Arc::try_unwrap(RetainedPlacementRecord::for_test(
        clock,
        complete,
        RetainedPlacementRecord::replies_for_test(19),
    ))
    .ok()
    .unwrap();
    record.association = VerifiedAssociation::from_owner(
        "127.0.0.1".parse().unwrap(),
        28900,
        [0xab; 32],
        ExpectedIdentity {
            machine_type: "M1 Ultra".into(),
            laser_power: 20.0,
            firmware: None,
        },
    );
    assert_eq!(
        record.verified(head, complete).err(),
        Some(Refused("invalid_placement_identity"))
    );
}
/// A connected synthetic 20 W guest and a frame it admits.
fn synthetic_frame_fixture() -> (
    crate::device::DeviceOwner,
    mpsc::Receiver<OwnerCommand>,
    Arc<crate::frame_attempt::PreparedFrameCandidate>,
) {
    use crate::{
        frame_attempt::PreparedFrameCandidate,
        framing::{FramePlanInput, prepare_frame_plan},
        model::Document,
    };
    let mut guest = profile();
    guest.mode = ProfileMode::Guest;
    guest.user_id = "mk-guest".into();
    guest.user_key = "bWFrZWJsb2NrLXh0b29s".into();
    guest.expected_identity = Some(ExpectedIdentity {
        machine_type: "M1 Ultra".into(),
        laser_power: 20.0,
        firmware: None,
    });
    let cap = SyntheticLoopbackCapability {
        address: SocketAddr::new(guest.ip, guest.port),
        leaf_sha256: guest.pin().unwrap(),
    };
    let controller_owner =
        crate::device::DeviceOwner::new_with_synthetic_loopback(Some(guest), cap);
    let controller = controller_owner.client();
    let receiver = seed_connected(&controller);
    let document = Document::from_json(br#"{"version":28,"width_mm":300.0,"height_mm":300.0,"shapes":[{"kind":"rectangle","id":1,"x":50.0,"y":50.0,"width":10.0,"height":10.0}],"processing_settings":[{"shape_id":1,"active_operation":"score","score":{"settings":{"power_percent":1.0,"speed_mm_s":20.0,"passes":1},"origin":{"kind":"custom"}},"fill":{"settings":{"power_percent":1.0,"speed_mm_s":80.0,"passes":1,"laser":"laser_20W","process_head":"LASER","density_lines_per_cm":60,"scan_mode":"zMode","scan_angle_degrees":0.0,"angle_type":"incremental","cross_angle":false,"kerf_enabled":false,"kerf_distance_mm":0.0,"defocus_enabled":false,"defocus_distance_mm":3.0,"ramp_enabled":false,"ramp_length_mm":0.5,"ramp_min_power_percent":1.0,"ramp_outer_edge":false,"fill_type":"regular","offset_fill_direction":"IN_TO_OUT"},"origin":{"kind":"software_default"}},"cut":{"settings":{"power_percent":1.0,"speed_mm_s":16.0,"passes":1},"origin":{"kind":"custom"}}}],"material_contexts":[],"groups":[],"processing_ordering":"document_order","planning_assignments":[],"output_scopes":[]}"#).unwrap();
    let plan = prepare_frame_plan(
        &document,
        FramePlanInput {
            document_id: "frame-owner",
            revision: 1,
            selected_ids: &[1],
            speed_mm_s: 100,
            return_xy_mm: [0., 0.],
            position_observation_sha256: &"ab".repeat(32),
            position_observed_at_ms: 1,
            connection_epoch: 1,
        },
    )
    .unwrap();
    let candidate = Arc::new(PreparedFrameCandidate::new("candidate".into(), plan).unwrap());
    (controller_owner, receiver, candidate)
}

#[test]
fn queued_frame_owner_exit_keeps_terminal_receipt_and_clears_control() {
    let (controller_owner, _receiver, candidate) = synthetic_frame_fixture();
    let controller = controller_owner.client();
    let accepted = controller
        .begin_frame(candidate, "candidate", "frame-owner", 1, 1)
        .unwrap();
    assert_eq!(accepted.stage, FrameAttemptStage::Queued);
    assert!(controller.state.lock().frame_control.is_some());
    controller.owner_stopped(1);
    let final_receipt = controller.frame_status().unwrap();
    assert_eq!(final_receipt.stage, FrameAttemptStage::Terminal);
    assert_eq!(final_receipt.error.as_deref(), Some("worker_unavailable"));
    assert!(controller.state.lock().frame_control.is_none());
    assert_eq!(
        controller.stop_frame(accepted.attempt_id, 1).err(),
        Some(Refused("frame_not_active"))
    );
}

#[test]
fn frame_retention_requires_exact_current_simulator_completion() {
    use crate::{
        frame_attempt::PreparedFrameCandidate,
        framing::{FramePlanInput, prepare_frame_plan},
        model::Document,
        upload::{FrameOutcome, FramePhase, UploadIdentity, new_frame},
    };
    for scenario in [
        "complete",
        "stop",
        "unknown",
        "error",
        "admission-error",
        "no-session",
        "stale",
        "wrong-identity",
        "physical",
        "physical-stop",
        "physical-busy",
        "physical-homing",
        "physical-position",
        "physical-cancel",
        "physical-refused",
        "physical-refused-sent",
        "physical-refused-owner",
    ] {
        let mut guest = profile();
        guest.mode = ProfileMode::Guest;
        guest.user_id = "mk-guest".into();
        guest.user_key = "bWFrZWJsb2NrLXh0b29s".into();
        guest.expected_identity = Some(ExpectedIdentity {
            machine_type: "M1 Ultra".into(),
            laser_power: 20.0,
            firmware: None,
        });
        let cap = SyntheticLoopbackCapability {
            address: SocketAddr::new(guest.ip, guest.port),
            leaf_sha256: guest.pin().unwrap(),
        };
        let controller_owner =
            crate::device::DeviceOwner::new_with_synthetic_loopback(Some(guest), cap);
        let mut controller = controller_owner.client();
        let _receiver = seed_connected(&controller);
        let document = Document::from_json(br#"{"version":28,"width_mm":300.0,"height_mm":300.0,"shapes":[{"kind":"rectangle","id":1,"x":50.0,"y":50.0,"width":10.0,"height":10.0}],"processing_settings":[{"shape_id":1,"active_operation":"score","score":{"settings":{"power_percent":1.0,"speed_mm_s":20.0,"passes":1},"origin":{"kind":"custom"}},"fill":{"settings":{"power_percent":1.0,"speed_mm_s":80.0,"passes":1,"laser":"laser_20W","process_head":"LASER","density_lines_per_cm":60,"scan_mode":"zMode","scan_angle_degrees":0.0,"angle_type":"incremental","cross_angle":false,"kerf_enabled":false,"kerf_distance_mm":0.0,"defocus_enabled":false,"defocus_distance_mm":3.0,"ramp_enabled":false,"ramp_length_mm":0.5,"ramp_min_power_percent":1.0,"ramp_outer_edge":false,"fill_type":"regular","offset_fill_direction":"IN_TO_OUT"},"origin":{"kind":"software_default"}},"cut":{"settings":{"power_percent":1.0,"speed_mm_s":16.0,"passes":1},"origin":{"kind":"custom"}}}],"material_contexts":[],"groups":[],"processing_ordering":"document_order","planning_assignments":[],"output_scopes":[]}"#).unwrap();
        let plan = prepare_frame_plan(
            &document,
            FramePlanInput {
                document_id: "frame-owner",
                revision: 1,
                selected_ids: &[1],
                speed_mm_s: 100,
                return_xy_mm: [0., 0.],
                position_observation_sha256: &"ab".repeat(32),
                position_observed_at_ms: 1,
                connection_epoch: 1,
            },
        )
        .unwrap();
        let candidate = Arc::new(PreparedFrameCandidate::new("candidate".into(), plan).unwrap());
        let accepted = controller
            .begin_frame(candidate.clone(), "candidate", "frame-owner", 1, 1)
            .unwrap();
        let flight = controller.state.lock().in_flight.unwrap();
        let mut progress = new_frame(
            candidate.job_clone(),
            UploadIdentity {
                attempt: accepted.attempt_id,
                connection_epoch: 1,
                channel: 1,
            },
        )
        .unwrap()
        .snapshot();
        progress.phase = FramePhase::Terminal;
        progress.outcome = Some(match scenario {
            "stop" => FrameOutcome::StopAcknowledgedExecutionUnverified,
            "physical-stop" => FrameOutcome::StopAcknowledgedIdleObserved,
            "physical-busy" => FrameOutcome::DeviceNotIdle,
            "physical-homing" => FrameOutcome::HomingInterrupted,
            "physical-position" => FrameOutcome::PositionChanged,
            "physical-cancel" => FrameOutcome::CancelledBeforeSend,
            "physical-refused" | "physical-refused-sent" | "physical-refused-owner" => {
                FrameOutcome::PreflightRefused
            }
            "unknown" => FrameOutcome::RemoteOutcomeUnknown,
            "admission-error" => FrameOutcome::FailedBeforeConfiguration,
            _ => FrameOutcome::StopAcknowledgedIdleObserved,
        });
        progress.retired = true;
        if scenario == "physical-refused-sent" {
            progress.sent_bytes = 1;
        }
        if scenario == "physical-refused-owner" {
            controller.state.lock().owner.as_mut().unwrap().token += 1;
        }
        if scenario == "wrong-identity" {
            progress.identity.attempt += 1;
        }
        if scenario == "physical" {
            controller.state.lock().profile = None;
        }
        if scenario.starts_with("physical-") {
            controller.synthetic_loopback = None;
        }
        let callback = if scenario == "stale" {
            InFlight {
                attempt_id: flight.attempt_id + 1,
                ..flight
            }
        } else {
            flight
        };
        // A terminal transport progress notification precedes the worker's
        // final result. It must not publish a completed attempt without its
        // eventual error or free the pending operation during that window.
        controller.frame_progress(callback, progress.clone());
        if scenario != "stale" {
            let observed = controller.frame_status().unwrap();
            assert_eq!(observed.stage, FrameAttemptStage::Active, "{scenario}");
            assert!(observed.error.is_none());
            assert_eq!(controller.state.lock().in_flight, Some(flight));
        }
        let result = if scenario == "admission-error" {
            Err(crate::transport::upload_session::UploadSessionError::Admission)
        } else if scenario == "error" {
            Err(crate::transport::upload_session::UploadSessionError::Protocol)
        } else {
            Ok(progress)
        };
        let reuse = controller.frame_finished_inner(callback, result, scenario != "no-session");
        let expected_reuse = (scenario == "complete" || scenario.starts_with("physical-"))
            && !matches!(scenario, "physical-refused-sent" | "physical-refused-owner");
        assert_eq!(reuse, expected_reuse, "{scenario}");
        let state = controller.state.lock();
        if scenario == "admission-error" {
            let observed = state.frame.as_ref().unwrap();
            assert_eq!(observed.stage, FrameAttemptStage::Terminal);
            assert_eq!(observed.error.as_deref(), Some("Admission"));
            assert!(state.in_flight.is_none());
            assert!(state.connection.pending_operation.is_none());
        }
        if expected_reuse {
            assert_eq!(state.connection.state, ConnectionState::Connected);
            assert!(state.in_flight.is_none());
            assert!(state.retiring_owner.is_none());
            assert!(!state.owner.as_ref().unwrap().interrupt.is_cancelled());
        } else if scenario == "stale" {
            assert_eq!(state.in_flight, Some(flight));
            assert!(!state.owner.as_ref().unwrap().interrupt.is_cancelled());
        } else {
            assert_eq!(
                state.connection.state,
                ConnectionState::Disconnecting,
                "{scenario}"
            );
            assert!(
                state.owner.as_ref().unwrap().interrupt.is_cancelled(),
                "{scenario}"
            );
        }
    }
}

#[test]
fn disconnect_after_frame_configuration_keeps_unknown_receipt() {
    use crate::{
        frame_attempt::PreparedFrameCandidate,
        framing::{FramePlanInput, prepare_frame_plan},
        model::Document,
        upload::{FrameOutcome, FramePhase, UploadIdentity, new_frame},
    };
    let mut guest = profile();
    guest.mode = ProfileMode::Guest;
    guest.user_id = "mk-guest".into();
    guest.user_key = "bWFrZWJsb2NrLXh0b29s".into();
    guest.expected_identity = Some(ExpectedIdentity {
        machine_type: "M1 Ultra".into(),
        laser_power: 20.0,
        firmware: None,
    });
    let cap = SyntheticLoopbackCapability {
        address: SocketAddr::new(guest.ip, guest.port),
        leaf_sha256: guest.pin().unwrap(),
    };
    let controller_owner =
        crate::device::DeviceOwner::new_with_synthetic_loopback(Some(guest), cap);
    let controller = controller_owner.client();
    let _receiver = seed_connected(&controller);
    let document = Document::from_json(br#"{"version":28,"width_mm":300.0,"height_mm":300.0,"shapes":[{"kind":"rectangle","id":1,"x":50.0,"y":50.0,"width":10.0,"height":10.0}],"processing_settings":[{"shape_id":1,"active_operation":"score","score":{"settings":{"power_percent":1.0,"speed_mm_s":20.0,"passes":1},"origin":{"kind":"custom"}},"fill":{"settings":{"power_percent":1.0,"speed_mm_s":80.0,"passes":1,"laser":"laser_20W","process_head":"LASER","density_lines_per_cm":60,"scan_mode":"zMode","scan_angle_degrees":0.0,"angle_type":"incremental","cross_angle":false,"kerf_enabled":false,"kerf_distance_mm":0.0,"defocus_enabled":false,"defocus_distance_mm":3.0,"ramp_enabled":false,"ramp_length_mm":0.5,"ramp_min_power_percent":1.0,"ramp_outer_edge":false,"fill_type":"regular","offset_fill_direction":"IN_TO_OUT"},"origin":{"kind":"software_default"}},"cut":{"settings":{"power_percent":1.0,"speed_mm_s":16.0,"passes":1},"origin":{"kind":"custom"}}}],"material_contexts":[],"groups":[],"processing_ordering":"document_order","planning_assignments":[],"output_scopes":[]}"#).unwrap();
    let plan = prepare_frame_plan(
        &document,
        FramePlanInput {
            document_id: "frame-owner",
            revision: 1,
            selected_ids: &[1],
            speed_mm_s: 100,
            return_xy_mm: [0., 0.],
            position_observation_sha256: &"ab".repeat(32),
            position_observed_at_ms: 1,
            connection_epoch: 1,
        },
    )
    .unwrap();
    let candidate = Arc::new(PreparedFrameCandidate::new("candidate".into(), plan).unwrap());
    let accepted = controller
        .begin_frame(candidate.clone(), "candidate", "frame-owner", 1, 1)
        .unwrap();
    let flight = controller.state.lock().in_flight.unwrap();
    let mut progress = new_frame(
        candidate.job_clone(),
        UploadIdentity {
            attempt: accepted.attempt_id,
            connection_epoch: 1,
            channel: 1,
        },
    )
    .unwrap()
    .snapshot();
    progress.phase = FramePhase::ConfigurationAcknowledgedExecutionUnknown;
    progress.config_observed = true;
    progress.sent_bytes = 4;
    controller.frame_progress(flight, progress.clone());
    controller.disconnect().unwrap();
    let terminal = controller.frame_status().unwrap();
    assert_eq!(terminal.stage, FrameAttemptStage::Terminal);
    assert_eq!(terminal.error.as_deref(), Some("cancelled"));
    let observed = terminal.progress.unwrap();
    assert_eq!(observed.phase, FramePhase::Terminal);
    assert_eq!(observed.outcome, Some(FrameOutcome::RemoteOutcomeUnknown));
    assert!(observed.retired);
    assert!(!observed.execution_verified);
    assert_eq!(observed.sent_bytes, 4);
    assert_eq!(observed.gcode_sha256, progress.gcode_sha256);
    controller.frame_finished(flight, Ok(progress));
    assert_eq!(controller.frame_status().unwrap().progress, Some(observed));
}

#[test]
fn upload_readiness_tracks_passive_drain_without_queuing_upload() {
    let controller_owner = crate::device::DeviceOwner::new(None);
    let controller = controller_owner.client();
    assert_eq!(
        controller.upload_admission_readiness(),
        UploadAdmissionReadiness::Disconnected
    );
    let (_, receiver) = controller.seed_guest_placement_owner_for_test();
    assert_eq!(
        controller.upload_admission_readiness(),
        UploadAdmissionReadiness::Ready
    );
    controller.refresh_hardware_position(1).unwrap();
    assert_eq!(
        controller.upload_admission_readiness(),
        UploadAdmissionReadiness::ReadingPosition
    );
    let command = receiver._receiver.recv().unwrap();
    controller.hardware_position_complete(
        command.flight,
        Err(failure("identity", StageFailure::DeviceCode(404))),
    );
    assert_eq!(
        controller.upload_admission_readiness(),
        UploadAdmissionReadiness::Ready
    );
    assert!(receiver._receiver.try_recv().is_err());
    assert!(controller.upload_status().is_none());
    {
        // Readiness is published, so a held lock does not hide it.
        let mut state = controller.lock_state();
        assert_eq!(
            controller.upload_admission_readiness(),
            UploadAdmissionReadiness::Ready
        );
        state.retiring_owner = Some(1);
    }
    assert_eq!(
        controller.upload_admission_readiness(),
        UploadAdmissionReadiness::Busy
    );
    {
        let mut state = controller.lock_state();
        state.retiring_owner = None;
        state.owner = None;
    }
    assert_eq!(
        controller.upload_admission_readiness(),
        UploadAdmissionReadiness::Busy
    );
    controller.release_fakes_for_test();
}

#[test]
fn passive_signed_position_does_not_retire_or_qualify_the_owner() {
    let controller_owner = crate::device::DeviceOwner::new(None);
    let controller = controller_owner.client();
    let (_, receiver) = controller.seed_guest_placement_owner_for_test();
    for xy in [[84.8, -1.32], [-1., 62.92], [301., 300.2]] {
        controller.refresh_hardware_position(1).unwrap();
        let command = receiver._receiver.recv().unwrap();
        assert!(controller.hardware_position_complete(command.flight, Ok(xy)));
        let position = controller.hardware_position_status().unwrap();
        assert_eq!(position.xy, xy);
        assert!(!position.modeled_mm);
        assert_eq!(
            controller.connection_snapshot().state,
            ConnectionState::Connected
        );
        assert!(controller.connection_snapshot().last_error.is_none());
        assert!(controller.state.lock().frame_position_record.is_none());
    }
}

#[test]
fn connection_failures_preserve_exact_cause_and_passive_operation() {
    for (cause, expected) in [
        (StageFailure::InvalidFrame, "invalid_frame"),
        (StageFailure::WrongMessageType, "wrong_message_type"),
        (StageFailure::OversizedMessage, "oversized_message"),
        (
            StageFailure::TooManyUnsolicitedMessages,
            "unsolicited_message_limit",
        ),
        (StageFailure::Timeout, "timeout"),
        (StageFailure::Disconnected, "disconnected"),
    ] {
        for phase in ["hardware_position", "idle"] {
            let error = failure(phase, cause);
            assert_eq!(error.phase, phase);
            assert_eq!(error.kind, expected);
        }
    }
    let controller_owner = crate::device::DeviceOwner::new(None);
    let controller = controller_owner.client();
    let (_, receiver) = controller.seed_guest_placement_owner_for_test();
    controller.refresh_hardware_position(1).unwrap();
    let command = receiver._receiver.recv().unwrap();
    assert!(!controller.hardware_position_complete(
        command.flight,
        Err(failure("hardware_position", StageFailure::InvalidFrame))
    ));
    let connection = controller.connection_snapshot();
    assert_eq!(connection.state, ConnectionState::Disconnecting);
    assert_eq!(
        connection.last_error,
        Some(failure("hardware_position", StageFailure::InvalidFrame))
    );
    assert_eq!(
        controller.connection_snapshot().pending_operation,
        Some(PendingOperation::Disconnect)
    );
    controller.owner_stopped(1);
    assert_eq!(
        controller.connection_snapshot().state,
        ConnectionState::Failed
    );
    assert_eq!(controller.connection_snapshot().pending_operation, None);
}

#[test]
fn passive_position_refusal_suspends_only_telemetry_for_current_owner() {
    let controller_owner = crate::device::DeviceOwner::new(None);
    let controller = controller_owner.client();
    let (_, receiver) = controller.seed_guest_placement_owner_for_test();
    controller.refresh_hardware_position(1).unwrap();
    let command = receiver._receiver.recv().unwrap();
    assert!(controller.hardware_position_complete(
        command.flight,
        Err(failure("identity", StageFailure::DeviceCode(404)))
    ));
    assert_eq!(
        controller.connection_snapshot().state,
        ConnectionState::Connected
    );
    assert_eq!(
        controller
            .connection_snapshot()
            .last_error
            .unwrap()
            .device_code,
        Some(404)
    );
    assert!(controller.hardware_position_status().is_none());
    for _ in 0..3 {
        assert_eq!(
            controller.refresh_hardware_position(1),
            Err(Refused("position_observation_refused"))
        );
        assert!(receiver._receiver.try_recv().is_err());
        assert!(controller.connection_snapshot().pending_operation.is_none());
    }
    // A changed epoch represents a fresh admission and may qualify the getter anew.
    controller.state.lock().connection.epoch = 2;
    controller.refresh_hardware_position(2).unwrap();
    let new = receiver._receiver.recv().unwrap();
    assert!(controller.hardware_position_complete(new.flight, Ok([30., 40.])));
    assert_eq!(
        controller.hardware_position_status().unwrap().xy,
        [30., 40.]
    );
}

#[test]
fn passive_position_transport_failure_still_retires_owner() {
    let controller_owner = crate::device::DeviceOwner::new(None);
    let controller = controller_owner.client();
    let (_, receiver) = controller.seed_guest_placement_owner_for_test();
    controller.refresh_hardware_position(1).unwrap();
    let command = receiver._receiver.recv().unwrap();
    assert!(!controller.hardware_position_complete(
        command.flight,
        Err(failure("identity", StageFailure::Timeout))
    ));
    assert_eq!(
        controller.connection_snapshot().state,
        ConnectionState::Disconnecting
    );
    assert!(controller.hardware_position_status().is_none());
    assert_eq!(
        controller.refresh_hardware_position(1),
        Err(Refused("connection_changed"))
    );
    assert_eq!(
        controller.connection_snapshot().pending_operation,
        Some(PendingOperation::Disconnect)
    );
    controller.owner_stopped(1);
    assert_eq!(
        controller.connection_snapshot().state,
        ConnectionState::Failed
    );
    assert_eq!(controller.connection_snapshot().pending_operation, None);
}

#[test]
fn passive_position_is_fresh_owner_scoped_and_cannot_authorize_placement() {
    let controller_owner = crate::device::DeviceOwner::new(None);
    let controller = controller_owner.client();
    let (_, receiver) = controller.seed_guest_placement_owner_for_test();
    assert_eq!(
        controller.refresh_hardware_position(0),
        Err(Refused("connection_changed"))
    );
    controller.refresh_hardware_position(1).unwrap();
    assert_eq!(
        controller.refresh_frame_position(1).unwrap_err(),
        crate::device_error::DeviceError::Busy
    );
    let command = receiver._receiver.recv().unwrap();
    assert!(controller.hardware_position_complete(command.flight, Ok([40., 50.])));
    assert_eq!(
        controller.hardware_position_status().unwrap().xy,
        [40., 50.]
    );
    assert!(controller.frame_position_status().observation.is_none());
    assert!(controller.state.lock().retained_placement_record.is_none());
    controller
        .lock_state()
        .hardware_position
        .as_mut()
        .unwrap()
        .at = Instant::now() - crate::hardware_position::MAX_AGE;
    assert!(controller.hardware_position_status().is_none());
    controller.refresh_hardware_position(1).unwrap();
    let late = receiver._receiver.recv().unwrap();
    controller.disconnect().unwrap();
    assert!(!controller.hardware_position_complete(late.flight, Ok([60., 70.])));
    assert!(controller.hardware_position_status().is_none());
}

#[test]
fn frame_position_refresh_replaces_record_and_retains_failed_receipt() {
    use crate::frame_position::{FramePositionContext, FramePositionState};
    let controller_owner = crate::device::DeviceOwner::new(None);
    let controller = controller_owner.client();
    let (_binding, receiver) = controller.seed_guest_placement_owner_for_test();
    let pending = controller.refresh_frame_position(1).unwrap();
    assert_eq!(pending.state, FramePositionState::Pending);
    let first = receiver._receiver.recv().unwrap();
    let record = FramePositionRecord::from_reply(
        &serde_json::json!({"type":"response","transactionId":5,"code":0,
                "data":{"X":12.0,"Y":23.0}}),
        FramePositionContext {
            observation_id: "first".into(),
            observed_at_ms: 1,
            connection_epoch: 1,
            generation: first.flight.generation,
            owner_token: 1,
            started_at: Instant::now(),
        },
        Instant::now(),
    )
    .unwrap();
    assert!(controller.frame_position_complete(first.flight, Ok(record)));
    assert_eq!(
        controller.frame_position_status().state,
        FramePositionState::Available
    );
    let second = controller.refresh_frame_position(1).unwrap();
    assert_eq!(second.state, FramePositionState::Pending);
    assert!(second.observation.is_none());
    let second_command = receiver._receiver.recv().unwrap();
    assert!(!controller.frame_position_complete(
        first.flight,
        Err(PublicFailure::internal("late_completion")),
    ));
    assert_eq!(
        controller.frame_position_status().state,
        FramePositionState::Pending
    );
    assert!(!controller.frame_position_complete(
        second_command.flight,
        Err(PublicFailure::internal("invalid_position")),
    ));
    controller.owner_stopped(1);
    let failed = controller.frame_position_status();
    assert_eq!(failed.state, FramePositionState::Failed);
    assert_eq!(failed.last_error.unwrap().kind, "invalid_position");
    assert!(failed.observation.is_none());
}

#[test]
fn disconnected_frame_position_flight_cannot_publish_late_record() {
    use crate::frame_position::{FramePositionContext, FramePositionState};
    let controller_owner = crate::device::DeviceOwner::new(None);
    let controller = controller_owner.client();
    let (_binding, receiver) = controller.seed_guest_placement_owner_for_test();
    controller.refresh_frame_position(1).unwrap();
    let command = receiver._receiver.recv().unwrap();
    controller.disconnect().unwrap();
    let record = FramePositionRecord::from_reply(
        &serde_json::json!({"type":"response","transactionId":5,"code":0,
                "data":{"X":12.0,"Y":23.0}}),
        FramePositionContext {
            observation_id: "late".into(),
            observed_at_ms: 1,
            connection_epoch: 1,
            generation: command.flight.generation,
            owner_token: 1,
            started_at: Instant::now(),
        },
        Instant::now(),
    )
    .unwrap();
    assert!(!controller.frame_position_complete(command.flight, Ok(record)));
    assert!(controller.frame_position_status().observation.is_none());
    assert_ne!(
        controller.frame_position_status().state,
        FramePositionState::Available
    );
}

#[test]
fn closing_owner_rejects_attended_frame_config_authorization() {
    let (handle_owner, controller, candidate, receiver) =
        crate::session::SessionHandle::physical_frame_fixture_for_test();
    let handle = handle_owner.client();
    let review = handle
        .review_frame_physical_now("frame", 1, &"ab".repeat(32), frame_checks(), true)
        .unwrap();
    let token = review.withdrawal_token();
    handle
        .arm_reviewed_frame(review, Duration::from_secs(30))
        .unwrap();
    let summary = candidate.summary();
    handle
        .begin_frame("frame", &summary.document_id, summary.revision, 1)
        .unwrap();
    let command = receiver._receiver.recv().unwrap();
    let (_, _, FrameAuthority::Attended(permit)) = command.frame.unwrap() else {
        panic!("typed frame missing")
    };
    let authorize = || {
        permit.source.with_current_source(|| {
            controller.validate_attended_frame_config(command.flight, &candidate, &permit)
        })
    };
    assert!(controller.state.lock().retained_runtime.is_none());
    assert_eq!(authorize(), Ok(()));
    assert!(handle.withdraw_frame_review(&token));
    assert_eq!(authorize(), Err(Refused("local_frame_review_changed")));
    controller.state.lock().closing = true;
    assert_eq!(
        controller.validate_attended_frame_config(command.flight, &candidate, &permit),
        Err(Refused("stale_frame_authority"))
    );
}
#[test]
fn observed_simulator_frame_requires_exact_capability_and_live_source() {
    for mismatch in [true, false] {
        let (handle_owner, mut controller, candidate, receiver) =
            crate::session::SessionHandle::physical_frame_fixture_for_test();
        let handle = handle_owner.client();
        // No physical review or permit is created for simulator admission.
        let source = handle.frame_source_for_test();
        controller.synthetic_loopback = Some(SyntheticLoopbackCapability {
            address: "127.0.0.1:28900".parse().unwrap(),
            leaf_sha256: if mismatch { [0xcd; 32] } else { [0xab; 32] },
        });
        let summary = candidate.summary();
        let result = controller.begin_frame_checked(
            candidate.clone(),
            "frame",
            &summary.document_id,
            summary.revision,
            1,
            source,
        );
        if mismatch {
            assert_eq!(result.unwrap_err(), Refused("frame_not_qualified"));
            assert!(receiver._receiver.try_recv().is_err());
            continue;
        }
        result.unwrap();
        let public_position = controller.frame_position_status();
        assert_eq!(public_position.state, FramePositionState::Absent);
        assert!(public_position.observation.is_none());
        let command = receiver._receiver.recv().unwrap();
        let (_, _, FrameAuthority::SyntheticObserved(source)) = command.frame.unwrap() else {
            panic!("observed simulator authority required");
        };
        let authorize = || {
            source.with_current_source(|| {
                controller.validate_observed_frame_config(command.flight, &candidate)
            })
        };
        assert_eq!(authorize(), Ok(()));
        controller.state.lock().frame_position_record = None;
        assert_eq!(authorize(), Err(Refused("stale_frame_authority")));
        handle.add_rectangle(1., 1., 2., 2.).unwrap();
        assert_eq!(authorize(), Err(Refused("stale_frame_source")));
    }
}

fn frame_checks() -> crate::session::LocalPhysicalUploadChecks {
    crate::session::LocalPhysicalUploadChecks {
        unchanged_setup: true,
        attended: true,
        cover_and_key: true,
        baseplate_and_riser: true,
        extraction: true,
        stop_access: true,
    }
}
#[test]
fn frame_review_requires_original_current_idle_runtime_and_scoped_membership() {
    let (handle_owner, controller, _, receiver) =
        crate::session::SessionHandle::physical_frame_fixture_for_test();
    let handle = handle_owner.client();
    let old = handle
        .review_frame_physical_now("frame", 1, &"ab".repeat(32), frame_checks(), true)
        .unwrap();
    let old_token = old.withdrawal_token();
    let review = handle
        .review_frame_physical_now("frame", 1, &"ab".repeat(32), frame_checks(), true)
        .unwrap();
    assert!(!handle.withdraw_frame_review(&old_token));
    assert!(
        handle
            .arm_reviewed_frame(old, Duration::from_secs(30))
            .is_err()
    );
    controller.state.lock().retained_runtime = None;
    assert_eq!(
        handle
            .arm_reviewed_frame(review, Duration::from_secs(30))
            .unwrap_err()
            .code,
        "runtime_read_required"
    );
    controller.complete_idle_runtime_for_test(&receiver);
    let review = handle
        .review_frame_physical_now("frame", 1, &"ab".repeat(32), frame_checks(), true)
        .unwrap();
    // The published snapshot shares the record, so this edits a copy.
    Arc::make_mut(controller.state.lock().retained_runtime.as_mut().unwrap())
        .observed
        .wall_ms = u64::MAX;
    assert_eq!(
        handle
            .arm_reviewed_frame(review, Duration::from_secs(30))
            .unwrap_err()
            .code,
        "runtime_not_idle_or_expired"
    );
}

#[test]
fn bound_candidate_owner_and_time_are_checked_inside_admission_lock() {
    let (handle_owner, controller, candidate, _receiver) =
        crate::session::SessionHandle::physical_upload_fixture_for_test();
    let handle = handle_owner.client();
    let setup = candidate.placement().unwrap().clone();
    let owner = setup.owner;
    let context = candidate.summary().context;
    assert_eq!(
        controller
            .begin_upload(
                candidate.clone(),
                "candidate",
                "document",
                7,
                1,
                CompletionPolicy::Configure
            )
            .err(),
        Some(Refused("upload_not_qualified"))
    );
    arm_test_permit(&handle);
    {
        let mut state = controller.state.lock();
        state.owner.as_mut().unwrap().token = 2;
    }
    assert_eq!(
        controller
            .begin_upload(
                candidate.clone(),
                "candidate",
                "document",
                7,
                1,
                CompletionPolicy::Configure
            )
            .err(),
        Some(Refused("placement_owner_changed"))
    );
    assert!(controller.state.lock().attended_permit.is_some());
    {
        let mut state = controller.state.lock();
        state.owner.as_mut().unwrap().token = 1;
        state.generation += 1;
    }
    assert_eq!(
        controller
            .begin_upload(
                candidate.clone(),
                "candidate",
                "document",
                7,
                1,
                CompletionPolicy::Configure
            )
            .err(),
        Some(Refused("placement_owner_changed"))
    );
    assert!(controller.state.lock().attended_permit.is_some());
    controller.state.lock().generation -= 1;
    let short = Arc::new(crate::placement_setup::AdoptedPlacementSetup::for_test(
        "short",
        owner,
        Duration::from_millis(1),
    ));
    let expired = Arc::new(
        PreparedUpload::new("expired".into(), "document".into(), 7, context, b"G0X1Y1\n")
            .unwrap()
            .with_placement(short),
    );
    std::thread::sleep(Duration::from_millis(5));
    assert_eq!(
        controller.arm_attended_upload(
            &expired,
            1,
            CompletionPolicy::Configure,
            &setup.evidence_digest_hex(),
            Duration::from_secs(30)
        ),
        Err(Refused("typed_attended_review_required"))
    );
    assert_eq!(
        controller
            .begin_upload(
                expired,
                "expired",
                "document",
                7,
                1,
                CompletionPolicy::Configure
            )
            .err(),
        Some(Refused("placement_evidence_expired"))
    );
    assert!(controller.state.lock().attended_permit.is_some());
}

#[test]
fn placement_owner_binding_rejects_shutdown_retirement_reconnect_and_profile_change() {
    let controller_owner = crate::device::DeviceOwner::new(None);
    let controller = controller_owner.client();
    let (binding, _receiver) = controller.seed_guest_placement_owner_for_test();
    let association_record = crate::placement_setup::verified_record_for_test(1_000_000, 28900);
    assert!(
        controller
            .bind_placement_owner(association_record.association(), 1)
            .is_ok()
    );
    let mut state = controller.state.lock();
    assert_eq!(current_placement_owner(&state, binding), Ok(()));
    state.closing = true;
    assert_eq!(
        current_placement_owner(&state, binding),
        Err(Refused("placement_owner_changed"))
    );
    state.closing = false;
    state.retiring_owner = Some(1);
    assert_eq!(
        current_placement_owner(&state, binding),
        Err(Refused("placement_owner_changed"))
    );
    state.retiring_owner = None;
    state.connection.state = ConnectionState::Disconnecting;
    assert_eq!(
        current_placement_owner(&state, binding),
        Err(Refused("placement_owner_changed"))
    );
    state.connection.state = ConnectionState::Connected;
    state.connection.epoch += 1;
    state.owner.as_mut().unwrap().token += 1;
    assert_eq!(
        current_placement_owner(&state, binding),
        Err(Refused("placement_owner_changed"))
    );
    state.connection.epoch -= 1;
    state.owner.as_mut().unwrap().token -= 1;
    state.generation += 1;
    assert_eq!(
        current_placement_owner(&state, binding),
        Err(Refused("placement_owner_changed"))
    );
    state.generation -= 1;
    Arc::get_mut(state.profile.as_mut().unwrap()).unwrap().mode = ProfileMode::Private;
    assert_eq!(
        current_placement_owner(&state, binding),
        Err(Refused("placement_owner_changed"))
    );
    drop(state);
    assert!(
        controller
            .bind_placement_owner(association_record.association(), 1)
            .is_err()
    );
}

#[test]
fn same_guest_reconfiguration_and_new_owner_do_not_revive_old_binding() {
    let controller_owner = crate::device::DeviceOwner::new(None);
    let controller = controller_owner.client();
    let (old, _receiver) = controller.seed_guest_placement_owner_for_test();
    controller.disconnect().unwrap();
    assert_eq!(
        current_placement_owner(&controller.state.lock(), old),
        Err(Refused("placement_owner_changed"))
    );
    controller.owner_stopped(1);
    let epoch = controller.connection_snapshot().epoch;
    let configured = controller
        .configure_guest(
            GuestProfileSetup {
                ip: "127.0.0.1".parse().unwrap(),
                port: 28900,
                leaf_sha256: "ab".repeat(32),
                timezone: "UTC".into(),
                expected_identity: ExpectedIdentity {
                    machine_type: "M1 Ultra".into(),
                    laser_power: 20.0,
                    firmware: Some("v1".into()),
                },
            },
            epoch,
        )
        .unwrap();
    let (sender, _new_receiver) = mpsc::sync_channel(1);
    {
        let mut state = controller.state.lock();
        state.connection.state = ConnectionState::Connected;
        state.connection.epoch = configured.epoch + 1;
        state.plant_owner(2, sender);
        assert_eq!(
            current_placement_owner(&state, old),
            Err(Refused("placement_owner_changed"))
        );
        let current = PlacementOwnerBinding {
            generation: state.generation,
            owner_token: 2,
            epoch: state.connection.epoch,
        };
        assert_eq!(current_placement_owner(&state, current), Ok(()));
    }
}

fn upload_candidate() -> Arc<PreparedUpload> {
    Arc::new(
        PreparedUpload::new(
            "candidate".into(),
            "document".into(),
            7,
            crate::job::PlanarJobContext {
                profile: crate::job::PlanarSetupProfile::M1Ultra20WNeutralOffline,
                material_category: crate::job::MaterialCategory::Wood,
                translation: crate::score::PlanarTranslation::document_coordinates(),
                manual_distance_mm: Some(10.0),
            },
            b"G0X1Y2\n",
        )
        .unwrap(),
    )
}

#[test]
fn upload_retention_requires_current_settled_simulator_processing() {
    use crate::transport::upload_session::{ProcessingSnapshot, UploadSessionError};
    use crate::upload::{UploadLimits, UploadOutcome, UploadPhase, new_upload};
    for scenario in [
        "complete",
        "stop",
        "unknown",
        "error",
        "no-session",
        "stale",
        "wrong-identity",
        "wrong-processing-epoch",
        "physical",
        "generation",
        "owner",
        "disconnect",
        "closing",
    ] {
        let mut guest = profile();
        guest.mode = ProfileMode::Guest;
        guest.user_id = "mk-guest".into();
        guest.user_key = "bWFrZWJsb2NrLXh0b29s".into();
        guest.expected_identity = Some(ExpectedIdentity {
            machine_type: "M1 Ultra".into(),
            laser_power: 20.0,
            firmware: None,
        });
        let cap = SyntheticLoopbackCapability {
            address: SocketAddr::new(guest.ip, guest.port),
            leaf_sha256: guest.pin().unwrap(),
        };
        let controller_owner =
            crate::device::DeviceOwner::new_with_synthetic_loopback(Some(guest), cap);
        let controller = controller_owner.client();
        let receiver = seed_connected(&controller);
        let candidate = upload_candidate();
        let accepted = controller
            .begin_upload(
                candidate.clone(),
                "candidate",
                "document",
                7,
                1,
                CompletionPolicy::SimulatedCut,
            )
            .unwrap();
        let command = receiver.try_recv().unwrap();
        let flight = command.flight;
        let mut progress = new_upload(
            candidate.archive(),
            UploadIdentity {
                attempt: accepted.attempt_id,
                connection_epoch: 1,
                channel: 1,
            },
            UploadLimits::default(),
        )
        .unwrap()
        .snapshot();
        progress.phase = UploadPhase::Configured;
        progress.outcome = Some(UploadOutcome::Configured);
        progress.config_observed = true;
        if scenario == "wrong-identity" {
            progress.identity.attempt += 1;
        }
        {
            let mut state = controller.state.lock();
            state.upload_control = Some(UploadControl::with_processing_for_test(
                ProcessingSnapshot {
                    attempt_id: accepted.attempt_id,
                    connection_epoch: if scenario == "wrong-processing-epoch" {
                        2
                    } else {
                        1
                    },
                    state: match scenario {
                        "stop" => "stopped",
                        "unknown" => "interrupted",
                        _ => "finished",
                    }
                    .into(),
                    raw_mode: None,
                    raw_sub_mode: None,
                    command_acknowledged: None,
                    command: None,
                    error: None,
                    simulated: true,
                    elapsed: None,
                },
            ));
            match scenario {
                "physical" => state.profile = None,
                "generation" => state.generation += 1,
                "owner" => state.owner.as_mut().unwrap().token += 1,
                "disconnect" => {
                    state.connection.epoch += 1;
                    state.connection.state = ConnectionState::Disconnected;
                }
                "closing" => state.closing = true,
                _ => (),
            }
        }
        let callback = if scenario == "stale" {
            InFlight {
                attempt_id: flight.attempt_id + 1,
                ..flight
            }
        } else {
            flight
        };
        let result = if scenario == "error" {
            Err(UploadSessionError::Protocol)
        } else {
            Ok(progress)
        };
        assert_eq!(
            controller.upload_finished_inner(callback, result, scenario != "no-session"),
            matches!(scenario, "complete" | "stop"),
            "{scenario}"
        );
        let state = controller.state.lock();
        if matches!(scenario, "complete" | "stop") {
            assert_eq!(state.connection.state, ConnectionState::Connected);
            assert!(state.in_flight.is_none());
            assert!(state.retiring_owner.is_none());
            assert!(!state.owner.as_ref().unwrap().interrupt.is_cancelled());
            drop(state);
            let repeated = controller
                .begin_upload(
                    candidate,
                    "candidate",
                    "document",
                    7,
                    1,
                    CompletionPolicy::SimulatedCut,
                )
                .unwrap();
            assert!(repeated.attempt_id > accepted.attempt_id);
            assert_eq!(
                receiver.try_recv().unwrap().flight.owner_token,
                flight.owner_token
            );
        } else if matches!(scenario, "stale" | "disconnect") {
            assert_eq!(state.in_flight, Some(flight));
            assert!(!state.owner.as_ref().unwrap().interrupt.is_cancelled());
        } else {
            assert_eq!(
                state.connection.state,
                ConnectionState::Disconnecting,
                "{scenario}"
            );
            assert!(
                state.owner.as_ref().unwrap().interrupt.is_cancelled(),
                "{scenario}"
            );
        }
    }
}

#[test]
fn physical_preflight_refusal_keeps_owner_without_processing_success() {
    use crate::transport::upload_session::UploadSessionError;
    for scenario in ["refused", "cancelled", "ambiguous", "sent", "owner_changed"] {
        let mut guest = profile();
        guest.mode = ProfileMode::Guest;
        guest.user_id = "mk-guest".into();
        guest.user_key = "bWFrZWJsb2NrLXh0b29s".into();
        guest.expected_identity = Some(ExpectedIdentity {
            machine_type: "M1 Ultra".into(),
            laser_power: 20.0,
            firmware: None,
        });
        let cap = SyntheticLoopbackCapability {
            address: SocketAddr::new(guest.ip, guest.port),
            leaf_sha256: guest.pin().unwrap(),
        };
        let controller_owner =
            crate::device::DeviceOwner::new_with_synthetic_loopback(Some(guest), cap);
        let mut controller = controller_owner.client();
        let receiver = seed_connected(&controller);
        let candidate = upload_candidate();
        let accepted = controller
            .begin_upload(
                candidate.clone(),
                "candidate",
                "document",
                7,
                1,
                CompletionPolicy::SimulatedCut,
            )
            .unwrap();
        let command = receiver.try_recv().unwrap();
        let flight = command.flight;
        controller.synthetic_loopback = None;
        {
            let mut state = controller.state.lock();
            let attempt = state.upload.as_mut().unwrap();
            attempt.completion_policy = CompletionPolicy::PhysicalProcess;
            if scenario == "sent" {
                attempt.sent_bytes = 1;
            }
            if scenario == "owner_changed" {
                state.owner.as_mut().unwrap().token += 1;
            }
        }
        let error = match scenario {
            "cancelled" => UploadSessionError::Cancelled,
            "ambiguous" => UploadSessionError::Transport,
            _ => UploadSessionError::PreflightRefused("interlock_not_ready"),
        };
        let kept = controller.upload_finished_inner(flight, Err(error), true);
        assert_eq!(kept, matches!(scenario, "refused" | "cancelled"));
        let state = controller.state.lock();
        let attempt = state.upload.as_ref().unwrap();
        assert_eq!(attempt.covered_bytes, 0);
        if kept {
            assert_eq!(attempt.sent_bytes, 0);
            assert_eq!(state.connection.epoch, 1);
            assert_eq!(state.connection.state, ConnectionState::Connected);
            assert!(!state.owner.as_ref().unwrap().interrupt.is_cancelled());
            assert!(
                state
                    .processing_control
                    .as_ref()
                    .unwrap()
                    .processing_snapshot()
                    .is_none()
            );
            assert!(matches!(
                attempt.phase,
                UploadAttemptPhase::Failed | UploadAttemptPhase::Cancelled
            ));
        } else {
            assert_eq!(state.connection.state, ConnectionState::Disconnecting);
        }
        assert_eq!(attempt.attempt_id, accepted.attempt_id);
    }
}

#[test]
fn upload_admission_requires_bound_startup_capability_and_epoch() {
    let candidate = upload_candidate();
    let ordinary_owner = crate::device::DeviceOwner::new(Some(profile()));
    let ordinary = ordinary_owner.client();
    let _ordinary_receiver = seed_connected(&ordinary);
    assert_eq!(
        ordinary
            .begin_upload(
                candidate.clone(),
                "candidate",
                "document",
                7,
                1,
                CompletionPolicy::TransferOnly
            )
            .unwrap_err(),
        Refused("upload_not_qualified")
    );

    let mut guest = profile();
    guest.mode = ProfileMode::Guest;
    guest.user_id = "mk-guest".into();
    guest.user_key = "bWFrZWJsb2NrLXh0b29s".into();
    guest.expected_identity = Some(ExpectedIdentity {
        machine_type: "M1 Ultra".into(),
        laser_power: 20.0,
        firmware: None,
    });
    let cap = SyntheticLoopbackCapability {
        address: SocketAddr::new(guest.ip, guest.port),
        leaf_sha256: guest.pin().unwrap(),
    };
    let mut wrong_guest = profile();
    wrong_guest.mode = ProfileMode::Guest;
    wrong_guest.expected_identity = guest.expected_identity.clone();
    let wrong_owner = crate::device::DeviceOwner::new_with_synthetic_loopback(
        Some(wrong_guest),
        SyntheticLoopbackCapability {
            leaf_sha256: [0x55; 32],
            ..cap
        },
    );
    let wrong = wrong_owner.client();
    let _wrong_receiver = seed_connected(&wrong);
    assert_eq!(
        wrong
            .begin_upload(
                candidate.clone(),
                "candidate",
                "document",
                7,
                1,
                CompletionPolicy::TransferOnly
            )
            .unwrap_err(),
        Refused("upload_not_qualified")
    );
    let controller_owner =
        crate::device::DeviceOwner::new_with_synthetic_loopback(Some(guest), cap);
    let controller = controller_owner.client();
    let receiver = seed_connected(&controller);
    assert_eq!(
        controller
            .begin_upload(
                candidate.clone(),
                "wrong",
                "document",
                7,
                1,
                CompletionPolicy::TransferOnly
            )
            .unwrap_err(),
        Refused("stale_upload_candidate")
    );
    assert_eq!(
        controller
            .begin_upload(
                candidate.clone(),
                "candidate",
                "document",
                7,
                2,
                CompletionPolicy::TransferOnly
            )
            .unwrap_err(),
        Refused("connection_changed")
    );
    let accepted = controller
        .begin_upload(
            candidate.clone(),
            "candidate",
            "document",
            7,
            1,
            CompletionPolicy::TransferOnly,
        )
        .unwrap();
    assert_eq!(accepted.phase, UploadAttemptPhase::Queued);
    assert_eq!(
        accepted.candidate.archive_sha256,
        candidate.summary().archive_sha256
    );
    assert_eq!(
        controller
            .begin_upload(
                candidate,
                "candidate",
                "document",
                7,
                1,
                CompletionPolicy::TransferOnly
            )
            .unwrap_err(),
        crate::device_error::DeviceError::Busy
    );
    let command = receiver.try_recv().unwrap();
    assert!(command.upload.is_some());
    let cancelled = controller.cancel_upload(accepted.attempt_id, 1).unwrap();
    assert_eq!(cancelled.phase, UploadAttemptPhase::Cancelled);
    assert_eq!(
        controller
            .cancel_upload(accepted.attempt_id, 2)
            .unwrap_err(),
        Refused("upload_changed")
    );
    controller.upload_finished(
        command.flight,
        Err(crate::transport::upload_session::UploadSessionError::Cancelled),
    );
    assert_eq!(
        controller.upload_status().unwrap().outcome,
        Some(UploadAttemptOutcome::CancelledBeforeSend)
    );
}

#[test]
fn retained_runtime_authority_requires_successful_current_idle_owner_completion() {
    for case in [
        "idle",
        "nonidle",
        "identity",
        "malformed",
        "new_owner",
        "new_generation",
        "disconnect",
    ] {
        let controller_owner = crate::device::DeviceOwner::new(None);
        let controller = controller_owner.client();
        let (_, receiver) = controller.seed_guest_placement_owner_for_test();
        controller
            .start_connected_read(PendingOperation::Runtime, Some(1))
            .unwrap();
        let command = receiver._receiver.recv().unwrap();
        let mut identity = public_identity();
        identity.machine_type = Some("M1 Ultra".into());
        let mut runtime = public_runtime();
        match case {
            "nonidle" => runtime.mode = Some("P_WORK".into()),
            "identity" => identity.firmware = Some("another".into()),
            "new_owner" => controller.state.lock().owner.as_mut().unwrap().token += 1,
            "new_generation" => controller.state.lock().generation += 1,
            "disconnect" => {
                controller.disconnect().unwrap();
            }
            _ => {}
        }
        let result = if case == "malformed" {
            Err(PublicFailure::internal("invalid_response"))
        } else {
            Ok(ReadOutcome::Runtime(identity, runtime))
        };
        controller.connected_read_complete(command.flight, result);
        assert_eq!(
            controller.state.lock().retained_runtime.is_some(),
            case == "idle",
            "{case}"
        );
        if case == "idle" {
            controller
                .start_connected_read(PendingOperation::Runtime, Some(1))
                .unwrap();
            assert!(controller.state.lock().retained_runtime.is_none());
            let newer = receiver._receiver.recv().unwrap();
            assert!(!controller.connected_read_complete(
                command.flight,
                Ok(ReadOutcome::Runtime(public_identity(), public_runtime()))
            ));
            controller
                .connected_read_complete(newer.flight, Err(PublicFailure::internal("timeout")));
            assert!(controller.state.lock().retained_runtime.is_none());
        }
        controller.release_fakes_for_test();
    }
}

#[test]
fn preparation_priority_drains_runtime_telemetry_and_holds_off_new_polls() {
    let controller_owner = crate::device::DeviceOwner::new(None);
    let controller = controller_owner.client();
    let (_, receiver) = controller.seed_guest_placement_owner_for_test();
    // The poll loop's runtime refresh is in flight when Process is clicked.
    controller.refresh_runtime_connected(1).unwrap();
    let telemetry = receiver._receiver.recv().unwrap();
    let priority = controller.prioritize_preparation_reads(1).unwrap();
    assert_eq!(
        controller.prioritize_preparation_reads(1).err(),
        Some(crate::device_error::DeviceError::Busy)
    );
    controller.connected_read_complete(
        telemetry.flight,
        Ok(ReadOutcome::Runtime(public_identity(), public_runtime())),
    );
    // A fresh poll cannot jump ahead of the preparation's own reads.
    assert_eq!(
        controller.refresh_runtime_connected(1),
        Err(DeviceError::Busy)
    );
    drop(priority);
    controller.refresh_runtime_connected(1).unwrap();
    let telemetry = receiver._receiver.recv().unwrap();
    controller.connected_read_complete(
        telemetry.flight,
        Ok(ReadOutcome::Runtime(public_identity(), public_runtime())),
    );

    // Other device work still refuses preparation.
    controller.refresh_connected(1).unwrap();
    assert_eq!(
        controller.prioritize_preparation_reads(1).err(),
        Some(crate::device_error::DeviceError::Busy)
    );
    let identity = receiver._receiver.recv().unwrap();
    controller.connected_read_complete(
        identity.flight,
        Ok(ReadOutcome::Identity(public_identity())),
    );
    // The preparation's own settings read is still admitted.
    let _priority = controller.prioritize_preparation_reads(1).unwrap();
    controller.begin_preparation_settings_read(1).unwrap();
}

#[test]
fn retained_runtime_clock_checks_preserve_original_deadline_and_refuse_rollback() {
    let controller_owner = crate::device::DeviceOwner::new(None);
    let controller = controller_owner.client();
    let (_, receiver) = controller.seed_guest_placement_owner_for_test();
    controller.complete_idle_runtime_for_test(&receiver);
    let record = controller.state.lock().retained_runtime.clone().unwrap();
    let clock = record.observed;
    // Completing the read publishes the admission the review is read from.
    let admission = controller.published().runtime_admission.clone();
    let summary = runtime_admission_summary(
        admission.as_ref(),
        Ok(PlacementClock::at(
            clock.wall_ms + 59_000,
            clock.monotonic + Duration::from_secs(59),
        )),
    )
    .unwrap();
    assert_eq!(summary.admission_at_ms, clock.wall_ms);
    assert_eq!(summary.remaining_ms, Some(1_000));
    assert!(summary.fresh && summary.current_binding);
    let expired = runtime_admission_summary(
        admission.as_ref(),
        Ok(PlacementClock::at(
            clock.wall_ms + 1,
            clock.monotonic + Duration::from_secs(60),
        )),
    )
    .unwrap();
    assert!(!expired.fresh);
    assert_eq!(expired.remaining_ms, None);
    let rollback = runtime_admission_summary(
        admission.as_ref(),
        Ok(PlacementClock::at(clock.wall_ms - 1, clock.monotonic)),
    )
    .unwrap();
    assert_eq!(rollback.age_ms, None);
    assert!(!rollback.fresh);
    assert_eq!(rollback.remaining_ms, None);
    assert!(record.fresh_at(PlacementClock::at(
        clock.wall_ms + 59_999,
        clock.monotonic + Duration::from_millis(59_999)
    )));
    for now in [
        PlacementClock::at(clock.wall_ms + 60_000, clock.monotonic),
        PlacementClock::at(clock.wall_ms + 1, clock.monotonic + Duration::from_secs(60)),
        PlacementClock::at(clock.wall_ms - 1, clock.monotonic),
        PlacementClock::at(clock.wall_ms, clock.monotonic - Duration::from_millis(1)),
    ] {
        assert!(!record.fresh_at(now));
    }
    controller.disconnect().unwrap();
    assert!(controller.state.lock().retained_runtime.is_none());
}

#[test]
fn consumed_upload_proof_survives_slot_clear_but_rechecks_source_and_withdrawal() {
    let (handle_owner, controller, candidate, receiver) =
        crate::session::SessionHandle::physical_upload_fixture_for_test();
    let handle = handle_owner.client();
    let review = handle
        .review_upload_accessories_now(
            "candidate",
            1,
            crate::job::PlanarAccessories::neutral(),
            crate::session::LocalPhysicalUploadChecks {
                unchanged_setup: true,
                attended: true,
                cover_and_key: true,
                baseplate_and_riser: true,
                extraction: true,
                stop_access: true,
            },
        )
        .unwrap();
    let token = review.withdrawal_token();
    handle
        .arm_reviewed_upload(review, Duration::from_secs(30))
        .unwrap();
    handle
        .begin_upload("candidate", "document", 7, 1, CompletionPolicy::Configure)
        .unwrap();
    assert!(handle.job().upload_review_is_current(&token));
    assert_eq!(
        handle.runtime_admission_review().unwrap_err(),
        Refused("runtime_read_required")
    );
    let command = receiver._receiver.recv().unwrap();
    let (_, _, _, UploadAuthority::Attended(permit)) = command.upload.unwrap() else {
        panic!("typed authority missing");
    };
    assert!(controller.state.lock().retained_runtime.is_none());
    assert!(
        permit
            .source
            .with_current_source(|| controller.validate_consumed_upload(
                command.flight,
                &candidate,
                &permit
            ))
            .is_ok()
    );
    assert!(handle.withdraw_upload_review(&token));
    assert_eq!(
        permit
            .source
            .with_current_source(|| controller.validate_consumed_upload(
                command.flight,
                &candidate,
                &permit
            )),
        Err(Refused("local_upload_review_changed"))
    );
}

fn arm_test_permit(handle: &crate::session::SessionHandle) {
    let review = handle
        .review_upload_accessories_now(
            "candidate",
            1,
            crate::job::PlanarAccessories::neutral(),
            crate::session::LocalPhysicalUploadChecks {
                unchanged_setup: true,
                attended: true,
                cover_and_key: true,
                baseplate_and_riser: true,
                extraction: true,
                stop_access: true,
            },
        )
        .unwrap();
    handle
        .arm_reviewed_upload(review, Duration::from_secs(300))
        .unwrap();
}
fn begin_test_attended(
    controller: &DeviceService,
    candidate: Arc<PreparedUpload>,
    revision: u64,
    policy: CompletionPolicy,
) -> Result<UploadAttemptSnapshot, DeviceError> {
    let id = controller
        .state
        .lock()
        .attended_permit
        .as_ref()
        .map(|permit| permit.source.review_id.clone());
    controller.begin_upload_with_review(
        candidate,
        "candidate",
        "document",
        revision,
        1,
        policy,
        id.as_deref(),
        None,
    )
}

#[test]
fn attended_permit_is_exact_one_use_and_replay_does_not_fall_back_to_synthetic() {
    let (handle_owner, mut controller, candidate, receiver) =
        crate::session::SessionHandle::physical_upload_fixture_for_test();
    let handle = handle_owner.client();
    let receiver = receiver._receiver;
    assert_eq!(
        begin_test_attended(
            &controller,
            candidate.clone(),
            7,
            CompletionPolicy::Configure
        )
        .unwrap_err(),
        Refused("upload_not_qualified")
    );
    let cap = {
        let state = controller.state.lock();
        let profile = state.profile.as_ref().unwrap();
        SyntheticLoopbackCapability {
            address: SocketAddr::new(profile.ip, profile.port),
            leaf_sha256: profile.pin().unwrap(),
        }
    };
    controller.synthetic_loopback = Some(cap);
    assert_eq!(
        controller.arm_attended_upload(
            &candidate,
            1,
            CompletionPolicy::Configure,
            "abc",
            Duration::from_secs(1)
        ),
        Err(Refused("typed_attended_review_required"))
    );
    assert_eq!(
        controller.arm_attended_upload(
            &candidate,
            1,
            CompletionPolicy::Configure,
            &"a".repeat(64),
            Duration::from_secs(301)
        ),
        Err(Refused("typed_attended_review_required"))
    );
    arm_test_permit(&handle);
    assert_eq!(
        begin_test_attended(
            &controller,
            candidate.clone(),
            7,
            CompletionPolicy::TransferOnly
        )
        .unwrap_err(),
        Refused("upload_not_qualified")
    );
    assert_eq!(
        begin_test_attended(
            &controller,
            candidate.clone(),
            8,
            CompletionPolicy::Configure
        )
        .unwrap_err(),
        Refused("stale_upload_candidate")
    );
    let snapshot = begin_test_attended(
        &controller,
        candidate.clone(),
        7,
        CompletionPolicy::Configure,
    )
    .unwrap();
    let command = receiver.try_recv().unwrap();
    assert!(matches!(
        command
            .upload
            .as_ref()
            .map(|(_, _, _, authority)| authority),
        Some(UploadAuthority::Attended(_))
    ));
    assert!(controller.state.lock().attended_permit.is_none());
    controller.upload_finished(
        command.flight,
        Err(crate::transport::upload_session::UploadSessionError::Admission),
    );
    assert_eq!(
        controller.upload_status().unwrap().attempt_id,
        snapshot.attempt_id
    );
    assert_eq!(
        begin_test_attended(
            &controller,
            candidate.clone(),
            7,
            CompletionPolicy::Configure
        )
        .unwrap_err(),
        Refused("connection_changed")
    );
}

#[test]
fn attended_permit_rejects_changed_bindings_and_expiry_before_admission() {
    let (handle_owner, controller, candidate, _receiver) =
        crate::session::SessionHandle::physical_upload_fixture_for_test();
    let handle = handle_owner.client();
    for variant in 0..13 {
        arm_test_permit(&handle);
        {
            let mut state = controller.state.lock();
            let permit = state.attended_permit.as_mut().unwrap();
            match variant {
                0 => permit.expires_at = Instant::now(),
                1 => permit.connection_epoch += 1,
                2 => permit.generation += 1,
                3 => permit.owner_token += 1,
                4 => permit.address.set_port(permit.address.port() + 1),
                5 => permit.leaf_sha256[0] ^= 1,
                6 => permit.expected_identity.machine_type.push('x'),
                7 => permit.candidate.candidate_id.push('x'),
                8 => permit.candidate.context.manual_distance_mm = Some(11.0),
                9 => permit.candidate.archive_sha256.replace_range(..1, "b"),
                10 => permit.candidate.document_id.push('x'),
                11 => permit.candidate.revision += 1,
                12 => permit.candidate.gcode_sha256.replace_range(..1, "z"),
                _ => unreachable!(),
            }
        }
        assert_eq!(
            begin_test_attended(
                &controller,
                candidate.clone(),
                7,
                CompletionPolicy::Configure
            )
            .unwrap_err(),
            Refused("upload_not_qualified"),
            "variant {variant}"
        );
        assert!(controller.state.lock().in_flight.is_none());
    }
}

#[test]
fn disconnect_replaces_terminal_progress_with_unknown_and_rejects_late_completion() {
    let controller_owner = crate::device::DeviceOwner::new(Some(profile()));
    let controller = controller_owner.client();
    let _receiver = seed_connected(&controller);
    let flight = InFlight {
        kind: PendingOperation::Upload,
        generation: 0,
        attempt_id: 2,
        owner_token: Some(1),
        epoch: 1,
    };
    {
        let mut state = controller.state.lock();
        state.in_flight = Some(flight);
        let mut snapshot = UploadAttemptSnapshot::queued(
            2,
            1,
            upload_candidate().summary(),
            CompletionPolicy::Configure,
        );
        // A reducer terminal publication can precede the worker's final
        // acknowledgement. Disconnect invalidates that pending flight.
        snapshot.phase = UploadAttemptPhase::Configured;
        snapshot.outcome = Some(UploadAttemptOutcome::Configured);
        state.upload = Some(snapshot);
        state.upload_control = Some(UploadControl::new());
    }
    controller.disconnect().unwrap();
    let uncertain = controller.upload_status().unwrap();
    assert_eq!(uncertain.phase, UploadAttemptPhase::RemoteOutcomeUnknown);
    assert_eq!(
        uncertain.outcome,
        Some(UploadAttemptOutcome::RemoteOutcomeUnknown)
    );
    controller.upload_finished(
        flight,
        Err(crate::transport::upload_session::UploadSessionError::Admission),
    );
    controller.owner_stopped(1);
    assert_eq!(controller.upload_status().unwrap(), uncertain);
}

#[test]
fn queued_attended_begin_retirement_keeps_bound_receipt() {
    for connection_lost in [false, true] {
        let (handle_owner, controller, candidate, receiver) =
            crate::session::SessionHandle::physical_upload_fixture_for_test();
        let handle = handle_owner.client();
        let receiver = receiver._receiver;
        let review = handle
            .review_upload_accessories_now(
                "candidate",
                1,
                crate::job::PlanarAccessories::neutral(),
                crate::session::LocalPhysicalUploadChecks {
                    unchanged_setup: true,
                    attended: true,
                    cover_and_key: true,
                    baseplate_and_riser: true,
                    extraction: true,
                    stop_access: true,
                },
            )
            .unwrap();
        let receipt = handle
            .arm_reviewed_upload_with_capture(review, Duration::from_secs(30))
            .unwrap();
        let admitted =
            begin_test_attended(&controller, candidate, 7, CompletionPolicy::Configure).unwrap();
        assert_eq!(admitted.phase, UploadAttemptPhase::Queued);
        if connection_lost {
            controller.connection_lost(1, PublicFailure::internal("peer_closed"));
        } else {
            controller.disconnect().unwrap();
        }
        assert_eq!(
            controller.upload_status().unwrap().outcome,
            Some(UploadAttemptOutcome::CancelledBeforeSend)
        );
        let capture = DeviceService::take_queued_capture(&receiver);
        assert!(capture.is_some());
        controller.owner_stopped(1);
        controller.publish_retired_capture(capture);
        let report = receipt.wait_timeout(Duration::from_secs(1)).unwrap();
        assert_eq!(report.attempt_id, Some(admitted.attempt_id));
        assert_eq!(report.connection_epoch, admitted.connection_epoch);
        assert_eq!(
            report.transport_result.as_deref(),
            Some("CancelledBeforeDequeue")
        );
        assert_eq!(report.outcome.as_deref(), Some("CancelledBeforeSend"));
        assert!(report.owner_retired);
        assert!(report.records.is_empty());
    }
}

fn observed_settings() -> crate::device_settings::DeviceSettings {
    crate::device_settings::project_device_settings(Some(
        &serde_json::json!({"airassistCut":3,"airassistGrave":2,"beepEnable":true}),
    ))
}
#[test]
fn settings_edits_validate_and_reserve_the_connected_owner() {
    use crate::device_settings::{DeviceSettingEdit, SettingsWriteOutcome};
    let controller_owner = crate::device::DeviceOwner::new(Some(profile()));
    let controller = controller_owner.client();
    let receiver = seed_connected(&controller);
    let epoch = controller.connection_snapshot().epoch;
    assert_eq!(
        controller.set_device_setting_connected(epoch, DeviceSettingEdit::CutLevel(5)),
        Err(Refused("invalid_device_setting"))
    );
    assert_eq!(
        controller.set_device_setting_connected(epoch + 1, DeviceSettingEdit::CutLevel(2)),
        Err(Refused("connection_changed"))
    );
    assert!(receiver.try_recv().is_err());
    let pending = controller
        .set_device_setting_connected(epoch, DeviceSettingEdit::CutLevel(2))
        .unwrap();
    assert_eq!(
        pending.last_edit.unwrap().outcome,
        SettingsWriteOutcome::Pending
    );
    assert_eq!(
        controller.refresh_settings_connected(epoch),
        Err(DeviceError::Busy)
    );
    assert_eq!(
        controller.set_device_setting_connected(epoch, DeviceSettingEdit::EngraveLevel(3)),
        Err(DeviceError::Busy)
    );
    let command = receiver.try_recv().unwrap();
    assert_eq!(command.settings_edit, Some(DeviceSettingEdit::CutLevel(2)));
    assert!(controller.connected_read_complete_with_edit(
        command.flight,
        Ok(ReadOutcome::Settings(observed_settings(), None)),
        Some(SettingsWriteOutcome::Mismatch)
    ));
    let snapshot = controller.settings_snapshot();
    assert_eq!(
        snapshot.last_edit.unwrap().outcome,
        SettingsWriteOutcome::Mismatch
    );
    assert_eq!(snapshot.last_success.unwrap().settings, observed_settings());
    assert!(controller.state.lock().retained_runtime.is_none());
}

#[test]
fn settings_edit_failures_preserve_known_outcome_and_reject_late_completion() {
    use crate::device_settings::{DeviceSettingEdit, SettingsWriteOutcome};
    for outcome in [
        SettingsWriteOutcome::NotSent,
        SettingsWriteOutcome::Rejected,
        SettingsWriteOutcome::Unconfirmed,
        SettingsWriteOutcome::Acknowledged,
    ] {
        let controller_owner = crate::device::DeviceOwner::new(Some(profile()));
        let controller = controller_owner.client();
        let receiver = seed_connected(&controller);
        let epoch = controller.connection_snapshot().epoch;
        controller
            .set_device_setting_connected(epoch, DeviceSettingEdit::PurifierTimeout(45))
            .unwrap();
        let command = receiver.try_recv().unwrap();
        assert!(!controller.connected_read_complete_with_edit(
            command.flight,
            Err(PublicFailure::internal("settings_failed")),
            Some(outcome)
        ));
        let failed = controller.settings_snapshot();
        assert_eq!(failed.last_edit.as_ref().unwrap().outcome, outcome);
        assert!(failed.last_success.is_none());
        assert!(!controller.connected_read_complete_with_edit(
            command.flight,
            Ok(ReadOutcome::Settings(observed_settings(), None)),
            Some(SettingsWriteOutcome::Confirmed)
        ));
        assert_eq!(controller.settings_snapshot(), failed);
        assert_eq!(
            controller.set_device_setting_connected(epoch, DeviceSettingEdit::PurifierTimeout(45)),
            Err(Refused("connection_changed"))
        );
    }
}

#[test]
fn settings_edit_connection_loss_never_claims_rollback() {
    use crate::device_settings::{DeviceSettingEdit, SettingsWriteOutcome};
    let controller_owner = crate::device::DeviceOwner::new(Some(profile()));
    let controller = controller_owner.client();
    let receiver = seed_connected(&controller);
    let epoch = controller.connection_snapshot().epoch;
    controller
        .set_device_setting_connected(epoch, DeviceSettingEdit::CutLevel(2))
        .unwrap();
    let command = receiver.try_recv().unwrap();
    controller.connection_lost(
        command.flight.owner_token.unwrap(),
        PublicFailure::internal("lost"),
    );
    assert_eq!(
        controller.settings_snapshot().last_edit.unwrap().outcome,
        SettingsWriteOutcome::Unconfirmed
    );
    assert!(!controller.connected_read_complete_with_edit(
        command.flight,
        Ok(ReadOutcome::Settings(observed_settings(), None)),
        Some(SettingsWriteOutcome::Confirmed)
    ));
}

#[test]
fn settings_owner_read_is_current_epoch_and_never_grants_runtime_authority() {
    let controller_owner = crate::device::DeviceOwner::new(Some(profile()));
    let controller = controller_owner.client();
    let receiver = seed_connected(&controller);
    let epoch = controller.connection_snapshot().epoch;
    let runtime = controller.runtime_snapshot();
    let identity = controller.snapshot();
    assert_eq!(
        controller.refresh_settings_connected(epoch + 1),
        Err(Refused("connection_changed"))
    );
    assert!(receiver.try_recv().is_err());
    let pending = controller.refresh_settings_connected(epoch).unwrap();
    assert_eq!(pending.state, IdentityState::Pending);
    assert_eq!(pending.connection_epoch, epoch);
    assert_eq!(pending.pending_operation, Some(PendingOperation::Settings));
    assert_eq!(
        controller.refresh_runtime_connected(epoch),
        Err(DeviceError::Busy)
    );
    assert_eq!(
        controller.refresh_settings_connected(epoch),
        Err(DeviceError::Busy)
    );
    let command = receiver.try_recv().unwrap();
    assert_eq!(command.kind, PendingOperation::Settings);
    assert!(controller.connected_read_complete(
        command.flight,
        Ok(ReadOutcome::Settings(observed_settings(), None))
    ));
    let snapshot = controller.settings_snapshot();
    assert_eq!(snapshot.state, IdentityState::Succeeded);
    assert_eq!(snapshot.last_success.unwrap().settings, observed_settings());
    assert_eq!(snapshot.pending_operation, None);
    assert_eq!(controller.runtime_snapshot(), runtime);
    assert_eq!(controller.snapshot(), identity);
    let state = controller.state.lock();
    assert!(state.retained_runtime.is_none());
    assert!(state.runtime_anchor.is_none());
    drop(state);
    controller.disconnect().unwrap();
    assert!(controller.settings_snapshot().last_success.is_none());
    assert!(!controller.connected_read_complete(
        command.flight,
        Ok(ReadOutcome::Settings(observed_settings(), None))
    ));
    controller.owner_stopped(1);
    assert!(controller.settings_snapshot().last_success.is_none());
    let epoch = controller.connection_snapshot().epoch;
    controller
        .configure_discovered_simulator("192.0.2.12:28900".parse().unwrap(), epoch)
        .unwrap();
    let reset = controller.settings_snapshot();
    assert!(reset.connection_epoch > epoch);
    assert_eq!(reset.state, IdentityState::Idle);
    assert!(reset.last_success.is_none());
    assert!(reset.attempt_id.is_none());
    assert!(reset.last_error.is_none());
}
#[test]
fn settings_disconnected_missing_profile_and_pending_retirement_refuse_without_fallback() {
    let unconfigured_owner = crate::device::DeviceOwner::new(None);
    let unconfigured = unconfigured_owner.client();
    assert_eq!(
        unconfigured.settings_snapshot().state,
        IdentityState::Unconfigured
    );
    assert_eq!(
        unconfigured.refresh_settings_connected(0),
        Err(Refused("connection_changed"))
    );
    let controller_owner = crate::device::DeviceOwner::new(Some(profile()));
    let controller = controller_owner.client();
    assert_eq!(
        controller.refresh_settings_connected(0),
        Err(Refused("connection_changed"))
    );
    let receiver = seed_connected(&controller);
    let epoch = controller.connection_snapshot().epoch;
    controller.refresh_settings_connected(epoch).unwrap();
    let command = receiver.try_recv().unwrap();
    controller.disconnect().unwrap();
    assert!(!controller.connected_read_complete(
        command.flight,
        Ok(ReadOutcome::Settings(observed_settings(), None))
    ));
    assert!(controller.settings_snapshot().last_success.is_none());
    controller.owner_stopped(1);
    assert_eq!(
        controller.refresh_settings_connected(epoch),
        Err(Refused("connection_changed"))
    );
}
#[test]
fn settings_failed_read_retires_owner_and_clears_success() {
    let controller_owner = crate::device::DeviceOwner::new(Some(profile()));
    let controller = controller_owner.client();
    let receiver = seed_connected(&controller);
    let epoch = controller.connection_snapshot().epoch;
    controller.refresh_settings_connected(epoch).unwrap();
    let first = receiver.try_recv().unwrap();
    assert!(controller.connected_read_complete(
        first.flight,
        Ok(ReadOutcome::Settings(observed_settings(), None))
    ));
    controller.refresh_settings_connected(epoch).unwrap();
    let second = receiver.try_recv().unwrap();
    let error = PublicFailure::internal("invalid_response");
    assert!(!controller.connected_read_complete(second.flight, Err(error.clone())));
    let settings = controller.settings_snapshot();
    assert_eq!(settings.state, IdentityState::Failed);
    assert_eq!(settings.last_error, Some(error));
    assert!(settings.last_success.is_none());
    assert_eq!(
        controller.connection_snapshot().state,
        ConnectionState::Disconnecting
    );
    assert_eq!(
        controller.refresh_settings_connected(epoch),
        Err(Refused("connection_changed"))
    );
    assert_eq!(
        controller.connection_snapshot().pending_operation,
        Some(PendingOperation::Disconnect)
    );
    controller.owner_stopped(1);
    assert_eq!(
        controller.connection_snapshot().state,
        ConnectionState::Failed
    );
    assert_eq!(controller.connection_snapshot().pending_operation, None);
}

#[test]
fn connected_manual_reads_share_owner_and_preserve_separate_caches() {
    let controller_owner = crate::device::DeviceOwner::new(Some(profile()));
    let controller = controller_owner.client();
    let receiver = seed_connected(&controller);
    let connected = controller.connection_snapshot();
    assert_eq!(controller.connect().unwrap(), connected);
    assert!(receiver.try_recv().is_err());

    let pending = controller.refresh().unwrap();
    assert_eq!(pending.attempt_id, Some(2));
    assert_eq!(pending.pending_operation, Some(PendingOperation::Identity));
    assert_eq!(controller.refresh_runtime(), Err(DeviceError::Busy));
    assert_eq!(
        controller.connection_snapshot().pending_operation,
        Some(PendingOperation::Identity)
    );
    let command = receiver.try_recv().unwrap();
    assert_eq!(command.kind, PendingOperation::Identity);
    assert!(controller.current_connected_flight(command.flight, 1));
    assert!(
        controller
            .connected_read_complete(command.flight, Ok(ReadOutcome::Identity(public_identity())))
    );
    let identity_success = controller.snapshot().last_success;
    assert!(identity_success.is_some());
    assert_eq!(controller.runtime_snapshot().state, IdentityState::Idle);

    let pending = controller.refresh_runtime().unwrap();
    assert_eq!(pending.attempt_id, Some(3));
    let command = receiver.try_recv().unwrap();
    assert_eq!(command.kind, PendingOperation::Runtime);
    assert!(controller.connected_read_complete(
        command.flight,
        Ok(ReadOutcome::Runtime(public_identity(), public_runtime()))
    ));
    assert_eq!(controller.snapshot().last_success, identity_success);
    assert!(controller.runtime_snapshot().last_success.is_some());
    assert_eq!(
        controller.connection_snapshot().state,
        ConnectionState::Connected
    );
    let closing = controller.disconnect().unwrap();
    assert_eq!(closing.state, ConnectionState::Disconnecting);
    controller.owner_stopped(1);
    assert_eq!(
        controller.connection_snapshot().state,
        ConnectionState::Disconnected
    );
    assert_eq!(controller.snapshot().last_success, identity_success);
}

#[test]
fn retained_only_read_rejects_changed_or_closed_epoch_without_one_shot_fallback() {
    let controller_owner = crate::device::DeviceOwner::new(Some(profile()));
    let controller = controller_owner.client();
    let receiver = seed_connected(&controller);
    assert_eq!(
        controller.refresh_connected(0),
        Err(Refused("connection_changed"))
    );
    assert_eq!(
        controller.refresh_runtime_connected(2),
        Err(Refused("connection_changed"))
    );
    assert_eq!(controller.snapshot().attempt_id, None);
    assert!(receiver.try_recv().is_err());

    let epoch = controller.connection_snapshot().epoch;
    controller.disconnect().unwrap();
    controller.owner_stopped(1);
    assert_eq!(
        controller.refresh_connected(epoch),
        Err(Refused("connection_changed"))
    );
    assert_eq!(
        controller.refresh_runtime_connected(epoch),
        Err(Refused("connection_changed"))
    );
    assert!(receiver.try_recv().is_err());
    assert_eq!(controller.snapshot().attempt_id, None);
}

#[test]
fn disconnect_invalidates_queued_read_and_old_ack_cannot_clear_new_owner() {
    let controller_owner = crate::device::DeviceOwner::new(Some(profile()));
    let controller = controller_owner.client();
    let receiver = seed_connected(&controller);
    let pending = controller.refresh_runtime().unwrap();
    assert_eq!(pending.attempt_id, Some(2));
    let command = receiver.try_recv().unwrap();
    let before = controller.connection_snapshot();
    let closing = controller.disconnect().unwrap();
    assert_eq!(closing.state, ConnectionState::Disconnecting);
    assert!(closing.epoch > before.epoch);
    assert_eq!(controller.disconnect().unwrap(), closing);
    assert_eq!(controller.connect(), Err(DeviceError::Busy));
    assert_eq!(controller.runtime_snapshot().state, IdentityState::Failed);
    assert_eq!(
        controller
            .runtime_snapshot()
            .last_error
            .as_ref()
            .unwrap()
            .kind,
        "cancelled"
    );
    assert!(!controller.connected_read_complete(
        command.flight,
        Ok(ReadOutcome::Runtime(public_identity(), public_runtime()))
    ));
    controller.owner_stopped(1);
    assert_eq!(
        controller.connection_snapshot().state,
        ConnectionState::Disconnected
    );
    assert!(controller.runtime_snapshot().last_success.is_none());

    let (sender, _receiver) = mpsc::sync_channel(1);
    {
        let mut state = controller.state.lock();
        state.connection.state = ConnectionState::Connected;
        state.connection.epoch += 1;
        state.connection.connected_at_ms = Some(456);
        state.next_owner_token = 2;
        state.plant_owner(2, sender);
    }
    controller.owner_stopped(1);
    assert_eq!(
        controller.connection_snapshot().state,
        ConnectionState::Connected
    );
    assert_eq!(controller.state.lock().owner.as_ref().unwrap().token, 2);
    controller.disconnect().unwrap();
    controller.owner_stopped(2);
}

#[test]
fn cancelled_admission_cannot_publish_late_identity() {
    let controller_owner = crate::device::DeviceOwner::new(Some(profile()));
    let controller = controller_owner.client();
    let (sender, _receiver) = mpsc::sync_channel(1);
    let flight = InFlight {
        kind: PendingOperation::Connect,
        generation: 0,
        attempt_id: 1,
        owner_token: Some(1),
        epoch: 1,
    };
    {
        let mut state = controller.state.lock();
        state.connection.state = ConnectionState::Connecting;
        state.connection.epoch = 1;
        state.connection.attempt_id = Some(1);
        state.connection.pending_operation = Some(PendingOperation::Connect);
        state.identity.state = IdentityState::Pending;
        state.identity.pending_operation = Some(PendingOperation::Connect);
        state.in_flight = Some(flight);
        state.plant_owner(1, sender);
    }
    controller.disconnect().unwrap();
    assert!(!controller.connected_admitted(flight, public_identity(), 789));
    controller.connect_failed(flight, PublicFailure::internal("late_error"));
    controller.owner_stopped(1);
    assert_eq!(
        controller.connection_snapshot().state,
        ConnectionState::Disconnected
    );
    assert!(controller.snapshot().last_success.is_none());
    assert_eq!(
        controller.snapshot().last_error.as_ref().unwrap().kind,
        "cancelled"
    );
}

#[test]
fn connected_refusal_retires_owner_without_retry_or_cache_loss() {
    let controller_owner = crate::device::DeviceOwner::new(Some(profile()));
    let controller = controller_owner.client();
    let receiver = seed_connected(&controller);
    controller.refresh().unwrap();
    let first = receiver.try_recv().unwrap();
    assert!(
        controller
            .connected_read_complete(first.flight, Ok(ReadOutcome::Identity(public_identity())))
    );
    let cached = controller.snapshot().last_success;
    controller.refresh_runtime().unwrap();
    let second = receiver.try_recv().unwrap();
    assert!(!controller.connected_read_complete(
        second.flight,
        Err(PublicFailure {
            phase: "identity",
            kind: "device_refused",
            device_code: Some(406),
        })
    ));
    let failed = controller.connection_snapshot();
    assert_eq!(failed.state, ConnectionState::Disconnecting);
    assert_eq!(failed.last_error.as_ref().unwrap().device_code, Some(406));
    assert_eq!(controller.snapshot().last_success, cached);
    assert_eq!(
        controller
            .runtime_snapshot()
            .last_error
            .as_ref()
            .unwrap()
            .kind,
        "device_refused"
    );
    assert_eq!(controller.connect(), Err(DeviceError::Busy));
    assert_eq!(
        controller.connection_snapshot().pending_operation,
        Some(PendingOperation::Disconnect)
    );
    controller.owner_stopped(1);
    assert_eq!(
        controller.connection_snapshot().state,
        ConnectionState::Failed
    );
    assert_eq!(controller.connection_snapshot().pending_operation, None);
    assert_eq!(
        controller.connection_snapshot().state,
        ConnectionState::Failed
    );
    assert_eq!(controller.snapshot().last_success, cached);
    assert_eq!(
        controller.disconnect().unwrap().state,
        ConnectionState::Disconnected
    );
}

#[test]
fn shutdown_waits_for_ack_and_epoch_exhaustion_does_not_block_cancellation() {
    let controller_owner = crate::device::DeviceOwner::new(Some(profile()));
    let controller = controller_owner.client();
    let _receiver = seed_connected(&controller);
    controller.state.lock().connection.epoch = u64::MAX;
    let worker = controller.clone();
    let stopped = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(25));
        worker.owner_stopped(1);
    });
    let began = Instant::now();
    let snapshot = controller_owner.shutdown(SHUTDOWN_LIMIT).unwrap();
    stopped.join().unwrap();
    assert_eq!(snapshot.state, ConnectionState::Disconnected);
    assert_eq!(snapshot.epoch, u64::MAX);
    assert!(began.elapsed() < Duration::from_secs(1));
    assert_eq!(controller.connect(), Err(Refused("device_shutting_down")));
}

#[test]
fn legacy_read_shutdown_waits_for_actual_thread_tail() {
    let controller_owner = crate::device::DeviceOwner::with_runner(
        Some(profile()),
        Arc::new(|_| Ok(public_identity())),
    );
    let mut controller = controller_owner.client();
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let release_rx = Mutex::new(release_rx);
    controller.set_retirement_hook(Arc::new(move || {
        entered_tx.send(()).unwrap();
        release_rx
            .lock()
            .recv_timeout(Duration::from_secs(5))
            .unwrap();
    }));
    controller.refresh().unwrap();
    entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(controller.state.lock().in_flight.is_none());
    let result = controller_owner.shutdown_until(Instant::now() + Duration::from_millis(30));
    assert_eq!(controller.retained_work().unwrap().worker_count(), 1);
    assert_eq!(
        controller.refresh_runtime(),
        Err(Refused("device_shutting_down"))
    );
    release_tx.send(()).unwrap();
    assert_eq!(
        result,
        Err(Refused("shutdown_timeout")),
        "completion ACK is not thread termination"
    );
    assert!(controller_owner.shutdown(SHUTDOWN_LIMIT).is_ok());
}

fn blocked_legacy_tail(
    kind: PendingOperation,
) -> (
    DeviceService,
    mpsc::Sender<()>,
    Arc<std::sync::atomic::AtomicUsize>,
    DeviceOwner,
) {
    let controller_owner = crate::device::DeviceOwner::with_operation_runner(
        Some(profile()),
        Arc::new(|kind, _| {
            Ok(match kind {
                PendingOperation::Identity => ReadOutcome::Identity(public_identity()),
                PendingOperation::Runtime => {
                    ReadOutcome::Runtime(public_identity(), public_runtime())
                }
                _ => unreachable!(),
            })
        }),
    );
    let mut controller = controller_owner.client();
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let release_rx = Mutex::new(release_rx);
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let observed = calls.clone();
    let weak_state = Arc::downgrade(&controller.state);
    controller.set_retirement_hook(Arc::new(move || {
        assert!(
            weak_state.upgrade().unwrap().try_lock().is_some(),
            "callback under State lock"
        );
        observed.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        entered_tx.send(()).unwrap();
        release_rx
            .lock()
            .recv_timeout(Duration::from_secs(5))
            .unwrap();
    }));
    controller.start(kind).unwrap();
    entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    (controller, release_tx, calls, controller_owner)
}

#[test]
fn legacy_read_public_tail_stays_pending_without_fabricated_connection_and_next_action_recovers() {
    for kind in [PendingOperation::Identity, PendingOperation::Runtime] {
        let (mut controller, release, calls, controller_owner) = blocked_legacy_tail(kind);
        let snapshot = controller.connection_snapshot();
        assert_eq!(snapshot.state, ConnectionState::Disconnected);
        assert_eq!(snapshot.epoch, 0);
        assert_eq!(snapshot.pending_operation, Some(kind));
        assert_eq!(controller.snapshot().pending_operation, Some(kind));
        assert_eq!(controller.runtime_snapshot().pending_operation, Some(kind));
        let state = if kind == PendingOperation::Identity {
            controller.snapshot().state
        } else {
            controller.runtime_snapshot().state
        };
        assert_eq!(state, IdentityState::Pending);
        assert!(controller.runtime_admission_review().is_err());
        assert_eq!(controller.connect(), Err(DeviceError::Busy));
        assert_eq!(controller.refresh(), Err(DeviceError::Busy));
        assert_eq!(controller.refresh_runtime(), Err(DeviceError::Busy));
        assert_eq!(
            controller.configure_guest(guest_setup(), 0),
            Err(DeviceError::Busy)
        );
        assert_eq!(
            controller.connect_discovered_configured("127.0.0.1:28900".parse().unwrap(), 0),
            Err(DeviceError::Busy)
        );
        assert_eq!(
            controller.probe_firmware(crate::firmware_update::Binding {
                attempt_id: 1,
                profile_generation: 1,
                owner_token: 1,
                connection_epoch: 0
            }),
            Err(DeviceError::Busy)
        );
        release.send(()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while controller.connection_snapshot().pending_operation.is_some() {
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
        controller.set_retirement_hook(Arc::new(|| {}));
        controller.refresh_runtime().unwrap(); // terminal receipt guarantees no hidden busy retry
        assert_eq!(
            wait_runtime_terminal(&controller).state,
            IdentityState::Succeeded
        );
        controller_owner.shutdown(SHUTDOWN_LIMIT).unwrap();
        assert_eq!(controller.retained_work().unwrap().worker_count(), 0);
    }
}

#[test]
fn legacy_read_final_external_drop_joins_without_self_owning_cycle() {
    let (controller, release, calls, owner) = blocked_legacy_tail(PendingOperation::Identity);
    let weak = Arc::downgrade(&controller.state);
    let observing = controller.clone();
    let release_task = std::thread::spawn(move || {
        let end = Instant::now() + Duration::from_secs(2);
        while !observing.retained_work_closed() {
            assert!(Instant::now() < end);
            std::thread::yield_now();
        }
        release.send(()).unwrap();
    });
    drop(owner);
    release_task.join().unwrap();
    assert_eq!(controller.refresh(), Err(Refused("device_owner_closed")));
    drop(controller);
    assert!(weak.upgrade().is_none());
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
}

#[test]
fn legacy_read_spawn_failure_clears_registration_and_next_read_recovers() {
    let controller_owner = crate::device::DeviceOwner::with_runner(
        Some(profile()),
        Arc::new(|_| Ok(public_identity())),
    );
    let controller = controller_owner.client();
    controller.retained_work().unwrap().fail_next_spawn();
    assert_eq!(controller.refresh(), Err(Refused("worker_unavailable")));
    assert_eq!(controller.snapshot().state, IdentityState::Failed);
    assert_eq!(
        controller.snapshot().last_error.unwrap().kind,
        "worker_unavailable"
    );
    assert!(controller.connection_snapshot().pending_operation.is_none());
    assert_eq!(controller.retained_work().unwrap().worker_count(), 0);
    controller.refresh().unwrap();
    assert_eq!(wait_terminal(&controller).state, IdentityState::Succeeded);
    controller_owner.shutdown(SHUTDOWN_LIMIT).unwrap();
}

#[test]
fn legacy_read_runner_or_callback_panic_fail_stops_and_joins_once() {
    for callback in [false, true] {
        let controller_owner = crate::device::DeviceOwner::with_runner(
            Some(profile()),
            Arc::new(move |_| {
                assert!(callback, "injected runner panic");
                Ok(public_identity())
            }),
        );
        let mut controller = controller_owner.client();
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let observed = calls.clone();
        controller.set_retirement_hook(Arc::new(move || {
            observed.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            panic!("injected callback panic");
        }));
        controller.refresh().unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while controller.connection_snapshot().pending_operation.is_some() {
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
        assert_eq!(controller.snapshot().state, IdentityState::Failed);
        assert_eq!(
            controller.snapshot().last_error.unwrap().kind,
            "worker_panicked"
        );
        assert_eq!(
            controller.connection_snapshot().state,
            ConnectionState::Failed
        );
        assert_eq!(
            controller_owner.shutdown(SHUTDOWN_LIMIT),
            Err(Refused("worker_panicked"))
        );
        assert_eq!(controller.retained_work().unwrap().worker_count(), 0);
        assert!(controller.refresh().is_err());
        assert_eq!(
            calls.load(std::sync::atomic::Ordering::SeqCst),
            usize::from(callback)
        );
    }
}

#[test]
fn shutdown_does_not_finish_while_legacy_read_is_pending_or_allow_new_work() {
    let (sender, receiver) = mpsc::channel();
    let receiver = Mutex::new(receiver);
    let controller_owner = crate::device::DeviceOwner::with_runner(
        Some(profile()),
        Arc::new(move |_| receiver.lock().recv().unwrap()),
    );
    let controller = controller_owner.client();
    assert_eq!(controller.refresh().unwrap().state, IdentityState::Pending);
    let watching = controller.clone();
    let observer = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(1);
        while !watching.state.lock().closing {
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
        assert_eq!(watching.connect(), Err(Refused("device_shutting_down")));
        assert_eq!(
            watching.refresh_runtime(),
            Err(Refused("device_shutting_down"))
        );
        assert_eq!(watching.snapshot().state, IdentityState::Pending);
        sender.send(Ok(public_identity())).unwrap();
    });
    assert_eq!(
        controller_owner.shutdown(SHUTDOWN_LIMIT).unwrap().state,
        ConnectionState::Disconnected
    );
    observer.join().unwrap();
    assert_eq!(controller.snapshot().state, IdentityState::Succeeded);
}

#[test]
fn identity_and_runtime_share_one_slot_but_keep_independent_records() {
    let (tx, rx) = mpsc::channel();
    let rx = Mutex::new(rx);
    let controller_owner = crate::device::DeviceOwner::with_operation_runner(
        Some(profile()),
        Arc::new(move |kind, _| {
            let (expected, result) = rx.lock().recv().unwrap();
            assert_eq!(kind, expected);
            result
        }),
    );
    let controller = controller_owner.client();
    let pending_identity = controller.refresh().unwrap();
    assert_eq!(pending_identity.attempt_id, Some(1));
    assert_eq!(
        pending_identity.pending_operation,
        Some(PendingOperation::Identity)
    );
    assert_eq!(
        controller.runtime_snapshot().pending_operation,
        Some(PendingOperation::Identity)
    );
    assert_eq!(controller.refresh_runtime(), Err(DeviceError::Busy));
    tx.send((
        PendingOperation::Identity,
        Ok(ReadOutcome::Identity(public_identity())),
    ))
    .unwrap();
    let first = wait_terminal(&controller);
    assert_eq!(first.state, IdentityState::Succeeded);
    assert_eq!(controller.runtime_snapshot().state, IdentityState::Idle);

    let pending_runtime = controller.refresh_runtime().unwrap();
    assert_eq!(pending_runtime.attempt_id, Some(2));
    assert_eq!(
        pending_runtime.pending_operation,
        Some(PendingOperation::Runtime)
    );
    assert_eq!(
        controller.snapshot().pending_operation,
        Some(PendingOperation::Runtime)
    );
    assert_eq!(controller.refresh(), Err(DeviceError::Busy));
    tx.send((
        PendingOperation::Runtime,
        Ok(ReadOutcome::Runtime(public_identity(), public_runtime())),
    ))
    .unwrap();
    let runtime_success = wait_runtime_terminal(&controller);
    assert_eq!(runtime_success.state, IdentityState::Succeeded);
    assert_eq!(
        runtime_success
            .last_success
            .as_ref()
            .unwrap()
            .runtime
            .mode
            .as_deref(),
        Some("P_IDLE")
    );
    assert_eq!(controller.snapshot(), first);

    assert_eq!(controller.refresh_runtime().unwrap().attempt_id, Some(3));
    tx.send((
        PendingOperation::Runtime,
        Err(PublicFailure {
            phase: "runtime",
            kind: "device_refused",
            device_code: Some(-6),
        }),
    ))
    .unwrap();
    let failed = wait_runtime_terminal(&controller);
    assert_eq!(failed.state, IdentityState::Failed);
    assert_eq!(failed.last_success, runtime_success.last_success);
    assert_eq!(failed.last_error.as_ref().unwrap().device_code, Some(-6));
    assert_eq!(controller.snapshot(), first);
    let serialized = serde_json::to_string(&(controller.snapshot(), failed.clone())).unwrap();
    let debug = format!("{:?} {:?}", controller.snapshot(), failed);
    for private in ["synthetic-user-canary", "synthetic-key-canary", "127.0.0.1"] {
        assert!(!serialized.contains(private));
        assert!(!debug.contains(private));
    }
}

#[test]
fn mismatched_runner_outcome_fails_only_requested_kind() {
    let controller_owner = crate::device::DeviceOwner::with_operation_runner(
        Some(profile()),
        Arc::new(|_, _| Ok(ReadOutcome::Identity(public_identity()))),
    );
    let controller = controller_owner.client();
    assert_eq!(controller.refresh_runtime().unwrap().attempt_id, Some(1));
    let runtime = wait_runtime_terminal(&controller);
    assert_eq!(runtime.state, IdentityState::Failed);
    assert_eq!(
        runtime.last_error.as_ref().unwrap().kind,
        "invalid_response"
    );
    assert!(runtime.last_success.is_none());
    assert_eq!(controller.snapshot().state, IdentityState::Idle);
}

#[test]
fn unconfigured_never_starts_and_serializes_without_secrets() {
    let controller_owner = crate::device::DeviceOwner::new(None);
    let controller = controller_owner.client();
    assert_eq!(controller.refresh(), Err(DeviceError::NotConfigured));
    assert_eq!(controller.connect(), Err(DeviceError::NotConfigured));
    assert_eq!(controller.disconnect(), Err(DeviceError::NotConfigured));
    assert_eq!(controller.snapshot().state, IdentityState::Unconfigured);
    assert_eq!(
        controller.connection_snapshot().state,
        ConnectionState::Unconfigured
    );
}

#[test]
fn legacy_one_shot_blocks_connect_and_disconnect_until_completion() {
    let (sender, receiver) = mpsc::channel();
    let receiver = Mutex::new(receiver);
    let controller_owner = crate::device::DeviceOwner::with_runner(
        Some(profile()),
        Arc::new(move |_| receiver.lock().recv().unwrap()),
    );
    let controller = controller_owner.client();
    assert_eq!(
        controller.connection_snapshot().state,
        ConnectionState::Disconnected
    );
    assert_eq!(
        controller.disconnect().unwrap().state,
        ConnectionState::Disconnected
    );
    assert_eq!(controller.refresh().unwrap().state, IdentityState::Pending);
    assert_eq!(
        controller.connection_snapshot().pending_operation,
        Some(PendingOperation::Identity)
    );
    assert_eq!(controller.connect(), Err(DeviceError::Busy));
    assert_eq!(controller.disconnect(), Err(DeviceError::Busy));
    sender.send(Ok(public_identity())).unwrap();
    assert_eq!(wait_terminal(&controller).state, IdentityState::Succeeded);
    assert_eq!(controller.connection_snapshot().pending_operation, None);
    assert_eq!(
        controller.disconnect().unwrap().state,
        ConnectionState::Disconnected
    );
    assert_eq!(controller.connection_snapshot().attempt_id, None);
}

#[test]
fn pending_is_nonblocking_busy_is_single_worker_and_failure_retains_success() {
    let (tx, rx) = mpsc::channel();
    let rx = Mutex::new(rx);
    let controller_owner = crate::device::DeviceOwner::with_runner(
        Some(profile()),
        Arc::new(move |_| rx.lock().recv().unwrap()),
    );
    let controller = controller_owner.client();
    assert_eq!(controller.refresh().unwrap().state, IdentityState::Pending);
    assert_eq!(controller.refresh(), Err(DeviceError::Busy));
    assert_eq!(controller.snapshot().attempt_id, Some(1));
    tx.send(Ok(PublicIdentity {
        machine_type: Some("synthetic model".into()),
        firmware: Some("v1".into()),
        laser_power: Some(20.0),
    }))
    .unwrap();
    let first = wait_terminal(&controller);
    assert_eq!(first.state, IdentityState::Succeeded);
    assert!(first.last_success.as_ref().unwrap().observed_at_ms > 0);
    assert_eq!(controller.refresh().unwrap().attempt_id, Some(2));
    tx.send(Err(PublicFailure {
        phase: "parity",
        kind: "device_refused",
        device_code: Some(406),
    }))
    .unwrap();
    let second = wait_terminal(&controller);
    assert_eq!(second.state, IdentityState::Failed);
    assert_eq!(first.last_success, second.last_success);
    let public = serde_json::to_string(&second).unwrap();
    assert!(!public.contains("canary"));
    assert!(!public.contains("127.0.0.1"));
}

#[test]
fn concurrent_refreshes_start_exactly_one_worker() {
    use std::sync::Barrier;
    use std::sync::atomic::{AtomicUsize, Ordering};
    let calls = Arc::new(AtomicUsize::new(0));
    let worker_calls = calls.clone();
    let (tx, rx) = mpsc::channel();
    let rx = Mutex::new(rx);
    let controller_owner = crate::device::DeviceOwner::with_runner(
        Some(profile()),
        Arc::new(move |_| {
            worker_calls.fetch_add(1, Ordering::SeqCst);
            rx.lock().recv().unwrap()
        }),
    );
    let controller = controller_owner.client();
    let barrier = Arc::new(Barrier::new(8));
    let handles: Vec<_> = (0..8)
        .map(|_| {
            let controller = controller.clone();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                barrier.wait();
                controller.refresh()
            })
        })
        .collect();
    let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
    assert_eq!(
        results
            .iter()
            .filter(|r| **r == Err(DeviceError::Busy))
            .count(),
        7
    );
    tx.send(Ok(PublicIdentity::default())).unwrap();
    assert_eq!(wait_terminal(&controller).state, IdentityState::Succeeded);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[test]
fn late_result_cannot_replace_current_attempt() {
    let controller_owner = crate::device::DeviceOwner::new(Some(profile()));
    let controller = controller_owner.client();
    {
        let mut state = controller.state.lock();
        state.identity.state = IdentityState::Pending;
        state.identity.attempt_id = Some(2);
        state.in_flight = Some(InFlight {
            kind: PendingOperation::Identity,
            generation: 0,
            attempt_id: 2,
            owner_token: None,
            epoch: 0,
        });
    }
    let before = controller.snapshot();
    controller.complete(
        InFlight {
            kind: PendingOperation::Identity,
            generation: 0,
            attempt_id: 1,
            owner_token: None,
            epoch: 0,
        },
        Err(PublicFailure::internal("old_attempt")),
    );
    controller.complete(
        InFlight {
            kind: PendingOperation::Identity,
            generation: 1,
            attempt_id: 2,
            owner_token: None,
            epoch: 0,
        },
        Err(PublicFailure::internal("old_profile")),
    );
    controller.complete(
        InFlight {
            kind: PendingOperation::Runtime,
            generation: 0,
            attempt_id: 2,
            owner_token: None,
            epoch: 0,
        },
        Err(PublicFailure::internal("old_kind")),
    );
    assert_eq!(controller.snapshot(), before);
    controller.release_fakes_for_test();
}

#[test]
fn exhausted_attempt_counter_cannot_start_or_change_state() {
    let controller_owner = crate::device::DeviceOwner::with_runner(
        Some(profile()),
        Arc::new(|_| panic!("runner must not start")),
    );
    let controller = controller_owner.client();
    controller.state.lock().next_attempt = u64::MAX;
    let before = controller.snapshot();
    assert_eq!(controller.refresh(), Err(Refused("attempt_limit")));
    assert_eq!(controller.snapshot(), before);
}

#[cfg(unix)]
#[test]
fn private_profile_rejects_permissions_symlinks_unknown_fields_and_invalid_origin() {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt, symlink};
    let dir = std::env::temp_dir().join(format!(
        "identity-profile-{}-{}",
        std::process::id(),
        now_ms().unwrap()
    ));
    fs::create_dir(&dir).unwrap();
    let path = dir.join("profile.json");
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
        .unwrap();
    use std::io::Write;
    let valid = serde_json::json!({"ip":"127.0.0.1","port":28900,"leaf_sha256":"ab".repeat(32),"origin":"atomm://renderer","user_id":"synthetic-user-canary","user_key":"synthetic-key-canary","timezone":"UTC","token":""});
    file.write_all(valid.to_string().as_bytes()).unwrap();
    assert!(PrivateIdentityProfile::load(&path).is_ok());
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(PrivateIdentityProfile::load(&path).is_err());
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    let link = dir.join("link");
    symlink(&path, &link).unwrap();
    assert!(PrivateIdentityProfile::load(&link).is_err());
    for field in ["origin", "unknown", "expected_identity", "mode"] {
        let mut invalid = valid.clone();
        invalid[field] = serde_json::json!("invalid-secret-canary");
        fs::write(&path, invalid.to_string()).unwrap();
        let error = PrivateIdentityProfile::load(&path).err().unwrap();
        assert!(!format!("{error:#}").contains("canary"));
    }
    for (field, value) in [
        ("leaf_sha256", serde_json::json!("00".repeat(32))),
        ("leaf_sha256", serde_json::json!("gg".repeat(32))),
        ("leaf_sha256", serde_json::json!("ab".repeat(31))),
        ("user_id", serde_json::json!("")),
        ("user_key", serde_json::json!("")),
        ("timezone", serde_json::json!("")),
        ("port", serde_json::json!(0)),
        ("ip", serde_json::json!("0.0.0.0")),
        ("ip", serde_json::json!("224.0.0.1")),
    ] {
        let mut invalid = valid.clone();
        invalid[field] = value;
        fs::write(&path, invalid.to_string()).unwrap();
        assert!(
            PrivateIdentityProfile::load(&path).is_err(),
            "accepted invalid {field}"
        );
    }
    let mut oversized = valid.clone();
    oversized["user_key"] = serde_json::json!("x".repeat(16_385));
    fs::write(&path, oversized.to_string()).unwrap();
    assert_eq!(
        PrivateIdentityProfile::load(&path)
            .err()
            .unwrap()
            .to_string(),
        "profile exceeds size limit"
    );
    fs::remove_dir_all(dir).unwrap();
}
fn guest_setup() -> GuestProfileSetup {
    GuestProfileSetup {
        ip: "127.0.0.1".parse().unwrap(),
        port: 28900,
        leaf_sha256: "ab".repeat(32),
        timezone: "Europe/London".into(),
        expected_identity: ExpectedIdentity {
            machine_type: "M1 Ultra".into(),
            laser_power: 20.0,
            firmware: None,
        },
    }
}

#[test]
fn discovery_reconnect_keeps_configured_pin_and_refuses_stale_or_busy_selection() {
    let c_owner = crate::device::DeviceOwner::new(None);
    let c = c_owner.client();
    let address = "127.0.0.1:28900".parse().unwrap();
    assert!(
        c.connect_discovered_configured(address, 0)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        c.connect_discovered_configured(address, 1),
        Err(Refused("connection_changed"))
    );
    c.configure_guest(guest_setup(), 0).unwrap();
    let other = "127.0.0.2:28900".parse().unwrap();
    assert!(c.connect_discovered_configured(other, 1).unwrap().is_none());
    {
        let mut state = c.state.lock();
        assert_eq!(state.profile.as_ref().unwrap().leaf_sha256, "ab".repeat(32));
        assert!(state.network_simulator_selection.is_none());
        assert!(state.attended_permit.is_none());
        state.connection.state = ConnectionState::Connecting;
    }
    assert_eq!(
        c.connect_discovered_configured(address, 1),
        Err(DeviceError::Busy)
    );
    c.state.lock().closing = true;
    assert_eq!(
        c.connect_discovered_configured(address, 1),
        Err(Refused("device_shutting_down"))
    );
    c.release_fakes_for_test();
}
#[test]
fn guest_setup_is_local_exact_and_clears_old_profile_observations() {
    let controller_owner = crate::device::DeviceOwner::with_runner(
        Some(profile()),
        Arc::new(|_| panic!("configuration must not run worker")),
    );
    let controller = controller_owner.client();
    {
        let mut state = controller.state.lock();
        state.identity.last_success = Some(IdentityObservation {
            observed_at_ms: 1,
            identity: public_identity(),
        });
        state.runtime.last_success = Some(RuntimeObservation {
            observed_at_ms: 1,
            identity: public_identity(),
            runtime: public_runtime(),
        });
        state.next_attempt = 17;
        state.next_owner_token = 23;
    }
    assert_eq!(
        controller.connection_snapshot().profile_mode,
        ProfileMode::Private
    );
    let snapshot = controller.configure_guest(guest_setup(), 0).unwrap();
    assert_eq!(snapshot.profile_mode, ProfileMode::Guest);
    assert_eq!(snapshot.state, ConnectionState::Disconnected);
    assert_eq!(snapshot.epoch, 1);
    assert_eq!(controller.snapshot().last_success, None);
    assert_eq!(controller.runtime_snapshot().last_success, None);
    let state = controller.state.lock();
    assert_eq!(state.generation, 1);
    assert_eq!(state.next_attempt, 17);
    assert_eq!(state.next_owner_token, 23);
    let p = state.profile.as_ref().unwrap();
    assert_eq!(p.user_id, "mk-guest");
    assert_eq!(p.user_key, "bWFrZWJsb2NrLXh0b29s");
    assert!(p.token.is_empty());
    assert_eq!(p.origin, "atomm://renderer");
    assert_eq!(
        p.expected_identity.as_ref().unwrap().machine_type,
        "M1 Ultra"
    );
    assert!(state.owner.is_none() && state.in_flight.is_none());
    let public = serde_json::to_string(&snapshot).unwrap();
    for forbidden in [
        "127.0.0.1",
        "abab",
        "Europe/London",
        "mk-guest",
        "leaf_sha256",
    ] {
        assert!(!public.contains(forbidden));
    }
}

#[test]
fn guest_setup_stale_busy_shutdown_and_overflow_are_atomic() {
    for case in 0..8 {
        let c_owner = crate::device::DeviceOwner::new(None);
        let c = c_owner.client();
        let expected = {
            let mut s = c.state.lock();
            match case {
                0 => {
                    s.connection.epoch = 1;
                    "connection_changed"
                }
                1 => {
                    s.closing = true;
                    "device_shutting_down"
                }
                2 => {
                    s.connection.state = ConnectionState::Connected;
                    "device_busy"
                }
                3 => {
                    s.retiring_owner = Some(3);
                    "device_busy"
                }
                4 => {
                    s.in_flight = Some(InFlight {
                        kind: PendingOperation::Identity,
                        generation: 0,
                        attempt_id: 1,
                        owner_token: None,
                        epoch: 0,
                    });
                    "device_busy"
                }
                5 => {
                    s.connection.epoch = u64::MAX;
                    "epoch_limit"
                }
                6 => {
                    s.generation = u64::MAX;
                    "generation_limit"
                }
                7 => {
                    let (commands, _) = mpsc::sync_channel(1);
                    s.plant_owner(1, commands);
                    "device_busy"
                }
                _ => unreachable!(),
            }
        };
        let before = (c.snapshot(), c.runtime_snapshot(), c.connection_snapshot());
        let epoch = if case == 5 { u64::MAX } else { 0 };
        assert_eq!(
            c.configure_guest(guest_setup(), epoch)
                .map_err(|e| e.code()),
            Err(expected)
        );
        assert_eq!(
            (c.snapshot(), c.runtime_snapshot(), c.connection_snapshot()),
            before
        );
        assert!(c.state.lock().profile.is_none());
        c.release_fakes_for_test();
    }
}

#[test]
fn guest_setup_validation_is_strict_and_atomic() {
    let value = serde_json::json!({"ip":"127.0.0.1","port":28900,"leaf_sha256":"ab".repeat(32),"timezone":"Europe/London","expected_identity":{"machine_type":"M1 Ultra","laser_power":20.0}});
    assert!(serde_json::from_value::<GuestProfileSetup>(value.clone()).is_ok());
    for key in [
        "user_id",
        "user_key",
        "token",
        "origin",
        "session_id",
        "expected_connection_epoch",
    ] {
        let mut invalid = value.clone();
        invalid[key] = serde_json::json!("canary");
        assert!(serde_json::from_value::<GuestProfileSetup>(invalid).is_err());
    }
    for case in 0..10 {
        let mut setup = guest_setup();
        match case {
            0 => setup.timezone.clear(),
            1 => setup.timezone = "a".repeat(65),
            2 => setup.timezone = "x y".into(),
            3 => setup.leaf_sha256 = "00".repeat(32),
            4 => setup.port = 0,
            5 => setup.ip = "0.0.0.0".parse().unwrap(),
            6 => setup.expected_identity.machine_type = "other".into(),
            7 => setup.expected_identity.laser_power = 10.0,
            8 => setup.expected_identity.firmware = Some("x".repeat(81)),
            9 => setup.timezone = "日本".into(),
            _ => unreachable!(),
        }
        let c_owner = crate::device::DeviceOwner::new(None);
        let c = c_owner.client();
        let before = c.connection_snapshot();
        assert_eq!(
            c.configure_guest(setup, 0),
            Err(Refused("invalid_guest_profile"))
        );
        assert_eq!(c.connection_snapshot(), before);
    }
    assert_eq!(format!("{:?}", guest_setup()), "GuestProfileSetup { .. }");
}

#[test]
fn guest_reconfiguration_rejects_old_completion_and_uuid_has_no_fallback() {
    let c_owner = crate::device::DeviceOwner::new(None);
    let c = c_owner.client();
    c.configure_guest(guest_setup(), 0).unwrap();
    c.configure_guest(guest_setup(), 1).unwrap();
    let before = c.snapshot();
    c.complete(
        InFlight {
            kind: PendingOperation::Identity,
            generation: 1,
            attempt_id: 1,
            owner_token: None,
            epoch: 1,
        },
        Ok(ReadOutcome::Identity(public_identity())),
    );
    assert_eq!(c.snapshot(), before);
    let p = guest_setup().into_profile().unwrap();
    let first = prepare_read(&p).unwrap().0.session_id;
    let second = prepare_read(&p).unwrap().0.session_id;
    assert_ne!(first, second);
    assert_eq!(first.len(), 36);
    assert_eq!(&first[14..15], "4");
    assert!(matches!(&first[19..20], "8" | "9" | "a" | "b"));
    assert_eq!(
        prepare_read_with(
            &p,
            |_| Err(PublicFailure::internal("random_unavailable")),
            || panic!("no clock after random failure")
        )
        .unwrap_err(),
        PublicFailure::internal("random_unavailable")
    );
    assert_eq!(
        prepare_read_with(
            &p,
            |bytes| {
                *bytes = [0; 16];
                Ok(())
            },
            || Err(PublicFailure::internal("clock_unavailable"))
        )
        .unwrap_err(),
        PublicFailure::internal("clock_unavailable")
    );
}
#[test]
fn guest_production_controller_connect_runtime_mismatch_retires_without_extra_send() {
    use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
    use sha2::{Digest, Sha256};
    use tungstenite::Message;
    const CERT: &[u8] = include_bytes!("../../simulator/certs/localhost-cert.der");
    const KEY: &[u8] = include_bytes!("../../simulator/certs/localhost-key.der");
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let address = listener.local_addr().unwrap();
    let c_owner = crate::device::DeviceOwner::new(None);
    let mut c = c_owner.client();
    let (tail_entered_tx, tail_entered_rx) = mpsc::channel();
    let (tail_release_tx, tail_release_rx) = mpsc::channel();
    let tail_release_rx = Mutex::new(tail_release_rx);
    c.set_retirement_hook(Arc::new(move || {
        tail_entered_tx.send(()).unwrap();
        tail_release_rx
            .lock()
            .recv_timeout(Duration::from_secs(5))
            .unwrap();
    }));
    let mut setup = guest_setup();
    setup.port = address.port();
    setup.leaf_sha256 = Sha256::digest(CERT)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    c.configure_guest(setup, 0).unwrap();
    // Configuration must not open even a queued TCP connection.
    assert_eq!(
        listener.accept().err().unwrap().kind(),
        std::io::ErrorKind::WouldBlock
    );
    let (tx, rx) = mpsc::channel();
    let (uri_tx, uri_rx) = mpsc::channel();
    let server = std::thread::spawn(move || {
        let until = Instant::now() + Duration::from_secs(2);
        let tcp = loop {
            match listener.accept() {
                Ok((tcp, _)) => break tcp,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < until => {
                    std::thread::sleep(Duration::from_millis(2))
                }
                Err(e) => panic!("synthetic accept {e}"),
            }
        };
        tcp.set_nonblocking(false).unwrap();
        tcp.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        tcp.set_write_timeout(Some(Duration::from_secs(2))).unwrap();
        let config = rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_protocol_versions(&[&rustls::version::TLS12])
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![CertificateDer::from(CERT.to_vec())],
            PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(KEY.to_vec())),
        )
        .unwrap();
        let conn = rustls::ServerConnection::new(Arc::new(config)).unwrap();
        #[allow(clippy::result_large_err)] // Tungstenite fixes this callback's error type.
        let capture_uri = move |request: &tungstenite::handshake::server::Request, response| {
            uri_tx.send(request.uri().to_string()).unwrap();
            Ok(response)
        };
        let mut ws =
            tungstenite::accept_hdr(rustls::StreamOwned::new(conn, tcp), capture_uri).unwrap();
        for n in 1..=5 {
            let Message::Binary(bytes) = ws.read().unwrap() else {
                panic!("binary expected")
            };
            let request: serde_json::Value = serde_json::from_slice(&bytes[10..]).unwrap();
            assert_eq!(request["transactionId"], n);
            let data = match n {
                1 => serde_json::json!({}),
                2 | 3 => serde_json::json!({"machineType":"M1 Ultra","laserPower":20.0}),
                4 => serde_json::json!({"curMode":{"mode":"P_IDLE","subMode":""},"cpuTemp":36}),
                5 => serde_json::json!({"machineType":"other","laserPower":20.0}),
                _ => unreachable!(),
            };
            tx.send(request).unwrap();
            let body=serde_json::to_vec(&serde_json::json!({"type":"response","transactionId":n,"code":0,"message":"ok","data":data})).unwrap();
            let mut frame = vec![0xba, 0xbe, 0, 0, 0, 4, 0, 0, 0, 0];
            frame[3..5].copy_from_slice(&(body.len() as u16).to_be_bytes());
            frame[6..8].copy_from_slice(&crate::checksum::crc16_arc(&body).to_be_bytes());
            let crc = crate::checksum::crc16_arc(&frame[..8]);
            frame[8..10].copy_from_slice(&crc.to_be_bytes());
            frame.extend(body);
            ws.send(Message::binary(frame)).unwrap();
        }
        if let Ok(Message::Binary(bytes)) = ws.read() {
            tx.send(serde_json::from_slice(&bytes[10..]).unwrap())
                .unwrap();
        }
    });
    c.connect().unwrap();
    let until = Instant::now() + Duration::from_secs(2);
    while c.connection_snapshot().state != ConnectionState::Connected {
        assert!(Instant::now() < until);
        std::thread::yield_now();
    }
    let admitted = c.snapshot().last_success.unwrap();
    let epoch = c.connection_snapshot().epoch;
    c.refresh_runtime_connected(epoch).unwrap();
    let first = wait_runtime_terminal(&c);
    assert_eq!(first.state, IdentityState::Succeeded);
    c.refresh_runtime_connected(epoch).unwrap();
    let failed = wait_runtime_terminal(&c);
    assert_eq!(failed.state, IdentityState::Failed);
    assert_eq!(failed.last_error.unwrap().kind, "identity_mismatch");
    assert_eq!(failed.last_success, first.last_success);
    assert_eq!(c.snapshot().last_success, Some(admitted));
    server.join().unwrap();
    let until = Instant::now() + Duration::from_secs(2);
    tail_entered_rx
        .recv_timeout(Duration::from_secs(2))
        .unwrap();
    assert_eq!(
        c.connection_snapshot().state,
        ConnectionState::Disconnecting
    );
    assert_eq!(c.connect(), Err(DeviceError::Busy));
    tail_release_tx.send(()).unwrap();
    while c.connection_snapshot().state != ConnectionState::Failed {
        assert!(Instant::now() < until);
        std::thread::yield_now();
    }
    c_owner.shutdown(SHUTDOWN_LIMIT).unwrap();
    let requests: Vec<_> = rx.try_iter().collect();
    assert_eq!(requests.len(), 5);
    assert_eq!(requests[0]["data"]["userKey"], "bWFrZWJsb2NrLXh0b29s");
    assert_eq!(requests[4]["url"], "/v1/device/machineInfo");
    let uri = uri_rx.recv().unwrap();
    assert!(uri.starts_with("/websocket?function=instruction&id="));
    let uuid = uri.split("id=").nth(1).unwrap();
    assert_eq!(uuid.len(), 36);
    assert_eq!(&uuid[14..15], "4");
}

/// An enrolled device connects with whichever supported module it reports;
/// only the 20 W module may do more than read.
#[test]
fn enrolled_module_is_detected_and_ten_watts_is_read_only() {
    let identity = |power| PublicIdentity {
        laser_power: Some(power),
        ..network_simulator_identity()
    };
    for (power, read_only) in [(20.0, false), (10.0, true)] {
        let owner = crate::device::DeviceOwner::new(None);
        let device = owner.client();
        device.configure_enrolled(guest_setup(), 0).unwrap();
        let receiver = admit_network_simulator_for_test(&device, identity(power));
        let epoch = device.connection_snapshot().epoch;
        {
            let state = device.lock_state();
            let profile = state.profile.as_ref().unwrap();
            assert_eq!(
                profile.expected_identity.as_ref().unwrap().laser_power,
                power
            );
            assert_eq!(
                require_qualified_module(&state),
                if read_only {
                    Err(Refused("laser_module_read_only"))
                } else {
                    Ok(())
                }
            );
        }
        if read_only {
            let edit = crate::device_settings::DeviceSettingEdit::PurifierTimeout(20);
            assert_eq!(
                device.set_device_setting_connected(epoch, edit),
                Err(Refused("laser_module_read_only"))
            );
            assert!(receiver.try_recv().is_err(), "a refused write was queued");
        }
        device.refresh_settings_connected(epoch).unwrap();
        assert!(receiver.try_recv().is_ok(), "reads stay available");
        device.owner_stopped(37);
    }
}

#[test]
fn detected_module_keeps_model_firmware_and_supported_power_checks() {
    let mut profile = guest_setup().into_profile().unwrap();
    profile.expected_identity.as_mut().unwrap().firmware = Some("v1".into());
    let observed = |machine: &str, firmware: &str, power| PublicIdentity {
        machine_type: Some(machine.into()),
        firmware: Some(firmware.into()),
        laser_power: power,
    };
    // An explicit guest profile keeps its configured module.
    let fixed = profile
        .with_detected_module(&observed("M1 Ultra", "v1", Some(10.0)))
        .unwrap();
    assert_eq!(fixed.expected_identity.unwrap().laser_power, 20.0);
    profile.detect_module = true;
    assert!(
        profile
            .with_detected_module(&observed("M1 Ultra", "v1", Some(10.0)))
            .is_ok()
    );
    for wrong in [
        observed("other", "v1", Some(10.0)),
        observed("M1 Ultra", "v2", Some(10.0)),
        observed("M1 Ultra", "v1", Some(15.0)),
        observed("M1 Ultra", "v1", None),
    ] {
        assert_eq!(
            profile.with_detected_module(&wrong).err().unwrap().kind,
            "identity_mismatch"
        );
    }
}

/// Frames and uploads are refused for the 10 W module even with a synthetic
/// capability or an armed local permit, which would admit the 20 W module.
#[test]
fn ten_watt_module_refuses_uploads_and_frames_with_any_authority() {
    let fit_ten_watts = |device: &DeviceService| {
        let mut state = device.lock_state();
        let mut profile = PrivateIdentityProfile::clone(state.profile.as_ref().unwrap());
        profile.expected_identity.as_mut().unwrap().laser_power = 10.0;
        state.profile = Some(Arc::new(profile));
    };
    let read_only = Some(Refused("laser_module_read_only"));
    let (handle_owner, device, candidate, _receiver) =
        crate::session::SessionHandle::physical_upload_fixture_for_test();
    let handle = handle_owner.client();
    arm_test_permit(&handle);
    fit_ten_watts(&device);
    let policy = CompletionPolicy::Configure;
    assert_eq!(
        device
            .begin_upload(candidate, "candidate", "document", 7, 1, policy)
            .err(),
        read_only
    );
    assert!(device.lock_state().in_flight.is_none());

    let (owner, receiver, candidate) = synthetic_frame_fixture();
    let device = owner.client();
    fit_ten_watts(&device);
    assert_eq!(
        device
            .begin_frame(candidate, "candidate", "frame-owner", 1, 1)
            .err(),
        read_only
    );
    assert!(receiver.try_recv().is_err());
}
