//! Real WebSocket byte bridge into the independent simulator host. This module
//! contains no production or simulator protocol codecs and synthesizes no replies.
mod byte_pipe;
mod file_reaping;
pub use file_reaping::FileReapReceipt;
#[cfg(test)]
mod controlled_frame_position_tests;
#[cfg(test)]
mod controlled_position_tests;
#[cfg(test)]
mod controlled_processing_tests;
#[cfg(test)]
mod controlled_runtime_tests;
#[cfg(test)]
mod controlled_settings_tests;
#[cfg(test)]
mod controlled_upload_tests;

#[cfg(test)]
mod controlled_settings_edit_tests;

#[cfg(test)]
mod controlled_tests;
#[cfg(test)]
mod settings_sequences;
pub mod time;
use lasercraft::transport::time::{SystemTransportTime, TransportTime};
use time::{AutoAdvanceGuard, ControlledTime};

use byte_pipe::{Closure, Pipe};
use flume::{Receiver, Sender};
use lasercraft::transport::{
    ConnectionRole, IdentityEndpoint, IoControlHandle, TransportError,
    connector::{ByteStream, ByteStreamConnector, PendingByteStream},
};
use lasercraft_simulator::{
    cli::Config,
    host::SimulatorHost,
    memory::{MemoryPeer, PeerOutput, Role},
};
use serde_json::Value;
use std::{
    io,
    net::Ipv4Addr,
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use tungstenite::{
    Message,
    protocol::{CloseFrame, frame::coding::CloseCode},
};

const QUEUE: usize = 32;
const JOIN_TIMEOUT: Duration = Duration::from_secs(5);
const PEER_DRAIN_TIMEOUT: Duration = Duration::from_secs(3);
#[cfg(test)]
type BarrierHook = (Sender<()>, Receiver<()>);

struct AdmissionGate {
    available: Receiver<()>,
    release: Sender<()>,
}
struct AdmissionPermit(Sender<()>);
impl AdmissionGate {
    fn new() -> Self {
        let (release, available) = flume::bounded(1);
        release
            .try_send(())
            .expect("fresh admission gate has one slot");
        Self { available, release }
    }
    fn enter(&self, timeout: Duration) -> Result<AdmissionPermit, TransportError> {
        self.available
            .recv_timeout(timeout)
            .map_err(|error| match error {
                flume::RecvTimeoutError::Timeout => TransportError::Timeout,
                flume::RecvTimeoutError::Disconnected => TransportError::Disconnected,
            })?;
        Ok(AdmissionPermit(self.release.clone()))
    }
    fn enter_in_domain(
        &self,
        deadline: Instant,
        time: Option<Arc<dyn TransportTime>>,
    ) -> Result<AdmissionPermit, TransportError> {
        if let Some(time) = time {
            let wake = byte_pipe::timeout_wake(time, deadline).map_err(TransportError::Io)?;
            flume::Selector::new()
                .recv(&self.available, |result| {
                    result.map_err(|_| TransportError::Disconnected)
                })
                .recv(&wake.expired, |_| Err(TransportError::Timeout))
                .wait()?;
            Ok(AdmissionPermit(self.release.clone()))
        } else {
            self.enter(deadline.saturating_duration_since(Instant::now()))
        }
    }
}
impl Drop for AdmissionPermit {
    fn drop(&mut self) {
        self.0
            .try_send(())
            .expect("admission permit returns exactly once");
    }
}

#[derive(Clone, Debug)]
pub struct PeerReceipt {
    pub role: ConnectionRole,
    pub generation: u64,
    pub connection_id: u64,
    pub inbound_frames: u64,
    pub outbound_frames: u64,
}

#[derive(Clone, Debug)]
pub struct OutputHoldReceipt {
    pub activation: u64,
    pub connection_id: u64,
    pub generation: u64,
    pub role: ConnectionRole,
    pub bytes: usize,
}
#[derive(Default)]
struct OutputHoldState {
    held: bool,
    activation: u64,
}
struct OutputGate {
    state: Mutex<OutputHoldState>,
    reached: Sender<OutputHoldReceipt>,
    receipts: Receiver<OutputHoldReceipt>,
}
impl OutputGate {
    fn set(&self, held: bool) -> Result<u64, String> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| "output hold state poisoned")?;
        state.activation = state
            .activation
            .checked_add(1)
            .ok_or("output hold activation exhausted")?;
        state.held = held;
        Ok(state.activation)
    }
    fn active(&self) -> Option<u64> {
        let state = self.state.lock().unwrap();
        state.held.then_some(state.activation)
    }
    fn receipt(&self, activation: u64) -> Result<OutputHoldReceipt, String> {
        let deadline = Instant::now() + JOIN_TIMEOUT;
        loop {
            if self.active() != Some(activation) {
                return Err("output hold activation changed".into());
            }
            let receipt = self
                .receipts
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .map_err(|e| format!("output hold not reached: {e}"))?;
            if receipt.activation == activation {
                return Ok(receipt);
            }
            if Instant::now() >= deadline {
                return Err("output hold receipt deadline".into());
            }
        }
    }
    fn new() -> Arc<Self> {
        let (reached, receipts) = flume::bounded(QUEUE);
        Arc::new(Self {
            state: Mutex::new(OutputHoldState::default()),
            reached,
            receipts,
        })
    }
}

struct Backend {
    input: Sender<Vec<u8>>,
    output: Receiver<PeerOutput>,
    gate: Option<(Arc<OutputGate>, u64, u64)>,
    #[cfg(test)]
    after_output: Option<Box<dyn Fn() + Send>>,
}
enum Command {
    Connect {
        client: String,
        role: ConnectionRole,
        closure: Arc<Closure>,
        server_wake: Sender<()>,
        output_gate: Arc<OutputGate>,
        reply: Sender<Result<Backend, String>>,
    },
    Advance {
        delta: Duration,
        reply: Sender<Result<(Instant, u64), String>>,
    },
    Operator {
        command: Value,
        reply: Sender<Result<Value, String>>,
    },
    #[cfg(test)]
    OwnedCounts {
        reply: Sender<(usize, usize)>,
    },
    ReapFiles {
        keys: Vec<(u64, u64)>,
        mailbox: Arc<Mutex<file_reaping::Mailbox>>,
    },
    Barrier {
        reply: Sender<Result<Vec<PeerReceipt>, String>>,
    },
    Shutdown {
        reply: Sender<Result<(), String>>,
    },
}
struct Worker {
    #[cfg(test)]
    handshake_interrupts: Arc<AtomicUsize>,
    control: IoControlHandle,
    server_wake: Sender<()>,
    done: Receiver<Result<(), String>>,
    task: Option<thread::JoinHandle<()>>,
    joined: Option<Result<(), String>>,
    role: ConnectionRole,
    key: (u64, u64),
    closure: Arc<Closure>,
    #[cfg(test)]
    client_reads: Arc<std::sync::atomic::AtomicUsize>,
    #[cfg(test)]
    client_read_probe: Arc<byte_pipe::ReadProbe>,
}

/// Independent simulator features enabled for a harness instance.
#[derive(Clone, Copy, Debug, Default)]
pub struct HarnessOptions {
    pub studio_events: bool,
}

/// Owned simulator runtime plus its bounded byte-bridge workers. All construction
/// is local and socket-free. Call close_connections before reconnecting, and
/// shutdown to inspect joined results. Drop also closes and joins owned work.
pub struct Harness {
    connector: Arc<HarnessConnector>,
    runtime: Option<thread::JoinHandle<Result<(), String>>>,
    stop: tokio::sync::watch::Sender<bool>,
    clock: Option<Arc<ControlledTime>>,
}

