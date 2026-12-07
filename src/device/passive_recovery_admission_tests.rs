use super::*;
#[test]
fn passive_recovery_refuses_retired_owner_before_delayed_session_hook() {
    let device_owner = crate::device::DeviceOwner::new(None);
    let mut device = device_owner.client();
    device.with_passive_recovery_destination(|| ()).unwrap();
    let (_binding, _receiver) = device.seed_guest_placement_owner_for_test();
    {
        let mut state = device.state.lock();
        // The synthetic owner helper bypasses normal token allocation.
        state.next_owner_token = 1;
        state.connection.state = ConnectionState::Disconnecting;
    }
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let release_rx = Mutex::new(release_rx);
    device.set_retirement_hook(Arc::new(move || {
        entered_tx.send(()).unwrap();
        release_rx
            .lock()
            .recv_timeout(Duration::from_secs(5))
            .unwrap();
    }));
    let retiring = device.clone();
    let worker = std::thread::spawn(move || retiring.owner_stopped(1));
    entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    {
        let state = device.state.lock();
        assert_eq!(state.connection.state, ConnectionState::Disconnected);
        assert!(state.owner.is_none() && state.retiring_owner.is_none());
    }
    let refused =
        device.with_passive_recovery_destination(|| panic!("late hook would erase recovery"));
    release_tx.send(()).unwrap();
    worker.join().unwrap();
    assert_eq!(
        refused,
        Err(Refused("recovery_requires_empty_disconnected_device"))
    );
    assert!(device.with_passive_recovery_destination(|| ()).is_err());
}
#[test]
fn passive_recovery_admission_holds_device_lock_and_refuses_nonfresh_states() {
    let device_owner = crate::device::DeviceOwner::new(None);
    let device = device_owner.client();
    device
        .with_passive_recovery_destination(|| assert!(device.state.try_lock().is_none()))
        .unwrap();
    for connection in [
        ConnectionState::Connected,
        ConnectionState::Connecting,
        ConnectionState::Disconnecting,
        ConnectionState::Failed,
    ] {
        device.state.lock().connection.state = connection;
        assert!(
            device
                .with_passive_recovery_destination(|| panic!("must not publish"))
                .is_err()
        );
    }
    device.state.lock().connection.state = ConnectionState::Disconnected;
    device.with_passive_recovery_destination(|| ()).unwrap();
    for operation in [PendingOperation::Identity, PendingOperation::Runtime] {
        device.state.lock().connection.pending_operation = Some(operation);
        assert!(
            device
                .with_passive_recovery_destination(|| panic!("must not publish"))
                .is_err()
        );
    }
    device.state.lock().connection.pending_operation = None;
    device.state.lock().closing = true;
    assert!(
        device
            .with_passive_recovery_destination(|| panic!("must not publish"))
            .is_err()
    );
    device.state.lock().closing = false;
    device.state.lock().retiring_owner = Some(1);
    assert!(
        device
            .with_passive_recovery_destination(|| panic!("must not publish"))
            .is_err()
    );
    device.state.lock().retiring_owner = None;
    device.with_passive_recovery_destination(|| ()).unwrap();
}
