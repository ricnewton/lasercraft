//! Actual connector worker TLS destructor proves foreground owner waits for its tail.
use super::Harness;
use lasercraft::{
    device::{ConnectionState, DeviceOwner},
    session::{NetworkServices, SessionDependencies, SessionOwner},
    text::FontRegistry,
    transport::{
        ConnectionRole, IdentityEndpoint, TransportError,
        connector::{ByteStreamConnector, PendingByteStream},
        time::TransportTime,
    },
};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    cell::RefCell,
    path::PathBuf,
    sync::{Arc, Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};
struct Tail {
    entered: mpsc::Sender<thread::ThreadId>,
    release: mpsc::Receiver<()>,
    exited: mpsc::Sender<()>,
}
impl Drop for Tail {
    fn drop(&mut self) {
        let _ = self.entered.send(thread::current().id());
        let _ = self.release.recv();
        let _ = self.exited.send(());
    }
}
thread_local! {static TAIL:RefCell<Option<Tail>>=const{RefCell::new(None)};}
struct Connector {
    inner: Arc<dyn ByteStreamConnector>,
    tail: Mutex<Option<Tail>>,
}
impl Connector {
    fn install(&self) {
        let tail = self
            .tail
            .lock()
            .unwrap()
            .take()
            .expect("one actual connection worker");
        TAIL.with(|slot| {
            assert!(slot.borrow().is_none());
            *slot.borrow_mut() = Some(tail);
        });
    }
}
impl ByteStreamConnector for Connector {
    fn connect(
        &self,
        e: &IdentityEndpoint,
        r: ConnectionRole,
        t: Duration,
        d: Instant,
    ) -> Result<Box<dyn PendingByteStream>, TransportError> {
        self.install();
        self.inner.connect(e, r, t, d)
    }
    fn connect_with_time(
        &self,
        e: &IdentityEndpoint,
        r: ConnectionRole,
        t: Duration,
        d: Instant,
        c: Arc<dyn TransportTime>,
    ) -> Result<Box<dyn PendingByteStream>, TransportError> {
        self.install();
        self.inner.connect_with_time(e, r, t, d, c)
    }
}
struct Helper(Option<thread::JoinHandle<(bool, bool, bool)>>);
impl Drop for Helper {
    fn drop(&mut self) {
        if let Some(h) = self.0.take() {
            let _ = h.join();
        }
    }
}
#[test]
fn foreground_session_owner_waits_for_actual_connector_thread_local_tail() {
    let base = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/reliability/clock-build")
        });
    let out = base
        .join("owner-join-tail")
        .join(format!("{:032x}", rand::random::<u128>()));
    let mut h = Harness::new_controlled(&out).unwrap();
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let (exited_tx, exited_rx) = mpsc::channel();
    let (returned_tx, returned_rx) = mpsc::channel();
    // Helper always releases the actual TLS gate before returning, even if entry
    // or the join assertion fails. It is itself retained and joined on every path.
    let mut helper = Helper(Some(thread::spawn(move || {
        let entered = entered_rx.recv_timeout(Duration::from_secs(5)).is_ok();
        let early = returned_rx.recv_timeout(Duration::from_millis(100)).is_ok();
        let _ = release_tx.send(());
        let exited = exited_rx.recv_timeout(Duration::from_secs(5)).is_ok();
        (entered, early, exited)
    })));
    let mut runtime = h.transport_runtime();
    runtime.connector = Arc::new(Connector {
        inner: runtime.connector,
        tail: Mutex::new(Some(Tail {
            entered: entered_tx,
            release: release_rx,
            exited: exited_tx,
        })),
    });
    let owner = SessionOwner::new_with_dependencies(SessionDependencies {
        device: DeviceOwner::new_with_runtime(None, runtime),
        fonts: FontRegistry::bundled(),
        network_services: NetworkServices::Disabled,
    })
    .unwrap();
    let s = owner.client();
    let configured=s.action("configure_guest_device",json!({"expected_connection_epoch":s.device_connection_snapshot().epoch,"ip":"127.0.0.1","port":28900,"leaf_sha256":format!("{:x}",Sha256::digest(include_bytes!("../../../simulator/certs/localhost-cert.der"))),"timezone":"UTC","expected_identity":{"machine_type":"M1 Ultra","laser_power":20.0,"firmware":"m1-ultra-workflow-1"}}),false);
    assert!(configured.ok, "{configured:?}");
    let connected = s.action(
        "connect_device",
        json!({"expected_connection_epoch":s.device_connection_snapshot().epoch}),
        false,
    );
    assert!(connected.ok, "{connected:?}");
    let deadline = Instant::now() + Duration::from_secs(5);
    while s.device_connection_snapshot().state != ConnectionState::Connected {
        assert!(Instant::now() < deadline);
        thread::yield_now();
    }
    let clock = h.clock().unwrap();
    let before = clock.now();
    drop(owner);
    let _ = returned_tx.send(());
    let result = helper.0.take().unwrap().join();
    // Collect cleanup outcomes BEFORE asserting the tail proof, including on the
    // deliberate detached-handle negative control.
    let peers = h.close_connections();
    let shutdown = h.shutdown();
    let result = result.unwrap();
    std::fs::write(out.join("result.json"),serde_json::to_vec_pretty(&json!({"tls_entered":result.0,"owner_returned_before_release":result.1,"tls_exited":result.2,"peer_result":format!("{peers:?}"),"shutdown":format!("{shutdown:?}"),"virtual_clock_unchanged":clock.now()==before,"test_sha256":format!("{:x}",Sha256::digest(include_bytes!("owner_join_tail_tests.rs"))),"owner_work_sha256":format!("{:x}",Sha256::digest(include_bytes!("../../../src/device/owner_work.rs")))})).unwrap()).unwrap();
    assert!(
        result.0,
        "actual connector worker must enter TLS destructor"
    );
    assert!(result.2, "TLS destructor must finish after release");
    assert_eq!(peers.unwrap().len(), 1);
    shutdown.unwrap();
    assert_eq!(clock.now(), before);
    assert!(
        !result.1,
        "foreground owner returned before actual TLS worker tail was released"
    );
}