impl Harness {
    pub fn new(output: &Path) -> Result<Self, String> {
        Self::new_with_options(output, HarnessOptions::default())
    }
    pub fn new_with_options(output: &Path, options: HarnessOptions) -> Result<Self, String> {
        Self::build(output, false, options)
    }

    pub fn new_controlled(output: &Path) -> Result<Self, String> {
        Self::build(output, true, HarnessOptions::default())
    }
    fn build(output: &Path, controlled: bool, options: HarnessOptions) -> Result<Self, String> {
        std::fs::create_dir_all(output).map_err(|e| e.to_string())?;
        let config = Config {
            output: output.to_path_buf(),
            lifetime: Some(60),
            port: 0,
            bind: Ipv4Addr::LOCALHOST,
            advertise: Ipv4Addr::LOCALHOST,
            automatic_network: false,
            discovery: false,
            multicast: false,
            studio_events: options.studio_events,
            record_wire: true,
            gui: false,
            manual_clock: true,
        };
        let (commands, receiver) = flume::bounded(QUEUE);
        let mailbox = Arc::new(Mutex::new(file_reaping::Mailbox::default()));
        let actor_mailbox = mailbox.clone();
        let (ready, started) = flume::bounded(1);
        let (stop, stopping) = tokio::sync::watch::channel(false);
        let runtime = thread::Builder::new()
            .name("simulator-host-runtime".into())
            .spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_time()
                    .start_paused(controlled)
                    .build()
                    .map_err(|e| e.to_string())?;
                runtime.block_on(async move {
                    let inhibitor = controlled.then(AutoAdvanceGuard::new);
                    let clock = controlled.then(ControlledTime::new);
                    let result = match SimulatorHost::new(config) {
                        Ok(mut host) => {
                            let _ = ready.send(Ok(clock.clone()));
                            host_actor(
                                &mut host,
                                receiver,
                                stopping,
                                clock.clone(),
                                actor_mailbox.clone(),
                            )
                            .await
                        }
                        Err(error) => {
                            let _ = ready.send(Err(error.clone()));
                            Err(error)
                        }
                    };
                    file_reaping::actor_stopped(&actor_mailbox);
                    let timers = match clock {
                        Some(clock) => clock.shutdown().await,
                        None => Ok(()),
                    };
                    let released = match inhibitor {
                        Some(guard) => guard.shutdown().await,
                        None => Ok(()),
                    };
                    result.and(timers).and(released)
                })
            })
            .map_err(|error| format!("spawn simulator host runtime: {error}"))?;
        match started.recv_timeout(JOIN_TIMEOUT) {
            Ok(Ok(clock)) => Ok(Self {
                connector: Arc::new(HarnessConnector {
                    commands,
                    mailbox,
                    clock: clock.clone(),
                    output_gate: OutputGate::new(),
                    workers: Mutex::new(Vec::new()),
                    admission: AdmissionGate::new(),
                    closed: AtomicBool::new(false),
                    #[cfg(test)]
                    barrier_hook: Mutex::new(None),
                    #[cfg(test)]
                    reap_hook: Mutex::new(None),
                    #[cfg(test)]
                    file_tail_hook: Mutex::new(None),
                }),
                runtime: Some(runtime),
                stop,
                clock,
            }),
            result => {
                let _ = stop.send(true);
                drop(commands);
                let _ = runtime.join();
                let error = match result {
                    Ok(Err(error)) => error,
                    Err(error) => error.to_string(),
                    Ok(Ok(_)) => "unexpected startup result".into(),
                };
                Err(format!("simulator host startup failed: {error}"))
            }
        }
    }

    pub fn clock(&self) -> Option<Arc<ControlledTime>> {
        self.clock.clone()
    }
    /// Named out-of-band byte-boundary fault. Frames remain immutable and no
    /// protocol fields are inspected or changed. Each held frame has a receipt.
    /// Return the unique activation required when consuming its receipts.
    /// Receipt owner identity is independent simulator connection provenance.
    pub fn hold_output(&self, held: bool) -> Result<u64, String> {
        let activation = self.connector.output_gate.set(held)?;
        if let Ok(workers) = self.connector.workers.lock() {
            for worker in workers.iter() {
                let _ = worker.server_wake.try_send(());
            }
        }
        Ok(activation)
    }
    pub fn held_output_receipt(&self, activation: u64) -> Result<OutputHoldReceipt, String> {
        self.connector.output_gate.receipt(activation)
    }
    pub fn transport_runtime(&self) -> lasercraft::transport::TransportRuntime {
        lasercraft::transport::TransportRuntime {
            connector: self.connector(),
            time: self
                .clock
                .as_ref()
                .map(|clock| clock.clone() as Arc<dyn TransportTime>)
                .unwrap_or_else(|| Arc::new(SystemTransportTime)),
        }
    }
    pub fn advance(&self, delta: Duration) -> Result<(Instant, u64), String> {
        let (reply, response) = flume::bounded(1);
        self.connector
            .commands
            .send_timeout(Command::Advance { delta, reply }, JOIN_TIMEOUT)
            .map_err(|e| e.to_string())?;
        response
            .recv_timeout(JOIN_TIMEOUT)
            .map_err(|e| e.to_string())?
    }
    pub fn connector(&self) -> Arc<dyn ByteStreamConnector> {
        self.connector.clone()
    }

    /// Device search answered by the simulator's own discovery codec, as the
    /// standalone simulator answers on loopback with factory firmware.
    pub fn discovery(&self) -> Arc<lasercraft::device_discovery::MemoryDiscovery> {
        lasercraft::device_discovery::MemoryDiscovery::answering(|target, frame| {
            if *target.ip() != Ipv4Addr::LOCALHOST
                || !lasercraft_simulator::discovery::PORTS.contains(&target.port())
            {
                return Vec::new();
            }
            lasercraft_simulator::discovery::reply(
                frame,
                Ipv4Addr::LOCALHOST,
                lasercraft_simulator::wire::VERSION,
            )
            .map(|reply| vec![(std::net::SocketAddr::V4(target), reply)])
            .unwrap_or_default()
        })
    }

    pub fn operator(&self, command: Value) -> Result<Value, String> {
        let (reply, response) = flume::bounded(1);
        self.connector
            .commands
            .send_timeout(Command::Operator { command, reply }, JOIN_TIMEOUT)
            .map_err(|e| e.to_string())?;
        response
            .recv_timeout(JOIN_TIMEOUT)
            .map_err(|e| e.to_string())?
    }

    pub fn close_connections(&self) -> Result<Vec<PeerReceipt>, String> {
        let deadline = Instant::now() + JOIN_TIMEOUT;
        // This is also the admission gate used by connector.connect. Retain it
        // until the host barrier finishes, so a clone cannot add an undrained
        // live peer between taking the workers and joining their host tasks.
        let _permit = self
            .connector
            .admission
            .enter(JOIN_TIMEOUT)
            .map_err(|e| format!("bridge admission fence: {e:?}"))?;
        let mut admission = self
            .connector
            .workers
            .lock()
            .map_err(|_| "bridge workers poisoned")?;
        #[cfg(test)]
        if let Some((entered, release)) = self.connector.barrier_hook.lock().unwrap().take() {
            entered.send(()).map_err(|e| e.to_string())?;
            release
                .recv_timeout(JOIN_TIMEOUT)
                .map_err(|e| e.to_string())?;
        }
        // A failed test barrier leaves every handle in the owned registry.
        let workers = std::mem::take(&mut *admission);
        drop(admission);
        for worker in &workers {
            let _ = worker.control.interrupt();
        }
        let mut errors = Vec::new();
        let mut retained = Vec::new();
        for mut worker in workers {
            if worker.joined.is_none() {
                match worker
                    .done
                    .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                {
                    Ok(result) => worker.joined = Some(result),
                    Err(flume::RecvTimeoutError::Disconnected) => {
                        worker.joined = Some(Err("WebSocket bridge omitted result".into()))
                    }
                    Err(error) => {
                        errors.push(format!("WebSocket bridge join deadline: {error}"));
                        retained.push(worker);
                        continue;
                    }
                }
            }
            while worker.task.as_ref().is_some_and(|t| !t.is_finished())
                && Instant::now() < deadline
            {
                // OS thread teardown only; never advances or emulates product time.
                thread::sleep(Duration::from_millis(1));
            }
            if worker.task.as_ref().is_some_and(|t| !t.is_finished()) {
                errors.push("WebSocket thread tail deadline; handle retained".into());
                retained.push(worker);
                continue;
            }
            if let Some(task) = worker.task.take()
                && task.join().is_err()
            {
                errors.push("WebSocket bridge panicked".into());
            }
            if let Some(Err(error)) = worker.joined {
                file_reaping::record_failure(&self.connector.mailbox, error.clone());
                errors.push(error);
            }
        }
        self.connector
            .workers
            .lock()
            .map_err(|_| "bridge workers poisoned")?
            .extend(retained);
        let mut receipts = match file_reaping::take_for_close(&self.connector.mailbox, deadline) {
            Ok(r) => r,
            Err(e) => {
                errors.push(e);
                vec![]
            }
        };
        let (reply, response) = flume::bounded(1);
        let barrier = self
            .connector
            .commands
            .send_timeout(Command::Barrier { reply }, JOIN_TIMEOUT)
            .map_err(|e| e.to_string())
            .and_then(|()| {
                response
                    .recv_timeout(JOIN_TIMEOUT)
                    .map_err(|e| e.to_string())
            })
            .and_then(|r| r);
        match barrier {
            Ok(r) => receipts.extend(r),
            Err(e) => {
                // A peer failure stays reported however the bridge thread
                // raced the interrupt above, as a bridge failure does.
                file_reaping::record_failure(&self.connector.mailbox, e.clone());
                errors.push(e);
            }
        }
        if errors.is_empty() {
            Ok(receipts)
        } else {
            Err(format!(
                "{}; owned reaped peer receipts: {receipts:?}",
                errors.join("; ")
            ))
        }
    }

    pub fn shutdown(&mut self) -> Result<(), String> {
        if self.runtime.is_none() {
            return Ok(());
        }
        self.connector.closed.store(true, Ordering::Release);
        let connections = self.close_connections();
        let (reply, response) = flume::bounded(1);
        let sent = self
            .connector
            .commands
            .send_timeout(Command::Shutdown { reply }, JOIN_TIMEOUT)
            .map_err(|e| e.to_string());
        let stopped = match sent {
            Ok(()) => response
                .recv_timeout(JOIN_TIMEOUT)
                .map_err(|e| e.to_string())
                .and_then(|result| result),
            Err(error) => Err(error),
        };
        let _ = self.stop.send(true);
        let runtime = self
            .runtime
            .take()
            .ok_or("runtime already joined")?
            .join()
            .map_err(|_| "simulator host runtime panicked")?;
        connections.and(stopped).and(runtime).map(|_| ())
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        let _ = self.shutdown();
        let _ = self.stop.send(true);
        // A timeout retains the worker in close_connections. Final Drop still
        // owns and joins it after interrupting its selectable channel I/O.
        if let Ok(mut workers) = self.connector.workers.lock() {
            for worker in workers.drain(..) {
                let _ = worker.control.interrupt();
                if let Some(task) = worker.task {
                    let _ = task.join();
                }
            }
        }
        if let Some(runtime) = self.runtime.take() {
            let _ = runtime.join();
        }
    }
}

