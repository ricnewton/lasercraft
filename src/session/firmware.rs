//! Shared firmware catalogue/download state; network work never holds session locks.
use super::*;
use crate::device_error::DeviceError;
use crate::firmware::{Package, VerifiedImage};
use crate::firmware_update::{Binding, Snapshot};

#[derive(Clone, Copy, Debug, Default, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FirmwareCataloguePhase {
    #[default]
    Idle,
    Restoring,
    Checking,
    Available,
    UpToDate,
    Downloading,
    Ready,
    Cancelled,
    Failed,
}
#[derive(Clone, Debug, Default, Serialize)]
pub struct FirmwareCatalogueSnapshot {
    pub phase: FirmwareCataloguePhase,
    pub worker_running: bool,
    pub package: Option<Package>,
    pub downloaded_bytes: u64,
    pub sha256: Option<String>,
    pub error: Option<String>,
    pub cached_package: Option<Package>,
    pub cached_sha256: Option<String>,
    pub cache_error: Option<String>,
}
#[derive(Default)]
pub(super) struct FirmwareCatalogue {
    snapshot: FirmwareCatalogueSnapshot,
    image: Option<Arc<VerifiedImage>>,
    cancel: Option<CancellationToken>,
    cached_image: Option<Arc<VerifiedImage>>,
    storage: Option<PathBuf>,
    #[cfg(test)]
    before_publication: Option<Arc<dyn Fn() + Send + Sync>>,
    #[cfg(test)]
    after_publication: Option<Arc<dyn Fn() + Send + Sync>>,
    #[cfg(test)]
    download_source: Option<Arc<dyn Fn() -> Result<VerifiedImage, String> + Send + Sync>>,
}
impl FirmwareCatalogue {
    fn publish_cached(&mut self, image: Arc<VerifiedImage>) {
        self.snapshot.cached_package = Some(image.package().clone());
        self.snapshot.cached_sha256 = Some(image.sha256().into());
        self.snapshot.cache_error = None;
        self.cached_image = Some(image);
    }
    #[cfg(test)]
    fn begin(&mut self, phase: FirmwareCataloguePhase) -> Result<CancellationToken, ActionError> {
        self.begin_with_cancel(phase, CancellationToken::new())
    }
    fn begin_with_cancel(
        &mut self,
        phase: FirmwareCataloguePhase,
        cancel: CancellationToken,
    ) -> Result<CancellationToken, ActionError> {
        if self.snapshot.worker_running {
            return Err(ActionError::new(
                "firmware_busy",
                "A firmware request is still running",
            ));
        }
        self.image = None;
        self.snapshot.phase = phase;
        self.snapshot.worker_running = true;
        self.snapshot.downloaded_bytes = 0;
        self.snapshot.sha256 = None;
        self.snapshot.error = None;
        self.cancel = Some(cancel.clone());
        Ok(cancel)
    }
    fn finish(
        &mut self,
        result: Result<Option<Arc<VerifiedImage>>, String>,
        phase: FirmwareCataloguePhase,
    ) {
        self.snapshot.worker_running = false;
        if self.cancel.take().is_some_and(|c| c.is_cancelled()) {
            self.snapshot.phase = FirmwareCataloguePhase::Cancelled;
            self.image = None;
            return;
        }
        match result {
            Ok(image) => {
                self.snapshot.phase = phase;
                self.snapshot.sha256 = image.as_ref().map(|i| i.sha256().to_owned());
                self.image = image;
            }
            Err(error) => {
                self.snapshot.phase = FirmwareCataloguePhase::Failed;
                self.snapshot.error = Some(error);
                self.image = None;
            }
        }
    }
}
/// Carries publication state and device service only, never the external owner.
struct FirmwareContext {
    state: Arc<SharedState>,
    device: DeviceService,
}
impl FirmwareContext {
    fn finish_firmware_download(
        &self,
        result: Result<VerifiedImage, String>,
        storage: Option<PathBuf>,
        cancel: CancellationToken,
        expected_epoch: Option<u64>,
    ) {
        // Keep the worker slot while persisting, without holding session or
        // controller locks. Cancellation still gates publication/initiation.
        let saved = match (&result, storage) {
            (Ok(image), Some(path)) if !cancel.is_cancelled() => {
                Some(crate::application_storage::save_firmware(&path, image))
            }
            _ => None,
        };
        let mut state = self.state.lock();
        state.device.firmware.finish(
            result.map(|image| Some(Arc::new(image))),
            FirmwareCataloguePhase::Ready,
        );
        if let Some(image) = state.device.firmware.image.clone() {
            match saved {
                Some(Ok(())) => state.device.firmware.publish_cached(image),
                Some(Err(error)) => {
                    state.device.firmware.snapshot.cache_error = Some(format!(
                        "Firmware is available this session but was not saved for offline use: {error}"
                    ))
                }
                None => (),
            }
        }
        if let Some(epoch) = expected_epoch
            && let Some(image) = state.device.firmware.image.clone()
        {
            // Cancellation and download publication share this lock. Controller
            // admission only tries its own lock and does no network I/O here.
            if let Err(error) = self.device.begin_firmware(image, epoch) {
                state.device.firmware.snapshot.error = Some(format!(
                    "Firmware downloaded, but update was not started: {error}"
                ));
            }
        }
    }

