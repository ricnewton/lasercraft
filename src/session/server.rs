//! The local live-session socket: `SessionServer` serves typed requests to
//! `SessionClient`s of the same user (CLI, MCP and tests).
use super::*;

/// A live-session request that produced no reply. `Session` is the session's
/// own transport failure: busy and unavailable queued nothing, while
/// outcome_unknown may still complete. `Transport` is a local socket failure.
#[derive(Debug, thiserror::Error)]
pub enum SessionClientError {
    #[error("{}: {message}", .failure.code())]
    Session {
        failure: SessionTransportFailure,
        message: String,
    },
    #[error("{0}")]
    Transport(String),
}
impl ErrorCode for SessionClientError {
    fn code(&self) -> &'static str {
        match self {
            Self::Session { failure, .. } => failure.code(),
            Self::Transport(_) => "transport_error",
        }
    }
}
impl From<std::io::Error> for SessionClientError {
    fn from(error: std::io::Error) -> Self {
        Self::Transport(error.to_string())
    }
}
impl From<String> for SessionClientError {
    fn from(message: String) -> Self {
        Self::Transport(message)
    }
}

pub struct SessionClient {
    path: PathBuf,
}
impl SessionClient {
    pub fn connect(path: impl AsRef<Path>) -> Result<Self, SessionClientError> {
        let path = path.as_ref().to_path_buf();
        // Connect now so a stale selection fails instead of becoming a headless session.
        let stream = UnixStream::connect(&path)
            .map_err(|e| format!("Cannot attach to {}: {e}", path.display()))?;
        check_peer(&stream)?;
        Ok(Self { path })
    }
    /// Send one request line on a new connection. The read timeout is set
    /// before the request goes out: once the session has replied it may close
    /// its end, and macOS then refuses socket options with EINVAL.
    fn send(
        &self,
        request: impl Serialize,
        read_timeout: Option<Duration>,
    ) -> Result<UnixStream, SessionClientError> {
        let mut stream =
            UnixStream::connect(&self.path).map_err(|e| format!("Session disconnected: {e}"))?;
        check_peer(&stream)?;
        stream.set_write_timeout(Some(Duration::from_secs(5)))?;
        stream.set_read_timeout(read_timeout)?;
        let mut bytes = serde_json::to_vec(&request).map_err(|e| e.to_string())?;
        if bytes.len() + 1 > automation::MAX_LINE_BYTES {
            return Err("Session request exceeds message limit".to_string().into());
        }
        bytes.push(b'\n');
        stream.write_all(&bytes)?;
        Ok(stream)
    }
    /// Send a [`CommandRequest`], or a raw [`LiveRequest`] the session types itself.
    pub fn request(&mut self, request: impl Serialize) -> Result<LiveReply, SessionClientError> {
        let stream = self.send(request, Some(Duration::from_secs(30)))?;
        // The request is out: without a reply it may still run.
        let lost = |message: String| SessionClientError::Session {
            failure: SessionTransportFailure::OutcomeUnknown,
            message,
        };
        let mut reader = BufReader::new(stream);
        let bytes = read_bounded_record(&mut reader, MAX_REPLY_BYTES)
            .map_err(|e| lost(format!("Session reply lost: {e}")))?
            .ok_or_else(|| lost("Session closed before replying".into()))?
            .map_err(lost)?;
        decode_session_reply(&bytes)
    }
    /// Follow the published snapshots: first the current sequence of each,
    /// then one [`SnapshotChange`] per republication. The session never
    /// queues them: a burst arrives as its latest sequence.
    pub fn watch(&self) -> Result<SnapshotWatch, SessionClientError> {
        let stream = self.send(
            LiveRequest {
                action: WATCH_ACTION.into(),
                ..Default::default()
            },
            None,
        )?;
        Ok(SnapshotWatch(BufReader::new(stream)))
    }
    /// A compact JSON summary of one published snapshot, with its sequence.
    pub fn snapshot_summary(
        &mut self,
        snapshot: SnapshotKind,
    ) -> Result<Value, SessionClientError> {
        let reply = self.request(LiveRequest {
            action: SUMMARY_ACTION.into(),
            arguments: json!({ "snapshot": snapshot }),
            ..Default::default()
        })?;
        reply
            .result
            .filter(|_| reply.ok)
            .ok_or_else(|| reply.error.unwrap_or_default().into())
    }
    /// Fill each required [`command::LIVE_GUARDS`] argument the caller left out
    /// with the session's current value, read just before sending. Explicit
    /// guards and document guards are left as given. Adapters call this; the
    /// GUI types its commands with explicit guards.
    pub fn fill_live_guards(
        &mut self,
        request: &mut LiveRequest,
    ) -> Result<(), SessionClientError> {
        let Some(spec) = crate::command::spec(&request.action) else {
            return Ok(());
        };
        if request.arguments.is_null() {
            request.arguments = json!({});
        }
        let Some(arguments) = request.arguments.as_object_mut() else {
            return Ok(());
        };
        for &(field, action, pointer) in crate::command::LIVE_GUARDS {
            if arguments.contains_key(field) || !spec.required().any(|name| name == field) {
                continue;
            }
            let reply = self.request(LiveRequest {
                action: action.into(),
                ..Default::default()
            })?;
            if let Some(value) = reply
                .result
                .as_ref()
                .and_then(|result| result.pointer(pointer))
            {
                arguments.insert(field.into(), value.clone());
            }
        }
        Ok(())
    }
}