struct HarnessConnector {
    mailbox: Arc<Mutex<file_reaping::Mailbox>>,
    clock: Option<Arc<ControlledTime>>,
    output_gate: Arc<OutputGate>,
    commands: Sender<Command>,
    workers: Mutex<Vec<Worker>>,
    admission: AdmissionGate,
    closed: AtomicBool,
    #[cfg(test)]
    barrier_hook: Mutex<Option<BarrierHook>>,
    #[cfg(test)]
    reap_hook: Mutex<Option<BarrierHook>>,
    #[cfg(test)]
    file_tail_hook: Mutex<Option<BarrierHook>>,
}
struct PendingPipe {
    stream: Pipe,
    time: Option<Arc<dyn TransportTime>>,
}
impl PendingByteStream for PendingPipe {
    fn control(&self) -> IoControlHandle {
        self.stream.handle()
    }
    fn establish_with_time(
        self: Box<Self>,
        _: Duration,
        _: Instant,
        time: Arc<dyn TransportTime>,
    ) -> Result<Box<dyn ByteStream>, TransportError> {
        if self
            .time
            .as_ref()
            .is_some_and(|bound| Arc::ptr_eq(bound, &time))
            || (self.time.is_none() && time.is_system())
        {
            Ok(Box::new(self.stream))
        } else {
            Err(TransportError::InvalidConfiguration(
                "byte pipe clock changed",
            ))
        }
    }
    fn establish(
        self: Box<Self>,
        _: Duration,
        _: Instant,
    ) -> Result<Box<dyn ByteStream>, TransportError> {
        if self.time.is_some() {
            return Err(TransportError::InvalidConfiguration(
                "controlled pipe requires explicit time",
            ));
        }
        Ok(Box::new(self.stream))
    }
}
impl ByteStreamConnector for HarnessConnector {
    /// The simulator presents the localhost fixture certificate.
    fn observe_certificate(
        &self,
        address: std::net::SocketAddr,
    ) -> Result<[u8; 32], TransportError> {
        if address.port() != 28900 {
            return Err(TransportError::InvalidConfiguration(
                "certificate observation requires port 28900",
            ));
        }
        use sha2::Digest;
        Ok(
            sha2::Sha256::digest(include_bytes!("../../../tests/fixtures/localhost-cert.der"))
                .into(),
        )
    }
    fn connect_with_time(
        &self,
        endpoint: &IdentityEndpoint,
        role: ConnectionRole,
        connect_timeout: Duration,
        deadline: Instant,
        time: Arc<dyn TransportTime>,
    ) -> Result<Box<dyn PendingByteStream>, TransportError> {
        match &self.clock {
            Some(clock) if Arc::ptr_eq(&(clock.clone() as Arc<dyn TransportTime>), &time) => {
                self.connect_inner(endpoint, role, connect_timeout, deadline, Some(time))
            }
            None if time.is_system() => {
                self.connect_inner(endpoint, role, connect_timeout, deadline, Some(time))
            }
            _ => Err(TransportError::InvalidConfiguration(
                "harness clock domain mismatch",
            )),
        }
    }
    fn connect(
        &self,
        endpoint: &IdentityEndpoint,
        role: ConnectionRole,
        connect_timeout: Duration,
        deadline: Instant,
    ) -> Result<Box<dyn PendingByteStream>, TransportError> {
        if self.clock.is_some() {
            return Err(TransportError::InvalidConfiguration(
                "controlled connector requires explicit time",
            ));
        }
        self.connect_inner(endpoint, role, connect_timeout, deadline, None)
    }
}
impl HarnessConnector {
    fn connect_inner(
        &self,
        endpoint: &IdentityEndpoint,
        role: ConnectionRole,
        connect_timeout: Duration,
        deadline: Instant,
        time: Option<Arc<dyn TransportTime>>,
    ) -> Result<Box<dyn PendingByteStream>, TransportError> {
        let now = || time.as_ref().map_or_else(Instant::now, |clock| clock.now());
        let deadline = deadline.min(now().checked_add(connect_timeout).ok_or(
            TransportError::InvalidConfiguration("connect deadline overflow"),
        )?);
        let _permit = self.admission.enter_in_domain(deadline, time.clone())?;
        let mut workers = self
            .workers
            .lock()
            .map_err(|_| TransportError::InvalidConfiguration("bridge workers poisoned"))?;
        file_reaping::admission_check(&self.mailbox)?;
        if self.closed.load(Ordering::Acquire) {
            return Err(TransportError::Disconnected);
        }
        if now() >= deadline {
            return Err(TransportError::Timeout);
        }
        if workers.len() >= 16 {
            return Err(TransportError::InvalidConfiguration(
                "bridge worker limit; close connections before reuse",
            ));
        }
        let (client, server) = byte_pipe::pair();
        client.bind_time(time.clone());
        server.bind_time(time.clone());
        #[cfg(test)]
        let client_reads = client.control.waiting_reads.clone();
        #[cfg(test)]
        let client_read_probe = client.control.read_probe.clone();
        let control = client.handle();
        let server_wake = server.control.read_wake.clone();
        let (reply, response) = flume::bounded(1);
        let domain = time
            .clone()
            .unwrap_or_else(|| Arc::new(SystemTransportTime));
        let product =
            byte_pipe::timeout_wake(domain.clone(), deadline).map_err(TransportError::Io)?;
        let infrastructure =
            byte_pipe::timeout_wake(Arc::new(SystemTransportTime), Instant::now() + JOIN_TIMEOUT)
                .map_err(TransportError::Io)?;
        let command = Command::Connect {
            client: endpoint.session_id.clone(),
            role,
            closure: client.control.closure.clone(),
            server_wake: server.control.read_wake.clone(),
            output_gate: self.output_gate.clone(),
            reply,
        };
        flume::Selector::new()
            .send(&self.commands, command, |result| {
                result.map_err(channel_error)
            })
            .recv(&product.expired, |_| Err(TransportError::Timeout))
            .recv(&infrastructure.expired, |_| {
                Err(TransportError::InvalidConfiguration(
                    "harness actor infrastructure watchdog",
                ))
            })
            .wait()?;
        let backend = flume::Selector::new()
            .recv(&response, |result| result.map_err(channel_error))
            .recv(&product.expired, |_| Err(TransportError::Timeout))
            .recv(&infrastructure.expired, |_| {
                Err(TransportError::InvalidConfiguration(
                    "harness actor infrastructure watchdog",
                ))
            })
            .wait()?
            .map_err(|error| TransportError::Io(io::Error::other(error)))?;
        let key = backend
            .gate
            .as_ref()
            .map(|(_, id, generation)| (*id, *generation))
            .ok_or(TransportError::InvalidConfiguration(
                "missing backend identity",
            ))?;
        let worker_closure = client.control.closure.clone();
        let (done_tx, done) = flume::bounded(1);
        let origin = endpoint.origin.clone();
        let session = endpoint.session_id.clone();
        let handshake_interrupts = Arc::new(AtomicUsize::new(0));
        let handshake_observer = handshake_interrupts.clone();
        #[cfg(test)]
        let tail_hook = if role == ConnectionRole::File {
            self.file_tail_hook.lock().unwrap().take()
        } else {
            None
        };
        let task = thread::Builder::new()
            .name("memory-websocket-bridge".into())
            .spawn(move || {
                let _ = done_tx.send(websocket_bridge(
                    server,
                    backend,
                    role,
                    &origin,
                    &session,
                    domain,
                    handshake_observer,
                ));
                #[cfg(test)]
                if let Some((entered, release)) = tail_hook {
                    let _ = entered.send(());
                    release
                        .recv_timeout(Duration::from_secs(5))
                        .expect("File thread tail test gate");
                }
            })
            .map_err(TransportError::Io)?;
        workers.push(Worker {
            #[cfg(test)]
            handshake_interrupts,
            control,
            server_wake,
            done,
            task: Some(task),
            joined: None,
            role,
            key,
            closure: worker_closure,
            #[cfg(test)]
            client_reads,
            #[cfg(test)]
            client_read_probe,
        });
        Ok(Box::new(PendingPipe {
            stream: client,
            time,
        }))
    }
}