    fn download(
        &self,
        package: &Package,
        cancel: &CancellationToken,
    ) -> Result<VerifiedImage, String> {
        if cancel.is_cancelled() {
            return Err("Firmware request cancelled".into());
        }
        #[cfg(test)]
        {
            let source = self.state.lock().device.firmware.download_source.clone();
            if let Some(source) = source {
                return source();
            }
        }
        crate::firmware::download(package, |done, _| {
            let mut state = self.state.lock();
            if cancel.is_cancelled() {
                return false;
            }
            state.device.firmware.snapshot.downloaded_bytes = done;
            true
        })
    }

    #[cfg(test)]
    fn checkpoint(&self, after: bool) {
        let hook = {
            let state = self.state.lock();
            if after {
                state.device.firmware.after_publication.clone()
            } else {
                state.device.firmware.before_publication.clone()
            }
        };
        if let Some(hook) = hook {
            hook();
        }
    }
    fn run(self, cancel: CancellationToken, work: impl FnOnce(&Self, &CancellationToken)) {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            work(&self, &cancel);
            #[cfg(test)]
            self.checkpoint(true);
        }));
        if let Err(payload) = result {
            let mut state = self.state.lock();
            state.device.firmware.snapshot.worker_running = false;
            state.device.firmware.snapshot.phase = FirmwareCataloguePhase::Failed;
            state.device.firmware.snapshot.error = Some("Firmware service worker panicked".into());
            state.device.firmware.image = None;
            drop(state);
            // The service records the panic and closes its own admission.
            std::panic::resume_unwind(payload);
        }
    }
}

impl SessionHandle {
    fn firmware_context(&self) -> FirmwareContext {
        FirmwareContext {
            state: self.state.clone(),
            device: self.device.clone(),
        }
    }
    fn firmware_closed(&self) -> Result<(), ActionError> {
        if self.work.firmware.is_closed() {
            Err(ActionError::new(
                "session_work_closed",
                "Session work is closed",
            ))
        } else {
            Ok(())
        }
    }
    /// Called under the session lock, which serializes firmware admission.
    fn reserve_firmware_service(
        &self,
        firmware: &mut FirmwareCatalogue,
        phase: FirmwareCataloguePhase,
    ) -> Result<work::Claim, ActionError> {
        self.firmware_closed()?;
        let busy = || ActionError::new("firmware_busy", "A firmware request is still running");
        if self.work.firmware.busy() || firmware.snapshot.worker_running {
            return Err(busy());
        }
        let claim = self
            .work
            .firmware
            .claim()
            .map_err(|refusal| match refusal {
                work::Refusal::Busy => busy(),
                _ => ActionError::new("session_work_closed", "Session work is closed"),
            })?;
        firmware.begin_with_cancel(phase, claim.cancel.clone())?;
        Ok(claim)
    }
    /// The claim lives until the task returns, so the tail stays busy.
    fn spawn_firmware_service(
        &self,
        claim: work::Claim,
        work: impl FnOnce(&FirmwareContext, &CancellationToken) + Send + 'static,
    ) -> Result<(), ActionError> {
        let context = self.firmware_context();
        claim.held_here(false);
        if !self.work.firmware.spawn(move || {
            claim.held_here(true);
            let cancel = claim.cancel.clone();
            context.run(cancel, work);
            drop(claim);
        }) {
            let mut state = self.state.lock();
            if state.device.firmware.cancel.is_some() {
                state.device.firmware.finish(
                    Err("Session work is closed".into()),
                    FirmwareCataloguePhase::Failed,
                );
            }
            return Err(ActionError::new(
                "session_work_closed",
                "Firmware worker could not start",
            ));
        }
        Ok(())
    }

