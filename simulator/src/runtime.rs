//! Independent bounded TLS/WebSocket, operator and lifecycle runtime.
pub use crate::host::Shared;
use crate::{
    cli::Config,
    host::{
        Input, Output, close_reason, operator_action, process_peer, reserve_connection,
        retire_connection, studio_updates,
    },
    model::Machine,
    wire,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader, DuplexStream},
    net::TcpListener,
    sync::mpsc,
    time::{sleep, timeout},
};
use tokio_rustls::TlsAcceptor;
use tokio_tungstenite::tungstenite::{
    Message,
    handshake::server::{ErrorResponse, Request, Response},
    http::StatusCode,
    protocol::{CloseFrame, WebSocketConfig, frame::coding::CloseCode},
};
pub async fn run(
    config: Config,
    shutdown: Arc<AtomicBool>,
    ready: std::sync::mpsc::SyncSender<u16>,
) -> Result<(), String> {
    run_with_operator_reply_hold(config, shutdown, ready, false).await
}
pub(crate) async fn run_with_operator_reply_hold(
    config: Config,
    shutdown: Arc<AtomicBool>,
    ready: std::sync::mpsc::SyncSender<u16>,
    operator_reply_hold: bool,
) -> Result<(), String> {
    run_on(config, shutdown, ready, operator_reply_hold, None).await
}

/// One byte stream the runtime serves, from TCP or memory.
trait Stream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<S: AsyncRead + AsyncWrite + Unpin + Send> Stream for S {}

/// Where the runtime accepts connections.
enum Listener {
    Tcp(TcpListener),
    Memory(mpsc::UnboundedReceiver<DuplexStream>),
}
impl Listener {
    /// The next connection and the local address it reached.
    async fn accept(
        &mut self,
        memory: std::net::IpAddr,
    ) -> Option<(Box<dyn Stream>, std::net::IpAddr)> {
        match self {
            Self::Tcp(listener) => {
                let (stream, _) = listener.accept().await.ok()?;
                let local = stream.local_addr().ok()?.ip();
                Some((Box::new(stream), local))
            }
            Self::Memory(streams) => Some((Box::new(streams.recv().await?), memory)),
        }
    }
}
type MemoryListeners = (
    mpsc::UnboundedReceiver<DuplexStream>,
    mpsc::UnboundedReceiver<DuplexStream>,
);

/// The standalone runtime on its own thread with in-memory listeners: TLS,
/// WebSocket and the operator line protocol run as over TCP, but no port is
/// bound and no signal handler is installed. Use it in tests.
pub struct InProcessRuntime {
    device: mpsc::UnboundedSender<DuplexStream>,
    operator: mpsc::UnboundedSender<DuplexStream>,
    shutdown: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<Result<(), String>>>,
}
impl InProcessRuntime {
    /// Starts the runtime and returns once its ready.json is written.
    pub fn start(config: Config) -> Result<Self, String> {
        let (device, device_streams) = mpsc::unbounded_channel();
        let (operator, operator_streams) = mpsc::unbounded_channel();
        let shutdown = Arc::new(AtomicBool::new(false));
        let (ready, started) = std::sync::mpsc::sync_channel(1);
        let stopping = shutdown.clone();
        let thread = std::thread::Builder::new()
            .name("simulator-runtime".into())
            .spawn(move || {
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|e| e.to_string())?
                    .block_on(run_on(
                        config,
                        stopping,
                        ready,
                        false,
                        Some((device_streams, operator_streams)),
                    ))
            })
            .map_err(|e| e.to_string())?;
        let mut runtime = Self {
            device,
            operator,
            shutdown,
            thread: Some(thread),
        };
        if started.recv().is_err() {
            return Err(runtime.join().err().unwrap_or("simulator stopped".into()));
        }
        Ok(runtime)
    }
    fn connect(streams: &mpsc::UnboundedSender<DuplexStream>) -> DuplexStream {
        let (client, server) = tokio::io::duplex(1 << 16);
        // A stopped runtime drops `server`, so the client reads end of stream.
        let _ = streams.send(server);
        client
    }
    /// A new connection to the device port.
    pub fn connect_device(&self) -> DuplexStream {
        Self::connect(&self.device)
    }
    /// A new connection to the operator port.
    pub fn connect_operator(&self) -> DuplexStream {
        Self::connect(&self.operator)
    }
    /// Whether the runtime has stopped, as after an operator shutdown.
    pub fn is_finished(&self) -> bool {
        self.thread.as_ref().is_none_or(|t| t.is_finished())
    }
    /// Stops the runtime and returns its result.
    pub fn join(&mut self) -> Result<(), String> {
        self.shutdown.store(true, Ordering::SeqCst);
        match self.thread.take() {
            Some(thread) => thread.join().map_err(|_| "simulator runtime panicked")?,
            None => Ok(()),
        }
    }
}
impl Drop for InProcessRuntime {
    fn drop(&mut self) {
        let _ = self.join();
    }
}

