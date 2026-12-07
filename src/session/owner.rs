//! External, foreground ownership of Session services and device workers.
use super::*;
use crate::device_error::DeviceError;
use std::time::{Duration, Instant};

/// Hard limit for the one shutdown run by `Drop` of a session (or a standalone
/// device) owner.
pub const SHUTDOWN_LIMIT: Duration = Duration::from_secs(5);

/// What `SessionOwner::shutdown` could not finish before its deadline.
#[derive(Debug, PartialEq)]
pub struct ShutdownIncomplete {
    pub session_work: Option<SessionWorkError>,
    pub device: Option<DeviceError>,
}

/// Sole Session lifecycle owner; clients retain document state, never worker
/// ownership. This type cannot move into an engine worker or be cloned.
///
/// ```compile_fail
/// use lasercraft::session::SessionOwner;
/// fn requires_send<T: Send>() {}
/// requires_send::<SessionOwner>();
/// ```
/// ```compile_fail
/// use lasercraft::session::SessionOwner;
/// fn requires_sync<T: Sync>() {}
/// requires_sync::<SessionOwner>();
/// ```
pub struct SessionOwner {
    client: SessionHandle,
    device: crate::device::DeviceOwner,
    /// Runs session service work; taken and shut down in the background by Drop.
    runtime: Option<tokio::runtime::Runtime>,
    work: Arc<work::Services>,
    commands: Arc<command_queue::CommandQueue>,
    foreground: std::marker::PhantomData<std::rc::Rc<()>>,
}
impl SessionOwner {
    pub fn client(&self) -> SessionHandle {
        self.client.clone()
    }
    /// The one shutdown: cancels the root token, which closes every admission
    /// and cancels all work, then interrupts and joins device workers and joins
    /// session work, all within `limit`. Device work goes first so motion and
    /// marking stop even while a session service is blocked. Work still running
    /// at the limit is reported and left detached; a later call retries.
    pub fn shutdown(&self, limit: Duration) -> Result<(), ShutdownIncomplete> {
        let deadline = Instant::now() + limit;
        let device = self.device.shutdown_until(deadline).err();
        let session_work = self.join_session_work(Some(deadline)).err();
        match (session_work, device) {
            (None, None) => Ok(()),
            (session_work, device) => Err(ShutdownIncomplete {
                session_work,
                device,
            }),
        }
    }
    /// Admitted work drains, not rolls back. Waiting holds no State lock;
    /// work still running at the deadline stays tracked for a retry.
    fn join_session_work(&self, deadline: work::Deadline) -> Result<(), SessionWorkError> {
        self.device.root().cancel();
        let state = &self.client.state;
        let barrier = (|| {
            let mut state = state.lock_until(deadline)?;
            if let Some(cancellation) = state
                .job
                .upload_preparation_cancel
                .as_ref()
                .map(|(_, cancellation)| cancellation.clone())
                .filter(|c| c.cancelled.load(Ordering::Acquire))
            {
                let published = work::lock(&cancellation.published_candidate, deadline)?;
                SessionHandle::retire_cancelled_preparation_with_receipt(
                    &mut state,
                    published.as_deref(),
                );
            }
            state.clear_estimate();
            Ok(())
        })();
        self.commands.close();
        let mut services = self.work.all().to_vec();
        services.push(self.commands.service());
        let runtime = self.runtime.as_ref().expect("runtime lives until Drop");
        barrier.and(work::wait(runtime.handle(), &services, deadline))
    }
    pub fn new() -> anyhow::Result<Self> {
        Self::new_with_controller(None, Controller::new())
    }

    /// Application startup authority; never exposed as a socket path argument.
    pub fn new_application() -> anyhow::Result<Self> {
        Self::new_application_inner(None)
    }

