//! The published device snapshot: read without the device lock, one sequence
//! step per change, and republished when a worker finishes outside the lock.
use super::*;
use crate::device::ConnectionState;

#[test]
fn device_snapshot_reads_without_the_device_lock() {
    let (owner, calls) = owner();
    let h = owner.client();
    let before = h.device();
    assert_eq!(before.connection, h.device_connection_snapshot());
    assert_eq!(before.settings, h.device_settings_snapshot());
    let held = Held::new(&h, true);
    assert_eq!(h.device(), before);
    assert!(held.finish());
    // Releasing the lock without a change publishes nothing new.
    assert_eq!(h.device().sequence, before.sequence);
    drop(owner);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}

#[test]
fn device_snapshot_follows_a_failed_connection_to_its_worker_tail() {
    let (owner, calls) = owner();
    let h = owner.client();
    let mut device = h.subscribe_device();
    let address = "127.0.0.1:28900".parse().unwrap();
    let configured = h.device.configure_discovered_simulator(address, 0).unwrap();
    assert!(device.has_changed().unwrap());
    let published = device.borrow_and_update().clone();
    assert_eq!(published.connection, configured);
    h.device.connect_expected(configured.epoch).unwrap();
    // The connection worker fails against NoNetwork; only its custody
    // observer can publish the end of its tail.
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let mut sequence = published.sequence;
    loop {
        let current = device.borrow_and_update().clone();
        assert!(current.sequence >= sequence);
        sequence = current.sequence;
        if current.connection.state == ConnectionState::Failed
            && current.connection.pending_operation.is_none()
        {
            assert_eq!(current.connection, h.device_connection_snapshot());
            break;
        }
        assert!(std::time::Instant::now() < deadline, "{current:?}");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(calls.load(Ordering::SeqCst) >= 1);
    drop(owner);
}