/// A published session snapshot that clients can read and follow.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SnapshotKind {
    Editor,
    Device,
    Job,
}

/// One line of a snapshot watch: `snapshot` was republished at `sequence`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotChange {
    pub snapshot: SnapshotKind,
    pub sequence: u64,
}

/// Raw session actions outside [`Command`]: they read only published snapshots.
const WATCH_ACTION: &str = "watch_snapshots";
const SUMMARY_ACTION: &str = "snapshot_summary";

/// An open snapshot watch; it ends when the session shuts down.
pub struct SnapshotWatch(BufReader<UnixStream>);
impl SnapshotWatch {
    /// The watch's socket: shutting it down ends the watch from another thread.
    pub fn socket(&self) -> std::io::Result<UnixStream> {
        self.0.get_ref().try_clone()
    }
    /// Set on the watch's own handle: Windows doesn't carry a timeout set on
    /// a [`socket`](Self::socket) copy over to this one.
    pub fn set_read_timeout(&self, timeout: Option<Duration>) -> std::io::Result<()> {
        self.0.get_ref().set_read_timeout(timeout)
    }
}
impl Iterator for SnapshotWatch {
    type Item = SnapshotChange;
    fn next(&mut self) -> Option<SnapshotChange> {
        let line = read_bounded_record(&mut self.0, 1024).ok()??.ok()?;
        serde_json::from_slice(&line).ok()
    }
}

