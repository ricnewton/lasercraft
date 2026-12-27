//! Bounded TLS/WebSocket transport for fixed device requests.
//!
//! The caller supplies the endpoint, opaque session ID, Origin, and an exact
//! endpoint-specific leaf-certificate SHA-256 pin. No discovery, authentication
//! setup or retry is exposed here. Identity/read qualification has a separately
//! named nonlocal entry point; the upload_session child is synthetic, loopback-only
//! qualification and is not wired to ordinary GUI/CLI/MCP device operations.

pub mod automatic_distance_session;
pub mod connector;
pub mod memory;
pub mod time;
use time::{DeadlineLease, SystemTransportTime, TransportTime};

/// Explicit transport and monotonic timer domain. Controlled connectors must
/// opt in before connecting; the TCP implementation refuses controlled time.
#[derive(Clone)]
pub struct TransportRuntime {
    pub connector: Arc<dyn ByteStreamConnector>,
    pub time: Arc<dyn TransportTime>,
}
impl TransportRuntime {
    pub fn system(connector: Arc<dyn ByteStreamConnector>) -> Self {
        Self {
            connector,
            time: Arc::new(SystemTransportTime),
        }
    }
}
use connector::{ByteStream, ByteStreamConnector, TcpTlsConnector};
mod main_heartbeat;
pub mod marking_session;
pub mod upload_session;
pub mod vendor_distance;
pub mod vendor_marking;

use crate::evidence_sink::{EvidenceRecord, EvidenceSink};
use crate::identity::{
    self, ExpectedIdentity, IdentityResponse, ReceiveClassification, StartError,
};
use crate::parity::{self, Credentials, ParityResponse};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{WebPkiSupportedAlgorithms, verify_tls12_signature, verify_tls13_signature};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{
    CertificateError, ClientConfig, ClientConnection, DigitallySignedStruct, SignatureScheme,
    StreamOwned,
};
use sha2::{Digest, Sha256};
use std::io;
use std::net::{Shutdown, SocketAddr, TcpStream};
use std::sync::Arc;
#[cfg(test)]
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(test)]
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};
use tungstenite::client::{IntoClientRequest, client_with_config};
use tungstenite::http::HeaderValue;
use tungstenite::protocol::{Message, WebSocketConfig};

/// Maximum incoming WebSocket binary message: ten envelope bytes plus a u16 body.
pub const MAX_BINARY_PAYLOAD: usize = 65_545;
const MAX_UNSOLICITED_MESSAGES: usize = 32;
/// Studio counts wire transaction ids up to this, then starts again.
const MAX_WIRE_ID: u64 = 65_500;

#[derive(Debug, Clone)]
pub struct IdentityEndpoint {
    /// An explicit local fake-server address. This module rejects non-loopback IPs.
    pub address: SocketAddr,
    /// TLS SNI / HTTP authority, supplied separately from the socket address.
    pub server_name: String,
    /// Opaque caller-supplied session ID for the fixed `id` query parameter.
    pub session_id: String,
    /// Exact caller-supplied Origin header value.
    pub origin: String,
    /// SHA-256 of the exact DER leaf certificate expected at this endpoint.
    pub leaf_sha256: [u8; 32],
}

/// Explicit literal-IP target for one experimental identity qualification.
///
/// Unlike `IdentityEndpoint`, this has no caller-provided DNS name. TLS and
/// WebSocket authority use the exact IP in `address`; the pin is the trust
/// identity for that endpoint.
#[derive(Debug, Clone)]
pub struct QualificationEndpoint {
    pub address: SocketAddr,
    pub session_id: String,
    pub origin: String,
    pub leaf_sha256: [u8; 32],
}

#[derive(Debug, Clone, Copy)]
pub struct IdentityCall {
    pub timestamp_ms: u64,
    pub transaction_id: u64,
    pub connect_timeout: Duration,
    pub io_timeout: Duration,
    pub overall_timeout: Duration,
}

/// Explicit inputs for one local parity-then-identity exchange.
#[derive(Debug, Clone, Copy)]
pub struct TwoStageCall {
    pub parity_timestamp_ms: u64,
    pub parity_transaction_id: u64,
    pub identity_timestamp_ms: u64,
    pub identity_transaction_id: u64,
    pub connect_timeout: Duration,
    pub io_timeout: Duration,
    pub overall_timeout: Duration,
}

/// Full parsed replies are available to an explicit local caller, but cannot
/// accidentally appear in Debug or Display output.
pub struct TwoStageSuccess {
    pub parity: ParityResponse,
    pub identity: IdentityResponse,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Parity,
    Identity,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StageFailure {
    InvalidConfiguration,
    InvalidRequest,
    Timeout,
    Disconnected,
    Transport,
    WrongMessageType,
    OversizedMessage,
    TooManyUnsolicitedMessages,
    InvalidFrame,
    DeviceCode(i64),
    Cancelled,
    WireIdExhausted,
    IdentityMismatch,
    DeviceNotIdle,
    HomingInterrupted,
}

/// Out-of-band controls for one I/O connection. Protocol/session logic never
/// needs the TCP socket itself to interrupt an owner or bound an I/O call.
/// Implementations must make interruption idempotent and prompt. All methods
/// must be nonreentrant: interruption can run while the registry lock is held,
/// so implementations must never call back into transport/session APIs.
pub trait IoControl: Send + Sync {
    fn interrupt(&self) -> io::Result<()>;
    fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()>;
    fn set_write_timeout(&self, timeout: Option<Duration>) -> io::Result<()>;
}

#[derive(Clone)]
pub struct IoControlHandle(Arc<dyn IoControl>);

impl IoControlHandle {
    pub fn new(control: Arc<dyn IoControl>) -> Self {
        Self(control)
    }

    /// The control shares the stream's socket handle. A `try_clone` would be
    /// a second handle, and on Windows timeouts set on one handle do not
    /// apply to reads and writes on the other.
    fn from_tcp(socket: &Arc<TcpStream>) -> Self {
        Self(Arc::new(TcpIoControl(Arc::clone(socket))))
    }

    pub fn interrupt(&self) -> io::Result<()> {
        self.0.interrupt()
    }

    pub fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        self.0.set_read_timeout(timeout)
    }

    pub fn set_write_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        self.0.set_write_timeout(timeout)
    }
}

struct TcpIoControl(Arc<TcpStream>);

impl IoControl for TcpIoControl {
    fn interrupt(&self) -> io::Result<()> {
        self.0.shutdown(Shutdown::Both)
    }

    fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        closed_socket_ok(self.0.set_read_timeout(timeout))
    }

    fn set_write_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        closed_socket_ok(self.0.set_write_timeout(timeout))
    }
}

/// macOS refuses socket options with EINVAL once the connection is shut down
/// or reset. Let the next read or write report the closed socket instead, as
/// it does on Linux and Windows.
fn closed_socket_ok(result: io::Result<()>) -> io::Result<()> {
    match result {
        Err(error) if cfg!(target_os = "macos") && error.raw_os_error() == Some(22) => Ok(()),
        other => other,
    }
}

/// Independent shutdown path for one retained connection owner. A cancelled
/// handle is never reset or reused by a later owner.
#[derive(Clone, Default)]
pub struct ConnectionInterrupt {
    inner: Arc<InterruptState>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnectionRole {
    Instruction,
    File,
}
impl ConnectionRole {
    fn index(self) -> usize {
        match self {
            Self::Instruction => 0,
            Self::File => 1,
        }
    }
}
#[derive(Default)]
struct InterruptState {
    cancelled: AtomicBool,
    registry: parking_lot::Mutex<SocketRegistry>,
}
#[derive(Default)]
struct SocketRegistry {
    next_generation: u64,
    slots: [Option<SocketSlot>; 2],
}
struct SocketSlot {
    generation: u64,
    cancelled: bool,
    socket: Option<IoControlHandle>,
}
/// A cancellation token for exactly one registration, never a later socket.
#[derive(Clone)]
pub struct SocketCancel {
    parent: ConnectionInterrupt,
    role: ConnectionRole,
    generation: u64,
}
impl SocketCancel {
    pub fn cancel(&self) {
        let mut registry = self.parent.inner.registry.lock();
        if let Some(slot) = registry.slots[self.role.index()].as_mut()
            && slot.generation == self.generation
        {
            slot.cancelled = true;
            if let Some(socket) = &slot.socket {
                let _ = socket.interrupt();
            }
        }
    }
}
struct SocketRegistration {
    cancel: SocketCancel,
}
impl SocketRegistration {
    fn attach(&self, control: &IoControlHandle) -> Result<(), TransportError> {
        let clone = control.clone();
        let mut registry = self.cancel.parent.inner.registry.lock();
        let slot = registry.slots[self.cancel.role.index()]
            .as_mut()
            .filter(|s| s.generation == self.cancel.generation)
            .ok_or(TransportError::Cancelled)?;
        if slot.cancelled || self.cancel.parent.is_cancelled() {
            let _ = clone.interrupt();
            return Err(TransportError::Cancelled);
        }
        if slot.socket.is_some() {
            return Err(TransportError::InvalidConfiguration(
                "socket already attached",
            ));
        }
        slot.socket = Some(clone);
        Ok(())
    }
}
impl Drop for SocketRegistration {
    fn drop(&mut self) {
        let mut registry = self.cancel.parent.inner.registry.lock();
        if registry.slots[self.cancel.role.index()]
            .as_ref()
            .is_some_and(|s| s.generation == self.cancel.generation)
            && let Some(slot) = registry.slots[self.cancel.role.index()].take()
            && let Some(socket) = slot.socket
        {
            let _ = socket.interrupt();
        }
    }
}
impl ConnectionInterrupt {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn is_cancelled(&self) -> bool {
        self.inner.cancelled.load(Ordering::Acquire)
    }
    pub fn cancel(&self) {
        self.inner.cancelled.store(true, Ordering::Release);
        {
            let registry = self.inner.registry.lock();
            for slot in registry.slots.iter().flatten() {
                if let Some(socket) = &slot.socket {
                    let _ = socket.interrupt();
                }
            }
        }
    }
    fn reserve(&self, role: ConnectionRole) -> Result<SocketRegistration, TransportError> {
        let mut registry = self.inner.registry.lock();
        if self.is_cancelled() {
            return Err(TransportError::Cancelled);
        }
        if registry.slots[role.index()].is_some() {
            return Err(TransportError::InvalidConfiguration(
                "socket role already owned",
            ));
        }
        let generation =
            registry
                .next_generation
                .checked_add(1)
                .ok_or(TransportError::InvalidConfiguration(
                    "socket generation exhausted",
                ))?;
        registry.next_generation = generation;
        registry.slots[role.index()] = Some(SocketSlot {
            generation,
            cancelled: false,
            socket: None,
        });
        Ok(SocketRegistration {
            cancel: SocketCancel {
                parent: self.clone(),
                role,
                generation,
            },
        })
    }
}

/// Redacted failure summary. Parsed replies require an explicit accessor and
/// are omitted from Debug output.
pub struct TwoStageError {
    pub stage: Stage,
    pub failure: StageFailure,
    parity_reply: Option<Box<serde_json::Value>>,
    identity_reply: Option<Box<serde_json::Value>>,
}

impl std::fmt::Debug for TwoStageError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("TwoStageError")
            .field("stage", &self.stage)
            .field("failure", &self.failure)
            .finish()
    }
}

impl TwoStageError {
    fn new(stage: Stage, failure: StageFailure) -> Self {
        Self {
            stage,
            failure,
            parity_reply: None,
            identity_reply: None,
        }
    }

    fn with_parity_reply(mut self, reply: serde_json::Value) -> Self {
        self.parity_reply = Some(Box::new(reply));
        self
    }

    fn with_identity_reply(mut self, reply: serde_json::Value) -> Self {
        self.identity_reply = Some(Box::new(reply));
        self
    }

    /// Parsed full parity reply for deliberate private evidence handling.
    pub fn parity_reply(&self) -> Option<&serde_json::Value> {
        self.parity_reply.as_deref()
    }

    /// Parsed full identity reply for deliberate private evidence handling.
    pub fn identity_reply(&self) -> Option<&serde_json::Value> {
        self.identity_reply.as_deref()
    }
}

#[derive(Debug)]
pub enum TransportError {
    InvalidConfiguration(&'static str),
    Start(StartError),
    Timeout,
    Disconnected,
    Io(io::Error),
    Tls(rustls::Error),
    WebSocket(tungstenite::Error),
    WrongMessageType,
    OversizedMessage,
    TooManyUnsolicitedMessages,
    InvalidIdentityFrame(ReceiveClassification),
    Device(Box<IdentityResponse>),
    Cancelled,
}

/// Observe the SHA-256 digest of a device's TLS leaf certificate.
///
/// This is an **unverified observation**, suitable only for presenting a pin
/// candidate during enrollment. The verifier deliberately rejects the
/// certificate, so TLS cannot finish and no application request is sent.
/// A later normal pinned connection must verify the certificate and device
/// identity before the endpoint is trusted.
pub fn observe_device_certificate(address: SocketAddr) -> Result<[u8; 32], TransportError> {
    if address.port() != 28900 {
        return Err(TransportError::InvalidConfiguration(
            "certificate observation requires port 28900",
        ));
    }
    let ip = address.ip();
    if ip.is_unspecified()
        || ip.is_multicast()
        || matches!(ip, std::net::IpAddr::V4(v4) if v4.is_broadcast())
    {
        return Err(TransportError::InvalidConfiguration(
            "certificate observation requires a unicast address",
        ));
    }
    observe_certificate_tls(address)
}

fn observe_certificate_tls(address: SocketAddr) -> Result<[u8; 32], TransportError> {
    const IO_TIMEOUT: Duration = Duration::from_secs(3);
    const OVERALL_TIMEOUT: Duration = Duration::from_secs(5);
    let deadline = Instant::now() + OVERALL_TIMEOUT;
    let tcp = Arc::new(
        TcpStream::connect_timeout(&address, IO_TIMEOUT.min(remaining(deadline)?))
            .map_err(|error| io_error(error, deadline))?,
    );
    let control = IoControlHandle::from_tcp(&tcp);
    let mut tcp = connector::Tcp(tcp);
    let _guard = DeadlineGuard::new(&control, remaining(deadline)?)?;
    set_socket_timeout(&control, IO_TIMEOUT, deadline)?;

    let observed = Arc::new(parking_lot::Mutex::new(None));
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let verifier = Arc::new(ObservationVerifier {
        observed: Arc::clone(&observed),
        algorithms: provider.signature_verification_algorithms,
    });
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(TransportError::Tls)?
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_no_client_auth();
    let name = ServerName::IpAddress(address.ip().into());
    let mut connection =
        ClientConnection::new(Arc::new(config), name).map_err(TransportError::Tls)?;
    while connection.is_handshaking() {
        set_socket_timeout(&control, IO_TIMEOUT, deadline)?;
        match connection.complete_io(&mut tcp) {
            Ok(_) => continue,
            Err(error) => {
                let digest = *observed.lock();
                return digest.ok_or_else(|| io_error(error, deadline));
            }
        }
    }
    // The rejecting verifier must prevent this path, even if rustls changes.
    Err(TransportError::InvalidConfiguration(
        "certificate observation unexpectedly completed TLS",
    ))
}

/// Send exactly one fixed identity request and wait for its matching reply.
///
/// All network access is currently restricted to a caller-provided loopback
/// address. This synchronous call must be moved off the GUI thread if enabled.
pub fn exchange_identity_local(
    endpoint: &IdentityEndpoint,
    call: IdentityCall,
) -> Result<IdentityResponse, TransportError> {
    exchange_identity_once(endpoint, call, EndpointScope::LoopbackOnly)
}

/// Qualify only the fixed machine-info identity request at an explicit IP.
///
/// This is an experimental, synchronous, one-shot operation. It does not run
/// parity, cloud setup, discovery, retries, runtime queries, or any command
/// besides `GET /v1/device/machineInfo`.
pub fn qualify_identity_once(
    endpoint: &QualificationEndpoint,
    call: IdentityCall,
) -> Result<IdentityResponse, TransportError> {
    let shared = IdentityEndpoint {
        address: endpoint.address,
        server_name: endpoint.address.ip().to_string(),
        session_id: endpoint.session_id.clone(),
        origin: endpoint.origin.clone(),
        leaf_sha256: endpoint.leaf_sha256,
    };
    exchange_identity_once(&shared, call, EndpointScope::ExplicitQualification)
}

/// Run one parity request followed by one identity request on a local fake server.
///
/// Both stages share one pinned connection, deadline, and unsolicited-message
/// budget. A parity refusal or malformed reply closes before identity is sent.
/// This API rejects non-loopback endpoints and has no credential acquisition.
pub fn exchange_parity_identity_local(
    endpoint: &IdentityEndpoint,
    credentials: Credentials<'_>,
    call: TwoStageCall,
) -> Result<TwoStageSuccess, TwoStageError> {
    exchange_parity_identity_once(
        endpoint,
        credentials,
        call,
        EndpointScope::LoopbackOnly,
        None,
        &TcpTlsConnector,
    )
}

/// Explicit-IP, one-shot parity admission followed by fixed machine-info.
/// No cloud fetch, credential discovery, retry, polling, or persistence occurs.
pub fn qualify_parity_identity_once(
    endpoint: &QualificationEndpoint,
    credentials: Credentials<'_>,
    call: TwoStageCall,
) -> Result<TwoStageSuccess, TwoStageError> {
    qualify_parity_identity_once_expected(endpoint, credentials, call, None)
}

/// The fixed two-stage qualification with an optional explicit identity gate.
pub fn qualify_parity_identity_once_expected(
    endpoint: &QualificationEndpoint,
    credentials: Credentials<'_>,
    call: TwoStageCall,
    expected: Option<&ExpectedIdentity>,
) -> Result<TwoStageSuccess, TwoStageError> {
    qualify_parity_identity_once_expected_with_connector(
        endpoint,
        credentials,
        call,
        expected,
        &TcpTlsConnector,
    )
}

/// Explicit transport dependency; preserves one-shot protocol and admission rules.
pub fn qualify_parity_identity_once_expected_with_connector(
    endpoint: &QualificationEndpoint,
    credentials: Credentials<'_>,
    call: TwoStageCall,
    expected: Option<&ExpectedIdentity>,
    connector: &dyn ByteStreamConnector,
) -> Result<TwoStageSuccess, TwoStageError> {
    let shared = IdentityEndpoint {
        address: endpoint.address,
        server_name: endpoint.address.ip().to_string(),
        session_id: endpoint.session_id.clone(),
        origin: endpoint.origin.clone(),
        leaf_sha256: endpoint.leaf_sha256,
    };
    exchange_parity_identity_once(
        &shared,
        credentials,
        call,
        EndpointScope::ExplicitQualification,
        expected,
        connector,
    )
}

fn exchange_parity_identity_once(
    endpoint: &IdentityEndpoint,
    credentials: Credentials<'_>,
    call: TwoStageCall,
    scope: EndpointScope,
    expected: Option<&ExpectedIdentity>,
    connector: &dyn ByteStreamConnector,
) -> Result<TwoStageSuccess, TwoStageError> {
    let admitted = admit_identity_session(endpoint, credentials, call, scope, expected, connector)?;
    Ok(admitted.responses)
}

struct AdmittedSession {
    heartbeat: Option<main_heartbeat::MainHeartbeat>,
    registration: Option<SocketRegistration>,
    ws: SecureWebSocket,
    _deadline_guard: DeadlineLease,
    deadline: Instant,
    unsolicited: usize,
    responses: TwoStageSuccess,
}

/// Redacted terminal error for one operation on an admitted socket.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct RetainedError {
    pub phase: RuntimePhase,
    pub failure: StageFailure,
}

impl std::fmt::Debug for RetainedError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RetainedError")
            .field("phase", &self.phase)
            .field("failure", &self.failure)
            .finish()
    }
}

impl RetainedError {
    pub fn new(phase: RuntimePhase, failure: StageFailure) -> Self {
        Self { phase, failure }
    }

    fn from_transport(phase: RuntimePhase, error: TransportError) -> Self {
        Self::new(phase, stage_transport_error(Stage::Identity, error).failure)
    }
}

/// Fixed observation order. These names describe exchanges, not physical readiness.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlacementPhase {
    Identity,
    InstalledHead,
    AbsoluteHeadPosition,
    LaserPointOne,
    LaserPointTwo,
}

/// Raw replies require explicit access. Debug never includes device-originated data.
#[derive(Default)]
pub struct PlacementEvidence {
    identity: Option<IdentityResponse>,
    reads: [Option<crate::placement_reads::PlacementReadResponse>; 4],
}
impl std::fmt::Debug for PlacementEvidence {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PlacementEvidence")
            .field("identity_present", &self.identity.is_some())
            .field(
                "successful_reads",
                &self.reads.iter().filter(|v| v.is_some()).count(),
            )
            .finish()
    }
}
impl PlacementEvidence {
    pub fn identity(&self) -> Option<&IdentityResponse> {
        self.identity.as_ref()
    }
    pub fn read(
        &self,
        phase: PlacementPhase,
    ) -> Option<&crate::placement_reads::PlacementReadResponse> {
        let index = match phase {
            PlacementPhase::Identity => return None,
            PlacementPhase::InstalledHead => 0,
            PlacementPhase::AbsoluteHeadPosition => 1,
            PlacementPhase::LaserPointOne => 2,
            PlacementPhase::LaserPointTwo => 3,
        };
        self.reads[index].as_ref()
    }
}

pub struct PlacementSuccess {
    evidence: PlacementEvidence,
}
impl std::fmt::Debug for PlacementSuccess {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PlacementSuccess")
            .field("evidence", &self.evidence)
            .finish()
    }
}
impl PlacementSuccess {
    pub fn evidence(&self) -> &PlacementEvidence {
        &self.evidence
    }
}

#[cfg(any(test, feature = "test-support"))]
pub use tests::{placement_success_from_replies_for_test, retained_bundle_peer_for_test};

pub struct PlacementError {
    pub phase: PlacementPhase,
    pub failure: StageFailure,
    partial: Box<PlacementEvidence>,
}
impl std::fmt::Debug for PlacementError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PlacementError")
            .field("phase", &self.phase)
            .field("failure", &self.failure)
            .field("partial", &self.partial)
            .finish()
    }
}
impl PlacementError {
    pub fn partial_evidence(&self) -> &PlacementEvidence {
        &self.partial
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsPhase {
    Identity,
    Configs,
    State,
}

#[derive(Default)]
pub struct SettingsEvidence {
    identity: Option<IdentityResponse>,
    configs: Option<crate::accessory_settings::SettingsReadResponse>,
    state: Option<crate::accessory_settings::SettingsReadResponse>,
}
impl std::fmt::Debug for SettingsEvidence {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SettingsEvidence")
            .field("identity_present", &self.identity.is_some())
            .field("configs_present", &self.configs.is_some())
            .field("state_present", &self.state.is_some())
            .finish()
    }
}
impl SettingsEvidence {
    pub fn identity(&self) -> Option<&IdentityResponse> {
        self.identity.as_ref()
    }
    pub fn read(
        &self,
        phase: SettingsPhase,
    ) -> Option<&crate::accessory_settings::SettingsReadResponse> {
        match phase {
            SettingsPhase::Identity => None,
            SettingsPhase::Configs => self.configs.as_ref(),
            SettingsPhase::State => self.state.as_ref(),
        }
    }
    pub fn projection(&self) -> Option<crate::accessory_settings::AccessorySettings> {
        Some(crate::accessory_settings::project_settings(
            &self.identity.as_ref()?.data,
            self.configs.as_ref()?.successful_data()?,
            self.state.as_ref()?.successful_data()?,
        ))
    }
}
pub struct SettingsSuccess {
    evidence: SettingsEvidence,
}
impl SettingsSuccess {
    pub fn evidence(&self) -> &SettingsEvidence {
        &self.evidence
    }
}
pub struct SettingsError {
    pub phase: SettingsPhase,
    pub failure: StageFailure,
    partial: Box<SettingsEvidence>,
}
impl std::fmt::Debug for SettingsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SettingsError")
            .field("phase", &self.phase)
            .field("failure", &self.failure)
            .field("partial", &self.partial)
            .finish()
    }
}
impl SettingsError {
    pub fn partial_evidence(&self) -> &SettingsEvidence {
        &self.partial
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceSettingsPhase {
    Identity,
    Configs,
    State,
}

#[derive(Default)]
pub struct DeviceSettingsEvidence {
    identity: Option<IdentityResponse>,
    configs: Option<crate::device_settings::DeviceSettingsReadResponse>,
    state: Option<crate::accessory_settings::SettingsReadResponse>,
}
impl std::fmt::Debug for DeviceSettingsEvidence {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeviceSettingsEvidence")
            .field("identity_present", &self.identity.is_some())
            .field("configs_present", &self.configs.is_some())
            .finish()
    }
}
impl DeviceSettingsEvidence {
    pub fn identity(&self) -> Option<&IdentityResponse> {
        self.identity.as_ref()
    }
    pub fn configs(&self) -> Option<&crate::device_settings::DeviceSettingsReadResponse> {
        self.configs.as_ref()
    }
    pub fn accessory_projection(&self) -> Option<crate::accessory_settings::AccessorySettings> {
        let configs = self.configs.as_ref()?;
        let state = self.state.as_ref()?;
        configs.successful_reply()?;
        state.successful_reply()?;
        Some(crate::accessory_settings::project_settings(
            &self.identity.as_ref()?.data,
            configs
                .successful_data()
                .unwrap_or(&serde_json::Value::Null),
            state.successful_data().unwrap_or(&serde_json::Value::Null),
        ))
    }
    pub fn projection(&self) -> Option<crate::device_settings::DeviceSettings> {
        let configs = self.configs.as_ref()?;
        configs.successful_reply()?;
        Some(crate::device_settings::project_device_settings(
            configs.successful_data(),
        ))
    }
}
pub struct DeviceSettingsSuccess {
    evidence: DeviceSettingsEvidence,
}
impl DeviceSettingsSuccess {
    pub fn evidence(&self) -> &DeviceSettingsEvidence {
        &self.evidence
    }
}
pub struct DeviceSettingsError {
    pub phase: DeviceSettingsPhase,
    pub failure: StageFailure,
    partial: Box<DeviceSettingsEvidence>,
}
impl std::fmt::Debug for DeviceSettingsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeviceSettingsError")
            .field("phase", &self.phase)
            .field("failure", &self.failure)
            .field("partial", &self.partial)
            .finish()
    }
}
impl DeviceSettingsError {
    pub fn partial_evidence(&self) -> &DeviceSettingsEvidence {
        &self.partial
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceSettingsEditPhase {
    Identity,
    Configs,
    State,
    Eligibility,
    Write,
    Readback,
}
#[derive(Debug)]
pub struct DeviceSettingsEditSuccess {
    pub settings: crate::device_settings::DeviceSettings,
    pub accessories: crate::accessory_settings::AccessorySettings,
    pub confirmed: bool,
}
#[derive(Debug)]
pub struct DeviceSettingsEditError {
    pub phase: DeviceSettingsEditPhase,
    pub failure: StageFailure,
    pub write_outcome: crate::device_settings::SettingsWriteOutcome,
}

/// One pinned instruction WebSocket, owned exclusively by its controller worker.
/// Only fixed identity and runtime reads are exposed.
pub struct RetainedInstructionSession {
    heartbeat: main_heartbeat::MainHeartbeat,
    _registration: Option<SocketRegistration>,
    endpoint: IdentityEndpoint,
    connector: Arc<dyn ByteStreamConnector>,
    ws: SecureWebSocket,
    interrupt: ConnectionInterrupt,
    next_wire_id: u64,
    idle_window_started: Instant,
    idle_frames: u16,
    expected_identity: Option<ExpectedIdentity>,
    guest_empty_token_admitted: bool,
    placement_terminal: bool,
    simulated_completion: Option<SimulatedCompletion>,
}

/// One task on this socket, installed by an explicit lifecycle upload policy.
/// This observation never substitutes for a correlated command response.
struct SimulatedCompletion {
    identity: crate::upload::UploadIdentity,
    task_id: String,
    finished: bool,
    stopped: bool,
    started: bool,
    require_started: bool,
    physical: Option<PhysicalLifecycle>,
}

/// Captured envelope grammar, applied only to normal jobs with a fresh configured
/// task UUID. Frame task IDs are reused and cannot use this correlation policy.
#[derive(Default)]
struct PhysicalLifecycle {
    start_hint: bool,
    watermark: Option<(u64, u64)>,
}

impl PhysicalLifecycle {
    fn observe(&mut self, event: &serde_json::Value, task: &str) -> Option<(bool, bool, bool)> {
        if event["type"] != "request"
            || event["params"] != serde_json::json!({})
            || event["data"]["level"] != "notice"
        {
            return None;
        }
        let stamp = event["timestamp"].as_u64()?;
        let id = event["transactionId"].as_u64().filter(|id| *id != 0)?;
        if self
            .watermark
            .is_some_and(|(last_stamp, last_id)| stamp < last_stamp || id <= last_id)
        {
            return None;
        }
        let module = event["data"]["module"].as_str()?;
        let kind = event["data"]["type"].as_str()?;
        let method = event["method"].as_str()?;
        let route = event["url"].as_str()?;
        let info = &event["data"]["info"];
        let result = match (method, route, module, kind) {
            ("NOTIFY", "/device/status", "STATUS_CONTROLLER", "WORK_STARTED") if info == "" => {
                self.start_hint = true;
                (false, false, false)
            }
            ("REPORT", "/work/mode", "STATUS_CONTROLLER", "MODE_CHANGE")
                if self.start_hint
                    && info["taskId"] == task
                    && info["mode"] == "Work"
                    && matches!(info["subMode"].as_str(), Some("workReady" | "working"))
                    && info["timeUse"].as_u64().is_some() =>
            {
                (true, false, false)
            }
            ("NOTIFY", "/work/result", "WORK_RESULT", "WORK_FINISHED")
                if info["taskId"] == task
                    && info["result"] == "success"
                    && info["timeUse"].as_u64().is_some() =>
            {
                (false, true, false)
            }
            // Retain the already qualified simulator REPORT variant separately.
            ("REPORT", "/work/mode", "STATUS_CONTROLLER", "WORK_STARTED")
                if info["taskId"] == task
                    && info["mode"] == "Work"
                    && info["subMode"] == "working"
                    && info["timeUse"].as_u64().is_some() =>
            {
                (true, false, false)
            }
            ("REPORT", "/work/mode", "STATUS_CONTROLLER", "WORK_FINISHED")
                if info["taskId"] == task
                    && info["mode"] == "P_WORK_DONE"
                    && info["subMode"] == ""
                    && info["timeUse"].as_u64().is_some() =>
            {
                (false, true, false)
            }
            ("REPORT", "/work/mode", "STATUS_CONTROLLER", "WORK_STOPED")
                if info["taskId"] == task
                    && info["mode"] == "P_IDLE"
                    && info["subMode"] == ""
                    && info["timeUse"].as_u64().is_some() =>
            {
                (false, false, true)
            }
            _ => return None,
        };
        self.watermark = Some((stamp, id));
        Some(result)
    }
}

impl SimulatedCompletion {
    fn observe(&mut self, frame: &[u8]) {
        let Ok(body) = crate::upload_protocol::body(frame, 4) else {
            return;
        };
        let Ok(event) = serde_json::from_slice::<serde_json::Value>(body) else {
            return;
        };
        if let Some(physical) = &mut self.physical {
            if let Some((started, finished, stopped)) = physical.observe(&event, &self.task_id) {
                self.stopped |= stopped;
                self.started |= started;
                self.finished |= finished && self.started && !self.stopped;
            }
            return;
        }
        if event["type"] != "request"
            || event["method"] != "REPORT"
            || event["url"] != "/work/mode"
            || event["params"] != serde_json::json!({})
            || event["data"]["level"] != "notice"
            || event["data"]["module"] != "STATUS_CONTROLLER"
            || event["data"]["info"]["taskId"] != self.task_id
            || event["data"]["info"]["timeUse"].as_u64().is_none()
            || event["timestamp"].as_u64().is_none()
            // Device event IDs have their own domain: real reports exceed the
            // local command allocator's 65,500 limit. They never correlate a reply.
            || !event["transactionId"]
                .as_u64()
                .is_some_and(|id| id != 0)
        {
            return;
        }
        let sub_mode = event["data"]["info"]["subMode"].as_str();
        match (
            event["data"]["type"].as_str(),
            event["data"]["info"]["mode"].as_str(),
        ) {
            (Some("WORK_STARTED"), Some("Work")) if sub_mode == Some("working") => {
                self.started = true
            }
            (Some("WORK_STOPED"), Some("P_IDLE")) if sub_mode == Some("") => self.stopped = true,
            (Some("WORK_FINISHED"), Some("P_WORK_DONE"))
                if sub_mode == Some("")
                    && !self.stopped
                    && (!self.require_started || self.started) =>
            {
                self.finished = true
            }
            _ => (),
        }
    }
}

impl Drop for RetainedInstructionSession {
    fn drop(&mut self) {
        let _ = self.ws.control.interrupt();
    }
}

/// Move-only paired connection foundation. Opening it sends no upload or file
/// authentication message; the later upload owner must perform fresh admission.
pub struct PairedInstructionSession {
    file: FileRole,
    _instruction: RetainedInstructionSession,
}
impl PairedInstructionSession {
    /// Stops only this file socket; instruction remains available for abort cleanup.
    pub fn file_cancel_handle(&self) -> SocketCancel {
        self.file.registration.cancel.clone()
    }
}
struct FileRole {
    ws: SecureWebSocket,
    registration: SocketRegistration,
}
impl std::ops::Deref for FileRole {
    type Target = SecureWebSocket;
    fn deref(&self) -> &Self::Target {
        &self.ws
    }
}
impl std::ops::DerefMut for FileRole {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.ws
    }
}
impl Drop for FileRole {
    fn drop(&mut self) {
        let _ = self.ws.control.interrupt();
    }
}
impl RetainedInstructionSession {
    /// Consume the sole instruction owner and open the exact same pinned endpoint
    /// as file_stream. Failure retires both roles rather than returning a stale owner.
    pub fn into_file_pair(
        self,
        accepted_at: Instant,
    ) -> Result<PairedInstructionSession, RetainedError> {
        self.into_file_pair_published(accepted_at, None, None)
    }

    fn into_file_pair_published(
        self,
        accepted_at: Instant,
        publish: Option<&dyn Fn(SocketCancel)>,
        capture: Option<&mut dyn EvidenceSink>,
    ) -> Result<PairedInstructionSession, RetainedError> {
        self.require_system_time(RuntimePhase::Identity)?;
        self.into_file_pair_published_in_domain(accepted_at, publish, capture)
    }

