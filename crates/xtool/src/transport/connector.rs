//! Byte establishment below the shared WebSocket and admission protocol.
use super::*;

pub trait ByteStream: io::Read + io::Write + Send {}
impl<T: io::Read + io::Write + Send> ByteStream for T {}

/// A connected raw transport. Common admission attaches its control and arms
/// the deadline watchdog before calling establish (which performs TLS for TCP).
/// The returned control must remain bound to the established byte stream.
pub trait PendingByteStream: Send {
    fn establish_with_time(
        self: Box<Self>,
        io_timeout: Duration,
        deadline: Instant,
        time: Arc<dyn super::time::TransportTime>,
    ) -> Result<Box<dyn ByteStream>, TransportError> {
        if !time.is_system() {
            return Err(TransportError::InvalidConfiguration(
                "connector does not support controlled time",
            ));
        }
        self.establish(io_timeout, deadline)
    }
    fn control(&self) -> IoControlHandle;
    fn establish(
        self: Box<Self>,
        io_timeout: Duration,
        deadline: Instant,
    ) -> Result<Box<dyn ByteStream>, TransportError>;
}

/// Explicit construction dependency, not admission authority. Implementations
/// establish only byte streams; WebSocket/authentication/domain guards stay in
/// the shared transport. Connect must obey its connect and overall deadlines.
pub trait ByteStreamConnector: Send + Sync {
    /// Controlled implementations must use this exact clock for all waits. The
    /// default refuses before connecting, including for the real TCP adapter.
    fn connect_with_time(
        &self,
        endpoint: &IdentityEndpoint,
        role: ConnectionRole,
        connect_timeout: Duration,
        deadline: Instant,
        time: Arc<dyn super::time::TransportTime>,
    ) -> Result<Box<dyn PendingByteStream>, TransportError> {
        if !time.is_system() {
            return Err(TransportError::InvalidConfiguration(
                "connector does not support controlled time",
            ));
        }
        self.connect(endpoint, role, connect_timeout, deadline)
    }
    fn connect(
        &self,
        endpoint: &IdentityEndpoint,
        role: ConnectionRole,
        connect_timeout: Duration,
        deadline: Instant,
    ) -> Result<Box<dyn PendingByteStream>, TransportError>;
    /// The unverified SHA-256 of the device's TLS leaf certificate, for an
    /// enrollment review only (see [`observe_device_certificate`]).
    /// Connectors that cannot observe certificates refuse.
    fn observe_certificate(&self, _address: SocketAddr) -> Result<[u8; 32], TransportError> {
        Err(TransportError::InvalidConfiguration(
            "connector cannot observe certificates",
        ))
    }
}

/// Default production connector, preserving endpoint-specific pin verification
/// and TLS proof of private-key possession.
pub struct TcpTlsConnector;

struct PendingTcp {
    endpoint: IdentityEndpoint,
    tcp: Arc<TcpStream>,
    control: IoControlHandle,
}

impl ByteStreamConnector for TcpTlsConnector {
    fn observe_certificate(&self, address: SocketAddr) -> Result<[u8; 32], TransportError> {
        observe_device_certificate(address)
    }
    fn connect(
        &self,
        endpoint: &IdentityEndpoint,
        _role: ConnectionRole,
        connect_timeout: Duration,
        deadline: Instant,
    ) -> Result<Box<dyn PendingByteStream>, TransportError> {
        let tcp = Arc::new(
            TcpStream::connect_timeout(
                &endpoint.address,
                connect_timeout.min(remaining(deadline)?),
            )
            .map_err(|error| io_error(error, deadline))?,
        );
        // Requests and replies are small: send each at once rather than
        // waiting for the peer's acknowledgement (Nagle), which on macOS
        // stalls a write by up to the delayed-acknowledgement time.
        tcp.set_nodelay(true)
            .map_err(|error| io_error(error, deadline))?;
        let control = IoControlHandle::from_tcp(&tcp);
        Ok(Box::new(PendingTcp {
            endpoint: endpoint.clone(),
            tcp,
            control,
        }))
    }
}

