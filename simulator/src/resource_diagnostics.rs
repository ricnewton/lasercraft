//! Opt-in process-local resource accounting, never device protocol or observer traffic.
//! Snapshotting allocates its reply and reads procfs; it is diagnostic, not zero-overhead.
use serde::Serialize;
use serde_json::{Value, json};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use tokio::sync::oneshot;

static PROCESS: OnceLock<Diagnostics> = OnceLock::new();

#[derive(Default, Serialize)]
pub(crate) struct Storage {
    pub rows: usize,
    pub row_capacity: usize,
    pub string_bytes: usize,
    pub string_capacity_bytes: usize,
    pub list_items: Option<usize>,
}
impl Storage {
    pub(crate) fn string(&mut self, value: &String) {
        self.string_bytes += value.len();
        self.string_capacity_bytes += value.capacity();
    }
    pub(crate) fn value(&mut self, value: &Value) {
        match value {
            Value::String(s) => self.string(s),
            Value::Array(a) => a.iter().for_each(|v| self.value(v)),
            Value::Object(o) => o.iter().for_each(|(k, v)| {
                self.string(k);
                self.value(v);
            }),
            _ => {}
        }
    }
}
struct Pending {
    // Headless startup cannot enable diagnostics; the common refusal path still
    // owns/drops the sender type, while only desktop UI can service it.
    #[cfg_attr(not(all(target_os = "linux", feature = "desktop")), allow(dead_code))]
    sender: oneshot::Sender<Storage>,
}
#[derive(Default)]
struct Slot {
    next: u64,
    active: Option<u64>,
    pending: Option<Pending>,
}
#[derive(Default)]
struct Diagnostics {
    slot: Mutex<Slot>,
}
struct Reservation<'a> {
    owner: &'a Diagnostics,
    token: u64,
}
impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        if let Ok(mut slot) = self.owner.slot.lock()
            && slot.active == Some(self.token)
        {
            slot.pending = None;
            slot.active = None;
        }
    }
}
impl Diagnostics {
    fn reserve(&self) -> Result<(Reservation<'_>, oneshot::Receiver<Storage>), String> {
        let mut slot = self.slot.lock().map_err(|_| "diagnostic slot poisoned")?;
        if slot.active.is_some() {
            return Err("diagnostic request already pending".into());
        }
        slot.next = slot
            .next
            .checked_add(1)
            .ok_or("diagnostic token exhausted")?;
        let token = slot.next;
        let (sender, receiver) = oneshot::channel();
        slot.active = Some(token);
        slot.pending = Some(Pending { sender });
        Ok((Reservation { owner: self, token }, receiver))
    }
    #[cfg(any(test, all(target_os = "linux", feature = "desktop")))]
    fn service(&self, capture: impl FnOnce() -> Storage) {
        // Keep only scalar snapshot construction under this private lock. Never enter
        // observer/model locks here; cancellation cannot reuse this request token.
        if let Ok(mut slot) = self.slot.lock()
            && let Some(pending) = slot.pending.take()
            && !pending.sender.is_closed()
        {
            let _ = pending.sender.send(capture());
        }
    }
}
pub(crate) fn validate_startup(enabled: bool, loopback: bool, gui: bool) -> Result<(), String> {
    if enabled
        && (!loopback
            || !gui
            || !cfg!(all(
                target_os = "linux",
                target_env = "gnu",
                feature = "desktop"
            )))
    {
        return Err(
            "resource diagnostics require explicit loopback Linux GNU desktop simulator".into(),
        );
    }
    Ok(())
}
pub(crate) fn enable() -> Result<(), String> {
    PROCESS
        .set(Diagnostics::default())
        .map_err(|_| "resource diagnostics already initialized".into())
}
#[cfg(all(target_os = "linux", feature = "desktop"))]
pub(crate) fn service_ui(capture: impl FnOnce() -> Storage) {
    if let Some(diagnostic) = PROCESS.get() {
        diagnostic.service(capture);
    }
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn allocator() -> Value {
    // mallinfo2 is a thread-safe glibc query, no pointers or ownership cross FFI.
    let info = unsafe { nix::libc::mallinfo2() };
    json!({"kind":"glibc_mallinfo2", "arena_bytes":info.arena,
        "allocated_arena_bytes":info.uordblks,"free_arena_bytes":info.fordblks,
        "mmap_bytes":info.hblkhd,"mmap_regions":info.hblks,
        "limitations":"glibc accounting, not complete live object bytes; tcache, external allocators and GPU allocations are not separately attributed"})
}
#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
fn allocator() -> Value {
    json!({"kind":"unavailable","reason":"requires Linux GNU"})
}

pub(crate) async fn snapshot(
    command: &Value,
    observer: impl FnOnce() -> Storage,
) -> Result<Value, String> {
    if command
        .as_object()
        .is_none_or(|o| o.len() != 1 || o.get("action") != Some(&json!("resource_snapshot")))
    {
        return Err("resource snapshot fields".into());
    }
    let diagnostic = PROCESS.get().ok_or("resource diagnostics disabled")?;
    snapshot_enabled(diagnostic, observer, Duration::from_millis(1500)).await
}
async fn snapshot_enabled(
    diagnostic: &Diagnostics,
    observer: impl FnOnce() -> Storage,
    timeout: Duration,
) -> Result<Value, String> {
    let start = Instant::now();
    let (_reservation, receiver) = diagnostic.reserve()?;
    let ui = tokio::time::timeout(timeout, receiver)
        .await
        .map_err(|_| {
            format!(
                "resource UI tick timeout after {}ms; no cached snapshot",
                start.elapsed().as_millis()
            )
        })?
        .map_err(|_| "resource UI snapshot sender closed")?;
    let ui_wait_us = start.elapsed().as_micros();
    let observer = observer();
    // Collect accounting before creating the JSON reply. Individual snapshots are
    // bracketed, not globally atomic across UI/runtime/allocator threads.
    let heap = allocator();
    let smaps = std::fs::read_to_string("/proc/self/smaps_rollup")
        .map_err(|e| format!("resource smaps unavailable: {e}"))?;
    Ok(
        json!({"ok":true,"schema":"private_resource_snapshot_v1","pid":std::process::id(),
        "ui_wait_us":ui_wait_us,"capture_elapsed_us":start.elapsed().as_micros(),
        "ui":ui,"observer":observer,"allocator":heap,"smaps_rollup":smaps,
        "limits":"on-demand separate snapshots; no allocator trim, event or log; string capacity excludes container/node/header allocations"}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn startup_disabled_by_default_and_private_only() {
        assert!(validate_startup(false, false, false).is_ok());
        assert!(validate_startup(true, false, true).is_err());
        assert!(validate_startup(true, true, false).is_err());
    }
    #[tokio::test]
    async fn default_operator_refuses_and_unknown_fields_refuse() {
        assert!(
            snapshot(&json!({"action":"resource_snapshot"}), Storage::default)
                .await
                .unwrap_err()
                .contains("disabled")
        );
        assert!(
            snapshot(
                &json!({"action":"resource_snapshot","extra":1}),
                Storage::default
            )
            .await
            .unwrap_err()
            .contains("fields")
        );
    }
    #[tokio::test(start_paused = true)]
    async fn timeout_releases_slot_and_late_tick_cannot_publish_cached_data() {
        let d = Diagnostics::default();
        assert!(
            snapshot_enabled(&d, Storage::default, Duration::from_millis(1))
                .await
                .unwrap_err()
                .contains("timeout")
        );
        d.service(|| panic!("timed-out request must be removed"));
        let (_lease, mut next) = d.reserve().unwrap();
        assert!(next.try_recv().is_err());
        d.service(|| Storage {
            rows: 7,
            ..Storage::default()
        });
        assert_eq!(next.await.unwrap().rows, 7);
    }
    #[test]
    fn canceled_reservation_releases_and_concurrent_request_refuses() {
        let d = Diagnostics::default();
        let (lease, _rx) = d.reserve().unwrap();
        assert!(d.reserve().is_err());
        drop(lease);
        assert!(d.reserve().is_ok());
    }
    #[tokio::test]
    async fn dropped_snapshot_cancels_pending_ui_request() {
        let d = Diagnostics::default();
        let mut request = Box::pin(snapshot_enabled(
            &d,
            Storage::default,
            Duration::from_secs(1),
        ));
        assert!(futures_util::poll!(&mut request).is_pending());
        drop(request);
        d.service(|| panic!("canceled capture invoked"));
        assert!(d.reserve().is_ok());
    }
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    #[tokio::test]
    async fn fresh_ui_snapshot_produces_allocator_and_observer_counts() {
        let d = Diagnostics::default();
        let mut request = Box::pin(snapshot_enabled(
            &d,
            || Storage {
                rows: 1000,
                ..Storage::default()
            },
            Duration::from_secs(1),
        ));
        assert!(futures_util::poll!(&mut request).is_pending());
        d.service(|| Storage {
            rows: 400,
            list_items: Some(400),
            ..Storage::default()
        });
        let reply = request.await.unwrap();
        assert_eq!(reply["ui"]["rows"], 400);
        assert_eq!(reply["observer"]["rows"], 1000);
        assert_eq!(reply["allocator"]["kind"], "glibc_mallinfo2");
        assert!(
            reply["smaps_rollup"]
                .as_str()
                .unwrap()
                .contains("Private_Dirty:")
        );
    }
    #[test]
    fn string_lengths_and_capacities_are_distinct() {
        let mut text = String::with_capacity(128);
        text.push_str("abc");
        let mut s = Storage::default();
        s.string(&text);
        assert_eq!(s.string_bytes, 3);
        assert!(s.string_capacity_bytes >= 128);
        s.value(&json!({"key":"value"}));
        assert_eq!(s.string_bytes, 11);
    }
}