    // Called only after explicit synthetic migrated-policy admission, or the
    // existing system-time wrapper above. The shared pair algorithm is unchanged.
    fn into_file_pair_published_in_domain(
        mut self,
        accepted_at: Instant,
        publish: Option<&dyn Fn(SocketCancel)>,
        mut capture: Option<&mut dyn EvidenceSink>,
    ) -> Result<PairedInstructionSession, RetainedError> {
        if self.placement_terminal {
            return Err(RetainedError::new(
                RuntimePhase::Identity,
                StageFailure::InvalidConfiguration,
            ));
        }
        service_main_heartbeat(
            &mut self.ws,
            &mut self.heartbeat,
            accepted_at + Duration::from_secs(8),
            &mut capture,
        )
        .map_err(|f| RetainedError::new(RuntimePhase::Identity, f))?;
        // An unstarted ping may be deferred by this bounded upgrade. Its due
        // instant is scheduling, not a liveness deadline.
        let handoff_limit =
            self.heartbeat
                .response_deadline()
                .map_or(Duration::from_secs(8), |pong| {
                    pong.saturating_duration_since(accepted_at)
                        .min(Duration::from_secs(8))
                });
        let (file, deadline_guard, _, registration) = open_websocket_role(
            &self.endpoint,
            Duration::from_secs(3),
            Duration::from_secs(3),
            handoff_limit,
            accepted_at,
            Some(&self.interrupt),
            ConnectionRole::File,
            publish,
            self.connector.as_ref(),
            self.ws.time.clone(),
        )
        .map_err(|error| RetainedError::from_transport(RuntimePhase::Identity, error))?;
        drop(deadline_guard);
        service_main_heartbeat(
            &mut self.ws,
            &mut self.heartbeat,
            accepted_at + Duration::from_secs(8),
            &mut capture,
        )
        .map_err(|f| RetainedError::new(RuntimePhase::Identity, f))?;
        let file_registration = registration.ok_or(RetainedError::new(
            RuntimePhase::Identity,
            StageFailure::InvalidConfiguration,
        ))?;
        Ok(PairedInstructionSession {
            _instruction: self,
            file: FileRole {
                ws: file,
                registration: file_registration,
            },
        })
    }
}

/// Admit once with parity and machineInfo, retaining the same pinned socket.
/// The caller's acceptance clock bounds TCP, TLS, upgrade and both exchanges.
pub fn connect_retained(
    endpoint: &QualificationEndpoint,
    credentials: Credentials<'_>,
    call: TwoStageCall,
    accepted_at: Instant,
    interrupt: &ConnectionInterrupt,
) -> Result<(RetainedInstructionSession, IdentityResponse), TwoStageError> {
    connect_retained_expected(endpoint, credentials, call, accepted_at, interrupt, None)
}

pub fn connect_retained_expected(
    endpoint: &QualificationEndpoint,
    credentials: Credentials<'_>,
    call: TwoStageCall,
    accepted_at: Instant,
    interrupt: &ConnectionInterrupt,
    expected: Option<&ExpectedIdentity>,
) -> Result<(RetainedInstructionSession, IdentityResponse), TwoStageError> {
    connect_retained_expected_with_connector(
        endpoint,
        credentials,
        call,
        accepted_at,
        interrupt,
        expected,
        Arc::new(TcpTlsConnector),
    )
}

/// Explicit byte-transport dependency. All endpoint, parity, identity and
/// retained-session guards remain in this shared admission path. The connector
/// cannot supply an admitted session or replace protocol response validation.
#[allow(clippy::too_many_arguments)]
pub fn connect_retained_expected_with_connector(
    endpoint: &QualificationEndpoint,
    credentials: Credentials<'_>,
    call: TwoStageCall,
    accepted_at: Instant,
    interrupt: &ConnectionInterrupt,
    expected: Option<&ExpectedIdentity>,
    connector: Arc<dyn ByteStreamConnector>,
) -> Result<(RetainedInstructionSession, IdentityResponse), TwoStageError> {
    connect_retained_expected_with_runtime(
        endpoint,
        credentials,
        call,
        accepted_at,
        interrupt,
        expected,
        TransportRuntime::system(connector),
    )
}

/// `accepted_at` must originate from `runtime.time`. Controlled time supports
/// admission and idle maintenance; operation methods refuse until migrated.
#[allow(clippy::too_many_arguments)]
pub fn connect_retained_expected_with_runtime(
    endpoint: &QualificationEndpoint,
    credentials: Credentials<'_>,
    call: TwoStageCall,
    accepted_at: Instant,
    interrupt: &ConnectionInterrupt,
    expected: Option<&ExpectedIdentity>,
    runtime: TransportRuntime,
) -> Result<(RetainedInstructionSession, IdentityResponse), TwoStageError> {
    let TransportRuntime { connector, time } = runtime;
    if call.parity_transaction_id != 1
        || call.identity_transaction_id != 2
        || call.connect_timeout > Duration::from_secs(3)
        || call.io_timeout > Duration::from_secs(3)
        || call.overall_timeout > Duration::from_secs(8)
    {
        return Err(TwoStageError::new(
            Stage::Parity,
            StageFailure::InvalidConfiguration,
        ));
    }
    let shared = IdentityEndpoint {
        address: endpoint.address,
        server_name: endpoint.address.ip().to_string(),
        session_id: endpoint.session_id.clone(),
        origin: endpoint.origin.clone(),
        leaf_sha256: endpoint.leaf_sha256,
    };
    let guest_empty_input = credentials.user_id == "mk-guest"
        && credentials.user_key == "bWFrZWJsb2NrLXh0b29s"
        && credentials.token.is_empty();
    let admitted = admit_identity_session_at(
        &shared,
        credentials,
        call,
        EndpointScope::ExplicitQualification,
        accepted_at,
        Some(interrupt),
        expected,
        true,
        connector.as_ref(),
        time.clone(),
    )
    .map_err(|mut error| {
        if interrupt.is_cancelled() {
            error.failure = StageFailure::Cancelled;
        }
        error
    })?;
    if interrupt.is_cancelled() {
        return Err(TwoStageError::new(Stage::Identity, StageFailure::Cancelled));
    }
    let guest_empty_token_admitted = guest_empty_input
        && admitted.responses.parity.data.is_object()
        && admitted
            .responses
            .parity
            .data
            .get("sessionToken")
            .is_none_or(|token| token.as_str() == Some(""));
    let AdmittedSession {
        registration,
        ws,
        _deadline_guard,
        responses,
        heartbeat,
        ..
    } = admitted;
    drop(_deadline_guard);
    let session = RetainedInstructionSession {
        heartbeat: heartbeat.expect("retained admission starts maintenance after parity"),
        _registration: registration,
        endpoint: shared,
        connector,
        ws,
        interrupt: interrupt.clone(),
        next_wire_id: 3,
        idle_window_started: time.now(),
        idle_frames: 0,
        expected_identity: expected.cloned(),
        guest_empty_token_admitted,
        placement_terminal: false,
        simulated_completion: None,
    };
    Ok((session, responses.identity))
}

impl RetainedInstructionSession {
    /// Pin the identity read at admission when the caller connected without
    /// one. Every later read on this session is checked against it; an
    /// identity that is already pinned never changes.
    pub fn pin_identity(&mut self, identity: ExpectedIdentity) {
        self.expected_identity.get_or_insert(identity);
    }
    fn require_system_time(&self, phase: RuntimePhase) -> Result<(), RetainedError> {
        if self.ws.time.is_system() {
            Ok(())
        } else {
            Err(RetainedError::new(
                phase,
                StageFailure::InvalidConfiguration,
            ))
        }
    }
    /// Start the wire ids again from 1 when the next `count` would pass the
    /// highest id, as Studio does, so a long job keeps its monitor. Only one
    /// request is outstanding at a time, so a reused id never meets a stale
    /// reply of the same number.
    fn make_room_for_ids(&mut self, count: u64) {
        if self
            .next_wire_id
            .checked_add(count.saturating_sub(1))
            .is_none_or(|last| last > MAX_WIRE_ID)
        {
            self.next_wire_id = 1;
        }
    }
    fn reserve_ids(&mut self, count: u64, phase: RuntimePhase) -> Result<u64, RetainedError> {
        self.make_room_for_ids(count);
        let last = self
            .next_wire_id
            .checked_add(count - 1)
            .ok_or(RetainedError::new(phase, StageFailure::WireIdExhausted))?;
        if last > MAX_WIRE_ID {
            return Err(RetainedError::new(phase, StageFailure::WireIdExhausted));
        }
        let first = self.next_wire_id;
        self.next_wire_id = last + 1;
        Ok(first)
    }

    fn operation_deadline(
        &self,
        accepted_at: Instant,
        phase: RuntimePhase,
    ) -> Result<Instant, RetainedError> {
        self.require_system_time(phase)?;
        self.operation_deadline_in_domain(accepted_at, phase)
    }

    // Settings, runtime, position/placement reads and admission/idle use this clock domain.
    // Other retained operations still enter through operation_deadline above.
    fn operation_deadline_in_domain(
        &self,
        accepted_at: Instant,
        phase: RuntimePhase,
    ) -> Result<Instant, RetainedError> {
        if self.placement_terminal {
            return Err(RetainedError::new(
                phase,
                StageFailure::InvalidConfiguration,
            ));
        }
        if self.interrupt.is_cancelled() {
            return Err(RetainedError::new(phase, StageFailure::Cancelled));
        }
        let deadline =
            accepted_at
                .checked_add(Duration::from_secs(8))
                .ok_or(RetainedError::new(
                    phase,
                    StageFailure::InvalidConfiguration,
                ))?;
        if self.ws.time.now() >= deadline {
            return Err(RetainedError::new(phase, StageFailure::Timeout));
        }
        Ok(deadline)
    }

    fn operation_guard(
        &self,
        deadline: Instant,
        phase: RuntimePhase,
    ) -> Result<DeadlineLease, RetainedError> {
        time::remaining(self.ws.time.as_ref(), deadline)
            .map_err(|e| RetainedError::from_transport(phase, e))?;
        self.ws
            .time
            .arm_interrupt(deadline, self.ws.control.clone())
            .map_err(|e| RetainedError::from_transport(phase, e))
    }

    fn send_fixed(
        &mut self,
        bytes: Vec<u8>,
        deadline: Instant,
        phase: RuntimePhase,
    ) -> Result<(), RetainedError> {
        if self.placement_terminal || self.interrupt.is_cancelled() {
            return Err(RetainedError::new(phase, StageFailure::Cancelled));
        }
        service_main_heartbeat(&mut self.ws, &mut self.heartbeat, deadline, &mut None)
            .map_err(|f| RetainedError::new(phase, f))?;
        set_socket_timeout_at(
            &self.ws.control,
            Duration::from_millis(100),
            deadline,
            self.ws.time.as_ref(),
        )
        .map_err(|e| RetainedError::from_transport(phase, e))?;
        crate::device_diagnostics::packet("outbound", &bytes);
        self.ws.send(Message::binary(bytes)).map_err(|e| {
            if self.interrupt.is_cancelled() {
                RetainedError::new(phase, StageFailure::Cancelled)
            } else if self.ws.time.now() >= deadline {
                RetainedError::new(phase, StageFailure::Timeout)
            } else {
                RetainedError::from_transport(phase, ws_error_at(e, deadline, self.ws.time.now()))
            }
        })
    }

    fn read_packet(
        &mut self,
        deadline: Instant,
        unsolicited: &mut usize,
        phase: RuntimePhase,
    ) -> Result<Option<Vec<u8>>, RetainedError> {
        self.read_packet_captured(
            deadline,
            unsolicited,
            phase,
            &mut None,
            0,
            Duration::from_millis(100),
        )
    }

    fn read_packet_poll(
        &mut self,
        deadline: Instant,
        unsolicited: &mut usize,
        phase: RuntimePhase,
    ) -> Result<Option<Vec<u8>>, RetainedError> {
        self.read_packet_captured(
            deadline,
            unsolicited,
            phase,
            &mut None,
            0,
            Duration::from_millis(2),
        )
    }

    fn read_packet_captured(
        &mut self,
        deadline: Instant,
        unsolicited: &mut usize,
        phase: RuntimePhase,
        capture: &mut Option<&mut dyn EvidenceSink>,
        expected_id: u64,
        io_timeout: Duration,
    ) -> Result<Option<Vec<u8>>, RetainedError> {
        if self.placement_terminal || self.interrupt.is_cancelled() {
            return Err(RetainedError::new(phase, StageFailure::Cancelled));
        }
        service_main_heartbeat(&mut self.ws, &mut self.heartbeat, deadline, capture)
            .map_err(|failure| RetainedError::new(phase, failure))?;
        let read_deadline = self
            .heartbeat
            .response_deadline()
            .map_or(deadline, |pong| deadline.min(pong));
        let _maintenance_guard = self
            .ws
            .time
            .arm_interrupt(read_deadline, self.ws.control.clone())
            .map_err(|e| RetainedError::from_transport(phase, e))?;
        set_socket_timeout_at(
            &self.ws.control,
            io_timeout,
            deadline,
            self.ws.time.as_ref(),
        )
        .map_err(|e| RetainedError::from_transport(phase, e))?;
        let message = match self.ws.read() {
            Ok(message) => message,
            Err(tungstenite::Error::Io(error))
                if matches!(
                    error.kind(),
                    io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
                ) && self.ws.time.now() < deadline
                    && !self.interrupt.is_cancelled() =>
            {
                return Ok(None);
            }
            Err(error) => {
                if self.interrupt.is_cancelled() {
                    return Err(RetainedError::new(phase, StageFailure::Cancelled));
                }
                // An overall lease closes I/O at its deadline. Classify that
                // closure using the injected clock, before generic EOF mapping.
                if self.ws.time.now() >= deadline {
                    return Err(RetainedError::new(phase, StageFailure::Timeout));
                }
                if self.heartbeat.check(self.ws.time.now()).is_err() {
                    if let Some(sink) = capture.as_deref_mut() {
                        sink.record(EvidenceRecord::new("instruction", "main_heartbeat_timeout"));
                    }
                    return Err(RetainedError::new(phase, StageFailure::Timeout));
                }
                return Err(if self.interrupt.is_cancelled() {
                    RetainedError::new(phase, StageFailure::Cancelled)
                } else {
                    RetainedError::from_transport(
                        phase,
                        ws_error_at(error, deadline, self.ws.time.now()),
                    )
                });
            }
        };
        if let Message::Binary(bytes) = &message {
            crate::device_diagnostics::packet("inbound", bytes);
        }
        if let Some(sink) = capture.as_deref_mut() {
            match &message {
                Message::Binary(bytes) if bytes.len() <= MAX_BINARY_PAYLOAD => {
                    sink.identity_packet(bytes, "identity_inbound_packet", expected_id);
                }
                Message::Binary(bytes) => {
                    let mut record =
                        EvidenceRecord::new("instruction", "identity_oversized_binary");
                    record.observed_len = Some(bytes.len());
                    record.expected_transaction_id = Some(expected_id);
                    record.header_hex =
                        Some(crate::evidence_sink::hex(&bytes[..bytes.len().min(10)]));
                    sink.record(record);
                }
                other => {
                    let (event, length) = match other {
                        Message::Ping(bytes) => ("identity_ping", bytes.len()),
                        Message::Pong(bytes) => ("identity_pong", bytes.len()),
                        Message::Text(text) => ("identity_text", text.len()),
                        Message::Close(close) => (
                            "identity_close",
                            close.as_ref().map_or(0, |frame| frame.reason.len() + 2),
                        ),
                        Message::Frame(frame) => ("identity_websocket_frame", frame.len()),
                        Message::Binary(_) => unreachable!(),
                    };
                    let mut record = EvidenceRecord::new("instruction", event);
                    record.observed_len = Some(length);
                    record.expected_transaction_id = Some(expected_id);
                    sink.record(record);
                }
            }
        }
        if let Message::Binary(bytes) = &message
            && main_heartbeat::is_pong(bytes)
        {
            count_unsolicited(unsolicited).map_err(|e| RetainedError::from_transport(phase, e))?;
            self.heartbeat
                .pong(self.ws.time.now())
                .map_err(|f| RetainedError::new(phase, f))?;
            if let Some(sink) = capture.as_deref_mut() {
                sink.record(EvidenceRecord::new("instruction", "main_heartbeat_pong"));
            }
            return Ok(None);
        }
        service_main_heartbeat(&mut self.ws, &mut self.heartbeat, deadline, capture)
            .map_err(|f| RetainedError::new(phase, f))?;
        match message {
            Message::Binary(bytes) if bytes.len() <= MAX_BINARY_PAYLOAD => {
                if let Some(completion) = &mut self.simulated_completion {
                    completion.observe(&bytes);
                }
                Ok(Some(bytes.to_vec()))
            }
            Message::Binary(_) => Err(RetainedError::new(phase, StageFailure::OversizedMessage)),
            Message::Ping(_) | Message::Pong(_) => {
                count_unsolicited(unsolicited)
                    .map_err(|e| RetainedError::from_transport(phase, e))?;
                Ok(None)
            }
            Message::Close(_) => Err(RetainedError::new(phase, StageFailure::Disconnected)),
            Message::Text(_) | Message::Frame(_) => {
                Err(RetainedError::new(phase, StageFailure::WrongMessageType))
            }
        }
    }

    fn read_identity_stage(
        &mut self,
        timestamp_ms: u64,
        wire_id: u64,
        deadline: Instant,
        unsolicited: &mut usize,
    ) -> Result<IdentityResponse, RetainedError> {
        self.read_identity_stage_captured(timestamp_ms, wire_id, deadline, unsolicited, &mut None)
    }

    fn read_identity_stage_captured(
        &mut self,
        timestamp_ms: u64,
        wire_id: u64,
        deadline: Instant,
        unsolicited: &mut usize,
        capture: &mut Option<&mut dyn EvidenceSink>,
    ) -> Result<IdentityResponse, RetainedError> {
        let phase = RuntimePhase::Identity;
        let (bytes, mut pending) = identity::start_identity(timestamp_ms, wire_id)
            .map_err(|_| RetainedError::new(phase, StageFailure::InvalidRequest))?;
        service_main_heartbeat(&mut self.ws, &mut self.heartbeat, deadline, capture)
            .map_err(|f| RetainedError::new(phase, f))?;
        if let Some(sink) = capture.as_deref_mut() {
            sink.identity_packet(&bytes, "identity_request_attempt", wire_id);
        }
        self.send_fixed(bytes, deadline, phase)?;
        loop {
            let Some(bytes) = self.read_packet_captured(
                deadline,
                unsolicited,
                phase,
                capture,
                wire_id,
                Duration::from_millis(100),
            )?
            else {
                continue;
            };
            let received = pending.receive(&bytes);
            if let Some(sink) = capture.as_deref_mut() {
                let mut record = EvidenceRecord::new("instruction", "identity_classification");
                record.expected_transaction_id = Some(wire_id);
                record.reason = Some(identity_classification_label(received.classification));
                sink.record(record);
            }
            match received.classification {
                ReceiveClassification::MatchedResponse => {
                    let response = received
                        .response
                        .ok_or(RetainedError::new(phase, StageFailure::InvalidFrame))?;
                    identity_gate(self.expected_identity.as_ref(), &response)
                        .map_err(|failure| RetainedError::new(phase, failure))?;
                    return Ok(response);
                }
                ReceiveClassification::DeviceError => {
                    let response = received
                        .response
                        .ok_or(RetainedError::new(phase, StageFailure::InvalidFrame))?;
                    return Err(RetainedError::new(
                        phase,
                        StageFailure::DeviceCode(response.code),
                    ));
                }
                ReceiveClassification::NotResponse | ReceiveClassification::UnmatchedResponse => {
                    count_unsolicited(unsolicited)
                        .map_err(|e| RetainedError::from_transport(phase, e))?;
                }
                _ => return Err(RetainedError::new(phase, StageFailure::InvalidFrame)),
            }
        }
    }

    /// One manual machineInfo read, with a fresh ID and an 8-second clock from
    /// controller acceptance. Any error is terminal for this owner.
    pub fn read_identity(
        &mut self,
        timestamp_ms: u64,
        accepted_at: Instant,
    ) -> Result<IdentityResponse, RetainedError> {
        self.read_identity_captured(timestamp_ms, accepted_at, None)
    }

    pub fn read_identity_captured(
        &mut self,
        timestamp_ms: u64,
        accepted_at: Instant,
        capture: Option<&mut dyn EvidenceSink>,
    ) -> Result<IdentityResponse, RetainedError> {
        let deadline = self.operation_deadline(accepted_at, RuntimePhase::Identity);
        self.read_identity_captured_with_deadline(timestamp_ms, deadline, capture)
    }

    // Same exchange/capture path, used by explicitly admitted synthetic transfer.
    fn read_identity_captured_in_domain(
        &mut self,
        timestamp_ms: u64,
        accepted_at: Instant,
        capture: Option<&mut dyn EvidenceSink>,
    ) -> Result<IdentityResponse, RetainedError> {
        let deadline = self.operation_deadline_in_domain(accepted_at, RuntimePhase::Identity);
        self.read_identity_captured_with_deadline(timestamp_ms, deadline, capture)
    }

    fn read_identity_captured_with_deadline(
        &mut self,
        timestamp_ms: u64,
        deadline: Result<Instant, RetainedError>,
        mut capture: Option<&mut dyn EvidenceSink>,
    ) -> Result<IdentityResponse, RetainedError> {
        let expected_id = self.next_wire_id;
        let phase = RuntimePhase::Identity;
        let result = (|| {
            let deadline = deadline?;
            let id = self.reserve_ids(1, phase)?;
            let _guard = self.operation_guard(deadline, phase)?;
            let mut unsolicited = 0;
            self.read_identity_stage_captured(
                timestamp_ms,
                id,
                deadline,
                &mut unsolicited,
                &mut capture,
            )
        })();
        if let Some(sink) = capture {
            let mut record = EvidenceRecord::new("instruction", "identity_outcome");
            record.expected_transaction_id = Some(expected_id);
            record.reason = Some(match &result {
                Ok(_) => "identity_success",
                Err(error) => identity_failure_label(error.failure),
            });
            if let Err(RetainedError {
                failure: StageFailure::DeviceCode(code),
                ..
            }) = &result
            {
                record.code = Some(*code);
            }
            sink.record(record);
        }
        result
    }

    /// Fresh machineInfo followed by runtime-infos on the same admitted socket.
    pub fn read_runtime(
        &mut self,
        timestamp_ms: u64,
        accepted_at: Instant,
    ) -> Result<(IdentityResponse, crate::runtime::RuntimeResponse), RetainedError> {
        let phase = RuntimePhase::Identity;
        let deadline = self.operation_deadline_in_domain(accepted_at, phase)?;
        let first_id = self.reserve_ids(2, RuntimePhase::Runtime)?;
        let runtime_timestamp = timestamp_ms.checked_add(1).ok_or(RetainedError::new(
            RuntimePhase::Runtime,
            StageFailure::InvalidRequest,
        ))?;
        let (bytes, mut pending) = crate::runtime::start_runtime(runtime_timestamp, first_id + 1)
            .map_err(|_| {
            RetainedError::new(RuntimePhase::Runtime, StageFailure::InvalidRequest)
        })?;
        let _guard = self.operation_guard(deadline, phase)?;
        let mut unsolicited = 0;
        let identity =
            self.read_identity_stage(timestamp_ms, first_id, deadline, &mut unsolicited)?;
        let phase = RuntimePhase::Runtime;
        self.send_fixed(bytes, deadline, phase)?;
        loop {
            let Some(bytes) = self.read_packet(deadline, &mut unsolicited, phase)? else {
                continue;
            };
            let received = pending.receive(&bytes);
            match received.classification {
                ReceiveClassification::MatchedResponse => {
                    let runtime = received
                        .response
                        .ok_or(RetainedError::new(phase, StageFailure::InvalidFrame))?;
                    return Ok((identity, runtime));
                }
                ReceiveClassification::DeviceError => {
                    let response = received
                        .response
                        .ok_or(RetainedError::new(phase, StageFailure::InvalidFrame))?;
                    return Err(RetainedError::new(
                        phase,
                        StageFailure::DeviceCode(response.code),
                    ));
                }
                ReceiveClassification::NotResponse | ReceiveClassification::UnmatchedResponse => {
                    count_unsolicited(&mut unsolicited)
                        .map_err(|e| RetainedError::from_transport(phase, e))?;
                }
                _ => return Err(RetainedError::new(phase, StageFailure::InvalidFrame)),
            }
        }
    }

    /// Five fixed, sequential observations on this admitted instruction socket.
    /// A failure shuts down this owner. Success leaves it available for another
    /// manual read. The bundle is sequential evidence, not a physical snapshot.
    pub fn read_placement(
        &mut self,
        timestamp_ms: u64,
        accepted_at: Instant,
    ) -> Result<PlacementSuccess, PlacementError> {
        let mut evidence = PlacementEvidence::default();
        let result = self.read_placement_inner(timestamp_ms, accepted_at, &mut evidence);
        match result {
            Ok(()) => Ok(PlacementSuccess { evidence }),
            Err((phase, failure)) => {
                self.placement_terminal = true;
                let _ = self.ws.control.interrupt();
                Err(PlacementError {
                    phase,
                    failure,
                    partial: Box::new(evidence),
                })
            }
        }
    }

    /// Three fixed sequential reads on this admitted owner. Any failure retires it.
    pub fn read_accessory_settings(
        &mut self,
        timestamp_ms: u64,
        accepted_at: Instant,
    ) -> Result<SettingsSuccess, SettingsError> {
        let mut evidence = SettingsEvidence::default();
        match self.read_accessory_settings_inner(timestamp_ms, accepted_at, &mut evidence) {
            Ok(()) => Ok(SettingsSuccess { evidence }),
            Err((phase, failure)) => {
                self.placement_terminal = true;
                let _ = self.ws.control.interrupt();
                Err(SettingsError {
                    phase,
                    failure,
                    partial: Box::new(evidence),
                })
            }
        }
    }

    /// Identity-bound fixed 15-key config observation on this retained owner.
    /// Any failure retires the socket; success leaves it available for another
    /// explicit manual read. This is sequential evidence, not a snapshot.
    pub fn read_device_settings(
        &mut self,
        timestamp_ms: u64,
        accepted_at: Instant,
    ) -> Result<DeviceSettingsSuccess, DeviceSettingsError> {
        let mut evidence = DeviceSettingsEvidence::default();
        match self.read_device_settings_inner(timestamp_ms, accepted_at, &mut evidence) {
            Ok(()) => Ok(DeviceSettingsSuccess { evidence }),
            Err((phase, failure)) => {
                self.placement_terminal = true;
                let _ = self.ws.control.interrupt();
                Err(DeviceSettingsError {
                    phase,
                    failure,
                    partial: Box::new(evidence),
                })
            }
        }
    }

    fn read_device_settings_inner(
        &mut self,
        timestamp_ms: u64,
        accepted_at: Instant,
        evidence: &mut DeviceSettingsEvidence,
    ) -> Result<(), (DeviceSettingsPhase, StageFailure)> {
        use DeviceSettingsPhase as P;
        if self.placement_terminal || self.expected_identity.is_none() {
            return Err((P::Identity, StageFailure::InvalidConfiguration));
        }
        let deadline = self
            .operation_deadline_in_domain(accepted_at, RuntimePhase::Identity)
            .map_err(|e| (P::Identity, e.failure))?;
        self.make_room_for_ids(3);
        self.next_wire_id
            .checked_add(2)
            .filter(|last| *last <= MAX_WIRE_ID)
            .ok_or((P::Identity, StageFailure::WireIdExhausted))?;
        identity::start_identity(timestamp_ms, self.next_wire_id)
            .map_err(|_| (P::Identity, StageFailure::InvalidRequest))?;
        let config = crate::device_settings::start_device_settings_read(
            timestamp_ms
                .checked_add(1)
                .ok_or((P::Configs, StageFailure::InvalidRequest))?,
            self.next_wire_id + 1,
        )
        .map_err(|_| (P::Configs, StageFailure::InvalidRequest))?;
        let state = crate::accessory_settings::start_settings_read(
            crate::accessory_settings::SettingsRead::State,
            timestamp_ms
                .checked_add(2)
                .ok_or((P::State, StageFailure::InvalidRequest))?,
            self.next_wire_id + 2,
        )
        .map_err(|_| (P::State, StageFailure::InvalidRequest))?;
        let first_id = self
            .reserve_ids(3, RuntimePhase::Identity)
            .map_err(|e| (P::Identity, e.failure))?;
        let _guard = self
            .operation_guard(deadline, RuntimePhase::Identity)
            .map_err(|e| (P::Identity, e.failure))?;
        let mut unsolicited = 0;
        evidence.identity = Some(
            self.read_identity_stage(timestamp_ms, first_id, deadline, &mut unsolicited)
                .map_err(|e| (P::Identity, e.failure))?,
        );
        evidence.configs = Some(
            self.device_config_stage(config, deadline, &mut unsolicited)
                .map_err(|e| (P::Configs, e))?,
        );
        evidence.state = Some(
            self.device_accessory_stage(state, deadline, &mut unsolicited)
                .map_err(|e| (P::State, e))?,
        );
        Ok(())
    }

    fn device_config_stage(
        &mut self,
        (frame, mut pending): (Vec<u8>, crate::device_settings::PendingDeviceSettingsRead),
        deadline: Instant,
        unsolicited: &mut usize,
    ) -> Result<crate::device_settings::DeviceSettingsReadResponse, StageFailure> {
        self.send_fixed(frame, deadline, RuntimePhase::Identity)
            .map_err(|e| e.failure)?;
        loop {
            let Some(bytes) = self
                .read_packet(deadline, unsolicited, RuntimePhase::Identity)
                .map_err(|e| e.failure)?
            else {
                continue;
            };
            let received = pending.receive(&bytes);
            match received.classification {
                ReceiveClassification::MatchedResponse => {
                    return received.response.ok_or(StageFailure::InvalidFrame);
                }
                ReceiveClassification::DeviceError => {
                    return Err(StageFailure::DeviceCode(
                        received.response.ok_or(StageFailure::InvalidFrame)?.code(),
                    ));
                }
                ReceiveClassification::NotResponse | ReceiveClassification::UnmatchedResponse => {
                    count_unsolicited(unsolicited)
                        .map_err(|e| stage_transport_error(Stage::Identity, e).failure)?
                }
                _ => return Err(StageFailure::InvalidFrame),
            }
        }
    }
    fn device_accessory_stage(
        &mut self,
        (frame, mut pending): (Vec<u8>, crate::accessory_settings::PendingSettingsRead),
        deadline: Instant,
        unsolicited: &mut usize,
    ) -> Result<crate::accessory_settings::SettingsReadResponse, StageFailure> {
        self.send_fixed(frame, deadline, RuntimePhase::Identity)
            .map_err(|e| e.failure)?;
        loop {
            let Some(bytes) = self
                .read_packet(deadline, unsolicited, RuntimePhase::Identity)
                .map_err(|e| e.failure)?
            else {
                continue;
            };
            let received = pending.receive(&bytes);
            match received.classification {
                ReceiveClassification::MatchedResponse => {
                    return received.response.ok_or(StageFailure::InvalidFrame);
                }
                ReceiveClassification::DeviceError => {
                    return Err(StageFailure::DeviceCode(
                        received.response.ok_or(StageFailure::InvalidFrame)?.code(),
                    ));
                }
                ReceiveClassification::NotResponse | ReceiveClassification::UnmatchedResponse => {
                    count_unsolicited(unsolicited)
                        .map_err(|e| stage_transport_error(Stage::Identity, e).failure)?
                }
                _ => return Err(StageFailure::InvalidFrame),
            }
        }
    }

    pub fn edit_device_settings(
        &mut self,
        edit: crate::device_settings::DeviceSettingEdit,
        timestamp_ms: u64,
        accepted_at: Instant,
    ) -> Result<DeviceSettingsEditSuccess, DeviceSettingsEditError> {
        use crate::device_settings::SettingsWriteOutcome as O;
        let mut outcome = O::NotSent;
        let result = self.edit_device_settings_inner(edit, timestamp_ms, accepted_at, &mut outcome);
        result.map_err(|(phase, failure)| {
            self.placement_terminal = true;
            let _ = self.ws.control.interrupt();
            DeviceSettingsEditError {
                phase,
                failure,
                write_outcome: outcome,
            }
        })
    }
    fn edit_device_settings_inner(
        &mut self,
        edit: crate::device_settings::DeviceSettingEdit,
        timestamp_ms: u64,
        accepted_at: Instant,
        outcome: &mut crate::device_settings::SettingsWriteOutcome,
    ) -> Result<DeviceSettingsEditSuccess, (DeviceSettingsEditPhase, StageFailure)> {
        use crate::device_settings::SettingsWriteOutcome as O;
        use DeviceSettingsEditPhase as P;
        edit.validate()
            .map_err(|_| (P::Eligibility, StageFailure::InvalidRequest))?;
        if self.placement_terminal || self.expected_identity.is_none() {
            return Err((P::Identity, StageFailure::InvalidConfiguration));
        }
        let deadline = self
            .operation_deadline_in_domain(accepted_at, RuntimePhase::Identity)
            .map_err(|e| (P::Identity, e.failure))?;
        self.make_room_for_ids(5);
        self.next_wire_id
            .checked_add(4)
            .filter(|last| *last <= MAX_WIRE_ID)
            .ok_or((P::Identity, StageFailure::WireIdExhausted))?;
        let timestamp = |offset| {
            timestamp_ms
                .checked_add(offset)
                .ok_or((P::Identity, StageFailure::InvalidRequest))
        };
        identity::start_identity(timestamp_ms, self.next_wire_id)
            .map_err(|_| (P::Identity, StageFailure::InvalidRequest))?;
        let config = crate::device_settings::start_device_settings_read(
            timestamp(1)?,
            self.next_wire_id + 1,
        )
        .map_err(|_| (P::Configs, StageFailure::InvalidRequest))?;
        let state = crate::accessory_settings::start_settings_read(
            crate::accessory_settings::SettingsRead::State,
            timestamp(2)?,
            self.next_wire_id + 2,
        )
        .map_err(|_| (P::State, StageFailure::InvalidRequest))?;
        let (write, mut pending) = crate::device_settings::start_device_settings_edit(
            edit,
            timestamp(3)?,
            self.next_wire_id + 3,
        )
        .map_err(|_| (P::Write, StageFailure::InvalidRequest))?;
        let readback = crate::device_settings::start_device_settings_read(
            timestamp(4)?,
            self.next_wire_id + 4,
        )
        .map_err(|_| (P::Readback, StageFailure::InvalidRequest))?;
        let first_id = self
            .reserve_ids(5, RuntimePhase::Identity)
            .map_err(|e| (P::Identity, e.failure))?;
        let _guard = self
            .operation_guard(deadline, RuntimePhase::Identity)
            .map_err(|e| (P::Identity, e.failure))?;
        let mut unsolicited = 0;
        let identity = self
            .read_identity_stage(timestamp_ms, first_id, deadline, &mut unsolicited)
            .map_err(|e| (P::Identity, e.failure))?;
        let config = self
            .device_config_stage(config, deadline, &mut unsolicited)
            .map_err(|e| (P::Configs, e))?;
        let state = self
            .device_accessory_stage(state, deadline, &mut unsolicited)
            .map_err(|e| (P::State, e))?;
        let mut evidence = DeviceSettingsEvidence {
            identity: Some(identity),
            configs: Some(config),
            state: Some(state),
        };
        let settings = evidence
            .projection()
            .ok_or((P::Eligibility, StageFailure::InvalidFrame))?;
        let accessories = evidence
            .accessory_projection()
            .ok_or((P::Eligibility, StageFailure::InvalidFrame))?;
        if !edit.eligible(&settings, &accessories) {
            return Err((P::Eligibility, StageFailure::InvalidConfiguration));
        }
        if self.interrupt.is_cancelled() {
            return Err((P::Write, StageFailure::Cancelled));
        }
        if self.ws.time.now() >= deadline {
            return Err((P::Write, StageFailure::Timeout));
        }
        // Once entering the send path, failure cannot establish that no write bytes escaped.
        *outcome = O::Unconfirmed;
        self.send_fixed(write, deadline, RuntimePhase::Identity)
            .map_err(|e| (P::Write, e.failure))?;
        loop {
            let Some(bytes) = self
                .read_packet(deadline, &mut unsolicited, RuntimePhase::Identity)
                .map_err(|e| (P::Write, e.failure))?
            else {
                continue;
            };
            let received = pending.receive(&bytes);
            match received.classification {
                ReceiveClassification::MatchedResponse => {
                    *outcome = O::Acknowledged;
                    break;
                }
                ReceiveClassification::DeviceError => {
                    *outcome = O::Rejected;
                    return Err((
                        P::Write,
                        StageFailure::DeviceCode(
                            received
                                .response
                                .ok_or((P::Write, StageFailure::InvalidFrame))?
                                .code,
                        ),
                    ));
                }
                ReceiveClassification::NotResponse | ReceiveClassification::UnmatchedResponse => {
                    count_unsolicited(&mut unsolicited).map_err(|e| {
                        (P::Write, stage_transport_error(Stage::Identity, e).failure)
                    })?
                }
                _ => return Err((P::Write, StageFailure::InvalidFrame)),
            }
        }
        evidence.configs = Some(
            self.device_config_stage(readback, deadline, &mut unsolicited)
                .map_err(|e| (P::Readback, e))?,
        );
        let settings = evidence
            .projection()
            .ok_or((P::Readback, StageFailure::InvalidFrame))?;
        let accessories = evidence
            .accessory_projection()
            .ok_or((P::Readback, StageFailure::InvalidFrame))?;
        Ok(DeviceSettingsEditSuccess {
            confirmed: edit.confirmed_by(&settings),
            settings,
            accessories,
        })
    }

    fn read_accessory_settings_inner(
        &mut self,
        timestamp_ms: u64,
        accepted_at: Instant,
        evidence: &mut SettingsEvidence,
    ) -> Result<(), (SettingsPhase, StageFailure)> {
        use crate::accessory_settings::{SettingsRead, start_settings_read};
        use SettingsPhase as P;
        if self.placement_terminal || self.expected_identity.is_none() {
            return Err((P::Identity, StageFailure::InvalidConfiguration));
        }
        let deadline = self
            .operation_deadline(accepted_at, RuntimePhase::Identity)
            .map_err(|e| (P::Identity, e.failure))?;
        self.make_room_for_ids(3);
        let last = self
            .next_wire_id
            .checked_add(2)
            .filter(|last| *last <= MAX_WIRE_ID)
            .ok_or((P::Identity, StageFailure::WireIdExhausted))?;
        identity::start_identity(timestamp_ms, self.next_wire_id)
            .map_err(|_| (P::Identity, StageFailure::InvalidRequest))?;
        let mut prepared = Vec::with_capacity(2);
        for (index, (phase, read)) in [
            (P::Configs, SettingsRead::Configs),
            (P::State, SettingsRead::State),
        ]
        .into_iter()
        .enumerate()
        {
            let timestamp = timestamp_ms
                .checked_add(index as u64 + 1)
                .ok_or((phase, StageFailure::InvalidRequest))?;
            let pair = start_settings_read(read, timestamp, self.next_wire_id + index as u64 + 1)
                .map_err(|_| (phase, StageFailure::InvalidRequest))?;
            prepared.push((phase, pair));
        }
        debug_assert_eq!(last, self.next_wire_id + 2);
        let first_id = self
            .reserve_ids(3, RuntimePhase::Identity)
            .map_err(|e| (P::Identity, e.failure))?;
        let _guard = self
            .operation_guard(deadline, RuntimePhase::Identity)
            .map_err(|e| (P::Identity, e.failure))?;
        let mut unsolicited = 0;
        evidence.identity = Some(
            self.read_identity_stage(timestamp_ms, first_id, deadline, &mut unsolicited)
                .map_err(|e| (P::Identity, e.failure))?,
        );
        for (phase, (bytes, mut pending)) in prepared {
            self.send_fixed(bytes, deadline, RuntimePhase::Identity)
                .map_err(|e| (phase, e.failure))?;
            loop {
                let Some(bytes) = self
                    .read_packet(deadline, &mut unsolicited, RuntimePhase::Identity)
                    .map_err(|e| (phase, e.failure))?
                else {
                    continue;
                };
                let received = pending.receive(&bytes);
                match received.classification {
                    ReceiveClassification::MatchedResponse => {
                        let response = received
                            .response
                            .ok_or((phase, StageFailure::InvalidFrame))?;
                        match phase {
                            P::Configs => evidence.configs = Some(response),
                            P::State => evidence.state = Some(response),
                            P::Identity => unreachable!(),
                        }
                        break;
                    }
                    ReceiveClassification::DeviceError => {
                        let response = received
                            .response
                            .ok_or((phase, StageFailure::InvalidFrame))?;
                        return Err((phase, StageFailure::DeviceCode(response.code())));
                    }
                    ReceiveClassification::NotResponse
                    | ReceiveClassification::UnmatchedResponse => {
                        count_unsolicited(&mut unsolicited).map_err(|e| {
                            (phase, stage_transport_error(Stage::Identity, e).failure)
                        })?;
                    }
                    _ => return Err((phase, StageFailure::InvalidFrame)),
                }
            }
        }
        Ok(())
    }