    fn new_application_inner(
        capability: Option<SyntheticLoopbackCapability>,
    ) -> anyhow::Result<Self> {
        let restore_connection = capability.is_none();
        let mut owner = match capability {
            Some(capability) => Self::new_with_synthetic_upload(capability)?,
            None => Self::new()?,
        };
        let handle = &owner.client;
        let mut recovery = None;
        if let Some(path) = crate::application_storage::application_path() {
            let lease =
                Arc::new(crate::application_storage::lease::ApplicationLease::acquire(&path)?);
            let path = lease.database().to_path_buf();
            handle.device.retain_application_lease(lease)?;
            let mut state = handle.state.lock();
            state.library.preferences =
                crate::app_preferences::Preferences::load_application(path.clone());
            if let Err(error) = state
                .document
                .controller
                .use_application_storage(path.clone())
            {
                state
                    .library
                    .preferences
                    .report_storage_error(error.to_string());
            }
            state.document.saved_json = state.document.controller.metadata_for_comparison()?;
            drop(state);
            // Passive workspace recovery must precede all device recovery and
            // connection admission. Even a failed connection retires the fresh
            // destination required by the passive-geometry guard.
            match crate::application_storage::saved_workspace(&path)
                .map_err(anyhow::Error::from)
                .and_then(|workspace| handle.restore_saved_workspace(&workspace))
            {
                Ok(skipped) if !skipped.is_empty() => {
                    eprintln!("Skipped {} unavailable saved projects", skipped.len());
                }
                Err(error) => {
                    eprintln!("Could not restore saved projects: {error}");
                    handle
                        .state
                        .lock()
                        .library
                        .preferences
                        .report_storage_error(error);
                }
                _ => {}
            }
            let restored_firmware = handle.device.restore_firmware_receipt()?;
            if restore_connection
                && !restored_firmware
                && let Err(error) = handle.device.restore_remembered_device(path.clone())
            {
                handle
                    .state
                    .lock()
                    .library
                    .preferences
                    .report_storage_error(error);
            }
            recovery = path.parent().and_then(|dir| {
                crate::recovery::RecoveryStore::open(dir.join("recovery"))
                    .inspect_err(|error| eprintln!("Crash recovery is unavailable: {error}"))
                    .ok()
            });
            handle.restore_firmware_cache(path)?;
        }
        {
            let mut state = handle.state.lock();
            state.library.online_materials = true;
            state.library.material_provider =
                Some(Arc::new(crate::material_download::HttpMaterialProvider));
        }
        if let Some(store) = recovery {
            owner.enable_recovery(store, Default::default())?;
        }
        Ok(owner)
    }

    /// An offline session whose device owner the caller built, for example one
    /// bound to an in-memory transport in tests.
    pub fn new_with_device(device: crate::device::DeviceOwner) -> anyhow::Result<Self> {
        Self::construct(Controller::new(), None, device, NetworkServices::Enabled)
    }

    pub fn new_with_preferences(path: PathBuf) -> anyhow::Result<Self> {
        Self::new_with_controller(Some(path), Controller::new())
    }

    /// Start an offline session with an explicit font inventory.
    /// Callers can pin font bytes without depending on local font discovery.
    pub fn new_with_fonts(fonts: Arc<crate::text::FontRegistry>) -> anyhow::Result<Self> {
        Self::new_with_controller(None, Controller::with_fonts(fonts))
    }

    fn new_with_controller(path: Option<PathBuf>, controller: Controller) -> anyhow::Result<Self> {
        Self::construct(
            controller,
            path,
            crate::device::DeviceOwner::new(None),
            NetworkServices::Enabled,
        )
    }

    pub fn new_with_dependencies(dependencies: SessionDependencies) -> anyhow::Result<Self> {
        Self::construct(
            Controller::with_fonts(dependencies.fonts),
            None,
            dependencies.device,
            dependencies.network_services,
        )
    }

    /// Authorize only the explicitly supplied material provider. Ambient services
    /// retain their dependency policy; no owner restoration or HTTP fallback occurs.
    pub fn new_with_dependencies_and_material_provider(
        dependencies: SessionDependencies,
        provider: Arc<dyn crate::material_provider::MaterialProvider>,
    ) -> anyhow::Result<Self> {
        let owner = Self::new_with_dependencies(dependencies)?;
        let handle = &owner.client;
        {
            let mut state = handle.state.lock();
            state.library.online_materials = true;
            state.library.material_provider = Some(provider);
        }
        Ok(owner)
    }