    /// Application startup only; a socket action cannot select a database path.
    pub(super) fn restore_firmware_cache(&self, path: PathBuf) -> anyhow::Result<()> {
        let claim = {
            let mut state = self.state.lock();
            let claim = self
                .reserve_firmware_service(
                    &mut state.device.firmware,
                    FirmwareCataloguePhase::Restoring,
                )
                .map_err(|error| anyhow::Error::msg(error.message))?;
            state.device.firmware.storage = Some(path.clone());
            claim
        };
        self.spawn_firmware_service(claim, move |context, cancel| {
            let result =
                crate::application_storage::load_firmware(&path, |_, _| !cancel.is_cancelled());
            #[cfg(test)]
            context.checkpoint(false);
            let mut state = context.state.lock();
            if !cancel.is_cancelled() {
                match result {
                    Ok(Some(cached)) => {
                        state.device.firmware.publish_cached(Arc::new(cached.image))
                    }
                    Ok(None) => (),
                    Err(error) => {
                        state.device.firmware.snapshot.cache_error = Some(format!(
                            "Previously downloaded firmware could not be restored: {error}"
                        ))
                    }
                }
            }
            state
                .device
                .firmware
                .finish(Ok(None), FirmwareCataloguePhase::Idle);
        })
        .map_err(|error| anyhow::Error::msg(error.message))?;
        Ok(())
    }
    pub fn try_firmware_catalogue_status(&self) -> Option<FirmwareCatalogueSnapshot> {
        self.try_with_state(|s| {
            let mut snapshot = s.device.firmware.snapshot.clone();
            snapshot.worker_running |= self.work.firmware.busy();
            snapshot
        })
    }
    pub fn firmware_catalogue_status(&self) -> FirmwareCatalogueSnapshot {
        let state = self.state();
        let mut snapshot = state.device.firmware.snapshot.clone();
        snapshot.worker_running |= self.work.firmware.busy();
        snapshot
    }
    pub fn firmware_install_supported(&self, expected_epoch: u64) -> bool {
        self.device.firmware_install_supported(expected_epoch)
    }

