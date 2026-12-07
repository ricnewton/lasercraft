//! Bounded command/poll clients on the existing simulator runtime. UI admission
//! remains in OperatorRequests and the single polling flag, not in a new queue.
use crate::preview_work::ClientOutput;
use serde_json::{Value, json};
use std::sync::{
    Arc, Weak,
    atomic::{AtomicBool, Ordering},
};
use tokio::{runtime::Handle, task::JoinHandle};
pub(crate) type Poll = (Result<Value, String>, Option<Result<Value, String>>);
fn request(shutdown: &AtomicBool, port: u16, value: Value) -> Result<Value, String> {
    if shutdown.load(Ordering::Acquire) {
        return Err("Operator IO closed".into());
    }
    // This admission may finish after close. No retroactive rollback is claimed.
    crate::operator::request(port, value)
}
pub(crate) fn command(
    runtime: &Handle,
    shutdown: Arc<AtomicBool>,
    port: u16,
    value: Value,
    output: &Arc<ClientOutput<Value>>,
) -> JoinHandle<()> {
    let output = Arc::downgrade(output);
    runtime.spawn_blocking(move || {
        let result = request(&shutdown, port, value);
        if let Some(output) = output.upgrade() {
            output.publish(result);
        }
    })
}
pub(crate) fn poll(
    runtime: &Handle,
    shutdown: Arc<AtomicBool>,
    port: u16,
    cursor: u64,
    read_logs: bool,
    output: &Arc<ClientOutput<Poll>>,
) -> JoinHandle<()> {
    let output = Arc::downgrade(output);
    runtime.spawn_blocking(move || {
        let state = request(&shutdown, port, json!({"action":"query"}));
        let logs =
            read_logs.then(|| request(&shutdown, port, json!({"action":"log","cursor":cursor})));
        if let Some(output) = output.upgrade() {
            output.publish(Ok((state, logs)));
        }
    })
}
pub(crate) async fn receive<T>(
    task: JoinHandle<()>,
    output: Weak<ClientOutput<T>>,
) -> Result<T, String> {
    task.await
        .map_err(|e| format!("Operator IO task failed: {e}"))?;
    output
        .upgrade()
        .ok_or_else(|| "Operator publication closed".to_owned())?
        .take()
}
#[cfg(test)]
#[path = "operator_work_tests.rs"]
mod tests;