    /// Bind Project persistence before admitting any request. The exact backend
    /// remains Session-owned across project activation; errors never fall back.
    pub fn new_with_dependencies_and_project_persistence(
        dependencies: SessionDependencies,
        project_persistence: Arc<dyn crate::io::ProjectPersistence>,
    ) -> anyhow::Result<Self> {
        Self::construct_with_persistence(
            Controller::with_fonts(dependencies.fonts),
            None,
            dependencies.device,
            dependencies.network_services,
            project_persistence,
        )
    }

    fn construct(
        controller: Controller,
        path: Option<PathBuf>,
        device: crate::device::DeviceOwner,
        network_services: NetworkServices,
    ) -> anyhow::Result<Self> {
        Self::construct_with_persistence(
            controller,
            path,
            device,
            network_services,
            Arc::new(crate::io::FilesystemProjectPersistence),
        )
    }

    fn construct_with_persistence(
        controller: Controller,
        path: Option<PathBuf>,
        device: crate::device::DeviceOwner,
        network_services: NetworkServices,
        project_persistence: Arc<dyn crate::io::ProjectPersistence>,
    ) -> anyhow::Result<Self> {
        let saved_json = controller.metadata_for_comparison()?;
        let document_id = random_id()?;
        let keymap = path.as_ref().map(|path| path.with_extension("keymap.json"));
        let preferences = crate::app_preferences::Preferences::load(path).with_keymap(keymap);
        let editor = document::EditorPublisher::new(
            controller.shared_document().clone(),
            preferences.snapshot(),
        );
        let discovery = crate::device_discovery::DiscoveryController::new(device.discovery());
        let discoveries = discovery.subscribe();
        let state = Arc::new(SharedState(Mutex::new(SessionState {
            session_id: random_id()?,
            document: document::DocumentState {
                controller,
                document_id: document_id.clone(),
                revision: 0,
                saved_json,
                save_generation: 0,
                path: None,
                text_edit_pending: None,
                shape_draw_pending: None,
                processing_clipboard: crate::processing_clipboard::ProcessingClipboard::default(),
                projects: Vec::new(),
                project_order: vec![document_id.clone()],
                project_persistence,
                editor,
            },
            job: job::JobState::new(document_id),
            device: connection::DeviceState {
                discovery,
                firmware: firmware::FirmwareCatalogue::default(),
            },
            library: library::LibraryState {
                network_services,
                preferences,
                material_download: MaterialDownloadStatus::default(),
                online_materials: false,
                material_provider: None,
                recovery: None,
            },
            ui: Default::default(),
        })));
        // Releasing the first lock publishes the first editor and job snapshots.
        let (editor, job) = {
            let state = state.lock();
            (
                state.document.editor.subscribe(),
                state.job.publisher.subscribe(),
            )
        };
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .thread_name("session-work")
            .build()?;
        let root = device.root();
        let work = Arc::new(work::Services::new(root, runtime.handle()));
        let commands = Arc::new(command_queue::CommandQueue::new(work::Service::new(
            root.child_token(),
            runtime.handle().clone(),
        )));
        let mut client = SessionHandle {
            state,
            editor,
            job,
            discoveries,
            device: device.client(),
            work: work.clone(),
            commands: Arc::downgrade(&commands),
            commands_completed: commands.subscribe(),
        };
        client.install_marking_retirement_hook();
        commands.start();
        Ok(Self {
            client,
            device,
            runtime: Some(runtime),
            work,
            commands,
            foreground: std::marker::PhantomData,
        })
    }

    /// Startup-only test authority; request arguments cannot grant upload capability.
    pub fn new_with_synthetic_upload(
        capability: SyntheticLoopbackCapability,
    ) -> anyhow::Result<Self> {
        Self::construct(
            Controller::new(),
            None,
            crate::device::DeviceOwner::new_with_synthetic_loopback(None, capability),
            NetworkServices::Enabled,
        )
    }

    /// Application preferences with startup-only exact loopback test authority.
    pub fn new_application_with_synthetic_upload(
        capability: SyntheticLoopbackCapability,
    ) -> anyhow::Result<Self> {
        Self::new_application_inner(Some(capability))
    }
}
impl Drop for SessionOwner {
    fn drop(&mut self) {
        if let Err(unfinished) = self.shutdown(SHUTDOWN_LIMIT) {
            eprintln!("Session shutdown left work running: {unfinished:?}");
        }
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }
}
