//! View-owned payload slots for simulator UI jobs on its existing runtime.
//! Cancelled foreground waiters never own client IO, raster work, or results.
use serde_json::Value;
use std::sync::{Arc, Mutex, atomic::AtomicBool};
use tokio::{runtime::Handle, task::JoinHandle};

struct Output<T> {
    closed: bool,
    value: Option<Result<T, String>>,
}
pub(crate) struct ClientOutput<T>(Mutex<Output<T>>);
impl<T> ClientOutput<T> {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self(Mutex::new(Output {
            closed: false,
            value: None,
        })))
    }
    pub(crate) fn close(&self) {
        // Poison is fail-closed. Do not recover mutable state; the last Arc still
        // destroys any stored result. Foreground waiters hold only Weak refs.
        if let Ok(mut output) = self.0.lock() {
            output.closed = true;
            output.value = None;
        }
    }
    pub(crate) fn take(&self) -> Result<T, String> {
        let mut output = self.0.lock().map_err(|_| "Preview result lock poisoned")?;
        if output.closed {
            return Err("Preview publication closed".into());
        }
        output
            .value
            .take()
            .ok_or_else(|| "Preview job did not publish a result".to_owned())?
    }
    pub(crate) fn publish(&self, value: Result<T, String>) {
        if let Ok(mut output) = self.0.lock()
            && !output.closed
        {
            output.value = Some(value);
        }
    }
}

/// Normal runtime destruction drains this blocking task even if its UI waiter
/// drops the JoinHandle. Do not replace runtime Drop with shutdown_background or
/// a timeout that abandons blocking jobs. Already admitted IO is not rolled back.
pub(crate) fn spawn<T: Send + 'static>(
    runtime: &Handle,
    shutdown: Arc<AtomicBool>,
    port: u16,
    id: u64,
    output: &Arc<ClientOutput<T>>,
    convert: impl FnOnce(Value) -> T + Send + 'static,
) -> JoinHandle<()> {
    spawn_job(runtime, output, move || {
        crate::operator::preview_with_shutdown(port, id, &shutdown).map(convert)
    })
}

/// A payload slot and a unit-output runtime task: cancelled UI continuations do
/// not retain large results. Admission and close policy belong to each caller.
pub(crate) fn spawn_job<T: Send + 'static>(
    runtime: &Handle,
    output: &Arc<ClientOutput<T>>,
    body: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> JoinHandle<()> {
    let output = Arc::downgrade(output);
    runtime.spawn_blocking(move || {
        let value = body();
        if let Some(output) = output.upgrade() {
            output.publish(value);
        }
    })
}

#[cfg(test)]
#[path = "preview_work_tests.rs"]
mod tests;
