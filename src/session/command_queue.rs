//! The engine command queue. Adapters submit commands and get a [`Queued`]
//! reply instead of try-locking the session and retrying: one engine thread
//! applies queued commands in submission order under the session lock. A
//! command submitted while the queue is empty and the lock is free runs
//! immediately on the caller, which keeps order because nothing is ahead of it.
//! Each queued completion bumps a `watch` counter so the GUI polls its replies
//! on publication.
use super::{SessionHandle, SessionState, work::Service};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
    mpsc,
};
use tokio::sync::{oneshot, watch};

/// Commands waiting at once; a full queue refuses the submission.
const CAPACITY: usize = 64;

/// Runs under the lock and returns the reply delivery, which runs after the
/// lock is released so a reply never arrives before its publication.
type Job = Box<dyn FnOnce(&SessionHandle, &mut SessionState) -> Deliver + Send>;
type Deliver = Box<dyn FnOnce() + Send>;

struct Entry {
    /// The submitter's handle; the idle thread retains no session state.
    handle: SessionHandle,
    job: Job,
    cancelled: Arc<AtomicBool>,
}

/// The reply to one submitted command.
pub struct Queued<T> {
    reply: oneshot::Receiver<T>,
    cancelled: Arc<AtomicBool>,
}

impl<T> std::fmt::Debug for Queued<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Queued")
    }
}

impl<T> Queued<T> {
    /// `None` while the command waits; `Some(None)` when the engine dropped it
    /// unapplied (cancelled, refused by a full queue or shut down).
    pub fn try_take(&mut self) -> Option<Option<T>> {
        match self.reply.try_recv() {
            Ok(value) => Some(Some(value)),
            Err(oneshot::error::TryRecvError::Empty) => None,
            Err(oneshot::error::TryRecvError::Closed) => Some(None),
        }
    }
    /// Waits for the reply; never call it on a thread the engine needs.
    pub fn wait(self) -> Option<T> {
        self.reply.blocking_recv().ok()
    }
    /// Awaits the reply without blocking a thread; `None` as for [`Self::wait`].
    pub async fn recv(self) -> Option<T> {
        self.reply.await.ok()
    }
    /// Drops the command unless the engine has already started it.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }
    /// Cancels this command later, from wherever its reply is not awaited.
    pub fn canceller(&self) -> Canceller {
        Canceller(self.cancelled.clone())
    }
}

/// Withdraws one queued command; it is dropped unapplied if still waiting.
#[derive(Clone, Debug)]
pub struct Canceller(Arc<AtomicBool>);

impl Canceller {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Release);
    }
}

pub(super) struct CommandQueue {
    service: Service,
    sender: parking_lot::Mutex<Option<mpsc::SyncSender<Entry>>>,
    /// Queued commands not yet finished; the inline path needs it to be zero.
    waiting: Arc<AtomicUsize>,
    completed: Arc<watch::Sender<u64>>,
}

impl CommandQueue {
    pub(super) fn new(service: Service) -> Self {
        Self {
            service,
            sender: parking_lot::Mutex::new(None),
            waiting: Arc::new(AtomicUsize::new(0)),
            completed: Arc::new(watch::Sender::new(0)),
        }
    }
    pub(super) fn service(&self) -> &Service {
        &self.service
    }
    pub(super) fn subscribe(&self) -> watch::Receiver<u64> {
        self.completed.subscribe()
    }
    /// Starts the engine task; shutdown closes it and waits for it.
    pub(super) fn start(&self) {
        let (sender, receiver) = mpsc::sync_channel::<Entry>(CAPACITY);
        let closed = self.service.token().clone();
        let waiting = self.waiting.clone();
        let completed = self.completed.clone();
        self.service.spawn(move || {
            for entry in receiver {
                // Cancellation is checked under the lock, so a cancel made
                // while the command waited for it always wins.
                let handle = &entry.handle;
                let mut state = handle.state.lock();
                let deliver = (!closed.is_cancelled() && !entry.cancelled.load(Ordering::Acquire))
                    .then(|| (entry.job)(handle, &mut state));
                // Before any reply, so a caller that saw it may run inline.
                waiting.fetch_sub(1, Ordering::AcqRel);
                drop(state);
                if let Some(deliver) = deliver {
                    deliver();
                }
                completed.send_modify(|count| *count = count.wrapping_add(1));
            }
        });
        *self.sender.lock() = Some(sender);
    }
    fn submit(&self, entry: Entry) {
        let sender = if self.service.is_closed() {
            None
        } else {
            self.sender.lock().clone()
        };
        let Some(sender) = sender else {
            return run_now(entry);
        };
        if self.waiting.load(Ordering::Acquire) == 0
            && let Some(mut state) = entry.handle.state.try_lock()
        {
            let deliver = (entry.job)(&entry.handle, &mut state);
            drop(state);
            return deliver();
        }
        self.waiting.fetch_add(1, Ordering::AcqRel);
        match sender.try_send(entry) {
            Ok(()) => {}
            Err(mpsc::TrySendError::Full(_)) => {
                self.waiting.fetch_sub(1, Ordering::AcqRel);
            }
            Err(mpsc::TrySendError::Disconnected(entry)) => {
                self.waiting.fetch_sub(1, Ordering::AcqRel);
                run_now(entry);
            }
        }
    }
    /// Shutdown only, after the root token closed admission: the task
    /// finishes the command it is running and drops the rest unapplied.
    pub(super) fn close(&self) {
        self.sender.lock().take();
    }
}

/// Without a running queue (the owner shut it down) document commands stay
/// local: they wait for the lock on the caller.
fn run_now(entry: Entry) {
    let deliver = (entry.job)(&entry.handle, &mut entry.handle.state.lock());
    deliver();
}

impl SessionHandle {
    /// Applies `run` under the session lock in submission order.
    pub(super) fn enqueue<T: Send + 'static>(
        &self,
        run: impl FnOnce(&SessionHandle, &mut SessionState) -> T + Send + 'static,
    ) -> Queued<T> {
        let (reply, receiver) = oneshot::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let entry = Entry {
            handle: self.clone(),
            job: Box::new(move |handle, state| {
                let value = run(handle, state);
                Box::new(move || {
                    let _ = reply.send(value);
                })
            }),
            cancelled: cancelled.clone(),
        };
        match self.commands.upgrade() {
            Some(queue) => queue.submit(entry),
            None => run_now(entry),
        }
        Queued {
            reply: receiver,
            cancelled,
        }
    }
    /// Counts queued commands the engine finished; it changes after each
    /// queued reply is ready.
    pub fn subscribe_commands(&self) -> watch::Receiver<u64> {
        self.commands_completed.clone()
    }
}
