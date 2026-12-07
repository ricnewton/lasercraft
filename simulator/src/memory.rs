//! Bounded frame transport for the independent simulator host.
use crate::host::{
    Connection, Input, Output, Shared, close_reason, process_peer, reserve_connection,
    retire_connection,
};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use tokio::{
    sync::{mpsc, oneshot},
    task::JoinSet,
};

#[derive(Clone, Copy, Debug)]
pub enum Role {
    Instruction,
    FileStream,
}

impl Role {
    fn name(self) -> &'static str {
        match self {
            Self::Instruction => "instruction",
            Self::FileStream => "file_stream",
        }
    }
}

/// A complete protocol frame, or a simulator-initiated close request. Receiving
/// Close acknowledges peer closure, just as the WebSocket adapter's reader does.
#[derive(Debug, PartialEq, Eq)]
pub enum PeerOutput {
    Binary(Vec<u8>),
    Close(&'static str),
}

pub struct MemoryPeer {
    shared: Arc<Shared>,
    connection: Connection,
    role: &'static str,
    incoming: mpsc::Sender<Input>,
    outgoing: mpsc::Receiver<Output>,
    done: Option<oneshot::Receiver<Result<(), String>>>,
    generation: u64,
}

impl MemoryPeer {
    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn connection_id(&self) -> u64 {
        self.connection.id
    }

    /// Queued complete output frames, for test-driver backpressure barriers.
    pub fn pending_output_frames(&self) -> usize {
        self.outgoing.len()
    }

    /// Sends currently waiting for output capacity, including cancellation-safe
    /// accounting. Together with queue length this proves backpressure fired.
    pub fn pending_output_sends(&self) -> usize {
        self.connection.pending_writes.load(Ordering::SeqCst)
    }

    /// Apply the same complete-WebSocket-message size boundary as TLS. Envelope,
    /// CRC, JSON and role-specific validation happen inside the shared host.
    pub async fn send(&self, frame: Vec<u8>) -> Result<(), String> {
        if frame.len() > crate::wire::MAX_BODY + 10 {
            // Match the standalone WebSocket reader's terminal size violation.
            self.connection.closed.store(true, Ordering::SeqCst);
            self.shared.wake.notify_waiters();
            return Err("binary limit".into());
        }
        if self.connection.closed.load(Ordering::SeqCst) {
            return Err("connection closed".into());
        }
        self.incoming
            .send(Input::Binary(frame))
            .await
            .map_err(|_| "connection closed".into())
    }

    pub async fn recv(&mut self) -> Option<PeerOutput> {
        let shared = self.shared.clone();
        let output = loop {
            let notified = shared.wake.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            // The peer and host retain sender handles for cancellation/state.
            // EOF must therefore follow explicit lifecycle state, not sender
            // destruction. Closing still permits draining already queued output.
            if self.connection.closed.load(Ordering::SeqCst)
                || shared.shutdown.load(Ordering::SeqCst)
            {
                self.outgoing.close();
            }
            tokio::select! {
                biased;
                output = self.outgoing.recv() => break output?,
                _ = notified => {}
            }
        };
        match output {
            Output::Binary(raw) => {
                self.shared.observer.lock().unwrap().frame(
                    "simulator → client",
                    self.role,
                    &raw,
                    self.connection.id,
                    None,
                );
                Some(PeerOutput::Binary(raw))
            }
            Output::Close(reason) => {
                self.mark_closed();
                Some(PeerOutput::Close(reason))
            }
        }
    }

    fn mark_closed(&mut self) {
        self.connection.closed.store(true, Ordering::SeqCst);
        self.outgoing.close();
        self.shared.wake.notify_waiters();
    }

    /// Explicit EOF plus a joined retirement barrier. Reconnection after this
    /// returns uses the next owner generation, including when a gate was held.
    pub async fn close(mut self) -> Result<(), String> {
        self.mark_closed();
        let done = self.done.take().ok_or("peer already closed")?;
        tokio::time::timeout(std::time::Duration::from_secs(3), done)
            .await
            .map_err(|_| "peer closure deadline".to_owned())?
            .map_err(|_| "peer task aborted".to_owned())?
    }
}

impl Drop for MemoryPeer {
    fn drop(&mut self) {
        // The host retains task ownership. Closing the receiver also unblocks
        // producers waiting on a full queue; no task is detached from its host.
        self.mark_closed();
    }
}

pub(crate) fn connect(
    shared: Arc<Shared>,
    tasks: &mut JoinSet<()>,
    client: &str,
    role: Role,
) -> Result<MemoryPeer, String> {
    let (tx, outgoing) = mpsc::channel(32);
    let closed = Arc::new(AtomicBool::new(false));
    let (owner, connection) = reserve_connection(
        &shared,
        client.into(),
        role.name(),
        std::net::Ipv4Addr::LOCALHOST.into(),
        tx,
        closed,
    )?;
    shared.event(
        "role",
        serde_json::json!({"client":client,"role":role.name()}),
    );
    let (incoming, mut incoming_rx) = mpsc::channel(32);
    let (done_tx, done) = oneshot::channel();
    let task_shared = shared.clone();
    let task_connection = connection.clone();
    let generation = owner.1;
    tasks.spawn(async move {
        let (result, firmware_token) = process_peer(
            &task_shared,
            &owner,
            role.name(),
            &task_connection,
            &mut incoming_rx,
        )
        .await;
        if result.is_err() {
            close_reason(&task_connection, "simulator protocol refusal").await;
        }
        task_connection.closed.store(true, Ordering::SeqCst);
        task_shared.wake.notify_waiters();
        retire_connection(
            &task_shared,
            &owner,
            role.name(),
            &task_connection,
            firmware_token,
        )
        .await;
        let _ = done_tx.send(result);
    });
    Ok(MemoryPeer {
        shared,
        connection,
        role: role.name(),
        incoming,
        outgoing,
        done: Some(done),
        generation,
    })
}