fn channel_error(error: impl std::fmt::Display) -> TransportError {
    TransportError::Io(io::Error::other(error.to_string()))
}

fn websocket_config() -> tungstenite::protocol::WebSocketConfig {
    tungstenite::protocol::WebSocketConfig::default()
        .max_message_size(Some(lasercraft_simulator::wire::MAX_BODY + 10))
        .max_frame_size(Some(lasercraft_simulator::wire::MAX_BODY + 10))
}

// Tungstenite requires the unboxed HTTP ErrorResponse in handshake callbacks.
#[allow(clippy::result_large_err)]
fn websocket_bridge(
    stream: Pipe,
    backend: Backend,
    role: ConnectionRole,
    origin: &str,
    client: &str,
    domain: Arc<dyn TransportTime>,
    handshake_interrupts: Arc<AtomicUsize>,
) -> Result<(), String> {
    let control = stream.handle();
    let closure = stream.control.closure.clone();
    control
        .set_read_timeout(Some(Duration::from_secs(3)))
        .map_err(|e| e.to_string())?;
    control
        .set_write_timeout(Some(Duration::from_millis(25)))
        .map_err(|e| e.to_string())?;
    // One handshake budget, retained across MidHandshake resumptions. The real
    // watchdog bounds infrastructure if a controlled driver never advances.
    let handshake_deadline = domain
        .now()
        .checked_add(Duration::from_secs(3))
        .ok_or("HTTP handshake deadline overflow")?;
    let infrastructure_deadline = Instant::now() + JOIN_TIMEOUT;
    let _product_guard = domain
        .arm_interrupt(handshake_deadline, control.clone())
        .map_err(|e| format!("HTTP handshake timer: {e:?}"))?;
    let _infrastructure_guard = SystemTransportTime
        .arm_interrupt(infrastructure_deadline, control.clone())
        .map_err(|e| format!("HTTP handshake infrastructure timer: {e:?}"))?;
    let expected_role = match role {
        ConnectionRole::Instruction => "instruction",
        ConnectionRole::File => "file_stream",
    };
    let expected_uri = format!("/websocket?function={expected_role}&id={client}");
    let mut handshake = tungstenite::accept_hdr_with_config(
        stream,
        |request: &tungstenite::handshake::server::Request, response| {
            if request.uri().path_and_query().map(|v| v.as_str()) == Some(expected_uri.as_str())
                && request
                    .headers()
                    .get("origin")
                    .and_then(|v| v.to_str().ok())
                    == Some(origin)
            {
                Ok(response)
            } else {
                Err(tungstenite::handshake::server::ErrorResponse::new(Some(
                    "bridge role/origin mismatch".into(),
                )))
            }
        },
        Some(websocket_config()),
    );
    let mut ws = loop {
        // Lease expiry closes byte I/O; classify its cause before explicit EOF.
        if domain.now() >= handshake_deadline {
            return Err("HTTP handshake deadline".into());
        }
        if Instant::now() >= infrastructure_deadline {
            return Err("HTTP handshake infrastructure watchdog".into());
        }
        match handshake {
            Ok(ws) => {
                if closure.is_closed() {
                    return Ok(());
                }
                break ws;
            }
            Err(tungstenite::HandshakeError::Interrupted(mid)) => {
                if closure.is_closed() {
                    return Ok(());
                }
                handshake_interrupts.fetch_add(1, Ordering::SeqCst);
                // Preserve consumed HTTP bytes and partial response writes. A
                // consumed wake is followed by the pipe's blocking read/select.
                handshake = mid.handshake();
            }
            Err(tungstenite::HandshakeError::Failure(error)) => {
                // Failed handshakes drop their stream, which also closes the
                // shared Pipe. That side effect must not hide malformed HTTP.
                let eof = matches!(
                    &error,
                    tungstenite::Error::ConnectionClosed
                        | tungstenite::Error::AlreadyClosed
                        | tungstenite::Error::Protocol(
                            tungstenite::error::ProtocolError::HandshakeIncomplete
                        )
                ) || matches!(&error,tungstenite::Error::Io(e) if e.kind()==io::ErrorKind::UnexpectedEof);
                if closure.is_closed() && eof {
                    return Ok(());
                }
                return Err(error.to_string());
            }
        }
    };
    drop(_product_guard);
    drop(_infrastructure_guard);
    control
        .set_read_timeout(Some(Duration::from_millis(5)))
        .map_err(|e| e.to_string())?;
    let mut held = std::collections::VecDeque::new();
    let mut inbound: Option<Vec<u8>> = None;
    // A client that is busy elsewhere applies backpressure: tungstenite keeps
    // a message whose write timed out and the next flush continues it.
    let mut unflushed = false;
    loop {
        if closure.is_closed() {
            return Ok(());
        }
        if unflushed {
            match ws.flush() {
                Ok(()) => unflushed = false,
                Err(error) if blocked(&error) => {}
                Err(error) if closure.is_closed() || peer_gone(&error) => return Ok(()),
                Err(error) => return Err(error.to_string()),
            }
        }
        let mut output_budget = QUEUE;
        for _ in 0..QUEUE {
            if backend
                .gate
                .as_ref()
                .is_some_and(|(gate, _, _)| gate.active().is_some())
            {
                break;
            }
            let Some(bytes) = held.pop_front() else {
                break;
            };
            output_budget -= 1;
            match ws.send(Message::binary(bytes)) {
                Ok(()) => {}
                Err(error) if blocked(&error) => unflushed = true,
                Err(error) if closure.is_closed() || peer_gone(&error) => return Ok(()),
                Err(error) => return Err(error.to_string()),
            }
        }
        // Service input after at most QUEUE output messages, even when an
        // event producer continuously replenishes the bounded output queue.
        for _ in 0..output_budget {
            match backend.output.try_recv() {
                Ok(output) => match output {
                    PeerOutput::Binary(bytes) => {
                        if let Some((gate, connection_id, generation)) = &backend.gate
                            && let Some(activation) = gate.active()
                        {
                            if held.len() >= QUEUE {
                                return Err("held output queue limit".into());
                            }
                            gate.reached
                                .try_send(OutputHoldReceipt {
                                    activation,
                                    connection_id: *connection_id,
                                    generation: *generation,
                                    role,
                                    bytes: bytes.len(),
                                })
                                .map_err(|_| "output hold receipt queue full")?;
                            held.push_back(bytes);
                            continue;
                        }
                        match ws.send(Message::binary(bytes)) {
                            Ok(()) => {}
                            Err(error) if blocked(&error) => unflushed = true,
                            Err(error) if closure.is_closed() || peer_gone(&error) => {
                                return Ok(());
                            }
                            Err(error) => return Err(error.to_string()),
                        }
                        #[cfg(test)]
                        if let Some(refill) = &backend.after_output {
                            refill();
                        }
                    }
                    PeerOutput::Close(reason) => {
                        let _ = ws.close(Some(CloseFrame {
                            code: CloseCode::Policy,
                            reason: reason.into(),
                        }));
                        return Ok(());
                    }
                },
                Err(flume::TryRecvError::Empty) => break,
                Err(flume::TryRecvError::Disconnected) => return Ok(()),
            }
        }
        // A simulator that falls behind applies backpressure: hold the frame
        // and stop reading until its input queue has room.
        if let Some(bytes) = inbound.take() {
            match backend.input.try_send(bytes) {
                Ok(()) => {}
                Err(flume::TrySendError::Full(bytes)) => {
                    inbound = Some(bytes);
                    thread::sleep(Duration::from_millis(1));
                    continue;
                }
                Err(flume::TrySendError::Disconnected(_)) if closure.is_closed() => {
                    return Ok(());
                }
                Err(error) => return Err(format!("bridge input unavailable: {error}")),
            }
        }
        match ws.read() {
            Ok(Message::Binary(bytes)) => inbound = Some(bytes.to_vec()),
            Ok(Message::Close(_)) => return Ok(()),
            Ok(Message::Ping(_) | Message::Pong(_)) => {}
            Err(tungstenite::Error::Io(error))
                if matches!(
                    error.kind(),
                    io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
                ) => {}
            Err(error) if closure.is_closed() || peer_gone(&error) => return Ok(()),
            Err(error) => return Err(error.to_string()),
            _ => return Err("bridge requires binary protocol messages".into()),
        }
    }
}

