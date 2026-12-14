//! Independent simulator protocol/session host shared by memory and socket adapters.
//! This module imports no production application codecs or reducers.
use crate::{
    cli::Config,
    model::{Machine, Owner},
    observer::Observer,
    wire,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    io::{Cursor, Read},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{
    sync::{Notify, mpsc},
    time::{sleep, timeout},
};

pub(crate) enum Input {
    Binary(Vec<u8>),
    NonBinary,
}
// One pending probe per instruction stream. State -> probe is the only lock
// order; the registration guard clears only its own snapshot and owns no host.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ProbeRetirement {
    ConnectionClosed,
    ModelExpired,
    AttemptChanged,
}
struct PendingProbe {
    initial: Value,
    vendor: bool,
    retirement: Mutex<Option<ProbeRetirement>>,
}
type ProbeSlot = Arc<Mutex<Option<Arc<PendingProbe>>>>;
struct ProbeRegistration {
    slot: ProbeSlot,
    pending: Arc<PendingProbe>,
}
impl Drop for ProbeRegistration {
    fn drop(&mut self) {
        let mut slot = self.slot.lock().unwrap();
        if slot.as_ref().is_some_and(|p| Arc::ptr_eq(p, &self.pending)) {
            *slot = None;
        }
    }
}
#[derive(Clone)]
pub struct Connection {
    pub id: u64,
    pub local_address: std::net::IpAddr,
    pub tx: mpsc::Sender<Output>,
    pub closed: Arc<AtomicBool>,
    pub(crate) pending_writes: Arc<AtomicUsize>,
    pub(crate) retiring: Arc<AtomicBool>,
    pending_probe: ProbeSlot,
}
#[derive(Clone)]
pub enum Output {
    Binary(Vec<u8>),
    Close(&'static str),
}
struct Session {
    generation: u64,
    admitted: bool,
    instruction: Option<Connection>,
    file: Option<Connection>,
    studio_status: Option<String>,
}
mod read_hold;
mod request_fault;

struct SettingsFault {
    token: u64,
    kind: String,
    phase: &'static str,
    owner: Owner,
    connection: u64,
    expires: tokio::time::Instant,
}

pub struct State {
    pub machine: Machine,
    sessions: HashMap<String, Session>,
    next_connection: u64,
    transfer_serial: u64,
    last_auto_replies: HashMap<Owner, Vec<u8>>,
    counter: u64,
    gates: HashMap<String, bool>,
    pending: HashMap<Owner, u64>,
    resetting: bool,
    settings_fault: Option<SettingsFault>,
    next_settings_fault: u64,
    request_fault: Option<request_fault::RequestFault>,
    next_request_fault: u64,
    read_hold: Option<read_hold::ReadHold>,
    next_read_hold: u64,
}
pub struct Shared {
    pub config: Config,
    pub state: Mutex<State>,
    pub observer: Mutex<Observer>,
    pub(crate) shutdown: Arc<AtomicBool>,
    pub(crate) wake: Notify,
    studio: tokio::sync::Mutex<()>,
}

/// Test-owned independent simulator. Construction opens diagnostics only; it
/// never binds sockets, discovers devices or starts a display/event loop.
/// The output directory must already exist and contain no previous trace files.
pub struct SimulatorHost {
    pub(crate) shared: Arc<Shared>,
    peers: tokio::task::JoinSet<()>,
}

impl SimulatorHost {
    pub fn new(config: Config) -> Result<Self, String> {
        Self::with_shutdown(config, Arc::new(AtomicBool::new(false)))
    }

    pub(crate) fn with_shutdown(config: Config, shutdown: Arc<AtomicBool>) -> Result<Self, String> {
        Ok(Self {
            shared: new_shared(config, shutdown)?,
            peers: tokio::task::JoinSet::new(),
        })
    }

    pub fn connect(
        &mut self,
        client: &str,
        role: crate::memory::Role,
    ) -> Result<crate::memory::MemoryPeer, String> {
        while let Some(result) = self.peers.try_join_next() {
            result.map_err(|e| format!("simulator peer task failed: {e}"))?;
        }
        if self.shared.shutdown.load(Ordering::SeqCst) {
            return Err("simulator host shut down".into());
        }
        if self.peers.len() >= 16 {
            return Err("connection limit".into());
        }
        crate::memory::connect(self.shared.clone(), &mut self.peers, client, role)
    }

    /// Same out-of-band validated controls as the standalone operator socket.
    pub async fn operator(&self, command: &Value) -> Result<Value, String> {
        let response = operator_action(&self.shared, command).await?;
        if response["shutdown"] == true {
            self.stop_peers()?;
        }
        Ok(response)
    }

    /// Drive the standalone runtime's periodic notification publication without
    /// starting a background timer. Machine time advances via operator `advance`;
    /// async deadlines continue to use the owning Tokio runtime's clock.
    pub async fn publish_tick(&self) -> Result<(), String> {
        studio_updates(&self.shared, true, false).await
    }

    pub(crate) fn discard_settings_fault(&self) {
        let discarded = {
            let mut state = self.shared.state.lock().unwrap();
            read_hold::discard(&self.shared, &mut state, "shutdown");
            let token = state.settings_fault.take().map(|fault| fault.token);
            settings_fault_refresh(&mut state);
            token
        };
        if let Some(token) = discarded {
            self.shared.event(
                "settings_fault_discarded",
                json!({"token":token,"reason":"shutdown","semantics":"modelled"}),
            );
        }
    }

    fn stop_peers(&self) -> Result<(), String> {
        self.shared.shutdown.store(true, Ordering::SeqCst);
        self.shared.wake.notify_waiters();
        let state = self
            .shared
            .state
            .lock()
            .map_err(|_| "simulator state poisoned")?;
        for session in state.sessions.values() {
            for peer in [&session.instruction, &session.file].into_iter().flatten() {
                peer.closed.store(true, Ordering::SeqCst);
            }
        }
        self.shared.wake.notify_waiters();
        Ok(())
    }

    /// Join all owned memory peers, aborting and draining after a bounded grace
    /// period if a peer has left its output queue full.
    pub async fn shutdown(&mut self) -> Result<(), String> {
        if let Err(error) = self.stop_peers() {
            self.peers.abort_all();
            while self.peers.join_next().await.is_some() {}
            return Err(error);
        }
        self.discard_settings_fault();
        let joined = timeout(Duration::from_secs(3), async {
            while let Some(result) = self.peers.join_next().await {
                result.map_err(|e| format!("simulator peer task failed: {e}"))?;
            }
            Ok::<(), String>(())
        })
        .await;
        let result = match joined {
            Ok(Ok(())) => Ok(()),
            Ok(Err(error)) => {
                // A failed peer must not leave the rest of the task set alive.
                // Preserve the first failure after completing fail-stop cleanup.
                self.peers.abort_all();
                while self.peers.join_next().await.is_some() {}
                Err(error)
            }
            Err(_) => {
                self.peers.abort_all();
                while self.peers.join_next().await.is_some() {}
                Err("simulator peer shutdown deadline; remaining tasks aborted".into())
            }
        };
        self.shared.observer.lock().unwrap().finish();
        result
    }
}

impl Drop for SimulatorHost {
    fn drop(&mut self) {
        let _ = self.stop_peers();
        // JoinSet's Drop aborts every remaining owned task. Call shutdown() to
        // obtain a joined result and flushed diagnostics before dropping.
    }
}

#[cfg(test)]
mod lifecycle_tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn pending_probe_cleanup_distinguishes_close_from_model_invalidation() {
        use std::future::Future;
        for change in ["close", "expired", "changed"] {
            let output = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../target/reliability/probe-retirement")
                .join(format!("{change}-{:032x}", rand::random::<u128>()));
            std::fs::create_dir_all(&output).unwrap();
            let shared = new_shared(
                Config {
                    output: output.clone(),
                    lifetime: Some(60),
                    port: 0,
                    bind: std::net::Ipv4Addr::LOCALHOST,
                    advertise: std::net::Ipv4Addr::LOCALHOST,
                    automatic_network: false,
                    discovery: false,
                    multicast: false,
                    studio_events: false,
                    record_wire: false,
                    gui: false,
                    manual_clock: true,
                },
                Arc::new(AtomicBool::new(false)),
            )
            .unwrap();
            let (tx, _rx) = mpsc::channel(1);
            let (owner, c) = reserve_connection(
                &shared,
                "test-probe".into(),
                "instruction",
                std::net::Ipv4Addr::LOCALHOST.into(),
                tx,
                Arc::new(AtomicBool::new(false)),
            )
            .unwrap();
            {
                let mut state = shared.state.lock().unwrap();
                state.sessions.get_mut(&owner.0).unwrap().admitted = true;
                state.machine.auto_probe_hold = true;
                state.machine.state["automatic_distance"] = json!({"adapter":"vendor", "owner":owner_value(&owner), "attempt_id":"old", "stage":"probe"});
            }
            let transaction = json!(41);
            let mut probe = Box::pin(wait_probe(&shared, &owner, &c, true, &transaction));
            std::future::poll_fn(|cx| {
                assert!(
                    probe.as_mut().poll(cx).is_pending(),
                    "register held probe before cleanup"
                );
                std::task::Poll::Ready(())
            })
            .await;
            {
                let mut state = shared.state.lock().unwrap();
                if change == "expired" {
                    state.machine.retire_vendor(&owner);
                }
                if change == "changed" {
                    state.machine.state["automatic_distance"]["attempt_id"] = json!("different");
                }
            }
            c.closed.store(true, Ordering::SeqCst);
            // Force the cleanup-before-waiter-resume interleaving, without sleeps.
            retire_connection(&shared, &owner, "instruction", &c, None).await;
            let observed = probe.await;
            assert!(c.pending_probe.lock().unwrap().is_none());
            if change == "close" {
                assert_eq!(observed, Ok(false));
            } else {
                assert!(
                    observed.is_err(),
                    "independent model invalidation survives cleanup: {change}"
                );
            }
            let (tx, _rx) = mpsc::channel(1);
            let (next, next_c) = reserve_connection(
                &shared,
                owner.0.clone(),
                "instruction",
                std::net::Ipv4Addr::LOCALHOST.into(),
                tx,
                Arc::new(AtomicBool::new(false)),
            )
            .unwrap();
            assert!(next.1 > owner.1);
            {
                let mut state = shared.state.lock().unwrap();
                state.sessions.get_mut(&next.0).unwrap().admitted = true;
                state.machine.auto_probe_hold = false;
                state.machine.state["automatic_distance"] = json!({"adapter":"vendor", "owner":owner_value(&next), "attempt_id":"next", "stage":"probe"});
            }
            assert_eq!(
                wait_probe(&shared, &next, &next_c, true, &json!(42)).await,
                Ok(true)
            );
            assert!(next_c.pending_probe.lock().unwrap().is_none());
            // A stale closed owner cannot claim a new held entry, even if the
            // current model is again configured to hold.
            shared.state.lock().unwrap().machine.auto_probe_hold = true;
            assert_eq!(
                wait_probe(&shared, &owner, &c, false, &json!(43)).await,
                Ok(false)
            );
            let rows = std::fs::read_to_string(output.join("trace.jsonl")).unwrap();
            let held = rows
                .lines()
                .map(|line| serde_json::from_str::<Value>(line).unwrap())
                .filter(|row| row["kind"] == "distance_probe_held")
                .collect::<Vec<_>>();
            assert_eq!(held.len(), 1);
            assert_eq!(held[0]["connection"], c.id);
            assert_eq!(held[0]["generation"], owner.1);
            assert_eq!(held[0]["attempt_id"], "old");
            assert_eq!(held[0]["transaction_id"], 41);
            assert_eq!(held[0]["vendor"], true);
            assert!(
                !rows
                    .lines()
                    .any(|line| serde_json::from_str::<Value>(line).unwrap()["kind"]
                        == "distance_probe_released")
            );
            next_c.closed.store(true, Ordering::SeqCst);
            retire_connection(&shared, &next, "instruction", &next_c, None).await;
        }
    }

