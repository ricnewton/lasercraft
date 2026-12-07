//! Bounded, source-derived V2 discovery. UDP names never grant device trust.
use crate::device_error::DeviceError::{self, Refused};
use crate::identity::SIMULATOR_FIRMWARE;
use aes::Aes256;
use cbc::cipher::{BlockDecryptMut, BlockEncryptMut, KeyIvInit, block_padding::Pkcs7};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::VecDeque,
    io,
    net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket},
    sync::Arc,
    time::{Duration, Instant},
};

/// One device search's datagram socket: UDP in production, memory in tests.
pub trait DiscoverySocket: Send {
    /// Sends one request datagram; `ttl` applies to multicast targets.
    fn send_to(&mut self, frame: &[u8], target: SocketAddrV4, ttl: u32) -> io::Result<()>;
    /// The next reply, `WouldBlock` while none has arrived yet, and `None`
    /// once the search window has closed.
    fn recv_from(&mut self, bytes: &mut [u8]) -> io::Result<Option<(usize, SocketAddr)>>;
}
/// Opens the socket for each search.
pub type DiscoveryNetwork = Arc<dyn Fn() -> io::Result<Box<dyn DiscoverySocket>> + Send + Sync>;

/// The real network: a UDP socket that collects replies for 1.6 s.
pub fn udp_network() -> DiscoveryNetwork {
    Arc::new(|| {
        let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
        socket.set_read_timeout(Some(Duration::from_millis(60)))?;
        Ok(Box::new(UdpSearch {
            socket,
            deadline: Instant::now() + Duration::from_millis(1600),
        }))
    })
}
struct UdpSearch {
    socket: UdpSocket,
    deadline: Instant,
}
impl DiscoverySocket for UdpSearch {
    fn send_to(&mut self, frame: &[u8], target: SocketAddrV4, ttl: u32) -> io::Result<()> {
        let _ = self.socket.set_multicast_ttl_v4(ttl);
        self.socket.send_to(frame, target).map(drop)
    }
    fn recv_from(&mut self, bytes: &mut [u8]) -> io::Result<Option<(usize, SocketAddr)>> {
        if Instant::now() >= self.deadline {
            return Ok(None);
        }
        self.socket.recv_from(bytes).map(Some).map_err(|e| {
            // Windows reports a read timeout as TimedOut, and an ICMP port
            // unreachable from an earlier unicast probe as ConnectionReset.
            if matches!(
                e.kind(),
                io::ErrorKind::TimedOut | io::ErrorKind::ConnectionReset
            ) {
                io::ErrorKind::WouldBlock.into()
            } else {
                e
            }
        })
    }
}