type Job = (CommandRequest, SyncSender<LiveReply>);
pub struct SessionServer {
    socket_path: PathBuf,
    pub(super) stop: Arc<AtomicBool>,
    accept_thread: Option<JoinHandle<()>>,
    worker_thread: Option<JoinHandle<()>>,
    pub(super) active_clients: Arc<AtomicUsize>,
}
impl SessionServer {
    pub fn start(
        handle: SessionHandle,
        notify: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> anyhow::Result<Self> {
        Self::start_with_notifier(handle, notify)
    }

    /// Start a live attachment server with a toolkit-independent wake-up callback.
    /// The callback runs on the request worker after a successful action other
    /// than session inspection, outside
    /// the document lock. It must return promptly; GUI adapters should schedule a
    /// redraw on their own event loop rather than render on this worker.
    pub fn start_with_notifier(
        handle: SessionHandle,
        notify: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> anyhow::Result<Self> {
        let base = runtime_base()?;
        let session_dir = base.join(format!("session-{}", handle.metadata().session_id));
        private_dir(&session_dir)?;
        let socket_path = session_dir.join(SOCKET_NAME);
        let listener = UnixListener::bind(&socket_path).inspect_err(|_| {
            let _ = fs::remove_dir(&session_dir);
        })?;
        if let Err(error) = crate::platform::restrict_to_owner(&socket_path)
            .and_then(|()| listener.set_nonblocking(true))
        {
            let _ = fs::remove_file(&socket_path);
            let _ = fs::remove_dir(&session_dir);
            return Err(error.into());
        }
        let (tx, rx) = mpsc::sync_channel::<Job>(QUEUE_SIZE);
        let stop = Arc::new(AtomicBool::new(false));
        let error_handle = handle.clone();
        let clipboard_notify = notify.clone();
        let active = Arc::new(AtomicUsize::new(0));
        let mut server = Self {
            socket_path,
            stop,
            accept_thread: None,
            worker_thread: None,
            active_clients: active.clone(),
        };
        server.worker_thread = Some(
            thread::Builder::new()
                .name("session-requests".into())
                .spawn(move || {
                    while let Ok((request, answer)) = rx.recv() {
                        // Discovery/inspection must not wake every open GUI just by
                        // enumerating sessions. It changes no document or view state.
                        let inspection = matches!(request.command, Command::Session(_));
                        let reply = handle.request(request);
                        if reply.ok
                            && !inspection
                            && let Some(notify) = &notify
                        {
                            notify();
                        }
                        let _ = answer.send(reply);
                    }
                })
                .map_err(|error| anyhow::anyhow!("Start session request worker: {error}"))?,
        );
        let stop_accept = server.stop.clone();
        server.accept_thread = Some(
            thread::Builder::new()
                .name("session-listener".into())
                .spawn(move || {
                    let mut clients: Vec<(UnixStream, JoinHandle<()>)> = Vec::new();
                    while !stop_accept.load(Ordering::Relaxed) {
                        // Drop the interrupt clone as soon as the handler exits,
                        // otherwise a completed request would retain its peer's EOF.
                        let mut index = 0;
                        while index < clients.len() {
                            if clients[index].1.is_finished() {
                                let (_, worker) = clients.swap_remove(index);
                                if worker.join().is_err() {
                                    eprintln!("Session client panicked");
                                }
                            } else {
                                index += 1;
                            }
                        }
                        match listener.accept() {
                            Ok((stream, _)) => {
                                if stop_accept.load(Ordering::Relaxed) {
                                    break;
                                }
                                // Windows sockets inherit the listener's
                                // non-blocking mode; clients use blocking I/O.
                                if stream.set_nonblocking(false).is_err() {
                                    continue;
                                }
                                if active.fetch_add(1, Ordering::AcqRel) >= MAX_CLIENTS {
                                    active.fetch_sub(1, Ordering::AcqRel);
                                    continue;
                                }
                                let tx = tx.clone();
                                let active = active.clone();
                                let error_handle = error_handle.clone();
                                let notify = clipboard_notify.clone();
                                let reservation = ActiveSessionClient(active);
                                let interrupt = match stream.try_clone() {
                                    Ok(interrupt) => interrupt,
                                    Err(error) => {
                                        eprintln!("Could not own session client socket: {error}");
                                        continue;
                                    }
                                };
                                let client_stop = stop_accept.clone();
                                // The reservation is dropped even if thread creation fails
                                // or a handler unwinds. The listener remains available.
                                match thread::Builder::new().name("session-client".into()).spawn(
                                    move || {
                                        let _reservation = reservation;
                                        if let Err(error) = serve_one_controlled(
                                            stream,
                                            &tx,
                                            &error_handle,
                                            notify.as_ref(),
                                            Duration::from_secs(25),
                                            Some(&client_stop),
                                        ) {
                                            eprintln!("Session client failed: {error}");
                                        }
                                    },
                                ) {
                                    Ok(worker) => clients.push((interrupt, worker)),
                                    Err(error) => {
                                        eprintln!("Could not start session client: {error}")
                                    }
                                }
                            }
                            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                                thread::sleep(Duration::from_millis(20))
                            }
                            Err(_) => break,
                        }
                    }
                    // This also runs after listener failure. A slow client cannot
                    // extend shutdown indefinitely by dripping an unfinished line.
                    stop_accept.store(true, Ordering::Relaxed);
                    for (stream, _) in &clients {
                        let _ = stream.shutdown(std::net::Shutdown::Both);
                    }
                    for (_, worker) in clients {
                        if worker.join().is_err() {
                            eprintln!("Session client panicked during shutdown");
                        }
                    }
                })
                .map_err(|error| anyhow::anyhow!("Start session listener: {error}"))?,
        );
        Ok(server)
    }
    pub fn socket_path(&self) -> &Path {
        &self.socket_path
    }

    /// Accepted client handlers that have not yet exited.
    pub fn active_clients(&self) -> usize {
        self.active_clients.load(Ordering::Acquire)
    }
}
impl Drop for SessionServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.accept_thread.take() {
            let _ = thread.join();
        }
        if let Some(thread) = self.worker_thread.take() {
            let _ = thread.join();
        }
        let _ = fs::remove_file(&self.socket_path);
        if let Some(parent) = self.socket_path.parent() {
            let _ = fs::remove_dir(parent);
        }
    }
}

