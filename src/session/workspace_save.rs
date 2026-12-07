//! One workspace-recipe write at a time. Withdrawing UI close intent does not
//! revoke admitted storage; shutdown waits for it without holding Session state.
use super::work::Service;
use std::{path::PathBuf, sync::Arc};

type Outcome = Option<Result<(), String>>;

/// Exact save receipt. Keeping or dropping it never owns or detaches its write.
#[derive(Clone, Debug)]
pub struct WorkspaceSaveTicket {
    id: u64,
    owner: Arc<()>,
    result: Arc<(parking_lot::Mutex<Outcome>, parking_lot::Condvar)>,
}
impl WorkspaceSaveTicket {
    pub fn id(&self) -> u64 {
        self.id
    }
    /// The write's result once it has ended.
    pub fn result(&self) -> Outcome {
        self.result.0.lock().clone()
    }
    fn publish(&self, value: Result<(), String>) {
        self.result.0.lock().get_or_insert(value);
        self.result.1.notify_all();
    }
}
/// Publishes an outcome even when the write panicked or never ran.
struct Publish(WorkspaceSaveTicket);
impl Drop for Publish {
    fn drop(&mut self) {
        self.0.publish(Err(if std::thread::panicking() {
            "Workspace save worker panicked".into()
        } else {
            "Workspace save stopped before it ran".into()
        }));
    }
}

pub(super) struct WorkspaceSaves {
    pub(super) service: Service,
    identity: Arc<()>,
    /// The latest admitted write. It is pending until its outcome is
    /// published, which happens just before its task leaves the tracker.
    last: parking_lot::Mutex<Option<WorkspaceSaveTicket>>,
}
impl WorkspaceSaves {
    pub(super) fn new(service: Service) -> Self {
        Self {
            service,
            identity: Arc::new(()),
            last: parking_lot::Mutex::new(None),
        }
    }
    fn start(
        &self,
        database: PathBuf,
        workspace: crate::application_storage::SavedWorkspace,
    ) -> Result<WorkspaceSaveTicket, String> {
        workspace.validate().map_err(|e| e.to_string())?;
        self.start_write(move || {
            crate::application_storage::save_workspace(&database, &workspace)
                .map_err(|e| e.to_string())
        })
    }
    fn start_write(
        &self,
        write: impl FnOnce() -> Result<(), String> + Send + 'static,
    ) -> Result<WorkspaceSaveTicket, String> {
        let mut last = self.last.lock();
        if self.service.is_closed() {
            return Err("Workspace save owner is closed".into());
        }
        if last
            .as_ref()
            .is_some_and(|ticket| ticket.result().is_none())
        {
            return Err("Workspace save is still pending".into());
        }
        let id = last
            .as_ref()
            .map_or(0, WorkspaceSaveTicket::id)
            .checked_add(1)
            .ok_or("Workspace save identity exhausted")?;
        let ticket = WorkspaceSaveTicket {
            id,
            owner: self.identity.clone(),
            result: Default::default(),
        };
        let publish = Publish(ticket.clone());
        if !self.service.spawn(move || publish.0.publish(write())) {
            return Err("Workspace save owner is closed".into());
        }
        *last = Some(ticket.clone());
        Ok(ticket)
    }
}

