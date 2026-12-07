//! One bounded, non-retransmitting binary write on an externally owned socket.
use crate::upload::UploadOrigin;
use std::{fmt, io, time::Instant};
use tungstenite::{Error as WsError, Message, WebSocket};

/// Largest proprietary upload chunk, including its 17-byte wire header.
pub const MAX_UPLOAD_BINARY_BYTES: usize = 1024 * 1024 + 17;

/// Public lifecycle without exposing the queued message or its payload.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PendingBinaryWriteState {
    Unsubmitted,
    Flushing,
    Complete,
    Failed,
}

/// Safe, payload-free terminal error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PendingBinaryWriteError {
    TooLarge,
    Deadline,
    Cancelled,
    Io(io::ErrorKind),
    WebSocket,
}

impl fmt::Display for PendingBinaryWriteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLarge => f.write_str("Upload binary message exceeds the bounded size"),
            Self::Deadline => f.write_str("Upload write deadline elapsed"),
            Self::Cancelled => f.write_str("Upload write cancelled; owning socket must be retired"),
            Self::Io(kind) => write!(f, "Upload socket write failed ({kind:?})"),
            Self::WebSocket => f.write_str("Upload WebSocket write failed"),
        }
    }
}
impl std::error::Error for PendingBinaryWriteError {}

enum Pending {
    Unsubmitted { message: Message, flush_first: bool },
    Flushing,
    Complete,
    Failed(PendingBinaryWriteError),
}

/// Owns one binary message while borrowing no socket; the caller remains the
/// exclusive owner of the socket and must drop it after cancellation/failure.
pub struct PendingBinaryWrite {
    origin: UploadOrigin,
    deadline: Instant,
    pending: Pending,
}

impl fmt::Debug for PendingBinaryWrite {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PendingBinaryWrite")
            .field("origin", &self.origin)
            .field("state", &self.state())
            .finish()
    }
}

impl PendingBinaryWrite {
    pub fn new(
        origin: UploadOrigin,
        encoded: Vec<u8>,
        deadline: Instant,
    ) -> Result<Self, PendingBinaryWriteError> {
        if encoded.len() > MAX_UPLOAD_BINARY_BYTES {
            return Err(PendingBinaryWriteError::TooLarge);
        }
        Ok(Self {
            origin,
            deadline,
            pending: Pending::Unsubmitted {
                message: Message::Binary(encoded.into()),
                flush_first: false,
            },
        })
    }

    pub fn origin(&self) -> UploadOrigin {
        self.origin
    }

    pub fn state(&self) -> PendingBinaryWriteState {
        match self.pending {
            Pending::Unsubmitted { .. } => PendingBinaryWriteState::Unsubmitted,
            Pending::Flushing => PendingBinaryWriteState::Flushing,
            Pending::Complete => PendingBinaryWriteState::Complete,
            Pending::Failed(_) => PendingBinaryWriteState::Failed,
        }
    }

    /// Drive at most one stage. WouldBlock and TimedOut are retryable; no call to `write`
    /// follows an accepted write, only `flush` calls. The deadline is checked
    /// before each stage; the owner must separately bound the underlying I/O
    /// (nonblocking/budgeted stream or watchdog). This helper cannot interrupt
    /// a blocking stream call, and a terminal result requires socket retirement.
    pub fn poll<S: io::Read + io::Write>(
        &mut self,
        socket: &mut WebSocket<S>,
        now: Instant,
    ) -> Result<PendingBinaryWriteState, PendingBinaryWriteError> {
        if matches!(self.pending, Pending::Complete) {
            return Ok(PendingBinaryWriteState::Complete);
        }
        if let Pending::Failed(error) = self.pending {
            return Err(error);
        }
        if now >= self.deadline {
            return self.fail(PendingBinaryWriteError::Deadline);
        }

        let pending = std::mem::replace(
            &mut self.pending,
            Pending::Failed(PendingBinaryWriteError::WebSocket),
        );
        match pending {
            Pending::Unsubmitted {
                message,
                flush_first: true,
            } => match socket.flush() {
                Ok(()) => self.submit(socket, message),
                Err(WsError::Io(error)) if retryable(&error) => {
                    self.pending = Pending::Unsubmitted {
                        message,
                        flush_first: true,
                    };
                    Ok(PendingBinaryWriteState::Unsubmitted)
                }
                Err(error) => self.fail(map_error(error)),
            },
            Pending::Unsubmitted {
                message,
                flush_first: false,
            } => self.submit(socket, message),
            Pending::Flushing => match socket.flush() {
                Ok(()) => {
                    self.pending = Pending::Complete;
                    Ok(PendingBinaryWriteState::Complete)
                }
                Err(WsError::Io(error)) if retryable(&error) => {
                    self.pending = Pending::Flushing;
                    Ok(PendingBinaryWriteState::Flushing)
                }
                Err(error) => self.fail(map_error(error)),
            },
            Pending::Complete => unreachable!(),
            Pending::Failed(error) => Err(error),
        }
    }