pub(super) struct ActiveSessionClient(pub(super) Arc<AtomicUsize>);
impl Drop for ActiveSessionClient {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SessionTransportFailure {
    SessionBusy,
    SessionUnavailable,
    OutcomeUnknown,
}
impl SessionTransportFailure {
    pub fn code(self) -> &'static str {
        match self {
            Self::SessionBusy => "session_busy",
            Self::SessionUnavailable => "session_unavailable",
            Self::OutcomeUnknown => "outcome_unknown",
        }
    }
}
fn write_transport_failure(
    stream: &mut UnixStream,
    code: SessionTransportFailure,
    message: &str,
) -> anyhow::Result<()> {
    // Do not acquire session state to report a transport failure: the worker
    // may still own it. No fabricated/stale session metadata accompanies this.
    serde_json::to_writer(
        &mut *stream,
        &json!({"transport_failure":{"code":code,"message":message}}),
    )?;
    Ok(stream.write_all(b"\n")?)
}

#[cfg(test)]
pub(super) fn serve_one(
    stream: UnixStream,
    tx: &SyncSender<Job>,
    handle: &SessionHandle,
    notify: Option<&Arc<dyn Fn() + Send + Sync>>,
) -> anyhow::Result<()> {
    serve_one_with_timeout(stream, tx, handle, notify, Duration::from_secs(25))
}
#[cfg(test)]
pub(super) fn serve_one_with_timeout(
    stream: UnixStream,
    tx: &SyncSender<Job>,
    handle: &SessionHandle,
    notify: Option<&Arc<dyn Fn() + Send + Sync>>,
    timeout: Duration,
) -> anyhow::Result<()> {
    serve_one_controlled(stream, tx, handle, notify, timeout, None)
}

