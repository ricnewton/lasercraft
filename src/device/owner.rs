//! Explicit construction and terminal ownership of device workers.
use super::*;
use crate::device_error::DeviceError;
use std::time::{Duration, Instant};

/// Owns device worker lifetimes on its construction thread. Cloned clients grant
/// commands, never lifecycle ownership. Keep this owner until every client task
/// has finished. It holds the root cancellation token that its workers and the
/// session built around it derive from. Drop cancels the root and joins worker
/// tails for at most `session::SHUTDOWN_LIMIT`, unless a shutdown already ran.
///
/// ```compile_fail
/// use lasercraft::device::DeviceOwner;
/// let owner = DeviceOwner::new(None);
/// std::thread::spawn(move || drop(owner));
/// ```
/// ```compile_fail
/// use lasercraft::device::DeviceOwner;
/// fn requires_sync<T: Sync>() {}
/// requires_sync::<DeviceOwner>();
/// ```
pub struct DeviceOwner {
    client: DeviceService,
    root: tokio_util::sync::CancellationToken,
    runtime: Arc<owner_work::OwnerWork>,
    foreground: std::marker::PhantomData<std::rc::Rc<()>>,
}
impl DeviceOwner {
    /// The session's root cancellation token; cancelling it closes all admission.
    pub(crate) fn root(&self) -> &tokio_util::sync::CancellationToken {
        &self.root
    }

    pub fn client(&self) -> DeviceService {
        self.client.clone()
    }

    /// Search for devices over `network` instead of UDP.
    pub fn with_discovery(mut self, network: crate::device_discovery::DiscoveryNetwork) -> Self {
        self.client.discovery = network;
        self
    }

    pub(crate) fn discovery(&self) -> crate::device_discovery::DiscoveryNetwork {
        self.client.discovery.clone()
    }

    /// The one device shutdown: cancels the root, closes admission, interrupts
    /// the retained transport and joins every worker (including retirement
    /// hooks and capture publication) for at most `limit`. Returns the final
    /// connection snapshot. Timeout leaves this owner and every unfinished
    /// registration alive for a retry.
    pub fn shutdown(&self, limit: Duration) -> Result<ConnectionSnapshot, DeviceError> {
        self.shutdown_until(Instant::now() + limit)
    }
    pub(crate) fn shutdown_until(
        &self,
        deadline: Instant,
    ) -> Result<ConnectionSnapshot, DeviceError> {
        self.root.cancel();
        self.runtime.close();
        loop {
            let ready = match self.client.try_state() {
                Some(mut state) => {
                    state.closing = true;
                    state.cancel_firmware_worker();
                    #[cfg(test)]
                    if state.planted {
                        state.release_planted();
                    }
                    let interrupt = match DeviceService::disconnect_state(&mut state) {
                        Ok((interrupt, _)) => interrupt,
                        Err(DeviceError::Busy | DeviceError::NotConfigured) => None,
                        Err(error) => return Err(error),
                    };
                    let snapshot = (state.owner.is_none()
                        && state.in_flight.is_none()
                        && !state.firmware_worker_active()
                        && matches!(
                            state.connection.state,
                            ConnectionState::Disconnected
                                | ConnectionState::Failed
                                | ConnectionState::Unconfigured
                        ))
                    .then(|| state.connection.clone());
                    drop(state);
                    if let Some(interrupt) = interrupt {
                        interrupt.cancel();
                    }
                    snapshot
                }
                None => None,
            };
            if let Some(snapshot) = ready {
                self.runtime.wait_until(deadline)?;
                return Ok(snapshot);
            }
            if Instant::now() >= deadline {
                return Err(Refused("shutdown_timeout"));
            }
            std::thread::sleep(
                deadline
                    .saturating_duration_since(Instant::now())
                    .min(Duration::from_millis(10)),
            );
        }
    }
    pub fn new(profile: Option<PrivateIdentityProfile>) -> Self {
        Self::new_with_connector(profile, Arc::new(TcpTlsConnector))
    }

    /// Inject byte transport only; protocol admission and operation authority
    /// remain unchanged for both disconnected reads and retained connections.
    pub fn new_with_connector(
        profile: Option<PrivateIdentityProfile>,
        connector: Arc<dyn ByteStreamConnector>,
    ) -> Self {
        Self::new_with_runtime(
            profile,
            crate::transport::TransportRuntime::system(connector),
        )
    }

    /// Controlled time currently supports connection admission and idle
    /// maintenance only. Disconnected reads explicitly refuse until migrated.
    pub fn new_with_runtime(
        profile: Option<PrivateIdentityProfile>,
        runtime: crate::transport::TransportRuntime,
    ) -> Self {
        let read_connector = runtime.connector.clone();
        let read_time = runtime.time.clone();
        let mut controller = Self::with_operation_runner_and_connector(
            profile,
            Arc::new(move |kind, profile| {
                if !read_time.is_system() {
                    return Err(PublicFailure::internal(
                        "controlled_time_operation_unsupported",
                    ));
                }
                read_operation(kind, profile, read_connector.clone())
            }),
            runtime.connector,
        );
        controller.client.time = runtime.time;
        controller
    }

    pub fn new_with_synthetic_loopback(
        profile: Option<PrivateIdentityProfile>,
        capability: SyntheticLoopbackCapability,
    ) -> Self {
        Self::new_with_connector_and_synthetic_loopback(
            profile,
            Arc::new(TcpTlsConnector),
            capability,
        )
    }