    /// Retire local state. The caller must drop the socket because tungstenite
    /// may already have accepted some bytes of the frame.
    pub fn cancel(&mut self) {
        if !matches!(self.pending, Pending::Complete | Pending::Failed(_)) {
            self.pending = Pending::Failed(PendingBinaryWriteError::Cancelled);
        }
    }

    fn submit<S: io::Read + io::Write>(
        &mut self,
        socket: &mut WebSocket<S>,
        message: Message,
    ) -> Result<PendingBinaryWriteState, PendingBinaryWriteError> {
        match socket.write(message) {
            Ok(()) => {
                self.pending = Pending::Flushing;
                Ok(PendingBinaryWriteState::Flushing)
            }
            Err(WsError::Io(error)) if retryable(&error) => {
                self.pending = Pending::Flushing;
                Ok(PendingBinaryWriteState::Flushing)
            }
            Err(WsError::WriteBufferFull(message)) => {
                self.pending = Pending::Unsubmitted {
                    message: *message,
                    flush_first: true,
                };
                Ok(PendingBinaryWriteState::Unsubmitted)
            }
            Err(error) => self.fail(map_error(error)),
        }
    }

    fn fail<T>(&mut self, error: PendingBinaryWriteError) -> Result<T, PendingBinaryWriteError> {
        self.pending = Pending::Failed(error);
        Err(error)
    }
}

/// A socket write timeout (TimedOut on Windows and in-memory pipes) is as
/// retryable as WouldBlock: the stream accepted nothing.
fn retryable(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
    )
}

