//! In-memory byte transport for tests.
//!
//! [`MemoryNetwork`] replaces TCP and TLS below the shared WebSocket and
//! admission code: every connection the engine opens becomes a bounded
//! full-duplex byte pipe, and the other end is handed to the test's device
//! peer through [`MemoryNetwork::accept`]. All protocol, framing and guard
//! logic stays real; only the bytes travel through memory. No ports are bound,
//! so tests run in parallel without a network namespace.
use super::connector::{ByteStream, ByteStreamConnector, PendingByteStream};
use super::time::TransportTime;
use super::{ConnectionRole, IdentityEndpoint, IoControl, IoControlHandle, TransportError};
use parking_lot::Mutex;
use std::{
    io::{self, Cursor, Read, Write},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

// Roomy, like a kernel socket buffer: a peer that pauses reading must not
// stall the engine's writes sooner than TCP would.
const PIPE_CHUNKS: usize = 1024;

struct Closure {
    closed: AtomicBool,
    // Senders used only to wake blocked readers on both sides.
    wake: [mpsc::SyncSender<Vec<u8>>; 2],
}
impl Closure {
    fn close(&self) {
        self.closed.store(true, Ordering::Release);
        for wake in &self.wake {
            let _ = wake.try_send(Vec::new());
        }
    }
    fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }
}

struct Control {
    closure: Arc<Closure>,
    read_timeout: Mutex<Option<Duration>>,
    write_timeout: Mutex<Option<Duration>>,
}
impl IoControl for Control {
    fn interrupt(&self) -> io::Result<()> {
        self.closure.close();
        Ok(())
    }
    fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        *self.read_timeout.lock() = timeout;
        Ok(())
    }
    fn set_write_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        *self.write_timeout.lock() = timeout;
        Ok(())
    }
}

/// One end of an in-memory connection. Reads block up to the read timeout
/// (none means forever) and report `UnexpectedEof` once either side closes,
/// like TLS over a closed socket.
pub struct MemoryStream {
    control: Arc<Control>,
    incoming: mpsc::Receiver<Vec<u8>>,
    outgoing: mpsc::SyncSender<Vec<u8>>,
    pending: Cursor<Vec<u8>>,
}

impl MemoryStream {
    /// A connected pair of streams.
    pub fn pair() -> (Self, Self) {
        let (a_tx, a_rx) = mpsc::sync_channel(PIPE_CHUNKS);
        let (b_tx, b_rx) = mpsc::sync_channel(PIPE_CHUNKS);
        let closure = Arc::new(Closure {
            closed: AtomicBool::new(false),
            wake: [a_tx.clone(), b_tx.clone()],
        });
        let control = || {
            Arc::new(Control {
                closure: closure.clone(),
                read_timeout: Mutex::new(None),
                write_timeout: Mutex::new(None),
            })
        };
        (
            Self {
                control: control(),
                incoming: a_rx,
                outgoing: b_tx,
                pending: Cursor::new(Vec::new()),
            },
            Self {
                control: control(),
                incoming: b_rx,
                outgoing: a_tx,
                pending: Cursor::new(Vec::new()),
            },
        )
    }
    pub fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        self.control.set_read_timeout(timeout)
    }
    pub fn set_write_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        self.control.set_write_timeout(timeout)
    }
    /// Close both directions, as a socket shutdown would.
    pub fn shutdown(&self) {
        self.control.closure.close();
    }
    fn io_control(&self) -> IoControlHandle {
        IoControlHandle::new(self.control.clone())
    }
}

impl Drop for MemoryStream {
    fn drop(&mut self) {
        self.control.closure.close();
    }
}

/// The engine always ran TLS over TCP, where a peer that goes away without a
/// close_notify reads as `UnexpectedEof`, not a clean end of stream. Keep that.
fn closed() -> io::Error {
    io::ErrorKind::UnexpectedEof.into()
}

impl Read for MemoryStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        loop {
            if self.pending.position() < self.pending.get_ref().len() as u64 {
                return self.pending.read(buf);
            }
            // Deliver bytes already queued before reporting the close.
            let next = match self.incoming.try_recv() {
                Ok(bytes) => Ok(bytes),
                Err(_) if self.control.closure.is_closed() => return Err(closed()),
                Err(_) => match *self.control.read_timeout.lock() {
                    Some(timeout) => self.incoming.recv_timeout(timeout).map_err(|e| match e {
                        mpsc::RecvTimeoutError::Timeout => io::ErrorKind::WouldBlock.into(),
                        mpsc::RecvTimeoutError::Disconnected => {
                            io::Error::from(io::ErrorKind::UnexpectedEof)
                        }
                    }),
                    None => self
                        .incoming
                        .recv()
                        .map_err(|_| io::Error::from(io::ErrorKind::UnexpectedEof)),
                },
            }?;
            // Empty chunks are close wake-ups.
            if next.is_empty() {
                if self.control.closure.is_closed() {
                    return Err(closed());
                }
                continue;
            }
            self.pending = Cursor::new(next);
        }
    }
}