    /// Bind transport and independently supplied synthetic authority at startup.
    /// The capability is still checked against the selected endpoint and pin.
    pub fn new_with_connector_and_synthetic_loopback(
        profile: Option<PrivateIdentityProfile>,
        connector: Arc<dyn ByteStreamConnector>,
        capability: SyntheticLoopbackCapability,
    ) -> Self {
        Self::new_with_runtime_and_synthetic_loopback(
            profile,
            crate::transport::TransportRuntime::system(connector),
            capability,
        )
    }

    /// Bind the exact runtime and existing endpoint/pin-scoped simulator authority.
    /// Controlled time permits only explicitly migrated simulator operations;
    /// this does not authorize vendor motion or physical placement.
    pub fn new_with_runtime_and_synthetic_loopback(
        profile: Option<PrivateIdentityProfile>,
        runtime: crate::transport::TransportRuntime,
        capability: SyntheticLoopbackCapability,
    ) -> Self {
        let mut controller = Self::new_with_runtime(profile, runtime);
        controller.client.synthetic_loopback = Some(capability);
        controller.observe_work();
        controller
    }

    #[cfg(test)]
    pub(super) fn with_operation_runner(
        profile: Option<PrivateIdentityProfile>,
        runner: Arc<Runner>,
    ) -> Self {
        Self::with_operation_runner_and_connector(profile, runner, Arc::new(TcpTlsConnector))
    }

    fn with_operation_runner_and_connector(
        profile: Option<PrivateIdentityProfile>,
        runner: Arc<Runner>,
        connector: Arc<dyn ByteStreamConnector>,
    ) -> Self {
        let configured = profile.is_some();
        let initial_state = if configured {
            IdentityState::Idle
        } else {
            IdentityState::Unconfigured
        };
        let root = tokio_util::sync::CancellationToken::new();
        let runtime = Arc::new(owner_work::OwnerWork::new(root.child_token()));
        let state = State {
            #[cfg(test)]
            planted: false,
            remembered_database: None,
            application_lease: None,
            firmware_storage_error: None,
            identity: IdentitySnapshot {
                configured,
                state: initial_state.clone(),
                attempt_id: None,
                last_success: None,
                last_error: None,
                pending_operation: None,
            },
            settings: DeviceSettingsSnapshot::empty(configured, 0),
            runtime: RuntimeSnapshot {
                configured,
                state: initial_state,
                attempt_id: None,
                last_success: None,
                last_error: None,
                pending_operation: None,
            },
            connection: ConnectionSnapshot {
                configured,
                profile_mode: profile
                    .as_ref()
                    .map_or(ProfileMode::Unconfigured, |p| p.mode),
                state: if configured {
                    ConnectionState::Disconnected
                } else {
                    ConnectionState::Unconfigured
                },
                epoch: 0,
                attempt_id: None,
                connected_at_ms: None,
                last_error: None,
                pending_operation: None,
            },
            runtime_anchor: None,
            retained_runtime: None,
            profile: profile.map(Arc::new),
            network_simulator_selection: None,
            accepted_simulator_firmware: None,
            network_simulator_authority: None,
            generation: 0,
            next_attempt: 0,
            next_owner_token: 0,
            in_flight: None,
            preparation_read_priority: false,
            owner: None,
            retiring_owner: None,
            closing: false,
            upload: None,
            upload_profile_generation: None,
            upload_control: None,
            processing_control: None,
            processing_track: None,
            frame: None,
            frame_control: None,
            attended_frame_permit: None,
            hardware_position: None,
            hardware_position_refused: None,
            hot_pen_calibration: None,
            device_details: None,
            frame_position: FramePositionSnapshot {
                state: FramePositionState::Absent,
                attempt_id: None,
                observation: None,
                last_error: None,
            },
            frame_position_record: None,
            retained_placement_record: None,
            attended_permit: None,
            marking: None,
            marking_control: None,
            vendor_marking: None,
            vendor_marking_control: None,
            automatic_distance: None,
            firmware: None,
        };
        let client = DeviceService {
            publisher: Arc::new(DevicePublisher::new(&state, Arc::downgrade(&runtime))),
            retained_runtime: RetainedRuntime::External(Arc::downgrade(&runtime)),
            state: Arc::new(Mutex::new(state)),
            runner,
            connector,
            time: Arc::new(crate::transport::time::SystemTransportTime),
            synthetic_loopback: None,
            retirement_hook: None,
            discovery: crate::device_discovery::udp_network(),
        };
        let owner = Self {
            client,
            root,
            runtime,
            foreground: std::marker::PhantomData,
        };
        owner.observe_work();
        owner
    }

    /// Worker custody changes the published connection and runtime projection
    /// without the State lock; each change republishes through this client.
    fn observe_work(&self) {
        let notifier = self.client.notifier();
        self.runtime
            .set_observer(Arc::new(move || notifier.notify()));
    }

    #[cfg(test)]
    pub(super) fn with_runner(
        profile: Option<PrivateIdentityProfile>,
        runner: Arc<IdentityRunner>,
    ) -> Self {
        Self::with_operation_runner(
            profile,
            Arc::new(move |kind, profile| {
                assert_eq!(kind, PendingOperation::Identity);
                runner(profile).map(ReadOutcome::Identity)
            }),
        )
    }
}
impl Drop for DeviceOwner {
    fn drop(&mut self) {
        // A cancelled root means a bounded shutdown already ran (for a session,
        // inside the one `SessionOwner` Drop limit); never wait twice.
        if self.root.is_cancelled() {
            return;
        }
        if let Err(error) = self.shutdown_until(Instant::now() + crate::session::SHUTDOWN_LIMIT) {
            eprintln!("Device shutdown left work running: {error}");
        }
    }
}