pub(super) fn serve_one_controlled(
    mut stream: UnixStream,
    tx: &SyncSender<Job>,
    handle: &SessionHandle,
    notify: Option<&Arc<dyn Fn() + Send + Sync>>,
    timeout: Duration,
    stop: Option<&AtomicBool>,
) -> anyhow::Result<()> {
    check_peer(&stream)?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    let mut reader = BufReader::new(stream.try_clone()?);
    let record = automation::read_record(&mut reader);
    if stop.is_some_and(|stop| stop.load(Ordering::Relaxed)) {
        return Ok(());
    }
    let bytes = match record? {
        Some(Ok(bytes)) => bytes,
        Some(Err(message)) => {
            return write_error(&mut stream, handle, "message_too_large", message);
        }
        None => return Ok(()),
    };
    let request = match serde_json::from_slice::<LiveRequest>(&bytes) {
        Ok(envelope) if envelope.action == WATCH_ACTION => {
            return watch_snapshots(stream, handle);
        }
        Ok(envelope) if envelope.action == SUMMARY_ACTION => {
            return write_reply(&mut stream, &snapshot_summary(handle, envelope.arguments));
        }
        Ok(envelope) => match envelope.parse() {
            Ok(request) => request,
            Err(error) => return write_error(&mut stream, handle, error.code, error.message),
        },
        Err(error) => {
            return write_error(&mut stream, handle, "invalid_request", error.to_string());
        }
    };
    // The final stop observation is this handler's admission boundary. Work
    // admitted here may enqueue/finish after shutdown starts; Drop drains it
    // exactly once. This is not cancellation of already admitted mutations.
    if stop.is_some_and(|stop| stop.load(Ordering::Relaxed)) {
        return Ok(());
    }
    if request.command.is_clipboard() {
        let should_notify = !matches!(request.command, Command::ClipboardGuard(_));
        return match handle.try_clipboard_request(request) {
            Some(reply) => {
                if reply.ok
                    && should_notify
                    && let Some(notify) = notify
                {
                    notify();
                }
                write_reply(&mut stream, &reply)
            }
            None => write_transport_failure(
                &mut stream,
                SessionTransportFailure::SessionBusy,
                "Clipboard admission is busy; no action was queued",
            ),
        };
    }
    let (answer_tx, answer_rx) = mpsc::sync_channel(1);
    if let Err(error) = tx.try_send((request, answer_tx)) {
        let (code, message) = match error {
            mpsc::TrySendError::Full(_) => (
                SessionTransportFailure::SessionBusy,
                "Session queue is full; no action was queued",
            ),
            mpsc::TrySendError::Disconnected(_) => (
                SessionTransportFailure::SessionUnavailable,
                "Session worker is unavailable; no action was queued",
            ),
        };
        return write_transport_failure(&mut stream, code, message);
    }
    let reply = match answer_rx.recv_timeout(timeout) {
        Ok(reply) => reply,
        Err(_) => {
            return write_transport_failure(
                &mut stream,
                SessionTransportFailure::OutcomeUnknown,
                "Request was queued but its result is unavailable; it may still complete. Inspect current state before retrying.",
            );
        }
    };
    if serde_json::to_vec(&reply)?.len() + 1 > MAX_REPLY_BYTES {
        return write_error(
            &mut stream,
            handle,
            "response_too_large",
            "Session response exceeds message limit".into(),
        );
    }
    write_reply(&mut stream, &reply)
}

/// Write one [`SnapshotChange`] line per republished snapshot, starting with
/// each one's current sequence, until the session shuts down (root
/// cancellation) or the client leaves. Watch channels keep only the latest
/// value, so a burst coalesces to its last sequence, and waiting takes no
/// session lock.
fn watch_snapshots(mut stream: UnixStream, handle: &SessionHandle) -> anyhow::Result<()> {
    use std::{future::Future, pin::Pin, task::Poll};
    let ended = handle.work.root.child_token();
    let mut peer = stream.try_clone()?;
    // Windows doesn't wake a blocked read when the socket is shut down, so
    // the reader also wakes now and then to see whether the watch ended.
    peer.set_read_timeout(Some(Duration::from_millis(200)))?;
    let runtime = tokio::runtime::Builder::new_current_thread().build()?;
    let mut editor = handle.subscribe_editor();
    let mut device = handle.subscribe_device();
    let mut job = handle.subscribe_job();
    thread::scope(|scope| {
        let client_left = ended.clone();
        scope.spawn(move || {
            // The client sends nothing more; its EOF or a shutdown ends the watch.
            let mut buffer = [0; 256];
            loop {
                match std::io::Read::read(&mut peer, &mut buffer) {
                    Ok(0) => break,
                    Ok(_) => {}
                    Err(error)
                        if matches!(
                            error.kind(),
                            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                        ) && !client_left.is_cancelled() => {}
                    Err(_) => break,
                }
            }
            client_left.cancel();
        });
        let watched = runtime.block_on(async {
            let mut sent = [None; 3];
            loop {
                let latest = [
                    (SnapshotKind::Editor, editor.borrow().sequence),
                    (SnapshotKind::Device, device.borrow().sequence),
                    (SnapshotKind::Job, job.borrow().sequence),
                ];
                for ((snapshot, sequence), sent) in latest.into_iter().zip(&mut sent) {
                    if *sent == Some(sequence) {
                        continue;
                    }
                    *sent = Some(sequence);
                    let mut line = serde_json::to_vec(&SnapshotChange { snapshot, sequence })?;
                    line.push(b'\n');
                    if stream.write_all(&line).is_err() {
                        return Ok(()); // The client left or stopped reading.
                    }
                }
                let mut waits: [Pin<Box<dyn Future<Output = bool> + '_>>; 4] = [
                    Box::pin(async {
                        ended.cancelled().await;
                        false
                    }),
                    Box::pin(async { editor.changed().await.is_ok() }),
                    Box::pin(async { device.changed().await.is_ok() }),
                    Box::pin(async { job.changed().await.is_ok() }),
                ];
                let open = std::future::poll_fn(|cx| {
                    waits
                        .iter_mut()
                        .find_map(|wait| match wait.as_mut().poll(cx) {
                            Poll::Ready(open) => Some(Poll::Ready(open)),
                            Poll::Pending => None,
                        })
                        .unwrap_or(Poll::Pending)
                })
                .await;
                if !open {
                    return Ok(());
                }
            }
        });
        ended.cancel();
        let _ = stream.shutdown(std::net::Shutdown::Both);
        watched
    })
}