    fn read_placement_inner(
        &mut self,
        timestamp_ms: u64,
        accepted_at: Instant,
        evidence: &mut PlacementEvidence,
    ) -> Result<(), (PlacementPhase, StageFailure)> {
        use crate::placement_reads::{PlacementRead, start_placement_read};
        use PlacementPhase as P;
        const STEPS: [(P, PlacementRead); 4] = [
            (P::InstalledHead, PlacementRead::InstalledHead),
            (P::AbsoluteHeadPosition, PlacementRead::AbsoluteHeadPosition),
            (P::LaserPointOne, PlacementRead::LaserPointOne),
            (P::LaserPointTwo, PlacementRead::LaserPointTwo),
        ];
        if self.placement_terminal || self.expected_identity.is_none() {
            return Err((P::Identity, StageFailure::InvalidConfiguration));
        }
        let deadline = self
            .operation_deadline_in_domain(accepted_at, RuntimePhase::Identity)
            .map_err(|e| (P::Identity, e.failure))?;
        // Preflight every timestamp, ID and codec encoding before the first write.
        self.make_room_for_ids(5);
        let last = self
            .next_wire_id
            .checked_add(4)
            .filter(|last| *last <= MAX_WIRE_ID)
            .ok_or((P::Identity, StageFailure::WireIdExhausted))?;
        identity::start_identity(timestamp_ms, self.next_wire_id)
            .map_err(|_| (P::Identity, StageFailure::InvalidRequest))?;
        let mut prepared = Vec::with_capacity(4);
        for (index, (phase, read)) in STEPS.iter().copied().enumerate() {
            let timestamp = timestamp_ms
                .checked_add(index as u64 + 1)
                .ok_or((phase, StageFailure::InvalidRequest))?;
            let id = self.next_wire_id + index as u64 + 1;
            let pair = start_placement_read(read, timestamp, id)
                .map_err(|_| (phase, StageFailure::InvalidRequest))?;
            prepared.push((phase, pair));
        }
        debug_assert_eq!(last, self.next_wire_id + 4);
        let first_id = self
            .reserve_ids(5, RuntimePhase::Identity)
            .map_err(|e| (P::Identity, e.failure))?;
        let _guard = self
            .operation_guard(deadline, RuntimePhase::Identity)
            .map_err(|e| (P::Identity, e.failure))?;
        let mut unsolicited = 0;
        evidence.identity = Some(
            self.read_identity_stage(timestamp_ms, first_id, deadline, &mut unsolicited)
                .map_err(|e| (P::Identity, e.failure))?,
        );
        for (index, (phase, (bytes, mut pending))) in prepared.into_iter().enumerate() {
            self.send_fixed(bytes, deadline, RuntimePhase::Identity)
                .map_err(|e| (phase, e.failure))?;
            loop {
                let Some(bytes) = self
                    .read_packet(deadline, &mut unsolicited, RuntimePhase::Identity)
                    .map_err(|e| (phase, e.failure))?
                else {
                    continue;
                };
                let received = pending.receive(&bytes);
                match received.classification {
                    ReceiveClassification::MatchedResponse => {
                        evidence.reads[index] = Some(
                            received
                                .response
                                .ok_or((phase, StageFailure::InvalidFrame))?,
                        );
                        break;
                    }
                    ReceiveClassification::DeviceError => {
                        let response = received
                            .response
                            .ok_or((phase, StageFailure::InvalidFrame))?;
                        return Err((phase, StageFailure::DeviceCode(response.code())));
                    }
                    ReceiveClassification::NotResponse
                    | ReceiveClassification::UnmatchedResponse => {
                        count_unsolicited(&mut unsolicited).map_err(|e| {
                            (phase, stage_transport_error(Stage::Identity, e).failure)
                        })?;
                    }
                    _ => return Err((phase, StageFailure::InvalidFrame)),
                }
            }
        }
        Ok(())
    }

    /// One correlated passive position getter; never creates placement evidence.
    pub fn read_hardware_position(
        &mut self,
        timestamp: u64,
        accepted_at: Instant,
    ) -> Result<[f64; 2], RetainedError> {
        let phase = RuntimePhase::Identity;
        let deadline = self.operation_deadline_in_domain(accepted_at, phase)?;
        let id = self.reserve_ids(1, phase)?;
        let (bytes, mut pending) = crate::placement_reads::start_placement_read(
            crate::placement_reads::PlacementRead::AbsoluteHeadPosition,
            timestamp,
            id,
        )
        .map_err(|_| RetainedError::new(phase, StageFailure::InvalidRequest))?;
        let _guard = self.operation_guard(deadline, phase)?;
        self.send_fixed(bytes, deadline, phase)?;
        let mut unsolicited = 0;
        loop {
            let Some(bytes) = self.read_packet(deadline, &mut unsolicited, phase)? else {
                continue;
            };
            let received = pending.receive(&bytes);
            match received.classification {
                ReceiveClassification::MatchedResponse => {
                    let position = received
                        .response
                        .and_then(|r| r.absolute_position())
                        .ok_or_else(|| RetainedError::new(phase, StageFailure::InvalidFrame))?;
                    // This is passive, unqualified telemetry, not admission
                    // of material geometry or movement. The head can report a
                    // finite position just outside the nominal bed (observed
                    // negative Y during marking); retiring the connection here
                    // makes an otherwise successful Cancel fail on its next poll.
                    if let (Some(x), Some(y)) = (position.x, position.y) {
                        return Ok([x, y]);
                    }
                    return Err(RetainedError::new(phase, StageFailure::InvalidFrame));
                }
                ReceiveClassification::DeviceError => {
                    return Err(RetainedError::new(
                        phase,
                        received.response.map_or(StageFailure::InvalidFrame, |r| {
                            StageFailure::DeviceCode(r.code())
                        }),
                    ));
                }
                ReceiveClassification::NotResponse | ReceiveClassification::UnmatchedResponse => {
                    count_unsolicited(&mut unsolicited).map_err(|e| {
                        RetainedError::new(phase, stage_transport_error(Stage::Identity, e).failure)
                    })?;
                }
                _ => return Err(RetainedError::new(phase, StageFailure::InvalidFrame)),
            }
        }
    }

    /// The two passive-head calibration reads Studio makes at connect time
    /// (`Zcontrol` offsets 1 and 3). Like Studio, a laser that answers with an
    /// error code counts as uncalibrated; transport failures still fail.
    pub fn read_hot_pen_calibration(
        &mut self,
        timestamp: u64,
        accepted_at: Instant,
    ) -> Result<lasercraft_plan::foil::HotPenCalibration, RetainedError> {
        use crate::placement_reads::PlacementRead;
        let phase = RuntimePhase::Identity;
        let deadline = self.operation_deadline_in_domain(accepted_at, phase)?;
        let first = self.reserve_ids(2, phase)?;
        let _guard = self.operation_guard(deadline, phase)?;
        let mut unsolicited = 0;
        let mut values: [Option<String>; 2] = [None, None];
        for (index, read) in [PlacementRead::HotPenRedCross, PlacementRead::HotPenZ]
            .into_iter()
            .enumerate()
        {
            let stamp = timestamp
                .checked_add(index as u64)
                .ok_or_else(|| RetainedError::new(phase, StageFailure::InvalidRequest))?;
            let (bytes, mut pending) =
                crate::placement_reads::start_placement_read(read, stamp, first + index as u64)
                    .map_err(|_| RetainedError::new(phase, StageFailure::InvalidRequest))?;
            self.send_fixed(bytes, deadline, phase)?;
            loop {
                let Some(bytes) = self.read_packet(deadline, &mut unsolicited, phase)? else {
                    continue;
                };
                let received = pending.receive(&bytes);
                match received.classification {
                    ReceiveClassification::MatchedResponse => {
                        values[index] = received
                            .response
                            .as_ref()
                            .and_then(|r| r.calibration_text())
                            .map(str::to_owned);
                        break;
                    }
                    ReceiveClassification::DeviceError => break,
                    ReceiveClassification::NotResponse
                    | ReceiveClassification::UnmatchedResponse => {
                        count_unsolicited(&mut unsolicited).map_err(|e| {
                            RetainedError::new(
                                phase,
                                stage_transport_error(Stage::Identity, e).failure,
                            )
                        })?;
                    }
                    _ => return Err(RetainedError::new(phase, StageFailure::InvalidFrame)),
                }
            }
        }
        Ok(lasercraft_plan::foil::HotPenCalibration::from_values(
            values[0].as_deref(),
            values[1].as_deref(),
        ))
    }

    /// Read what the machine reports about itself. A read it refuses leaves
    /// those values unknown; transport failures still fail.
    pub fn read_device_details(
        &mut self,
        timestamp: u64,
        accepted_at: Instant,
    ) -> Result<crate::device_details::DeviceDetails, RetainedError> {
        use crate::device_details::{DETAIL_READS, DeviceDetails};
        let phase = RuntimePhase::Identity;
        let deadline = self.operation_deadline_in_domain(accepted_at, phase)?;
        let first = self.reserve_ids(DETAIL_READS.len() as u64, phase)?;
        let _guard = self.operation_guard(deadline, phase)?;
        let mut unsolicited = 0;
        let mut details = DeviceDetails::default();
        for (index, read) in DETAIL_READS.into_iter().enumerate() {
            let index = index as u64;
            let (bytes, mut pending) = timestamp
                .checked_add(index)
                .and_then(|stamp| {
                    crate::identity::start_fixed_get(read.getter(), stamp, first + index).ok()
                })
                .ok_or_else(|| RetainedError::new(phase, StageFailure::InvalidRequest))?;
            self.send_fixed(bytes, deadline, phase)?;
            loop {
                let Some(bytes) = self.read_packet(deadline, &mut unsolicited, phase)? else {
                    continue;
                };
                let received = pending.receive(&bytes);
                match received.classification {
                    ReceiveClassification::MatchedResponse => {
                        if let Some(response) = &received.response {
                            details.observe(read, &response.data);
                        }
                        break;
                    }
                    ReceiveClassification::DeviceError => break,
                    ReceiveClassification::NotResponse
                    | ReceiveClassification::UnmatchedResponse => {
                        count_unsolicited(&mut unsolicited).map_err(|e| {
                            RetainedError::new(
                                phase,
                                stage_transport_error(Stage::Identity, e).failure,
                            )
                        })?;
                    }
                    _ => return Err(RetainedError::new(phase, StageFailure::InvalidFrame)),
                }
            }
        }
        Ok(details)
    }

    /// Consume at most one idle frame. Ordinary idle timeout is not failure.
    pub fn poll_idle(&mut self, max_wait: Duration) -> Result<(), RetainedError> {
        self.poll_idle_with_assembly_limit(max_wait, Duration::from_secs(8))
    }

    fn poll_idle_with_assembly_limit(
        &mut self,
        max_wait: Duration,
        assembly_limit: Duration,
    ) -> Result<(), RetainedError> {
        let phase = RuntimePhase::Identity;
        if self.placement_terminal {
            return Err(RetainedError::new(
                phase,
                StageFailure::InvalidConfiguration,
            ));
        }
        if self.interrupt.is_cancelled() {
            return Err(RetainedError::new(phase, StageFailure::Cancelled));
        }
        let maintenance_deadline = self.ws.time.now() + assembly_limit;
        service_main_heartbeat(
            &mut self.ws,
            &mut self.heartbeat,
            maintenance_deadline,
            &mut None,
        )
        .map_err(|f| RetainedError::new(phase, f))?;
        let wait = max_wait.min(Duration::from_millis(100));
        if wait.is_zero() {
            return Ok(());
        }
        // A socket read timeout bounds one underlying read, not tungstenite's
        // whole fragmented-message loop. The independent assembly cap closes
        // an owner that never finishes a message; it is a local resource bound,
        // not an application heartbeat or a machine liveness assertion.
        let hard_deadline = self
            .heartbeat
            .response_deadline()
            .map_or(self.ws.time.now() + assembly_limit, |pong| {
                (self.ws.time.now() + assembly_limit).min(pong)
            });
        let _guard = self
            .ws
            .time
            .arm_interrupt(hard_deadline, self.ws.control.clone())
            .map_err(|e| RetainedError::from_transport(phase, e))?;
        self.ws
            .control
            .set_read_timeout(Some(wait))
            .map_err(|e| RetainedError::from_transport(phase, TransportError::Io(e)))?;
        let message = match self.ws.read() {
            Ok(message) => message,
            Err(tungstenite::Error::Io(error))
                if matches!(
                    error.kind(),
                    io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
                ) && !self.interrupt.is_cancelled() =>
            {
                return Ok(());
            }
            Err(error) => {
                return Err(if self.interrupt.is_cancelled() {
                    RetainedError::new(phase, StageFailure::Cancelled)
                } else {
                    RetainedError::from_transport(
                        phase,
                        ws_error_at(error, hard_deadline, self.ws.time.now()),
                    )
                });
            }
        };
        match message {
            Message::Binary(bytes) if bytes.len() <= MAX_BINARY_PAYLOAD => {
                if main_heartbeat::is_pong(&bytes) {
                    self.heartbeat
                        .pong(self.ws.time.now())
                        .map_err(|f| RetainedError::new(phase, f))?;
                }
            }
            Message::Binary(_) => {
                return Err(RetainedError::new(phase, StageFailure::OversizedMessage));
            }
            Message::Ping(_) | Message::Pong(_) => {}
            Message::Close(_) => {
                return Err(RetainedError::new(phase, StageFailure::Disconnected));
            }
            Message::Text(_) | Message::Frame(_) => {
                return Err(RetainedError::new(phase, StageFailure::WrongMessageType));
            }
        }
        if self.ws.time.now().duration_since(self.idle_window_started) >= Duration::from_secs(60) {
            self.idle_window_started = self.ws.time.now();
            self.idle_frames = 0;
        }
        self.idle_frames += 1;
        if self.idle_frames > 1024 {
            return Err(RetainedError::new(
                phase,
                StageFailure::TooManyUnsolicitedMessages,
            ));
        }
        service_main_heartbeat(&mut self.ws, &mut self.heartbeat, hard_deadline, &mut None)
            .map_err(|f| RetainedError::new(phase, f))?;
        Ok(())
    }
}

fn service_main_heartbeat(
    ws: &mut SecureWebSocket,
    heartbeat: &mut main_heartbeat::MainHeartbeat,
    deadline: Instant,
    capture: &mut Option<&mut dyn EvidenceSink>,
) -> Result<(), StageFailure> {
    let now = ws.time.now();
    if now >= deadline {
        return Err(StageFailure::Timeout);
    }
    if let Err(failure) = heartbeat.check(now) {
        if let Some(sink) = capture.as_deref_mut() {
            sink.record(EvidenceRecord::new("instruction", "main_heartbeat_timeout"));
        }
        return Err(failure);
    }
    if !heartbeat.due(now) {
        return Ok(());
    }
    let timestamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|d| u64::try_from(d.as_millis()).ok())
        .ok_or(StageFailure::InvalidRequest)?;
    let bytes = main_heartbeat::encode(timestamp)?;
    set_socket_timeout_at(
        &ws.control,
        Duration::from_millis(100),
        deadline,
        ws.time.as_ref(),
    )
    .map_err(|_| StageFailure::Timeout)?;
    if let Some(sink) = capture.as_deref_mut() {
        sink.identity_packet(&bytes, "main_heartbeat_send_attempt", main_heartbeat::ID);
    }
    heartbeat.sent(ws.time.now());
    ws.send(Message::binary(bytes)).map_err(|_| {
        if ws.time.now() >= deadline {
            StageFailure::Timeout
        } else {
            StageFailure::Disconnected
        }
    })
}

fn identity_classification_label(classification: ReceiveClassification) -> &'static str {
    match classification {
        ReceiveClassification::MatchedResponse => "matched_response",
        ReceiveClassification::DeviceError => "device_error",
        ReceiveClassification::NotResponse => "not_response",
        ReceiveClassification::UnmatchedResponse => "unmatched_response",
        ReceiveClassification::InvalidEnvelope => "invalid_envelope",
        ReceiveClassification::ChecksumMismatch => "checksum_mismatch",
        ReceiveClassification::UnexpectedProfile => "unexpected_profile",
        ReceiveClassification::InvalidBody => "invalid_body",
        ReceiveClassification::InvalidResponse => "invalid_response",
        ReceiveClassification::AlreadyComplete => "already_complete",
    }
}

pub fn identity_failure_label(failure: StageFailure) -> &'static str {
    match failure {
        StageFailure::InvalidConfiguration => "identity_invalid_configuration",
        StageFailure::InvalidRequest => "identity_invalid_request",
        StageFailure::Timeout => "identity_timeout",
        StageFailure::Disconnected => "identity_disconnected",
        StageFailure::Transport => "identity_transport",
        StageFailure::WrongMessageType => "identity_wrong_message_type",
        StageFailure::OversizedMessage => "identity_oversized_message",
        StageFailure::TooManyUnsolicitedMessages => "identity_unsolicited_limit",
        StageFailure::InvalidFrame => "identity_invalid_frame",
        StageFailure::DeviceCode(_) => "identity_device_code",
        StageFailure::Cancelled => "identity_cancelled",
        StageFailure::WireIdExhausted => "identity_wire_id_exhausted",
        StageFailure::IdentityMismatch => "identity_mismatch",
        StageFailure::DeviceNotIdle => "device_not_idle",
        StageFailure::HomingInterrupted => "homing_interrupted",
    }
}

fn identity_gate(
    expected: Option<&ExpectedIdentity>,
    response: &IdentityResponse,
) -> Result<(), StageFailure> {
    if let Some(expected) = expected {
        let projected =
            identity::project_public_identity(response).ok_or(StageFailure::IdentityMismatch)?;
        if !expected.matches(&projected) {
            return Err(StageFailure::IdentityMismatch);
        }
    }
    Ok(())
}

fn admit_identity_session(
    endpoint: &IdentityEndpoint,
    credentials: Credentials<'_>,
    call: TwoStageCall,
    scope: EndpointScope,
    expected: Option<&ExpectedIdentity>,
    connector: &dyn ByteStreamConnector,
) -> Result<AdmittedSession, TwoStageError> {
    admit_identity_session_at(
        endpoint,
        credentials,
        call,
        scope,
        Instant::now(),
        None,
        expected,
        false,
        connector,
        Arc::new(SystemTransportTime),
    )
}

#[allow(clippy::too_many_arguments)] // Retained opt-in preserves exact one-shot admission behavior.
fn admit_identity_session_at(
    endpoint: &IdentityEndpoint,
    credentials: Credentials<'_>,
    call: TwoStageCall,
    scope: EndpointScope,
    accepted_at: Instant,
    interrupt: Option<&ConnectionInterrupt>,
    expected: Option<&ExpectedIdentity>,
    retained_maintenance: bool,
    connector: &dyn ByteStreamConnector,
    time: Arc<dyn TransportTime>,
) -> Result<AdmittedSession, TwoStageError> {
    if expected.is_some_and(|value| !value.validate()) {
        return Err(TwoStageError::new(
            Stage::Identity,
            StageFailure::InvalidConfiguration,
        ));
    }
    let parity_error = |failure| TwoStageError::new(Stage::Parity, failure);
    if call.parity_transaction_id == call.identity_transaction_id
        || call.overall_timeout > Duration::from_secs(8)
    {
        return Err(parity_error(StageFailure::InvalidConfiguration));
    }
    validate(
        endpoint,
        IdentityCall {
            timestamp_ms: call.parity_timestamp_ms,
            transaction_id: call.parity_transaction_id,
            connect_timeout: call.connect_timeout,
            io_timeout: call.io_timeout,
            overall_timeout: call.overall_timeout,
        },
        scope,
    )
    .map_err(|error| stage_transport_error(Stage::Parity, error))?;
    let (parity_bytes, mut pending_parity) = parity::start_parity(
        credentials,
        call.parity_timestamp_ms,
        call.parity_transaction_id,
    )
    .map_err(|_| parity_error(StageFailure::InvalidRequest))?;
    let (identity_bytes, mut pending_identity) =
        identity::start_identity(call.identity_timestamp_ms, call.identity_transaction_id)
            .map_err(|_| TwoStageError::new(Stage::Identity, StageFailure::InvalidRequest))?;

    let (mut ws, _deadline_guard, deadline, registration) = open_websocket_at(
        endpoint,
        call.connect_timeout,
        call.io_timeout,
        call.overall_timeout,
        accepted_at,
        interrupt,
        connector,
        time.clone(),
    )
    .map_err(|error| stage_transport_error(Stage::Parity, error))?;
    set_socket_timeout_at(&ws.control, call.io_timeout, deadline, time.as_ref())
        .map_err(|error| stage_transport_error(Stage::Parity, error))?;
    ws.send(Message::binary(parity_bytes)).map_err(|error| {
        stage_transport_error(Stage::Parity, ws_error_at(error, deadline, time.now()))
    })?;

    let mut unsolicited = 0;
    let parity_response = loop {
        let bytes = read_binary(&mut ws, call.io_timeout, deadline, &mut unsolicited)
            .map_err(|error| stage_transport_error(Stage::Parity, error))?;
        let Some(bytes) = bytes else { continue };
        let received = pending_parity.receive(&bytes);
        match received.classification {
            parity::ReceiveClassification::MatchedResponse => {
                break received
                    .response
                    .ok_or(parity_error(StageFailure::InvalidFrame))?;
            }
            parity::ReceiveClassification::DeviceError => {
                let response = received
                    .response
                    .ok_or(parity_error(StageFailure::InvalidFrame))?;
                return Err(parity_error(StageFailure::DeviceCode(response.code))
                    .with_parity_reply(response.reply));
            }
            parity::ReceiveClassification::NotResponse => {
                count_unsolicited(&mut unsolicited)
                    .map_err(|error| stage_transport_error(Stage::Parity, error))?;
            }
            _ => return Err(parity_error(StageFailure::InvalidFrame)),
        }
    };

    let mut heartbeat =
        retained_maintenance.then(|| main_heartbeat::MainHeartbeat::new(time.now()));
    let identity = (|| {
        set_socket_timeout_at(&ws.control, call.io_timeout, deadline, time.as_ref())
            .map_err(|error| stage_transport_error(Stage::Identity, error))?;
        ws.send(Message::binary(identity_bytes)).map_err(|error| {
            stage_transport_error(Stage::Identity, ws_error_at(error, deadline, time.now()))
        })?;
        loop {
            if let Some(maintenance) = heartbeat.as_mut() {
                service_main_heartbeat(&mut ws, maintenance, deadline, &mut None)
                    .map_err(|failure| TwoStageError::new(Stage::Identity, failure))?;
            }
            let read_deadline = heartbeat.as_ref().map_or(deadline, |h| {
                h.response_deadline()
                    .map_or(deadline, |pong| deadline.min(pong))
            });
            let _maintenance_guard = if heartbeat.is_some() {
                Some(
                    time.arm_interrupt(read_deadline, ws.control.clone())
                        .map_err(|e| stage_transport_error(Stage::Identity, e))?,
                )
            } else {
                None
            };
            let bytes = match read_binary(
                &mut ws,
                if heartbeat.is_some() {
                    Duration::from_millis(100)
                } else {
                    call.io_timeout
                },
                read_deadline,
                &mut unsolicited,
            ) {
                Err(TransportError::Timeout)
                    if heartbeat.is_some() && time.now() < read_deadline =>
                {
                    None
                }
                result => result.map_err(|error| stage_transport_error(Stage::Identity, error))?,
            };
            let Some(bytes) = bytes else { continue };
            if main_heartbeat::is_pong(&bytes)
                && let Some(maintenance) = heartbeat.as_mut()
            {
                count_unsolicited(&mut unsolicited)
                    .map_err(|e| stage_transport_error(Stage::Identity, e))?;
                maintenance
                    .pong(time.now())
                    .map_err(|f| TwoStageError::new(Stage::Identity, f))?;
                continue;
            }
            if let Some(maintenance) = heartbeat.as_mut() {
                service_main_heartbeat(&mut ws, maintenance, deadline, &mut None)
                    .map_err(|failure| TwoStageError::new(Stage::Identity, failure))?;
            }
            let received = pending_identity.receive(&bytes);
            match received.classification {
                ReceiveClassification::MatchedResponse => {
                    let response = received.response.ok_or(TwoStageError::new(
                        Stage::Identity,
                        StageFailure::InvalidFrame,
                    ))?;
                    identity_gate(expected, &response)
                        .map_err(|failure| TwoStageError::new(Stage::Identity, failure))?;
                    return Ok(response);
                }
                ReceiveClassification::DeviceError => {
                    let response = received.response.ok_or(TwoStageError::new(
                        Stage::Identity,
                        StageFailure::InvalidFrame,
                    ))?;
                    return Err(TwoStageError::new(
                        Stage::Identity,
                        StageFailure::DeviceCode(response.code),
                    )
                    .with_identity_reply(response.reply));
                }
                ReceiveClassification::NotResponse => {
                    count_unsolicited(&mut unsolicited)
                        .map_err(|error| stage_transport_error(Stage::Identity, error))?;
                }
                _ => {
                    return Err(TwoStageError::new(
                        Stage::Identity,
                        StageFailure::InvalidFrame,
                    ));
                }
            }
        }
    })()
    .map_err(|error| error.with_parity_reply(parity_response.reply.clone()))?;
    Ok(AdmittedSession {
        heartbeat,
        registration,
        ws,
        _deadline_guard,
        deadline,
        unsolicited,
        responses: TwoStageSuccess {
            parity: parity_response,
            identity,
        },
    })
}

/// Inputs for one bounded parity → identity → runtime exchange.
#[derive(Debug, Clone, Copy)]
pub struct RuntimeCall {
    pub admission: TwoStageCall,
    pub runtime_timestamp_ms: u64,
    pub runtime_transaction_id: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuntimePhase {
    Parity,
    Identity,
    Runtime,
}

/// Raw data requires an explicit accessor; diagnostic output is redacted.
pub struct RuntimeExchangeError {
    pub phase: RuntimePhase,
    pub failure: StageFailure,
    parity_reply: Option<Box<serde_json::Value>>,
    identity_reply: Option<Box<serde_json::Value>>,
    runtime_reply: Option<Box<serde_json::Value>>,
}

impl RuntimeExchangeError {
    fn new(phase: RuntimePhase, failure: StageFailure) -> Self {
        Self {
            phase,
            failure,
            parity_reply: None,
            identity_reply: None,
            runtime_reply: None,
        }
    }
    pub fn parity_reply(&self) -> Option<&serde_json::Value> {
        self.parity_reply.as_deref()
    }
    pub fn identity_reply(&self) -> Option<&serde_json::Value> {
        self.identity_reply.as_deref()
    }
    pub fn runtime_reply(&self) -> Option<&serde_json::Value> {
        self.runtime_reply.as_deref()
    }
}
impl std::fmt::Debug for RuntimeExchangeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RuntimeExchangeError")
            .field("phase", &self.phase)
            .field("failure", &self.failure)
            .finish_non_exhaustive()
    }
}

pub struct RuntimeExchangeSuccess {
    pub admission: TwoStageSuccess,
    pub runtime: crate::runtime::RuntimeResponse,
}

/// Only loopback endpoints are accepted. All stages share one connection,
/// deadline and unsolicited-message budget. No retries or follow-up requests.
pub fn exchange_runtime_local(
    endpoint: &IdentityEndpoint,
    credentials: Credentials<'_>,
    call: RuntimeCall,
) -> Result<RuntimeExchangeSuccess, RuntimeExchangeError> {
    exchange_runtime_once(
        endpoint,
        credentials,
        call,
        EndpointScope::LoopbackOnly,
        None,
        &TcpTlsConnector,
    )
}

/// One explicit pinned-IP parity → identity → runtime qualification. No retry.
pub fn qualify_runtime_once(
    endpoint: &QualificationEndpoint,
    credentials: Credentials<'_>,
    call: RuntimeCall,
) -> Result<RuntimeExchangeSuccess, RuntimeExchangeError> {
    qualify_runtime_once_expected(endpoint, credentials, call, None)
}

pub fn qualify_runtime_once_expected(
    endpoint: &QualificationEndpoint,
    credentials: Credentials<'_>,
    call: RuntimeCall,
    expected: Option<&ExpectedIdentity>,
) -> Result<RuntimeExchangeSuccess, RuntimeExchangeError> {
    qualify_runtime_once_expected_with_connector(
        endpoint,
        credentials,
        call,
        expected,
        &TcpTlsConnector,
    )
}

/// Explicit transport dependency; preserves one-shot protocol and admission rules.
pub fn qualify_runtime_once_expected_with_connector(
    endpoint: &QualificationEndpoint,
    credentials: Credentials<'_>,
    call: RuntimeCall,
    expected: Option<&ExpectedIdentity>,
    connector: &dyn ByteStreamConnector,
) -> Result<RuntimeExchangeSuccess, RuntimeExchangeError> {
    let shared = IdentityEndpoint {
        address: endpoint.address,
        server_name: endpoint.address.ip().to_string(),
        session_id: endpoint.session_id.clone(),
        origin: endpoint.origin.clone(),
        leaf_sha256: endpoint.leaf_sha256,
    };
    exchange_runtime_once(
        &shared,
        credentials,
        call,
        EndpointScope::ExplicitQualification,
        expected,
        connector,
    )
}

fn exchange_runtime_once(
    endpoint: &IdentityEndpoint,
    credentials: Credentials<'_>,
    call: RuntimeCall,
    scope: EndpointScope,
    expected: Option<&ExpectedIdentity>,
    connector: &dyn ByteStreamConnector,
) -> Result<RuntimeExchangeSuccess, RuntimeExchangeError> {
    if call.runtime_transaction_id == call.admission.parity_transaction_id
        || call.runtime_transaction_id == call.admission.identity_transaction_id
    {
        return Err(RuntimeExchangeError::new(
            RuntimePhase::Runtime,
            StageFailure::InvalidConfiguration,
        ));
    }
    let (request, mut pending) =
        crate::runtime::start_runtime(call.runtime_timestamp_ms, call.runtime_transaction_id)
            .map_err(|_| {
                RuntimeExchangeError::new(RuntimePhase::Runtime, StageFailure::InvalidRequest)
            })?;
    let mut admitted = admit_identity_session(
        endpoint,
        credentials,
        call.admission,
        scope,
        expected,
        connector,
    )
    .map_err(|error| RuntimeExchangeError {
        phase: match error.stage {
            Stage::Parity => RuntimePhase::Parity,
            Stage::Identity => RuntimePhase::Identity,
        },
        failure: error.failure,
        parity_reply: error.parity_reply,
        identity_reply: error.identity_reply,
        runtime_reply: None,
    })?;
    let transport_error = |error| {
        RuntimeExchangeError::new(
            RuntimePhase::Runtime,
            stage_transport_error(Stage::Identity, error).failure,
        )
    };
    let runtime = (|| {
        set_socket_timeout(
            &admitted.ws.control,
            call.admission.io_timeout,
            admitted.deadline,
        )
        .map_err(transport_error)?;
        admitted
            .ws
            .send(Message::binary(request))
            .map_err(|e| transport_error(ws_error(e, admitted.deadline)))?;
        loop {
            let Some(bytes) = read_binary(
                &mut admitted.ws,
                call.admission.io_timeout,
                admitted.deadline,
                &mut admitted.unsolicited,
            )
            .map_err(transport_error)?
            else {
                continue;
            };
            let received = pending.receive(&bytes);
            match received.classification {
                ReceiveClassification::MatchedResponse => {
                    return received.response.ok_or_else(|| {
                        RuntimeExchangeError::new(RuntimePhase::Runtime, StageFailure::InvalidFrame)
                    });
                }
                ReceiveClassification::DeviceError => {
                    let response = received.response.ok_or_else(|| {
                        RuntimeExchangeError::new(RuntimePhase::Runtime, StageFailure::InvalidFrame)
                    })?;
                    let mut error = RuntimeExchangeError::new(
                        RuntimePhase::Runtime,
                        StageFailure::DeviceCode(response.code),
                    );
                    error.runtime_reply = Some(Box::new(response.reply().clone()));
                    return Err(error);
                }
                ReceiveClassification::NotResponse => {
                    count_unsolicited(&mut admitted.unsolicited).map_err(transport_error)?
                }
                _ => {
                    return Err(RuntimeExchangeError::new(
                        RuntimePhase::Runtime,
                        StageFailure::InvalidFrame,
                    ));
                }
            }
        }
    })()
    .map_err(|mut error| {
        error.parity_reply = Some(Box::new(admitted.responses.parity.reply.clone()));
        error.identity_reply = Some(Box::new(admitted.responses.identity.reply.clone()));
        error
    })?;
    Ok(RuntimeExchangeSuccess {
        admission: admitted.responses,
        runtime,
    })
}

fn read_binary(
    ws: &mut SecureWebSocket,
    io_timeout: Duration,
    deadline: Instant,
    unsolicited: &mut usize,
) -> Result<Option<Vec<u8>>, TransportError> {
    set_socket_timeout_at(&ws.control, io_timeout, deadline, ws.time.as_ref())?;
    match ws
        .read()
        .map_err(|error| ws_error_at(error, deadline, ws.time.now()))?
    {
        Message::Binary(bytes) if bytes.len() <= MAX_BINARY_PAYLOAD => Ok(Some(bytes.to_vec())),
        Message::Binary(_) => Err(TransportError::OversizedMessage),
        Message::Ping(_) | Message::Pong(_) => {
            count_unsolicited(unsolicited)?;
            Ok(None)
        }
        Message::Close(_) => Err(TransportError::Disconnected),
        Message::Text(_) | Message::Frame(_) => Err(TransportError::WrongMessageType),
    }
}

fn count_unsolicited(count: &mut usize) -> Result<(), TransportError> {
    *count += 1;
    if *count > MAX_UNSOLICITED_MESSAGES {
        Err(TransportError::TooManyUnsolicitedMessages)
    } else {
        Ok(())
    }
}

fn stage_transport_error(stage: Stage, error: TransportError) -> TwoStageError {
    let failure = match error {
        TransportError::InvalidConfiguration(_) => StageFailure::InvalidConfiguration,
        TransportError::Start(_) => StageFailure::InvalidRequest,
        TransportError::Timeout => StageFailure::Timeout,
        TransportError::Disconnected => StageFailure::Disconnected,
        TransportError::Io(_) | TransportError::Tls(_) | TransportError::WebSocket(_) => {
            StageFailure::Transport
        }
        TransportError::WrongMessageType => StageFailure::WrongMessageType,
        TransportError::OversizedMessage => StageFailure::OversizedMessage,
        TransportError::TooManyUnsolicitedMessages => StageFailure::TooManyUnsolicitedMessages,
        TransportError::InvalidIdentityFrame(_) => StageFailure::InvalidFrame,
        TransportError::Device(response) => StageFailure::DeviceCode(response.code),
        TransportError::Cancelled => StageFailure::Cancelled,
    };
    TwoStageError::new(stage, failure)
}

#[derive(Clone, Copy)]
enum EndpointScope {
    LoopbackOnly,
    ExplicitQualification,
}

