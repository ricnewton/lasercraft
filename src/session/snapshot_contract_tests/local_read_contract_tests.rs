//! CT4 finite local projections. No private observation/state seeding.
//! Discovery's inner snapshot mutex is blocking; only the Session gate is try-lock.
use super::*;
use crate::device_error::DeviceError::Refused;
use std::{thread, time::Instant};
#[test]
fn runtime_review_reads_the_published_admission_without_waiting() {
    for device in [false, true] {
        let (owner, calls) = owner();
        let h = owner.client();
        h.add_rectangle(10., 20., 30., 40.).unwrap();
        let before = h.editor_snapshot();
        let review = || h.runtime_admission_review().unwrap_err();
        assert_eq!(review(), Refused("runtime_read_required"));
        let held = Held::new(&h, device);
        let during = review();
        let released = held.finish();
        assert!(
            released,
            "contention ended by explicit release, not watchdog"
        );
        assert_eq!(during, Refused("runtime_read_required"));
        assert_eq!(h.editor_snapshot(), before);
        drop(owner);
        assert_eq!(review(), Refused("runtime_read_required"));
        assert_eq!(calls.load(Ordering::SeqCst), 0);
    }
}

#[test]
fn completed_discovery_try_projection_survives_session_contention_and_owner_drop() {
    let network = crate::device_discovery::MemoryDiscovery::device(
        "127.0.0.1:25353".parse().unwrap(),
        json!({"deviceIp":"127.0.0.1","ip":"127.0.0.1","deviceCode":"ZH009","deviceId":"lasercraft-simulator","deviceSn":"SIMULATOR-M1-ULTRA-0001","deviceName":"Literal CT2 simulator","firmwareVersion":"m1-ultra-workflow-1"}),
    );
    let calls = Arc::new(AtomicUsize::new(0));
    let foreground = SessionOwner::new_with_dependencies(SessionDependencies {
        device: crate::device::DeviceOwner::new_with_connector(
            None,
            Arc::new(NoNetwork(calls.clone())),
        )
        .with_discovery(network.network()),
        fonts: Arc::new(
            crate::text::FontRegistry::from_faces(vec![crate::text::FontFaceInput {
                bytes: include_bytes!("../../../crates/model/assets/fonts/Lato-Regular.ttf")
                    .to_vec(),
                face_index: 0,
            }])
            .unwrap(),
        ),
        network_services: NetworkServices::Enabled,
    })
    .unwrap();
    let h = foreground.client();
    let before = h.editor_snapshot();
    let initial = h.device_discovery_snapshot();
    assert_eq!(initial.phase, crate::device_discovery::DiscoveryPhase::Idle);
    let reply=h.action("discover_devices",json!({"address":"127.0.0.1","expected_connection_epoch":h.device_connection_snapshot().epoch}),false);
    assert!(reply.ok, "{reply:?}");
    let end = Instant::now() + Duration::from_secs(5);
    let complete = loop {
        let snapshot = h.device_discovery_snapshot();
        if snapshot.phase != crate::device_discovery::DiscoveryPhase::Searching {
            break snapshot;
        }
        assert!(Instant::now() < end, "bounded discovery watchdog");
        thread::sleep(Duration::from_millis(1));
    };
    let requests = network.take_requests();
    let to_device = |(target, _): &&(std::net::SocketAddrV4, Vec<u8>)| target.port() == 25353;
    assert_eq!(requests.iter().filter(to_device).count(), 1);
    assert_eq!(
        complete.phase,
        crate::device_discovery::DiscoveryPhase::Complete
    );
    assert_eq!(complete.generation, initial.generation + 1);
    assert_eq!(complete.error, None);
    assert_eq!(complete.candidates.len(), 1);
    let c = &complete.candidates[0];
    assert_eq!(
        c.address,
        "127.0.0.1".parse::<std::net::Ipv4Addr>().unwrap()
    );
    assert_eq!(
        (
            &*c.name,
            &*c.device_code,
            &*c.device_id,
            &*c.serial,
            &*c.firmware
        ),
        (
            "Literal CT2 simulator",
            "ZH009",
            "lasercraft-simulator",
            "SIMULATOR-M1-ULTRA-0001",
            "m1-ultra-workflow-1"
        )
    );
    assert_eq!(
        c.trust,
        crate::device_discovery::DeviceTrust::KnownSimulator
    );
    assert!(!c.id.is_empty()); // engine ID is opaque, exact cached value below
    assert_eq!(h.device_discovery_snapshot(), complete);
    let held = Held::new(&h, false);
    let while_held = h.device_discovery_snapshot();
    let released = held.finish();
    assert!(released);
    assert_eq!(
        while_held, complete,
        "the publication needs no session lock"
    );
    assert_eq!(h.editor_snapshot(), before);
    drop(foreground);
    assert_eq!(h.device_discovery_snapshot(), complete);
    assert_eq!(h.editor_snapshot(), before);
    let refused=h.action("discover_devices",json!({"address":"127.0.0.1","expected_connection_epoch":h.device_connection_snapshot().epoch}),false);
    assert!(!refused.ok);
    assert_eq!(refused.code.as_deref(), Some("session_work_closed"));
    assert_eq!(h.device_discovery_snapshot(), complete);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    println!(
        "CT4 completed literal scan; published cache while Session busy; exact released/OwnerDrop cache; one discovery request; connector calls zero"
    );
}