/// In-memory discovery network for tests. The test sees each request the
/// engine sends, replies from any source address, and closes the search
/// window, which stands in for the 1.6 s UDP collection time.
#[derive(Default)]
pub struct MemoryDiscovery {
    state: Mutex<MemorySearch>,
    changed: parking_lot::Condvar,
    answer: Option<Answer>,
}
type Answer = Box<dyn Fn(SocketAddrV4, &[u8]) -> Vec<(SocketAddr, Vec<u8>)> + Send + Sync>;
#[derive(Default)]
struct MemorySearch {
    search: u64,
    requests: VecDeque<(SocketAddrV4, Vec<u8>)>,
    replies: VecDeque<(SocketAddr, Vec<u8>)>,
    closed: bool,
}
impl MemoryDiscovery {
    /// Requests wait for `reply` and `close_window` from the test.
    pub fn new() -> Arc<Self> {
        Arc::default()
    }
    /// Every request is answered at once by `answer`, and each search window
    /// closes as soon as its replies are read.
    pub fn answering(
        answer: impl Fn(SocketAddrV4, &[u8]) -> Vec<(SocketAddr, Vec<u8>)> + Send + Sync + 'static,
    ) -> Arc<Self> {
        Arc::new(Self {
            answer: Some(Box::new(answer)),
            ..Self::default()
        })
    }
    /// A device at `at` that answers each search request with `data` plus
    /// the request's id, encrypted as an xTool device does.
    pub fn device(at: SocketAddrV4, data: Value) -> Arc<Self> {
        Self::answering(move |target, frame| {
            if target != at {
                return Vec::new();
            }
            let Some(request) = decode_request(frame) else {
                return Vec::new();
            };
            let mut data = data.clone();
            data["requestId"] = request["data"]["requestId"].clone();
            let response = serde_json::json!({"type":"deviceFind","method":"response","data":data});
            let iv = [23u8; 16];
            let mut reply = iv.to_vec();
            reply.extend(
                cbc::Encryptor::<Aes256>::new(
                    &key("makeblocsdbfjssjkkejqbcsdjfbqlla").into(),
                    &iv.into(),
                )
                .encrypt_padded_vec_mut::<Pkcs7>(&serde_json::to_vec(&response).unwrap()),
            );
            vec![(SocketAddr::V4(at), reply)]
        })
    }
    pub fn network(self: &Arc<Self>) -> DiscoveryNetwork {
        let network = self.clone();
        Arc::new(move || {
            let mut state = network.state.lock();
            state.search += 1;
            state.replies.clear();
            state.closed = false;
            Ok(Box::new(MemorySocket {
                network: network.clone(),
                search: state.search,
            }))
        })
    }
    /// The next request the engine sent, waiting up to `timeout`.
    pub fn request(&self, timeout: Duration) -> Option<(SocketAddrV4, Vec<u8>)> {
        let deadline = Instant::now() + timeout;
        let mut state = self.state.lock();
        loop {
            if let Some(request) = state.requests.pop_front() {
                return Some(request);
            }
            if self.changed.wait_until(&mut state, deadline).timed_out() {
                return None;
            }
        }
    }
    /// Every request sent and not yet taken.
    pub fn take_requests(&self) -> Vec<(SocketAddrV4, Vec<u8>)> {
        self.state.lock().requests.drain(..).collect()
    }
    /// Delivers one datagram from `source` to the current search.
    pub fn reply(&self, source: SocketAddr, bytes: Vec<u8>) {
        self.state.lock().replies.push_back((source, bytes));
        self.changed.notify_all();
    }
    /// Ends the current search's collection window.
    pub fn close_window(&self) {
        self.state.lock().closed = true;
        self.changed.notify_all();
    }
}
struct MemorySocket {
    network: Arc<MemoryDiscovery>,
    search: u64,
}
impl DiscoverySocket for MemorySocket {
    fn send_to(&mut self, frame: &[u8], target: SocketAddrV4, _: u32) -> io::Result<()> {
        let answers = self
            .network
            .answer
            .as_ref()
            .map(|answer| answer(target, frame))
            .unwrap_or_default();
        let mut state = self.network.state.lock();
        state.requests.push_back((target, frame.to_vec()));
        state.replies.extend(answers);
        self.network.changed.notify_all();
        Ok(())
    }
    fn recv_from(&mut self, bytes: &mut [u8]) -> io::Result<Option<(usize, SocketAddr)>> {
        let mut state = self.network.state.lock();
        loop {
            if state.search != self.search {
                return Ok(None);
            }
            if let Some((source, reply)) = state.replies.pop_front() {
                // A datagram longer than the buffer is truncated, as by UDP.
                let n = reply.len().min(bytes.len());
                bytes[..n].copy_from_slice(&reply[..n]);
                return Ok(Some((n, source)));
            }
            if state.closed || self.network.answer.is_some() {
                return Ok(None);
            }
            if self
                .network
                .changed
                .wait_for(&mut state, Duration::from_millis(60))
                .timed_out()
            {
                return Err(io::ErrorKind::WouldBlock.into());
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DiscoveryPhase {
    #[default]
    Idle,
    Searching,
    Complete,
    Failed,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DeviceTrust {
    KnownSimulator,
    Unverified,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct DiscoveredDevice {
    pub id: String,
    pub address: Ipv4Addr,
    pub name: String,
    pub device_code: String,
    pub device_id: String,
    pub serial: String,
    pub firmware: String,
    pub trust: DeviceTrust,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct DiscoverySnapshot {
    pub generation: u64,
    pub phase: DiscoveryPhase,
    pub candidates: Vec<DiscoveredDevice>,
    pub error: Option<String>,
}
/// Unverified certificate observation, never a processing permission.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ConnectionReview {
    pub review_id: String,
    pub name: String,
    pub address: Ipv4Addr,
    pub certificate_sha256: String,
    pub discovery_generation: u64,
    pub connection_epoch: u64,
}
#[derive(Default)]
struct State {
    snapshot: DiscoverySnapshot,
    connection_epoch: u64,
    completed: Option<Instant>,
    review: Option<(ConnectionReview, DiscoveredDevice, Instant)>,
}
/// Publishes each snapshot change to `subscribe` receivers.
#[derive(Clone)]
pub struct DiscoveryController(
    Arc<Mutex<State>>,
    tokio::sync::watch::Sender<DiscoverySnapshot>,
    DiscoveryNetwork,
);
impl Default for DiscoveryController {
    fn default() -> Self {
        Self::new(udp_network())
    }
}
impl DiscoveryController {
    pub fn new(network: DiscoveryNetwork) -> Self {
        Self(Arc::default(), Default::default(), network)
    }
    #[cfg(test)]
    pub(crate) fn with_state_locked_for_test<R>(&self, body: impl FnOnce() -> R) -> R {
        let _state = self.0.lock();
        body()
    }
    /// The latest published snapshot; never waits for the lock.
    pub fn snapshot(&self) -> DiscoverySnapshot {
        self.1.borrow().clone()
    }
    pub fn subscribe(&self) -> tokio::sync::watch::Receiver<DiscoverySnapshot> {
        self.1.subscribe()
    }
    fn publish(&self, state: &State) {
        self.1.send_if_modified(|published| {
            let changed = *published != state.snapshot;
            if changed {
                *published = state.snapshot.clone();
            }
            changed
        });
    }
    pub(crate) fn start_owned(
        &self,
        expected_epoch: u64,
        current_epoch: u64,
        address: Option<Ipv4Addr>,
        closed: tokio_util::sync::CancellationToken,
        spawn: impl FnOnce(Box<dyn FnOnce() + Send>) -> Result<(), DeviceError>,
    ) -> Result<DiscoverySnapshot, DeviceError> {
        if expected_epoch != current_epoch {
            return Err(Refused("connection_changed"));
        }
        if address.is_some_and(|ip| ip.is_unspecified() || ip.is_multicast() || ip.is_broadcast()) {
            return Err(Refused("invalid_address"));
        }
        let mut state = self.0.lock();
        if state.snapshot.phase == DiscoveryPhase::Searching {
            return Err(Refused("discovery_busy"));
        }
        let generation = state
            .snapshot
            .generation
            .checked_add(1)
            .ok_or(Refused("generation_limit"))?;
        state.connection_epoch = current_epoch;
        state.completed = None;
        state.review = None;
        state.snapshot = DiscoverySnapshot {
            generation,
            phase: DiscoveryPhase::Searching,
            candidates: vec![],
            error: None,
        };
        let snapshot = state.snapshot.clone();
        self.publish(&state);
        drop(state);
        let controller = self.clone();
        spawn(Box::new(move || {
            let result = scan(&controller.2, generation, address, &closed);
            let mut state = controller.0.lock();
            if state.snapshot.generation != generation {
                return;
            }
            state.completed = Some(Instant::now());
            match result {
                Ok(candidates) if !closed.is_cancelled() => {
                    state.snapshot.phase = DiscoveryPhase::Complete;
                    state.snapshot.candidates = candidates;
                }
                result => {
                    state.snapshot.phase = DiscoveryPhase::Failed;
                    state.snapshot.candidates.clear();
                    state.snapshot.error = Some(
                        match result {
                            Err(e) => e,
                            Ok(_) => "Device search stopped",
                        }
                        .into(),
                    );
                }
            }
            controller.publish(&state);
        }))
        .inspect_err(|_| {
            let mut state = self.0.lock();
            state.snapshot.phase = DiscoveryPhase::Failed;
            state.snapshot.error = Some("Device search could not start".into());
            self.publish(&state);
        })?;
        Ok(snapshot)
    }
    pub(crate) fn resolve(
        &self,
        id: &str,
        generation: u64,
        epoch: u64,
    ) -> Result<DiscoveredDevice, DeviceError> {
        let state = self.0.lock();
        if state.snapshot.generation != generation
            || state.snapshot.phase != DiscoveryPhase::Complete
        {
            return Err(Refused("stale_discovery"));
        }
        if state.connection_epoch != epoch {
            return Err(Refused("connection_changed"));
        }
        let candidate = state
            .snapshot
            .candidates
            .iter()
            .find(|c| c.id == id)
            .ok_or(Refused("stale_discovery"))?;
        Ok(candidate.clone())
    }
    pub(crate) fn review_certificate(
        &self,
        candidate: DiscoveredDevice,
        generation: u64,
        epoch: u64,
        pin: [u8; 32],
    ) -> Result<ConnectionReview, DeviceError> {
        let current = self.resolve(&candidate.id, generation, epoch)?;
        if current != candidate || candidate.device_code != "ZH009" || pin == [0; 32] {
            return Err(Refused("unsupported_device"));
        }
        let review = ConnectionReview {
            review_id: format!("{:032x}", rand::random::<u128>()),
            name: candidate.name.clone(),
            address: candidate.address,
            certificate_sha256: pin.iter().map(|b| format!("{b:02x}")).collect(),
            discovery_generation: generation,
            connection_epoch: epoch,
        };
        let mut state = self.0.lock();
        if state.snapshot.generation != generation
            || state.snapshot.phase != DiscoveryPhase::Complete
        {
            return Err(Refused("stale_discovery"));
        }
        state.review = Some((review.clone(), candidate, Instant::now()));
        Ok(review)
    }
    pub(crate) fn accept_review(
        &self,
        id: &str,
        generation: u64,
        epoch: u64,
    ) -> Result<(ConnectionReview, DiscoveredDevice), DeviceError> {
        let mut state = self.0.lock();
        let (review, _, created) = state
            .review
            .as_ref()
            .ok_or(Refused("stale_connection_review"))?;
        if review.review_id != id
            || review.discovery_generation != generation
            || state.snapshot.generation != generation
            || state.snapshot.phase != DiscoveryPhase::Complete
            || review.connection_epoch != epoch
            || state.connection_epoch != epoch
            || created.elapsed() > Duration::from_secs(60)
        {
            return Err(Refused("stale_connection_review"));
        }
        let (review, candidate, _) = state.review.take().unwrap();
        Ok((review, candidate))
    }
}
fn key(text: &str) -> [u8; 32] {
    let mut key = [0; 32];
    key[..text.len()].copy_from_slice(text.as_bytes());
    key
}
fn request(id: u32, iv: [u8; 16]) -> Vec<u8> {
    #[derive(Serialize)]
    struct Request<'a> {
        r#type: &'a str,
        method: &'a str,
        data: Data<'a>,
    }
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Data<'a> {
        version: &'a str,
        client_type: &'a str,
        request_id: u32,
        key: &'a str,
    }
    let json = serde_json::to_vec(&Request {
        r#type: "deviceFind",
        method: "request",
        data: Data {
            version: "1.0",
            client_type: "atomnClient",
            request_id: id,
            key: "makeblocsdbfjssjkkejqbcsdjfbqlla",
        },
    })
    .expect("fixed discovery request");
    let mut frame = iv.to_vec();
    frame.extend(
        cbc::Encryptor::<Aes256>::new(&key("makeblockmakeblockmakeblock-2025").into(), &iv.into())
            .encrypt_padded_vec_mut::<Pkcs7>(&json),
    );
    frame
}
/// The JSON of a device search request frame, if it is one.
pub fn decode_request(frame: &[u8]) -> Option<Value> {
    if frame.len() < 32 || !frame.len().is_multiple_of(16) {
        return None;
    }
    let bytes = cbc::Decryptor::<Aes256>::new(
        &key("makeblockmakeblockmakeblock-2025").into(),
        frame[..16].into(),
    )
    .decrypt_padded_vec_mut::<Pkcs7>(&frame[16..])
    .ok()?;
    let request: Value = serde_json::from_slice(&bytes).ok()?;
    (request["type"] == "deviceFind" && request["method"] == "request").then_some(request)
}
fn response(frame: &[u8], peer: SocketAddr, id: u32, generation: u64) -> Option<DiscoveredDevice> {
    if !(32..=4096).contains(&frame.len()) || !frame.len().is_multiple_of(16) {
        return None;
    }
    let peer = match peer.ip() {
        std::net::IpAddr::V4(ip) if !ip.is_multicast() && !ip.is_unspecified() => ip,
        _ => return None,
    };
    let bytes = cbc::Decryptor::<Aes256>::new(
        &key("makeblocsdbfjssjkkejqbcsdjfbqlla").into(),
        frame[..16].into(),
    )
    .decrypt_padded_vec_mut::<Pkcs7>(&frame[16..])
    .ok()?;
    let value: Value = serde_json::from_slice(&bytes).ok()?;
    if value["type"] != "deviceFind"
        || value["method"] != "response"
        || value["data"]["requestId"].as_u64() != Some(id.into())
    {
        return None;
    }
    let data = &value["data"];
    let text = |name: &str| -> Option<String> {
        let s = data[name].as_str()?;
        if s.is_empty() || s.len() > 256 || s.chars().any(char::is_control) {
            None
        } else {
            Some(s.into())
        }
    };
    let advertised: Ipv4Addr = text("deviceIp").or_else(|| text("ip"))?.parse().ok()?;
    if advertised != peer
        || data
            .get("ip")
            .is_some_and(|ip| ip.as_str().is_none_or(|s| s != peer.to_string()))
    {
        return None;
    }
    let device_code = text("deviceCode")?;
    let device_id = text("deviceId")?;
    let serial = text("deviceSn")?;
    let firmware = text("firmwareVersion")?;
    let trust = if device_code == "ZH009"
        && device_id == "lasercraft-simulator"
        && serial == "SIMULATOR-M1-ULTRA-0001"
        && firmware == SIMULATOR_FIRMWARE
    {
        DeviceTrust::KnownSimulator
    } else {
        DeviceTrust::Unverified
    };
    Some(DiscoveredDevice {
        id: format!("{generation}-{peer}"),
        address: peer,
        name: text("deviceName")?,
        device_code,
        device_id,
        serial,
        firmware,
        trust,
    })
}
fn insert_candidate(candidates: &mut Vec<DiscoveredDevice>, candidate: DiscoveredDevice) {
    if let Some(existing) = candidates.iter_mut().find(|existing| {
        existing.device_code == candidate.device_code
            && existing.device_id == candidate.device_id
            && existing.serial == candidate.serial
    }) {
        // One device can reply through several interfaces. Prefer its local route,
        // then a stable address order, regardless of UDP response arrival order.
        // Replace the whole record: identity matching must never transfer trust.
        let rank = |device: &DiscoveredDevice| (!device.address.is_loopback(), device.address);
        if rank(&candidate) < rank(existing) {
            *existing = candidate;
        }
    } else if candidates.len() < 64
        && !candidates
            .iter()
            .any(|existing| existing.address == candidate.address)
    {
        candidates.push(candidate);
    }
}
fn scan(
    network: &DiscoveryNetwork,
    generation: u64,
    address: Option<Ipv4Addr>,
    closed: &tokio_util::sync::CancellationToken,
) -> Result<Vec<DiscoveredDevice>, &'static str> {
    if closed.is_cancelled() {
        return Err("Device search stopped");
    }
    let mut socket = network().map_err(|_| "Cannot open device search socket")?;
    let id = rand::random::<u32>();
    let frame = request(id, rand::random());
    let targets: Vec<(Ipv4Addr, u16, u32)> = if let Some(ip) = address {
        vec![(ip, 25353, 1), (ip, 25454, 1)]
    } else {
        vec![
            (Ipv4Addr::LOCALHOST, 25353, 1),
            (Ipv4Addr::LOCALHOST, 25454, 1),
            (Ipv4Addr::new(224, 0, 0, 251), 5353, 1),
            (Ipv4Addr::new(224, 0, 0, 252), 5354, 1),
            (Ipv4Addr::new(239, 0, 1, 251), 25353, 4),
            (Ipv4Addr::new(239, 0, 1, 252), 25354, 4),
        ]
    };
    let mut sent = false;
    for (ip, port, ttl) in targets {
        if closed.is_cancelled() {
            return Err("Device search stopped");
        }
        sent |= socket
            .send_to(&frame, SocketAddrV4::new(ip, port), ttl)
            .is_ok();
    }
    if !sent {
        return Err("Device search could not reach the network");
    }
    let mut bytes = [0; 4097];
    let mut candidates = Vec::new();
    let mut budget = 0;
    while budget < 256 {
        if closed.is_cancelled() {
            return Err("Device search stopped");
        }
        match socket.recv_from(&mut bytes) {
            Ok(Some((n, peer))) => {
                budget += 1;
                if let Some(candidate) = response(&bytes[..n], peer, id, generation) {
                    insert_candidate(&mut candidates, candidate);
                }
            }
            Ok(None) => break,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
            Err(_) => return Err("Device search socket closed"),
        }
    }
    candidates.sort_by_key(|c| c.address);
    Ok(candidates)
}
#[cfg(test)]
mod tests {
    use super::*;
    fn simulator_candidate(address: Ipv4Addr) -> DiscoveredDevice {
        DiscoveredDevice {
            id: format!("1-{address}"),
            address,
            name: "Lasercraft M1 Ultra simulator".into(),
            device_code: "ZH009".into(),
            device_id: "lasercraft-simulator".into(),
            serial: "SIMULATOR-M1-ULTRA-0001".into(),
            firmware: SIMULATOR_FIRMWARE.into(),
            trust: DeviceTrust::KnownSimulator,
        }
    }
    #[test]
    fn multiple_interfaces_show_one_device_with_local_route_in_any_arrival_order() {
        let local = simulator_candidate(Ipv4Addr::LOCALHOST);
        let lan = simulator_candidate(Ipv4Addr::new(192, 168, 0, 202));
        for replies in [
            [lan.clone(), local.clone(), lan.clone()],
            [local.clone(), lan.clone(), local.clone()],
        ] {
            let mut candidates = vec![];
            for candidate in replies {
                insert_candidate(&mut candidates, candidate);
            }
            assert_eq!(candidates, vec![local.clone()]);
        }
    }
    #[test]
    fn network_route_preference_is_deterministic() {
        let lower = simulator_candidate(Ipv4Addr::new(192, 168, 0, 201));
        let higher = simulator_candidate(Ipv4Addr::new(192, 168, 0, 202));
        for replies in [
            [lower.clone(), higher.clone()],
            [higher.clone(), lower.clone()],
        ] {
            let mut candidates = vec![];
            for candidate in replies {
                insert_candidate(&mut candidates, candidate);
            }
            assert_eq!(candidates, vec![lower.clone()]);
        }
    }
    #[test]
    fn matching_names_do_not_merge_different_device_identities() {
        let original = simulator_candidate(Ipv4Addr::LOCALHOST);
        for field in ["device_code", "device_id", "serial"] {
            let mut other = simulator_candidate(Ipv4Addr::new(192, 168, 0, 202));
            match field {
                "device_code" => other.device_code = "other-model".into(),
                "device_id" => other.device_id = "other-device".into(),
                _ => other.serial = "other-serial".into(),
            }
            other.trust = DeviceTrust::Unverified;
            let mut candidates = vec![original.clone()];
            insert_candidate(&mut candidates, other.clone());
            assert_eq!(candidates, vec![original.clone(), other]);
        }
    }
    #[test]
    fn preferred_route_keeps_its_own_trust_and_selection_guards() {
        let mut local = simulator_candidate(Ipv4Addr::LOCALHOST);
        local.firmware = "unverified-firmware".into();
        local.trust = DeviceTrust::Unverified;
        let mut candidates = vec![simulator_candidate(Ipv4Addr::new(192, 168, 0, 202))];
        insert_candidate(&mut candidates, local.clone());
        let controller = DiscoveryController::default();
        {
            let mut state = controller.0.lock();
            state.snapshot.phase = DiscoveryPhase::Complete;
            state.snapshot.generation = 1;
            state.snapshot.candidates = candidates;
            state.completed = Some(Instant::now());
        }
        assert_eq!(
            controller.resolve(&local.id, 1, 0).unwrap().trust,
            DeviceTrust::Unverified
        );
    }
    #[test]
    fn certificate_review_is_bounded_single_use_and_bound_to_search_and_connection() {
        let c = DiscoveryController::default();
        let mut device = simulator_candidate(Ipv4Addr::LOCALHOST);
        device.trust = DeviceTrust::Unverified;
        {
            let mut state = c.0.lock();
            state.snapshot.generation = 1;
            state.snapshot.phase = DiscoveryPhase::Complete;
            state.snapshot.candidates.push(device.clone());
        }
        assert_eq!(
            c.review_certificate(device.clone(), 1, 0, [0; 32])
                .unwrap_err(),
            Refused("unsupported_device")
        );
        let review = c.review_certificate(device.clone(), 1, 0, [7; 32]).unwrap();
        assert_eq!(
            c.accept_review("bad", 1, 0).unwrap_err(),
            Refused("stale_connection_review")
        );
        assert_eq!(
            c.accept_review(&review.review_id, 2, 0).unwrap_err(),
            Refused("stale_connection_review")
        );
        assert_eq!(
            c.accept_review(&review.review_id, 1, 1).unwrap_err(),
            Refused("stale_connection_review")
        );
        let accepted = c.accept_review(&review.review_id, 1, 0).unwrap();
        assert_eq!(accepted.0.certificate_sha256, "07".repeat(32));
        assert_eq!(accepted.1, device);
        assert_eq!(
            c.accept_review(&review.review_id, 1, 0).unwrap_err(),
            Refused("stale_connection_review")
        );
        let expired = c.review_certificate(device.clone(), 1, 0, [8; 32]).unwrap();
        c.0.lock().review.as_mut().unwrap().2 = Instant::now() - Duration::from_secs(61);
        assert_eq!(
            c.accept_review(&expired.review_id, 1, 0).unwrap_err(),
            Refused("stale_connection_review")
        );
        let stale = c.review_certificate(device, 1, 0, [9; 32]).unwrap();
        c.0.lock().snapshot.generation = 2;
        assert_eq!(
            c.accept_review(&stale.review_id, 1, 0).unwrap_err(),
            Refused("stale_connection_review")
        );
    }
    #[test]
    fn full_search_can_still_replace_duplicate_with_preferred_route() {
        let mut candidates = (1..=64)
            .map(|index| {
                let mut candidate = simulator_candidate(Ipv4Addr::new(192, 168, 0, index));
                candidate.serial = format!("serial-{index}");
                candidate
            })
            .collect::<Vec<_>>();
        let mut local = candidates[0].clone();
        local.address = Ipv4Addr::LOCALHOST;
        local.id = "1-127.0.0.1".into();
        insert_candidate(&mut candidates, local.clone());
        assert_eq!(candidates.len(), 64);
        assert_eq!(candidates[0], local);
        insert_candidate(
            &mut candidates,
            simulator_candidate(Ipv4Addr::new(192, 168, 0, 65)),
        );
        assert_eq!(candidates.len(), 64);
    }
    #[test]
    fn results_remain_visible_until_refresh_without_granting_trust() {
        let controller = DiscoveryController::default();
        {
            let mut state = controller.0.lock();
            state.snapshot.phase = DiscoveryPhase::Complete;
            state.snapshot.generation = 1;
            state.completed = Some(Instant::now() - Duration::from_secs(31));
            state
                .snapshot
                .candidates
                .push(simulator_candidate(Ipv4Addr::LOCALHOST));
            controller.publish(&state);
        }
        assert_eq!(controller.snapshot().phase, DiscoveryPhase::Complete);
        assert_eq!(controller.snapshot().candidates.len(), 1);
        assert!(controller.resolve("1-127.0.0.1", 1, 0).is_ok());
        assert_eq!(
            controller.resolve("1-127.0.0.1", 2, 0).unwrap_err(),
            Refused("stale_discovery")
        );
    }
    #[test]
    fn frozen_request_matches_independent_corpus() {
        let corpus: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/protocol/discovery-corpus.json"
        ))
        .unwrap();
        let frame = request(16909060, std::array::from_fn(|i| i as u8));
        assert_eq!(
            frame.iter().map(|b| format!("{b:02x}")).collect::<String>(),
            corpus["request_hex"]
        );
    }
    #[test]
    fn stale_unknown_and_epoch_changed_candidates_cannot_be_selected() {
        let c = DiscoveryController::default();
        assert_eq!(
            c.resolve("fake", 0, 0).unwrap_err(),
            Refused("stale_discovery")
        );
        assert_eq!(
            c.start_owned(1, 0, None, Default::default(), |_| unreachable!())
                .unwrap_err(),
            Refused("connection_changed")
        );
        assert_eq!(
            c.start_owned(
                0,
                0,
                Some(Ipv4Addr::UNSPECIFIED),
                Default::default(),
                |_| unreachable!()
            )
            .unwrap_err(),
            Refused("invalid_address")
        );
    }
}