/// A socket timeout: nothing was lost and the operation can be retried.
fn blocked(error: &tungstenite::Error) -> bool {
    matches!(error, tungstenite::Error::Io(error) if matches!(error.kind(), io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock))
}

/// The engine side hung up; reads and writes treat that as a clean close.
fn peer_gone(error: &tungstenite::Error) -> bool {
    match error {
        tungstenite::Error::ConnectionClosed | tungstenite::Error::AlreadyClosed => true,
        tungstenite::Error::Io(error) => matches!(
            error.kind(),
            io::ErrorKind::UnexpectedEof | io::ErrorKind::BrokenPipe
        ),
        _ => false,
    }
}

async fn bridge_peer(
    mut peer: MemoryPeer,
    role: ConnectionRole,
    input: Receiver<Vec<u8>>,
    output: Sender<PeerOutput>,
    closure: Arc<Closure>,
    server_wake: Sender<()>,
) -> Result<PeerReceipt, String> {
    struct WakeOnDrop(Sender<()>);
    impl Drop for WakeOnDrop {
        fn drop(&mut self) {
            let _ = self.0.try_send(());
        }
    }
    let _wake_on_exit = WakeOnDrop(server_wake.clone());
    // This local is dropped before _wake_on_exit, including while unwinding.
    let output = output;
    let mut receipt = PeerReceipt {
        role,
        generation: peer.generation(),
        connection_id: peer.connection_id(),
        inbound_frames: 0,
        outbound_frames: 0,
    };
    let result = async {
        loop {
            tokio::select! {
                _ = closure.closed.recv_async() => break,
                bytes = input.recv_async() => match bytes {
                    Ok(bytes) => {
                        tokio::select! { _ = closure.closed.recv_async() => break, result = peer.send(bytes) => result? }
                        receipt.inbound_frames += 1;
                    },
                    Err(_) => break,
                },
                next = peer.recv() => match next {
                    Some(next) => {
                        let closing = matches!(next, PeerOutput::Close(_));
                        tokio::select! {
                            _ = closure.closed.recv_async() => break,
                            sent = output.send_async(next) => if let Err(error) = sent {
                                // Both branches may be ready after explicit byte
                                // retirement. Preserve unexpected consumer loss.
                                if closure.is_closed() { break; }
                                return Err(format!("memory peer output connection {} generation {} role {role:?}: {error}", receipt.connection_id, receipt.generation));
                            }
                        }
                        receipt.outbound_frames += 1;
                        let _=server_wake.try_send(());
                        if closing { break; }
                    },
                    None => break,
                }
            }
        }
        Ok::<(), String>(())
    }.await;
    let closed = peer.close().await;
    result.and(closed).map(|_| receipt)
}