impl super::SessionHandle {
    /// Admit one owned application workspace-recipe write. Dropping its ticket
    /// withdraws observation only; admitted storage is drained by SessionOwner.
    pub fn begin_workspace_save(
        &self,
        database: PathBuf,
        workspace: crate::application_storage::SavedWorkspace,
    ) -> Result<WorkspaceSaveTicket, String> {
        self.work.workspace_save.start(database, workspace)
    }
    /// Blocks until the ticket's write has ended, so a caller off the UI thread
    /// can wake its owner instead of polling.
    pub fn wait_workspace_save(&self, ticket: &WorkspaceSaveTicket) {
        let mut result = ticket.result.0.lock();
        while result.is_none() {
            ticket.result.1.wait(&mut result);
        }
    }
    /// The exact originating receipt's result once its write has ended.
    pub fn poll_workspace_save(
        &self,
        ticket: &WorkspaceSaveTicket,
    ) -> Result<Option<Result<(), String>>, String> {
        if !Arc::ptr_eq(&self.work.workspace_save.identity, &ticket.owner) {
            return Err("Workspace save belongs to another Session".into());
        }
        Ok(ticket.result())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::SessionWorkError;
    use std::{
        sync::mpsc,
        thread,
        time::{Duration, Instant},
    };

    fn wait(
        handle: &super::super::SessionHandle,
        ticket: &WorkspaceSaveTicket,
    ) -> Result<(), String> {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(result) = handle.poll_workspace_save(ticket).unwrap() {
                return result;
            }
            assert!(Instant::now() < deadline);
            thread::yield_now();
        }
    }
    #[test]
    fn public_error_recovery_exact_ticket_and_foreign_owner_refusal() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/workspace-save-api")
            .join(std::process::id().to_string());
        std::fs::create_dir_all(&root).unwrap();
        let bad_parent = root.join("not-a-directory");
        std::fs::write(&bad_parent, b"unchanged").unwrap();
        let owner = super::super::SessionOwner::new().unwrap();
        let client = owner.client();
        let other = super::super::SessionOwner::new().unwrap();
        let metadata = client.metadata();
        let first = client
            .begin_workspace_save(bad_parent.join("store"), Default::default())
            .unwrap();
        assert!(
            other
                .client()
                .poll_workspace_save(&first)
                .unwrap_err()
                .contains("another Session")
        );
        let original_error = wait(&client, &first).unwrap_err();
        assert!(!original_error.is_empty());
        let database = root.join("library.sqlite3");
        let second = client
            .begin_workspace_save(database.clone(), Default::default())
            .unwrap();
        assert!(second.id() > first.id());
        assert_eq!(
            client.poll_workspace_save(&first).unwrap(),
            Some(Err(original_error))
        );
        assert_eq!(wait(&client, &second), Ok(()));
        assert_eq!(
            crate::application_storage::saved_workspace(&database).unwrap(),
            Default::default()
        );
        assert_eq!(client.metadata(), metadata);
        assert_eq!(std::fs::read(&bad_parent).unwrap(), b"unchanged");
        drop(owner);
        assert!(
            client
                .begin_workspace_save(database, Default::default())
                .is_err()
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn public_shutdown_retains_blocked_sqlite_write_and_drains_after_release() {
        let directory = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/workspace-save-shutdown")
            .join(std::process::id().to_string());
        std::fs::create_dir_all(&directory).unwrap();
        let database = directory.join("library.sqlite3");
        crate::application_storage::save_workspace(&database, &Default::default()).unwrap();
        let owner = super::super::SessionOwner::new().unwrap();
        let client = owner.client();
        let blocker = rusqlite::Connection::open(&database).unwrap();
        blocker.execute_batch("BEGIN IMMEDIATE").unwrap();
        let recipe = crate::application_storage::SavedWorkspace {
            paths: vec![
                directory
                    .join("remembered.lcraft")
                    .to_str()
                    .unwrap()
                    .to_owned(),
            ],
            ..Default::default()
        };
        let ticket = client
            .begin_workspace_save(database.clone(), recipe.clone())
            .unwrap();
        let result = owner.shutdown(Duration::from_millis(30));
        let retained = client.work.workspace_save.service.busy();
        let before = ticket.result();
        blocker.execute_batch("ROLLBACK").unwrap();
        owner.shutdown(Duration::from_secs(5)).unwrap();
        assert_eq!(
            result.unwrap_err().session_work,
            Some(SessionWorkError::ShutdownTimeout)
        );
        assert!(retained);
        assert_eq!(before, None);
        assert_eq!(ticket.result(), Some(Ok(())));
        assert_eq!(
            crate::application_storage::saved_workspace(&database).unwrap(),
            recipe
        );
        assert!(
            client
                .begin_workspace_save(database.clone(), Default::default())
                .is_err()
        );
        drop(owner);
        let next = super::super::SessionOwner::new().unwrap();
        let next_client = next.client();
        let next_ticket = next_client
            .begin_workspace_save(database.clone(), Default::default())
            .unwrap();
        assert_eq!(wait(&next_client, &next_ticket), Ok(()));
        assert_eq!(
            crate::application_storage::saved_workspace(&database).unwrap(),
            Default::default()
        );
        drop(next);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn one_pending_write_refuses_a_second_and_shutdown_waits_for_it() {
        let owner = super::super::SessionOwner::new().unwrap();
        let saves = &owner.client().work.workspace_save;
        let (started, entered) = mpsc::channel();
        let (release, held) = mpsc::channel();
        let ticket = saves
            .start_write(move || {
                started.send(()).unwrap();
                held.recv_timeout(Duration::from_secs(5)).unwrap();
                Ok(())
            })
            .unwrap();
        entered.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(
            saves
                .start_write(|| panic!("second write admitted"))
                .unwrap_err()
                .contains("pending")
        );
        assert_eq!(ticket.result(), None);
        assert_eq!(
            owner
                .shutdown(Duration::from_millis(20))
                .unwrap_err()
                .session_work,
            Some(SessionWorkError::ShutdownTimeout)
        );
        assert!(
            saves
                .start_write(|| panic!("closed write admitted"))
                .is_err()
        );
        release.send(()).unwrap();
        owner.shutdown(Duration::from_secs(5)).unwrap();
        assert_eq!(ticket.result(), Some(Ok(())));
    }

    #[test]
    fn worker_panic_is_reported_and_closes_admission() {
        let owner = super::super::SessionOwner::new().unwrap();
        let client = owner.client();
        let saves = &client.work.workspace_save;
        let ticket = saves
            .start_write(|| panic!("workspace write panic"))
            .unwrap();
        client.wait_workspace_save(&ticket);
        assert_eq!(
            ticket.result(),
            Some(Err("Workspace save worker panicked".into()))
        );
        assert_eq!(saves.service.join(), Err(SessionWorkError::WorkerPanicked));
        assert!(saves.start_write(|| Ok(())).is_err());
        assert_eq!(
            owner
                .shutdown(Duration::from_secs(5))
                .unwrap_err()
                .session_work,
            Some(SessionWorkError::WorkerPanicked)
        );
    }
}