    #[tokio::test]
    async fn lost_output_receiver_without_explicit_close_remains_an_error() {
        for retiring in [false, true] {
            let (tx, rx) = mpsc::channel(1);
            drop(rx);
            let c = Connection {
                id: 1,
                local_address: std::net::Ipv4Addr::LOCALHOST.into(),
                tx,
                closed: Arc::new(AtomicBool::new(false)),
                pending_writes: Arc::new(AtomicUsize::new(0)),
                retiring: Arc::new(AtomicBool::new(retiring)),
                pending_probe: Arc::new(Mutex::new(None)),
            };
            assert_eq!(bytes(&c, vec![1]).await.unwrap_err(), "connection closed");
            assert_eq!(c.pending_writes.load(Ordering::SeqCst), 0);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn failed_peer_does_not_skip_remaining_task_cleanup() {
        let output = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../target/reliability/host-failure")
            .join(std::process::id().to_string());
        std::fs::create_dir_all(&output).unwrap();
        let mut host = SimulatorHost::new(Config {
            output,
            lifetime: Some(60),
            port: 0,
            bind: std::net::Ipv4Addr::LOCALHOST,
            advertise: std::net::Ipv4Addr::LOCALHOST,
            automatic_network: false,
            discovery: false,
            multicast: false,
            studio_events: false,
            record_wire: false,
            gui: false,
            manual_clock: true,
        })
        .unwrap();
        host.peers.spawn(async { panic!("injected peer failure") });
        host.peers.spawn(std::future::pending());
        tokio::task::yield_now().await;
        assert!(host.shutdown().await.is_err());
        assert!(host.peers.is_empty(), "shutdown left owned tasks undrained");
    }
}

impl Shared {
    pub fn event(&self, kind: &str, fields: Value) {
        let clock = self.state.lock().unwrap().machine.state["clock"]
            .as_u64()
            .unwrap_or(0);
        self.observer.lock().unwrap().event(clock, kind, fields)
    }
    fn live(&self, owner: &Owner, id: u64) -> bool {
        let s = self.state.lock().unwrap();
        s.sessions.get(&owner.0).is_some_and(|v| {
            !s.resetting
                && v.generation == owner.1
                && v.admitted
                && v.instruction.as_ref().is_some_and(|c| {
                    c.id == id
                        && !c.closed.load(Ordering::SeqCst)
                        && !c.retiring.load(Ordering::SeqCst)
                })
        })
    }
    fn connection(&self, owner: &Owner) -> Option<Connection> {
        let s = self.state.lock().unwrap();
        s.sessions
            .get(&owner.0)
            .filter(|v| v.generation == owner.1 && v.admitted)
            .and_then(|v| v.instruction.clone())
    }
    async fn gate(
        &self,
        name: &str,
        owner: &Owner,
        connection: &Connection,
        token: Option<u64>,
    ) -> bool {
        let mut recorded = false;
        loop {
            let notified = self.wake.notified();
            let (open, valid) = {
                let s = self.state.lock().unwrap();
                let same = s.sessions.get(&owner.0).is_some_and(|v| {
                    v.generation == owner.1
                        && v.instruction
                            .as_ref()
                            .is_some_and(|c| c.id == connection.id)
                });
                let mark =
                    token.is_none_or(|t| s.machine.state["marking"]["token"].as_u64() == Some(t));
                (
                    !s.gates.get(name).copied().unwrap_or(false),
                    same && mark && !s.resetting,
                )
            };
            if !valid || connection.closed.load(Ordering::SeqCst) {
                return false;
            }
            if open {
                return true;
            }
            if !recorded {
                self.event("vendor_mark_held", json!({"stage": name, "token": token}));
                recorded = true;
            }
            tokio::select! {_ = notified=>{},_ = sleep(Duration::from_millis(25))=>{}}
        }
    }
}
async fn send(c: &Connection, value: &Value) -> Result<(), String> {
    bytes(c, wire::packet(value)?).await
}
async fn bytes(c: &Connection, data: Vec<u8>) -> Result<(), String> {
    struct PendingWrite<'a>(&'a AtomicUsize);
    impl Drop for PendingWrite<'_> {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Ordering::SeqCst);
        }
    }
    c.pending_writes.fetch_add(1, Ordering::SeqCst);
    let _pending = PendingWrite(&c.pending_writes);
    match c.tx.send(Output::Binary(data)).await {
        Ok(()) => Ok(()),
        // Explicit lifecycle closure closes the receiver to release blocked
        // output. Unexpected receiver loss (even while retiring) is an error.
        Err(_) if c.closed.load(Ordering::SeqCst) => Ok(()),
        Err(_) => Err("connection closed".into()),
    }
}
async fn close(c: &Connection) {
    close_reason(c, "simulator owner retired").await;
}
pub(crate) async fn close_reason(c: &Connection, reason: &'static str) {
    c.retiring.store(true, Ordering::SeqCst);
    let _ = c.tx.send(Output::Close(reason)).await;
}
fn owner_value(owner: &Owner) -> Value {
    json!([owner.0, owner.1])
}
fn clock(s: &State) -> u64 {
    s.machine.state["clock"].as_u64().unwrap_or(0)
}
fn stage(r: &Value) -> Option<&'static str> {
    match (
        r["url"].as_str(),
        r["params"]["type"].as_str(),
        r["data"]["action"].as_str(),
    ) {
        (Some("/v1/peripheral/param"), Some("attitude"), _) => Some("attitude"),
        (Some("/v1/peripheral/param"), Some("workhead_ZHeight"), _) => Some("probe"),
        (Some("/v1/laser-head/parameter"), _, Some("relative_motion")) => Some("recover_relative"),
        (Some("/v1/laser-head/parameter"), _, Some("go_to")) => {
            Some(if r["data"]["waitTime"] == 2000 {
                "touch_move"
            } else {
                "return_absolute"
            })
        }
        _ => None,
    }
}
fn new_shared(config: Config, shutdown: Arc<AtomicBool>) -> Result<Arc<Shared>, String> {
    let mut machine = Machine::new(&config.advertise.to_string());
    machine.studio_events = config.studio_events;
    let observer = Observer::new(&config.output, config.record_wire)?;
    Ok(Arc::new(Shared {
        config: config.clone(),
        state: Mutex::new(State {
            machine,
            sessions: HashMap::new(),
            next_connection: 0,
            transfer_serial: 0,
            last_auto_replies: HashMap::new(),
            counter: 0,
            gates: HashMap::new(),
            pending: HashMap::new(),
            resetting: false,
            settings_fault: None,
            next_settings_fault: 0,
            request_fault: None,
            next_request_fault: 0,
            read_hold: None,
            next_read_hold: 0,
        }),
        observer: Mutex::new(observer),
        shutdown: shutdown.clone(),
        wake: Notify::new(),
        studio: tokio::sync::Mutex::new(()),
    }))
}
pub(crate) fn reserve_connection(
    shared: &Shared,
    client: String,
    role: &str,
    local_address: std::net::IpAddr,
    tx: mpsc::Sender<Output>,
    closed: Arc<AtomicBool>,
) -> Result<(Owner, Connection), String> {
    if client.chars().count() > 128 || !["instruction", "file_stream"].contains(&role) {
        return Err("role schema".into());
    }
    let mut s = shared.state.lock().unwrap();
    if s.resetting {
        return Err("model reset in progress".into());
    }
    if role == "instruction" && s.sessions.values().any(|v| v.instruction.is_some()) {
        return Err("machine instruction owner exists".into());
    }
    if !s.sessions.contains_key(&client) && s.sessions.len() >= 4096 {
        return Err("session limit".into());
    }
    let v = s.sessions.entry(client.clone()).or_insert(Session {
        generation: 0,
        admitted: false,
        instruction: None,
        file: None,
        studio_status: None,
    });
    if (role == "instruction" && v.instruction.is_some())
        || (role == "file_stream" && (v.file.is_some() || !v.admitted))
    {
        return Err("role order or ownership".into());
    }
    if role == "instruction" {
        v.generation += 1;
        v.admitted = false;
        v.studio_status = None;
    }
    let generation = v.generation;
    s.next_connection += 1;
    let id = s.next_connection;
    let c = Connection {
        id,
        local_address,
        tx,
        closed,
        pending_writes: Arc::new(AtomicUsize::new(0)),
        retiring: Arc::new(AtomicBool::new(false)),
        pending_probe: Arc::new(Mutex::new(None)),
    };
    let v = s.sessions.get_mut(&client).unwrap();
    if role == "instruction" {
        v.instruction = Some(c.clone())
    } else {
        v.file = Some(c.clone())
    }
    Ok(((client, generation), c))
}
pub(crate) async fn process_peer(
    shared: &Arc<Shared>,
    owner: &Owner,
    role: &str,
    c: &Connection,
    incoming_rx: &mut mpsc::Receiver<Input>,
) -> (Result<(), String>, Option<u64>) {
    let mut file = FileFlow::default();
    let result = async {
        loop {
            if c.closed.load(Ordering::SeqCst) || !connection_current(shared, owner, role, c.id) { break }
            if c.retiring.load(Ordering::SeqCst) {
                tokio::select! { _ = shared.wake.notified() => {}, _ = sleep(Duration::from_millis(25)) => {} }
                continue;
            }
            if role == "file_stream" {
                file_start(shared, owner, c, &mut file).await?;
                if file.deadline.is_some_and(|end| tokio::time::Instant::now() >= end) {
                    return Err("file receive deadline".into());
                }
            }
            tokio::select! {
                next = incoming_rx.recv() => {
                    match next {
                        Some(Input::Binary(data)) => {
                            shared.observer.lock().unwrap().frame("client → simulator", role, &data, c.id, None);
                            if role == "instruction" { instruction(shared, owner, c, &data).await?; }
                            else { file_frame(shared, owner, c, &mut file, &data).await?; }
                        },
                        None => break,
                        _ => return Err("binary frames required".into()),
                    }
                },
                _ = shared.wake.notified() => {},
                _ = sleep(Duration::from_millis(25)) => {},
            }
        }
        Ok::<(), String>(())
    }.await;
    (result, file.firmware_token)
}
fn connection_current(shared: &Shared, owner: &Owner, role: &str, id: u64) -> bool {
    let s = shared.state.lock().unwrap();
    s.sessions
        .get(&owner.0)
        .filter(|v| v.generation == owner.1)
        .and_then(|v| {
            if role == "instruction" {
                v.instruction.as_ref()
            } else {
                v.file.as_ref()
            }
        })
        .is_some_and(|c| c.id == id)
}
pub(crate) async fn retire_connection(
    shared: &Shared,
    owner: &Owner,
    role: &str,
    c: &Connection,
    firmware_token: Option<u64>,
) {
    let paired = {
        let mut s = shared.state.lock().unwrap();
        let current = s.sessions.get(&owner.0).is_some_and(|v| {
            v.generation == owner.1
                && if role == "instruction" {
                    v.instruction.as_ref()
                } else {
                    v.file.as_ref()
                }
                .is_some_and(|x| x.id == c.id)
        });
        if !current {
            return;
        }
        if role == "instruction" {
            // Preserve independent model failures before lifecycle cleanup erases
            // their evidence. No external operation occurs under this probe lock.
            if let Some(probe) = c.pending_probe.lock().unwrap().as_ref() {
                let reason = if probe.vendor && s.machine.vendor_is_retired(owner) {
                    ProbeRetirement::ModelExpired
                } else if probe.vendor && s.machine.state["automatic_distance"] != probe.initial {
                    ProbeRetirement::AttemptChanged
                } else {
                    ProbeRetirement::ConnectionClosed
                };
                *probe.retirement.lock().unwrap() = Some(reason);
            }
            s.machine.retire_firmware_staging(owner, None);
        } else if firmware_token.is_some() {
            s.machine.retire_firmware_staging(owner, firmware_token);
        }
        let v = s.sessions.get_mut(&owner.0).unwrap();
        let paired = if role == "instruction" {
            v.instruction = None;
            v.admitted = false;
            v.file.take()
        } else {
            v.file = None;
            None
        };
        if role == "instruction" {
            s.machine.retire_home(owner);
            if s.machine.state["marking"]["owner"] == owner_value(owner) {
                s.machine.retire_marking()
            }
            if s.machine.state["automatic_distance"]["owner"] == owner_value(owner) {
                s.machine.state["automatic_distance"] = Value::Null;
            }
            if s.machine.state["transfer"]["owner"] == owner_value(owner) {
                s.machine.state["transfer"] = Value::Null;
            }
            if s.machine.state["frame_preflight"] == owner_value(owner) {
                s.machine.state["frame_preflight"] = Value::Null;
            }
            s.machine.clear_vendor_retired(owner);
        }
        if s.settings_fault
            .as_ref()
            .is_some_and(|f| f.owner == *owner && f.connection == c.id)
        {
            s.settings_fault = None;
        }
        settings_fault_refresh(&mut s);
        read_hold::refresh(shared, &mut s);
        if let Some(activation) = request_fault::discard(&mut s, owner, c.id) {
            shared.observer.lock().unwrap().event(s.machine.state["clock"].as_u64().unwrap_or(0), "request_fault_discarded", json!({"activation":activation,"reason":"owner_retired","connection":c.id,"generation":owner.1,"semantics":"modelled"}));
        }
        s.pending.remove(owner);
        paired
    };
    shared.wake.notify_waiters();
    if let Some(paired) = paired {
        close(&paired).await;
    }
    shared.event("disconnect", json!({"role":role}));
}
#[derive(Default)]
struct FileFlow {
    serial: Option<u64>,
    raw: Vec<u8>,
    window: Option<(usize, usize)>,
    next_window: usize,
    descriptor: Value,
    firmware_token: Option<u64>,
    deadline: Option<tokio::time::Instant>,
}
async fn file_start(
    shared: &Shared,
    owner: &Owner,
    c: &Connection,
    flow: &mut FileFlow,
) -> Result<(), String> {
    let request = {
        let mut s = shared.state.lock().unwrap();
        let a = &s.machine.state["firmware_attempt"];
        if flow.window.is_none()
            && a["owner"] == owner_value(owner)
            && ["ready", "staging", "staged"].contains(&a["phase"].as_str().unwrap_or(""))
        {
            flow.firmware_token = a["token"].as_u64();
        }
        let t = &s.machine.state["transfer"];
        if t["owner"] == owner_value(owner) && t["phase"] == "negotiated" {
            let serial = s.transfer_serial;
            let t = t.clone();
            let size = t["filesize"].as_u64().ok_or("transfer size")? as usize;
            let limit = if t["filetype"] == 2 {
                crate::model::MAX_FIRMWARE_BYTES as usize
            } else {
                wire::MAX_BODY
            };
            if size == 0 || size > limit {
                return Err("transfer limit".into());
            }
            flow.serial = Some(serial);
            flow.raw = vec![0; size];
            flow.descriptor = t;
            flow.next_window = 0;
            s.machine.state["transfer"]["phase"] = json!("receiving");
            next_window(flow)?
        } else {
            None
        }
    };
    if let Some(request) = request {
        bytes(c, request).await?;
    }
    Ok(())
}
fn next_window(flow: &mut FileFlow) -> Result<Option<Vec<u8>>, String> {
    let size = flow.raw.len();
    let mid = size / 2;
    // Preserve the original two reversed windows for small fixtures. Large
    // images use reversed, bounded windows; wire lengths have only three bytes.
    const WINDOW_BYTES: usize = 512 * 1024;
    let windows = if size <= wire::MAX_BODY {
        2
    } else {
        size.div_ceil(WINDOW_BYTES)
    };
    while flow.next_window < windows {
        let (start, end) = if size > wire::MAX_BODY {
            let end = size - flow.next_window * WINDOW_BYTES;
            (end.saturating_sub(WINDOW_BYTES), end)
        } else if flow.next_window == 0 {
            (mid, size)
        } else {
            (0, mid)
        };
        flow.next_window += 1;
        if start == end {
            continue;
        }
        flow.window = Some((start, end));
        flow.deadline = Some(tokio::time::Instant::now() + Duration::from_secs(15));
        let mut request = vec![
            1,
            flow.descriptor["channel"].as_u64().ok_or("channel")? as u8,
        ];
        let offset = (start as u64).to_be_bytes();
        request.extend_from_slice(&offset[3..]);
        let len = (end - start).to_be_bytes();
        request.extend_from_slice(&len[len.len() - 3..]);
        return wire::encode(33, &request).map(Some);
    }
    flow.window = None;
    flow.deadline = None;
    Ok(None)
}
async fn file_frame(
    shared: &Shared,
    owner: &Owner,
    c: &Connection,
    flow: &mut FileFlow,
    frame: &[u8],
) -> Result<(), String> {
    let (kind, body) = wire::decode(frame)?;
    if flow.window.is_some() {
        flow.deadline = Some(tokio::time::Instant::now() + Duration::from_secs(15));
    }
    if kind == 33 && body == [2] {
        return bytes(c, wire::encode(33, &[0x82])?).await;
    }
    let Some((offset, end)) = flow.window else {
        return Err("file maintenance".into());
    };
    {
        let s = shared.state.lock().unwrap();
        if s.transfer_serial != flow.serial.ok_or("transfer lease")?
            || s.machine.state["transfer"]["phase"] != "receiving"
            || s.machine.state["transfer"]["owner"] != owner_value(owner)
        {
            return Err("abandoned transfer".into());
        }
    }
    let wanted = flow.descriptor["channel"].as_u64().unwrap_or(0) as u8;
    let actual = body
        .get(2..7)
        .map(|b| b.iter().fold(0usize, |v, b| (v << 8) | usize::from(*b)));
    if kind != 0xa1
        || body.len() < 8
        || body[..2] != [0x81, wanted]
        || actual != Some(offset)
        || body.len() - 7 > (end - offset).min(1024)
    {
        return Err("chunk channel or window".into());
    }
    let next = offset + body.len() - 7;
    flow.raw[offset..next].copy_from_slice(&body[7..]);
    flow.window = Some((next, end));
    if next < end {
        return Ok(());
    }
    if let Some(request) = next_window(flow)? {
        return bytes(c, request).await;
    }
    let md5 = format!("{:x}", md5::Md5::digest(&flow.raw));
    if flow.descriptor["digestdata"] != md5 {
        return Err("MD5".into());
    }
    let sha = format!("{:x}", Sha256::digest(&flow.raw));
    let firmware = flow.descriptor["firmware_token"].as_u64();
    if firmware.is_none() {
        if flow.descriptor["filename"] == "tmp.gcode" && flow.descriptor["frame"] != true {
            validate_archive(&flow.raw)?;
        } else {
            std::str::from_utf8(&flow.raw).map_err(|e| e.to_string())?;
        }
    }
    let preview = if firmware.is_none() {
        let origin = {
            let s = shared.state.lock().unwrap();
            [
                s.machine.state["position"]["X"].as_f64().unwrap_or(0.0),
                s.machine.state["position"]["Y"].as_f64().unwrap_or(0.0),
            ]
        };
        Some(if flow.descriptor["frame"] == true {
            crate::toolpath::Preview::from_frame_transfer_at(&flow.raw, origin)
        } else {
            crate::toolpath::Preview::from_transfer_at(&flow.raw, origin)
        })
    } else {
        None
    };
    {
        let mut s = shared.state.lock().unwrap();
        if Some(s.transfer_serial) != flow.serial
            || s.machine.state["transfer"]["phase"] != "receiving"
            || s.machine.state["transfer"]["owner"] != owner_value(owner)
        {
            return Err("abandoned transfer".into());
        }
        if let Some(token) = firmware {
            let a = &s.machine.state["firmware_attempt"];
            if a["token"] != token
                || a["owner"] != owner_value(owner)
                || a["phase"] != "staging"
                || a["plan"]["sha256"] != sha
            {
                return Err("firmware plan digest or retired attempt".into());
            }
            let a = &mut s.machine.state["firmware_attempt"];
            a["phase"] = json!("staged");
            a["staged_sha256"] = json!(sha);
            a["staged_md5"] = json!(md5);
            a["staged_size"] = json!(flow.raw.len());
        }
        if let Some(preview) = preview {
            s.machine.install_preview(preview);
        }
        // Firmware is opaque. Keep its digest/length receipt and last-transfer
        // artifact without a redundant base64 copy in internal model state.
        s.machine.state["transfer"]["bytes"] = if firmware.is_some() {
            Value::Null
        } else {
            json!(STANDARD.encode(&flow.raw))
        };
        s.machine.state["transfer"]["phase"] = json!("complete");
        std::fs::write(shared.config.output.join("last-transfer.bin"), &flow.raw)
            .map_err(|e| e.to_string())?;
    }
    shared.event(
        "transfer_complete",
        json!({"bytes":flow.raw.len(),"sha256":sha}),
    );
    if let Some(token) = firmware {
        shared.event(
            "firmware_staged",
            json!({"token":token,"sha256":sha,"bytes":flow.raw.len()}),
        );
    }
    send(
        c,
        &json!({"url":"/v1/filetransfer/finish","data":{"channel":wanted,"code":0}}),
    )
    .await
}
fn validate_archive(raw: &[u8]) -> Result<(), String> {
    let mut zip = zip::ZipArchive::new(Cursor::new(raw)).map_err(|e| e.to_string())?;
    let names = zip
        .file_names()
        .map(|name| name.map(|name| name.into_owned()))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    let task = [
        "1-laser_gcode.txt",
        "1-regular-hot_pan_gcode.txt",
        "1-medium-hot_pan_gcode.txt",
        "1-bold-hot_pan_gcode.txt",
    ];
    if names.len() != 2
        || !names.contains(&"describe.json".into())
        || !names.iter().any(|name| task.contains(&name.as_str()))
    {
        return Err("archive resources".into());
    }
    let mut total = 0usize;
    for name in names {
        let mut body = Vec::new();
        zip.by_name(&name)
            .map_err(|e| e.to_string())?
            .take((wire::MAX_BODY + 1) as u64)
            .read_to_end(&mut body)
            .map_err(|e| e.to_string())?;
        total += body.len();
        if total > wire::MAX_BODY {
            return Err("archive resources".into());
        }
        if name == "describe.json" {
            wire::parse(&body)?;
        } else {
            std::str::from_utf8(&body).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}
pub(crate) async fn studio_updates(shared: &Shared, head: bool, late: bool) -> Result<(), String> {
    let _guard = shared.studio.lock().await;
    let targets = {
        let s = shared.state.lock().unwrap();
        s.sessions
            .iter()
            .filter_map(|(id, v)| {
                v.instruction
                    .clone()
                    .filter(|_| v.admitted)
                    .map(|c| ((id.clone(), v.generation), c))
            })
            .collect::<Vec<_>>()
    };
    for (owner, c) in targets {
        if !shared.live(&owner, c.id) {
            continue;
        }
        let reports = {
            let mut s = shared.state.lock().unwrap();
            let m = &s.machine;
            let status = m.state["status"].as_str().unwrap_or("IDLE").to_owned();
            let marking = m.state["marking"]["adapter"] == "vendor"
                && m.state["marking"]["owner"] == owner_value(&owner);
            let runtime = m.runtime_info();
            let pos = m.state["position"].clone();
            let time = clock(&s);
            let mut reports = Vec::new();
            if !shared.config.studio_events {
                if head {
                    reports.push((json!({"type":"event","url":"/simulator/modelled-status","data":{"status":status}}),String::new(),"modelled"));
                }
                reports
            } else {
                let mode = &runtime["curMode"];
                let info = json!({"mode": mode["mode"], "subMode": mode["subMode"],
                                  "taskId": mode["taskId"], "timeUse": time / 1000});
                let previous = s
                    .sessions
                    .get(&owner.0)
                    .and_then(|v| v.studio_status.as_deref());
                let mut items = Vec::new();
                if late {
                    items.push((
                        "REPORT",
                        "/work/mode",
                        "STATUS_CONTROLLER",
                        "WORK_FINISHED",
                        info.clone(),
                        "modelled-late-fault",
                    ));
                } else if previous != Some(&status) && !marking {
                    items.push((
                        "REPORT",
                        "/work/mode",
                        "STATUS_CONTROLLER",
                        "MODE_CHANGE",
                        info.clone(),
                        "observed-idle-shape-modelled-values",
                    ));
                    if status.starts_with("WORK_") {
                        items.push((
                            "REPORT",
                            "/work/mode",
                            "STATUS_CONTROLLER",
                            status.as_str(),
                            info,
                            "source-payload-modelled-envelope",
                        ));
                    }
                }
                if head {
                    items.push((
                        "NOTIFY",
                        "/laser_head/status",
                        "LASER_HEAD",
                        "MODE_REPORT",
                        json!({"x":pos["X"],"y":pos["Y"]}),
                        "observed-shape-modelled-position",
                    ));
                }
                for (method, url, module, token, info, provenance) in items {
                    s.counter = s.counter % 65500 + 1;
                    reports.push((json!({"type":"request","method":method,"url":url,"params":{},"data":{"level":"notice","module":module,"type":token,"info":info},"timestamp":1_700_000_000_000_u64+time,"transactionId":s.counter}),token.to_owned(),provenance));
                }
                if !late {
                    s.sessions.get_mut(&owner.0).unwrap().studio_status = Some(status.clone());
                }
                reports
            }
        };
        for (value, token, provenance) in reports {
            if value["data"]["module"] == "STATUS_CONTROLLER"
                && !shared.gate("startup", &owner, &c, None).await
            {
                break;
            }
            send(&c, &value).await?;
            if value["url"] == "/simulator/modelled-status" {
                shared.event(
                    "modelled_status_sent",
                    json!({"status":value["data"]["status"]}),
                );
            }
            if !token.is_empty() {
                shared.event("studio_event_sent",json!({"route":value["url"],"token":token,"provenance":provenance,"generation":owner.1}));
            }
        }
    }
    Ok(())
}
// Retain values only for the three modelled settings-write tuples. This is
// trace sanitization, not command admission or proof of a successful write.
fn traceable_settings_write(r: &Value) -> bool {
    if r["method"] != "PUT" || r["params"] != json!({}) {
        return false;
    }
    let Some(data) = r["data"].as_object() else {
        return false;
    };
    if data.len() != 3
        || data.get("alias") != Some(&json!("config"))
        || data.get("type") != Some(&json!("user"))
    {
        return false;
    }
    let Some(kv) = data.get("kv").and_then(Value::as_object) else {
        return false;
    };
    if kv.len() == 1 {
        return kv.iter().all(|(key, value)| {
            matches!(key.as_str(), "airassistCut" | "airassistGrave")
                && value.as_u64().is_some_and(|value| value <= 4)
        });
    }
    kv.len() == 2
        && kv
            .get("purifierTimeout")
            .and_then(Value::as_u64)
            .is_some_and(|value| (1..=600).contains(&value))
        && kv.get("purifierTimeout") == kv.get("EXTPurifierTimeout")
}

fn startup_trace(r: &Value) -> Option<Value> {
    let route = r["url"].as_str()?;
    if ![
        "/v1/device/machineInfo",
        "/v1/device/runtime-infos",
        "/v1/device/statistics",
        "/v1/device/configs",
        "/v1/peripheral/param",
        "/v1/laser-head/parameter",
        "/v1/parts/control",
    ]
    .contains(&route)
    {
        return None;
    }
    fn kind(v: &Value) -> &'static str {
        match v {
            Value::Null => "NoneType",
            Value::Bool(_) => "bool",
            Value::String(_) => "str",
            Value::Number(n) if n.is_i64() || n.is_u64() => "int",
            Value::Number(_) => "float",
            Value::Object(_) => "dict",
            Value::Array(_) => "list",
        }
    }
    fn literal(v: &Value, allowed: &[&str]) -> Value {
        if v.as_str().is_some_and(|v| allowed.contains(&v)) {
            v.clone()
        } else {
            json!({"redacted":true,"type":kind(v)})
        }
    }
    let mut result = json!({"schema":"lasercraft.simulator.startup-trace.v1","route":route,"method":literal(&r["method"],&["GET","POST","PUT","DELETE"])});
    for name in ["params", "data"] {
        let value = &r[name];
        let Some(object) = value.as_object() else {
            result[name] = json!({"redacted":true,"type":kind(value)});
            continue;
        };
        let mut kept = serde_json::Map::new();
        for (key, allowed) in [
            (
                "action",
                vec!["get", "getResetInterrupt", "is_homeing", "get_coord"],
            ),
            (
                "type",
                if name == "params" {
                    vec![
                        "heighten",
                        "gap",
                        "machine_lock",
                        "smoking_fan",
                        "ext_purifier",
                        "drawer",
                        "airassist",
                        "workhead_ID",
                        "adsorption_mat",
                        "position",
                        "crossred_Offset",
                    ]
                } else {
                    vec!["user"]
                },
            ),
            ("alias", vec!["config"]),
        ] {
            if let Some(v) = object.get(key) {
                kept.insert(key.into(), literal(v, &allowed));
            }
        }
        if route == "/v1/device/configs"
            && name == "data"
            && let Some(v) = object.get("kv")
        {
            let keys = [
                "fillLightBrightness",
                "purifierTimeout",
                "workingMode",
                "flameLevelHLSelect",
                "airassistCut",
                "airassistGrave",
                "EXTPurifierTimeout",
                "purifierSpeed",
                "purifierBlockAlarm",
                "beepEnable",
                "taskId",
                "adsorptionMatAutoControl",
                "isAbnormalShakingMachine",
                "flameLevel1ValueH",
                "flameLevel1ValueL",
                "photoCalibrationValue",
            ];
            kept.insert(
                "kv".into(),
                if let Some(a) = v.as_array() {
                    Value::Array(a.iter().take(32).map(|v| literal(v, &keys)).collect())
                } else if traceable_settings_write(r) {
                    v.clone()
                } else {
                    json!({"redacted":true,"type":kind(v)})
                },
            );
            if let Some(a) = v.as_array().filter(|a| a.len() > 32) {
                kept.insert("kv_truncated_count".into(), json!(a.len() - 32));
            }
        }
        if route == "/v1/parts/control" && name == "data" {
            if let Some(v) = object.get("link") {
                kept.insert("link".into(), json!({"redacted":true,"type":kind(v)}));
            }
            if let Some(v) = object.get("data_b64") {
                kept.insert("data_b64".into(),match v.as_str().and_then(|v|STANDARD.decode(v).ok()){Some(raw)=>json!({"decoded_length":raw.len(),"decoded_sha256":format!("{:x}",Sha256::digest(&raw))}),None=>json!({"redacted":true,"invalid_base64":true})});
            }
        }
        let unknown = object.keys().filter(|k| !kept.contains_key(*k)).count();
        kept.insert("unlisted_field_count".into(), json!(unknown));
        result[name] = Value::Object(kept);
    }
    Some(result)
}
fn settings_fault_refresh(s: &mut State) {
    let stale = s.settings_fault.as_ref().is_some_and(|fault| {
        tokio::time::Instant::now() >= fault.expires
            || s.resetting
            || !s.sessions.get(&fault.owner.0).is_some_and(|session| {
                session.admitted
                    && session.generation == fault.owner.1
                    && session.instruction.as_ref().is_some_and(|c| {
                        c.id == fault.connection
                            && !c.closed.load(Ordering::SeqCst)
                            && !c.retiring.load(Ordering::SeqCst)
                    })
            })
    });
    if stale {
        s.settings_fault = None;
    }
    s.machine.state["settings_fault"] = s.settings_fault.as_ref().map_or(Value::Null, |fault|
        json!({"token":fault.token,"kind":fault.kind,"phase":fault.phase,"semantics":"modelled"}));
}
fn settings_aggregate_read(r: &Value) -> bool {
    r["method"] == "GET"
        && r["url"] == "/v1/device/configs"
        && r["params"] == json!({})
        && r["data"]
            == json!({"alias":"config","type":"user","kv":["fillLightBrightness","purifierTimeout","workingMode","flameLevelHLSelect","airassistCut","airassistGrave","EXTPurifierTimeout","purifierSpeed","purifierBlockAlarm","beepEnable","taskId","adsorptionMatAutoControl","isAbnormalShakingMachine","flameLevel1ValueH","flameLevel1ValueL"]})
}
async fn settings_fault_reply(
    shared: &Shared,
    owner: &Owner,
    c: &Connection,
    r: &Value,
) -> Result<bool, String> {
    let selected = {
        let mut s = shared.state.lock().unwrap();
        settings_fault_refresh(&mut s);
        let Some(fault) = s.settings_fault.as_ref() else {
            return Ok(false);
        };
        if fault.owner != *owner || fault.connection != c.id {
            return Ok(false);
        }
        let token = fault.token;
        let kind = fault.kind.clone();
        let phase = fault.phase;
        let admitted = s
            .sessions
            .get(&owner.0)
            .is_some_and(|v| v.admitted && v.generation == owner.1);
        if phase == "readback" && settings_aggregate_read(r) {
            // Normal getter admission must still succeed; malformed/refused requests do not consume the gate.
            if s.machine.instruction(r, admitted, owner, false).is_err() {
                return Ok(false);
            }
            s.settings_fault = None;
            settings_fault_refresh(&mut s);
            Some((token, kind, phase))
        } else if phase == "armed"
            && s.machine
                .validate_settings_write(r, admitted, owner)
                .is_ok()
        {
            if kind != "refuse_write" {
                s.machine.instruction(r, admitted, owner, false)?;
            }
            if kind == "hold_write_ack" || kind == "disconnect_readback" {
                let fault = s.settings_fault.as_mut().unwrap();
                fault.phase = if kind == "hold_write_ack" {
                    "holding"
                } else {
                    "readback"
                };
                fault.expires = tokio::time::Instant::now()
                    + Duration::from_secs(if kind == "hold_write_ack" { 5 } else { 30 });
            } else {
                s.settings_fault = None;
            }
            settings_fault_refresh(&mut s);
            Some((token, kind, "write"))
        } else {
            None
        }
    };
    let Some((token, kind, phase)) = selected else {
        return Ok(false);
    };
    shared.event("settings_fault_applied",json!({"token":token,"kind":kind,"phase":phase,"transaction_id":r["transactionId"],"semantics":"modelled"}));
    if kind == "drop_write_ack" {
        // The independently validated write already changed model state. Keep
        // serving other traffic, but never acknowledge or replay this write.
        shared.event("settings_ack_withheld", json!({"token":token,"transaction_id":r["transactionId"],"connection":c.id,"generation":owner.1,"semantics":"modelled"}));
        return Ok(true);
    }
    if phase == "readback" || kind == "disconnect_after_write" {
        close(c).await;
        return Err("modelled settings fault disconnect".into());
    }
    if kind == "hold_write_ack" {
        loop {
            let notified = shared.wake.notified();
            let state = {
                let mut s = shared.state.lock().unwrap();
                settings_fault_refresh(&mut s);
                let phase = s
                    .settings_fault
                    .as_ref()
                    .filter(|f| f.token == token && f.owner == *owner && f.connection == c.id)
                    .map(|f| f.phase);
                if phase == Some("released") {
                    // Consume only the checked gate, atomically with its live-owner/deadline check.
                    s.settings_fault = None;
                    settings_fault_refresh(&mut s);
                }
                phase
            };
            if shared.shutdown.load(Ordering::SeqCst)
                || !shared.live(owner, c.id)
                || state.is_none()
            {
                {
                    let mut s = shared.state.lock().unwrap();
                    if s.settings_fault.as_ref().is_some_and(|f| f.token == token) {
                        s.settings_fault = None;
                    }
                    settings_fault_refresh(&mut s);
                }
                shared.event("settings_fault_discarded",json!({"token":token,"reason":"deadline_or_owner_retired","semantics":"modelled"}));
                close(c).await;
                // Leave the instruction loop so existing bounded writer/reader teardown runs,
                // even when the peer never acknowledges our WebSocket close.
                return Err("modelled settings hold retired".into());
            }
            if state == Some("released") {
                break;
            }
            tokio::select! { _=notified=>{}, _=sleep(Duration::from_millis(25))=>{} }
        }
    }
    let code = if kind == "refuse_write" { -1 } else { 0 };
    send(c,&json!({"type":"response","transactionId":r["transactionId"],"code":code,"message":"","data":{}})).await?;
    shared.event("settings_fault_reply",json!({"token":token,"transaction_id":r["transactionId"],"code":code,"semantics":"modelled"}));
    Ok(true)
}

fn take_fault(s: &mut State, r: &Value, vendor_stage: Option<&str>) -> Option<String> {
    let mut fault = s.machine.state["fault"].take().as_str().map(str::to_owned);
    let stage = vendor_stage.or_else(|| r["params"]["action"].as_str());
    if (r["url"] == wire::AUTO_ROUTE || vendor_stage.is_some())
        && stage.is_some_and(|v| s.machine.state["auto_fault"]["stage"] == v)
    {
        fault = s.machine.state["auto_fault"]["kind"]
            .as_str()
            .map(str::to_owned);
        s.machine.state["auto_fault"] = Value::Null;
    }
    fault
}
async fn instruction(
    shared: &Shared,
    owner: &Owner,
    c: &Connection,
    frame: &[u8],
) -> Result<(), String> {
    let (kind, body) = wire::decode(frame)?;
    if kind != 4 {
        return Err("instruction kind".into());
    }
    let r = wire::parse(body)?;
    let id = r["transactionId"]
        .as_u64()
        .filter(|v| *v <= 65510)
        .ok_or("request id")?;
    if wire::unsupported_number(&r) {
        let automatic = r["url"] == wire::AUTO_ROUTE;
        let mut reply = json!({"type":"response","transactionId":id,"code":if automatic{409}else{-1},"message":if automatic{"model_refusal"}else{""},"data":if automatic{json!({"schema":"lasercraft.simulator.automatic-distance.v1","attempt_id":r["data"]["attempt_id"],"action":r["params"]["action"],"result":null})}else{json!({})}});
        if automatic {
            reply["url"] = json!(wire::AUTO_ROUTE);
        }
        return send(c, &reply).await;
    }

    if read_hold::wait(shared, owner, c, &r).await? == read_hold::WaitOutcome::OwnerClosed {
        return Ok(());
    }
    let selected_fault = request_fault::take(shared, owner, c, &r);
    if let Some(fault) = selected_fault.as_deref() {
        if fault == "disconnect" {
            close(c).await;
            return Ok(());
        }
        if fault == "position-invalid-axis" {
            // Modelled malformed observation, not an observed firmware claim.
            return send(c, &json!({"type":"response","transactionId":id,"code":0,"message":"","data":{"X":"NaN","Y":20.0}})).await;
        }
        if fault == "malformed" {
            // Valid independent envelope, deliberately invalid JSON payload.
            return bytes(c, wire::encode(4, b"{")?).await;
        }
        // Runtime-only timing/correlation selections use the existing modelled
        // generic late/wrong-id paths below; the fired receipt binds this owner.
    }
    let diagnostic = startup_trace(&r);
    if let Some(v) = &diagnostic {
        shared.event("startup_request", json!({"transaction_id":id,"tuple":v}));
    }
    if r["url"] == "/v1/laser-head/parameter" && r["data"]["action"] == "go_home" {
        return vendor_home_reply(shared, owner, c, &r).await;
    }
    if r["url"] == "/v1/peripheral/param" && r["params"] == json!({"type":"calibrate_area"}) {
        return vendor_mark_reply(shared, owner, c, &r).await;
    }
    if let Some(stage) = stage(&r) {
        return vendor_distance_reply(shared, owner, c, &r, stage).await;
    }
    if settings_fault_reply(shared, owner, c, &r).await? {
        return Ok(());
    }
    let automatic = r["url"] == wire::AUTO_ROUTE;
    let fault = selected_fault.or_else(|| {
        let mut s = shared.state.lock().unwrap();
        take_fault(&mut s, &r, None)
    });
    if fault.as_deref() == Some("disconnect") {
        close(c).await;
        return Ok(());
    }
    let late_point = {
        let s = shared.state.lock().unwrap();
        let m = &s.machine.state["marking"];
        if fault.as_deref() == Some("mark-late-degenerate")
            && r["url"] == wire::MARKING_ROUTE
            && r["params"]["action"] == "end"
        {
            if m["first_point_mm"].is_null() {
                return Err("late point requires captured rectangle".into());
            }
            Some(
                json!({"type":"event","url":wire::MARKING_ROUTE,"data":{"schema":"lasercraft.simulator.marking.v1","event":"point","marking_id":m["marking_id"],"sequence":m["sequence"].as_u64().unwrap_or(0)+1,"x_mm":m["first_point_mm"]["X"],"y_mm":s.machine.state["position"]["Y"]}}),
            )
        } else if fault.as_deref() == Some("mark-late-collinear")
            && r["url"] == wire::CIRCLE_ROUTE
            && r["params"]["action"] == "end"
        {
            let p = m["model_capture_points"]
                .as_array()
                .filter(|v| v.len() == 3)
                .ok_or("late Circle point requires three captures")?;
            let x = 2.0 * p[1]["x"].as_f64().ok_or("x")? - p[0]["x"].as_f64().ok_or("x")?;
            let y = 2.0 * p[1]["y"].as_f64().ok_or("y")? - p[0]["y"].as_f64().ok_or("y")?;
            if !(0.0..=300.0).contains(&x) || !(0.0..=300.0).contains(&y) {
                return Err("late Circle point outside model bed".into());
            }
            Some(
                json!({"type":"event","url":wire::CIRCLE_ROUTE,"data":{"schema":"lasercraft.simulator.marking.v2","event":"point","marking_id":m["marking_id"],"sequence":m["sequence"].as_u64().unwrap_or(0)+1,"x_mm":x,"y_mm":y}}),
            )
        } else {
            None
        }
    };
    let result = {
        let mut s = shared.state.lock().unwrap();
        let admitted = s
            .sessions
            .get(&owner.0)
            .is_some_and(|v| v.admitted && v.generation == owner.1);
        if fault.as_deref() == Some("refuse") {
            if automatic
                && r["params"]["action"] == "attitude"
                && s.machine.state["automatic_distance"]["owner"] == owner_value(owner)
                && s.machine.state["automatic_distance"]["attempt_id"] == r["data"]["attempt_id"]
            {
                s.machine.state["automatic_distance"] = Value::Null;
            }
            Err("injected refusal".into())
        } else {
            let result = s.machine.instruction(&r, admitted, owner, false);
            if result.is_ok() {
                if r["url"] == "/v1/user/parity" {
                    s.sessions.get_mut(&owner.0).unwrap().admitted = true;
                }
                if r["url"] == "/v1/filetransfer/upload" {
                    s.machine
                        .install_preview(Err("Waiting for uploaded job".into()));
                    s.transfer_serial += 1;
                }
            }
            result
        }
    };
    let (mut data, code) = match result {
        Ok(v) => {
            let _ = studio_updates(shared, false, false).await;
            (v, 0)
        }
        Err(e) => {
            shared.event("refused", json!({"reason":e}));
            (
                if automatic {
                    json!({"schema":"lasercraft.simulator.automatic-distance.v1","attempt_id":r["data"]["attempt_id"],"action":r["params"]["action"],"result":null})
                } else {
                    json!({})
                },
                if automatic { 409 } else { -1 },
            )
        }
    };
    if fault.as_deref() == Some("runtime-wrong-task")
        && code == 0
        && r["url"] == "/v1/device/runtime-infos"
    {
        let actual_task = data["curMode"]["taskId"].clone();
        data["curMode"]["taskId"] = json!("modelled-wrong-task");
        shared.event("runtime_wrong_task_injected",json!({"connection":c.id,"generation":owner.1,"transaction_id":id,"actual_task_id":actual_task,"reported_task_id":data["curMode"]["taskId"],"semantics":"modelled"}));
    }
    if fault.as_deref() == Some("runtime-unknown-mode")
        && code == 0
        && r["url"] == "/v1/device/runtime-infos"
    {
        data["curMode"]["mode"] = json!("P_MODELLED_UNKNOWN");
        shared.event("runtime_unknown_mode_injected",json!({"connection":c.id,"generation":owner.1,"transaction_id":id,"semantics":"modelled"}));
    }
    if shared.config.automatic_network && code == 0 && r["url"] == "/v1/device/machineInfo" {
        data["ip"]["wlan0-ip"] = json!(c.local_address.to_string());
    }
    let mut reply = json!({"type":"response","transactionId":id+u64::from(fault.as_deref()==Some("wrong-id")),"code":code,"message":if automatic&&code==409{"model_refusal"}else{""},"data":data});
    if r["url"] == wire::CIRCLE_ROUTE && code == 0 {
        match fault.as_deref() {
            Some("mark-reply-wrong-id") => reply["data"]["marking_id"] = json!("stale-marking-id"),
            Some("mark-reply-wrong-schema") => {
                reply["data"]["schema"] = json!("lasercraft.simulator.marking.v1")
            }
            Some("mark-reply-wrong-type") => reply["type"] = json!("event"),
            Some("mark-reply-wrong-phase") => {
                reply["data"]["state"] = json!(if r["params"]["action"] == "end" {
                    "collecting"
                } else {
                    "review"
                })
            }
            Some("mark-reply-refuse") => reply["code"] = json!(-1),
            _ => {}
        }
    }
    if automatic {
        reply["url"] = json!(wire::AUTO_ROUTE);
        match fault.as_deref() {
            Some("wrong-schema") => reply["data"]["schema"] = json!("wrong.schema"),
            Some("wrong-action") => reply["data"]["action"] = json!("inspect"),
            Some("wrong-route") => reply["url"] = json!("/wrong"),
            Some("wrong-attempt") => reply["data"]["attempt_id"] = json!("wrong-attempt"),
            Some("malformed") => {
                reply["data"].as_object_mut().unwrap().remove("result");
            }
            Some("probe-string") => reply["data"]["result"]["value"] = json!("NaN"),
            Some("probe-null") => reply["data"]["result"]["value"] = Value::Null,
            Some("status-non-idle") => reply["data"]["result"]["status"] = json!("working"),
            _ => {}
        }
    }
    if code == 0
        && let Some(v) = late_point
    {
        send(c, &v).await?;
        shared.event("mark_late_before_end_reply",json!({"marking_id":v["data"]["marking_id"],"sequence":v["data"]["sequence"],"route":v["url"]}));
    }
    if automatic && fault.as_deref() == Some("duplicate-old") {
        let old = shared
            .state
            .lock()
            .unwrap()
            .last_auto_replies
            .get(owner)
            .cloned();
        if let Some(old) = old {
            bytes(c, old).await?;
        }
    }
    if automatic && matches!(fault.as_deref(), Some("event" | "timeout")) {
        if fault.as_deref() == Some("event") {
            send(c,&json!({"type":"event","url":wire::AUTO_ROUTE,"data":{"notice":"no acknowledgement"}})).await?;
        }
        shared.event("request",json!({"route":r["url"],"action":r["params"]["action"],"result":if fault.as_deref()==Some("event"){"event_without_reply"}else{"withheld_reply"}}));
        sleep(Duration::from_secs(if r["params"]["action"] == "probe" {
            16
        } else {
            9
        }))
        .await;
        return Ok(());
    }
    if automatic
        && r["params"]["action"] == "probe"
        && !wait_probe(shared, owner, c, false, &r["transactionId"]).await?
    {
        return Ok(());
    }
    if fault.as_deref() == Some("late") {
        let delay = sleep(Duration::from_secs(10));
        tokio::pin!(delay);
        shared.event("instruction_delay_started", json!({"connection":c.id,"generation":owner.1,"transaction_id":id,"delay_ms":10000,"semantics":"modelled"}));
        loop {
            // Register before checking closure so a retiring owner cannot lose
            // its wake between the check and this task going pending. The same
            // host path serves memory and standalone WebSocket adapters.
            let notified = shared.wake.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if shared.shutdown.load(Ordering::SeqCst)
                || c.closed.load(Ordering::SeqCst)
                || c.retiring.load(Ordering::SeqCst)
                || !connection_current(shared, owner, "instruction", c.id)
            {
                shared.event("instruction_delay_cancelled", json!({"connection":c.id,"generation":owner.1,"transaction_id":id,"semantics":"modelled"}));
                return Ok(());
            }
            tokio::select! {
                _ = delay.as_mut() => break,
                _ = notified => {},
            }
        }
    }
    let raw = wire::packet(&reply)?;
    bytes(c, raw.clone()).await?;
    if automatic {
        shared
            .state
            .lock()
            .unwrap()
            .last_auto_replies
            .insert(owner.clone(), raw.clone());
    }
    if fault.as_deref() == Some("duplicate") {
        bytes(c, raw).await?;
    }
    let action = if [wire::AUTO_ROUTE, wire::MARKING_ROUTE, wire::CIRCLE_ROUTE]
        .iter()
        .any(|v| r["url"] == *v)
    {
        r["params"]["action"].clone()
    } else {
        diagnostic
            .map(|v| v["params"]["action"].clone())
            .unwrap_or(Value::Null)
    };
    let status = shared.state.lock().unwrap().machine.state["status"].clone();
    shared.event(
        "request",
        json!({"route":r["url"],"action":action,"transaction_id":id,"code":code,"status":status}),
    );
    Ok(())
}
async fn wait_probe(
    shared: &Shared,
    owner: &Owner,
    c: &Connection,
    vendor: bool,
    transaction_id: &Value,
) -> Result<bool, String> {
    let registration = {
        let state = shared.state.lock().unwrap();
        let mut slot = c.pending_probe.lock().unwrap();
        if slot.is_some() {
            return Err("probe already pending on connection".into());
        }
        let pending = Arc::new(PendingProbe {
            initial: state.machine.state["automatic_distance"].clone(),
            vendor,
            retirement: Mutex::new(None),
        });
        *slot = Some(pending.clone());
        ProbeRegistration {
            slot: c.pending_probe.clone(),
            pending,
        }
    };
    let initial = &registration.pending.initial;
    let since = tokio::time::Instant::now();
    let mut held_reported = false;
    loop {
        let notified = shared.wake.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        let (hold, released, current, retired, reason, closed, live) = {
            let s = shared.state.lock().unwrap();
            let closed = c.closed.load(Ordering::SeqCst);
            let live = !s.resetting
                && !closed
                && !c.retiring.load(Ordering::SeqCst)
                && s.sessions.get(&owner.0).is_some_and(|v| {
                    v.generation == owner.1
                        && v.admitted
                        && v.instruction.as_ref().is_some_and(|p| p.id == c.id)
                });
            (
                s.machine.auto_probe_hold,
                s.machine.state["auto_probe_released"] == true,
                s.machine.state["automatic_distance"].clone(),
                s.machine.vendor_is_retired(owner),
                *registration.pending.retirement.lock().unwrap(),
                closed,
                live,
            )
        };
        // Snapshot model/lifecycle reason together under State. Only explicit
        // close plus recorded ordinary cleanup explains an erased attempt.
        let ordinary_cleanup = closed && reason == Some(ProbeRetirement::ConnectionClosed);
        if vendor
            && (retired
                || matches!(
                    reason,
                    Some(ProbeRetirement::ModelExpired | ProbeRetirement::AttemptChanged)
                )
                || (&current != initial && !ordinary_cleanup))
        {
            return Err("vendor Distance pending owner retired".into());
        }
        if closed || !live {
            shared.event("distance_probe_retired",json!({"connection":c.id,"generation":owner.1,"attempt_id":initial["attempt_id"],"vendor":vendor,"semantics":"modelled"}));
            return Ok(false);
        }
        if !hold || released {
            if held_reported {
                shared.event("distance_probe_released", json!({"connection":c.id,"generation":owner.1,"attempt_id":initial["attempt_id"],"vendor":vendor,"transaction_id":transaction_id,"semantics":"modelled"}));
            }
            return Ok(true);
        }
        if !held_reported {
            shared.event("distance_probe_held", json!({"connection":c.id,"generation":owner.1,"attempt_id":initial["attempt_id"],"vendor":vendor,"transaction_id":transaction_id,"semantics":"modelled"}));
            held_reported = true;
        }
        if !vendor && since.elapsed() >= Duration::from_secs(16) {
            return Err("held probe deadline".into());
        }
        tokio::select! {_=notified.as_mut()=>{},_=sleep(Duration::from_millis(25))=>{}}
    }
}
async fn vendor_home_reply(
    shared: &Shared,
    owner: &Owner,
    c: &Connection,
    r: &Value,
) -> Result<(), String> {
    let result = {
        let mut state = shared.state.lock().unwrap();
        let admitted = state.sessions.get(&owner.0).is_some_and(|v| v.admitted);
        state.machine.instruction(r, admitted, owner, false)
    };
    send(c, &json!({"type":"response","transactionId":r["transactionId"],"code":if result.is_ok(){0}else{-1},"message":"","data":{}})).await?;
    if result.is_err() {
        return Ok(());
    }
    shared.event(
        "home_acknowledged",
        json!({"owner":owner_value(owner),"semantics":"modelled"}),
    );
    send(c, &json!({"type":"request","method":"REPORT","url":"/work/mode","params":{},"data":{"module":"STATUS_CONTROLLER","type":"AXIS_HOME_STARTED","info":{}},"timestamp":1700000000000_u64,"transactionId":1})).await?;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        let notified = shared.wake.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        if c.closed.load(Ordering::SeqCst)
            || c.retiring.load(Ordering::SeqCst)
            || !connection_current(shared, owner, "instruction", c.id)
        {
            shared.state.lock().unwrap().machine.retire_home(owner);
            return Ok(());
        }
        let finished = {
            let state = shared.state.lock().unwrap();
            let home = &state.machine.state["home"];
            home["owner"] == owner_value(owner) && home["finished"] == true
        };
        if finished {
            // Source-derived nested consumer token; outer route/timing is modelled.
            send(c, &json!({"type":"request","method":"REPORT","url":"/work/mode","params":{},"data":{"module":"STATUS_CONTROLLER","type":"AXIS_HOME_FINISHED","info":{}},"timestamp":1700000000000_u64,"transactionId":1})).await?;
            shared.state.lock().unwrap().machine.retire_home(owner);
            shared.event(
                "home_finished",
                json!({"owner":owner_value(owner),"semantics":"modelled"}),
            );
            return Ok(());
        }
        tokio::select! {
            _ = notified => {},
            _ = tokio::time::sleep_until(deadline) => {
                shared.state.lock().unwrap().machine.retire_home(owner);
                close(c).await;
                return Ok(());
            }
        }
    }
}