impl PendingByteStream for PendingTcp {
    fn control(&self) -> IoControlHandle {
        self.control.clone()
    }

    fn establish(
        self: Box<Self>,
        io_timeout: Duration,
        deadline: Instant,
    ) -> Result<Box<dyn ByteStream>, TransportError> {
        let Self {
            endpoint,
            tcp,
            control,
        } = *self;
        tcp.set_nodelay(true).map_err(TransportError::Io)?;
        set_socket_timeout(&control, io_timeout, deadline)?;
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let verifier = Arc::new(PinnedVerifier {
            leaf_sha256: endpoint.leaf_sha256,
            algorithms: provider.signature_verification_algorithms,
        });
        let tls_config = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(TransportError::Tls)?
            .dangerous()
            .with_custom_certificate_verifier(verifier)
            .with_no_client_auth();
        let server_name = ServerName::try_from(endpoint.server_name)
            .map_err(|_| TransportError::InvalidConfiguration("invalid TLS server name"))?;
        let mut connection = ClientConnection::new(Arc::new(tls_config), server_name)
            .map_err(TransportError::Tls)?;
        let mut tcp = Tcp(tcp);
        super::dbg109("client tls start");
        while connection.is_handshaking() {
            set_socket_timeout(&control, io_timeout, deadline)?;
            connection
                .complete_io(&mut tcp)
                .map_err(|error| io_error(error, deadline))?;
        }
        super::dbg109("client tls done");
        Ok(Box::new(StreamOwned::new(connection, tcp)))
    }
}