    pub fn firmware_update_status(&self) -> Option<Snapshot> {
        self.device.firmware_snapshot()
    }
    pub fn check_firmware(&self) -> Result<FirmwareCatalogueSnapshot, ActionError> {
        self.require_network_services()?;
        self.firmware_closed()?;
        let identity = self.device.snapshot().last_success.map(|s| s.identity);
        let machine = self.device.capabilities();
        let installed = identity
            .filter(|identity| {
                identity.machine_type.as_deref() == Some(machine.machine_type)
                    && identity.laser_power == Some(machine.laser_power_w)
            })
            .and_then(|identity| identity.firmware)
            .ok_or_else(|| {
                ActionError::new(
                    "device_identity_required",
                    "Connect to an M1 Ultra 20W and read its installed firmware first",
                )
            })?;
        let claim = {
            let mut state = self
                .state
                .try_lock()
                .ok_or_else(|| ActionError::new("session_busy", "Session is busy"))?;
            let claim = self.reserve_firmware_service(
                &mut state.device.firmware,
                FirmwareCataloguePhase::Checking,
            )?;
            state.device.firmware.snapshot.package = None;
            claim
        };
        self.spawn_firmware_service(claim, move |context, cancel| {
            let result = if cancel.is_cancelled() {
                Err("Firmware request cancelled".into())
            } else {
                crate::firmware::check_latest(&installed)
            };
            #[cfg(test)]
            context.checkpoint(false);
            let mut state = context.state.lock();
            let phase = match result {
                Ok(package) if !cancel.is_cancelled() => {
                    let phase = if package.is_some() {
                        FirmwareCataloguePhase::Available
                    } else {
                        FirmwareCataloguePhase::UpToDate
                    };
                    state.device.firmware.snapshot.package = package;
                    Ok(phase)
                }
                Ok(_) => Ok(FirmwareCataloguePhase::Cancelled),
                Err(e) => Err(e),
            };
            match phase {
                Ok(phase) => state.device.firmware.finish(Ok(None), phase),
                Err(e) => state
                    .device
                    .firmware
                    .finish(Err(e), FirmwareCataloguePhase::Failed),
            }
        })?;
        Ok(self.firmware_catalogue_status())
    }
    pub fn download_firmware(&self) -> Result<FirmwareCatalogueSnapshot, ActionError> {
        self.download_firmware_for_update(None)
    }
    pub fn download_firmware_for_update(
        &self,
        expected_epoch: Option<u64>,
    ) -> Result<FirmwareCatalogueSnapshot, ActionError> {
        self.require_network_services()?;
        self.firmware_closed()?;
        if expected_epoch.is_some_and(|epoch| !self.firmware_install_supported(epoch)) {
            return Err(ActionError::new(
                "firmware_update_unavailable",
                "Firmware installation is not supported for this connection. Use the device manufacturer's application.",
            ));
        }
        let (package, storage, claim) = {
            let mut state = self
                .state
                .try_lock()
                .ok_or_else(|| ActionError::new("session_busy", "Session is busy"))?;
            let package = state
                .device
                .firmware
                .snapshot
                .package
                .clone()
                .ok_or_else(|| {
                    ActionError::new(
                        "firmware_unavailable",
                        "Check for firmware before downloading",
                    )
                })?;
            let claim = self.reserve_firmware_service(
                &mut state.device.firmware,
                FirmwareCataloguePhase::Downloading,
            )?;
            (package, state.device.firmware.storage.clone(), claim)
        };
        self.spawn_firmware_service(claim, move |context, cancel| {
            let result = context.download(&package, cancel);
            #[cfg(test)]
            context.checkpoint(false);
            context.finish_firmware_download(result, storage, cancel.clone(), expected_epoch);
        })?;
        Ok(self.firmware_catalogue_status())
    }
    #[cfg(test)]
    fn finish_firmware_download(
        &self,
        result: Result<VerifiedImage, String>,
        storage: Option<PathBuf>,
        cancel: CancellationToken,
        expected_epoch: Option<u64>,
    ) {
        self.firmware_context()
            .finish_firmware_download(result, storage, cancel, expected_epoch);
    }
    pub fn begin_firmware_update(&self, expected_epoch: u64) -> Result<Snapshot, ActionError> {
        self.firmware_closed()?;
        // Keep admission under the same lock as the shutdown publication fence.
        let state = self
            .state
            .try_lock()
            .ok_or_else(|| ActionError::new("session_busy", "Session is busy"))?;
        let image = {
            self.firmware_closed()?;
            if self.work.firmware.busy() || state.device.firmware.snapshot.worker_running {
                return Err(ActionError::new(
                    "firmware_busy",
                    "A firmware request is still running",
                ));
            }
            state
                .device
                .firmware
                .image
                .clone()
                .or_else(|| {
                    // Never substitute an older cached image for a current offer.
                    state
                        .device
                        .firmware
                        .snapshot
                        .package
                        .is_none()
                        .then(|| state.device.firmware.cached_image.clone())
                        .flatten()
                })
                .ok_or_else(|| {
                    ActionError::new(
                        "firmware_unavailable",
                        "Download and verify firmware before updating",
                    )
                })?
        };
        self.device
            .begin_firmware(image, expected_epoch)
            .map_err(|e| ActionError::new("firmware_refused", e.to_string()))
    }
    pub(super) fn firmware_request(&self, request: &CommandRequest) -> Option<LiveReply> {
        if !matches!(
            request.command,
            Command::FirmwareStatus(_)
                | Command::FirmwareCheck(_)
                | Command::FirmwareDownload(_)
                | Command::FirmwareUpdate(_)
                | Command::FirmwareDownloadAndUpdate(_)
                | Command::FirmwareCancel(_)
                | Command::FirmwareProbe(_)
                | Command::FirmwareAcceptIdentity(_)
        ) {
            return None;
        }
        let result = (|| -> Result<Value, ActionError> {
            let invalid = || ActionError::new("invalid_arguments", "Invalid firmware arguments");
            if request.discard_document_id.is_some()
                || request.expected_document_id.is_some()
                || request.expected_revision.is_some()
            {
                return Err(invalid());
            }
            match &request.command {
                Command::FirmwareStatus(_) => Ok(
                    json!({"catalogue":self.firmware_catalogue_status(),"update":self.firmware_update_status(),"installation_supported":self.firmware_install_supported(self.device_connection_snapshot().epoch)}),
                ),
                Command::FirmwareCheck(_) => Ok(json!(self.check_firmware()?)),
                Command::FirmwareDownload(_) => Ok(json!(self.download_firmware()?)),
                Command::FirmwareDownloadAndUpdate(args) => Ok(json!(
                    self.download_firmware_for_update(Some(args.expected_connection_epoch))?
                )),
                Command::FirmwareUpdate(args) => Ok(json!(
                    self.begin_firmware_update(args.expected_connection_epoch)?
                )),
                Command::FirmwareCancel(_) => {
                    let cancelled_download = {
                        let mut state = self.state();
                        if let Some(cancel) = &state.device.firmware.cancel {
                            cancel.cancel();
                            state.device.firmware.snapshot.phase =
                                FirmwareCataloguePhase::Cancelled;
                            true
                        } else {
                            // A published result can still have an owned thread tail.
                            self.work.firmware.cancel_claim()
                        }
                    };
                    // A catalogue request may overlap an owned update. Cancel both;
                    // never let the download hide an outstanding device operation.
                    match self.device.cancel_firmware() {
                        Ok(update) => Ok(
                            json!({"catalogue":self.firmware_catalogue_status(),"update":update}),
                        ),
                        Err(DeviceError::FirmwareAttemptMissing) if cancelled_download => {
                            Ok(json!({"catalogue":self.firmware_catalogue_status(),"update":null}))
                        }
                        Err(error) => Err(ActionError::new("firmware_refused", error.to_string())),
                    }
                }
                Command::FirmwareProbe(a) | Command::FirmwareAcceptIdentity(a) => {
                    let binding = Binding {
                        attempt_id: a.attempt_id,
                        profile_generation: a.profile_generation,
                        owner_token: a.owner_token,
                        connection_epoch: a.connection_epoch,
                    };
                    let result = if matches!(request.command, Command::FirmwareProbe(_)) {
                        self.device.probe_firmware(binding)
                    } else {
                        self.device.accept_firmware_identity(binding)
                    };
                    result
                        .map(|s| json!(s))
                        .map_err(|e| ActionError::new("firmware_refused", e.to_string()))
                }
                _ => Err(invalid()),
            }
        })();
        Some(automation::live_reply(result, self.metadata()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use md5::{Digest, Md5};

    fn image() -> Arc<VerifiedImage> {
        let mut package = crate::firmware::parse_latest(include_bytes!(
            "../../tests/fixtures/evidence/firmware-research-20261021/latest-response.json"
        ))
        .unwrap()
        .unwrap();
        let bytes = b"verified firmware test payload";
        package.size = bytes.len() as u64;
        package.md5 = format!("{:x}", Md5::digest(bytes));
        Arc::new(crate::firmware::verify_reader(&package, &bytes[..], |_, _| true).unwrap())
    }

    fn cache_path() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/firmware-session-tests")
            .join(format!(
                "{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ))
            .join("library.sqlite3")
    }
    fn wait_for_worker(handle: &SessionHandle) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while handle.firmware_catalogue_status().worker_running {
            assert!(
                std::time::Instant::now() < deadline,
                "firmware worker timeout"
            );
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }

    fn service_handle() -> SessionOwner {
        SessionOwner::new_with_fonts(Arc::new(
            crate::text::FontRegistry::from_faces(vec![crate::text::FontFaceInput {
                bytes: include_bytes!("../../crates/model/assets/fonts/Lato-Regular.ttf").to_vec(),
                face_index: 0,
            }])
            .unwrap(),
        ))
        .unwrap()
    }

    #[test]
    fn firmware_service_cancelled_download_never_publishes_ready() {
        let handle_owner = service_handle();
        let handle = handle_owner.client();
        let payload = image();
        {
            let mut state = handle.state.lock();
            state.device.firmware.snapshot.package = Some(payload.package().clone());
            state.device.firmware.download_source =
                Some(Arc::new(|| Ok(Arc::try_unwrap(image()).unwrap())));
        }
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let release_rx = Mutex::new(release_rx);
        handle.state.lock().device.firmware.before_publication = Some(Arc::new(move || {
            entered_tx.send(()).unwrap();
            release_rx
                .lock()
                .recv_timeout(Duration::from_secs(5))
                .unwrap();
        }));
        handle.download_firmware().unwrap();
        entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        let reply = handle.request(CommandRequest {
            command: crate::command::Command::parse("firmware_cancel", json!({})).unwrap(),
            expected_document_id: None,
            expected_revision: None,
            discard_document_id: None,
        });
        release_tx.send(()).unwrap();
        handle.work.firmware.join().unwrap();
        assert!(reply.ok, "{reply:?}");
        assert_eq!(
            handle.firmware_catalogue_status().phase,
            FirmwareCataloguePhase::Cancelled
        );
        assert!(handle.state.lock().device.firmware.image.is_none());
        assert!(handle.firmware_update_status().is_none());
        handle.state.lock().device.firmware.before_publication = None;
        handle.download_firmware().unwrap();
        handle.work.firmware.join().unwrap();
        assert_eq!(
            handle.firmware_catalogue_status().phase,
            FirmwareCataloguePhase::Ready
        );
    }

    #[test]
    fn firmware_service_disabled_network_never_calls_injected_provider() {
        let handle_owner = service_handle();
        let handle = handle_owner.client();
        {
            let mut state = handle.state.lock();
            state.library.network_services = NetworkServices::Disabled;
            state.device.firmware.snapshot.package = Some(image().package().clone());
            state.device.firmware.download_source =
                Some(Arc::new(|| panic!("disabled provider called")));
        }
        assert!(handle.download_firmware().is_err());
        assert!(handle.check_firmware().is_err());
        assert!(!handle.work.firmware.busy());
        handle_owner
            .shutdown(crate::session::SHUTDOWN_LIMIT)
            .unwrap();
    }

    #[test]
    fn firmware_service_panic_is_joined_and_fail_stops_public_admission() {
        let handle_owner = service_handle();
        let handle = handle_owner.client();
        handle.state.lock().device.firmware.before_publication =
            Some(Arc::new(|| panic!("injected publication panic")));
        handle.restore_firmware_cache(cache_path()).unwrap();
        assert_eq!(
            handle.work.firmware.join(),
            Err(SessionWorkError::WorkerPanicked)
        );
        assert_eq!(
            handle.firmware_catalogue_status().phase,
            FirmwareCataloguePhase::Failed
        );
        assert!(!handle.firmware_catalogue_status().worker_running);
        assert_eq!(
            handle.begin_firmware_update(0).unwrap_err().code,
            "session_work_closed"
        );
        assert_eq!(
            handle_owner.shutdown(crate::session::SHUTDOWN_LIMIT),
            Err(crate::session::ShutdownIncomplete {
                session_work: Some(SessionWorkError::WorkerPanicked),
                device: None,
            })
        );
    }

    #[test]
    fn firmware_service_tail_stays_busy_then_next_restore_recovers() {
        let handle_owner = service_handle();
        let handle = handle_owner.client();
        let path = cache_path();
        crate::application_storage::save_firmware(&path, &image()).unwrap();
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let release_rx = Mutex::new(release_rx);
        handle.state.lock().device.firmware.after_publication = Some(Arc::new(move || {
            entered_tx.send(()).unwrap();
            release_rx
                .lock()
                .recv_timeout(Duration::from_secs(5))
                .unwrap();
        }));
        handle.restore_firmware_cache(path.clone()).unwrap();
        entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(handle.firmware_catalogue_status().worker_running);
        assert!(!handle.state.lock().device.firmware.snapshot.worker_running);
        assert!(handle.restore_firmware_cache(path.clone()).is_err());
        assert_eq!(
            handle.begin_firmware_update(0).unwrap_err().code,
            "firmware_busy"
        );
        let reply = handle.request(CommandRequest {
            command: crate::command::Command::parse("firmware_cancel", json!({})).unwrap(),
            expected_document_id: None,
            expected_revision: None,
            discard_document_id: None,
        });
        assert!(reply.ok, "{reply:?}");
        assert_eq!(
            handle.firmware_catalogue_status().phase,
            FirmwareCataloguePhase::Idle
        );
        assert!(handle.firmware_catalogue_status().worker_running);
        handle.state.lock().device.firmware.after_publication = None;
        release_tx.send(()).unwrap();
        handle.work.firmware.join().unwrap();
        handle.restore_firmware_cache(path).unwrap();
        handle.work.firmware.join().unwrap();
        assert!(handle.firmware_catalogue_status().cached_package.is_some());
        assert!(!handle.firmware_catalogue_status().worker_running);
    }

    #[test]
    fn firmware_service_shutdown_waits_and_suppresses_late_restore_publication() {
        let path = cache_path();
        crate::application_storage::save_firmware(&path, &image()).unwrap();
        let handle_owner = crate::session::SessionOwner::new_with_fonts(Arc::new(
            crate::text::FontRegistry::from_faces(vec![crate::text::FontFaceInput {
                bytes: include_bytes!("../../crates/model/assets/fonts/Lato-Regular.ttf").to_vec(),
                face_index: 0,
            }])
            .unwrap(),
        ))
        .unwrap();
        let handle = handle_owner.client();
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let release_rx = std::sync::Mutex::new(release_rx);
        handle.state.lock().device.firmware.before_publication = Some(Arc::new(move || {
            entered_tx.send(()).unwrap();
            release_rx
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(5))
                .unwrap();
        }));
        handle.restore_firmware_cache(path).unwrap();
        entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        let released = Arc::new(AtomicBool::new(false));
        let releasing = released.clone();
        let thread = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(30));
            releasing.store(true, Ordering::Release);
            release_tx.send(()).unwrap();
        });
        handle_owner
            .shutdown(crate::session::SHUTDOWN_LIMIT)
            .unwrap();
        let waited = released.load(Ordering::Acquire);
        thread.join().unwrap();
        wait_for_worker(&handle);
        let status = handle.firmware_catalogue_status();
        eprintln!(
            "late restore after shutdown: phase={:?}, cached={}",
            status.phase,
            status.cached_package.is_some()
        );
        assert!(
            waited,
            "shutdown returned before detached service completion"
        );
        assert_eq!(status.phase, FirmwareCataloguePhase::Cancelled);
        assert!(status.cached_package.is_none());
    }