async fn vendor_distance_reply(
    shared: &Shared,
    owner: &Owner,
    c: &Connection,
    r: &Value,
    stage: &str,
) -> Result<(), String> {
    let valid = {
        let mut s = shared.state.lock().unwrap();
        let admitted = s.sessions.get(&owner.0).is_some_and(|v| v.admitted);
        s.machine.instruction(r, admitted, owner, true)
    };
    if let Err(e) = valid {
        shared.event("refused", json!({"reason":e}));
        return send(c,&json!({"type":"response","transactionId":r["transactionId"],"code":-1,"message":"","data":{}})).await;
    }
    let fault = {
        let mut s = shared.state.lock().unwrap();
        take_fault(&mut s, r, Some(stage))
    };
    if fault.as_deref() == Some("refuse") {
        shared.event("vendor_distance_refused", json!({"stage":stage}));
        return send(c,&json!({"type":"response","transactionId":r["transactionId"],"code":-1,"message":"","data":{}})).await;
    }
    if fault.as_deref() == Some("disconnect") {
        shared.state.lock().unwrap().machine.retire_vendor(owner);
        close(c).await;
        return Ok(());
    }
    let data = {
        let mut s = shared.state.lock().unwrap();
        let admitted = s.sessions.get(&owner.0).is_some_and(|v| v.admitted);
        s.machine.instruction(r, admitted, owner, false)?
    };
    let mut reply = json!({"type":"response","transactionId":r["transactionId"],"code":0,"message":"","data":data});
    if let Some(fault) = fault {
        match fault.as_str() {
            "wrong-id" => {
                reply["transactionId"] = json!(r["transactionId"].as_u64().unwrap() + 1);
                send(c, &reply).await?;
            }
            "probe-string" | "probe-null" | "malformed" => {
                reply["data"] =
                    json!({"value":if fault=="probe-string"{json!("NaN")}else{Value::Null}});
                send(c, &reply).await?;
            }
            "event" => {
                send(
                    c,
                    &json!({"type":"event","url":"/v1/peripheral/param","data":{}}),
                )
                .await?;
            }
            _ => {}
        }
        shared.state.lock().unwrap().machine.retire_vendor(owner);
        shared.event(
            "vendor_distance_ambiguous",
            json!({"stage":stage,"fault":fault}),
        );
        close(c).await;
        return Ok(());
    }
    if stage == "probe" && !wait_probe(shared, owner, c, true, &r["transactionId"]).await? {
        return Ok(());
    }
    if shared
        .state
        .lock()
        .unwrap()
        .machine
        .vendor_is_retired(owner)
    {
        return Err("vendor Distance expired".into());
    }
    send(c, &reply).await?;
    let status = {
        let mut s = shared.state.lock().unwrap();
        if s.machine.state["automatic_distance"]["adapter"] == "vendor"
            && s.machine.state["automatic_distance"]["stage"] == "status"
        {
            s.machine.state["automatic_distance"] = Value::Null;
        }
        s.machine.state["status"].clone()
    };
    shared.event("request",json!({"route":r["url"],"action":stage,"transaction_id":r["transactionId"],"code":0,"status":status}));
    Ok(())
}
async fn vendor_mark_reply(
    shared: &Shared,
    owner: &Owner,
    c: &Connection,
    r: &Value,
) -> Result<(), String> {
    let _guard = shared.studio.lock().await;
    if !connection_current(shared, owner, "instruction", c.id) {
        return Ok(());
    }
    let (result, token) = {
        let mut s = shared.state.lock().unwrap();
        let admitted = s.sessions.get(&owner.0).is_some_and(|v| v.admitted);
        let result = if !s.machine.state["fault"].is_null() {
            Err("vendor marking fault selector".into())
        } else {
            s.machine.instruction(r, admitted, owner, false)
        };
        let token = s.machine.state["marking"]["token"].as_u64();
        if result.is_ok() {
            s.pending.insert(owner.clone(), c.id);
        }
        (result, token)
    };
    let (data, code) = match result {
        Ok(v) => (v, 0),
        Err(e) => {
            shared.event("refused", json!({"reason":e}));
            (json!({}), -1)
        }
    };
    if code == 0 && !shared.gate("reply", owner, c, None).await {
        {
            let mut s = shared.state.lock().unwrap();
            if token.is_some() && s.machine.state["marking"]["token"].as_u64() == token {
                s.machine.retire_marking()
            }
            s.pending.remove(owner);
        }
        close(c).await;
        return Ok(());
    }
    send(c,&json!({"type":"response","transactionId":r["transactionId"],"code":code,"message":"","data":data})).await?;
    shared.state.lock().unwrap().pending.remove(owner);
    shared.event("vendor_mark_reply",json!({"action":r["data"]["action"],"transaction_id":r["transactionId"],"code":code,"token":token}));
    Ok(())
}
async fn vendor_mark_point(shared: &Shared, command: &Value) -> Result<Value, String> {
    // Operator-only report override reproduces a device coordinate outside the
    // modelled bed without relaxing simulated movement or moving the head.
    let reported = match command.as_object() {
        Some(fields) if fields.len() == 1 => None,
        Some(fields) if fields.len() == 3 => {
            let x = command["reported_x"]
                .as_f64()
                .filter(|v| v.is_finite() && v.abs() <= 1000.);
            let y = command["reported_y"]
                .as_f64()
                .filter(|v| v.is_finite() && v.abs() <= 1000.);
            match (x, y) {
                (Some(x), Some(y)) => Some(json!({"X":x,"Y":y})),
                _ => return Err("vendor marking reported point".into()),
            }
        }
        _ => return Err("vendor marking point fields".into()),
    };
    let overridden = reported.is_some();
    let (owner, c, token, pos, time) = {
        let mut s = shared.state.lock().unwrap();
        let m = &s.machine.state["marking"];
        if m["adapter"] != "vendor" {
            return Err("vendor marking inactive".into());
        }
        let owner = (
            m["owner"][0].as_str().ok_or("owner")?.to_owned(),
            m["owner"][1].as_u64().ok_or("generation")?,
        );
        let token = m["token"].as_u64().ok_or("mark token")?;
        let c = s
            .sessions
            .get(&owner.0)
            .filter(|v| v.generation == owner.1 && v.admitted)
            .and_then(|v| v.instruction.clone())
            .ok_or("vendor marking owner retired")?;
        let seq = m["sequence"].as_u64().unwrap_or(0) + 1;
        s.machine.state["marking"]["sequence"] = json!(seq);
        let pos = reported.unwrap_or_else(|| s.machine.state["position"].clone());
        (owner, c, token, pos, clock(&s))
    };
    if !shared.gate("point", &owner, &c, Some(token)).await {
        shared.event("vendor_mark_point_dropped", json!({"token":token}));
        return Err("vendor marking queued point retired".into());
    }
    let _guard = shared.studio.lock().await;
    if !shared.live(&owner, c.id)
        || shared.state.lock().unwrap().machine.state["marking"]["token"] != token
    {
        return Err("vendor marking queued point retired".into());
    }
    let id = {
        let mut s = shared.state.lock().unwrap();
        s.counter = s.counter % 65500 + 1;
        s.counter
    };
    let payload = json!({"type":"request","method":"NOTIFY","url":if overridden { "/laser_head/value" } else { "/laser_head/status" },"params":{},"data":{"level":"notice","module":"LASER_HEAD","type":"MODE_CHANGE","info":{"x":pos["X"],"y":pos["Y"]}},"timestamp":1_700_000_000_000_u64+time,"transactionId":id});
    send(&c, &payload).await?;
    shared.event("vendor_mark_point_sent",json!({"token":token,"position_mm":pos,"reported_override":overridden,"generation":owner.1,"provenance":"source-payload-modelled-envelope"}));
    Ok(shared.state.lock().unwrap().machine.snapshot())
}
async fn wait_closed(shared: &Shared, connections: &[Connection]) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    loop {
        let notified = shared.wake.notified();
        if connections.iter().all(|c| c.closed.load(Ordering::SeqCst)) {
            return;
        }
        if timeout(
            deadline.saturating_duration_since(tokio::time::Instant::now()),
            notified,
        )
        .await
        .is_err()
        {
            return;
        }
    }
}