async fn drain(
    tasks: &mut tokio::task::JoinSet<Result<PeerReceipt, String>>,
    completed: &mut Vec<Result<PeerReceipt, String>>,
    stop: &mut tokio::sync::watch::Receiver<bool>,
) -> Result<Vec<PeerReceipt>, String> {
    // Teardown is an infrastructure bound, independent of paused product time.
    let watchdog = byte_pipe::timeout_wake(
        Arc::new(SystemTransportTime),
        Instant::now() + PEER_DRAIN_TIMEOUT,
    )
    .map_err(|e| e.to_string())?;
    drain_until(tasks, completed, stop, &watchdog.expired).await
}

async fn drain_until(
    tasks: &mut tokio::task::JoinSet<Result<PeerReceipt, String>>,
    completed: &mut Vec<Result<PeerReceipt, String>>,
    stop: &mut tokio::sync::watch::Receiver<bool>,
    expired: &Receiver<()>,
) -> Result<Vec<PeerReceipt>, String> {
    let joined=async {
        if *stop.borrow(){return Err("harness shutdown interrupted peer barrier");}
        while !tasks.is_empty(){
            tokio::select! {
                _=expired.recv_async()=>return Err("simulator peer barrier deadline; tasks aborted"),
                _=stop.changed()=>return Err("harness shutdown interrupted peer barrier"),
                result=tasks.join_next()=>if let Some(result)=result{completed.push(result.unwrap_or_else(|e|Err(format!("simulator bridge task failed: {e}"))));}
            }
        }
        Ok(())
    }.await;
    if let Err(error) = joined {
        tasks.abort_all();
        while tasks.join_next().await.is_some() {}
        completed.push(Err(error.into()));
    }
    let results = std::mem::take(completed);
    let mut receipts = Vec::new();
    let mut errors = Vec::new();
    for result in results {
        match result {
            Ok(receipt) => receipts.push(receipt),
            Err(error) => errors.push(error),
        }
    }
    if errors.is_empty() {
        Ok(receipts)
    } else {
        Err(format!(
            "{}; owned joined peer receipts: {receipts:?}",
            errors.join("; ")
        ))
    }
}