/// A socket read or write past its timeout fails with WouldBlock on Unix and
/// TimedOut on Windows. The transport retries WouldBlock and keeps its
/// TLS and WebSocket state, so report both that way.
pub(super) struct Tcp(pub(super) Arc<TcpStream>);
fn timeout_as_would_block(error: io::Error) -> io::Error {
    if error.kind() == io::ErrorKind::TimedOut {
        io::ErrorKind::WouldBlock.into()
    } else {
        error
    }
}
impl io::Read for Tcp {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        (&*self.0).read(buf).map_err(timeout_as_would_block)
    }
}
impl io::Write for Tcp {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        (&*self.0).write(buf).map_err(timeout_as_would_block)
    }
    fn flush(&mut self) -> io::Result<()> {
        (&*self.0).flush().map_err(timeout_as_would_block)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        collections::VecDeque,
        io::{Cursor, Read, Write},
    };

    // Test-only bounded full-duplex BYTE pipe, using the standard channel API.
    // Both sides run real Tungstenite handshakes/framing. No request dispatch,
    // response correlation or application admission is implemented by the pipe.
    struct PipeClosure {
        closed: AtomicBool,
        wake: [mpsc::SyncSender<Vec<u8>>; 2],
    }
    struct PipeControl {
        closure: Arc<PipeClosure>,
        read_timeout: Mutex<Option<Duration>>,
    }
    impl IoControl for PipeControl {
        fn interrupt(&self) -> io::Result<()> {
            self.closure.closed.store(true, Ordering::Release);
            for wake in &self.closure.wake {
                let _ = wake.try_send(Vec::new());
            }
            Ok(())
        }
        fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
            *self.read_timeout.lock().unwrap() = timeout;
            Ok(())
        }
        fn set_write_timeout(&self, _: Option<Duration>) -> io::Result<()> {
            Ok(())
        }
    }
    struct Pipe {
        control: Arc<PipeControl>,
        incoming: mpsc::Receiver<Vec<u8>>,
        outgoing: mpsc::SyncSender<Vec<u8>>,
        pending: Cursor<Vec<u8>>,
    }
    impl Read for Pipe {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if buf.is_empty() || self.control.closure.closed.load(Ordering::Acquire) {
                return Ok(0);
            }
            if self.pending.position() < self.pending.get_ref().len() as u64 {
                return self.pending.read(buf);
            }
            let timeout = self
                .control
                .read_timeout
                .lock()
                .unwrap()
                .unwrap_or(Duration::from_secs(2));
            let bytes = self
                .incoming
                .recv_timeout(timeout)
                .map_err(|error| match error {
                    mpsc::RecvTimeoutError::Timeout => io::Error::from(io::ErrorKind::TimedOut),
                    mpsc::RecvTimeoutError::Disconnected => {
                        io::Error::from(io::ErrorKind::UnexpectedEof)
                    }
                })?;
            self.pending = Cursor::new(bytes);
            self.pending.read(buf)
        }
    }
    impl Write for Pipe {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if self.control.closure.closed.load(Ordering::Acquire) {
                return Err(io::ErrorKind::BrokenPipe.into());
            }
            self.outgoing
                .try_send(bytes.to_vec())
                .map_err(|error| match error {
                    mpsc::TrySendError::Full(_) => io::Error::from(io::ErrorKind::WouldBlock),
                    mpsc::TrySendError::Disconnected(_) => {
                        io::Error::from(io::ErrorKind::BrokenPipe)
                    }
                })?;
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    fn pipe() -> (Pipe, Pipe) {
        let (a_tx, a_rx) = mpsc::sync_channel(32);
        let (b_tx, b_rx) = mpsc::sync_channel(32);
        let closure = Arc::new(PipeClosure {
            closed: AtomicBool::new(false),
            wake: [a_tx.clone(), b_tx.clone()],
        });
        let make_control = || {
            Arc::new(PipeControl {
                closure: closure.clone(),
                read_timeout: Mutex::new(None),
            })
        };
        (
            Pipe {
                control: make_control(),
                incoming: a_rx,
                outgoing: b_tx,
                pending: Cursor::new(Vec::new()),
            },
            Pipe {
                control: make_control(),
                incoming: b_rx,
                outgoing: a_tx,
                pending: Cursor::new(Vec::new()),
            },
        )
    }

    struct PendingPipe {
        pipe: Pipe,
        established: Arc<AtomicBool>,
    }
    impl PendingByteStream for PendingPipe {
        fn establish_with_time(
            self: Box<Self>,
            io_timeout: Duration,
            deadline: Instant,
            _: Arc<dyn super::super::time::TransportTime>,
        ) -> Result<Box<dyn ByteStream>, TransportError> {
            self.establish(io_timeout, deadline)
        }
        fn control(&self) -> IoControlHandle {
            IoControlHandle::new(self.pipe.control.clone())
        }
        fn establish(
            self: Box<Self>,
            _: Duration,
            _: Instant,
        ) -> Result<Box<dyn ByteStream>, TransportError> {
            self.established.store(true, Ordering::Release);
            Ok(Box::new(self.pipe))
        }
    }
    struct PipeConnector {
        streams: Mutex<VecDeque<Pipe>>,
        roles: Mutex<Vec<ConnectionRole>>,
        established: Arc<AtomicBool>,
        cancel_during_connect: Option<ConnectionInterrupt>,
    }
    impl ByteStreamConnector for PipeConnector {
        fn connect_with_time(
            &self,
            endpoint: &IdentityEndpoint,
            role: ConnectionRole,
            timeout: Duration,
            deadline: Instant,
            _: Arc<dyn super::super::time::TransportTime>,
        ) -> Result<Box<dyn PendingByteStream>, TransportError> {
            self.connect(endpoint, role, timeout, deadline)
        }
        fn connect(
            &self,
            _: &IdentityEndpoint,
            role: ConnectionRole,
            _: Duration,
            _: Instant,
        ) -> Result<Box<dyn PendingByteStream>, TransportError> {
            self.roles.lock().unwrap().push(role);
            if let Some(interrupt) = &self.cancel_during_connect {
                interrupt.cancel();
            }
            Ok(Box::new(PendingPipe {
                pipe: self
                    .streams
                    .lock()
                    .unwrap()
                    .pop_front()
                    .ok_or(TransportError::Disconnected)?,
                established: self.established.clone(),
            }))
        }
    }
    fn connector(streams: Vec<Pipe>) -> Arc<PipeConnector> {
        Arc::new(PipeConnector {
            streams: Mutex::new(streams.into()),
            roles: Mutex::new(Vec::new()),
            established: Arc::new(AtomicBool::new(false)),
            cancel_during_connect: None,
        })
    }

    fn endpoint() -> QualificationEndpoint {
        QualificationEndpoint {
            address: "127.0.0.1:28900".parse().unwrap(),
            session_id: "550e8400-e29b-41d4-a716-446655440000".into(),
            origin: "atomm://renderer".into(),
            leaf_sha256: [1; 32],
        }
    }
    fn call() -> TwoStageCall {
        TwoStageCall {
            parity_timestamp_ms: 1,
            parity_transaction_id: 1,
            identity_timestamp_ms: 2,
            identity_transaction_id: 2,
            connect_timeout: Duration::from_secs(1),
            io_timeout: Duration::from_secs(1),
            overall_timeout: Duration::from_secs(2),
        }
    }
    fn credentials() -> Credentials<'static> {
        Credentials {
            user_id: "synthetic-user",
            user_key: "synthetic-key",
            timezone: "UTC",
            token: "synthetic-token",
        }
    }
    fn crc(bytes: &[u8]) -> u16 {
        let mut crc = 0u16;
        for b in bytes {
            crc ^= u16::from(*b);
            for _ in 0..8 {
                crc = (crc >> 1) ^ if crc & 1 == 0 { 0 } else { 0xa001 };
            }
        }
        crc
    }
    fn response(id: u64, code: i64) -> Vec<u8> {
        let body = format!(r#"{{"type":"response","transactionId":{id},"code":{code},"message":"fixture","data":{{"deviceName":"synthetic fixture"}}}}"#).into_bytes();
        let mut frame = vec![0xba, 0xbe, 0, (body.len() >> 8) as u8, body.len() as u8, 4];
        frame.extend_from_slice(&crc(&body).to_be_bytes());
        frame.extend_from_slice(&crc(&frame).to_be_bytes());
        frame.extend(body);
        frame
    }
    // Tungstenite requires its unboxed HTTP ErrorResponse in this callback.
    #[allow(clippy::result_large_err)]
    fn peer(
        stream: Pipe,
        role: ConnectionRole,
        parity_code: i64,
        seen: Arc<Mutex<Vec<serde_json::Value>>>,
    ) -> thread::JoinHandle<()> {
        thread::spawn(move || {
            let mut ws = tungstenite::accept_hdr(
                stream,
                move |request: &tungstenite::handshake::server::Request, response| {
                    let role = match role {
                        ConnectionRole::Instruction => "instruction",
                        ConnectionRole::File => "file_stream",
                    };
                    assert_eq!(
                        request.uri().path_and_query().unwrap().as_str(),
                        format!(
                            "/websocket?function={role}&id=550e8400-e29b-41d4-a716-446655440000"
                        )
                    );
                    assert_eq!(request.headers()["origin"], "atomm://renderer");
                    Ok(response)
                },
            )
            .unwrap();
            while let Ok(Message::Binary(raw)) = ws.read() {
                assert_eq!(raw[..2], [0xba, 0xbe]);
                assert_eq!(raw[5], 4);
                assert_eq!(u16::from_be_bytes([raw[6], raw[7]]), crc(&raw[10..]));
                let request: serde_json::Value = serde_json::from_slice(&raw[10..]).unwrap();
                let id = request["transactionId"].as_u64().unwrap();
                seen.lock().unwrap().push(request);
                if ws
                    .send(Message::binary(response(
                        id,
                        if id == 1 { parity_code } else { 0 },
                    )))
                    .is_err()
                {
                    break;
                }
            }
        })
    }

    #[test]
    fn injected_bytes_use_shared_websocket_admission_and_same_connector_for_file() {
        let (instruction, instruction_peer) = pipe();
        let (file, file_peer) = pipe();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let instruction_task = peer(
            instruction_peer,
            ConnectionRole::Instruction,
            0,
            seen.clone(),
        );
        let file_task = peer(file_peer, ConnectionRole::File, 0, seen.clone());
        let connector = connector(vec![instruction, file]);
        let interrupt = ConnectionInterrupt::new();
        let (session, identity) = connect_retained_expected_with_connector(
            &endpoint(),
            credentials(),
            call(),
            Instant::now(),
            &interrupt,
            None,
            connector.clone(),
        )
        .unwrap();
        assert_eq!(identity.code, 0);
        let mut pair = session.into_file_pair(Instant::now()).unwrap();
        pair.file_cancel_handle().cancel();
        assert_eq!(
            pair._instruction
                .read_identity(3, Instant::now())
                .unwrap()
                .code,
            0
        );
        drop(pair);
        instruction_task.join().unwrap();
        file_task.join().unwrap();
        assert_eq!(
            *connector.roles.lock().unwrap(),
            [ConnectionRole::Instruction, ConnectionRole::File]
        );
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 3);
        assert_eq!(seen[0]["url"], "/v1/user/parity");
        assert_eq!(seen[0]["data"]["userID"], "synthetic-user");
        assert_eq!(seen[1]["url"], "/v1/device/machineInfo");
        assert_eq!(seen[2]["transactionId"], 3);
        assert!(
            interrupt
                .inner
                .registry
                .lock()
                .slots
                .iter()
                .all(Option::is_none)
        );
    }

    #[test]
    fn injected_parity_refusal_sends_no_identity_and_invalid_config_never_connects() {
        let (client, server) = pipe();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let task = peer(server, ConnectionRole::Instruction, 406, seen.clone());
        let connector = connector(vec![client]);
        let result = connect_retained_expected_with_connector(
            &endpoint(),
            credentials(),
            call(),
            Instant::now(),
            &ConnectionInterrupt::new(),
            None,
            connector.clone(),
        );
        let Err(error) = result else {
            panic!("refusal must not admit a session")
        };
        assert_eq!(error.stage, Stage::Parity);
        assert_eq!(error.failure, StageFailure::DeviceCode(406));
        task.join().unwrap();
        assert_eq!(seen.lock().unwrap().len(), 1);
        let mut invalid = endpoint();
        invalid.leaf_sha256 = [0; 32];
        assert!(
            connect_retained_expected_with_connector(
                &invalid,
                credentials(),
                call(),
                Instant::now(),
                &ConnectionInterrupt::new(),
                None,
                connector.clone()
            )
            .is_err()
        );
        assert_eq!(connector.roles.lock().unwrap().len(), 1);
    }

    #[test]
    fn cancellation_attaches_before_establishment_and_prevents_handshake() {
        let (client, _server) = pipe();
        let interrupt = ConnectionInterrupt::new();
        let established = Arc::new(AtomicBool::new(false));
        let connector = Arc::new(PipeConnector {
            streams: Mutex::new(vec![client].into()),
            roles: Mutex::new(Vec::new()),
            established: established.clone(),
            cancel_during_connect: Some(interrupt.clone()),
        });
        let result = connect_retained_expected_with_connector(
            &endpoint(),
            credentials(),
            call(),
            Instant::now(),
            &interrupt,
            None,
            connector,
        );
        let Err(error) = result else {
            panic!("cancellation must not admit a session")
        };
        assert_eq!(error.failure, StageFailure::Cancelled);
        assert!(!established.load(Ordering::Acquire));
        assert!(
            interrupt
                .inner
                .registry
                .lock()
                .slots
                .iter()
                .all(Option::is_none)
        );
    }
    struct ManualTime {
        now: Mutex<Instant>,
        deadlines: Mutex<Vec<(Instant, super::super::time::DeadlineTrigger)>>,
    }
    impl ManualTime {
        fn advance(&self, by: Duration) {
            let now = {
                let mut now = self.now.lock().unwrap();
                *now += by;
                *now
            };
            let due = {
                let mut timers = self.deadlines.lock().unwrap();
                let mut due = Vec::new();
                let mut i = 0;
                while i < timers.len() {
                    if timers[i].0 <= now {
                        due.push(timers.swap_remove(i).1);
                    } else {
                        i += 1;
                    }
                }
                due
            };
            for trigger in due {
                trigger.fire();
            }
        }
    }
    impl super::super::time::TransportTime for ManualTime {
        fn now(&self) -> Instant {
            *self.now.lock().unwrap()
        }
        fn is_system(&self) -> bool {
            false
        }
        fn arm_interrupt(
            &self,
            deadline: Instant,
            control: IoControlHandle,
        ) -> Result<super::super::time::DeadlineLease, TransportError> {
            let (lease, trigger) = super::super::time::DeadlineLease::new(control);
            self.deadlines.lock().unwrap().push((deadline, trigger));
            Ok(lease)
        }
    }
    #[test]
    fn controlled_admission_heartbeat_and_unconverted_operation_refusal() {
        use super::super::time::TransportTime;
        let time = Arc::new(ManualTime {
            now: Mutex::new(Instant::now() + Duration::from_secs(86400)),
            deadlines: Mutex::new(Vec::new()),
        });
        let (client, server) = pipe();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let task = peer(server, ConnectionRole::Instruction, 0, seen.clone());
        let connector = connector(vec![client]);
        let (mut session, _) = connect_retained_expected_with_runtime(
            &endpoint(),
            credentials(),
            call(),
            time.now(),
            &ConnectionInterrupt::new(),
            None,
            TransportRuntime {
                connector: connector.clone(),
                time: time.clone(),
            },
        )
        .unwrap();
        // No waits are virtualized by this tiny fixture. Zero-wait polling tests
        // scheduling/expiry; the independent harness must qualify timed I/O.
        time.advance(Duration::from_millis(2999));
        session.poll_idle(Duration::ZERO).unwrap();
        assert_eq!(seen.lock().unwrap().len(), 2);
        assert_eq!(
            session.read_identity(3, time.now()).unwrap_err().failure,
            StageFailure::InvalidConfiguration
        );
        assert_eq!(seen.lock().unwrap().len(), 2);
        time.advance(Duration::from_millis(1));
        session.poll_idle(Duration::ZERO).unwrap();
        assert_eq!(
            session.heartbeat.response_deadline(),
            Some(time.now() + Duration::from_secs(11))
        );
        time.advance(Duration::from_secs(11));
        assert_eq!(
            session.poll_idle(Duration::ZERO).unwrap_err().failure,
            StageFailure::Timeout
        );
        assert!(
            matches!(session.into_file_pair(time.now()), Err(error) if error.failure == StageFailure::InvalidConfiguration)
        );
        task.join().unwrap();
        assert_eq!(
            *connector.roles.lock().unwrap(),
            [ConnectionRole::Instruction]
        );
        assert_eq!(
            seen.lock()
                .unwrap()
                .iter()
                .filter(|r| r["transactionId"] == 3)
                .count(),
            0
        );
    }
    #[test]
    fn tcp_refuses_controlled_time_before_connecting() {
        use super::super::time::TransportTime;
        let time = Arc::new(ManualTime {
            now: Mutex::new(Instant::now()),
            deadlines: Mutex::new(Vec::new()),
        });
        let endpoint = IdentityEndpoint {
            address: "192.0.2.1:1".parse().unwrap(),
            server_name: "192.0.2.1".into(),
            session_id: "test".into(),
            origin: "test".into(),
            leaf_sha256: [1; 32],
        };
        assert!(matches!(
            TcpTlsConnector.connect_with_time(
                &endpoint,
                ConnectionRole::Instruction,
                Duration::from_secs(1),
                time.now() + Duration::from_secs(1),
                time.clone()
            ),
            Err(TransportError::InvalidConfiguration(_))
        ));
    }
}
