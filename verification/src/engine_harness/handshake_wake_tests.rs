//! Real retained admission over a pre-created byte peer; existing wake before HTTP.
use super::controlled_tests::{call, credentials, endpoint, expected};
use super::*;
use lasercraft::transport::{
    ConnectionInterrupt, TransportRuntime, connect_retained_expected_with_runtime,
};
use std::{
    io::{Read, Write},
    path::PathBuf,
    sync::Mutex,
};
struct SavedPending(Mutex<Option<Box<dyn PendingByteStream>>>);
impl ByteStreamConnector for SavedPending {
    fn connect(
        &self,
        _: &IdentityEndpoint,
        _: ConnectionRole,
        _: Duration,
        _: Instant,
    ) -> Result<Box<dyn PendingByteStream>, TransportError> {
        self.0
            .lock()
            .unwrap()
            .take()
            .ok_or(TransportError::InvalidConfiguration(
                "single pending consumed",
            ))
    }
    fn connect_with_time(
        &self,
        e: &IdentityEndpoint,
        r: ConnectionRole,
        t: Duration,
        d: Instant,
        _: Arc<dyn TransportTime>,
    ) -> Result<Box<dyn PendingByteStream>, TransportError> {
        self.connect(e, r, t, d)
    }
}
#[test]
fn pre_http_wake_preserves_real_instruction_admission_and_join() {
    let output = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/reliability"))
        .join("handshake-wake")
        .join(format!("{:032x}", rand::random::<u128>()));
    let mut h = Harness::new_controlled(&output).unwrap();
    let clock = h.clock().unwrap();
    let e = endpoint();
    let p = h
        .connector()
        .connect_with_time(
            &IdentityEndpoint {
                address: e.address,
                server_name: e.address.ip().to_string(),
                session_id: e.session_id.clone(),
                origin: e.origin.clone(),
                leaf_sha256: e.leaf_sha256,
            },
            ConnectionRole::Instruction,
            Duration::from_secs(3),
            clock.now() + Duration::from_secs(8),
            clock.clone(),
        )
        .unwrap();
    h.hold_output(true).unwrap();
    h.hold_output(false).unwrap();
    wait(|| {
        h.connector.workers.lock().unwrap()[0]
            .handshake_interrupts
            .load(Ordering::SeqCst)
            > 0
    });
    let admitted = connect_retained_expected_with_runtime(
        &e,
        credentials(),
        call(),
        clock.now(),
        &ConnectionInterrupt::new(),
        Some(&expected()),
        TransportRuntime {
            connector: Arc::new(SavedPending(Mutex::new(Some(p)))),
            time: clock.clone(),
        },
    );
    let error = admitted.as_ref().err().map(|e| format!("{e:?}"));
    let ok = admitted.is_ok();
    drop(admitted);
    let joined = h.close_connections();
    let join_error = joined.as_ref().err().cloned();
    let shutdown = h.shutdown();
    std::fs::write(output.join("result.json"),serde_json::to_vec_pretty(&serde_json::json!({"admission_ok":ok,"admission_error":error,"bridge_error":join_error,"shutdown_error":shutdown.as_ref().err(),"actual_product_advance_ms":0})).unwrap()).unwrap();
    eprintln!("Handshake wake evidence: {}", output.display());
    assert!(joined.is_ok(), "exact bridge error: {joined:?}");
    assert!(ok, "actual admission failure: {error:?}");
    assert_eq!(joined.unwrap().len(), 1);
    shutdown.unwrap();
    assert_eq!(clock.active_timers(), 0);
}