fn map_error(error: WsError) -> PendingBinaryWriteError {
    match error {
        WsError::Io(error) => PendingBinaryWriteError::Io(error.kind()),
        _ => PendingBinaryWriteError::WebSocket,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{Read, Write},
        sync::{Arc, Mutex},
        time::Duration,
    };
    use tungstenite::protocol::Role;
    use tungstenite::protocol::WebSocketConfig;

    #[derive(Clone, Default)]
    struct Shared(Arc<Mutex<Wire>>);
    #[derive(Default)]
    struct Wire {
        bytes: Vec<u8>,
        max_write: usize,
        block_write: usize,
        writes: usize,
        block_flush: usize,
        flushes: usize,
        reads: usize,
    }
    struct Stream(Shared);
    impl Read for Stream {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            self.0.0.lock().unwrap().reads += 1;
            Err(io::ErrorKind::WouldBlock.into())
        }
    }
    impl Write for Stream {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            let mut wire = self.0.0.lock().unwrap();
            wire.writes += 1;
            if wire.writes == wire.block_write {
                return Err(io::ErrorKind::WouldBlock.into());
            }
            let count = if wire.max_write == 0 {
                bytes.len()
            } else {
                bytes.len().min(wire.max_write)
            };
            wire.bytes.extend_from_slice(&bytes[..count]);
            Ok(count)
        }
        fn flush(&mut self) -> io::Result<()> {
            let mut wire = self.0.0.lock().unwrap();
            wire.flushes += 1;
            if wire.flushes == wire.block_flush {
                return Err(io::ErrorKind::WouldBlock.into());
            }
            Ok(())
        }
    }
    fn socket(shared: Shared, config: Option<WebSocketConfig>) -> WebSocket<Stream> {
        WebSocket::from_raw_socket(Stream(shared), Role::Client, config)
    }
    fn origin() -> UploadOrigin {
        UploadOrigin {
            identity: crate::upload::UploadIdentity {
                attempt: 1,
                connection_epoch: 2,
                channel: 3,
            },
            token: 4,
        }
    }
    fn decode(shared: &Shared) -> Vec<Message> {
        let bytes = shared.0.lock().unwrap().bytes.clone();
        let mut server = WebSocket::from_raw_socket(io::Cursor::new(bytes), Role::Server, None);
        let mut messages = Vec::new();
        while let Ok(message) = server.read() {
            messages.push(message);
        }
        messages
    }
    fn drive(
        write: &mut PendingBinaryWrite,
        ws: &mut WebSocket<Stream>,
    ) -> PendingBinaryWriteState {
        let deadline = Instant::now() + Duration::from_secs(5);
        for _ in 0..2000 {
            let state = write.poll(ws, Instant::now()).unwrap();
            if state == PendingBinaryWriteState::Complete {
                return state;
            }
            assert!(Instant::now() < deadline);
        }
        panic!("pending write did not complete")
    }

    #[test]
    fn partial_writes_and_would_block_emit_one_binary_frame_and_complete_after_flush() {
        let shared = Shared::default();
        {
            let mut wire = shared.0.lock().unwrap();
            wire.max_write = 5;
            wire.block_write = 1;
            wire.block_flush = 1;
        }
        let mut ws = socket(shared.clone(), None);
        let payload = vec![0x5a; 513];
        let mut pending = PendingBinaryWrite::new(
            origin(),
            payload.clone(),
            Instant::now() + Duration::from_secs(5),
        )
        .unwrap();
        assert_eq!(
            pending.poll(&mut ws, Instant::now()).unwrap(),
            PendingBinaryWriteState::Flushing
        );
        assert_eq!(pending.state(), PendingBinaryWriteState::Flushing);
        assert_eq!(
            pending.poll(&mut ws, Instant::now()).unwrap(),
            PendingBinaryWriteState::Flushing
        );
        assert_eq!(
            drive(&mut pending, &mut ws),
            PendingBinaryWriteState::Complete
        );
        assert_eq!(decode(&shared), vec![Message::Binary(payload.into())]);
    }

    #[test]
    fn accepted_partial_write_would_block_is_flushed_without_resubmitting() {
        let shared = Shared::default();
        {
            let mut wire = shared.0.lock().unwrap();
            wire.max_write = 5;
            wire.block_write = 2;
        }
        let config = WebSocketConfig::default().write_buffer_size(0);
        let mut ws = socket(shared.clone(), Some(config));
        let payload = vec![0x6b; 513];
        let mut pending = PendingBinaryWrite::new(
            origin(),
            payload.clone(),
            Instant::now() + Duration::from_secs(5),
        )
        .unwrap();

        assert_eq!(
            pending.poll(&mut ws, Instant::now()).unwrap(),
            PendingBinaryWriteState::Flushing
        );
        {
            let wire = shared.0.lock().unwrap();
            assert_eq!(
                wire.writes, 2,
                "write reached stream and blocked after a partial write"
            );
            assert_eq!(wire.bytes.len(), 5);
        }
        assert_eq!(
            drive(&mut pending, &mut ws),
            PendingBinaryWriteState::Complete
        );
        assert_eq!(decode(&shared), vec![Message::Binary(payload.into())]);
    }

    #[test]
    fn full_write_buffer_flushes_existing_bytes_before_retrying_retained_frame() {
        let shared = Shared::default();
        let config = WebSocketConfig::default()
            .write_buffer_size(128 * 1024)
            .max_write_buffer_size(256 * 1024);
        let mut ws = socket(shared.clone(), Some(config));
        // This queued binary frame consumes capacity, so the upload write
        // returns WriteBufferFull with its original frame, retried after flush.
        let prior = vec![1; 120 * 1024];
        ws.write(Message::Binary(prior.clone().into())).unwrap();
        let payload = vec![0x33; 140 * 1024];
        let mut pending = PendingBinaryWrite::new(
            origin(),
            payload.clone(),
            Instant::now() + Duration::from_secs(5),
        )
        .unwrap();
        assert_eq!(
            pending.poll(&mut ws, Instant::now()).unwrap(),
            PendingBinaryWriteState::Unsubmitted
        );
        assert_eq!(
            pending.poll(&mut ws, Instant::now()).unwrap(),
            PendingBinaryWriteState::Flushing
        );
        assert_eq!(
            drive(&mut pending, &mut ws),
            PendingBinaryWriteState::Complete
        );
        assert_eq!(
            decode(&shared),
            vec![
                Message::Binary(prior.into()),
                Message::Binary(payload.into())
            ]
        );
    }

    #[test]
    fn deadline_and_cancel_are_terminal_and_payload_free() {
        let shared = Shared::default();
        let mut ws = socket(shared.clone(), None);
        let now = Instant::now();
        let mut expired = PendingBinaryWrite::new(origin(), vec![7; 10], now).unwrap();
        assert_eq!(
            expired.poll(&mut ws, now),
            Err(PendingBinaryWriteError::Deadline)
        );
        assert!(shared.0.lock().unwrap().bytes.is_empty());
        let mut cancelled =
            PendingBinaryWrite::new(origin(), vec![8; 10], now + Duration::from_secs(5)).unwrap();
        cancelled.cancel();
        assert_eq!(
            cancelled.poll(&mut ws, now),
            Err(PendingBinaryWriteError::Cancelled)
        );
        assert!(shared.0.lock().unwrap().bytes.is_empty());
        assert!(!format!("{cancelled:?}").contains("8"));
        assert!(matches!(
            PendingBinaryWrite::new(origin(), vec![0; MAX_UPLOAD_BINARY_BYTES + 1], now),
            Err(PendingBinaryWriteError::TooLarge)
        ));
    }

    #[test]
    fn terminal_cancel_and_deadline_after_acceptance_never_touch_socket_again() {
        let shared = Shared::default();
        {
            let mut wire = shared.0.lock().unwrap();
            wire.max_write = 5;
            wire.block_write = 2;
        }
        let mut ws = socket(
            shared.clone(),
            Some(WebSocketConfig::default().write_buffer_size(0)),
        );
        let start = Instant::now();
        let mut pending =
            PendingBinaryWrite::new(origin(), vec![0x51; 513], start + Duration::from_secs(5))
                .unwrap();
        assert_eq!(
            pending.poll(&mut ws, start).unwrap(),
            PendingBinaryWriteState::Flushing
        );
        pending.cancel();
        let counts = {
            let wire = shared.0.lock().unwrap();
            (wire.reads, wire.writes, wire.flushes)
        };
        assert_eq!(
            pending.poll(&mut ws, start),
            Err(PendingBinaryWriteError::Cancelled)
        );
        assert_eq!(
            pending.poll(&mut ws, start),
            Err(PendingBinaryWriteError::Cancelled)
        );
        {
            let wire = shared.0.lock().unwrap();
            assert_eq!((wire.reads, wire.writes, wire.flushes), counts);
        }

        let shared = Shared::default();
        let config = WebSocketConfig::default()
            .write_buffer_size(128 * 1024)
            .max_write_buffer_size(256 * 1024);
        let mut ws = socket(shared.clone(), Some(config));
        ws.write(Message::Binary(vec![1; 120 * 1024].into()))
            .unwrap();
        let mut deadline_pending = PendingBinaryWrite::new(
            origin(),
            vec![0x52; 140 * 1024],
            start + Duration::from_secs(5),
        )
        .unwrap();
        assert_eq!(
            deadline_pending.poll(&mut ws, start).unwrap(),
            PendingBinaryWriteState::Unsubmitted
        );
        assert_eq!(
            deadline_pending.poll(&mut ws, start + Duration::from_secs(5)),
            Err(PendingBinaryWriteError::Deadline)
        );
        let counts = {
            let wire = shared.0.lock().unwrap();
            (wire.reads, wire.writes, wire.flushes)
        };
        assert_eq!(
            deadline_pending.poll(&mut ws, start),
            Err(PendingBinaryWriteError::Deadline)
        );
        {
            let wire = shared.0.lock().unwrap();
            assert_eq!((wire.reads, wire.writes, wire.flushes), counts);
        }
    }
}
