//! Headless presentation state for offline framing review and retained controls.
//! This module grants no permission to arm or begin a physical frame.
use lasercraft_xtool::{
    device_snapshot::{ConnectionSnapshot, ConnectionState},
    frame_attempt::{
        FrameAttemptSnapshot, FrameAttemptStage, FrameCandidateProgram, FrameCandidateSummary,
    },
    frame_position::{FramePositionSnapshot, FramePositionState, FramePositionSummary},
    upload::{FrameOutcome, FramePhase},
};

pub fn valid_program(program: &FrameCandidateProgram) -> bool {
    use sha2::{Digest, Sha256};
    !program.gcode.is_empty()
        && program.gcode.len() <= 16 * 1024
        && program.gcode.len() == program.candidate.gcode_bytes
        && format!("{:x}", Sha256::digest(program.gcode.as_bytes()))
            == program.candidate.gcode_sha256
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrepareTicket {
    generation: u64,
    document_id: String,
    revision: u64,
    selected_ids: Vec<u64>,
    observation_id: String,
    parsed_response_sha256: String,
    epoch: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameControlKind {
    Stop,
    CancelTransfer,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrimaryAction {
    ReadPosition,
    Prepare,
    ConfigureFrame,
    Stop,
    CancelTransfer,
    /// The machine needs homing before it can frame.
    Home,
    None,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FramePresentation {
    pub title: &'static str,
    pub guidance: &'static str,
    pub action: PrimaryAction,
    pub action_enabled: bool,
    pub can_back: bool,
    pub button_guidance: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameControlTicket {
    pub kind: FrameControlKind,
    pub attempt_id: u64,
    pub connection_epoch: u64,
}

pub struct FrameUi {
    pub speed_mm_s: u16,
    pub region_mode: lasercraft_plan::framing::FrameRegionMode,
    pub region_gap_mm: f64,
    pub region_change_pending: bool,
    pub connection: Option<ConnectionSnapshot>,
    pub observed_position: Option<FramePositionSnapshot>,
    pub candidate: Option<FrameCandidateSummary>,
    pub program: Option<String>,
    pub attempt: Option<FrameAttemptSnapshot>,
    pub pending_prepare: Option<PrepareTicket>,
    pub pending_control: Option<FrameControlTicket>,
    pub message: String,
    pub position_read_pending: bool,
    generation: u64,
    dismissed_attempt: Option<(u64, u64)>,
}

impl Default for FrameUi {
    fn default() -> Self {
        Self {
            speed_mm_s: 80,
            // Studio frames one rectangle around everything that will be output.
            region_mode: lasercraft_plan::framing::FrameRegionMode::OneFrame,
            region_gap_mm: lasercraft_plan::framing::DEFAULT_FRAME_REGION_GAP_MM,
            region_change_pending: false,
            connection: None,
            observed_position: None,
            candidate: None,
            program: None,
            attempt: None,
            pending_prepare: None,
            pending_control: None,
            message: String::new(),
            position_read_pending: false,
            generation: 0,
            dismissed_attempt: None,
        }
    }
}

impl FrameUi {
    /// Presentation only: capabilities remain authoritative in the existing
    /// guarded actions. No acknowledgment is promoted into physical readiness.
    #[allow(clippy::too_many_arguments)] // Mirrors the guarded document/connection inputs.
    pub fn presentation(
        &self,
        document_id: &str,
        revision: u64,
        leaf_ids: &[u64],
        epoch: u64,
        synthetic: bool,
        submission_pending: bool,
    ) -> FramePresentation {
        let view = |title, guidance, action, action_enabled, can_back, button_guidance| {
            FramePresentation {
                title,
                guidance,
                action,
                action_enabled,
                can_back,
                button_guidance,
            }
        };
        if submission_pending
            || self.region_change_pending
            || self.position_read_pending
            || self.pending_prepare.is_some()
            || self.pending_control.is_some()
        {
            let guidance = if self.pending_control.is_some() {
                "Waiting for the machine to answer. Check the machine itself to see whether the head has stopped."
            } else if self.position_read_pending {
                "Reading the current head position."
            } else if self.region_change_pending {
                "Updating the frame area. Start is off until the old frame is cleared."
            } else if self.pending_prepare.is_some() {
                "Preparing the frame outline with the laser off."
            } else {
                "Sending the frame to the machine."
            };
            return view(
                "Framing",
                guidance,
                PrimaryAction::None,
                false,
                false,
                false,
            );
        }
        if let Some(attempt) = &self.attempt {
            let outcome = attempt
                .progress
                .as_ref()
                .and_then(|progress| progress.outcome);
            if attempt.stage == FrameAttemptStage::Terminal {
                let guidance = match outcome {
                    Some(FrameOutcome::StopAcknowledgedIdleObserved) if self.device_finished() => {
                        "Framing finished. Getting ready to frame again."
                    }
                    Some(FrameOutcome::DeviceNotIdle) => {
                        "Device is busy. No frame was sent; wait for it to become idle."
                    }
                    Some(FrameOutcome::HomingInterrupted) => {
                        return view(
                            "Framing",
                            "The laser needs homing before it can frame. No frame was sent. Home it, then frame again.",
                            PrimaryAction::Home,
                            true,
                            true,
                            false,
                        );
                    }
                    Some(FrameOutcome::PreflightRefused) => {
                        "The prepared frame is no longer current. No frame was sent; go back and prepare again."
                    }
                    Some(FrameOutcome::PositionChanged) => {
                        "The head position changed. No frame was sent; read the position and prepare again."
                    }
                    Some(FrameOutcome::StopAcknowledgedIdleObserved) => {
                        "Stopped. The machine is idle and ready for the next action."
                    }
                    Some(FrameOutcome::StopAcknowledgedExecutionUnverified) => {
                        "Stop sent. Check the machine to make sure the head has stopped."
                    }
                    Some(FrameOutcome::TransferAbortedProcessingUnverified) => {
                        "Sending cancelled. Check the machine before you continue."
                    }
                    Some(FrameOutcome::RemoteOutcomeUnknown) => {
                        "Lasercraft can't tell how the frame ended. Check the machine before you continue."
                    }
                    Some(FrameOutcome::FailedBeforeConfiguration) => {
                        "The frame could not start. Check the connection, then try again."
                    }
                    Some(FrameOutcome::CancelledBeforeSend) => {
                        "The frame was cancelled before anything was sent."
                    }
                    Some(FrameOutcome::PeerRejected) => "The machine refused the frame.",
                    None if attempt.error.is_some() => {
                        "The frame failed. Check the machine before you continue."
                    }
                    None => "The frame ended. Check the machine before you continue.",
                };
                return view("Framing", guidance, PrimaryAction::None, false, true, false);
            }
            let bound = self.connection.as_ref().is_some_and(|connection| {
                connection.state == ConnectionState::Connected && connection.epoch == epoch
            }) && attempt.connection_epoch == epoch
                && attempt.candidate.connection_epoch == epoch
                && attempt.candidate.document_id == document_id
                && attempt.candidate.revision == revision
                && attempt.candidate.selected_ids == leaf_ids
                && attempt.candidate.power == 0
                && attempt.candidate.cycle_count == 1;
            if !bound {
                let action = if self.can_stop(epoch) {
                    PrimaryAction::Stop
                } else if self.can_cancel_transfer(epoch) {
                    PrimaryAction::CancelTransfer
                } else {
                    PrimaryAction::None
                };
                return view(
                    "Framing",
                    "The design or connection changed while framing. Check the machine before you continue.",
                    action,
                    action != PrimaryAction::None,
                    false,
                    false,
                );
            }
            if self.device_finishing() {
                return view(
                    "Framing",
                    "Framing finished. Getting ready to frame again.",
                    PrimaryAction::None,
                    false,
                    false,
                    false,
                );
            }
            if attempt
                .progress
                .as_ref()
                .is_some_and(|progress| progress.phase == FramePhase::ConfirmingStop)
            {
                return view(
                    "Framing",
                    "Stop sent; checking that the machine is idle…",
                    PrimaryAction::None,
                    false,
                    false,
                    false,
                );
            }
            if outcome.is_some() {
                return view(
                    "Framing",
                    "The frame has ended. Waiting for the machine to settle.",
                    PrimaryAction::None,
                    false,
                    false,
                    false,
                );
            }
            let acknowledged = attempt.progress.as_ref().is_some_and(|progress| {
                progress.identity.attempt == attempt.attempt_id
                    && progress.identity.connection_epoch == epoch
                    && progress.phase == FramePhase::ConfigurationAcknowledgedExecutionUnknown
                    && progress.config_observed
                    && progress.gcode_sha256 == attempt.candidate.gcode_sha256
                    && progress.plan_sha256 == attempt.candidate.plan_sha256
            });
            if synthetic
                && attempt
                    .progress
                    .as_ref()
                    .is_some_and(|p| p.phase == FramePhase::SimulatedWorking)
            {
                return view(
                    "Framing",
                    "Tracing the design boundary.",
                    PrimaryAction::Stop,
                    self.can_stop(epoch),
                    false,
                    false,
                );
            }
            if acknowledged {
                let guidance = "Press the device’s physical Start button once to trace the design boundary. Framing stops by itself when the outline is done, or press Stop.";
                return view(
                    "Ready to frame",
                    guidance,
                    PrimaryAction::Stop,
                    self.can_stop(epoch),
                    false,
                    true,
                );
            }
            if self.can_stop(epoch) {
                return view(
                    "Framing",
                    "Setting up the frame on the machine.",
                    PrimaryAction::Stop,
                    true,
                    false,
                    false,
                );
            }
            if self.can_cancel_transfer(epoch) {
                return view(
                    "Framing",
                    "Sending the frame (laser off) to the machine.",
                    PrimaryAction::CancelTransfer,
                    true,
                    false,
                    false,
                );
            }
            return view(
                "Framing",
                "Waiting for the frame to finish. Check the machine if nothing happens.",
                PrimaryAction::None,
                false,
                false,
                false,
            );
        }
        if self.connection.as_ref().is_some_and(|connection| {
            connection.pending_operation
                == Some(lasercraft_xtool::device_snapshot::PendingOperation::Frame)
        }) {
            return view(
                "Framing",
                "Waiting for the frame status from the machine.",
                PrimaryAction::None,
                false,
                false,
                false,
            );
        }
        // The app reads the machine's position and status in the background
        // every half second. Those short reads must not flash this view to
        // "not idle"; the guarded actions wait for them to finish.
        let connected_idle = self.connection.as_ref().is_some_and(|connection| {
            use lasercraft_xtool::device_snapshot::PendingOperation;
            connection.state == ConnectionState::Connected
                && connection.epoch == epoch
                && connection.pending_operation.is_none_or(|operation| {
                    matches!(
                        operation,
                        PendingOperation::Identity
                            | PendingOperation::Runtime
                            | PendingOperation::Settings
                            | PendingOperation::FramePosition
                            | PendingOperation::HardwarePosition
                    )
                })
        });
        if document_id.is_empty() || leaf_ids.is_empty() {
            return view(
                "Framing",
                "Add vector artwork before framing.",
                PrimaryAction::None,
                false,
                true,
                false,
            );
        }
        if !connected_idle {
            return view(
                "Framing",
                "Connect to the machine and wait until it is idle before reading the head position.",
                PrimaryAction::ReadPosition,
                false,
                true,
                false,
            );
        }
        if self.current_position(epoch).is_none() {
            let guidance = if self
                .observed_position
                .as_ref()
                .and_then(|position| position.last_error.as_ref())
                .is_some_and(|error| error.kind == "position_out_of_bed")
            {
                "The head is outside the supported working area. Move it inside the bed, then read its position again. The connection is still available."
            } else if self
                .observed_position
                .as_ref()
                .and_then(|position| position.last_error.as_ref())
                .is_some_and(|error| error.phase == "frame_position")
            {
                "The machine's position reading can't be used for framing. Read the position again. The connection is still available."
            } else if self
                .observed_position
                .as_ref()
                .is_some_and(|position| position.last_error.is_some())
            {
                "The head position could not be read. Check the connection, then read again."
            } else {
                "Read the current head position before preparing the entire design."
            };
            return view(
                "Framing",
                guidance,
                PrimaryAction::ReadPosition,
                true,
                true,
                false,
            );
        }
        if self.program.is_some() && self.can_review(document_id, revision, leaf_ids, epoch) {
            return view(
                "Framing",
                "The frame for the whole design is ready (laser off). Press Start framing to send it to the machine.",
                PrimaryAction::ConfigureFrame,
                true,
                true,
                false,
            );
        }
        view(
            "Framing",
            "Prepare a frame (laser off) around the whole design.",
            PrimaryAction::Prepare,
            self.can_prepare(leaf_ids, epoch),
            true,
            false,
        )
    }

    /// Explicit entry after reconnect may dismiss only this view's old terminal
    /// snapshot. The authoritative shared receipt remains retained by Session.
    pub fn reopen_after_reconnect(&mut self, epoch: u64) -> bool {
        if self.pending_prepare.is_some()
            || self.position_read_pending
            || self.pending_control.is_some()
            || !self.connection.as_ref().is_some_and(|connection| {
                connection.state == ConnectionState::Connected
                    && connection.epoch == epoch
                    && connection.pending_operation.is_none()
            })
            || !self.attempt.as_ref().is_some_and(|attempt| {
                attempt.stage == FrameAttemptStage::Terminal
                    && (attempt.connection_epoch != epoch
                        || attempt.progress.as_ref().is_some_and(|p| {
                            matches!(
                                p.outcome,
                                Some(
                                    FrameOutcome::StopAcknowledgedIdleObserved
                                        | FrameOutcome::DeviceNotIdle
                                        | FrameOutcome::HomingInterrupted
                                        | FrameOutcome::PositionChanged
                                        | FrameOutcome::PreflightRefused
                                        | FrameOutcome::CancelledBeforeSend
                                )
                            )
                        }))
            })
        {
            return false;
        }
        self.dismissed_attempt = self
            .attempt
            .as_ref()
            .map(|a| (a.attempt_id, a.connection_epoch));
        self.attempt = None;
        self.invalidate_preparation();
        true
    }

    /// The last frame ended because the device reported the outline traced,
    /// and the Stop that followed found the machine idle.
    pub fn device_finished(&self) -> bool {
        self.attempt.as_ref().is_some_and(|attempt| {
            attempt.stage == FrameAttemptStage::Terminal
                && attempt.progress.as_ref().is_some_and(|progress| {
                    progress.device_finished
                        && progress.outcome == Some(FrameOutcome::StopAcknowledgedIdleObserved)
                })
        })
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }
    pub fn set_region_options(
        &mut self,
        mode: lasercraft_plan::framing::FrameRegionMode,
        gap: f64,
    ) -> bool {
        if !gap.is_finite()
            || !(0.0..=300.0).contains(&gap)
            || self.region_change_pending
            || self.active_attempt()
            || self.pending_prepare.is_some()
            || self.pending_control.is_some()
            || (self.region_mode == mode && self.region_gap_mm == gap)
        {
            return false;
        }
        self.region_mode = mode;
        self.region_gap_mm = gap;
        self.invalidate_preparation();
        true
    }
    pub fn reserve_region_change(&mut self) -> u64 {
        self.invalidate_preparation();
        self.region_change_pending = true;
        self.generation
    }
    pub fn finish_region_change(
        &mut self,
        ticket: u64,
        mode: lasercraft_plan::framing::FrameRegionMode,
        gap: f64,
        accepted: bool,
    ) -> bool {
        if !self.region_change_pending || ticket != self.generation {
            return false;
        }
        self.region_change_pending = false;
        if accepted {
            return self.set_region_options(mode, gap);
        }
        true
    }
    fn region_options_match(&self, candidate: &FrameCandidateSummary) -> bool {
        candidate
            .regional_geometry
            .as_ref()
            .is_some_and(|geometry| {
                geometry.mode == self.region_mode && geometry.gap_mm == self.region_gap_mm
            })
    }
    /// Exact immutable prepared/attempt geometry, never recomputed from artwork.
    pub fn preview_regions(&self) -> Vec<lasercraft_plan::framing::FrameBounds> {
        let candidate = if self.active_attempt() {
            self.attempt.as_ref().map(|a| &a.candidate)
        } else {
            self.candidate.as_ref()
        };
        candidate.map_or_else(Vec::new, |candidate| {
            candidate.regional_geometry.as_ref().map_or_else(
                || vec![candidate.bounds],
                |geometry| {
                    geometry
                        .regions
                        .iter()
                        .map(|r| r.commanded_bounds)
                        .collect()
                },
            )
        })
    }
    pub fn set_speed_mm_s(&mut self, speed: u16) -> bool {
        if !(80..=180).contains(&speed) || self.speed_mm_s == speed {
            return false;
        }
        self.speed_mm_s = speed;
        self.invalidate_preparation();
        true
    }
    fn current_position(&self, epoch: u64) -> Option<&FramePositionSummary> {
        let connection = self.connection.as_ref()?;
        let snapshot = self.observed_position.as_ref()?;
        let position = snapshot.observation.as_ref()?;
        (connection.state == ConnectionState::Connected
            && connection.epoch == epoch
            && snapshot.state == FramePositionState::Available
            && position.connection_epoch == epoch
            && position.fresh
            && position.current_binding)
            .then_some(position)
    }

    /// The machine reported the outline traced; the attempt is only being
    /// closed (Stop and an idle check) before it ends.
    pub fn device_finishing(&self) -> bool {
        self.active_attempt()
            && self
                .attempt
                .as_ref()
                .and_then(|attempt| attempt.progress.as_ref())
                .is_some_and(|progress| progress.device_finished)
    }

    /// A frame attempt is in progress (not yet ended).
    pub fn active_attempt(&self) -> bool {
        self.attempt
            .as_ref()
            .is_some_and(|attempt| attempt.stage != FrameAttemptStage::Terminal)
    }

    pub fn can_prepare(&self, selected_ids: &[u64], epoch: u64) -> bool {
        !self.region_change_pending
            && !selected_ids.is_empty()
            && (80..=180).contains(&self.speed_mm_s)
            && !self.active_attempt()
            && self.pending_prepare.is_none()
            && !self.position_read_pending
            && self.pending_control.is_none()
            && self
                .connection
                .as_ref()
                .is_some_and(|connection| connection.pending_operation.is_none())
            && self.current_position(epoch).is_some()
    }

    pub fn reserve_prepare(
        &mut self,
        document_id: &str,
        revision: u64,
        selected_ids: &[u64],
        epoch: u64,
    ) -> Option<PrepareTicket> {
        if !self.can_prepare(selected_ids, epoch) || document_id.is_empty() {
            return None;
        }
        let position = self.current_position(epoch)?;
        let ticket = PrepareTicket {
            generation: self.generation,
            document_id: document_id.to_owned(),
            revision,
            selected_ids: selected_ids.to_vec(),
            observation_id: position.observation_id.clone(),
            parsed_response_sha256: position.parsed_response_sha256.clone(),
            epoch,
        };
        self.pending_prepare = Some(ticket.clone());
        Some(ticket)
    }

    pub fn accept_prepared(
        &mut self,
        ticket: &PrepareTicket,
        candidate: FrameCandidateSummary,
        document_id: &str,
        revision: u64,
        selected_ids: &[u64],
        epoch: u64,
    ) -> bool {
        if self.pending_prepare.as_ref() != Some(ticket) {
            return false;
        }
        self.pending_prepare = None;
        let valid = self.region_options_match(&candidate)
            && ticket.generation == self.generation
            && ticket.document_id == document_id
            && ticket.revision == revision
            && ticket.selected_ids == selected_ids
            && ticket.epoch == epoch
            && !self.active_attempt()
            && self.current_position(epoch).is_some_and(|position| {
                position.observation_id == ticket.observation_id
                    && position.parsed_response_sha256 == ticket.parsed_response_sha256
                    && Self::candidate_matches(
                        &candidate,
                        document_id,
                        revision,
                        selected_ids,
                        epoch,
                        position,
                        self.speed_mm_s,
                    )
            });
        if valid {
            self.candidate = Some(candidate);
        }
        valid
    }

    pub fn pending_preparation_is(&self, ticket: &PrepareTicket) -> bool {
        self.pending_prepare.as_ref() == Some(ticket)
    }

    pub fn fail_prepared(&mut self, ticket: &PrepareTicket) -> bool {
        if !self.pending_preparation_is(ticket) {
            return false;
        }
        self.pending_prepare = None;
        true
    }

    fn candidate_matches(
        candidate: &FrameCandidateSummary,
        document_id: &str,
        revision: u64,
        selected_ids: &[u64],
        epoch: u64,
        position: &FramePositionSummary,
        speed_mm_s: u16,
    ) -> bool {
        candidate.document_id == document_id
            && candidate.revision == revision
            && candidate.selected_ids == selected_ids
            && candidate.connection_epoch == epoch
            && candidate.position_observation_id.as_deref()
                == Some(position.observation_id.as_str())
            && candidate.position_observation_sha256 == position.parsed_response_sha256
            && candidate.position_observed_at_ms == position.observed_at_ms
            && candidate.return_xy_mm == position.xy_mm
            && candidate.speed_mm_s == speed_mm_s
            && candidate.power == 0
            && candidate.cycle_count == 1
    }

    /// Review availability is deliberately separate from live arm/Begin authority.
    pub fn can_review(
        &self,
        document_id: &str,
        revision: u64,
        selected_ids: &[u64],
        epoch: u64,
    ) -> bool {
        !self.region_change_pending
            && !self.active_attempt()
            && self.pending_prepare.is_none()
            && self.candidate.as_ref().is_some_and(|candidate| {
                self.region_options_match(candidate)
                    && self.current_position(epoch).is_some_and(|position| {
                        Self::candidate_matches(
                            candidate,
                            document_id,
                            revision,
                            selected_ids,
                            epoch,
                            position,
                            self.speed_mm_s,
                        )
                    })
            })
    }

    pub fn observe_connection(&mut self, connection: ConnectionSnapshot) -> bool {
        if self.connection.as_ref() == Some(&connection) {
            return false;
        }
        if self
            .connection
            .as_ref()
            .is_some_and(|old| old.epoch != connection.epoch)
        {
            self.invalidate_preparation();
            self.position_read_pending = false;
            self.pending_control = None;
        }
        self.connection = Some(connection);
        true
    }

    pub fn observe_position(&mut self, snapshot: FramePositionSnapshot) -> bool {
        if self.observed_position.as_ref() == Some(&snapshot) {
            return false;
        }
        let old = self
            .observed_position
            .as_ref()
            .and_then(|p| p.observation.as_ref());
        let new = snapshot.observation.as_ref();
        if old.map(|p| (&p.observation_id, &p.parsed_response_sha256))
            != new.map(|p| (&p.observation_id, &p.parsed_response_sha256))
        {
            self.invalidate_preparation();
        }
        self.observed_position = Some(snapshot);
        true
    }

    pub fn invalidate_preparation(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.candidate = None;
        self.program = None;
        self.pending_prepare = None;
        self.region_change_pending = false;
    }

    /// An accepted attempt remains visible and controllable after a document edit.
    pub fn observe_attempt(&mut self, snapshot: FrameAttemptSnapshot) -> bool {
        if let Some(current) = self.attempt.as_ref() {
            if current.stage != FrameAttemptStage::Terminal {
                if current.attempt_id != snapshot.attempt_id
                    || current.connection_epoch != snapshot.connection_epoch
                    || current.candidate != snapshot.candidate
                {
                    return false;
                }
                if let (Some(old), Some(new)) = (&current.progress, &snapshot.progress)
                    && Self::phase_rank(new.phase) < Self::phase_rank(old.phase)
                {
                    return false;
                }
            } else if current.attempt_id == snapshot.attempt_id {
                return false;
            }
        }
        if self
            .attempt
            .as_ref()
            .is_none_or(|current| current.attempt_id != snapshot.attempt_id)
            && self.candidate.as_ref() != Some(&snapshot.candidate)
        {
            return false;
        }
        if self.attempt.as_ref() == Some(&snapshot) {
            return false;
        }
        self.attempt = Some(snapshot);
        true
    }

    /// A snapshot read from the same Session may describe an attempt accepted
    /// through another attached surface, even without a local candidate view.
    pub fn observe_shared_attempt(&mut self, snapshot: FrameAttemptSnapshot) -> bool {
        if self.dismissed_attempt == Some((snapshot.attempt_id, snapshot.connection_epoch)) {
            return false;
        }
        let current_epoch = self.connection.as_ref().map(|connection| connection.epoch);
        let tracked_terminal_receipt = snapshot.stage == FrameAttemptStage::Terminal
            && self.attempt.as_ref().is_some_and(|current| {
                current.stage != FrameAttemptStage::Terminal
                    && current.attempt_id == snapshot.attempt_id
                    && current.connection_epoch == snapshot.connection_epoch
                    && current.candidate == snapshot.candidate
            });
        if current_epoch != Some(snapshot.connection_epoch) && !tracked_terminal_receipt {
            return false;
        }
        if self.attempt.as_ref().is_some_and(|current| {
            current.stage != FrameAttemptStage::Terminal
                && (current.attempt_id != snapshot.attempt_id
                    || current.candidate != snapshot.candidate)
        }) {
            return false;
        }
        if self.attempt.as_ref().is_some_and(|current| {
            current.stage == FrameAttemptStage::Terminal
                && current.attempt_id == snapshot.attempt_id
                && current.connection_epoch == snapshot.connection_epoch
        }) {
            return false;
        }
        if let Some(current) = self.attempt.as_ref()
            && current.attempt_id == snapshot.attempt_id
            && let (Some(old), Some(new)) = (&current.progress, &snapshot.progress)
            && (Self::phase_rank(new.phase) < Self::phase_rank(old.phase)
                || new.sent_bytes < old.sent_bytes
                || new.covered_bytes < old.covered_bytes
                || new.requests < old.requests
                || (old.transfer_observed && !new.transfer_observed)
                || (old.config_observed && !new.config_observed)
                || (old.stop_requested && !new.stop_requested))
        {
            return false;
        }
        if self.attempt.as_ref() == Some(&snapshot) {
            return false;
        }
        self.attempt = Some(snapshot);
        true
    }

    fn phase_rank(phase: FramePhase) -> u8 {
        match phase {
            FramePhase::Created => 0,
            FramePhase::Negotiating => 1,
            FramePhase::Serving => 2,
            FramePhase::Transferred => 3,
            FramePhase::AbortingTransfer | FramePhase::Configuring => 4,
            FramePhase::ConfigurationAcknowledgedExecutionUnknown => 5,
            FramePhase::SimulatedWorking => 6,
            FramePhase::Stopping => 7,
            FramePhase::ConfirmingStop => 8,
            FramePhase::Terminal => 9,
        }
    }

    fn control_identity(&self, epoch: u64) -> Option<(u64, u64)> {
        let attempt = self.attempt.as_ref()?;
        let connection = self.connection.as_ref()?;
        (connection.state == ConnectionState::Connected
            && connection.epoch == epoch
            && attempt.connection_epoch == epoch
            && attempt.stage != FrameAttemptStage::Terminal
            && self.pending_control.is_none())
        .then_some((attempt.attempt_id, epoch))
    }

    pub fn can_stop(&self, epoch: u64) -> bool {
        self.control_identity(epoch).is_some()
            && self
                .attempt
                .as_ref()
                .and_then(|attempt| attempt.progress.as_ref())
                .is_some_and(|progress| {
                    matches!(
                        progress.phase,
                        FramePhase::Configuring
                            | FramePhase::ConfigurationAcknowledgedExecutionUnknown
                            | FramePhase::SimulatedWorking
                    )
                })
    }

    pub fn can_cancel_transfer(&self, epoch: u64) -> bool {
        self.control_identity(epoch).is_some()
            && self.attempt.as_ref().is_some_and(|attempt| {
                attempt.progress.as_ref().is_none_or(|progress| {
                    matches!(
                        progress.phase,
                        FramePhase::Created
                            | FramePhase::Negotiating
                            | FramePhase::Serving
                            | FramePhase::Transferred
                    )
                })
            })
    }

    pub fn reserve_stop(&mut self, epoch: u64) -> Option<FrameControlTicket> {
        self.reserve_control(FrameControlKind::Stop, epoch)
    }

    pub fn reserve_cancel_transfer(&mut self, epoch: u64) -> Option<FrameControlTicket> {
        self.reserve_control(FrameControlKind::CancelTransfer, epoch)
    }

    fn reserve_control(
        &mut self,
        kind: FrameControlKind,
        epoch: u64,
    ) -> Option<FrameControlTicket> {
        if !(match kind {
            FrameControlKind::Stop => self.can_stop(epoch),
            FrameControlKind::CancelTransfer => self.can_cancel_transfer(epoch),
        }) {
            return None;
        }
        let (attempt_id, connection_epoch) = self.control_identity(epoch)?;
        let ticket = FrameControlTicket {
            kind,
            attempt_id,
            connection_epoch,
        };
        self.pending_control = Some(ticket);
        Some(ticket)
    }

    pub fn finish_control(&mut self, ticket: FrameControlTicket) -> bool {
        if self.pending_control != Some(ticket) {
            return false;
        }
        self.pending_control = None;
        self.connection
            .as_ref()
            .is_some_and(|connection| connection.epoch == ticket.connection_epoch)
            && self.attempt.as_ref().is_some_and(|attempt| {
                attempt.attempt_id == ticket.attempt_id
                    && attempt.connection_epoch == ticket.connection_epoch
            })
    }

    pub fn status_label(&self) -> String {
        let Some(attempt) = self.attempt.as_ref() else {
            return "No frame attempt accepted".into();
        };
        if attempt.stage == FrameAttemptStage::Terminal && attempt.progress.is_none() {
            return match attempt.error.as_deref() {
                Some(error) => format!(
                    "Frame attempt {} · ended before transfer observation: {error}",
                    attempt.attempt_id
                ),
                None => format!(
                    "Frame attempt {} · ended before transfer observation",
                    attempt.attempt_id
                ),
            };
        }
        let outcome = attempt
            .progress
            .as_ref()
            .and_then(|progress| progress.outcome);
        let state = match outcome {
            Some(FrameOutcome::DeviceNotIdle) => "Device busy; no frame sent",
            Some(FrameOutcome::HomingInterrupted) => "Needs homing; no frame sent",
            Some(FrameOutcome::PositionChanged) => "Head position changed; no frame sent",
            Some(FrameOutcome::PreflightRefused) => "Frame needs preparation; no frame sent",
            Some(FrameOutcome::StopAcknowledgedIdleObserved) if self.device_finished() => {
                "Device reported the frame finished; Stop acknowledged; device reports idle"
            }
            Some(FrameOutcome::StopAcknowledgedIdleObserved) => {
                "Stop acknowledged; device reports idle"
            }
            Some(FrameOutcome::StopAcknowledgedExecutionUnverified) => {
                "Stop acknowledged; physical rest unverified"
            }
            Some(FrameOutcome::TransferAbortedProcessingUnverified) => {
                "Transfer abort acknowledged; processing unverified"
            }
            Some(FrameOutcome::RemoteOutcomeUnknown) => "Remote outcome unknown; inspect device",
            Some(FrameOutcome::FailedBeforeConfiguration) => "Frame failed before configuration",
            Some(FrameOutcome::CancelledBeforeSend) => "Frame cancelled before send",
            Some(FrameOutcome::PeerRejected) => "Device rejected frame request",
            None if attempt.stage == FrameAttemptStage::Terminal => {
                "Frame attempt ended; remote outcome unknown"
            }
            None if attempt.progress.as_ref().is_some_and(|progress| {
                progress.phase == FramePhase::ConfigurationAcknowledgedExecutionUnknown
                    && progress.config_observed
            }) =>
            {
                "Configuration acknowledged; press physical button to start; execution unverified"
            }
            None => "Frame attempt pending; execution unverified",
        };
        format!("Frame attempt {} · {state}", attempt.attempt_id)
    }
}