fn wait(mut f: impl FnMut() -> bool) {
    let until = Instant::now() + Duration::from_secs(5);
    while !f() {
        assert!(Instant::now() < until, "handshake infrastructure watchdog");
        thread::yield_now();
    }
}
fn raw(h: &Harness) -> Box<dyn PendingByteStream> {
    let e = endpoint();
    h.connector()
        .connect_with_time(
            &IdentityEndpoint {
                address: e.address,
                server_name: e.address.ip().to_string(),
                session_id: e.session_id,
                origin: e.origin,
                leaf_sha256: e.leaf_sha256,
            },
            ConnectionRole::Instruction,
            Duration::from_secs(3),
            h.clock().unwrap().now() + Duration::from_secs(8),
            h.clock().unwrap(),
        )
        .unwrap()
}
fn fixture(label: &str) -> (Harness, PathBuf) {
    let path = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/reliability"))
        .join("handshake-wake")
        .join(format!("{label}-{:032x}", rand::random::<u128>()));
    (Harness::new_controlled(&path).unwrap(), path)
}
#[test]
fn partial_http_prefix_survives_wake_without_reparse_or_deadline_refresh() {
    let (mut h, path) = fixture("partial");
    let clock = h.clock().unwrap();
    let p = raw(&h);
    wait(|| clock.active_timers() == 2);
    let registrations = clock.observe_registrations().unwrap();
    let mut stream = p
        .establish_with_time(
            Duration::from_secs(1),
            clock.now() + Duration::from_secs(8),
            clock.clone(),
        )
        .unwrap();
    let e = endpoint();
    let request = format!(
        "GET /websocket?function=instruction&id={} HTTP/1.1\r\nHost: 127.0.0.1:28900\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\nOrigin: {}\r\n\r\n",
        e.session_id, e.origin
    );
    let split = request.find(" HTTP/1.1").unwrap() + 3;
    stream.write_all(&request.as_bytes()[..split]).unwrap();
    let receipt = registrations.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(
        receipt.deadline,
        clock.now() + Duration::from_secs(3),
        "new read proves authored prefix consumed"
    );
    h.hold_output(true).unwrap();
    h.hold_output(false).unwrap();
    wait(|| {
        h.connector.workers.lock().unwrap()[0]
            .handshake_interrupts
            .load(Ordering::SeqCst)
            > 0
    });
    stream.write_all(&request.as_bytes()[split..]).unwrap();
    let mut response = Vec::new();
    while !response.ends_with(b"\r\n\r\n") {
        let mut bytes = [0; 256];
        let n = stream.read(&mut bytes).unwrap();
        assert!(n > 0, "HTTP EOF");
        response.extend_from_slice(&bytes[..n]);
        assert!(response.len() < 4096);
    }
    let response = String::from_utf8(response).unwrap();
    assert!(response.starts_with("HTTP/1.1 101"));
    assert!(
        response
            .to_ascii_lowercase()
            .contains("sec-websocket-accept: s3pplmbitxaq9kygzzhzrbk+xoo=")
    );
    std::fs::write(path.join("partial-http.json"),serde_json::to_vec_pretty(&serde_json::json!({"request":request,"split":split,"read_timer_id":receipt.id,"original_deadline":"3s, unchanged zero product advance","response":response})).unwrap()).unwrap();
    drop(stream);
    let joined = h.close_connections().unwrap();
    assert_eq!(joined.len(), 1);
    h.shutdown().unwrap();
    assert_eq!(clock.active_timers(), 0);
}
#[test]
fn incomplete_http_original_deadline_still_errors_at_exact_three_seconds() {
    let (mut h, path) = fixture("deadline");
    let clock = h.clock().unwrap();
    let p = raw(&h);
    wait(|| clock.active_timers() == 2);
    let at = clock.now();
    h.hold_output(true).unwrap();
    h.hold_output(false).unwrap();
    wait(|| {
        h.connector.workers.lock().unwrap()[0]
            .handshake_interrupts
            .load(Ordering::SeqCst)
            > 0
    });
    clock.observe_registrations().unwrap();
    h.advance(Duration::from_millis(2999)).unwrap();
    assert!(h.connector.workers.lock().unwrap()[0].done.is_empty());
    h.advance(Duration::from_millis(1)).unwrap();
    wait(|| !h.connector.workers.lock().unwrap()[0].done.is_empty());
    assert_eq!(clock.now(), at + Duration::from_secs(3));
    let joined = h.close_connections();
    assert!(
        joined
            .as_ref()
            .unwrap_err()
            .contains("HTTP handshake deadline")
    );
    std::fs::write(
        path.join("deadline.json"),
        serde_json::to_vec_pretty(
            &serde_json::json!({"before_ms":2999,"boundary_ms":3000,"error":joined.unwrap_err()}),
        )
        .unwrap(),
    )
    .unwrap();
    drop(p);
    assert!(
        h.shutdown()
            .unwrap_err()
            .contains("HTTP handshake deadline")
    );
    assert_eq!(clock.active_timers(), 0);
}
#[test]
fn explicit_close_during_incomplete_http_releases_worker_without_time_advance() {
    let (mut h, _) = fixture("close");
    let clock = h.clock().unwrap();
    let p = raw(&h);
    wait(|| clock.active_timers() == 2);
    let at = clock.now();
    p.control().interrupt().unwrap();
    wait(|| !h.connector.workers.lock().unwrap()[0].done.is_empty());
    drop(p);
    assert_eq!(h.close_connections().unwrap().len(), 1);
    h.shutdown().unwrap();
    assert_eq!(clock.now(), at);
    assert_eq!(clock.active_timers(), 0);
}
#[test]
fn malformed_http_failure_is_not_hidden_by_failed_stream_drop() {
    let (mut h, path) = fixture("malformed");
    let clock = h.clock().unwrap();
    let p = raw(&h);
    let mut stream = p
        .establish_with_time(
            Duration::from_secs(1),
            clock.now() + Duration::from_secs(8),
            clock.clone(),
        )
        .unwrap();
    stream.write_all(b"THIS IS NOT HTTP\r\n\r\n").unwrap();
    wait(|| !h.connector.workers.lock().unwrap()[0].done.is_empty());
    let joined = h.close_connections();
    assert!(
        joined.is_err(),
        "malformed HTTP must retain its actual error"
    );
    std::fs::write(
        path.join("malformed.json"),
        serde_json::to_vec_pretty(&serde_json::json!({"actual_error":joined.unwrap_err()}))
            .unwrap(),
    )
    .unwrap();
    drop(stream);
    assert!(h.shutdown().unwrap_err().contains("httparse"));
    assert_eq!(clock.active_timers(), 0);
}