async fn run_on(
    config: Config,
    shutdown: Arc<AtomicBool>,
    ready: std::sync::mpsc::SyncSender<u16>,
    operator_reply_hold: bool,
    memory: Option<MemoryListeners>,
) -> Result<(), String> {
    if operator_reply_hold && (!config.bind.is_loopback() || !config.advertise.is_loopback()) {
        return Err("Operator reply fixture requires loopback runtime".into());
    }
    if let Some(parent) = config.output.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&config.output)
            .map_err(|e| e.to_string())?;
    }
    #[cfg(not(unix))]
    std::fs::create_dir(&config.output).map_err(|e| e.to_string())?;
    let output = config.output.clone();
    let fallback = Machine::new(&config.advertise.to_string()).snapshot();
    let result = run_inner(config, shutdown, ready, operator_reply_hold, memory).await;
    if result.is_err() && !output.join("result.json").exists() {
        let _ = write_json(&output.join("result.json"), &fallback);
    }
    result
}
async fn run_inner(
    config: Config,
    shutdown: Arc<AtomicBool>,
    ready: std::sync::mpsc::SyncSender<u16>,
    operator_reply_hold: bool,
    memory: Option<MemoryListeners>,
) -> Result<(), String> {
    let cert = include_bytes!("../../tests/fixtures/localhost-cert.der");
    let key = include_bytes!("../../tests/fixtures/localhost-key.der");
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let server = rustls::ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS12])
        .map_err(|e| e.to_string())?
        .with_no_client_auth()
        .with_single_cert(
            vec![rustls::pki_types::CertificateDer::from(cert.to_vec())],
            rustls::pki_types::PrivateKeyDer::try_from(key.to_vec()).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
    let tls = TlsAcceptor::from(Arc::new(server));
    let in_process = memory.is_some();
    let (mut ws, mut ops, port, operator_port) = match memory {
        Some((device, operator)) => (Listener::Memory(device), Listener::Memory(operator), 0, 0),
        None => {
            let ws = TcpListener::bind((config.bind, config.port))
                .await
                .map_err(|e| e.to_string())?;
            let ops = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
                .await
                .map_err(|e| e.to_string())?;
            let port = ws.local_addr().map_err(|e| e.to_string())?.port();
            let operator_port = ops.local_addr().map_err(|e| e.to_string())?.port();
            (Listener::Tcp(ws), Listener::Tcp(ops), port, operator_port)
        }
    };
    let memory_address = std::net::IpAddr::V4(config.advertise);
    let host = crate::host::SimulatorHost::with_shutdown(config.clone(), shutdown.clone())?;
    let shared = host.shared.clone();
    let receipt_shared = shared.clone();
    let reply_hold = Arc::new(crate::operator_reply_hold::ReplyHold::new(
        operator_reply_hold,
        move |receipt| receipt_shared.event("operator_reply_fixture", receipt),
    ));
    let discovery = if config.discovery {
        crate::discovery::sockets(&shared)?
    } else {
        Vec::new()
    };
    let term: std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> = if in_process {
        Box::pin(std::future::pending())
    } else {
        Box::pin(termination()?)
    };
    tokio::pin!(term);
    let device_slots = Arc::new(tokio::sync::Semaphore::new(16));
    let operator_slots = Arc::new(tokio::sync::Semaphore::new(32));
    let mut tasks = tokio::task::JoinSet::new();
    for socket in discovery {
        let shared = shared.clone();
        tasks.spawn(async move {
            crate::discovery::serve(socket, shared).await;
        });
    }
    let encoded = STANDARD.encode(cert);
    let pem = format!(
        "-----BEGIN CERTIFICATE-----\n{}\n-----END CERTIFICATE-----\n",
        encoded
            .as_bytes()
            .chunks(64)
            .map(|v| std::str::from_utf8(v).unwrap())
            .collect::<Vec<_>>()
            .join("\n")
    );
    std::fs::write(config.output.join("tls.pem"), pem).map_err(|e| e.to_string())?;
    let profile = json!({"ip":config.advertise.to_string(),"port":port,"leaf_sha256":format!("{:x}",Sha256::digest(cert)),"timezone":"UTC","expected_identity":{"machine_type":"M1 Ultra","laser_power":20.0,"firmware":wire::VERSION}});
    write_json(&config.output.join("guest.json"), &profile)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(
            config.output.join("guest.json"),
            std::fs::Permissions::from_mode(0o600),
        )
        .map_err(|e| e.to_string())?;
    }
    let groups: Vec<_> = if config.multicast && config.discovery {
        crate::discovery::GROUPS
            .iter()
            .map(|(a, p)| json!([a.to_string(), p]))
            .collect()
    } else {
        Vec::new()
    };
    let readiness = json!({"version":wire::VERSION,"implementation":"rust","pid":std::process::id(),"port":port,"operator_port":operator_port,"guest_profile":config.output.join("guest.json"),"bind_address":config.bind.to_string(),"advertise_address":config.advertise.to_string(),"operator_address":"127.0.0.1","discovery_multicast":groups,"discovery_ports":if config.discovery{crate::discovery::PORTS.to_vec()}else{Vec::new()},"operator_reply_hold":operator_reply_hold,"studio_events":config.studio_events,"clock_mode":if config.manual_clock{"manual"}else{"realtime"},"ui":if config.gui{json!({"kind":"gpui","title":"Lasercraft Simulator"})}else{Value::Null}});
    write_json(&config.output.join("ready.json"), &readiness)?;
    if !in_process {
        crate::cli::print_line(&readiness)?;
    }
    let _ = ready.send(operator_port);
    let notify_shared = shared.clone();
    tasks.spawn(async move {
        let mut tick = tokio::time::interval_at(
            tokio::time::Instant::now() + Duration::from_millis(100),
            Duration::from_millis(100),
        );
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tick.tick().await;
            let _ = studio_updates(&notify_shared, true, false).await;
        }
    });
    let lifetime_seconds = config.lifetime;
    let lifetime = async move {
        match lifetime_seconds {
            Some(seconds) => sleep(Duration::from_secs(seconds)).await,
            None => std::future::pending().await,
        }
    };
    tokio::pin!(lifetime);
    let signal = tokio::signal::ctrl_c();
    tokio::pin!(signal);
    let mut tick = tokio::time::interval(Duration::from_millis(25));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut previous = tokio::time::Instant::now();
    loop {
        tokio::select! {
            Some((stream, local_address)) = ws.accept(memory_address) => {
                if let Ok(permit) = device_slots.clone().try_acquire_owned() {
                        let shared = shared.clone();
                        let tls = tls.clone();
                        tasks.spawn(async move {
                            let _permit = permit;
                            if let Err(e) = connection(stream, local_address, tls, shared.clone()).await {
                                shared.event("connection_refused", json!({"reason": e}));
                            }
                        });
                    }
            },
            Some((stream, _)) = ops.accept(memory_address) => {
                if let Ok(permit) = operator_slots.clone().try_acquire_owned() {
                        let shared = shared.clone();
                        let reply_hold = reply_hold.clone();
                        tasks.spawn(async move {
                            let _permit = permit;
                            let _ = operator_connection(stream, &shared, &reply_hold).await;
                        });
                    }
            },
            _ = tasks.join_next(), if !tasks.is_empty() => {},
            _ = &mut lifetime => break,
            _ = &mut signal, if !in_process => break,
            _ = &mut term => break,
            _ = tick.tick() => {
                if shutdown.load(Ordering::SeqCst) { break }
                let now = tokio::time::Instant::now();
                let elapsed = now.duration_since(previous).as_millis().min(3_600_000) as u64;
                previous += Duration::from_millis(elapsed);
                if !config.manual_clock && elapsed > 0 {
                    shared.state.lock().unwrap().machine.advance_clock(elapsed);
                    shared.wake.notify_waiters();
                }
            }
        }
    }
    shutdown.store(true, Ordering::SeqCst);
    reply_hold.close();
    host.discard_settings_fault();
    shared.wake.notify_waiters();
    tasks.abort_all();
    while tasks.join_next().await.is_some() {}
    let final_state = shared.state.lock().unwrap().machine.snapshot();
    write_json(&config.output.join("result.json"), &final_state)?;
    shared.observer.lock().unwrap().finish();
    Ok(())
}
fn write_json(path: &Path, v: &Value) -> Result<(), String> {
    std::fs::write(
        path,
        serde_json::to_vec_pretty(v).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())
}
fn rejection(status: StatusCode, message: &str) -> ErrorResponse {
    let mut r = ErrorResponse::new(Some(message.to_owned()));
    *r.status_mut() = status;
    r
}
// Tungstenite requires its unboxed HTTP ErrorResponse in handshake callbacks.
#[allow(clippy::result_large_err)]
async fn connection(
    stream: Box<dyn Stream>,
    local_address: std::net::IpAddr,
    tls: TlsAcceptor,
    shared: Arc<Shared>,
) -> Result<(), String> {
    let stream = timeout(Duration::from_secs(3), tls.accept(stream))
        .await
        .map_err(|_| "TLS deadline")?
        .map_err(|e| e.to_string())?;
    let (tx, mut rx) = mpsc::channel(32);
    let closed = Arc::new(AtomicBool::new(false));
    let identity = Arc::new(Mutex::new(None));
    let store = identity.clone();
    let sh = shared.clone();
    let closed_copy = closed.clone();
    let callback = move |r: &Request, response: Response| {
        let pairs: Vec<_> = url::form_urlencoded::parse(r.uri().query().unwrap_or("").as_bytes())
            .into_owned()
            .collect();
        let mut q = HashMap::new();
        for (k, v) in pairs {
            if q.insert(k, v).is_some() {
                return Err(rejection(StatusCode::FORBIDDEN, "role schema"));
            }
        }
        if r.uri().path() != "/websocket"
            || q.len() != 2
            || r.headers().get("origin").and_then(|v| v.to_str().ok()) != Some("atomm://renderer")
        {
            return Err(rejection(StatusCode::FORBIDDEN, "role schema"));
        }
        let client = q
            .get("id")
            .filter(|s| s.chars().count() <= 128)
            .ok_or_else(|| rejection(StatusCode::FORBIDDEN, "client id"))?
            .clone();
        let role = q
            .get("function")
            .filter(|s| ["instruction", "file_stream"].contains(&s.as_str()))
            .ok_or_else(|| rejection(StatusCode::FORBIDDEN, "role"))?
            .clone();
        let (owner, c) = reserve_connection(
            &sh,
            client.clone(),
            &role,
            local_address,
            tx.clone(),
            closed_copy.clone(),
        )
        .map_err(|e| {
            rejection(
                if e == "session limit" {
                    StatusCode::SERVICE_UNAVAILABLE
                } else {
                    StatusCode::CONFLICT
                },
                &e,
            )
        })?;
        *store.lock().unwrap() = Some((client, role, owner.1, c));
        Ok(response)
    };
    let handshake = timeout(
        Duration::from_secs(3),
        tokio_tungstenite::accept_hdr_async_with_config(
            stream,
            callback,
            Some(
                WebSocketConfig::default()
                    .max_message_size(Some(wire::MAX_BODY + 10))
                    .max_frame_size(Some(wire::MAX_BODY + 10)),
            ),
        ),
    )
    .await
    .map_err(|_| "WebSocket handshake deadline".to_owned())
    .and_then(|r| r.map_err(|e| e.to_string()));
    let ws = match handshake {
        Ok(ws) => ws,
        Err(error) => {
            let reserved = identity.lock().unwrap().take();
            if let Some((client, role, generation, connection)) = reserved {
                connection.closed.store(true, Ordering::SeqCst);
                retire_connection(&shared, &(client, generation), &role, &connection, None).await;
            }
            return Err(error);
        }
    };
    let (client, role, generation, c) = identity
        .lock()
        .unwrap()
        .take()
        .ok_or("Missing connection admission")?;
    let owner = (client.clone(), generation);
    shared.event("role", json!({"client":client,"role":role}));
    let channel = role.clone();
    let (mut sink, mut source) = ws.split();
    let writer_shared = shared.clone();
    let writer_closed = closed.clone();
    let connection_id = c.id;
    let mut writer = tokio::spawn(async move {
        while let Some(output) = rx.recv().await {
            let (message, raw) = match output {
                Output::Binary(data) => (Message::Binary(data.clone().into()), Some(data)),
                Output::Close(reason) => (
                    Message::Close(Some(CloseFrame {
                        code: CloseCode::Policy,
                        reason: reason.into(),
                    })),
                    None,
                ),
            };
            let closing = matches!(message, Message::Close(_));
            if !matches!(
                timeout(Duration::from_secs(2), sink.send(message)).await,
                Ok(Ok(()))
            ) {
                break;
            }
            if let Some(raw) = raw {
                writer_shared.observer.lock().unwrap().frame(
                    "simulator → client",
                    &channel,
                    &raw,
                    connection_id,
                    None,
                );
            }
            if closing {
                // The reader owns peer closure. Reset/reboot must wait for its
                // acknowledgement rather than free a paused file role early.
                return;
            }
        }
        writer_closed.store(true, Ordering::SeqCst);
        writer_shared.wake.notify_waiters();
    });
    // Poll peer closure independently of instruction gates. A held marking or
    // Distance request must never keep a disconnected owner alive.
    let (incoming_tx, mut incoming_rx) = mpsc::channel(32);
    let reader_shared = shared.clone();
    let reader_closed = closed.clone();
    let mut reader = tokio::spawn(async move {
        while let Some(message) = source.next().await {
            match message {
                // Poll once more so Tungstenite flushes its automatic close
                // acknowledgement before the stream is retired.
                Ok(Message::Close(_)) => continue,
                Err(_) => break,
                Ok(Message::Ping(_) | Message::Pong(_)) => continue,
                Ok(message) => {
                    if !matches!(
                        timeout(
                            Duration::from_secs(2),
                            incoming_tx.send(match message {
                                Message::Binary(data) => Input::Binary(data.to_vec()),
                                _ => Input::NonBinary,
                            })
                        )
                        .await,
                        Ok(Ok(()))
                    ) {
                        break;
                    }
                }
            }
        }
        reader_closed.store(true, Ordering::SeqCst);
        reader_shared.wake.notify_waiters();
    });
    let (result, firmware_token) = process_peer(&shared, &owner, &role, &c, &mut incoming_rx).await;
    if result.is_err() {
        close_reason(&c, "simulator protocol refusal").await;
        if timeout(Duration::from_secs(3), &mut writer).await.is_err() {
            writer.abort();
            let _ = writer.await;
        }
    } else {
        writer.abort();
        let _ = writer.await;
    }
    if c.retiring.load(Ordering::SeqCst) {
        if timeout(Duration::from_secs(3), &mut reader).await.is_err() {
            reader.abort();
            let _ = reader.await;
        }
    } else {
        reader.abort();
        let _ = reader.await;
    }
    c.closed.store(true, Ordering::SeqCst);
    shared.wake.notify_waiters();
    retire_connection(&shared, &owner, &role, &c, firmware_token).await;
    result
}
async fn operator_connection(
    stream: Box<dyn Stream>,
    shared: &Arc<Shared>,
    hold: &crate::operator_reply_hold::ReplyHold,
) -> Result<(), String> {
    use tokio::io::AsyncReadExt;
    let (read, mut write) = tokio::io::split(stream);
    let mut reader = BufReader::new(read.take(8193));
    let mut line = Vec::new();
    let result = timeout(Duration::from_secs(5), reader.read_until(b'\n', &mut line)).await;
    let result = match result {
        Ok(Ok(_)) if line.len() <= 8192 && line.last() == Some(&b'\n') => {
            operator_command(shared, hold, &line).await
        }
        _ => Err("Operator line incomplete, oversized or timed out".into()),
    };
    let response = match result {
        Ok(v) => v,
        Err(e) => json!({"ok":false,"error":e}),
    };
    let mut encoded = serde_json::to_vec(&response).map_err(|e| e.to_string())?;
    encoded.push(b'\n');
    timeout(Duration::from_secs(2), write.write_all(&encoded))
        .await
        .map_err(|_| "Operator write deadline")?
        .map_err(|e| e.to_string())?;
    if response["shutdown"] == true {
        shared.shutdown.store(true, Ordering::SeqCst)
    }
    Ok(())
}
async fn operator_command(
    shared: &Arc<Shared>,
    hold: &crate::operator_reply_hold::ReplyHold,
    line: &[u8],
) -> Result<Value, String> {
    let command = wire::parse(line)?;
    let action = command["action"].as_str().unwrap_or("");
    if action.starts_with("operator_reply_") {
        return hold.control(&command);
    }
    if action == "reset" {
        hold.reset();
    }
    let token = hold.received(action, line)?;
    let result = operator_action(shared, &command).await;
    let token = if action == "preview" {
        match &result {
            Ok(response) => hold.preview_snapshot(&command, line, response)?,
            Err(_) => None,
        }
    } else {
        token
    };
    if let Some(token) = token {
        hold.applied(token, result.as_ref().is_ok_and(|v| v["ok"] == true))
            .await?;
    }
    result
}

