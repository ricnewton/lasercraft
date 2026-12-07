//! Bounded diagnostic reaping; product time is never advanced here.
//!
//! Lock order: admission permit -> workers -> mailbox. Neither actor waits nor
//! OS joins hold workers/mailbox. The actor only locks mailbox, never workers.
use super::*;
type Key = (u64, u64);
#[derive(Default)]
pub(super) struct Mailbox {
    batch: Option<Batch>,
    failure: Option<String>,
    #[cfg(test)]
    cleanup_hook: Option<BarrierHook>,
}
struct Batch {
    keys: Vec<Key>,
    result: Option<Result<Vec<PeerReceipt>, String>>,
    ready: Receiver<()>,
    notify: Sender<()>,
    #[cfg(test)]
    hook: Option<BarrierHook>,
}
#[derive(Debug)]
pub struct FileReapReceipt {
    pub receipts: Vec<PeerReceipt>,
    pub remaining_file_workers: usize,
}
fn failure(mailbox: &Arc<Mutex<Mailbox>>, error: String) -> String {
    if let Ok(mut m) = mailbox.lock() {
        m.failure.get_or_insert(error).clone()
    } else {
        "file reap mailbox poisoned".into()
    }
}
pub(super) fn admission_check(mailbox: &Arc<Mutex<Mailbox>>) -> Result<(), TransportError> {
    let m = mailbox
        .lock()
        .map_err(|_| TransportError::InvalidConfiguration("file reap mailbox poisoned"))?;
    if let Some(e) = &m.failure {
        return Err(TransportError::Io(io::Error::other(e.clone())));
    }
    if m.batch.is_some() {
        return Err(TransportError::InvalidConfiguration(
            "file receipt reap pending consumption",
        ));
    }
    Ok(())
}
pub(super) fn actor_admission(mailbox: &Arc<Mutex<Mailbox>>, owned: usize) -> Result<(), String> {
    admission_check(mailbox).map_err(|e| format!("{e:?}"))?;
    if owned >= 16 {
        Err("actor peer/completion limit; reap completed files or close connections".into())
    } else {
        Ok(())
    }
}
pub(super) fn actor_stopped(mailbox: &Arc<Mutex<Mailbox>>) {
    if let Ok(mut m) = mailbox.lock()
        && let Some(batch) = m.batch.as_mut()
        && batch.result.is_none()
    {
        batch.result = Some(Err("host stopped during file receipt reap".into()));
        let _ = batch.notify.try_send(());
    }
}
impl Harness {
    pub fn reap_closed_file_connections(&self) -> Result<FileReapReceipt, String> {
        self.reap_files_with_timeout(JOIN_TIMEOUT)
    }
    fn reap_files_with_timeout(&self, limit: Duration) -> Result<FileReapReceipt, String> {
        let _permit = self
            .connector
            .admission
            .enter(JOIN_TIMEOUT)
            .map_err(|e| format!("file reap admission: {e:?}"))?;
        let mailbox = &self.connector.mailbox;
        let existing = {
            let m = mailbox.lock().map_err(|_| "file reap mailbox poisoned")?;
            if let Some(e) = &m.failure {
                return Err(e.clone());
            }
            m.batch.is_some()
        };
        if !existing {
            // A final result message is not a thread-exit receipt. Only is_finished
            // permits taking a handle; a delayed tail stays owned in workers.
            let finished = {
                let mut workers = self
                    .connector
                    .workers
                    .lock()
                    .map_err(|_| "bridge workers poisoned")?;
                workers
                    .iter_mut()
                    .filter(|w| {
                        w.role == ConnectionRole::File
                            && w.closure.is_closed()
                            && w.task.as_ref().is_some_and(|t| t.is_finished())
                    })
                    .map(|w| (w.key, w.task.take().unwrap(), w.done.clone()))
                    .collect::<Vec<_>>()
            };
            let mut first_worker_error = None;
            for (key, task, done) in finished {
                let result = if task.join().is_err() {
                    Err("WebSocket bridge panicked".into())
                } else {
                    done.try_recv()
                        .unwrap_or_else(|_| Err("finished WebSocket bridge omitted result".into()))
                };
                let mut workers = self
                    .connector
                    .workers
                    .lock()
                    .map_err(|_| "bridge workers poisoned")?;
                let worker = workers
                    .iter_mut()
                    .find(|w| w.key == key)
                    .ok_or("joined File worker disappeared")?;
                worker.joined = Some(result.clone());
                drop(workers);
                if let Err(error) = result {
                    first_worker_error.get_or_insert(error);
                }
            }
            if let Some(error) = first_worker_error {
                return Err(failure(mailbox, error));
            }
            let workers = self
                .connector
                .workers
                .lock()
                .map_err(|_| "bridge workers poisoned")?;
            let keys = workers
                .iter()
                .filter(|w| {
                    w.role == ConnectionRole::File
                        && w.task.is_none()
                        && w.joined.as_ref().is_some_and(|r| r.is_ok())
                })
                .map(|w| w.key)
                .collect::<Vec<_>>();
            let remaining = workers
                .iter()
                .filter(|w| w.role == ConnectionRole::File)
                .count();
            drop(workers);
            if keys.is_empty() {
                return Ok(FileReapReceipt {
                    receipts: vec![],
                    remaining_file_workers: remaining,
                });
            }
            let (notify, ready) = flume::bounded(1);
            {
                let mut m = mailbox.lock().map_err(|_| "file reap mailbox poisoned")?;
                assert!(m.batch.is_none());
                m.batch = Some(Batch {
                    keys: keys.clone(),
                    result: None,
                    ready,
                    notify,
                    #[cfg(test)]
                    hook: self.connector.reap_hook.lock().unwrap().take(),
                });
            }
            if let Err(error) = self.connector.commands.send_timeout(
                Command::ReapFiles {
                    keys,
                    mailbox: mailbox.clone(),
                },
                JOIN_TIMEOUT,
            ) {
                let error = failure(mailbox, format!("send file reap: {error}"));
                // send_timeout returned ownership of the undelivered command.
                // Resolve this reservation locally; no actor can publish it.
                if let Ok(mut m) = mailbox.lock()
                    && let Some(batch) = m.batch.as_mut()
                {
                    batch.result = Some(Err(error.clone()));
                    let _ = batch.notify.try_send(());
                }
                return Err(error);
            }
        }
        self.consume_file_reap(limit)
    }
    fn consume_file_reap(&self, limit: Duration) -> Result<FileReapReceipt, String> {
        let deadline = Instant::now() + limit;
        loop {
            // Atomically consuming the mailbox and matching joined workers is the sole
            // ownership transfer. A notification receiver never owns those receipts.
            let mut workers = self
                .connector
                .workers
                .lock()
                .map_err(|_| "bridge workers poisoned")?;
            let mut m = self
                .connector
                .mailbox
                .lock()
                .map_err(|_| "file reap mailbox poisoned")?;
            if let Some(e) = &m.failure {
                return Err(e.clone());
            }
            let batch = m
                .batch
                .as_mut()
                .ok_or("file reap reservation disappeared")?;
            if let Some(result) = batch.result.take() {
                match result {
                    Err(error) => {
                        batch.result = Some(Err(error.clone()));
                        return Err(error);
                    }
                    Ok(receipts) => {
                        if !batch.keys.iter().all(|key| {
                            workers.iter().any(|w| {
                                w.key == *key
                                    && w.task.is_none()
                                    && w.joined.as_ref().is_some_and(|r| r.is_ok())
                            })
                        }) {
                            batch.result = Some(Ok(receipts));
                            return Err("file reap joined bookkeeping mismatch".into());
                        }
                        workers.retain(|w| !batch.keys.contains(&w.key));
                        m.batch = None;
                        return Ok(FileReapReceipt {
                            receipts,
                            remaining_file_workers: workers
                                .iter()
                                .filter(|w| w.role == ConnectionRole::File)
                                .count(),
                        });
                    }
                }
            }
            let ready = batch.ready.clone();
            drop(m);
            drop(workers);
            ready
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .map_err(|e| format!("file reap infrastructure wait; reservation retained: {e}"))?;
        }
    }
}
pub(super) async fn collect_files(
    tasks: &mut tokio::task::JoinSet<Result<PeerReceipt, String>>,
    completed: &mut Vec<Result<PeerReceipt, String>>,
    stop: &mut tokio::sync::watch::Receiver<bool>,
    keys: &[Key],
    mailbox: &Arc<Mutex<Mailbox>>,
) {
    let watchdog = byte_pipe::timeout_wake(
        Arc::new(SystemTransportTime),
        Instant::now() + PEER_DRAIN_TIMEOUT,
    );
    let result = async {
        let watchdog = watchdog.map_err(|error| error.to_string())?;
        #[cfg(test)] {
            let hook = mailbox.lock().map_err(|_| "file reap mailbox poisoned")?
                .batch.as_mut().and_then(|batch| batch.hook.take());
            if let Some((entered, release)) = hook {
                entered.send(()).map_err(|error| error.to_string())?;
                tokio::select! {
                    _ = stop.changed() => return Err("file reap test gate stopped".into()),
                    _ = watchdog.expired.recv_async() => return Err("file reap test gate watchdog".into()),
                    result = release.recv_async() => result.map_err(|error| error.to_string())?,
                }
            }
        }
        loop {
            if let Some(error) = completed.iter().find_map(|result| result.as_ref().err()) {
                return Err(error.clone());
            }
            let selected_complete = keys.iter().all(|key| completed.iter().any(|result| {
                result.as_ref().is_ok_and(|receipt| receipt.role == ConnectionRole::File
                    && (receipt.connection_id, receipt.generation) == *key)
            }));
            if selected_complete {
                return Ok(());
            }
            if *stop.borrow() {
                return Err("host stopped during file receipt collection".into());
            }
            tokio::select! {
                _ = stop.changed() => return Err("host stopped during file receipt collection".into()),
                _ = watchdog.expired.recv_async() => return Err("file receipt collection infrastructure deadline".into()),
                result = tasks.join_next() => match result {
                    Some(result) => completed.push(result.unwrap_or_else(|error| {
                        Err(format!("simulator bridge task failed: {error}"))
                    })),
                    None => return Err("selected File completion missing".into()),
                },
            }
        }
    }.await;
    let Ok(mut m) = mailbox.lock() else { return };
    let Some(batch) = m.batch.as_mut() else {
        return;
    };
    if batch.keys != keys || batch.result.is_some() {
        m.failure
            .get_or_insert("file reap reservation mismatch".into());
        return;
    }
    match result {
        Ok(()) => {
            let mut retained = Vec::new();
            let mut receipts = Vec::new();
            for result in std::mem::take(completed) {
                match result {
                    Ok(r)
                        if r.role == ConnectionRole::File
                            && keys.contains(&(r.connection_id, r.generation)) =>
                    {
                        receipts.push(r)
                    }
                    other => retained.push(other),
                }
            }
            *completed = retained;
            batch.result = Some(Ok(receipts));
        }
        Err(error) => {
            batch.result = Some(Err(error.clone()));
            m.failure.get_or_insert(error);
        }
    }
    if let Some(batch) = &m.batch {
        let _ = batch.notify.try_send(());
    }
}
pub(super) fn take_for_close(
    mailbox: &Arc<Mutex<Mailbox>>,
    deadline: Instant,
) -> Result<Vec<PeerReceipt>, String> {
    loop {
        let mut m = mailbox.lock().map_err(|_| "file reap mailbox poisoned")?;
        let Some(batch) = m.batch.as_mut() else {
            return m.failure.clone().map_or(Ok(vec![]), Err);
        };
        if let Some(result) = batch.result.take() {
            match result {
                Ok(receipts) => {
                    m.batch = None;
                    return Ok(receipts);
                }
                Err(error) => {
                    batch.result = Some(Err(error.clone()));
                    return Err(error);
                }
            }
        }
        let ready = batch.ready.clone();
        drop(m);
        ready
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .map_err(|e| format!("pending file reap teardown wait: {e}"))?;
    }
}

