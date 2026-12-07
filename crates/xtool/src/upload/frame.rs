//! Pure frame-specific transfer lifecycle over the shared byte-serving core.
use super::*;
use serde::Serialize;

/// Pure frame-transfer policy. An ACK does not prove that motion has stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FramePhase {
    Created,
    Negotiating,
    Serving,
    Transferred,
    Configuring,
    ConfigurationAcknowledgedExecutionUnknown,
    SimulatedWorking,
    AbortingTransfer,
    Stopping,
    /// Stop acknowledged; fresh idle/position readback is still pending.
    ConfirmingStop,
    Terminal,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FrameOutcome {
    CancelledBeforeSend,
    /// Local source/expiry refusal before file opening or a mutating command.
    PreflightRefused,
    TransferAbortedProcessingUnverified,
    StopAcknowledgedExecutionUnverified,
    /// Correlated Stop ACK followed by fresh idle and position reads; no physical-rest claim.
    StopAcknowledgedIdleObserved,
    DeviceNotIdle,
    HomingInterrupted,
    PositionChanged,
    PeerRejected,
    FailedBeforeConfiguration,
    RemoteOutcomeUnknown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FrameEvent {
    Begin,
    NegotiationReply {
        origin: UploadOrigin,
        code: i64,
        packet_size: Option<u64>,
    },
    RangeRequest {
        origin: UploadOrigin,
        offset: u64,
        window_size: u32,
    },
    ChunkWritten {
        origin: UploadOrigin,
    },
    PeerFinish {
        origin: UploadOrigin,
        code: i64,
    },
    Configure,
    /// The configuration command has fully left the local writer.
    ConfigWritten {
        origin: UploadOrigin,
    },
    ConfigReply {
        origin: UploadOrigin,
        code: i64,
    },
    CancelTransfer,
    AbortReply {
        origin: UploadOrigin,
        code: i64,
    },
    /// A single queued Stop is allowed while configuration is still being written.
    Stop,
    StopReply {
        origin: UploadOrigin,
        code: i64,
    },
    Disconnected {
        origin: UploadOrigin,
    },
    SendFailed {
        origin: UploadOrigin,
    },
    Tick,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FrameEffect {
    SendNegotiation {
        origin: UploadOrigin,
        descriptor: NegotiationDescriptor,
    },
    SendChunk {
        origin: UploadOrigin,
        offset: u64,
        length: usize,
    },
    SendFrameConfig {
        origin: UploadOrigin,
    },
    SendTransferAbort {
        origin: UploadOrigin,
    },
    SendProcessingStop {
        origin: UploadOrigin,
    },
    Retire,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct FrameSnapshot {
    pub identity: UploadIdentity,
    pub phase: FramePhase,
    pub outcome: Option<FrameOutcome>,
    pub payload_bytes: usize,
    pub md5: String,
    pub gcode_sha256: String,
    pub plan_sha256: String,
    pub sent_bytes: u64,
    pub covered_bytes: u64,
    pub packet_size: Option<usize>,
    pub requests: u32,
    pub transfer_observed: bool,
    pub config_observed: bool,
    pub stop_requested: bool,
    pub retired: bool,
    pub execution_verified: bool,
    /// The device reported the end of its work while this frame was
    /// configured; the frame was then ended with the ordinary Stop.
    pub device_finished: bool,
    /// The last packets the device sent during this frame, as Mark Area
    /// records them. Shared so per-tick snapshots stay cheap.
    #[serde(serialize_with = "serialize_packets")]
    pub received_packets: Arc<Vec<serde_json::Value>>,
}

fn serialize_packets<S: serde::Serializer>(
    packets: &Arc<Vec<serde_json::Value>>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    packets.as_slice().serialize(serializer)
}

pub struct FrameMachine {
    transfer: TransferMachine,
    snapshot: FrameSnapshot,
    config_origin: Option<UploadOrigin>,
    config_written: bool,
}

impl fmt::Debug for FrameMachine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FrameMachine")
            .field("snapshot", &self.snapshot())
            .finish()
    }
}

pub fn new_frame(
    job: PreparedFrameJob,
    identity: UploadIdentity,
) -> Result<FrameMachine, UploadError> {
    let plan_sha256 = job.plan_sha256().to_owned();
    let gcode_sha256 = job.gcode_sha256().to_owned();
    let transfer = TransferMachine::new(TransferPayload::Frame(job), identity)?;
    debug_assert_eq!(transfer.sha256, gcode_sha256);
    Ok(FrameMachine {
        snapshot: FrameSnapshot {
            identity,
            phase: FramePhase::Created,
            outcome: None,
            payload_bytes: transfer.payload.len(),
            md5: transfer.md5.clone(),
            gcode_sha256,
            plan_sha256,
            sent_bytes: 0,
            covered_bytes: 0,
            packet_size: None,
            requests: 0,
            transfer_observed: false,
            config_observed: false,
            stop_requested: false,
            retired: false,
            execution_verified: false,
            device_finished: false,
            received_packets: Arc::default(),
        },
        transfer,
        config_origin: None,
        config_written: false,
    })
}

impl FrameMachine {
    pub fn snapshot(&self) -> FrameSnapshot {
        let mut snapshot = self.snapshot.clone();
        snapshot.sent_bytes = self.transfer.sent_bytes;
        snapshot.covered_bytes = self.transfer.covered_bytes;
        snapshot.packet_size = self.transfer.packet_size;
        snapshot.requests = self.transfer.requests;
        snapshot
    }

    pub fn chunk_bytes(&self, effect: &FrameEffect) -> Result<&[u8], UploadError> {
        if let FrameEffect::SendChunk {
            origin,
            offset,
            length,
        } = effect
        {
            self.transfer.chunk_bytes_for(*origin, *offset, *length)
        } else {
            Err(UploadError::InvalidChunk)
        }
    }

    fn running(&self) -> bool {
        !self.snapshot.stop_requested
            && matches!(
                self.snapshot.phase,
                FramePhase::ConfigurationAcknowledgedExecutionUnknown
                    | FramePhase::SimulatedWorking
            )
    }

    /// Called only by the admitted simulator pump after an exact task report.
    pub fn observe_simulated_start(&mut self) {
        if self.running() {
            self.snapshot.phase = FramePhase::SimulatedWorking;
        }
    }

    /// The device reported the end of its work. Only a configured frame that
    /// is not already stopping takes it; the caller then requests the
    /// ordinary guarded Stop. Never a completion or rest claim on its own.
    pub fn observe_device_finished(&mut self) {
        if self.running() {
            self.snapshot.device_finished = true;
        }
    }

    pub fn record_packet(&mut self, frame: &[u8]) {
        crate::upload_protocol::record_packet(
            Arc::make_mut(&mut self.snapshot.received_packets),
            frame,
        );
    }

    fn retire(&mut self, outcome: FrameOutcome) -> Option<FrameEffect> {
        self.snapshot.phase = FramePhase::Terminal;
        self.snapshot.outcome = Some(outcome);
        self.snapshot.retired = true;
        self.transfer.clear();
        Some(FrameEffect::Retire)
    }

    fn unknown_or_preconfig_failure(&mut self) -> Option<FrameEffect> {
        let outcome = if self.config_origin.is_some() || self.snapshot.phase == FramePhase::Stopping
        {
            FrameOutcome::RemoteOutcomeUnknown
        } else {
            FrameOutcome::FailedBeforeConfiguration
        };
        self.retire(outcome)
    }

    fn next_chunk(&mut self) -> Option<FrameEffect> {
        match self.transfer.next_chunk() {
            Ok(Some(UploadEffect::SendChunk {
                origin,
                offset,
                length,
            })) => Some(FrameEffect::SendChunk {
                origin,
                offset,
                length,
            }),
            Ok(None) => None,
            Ok(Some(_)) => unreachable!("the shared byte server only emits chunks"),
            Err(()) => self.unknown_or_preconfig_failure(),
        }
    }

    fn finish(&mut self, code: i64) -> Option<FrameEffect> {
        if self.transfer.covered_bytes != self.transfer.payload.len() as u64 {
            self.retire(FrameOutcome::FailedBeforeConfiguration)
        } else if code != 0 {
            self.retire(FrameOutcome::PeerRejected)
        } else {
            self.snapshot.transfer_observed = true;
            self.snapshot.phase = FramePhase::Transferred;
            None
        }
    }

    fn abort(&mut self, now_ms: u64) -> Option<FrameEffect> {
        let origin = self.transfer.origin();
        self.transfer.pending = Some(Pending::Abort(origin.token));
        self.transfer.deadline = now_ms.saturating_add(3000);
        Some(FrameEffect::SendTransferAbort { origin })
    }

    fn stop(&mut self, now_ms: u64) -> Option<FrameEffect> {
        let origin = self.transfer.origin();
        self.transfer.pending = Some(Pending::Stop(origin.token));
        self.transfer.deadline = now_ms.saturating_add(3000);
        self.snapshot.phase = FramePhase::Stopping;
        Some(FrameEffect::SendProcessingStop { origin })
    }

    fn eligible(&self, event: &FrameEvent) -> bool {
        let (origin, token) = match event {
            FrameEvent::NegotiationReply { origin, .. } => (
                *origin,
                match self.transfer.pending {
                    Some(Pending::Negotiation(t)) => Some(t),
                    _ => None,
                },
            ),
            FrameEvent::ChunkWritten { origin } => (
                *origin,
                match self.transfer.pending {
                    Some(Pending::Chunk { token, .. }) => Some(token),
                    _ => None,
                },
            ),
            FrameEvent::ConfigWritten { origin } => (
                *origin,
                if self.config_written {
                    None
                } else {
                    self.config_origin.map(|o| o.token)
                },
            ),
            FrameEvent::ConfigReply { origin, .. } => (
                *origin,
                match self.transfer.pending {
                    Some(Pending::Config(t)) => Some(t),
                    _ => None,
                },
            ),
            FrameEvent::AbortReply { origin, .. } => (
                *origin,
                match self.transfer.pending {
                    Some(Pending::Abort(t)) => Some(t),
                    _ => None,
                },
            ),
            FrameEvent::StopReply { origin, .. } => (
                *origin,
                match self.transfer.pending {
                    Some(Pending::Stop(t)) => Some(t),
                    _ => None,
                },
            ),
            FrameEvent::SendFailed { origin } => (
                *origin,
                self.transfer.pending.map(Pending::token).or_else(|| {
                    if self.config_written {
                        None
                    } else {
                        self.config_origin.map(|config| config.token)
                    }
                }),
            ),
            FrameEvent::RangeRequest { origin, .. }
            | FrameEvent::PeerFinish { origin, .. }
            | FrameEvent::Disconnected { origin } => (*origin, self.transfer.service_token),
            _ => return true,
        };
        origin.identity == self.transfer.identity && token == Some(origin.token)
    }

    pub fn handle(
        &mut self,
        event: FrameEvent,
        now_ms: u64,
    ) -> Result<Option<FrameEffect>, UploadError> {
        if self.snapshot.phase == FramePhase::Terminal || !self.eligible(&event) {
            return Ok(None);
        }
        self.transfer.validate_clock(now_ms)?;
        if matches!(event, FrameEvent::Begin) && self.snapshot.phase != FramePhase::Created
            || matches!(event, FrameEvent::Configure)
                && self.snapshot.phase != FramePhase::Transferred
            || matches!(event, FrameEvent::Stop)
                && !matches!(
                    self.snapshot.phase,
                    FramePhase::Configuring
                        | FramePhase::ConfigurationAcknowledgedExecutionUnknown
                        | FramePhase::SimulatedWorking
                        | FramePhase::Stopping
                )
            || matches!(event, FrameEvent::CancelTransfer)
                && !matches!(
                    self.snapshot.phase,
                    FramePhase::Created
                        | FramePhase::Negotiating
                        | FramePhase::Serving
                        | FramePhase::Transferred
                        | FramePhase::AbortingTransfer
                )
        {
            return Err(UploadError::InvalidTransition);
        }
        self.transfer.last_ms = Some(now_ms);
        if (matches!(
            self.snapshot.phase,
            FramePhase::Negotiating
                | FramePhase::Serving
                | FramePhase::Configuring
                | FramePhase::AbortingTransfer
                | FramePhase::Stopping
        ) || self.snapshot.phase == FramePhase::ConfigurationAcknowledgedExecutionUnknown
            && !self.config_written)
            && now_ms >= self.transfer.deadline
            && !matches!(event, FrameEvent::CancelTransfer | FrameEvent::Stop)
        {
            return Ok(self.unknown_or_preconfig_failure());
        }
        let effect = match event {
            FrameEvent::Begin => {
                let origin = self.transfer.origin();
                self.transfer.service_token = Some(origin.token);
                self.transfer.pending = Some(Pending::Negotiation(origin.token));
                self.transfer.started = Some(now_ms);
                self.transfer.deadline = now_ms.saturating_add(10000);
                self.snapshot.phase = FramePhase::Negotiating;
                Some(FrameEffect::SendNegotiation {
                    origin,
                    descriptor: self.transfer.negotiation_descriptor(),
                })
            }
            FrameEvent::NegotiationReply {
                code, packet_size, ..
            } => {
                if code != 0 {
                    self.retire(FrameOutcome::PeerRejected)
                } else if self.snapshot.phase == FramePhase::AbortingTransfer {
                    self.transfer.pending = None;
                    self.abort(now_ms)
                } else if let Some(size) = packet_size.filter(|&n| n > 0 && n <= usize::MAX as u64)
                {
                    self.transfer.packet_size = Some((size as usize).min(MAX_PAYLOAD_BYTES));
                    self.transfer.pending = None;
                    self.snapshot.phase = FramePhase::Serving;
                    self.transfer.deadline = self.transfer.started.unwrap().saturating_add(60000);
                    None
                } else {
                    self.retire(FrameOutcome::FailedBeforeConfiguration)
                }
            }
            FrameEvent::RangeRequest {
                offset,
                window_size,
                ..
            } => {
                if self.snapshot.phase != FramePhase::Serving
                    || self.transfer.finish_pending.is_some()
                {
                    return Ok(None);
                }
                if self.transfer.queue_range(offset, window_size).is_err() {
                    self.retire(FrameOutcome::FailedBeforeConfiguration)
                } else if self.transfer.pending.is_none() {
                    self.next_chunk()
                } else {
                    None
                }
            }
            FrameEvent::ChunkWritten { .. } => {
                if self.transfer.acknowledge_chunk().is_some() {
                    if self.transfer.current.is_none() && self.transfer.queue.is_empty() {
                        if let Some(code) = self.transfer.finish_pending.take() {
                            self.finish(code)
                        } else {
                            None
                        }
                    } else {
                        self.next_chunk()
                    }
                } else {
                    None
                }
            }
            FrameEvent::PeerFinish { code, .. } => {
                if self.snapshot.phase != FramePhase::Serving {
                    return Ok(None);
                }
                if code != 0 {
                    self.retire(FrameOutcome::PeerRejected)
                } else if self.transfer.current.is_some() || !self.transfer.queue.is_empty() {
                    self.retire(FrameOutcome::FailedBeforeConfiguration)
                } else if self.transfer.pending.is_some() {
                    self.transfer.finish_pending = Some(0);
                    None
                } else {
                    self.finish(code)
                }
            }
            FrameEvent::Configure => {
                debug_assert_eq!(self.transfer.config_intent(), TransferConfigIntent::Frame);
                let origin = self.transfer.origin();
                self.config_origin = Some(origin);
                self.transfer.pending = Some(Pending::Config(origin.token));
                self.transfer.deadline = now_ms.saturating_add(30000);
                self.snapshot.phase = FramePhase::Configuring;
                Some(FrameEffect::SendFrameConfig { origin })
            }
            FrameEvent::ConfigWritten { .. } => {
                if self.config_written {
                    None
                } else {
                    self.config_written = true;
                    if self.snapshot.stop_requested {
                        self.stop(now_ms)
                    } else {
                        None
                    }
                }
            }
            FrameEvent::ConfigReply { code, .. } => {
                if code != 0 {
                    self.retire(FrameOutcome::RemoteOutcomeUnknown)
                } else {
                    self.transfer.pending = None;
                    self.snapshot.config_observed = true;
                    self.snapshot.phase = FramePhase::ConfigurationAcknowledgedExecutionUnknown;
                    if self.snapshot.stop_requested && self.config_written {
                        self.stop(now_ms)
                    } else {
                        None
                    }
                }
            }
            FrameEvent::CancelTransfer => match self.snapshot.phase {
                FramePhase::Created => self.retire(FrameOutcome::CancelledBeforeSend),
                FramePhase::Negotiating => {
                    self.snapshot.phase = FramePhase::AbortingTransfer;
                    self.transfer.deadline = now_ms.saturating_add(3000);
                    None
                }
                FramePhase::Serving | FramePhase::Transferred => {
                    self.transfer.queue.clear();
                    self.transfer.current = None;
                    self.transfer.finish_pending = None;
                    self.snapshot.phase = FramePhase::AbortingTransfer;
                    self.abort(now_ms)
                }
                FramePhase::AbortingTransfer => None,
                _ => return Err(UploadError::InvalidTransition),
            },
            FrameEvent::AbortReply { code, .. } => self.retire(if code == 0 {
                FrameOutcome::TransferAbortedProcessingUnverified
            } else {
                FrameOutcome::RemoteOutcomeUnknown
            }),
            FrameEvent::Stop => match self.snapshot.phase {
                FramePhase::Configuring
                | FramePhase::ConfigurationAcknowledgedExecutionUnknown
                | FramePhase::SimulatedWorking => {
                    if self.snapshot.stop_requested {
                        None
                    } else {
                        self.snapshot.stop_requested = true;
                        if self.config_written {
                            self.stop(now_ms)
                        } else {
                            None
                        }
                    }
                }
                FramePhase::Stopping => None,
                _ => return Err(UploadError::InvalidTransition),
            },
            FrameEvent::StopReply { code, .. } => self.retire(if code == 0 {
                FrameOutcome::StopAcknowledgedExecutionUnverified
            } else {
                FrameOutcome::RemoteOutcomeUnknown
            }),
            FrameEvent::Disconnected { .. } | FrameEvent::SendFailed { .. } => {
                self.unknown_or_preconfig_failure()
            }
            FrameEvent::Tick => None,
        };
        Ok(effect)
    }
}
