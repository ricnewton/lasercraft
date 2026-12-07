//! Explicit material-service I/O boundary. Injected providers never fall back to HTTP.
use serde::Serialize;
use std::{future::Future, sync::Arc};

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MaterialRequest {
    Page {
        search: String,
        category: Option<String>,
        subcategory: Option<String>,
        offset: usize,
        limit: usize,
    },
    Taxonomy,
    Detail {
        material_id: i64,
    },
}
/// Cooperative signal, a child of the session's root cancellation token. It
/// fences publication; it cannot kill arbitrary provider I/O.
#[derive(Clone, Default)]
pub struct MaterialCancellation(pub(crate) tokio_util::sync::CancellationToken);
impl MaterialCancellation {
    pub fn is_cancelled(&self) -> bool {
        self.0.is_cancelled()
    }
    pub fn check(&self) -> Result<(), String> {
        if self.is_cancelled() {
            Err("Material request cancelled".into())
        } else {
            Ok(())
        }
    }
    /// For cooperative providers: blocks this thread until cancelled.
    pub fn wait_cancelled(&self) {
        struct Unpark(std::thread::Thread);
        impl std::task::Wake for Unpark {
            fn wake(self: Arc<Self>) {
                self.0.unpark();
            }
        }
        let waker = Arc::new(Unpark(std::thread::current())).into();
        let mut context = std::task::Context::from_waker(&waker);
        let mut cancelled = std::pin::pin!(self.0.cancelled());
        while cancelled.as_mut().poll(&mut context).is_pending() {
            std::thread::park();
        }
    }
    #[cfg(test)]
    pub(crate) fn cancel(&self) {
        self.0.cancel();
    }
}
/// Return raw JSON response bytes (at most 2MB); the shared engine validates all
/// identities, pagination and schema. Calls run synchronously on the requesting
/// caller, outside Session locks. Providers must not retain Session owners.
/// A provider ignoring cancellation is reported by `SessionOwner::shutdown`
/// and left running past its deadline.
pub trait MaterialProvider: Send + Sync {
    fn request(
        &self,
        request: &MaterialRequest,
        cancel: &MaterialCancellation,
    ) -> Result<Vec<u8>, String>;
}