/// A compact summary of one published snapshot; never waits for a lock.
fn snapshot_summary(handle: &SessionHandle, arguments: Value) -> LiveReply {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Arguments {
        snapshot: SnapshotKind,
    }
    let editor = handle.editor();
    let summary =
        serde_json::from_value::<Arguments>(arguments).map(|arguments| match arguments.snapshot {
            SnapshotKind::Editor => json!({
                "sequence": editor.sequence,
                "session": editor.metadata,
                "shape_count": editor.document.shapes.len(),
                "selection": editor.vector.selection_targets,
                "selection_epoch": editor.vector.selection_epoch,
            }),
            SnapshotKind::Device => {
                let device = handle.device();
                json!({
                    "sequence": device.sequence,
                    "connection": device.connection,
                    "upload": device.upload,
                    "frame": device.frame,
                    "processing": device.processing,
                    "job_progress": device.job_progress,
                    "marking": device.vendor_marking,
                    "distance": device.automatic_distance,
                })
            }
            SnapshotKind::Job => {
                let job = handle.job();
                json!({
                    "sequence": job.sequence,
                    "upload_candidate": job.upload_candidate(),
                    "mark_area": job.mark_area,
                    "distance": job.preparation_distance,
                    "estimate": job.estimate,
                })
            }
        });
    let (result, code, error) = match summary {
        Ok(summary) => (Some(summary), None, None),
        Err(error) => (
            None,
            Some("invalid_arguments".into()),
            Some(error.to_string()),
        ),
    };
    LiveReply {
        ok: result.is_some(),
        result,
        code,
        error,
        session: editor.metadata.clone(),
    }
}

fn write_error(
    stream: &mut UnixStream,
    handle: &SessionHandle,
    code: &str,
    message: String,
) -> anyhow::Result<()> {
    write_reply(
        stream,
        &LiveReply {
            ok: false,
            result: None,
            code: Some(code.into()),
            error: Some(message),
            session: handle.metadata(),
        },
    )
}

fn write_reply(stream: &mut UnixStream, reply: &LiveReply) -> anyhow::Result<()> {
    let mut bytes = serde_json::to_vec(reply)?;
    if bytes.len() + 1 > MAX_REPLY_BYTES {
        anyhow::bail!("Session reply exceeds message limit");
    }
    bytes.push(b'\n');
    Ok(stream.write_all(&bytes)?)
}

fn read_bounded_record<R: BufRead>(
    reader: &mut R,
    max_bytes: usize,
) -> std::io::Result<Option<Result<Vec<u8>, String>>> {
    automation::read_record_with_limit(reader, max_bytes, "Session reply")
}

pub fn discover_sessions() -> anyhow::Result<Vec<SessionDescriptor>> {
    let base = runtime_base()?;
    let mut sessions = Vec::new();
    for entry in fs::read_dir(base)? {
        let entry = entry?;
        if !entry.file_name().to_string_lossy().starts_with("session-") {
            continue;
        }
        let socket_path = entry.path().join(SOCKET_NAME);
        let inspected = (|| -> anyhow::Result<SessionMetadata> {
            check_private_dir(&entry.path())?;
            let metadata = fs::symlink_metadata(&socket_path)
                .map_err(|e| anyhow::anyhow!("Stale session {}: {e}", socket_path.display()))?;
            if !crate::platform::is_socket(&metadata) || !crate::platform::owner_only(&metadata) {
                anyhow::bail!("Unsafe session socket {}", socket_path.display());
            }
            let mut client = SessionClient::connect(&socket_path)?;
            let reply = client.request(CommandRequest::from(Command::Session(NoArgs {})))?;
            if !reply.ok {
                anyhow::bail!(reply.error.unwrap_or_else(|| "Session query failed".into()));
            }
            Ok(reply.session)
        })();
        let (session, error) = match inspected {
            Ok(session) => (Some(session), None),
            Err(error) => (None, Some(error.to_string())),
        };
        sessions.push(SessionDescriptor {
            socket_path,
            session,
            error,
        });
    }
    sessions.sort_by(|a, b| a.socket_path.cmp(&b.socket_path));
    Ok(sessions)
}