pub(crate) async fn operator_action(
    shared: &Arc<Shared>,
    command: &Value,
) -> Result<Value, String> {
    if wire::unsupported_number(command) {
        return Err("Operator numeric range".into());
    }
    let action = command["action"]
        .as_str()
        .ok_or("Operator action required")?;
    if action == "resource_snapshot" {
        return crate::resource_diagnostics::snapshot(command, || {
            shared.observer.lock().unwrap().resource_storage()
        })
        .await;
    }
    if action == "settings_read_hold" || action == "settings_read_release" {
        return read_hold::operator(shared, command);
    }
    {
        let mut s = shared.state.lock().unwrap();
        read_hold::refresh(shared, &mut s);
        if ["request_fault", "fault", "auto_fault", "settings_fault"].contains(&action)
            && s.read_hold.is_some()
        {
            return Err("settings read hold already active".into());
        }
    }
    if action == "request_fault" {
        return request_fault::arm(shared, command);
    }
    {
        let mut s = shared.state.lock().unwrap();
        settings_fault_refresh(&mut s);
        if ["fault", "auto_fault", "settings_fault"].contains(&action) && s.request_fault.is_some()
        {
            return Err("request fault already active".into());
        }
        if ["fault", "auto_fault"].contains(&action) && s.settings_fault.is_some() {
            return Err("settings fault already active".into());
        }
    }
    if action == "settings_fault" || action == "settings_release" {
        let receipt = {
            let mut s = shared.state.lock().unwrap();
            settings_fault_refresh(&mut s);
            if action == "settings_fault" {
                if command.as_object().is_none_or(|o| o.len() != 2) {
                    return Err("settings fault fields".into());
                }
                let kind = command["kind"]
                    .as_str()
                    .filter(|k| {
                        [
                            "refuse_write",
                            "disconnect_after_write",
                            "disconnect_readback",
                            "hold_write_ack",
                            "drop_write_ack",
                        ]
                        .contains(k)
                    })
                    .ok_or("settings fault kind")?;
                if s.read_hold.is_some()
                    || s.settings_fault.is_some()
                    || s.request_fault.is_some()
                    || !s.machine.state["fault"].is_null()
                    || !s.machine.state["auto_fault"].is_null()
                {
                    return Err("conflicting fault already armed".into());
                }
                let owners: Vec<_> = s
                    .sessions
                    .iter()
                    .filter_map(|(key, v)| {
                        v.instruction
                            .as_ref()
                            .filter(|c| {
                                v.admitted
                                    && !c.closed.load(Ordering::SeqCst)
                                    && !c.retiring.load(Ordering::SeqCst)
                            })
                            .map(|c| ((key.clone(), v.generation), c.id))
                    })
                    .collect();
                if owners.len() != 1 || s.resetting || shared.shutdown.load(Ordering::SeqCst) {
                    return Err("settings fault requires one live admitted owner".into());
                }
                let token = s
                    .next_settings_fault
                    .checked_add(1)
                    .ok_or("settings fault token exhausted")?;
                s.next_settings_fault = token;
                s.settings_fault = Some(SettingsFault {
                    token,
                    kind: kind.into(),
                    phase: "armed",
                    owner: owners[0].0.clone(),
                    connection: owners[0].1,
                    expires: tokio::time::Instant::now() + Duration::from_secs(30),
                });
            } else {
                if command.as_object().is_none_or(|o| o.len() != 2) {
                    return Err("settings release fields".into());
                }
                let token = command["token"].as_u64().ok_or("settings release token")?;
                let fault = s
                    .settings_fault
                    .as_mut()
                    .filter(|f| f.token == token && f.phase == "holding")
                    .ok_or("stale settings hold token")?;
                fault.phase = "released";
            }
            settings_fault_refresh(&mut s);
            s.machine.state["settings_fault"].clone()
        };
        shared.event(
            "settings_fault_operator",
            json!({"action":action,"fault":receipt,"semantics":"modelled"}),
        );
        shared.wake.notify_waiters();
        return Ok(
            json!({"ok":true,"settings_fault":receipt,"state":shared.state.lock().unwrap().machine.snapshot()}),
        );
    }
    if action == "preview" {
        if command.as_object().is_none_or(|o| {
            o.keys()
                .any(|k| !["action", "offset", "limit", "id"].contains(&k.as_str()))
        }) {
            return Err("preview request schema".into());
        }
        let offset = match command.get("offset") {
            None => 0,
            Some(value) => value
                .as_u64()
                .and_then(|n| usize::try_from(n).ok())
                .ok_or("preview offset")?,
        };
        let limit = match command.get("limit") {
            None => 1024,
            Some(value) => value
                .as_u64()
                .filter(|n| (1..=1024).contains(n))
                .ok_or("preview limit")? as usize,
        };
        let state = shared.state.lock().unwrap();
        let playback = state.machine.preview_snapshot(offset, limit);
        if let Some(id) = command.get("id")
            && (id.as_u64().is_none() || *id != playback["id"])
        {
            return Err("preview changed; restart geometry fetch".into());
        }
        if playback["offset"] != offset {
            return Err("preview offset beyond end".into());
        }
        return Ok(json!({"ok":true,"playback":playback}));
    }
    if action == "log" {
        if command.as_object().is_none_or(|o| {
            o.keys()
                .any(|k| !["action", "cursor"].contains(&k.as_str()))
        }) {
            return Err("Log fields".into());
        }
        let cursor = command
            .get("cursor")
            .map(|v| v.as_u64().ok_or("Log cursor"))
            .transpose()?
            .unwrap_or(0);
        return Ok(shared.observer.lock().unwrap().query(cursor));
    }
    if action == "vendor_mark_point" {
        return vendor_mark_point(shared, command)
            .await
            .map(|state| json!({"ok":true,"state":state}));
    }
    if action == "vendor_mark_hold" {
        let stage = command["stage"]
            .as_str()
            .filter(|s| ["startup", "point", "reply"].contains(s))
            .ok_or("vendor marking hold stage")?;
        let enabled = command["enabled"]
            .as_bool()
            .ok_or("vendor marking hold enabled")?;
        if command.as_object().map(|o| o.len()) != Some(3) {
            return Err("vendor marking hold fields".into());
        }
        shared
            .state
            .lock()
            .unwrap()
            .gates
            .insert(stage.into(), enabled);
        shared.wake.notify_waiters();
        return Ok(json!({"ok":true,"state":shared.state.lock().unwrap().machine.snapshot()}));
    }
    if [
        "shutdown",
        "vendor_mark_abort",
        "studio_late_finish",
        "reset",
    ]
    .contains(&action)
        && command.as_object().map(|o| o.len()) != Some(1)
    {
        return Err("Operator action fields".into());
    }
    if action == "shutdown" {
        return Ok(
            json!({"ok":true,"state":shared.state.lock().unwrap().machine.snapshot(),"shutdown":true}),
        );
    }
    if action == "studio_late_finish" {
        if !shared.config.studio_events
            || shared.state.lock().unwrap().machine.state["status"] != "WORK_STOPED"
        {
            return Err("late Studio event requires enabled adapter and stopped model".into());
        }
        studio_updates(shared, false, true).await?;
        return Ok(json!({"ok":true,"state":shared.state.lock().unwrap().machine.snapshot()}));
    }
    if action == "vendor_mark_abort" {
        let owner = {
            let mut s = shared.state.lock().unwrap();
            let m = &s.machine.state["marking"];
            let owner = if m["adapter"] == "vendor" {
                Some((
                    m["owner"][0].as_str().ok_or("mark owner")?.to_owned(),
                    m["owner"][1].as_u64().ok_or("mark generation")?,
                ))
            } else {
                s.pending.keys().next().cloned()
            }
            .ok_or("vendor marking abort inactive")?;
            s.machine.retire_marking();
            owner
        };
        shared.wake.notify_waiters();
        if let Some(c) = shared.connection(&owner) {
            close(&c).await;
        }
        return Ok(json!({"ok":true,"state":shared.state.lock().unwrap().machine.snapshot()}));
    }
    let reset = action == "reset";
    if reset {
        let connections = {
            let mut s = shared.state.lock().unwrap();
            if s.resetting {
                return Err("model reset in progress".into());
            }
            s.resetting = true;
            read_hold::discard(shared, &mut s, "reset");
            s.settings_fault = None;
            settings_fault_refresh(&mut s);
            for value in s.gates.values_mut() {
                *value = false;
            }
            s.machine.retire_marking();
            s.sessions
                .values()
                .flat_map(|v| {
                    [v.instruction.clone(), v.file.clone()]
                        .into_iter()
                        .flatten()
                })
                .collect::<Vec<_>>()
        };
        shared.wake.notify_waiters();
        for c in &connections {
            close(c).await;
        }
        wait_closed(shared, &connections).await;
    }
    let result = {
        let mut s = shared.state.lock().unwrap();
        settings_fault_refresh(&mut s);
        if ["fault", "auto_fault"].contains(&action) && s.settings_fault.is_some() {
            return Err("settings fault already active".into());
        }
        if ["fault", "auto_fault"].contains(&action) && s.request_fault.is_some() {
            return Err("request fault already active".into());
        }
        read_hold::refresh(shared, &mut s);
        if ["fault", "auto_fault"].contains(&action) && s.read_hold.is_some() {
            return Err("settings read hold already active".into());
        }
        let result = s.machine.operator(command);
        if reset {
            s.transfer_serial += 1;
            s.last_auto_replies.clear();
            s.pending.clear();
            s.resetting = false;
        }
        result
    };
    shared.wake.notify_waiters();
    let mut snapshot = result?;
    if action == "firmware_reboot" {
        let attempt = shared.state.lock().unwrap().machine.state["firmware_attempt"].clone();
        let connections = {
            let s = shared.state.lock().unwrap();
            s.sessions
                .values()
                .flat_map(|v| {
                    [v.instruction.clone(), v.file.clone()]
                        .into_iter()
                        .flatten()
                })
                .collect::<Vec<_>>()
        };
        for c in &connections {
            close(c).await;
        }
        wait_closed(shared, &connections).await;
        let mut s = shared.state.lock().unwrap();
        if s.machine.state["firmware_attempt"] == attempt {
            s.machine.state["firmware_rebooting"] = json!(false)
        }
        snapshot = s.machine.snapshot();
    }
    let retired = shared.state.lock().unwrap().machine.retired_vendors();
    for owner in retired {
        if let Some(c) = shared.connection(&owner) {
            close(&c).await;
        }
    }
    if [
        "mark_point",
        "mark_point_mailbox_overflow",
        "mark_unknown_event_flood",
    ]
    .contains(&action)
    {
        emit_mark_points(shared, action).await?;
    }
    let pending = !shared.state.lock().unwrap().pending.is_empty();
    if !pending {
        let _ = studio_updates(shared, false, false).await;
    }
    let status = shared.state.lock().unwrap().machine.state["status"].clone();
    shared.event("operator", json!({"action":action,"status":status}));
    {
        let mut s = shared.state.lock().unwrap();
        read_hold::refresh(shared, &mut s);
        snapshot["settings_read_hold"] = s.machine.state["settings_read_hold"].clone();
    }
    Ok(json!({"ok":true,"state":snapshot}))
}
async fn emit_mark_points(shared: &Shared, action: &str) -> Result<(), String> {
    let (owner, id) = {
        let s = shared.state.lock().unwrap();
        let m = &s.machine.state["marking"];
        let owner = (
            m["owner"][0].as_str().ok_or("marking inactive")?.to_owned(),
            m["owner"][1].as_u64().ok_or("mark owner")?,
        );
        (owner, m["marking_id"].clone())
    };
    let c = shared.connection(&owner).ok_or("marking owner retired")?;
    if action == "mark_point" {
        let event = {
            let mut s = shared.state.lock().unwrap();
            let mut event = s.machine.state["point_event"].take();
            let fault = s.machine.state["fault"].as_str().unwrap_or("").to_owned();
            if [
                "mark-wrong-id",
                "mark-replay-sequence",
                "mark-wrong-schema",
                "mark-wrong-route",
                "mark-invalid-axes",
            ]
            .contains(&fault.as_str())
            {
                s.machine.state["fault"] = Value::Null;
                match fault.as_str() {
                    "mark-wrong-id" => event["data"]["marking_id"] = json!("stale-marking-id"),
                    "mark-replay-sequence" => {
                        event["data"]["sequence"] =
                            json!(event["data"]["sequence"].as_u64().unwrap_or(1) - 1)
                    }
                    "mark-wrong-schema" => event["data"]["schema"] = json!("wrong-schema"),
                    "mark-wrong-route" => event["url"] = json!(wire::MARKING_ROUTE),
                    _ => event["data"]["x_mm"] = json!("NaN"),
                }
            }
            event
        };
        send(&c, &event).await?;
        let pos = shared.state.lock().unwrap().machine.state["position"].clone();
        shared.event(
            "mark_point",
            json!({"marking_id":id,"sequence":event["data"]["sequence"],"position_mm":pos}),
        );
    } else {
        let count = if action == "mark_point_mailbox_overflow" {
            257
        } else {
            1200
        };
        let mut sent = 0;
        for index in 0..count {
            let event = {
                let mut s = shared.state.lock().unwrap();
                if s.machine.state["marking"]["owner"] != owner_value(&owner) {
                    break;
                }
                if action == "mark_point_mailbox_overflow" {
                    let seq = s.machine.state["marking"]["sequence"].as_u64().unwrap_or(0) + 1;
                    s.machine.state["marking"]["sequence"] = json!(seq);
                    let m = &s.machine.state["marking"];
                    json!({"type":"event","url":m["route"],"data":{"schema":m["schema"],"event":"point","marking_id":id,"sequence":seq,"x_mm":s.machine.state["position"]["X"],"y_mm":s.machine.state["position"]["Y"]}})
                } else {
                    json!({"type":"event","url":"/simulator/unknown-marking-event","data":{"index":index}})
                }
            };
            if send(&c, &event).await.is_err() {
                break;
            }
            sent += 1;
        }
        shared.event(
            action,
            json!({"requested":count,"sent":sent,"marking_id":id}),
        );
    }
    Ok(())
}

