//! Public lifetime contracts; synthetic connector never creates a socket.
// Reads /proc/thread-self to name the connecting worker.
#![cfg(target_os = "linux")]
use lasercraft::device_error::DeviceError::Refused;
use lasercraft::machine::Machine;
use lasercraft::session::SHUTDOWN_LIMIT;
use lasercraft::{
    device::{DeviceOwner, DeviceService, GuestProfileSetup},
    identity::ExpectedIdentity,
    transport::{
        ConnectionRole, IdentityEndpoint, TransportError,
        connector::{ByteStreamConnector, PendingByteStream},
    },
};
use std::{
    sync::{Arc, Mutex, mpsc},
    time::{Duration, Instant},
};

#[test]
fn connector_drops_last_captured_client_while_external_owner_drains_actual_worker() {
    struct Connector {
        client: Mutex<Option<DeviceService>>,
        dropped: mpsc::Sender<usize>,
        finish: Mutex<mpsc::Receiver<()>>,
    }
    impl ByteStreamConnector for Connector {
        fn connect(
            &self,
            _: &IdentityEndpoint,
            _: ConnectionRole,
            _: Duration,
            _: Instant,
        ) -> Result<Box<dyn PendingByteStream>, TransportError> {
            let tid = std::fs::read_link("/proc/thread-self")
                .unwrap()
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .parse()
                .unwrap();
            drop(self.client.lock().unwrap().take().unwrap());
            self.dropped.send(tid).unwrap();
            self.finish
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(3))
                .unwrap();
            Err(TransportError::InvalidConfiguration(
                "synthetic terminal refusal; no socket created",
            ))
        }
    }
    fn send_sync<T: Send + Sync>() {}
    send_sync::<DeviceService>();
    let (dropped, observed) = mpsc::channel();
    let (release, held) = mpsc::channel();
    let connector = Arc::new(Connector {
        client: Mutex::new(None),
        dropped,
        finish: Mutex::new(held),
    });
    let owner = DeviceOwner::new_with_connector(None, connector.clone());
    let client = owner.client();
    client
        .configure_guest(
            GuestProfileSetup {
                ip: "127.0.0.1".parse().unwrap(),
                port: 28900,
                leaf_sha256: "ab".repeat(32),
                timezone: "UTC".into(),
                expected_identity: ExpectedIdentity {
                    machine_type: "M1 Ultra".into(),
                    laser_power: 20.0,
                    firmware: None,
                },
            },
            0,
        )
        .unwrap();
    *connector.client.lock().unwrap() = Some(client.clone());
    client.connect().unwrap();
    let tid = observed.recv_timeout(Duration::from_secs(2)).unwrap();
    let task = std::path::PathBuf::from(format!("/proc/self/task/{tid}"));
    assert!(task.exists());
    let watching = client.clone();
    let observer = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(2);
        while watching.connect() != Err(Refused("device_shutting_down")) {
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
        release.send(()).unwrap();
    });
    let outcome = owner.shutdown(SHUTDOWN_LIMIT);
    observer.join().unwrap();
    assert!(outcome.is_ok(), "{outcome:?}");
    assert!(
        !task.exists(),
        "successful shutdown must join the actual thread tail"
    );
    assert_eq!(client.connect(), Err(Refused("device_shutting_down")));
    drop(owner);
    assert_eq!(client.connect(), Err(Refused("device_owner_closed")));
    assert!(connector.client.lock().unwrap().is_none());
}

thread_local! {
    static CALLER_OWNER: std::cell::RefCell<Option<lasercraft::session::SessionOwner>> = const { std::cell::RefCell::new(None) };
}
#[test]
fn synchronous_provider_can_drop_external_owner_without_late_publication_or_self_wait() {
    use lasercraft::{
        material_provider::{MaterialCancellation, MaterialProvider, MaterialRequest},
        session::{NetworkServices, SessionDependencies, SessionOwner},
        text::FontRegistry,
    };
    struct Provider {
        drop_owner: bool,
        calls: Mutex<Vec<MaterialRequest>>,
    }
    impl MaterialProvider for Provider {
        fn request(
            &self,
            request: &MaterialRequest,
            cancel: &MaterialCancellation,
        ) -> Result<Vec<u8>, String> {
            self.calls.lock().unwrap().push(request.clone());
            if self.drop_owner {
                let owner = CALLER_OWNER.with(|slot| slot.borrow_mut().take().unwrap());
                drop(owner);
                assert!(cancel.is_cancelled());
            }
            let MaterialRequest::Detail { material_id } = request else {
                panic!("unexpected provider request")
            };
            Ok(serde_json::to_vec(&serde_json::json!({"code":0,"data":{"id":material_id,"channel":"xtool","name":{"en":"Independent material"},"thickness":3,"machineParas":[]}})).unwrap())
        }
    }
    fn dependencies() -> SessionDependencies {
        SessionDependencies {
            device: DeviceOwner::new(None),
            fonts: FontRegistry::bundled(),
            network_services: NetworkServices::Disabled,
        }
    }
    let provider = Arc::new(Provider {
        drop_owner: true,
        calls: Mutex::new(Vec::new()),
    });
    let owner =
        SessionOwner::new_with_dependencies_and_material_provider(dependencies(), provider.clone())
            .unwrap();
    let client = owner.client();
    let before = client.editor_snapshot();
    CALLER_OWNER.with(|slot| *slot.borrow_mut() = Some(owner));
    let started = std::time::Instant::now();
    let result = client.request(lasercraft::session::LiveRequest {
        action: "material_recipes".into(),
        arguments: serde_json::json!({"material_id":7,"limit":1}),
        expected_document_id: None,
        expected_revision: None,
        discard_document_id: None,
    });
    // Dropping the owner inside its own provider call never waits for itself.
    assert!(
        started.elapsed() < SHUTDOWN_LIMIT / 2,
        "{:?}",
        started.elapsed()
    );
    assert_eq!(
        result.code.as_deref(),
        Some("session_work_closed"),
        "{result:?}"
    );
    assert_eq!(client.editor().catalogue_digest, None);
    assert_eq!(client.editor_snapshot(), before);
    assert_eq!(
        *provider.calls.lock().unwrap(),
        vec![MaterialRequest::Detail { material_id: 7 }]
    );
    let next = client.request(lasercraft::session::LiveRequest {
        action: "material_recipes".into(),
        arguments: serde_json::json!({"material_id":7,"limit":1}),
        expected_document_id: None,
        expected_revision: None,
        discard_document_id: None,
    });
    assert_eq!(next.code.as_deref(), Some("session_work_closed"));
    assert_eq!(provider.calls.lock().unwrap().len(), 1);
    let recovered = Arc::new(Provider {
        drop_owner: false,
        calls: Mutex::new(Vec::new()),
    });
    let next_owner = SessionOwner::new_with_dependencies_and_material_provider(
        dependencies(),
        recovered.clone(),
    )
    .unwrap();
    let next_client = next_owner.client();
    let result = next_client.request(lasercraft::session::LiveRequest {
        action: "material_recipes".into(),
        arguments: serde_json::json!({"material_id":7,"limit":1}),
        expected_document_id: None,
        expected_revision: None,
        discard_document_id: None,
    });
    assert!(result.ok, "{result:?}");
    assert_eq!(
        *recovered.calls.lock().unwrap(),
        vec![MaterialRequest::Detail { material_id: 7 }]
    );
    next_owner.shutdown(SHUTDOWN_LIMIT).unwrap();
}