fn exchange_identity_once(
    endpoint: &IdentityEndpoint,
    call: IdentityCall,
    scope: EndpointScope,
) -> Result<IdentityResponse, TransportError> {
    validate(endpoint, call, scope)?;
    let (request_bytes, mut pending) =
        identity::start_identity(call.timestamp_ms, call.transaction_id)
            .map_err(TransportError::Start)?;
    let (mut ws, _deadline_guard, deadline, _registration) = open_websocket(
        endpoint,
        call.connect_timeout,
        call.io_timeout,
        call.overall_timeout,
    )?;
    set_socket_timeout(&ws.control, call.io_timeout, deadline)?;
    ws.send(Message::binary(request_bytes))
        .map_err(|err| ws_error(err, deadline))?;

    let mut unsolicited = 0;
    loop {
        set_socket_timeout(&ws.control, call.io_timeout, deadline)?;
        let message = ws.read().map_err(|err| ws_error(err, deadline))?;
        match message {
            Message::Binary(bytes) => {
                if bytes.len() > MAX_BINARY_PAYLOAD {
                    return Err(TransportError::OversizedMessage);
                }
                let result = pending.receive(&bytes);
                match result.classification {
                    ReceiveClassification::MatchedResponse => {
                        return result.response.ok_or(TransportError::InvalidIdentityFrame(
                            ReceiveClassification::InvalidResponse,
                        ));
                    }
                    ReceiveClassification::DeviceError => {
                        return Err(match result.response {
                            Some(response) => TransportError::Device(Box::new(response)),
                            None => TransportError::InvalidIdentityFrame(
                                ReceiveClassification::InvalidResponse,
                            ),
                        });
                    }
                    ReceiveClassification::NotResponse => {
                        unsolicited += 1;
                        if unsolicited > MAX_UNSOLICITED_MESSAGES {
                            return Err(TransportError::TooManyUnsolicitedMessages);
                        }
                    }
                    other => return Err(TransportError::InvalidIdentityFrame(other)),
                }
            }
            Message::Ping(_) | Message::Pong(_) => {
                unsolicited += 1;
                if unsolicited > MAX_UNSOLICITED_MESSAGES {
                    return Err(TransportError::TooManyUnsolicitedMessages);
                }
            }
            Message::Close(_) => return Err(TransportError::Disconnected),
            Message::Text(_) | Message::Frame(_) => return Err(TransportError::WrongMessageType),
        }
    }
}

/// Keep protocol I/O and its out-of-band controls bound to the same connection.
struct SecureWebSocket {
    websocket: tungstenite::WebSocket<Box<dyn ByteStream>>,
    time: Arc<dyn TransportTime>,
    control: IoControlHandle,
    turn: Arc<parking_lot::Mutex<Option<Instant>>>,
}

impl SecureWebSocket {
    /// Bound one polling call. Past `yield_at` the stream's reads and writes
    /// report WouldBlock, so tungstenite's loop returns with its state intact:
    /// a peer flood cannot starve the other role, and a poller that was only
    /// descheduled past the bound (CPU load) keeps its healthy connection.
    /// The connection is retired only if the call is still running at
    /// `retire_at`, which bounds loops below the WebSocket (TLS record
    /// assembly from a dripping peer).
    fn arm_turn(&self, yield_at: Instant, retire_at: Instant) -> Result<TurnLease, TransportError> {
        let lease = self.time.arm_interrupt(retire_at, self.control.clone())?;
        *self.turn.lock() = Some(yield_at);
        Ok(TurnLease(Some(lease), self.turn.clone()))
    }
}

/// Disarms the retirement deadline, then lifts the turn's yield bound.
struct TurnLease(
    Option<DeadlineLease>,
    Arc<parking_lot::Mutex<Option<Instant>>>,
);
impl Drop for TurnLease {
    fn drop(&mut self) {
        drop(self.0.take());
        *self.1.lock() = None;
    }
}

/// The byte stream under the WebSocket. Refusing before the inner call
/// consumes or sends nothing, so its WouldBlock is always retryable.
struct TurnBounded {
    inner: Box<dyn ByteStream>,
    time: Arc<dyn TransportTime>,
    turn: Arc<parking_lot::Mutex<Option<Instant>>>,
}
impl TurnBounded {
    fn check(&self) -> io::Result<()> {
        match *self.turn.lock() {
            Some(end) if self.time.now() >= end => Err(io::ErrorKind::WouldBlock.into()),
            _ => Ok(()),
        }
    }
}
impl io::Read for TurnBounded {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.check()?;
        self.inner.read(buf)
    }
}
impl io::Write for TurnBounded {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.check()?;
        self.inner.write(bytes)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.check()?;
        self.inner.flush()
    }
}

impl std::ops::Deref for SecureWebSocket {
    type Target = tungstenite::WebSocket<Box<dyn ByteStream>>;

    fn deref(&self) -> &Self::Target {
        &self.websocket
    }
}

impl std::ops::DerefMut for SecureWebSocket {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.websocket
    }
}

/// Open one pinned, bounded instruction WebSocket and arm one total watchdog.
fn open_websocket(
    endpoint: &IdentityEndpoint,
    connect_timeout: Duration,
    io_timeout: Duration,
    overall_timeout: Duration,
) -> Result<
    (
        SecureWebSocket,
        DeadlineLease,
        Instant,
        Option<SocketRegistration>,
    ),
    TransportError,
> {
    open_websocket_at(
        endpoint,
        connect_timeout,
        io_timeout,
        overall_timeout,
        Instant::now(),
        None,
        &TcpTlsConnector,
        Arc::new(SystemTransportTime),
    )
}

#[allow(clippy::too_many_arguments)]
fn open_websocket_at(
    endpoint: &IdentityEndpoint,
    connect_timeout: Duration,
    io_timeout: Duration,
    overall_timeout: Duration,
    started: Instant,
    interrupt: Option<&ConnectionInterrupt>,
    connector: &dyn ByteStreamConnector,
    time: Arc<dyn TransportTime>,
) -> Result<
    (
        SecureWebSocket,
        DeadlineLease,
        Instant,
        Option<SocketRegistration>,
    ),
    TransportError,
> {
    open_websocket_role(
        endpoint,
        connect_timeout,
        io_timeout,
        overall_timeout,
        started,
        interrupt,
        ConnectionRole::Instruction,
        None,
        connector,
        time,
    )
}

#[allow(clippy::too_many_arguments)]
fn open_websocket_role(
    endpoint: &IdentityEndpoint,
    connect_timeout: Duration,
    io_timeout: Duration,
    overall_timeout: Duration,
    started: Instant,
    interrupt: Option<&ConnectionInterrupt>,
    role: ConnectionRole,
    publish: Option<&dyn Fn(SocketCancel)>,
    connector: &dyn ByteStreamConnector,
    time: Arc<dyn TransportTime>,
) -> Result<
    (
        SecureWebSocket,
        DeadlineLease,
        Instant,
        Option<SocketRegistration>,
    ),
    TransportError,
> {
    let registration = interrupt.map(|i| i.reserve(role)).transpose()?;
    if let Some(callback) = publish
        && let Some(registration) = &registration
    {
        callback(registration.cancel.clone());
    }
    let deadline =
        started
            .checked_add(overall_timeout)
            .ok_or(TransportError::InvalidConfiguration(
                "overall timeout overflow",
            ))?;
    time::remaining(time.as_ref(), deadline)?;
    let pending =
        connector.connect_with_time(endpoint, role, connect_timeout, deadline, time.clone())?;
    let control = pending.control();
    if let Some(registration) = &registration {
        registration.attach(&control)?;
    }
    let deadline_guard = time.arm_interrupt(deadline, control.clone())?;
    set_socket_timeout_at(&control, io_timeout, deadline, time.as_ref())?;
    let stream = pending.establish_with_time(io_timeout, deadline, time.clone())?;

    let uri = websocket_uri_role(endpoint, role);
    let mut request = uri
        .as_str()
        .into_client_request()
        .map_err(TransportError::WebSocket)?;
    request.headers_mut().insert(
        "Origin",
        HeaderValue::from_str(&endpoint.origin)
            .map_err(|_| TransportError::InvalidConfiguration("invalid Origin"))?,
    );
    set_socket_timeout_at(&control, io_timeout, deadline, time.as_ref())?;
    let config = WebSocketConfig::default()
        .read_buffer_size(4096)
        .write_buffer_size(0)
        .max_write_buffer_size(match role {
            ConnectionRole::Instruction => MAX_BINARY_PAYLOAD * 2,
            ConnectionRole::File => crate::file_transfer::MAX_PAYLOAD_BYTES + 17 + 1024,
        })
        .max_frame_size(Some(MAX_BINARY_PAYLOAD))
        .max_message_size(Some(MAX_BINARY_PAYLOAD));
    let turn = Arc::new(parking_lot::Mutex::new(None));
    let stream: Box<dyn ByteStream> = Box::new(TurnBounded {
        inner: stream,
        time: time.clone(),
        turn: turn.clone(),
    });
    let (ws, _) = client_with_config(request, stream, Some(config))
        .map_err(|err| handshake_error_at(err, deadline, time.now()))?;
    Ok((
        SecureWebSocket {
            websocket: ws,
            time,
            control,
            turn,
        },
        deadline_guard,
        deadline,
        registration,
    ))
}

fn validate(
    endpoint: &IdentityEndpoint,
    call: IdentityCall,
    scope: EndpointScope,
) -> Result<(), TransportError> {
    if matches!(scope, EndpointScope::LoopbackOnly) && !endpoint.address.ip().is_loopback() {
        return Err(TransportError::InvalidConfiguration(
            "only loopback endpoints are enabled",
        ));
    }
    if endpoint.address.port() == 0 {
        return Err(TransportError::InvalidConfiguration("port must be nonzero"));
    }
    if matches!(scope, EndpointScope::ExplicitQualification) {
        if !valid_uuid_v4(&endpoint.session_id) {
            return Err(TransportError::InvalidConfiguration(
                "qualification session ID must be UUIDv4",
            ));
        }
        if endpoint.origin != "atomm://renderer" {
            return Err(TransportError::InvalidConfiguration(
                "qualification Origin must be atomm://renderer",
            ));
        }
        if endpoint.leaf_sha256.iter().all(|byte| *byte == 0) {
            return Err(TransportError::InvalidConfiguration(
                "qualification certificate pin must be nonzero",
            ));
        }
        if call.overall_timeout > Duration::from_secs(8)
            || call.connect_timeout > Duration::from_secs(8)
            || call.io_timeout > Duration::from_secs(8)
        {
            return Err(TransportError::InvalidConfiguration(
                "qualification timeout exceeds 8 seconds",
            ));
        }
    }
    if endpoint.server_name.is_empty() || endpoint.server_name.contains(['/', '?', '#', '@']) {
        return Err(TransportError::InvalidConfiguration(
            "invalid TLS server name",
        ));
    }
    ServerName::try_from(endpoint.server_name.clone())
        .map_err(|_| TransportError::InvalidConfiguration("invalid TLS server name"))?;
    if endpoint.session_id.is_empty() || endpoint.session_id.len() > 256 {
        return Err(TransportError::InvalidConfiguration("invalid session ID"));
    }
    if endpoint.origin.is_empty() || endpoint.origin.len() > 1024 {
        return Err(TransportError::InvalidConfiguration("invalid Origin"));
    }
    HeaderValue::from_str(&endpoint.origin)
        .map_err(|_| TransportError::InvalidConfiguration("invalid Origin"))?;
    if call.connect_timeout.is_zero() || call.io_timeout.is_zero() || call.overall_timeout.is_zero()
    {
        return Err(TransportError::InvalidConfiguration(
            "timeouts must be positive",
        ));
    }
    Ok(())
}

fn valid_uuid_v4(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == 36
        && [8, 13, 18, 23].into_iter().all(|i| bytes[i] == b'-')
        && bytes[14] == b'4'
        && matches!(bytes[19], b'8' | b'9' | b'a' | b'b' | b'A' | b'B')
        && bytes
            .iter()
            .enumerate()
            .all(|(i, b)| [8, 13, 18, 23].contains(&i) || b.is_ascii_hexdigit())
}

fn websocket_uri_role(endpoint: &IdentityEndpoint, role: ConnectionRole) -> String {
    let host = if endpoint.server_name.contains(':') && !endpoint.server_name.starts_with('[') {
        format!("[{}]", endpoint.server_name)
    } else {
        endpoint.server_name.clone()
    };
    format!(
        "wss://{host}:{}/websocket?function={}&id={}",
        endpoint.address.port(),
        match role {
            ConnectionRole::Instruction => "instruction",
            ConnectionRole::File => "file_stream",
        },
        percent_encode(&endpoint.session_id)
    )
}

fn percent_encode(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            encoded.push(char::from(byte));
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

fn remaining(deadline: Instant) -> Result<Duration, TransportError> {
    let duration = deadline.saturating_duration_since(Instant::now());
    if duration.is_zero() {
        Err(TransportError::Timeout)
    } else {
        Ok(duration)
    }
}

fn set_socket_timeout(
    control: &IoControlHandle,
    io_timeout: Duration,
    deadline: Instant,
) -> Result<(), TransportError> {
    set_socket_timeout_at(control, io_timeout, deadline, &SystemTransportTime)
}
fn set_socket_timeout_at(
    control: &IoControlHandle,
    io_timeout: Duration,
    deadline: Instant,
    time: &dyn TransportTime,
) -> Result<(), TransportError> {
    let timeout = io_timeout.min(time::remaining(time, deadline)?);
    control
        .set_read_timeout(Some(timeout))
        .map_err(TransportError::Io)?;
    control
        .set_write_timeout(Some(timeout))
        .map_err(TransportError::Io)
}

fn io_error(error: io::Error, deadline: Instant) -> TransportError {
    io_error_at(error, deadline, Instant::now())
}
fn io_error_at(error: io::Error, deadline: Instant, now: Instant) -> TransportError {
    if now >= deadline
        || matches!(
            error.kind(),
            io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
        )
    {
        TransportError::Timeout
    } else if matches!(
        error.kind(),
        io::ErrorKind::UnexpectedEof | io::ErrorKind::ConnectionReset | io::ErrorKind::BrokenPipe
    ) {
        TransportError::Disconnected
    } else {
        TransportError::Io(error)
    }
}

fn ws_error(error: tungstenite::Error, deadline: Instant) -> TransportError {
    ws_error_at(error, deadline, Instant::now())
}
fn ws_error_at(error: tungstenite::Error, deadline: Instant, now: Instant) -> TransportError {
    match error {
        tungstenite::Error::Io(err) => io_error_at(err, deadline, now),
        // Tungstenite reports an active stream's byte EOF as a protocol reset
        // when no Close frame arrived. Preserve I/O deadline precedence while
        // distinguishing disconnection from unrelated malformed protocol input.
        tungstenite::Error::Protocol(
            tungstenite::error::ProtocolError::ResetWithoutClosingHandshake,
        ) => io_error_at(io::ErrorKind::UnexpectedEof.into(), deadline, now),
        tungstenite::Error::ConnectionClosed | tungstenite::Error::AlreadyClosed => {
            TransportError::Disconnected
        }
        tungstenite::Error::Capacity(_) => TransportError::OversizedMessage,
        other => TransportError::WebSocket(other),
    }
}

fn handshake_error_at<S: tungstenite::handshake::HandshakeRole>(
    error: tungstenite::handshake::HandshakeError<S>,
    deadline: Instant,
    now: Instant,
) -> TransportError {
    match error {
        tungstenite::handshake::HandshakeError::Failure(err) => ws_error_at(err, deadline, now),
        tungstenite::handshake::HandshakeError::Interrupted(_) => TransportError::WebSocket(
            tungstenite::Error::Protocol(tungstenite::error::ProtocolError::HandshakeIncomplete),
        ),
    }
}

#[derive(Debug)]
struct ObservationVerifier {
    observed: Arc<parking_lot::Mutex<Option<[u8; 32]>>>,
    algorithms: WebPkiSupportedAlgorithms,
}

impl ServerCertVerifier for ObservationVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        if !end_entity.as_ref().is_empty() {
            let digest: [u8; 32] = Sha256::digest(end_entity.as_ref()).into();
            if digest != [0; 32] {
                *self.observed.lock() = Some(digest);
            }
        }
        Err(rustls::Error::InvalidCertificate(
            CertificateError::ApplicationVerificationFailure,
        ))
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(message, cert, dss, &self.algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(message, cert, dss, &self.algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}

#[derive(Debug)]
struct PinnedVerifier {
    leaf_sha256: [u8; 32],
    algorithms: WebPkiSupportedAlgorithms,
}

impl ServerCertVerifier for PinnedVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let actual: [u8; 32] = Sha256::digest(end_entity.as_ref()).into();
        if actual == self.leaf_sha256 {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::InvalidCertificate(
                CertificateError::ApplicationVerificationFailure,
            ))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(message, cert, dss, &self.algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(message, cert, dss, &self.algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}

struct DeadlineGuard {
    _lease: DeadlineLease,
}
impl DeadlineGuard {
    fn new(control: &IoControlHandle, timeout: Duration) -> Result<Self, TransportError> {
        let deadline = Instant::now()
            .checked_add(timeout)
            .ok_or(TransportError::InvalidConfiguration("deadline overflow"))?;
        Ok(Self {
            _lease: SystemTransportTime.arm_interrupt(deadline, control.clone())?,
        })
    }
}

#[cfg(test)]
mod io_control_tests {
    use super::*;

    #[test]
    fn websocket_byte_eof_is_disconnected_with_deadline_precedence_only_for_reset() {
        use tungstenite::{Error, error::ProtocolError};
        let now = Instant::now();
        let deadline = now + Duration::from_secs(1);
        let eof = || Error::Protocol(ProtocolError::ResetWithoutClosingHandshake);
        assert!(matches!(
            ws_error_at(eof(), deadline, now),
            TransportError::Disconnected
        ));
        assert!(matches!(
            ws_error_at(eof(), deadline, deadline),
            TransportError::Timeout
        ));
        assert!(matches!(
            ws_error_at(eof(), deadline, deadline + Duration::from_nanos(1)),
            TransportError::Timeout
        ));
        // Malformed framing and incomplete HTTP upgrade remain protocol errors,
        // including when a caller has a separately expired operation deadline.
        for observed_at in [now, deadline] {
            assert!(matches!(
                ws_error_at(
                    Error::Protocol(ProtocolError::InvalidOpcode(3)),
                    deadline,
                    observed_at
                ),
                TransportError::WebSocket(Error::Protocol(ProtocolError::InvalidOpcode(3)))
            ));
            assert!(matches!(
                ws_error_at(
                    Error::Protocol(ProtocolError::HandshakeIncomplete),
                    deadline,
                    observed_at
                ),
                TransportError::WebSocket(Error::Protocol(ProtocolError::HandshakeIncomplete))
            ));
        }
    }

    #[derive(Debug, PartialEq, Eq)]
    enum Call {
        Interrupt,
        Read(Option<Duration>),
        Write(Option<Duration>),
    }

    #[derive(Default)]
    struct RecordingControl {
        calls: Mutex<Vec<Call>>,
        interrupted: Option<mpsc::Sender<()>>,
        fail_read: bool,
    }

    impl IoControl for RecordingControl {
        fn interrupt(&self) -> io::Result<()> {
            self.calls.lock().unwrap().push(Call::Interrupt);
            if let Some(sender) = &self.interrupted {
                let _ = sender.send(());
            }
            Ok(())
        }

        fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
            self.calls.lock().unwrap().push(Call::Read(timeout));
            if self.fail_read {
                Err(io::ErrorKind::InvalidInput.into())
            } else {
                Ok(())
            }
        }

        fn set_write_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
            self.calls.lock().unwrap().push(Call::Write(timeout));
            Ok(())
        }
    }

    fn recording() -> (IoControlHandle, Arc<RecordingControl>) {
        let control = Arc::new(RecordingControl::default());
        (IoControlHandle(control.clone()), control)
    }

    #[test]
    fn role_generation_cancel_before_attach_and_stale_cancel_are_preserved() {
        let parent = ConnectionInterrupt::new();
        let instruction = parent.reserve(ConnectionRole::Instruction).unwrap();
        let (instruction_io, instruction_calls) = recording();
        instruction.attach(&instruction_io).unwrap();
        let file = parent.reserve(ConnectionRole::File).unwrap();
        assert!(parent.reserve(ConnectionRole::File).is_err());
        let stale_cancel = file.cancel.clone();
        stale_cancel.cancel();
        let (cancelled_io, cancelled_calls) = recording();
        assert!(matches!(
            file.attach(&cancelled_io),
            Err(TransportError::Cancelled)
        ));
        assert_eq!(*cancelled_calls.calls.lock().unwrap(), [Call::Interrupt]);
        assert!(instruction_calls.calls.lock().unwrap().is_empty());
        drop(file);
        let replacement = parent.reserve(ConnectionRole::File).unwrap();
        let (replacement_io, replacement_calls) = recording();
        replacement.attach(&replacement_io).unwrap();
        stale_cancel.cancel();
        assert!(replacement_calls.calls.lock().unwrap().is_empty());
        assert!(instruction_calls.calls.lock().unwrap().is_empty());
        drop(replacement);
        assert_eq!(*replacement_calls.calls.lock().unwrap(), [Call::Interrupt]);
        parent.cancel();
        assert_eq!(*instruction_calls.calls.lock().unwrap(), [Call::Interrupt]);
        assert!(parent.reserve(ConnectionRole::Instruction).is_err());
        assert!(parent.reserve(ConnectionRole::File).is_err());
    }

    #[test]
    fn parent_interrupt_before_attach_closes_late_io_and_never_reopens() {
        let parent = ConnectionInterrupt::new();
        let registration = parent.reserve(ConnectionRole::Instruction).unwrap();
        parent.cancel();
        let (control, calls) = recording();
        assert!(matches!(
            registration.attach(&control),
            Err(TransportError::Cancelled)
        ));
        assert_eq!(*calls.calls.lock().unwrap(), [Call::Interrupt]);
        assert!(parent.reserve(ConnectionRole::File).is_err());
    }

    #[test]
    fn duplicate_attach_is_refused_without_replacing_or_interrupting_original() {
        let parent = ConnectionInterrupt::new();
        let registration = parent.reserve(ConnectionRole::File).unwrap();
        let (first, first_calls) = recording();
        let (second, second_calls) = recording();
        registration.attach(&first).unwrap();
        assert!(matches!(
            registration.attach(&second),
            Err(TransportError::InvalidConfiguration(_))
        ));
        assert!(first_calls.calls.lock().unwrap().is_empty());
        assert!(second_calls.calls.lock().unwrap().is_empty());
        drop(registration);
        assert_eq!(*first_calls.calls.lock().unwrap(), [Call::Interrupt]);
        assert!(second_calls.calls.lock().unwrap().is_empty());
    }

    #[test]
    fn timeout_controls_are_shared_bounded_and_preserve_io_errors() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<IoControlHandle>();
        let (control, calls) = recording();
        set_socket_timeout(
            &control.clone(),
            Duration::from_millis(10),
            Instant::now() + Duration::from_secs(1),
        )
        .unwrap();
        assert_eq!(
            *calls.calls.lock().unwrap(),
            [
                Call::Read(Some(Duration::from_millis(10))),
                Call::Write(Some(Duration::from_millis(10)))
            ]
        );
        calls.calls.lock().unwrap().clear();
        set_socket_timeout(
            &control,
            Duration::from_secs(1),
            Instant::now() + Duration::from_millis(5),
        )
        .unwrap();
        let recorded = calls.calls.lock().unwrap();
        let [Call::Read(Some(read)), Call::Write(Some(write))] = recorded.as_slice() else {
            panic!("expected both timeout controls")
        };
        assert_eq!(read, write);
        assert!(!read.is_zero() && *read <= Duration::from_millis(5));
        drop(recorded);
        calls.calls.lock().unwrap().clear();
        assert!(matches!(
            set_socket_timeout(&control, Duration::from_secs(1), Instant::now()),
            Err(TransportError::Timeout)
        ));
        assert!(calls.calls.lock().unwrap().is_empty());
        let failed = Arc::new(RecordingControl {
            fail_read: true,
            ..Default::default()
        });
        assert!(
            matches!(set_socket_timeout(&IoControlHandle(failed.clone()), Duration::from_millis(10), Instant::now() + Duration::from_secs(1)), Err(TransportError::Io(error)) if error.kind() == io::ErrorKind::InvalidInput)
        );
        assert_eq!(
            *failed.calls.lock().unwrap(),
            [Call::Read(Some(Duration::from_millis(10)))]
        );
    }

    #[test]
    fn watchdog_interrupts_control_at_deadline_and_disarms_before_drop_returns() {
        let (sent, received) = mpsc::channel();
        let control = Arc::new(RecordingControl {
            interrupted: Some(sent),
            ..Default::default()
        });
        let guard = DeadlineGuard::new(&IoControlHandle(control.clone()), Duration::ZERO).unwrap();
        received.recv_timeout(Duration::from_secs(1)).unwrap();
        drop(guard);
        assert_eq!(*control.calls.lock().unwrap(), [Call::Interrupt]);
        let (control, calls) = recording();
        let guard = DeadlineGuard::new(&control, Duration::from_secs(30)).unwrap();
        drop(guard);
        assert!(calls.calls.lock().unwrap().is_empty());
    }
}

#[cfg(any(test, feature = "test-support"))]
// Tungstenite fixes the server callback's error type. With `test-support` the
// peers below serve engine tests, so the test-only items are unused there.
#[allow(clippy::result_large_err, dead_code, unused_imports)]
pub mod tests {
    use super::*;
    use crate::{checksum, envelope};
    use rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::mpsc;