#[cfg(unix)]
fn termination() -> Result<impl std::future::Future<Output = ()>, String> {
    let mut signal = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .map_err(|e| e.to_string())?;
    Ok(async move {
        signal.recv().await;
    })
}
#[cfg(not(unix))]
fn termination() -> Result<impl std::future::Future<Output = ()>, String> {
    Ok(std::future::pending())
}

#[cfg(test)]
mod operator_reply_tests {
    use super::*;
    use crate::operator_reply_hold::ReplyHold;
    pub(super) fn model_host() -> crate::host::SimulatorHost {
        let output = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../target/reliability/operator-reply-hold/model-tests")
            .join(format!("{}-{}", std::process::id(), rand::random::<u64>()));
        std::fs::create_dir_all(&output).unwrap();
        crate::host::SimulatorHost::new(Config {
            output,
            lifetime: Some(60),
            port: 0,
            bind: std::net::Ipv4Addr::LOCALHOST,
            advertise: std::net::Ipv4Addr::LOCALHOST,
            automatic_network: false,
            discovery: false,
            multicast: false,
            studio_events: false,
            record_wire: true,
            gui: false,
            manual_clock: true,
        })
        .unwrap()
    }
    #[tokio::test]
    async fn independent_effect_precedes_held_reply_and_query_bypasses_both_slots() {
        let mut host = model_host();
        let shared = host.shared.clone();
        // Independent model fixture only; no application/GUI authority or transport proof.
        shared.state.lock().unwrap().machine.state["status"] = json!("WORK_STARTED");
        let sink = shared.clone();
        let hold = Arc::new(ReplyHold::new(true, move |row| {
            sink.event("operator_reply_fixture", row)
        }));
        let armed = operator_command(
            &shared,
            &hold,
            b"{\"action\":\"operator_reply_arm\",\"deadline_ms\":4000}\n",
        )
        .await
        .unwrap();
        let mut tasks = Vec::new();
        let mut ids = Vec::new();
        for (action, status) in [("pause", "WORK_PAUSED"), ("stop", "WORK_STOPED")] {
            let h = hold.clone();
            let s = shared.clone();
            let raw = format!("{{\"action\":\"{action}\"}}\n");
            tasks.push(tokio::spawn(async move {
                operator_command(&s, &h, raw.as_bytes()).await
            }));
            let found = timeout(Duration::from_secs(1), async {
                loop {
                    let q = hold
                        .control(&json!({"action":"operator_reply_query"}))
                        .unwrap();
                    if let Some(slot) = q["slots"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .find(|x| x["action"] == action && x["phase"] == "held")
                    {
                        break slot["request_id"].clone();
                    }
                    tokio::task::yield_now().await;
                }
            })
            .await
            .unwrap();
            ids.push(found);
            assert!(!tasks.last().unwrap().is_finished());
            let q = operator_command(&shared, &hold, b"{\"action\":\"query\"}\n")
                .await
                .unwrap();
            assert_eq!(q["state"]["status"], status);
        }
        assert!(
            operator_command(&shared, &hold, b"{\"action\":\"stop\"}\n")
                .await
                .is_err()
        );
        hold.control(&json!({"action":"operator_reply_release","activation":armed["activation"],"request_id":ids[1],"outcome":"original"})).unwrap();
        assert_eq!(
            tasks.pop().unwrap().await.unwrap().unwrap()["state"]["status"],
            "WORK_STOPED"
        );
        hold.control(&json!({"action":"operator_reply_release","activation":armed["activation"],"request_id":ids[0],"outcome":"error"})).unwrap();
        assert_eq!(
            tasks.pop().unwrap().await.unwrap().unwrap_err(),
            "Injected operator reply failure"
        );
        assert_eq!(
            operator_command(&shared, &hold, b"{\"action\":\"query\"}\n")
                .await
                .unwrap()["state"]["status"],
            "WORK_STOPED"
        );
        hold.close();
        host.shutdown().await.unwrap();
    }
    pub(super) async fn tcp_call(addr: std::net::SocketAddr, command: Value) -> Value {
        let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
        let mut raw = serde_json::to_vec(&command).unwrap();
        raw.push(b'\n');
        stream.write_all(&raw).await.unwrap();
        let mut line = String::new();
        timeout(
            Duration::from_secs(5),
            BufReader::new(stream).read_line(&mut line),
        )
        .await
        .unwrap()
        .unwrap();
        serde_json::from_str(&line).unwrap()
    }
    pub(super) async fn tcp_held(addr: std::net::SocketAddr, action: &str) -> Value {
        timeout(Duration::from_secs(1), async {
            loop {
                let q = tcp_call(addr, json!({"action":"operator_reply_query"})).await;
                if let Some(slot) = q["slots"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|s| s["action"] == action && s["phase"] == "held")
                {
                    return slot["request_id"].clone();
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap()
    }
    #[tokio::test]
    async fn operator_reply_tcp_two_held_release_error_expiry_and_owned_shutdown() {
        let mut host = model_host();
        let shared = host.shared.clone();
        shared.state.lock().unwrap().machine.state["status"] = json!("WORK_STARTED");
        let sink = shared.clone();
        let hold = Arc::new(ReplyHold::new(true, move |row| {
            sink.event("operator_reply_fixture", row)
        }));
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();
        let (finish_tx, mut finish_rx) = tokio::sync::oneshot::channel();
        let h = hold.clone();
        let state = shared.clone();
        let server = tokio::spawn(async move {
            let mut tasks = tokio::task::JoinSet::new();
            loop {
                tokio::select! {
                    _=&mut finish_rx=>break,
                    accepted=listener.accept()=>{let(stream,_)=accepted.unwrap();let h=h.clone();let s=state.clone();tasks.spawn(async move{operator_connection(Box::new(stream),&s,&h).await});},
                    done=tasks.join_next(),if !tasks.is_empty()=>{done.unwrap().unwrap().unwrap();}
                }
            }
            h.close();
            while let Some(done) = tasks.join_next().await {
                done.unwrap().unwrap();
            }
        });
        let armed = tcp_call(
            addr,
            json!({"action":"operator_reply_arm","deadline_ms":4000}),
        )
        .await;
        assert_eq!(armed["ok"], true);
        let pause = tokio::spawn(tcp_call(addr, json!({"action":"pause"})));
        let p = tcp_held(addr, "pause").await;
        let stop = tokio::spawn(tcp_call(addr, json!({"action":"stop"})));
        let st = tcp_held(addr, "stop").await;
        assert!(!pause.is_finished() && !stop.is_finished());
        assert_eq!(
            tcp_call(addr, json!({"action":"query"})).await["state"]["status"],
            "WORK_STOPED"
        );
        assert_eq!(tcp_call(addr, json!({"action":"stop"})).await["ok"], false);
        for (id, outcome) in [(st, "original"), (p, "error")] {
            assert_eq!(tcp_call(addr,json!({"action":"operator_reply_release","activation":armed["activation"],"request_id":id,"outcome":outcome})).await["ok"],true);
        }
        assert_eq!(stop.await.unwrap()["ok"], true);
        assert_eq!(
            pause.await.unwrap()["error"],
            "Injected operator reply failure"
        );
        shared.state.lock().unwrap().machine.state["status"] = json!("WORK_STARTED");
        assert_eq!(
            tcp_call(
                addr,
                json!({"action":"operator_reply_arm","deadline_ms":100})
            )
            .await["ok"],
            true
        );
        let pause = tokio::spawn(tcp_call(addr, json!({"action":"pause"})));
        tcp_held(addr, "pause").await;
        assert_eq!(
            pause.await.unwrap()["error"],
            "Operator reply discarded or expired"
        );
        assert_eq!(
            tcp_call(
                addr,
                json!({"action":"operator_reply_arm","deadline_ms":4000})
            )
            .await["ok"],
            true
        );
        let stop = tokio::spawn(tcp_call(addr, json!({"action":"stop"})));
        tcp_held(addr, "stop").await;
        finish_tx.send(()).unwrap();
        assert_eq!(
            stop.await.unwrap()["error"],
            "Operator reply discarded or expired"
        );
        server.await.unwrap();
        host.shutdown().await.unwrap();
    }
}

#[cfg(test)]
#[path = "preview_hold_tests.rs"]
mod preview_hold_tests;