    #[test]
    fn downloaded_cache_restores_without_authority_and_survives_failed_checks() {
        let path = cache_path();
        let first_owner = crate::session::SessionOwner::new().unwrap();
        let first = first_owner.client();
        let cancel = first
            .state
            .lock()
            .device
            .firmware
            .begin(FirmwareCataloguePhase::Downloading)
            .unwrap();
        first.finish_firmware_download(
            Ok(Arc::try_unwrap(image()).unwrap()),
            Some(path.clone()),
            cancel,
            None,
        );
        assert!(first.firmware_catalogue_status().cached_package.is_some());
        drop(first);
        drop(first_owner);
        let restarted_owner = crate::session::SessionOwner::new().unwrap();
        let restarted = restarted_owner.client();
        let before = restarted.json().unwrap();
        restarted.restore_firmware_cache(path.clone()).unwrap();
        wait_for_worker(&restarted);
        let status = restarted.firmware_catalogue_status();
        assert!(status.package.is_none(), "cache is not a latest offer");
        assert!(status.sha256.is_none());
        assert_eq!(status.cached_sha256.as_deref(), Some(image().sha256()));
        assert!(restarted.firmware_update_status().is_none());
        assert_eq!(restarted.json().unwrap(), before);
        // Cached availability must still reach the controller's connection guard.
        assert_eq!(
            restarted.begin_firmware_update(999).unwrap_err().code,
            "firmware_refused"
        );
        {
            let mut state = restarted.state.lock();
            state
                .device
                .firmware
                .begin(FirmwareCataloguePhase::Checking)
                .unwrap();
            state
                .device
                .firmware
                .finish(Err("offline".into()), FirmwareCataloguePhase::Failed);
        }
        assert!(
            restarted
                .firmware_catalogue_status()
                .cached_package
                .is_some()
        );
        assert_eq!(
            restarted.begin_firmware_update(999).unwrap_err().code,
            "firmware_refused"
        );
        restarted.state.lock().device.firmware.snapshot.package = Some(image().package().clone());
        assert_eq!(
            restarted.begin_firmware_update(999).unwrap_err().code,
            "firmware_unavailable",
            "a current offer must not silently use cached bytes"
        );
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn cancelled_restore_keeps_worker_slot_and_publishes_no_cached_image() {
        let path = cache_path();
        crate::application_storage::save_firmware(&path, &image()).unwrap();
        let connection = rusqlite::Connection::open(&path).unwrap();
        connection.execute_batch("BEGIN EXCLUSIVE").unwrap();
        let handle_owner = crate::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        handle.restore_firmware_cache(path.clone()).unwrap();
        assert!(handle.action("firmware_cancel", json!({}), false).ok);
        assert_eq!(
            handle.begin_firmware_update(1).unwrap_err().code,
            "firmware_busy"
        );
        assert!(
            handle
                .state
                .lock()
                .device
                .firmware
                .begin(FirmwareCataloguePhase::Checking)
                .is_err()
        );
        connection.execute_batch("COMMIT").unwrap();
        wait_for_worker(&handle);
        let status = handle.firmware_catalogue_status();
        assert_eq!(status.phase, FirmwareCataloguePhase::Cancelled);
        assert!(status.cached_package.is_none());
        assert!(handle.firmware_update_status().is_none());
        drop(connection);
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn save_failure_keeps_session_image_and_cancelled_download_cannot_start_update() {
        let path = cache_path();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"not sqlite").unwrap();
        let handle_owner = crate::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        let cancel = handle
            .state
            .lock()
            .device
            .firmware
            .begin(FirmwareCataloguePhase::Downloading)
            .unwrap();
        handle.finish_firmware_download(
            Ok(Arc::try_unwrap(image()).unwrap()),
            Some(path.clone()),
            cancel,
            None,
        );
        let status = handle.firmware_catalogue_status();
        assert_eq!(status.phase, FirmwareCataloguePhase::Ready);
        assert!(status.sha256.is_some());
        assert!(status.cache_error.unwrap().contains("not saved"));
        let cancel = handle
            .state
            .lock()
            .device
            .firmware
            .begin(FirmwareCataloguePhase::Downloading)
            .unwrap();
        cancel.cancel();
        handle.finish_firmware_download(
            Ok(Arc::try_unwrap(image()).unwrap()),
            Some(path.clone()),
            cancel,
            Some(1),
        );
        let status = handle.firmware_catalogue_status();
        assert_eq!(status.phase, FirmwareCataloguePhase::Cancelled);
        assert!(status.sha256.is_none());
        assert!(status.cached_package.is_none());
        assert!(handle.firmware_update_status().is_none());
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn cancelled_network_worker_keeps_slot_and_cannot_publish_image() {
        let mut catalogue = FirmwareCatalogue::default();
        let cancel = catalogue
            .begin(FirmwareCataloguePhase::Downloading)
            .unwrap();
        cancel.cancel();
        assert!(catalogue.begin(FirmwareCataloguePhase::Checking).is_err());
        catalogue.finish(Ok(Some(image())), FirmwareCataloguePhase::Ready);
        assert_eq!(catalogue.snapshot.phase, FirmwareCataloguePhase::Cancelled);
        assert!(!catalogue.snapshot.worker_running);
        assert!(catalogue.image.is_none());
        assert!(catalogue.snapshot.sha256.is_none());
        assert!(catalogue.begin(FirmwareCataloguePhase::Checking).is_ok());
    }

    #[test]
    fn failed_download_does_not_retain_previous_verified_image() {
        let mut catalogue = FirmwareCatalogue::default();
        catalogue
            .begin(FirmwareCataloguePhase::Downloading)
            .unwrap();
        catalogue.finish(Ok(Some(image())), FirmwareCataloguePhase::Ready);
        assert!(catalogue.image.is_some());
        assert!(catalogue.snapshot.sha256.is_some());
        catalogue
            .begin(FirmwareCataloguePhase::Downloading)
            .unwrap();
        assert!(catalogue.image.is_none());
        catalogue.finish(Err("digest mismatch".into()), FirmwareCataloguePhase::Ready);
        assert_eq!(catalogue.snapshot.phase, FirmwareCataloguePhase::Failed);
        assert!(catalogue.image.is_none());
        assert!(catalogue.snapshot.sha256.is_none());
    }

    #[test]
    fn firmware_requests_reject_unguarded_or_extra_arguments_without_document_changes() {
        let handle_owner = crate::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        let before = handle.json().unwrap();
        for (action, arguments) in [
            ("firmware_status", json!({"extra":true})),
            ("firmware_check", json!({"url":"https://example.com"})),
            ("firmware_download", json!({"path":"package.img"})),
            ("firmware_update", json!({})),
            ("firmware_download_and_update", json!({})),
            (
                "firmware_download_and_update",
                json!({"expected_connection_epoch":1,"url":"https://example.com"}),
            ),
            (
                "firmware_update",
                json!({"expected_connection_epoch":1,"force":true}),
            ),
            ("firmware_probe", json!({"attempt_id":1})),
            (
                "firmware_accept_identity",
                json!({"attempt_id":1,"profile_generation":1,"owner_token":1,"connection_epoch":1,"force":true}),
            ),
        ] {
            let reply = handle.action(action, arguments, false);
            assert!(!reply.ok, "{action}");
            assert_eq!(reply.code.as_deref(), Some("invalid_arguments"));
        }
        assert!(!handle.action("firmware_status", json!({}), true).ok);
        assert!(handle.action("firmware_status", json!({}), false).ok);
        assert!(
            !handle
                .action(
                    "firmware_update",
                    json!({"expected_connection_epoch":1}),
                    false
                )
                .ok
        );
        assert_eq!(handle.json().unwrap(), before);
    }

    #[test]
    fn passive_catalogue_snapshot_never_waits_for_session_lock() {
        let handle_owner = crate::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        let _guard = handle.state.lock();
        assert!(handle.try_firmware_catalogue_status().is_none());
    }
}