    #[test]
    fn observes_leaf_without_completing_tls_or_sending_application_data() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            let (mut tcp, _) = listener.accept().unwrap();
            tcp.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            tcp.set_write_timeout(Some(Duration::from_secs(3))).unwrap();
            let mut connection = rustls::ServerConnection::new(server_config(false)).unwrap();
            let result = connection.complete_io(&mut tcp);
            let mut application_byte = [0];
            let application_bytes = connection.reader().read(&mut application_byte).unwrap_or(0);
            (
                result.is_err(),
                connection.is_handshaking(),
                application_bytes,
            )
        });

        assert_eq!(
            observe_certificate_tls(address).unwrap(),
            <[u8; 32]>::from(Sha256::digest(CERT))
        );
        let (rejected, incomplete, application_bytes) = server.join().unwrap();
        assert!(rejected);
        assert!(incomplete);
        assert_eq!(application_bytes, 0);
    }

    #[test]
    fn observation_rejects_invalid_address_and_missing_certificate() {
        for address in [
            "0.0.0.0:28900",
            "224.0.0.1:28900",
            "255.255.255.255:28900",
            "[::]:28900",
            "[ff02::1]:28900",
            "127.0.0.1:28901",
        ] {
            assert!(matches!(
                observe_device_certificate(address.parse().unwrap()),
                Err(TransportError::InvalidConfiguration(_))
            ));
        }
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = thread::spawn(move || drop(listener.accept().unwrap()));
        assert!(observe_certificate_tls(address).is_err());
        server.join().unwrap();
    }

    #[test]
    fn socket_registration_cancellation_is_role_and_generation_scoped() {
        use std::io::Read;
        let parent = ConnectionInterrupt::new();
        let instruction = parent.reserve(ConnectionRole::Instruction).unwrap();
        let file = parent.reserve(ConnectionRole::File).unwrap();
        assert!(parent.reserve(ConnectionRole::File).is_err());
        let old_cancel = file.cancel.clone();
        old_cancel.cancel();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let instruction_tcp = Arc::new(TcpStream::connect(listener.local_addr().unwrap()).unwrap());
        let (mut instruction_peer, _) = listener.accept().unwrap();
        instruction
            .attach(&IoControlHandle::from_tcp(&instruction_tcp))
            .unwrap();
        instruction_peer
            .set_read_timeout(Some(Duration::from_secs(1)))
            .unwrap();
        let tcp = Arc::new(TcpStream::connect(listener.local_addr().unwrap()).unwrap());
        let (mut peer, _) = listener.accept().unwrap();
        assert!(matches!(
            file.attach(&IoControlHandle::from_tcp(&tcp)),
            Err(TransportError::Cancelled)
        ));
        peer.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
        assert_eq!(peer.read(&mut [0]).unwrap(), 0);
        drop(file);
        let replacement = parent.reserve(ConnectionRole::File).unwrap();
        let replacement_tcp = Arc::new(TcpStream::connect(listener.local_addr().unwrap()).unwrap());
        let (mut replacement_peer, _) = listener.accept().unwrap();
        replacement
            .attach(&IoControlHandle::from_tcp(&replacement_tcp))
            .unwrap();
        old_cancel.cancel();
        (&*replacement_tcp).write_all(b"x").unwrap();
        replacement_peer
            .set_read_timeout(Some(Duration::from_secs(1)))
            .unwrap();
        let mut byte = [0];
        replacement_peer.read_exact(&mut byte).unwrap();
        assert_eq!(byte, *b"x");
        parent.cancel();
        assert_eq!(replacement_peer.read(&mut byte).unwrap(), 0);
        assert_eq!(instruction_peer.read(&mut byte).unwrap(), 0);
        assert!(parent.reserve(ConnectionRole::File).is_err());
        drop(instruction);
        drop(replacement);
    }

    #[test]
    fn paired_tls_uses_same_identity_and_file_cancel_preserves_instruction() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = qualification_endpoint(listener.local_addr().unwrap());
        let (seen_tx, seen_rx) = mpsc::channel();
        let server = thread::spawn(move || {
            let accept = |role: &str| {
                let (tcp, _) = listener.accept().unwrap();
                tcp.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
                tcp.set_write_timeout(Some(Duration::from_secs(2))).unwrap();
                let tls = StreamOwned::new(
                    rustls::ServerConnection::new(server_config(false)).unwrap(),
                    tcp,
                );
                tungstenite::accept_hdr(
                    tls,
                    |request: &tungstenite::handshake::server::Request, response| {
                        assert_eq!(request.uri().path(), "/websocket");
                        assert_eq!(
                            request.uri().query().unwrap(),
                            format!("function={role}&id=550e8400-e29b-41d4-a716-446655440000")
                        );
                        assert_eq!(request.headers()["Origin"], "atomm://renderer");
                        Ok(response)
                    },
                )
                .unwrap()
            };
            let mut instruction = accept("instruction");
            for id in 1..=2 {
                let Message::Binary(request) = instruction.read().unwrap() else {
                    panic!()
                };
                let body: serde_json::Value = serde_json::from_slice(&request[10..]).unwrap();
                assert_eq!(body["transactionId"], id);
                instruction.send(Message::binary(response_for(id))).unwrap();
            }
            let mut file = accept("file_stream");
            // No second parity/request is sent on file_stream before cancellation.
            assert!(file.read().is_err());
            let Message::Binary(request) = instruction.read().unwrap() else {
                panic!()
            };
            let body: serde_json::Value = serde_json::from_slice(&request[10..]).unwrap();
            assert_eq!(body["transactionId"], 3);
            instruction.send(Message::binary(response_for(3))).unwrap();
            seen_tx.send(()).unwrap();
            assert!(instruction.read().is_err());
        });
        let interrupt = ConnectionInterrupt::new();
        let (instruction, _) = connect_retained(
            &endpoint,
            fake_credentials(),
            retained_call(),
            Instant::now(),
            &interrupt,
        )
        .unwrap();
        let mut pair = instruction.into_file_pair(Instant::now()).unwrap();
        pair.file_cancel_handle().cancel();
        assert_eq!(
            pair._instruction
                .read_identity(1_700_000_000_010, Instant::now())
                .unwrap()
                .code,
            0
        );
        seen_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        interrupt.cancel();
        drop(pair);
        server.join().unwrap();
        let registry = interrupt.inner.registry.lock();
        assert!(registry.slots.iter().all(Option::is_none));
    }
    #[test]
    fn file_tls_failure_retires_instruction_and_clears_both_registrations() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = qualification_endpoint(listener.local_addr().unwrap());
        let server = thread::spawn(move || {
            let (tcp, _) = listener.accept().unwrap();
            tcp.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            let tls = StreamOwned::new(
                rustls::ServerConnection::new(server_config(false)).unwrap(),
                tcp,
            );
            let mut instruction = tungstenite::accept(tls).unwrap();
            for id in 1..=2 {
                assert!(matches!(instruction.read().unwrap(), Message::Binary(_)));
                instruction.send(Message::binary(response_for(id))).unwrap();
            }
            let (tcp, _) = listener.accept().unwrap();
            tcp.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            // Exact pinned certificate, wrong signing key: pin alone must not admit it.
            let bad_tls = StreamOwned::new(
                rustls::ServerConnection::new(server_config(true)).unwrap(),
                tcp,
            );
            assert!(tungstenite::accept(bad_tls).is_err());
            assert!(instruction.read().is_err());
        });
        let interrupt = ConnectionInterrupt::new();
        let (instruction, _) = connect_retained(
            &endpoint,
            fake_credentials(),
            retained_call(),
            Instant::now(),
            &interrupt,
        )
        .unwrap();
        assert!(instruction.into_file_pair(Instant::now()).is_err());
        server.join().unwrap();
        let registry = interrupt.inner.registry.lock();
        assert!(registry.slots.iter().all(Option::is_none));
    }
    const CERT: &[u8] = include_bytes!("../../../simulator/certs/localhost-cert.der");
    const KEY: &[u8] = include_bytes!("../../../simulator/certs/localhost-key.der");
    const WRONG_KEY: &[u8] = include_bytes!("../../../tests/fixtures/localhost-wrong-key.der");
    type Observation = (String, String, Vec<u8>);
    type FakeServer = (
        IdentityEndpoint,
        mpsc::Receiver<Observation>,
        thread::JoinHandle<()>,
    );

    #[derive(Clone, Copy)]
    enum Behavior {
        Reply,
        EventThenReply,
        Text,
        Oversize,
        InvalidBinary,
        ManyEvents,
        Drip,
        Stall,
        Disconnect,
    }

    fn call() -> IdentityCall {
        IdentityCall {
            timestamp_ms: 1_700_000_000_000,
            transaction_id: 7,
            connect_timeout: Duration::from_millis(500),
            io_timeout: Duration::from_millis(150),
            overall_timeout: Duration::from_millis(700),
        }
    }

    /// Waits `duration` without sleeping. A sleeping thread on a macOS CI
    /// runner can wake 100 ms late, longer than the socket timeouts these
    /// tests keep a peer inside.
    fn pause(duration: Duration) {
        let end = Instant::now() + duration;
        while Instant::now() < end {
            thread::yield_now();
        }
    }

    fn server_config(bad_signature: bool) -> Arc<rustls::ServerConfig> {
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let builder = rustls::ServerConfig::builder_with_provider(provider.clone())
            .with_protocol_versions(&[&rustls::version::TLS12])
            .unwrap()
            .with_no_client_auth();
        if bad_signature {
            let key = provider
                .key_provider
                .load_private_key(PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(
                    WRONG_KEY.to_vec(),
                )))
                .unwrap();
            let certified = Arc::new(rustls::sign::CertifiedKey::new(
                vec![CertificateDer::from(CERT.to_vec())],
                key,
            ));
            assert!(certified.keys_match().is_err());
            Arc::new(builder.with_cert_resolver(Arc::new(BrokenResolver(certified))))
        } else {
            Arc::new(
                builder
                    .with_single_cert(
                        vec![CertificateDer::from(CERT.to_vec())],
                        PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(KEY.to_vec())),
                    )
                    .unwrap(),
            )
        }
    }

    #[derive(Debug)]
    struct BrokenResolver(Arc<rustls::sign::CertifiedKey>);

    impl rustls::server::ResolvesServerCert for BrokenResolver {
        fn resolve(
            &self,
            _hello: rustls::server::ClientHello<'_>,
        ) -> Option<Arc<rustls::sign::CertifiedKey>> {
            Some(self.0.clone())
        }
    }

    #[test]
    fn late_poll_turn_yields_and_only_a_stuck_call_retires() {
        // A poller descheduled past its 25 ms turn (CPU load) must find its
        // connection healthy; only a call still running at the retirement
        // bound closes it. The manual clock stands in for the late scheduler.
        use connector::PendingByteStream;
        use tungstenite::protocol::Role;
        let clock = time::ManualTransportTime::new();
        let network = memory::MemoryNetwork::new();
        let deadline = clock.now() + Duration::from_secs(60);
        let pending = network
            .connector()
            .connect(
                &endpoint("127.0.0.1:28900".parse().unwrap()),
                ConnectionRole::Instruction,
                Duration::from_secs(1),
                deadline,
            )
            .unwrap();
        let control = pending.control();
        let inner = pending.establish(Duration::from_secs(1), deadline).unwrap();
        let peer = network.accept(Duration::from_secs(1)).unwrap().stream;
        let mut peer = tungstenite::WebSocket::from_raw_socket(peer, Role::Server, None);
        let turn = Arc::new(parking_lot::Mutex::new(None));
        let stream: Box<dyn ByteStream> = Box::new(TurnBounded {
            inner,
            time: clock.clone(),
            turn: turn.clone(),
        });
        let mut ws = SecureWebSocket {
            websocket: tungstenite::WebSocket::from_raw_socket(stream, Role::Client, None),
            time: clock.clone(),
            control,
            turn,
        };
        ws.control
            .set_read_timeout(Some(Duration::from_millis(2)))
            .unwrap();
        peer.send(tungstenite::Message::binary(vec![1])).unwrap();
        let arm = |ws: &SecureWebSocket| {
            let now = clock.now();
            ws.arm_turn(
                now + Duration::from_millis(25),
                now + Duration::from_secs(1),
            )
            .unwrap()
        };

        let turn = arm(&ws);
        clock.advance(Duration::from_millis(30));
        assert!(matches!(
            ws.read(),
            Err(tungstenite::Error::Io(error)) if error.kind() == io::ErrorKind::WouldBlock
        ));
        drop(turn);
        let turn = arm(&ws);
        assert_eq!(ws.read().unwrap(), tungstenite::Message::binary(vec![1]));
        clock.advance(Duration::from_secs(1));
        assert!(matches!(
            peer.read(),
            Err(tungstenite::Error::Io(error)) if error.kind() == io::ErrorKind::UnexpectedEof
        ));
        drop(turn);
    }

    fn endpoint(address: SocketAddr) -> IdentityEndpoint {
        IdentityEndpoint {
            address,
            server_name: "localhost".into(),
            session_id: "session +/Ω".into(),
            origin: "atomm:".into(),
            leaf_sha256: Sha256::digest(CERT).into(),
        }
    }

    fn qualification_endpoint(address: SocketAddr) -> QualificationEndpoint {
        QualificationEndpoint {
            address,
            session_id: "550e8400-e29b-41d4-a716-446655440000".into(),
            origin: "atomm://renderer".into(),
            leaf_sha256: Sha256::digest(CERT).into(),
        }
    }

    fn spawn_server(behavior: Behavior) -> FakeServer {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (sender, receiver) = mpsc::channel();
        let thread = thread::spawn(move || {
            let (tcp, _) = listener.accept().unwrap();
            tcp.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            tcp.set_write_timeout(Some(Duration::from_secs(2))).unwrap();
            let conn = rustls::ServerConnection::new(server_config(false)).unwrap();
            let stream = StreamOwned::new(conn, tcp);
            let (metadata, meta_rx) = mpsc::channel();
            let accepted = tungstenite::accept_hdr(
                stream,
                move |request: &tungstenite::handshake::server::Request, response| {
                    let _ = metadata.send((
                        request.uri().to_string(),
                        request
                            .headers()
                            .get("Origin")
                            .unwrap()
                            .to_str()
                            .unwrap()
                            .to_string(),
                    ));
                    Ok(response)
                },
            );
            let Ok(mut ws) = accepted else {
                return;
            };
            let Ok(Message::Binary(request)) = ws.read() else {
                return;
            };
            let (uri, origin) = meta_rx.recv().unwrap();
            sender.send((uri, origin, request.to_vec())).unwrap();
            match behavior {
                Behavior::Reply => {
                    let _ = ws.send(Message::binary(reply()));
                }
                Behavior::EventThenReply => {
                    let _ = ws.send(Message::binary(frame(
                        br#"{"type":"request","method":"NOTIFY"}"#,
                    )));
                    let _ = ws.send(Message::binary(reply()));
                }
                Behavior::Text => {
                    let _ = ws.send(Message::text("not binary"));
                }
                Behavior::Oversize => {
                    let _ = ws.send(Message::binary(vec![0; MAX_BINARY_PAYLOAD + 1]));
                }
                Behavior::InvalidBinary => {
                    let _ = ws.send(Message::binary(vec![1, 2, 3]));
                }
                Behavior::ManyEvents => {
                    for _ in 0..33 {
                        if ws
                            .send(Message::binary(frame(
                                br#"{"type":"request","method":"NOTIFY"}"#,
                            )))
                            .is_err()
                        {
                            break;
                        }
                    }
                }
                Behavior::Drip => {
                    let body = reply();
                    let length = (body.len() as u16).to_be_bytes();
                    let wire = [vec![0x82, 126, length[0], length[1]], body].concat();
                    for byte in wire.into_iter().take(20) {
                        if ws.get_mut().write_all(&[byte]).is_err() || ws.get_mut().flush().is_err()
                        {
                            break;
                        }
                        thread::sleep(Duration::from_millis(40));
                    }
                }
                Behavior::Stall => thread::sleep(Duration::from_millis(350)),
                Behavior::Disconnect => {
                    drop(ws);
                    listener.set_nonblocking(true).unwrap();
                    let until = Instant::now() + Duration::from_millis(100);
                    while Instant::now() < until {
                        if listener.accept().is_ok() {
                            let _ = sender.send((String::new(), String::new(), Vec::new()));
                            break;
                        }
                        thread::sleep(Duration::from_millis(5));
                    }
                }
            }
        });
        (endpoint(address), receiver, thread)
    }

    pub fn frame(body: &[u8]) -> Vec<u8> {
        let mut result = vec![0; envelope::PREFIX_BYTES];
        result[..3].copy_from_slice(&[0xBA, 0xBE, 0x00]);
        result[3..5].copy_from_slice(&(body.len() as u16).to_be_bytes());
        result[5] = 0x04;
        result[6..8].copy_from_slice(&checksum::crc16_arc(body).to_be_bytes());
        let header_crc = checksum::crc16_arc(&result[..8]);
        result[8..10].copy_from_slice(&header_crc.to_be_bytes());
        result.extend_from_slice(body);
        result
    }

    fn reply() -> Vec<u8> {
        frame(br#"{"type":"response","transactionId":7,"code":0,"message":"ok","data":{"deviceName":"fixture"}}"#)
    }

    #[derive(Clone, Copy)]
    enum TwoStageBehavior {
        Success,
        IdentityRefusal,
        ParityRefusal,
        ParityMalformed,
        ParityWrongId,
        ParityEventThenSuccess,
        ParityDuplicateAfterIdentity,
        SharedEventLimit,
        IdentityDrip,
        ParityStall,
        ParityDisconnect,
    }

    fn two_stage_call() -> TwoStageCall {
        TwoStageCall {
            parity_timestamp_ms: 1_700_000_000_000,
            parity_transaction_id: 7,
            identity_timestamp_ms: 1_700_000_000_001,
            identity_transaction_id: 8,
            connect_timeout: Duration::from_millis(500),
            io_timeout: Duration::from_millis(150),
            overall_timeout: Duration::from_millis(700),
        }
    }

    fn fake_credentials() -> Credentials<'static> {
        Credentials {
            user_id: "synthetic-user-canary",
            user_key: "synthetic-key-canary",
            timezone: "Etc/UTC",
            token: "synthetic-token-canary",
        }
    }

    fn parity_reply(code: i64) -> Vec<u8> {
        frame(
            format!(
                r#"{{"type":"response","transactionId":7,"code":{code},"message":"synthetic-message-canary","data":{{"sessionToken":"synthetic-session-canary","unknown":true}}}}"#
            )
            .as_bytes(),
        )
    }

    fn identity_reply() -> Vec<u8> {
        frame(br#"{"type":"response","transactionId":8,"code":0,"message":"ok","data":{"deviceName":"synthetic fixture"}}"#)
    }

    type TwoStageServer = (
        IdentityEndpoint,
        mpsc::Receiver<Vec<u8>>,
        thread::JoinHandle<()>,
    );

    fn spawn_two_stage_server(behavior: TwoStageBehavior, bad_signature: bool) -> TwoStageServer {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (sender, receiver) = mpsc::channel();
        let server = thread::spawn(move || {
            let (tcp, _) = listener.accept().unwrap();
            tcp.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            tcp.set_write_timeout(Some(Duration::from_secs(2))).unwrap();
            let connection = rustls::ServerConnection::new(server_config(bad_signature)).unwrap();
            let stream = StreamOwned::new(connection, tcp);
            let Ok(mut ws) = tungstenite::accept(stream) else {
                return;
            };
            let Ok(Message::Binary(first)) = ws.read() else {
                return;
            };
            sender.send(first.to_vec()).unwrap();
            match behavior {
                TwoStageBehavior::ParityRefusal => {
                    let _ = ws.send(Message::binary(parity_reply(406)));
                }
                TwoStageBehavior::ParityMalformed => {
                    let _ = ws.send(Message::binary(frame(br#"{"type":"response","code":0}"#)));
                }
                TwoStageBehavior::ParityWrongId => {
                    let _ = ws.send(Message::binary(frame(br#"{"type":"response","transactionId":9,"code":0,"message":"ok","data":{}}"#)));
                }
                TwoStageBehavior::ParityStall => thread::sleep(Duration::from_millis(350)),
                TwoStageBehavior::ParityDisconnect => return,
                behavior => {
                    if matches!(behavior, TwoStageBehavior::ParityEventThenSuccess) {
                        let _ = ws.send(Message::binary(frame(
                            br#"{"type":"event","transactionId":7,"data":{}}"#,
                        )));
                    }
                    if matches!(behavior, TwoStageBehavior::SharedEventLimit) {
                        for _ in 0..20 {
                            let _ = ws.send(Message::binary(frame(br#"{"type":"event"}"#)));
                        }
                    }
                    if !matches!(behavior, TwoStageBehavior::IdentityDrip) {
                        let _ = ws.send(Message::binary(parity_reply(0)));
                    } else {
                        pause(Duration::from_millis(60));
                        let _ = ws.send(Message::binary(parity_reply(0)));
                    }
                    let Ok(Message::Binary(second)) = ws.read() else {
                        return;
                    };
                    sender.send(second.to_vec()).unwrap();
                    match behavior {
                        TwoStageBehavior::Success | TwoStageBehavior::ParityEventThenSuccess => {
                            let _ = ws.send(Message::binary(identity_reply()));
                        }
                        TwoStageBehavior::IdentityRefusal => {
                            let _ = ws.send(Message::binary(frame(br#"{"type":"response","transactionId":8,"code":-2,"message":"synthetic identity refusal","data":{}}"#)));
                        }
                        TwoStageBehavior::ParityDuplicateAfterIdentity => {
                            let _ = ws.send(Message::binary(parity_reply(0)));
                        }
                        TwoStageBehavior::SharedEventLimit => {
                            for _ in 0..13 {
                                if ws
                                    .send(Message::binary(frame(br#"{"type":"event"}"#)))
                                    .is_err()
                                {
                                    break;
                                }
                            }
                        }
                        TwoStageBehavior::IdentityDrip => {
                            let body = identity_reply();
                            let length = (body.len() as u16).to_be_bytes();
                            let wire = [vec![0x82, 126, length[0], length[1]], body].concat();
                            for byte in wire.into_iter().take(20) {
                                if ws.get_mut().write_all(&[byte]).is_err()
                                    || ws.get_mut().flush().is_err()
                                {
                                    break;
                                }
                                pause(Duration::from_millis(40));
                            }
                        }
                        _ => unreachable!(),
                    }
                }
            }
            // Observe an accidental extra application command without waiting long.
            let _ = ws
                .get_mut()
                .sock
                .set_read_timeout(Some(Duration::from_millis(70)));
            if let Ok(Message::Binary(extra)) = ws.read() {
                let _ = sender.send(extra.to_vec());
            }
        });
        (endpoint(address), receiver, server)
    }

    fn runtime_call() -> RuntimeCall {
        RuntimeCall {
            admission: two_stage_call(),
            runtime_timestamp_ms: 1_700_000_000_002,
            runtime_transaction_id: 9,
        }
    }

    fn retained_call() -> TwoStageCall {
        TwoStageCall {
            parity_transaction_id: 1,
            identity_transaction_id: 2,
            overall_timeout: Duration::from_secs(2),
            ..two_stage_call()
        }
    }

    fn response_for(id: u64) -> Vec<u8> {
        let data = match id {
            1 => r#"{"sessionToken":"synthetic-session-canary"}"#,
            5 => {
                r#"{"curMode":{"mode":"P_IDLE","subMode":"","taskId":"synthetic-task"},"cpuTemp":36}"#
            }
            _ => r#"{"deviceName":"synthetic fixture"}"#,
        };
        frame(
            format!(
                r#"{{"type":"response","transactionId":{id},"code":0,"message":"ok","data":{data}}}"#
            )
            .as_bytes(),
        )
    }

    fn simulated_finish_fixture(task: &str) -> serde_json::Value {
        // Independent pinned source/capture envelope, not simulator code.
        let corpus: serde_json::Value = serde_json::from_str(include_str!(
            "../../../tests/fixtures/protocol/events-source-corpus.json"
        ))
        .unwrap();
        let mut event = corpus["fixtures"]["idle_event"].clone();
        event["data"]["type"] = serde_json::json!("WORK_FINISHED");
        event["data"]["info"]["mode"] = serde_json::json!("P_WORK_DONE");
        event["data"]["info"]["taskId"] = serde_json::json!(task);
        event
    }

    #[test]
    fn simulated_completion_rejects_wrong_task_malformed_and_late_finish_after_stop() {
        let identity = crate::upload::UploadIdentity {
            attempt: 7,
            connection_epoch: 3,
            channel: 1,
        };
        let mut observer = SimulatedCompletion {
            identity,
            task_id: "current-task".into(),
            finished: false,
            stopped: false,
            started: false,
            require_started: false,
            physical: None,
        };
        let valid = simulated_finish_fixture("current-task");
        for (pointer, value) in [
            ("/type", serde_json::json!("response")),
            ("/method", serde_json::json!("NOTIFY")),
            ("/url", serde_json::json!("/wrong")),
            ("/data/module", serde_json::json!("OTHER")),
            ("/data/type", serde_json::json!("MODE_CHANGE")),
            ("/data/info/taskId", serde_json::json!("previous-task")),
            ("/data/info/mode", serde_json::json!("P_IDLE")),
            ("/data/info/timeUse", serde_json::json!(null)),
            ("/transactionId", serde_json::json!(0)),
        ] {
            let mut event = valid.clone();
            *event.pointer_mut(pointer).unwrap() = value;
            observer.observe(&frame(&serde_json::to_vec(&event).unwrap()));
            assert!(!observer.finished, "{pointer}");
        }
        let mut corrupt = frame(&serde_json::to_vec(&valid).unwrap());
        corrupt[6] ^= 1;
        observer.observe(&corrupt);
        assert!(!observer.finished);
        let mut stopped = valid.clone();
        stopped["data"]["type"] = serde_json::json!("WORK_STOPED");
        stopped["data"]["info"]["mode"] = serde_json::json!("P_IDLE");
        observer.observe(&frame(&serde_json::to_vec(&stopped).unwrap()));
        observer.observe(&frame(&serde_json::to_vec(&valid).unwrap()));
        assert!(observer.stopped);
        assert!(!observer.finished);
    }

    #[test]
    fn physical_process_captured_lifecycle_requires_fresh_task_and_order() {
        // Actual frame capture supplies grammar only. Normal-job use requires
        // the independently configured fresh UUID, absent from captured framing.
        let capture: serde_json::Value = serde_json::from_str(include_str!(
            "../../../tests/fixtures/evidence/physical-frame-lifecycle-20261024/captured-events.json"
        ))
        .unwrap();
        let events: Vec<_> = capture["events"]
            .as_array()
            .unwrap()
            .iter()
            .map(|event| event["envelope"].clone())
            .collect();
        let make = || SimulatedCompletion {
            identity: crate::upload::UploadIdentity {
                attempt: 7,
                connection_epoch: 3,
                channel: 1,
            },
            task_id: events[1]["data"]["info"]["taskId"].as_str().unwrap().into(),
            finished: false,
            stopped: false,
            started: false,
            require_started: true,
            physical: Some(PhysicalLifecycle::default()),
        };
        let send = |observer: &mut SimulatedCompletion, event: &serde_json::Value| {
            observer.observe(&frame(&serde_json::to_vec(event).unwrap()));
        };
        let mut observer = make();
        send(&mut observer, &events[3]);
        assert!(!observer.started, "unbound start is only a hint");
        send(&mut observer, &events[4]);
        assert!(observer.started);
        send(&mut observer, &events[5]);
        assert!(observer.finished);
        for fault in [
            "before_start",
            "wrong_task",
            "failed",
            "method",
            "module",
            "id",
            "stale_id",
            "stale_timestamp",
            "stop",
            "synthetic_start",
        ] {
            let mut observer = make();
            if fault != "before_start" {
                send(&mut observer, &events[3]);
                send(&mut observer, &events[4]);
            }
            let mut finish = events[5].clone();
            match fault {
                "wrong_task" => {
                    finish["data"]["info"]["taskId"] = serde_json::json!("previous-task")
                }
                "failed" => finish["data"]["info"]["result"] = serde_json::json!("failed"),
                "method" => finish["method"] = serde_json::json!("REPORT"),
                "module" => finish["data"]["module"] = serde_json::json!("STATUS_CONTROLLER"),
                "id" => finish["transactionId"] = serde_json::json!(0),
                "stale_id" => finish["transactionId"] = events[4]["transactionId"].clone(),
                "stale_timestamp" => {
                    finish["timestamp"] =
                        serde_json::json!(events[4]["timestamp"].as_u64().unwrap() - 1)
                }
                "stop" => observer.stopped = true,
                "synthetic_start" => {
                    observer.started = false;
                }
                _ => (),
            }
            send(&mut observer, &finish);
            assert!(!observer.finished, "{fault}");
        }
        let mut observer = make();
        send(&mut observer, &events[5]);
        for event in &events[3..=5] {
            send(&mut observer, event);
        }
        assert!(
            !observer.finished,
            "early finish cannot be replayed after start"
        );
        let mut observer = make();
        let mut wrong_mode = events[4].clone();
        wrong_mode["data"]["info"]["taskId"] = serde_json::json!("previous-task");
        send(&mut observer, &events[3]);
        send(&mut observer, &wrong_mode);
        send(&mut observer, &events[5]);
        assert!(!observer.started && !observer.finished);
    }

    #[test]
    fn physical_process_preserves_report_variant_and_same_millisecond_order() {
        let make = || SimulatedCompletion {
            identity: crate::upload::UploadIdentity {
                attempt: 7,
                connection_epoch: 3,
                channel: 1,
            },
            task_id: "fresh-normal-task".into(),
            finished: false,
            stopped: false,
            started: false,
            require_started: true,
            physical: Some(PhysicalLifecycle::default()),
        };
        let send = |observer: &mut SimulatedCompletion, event: &serde_json::Value| {
            observer.observe(&frame(&serde_json::to_vec(event).unwrap()));
        };
        let mut finish = simulated_finish_fixture("fresh-normal-task");
        finish["timestamp"] = serde_json::json!(123);
        finish["transactionId"] = serde_json::json!(102);
        let mut start = finish.clone();
        start["data"]["type"] = serde_json::json!("WORK_STARTED");
        start["data"]["info"]["mode"] = serde_json::json!("Work");
        start["data"]["info"]["subMode"] = serde_json::json!("working");
        start["transactionId"] = serde_json::json!(101);
        let mut observer = make();
        send(&mut observer, &start);
        send(&mut observer, &finish);
        assert!(observer.started && observer.finished);
        let mut observer = make();
        send(&mut observer, &start);
        let mut stop = finish.clone();
        stop["data"]["type"] = serde_json::json!("WORK_STOPED");
        stop["data"]["info"]["mode"] = serde_json::json!("P_IDLE");
        send(&mut observer, &stop);
        finish["transactionId"] = serde_json::json!(103);
        send(&mut observer, &finish);
        assert!(observer.stopped && !observer.finished);
        // Source-derived normal MODE_CHANGE can say working rather than the
        // captured frame's workReady. Both require the preceding start hint.
        let mut observer = make();
        let mut hint = start.clone();
        hint["method"] = serde_json::json!("NOTIFY");
        hint["url"] = serde_json::json!("/device/status");
        hint["data"]["info"] = serde_json::json!("");
        send(&mut observer, &hint);
        start["data"]["type"] = serde_json::json!("MODE_CHANGE");
        start["transactionId"] = serde_json::json!(102);
        send(&mut observer, &start);
        assert!(observer.started && !observer.finished);
    }

    #[test]
    fn completion_event_ids_are_independent_of_command_ids() {
        let capture: serde_json::Value = serde_json::from_str(include_str!(
            "../../../tests/fixtures/evidence/real-device-stability-20261024/rectangle-saved-mark_area_status.json"
        ))
        .unwrap();
        let report = capture["result"]["wire"]["received_packets"]
            .as_array()
            .unwrap()
            .iter()
            .find(|packet| packet["url"] == "/work/mode")
            .unwrap();
        assert_eq!(report["transactionId"], 2_086_329_394_u64);
        let mut observer = SimulatedCompletion {
            identity: crate::upload::UploadIdentity {
                attempt: 7,
                connection_epoch: 3,
                channel: 1,
            },
            task_id: report["data"]["info"]["taskId"].as_str().unwrap().into(),
            finished: false,
            stopped: false,
            started: false,
            require_started: true,
            physical: None,
        };
        observer.observe(&frame(&serde_json::to_vec(report).unwrap()));
        assert!(!observer.started && !observer.finished);
        // Source-derived lifecycle selectors in an observed report envelope.
        // These mutations are compatibility cases, not captured real processing.
        let mut start = report.clone();
        start["data"]["type"] = serde_json::json!("WORK_STARTED");
        start["data"]["info"]["mode"] = serde_json::json!("Work");
        start["data"]["info"]["subMode"] = serde_json::json!("working");
        for invalid in [
            serde_json::json!(null),
            serde_json::json!(0),
            serde_json::json!(-1),
            serde_json::json!(2.5),
            serde_json::json!("2086329394"),
        ] {
            let mut malformed = start.clone();
            malformed["transactionId"] = invalid;
            observer.observe(&frame(&serde_json::to_vec(&malformed).unwrap()));
            assert!(!observer.started);
        }
        observer.observe(&frame(&serde_json::to_vec(&start).unwrap()));
        assert!(observer.started);
        let mut finish = report.clone();
        finish["data"]["type"] = serde_json::json!("WORK_FINISHED");
        finish["data"]["info"]["mode"] = serde_json::json!("P_WORK_DONE");
        finish["transactionId"] = serde_json::json!(2_086_329_395_u64);
        let mut other_task = finish.clone();
        other_task["data"]["info"]["taskId"] = serde_json::json!("old-task");
        observer.observe(&frame(&serde_json::to_vec(&other_task).unwrap()));
        assert!(!observer.finished);
        observer.observe(&frame(&serde_json::to_vec(&finish).unwrap()));
        assert!(observer.finished);
    }

    #[test]
    fn simulated_frame_completion_requires_start_before_finish_on_the_exact_task() {
        let mut observer = SimulatedCompletion {
            identity: crate::upload::UploadIdentity {
                attempt: 7,
                connection_epoch: 3,
                channel: 1,
            },
            task_id: "frame-task".into(),
            finished: false,
            stopped: false,
            started: false,
            require_started: true,
            physical: None,
        };
        let finish = simulated_finish_fixture("frame-task");
        observer.observe(&frame(&serde_json::to_vec(&finish).unwrap()));
        assert!(!observer.finished);
        let mut start = finish.clone();
        start["data"]["type"] = serde_json::json!("WORK_STARTED");
        start["data"]["info"]["mode"] = serde_json::json!("Work");
        start["data"]["info"]["subMode"] = serde_json::json!("working");
        start["data"]["info"]["taskId"] = serde_json::json!("old-frame");
        observer.observe(&frame(&serde_json::to_vec(&start).unwrap()));
        assert!(!observer.started);
        start["data"]["info"]["taskId"] = serde_json::json!("frame-task");
        observer.observe(&frame(&serde_json::to_vec(&start).unwrap()));
        assert!(observer.started);
        assert!(!observer.finished);
        observer.observe(&frame(&serde_json::to_vec(&finish).unwrap()));
        assert!(observer.finished);
    }

    #[test]
    fn simulated_monitor_interleaved_finish_and_idle_keeps_correlation_and_stop_precedence() {
        for scenario in [
            "finish",
            "large-event-id",
            "old-task",
            "missing-start",
            "wrong-runtime-task",
            "wrong-epoch",
            "malformed",
            "stopped",
            "cancelled",
            "refused-runtime",
            "refused-stop",
            "accepted-stop",
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let endpoint = qualification_endpoint(listener.local_addr().unwrap());
            let control = upload_session::UploadControl::new();
            let peer_control = control.clone();
            let peer = thread::spawn(move || {
                let (tcp, _) = listener.accept().unwrap();
                tcp.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
                tcp.set_write_timeout(Some(Duration::from_secs(2))).unwrap();
                let connection = rustls::ServerConnection::new(server_config(false)).unwrap();
                let mut ws = tungstenite::accept(StreamOwned::new(connection, tcp)).unwrap();
                let command_case = matches!(scenario, "refused-stop" | "accepted-stop");
                let last_id = if scenario == "accepted-stop" {
                    7
                } else if command_case {
                    5
                } else {
                    4
                };
                for id in 1..=last_id {
                    let Message::Binary(bytes) = ws.read().unwrap() else {
                        panic!("binary request")
                    };
                    let request: serde_json::Value = serde_json::from_slice(&bytes[10..]).unwrap();
                    assert_eq!(request["transactionId"], id);
                    if id < 4 || id == 6 {
                        ws.send(Message::binary(response_for(id))).unwrap();
                        continue;
                    }
                    if command_case && id == 4 {
                        let response = serde_json::json!({"type":"response", "transactionId":id,
                            "code":0,"message":"","data":{"curMode":{"mode":"Work",
                                "subMode":"workReady","taskId":"current-task"}}});
                        ws.send(Message::binary(frame(
                            &serde_json::to_vec(&response).unwrap(),
                        )))
                        .unwrap();
                        let deadline = Instant::now() + Duration::from_secs(1);
                        while !peer_control.request_processing_command("stop") {
                            assert!(Instant::now() < deadline, "prepared state not published");
                            thread::sleep(Duration::from_millis(1));
                        }
                        continue;
                    }
                    if id == 5 {
                        assert_eq!(request["url"], "/v1/processing/state");
                        assert_eq!(request["params"]["action"], "stop");
                    } else {
                        assert_eq!(request["url"], "/v1/device/runtime-infos");
                    }
                    let mut event = simulated_finish_fixture(if scenario == "old-task" {
                        "previous-task"
                    } else {
                        "current-task"
                    });
                    // Same transactionId remains an event, never the pending reply.
                    event["transactionId"] = serde_json::json!(if scenario == "large-event-id" {
                        2_086_329_394_u64
                    } else {
                        id
                    });
                    if scenario == "malformed" {
                        event["data"]["module"] = serde_json::json!("OTHER");
                    }
                    if scenario == "stopped" {
                        let mut stopped = event.clone();
                        stopped["data"]["type"] = serde_json::json!("WORK_STOPED");
                        stopped["data"]["info"]["mode"] = serde_json::json!("P_IDLE");
                        ws.send(Message::binary(frame(
                            &serde_json::to_vec(&stopped).unwrap(),
                        )))
                        .unwrap();
                    }
                    if scenario != "missing-start" {
                        let mut started = event.clone();
                        started["data"]["type"] = serde_json::json!("WORK_STARTED");
                        started["data"]["info"]["mode"] = serde_json::json!("Work");
                        started["data"]["info"]["subMode"] = serde_json::json!("working");
                        ws.send(Message::binary(frame(
                            &serde_json::to_vec(&started).unwrap(),
                        )))
                        .unwrap();
                    }
                    ws.send(Message::binary(frame(&serde_json::to_vec(&event).unwrap())))
                        .unwrap();
                    if scenario == "cancelled" {
                        peer_control.cancel();
                    }
                    let response = serde_json::json!({"type":"response", "transactionId":id,
                        "code":if matches!(scenario, "refused-runtime" | "refused-stop") { -1 } else { 0 }, "message":"", "data":{
                            "curMode":{"mode":"P_IDLE","subMode":"","taskId":if scenario == "wrong-runtime-task" { "previous-task" } else { "current-task" }}}});
                    ws.send(Message::binary(frame(
                        &serde_json::to_vec(&response).unwrap(),
                    )))
                    .unwrap();
                }
            });
            let (mut session, _) = connect_retained_expected(
                &endpoint,
                fake_credentials(),
                retained_call(),
                Instant::now(),
                &ConnectionInterrupt::new(),
                None,
            )
            .unwrap();
            let identity = crate::upload::UploadIdentity {
                attempt: 7,
                connection_epoch: 3,
                channel: 1,
            };
            let mut observed_identity = identity;
            if scenario == "wrong-epoch" {
                observed_identity.connection_epoch += 1;
            }
            session.simulated_completion = Some(SimulatedCompletion {
                identity: observed_identity,
                task_id: "current-task".into(),
                finished: false,
                stopped: false,
                started: false,
                require_started: true,
                physical: None,
            });
            let result =
                upload_session::monitor_simulated_processing(&mut session, identity, &control);
            let snapshot = control.processing_snapshot().unwrap();
            match scenario {
                "finish" | "large-event-id" => {
                    assert_eq!(result, Ok(true));
                    assert_eq!(snapshot.state, "finished");
                }
                "stopped" | "accepted-stop" => {
                    assert_eq!(result, Ok(true));
                    assert_eq!(snapshot.state, "stopped");
                }
                "cancelled" | "refused-runtime" | "refused-stop" => {
                    assert!(result.is_err());
                    assert_ne!(snapshot.state, "finished");
                }
                _ => {
                    assert_eq!(result, Ok(false));
                    assert_eq!(snapshot.state, "interrupted");
                }
            }
            assert_eq!(
                session.next_wire_id,
                match scenario {
                    // A refused Stop keeps the task monitored, so the
                    // monitor asks for the runtime state again.
                    "accepted-stop" | "refused-stop" => 8,
                    _ => 5,
                }
            );
            drop(session);
            peer.join().unwrap();
        }
    }

    #[test]
    fn vendor_marking_readiness_refuses_before_any_lifecycle_write() {
        use super::vendor_marking::VendorNotifications;
        use serde_json::{Value, json};
        for (case, expected) in [
            ("busy", StageFailure::DeviceNotIdle),
            ("reset", StageFailure::HomingInterrupted),
            ("bad_runtime", StageFailure::InvalidFrame),
            ("bad_reset", StageFailure::InvalidFrame),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let endpoint = qualification_endpoint(listener.local_addr().unwrap());
            let peer = thread::spawn(move || {
                let (tcp, _) = listener.accept().unwrap();
                tcp.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
                let connection = rustls::ServerConnection::new(server_config(false)).unwrap();
                let mut ws = tungstenite::accept(StreamOwned::new(connection, tcp)).unwrap();
                let mut reads = 0;
                loop {
                    let bytes = match ws.read() {
                        Ok(Message::Binary(bytes)) => bytes,
                        Ok(Message::Close(_)) | Err(_) => break,
                        other => panic!("unexpected fixture input: {other:?}"),
                    };
                    let request: Value = serde_json::from_slice(&bytes[10..]).unwrap();
                    let id = request["transactionId"].as_u64().unwrap();
                    if id == 1 {
                        ws.send(Message::binary(response_for(id))).unwrap();
                        continue;
                    }
                    assert_eq!(
                        request["method"], "GET",
                        "lifecycle write before readiness: {request}"
                    );
                    assert_ne!(request["params"]["type"], "calibrate_area");
                    reads += 1;
                    let data = match request["url"].as_str().unwrap() {
                        "/v1/device/machineInfo" => json!({"deviceName":"synthetic fixture"}),
                        "/v1/device/runtime-infos" => match case {
                            "busy" => json!({"curMode":{"mode":"P_WORK"}}),
                            "bad_runtime" => json!({}),
                            _ => json!({"curMode":{"mode":"P_IDLE"}}),
                        },
                        "/v1/laser-head/parameter" => {
                            assert_eq!(request["data"]["action"], "getResetInterrupt");
                            if case == "bad_reset" {
                                json!({"resetinterrupt":"false"})
                            } else {
                                json!({"resetinterrupt":true})
                            }
                        }
                        other => panic!("unexpected route {other}"),
                    };
                    let reply = json!({"type":"response","transactionId":id,"code":0,"message":"ok","data":data});
                    ws.send(Message::binary(frame(&serde_json::to_vec(&reply).unwrap())))
                        .unwrap();
                }
                reads
            });
            let (mut session, _) = connect_retained_expected(
                &endpoint,
                fake_credentials(),
                retained_call(),
                Instant::now(),
                &ConnectionInterrupt::new(),
                None,
            )
            .unwrap();
            let (_control, commands) = vendor_marking::control_channel();
            let (points, _receiver) = mpsc::sync_channel(8);
            let error = session
                .run_vendor_marking(
                    "preflight",
                    commands,
                    points,
                    &AtomicBool::new(false),
                    |owner, bytes, deadline| owner.send_marking_first(bytes, deadline),
                    &mut Vec::new(),
                    VendorNotifications {
                        phase: |_| panic!("readiness refusal entered marking"),
                        boundary: |_, _, _| panic!("readiness refusal reached capture boundary"),
                        point: || {},
                    },
                )
                .unwrap_err();
            assert_eq!(error.failure, expected, "{case}");
            drop(session);
            assert!(peer.join().unwrap() >= 2);
        }
    }

    #[test]
    fn passive_position_missing_or_nonnumeric_axis_still_fails() {
        use serde_json::{Value, json};
        for data in [
            json!({"X":84.8}),
            json!({"X":84.8,"Y":"-1.32"}),
            json!({"X":null,"Y":1.}),
            json!({"X":84.8,"Y":null}),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let endpoint = qualification_endpoint(listener.local_addr().unwrap());
            let peer = thread::spawn(move || {
                let (tcp, _) = listener.accept().unwrap();
                tcp.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
                let connection = rustls::ServerConnection::new(server_config(false)).unwrap();
                let mut ws = tungstenite::accept(StreamOwned::new(connection, tcp)).unwrap();
                for _ in 0..3 {
                    let Message::Binary(bytes) = ws.read().unwrap() else {
                        panic!("binary request");
                    };
                    let request: Value = serde_json::from_slice(&bytes[10..]).unwrap();
                    let id = request["transactionId"].as_u64().unwrap();
                    if request["params"]["type"] == "position" {
                        let reply =
                            json!({"type":"response","transactionId":id,"code":0,"data":data});
                        ws.send(Message::binary(frame(&serde_json::to_vec(&reply).unwrap())))
                            .unwrap();
                    } else {
                        ws.send(Message::binary(response_for(id))).unwrap();
                    }
                }
            });
            let (mut session, _) = connect_retained_expected(
                &endpoint,
                fake_credentials(),
                retained_call(),
                Instant::now(),
                &ConnectionInterrupt::new(),
                None,
            )
            .unwrap();
            let error = session
                .read_hardware_position(10, Instant::now())
                .unwrap_err();
            assert_eq!(error.failure, StageFailure::InvalidFrame);
            drop(session);
            peer.join().unwrap();
        }
    }

    #[test]
    fn vendor_marking_outside_points_keep_owner_for_end_done_cancel_and_reopen() {
        use super::vendor_marking::{
            VendorBoundaryKind, VendorCommand, VendorDecision, VendorDecisionAction,
            VendorNotifications, VendorPhase,
        };
        use serde_json::{Value, json};
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = qualification_endpoint(listener.local_addr().unwrap());
        let (collecting_tx, collecting_rx) = mpsc::channel();
        let peer = thread::spawn(move || {
            let (tcp, _) = listener.accept().unwrap();
            tcp.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let connection = rustls::ServerConnection::new(server_config(false)).unwrap();
            let mut ws = tungstenite::accept(StreamOwned::new(connection, tcp)).unwrap();
            let mut enters = 0;
            let mut exits = 0;
            let mut positions = 0;
            loop {
                let bytes = match ws.read() {
                    Ok(Message::Binary(bytes)) => bytes,
                    Ok(Message::Close(_)) | Err(_) => break,
                    other => panic!("unexpected fixture input: {other:?}"),
                };
                let request: Value = serde_json::from_slice(&bytes[10..]).unwrap();
                let id = request["transactionId"].as_u64().unwrap();
                if id == 1 {
                    ws.send(Message::binary(response_for(id))).unwrap();
                    continue;
                }
                let is_enter = request["params"]["type"] == "calibrate_area"
                    && request["data"]["action"] == "enter";
                let data = match request["url"].as_str().unwrap() {
                    "/v1/device/machineInfo" => json!({"deviceName":"synthetic fixture"}),
                    "/v1/device/runtime-infos" => json!({"curMode":{"mode":"P_SLEEP"}}),
                    "/v1/laser-head/parameter" => json!({"resetinterrupt":false}),
                    "/v1/peripheral/param" if request["params"]["type"] == "position" => {
                        assert_eq!(request["data"], json!({"aix":"all","datatype":"absolute"}));
                        let xy = [[84.8, -1.32], [-1.0, 62.92], [301.0, 300.2]][positions];
                        positions += 1;
                        json!({"X":xy[0],"Y":xy[1]})
                    }
                    "/v1/peripheral/param" => {
                        assert_eq!(request["params"]["type"], "calibrate_area");
                        if is_enter {
                            enters += 1;
                        } else {
                            assert_eq!(request["data"]["action"], "exit");
                            exits += 1;
                        }
                        Value::Null
                    }
                    other => panic!("unexpected route {other}"),
                };
                let reply = json!({"type":"response","transactionId":id,"code":0,"message":"ok","data":data});
                ws.send(Message::binary(frame(&serde_json::to_vec(&reply).unwrap())))
                    .unwrap();
                if is_enter {
                    collecting_rx.recv_timeout(Duration::from_secs(5)).unwrap();
                    // Reported positions are protocol evidence, not a command
                    // to move a head beyond the simulated workspace.
                    for (x, y) in [(88.76, -1.34), (88.76, -1.34), (10.0, 20.0), (30.0, 40.0)] {
                        let event = json!({"type":"request","method":"NOTIFY","url":"/laser_head/value",
                            "params":{},"data":{"level":"notice","module":"LASER_HEAD","type":"MODE_CHANGE",
                            "info":{"x":x,"y":y}},"timestamp":1700000000000_u64,"transactionId":500});
                        ws.send(Message::binary(frame(&serde_json::to_vec(&event).unwrap())))
                            .unwrap();
                    }
                }
            }
            (enters, exits, positions)
        });
        let (mut session, _) = connect_retained_expected(
            &endpoint,
            fake_credentials(),
            retained_call(),
            Instant::now(),
            &ConnectionInterrupt::new(),
            None,
        )
        .unwrap();
        for attempt in 0..3 {
            let (control, commands) = vendor_marking::control_channel();
            let (points, receiver) = mpsc::sync_channel::<marking_session::PointEvent>(8);
            let point_control = control.clone();
            let consumer = thread::spawn(move || {
                for (index, (x, y)) in [(88.76, -1.34), (88.76, -1.34), (10.0, 20.0), (30.0, 40.0)]
                    .into_iter()
                    .enumerate()
                {
                    let point = receiver.recv_timeout(Duration::from_secs(5)).unwrap();
                    assert_eq!(point.sequence, index as u64 + 1);
                    assert_eq!((point.x_mm, point.y_mm), (x, y));
                }
                point_control
                    .send(if attempt == 1 {
                        VendorCommand::Cancel
                    } else {
                        VendorCommand::End { operation_id: 1 }
                    })
                    .unwrap();
            });
            let result = session
                .run_vendor_marking(
                    "repeated-mark",
                    commands,
                    points,
                    &AtomicBool::new(false),
                    |owner, bytes, deadline| owner.send_marking_first(bytes, deadline),
                    &mut Vec::new(),
                    VendorNotifications {
                        phase: |phase| {
                            match phase {
                                VendorPhase::Guide => control.send(VendorCommand::Start).unwrap(),
                                VendorPhase::Collecting => collecting_tx.send(()).unwrap(),
                                VendorPhase::Resumed(_) => control
                                    .send(VendorCommand::Done { operation_id: 2 })
                                    .unwrap(),
                                VendorPhase::Boundary(_) => {}
                            }
                            Ok(())
                        },
                        boundary:
                            |boundary: vendor_marking::VendorBoundary,
                             _: Instant,
                             reply: mpsc::SyncSender<VendorDecision>| {
                                assert_eq!(boundary.last_sequence, 4);
                                let action = if boundary.kind == VendorBoundaryKind::End {
                                    VendorDecisionAction::Resume
                                } else {
                                    VendorDecisionAction::Exit
                                };
                                reply.send(VendorDecision { boundary, action }).unwrap();
                                Ok(())
                            },
                        point: || {},
                    },
                )
                .unwrap();
            assert_eq!(
                result,
                if attempt == 1 {
                    VendorCommand::Cancel
                } else {
                    VendorCommand::Done { operation_id: 2 }
                }
            );
            consumer.join().unwrap();
            // The ordinary editor resumes its passive position poll after a
            // successful Done/Cancel. Signed telemetry must not retire the
            // same connection before the next marking attempt.
            let expected = [[84.8, -1.32], [-1.0, 62.92], [301.0, 300.2]][attempt];
            assert_eq!(
                session.read_hardware_position(10, Instant::now()).unwrap(),
                expected
            );
            session.read_runtime(20, Instant::now()).unwrap();
            session.poll_idle(Duration::from_millis(10)).unwrap();
        }
        drop(session);
        assert_eq!(peer.join().unwrap(), (3, 6, 3));
    }

    #[test]
    fn vendor_distance_waits_for_return_without_replaying_motion_or_dropping_healthy_owner() {
        use serde_json::{Value, json};
        use std::sync::atomic::AtomicUsize;
        // Each scenario runs over the memory network on a manual clock: the
        // engine's poll waits and the peer's stalls advance it, not real time.
        thread::scope(|scope| {
            for scenario in [
                "settles",
                "sleeping",
                "signed_initial",
                "observed_return_offset",
                "observed_return_boundary",
                "drifts_while_busy",
                "mismatch",
                "last_poll_slow",
                "position_timeout",
            ] {
                scope.spawn(move || {
                    let network = memory::MemoryNetwork::new();
                    let listener = network.clone();
                    let clock = time::ManualTransportTime::new();
                    let peer_clock = clock.clone();
                    let endpoint = qualification_endpoint("127.0.0.1:28900".parse().unwrap());
                    let peer = thread::spawn(move || {
                        let stream = listener.accept(Duration::from_secs(5)).unwrap().stream;
                        stream.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
                        let mut ws = tungstenite::accept(stream).unwrap();
                        let original_x = if scenario == "observed_return_boundary" {
                            17.260000228881836
                        } else if scenario == "observed_return_offset" {
                            17.420000076293945
                        } else {
                            40.0
                        };
                        let mut moves = 0;
                        let mut return_started = None;
                        let mut positions_after_return = 0;
                        let mut runtimes_after_return = 0;
                        let mut identity_reads = 0;
                        loop {
                            let bytes = match ws.read() {
                                Ok(Message::Binary(bytes)) => bytes,
                                Ok(Message::Close(_)) | Err(_) => break,
                                other => panic!("unexpected fixture input: {other:?}"),
                            };
                            let request: Value = serde_json::from_slice(&bytes[10..]).unwrap();
                            let id = request["transactionId"].as_u64().unwrap();
                            if id == 65510 {
                                ws.send(Message::binary(frame(br#"{"transactionId":65510}"#)))
                                    .unwrap();
                                continue;
                            }
                            if id == 1 {
                                ws.send(Message::binary(response_for(id))).unwrap();
                                continue;
                            }
                            if request["params"]["type"] == "position" && moves == 2 {
                                if scenario == "position_timeout" && positions_after_return == 1 {
                                    // Keep answering heartbeats, but lose this one
                                    // getter reply and let its deadline pass.
                                    peer_clock.advance(Duration::from_secs(30));
                                    continue;
                                }
                                if scenario == "last_poll_slow"
                                    && return_started.is_some_and(|at: Instant| {
                                        peer_clock.now() - at >= Duration::from_millis(14_400)
                                    })
                                {
                                    peer_clock.advance(Duration::from_millis(800));
                                }
                            }
                            let data = match request["url"].as_str().unwrap() {
                                "/v1/device/machineInfo" => {
                                    identity_reads += 1;
                                    json!({"deviceName":"synthetic fixture"})
                                }
                                "/v1/device/runtime-infos" => {
                                    if moves == 2 {
                                        runtimes_after_return += 1;
                                    }
                                    json!({"curMode":{"mode":if scenario == "drifts_while_busy" && moves == 2 && runtimes_after_return == 1 { "P_WORK" } else if matches!(scenario,"sleeping"|"signed_initial") { "P_SLEEP" } else { "P_IDLE" }}})
                                }
                                "/v1/laser-head/parameter"
                                    if request["data"]["action"] == "getResetInterrupt" =>
                                {
                                    json!({"resetinterrupt":false})
                                }
                                "/v1/laser-head/parameter"
                                    if request["data"]["action"] == "is_homeing" =>
                                {
                                    json!({"state":0})
                                }
                                "/v1/laser-head/parameter" => {
                                    assert_eq!(request["method"], "PUT");
                                    assert_eq!(request["data"]["action"], "go_to");
                                    moves += 1;
                                    if moves == 2 {
                                        return_started = Some(peer_clock.now());
                                    }
                                    assert!(moves <= 2, "motion was replayed");
                                    assert_eq!(
                                        request["data"]["x"].as_f64(),
                                        Some(if moves == 1 {
                                            if scenario == "observed_return_boundary" {
                                                0.76
                                            } else if scenario == "observed_return_offset" {
                                                0.92
                                            } else {
                                                23.5
                                            }
                                        } else {
                                            original_x
                                        })
                                    );
                                    json!({})
                                }
                                "/v1/peripheral/param" => match request["params"]["type"].as_str().unwrap()
                                {
                                    "machine_lock" | "gap" | "drawer" => json!({"state":"on"}),
                                    "heighten" => json!({"state":"off","door":"off"}),
                                    "workhead_ID" => {
                                        json!({"driving":3,"drived":41,"drivingLock":1,"drivingError":0})
                                    }
                                    "attitude" => json!({"attitudeState":0}),
                                    "workhead_ZHeight" => json!({"value":330.0,"error":0}),
                                    "position" => {
                                        if moves == 2 {
                                            positions_after_return += 1;
                                        }
                                        let x = if moves != 2 {
                                            original_x
                                        } else if matches!(scenario, "mismatch" | "last_poll_slow")
                                            || positions_after_return == 1
                                        {
                                            30.46
                                        } else if scenario == "drifts_while_busy"
                                            && positions_after_return == 4
                                        {
                                            38.0
                                        } else if scenario == "observed_return_boundary" {
                                            17.15999984741211
                                        } else if scenario == "observed_return_offset" {
                                            17.35999870300293
                                        } else {
                                            39.98
                                        };
                                        let y = if scenario == "signed_initial" {
                                            -0.82
                                        } else if matches!(
                                            scenario,
                                            "observed_return_offset" | "observed_return_boundary"
                                        ) {
                                            189.72000122070312
                                        } else {
                                            20.0
                                        };
                                        json!({"X":x,"Y":y})
                                    }
                                    other => panic!("unexpected peripheral {other}"),
                                },
                                other => panic!("unexpected route {other}"),
                            };
                            let reply = json!({"type":"response","transactionId":id,"code":0,"message":"ok","data":data});
                            ws.send(Message::binary(frame(&serde_json::to_vec(&reply).unwrap())))
                                .unwrap();
                        }
                        (moves, positions_after_return, identity_reads)
                    });
                    let (mut session, _) = connect_retained_expected_with_runtime(
                        &endpoint,
                        fake_credentials(),
                        retained_call(),
                        clock.now(),
                        &ConnectionInterrupt::new(),
                        None,
                        TransportRuntime {
                            connector: network.connector(),
                            time: clock.clone(),
                        },
                    )
                    .unwrap();
                    let commits = AtomicUsize::new(0);
                    let return_acknowledged = AtomicBool::new(false);
                    let mut diagnostics = crate::automatic_distance::DistanceDiagnostics::default();
                    let result = session.run_vendor_automatic_distance(
                        "settle-test",
                        &AtomicBool::new(false),
                        |owner, _, bytes, deadline| owner.send_marking_first(bytes, deadline),
                        |phase| {
                            if phase == crate::automatic_distance::AutomaticDistancePhase::VerifyingReturn {
                                return_acknowledged.store(true, Ordering::SeqCst);
                            }
                        },
                        |_, _| {},
                        |_, value| {
                            assert_eq!(value, 26.2);
                            commits.fetch_add(1, Ordering::SeqCst);
                            Ok(())
                        },
                        &mut diagnostics,
                    );
                    if scenario == "signed_initial" {
                        let outcome = result.unwrap();
                        assert_eq!(outcome.error, Some("target_out_of_bed"));
                        assert!(!outcome.retire);
                        assert!(!return_acknowledged.load(Ordering::SeqCst));
                        assert_eq!(commits.load(Ordering::SeqCst), 0);
                        session.read_runtime(20, clock.now()).unwrap();
                        drop(session);
                        let (moves, _, reads) = peer.join().unwrap();
                        assert_eq!(moves, 0);
                        assert_eq!(reads, 2);
                        return;
                    }
                    assert!(return_acknowledged.load(Ordering::SeqCst));
                    if scenario == "position_timeout" {
                        assert_eq!(result.unwrap_err().failure, StageFailure::Timeout);
                        assert_eq!(commits.load(Ordering::SeqCst), 0);
                        let last = diagnostics.exchanges.last().unwrap();
                        assert_eq!(last.stage, "verify_position");
                        assert!(last.error.as_ref().unwrap().contains("Timeout"), "{last:?}");
                        assert_eq!(
                            diagnostics.return_position.as_ref().unwrap().observed_x,
                            30.46
                        );
                        assert_eq!(diagnostics.return_position.as_ref().unwrap().samples, 1);
                        drop(session);
                        assert_eq!(peer.join().unwrap().0, 2);
                        return;
                    }
                    let outcome = result.unwrap();
                    assert!(!outcome.retire, "{scenario}");
                    if matches!(scenario, "mismatch" | "last_poll_slow") {
                        assert_eq!(outcome.error, Some("return_position_mismatch"));
                        assert_eq!(commits.load(Ordering::SeqCst), 0);
                    } else {
                        assert_eq!(outcome.error, None);
                        assert_eq!(commits.load(Ordering::SeqCst), 1);
                    }
                    let observation = outcome.return_position.unwrap();
                    if scenario == "observed_return_boundary" {
                        assert_eq!(observation.requested_x, 17.260000228881836);
                        assert_eq!(observation.observed_x, 17.15999984741211);
                    } else if scenario == "observed_return_offset" {
                        assert_eq!(observation.requested_x, 17.420000076293945);
                        assert_eq!(observation.observed_x, 17.35999870300293);
                        assert_eq!(observation.observed_y, 189.72000122070312);
                    } else {
                        assert_eq!(observation.requested_x, 40.0);
                    }
                    assert!(observation.samples >= 3);
                    if scenario == "drifts_while_busy" {
                        assert!(observation.samples >= 6);
                    }
                    // A correlated refusal is not a broken transport; a normal read
                    // succeeds on the same socket and no measurement is replayed.
                    session.read_runtime(20, clock.now()).unwrap();
                    drop(session);
                    let (moves, _, reads) = peer.join().unwrap();
                    assert_eq!(moves, 2);
                    assert_eq!(reads, 2);
                });
            }
        });
    }

    #[test]
    fn main_heartbeat_maintains_delayed_admission_idle_and_active_reads() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = qualification_endpoint(listener.local_addr().unwrap());
        let peer = thread::spawn(move || {
            let (tcp, _) = listener.accept().unwrap();
            tcp.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            tcp.set_write_timeout(Some(Duration::from_secs(2))).unwrap();
            let connection = rustls::ServerConnection::new(server_config(false)).unwrap();
            let mut ws = tungstenite::accept(StreamOwned::new(connection, tcp)).unwrap();
            let read = |ws: &mut tungstenite::WebSocket<
                StreamOwned<rustls::ServerConnection, TcpStream>,
            >| {
                let Message::Binary(bytes) = ws.read().unwrap() else {
                    panic!("binary request");
                };
                serde_json::from_slice::<serde_json::Value>(&bytes[10..]).unwrap()
            };
            assert_eq!(read(&mut ws)["transactionId"], 1);
            ws.send(Message::binary(response_for(1))).unwrap();
            assert_eq!(read(&mut ws)["transactionId"], 2);
            // Hold the actual identity reply until the first scheduled maintenance
            // packet. The pong deliberately has no command response schema.
            for id in [2, 0, 3] {
                let ping = read(&mut ws);
                assert_eq!(ping["transactionId"], main_heartbeat::ID);
                assert_eq!(ping["url"], "/v1/user/ping");
                assert!(ping.get("sessionToken").is_none());
                ws.send(Message::binary(frame(br#"{"transactionId":65510}"#)))
                    .unwrap();
                if id == 3 {
                    assert_eq!(read(&mut ws)["transactionId"], 3);
                }
                if id != 0 {
                    ws.send(Message::binary(response_for(id))).unwrap();
                }
            }
            let ping = read(&mut ws);
            assert_eq!(ping["transactionId"], main_heartbeat::ID);
            ws.send(Message::binary(frame(br#"{"transactionId":65510}"#)))
                .unwrap();
            for id in [4, 5] {
                assert_eq!(read(&mut ws)["transactionId"], id);
                ws.send(Message::binary(frame(br#"{"transactionId":65510}"#)))
                    .unwrap();
                ws.send(Message::binary(response_for(id))).unwrap();
            }
            assert!(!matches!(ws.read(), Ok(Message::Binary(_))));
        });
        let (mut session, _) = connect_retained_expected(
            &endpoint,
            fake_credentials(),
            TwoStageCall {
                overall_timeout: Duration::from_secs(8),
                ..retained_call()
            },
            Instant::now(),
            &ConnectionInterrupt::new(),
            None,
        )
        .unwrap();
        session.heartbeat =
            main_heartbeat::MainHeartbeat::new(Instant::now() - Duration::from_secs(3));
        session.poll_idle(Duration::from_millis(100)).unwrap();
        session.heartbeat =
            main_heartbeat::MainHeartbeat::new(Instant::now() - Duration::from_secs(3));
        session
            .read_identity(1_700_000_000_003, Instant::now())
            .unwrap();
        session.heartbeat =
            main_heartbeat::MainHeartbeat::new(Instant::now() - Duration::from_secs(3));
        session
            .read_runtime(1_700_000_000_004, Instant::now())
            .unwrap();
        assert_eq!(session.next_wire_id, 6);
        // Pure injected monotonic expiry retires without an extra ping/request.
        session
            .heartbeat
            .sent(Instant::now() - Duration::from_secs(11));
        assert_eq!(
            session
                .poll_idle(Duration::from_millis(100))
                .unwrap_err()
                .failure,
            StageFailure::Timeout
        );
        drop(session);
        peer.join().unwrap();
    }

    #[test]
    fn main_heartbeat_due_crossed_during_file_upgrade_is_serviced_after_handoff() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = qualification_endpoint(listener.local_addr().unwrap());
        let (ready_tx, ready_rx) = mpsc::channel();
        let peer = thread::spawn(move || {
            let (tcp, _) = listener.accept().unwrap();
            tcp.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            tcp.set_write_timeout(Some(Duration::from_secs(2))).unwrap();
            let connection = rustls::ServerConnection::new(server_config(false)).unwrap();
            let mut ws = tungstenite::accept(StreamOwned::new(connection, tcp)).unwrap();
            for id in 1..=2 {
                assert!(matches!(ws.read(), Ok(Message::Binary(_))));
                ws.send(Message::binary(response_for(id))).unwrap();
            }
            let (tcp, _) = listener.accept().unwrap();
            ready_tx.send(()).unwrap();
            // Force the send-due instant to pass while the upgrade is incomplete.
            thread::sleep(Duration::from_millis(100));
            let connection = rustls::ServerConnection::new(server_config(false)).unwrap();
            let _file = tungstenite::accept(StreamOwned::new(connection, tcp)).unwrap();
            let Message::Binary(bytes) = ws.read().unwrap() else {
                panic!("maintenance request");
            };
            assert!(main_heartbeat::is_pong(&bytes));
            ws.send(Message::binary(frame(br#"{"transactionId":65510}"#)))
                .unwrap();
            assert!(!matches!(ws.read(), Ok(Message::Binary(_))));
        });
        let (mut session, _) = connect_retained(
            &endpoint,
            fake_credentials(),
            retained_call(),
            Instant::now(),
            &ConnectionInterrupt::new(),
        )
        .unwrap();
        session.heartbeat =
            main_heartbeat::MainHeartbeat::new(Instant::now() - Duration::from_millis(2_950));
        let mut pair = session.into_file_pair(Instant::now()).unwrap();
        ready_rx.recv().unwrap();
        assert!(pair._instruction.heartbeat.response_deadline().is_some());
        pair._instruction
            .poll_idle(Duration::from_millis(100))
            .unwrap();
        assert!(pair._instruction.heartbeat.response_deadline().is_none());
        drop(pair);
        peer.join().unwrap();
    }

    fn spawn_retained_server(
        expected_requests: u64,
    ) -> (
        QualificationEndpoint,
        mpsc::Receiver<(u64, String)>,
        thread::JoinHandle<()>,
    ) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (sender, receiver) = mpsc::channel();
        let server = thread::spawn(move || {
            let (tcp, _) = listener.accept().unwrap();
            tcp.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            tcp.set_write_timeout(Some(Duration::from_secs(2))).unwrap();
            let connection = rustls::ServerConnection::new(server_config(false)).unwrap();
            let mut ws = tungstenite::accept(StreamOwned::new(connection, tcp)).unwrap();
            for expected in 1..=expected_requests {
                let Ok(Message::Binary(request)) = ws.read() else {
                    return;
                };
                let body: serde_json::Value = serde_json::from_slice(&request[10..]).unwrap();
                let id = body["transactionId"].as_u64().unwrap();
                let method = body["method"].as_str().unwrap().to_owned();
                assert_eq!(id, expected);
                sender.send((id, method)).unwrap();
                if id == 3 || id == 5 {
                    // A late duplicate from the preceding exchange must not
                    // satisfy the current request or force retirement.
                    ws.send(Message::binary(response_for(id - 1))).unwrap();
                }
                ws.send(Message::binary(response_for(id))).unwrap();
            }
            ws.get_mut()
                .sock
                .set_read_timeout(Some(Duration::from_millis(400)))
                .unwrap();
            if let Ok(Message::Binary(extra)) = ws.read() {
                let body: serde_json::Value = serde_json::from_slice(&extra[10..]).unwrap();
                let _ = sender.send((
                    body["transactionId"].as_u64().unwrap(),
                    body["method"].as_str().unwrap().to_owned(),
                ));
            }
        });
        (qualification_endpoint(address), receiver, server)
    }

    #[derive(Clone, Copy)]
    enum RetainedRuntimeFault {
        SharedDeadline,
        SharedEventBudget,
        Malformed,
        Text,
        Oversize,
    }

    fn spawn_retained_runtime_fault_server(
        behavior: RetainedRuntimeFault,
    ) -> (
        QualificationEndpoint,
        mpsc::Receiver<u64>,
        thread::JoinHandle<()>,
    ) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (sender, receiver) = mpsc::channel();
        let server = thread::spawn(move || {
            let (tcp, _) = listener.accept().unwrap();
            tcp.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            tcp.set_write_timeout(Some(Duration::from_secs(2))).unwrap();
            let connection = rustls::ServerConnection::new(server_config(false)).unwrap();
            let mut ws = tungstenite::accept(StreamOwned::new(connection, tcp)).unwrap();
            for expected in 1..=4 {
                let Ok(Message::Binary(request)) = ws.read() else {
                    return;
                };
                let body: serde_json::Value = serde_json::from_slice(&request[10..]).unwrap();
                let id = body["transactionId"].as_u64().unwrap();
                assert_eq!(id, expected);
                sender.send(id).unwrap();
                if expected == 3 {
                    if matches!(behavior, RetainedRuntimeFault::SharedEventBudget) {
                        for _ in 0..20 {
                            ws.send(Message::binary(frame(br#"{"type":"event"}"#)))
                                .unwrap();
                        }
                    }
                    if matches!(behavior, RetainedRuntimeFault::SharedDeadline) {
                        thread::sleep(Duration::from_millis(80));
                    }
                }
                if expected < 4 {
                    ws.send(Message::binary(response_for(id))).unwrap();
                    continue;
                }
                match behavior {
                    RetainedRuntimeFault::SharedDeadline => {
                        thread::sleep(Duration::from_millis(200));
                        let _ = ws.send(Message::binary(response_for(id)));
                    }
                    RetainedRuntimeFault::SharedEventBudget => {
                        for _ in 0..13 {
                            if ws
                                .send(Message::binary(frame(br#"{"type":"event"}"#)))
                                .is_err()
                            {
                                break;
                            }
                        }
                        let _ = ws.send(Message::binary(response_for(id)));
                    }
                    RetainedRuntimeFault::Malformed => {
                        let _ = ws.send(Message::binary(vec![1, 2, 3]));
                    }
                    RetainedRuntimeFault::Text => {
                        let _ = ws.send(Message::text("synthetic-text-canary"));
                    }
                    RetainedRuntimeFault::Oversize => {
                        let _ = ws.send(Message::binary(vec![0; MAX_BINARY_PAYLOAD + 1]));
                    }
                }
            }
        });
        (qualification_endpoint(address), receiver, server)
    }

    #[test]
    fn retained_runtime_stages_share_the_accepted_at_deadline() {
        let (endpoint, observed, server) =
            spawn_retained_runtime_fault_server(RetainedRuntimeFault::SharedDeadline);
        let interrupt = ConnectionInterrupt::new();
        let (mut session, _) = connect_retained(
            &endpoint,
            fake_credentials(),
            retained_call(),
            Instant::now(),
            &interrupt,
        )
        .unwrap();
        let accepted_at = Instant::now() - Duration::from_millis(7_750);
        let started = Instant::now();
        let error = session
            .read_runtime(1_700_000_000_050, accepted_at)
            .unwrap_err();
        assert_eq!(error.phase, RuntimePhase::Runtime);
        assert_eq!(error.failure, StageFailure::Timeout);
        assert!(started.elapsed() < Duration::from_millis(500));
        drop(session);
        server.join().unwrap();
        assert_eq!(observed.try_iter().collect::<Vec<_>>(), vec![1, 2, 3, 4]);
    }

    #[test]
    fn retained_runtime_stages_share_the_32_unsolicited_message_budget() {
        let (endpoint, observed, server) =
            spawn_retained_runtime_fault_server(RetainedRuntimeFault::SharedEventBudget);
        let interrupt = ConnectionInterrupt::new();
        let (mut session, _) = connect_retained(
            &endpoint,
            fake_credentials(),
            retained_call(),
            Instant::now(),
            &interrupt,
        )
        .unwrap();
        let error = session
            .read_runtime(1_700_000_000_050, Instant::now())
            .unwrap_err();
        assert_eq!(error.phase, RuntimePhase::Runtime);
        assert_eq!(error.failure, StageFailure::TooManyUnsolicitedMessages);
        drop(session);
        server.join().unwrap();
        assert_eq!(observed.try_iter().collect::<Vec<_>>(), vec![1, 2, 3, 4]);
    }

    #[test]
    fn retained_runtime_rejects_malformed_text_and_oversize_terminally() {
        for (behavior, expected_failure) in [
            (RetainedRuntimeFault::Malformed, StageFailure::InvalidFrame),
            (RetainedRuntimeFault::Text, StageFailure::WrongMessageType),
            (
                RetainedRuntimeFault::Oversize,
                StageFailure::OversizedMessage,
            ),
        ] {
            let (endpoint, observed, server) = spawn_retained_runtime_fault_server(behavior);
            let interrupt = ConnectionInterrupt::new();
            let (mut session, _) = connect_retained(
                &endpoint,
                fake_credentials(),
                retained_call(),
                Instant::now(),
                &interrupt,
            )
            .unwrap();
            let error = session
                .read_runtime(1_700_000_000_050, Instant::now())
                .unwrap_err();
            assert_eq!(error.phase, RuntimePhase::Runtime);
            assert_eq!(error.failure, expected_failure);
            assert!(!format!("{error:?}").contains("synthetic-text-canary"));
            drop(session);
            server.join().unwrap();
            assert_eq!(observed.try_iter().collect::<Vec<_>>(), vec![1, 2, 3, 4]);
        }
    }

    #[test]
    fn retained_instruction_socket_serves_only_five_fixed_requests() {
        let (endpoint, observed, server) = spawn_retained_server(5);
        let interrupt = ConnectionInterrupt::new();
        let (mut session, admitted) = connect_retained(
            &endpoint,
            fake_credentials(),
            retained_call(),
            Instant::now(),
            &interrupt,
        )
        .unwrap();
        assert_eq!(admitted.code, 0);
        session.poll_idle(Duration::from_millis(20)).unwrap();
        assert_eq!(
            session
                .read_identity(1_700_000_000_010, Instant::now())
                .unwrap()
                .code,
            0
        );
        let (identity, runtime) = session
            .read_runtime(1_700_000_000_020, Instant::now())
            .unwrap();
        assert_eq!(identity.code, 0);
        assert_eq!(runtime.code, 0);
        drop(session);
        server.join().unwrap();
        let requests: Vec<_> = observed.try_iter().collect();
        assert_eq!(requests.len(), 5);
        assert_eq!(
            requests.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
            vec![1, 2, 3, 4, 5]
        );
        assert!(requests[1..].iter().all(|(_, method)| method == "GET"));
    }

    #[test]
    fn retained_preflight_and_cancel_send_no_application_request() {
        let endpoint = qualification_endpoint("127.0.0.1:1".parse().unwrap());
        let mut invalid = retained_call();
        invalid.connect_timeout = Duration::from_secs(4);
        let error = connect_retained(
            &endpoint,
            fake_credentials(),
            invalid,
            Instant::now(),
            &ConnectionInterrupt::new(),
        )
        .err()
        .unwrap();
        assert_eq!(error.failure, StageFailure::InvalidConfiguration);
        let interrupt = ConnectionInterrupt::new();
        interrupt.cancel();
        let error = connect_retained(
            &endpoint,
            fake_credentials(),
            retained_call(),
            Instant::now(),
            &interrupt,
        )
        .err()
        .unwrap();
        assert_eq!(error.failure, StageFailure::Cancelled);
    }

    #[test]
    fn retained_wrong_pin_rejects_before_any_application_request() {
        let (local, observed, server) = spawn_server(Behavior::Reply);
        let mut endpoint = qualification_endpoint(local.address);
        endpoint.leaf_sha256[0] ^= 1;
        let error = connect_retained(
            &endpoint,
            fake_credentials(),
            retained_call(),
            Instant::now(),
            &ConnectionInterrupt::new(),
        )
        .err()
        .unwrap();
        assert_eq!(error.stage, Stage::Parity);
        assert_eq!(error.failure, StageFailure::Transport);
        server.join().unwrap();
        assert!(observed.try_recv().is_err());
    }

    #[test]
    fn retained_idle_disconnect_interrupts_read_without_an_application_send() {
        let (endpoint, observed, server) = spawn_retained_server(2);
        let interrupt = ConnectionInterrupt::new();
        let (mut session, _) = connect_retained(
            &endpoint,
            fake_credentials(),
            retained_call(),
            Instant::now(),
            &interrupt,
        )
        .unwrap();
        let signal = interrupt.clone();
        let canceller = thread::spawn(move || {
            pause(Duration::from_millis(20));
            signal.cancel();
        });
        let started = Instant::now();
        let error = session.poll_idle(Duration::from_millis(100)).unwrap_err();
        assert_eq!(error.failure, StageFailure::Cancelled);
        assert!(started.elapsed() < Duration::from_secs(1));
        drop(session);
        canceller.join().unwrap();
        server.join().unwrap();
        assert_eq!(observed.try_iter().count(), 2);
    }

    #[test]
    fn retained_idle_fragment_drip_has_independent_assembly_limit() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = qualification_endpoint(listener.local_addr().unwrap());
        let server = thread::spawn(move || {
            let (tcp, _) = listener.accept().unwrap();
            tcp.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            tcp.set_write_timeout(Some(Duration::from_secs(2))).unwrap();
            let connection = rustls::ServerConnection::new(server_config(false)).unwrap();
            let mut ws = tungstenite::accept(StreamOwned::new(connection, tcp)).unwrap();
            for id in 1..=2 {
                assert!(matches!(ws.read(), Ok(Message::Binary(_))));
                ws.send(Message::binary(response_for(id))).unwrap();
            }
            // An unfinished binary frame followed by unfinished continuations.
            // Each fragment arrives sooner than the 100 ms socket timeout.
            for header in std::iter::once([0x02, 0x00]).chain(std::iter::repeat_n([0x00, 0x00], 30))
            {
                if ws.get_mut().write_all(&header).is_err() || ws.get_mut().flush().is_err() {
                    break;
                }
                pause(Duration::from_millis(20));
            }
        });
        let interrupt = ConnectionInterrupt::new();
        let (mut session, _) = connect_retained(
            &endpoint,
            fake_credentials(),
            retained_call(),
            Instant::now(),
            &interrupt,
        )
        .unwrap();
        // Crossing ping-due is not a silence deadline: the original assembly
        // bound still owns a continuously fragmented message.
        session.heartbeat =
            main_heartbeat::MainHeartbeat::new(Instant::now() - Duration::from_millis(2_950));
        let accepted_at = Instant::now();
        let error = session
            .poll_idle_with_assembly_limit(Duration::from_millis(100), Duration::from_millis(150))
            .unwrap_err();
        assert!(
            accepted_at.elapsed() >= Duration::from_millis(120),
            "ping-due incorrectly retired the socket"
        );
        assert!(
            accepted_at.elapsed() < Duration::from_millis(500),
            "idle fragment drip exceeded its assembly limit"
        );
        assert!(matches!(
            error.failure,
            StageFailure::Timeout | StageFailure::Disconnected | StageFailure::Transport
        ));
        drop(session);
        server.join().unwrap();
    }

    #[test]
    fn retained_expired_accepted_read_sends_nothing() {
        let (endpoint, observed, server) = spawn_retained_server(2);
        let interrupt = ConnectionInterrupt::new();
        let (mut session, _) = connect_retained(
            &endpoint,
            fake_credentials(),
            retained_call(),
            Instant::now(),
            &interrupt,
        )
        .unwrap();
        let accepted_at = Instant::now() - Duration::from_secs(9);
        let error = session
            .read_identity(1_700_000_000_030, accepted_at)
            .unwrap_err();
        assert_eq!(error.failure, StageFailure::Timeout);
        drop(session);
        server.join().unwrap();
        assert_eq!(observed.try_iter().count(), 2);
    }

    #[test]
    fn retained_wire_ids_start_again_from_one_after_the_highest() {
        // A 250 ms runtime poll uses two ids, so a job longer than about
        // 2.3 hours needs ids to wrap the way Studio's do.
        let (endpoint, observed, server) = spawn_retained_server(2);
        let interrupt = ConnectionInterrupt::new();
        let (mut session, _) = connect_retained(
            &endpoint,
            fake_credentials(),
            retained_call(),
            Instant::now(),
            &interrupt,
        )
        .unwrap();
        let phase = RuntimePhase::Runtime;
        session.next_wire_id = 65_499;
        assert_eq!(session.reserve_ids(2, phase).unwrap(), 65_499);
        // The next pair would pass 65,500, so it starts again from 1.
        assert_eq!(session.reserve_ids(2, phase).unwrap(), 1);
        assert_eq!(session.next_wire_id, 3);
        session.next_wire_id = 65_500;
        assert_eq!(session.reserve_ids(1, phase).unwrap(), 65_500);
        assert_eq!(session.reserve_ids(1, phase).unwrap(), 1);
        // Ids never wrap inside one block, and 65,510 (the heartbeat's) is
        // never used.
        for _ in 0..100_000 {
            let first = session.reserve_ids(2, phase).unwrap();
            assert!((1..=MAX_WIRE_ID - 1).contains(&first));
        }
        drop(session);
        server.join().unwrap();
        assert_eq!(observed.try_iter().count(), 2);
    }

    #[test]
    fn retained_old_watchdogs_cannot_close_later_reads() {
        let (endpoint, observed, server) = spawn_retained_server(4);
        let interrupt = ConnectionInterrupt::new();
        let mut admission = retained_call();
        admission.overall_timeout = Duration::from_millis(600);
        let (mut session, _) = connect_retained(
            &endpoint,
            fake_credentials(),
            admission,
            Instant::now(),
            &interrupt,
        )
        .unwrap();
        // Admission's watchdog must have been disarmed before this wait.
        thread::sleep(Duration::from_millis(650));
        let almost_expired = Instant::now() - Duration::from_millis(7_600);
        assert_eq!(
            session
                .read_identity(1_700_000_000_040, almost_expired)
                .unwrap()
                .code,
            0
        );
        // The first manual-read watchdog must not kill the retained socket.
        thread::sleep(Duration::from_millis(450));
        assert_eq!(
            session
                .read_identity(1_700_000_000_041, Instant::now())
                .unwrap()
                .code,
            0
        );
        drop(session);
        server.join().unwrap();
        assert_eq!(
            observed.try_iter().map(|(id, _)| id).collect::<Vec<_>>(),
            vec![1, 2, 3, 4]
        );
    }

    #[derive(Clone, Copy)]
    enum RuntimeBehavior {
        Success,
        Refusal,
        Malformed,
        WrongId,
        Disconnect,
        SharedEvents,
        SharedDeadline,
        Drip,
    }

    fn spawn_runtime_server(behavior: RuntimeBehavior) -> TwoStageServer {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = listener.local_addr().unwrap();
        let (sender, receiver) = mpsc::channel();
        let server = thread::spawn(move || {
            let until = Instant::now() + Duration::from_secs(3);
            let tcp = loop {
                match listener.accept() {
                    Ok((tcp, _)) => {
                        break {
                            tcp.set_nonblocking(false).unwrap();
                            tcp
                        };
                    }
                    Err(e)
                        if e.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < until =>
                    {
                        thread::sleep(Duration::from_millis(5))
                    }
                    Err(e) => panic!("synthetic listener: {e}"),
                }
            };
            tcp.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            tcp.set_write_timeout(Some(Duration::from_secs(2))).unwrap();
            let connection = rustls::ServerConnection::new(server_config(false)).unwrap();
            let mut ws = tungstenite::accept(StreamOwned::new(connection, tcp)).unwrap();
            for reply in [parity_reply(0), identity_reply()] {
                let Message::Binary(request) = ws.read().unwrap() else {
                    panic!("expected request")
                };
                sender.send(request.to_vec()).unwrap();
                if matches!(behavior, RuntimeBehavior::SharedEvents) {
                    for _ in 0..16 {
                        ws.send(Message::binary(frame(br#"{"type":"event"}"#)))
                            .unwrap();
                    }
                }
                if matches!(behavior, RuntimeBehavior::SharedDeadline) {
                    pause(Duration::from_millis(90));
                }
                ws.send(Message::binary(reply)).unwrap();
            }
            let Message::Binary(request) = ws.read().unwrap() else {
                panic!("expected runtime request")
            };
            sender.send(request.to_vec()).unwrap();
            let code = if matches!(behavior, RuntimeBehavior::Refusal) {
                -2
            } else {
                0
            };
            let id = if matches!(behavior, RuntimeBehavior::WrongId) {
                8
            } else {
                9
            };
            let reply = frame(format!(r#"{{"type":"response","transactionId":{id},"code":{code},"message":"private-canary","data":{{"curMode":{{"mode":"P_IDLE","subMode":"","taskId":"private-canary"}},"cpuTemp":36}}}}"#).as_bytes());
            match behavior {
                RuntimeBehavior::Disconnect => return,
                RuntimeBehavior::Malformed => {
                    let _ = ws.send(Message::binary(frame(br#"{"type":"response"}"#)));
                }
                RuntimeBehavior::SharedEvents => {
                    let _ = ws.send(Message::binary(frame(br#"{"type":"event"}"#)));
                }
                RuntimeBehavior::SharedDeadline => {
                    thread::sleep(Duration::from_millis(120));
                    let _ = ws.send(Message::binary(reply));
                }
                RuntimeBehavior::Drip => {
                    let length = (reply.len() as u16).to_be_bytes();
                    let wire = [vec![0x82, 126, length[0], length[1]], reply].concat();
                    for byte in wire.into_iter().take(25) {
                        if ws.get_mut().write_all(&[byte]).is_err() || ws.get_mut().flush().is_err()
                        {
                            break;
                        }
                        thread::sleep(Duration::from_millis(40));
                    }
                }
                _ => {
                    let _ = ws.send(Message::binary(reply));
                }
            }
            // macOS refuses socket options (EINVAL) once the client has closed.
            let _ = ws
                .get_mut()
                .sock
                .set_read_timeout(Some(Duration::from_millis(70)));
            if let Ok(Message::Binary(extra)) = ws.read() {
                let _ = sender.send(extra.to_vec());
            }
        });
        (endpoint(address), receiver, server)
    }

    #[test]
    fn runtime_success_uses_exact_three_requests_and_redacts_projection() {
        let (endpoint, observed, server) = spawn_runtime_server(RuntimeBehavior::Success);
        let result = exchange_runtime_local(&endpoint, fake_credentials(), runtime_call()).unwrap();
        let public = result.runtime.public().unwrap();
        assert_eq!(public.mode.as_deref(), Some("P_IDLE"));
        assert_eq!(public.cpu_temperature_raw, Some(36.0));
        assert!(
            !serde_json::to_string(&public)
                .unwrap()
                .contains("private-canary")
        );
        assert!(!format!("{:?}", result.runtime).contains("private-canary"));
        server.join().unwrap();
        let requests: Vec<_> = observed.try_iter().collect();
        assert_eq!(
            requests,
            vec![
                parity::start_parity(
                    fake_credentials(),
                    runtime_call().admission.parity_timestamp_ms,
                    7
                )
                .unwrap()
                .0,
                identity::start_identity(runtime_call().admission.identity_timestamp_ms, 8)
                    .unwrap()
                    .0,
                crate::runtime::start_runtime(runtime_call().runtime_timestamp_ms, 9)
                    .unwrap()
                    .0,
            ]
        );
    }

    #[test]
    fn runtime_failures_are_terminal_and_keep_raw_data_explicit() {
        for (behavior, failure) in [
            (RuntimeBehavior::Refusal, StageFailure::DeviceCode(-2)),
            (RuntimeBehavior::Malformed, StageFailure::InvalidFrame),
            (RuntimeBehavior::WrongId, StageFailure::InvalidFrame),
            (RuntimeBehavior::Disconnect, StageFailure::Disconnected),
            (
                RuntimeBehavior::SharedEvents,
                StageFailure::TooManyUnsolicitedMessages,
            ),
            (RuntimeBehavior::Drip, StageFailure::Timeout),
        ] {
            let (endpoint, observed, server) = spawn_runtime_server(behavior);
            let start = Instant::now();
            let error = exchange_runtime_local(&endpoint, fake_credentials(), runtime_call())
                .err()
                .unwrap();
            assert_eq!(
                (error.phase, error.failure),
                (RuntimePhase::Runtime, failure)
            );
            assert!(start.elapsed() < Duration::from_secs(2));
            assert!(error.parity_reply().is_some());
            assert!(error.identity_reply().is_some());
            assert_eq!(
                error.runtime_reply().is_some(),
                matches!(behavior, RuntimeBehavior::Refusal)
            );
            assert!(!format!("{error:?}").contains("canary"));
            server.join().unwrap();
            assert_eq!(observed.try_iter().count(), 3);
        }
    }

    #[test]
    fn runtime_preserves_admission_deadline() {
        let (endpoint, observed, server) = spawn_runtime_server(RuntimeBehavior::SharedDeadline);
        let mut call = runtime_call();
        call.admission.overall_timeout = Duration::from_millis(250);
        call.admission.io_timeout = Duration::from_millis(180);
        let error = exchange_runtime_local(&endpoint, fake_credentials(), call)
            .err()
            .unwrap();
        assert_eq!(
            (error.phase, error.failure),
            (RuntimePhase::Runtime, StageFailure::Timeout)
        );
        server.join().unwrap();
        assert_eq!(observed.try_iter().count(), 3);
    }

    #[test]
    fn explicit_runtime_uses_same_sequence_and_strict_preflight() {
        let (local, observed, server) = spawn_runtime_server(RuntimeBehavior::Success);
        let explicit = qualification_endpoint(local.address);
        assert!(qualify_runtime_once(&explicit, fake_credentials(), runtime_call()).is_ok());
        server.join().unwrap();
        assert_eq!(observed.try_iter().count(), 3);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let good = qualification_endpoint(listener.local_addr().unwrap());
        for case in 0..4 {
            let mut endpoint = good.clone();
            let mut call = runtime_call();
            match case {
                0 => endpoint.session_id = "invalid".into(),
                1 => endpoint.origin = "invalid".into(),
                2 => endpoint.leaf_sha256 = [0; 32],
                _ => call.admission.overall_timeout = Duration::from_secs(9),
            }
            let error = qualify_runtime_once(&endpoint, fake_credentials(), call)
                .err()
                .unwrap();
            assert_eq!(error.failure, StageFailure::InvalidConfiguration);
        }
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }

    #[test]
    fn runtime_never_follows_failed_admission() {
        for (behavior, phase, count) in [
            (TwoStageBehavior::ParityRefusal, RuntimePhase::Parity, 1),
            (TwoStageBehavior::IdentityRefusal, RuntimePhase::Identity, 2),
        ] {
            let (endpoint, observed, server) = spawn_two_stage_server(behavior, false);
            let error = exchange_runtime_local(&endpoint, fake_credentials(), runtime_call())
                .err()
                .unwrap();
            assert_eq!(error.phase, phase);
            assert!(error.runtime_reply().is_none());
            server.join().unwrap();
            assert_eq!(observed.try_iter().count(), count);
        }
    }

    #[test]
    fn runtime_preflight_rejects_before_connecting() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let mut endpoint = endpoint(listener.local_addr().unwrap());
        for id in [7, 8, u64::MAX] {
            let mut call = runtime_call();
            call.runtime_transaction_id = id;
            assert!(exchange_runtime_local(&endpoint, fake_credentials(), call).is_err());
        }
        let mut call = runtime_call();
        call.runtime_timestamp_ms = u64::MAX;
        assert!(exchange_runtime_local(&endpoint, fake_credentials(), call).is_err());
        endpoint.address = "192.0.2.1:28900".parse().unwrap();
        let error = exchange_runtime_local(&endpoint, fake_credentials(), runtime_call())
            .err()
            .unwrap();
        assert_eq!(error.failure, StageFailure::InvalidConfiguration);
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }

    #[test]
    fn two_stage_success_sends_exactly_parity_then_identity_on_one_connection() {
        let (endpoint, observed, server) = spawn_two_stage_server(TwoStageBehavior::Success, false);
        let result =
            exchange_parity_identity_local(&endpoint, fake_credentials(), two_stage_call());
        let success = match result {
            Ok(success) => success,
            Err(error) => panic!("{error:?}"),
        };
        assert_eq!(success.parity.code, 0);
        assert_eq!(
            success.parity.data["sessionToken"],
            "synthetic-session-canary"
        );
        assert_eq!(success.identity.data["deviceName"], "synthetic fixture");
        let first = observed.recv().unwrap();
        let second = observed.recv().unwrap();
        let expected_first =
            parity::start_parity(fake_credentials(), two_stage_call().parity_timestamp_ms, 7)
                .unwrap()
                .0;
        let expected_second = identity::start_identity(two_stage_call().identity_timestamp_ms, 8)
            .unwrap()
            .0;
        assert_eq!(first, expected_first);
        assert_eq!(second, expected_second);
        server.join().unwrap();
        assert!(observed.try_recv().is_err());
    }

    #[test]
    fn explicit_qualification_uses_same_two_stage_core_and_strict_preflight() {
        let (local, observed, server) = spawn_two_stage_server(TwoStageBehavior::Success, false);
        let explicit = qualification_endpoint(local.address);
        let success =
            match qualify_parity_identity_once(&explicit, fake_credentials(), two_stage_call()) {
                Ok(success) => success,
                Err(error) => panic!("{error:?}"),
            };
        assert_eq!(success.identity.code, 0);
        let first = observed.recv().unwrap();
        let second = observed.recv().unwrap();
        assert_eq!(
            first,
            parity::start_parity(fake_credentials(), two_stage_call().parity_timestamp_ms, 7)
                .unwrap()
                .0
        );
        assert_eq!(
            second,
            identity::start_identity(two_stage_call().identity_timestamp_ms, 8)
                .unwrap()
                .0
        );
        server.join().unwrap();
        assert!(observed.try_recv().is_err());

        let mut invalid = qualification_endpoint("127.0.0.1:1".parse().unwrap());
        invalid.session_id = "not-a-uuid".into();
        let error = qualify_parity_identity_once(&invalid, fake_credentials(), two_stage_call())
            .err()
            .unwrap();
        assert_eq!(
            (error.stage, error.failure),
            (Stage::Parity, StageFailure::InvalidConfiguration)
        );
        invalid.session_id = "550e8400-e29b-41d4-a716-446655440000".into();
        invalid.origin = "wrong".into();
        let error = qualify_parity_identity_once(&invalid, fake_credentials(), two_stage_call())
            .err()
            .unwrap();
        assert_eq!(
            (error.stage, error.failure),
            (Stage::Parity, StageFailure::InvalidConfiguration)
        );
        invalid.origin = "atomm://renderer".into();
        let mut call = two_stage_call();
        call.io_timeout = Duration::from_secs(9);
        let error = qualify_parity_identity_once(&invalid, fake_credentials(), call)
            .err()
            .unwrap();
        assert_eq!(
            (error.stage, error.failure),
            (Stage::Parity, StageFailure::InvalidConfiguration)
        );
        let bad_credentials = Credentials {
            user_id: "",
            user_key: "k",
            timezone: "z",
            token: "",
        };
        let error = qualify_parity_identity_once(&invalid, bad_credentials, two_stage_call())
            .err()
            .unwrap();
        assert_eq!(
            (error.stage, error.failure),
            (Stage::Parity, StageFailure::InvalidRequest)
        );
        let oversized = "x".repeat(65_536);
        let bad_credentials = Credentials {
            user_id: &oversized,
            user_key: "k",
            timezone: "z",
            token: "",
        };
        let error = qualify_parity_identity_once(&invalid, bad_credentials, two_stage_call())
            .err()
            .unwrap();
        assert_eq!(
            (error.stage, error.failure),
            (Stage::Parity, StageFailure::InvalidRequest)
        );
    }

    #[test]
    fn parity_failure_or_disconnect_sends_zero_identity_requests() {
        for (behavior, failure) in [
            (
                TwoStageBehavior::ParityRefusal,
                StageFailure::DeviceCode(406),
            ),
            (
                TwoStageBehavior::ParityMalformed,
                StageFailure::InvalidFrame,
            ),
            (TwoStageBehavior::ParityWrongId, StageFailure::InvalidFrame),
            (TwoStageBehavior::ParityStall, StageFailure::Timeout),
            (
                TwoStageBehavior::ParityDisconnect,
                StageFailure::Disconnected,
            ),
        ] {
            let (endpoint, observed, server) = spawn_two_stage_server(behavior, false);
            let error = match exchange_parity_identity_local(
                &endpoint,
                fake_credentials(),
                two_stage_call(),
            ) {
                Ok(_) => panic!("unexpected success"),
                Err(error) => error,
            };
            assert_eq!((error.stage, error.failure), (Stage::Parity, failure));
            assert!(!format!("{error:?}").contains("canary"));
            if matches!(behavior, TwoStageBehavior::ParityRefusal) {
                assert_eq!(error.parity_reply().unwrap()["code"], 406);
                assert!(error.identity_reply().is_none());
            }
            observed.recv().unwrap();
            server.join().unwrap();
            assert!(observed.try_recv().is_err());
        }
    }

    #[test]
    fn identity_refusal_is_terminal_and_reports_identity_phase_only() {
        let (endpoint, observed, server) =
            spawn_two_stage_server(TwoStageBehavior::IdentityRefusal, false);
        let error =
            match exchange_parity_identity_local(&endpoint, fake_credentials(), two_stage_call()) {
                Ok(_) => panic!("identity refusal was accepted"),
                Err(error) => error,
            };
        assert_eq!(
            (error.stage, error.failure),
            (Stage::Identity, StageFailure::DeviceCode(-2))
        );
        assert_eq!(
            error.parity_reply().unwrap()["data"]["sessionToken"],
            "synthetic-session-canary"
        );
        assert_eq!(error.identity_reply().unwrap()["code"], -2);
        assert!(!format!("{error:?}").contains("synthetic identity refusal"));
        server.join().unwrap();
        assert_eq!(observed.try_iter().count(), 2);
    }

    #[test]
    fn same_id_event_does_not_advance_and_duplicate_parity_cannot_complete_identity() {
        let (endpoint, observed, server) =
            spawn_two_stage_server(TwoStageBehavior::ParityEventThenSuccess, false);
        assert!(
            exchange_parity_identity_local(&endpoint, fake_credentials(), two_stage_call()).is_ok()
        );
        server.join().unwrap();
        assert_eq!(observed.try_iter().count(), 2);

        let (endpoint, observed, server) =
            spawn_two_stage_server(TwoStageBehavior::ParityDuplicateAfterIdentity, false);
        let error =
            match exchange_parity_identity_local(&endpoint, fake_credentials(), two_stage_call()) {
                Ok(_) => panic!("duplicate parity completed identity"),
                Err(error) => error,
            };
        assert_eq!(
            (error.stage, error.failure),
            (Stage::Identity, StageFailure::InvalidFrame)
        );
        server.join().unwrap();
        assert_eq!(observed.try_iter().count(), 2);
    }

    #[test]
    fn stages_share_event_budget_and_overall_deadline() {
        let (endpoint, observed, server) =
            spawn_two_stage_server(TwoStageBehavior::SharedEventLimit, false);
        let error =
            match exchange_parity_identity_local(&endpoint, fake_credentials(), two_stage_call()) {
                Ok(_) => panic!("events exceeded shared budget"),
                Err(error) => error,
            };
        assert_eq!(
            (error.stage, error.failure),
            (Stage::Identity, StageFailure::TooManyUnsolicitedMessages)
        );
        server.join().unwrap();
        assert_eq!(observed.try_iter().count(), 2);

        let (endpoint, observed, server) =
            spawn_two_stage_server(TwoStageBehavior::IdentityDrip, false);
        let mut bounded = two_stage_call();
        bounded.io_timeout = Duration::from_millis(100);
        bounded.overall_timeout = Duration::from_millis(250);
        let started = Instant::now();
        let error = match exchange_parity_identity_local(&endpoint, fake_credentials(), bounded) {
            Ok(_) => panic!("drip escaped deadline"),
            Err(error) => error,
        };
        assert_eq!(
            (error.stage, error.failure),
            (Stage::Identity, StageFailure::Timeout)
        );
        assert!(started.elapsed() < Duration::from_millis(600));
        server.join().unwrap();
        assert_eq!(observed.try_iter().count(), 2);
    }

    #[test]
    fn two_stage_preflight_and_tls_failures_send_no_application_request() {
        let (mut endpoint, observed, server) =
            spawn_two_stage_server(TwoStageBehavior::Success, false);
        endpoint.leaf_sha256[0] ^= 1;
        let error =
            match exchange_parity_identity_local(&endpoint, fake_credentials(), two_stage_call()) {
                Ok(_) => panic!("wrong pin accepted"),
                Err(error) => error,
            };
        assert_eq!(error.stage, Stage::Parity);
        server.join().unwrap();
        assert!(observed.try_recv().is_err());

        let (endpoint, observed, server) = spawn_two_stage_server(TwoStageBehavior::Success, true);
        assert!(
            exchange_parity_identity_local(&endpoint, fake_credentials(), two_stage_call())
                .is_err()
        );
        server.join().unwrap();
        assert!(observed.try_recv().is_err());

        let mut nonlocal = self::endpoint("192.0.2.1:28900".parse().unwrap());
        let mut call = two_stage_call();
        assert_eq!(
            exchange_parity_identity_local(&nonlocal, fake_credentials(), call)
                .err()
                .map(|e| (e.stage, e.failure)),
            Some((Stage::Parity, StageFailure::InvalidConfiguration))
        );
        nonlocal.address = "127.0.0.1:1".parse().unwrap();
        call.identity_transaction_id = call.parity_transaction_id;
        assert_eq!(
            exchange_parity_identity_local(&nonlocal, fake_credentials(), call)
                .err()
                .map(|e| (e.stage, e.failure)),
            Some((Stage::Parity, StageFailure::InvalidConfiguration))
        );
        call.identity_transaction_id = 8;
        call.overall_timeout = Duration::from_secs(9);
        assert_eq!(
            exchange_parity_identity_local(&nonlocal, fake_credentials(), call)
                .err()
                .map(|e| (e.stage, e.failure)),
            Some((Stage::Parity, StageFailure::InvalidConfiguration))
        );
        call.overall_timeout = Duration::from_millis(700);
        call.identity_transaction_id = 65_501;
        assert_eq!(
            exchange_parity_identity_local(&nonlocal, fake_credentials(), call)
                .err()
                .map(|e| (e.stage, e.failure)),
            Some((Stage::Identity, StageFailure::InvalidRequest))
        );
    }

    #[test]
    fn pinned_tls_sends_one_identity_request_with_explicit_headers() {
        let (endpoint, observed, server) = spawn_server(Behavior::Reply);
        let response = exchange_identity_local(&endpoint, call()).unwrap();
        assert_eq!(response.data["deviceName"], "fixture");
        let (uri, origin, request) = observed.recv().unwrap();
        assert_eq!(
            uri,
            "/websocket?function=instruction&id=session%20%2B%2F%CE%A9"
        );
        assert_eq!(origin, "atomm:");
        assert_eq!(&request[..3], &[0xBA, 0xBE, 0x00]);
        assert!(String::from_utf8_lossy(&request[10..]).contains("/v1/device/machineInfo"));
        server.join().unwrap();
    }

    #[test]
    fn qualification_uses_same_fixed_identity_encoder_on_loopback_fixture() {
        let (local, observed, server) = spawn_server(Behavior::Reply);
        let qualification = qualification_endpoint(local.address);
        let response = qualify_identity_once(&qualification, call()).unwrap();
        assert_eq!(response.data["deviceName"], "fixture");
        let (uri, origin, request) = observed.recv().unwrap();
        assert_eq!(
            uri,
            "/websocket?function=instruction&id=550e8400-e29b-41d4-a716-446655440000"
        );
        assert_eq!(origin, "atomm://renderer");
        let (expected, _) =
            identity::start_identity(call().timestamp_ms, call().transaction_id).unwrap();
        assert_eq!(request, expected);
        server.join().unwrap();
    }

    #[test]
    fn nonlocal_qualification_configuration_validates_without_io() {
        let mut qualification = qualification_endpoint("192.0.2.1:28900".parse().unwrap());
        let shared = IdentityEndpoint {
            address: qualification.address,
            server_name: qualification.address.ip().to_string(),
            session_id: qualification.session_id.clone(),
            origin: qualification.origin.clone(),
            leaf_sha256: qualification.leaf_sha256,
        };
        assert!(validate(&shared, call(), EndpointScope::ExplicitQualification).is_ok());
        assert!(matches!(
            validate(&shared, call(), EndpointScope::LoopbackOnly),
            Err(TransportError::InvalidConfiguration(_))
        ));

        qualification.session_id = "not-a-uuid".into();
        assert!(matches!(
            qualify_identity_once(&qualification, call()),
            Err(TransportError::InvalidConfiguration(
                "qualification session ID must be UUIDv4"
            ))
        ));
        qualification.session_id = "550e8400-e29b-41d4-a716-446655440000".into();
        qualification.origin = "wrong".into();
        assert!(matches!(
            qualify_identity_once(&qualification, call()),
            Err(TransportError::InvalidConfiguration(
                "qualification Origin must be atomm://renderer"
            ))
        ));
        qualification.origin = "atomm://renderer".into();
        qualification.leaf_sha256 = [0; 32];
        assert!(matches!(
            qualify_identity_once(&qualification, call()),
            Err(TransportError::InvalidConfiguration(
                "qualification certificate pin must be nonzero"
            ))
        ));
        qualification.leaf_sha256 = Sha256::digest(CERT).into();
        let mut too_long = call();
        too_long.overall_timeout = Duration::from_secs(9);
        assert!(matches!(
            qualify_identity_once(&qualification, too_long),
            Err(TransportError::InvalidConfiguration(
                "qualification timeout exceeds 8 seconds"
            ))
        ));
    }

    #[test]
    fn wrong_pin_rejects_before_websocket_request() {
        let (mut endpoint, observed, server) = spawn_server(Behavior::Reply);
        endpoint.leaf_sha256[0] ^= 1;
        assert!(exchange_identity_local(&endpoint, call()).is_err());
        assert!(observed.recv_timeout(Duration::from_millis(50)).is_err());
        server.join().unwrap();
    }

    #[test]
    fn matching_cert_with_wrong_private_key_fails_tls12_proof_of_key() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = endpoint(listener.local_addr().unwrap());
        let server = thread::spawn(move || {
            let (tcp, _) = listener.accept().unwrap();
            tcp.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            tcp.set_write_timeout(Some(Duration::from_secs(2))).unwrap();
            let mut conn = rustls::ServerConnection::new(server_config(true)).unwrap();
            let mut tcp = tcp;
            while conn.is_handshaking() {
                if conn.complete_io(&mut tcp).is_err() {
                    break;
                }
            }
        });
        let error = exchange_identity_local(&endpoint, call()).unwrap_err();
        assert!(
            matches!(error, TransportError::Io(ref io) if io.to_string().contains("BadSignature")),
            "{error:?}"
        );
        server.join().unwrap();
    }

    #[test]
    fn unsolicited_event_precedes_matching_reply() {
        let (endpoint, observed, server) = spawn_server(Behavior::EventThenReply);
        let response = exchange_identity_local(&endpoint, call()).unwrap();
        assert_eq!(response.code, 0);
        observed.recv().unwrap();
        server.join().unwrap();
    }

    #[test]
    fn rejects_text_oversize_and_invalid_binary() {
        for behavior in [Behavior::Text, Behavior::Oversize, Behavior::InvalidBinary] {
            let (endpoint, observed, server) = spawn_server(behavior);
            let error = exchange_identity_local(&endpoint, call()).unwrap_err();
            match behavior {
                Behavior::Text => assert!(matches!(error, TransportError::WrongMessageType)),
                Behavior::Oversize => assert!(matches!(error, TransportError::OversizedMessage)),
                Behavior::InvalidBinary => assert!(matches!(
                    error,
                    TransportError::InvalidIdentityFrame(ReceiveClassification::InvalidEnvelope)
                )),
                _ => unreachable!(),
            }
            observed.recv().unwrap();
            server.join().unwrap();
        }
    }

    #[test]
    fn timeout_and_disconnect_end_one_shot_exchange() {
        for behavior in [Behavior::Stall, Behavior::Disconnect] {
            let (endpoint, observed, server) = spawn_server(behavior);
            let error = exchange_identity_local(&endpoint, call()).unwrap_err();
            match behavior {
                Behavior::Stall => assert!(matches!(error, TransportError::Timeout)),
                Behavior::Disconnect => assert!(matches!(error, TransportError::Disconnected)),
                _ => unreachable!(),
            }
            observed.recv().unwrap();
            server.join().unwrap();
            assert!(
                observed.try_recv().is_err(),
                "transport retried after disconnect"
            );
        }
    }

    #[test]
    fn continuous_drip_cannot_extend_overall_deadline() {
        let (endpoint, observed, server) = spawn_server(Behavior::Drip);
        let mut bounded = call();
        bounded.io_timeout = Duration::from_millis(100);
        bounded.overall_timeout = Duration::from_millis(250);
        let started = Instant::now();
        assert!(matches!(
            exchange_identity_local(&endpoint, bounded),
            Err(TransportError::Timeout)
        ));
        assert!(started.elapsed() < Duration::from_millis(600));
        observed.recv().unwrap();
        server.join().unwrap();
    }

    #[test]
    fn unsolicited_event_limit_stops_exchange() {
        let (endpoint, observed, server) = spawn_server(Behavior::ManyEvents);
        assert!(matches!(
            exchange_identity_local(&endpoint, call()),
            Err(TransportError::TooManyUnsolicitedMessages)
        ));
        observed.recv().unwrap();
        server.join().unwrap();
    }

    #[test]
    fn no_nonlocal_or_invalid_request_can_open_socket() {
        let mut endpoint = endpoint("192.0.2.1:443".parse().unwrap());
        assert!(matches!(
            exchange_identity_local(&endpoint, call()),
            Err(TransportError::InvalidConfiguration(_))
        ));
        endpoint.address = "127.0.0.1:1".parse().unwrap();
        endpoint.origin = "bad\norigin".into();
        assert!(matches!(
            exchange_identity_local(&endpoint, call()),
            Err(TransportError::InvalidConfiguration("invalid Origin"))
        ));
        endpoint.origin = "atomm:".into();
        endpoint.server_name = "bad name".into();
        assert!(matches!(
            exchange_identity_local(&endpoint, call()),
            Err(TransportError::InvalidConfiguration(
                "invalid TLS server name"
            ))
        ));
        endpoint.server_name = "localhost".into();
        let mut invalid = call();
        invalid.transaction_id = 65_501;
        assert!(matches!(
            exchange_identity_local(&endpoint, invalid),
            Err(TransportError::Start(StartError::TransactionIdOutOfRange))
        ));
    }
    pub fn guest_expected() -> ExpectedIdentity {
        ExpectedIdentity {
            machine_type: "M1 Ultra".into(),
            laser_power: 20.0,
            firmware: Some("test-v1".into()),
        }
    }
    fn guest_data() -> serde_json::Value {
        serde_json::json!({"machineType":"M1 Ultra","laserPower":20.0,"firmware":{"package_version":"test-v1"}})
    }
    fn guest_credentials() -> Credentials<'static> {
        Credentials {
            user_id: "mk-guest",
            user_key: "bWFrZWJsb2NrLXh0b29s",
            timezone: "Europe/London",
            token: "",
        }
    }
    fn spawn_guest_server(
        mut identities: std::collections::VecDeque<serde_json::Value>,
        parity_code: i64,
    ) -> (
        QualificationEndpoint,
        mpsc::Receiver<serde_json::Value>,
        thread::JoinHandle<()>,
    ) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (tx, rx) = mpsc::channel();
        let handle = thread::spawn(move || {
            let (tcp, _) = listener.accept().unwrap();
            tcp.set_read_timeout(Some(Duration::from_millis(500)))
                .unwrap();
            tcp.set_write_timeout(Some(Duration::from_millis(500)))
                .unwrap();
            let conn = rustls::ServerConnection::new(server_config(false)).unwrap();
            let Ok(mut ws) = tungstenite::accept(StreamOwned::new(conn, tcp)) else {
                return;
            };
            for _ in 0..8 {
                let Ok(Message::Binary(bytes)) = ws.read() else {
                    return;
                };
                let request: serde_json::Value = serde_json::from_slice(&bytes[10..]).unwrap();
                let url = request["url"].as_str().unwrap();
                let (code, data) = match url {
                    "/v1/user/parity" => (parity_code, serde_json::json!({})),
                    "/v1/device/machineInfo" => {
                        (0, identities.pop_front().unwrap_or(serde_json::json!({})))
                    }
                    "/v1/device/runtime-infos" => (
                        0,
                        serde_json::json!({"curMode":{"mode":"P_IDLE","subMode":""},"cpuTemp":36}),
                    ),
                    other => panic!("unexpected synthetic route {other}"),
                };
                let response=frame(serde_json::to_string(&serde_json::json!({"type":"response","transactionId":request["transactionId"],"code":code,"message":"ok","data":data})).unwrap().as_bytes());
                tx.send(request).unwrap();
                if ws.send(Message::binary(response)).is_err() {
                    return;
                }
            }
            panic!("unexpected synthetic request count");
        });
        (qualification_endpoint(address), rx, handle)
    }
    #[test]
    fn guest_one_shot_identity_gate_prevents_runtime_and_has_no_fallback() {
        for invalid in [
            serde_json::json!({}),
            serde_json::json!({"machineType":"M1 Ultra","laserPower":10.0}),
            serde_json::json!({"machineType":"M1 Ultra","laserPower":20.0,"firmware":"wrong"}),
        ] {
            let (endpoint, rx, server) = spawn_guest_server([invalid].into(), 0);
            let error = qualify_runtime_once_expected(
                &endpoint,
                guest_credentials(),
                runtime_call(),
                Some(&guest_expected()),
            )
            .err()
            .unwrap();
            assert_eq!(error.phase, RuntimePhase::Identity);
            assert_eq!(error.failure, StageFailure::IdentityMismatch);
            server.join().unwrap();
            let requests: Vec<_> = rx.try_iter().collect();
            assert_eq!(requests.len(), 2);
            assert_eq!(requests[0]["data"]["userID"], "mk-guest");
            assert_eq!(requests[0]["data"]["userKey"], "bWFrZWJsb2NrLXh0b29s");
            assert_eq!(requests[0]["data"]["token"], "");
            assert_eq!(requests[1]["url"], "/v1/device/machineInfo");
            assert!(!format!("{error:?}").contains("wrong"));
        }
        let (endpoint, rx, server) = spawn_guest_server([guest_data()].into(), 406);
        let error = qualify_parity_identity_once_expected(
            &endpoint,
            guest_credentials(),
            two_stage_call(),
            Some(&guest_expected()),
        )
        .err()
        .unwrap();
        assert_eq!(error.failure, StageFailure::DeviceCode(406));
        server.join().unwrap();
        assert_eq!(rx.try_iter().count(), 1);
    }
    #[test]
    fn guest_matching_runtime_uses_exact_fixed_sequence() {
        let (endpoint, rx, server) = spawn_guest_server([guest_data()].into(), 0);
        qualify_runtime_once_expected(
            &endpoint,
            guest_credentials(),
            runtime_call(),
            Some(&guest_expected()),
        )
        .unwrap();
        server.join().unwrap();
        let requests: Vec<_> = rx.try_iter().collect();
        assert_eq!(
            requests
                .iter()
                .map(|r| r["url"].as_str().unwrap())
                .collect::<Vec<_>>(),
            [
                "/v1/user/parity",
                "/v1/device/machineInfo",
                "/v1/device/runtime-infos"
            ]
        );
    }
    #[test]
    fn guest_retained_gate_applies_to_admission_and_both_manual_reads() {
        let (endpoint, rx, server) = spawn_guest_server([serde_json::json!({})].into(), 0);
        let error = connect_retained_expected(
            &endpoint,
            guest_credentials(),
            retained_call(),
            Instant::now(),
            &ConnectionInterrupt::new(),
            Some(&guest_expected()),
        )
        .err()
        .unwrap();
        assert_eq!(error.failure, StageFailure::IdentityMismatch);
        server.join().unwrap();
        assert_eq!(rx.try_iter().count(), 2);
        for runtime in [false, true] {
            let (endpoint, rx, server) = spawn_guest_server(
                [
                    guest_data(),
                    serde_json::json!({"machineType":"other","laserPower":20}),
                ]
                .into(),
                0,
            );
            let (mut session, _) = connect_retained_expected(
                &endpoint,
                guest_credentials(),
                retained_call(),
                Instant::now(),
                &ConnectionInterrupt::new(),
                Some(&guest_expected()),
            )
            .unwrap();
            let error = if runtime {
                session
                    .read_runtime(1_700_000_000_100, Instant::now())
                    .unwrap_err()
            } else {
                session
                    .read_identity(1_700_000_000_100, Instant::now())
                    .unwrap_err()
            };
            assert_eq!(error.phase, RuntimePhase::Identity);
            assert_eq!(error.failure, StageFailure::IdentityMismatch);
            drop(session);
            server.join().unwrap();
            let requests: Vec<_> = rx.try_iter().collect();
            assert_eq!(requests.len(), 3);
            assert_eq!(requests[2]["url"], "/v1/device/machineInfo");
            assert_eq!(
                requests
                    .iter()
                    .map(|r| r["transactionId"].as_u64().unwrap())
                    .collect::<Vec<_>>(),
                [1, 2, 3]
            );
        }
    }
    #[test]
    fn guest_invalid_expectation_fails_preflight_without_connecting() {
        let endpoint = qualification_endpoint("127.0.0.1:9".parse().unwrap());
        let mut expected = guest_expected();
        expected.laser_power = f64::NAN;
        let err = qualify_runtime_once_expected(
            &endpoint,
            guest_credentials(),
            runtime_call(),
            Some(&expected),
        )
        .err()
        .unwrap();
        assert_eq!(err.phase, RuntimePhase::Identity);
        assert_eq!(err.failure, StageFailure::InvalidConfiguration);
        let err = connect_retained_expected(
            &endpoint,
            guest_credentials(),
            retained_call(),
            Instant::now(),
            &ConnectionInterrupt::new(),
            Some(&expected),
        )
        .err()
        .unwrap();
        assert_eq!(err.stage, Stage::Identity);
        assert_eq!(err.failure, StageFailure::InvalidConfiguration);
    }
    /// Test-only constructor uses the real pending exchange correlation/codec.
    pub fn placement_success_from_replies_for_test(
        replies: [serde_json::Value; 5],
    ) -> PlacementSuccess {
        use crate::placement_reads::{PlacementRead, start_placement_read};
        let id = |reply: &serde_json::Value| reply["transactionId"].as_u64().unwrap();
        let mut pending = identity::start_identity(1_700_000_000_000, id(&replies[0]))
            .unwrap()
            .1;
        let identity = pending
            .receive(&frame(replies[0].to_string().as_bytes()))
            .response
            .unwrap();
        assert_eq!(identity.code, 0);
        let reads = [
            PlacementRead::InstalledHead,
            PlacementRead::AbsoluteHeadPosition,
            PlacementRead::LaserPointOne,
            PlacementRead::LaserPointTwo,
        ];
        let reads = std::array::from_fn(|index| {
            let reply = &replies[index + 1];
            let mut pending = start_placement_read(reads[index], 1_700_000_000_000, id(reply))
                .unwrap()
                .1;
            let response = pending
                .receive(&frame(reply.to_string().as_bytes()))
                .response
                .unwrap();
            assert_eq!(response.code(), 0);
            Some(response)
        });
        PlacementSuccess {
            evidence: PlacementEvidence {
                identity: Some(identity),
                reads,
            },
        }
    }
    pub fn retained_bundle_peer_for_test(
        fail_second_point: bool,
    ) -> (
        QualificationEndpoint,
        mpsc::Receiver<serde_json::Value>,
        thread::JoinHandle<()>,
    ) {
        spawn_placement_server(if fail_second_point {
            PlacementFault::OwnerBundleFailure
        } else {
            PlacementFault::OwnerBundle
        })
    }
    #[derive(Clone, Copy)]
    pub enum PlacementFault {
        None,
        OwnerBundle,
        OwnerBundleFailure,
        Code(u64),
        Malformed(u64),
        Mismatch,
        Events,
        Stall(u64),
        Disconnect(u64),
        BadCrc(u64),
        Text(u64),
        Oversize(u64),
        ForeignIdentity,
        WrongProfile,
        TruncatedIdentity,
    }
    pub fn spawn_placement_server(
        fault: PlacementFault,
    ) -> (
        QualificationEndpoint,
        mpsc::Receiver<serde_json::Value>,
        thread::JoinHandle<()>,
    ) {
        use serde_json::{Value, json};
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = qualification_endpoint(listener.local_addr().unwrap());
        let (tx, rx) = mpsc::channel();
        let server = thread::spawn(move || {
            let (tcp, _) = listener.accept().unwrap();
            tcp.set_read_timeout(Some(Duration::from_millis(400)))
                .unwrap();
            tcp.set_write_timeout(Some(Duration::from_secs(2))).unwrap();
            let conn = rustls::ServerConnection::new(server_config(false)).unwrap();
            let Ok(mut ws) = tungstenite::accept(StreamOwned::new(conn, tcp)) else {
                return;
            };
            for _ in 0..(if matches!(
                fault,
                PlacementFault::OwnerBundle | PlacementFault::OwnerBundleFailure
            ) {
                20
            } else {
                9
            }) {
                let Ok(Message::Binary(bytes)) = ws.read() else {
                    break;
                };
                let request: Value = serde_json::from_slice(&bytes[10..]).unwrap();
                let id = request["transactionId"].as_u64().unwrap();
                let route = request["url"].as_str().unwrap().to_owned();
                tx.send(request.clone()).unwrap();
                let owner_bundle = matches!(
                    fault,
                    PlacementFault::OwnerBundle | PlacementFault::OwnerBundleFailure
                );
                let data = if owner_bundle && route == "/v1/device/runtime-infos" {
                    json!({"curMode":{"mode":"P_IDLE","subMode":""},"cpuTemp":36})
                } else if owner_bundle && route == "/v1/peripheral/param" {
                    // Select by actual route/params, never the historical IDs.
                    match request["params"]["type"].as_str().unwrap() {
                        "workhead_ID" => {
                            json!({"driving":3,"drived":41,"drivingLock":1,"drivingError":0,"private":"raw-canary"})
                        }
                        "position" => json!({"X":10.0,"Y":20.0,"Z":1.0}),
                        "crossred_Offset" if request["data"]["offset"] == "1" => {
                            json!({"value":"X1 Y2 Z5"})
                        }
                        "crossred_Offset" => json!({"value":"X3 Y4 Z15"}),
                        _ => panic!("unexpected retained placement getter"),
                    }
                } else if route == "/v1/device/machineInfo" {
                    guest_data()
                } else if route == "/v1/user/parity" {
                    json!({"sessionToken":""})
                } else if id == 4 {
                    json!({"driving":1,"drived":2,"drivingLock":0,"drivingError":0,"private":"raw-canary"})
                } else if id == 5 {
                    json!({"X":1.0,"Y":2.0,"Z":3.0})
                } else {
                    json!({"value":"X1 Y2 Z3"})
                };
                if id == 3 && matches!(fault, PlacementFault::Mismatch) {
                    let response = json!({"type":"response","transactionId":id,"code":0,
                        "message":"secret-message-canary","data":{"machineType":"other","laserPower":20.0}});
                    let _ = ws.send(Message::binary(frame(response.to_string().as_bytes())));
                    continue;
                }
                if id == 3 && matches!(fault, PlacementFault::Events) {
                    for _ in 0..20 {
                        let _ = ws.send(Message::binary(frame(br#"{"type":"event"}"#)));
                    }
                }
                if id == 3 && matches!(fault, PlacementFault::ForeignIdentity) {
                    let _ = ws.send(Message::binary(frame(
                        br#"{"type":"response","transactionId":99,"data":null}"#,
                    )));
                }
                if id == 3
                    && matches!(
                        fault,
                        PlacementFault::WrongProfile | PlacementFault::TruncatedIdentity
                    )
                {
                    let mut bytes = frame(br#"{"type":"response","transactionId":3,"code":0,"message":"ok","data":{}}"#);
                    if matches!(fault, PlacementFault::WrongProfile) {
                        bytes[5] = 5;
                        let crc = crate::checksum::crc16_arc(&bytes[..8]);
                        bytes[8..10].copy_from_slice(&crc.to_be_bytes());
                    } else {
                        bytes.pop();
                    }
                    let _ = ws.send(Message::binary(bytes));
                    continue;
                }
                if id == 6 && matches!(fault, PlacementFault::Events) {
                    for _ in 0..13 {
                        if ws
                            .send(Message::binary(frame(br#"{"type":"event"}"#)))
                            .is_err()
                        {
                            break;
                        }
                    }
                    continue;
                }
                if matches!(fault, PlacementFault::Stall(target) if target == id) {
                    while ws.read().is_ok() {}
                    break;
                }
                if matches!(fault, PlacementFault::Malformed(target) if target == id) {
                    let _ = ws.send(Message::binary(vec![1, 2, 3]));
                    continue;
                }
                if matches!(fault, PlacementFault::Disconnect(target) if target == id) {
                    let _ = ws.get_mut().sock.shutdown(Shutdown::Both);
                    break;
                }
                if matches!(fault, PlacementFault::Text(target) if target == id) {
                    let _ = ws.send(Message::text("private-message-canary"));
                    continue;
                }
                if matches!(fault, PlacementFault::Oversize(target) if target == id) {
                    let _ = ws.send(Message::binary(vec![0u8; MAX_BINARY_PAYLOAD + 1]));
                    continue;
                }
                if matches!(fault, PlacementFault::BadCrc(target) if target == id) {
                    let mut packet = frame(br#"{"type":"response","transactionId":4,"code":0,"message":"private-message-canary","data":{}}"#);
                    packet[6] ^= 0xff;
                    let _ = ws.send(Message::binary(packet));
                    continue;
                }
                let code = if matches!(fault, PlacementFault::Code(target) if target == id)
                    || (matches!(fault, PlacementFault::OwnerBundleFailure)
                        && request["data"]["offset"] == "2")
                {
                    406
                } else {
                    0
                };
                if id >= 4 {
                    let _ = ws.send(Message::binary(frame(
                        br#"{"type":"event","transactionId":4}"#,
                    )));
                    if id > 4 {
                        let duplicate = json!({"type":"response","transactionId":id-1,"code":0,"message":"duplicate","data":{}});
                        let _ = ws.send(Message::binary(frame(duplicate.to_string().as_bytes())));
                    }
                }
                let response = json!({"type":"response","transactionId":id,"code":code,
                    "message":"secret-message-canary","data":data});
                if ws
                    .send(Message::binary(frame(response.to_string().as_bytes())))
                    .is_err()
                {
                    break;
                }
                if code != 0 {
                    break;
                }
            }
            listener.set_nonblocking(true).unwrap();
            assert_eq!(
                listener.accept().err().unwrap().kind(),
                io::ErrorKind::WouldBlock
            );
        });
        (endpoint, rx, server)
    }
    pub fn admit_placement(
        endpoint: &QualificationEndpoint,
        expected: Option<&ExpectedIdentity>,
    ) -> RetainedInstructionSession {
        connect_retained_expected(
            endpoint,
            guest_credentials(),
            retained_call(),
            Instant::now(),
            &ConnectionInterrupt::new(),
            expected,
        )
        .unwrap()
        .0
    }

    #[test]
    fn placement_success_exact_fixed_trace_and_retained_followup() {
        use serde_json::json;
        let (endpoint, rx, server) = spawn_placement_server(PlacementFault::None);
        let mut owner = admit_placement(&endpoint, Some(&guest_expected()));
        let result = owner
            .read_placement(1_700_000_000_100, Instant::now())
            .unwrap();
        assert_eq!(
            result
                .evidence()
                .read(PlacementPhase::InstalledHead)
                .unwrap()
                .successful_reply()
                .unwrap()["data"]["private"],
            "raw-canary"
        );
        assert!(!format!("{result:?}").contains("raw-canary"));
        owner
            .read_identity(1_700_000_000_105, Instant::now())
            .unwrap();
        drop(owner);
        server.join().unwrap();
        let requests: Vec<_> = rx.try_iter().collect();
        assert_eq!(requests.len(), 8);
        for (index, r) in requests.iter().enumerate() {
            assert_eq!(r["transactionId"], index + 1);
        }
        assert_eq!(requests[2]["url"], "/v1/device/machineInfo");
        for r in &requests[3..7] {
            assert_eq!(r["method"], "GET");
            assert_eq!(r["url"], "/v1/peripheral/param");
            assert!(r.get("type").is_none());
        }
        assert_eq!(requests[3]["params"], json!({"type":"workhead_ID"}));
        assert_eq!(requests[3]["data"], json!({"action":"get"}));
        assert_eq!(requests[4]["params"], json!({"type":"position"}));
        assert_eq!(
            requests[4]["data"],
            json!({"aix":"all","datatype":"absolute"})
        );
        for (offset, r) in [("1", &requests[5]), ("2", &requests[6])] {
            assert_eq!(r["params"], json!({"type":"crossred_Offset"}));
            assert_eq!(
                r["data"],
                json!({"action":"get","offset":offset,"type":"drivingLaser"})
            );
        }
        for (i, r) in requests[2..7].iter().enumerate() {
            assert_eq!(r["timestamp"], 1_700_000_000_100u64 + i as u64);
        }
        assert_eq!(requests[7]["url"], "/v1/device/machineInfo");
    }
    #[test]
    fn placement_failure_prefix_partial_evidence_and_terminal_owner() {
        for target in 4..=7 {
            for fault in [
                PlacementFault::Code(target),
                PlacementFault::Malformed(target),
            ] {
                let (endpoint, rx, server) = spawn_placement_server(fault);
                let mut owner = admit_placement(&endpoint, Some(&guest_expected()));
                let error = owner
                    .read_placement(1_700_000_000_100, Instant::now())
                    .unwrap_err();
                assert_eq!(
                    error.failure,
                    if matches!(fault, PlacementFault::Code(_)) {
                        StageFailure::DeviceCode(406)
                    } else {
                        StageFailure::InvalidFrame
                    }
                );
                assert!(!format!("{error:?}").contains("secret-message-canary"));
                assert!(error.partial_evidence().identity().is_some());
                assert_eq!(
                    error
                        .partial_evidence()
                        .reads
                        .iter()
                        .filter(|r| r.is_some())
                        .count(),
                    (target - 4) as usize
                );
                assert!(
                    owner
                        .read_identity(1_700_000_000_200, Instant::now())
                        .is_err()
                );
                drop(owner);
                server.join().unwrap();
                assert_eq!(rx.try_iter().count(), target as usize);
            }
        }
    }
    #[test]
    fn placement_missing_expected_mismatch_event_budget_and_preflight() {
        let (endpoint, rx, server) = spawn_placement_server(PlacementFault::None);
        let mut owner = admit_placement(&endpoint, None);
        let error = owner
            .read_placement(1_700_000_000_100, Instant::now())
            .unwrap_err();
        assert_eq!(error.failure, StageFailure::InvalidConfiguration);
        drop(owner);
        server.join().unwrap();
        assert_eq!(rx.try_iter().count(), 2);
        for (fault, failure, count) in [
            (PlacementFault::Mismatch, StageFailure::IdentityMismatch, 3),
            (
                PlacementFault::Events,
                StageFailure::TooManyUnsolicitedMessages,
                6,
            ),
        ] {
            let (endpoint, rx, server) = spawn_placement_server(fault);
            let mut owner = admit_placement(&endpoint, Some(&guest_expected()));
            let error = owner
                .read_placement(1_700_000_000_100, Instant::now())
                .unwrap_err();
            assert_eq!(error.failure, failure);
            drop(owner);
            server.join().unwrap();
            assert_eq!(rx.try_iter().count(), count);
        }
        {
            let (endpoint, rx, server) = spawn_placement_server(PlacementFault::None);
            let mut owner = admit_placement(&endpoint, Some(&guest_expected()));
            owner.next_wire_id = 3;
            assert_eq!(
                owner
                    .read_placement(u64::MAX, Instant::now())
                    .unwrap_err()
                    .failure,
                StageFailure::InvalidRequest
            );
            drop(owner);
            server.join().unwrap();
            assert_eq!(rx.try_iter().count(), 2);
        }
    }

    #[test]
    fn placement_shared_deadline_cancel_and_expired_acceptance_stop_later_sends() {
        let (endpoint, rx, server) = spawn_placement_server(PlacementFault::Stall(4));
        let mut owner = admit_placement(&endpoint, Some(&guest_expected()));
        let accepted = Instant::now() - Duration::from_millis(7_800);
        let began = Instant::now();
        let error = owner
            .read_placement(1_700_000_000_100, accepted)
            .unwrap_err();
        assert_eq!(error.phase, PlacementPhase::InstalledHead);
        assert!(matches!(
            error.failure,
            StageFailure::Timeout | StageFailure::Disconnected
        ));
        assert!(began.elapsed() < Duration::from_millis(900));
        drop(owner);
        server.join().unwrap();
        assert_eq!(rx.try_iter().count(), 4);

        let (endpoint, rx, server) = spawn_placement_server(PlacementFault::Stall(4));
        let mut owner = admit_placement(&endpoint, Some(&guest_expected()));
        let interrupt = owner.interrupt.clone();
        let cancel = thread::spawn(move || {
            thread::sleep(Duration::from_millis(50));
            interrupt.cancel();
        });
        let error = owner
            .read_placement(1_700_000_000_100, Instant::now())
            .unwrap_err();
        assert_eq!(error.phase, PlacementPhase::InstalledHead);
        assert_eq!(error.failure, StageFailure::Cancelled);
        cancel.join().unwrap();
        drop(owner);
        server.join().unwrap();
        assert_eq!(rx.try_iter().count(), 4);

        let (endpoint, rx, server) = spawn_placement_server(PlacementFault::None);
        let mut owner = admit_placement(&endpoint, Some(&guest_expected()));
        assert_eq!(
            owner
                .read_placement(1_700_000_000_100, Instant::now() - Duration::from_secs(9))
                .unwrap_err()
                .failure,
            StageFailure::Timeout
        );
        drop(owner);
        server.join().unwrap();
        assert_eq!(rx.try_iter().count(), 2);
    }
    #[test]
    fn placement_last_permitted_wire_id_is_65500() {
        let (endpoint, rx, server) = spawn_placement_server(PlacementFault::None);
        let mut owner = admit_placement(&endpoint, Some(&guest_expected()));
        owner.next_wire_id = 65_496;
        owner
            .read_placement(1_700_000_000_100, Instant::now())
            .unwrap();
        drop(owner);
        server.join().unwrap();
        let requests: Vec<_> = rx.try_iter().collect();
        assert_eq!(requests.len(), 7);
        assert_eq!(requests[2]["transactionId"], 65_496);
        assert_eq!(requests[6]["transactionId"], 65_500);
    }
    #[test]
    fn placement_terminal_owner_cannot_poll_or_open_file_socket() {
        let (endpoint, rx, server) = spawn_placement_server(PlacementFault::Code(4));
        let mut owner = admit_placement(&endpoint, Some(&guest_expected()));
        assert_eq!(
            owner
                .read_placement(1_700_000_000_100, Instant::now())
                .unwrap_err()
                .failure,
            StageFailure::DeviceCode(406)
        );
        assert_eq!(
            owner
                .poll_idle(Duration::from_millis(10))
                .unwrap_err()
                .failure,
            StageFailure::InvalidConfiguration
        );
        assert!(owner.into_file_pair(Instant::now()).is_err());
        server.join().unwrap();
        assert_eq!(rx.try_iter().count(), 4);
    }
    #[test]
    fn placement_wire_faults_retire_without_following_requests() {
        for (fault, expected) in [
            (PlacementFault::Disconnect(4), StageFailure::Disconnected),
            (PlacementFault::BadCrc(4), StageFailure::InvalidFrame),
            (PlacementFault::Text(4), StageFailure::WrongMessageType),
            (PlacementFault::Oversize(4), StageFailure::OversizedMessage),
        ] {
            let (endpoint, rx, server) = spawn_placement_server(fault);
            let mut owner = admit_placement(&endpoint, Some(&guest_expected()));
            let error = owner
                .read_placement(1_700_000_000_100, Instant::now())
                .unwrap_err();
            assert_eq!(error.phase, PlacementPhase::InstalledHead);
            assert_eq!(error.failure, expected);
            assert!(!format!("{error:?}").contains("private-message-canary"));
            drop(owner);
            server.join().unwrap();
            assert_eq!(rx.try_iter().count(), 4);
        }
    }

    #[derive(Clone, Copy)]
    enum SettingsFault {
        None,
        Code,
        Malformed,
        Stall,
    }
    fn spawn_settings_server(
        fault: SettingsFault,
    ) -> (
        QualificationEndpoint,
        mpsc::Receiver<serde_json::Value>,
        thread::JoinHandle<()>,
    ) {
        use serde_json::{Value, json};
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = qualification_endpoint(listener.local_addr().unwrap());
        let (tx, rx) = mpsc::channel();
        let server = thread::spawn(move || {
            let (tcp, _) = listener.accept().unwrap();
            tcp.set_read_timeout(Some(Duration::from_millis(400)))
                .unwrap();
            tcp.set_write_timeout(Some(Duration::from_secs(2))).unwrap();
            let conn = rustls::ServerConnection::new(server_config(false)).unwrap();
            let Ok(mut ws) = tungstenite::accept(StreamOwned::new(conn, tcp)) else {
                return;
            };
            for _ in 0..5 {
                let Ok(Message::Binary(bytes)) = ws.read() else {
                    break;
                };
                let request: Value = serde_json::from_slice(&bytes[10..]).unwrap();
                let id = request["transactionId"].as_u64().unwrap();
                tx.send(request).unwrap();
                if id == 4 && matches!(fault, SettingsFault::Stall) {
                    while ws.read().is_ok() {}
                    break;
                }
                if id == 4 && matches!(fault, SettingsFault::Malformed) {
                    let _ = ws.send(Message::binary(vec![1, 2, 3]));
                    break;
                }
                let mut data = if id == 1 {
                    json!({"sessionToken":""})
                } else if id == 4 {
                    json!({"airassistCut":4,"airassistGrave":1,"private":"raw"})
                } else if id == 5 {
                    json!({"state":"on"})
                } else {
                    guest_data()
                };
                if id == 3 {
                    data["firmware"]["accessories"] =
                        json!({"airassistV2_app":false,"airassist_app":true});
                }
                if id == 4 {
                    let unmatched = json!({"type":"response","transactionId":3,"code":0,"message":"late","data":{}});
                    let _ = ws.send(Message::binary(frame(unmatched.to_string().as_bytes())));
                }
                let code = if id == 4 && matches!(fault, SettingsFault::Code) {
                    406
                } else {
                    0
                };
                let response = json!({"type":"response","transactionId":id,"code":code,"message":"private-message","data":data});
                if ws
                    .send(Message::binary(frame(response.to_string().as_bytes())))
                    .is_err()
                {
                    break;
                }
                if code != 0 {
                    break;
                }
            }
            listener.set_nonblocking(true).unwrap();
            assert_eq!(
                listener.accept().err().unwrap().kind(),
                io::ErrorKind::WouldBlock
            );
        });
        (endpoint, rx, server)
    }
    #[test]
    fn accessory_settings_exact_sequence_projection_and_correlation() {
        use crate::accessory_settings::{AirAssistState, Observed};
        let (endpoint, rx, server) = spawn_settings_server(SettingsFault::None);
        let mut owner = admit_placement(&endpoint, Some(&guest_expected()));
        let result = owner
            .read_accessory_settings(1_700_000_000_100, Instant::now())
            .unwrap();
        let projected = result.evidence().projection().unwrap();
        assert_eq!(projected.state, Observed::Value(AirAssistState::On));
        assert_eq!(projected.cut_level, Observed::Value(4));
        assert_eq!(projected.score_level, Observed::Value(1));
        assert_eq!(projected.v2_app, Observed::Value(false));
        assert!(projected.complete_head_air_levels);
        drop(owner);
        server.join().unwrap();
        let requests: Vec<_> = rx.try_iter().collect();
        assert_eq!(requests.len(), 5);
        assert_eq!(
            requests[2],
            serde_json::json!({"method":"GET","url":"/v1/device/machineInfo","params":{},"data":{},"timestamp":1_700_000_000_100u64,"transactionId":3})
        );
        assert_eq!(
            requests[3],
            serde_json::json!({"method":"GET","url":"/v1/device/configs","params":{},"data":{"alias":"config","type":"user","kv":["airassistCut","airassistGrave"]},"timestamp":1_700_000_000_101u64,"transactionId":4})
        );
        assert_eq!(
            requests[4],
            serde_json::json!({"method":"GET","url":"/v1/peripheral/param","params":{"type":"airassist"},"data":{},"timestamp":1_700_000_000_102u64,"transactionId":5})
        );
    }
    #[test]
    fn accessory_settings_faults_and_preflight_send_no_later_requests() {
        for (fault, failure) in [
            (SettingsFault::Code, StageFailure::DeviceCode(406)),
            (SettingsFault::Malformed, StageFailure::InvalidFrame),
        ] {
            let (endpoint, rx, server) = spawn_settings_server(fault);
            let mut owner = admit_placement(&endpoint, Some(&guest_expected()));
            let error = owner
                .read_accessory_settings(1_700_000_000_100, Instant::now())
                .err()
                .unwrap();
            assert_eq!(error.phase, SettingsPhase::Configs);
            assert_eq!(error.failure, failure);
            assert!(error.partial_evidence().identity().is_some());
            assert!(
                owner
                    .read_accessory_settings(1_700_000_000_200, Instant::now())
                    .is_err()
            );
            drop(owner);
            server.join().unwrap();
            assert_eq!(rx.try_iter().count(), 4);
        }
        let (endpoint, rx, server) = spawn_settings_server(SettingsFault::None);
        let mut owner = admit_placement(&endpoint, Some(&guest_expected()));
        assert_eq!(
            owner
                .read_accessory_settings(u64::MAX, Instant::now())
                .err()
                .unwrap()
                .failure,
            StageFailure::InvalidRequest
        );
        drop(owner);
        server.join().unwrap();
        assert_eq!(rx.try_iter().count(), 2);
    }
    #[test]
    fn accessory_settings_cancellation_stops_after_configs_send() {
        let (endpoint, rx, server) = spawn_settings_server(SettingsFault::Stall);
        let mut owner = admit_placement(&endpoint, Some(&guest_expected()));
        let interrupt = owner.interrupt.clone();
        let cancel = thread::spawn(move || {
            thread::sleep(Duration::from_millis(50));
            interrupt.cancel();
        });
        let error = owner
            .read_accessory_settings(1_700_000_000_100, Instant::now())
            .err()
            .unwrap();
        assert_eq!(error.phase, SettingsPhase::Configs);
        assert_eq!(error.failure, StageFailure::Cancelled);
        cancel.join().unwrap();
        drop(owner);
        server.join().unwrap();
        assert_eq!(rx.try_iter().count(), 4);
    }

    #[derive(Clone, Copy)]
    enum SettingsEditFault {
        None,
        NullAck,
        NullAckMismatch,
        NullAckReadback,
        Mismatch,
        Reject,
        BadAck,
        EventAck,
        Readback,
        Ineligible,
        UnknownEligibility,
        IdentityChanged,
        CancelAfterWrite,
    }
    fn spawn_settings_edit_server(
        fault: SettingsEditFault,
    ) -> (
        QualificationEndpoint,
        mpsc::Receiver<serde_json::Value>,
        thread::JoinHandle<()>,
    ) {
        use serde_json::{Value, json};
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = qualification_endpoint(listener.local_addr().unwrap());
        let (tx, rx) = mpsc::channel();
        let server = thread::spawn(move || {
            let (tcp, _) = listener.accept().unwrap();
            tcp.set_read_timeout(Some(Duration::from_millis(500)))
                .unwrap();
            tcp.set_write_timeout(Some(Duration::from_secs(2))).unwrap();
            let conn = rustls::ServerConnection::new(server_config(false)).unwrap();
            let Ok(mut ws) = tungstenite::accept(StreamOwned::new(conn, tcp)) else {
                return;
            };
            let mut config = json!({"airassistCut":4,"airassistGrave":1,"purifierTimeout":30,"EXTPurifierTimeout":30,"beepEnable":true});
            for _ in 0..7 {
                let Ok(Message::Binary(bytes)) = ws.read() else {
                    break;
                };
                let request: Value = serde_json::from_slice(&bytes[10..]).unwrap();
                let id = request["transactionId"].as_u64().unwrap();
                tx.send(request.clone()).unwrap();
                if id == 6 && matches!(fault, SettingsEditFault::EventAck) {
                    let _ = ws.send(Message::binary(frame(
                        json!({"type":"event","transactionId":id,"code":0,"data":{}})
                            .to_string()
                            .as_bytes(),
                    )));
                    break;
                }
                if id == 6 && matches!(fault, SettingsEditFault::BadAck) {
                    let _ = ws.send(Message::binary(frame(
                        json!({"type":"response","transactionId":999,"code":0,"data":{}})
                            .to_string()
                            .as_bytes(),
                    )));
                    break;
                }
                if id == 6 && matches!(fault, SettingsEditFault::CancelAfterWrite) {
                    while ws.read().is_ok() {}
                    break;
                }
                if id == 6
                    && !matches!(
                        fault,
                        SettingsEditFault::Mismatch
                            | SettingsEditFault::NullAckMismatch
                            | SettingsEditFault::Reject
                    )
                {
                    for (key, value) in request["data"]["kv"].as_object().unwrap() {
                        config[key] = value.clone();
                    }
                }
                let mut identity = guest_data();
                identity["firmware"]["accessories"] = json!({});
                if id == 3 && matches!(fault, SettingsEditFault::UnknownEligibility) {
                    identity["firmware"]
                        .as_object_mut()
                        .unwrap()
                        .remove("accessories");
                }
                if id == 3 && matches!(fault, SettingsEditFault::IdentityChanged) {
                    identity["machineType"] = json!("other");
                }
                let data = match id {
                    1 => json!({"sessionToken":""}),
                    4 | 7 => config.clone(),
                    5 => {
                        json!({"state": if matches!(fault,SettingsEditFault::Ineligible) { "off" } else { "on" }})
                    }
                    6 if matches!(
                        fault,
                        SettingsEditFault::NullAck
                            | SettingsEditFault::NullAckMismatch
                            | SettingsEditFault::NullAckReadback
                    ) =>
                    {
                        Value::Null
                    }
                    6 => json!({}),
                    _ => identity,
                };
                let code = if (id == 6 && matches!(fault, SettingsEditFault::Reject))
                    || (id == 7
                        && matches!(
                            fault,
                            SettingsEditFault::Readback | SettingsEditFault::NullAckReadback
                        )) {
                    406
                } else {
                    0
                };
                if ws
                    .send(Message::binary(frame(
                        json!({"type":"response","transactionId":id,"code":code,"message":"","data":data})
                            .to_string()
                            .as_bytes(),
                    )))
                    .is_err()
                {
                    break;
                }
                if code != 0 {
                    break;
                }
            }
        });
        (endpoint, rx, server)
    }
    #[test]
    fn device_settings_edit_correlated_single_write_and_actual_readback() {
        use crate::accessory_settings::Observed;
        use crate::device_settings::DeviceSettingEdit as E;
        for edit in [E::CutLevel(2), E::EngraveLevel(3), E::PurifierTimeout(45)] {
            for fault in [
                SettingsEditFault::None,
                SettingsEditFault::Mismatch,
                SettingsEditFault::NullAck,
                SettingsEditFault::NullAckMismatch,
            ] {
                let (endpoint, rx, server) = spawn_settings_edit_server(fault);
                let mut owner = admit_placement(&endpoint, Some(&guest_expected()));
                let result = owner
                    .edit_device_settings(edit, 1_700_000_000_100, Instant::now())
                    .unwrap();
                assert_eq!(
                    result.confirmed,
                    matches!(fault, SettingsEditFault::None | SettingsEditFault::NullAck)
                );
                assert_eq!(result.settings.beep_enable, Observed::Value(true));
                assert_eq!(result.accessories.head_air_enabled, Some(true));
                assert_eq!(edit.confirmed_by(&result.settings), result.confirmed);
                drop(owner);
                server.join().unwrap();
                let requests: Vec<_> = rx.try_iter().collect();
                assert_eq!(requests.len(), 7);
                assert_eq!(requests.iter().filter(|r| r["method"] == "PUT").count(), 1);
                assert_eq!(requests[5]["data"]["kv"], edit.kv());
                for (offset, request) in requests[2..].iter().enumerate() {
                    assert_eq!(request["transactionId"], serde_json::json!(offset + 3));
                    assert_eq!(
                        request["timestamp"],
                        serde_json::json!(1_700_000_000_100u64 + offset as u64)
                    );
                }
            }
        }
    }
    #[test]
    fn device_settings_edit_failures_report_write_boundary_without_retry() {
        use crate::device_settings::{DeviceSettingEdit as E, SettingsWriteOutcome as O};
        use DeviceSettingsEditPhase as P;
        for (fault, phase, outcome, count) in [
            (SettingsEditFault::Reject, P::Write, O::Rejected, 6),
            (SettingsEditFault::BadAck, P::Write, O::Unconfirmed, 6),
            (SettingsEditFault::EventAck, P::Write, O::Unconfirmed, 6),
            (
                SettingsEditFault::UnknownEligibility,
                P::Eligibility,
                O::NotSent,
                5,
            ),
            (SettingsEditFault::Readback, P::Readback, O::Acknowledged, 7),
            (
                SettingsEditFault::NullAckReadback,
                P::Readback,
                O::Acknowledged,
                7,
            ),
            (SettingsEditFault::Ineligible, P::Eligibility, O::NotSent, 5),
            (
                SettingsEditFault::IdentityChanged,
                P::Identity,
                O::NotSent,
                3,
            ),
        ] {
            let (endpoint, rx, server) = spawn_settings_edit_server(fault);
            let mut owner = admit_placement(&endpoint, Some(&guest_expected()));
            let error = owner
                .edit_device_settings(E::CutLevel(2), 1_700_000_000_100, Instant::now())
                .unwrap_err();
            assert_eq!(error.phase, phase);
            assert_eq!(error.write_outcome, outcome);
            assert!(owner.placement_terminal);
            drop(owner);
            server.join().unwrap();
            assert_eq!(rx.try_iter().count(), count);
        }
    }
    #[test]
    fn device_settings_edit_preflight_and_cancellation_never_retry() {
        use crate::device_settings::{DeviceSettingEdit as E, SettingsWriteOutcome as O};
        for (edit, timestamp) in [
            (E::CutLevel(5), 100),
            (E::PurifierTimeout(0), 100),
            (E::CutLevel(2), 9_007_199_254_740_988),
        ] {
            let (endpoint, rx, server) = spawn_settings_edit_server(SettingsEditFault::None);
            let mut owner = admit_placement(&endpoint, Some(&guest_expected()));
            let error = owner
                .edit_device_settings(edit, timestamp, Instant::now())
                .unwrap_err();
            assert_eq!(error.write_outcome, O::NotSent);
            assert_eq!(error.failure, StageFailure::InvalidRequest);
            drop(owner);
            server.join().unwrap();
            assert_eq!(rx.try_iter().count(), 2);
        }
        {
            let (endpoint, rx, server) = spawn_settings_edit_server(SettingsEditFault::None);
            let mut owner = admit_placement(&endpoint, Some(&guest_expected()));
            let accepted = Instant::now() - Duration::from_secs(9);
            let error = owner
                .edit_device_settings(E::CutLevel(2), 100, accepted)
                .unwrap_err();
            assert_eq!(error.write_outcome, O::NotSent);
            assert_eq!(error.failure, StageFailure::Timeout);
            drop(owner);
            server.join().unwrap();
            assert_eq!(rx.try_iter().count(), 2);
        }
        let (endpoint, rx, server) =
            spawn_settings_edit_server(SettingsEditFault::CancelAfterWrite);
        let mut owner = admit_placement(&endpoint, Some(&guest_expected()));
        let interrupt = owner.interrupt.clone();
        let cancel = thread::spawn(move || {
            let mut requests = Vec::new();
            while let Ok(request) = rx.recv_timeout(Duration::from_secs(2)) {
                let write = request["method"] == "PUT";
                requests.push(request);
                if write {
                    interrupt.cancel();
                    break;
                }
            }
            requests
        });
        let error = owner
            .edit_device_settings(E::CutLevel(2), 1_700_000_000_100, Instant::now())
            .unwrap_err();
        assert_eq!(error.write_outcome, O::Unconfirmed);
        assert_eq!(error.failure, StageFailure::Cancelled);
        drop(owner);
        server.join().unwrap();
        assert_eq!(cancel.join().unwrap().len(), 6);
    }

    #[derive(Clone, Copy)]
    enum DeviceSettingsFault {
        None,
        Code,
        Malformed,
        Stall,
    }
    fn spawn_device_settings_server(
        fault: DeviceSettingsFault,
    ) -> (
        QualificationEndpoint,
        mpsc::Receiver<serde_json::Value>,
        thread::JoinHandle<()>,
    ) {
        use serde_json::{Value, json};
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = qualification_endpoint(listener.local_addr().unwrap());
        let (tx, rx) = mpsc::channel();
        let server = thread::spawn(move || {
            let (tcp, _) = listener.accept().unwrap();
            tcp.set_read_timeout(Some(Duration::from_millis(400)))
                .unwrap();
            tcp.set_write_timeout(Some(Duration::from_secs(2))).unwrap();
            let conn = rustls::ServerConnection::new(server_config(false)).unwrap();
            let Ok(mut ws) = tungstenite::accept(StreamOwned::new(conn, tcp)) else {
                return;
            };
            for _ in 0..5 {
                let Ok(Message::Binary(bytes)) = ws.read() else {
                    break;
                };
                let request: Value = serde_json::from_slice(&bytes[10..]).unwrap();
                let id = request["transactionId"].as_u64().unwrap();
                tx.send(request).unwrap();
                if id == 4 && matches!(fault, DeviceSettingsFault::Stall) {
                    while ws.read().is_ok() {}
                    break;
                }
                if id == 4 && matches!(fault, DeviceSettingsFault::Malformed) {
                    let _ = ws.send(Message::binary(vec![1, 2, 3]));
                    break;
                }
                let data = if id == 1 {
                    json!({"sessionToken":""})
                } else if id == 5 {
                    json!({"state":"on"})
                } else if id == 4 {
                    let corpus: Value = serde_json::from_str(include_str!(
                        "../../../simulator/tests/fixtures/device-info-settings/corpus.json"
                    ))
                    .unwrap();
                    corpus["cases"][1]["response"].clone()
                } else {
                    guest_data()
                };
                let code = if id == 4 && matches!(fault, DeviceSettingsFault::Code) {
                    406
                } else {
                    0
                };
                let response = json!({"type":"response","transactionId":id,"code":code,"message":"private-message","data":data});
                if ws
                    .send(Message::binary(frame(response.to_string().as_bytes())))
                    .is_err()
                {
                    break;
                }
                if code != 0 {
                    break;
                }
            }
            listener.set_nonblocking(true).unwrap();
            assert_eq!(
                listener.accept().err().unwrap().kind(),
                io::ErrorKind::WouldBlock
            );
        });
        (endpoint, rx, server)
    }
    #[test]
    fn device_settings_exact_sequence_projection_and_faults() {
        use crate::accessory_settings::Observed;
        use crate::device_settings::WorkingMode;
        use serde_json::{Value, json};
        let (endpoint, rx, server) = spawn_device_settings_server(DeviceSettingsFault::None);
        let mut owner = admit_placement(&endpoint, Some(&guest_expected()));
        let result = owner
            .read_device_settings(1_700_000_000_100, Instant::now())
            .unwrap();
        let settings = result.evidence().projection().unwrap();
        assert_eq!(settings.working_mode, Observed::Value(WorkingMode::Normal));
        assert_eq!(settings.purifier_speed, Observed::Value(200));
        drop(owner);
        server.join().unwrap();
        let requests: Vec<_> = rx.try_iter().collect();
        assert_eq!(requests.len(), 5);
        assert_eq!(
            result
                .evidence()
                .accessory_projection()
                .unwrap()
                .head_air_enabled,
            Some(true)
        );
        let corpus: Value = serde_json::from_str(include_str!(
            "../../../simulator/tests/fixtures/device-info-settings/corpus.json"
        ))
        .unwrap();
        assert_eq!(requests[2]["url"], json!("/v1/device/machineInfo"));
        for key in ["method", "url", "params", "data"] {
            assert_eq!(requests[3][key], corpus["cases"][1]["request"][key]);
        }
        assert_eq!(requests[3]["timestamp"], 1_700_000_000_101u64);
        assert_eq!(requests[3]["transactionId"], 4);
        for (fault, expected) in [
            (DeviceSettingsFault::Code, StageFailure::DeviceCode(406)),
            (DeviceSettingsFault::Malformed, StageFailure::InvalidFrame),
        ] {
            let (endpoint, rx, server) = spawn_device_settings_server(fault);
            let mut owner = admit_placement(&endpoint, Some(&guest_expected()));
            let error = owner
                .read_device_settings(1_700_000_000_100, Instant::now())
                .err()
                .unwrap();
            assert_eq!(error.phase, DeviceSettingsPhase::Configs);
            assert_eq!(error.failure, expected);
            assert!(error.partial_evidence().identity().is_some());
            assert!(error.partial_evidence().configs().is_none());
            assert!(
                owner
                    .read_device_settings(1_700_000_000_200, Instant::now())
                    .is_err()
            );
            drop(owner);
            server.join().unwrap();
            assert_eq!(rx.try_iter().count(), 4);
        }
    }
    #[test]
    fn device_settings_preflight_and_cancellation_do_not_send_later_requests() {
        let (endpoint, rx, server) = spawn_device_settings_server(DeviceSettingsFault::None);
        let mut owner = admit_placement(&endpoint, Some(&guest_expected()));
        assert_eq!(
            owner
                .read_device_settings(u64::MAX, Instant::now())
                .err()
                .unwrap()
                .failure,
            StageFailure::InvalidRequest
        );
        drop(owner);
        server.join().unwrap();
        assert_eq!(rx.try_iter().count(), 2);

        let (endpoint, rx, server) = spawn_device_settings_server(DeviceSettingsFault::Stall);
        let mut owner = admit_placement(&endpoint, Some(&guest_expected()));
        let interrupt = owner.interrupt.clone();
        let cancel = thread::spawn(move || {
            thread::sleep(Duration::from_millis(50));
            interrupt.cancel();
        });
        let error = owner
            .read_device_settings(1_700_000_000_100, Instant::now())
            .err()
            .unwrap();
        assert_eq!(error.phase, DeviceSettingsPhase::Configs);
        assert_eq!(error.failure, StageFailure::Cancelled);
        cancel.join().unwrap();
        drop(owner);
        server.join().unwrap();
        assert_eq!(rx.try_iter().count(), 4);
    }
}