impl Write for MemoryStream {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.control.closure.is_closed() {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        if bytes.is_empty() {
            return Ok(0);
        }
        let deadline = self
            .control
            .write_timeout
            .lock()
            .map(|timeout| Instant::now() + timeout);
        let mut chunk = bytes.to_vec();
        loop {
            match self.outgoing.try_send(chunk) {
                Ok(()) => return Ok(bytes.len()),
                Err(mpsc::TrySendError::Disconnected(_)) => {
                    return Err(io::ErrorKind::BrokenPipe.into());
                }
                Err(mpsc::TrySendError::Full(back)) => {
                    if self.control.closure.is_closed() {
                        return Err(io::ErrorKind::BrokenPipe.into());
                    }
                    if deadline.is_some_and(|end| Instant::now() >= end) {
                        return Err(io::ErrorKind::WouldBlock.into());
                    }
                    chunk = back;
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// A connection the engine opened, as seen by the device peer.
pub struct Accepted {
    pub role: ConnectionRole,
    pub endpoint: IdentityEndpoint,
    pub stream: MemoryStream,
}

/// An in-memory network with one listening device peer. Hand
/// [`MemoryNetwork::connector`] to the engine; accept its connections with
/// [`MemoryNetwork::accept`].
pub struct MemoryNetwork {
    sender: Mutex<Option<mpsc::Sender<Accepted>>>,
    receiver: Mutex<mpsc::Receiver<Accepted>>,
    connections: Mutex<Vec<ConnectionRole>>,
}

impl MemoryNetwork {
    pub fn new() -> Arc<Self> {
        let (sender, receiver) = mpsc::channel();
        Arc::new(Self {
            sender: Mutex::new(Some(sender)),
            receiver: Mutex::new(receiver),
            connections: Mutex::new(Vec::new()),
        })
    }
    pub fn connector(self: &Arc<Self>) -> Arc<dyn ByteStreamConnector> {
        Arc::new(MemoryConnector(self.clone()))
    }
    /// Wait for the engine's next connection.
    pub fn accept(&self, timeout: Duration) -> io::Result<Accepted> {
        self.receiver
            .lock()
            .recv_timeout(timeout)
            .map_err(|_| io::ErrorKind::TimedOut.into())
    }
    /// The next connection, if the engine has already opened one.
    pub fn try_accept(&self) -> Option<Accepted> {
        self.receiver.lock().try_recv().ok()
    }
    /// Roles of every connection opened so far, in order.
    pub fn connections(&self) -> Vec<ConnectionRole> {
        self.connections.lock().clone()
    }
    /// Refuse further connections, as if the device went away.
    pub fn close(&self) {
        self.sender.lock().take();
    }
}

struct MemoryConnector(Arc<MemoryNetwork>);

struct PendingMemory(MemoryStream);

// Memory reads never wait past a deadline: the clock's armed interrupt closes
// the pipe when its deadline passes. So a memory connection runs on any clock,
// including a manual one that tests advance by hand.
impl PendingByteStream for PendingMemory {
    fn establish_with_time(
        self: Box<Self>,
        io_timeout: Duration,
        deadline: Instant,
        _: Arc<dyn TransportTime>,
    ) -> Result<Box<dyn ByteStream>, TransportError> {
        self.establish(io_timeout, deadline)
    }
    fn control(&self) -> IoControlHandle {
        self.0.io_control()
    }
    fn establish(
        self: Box<Self>,
        _: Duration,
        _: Instant,
    ) -> Result<Box<dyn ByteStream>, TransportError> {
        Ok(Box::new(self.0))
    }
}

impl ByteStreamConnector for MemoryConnector {
    fn connect_with_time(
        &self,
        endpoint: &IdentityEndpoint,
        role: ConnectionRole,
        connect_timeout: Duration,
        deadline: Instant,
        _: Arc<dyn TransportTime>,
    ) -> Result<Box<dyn PendingByteStream>, TransportError> {
        self.connect(endpoint, role, connect_timeout, deadline)
    }
    fn connect(
        &self,
        endpoint: &IdentityEndpoint,
        role: ConnectionRole,
        _: Duration,
        _: Instant,
    ) -> Result<Box<dyn PendingByteStream>, TransportError> {
        let (engine, device) = MemoryStream::pair();
        let sender = self.0.sender.lock().clone();
        let delivered = sender.is_some_and(|sender| {
            sender
                .send(Accepted {
                    role,
                    endpoint: endpoint.clone(),
                    stream: device,
                })
                .is_ok()
        });
        if !delivered {
            return Err(TransportError::Disconnected);
        }
        self.0.connections.lock().push(role);
        Ok(Box::new(PendingMemory(engine)))
    }
}