#[cfg(test)]
mod settings_trace_tests {
    use super::*;
    fn request(kv: Value) -> Value {
        json!({"method":"PUT","url":"/v1/device/configs","params":{},
            "data":{"alias":"config","type":"user","kv":kv}})
    }
    #[test]
    fn settings_trace_retains_only_exact_supported_numeric_writes() {
        for key in ["airassistCut", "airassistGrave"] {
            for value in 0..=4 {
                let kv = json!({key:value});
                assert_eq!(
                    startup_trace(&request(kv.clone())).unwrap()["data"]["kv"],
                    kv
                );
            }
        }
        for value in [1, 30, 600] {
            let kv = json!({"purifierTimeout":value,"EXTPurifierTimeout":value});
            assert_eq!(
                startup_trace(&request(kv.clone())).unwrap()["data"]["kv"],
                kv
            );
        }
    }
    fn assert_redacted(request: Value) {
        let trace = startup_trace(&request).unwrap();
        assert_eq!(trace["data"]["kv"], json!({"redacted":true,"type":"dict"}));
        assert!(!trace.to_string().contains("private-secret"));
    }
    #[test]
    fn settings_trace_redacts_extra_malformed_and_out_of_range_writes() {
        for kv in [
            json!({"airassistCut":5}),
            json!({"airassistGrave":-1}),
            json!({"airassistCut":1.0}),
            json!({"airassistCut":"private-secret"}),
            json!({"airassistCut":true}),
            json!({"airassistCut":null}),
            json!({"airassistCut":2,"private-secret":3}),
            json!({"airassistCut":2,"airassistGrave":3}),
            json!({"private-secret":2}),
            json!({}),
            json!({"purifierTimeout":0,"EXTPurifierTimeout":0}),
            json!({"purifierTimeout":601,"EXTPurifierTimeout":601}),
            json!({"purifierTimeout":30,"EXTPurifierTimeout":31}),
            json!({"purifierTimeout":30.0,"EXTPurifierTimeout":30.0}),
            json!({"purifierTimeout":30,"EXTPurifierTimeout":30,"private-secret":1}),
            json!({"purifierTimeout":30}),
        ] {
            assert_redacted(request(kv));
        }
        for field in ["alias", "type", "extra"] {
            let mut r = request(json!({"airassistCut":2}));
            r["data"][field] = json!("private-secret");
            assert_redacted(r);
        }
        for method in ["GET", "POST", "DELETE", "private-secret"] {
            let mut r = request(json!({"airassistCut":2}));
            r["method"] = json!(method);
            assert_redacted(r);
        }
        let mut r = request(json!({"airassistCut":2}));
        r["params"] = json!({"private-secret":"private-secret"});
        assert_redacted(r);
    }
    #[test]
    fn settings_trace_keeps_read_key_sanitization_and_nonobject_redaction() {
        for value in [json!("private-secret"), Value::Null, json!(4)] {
            let trace = startup_trace(&request(value)).unwrap();
            assert_eq!(trace["data"]["kv"]["redacted"], true);
            assert!(!trace.to_string().contains("private-secret"));
        }
        let trace = startup_trace(&request(json!(["airassistCut", "private-secret"]))).unwrap();
        assert_eq!(trace["data"]["kv"][0], "airassistCut");
        assert_eq!(trace["data"]["kv"][1]["redacted"], true);
        assert!(!trace.to_string().contains("private-secret"));
    }
}