pub(super) fn observe_actor_result(
    mailbox: &Arc<Mutex<Mailbox>>,
    result: &Result<PeerReceipt, String>,
) {
    if let Err(error) = result {
        let _ = failure(mailbox, error.clone());
    }
}
#[cfg(test)]
mod tests;

pub(super) fn record_failure(mailbox: &Arc<Mutex<Mailbox>>, error: String) {
    let _ = failure(mailbox, error);
}

#[cfg(test)]
pub(super) fn take_cleanup_gate(
    mailbox: &Arc<Mutex<Mailbox>>,
    role: ConnectionRole,
) -> Option<BarrierHook> {
    if role == ConnectionRole::File {
        mailbox.lock().unwrap().cleanup_hook.take()
    } else {
        None
    }
}
#[cfg(test)]
pub(super) async fn cleanup_gate(closure: &Arc<Closure>, hook: BarrierHook) -> Result<(), String> {
    let watchdog = byte_pipe::timeout_wake(
        Arc::new(SystemTransportTime),
        Instant::now() + PEER_DRAIN_TIMEOUT,
    )
    .map_err(|error| error.to_string())?;
    tokio::select! {_ = closure.closed.recv_async()=>{}, _=watchdog.expired.recv_async()=>return Err("pre-peer-close test gate closure watchdog".into())}
    hook.0.send(()).map_err(|error| error.to_string())?;
    tokio::select! {result = hook.1.recv_async()=>result.map_err(|error|error.to_string()),_=watchdog.expired.recv_async()=>Err("pre-peer-close test gate release watchdog".into())}
}