pub(super) fn runtime_base() -> anyhow::Result<PathBuf> {
    // Windows has no owner-only mode bits or peer credentials to check, so the
    // socket lives only in the user's own profile, whose ACL keeps other users
    // out. Environment-chosen folders such as XDG_RUNTIME_DIR are not trusted.
    #[cfg(windows)]
    {
        let profile = crate::platform::default_data_home()
            .ok_or_else(|| anyhow::anyhow!("LOCALAPPDATA is not set to an absolute path"))?;
        let fallback = profile.join("lasercraft").join("runtime");
        fs::create_dir_all(profile.join("lasercraft"))?;
        private_dir(&fallback)?;
        Ok(fallback)
    }
    #[cfg(unix)]
    {
        if let Some(root) = std::env::var_os("XDG_RUNTIME_DIR") {
            let root = PathBuf::from(root);
            check_private_dir(&root)?;
            let preferred = root.join(format!("lasercraft-{}", crate::platform::current_uid()));
            match private_dir(&preferred) {
                Ok(()) => {
                    let probe = preferred.join(format!(".probe-{}", random_id()?));
                    if private_dir(&probe).is_ok() {
                        let _ = fs::remove_dir(&probe);
                        return Ok(preferred);
                    }
                }
                Err(error) if preferred.exists() => return Err(error),
                Err(_) => (), // A read-only runtime root can occur in a sandboxed launch.
            }
        }
        // /tmp, not macOS's per-user temp_dir(): that path is long enough to push
        // the socket past the 104-byte sun_path limit.
        let fallback =
            PathBuf::from("/tmp").join(format!("lasercraft-{}", crate::platform::current_uid()));
        private_dir(&fallback)?;
        Ok(fallback)
    }
}
pub(super) fn private_dir(path: &Path) -> anyhow::Result<()> {
    match crate::platform::create_private_dir(path) {
        Ok(()) => (),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
        Err(e) => anyhow::bail!("Cannot create {}: {e}", path.display()),
    }
    check_private_dir(path)
}
fn check_private_dir(path: &Path) -> anyhow::Result<()> {
    let m = fs::symlink_metadata(path)
        .map_err(|e| anyhow::anyhow!("Cannot inspect {}: {e}", path.display()))?;
    if !m.file_type().is_dir() || m.file_type().is_symlink() || !crate::platform::owner_only(&m) {
        anyhow::bail!(
            "Session directory is not private and owned by this user: {}",
            path.display()
        );
    }
    Ok(())
}

use crate::platform::check_peer;

pub(super) fn decode_session_reply(bytes: &[u8]) -> Result<LiveReply, SessionClientError> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Failure {
        code: SessionTransportFailure,
        message: String,
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Envelope {
        transport_failure: Failure,
    }
    let value: Value =
        serde_json::from_slice(bytes).map_err(|e| format!("Invalid session reply: {e}"))?;
    if value.get("transport_failure").is_some() {
        let envelope: Envelope =
            serde_json::from_value(value).map_err(|e| format!("Invalid transport failure: {e}"))?;
        if envelope.transport_failure.message.is_empty()
            || envelope.transport_failure.message.len() > 256
        {
            return Err("Invalid transport failure".to_string().into());
        }
        return Err(SessionClientError::Session {
            failure: envelope.transport_failure.code,
            message: envelope.transport_failure.message,
        });
    }
    Ok(serde_json::from_value(value).map_err(|e| format!("Invalid session reply: {e}"))?)
}