async fn host_actor(
    host: &mut SimulatorHost,
    commands: Receiver<Command>,
    mut stop: tokio::sync::watch::Receiver<bool>,
    clock: Option<Arc<ControlledTime>>,
    mailbox: Arc<Mutex<file_reaping::Mailbox>>,
) -> Result<(), String> {
    let mut tasks = tokio::task::JoinSet::new();
    let mut completed = Vec::new();
    loop {
        tokio::select! {
            _ = stop.changed() => {
                tasks.abort_all();
                while tasks.join_next().await.is_some() {}
                return host.shutdown().await;
            },
            next = tasks.join_next(), if !tasks.is_empty() => if let Some(result) = next {
                let result=result.unwrap_or_else(|e|Err(format!("simulator bridge task failed: {e}")));
                file_reaping::observe_actor_result(&mailbox,&result);
                completed.push(result);
            },
            command = commands.recv_async() => match command {
                Ok(Command::Advance{delta,reply})=>{
                    let result=async {
                        let clock=clock.as_ref().ok_or("harness uses system time")?;
                        if delta.subsec_nanos()%1_000_000!=0{return Err("simulator clock requires whole milliseconds".into());}
                        let ms=u64::try_from(delta.as_millis()).map_err(|_|"clock advance overflow")?;
                        let state=host.operator(&serde_json::json!({"action":"advance","ms":ms})).await?;
                        tokio::time::advance(delta).await;
                        tokio::task::yield_now().await;
                        clock.reap().await?;
                        Ok((clock.now(),state["state"]["clock_ms"].as_u64().ok_or("missing simulator clock")?))
                    }.await;
                    let _=reply.send(result);
                },
                Ok(Command::Connect { client, role, closure, server_wake, output_gate, reply }) => {
                    if let Err(error)=file_reaping::actor_admission(&mailbox,tasks.len()+completed.len()) { let _=reply.send(Err(error));continue; }
                    let sim_role = match role { ConnectionRole::Instruction => Role::Instruction, ConnectionRole::File => Role::FileStream };
                    // A client that just dropped its instruction connection is
                    // still bridged and retired by other tasks; let them run
                    // before refusing the reconnect that follows it.
                    let deadline=std::time::Instant::now()+std::time::Duration::from_secs(2);
                    let mut result=host.connect(&client, sim_role);
                    while matches!(&result,Err(e) if e.starts_with("machine instruction owner"))&&std::time::Instant::now()<deadline{
                        tokio::task::yield_now().await;
                        result=host.connect(&client, sim_role);
                    }
                    let result = result.map(|peer| {
                        let (input, incoming) = flume::bounded(QUEUE);
                        let (outgoing, output) = flume::bounded(QUEUE);
                        let connection_id = peer.connection_id();
                        let generation = peer.generation();
                        #[cfg(test)] let cleanup_gate=file_reaping::take_cleanup_gate(&mailbox,role);
                        tasks.spawn(async move {
                            #[cfg(test)] if let Some(gate)=cleanup_gate {file_reaping::cleanup_gate(&closure,gate).await?;}
                            bridge_peer(peer, role, incoming, outgoing, closure, server_wake).await
                        });
                        Backend { input, output,gate:Some((output_gate, connection_id, generation)), #[cfg(test)] after_output:None }
                    });
                    let _ = reply.send(result);
                },
                Ok(Command::Operator { command, reply }) => {
                    let result = tokio::select! { _ = stop.changed() => Err("harness shutting down".into()), result = host.operator(&command) => result };
                    let _ = reply.send(result);
                    if *stop.borrow() { tasks.abort_all(); while tasks.join_next().await.is_some() {} return host.shutdown().await; }
                },
                #[cfg(test)]
                Ok(Command::OwnedCounts {reply})=>{let _=reply.send((tasks.len(),completed.len()));},
                Ok(Command::ReapFiles { keys, mailbox }) => {
                    file_reaping::collect_files(&mut tasks,&mut completed,&mut stop,&keys,&mailbox).await;
                },
                Ok(Command::Barrier { reply }) => {
                    let _ = reply.send(drain(&mut tasks, &mut completed, &mut stop).await);
                    if *stop.borrow() { tasks.abort_all(); while tasks.join_next().await.is_some() {} return host.shutdown().await; }
                },
                Ok(Command::Shutdown { reply }) => { tasks.abort_all(); while tasks.join_next().await.is_some() {} let result = host.shutdown().await; let _ = reply.send(result.clone()); return result; },
                Err(_) => { tasks.abort_all(); while tasks.join_next().await.is_some() {} return host.shutdown().await; },
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lasercraft::{
        accessory_settings::Observed,
        identity::ExpectedIdentity,
        parity::Credentials,
        transport::{
            ConnectionInterrupt, QualificationEndpoint, TwoStageCall,
            connect_retained_expected_with_connector,
        },
    };
    use serde_json::json;
    use sha2::{Digest, Sha256};
    use std::{
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
    };
    static RUN: AtomicU64 = AtomicU64::new(0);

    fn harness() -> Harness {
        let base = std::env::var_os("CARGO_TARGET_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/reliability/sim-build")
            });
        Harness::new(&base.join("engine-host-evidence").join(format!(
            "{}-{}-{:016x}",
            std::process::id(),
            RUN.fetch_add(1, Ordering::SeqCst),
            rand::random::<u64>()
        )))
        .unwrap()
    }
    fn endpoint() -> QualificationEndpoint {
        QualificationEndpoint {
            address: "127.0.0.1:28900".parse().unwrap(),
            session_id: "550e8400-e29b-41d4-a716-446655440000".into(),
            origin: "atomm://renderer".into(),
            leaf_sha256: Sha256::digest(include_bytes!(
                "../../../tests/fixtures/localhost-cert.der"
            ))
            .into(),
        }
    }
    fn expected() -> ExpectedIdentity {
        ExpectedIdentity {
            machine_type: "M1 Ultra".into(),
            laser_power: 20.0,
            firmware: Some("m1-ultra-workflow-1".into()),
        }
    }
    fn credentials() -> Credentials<'static> {
        Credentials {
            user_id: "mk-guest",
            user_key: "bWFrZWJsb2NrLXh0b29s",
            timezone: "UTC",
            token: "",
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
            overall_timeout: Duration::from_secs(3),
        }
    }

    #[test]
    fn production_wire_admission_settings_file_and_next_owner_use_independent_host() {
        let mut harness = harness();
        harness
            .operator(json!({"action":"air_assist","state":"off","cut":2,"score":3}))
            .unwrap();
        let interrupt = ConnectionInterrupt::new();
        let (mut session, identity) = connect_retained_expected_with_connector(
            &endpoint(),
            credentials(),
            call(),
            Instant::now(),
            &interrupt,
            Some(&expected()),
            harness.connector(),
        )
        .unwrap();
        assert_eq!(identity.code, 0);
        let settings = session.read_device_settings(10, Instant::now()).unwrap();
        let settings = settings.evidence().projection().unwrap();
        assert_eq!(settings.airassist_cut, Observed::Value(2));
        assert_eq!(settings.airassist_grave, Observed::Value(3));
        let pair = session.into_file_pair(Instant::now()).unwrap();
        pair.file_cancel_handle().cancel();
        drop(pair);
        let first = harness.close_connections().unwrap();
        assert_eq!(first.len(), 2);
        let instruction = first
            .iter()
            .find(|r| r.role == ConnectionRole::Instruction)
            .unwrap();
        let file = first
            .iter()
            .find(|r| r.role == ConnectionRole::File)
            .unwrap();
        assert_eq!(file.generation, instruction.generation);
        assert!(file.connection_id > instruction.connection_id);
        assert!(instruction.inbound_frames >= 5);
        assert!(instruction.outbound_frames >= 5);
        assert_eq!(file.inbound_frames, 0);
        let (mut next, _) = connect_retained_expected_with_connector(
            &endpoint(),
            credentials(),
            call(),
            Instant::now(),
            &ConnectionInterrupt::new(),
            Some(&expected()),
            harness.connector(),
        )
        .unwrap();
        assert_eq!(next.read_identity(20, Instant::now()).unwrap().code, 0);
        drop(next);
        let second = harness.close_connections().unwrap();
        assert_eq!(second.len(), 1);
        assert_eq!(second[0].generation, instruction.generation + 1);
        assert!(second[0].connection_id > file.connection_id);
        harness.shutdown().unwrap();
    }

    #[test]
    fn harness_drop_interrupts_and_joins_while_retained_owner_still_exists() {
        let harness = harness();
        let (mut session, _) = connect_retained_expected_with_connector(
            &endpoint(),
            credentials(),
            call(),
            Instant::now(),
            &ConnectionInterrupt::new(),
            Some(&expected()),
            harness.connector(),
        )
        .unwrap();
        drop(harness);
        assert!(session.read_identity(10, Instant::now()).is_err());
    }

    fn raw_endpoint() -> IdentityEndpoint {
        let endpoint = endpoint();
        IdentityEndpoint {
            address: endpoint.address,
            server_name: "127.0.0.1".into(),
            session_id: endpoint.session_id,
            origin: endpoint.origin,
            leaf_sha256: endpoint.leaf_sha256,
        }
    }

    fn raw_websocket(harness: &Harness) -> tungstenite::WebSocket<Box<dyn ByteStream>> {
        use tungstenite::client::IntoClientRequest;
        let endpoint = raw_endpoint();
        let deadline = Instant::now() + Duration::from_secs(2);
        let pending = harness
            .connector()
            .connect(
                &endpoint,
                ConnectionRole::Instruction,
                Duration::from_secs(1),
                deadline,
            )
            .unwrap();
        let control = pending.control();
        control
            .set_read_timeout(Some(Duration::from_secs(1)))
            .unwrap();
        control
            .set_write_timeout(Some(Duration::from_secs(1)))
            .unwrap();
        let stream = pending.establish(Duration::from_secs(1), deadline).unwrap();
        let mut request = format!(
            "wss://127.0.0.1:28900/websocket?function=instruction&id={}",
            endpoint.session_id
        )
        .into_client_request()
        .unwrap();
        request
            .headers_mut()
            .insert("Origin", endpoint.origin.parse().unwrap());
        tungstenite::client(request, stream).unwrap().0
    }

    #[test]
    fn close_barrier_fences_concurrent_connector_admission() {
        let harness = Arc::new(harness());
        let (entered, waiting) = flume::bounded(1);
        let (release, held) = flume::bounded(1);
        *harness.connector.barrier_hook.lock().unwrap() = Some((entered, held));
        let closing = harness.clone();
        let barrier = thread::spawn(move || closing.close_connections());
        waiting.recv_timeout(JOIN_TIMEOUT).unwrap();
        let fenced = matches!(
            harness.connector.workers.try_lock(),
            Err(std::sync::TryLockError::WouldBlock)
        );
        let short = harness.connector().connect(
            &raw_endpoint(),
            ConnectionRole::Instruction,
            Duration::from_millis(5),
            Instant::now() + JOIN_TIMEOUT,
        );
        assert!(
            matches!(short, Err(TransportError::Timeout)),
            "connect timeout must bound waiting on admission fence"
        );
        let connector = harness.connector();
        let (started, starting) = flume::bounded(1);
        let (connected, result) = flume::bounded(1);
        let connect = thread::spawn(move || {
            started.send(()).unwrap();
            let next = connector.connect(
                &raw_endpoint(),
                ConnectionRole::Instruction,
                Duration::from_secs(2),
                Instant::now() + JOIN_TIMEOUT,
            );
            let _ = connected.send(next);
        });
        starting.recv_timeout(JOIN_TIMEOUT).unwrap();
        let premature = result.recv_timeout(Duration::from_millis(20));
        release.send(()).unwrap();
        let receipts = barrier.join().unwrap().unwrap();
        let arrived_early = premature.is_ok();
        let pending = match premature {
            Ok(result) => result,
            Err(_) => result.recv_timeout(JOIN_TIMEOUT).unwrap(),
        }
        .unwrap();
        drop(pending);
        connect.join().unwrap();
        let next = harness.close_connections().unwrap();
        assert!(
            fenced,
            "admission mutex must remain held through host barrier"
        );
        assert!(
            !arrived_early,
            "connector registered during the held barrier"
        );
        assert!(receipts.is_empty());
        assert_eq!(next.len(), 1);
        let mut harness = match Arc::try_unwrap(harness) {
            Ok(harness) => harness,
            Err(_) => panic!("worker retained harness"),
        };
        harness.shutdown().unwrap();
    }

    #[test]
    fn host_eof_finishes_pending_production_idle_read_without_timeout() {
        let mut harness = harness();
        let (mut session, _) = connect_retained_expected_with_connector(
            &endpoint(),
            credentials(),
            call(),
            Instant::now(),
            &ConnectionInterrupt::new(),
            Some(&expected()),
            harness.connector(),
        )
        .unwrap();
        let pending_reads = harness.connector.workers.lock().unwrap()[0]
            .client_reads
            .clone();
        let (done, result) = flume::bounded(1);
        let read = thread::spawn(move || {
            let observed = session.poll_idle(Duration::from_millis(100));
            let _ = done.send(observed);
        });
        let deadline = Instant::now() + Duration::from_secs(1);
        while pending_reads.load(Ordering::SeqCst) == 0 {
            assert!(
                Instant::now() < deadline,
                "production read never reached byte wait"
            );
            thread::yield_now();
        }
        harness.operator(json!({"action":"shutdown"})).unwrap();
        let observed = result
            .recv_timeout(Duration::from_millis(500))
            .expect("host EOF must wake byte read");
        assert!(
            observed.is_err(),
            "idle read timed out successfully instead of observing host EOF"
        );
        assert_ne!(
            observed.unwrap_err().failure,
            lasercraft::transport::StageFailure::Timeout
        );
        read.join().unwrap();
        assert_eq!(harness.close_connections().unwrap().len(), 1);
        harness.shutdown().unwrap();
    }

    #[test]
    fn raw_websocket_oversize_is_rejected_before_simulator_protocol_dispatch() {
        let mut harness = harness();
        let mut socket = raw_websocket(&harness);
        let _ = socket.send(Message::binary(vec![
            0;
            lasercraft_simulator::wire::MAX_BODY
                + 11
        ]));
        assert!(socket.read().is_err());
        drop(socket);
        let error = harness.close_connections().unwrap_err();
        assert!(error.contains("Message too long"), "{error}");
        let config = websocket_config();
        assert_eq!(
            config.max_message_size,
            Some(lasercraft_simulator::wire::MAX_BODY + 10)
        );
        assert_eq!(config.max_frame_size, config.max_message_size);
        assert!(harness.shutdown().unwrap_err().contains("Message too long"));
    }

    #[test]
    fn raw_websocket_at_limit_reaches_independent_protocol_decoder() {
        let mut harness = harness();
        let mut socket = raw_websocket(&harness);
        let _ = socket.send(Message::binary(vec![
            0;
            lasercraft_simulator::wire::MAX_BODY
                + 10
        ]));
        // Wait for the decoder's refusal to close the socket; a busy machine
        // can take longer than one read timeout.
        let deadline = Instant::now() + Duration::from_secs(20);
        while matches!(
            socket.read(),
            Err(tungstenite::Error::Io(e)) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut)
        ) && Instant::now() < deadline
        {}
        drop(socket);
        let error = harness.close_connections().unwrap_err();
        assert!(
            error.contains("magic or length"),
            "expected independent decoder refusal, got {error}"
        );
        assert!(harness.shutdown().unwrap_err().contains("magic or length"));
    }

    #[tokio::test(start_paused = true)]
    async fn barrier_deadline_aborts_and_joins_stalled_tasks() {
        let mut tasks = tokio::task::JoinSet::new();
        tasks.spawn(std::future::pending::<Result<PeerReceipt, String>>());
        let mut completed = Vec::new();
        let (_stop, mut stopping) = tokio::sync::watch::channel(false);
        let (fired, expired) = flume::bounded(1);
        fired.send(()).unwrap();
        let error = drain_until(&mut tasks, &mut completed, &mut stopping, &expired)
            .await
            .unwrap_err();
        assert!(error.contains("barrier deadline"));
        assert!(tasks.is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn stop_interrupts_barrier_and_drains_all_tasks() {
        let mut tasks = tokio::task::JoinSet::new();
        tasks.spawn(std::future::pending::<Result<PeerReceipt, String>>());
        let mut completed = Vec::new();
        let (stop, mut stopping) = tokio::sync::watch::channel(false);
        tokio::spawn(async move {
            tokio::task::yield_now().await;
            stop.send(true).unwrap();
        });
        let error = drain(&mut tasks, &mut completed, &mut stopping)
            .await
            .unwrap_err();
        assert!(error.contains("shutdown interrupted peer barrier"));
        assert!(tasks.is_empty());
    }

    #[test]
    fn failed_test_barrier_keeps_worker_handles_owned_and_recoverable() {
        let mut harness = harness();
        let (mut session, _) = connect_retained_expected_with_connector(
            &endpoint(),
            credentials(),
            call(),
            Instant::now(),
            &ConnectionInterrupt::new(),
            Some(&expected()),
            harness.connector(),
        )
        .unwrap();
        let (entered, _notice) = flume::bounded(1);
        let (release, closed) = flume::bounded(1);
        drop(release);
        *harness.connector.barrier_hook.lock().unwrap() = Some((entered, closed));
        assert!(harness.close_connections().is_err());
        assert_eq!(harness.connector.workers.lock().unwrap().len(), 1);
        assert_eq!(session.read_identity(10, Instant::now()).unwrap().code, 0);
        drop(session);
        assert_eq!(harness.close_connections().unwrap().len(), 1);
        harness.shutdown().unwrap();
    }

    #[test]
    fn sustained_output_refill_does_not_starve_inbound_binary_frames() {
        use std::sync::atomic::AtomicUsize;
        use tungstenite::client::IntoClientRequest;
        let (client, server) = byte_pipe::pair();
        client
            .handle()
            .set_read_timeout(Some(Duration::from_millis(500)))
            .unwrap();
        let (input, inbound) = flume::bounded(QUEUE);
        let (outgoing, output) = flume::bounded(QUEUE);
        for _ in 0..QUEUE {
            outgoing.send(PeerOutput::Binary(vec![7])).unwrap();
        }
        let refilled = Arc::new(AtomicUsize::new(0));
        let count = refilled.clone();
        let refill = outgoing.clone();
        let backend = Backend {
            input,
            output,
            gate: None,
            after_output: Some(Box::new(move || {
                refill
                    .try_send(PeerOutput::Binary(vec![7]))
                    .expect("dequeued notification leaves exactly one slot");
                count.fetch_add(1, Ordering::SeqCst);
            })),
        };
        let endpoint = raw_endpoint();
        let session = endpoint.session_id.clone();
        let bridge = thread::spawn(move || {
            websocket_bridge(
                server,
                backend,
                ConnectionRole::Instruction,
                "atomm://renderer",
                &session,
                Arc::new(SystemTransportTime),
                Arc::new(AtomicUsize::new(0)),
            )
        });
        let mut request = format!(
            "wss://127.0.0.1:28900/websocket?function=instruction&id={}",
            endpoint.session_id
        )
        .into_client_request()
        .unwrap();
        request
            .headers_mut()
            .insert("Origin", "atomm://renderer".parse().unwrap());
        let mut socket = tungstenite::client(request, client).unwrap().0;
        socket
            .send(Message::binary(b"inbound-probe".to_vec()))
            .unwrap();
        let deadline = Instant::now() + Duration::from_millis(500);
        let mut forwarded = None;
        while Instant::now() < deadline {
            if let Ok(bytes) = inbound.try_recv() {
                forwarded = Some(bytes);
                break;
            }
            if socket.read().is_err() {
                break;
            }
        }
        drop(socket);
        bridge.join().unwrap().unwrap();
        assert_eq!(forwarded, Some(b"inbound-probe".to_vec()));
        assert!(refilled.load(Ordering::SeqCst) >= QUEUE);
    }
}

#[cfg(test)]
mod settings_fault_tests;

#[cfg(test)]
mod settings_phase_fault_tests;

#[cfg(test)]
mod controlled_distance_tests;

#[cfg(test)]
mod distance_sequences;

#[cfg(test)]
mod handshake_wake_tests;

#[cfg(test)]
mod bridge_closed_output_tests;

#[cfg(test)]
mod firmware_lifecycle_tests;

#[cfg(test)]
mod controlled_settings_lifecycle_tests;

#[cfg(test)]
mod owner_join_tail_tests;

#[cfg(test)]
mod controlled_vendor_marking_tests;

#[cfg(test)]
mod simulator_scope_tests;

#[cfg(test)]
mod home_tests;

#[cfg(test)]
mod preparation_priority_tests;
