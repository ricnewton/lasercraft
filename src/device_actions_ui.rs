//! Connection profiles, jogging, Distance and placement reads for the connected laser.
use super::*;

impl Studio {
    pub(super) fn load_connection_profile(&mut self, cx: &mut Context<Self>) {
        self.invalidate_frame_candidate();
        if self.upload.busy {
            return;
        }
        self.local_upload.withdraw(&self.handle);
        let ticket = self
            .placement
            .open_profile(self.handle.device().connection.epoch);
        let prompt = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Load strict guest connection setup JSON".into()),
        });
        cx.spawn(async move |view, cx| {
            let path = match prompt.await {
                Ok(Ok(paths)) => paths.and_then(|mut paths| paths.pop()),
                _ => None,
            };
            let result = match path {
                Some(path) => {
                    cx.background_executor()
                        .spawn(async move { placement_ui::load_profile(&path, ticket) })
                        .await
                }
                None => Err("Connection setup dialog cancelled".into()),
            };
            let _ = view.update(cx, |studio, cx| {
                let epoch = studio.handle.device().connection.epoch;
                if !studio.placement.accept_profile(ticket, epoch, result)
                    && studio.placement.dialog == Some(ticket)
                {
                    studio.placement.dialog = None;
                    studio.placement.message =
                        "Connection changed during setup dialog; load again".into();
                }
                cx.notify();
            });
        })
        .detach();
    }
    pub(super) fn configure_connection_profile(&mut self, cx: &mut Context<Self>) {
        self.invalidate_frame_candidate();
        if self.upload.busy || self.placement.dialog.is_some() {
            return;
        }
        let Some(profile) = self.placement.loaded.as_ref() else {
            self.placement.message = "Load and review a strict connection setup first".into();
            return;
        };
        let epoch = self.handle.device().connection.epoch;
        if profile.ticket.epoch != epoch {
            self.placement.message = "The connection changed; load the setup again".into();
            return;
        }
        let mut args = profile.fields.clone();
        args["expected_connection_epoch"] = json!(profile.ticket.epoch);
        let command = match cmd::Command::parse("configure_guest_device", args) {
            Ok(command) => command,
            Err(error) => {
                self.placement.message = error.message;
                return;
            }
        };
        self.invalidate_upload_candidate();
        self.upload.busy = true;
        let handle = self.handle.clone();
        cx.spawn(async move |view, cx| {
            let reply = cx
                .background_executor()
                .spawn(async move { handle.request(command) })
                .await;
            let _ = view.update(cx, |studio, cx| {
                studio.upload.busy = false;
                let current_epoch = studio.handle.device().connection.epoch;
                studio.placement.message = if reply.ok
                    && reply
                        .result
                        .as_ref()
                        .and_then(|value| value.get("epoch"))
                        .and_then(|value| value.as_u64())
                        == Some(current_epoch)
                {
                    "Configuration accepted locally; Connect is a separate action".into()
                } else if reply.ok {
                    "Configuration accepted, then connection changed; load the latest setup again"
                        .into()
                } else {
                    reply
                        .error
                        .unwrap_or_else(|| "Configuration refused".into())
                };
                studio.observe_placement();
                cx.notify();
            });
        })
        .detach();
    }
    pub(super) fn read_placement(&mut self, cx: &mut Context<Self>) {
        self.invalidate_frame_candidate();
        if self.upload.busy {
            return;
        }
        let epoch = self.handle.device().connection.epoch;
        self.invalidate_upload_candidate();
        self.placement.observation = None;
        self.upload.busy = true;
        let handle = self.handle.clone();
        cx.spawn(async move |view, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { handle.refresh_frame_position(epoch) })
                .await;
            let _ = view.update(cx, |studio, cx| {
                studio.upload.busy = false;
                studio.placement.message = match result {
                    Ok(_) => "Placement read requested; inspect retained completion".into(),
                    Err(error) => format!("Placement read: {error}"),
                };
                studio.observe_placement();
                cx.notify();
            });
        })
        .detach();
    }
    pub(super) fn record_manual_distance(&mut self) {
        if self.upload.begin_pending {
            return;
        }
        self.observe_placement();
        match self
            .upload
            .setup
            .distance_mm()
            .and_then(|value| self.placement.measured_now(value))
        {
            Ok(()) => self.invalidate_upload_candidate(),
            Err(error) => self.placement.message = error.into(),
        }
    }
    /// A jog is being sent or is moving the head.
    pub(super) fn jog_running(&self) -> bool {
        let pending_jog = self.automatic_distance.pending.is_some()
            && self
                .automatic_distance
                .current
                .as_ref()
                .is_none_or(|current| current.jog);
        pending_jog
            || self
                .automatic_distance
                .current
                .as_ref()
                .is_some_and(|current| current.jog && current.busy())
    }

    pub(super) fn jog_binding(&self) -> (String, u64, u64) {
        let metadata = self.handle.metadata();
        (
            metadata.document_id,
            metadata.revision,
            self.handle.device().connection.epoch,
        )
    }

    /// Sends the queued jog clicks once the running jog has ended; a jog that
    /// failed for any reason but the bed edge drops the queue, as does a
    /// change of document, revision or connection since the clicks.
    pub(super) fn drain_jog_queue(&mut self, cx: &mut Context<Self>) {
        if self.jog_queue == (0.0, 0.0) || self.jog_running() {
            return;
        }
        let Some(current) = self.automatic_distance.current.as_ref() else {
            return;
        };
        let (dx, dy) = std::mem::take(&mut self.jog_queue);
        if self.jog_queue_for.take() != Some(self.jog_binding()) {
            return;
        }
        let ended_well = current.jog
            && (current.attempt_phase.as_deref() == Some("complete")
                || current.attempt_error.as_deref() == Some("at_bed_edge"));
        if ended_well && (dx.abs() >= 0.01 || dy.abs() >= 0.01) {
            self.begin_head_action(HeadAction::Jog(dx, dy), cx);
        }
    }

    /// Applies the published Distance and its device attempt; a manual value
    /// waiting to commit goes next.
    pub(super) fn observe_distance(&mut self, cx: &mut Context<Self>) {
        if self.automatic_distance.pending.is_none() {
            let job = self.handle.job();
            let reply = LiveReply {
                ok: true,
                result: Some(json!({
                    "preparation": job.preparation_distance,
                    "wire": self.handle.device().automatic_distance,
                })),
                code: None,
                error: None,
                session: job.metadata.clone(),
            };
            let before = self.automatic_distance.current.clone();
            if self
                .automatic_distance
                .accept_status(self.automatic_distance.generation, &reply)
            {
                if !self.automatic_distance.status_uncertain
                    && self.message == "Checking current Distance…"
                {
                    self.message.clear();
                }
                if let Some(feedback) = self
                    .automatic_distance
                    .settled_editor_feedback(&self.message)
                {
                    self.message = feedback;
                }
                self.reconcile_distance_preparation(before.as_ref());
                self.drain_jog_queue(cx);
                cx.notify();
            }
        }
        self.request_manual_distance_commit(cx);
    }

    pub(super) fn reconcile_distance_preparation(
        &mut self,
        before: Option<&automatic_distance_ui::Preparation>,
    ) {
        // Decide before retiring the candidate: an older attempt must never
        // preserve the view of a newly prepared job.
        let admitted_lifecycle = self.current_processing_status().is_some();
        let changed_binding = accepted_distance_binding(before)
            != accepted_distance_binding(self.automatic_distance.current.as_ref());
        if distance_status_requires_candidate_invalidation(
            before,
            self.automatic_distance.current.as_ref(),
            self.automatic_distance.status_uncertain,
        ) {
            self.invalidate_upload_candidate();
        }
        if changed_binding && before.is_some() {
            self.cancel_process_intent();
            self.process_preview = None;
            self.offline_process_preview = None;
            self.process_tip_open = None;
            if self.scene == Scene::Process && !admitted_lifecycle {
                self.scene = Scene::Editor;
                self.message = Notice::warning("Distance changed; review Process again");
            }
        }
    }

    /// Applies the published ordinary Process selection.
    pub(super) fn observe_ordinary_process(&mut self, cx: &mut Context<Self>) {
        if self.ordinary_process.pending {
            return;
        }
        let job = self.handle.job();
        let (selection_revision, selection) = job.ordinary_selection;
        if self.accept_ordinary_process_status(lasercraft::session::OrdinaryProcessContextStatus {
            document_id: job.metadata.document_id.clone(),
            document_revision: job.metadata.revision,
            selection_revision,
            selection,
            preparation_distance: job.preparation_distance.clone(),
        }) {
            cx.notify();
        }
    }

    pub(super) fn accept_ordinary_process_status(
        &mut self,
        status: lasercraft::session::OrdinaryProcessContextStatus,
    ) -> bool {
        if !self.ordinary_process.accept_status(
            &status.document_id,
            status.document_revision,
            status.selection_revision,
            status.selection,
        ) {
            return false;
        }
        if self.ordinary_process.needs_control_sync
            && !self.ordinary_process.dirty
            && !self.ordinary_process.conflict
        {
            if let Some(selection) = status.selection {
                self.upload.adopt_ordinary_selection(selection);
            } else {
                self.upload.clear_ordinary_selection();
            }
        }
        if self.ordinary_process.conflict {
            self.upload.message = "The selection changed; check it in the editor".into();
        }
        true
    }

    pub(super) fn ordinary_estimate_binding(&self) -> Option<ViewBinding> {
        if self.upload.mode != PreparationMode::Offline
            || self.upload.busy
            || self.ordinary_process.dirty
            || self.ordinary_process.conflict
            || self.ordinary_process.pending
        {
            return None;
        }
        let candidate = self.upload.candidate.as_ref()?;
        let preview = self.upload.preview.as_ref()?;
        let ordinary = candidate.ordinary_process_binding.as_ref()?;
        let distance = candidate.preparation_distance.as_ref()?;
        if !matches_current_connection(
            ordinary.offline_connection,
            self.upload
                .connection
                .as_ref()
                .map(|connection| (connection.state, connection.epoch)),
        ) {
            return None;
        }
        if let Some(current) = &self.automatic_distance.current
            && !matches_current_distance(distance, current, &self.metadata.document_id)
        {
            return None;
        }
        if preview.document_id != self.metadata.document_id
            || preview.revision != self.metadata.revision
            || preview.candidate_id != candidate.candidate_id
            || preview.context_generation != self.upload.context_generation
            || self
                .ordinary_process
                .observed
                .as_ref()
                .is_none_or(|observed| {
                    observed.revision != ordinary.selection_revision
                        || observed.selection != Some(ordinary.selection)
                })
        {
            return None;
        }
        Some(ViewBinding {
            document_id: self.metadata.document_id.clone(),
            document_revision: self.metadata.revision,
            candidate: candidate.clone(),
            preview_generation: preview.preview_generation.clone(),
            preview_gcode_sha256: preview.gcode_sha256.clone(),
            observed_selection_revision: self.ordinary_process.observed.map(|s| s.revision),
        })
    }

    pub(super) fn request_manual_distance_commit(&mut self, cx: &mut Context<Self>) {
        let Some((generation, expected_preparation_revision, value_mm)) =
            self.automatic_distance.start_manual()
        else {
            return;
        };
        let expected = self.metadata.clone();
        let handle = self.handle.clone();
        cx.spawn(async move |view, cx| {
            let reply = cx
                .background_executor()
                .spawn(async move {
                    handle.request(CommandRequest {
                        command: cmd::Command::SetPreparationDistance(
                            cmd::SetPreparationDistanceArgs {
                                value_mm,
                                expected_preparation_revision,
                            },
                        ),
                        expected_document_id: Some(expected.document_id),
                        expected_revision: Some(expected.revision),
                        discard_document_id: None,
                    })
                })
                .await;
            let _ = view.update(cx, |studio, cx| {
                let before = accepted_distance_binding(studio.automatic_distance.current.as_ref());
                if studio.automatic_distance.accept_action(generation, &reply) {
                    studio.message = studio.automatic_distance.message.clone();
                    if before
                        != accepted_distance_binding(studio.automatic_distance.current.as_ref())
                        || studio.automatic_distance.status_uncertain
                    {
                        studio.invalidate_upload_candidate();
                    }
                    studio.observe_distance(cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn begin_automatic_distance(&mut self, cx: &mut Context<Self>) {
        self.begin_head_action(HeadAction::Measure, cx);
    }

    /// Measure, Home and jog share one guarded device attempt.
    pub(super) fn begin_head_action(&mut self, action: HeadAction, cx: &mut Context<Self>) {
        if let HeadAction::Jog(dx, dy) = action
            && self.jog_running()
        {
            // No message: the click joins the move after this one. Clicks
            // made under another document or connection are dropped.
            let binding = self.jog_binding();
            if self.jog_queue_for.as_ref() != Some(&binding) {
                self.jog_queue = (0.0, 0.0);
                self.jog_queue_for = Some(binding);
            }
            let clamp = |v: f64| v.clamp(-JOG_QUEUE_LIMIT_MM, JOG_QUEUE_LIMIT_MM);
            self.jog_queue = (clamp(self.jog_queue.0 + dx), clamp(self.jog_queue.1 + dy));
            return;
        }
        if let Some(reason) = self.automatic_distance_blocker() {
            self.message = Notice::info(reason);
            return;
        }
        let Some((generation, expected_preparation_revision)) =
            self.automatic_distance.start_begin()
        else {
            self.message = Notice::info("Review the current Distance first");
            return;
        };
        // A jog is silent: the head and the red cross are the feedback, and a
        // failure shows in the Move head panel.
        if let HeadAction::Jog(dx, dy) = action {
            self.automatic_distance.message = Notice::progress(automatic_distance_ui::JOG_MOVING);
            let now = Instant::now();
            self.jog_cross = self.head_xy(now).map(|from| JogCross {
                from,
                to: [
                    (from[0] + dx).clamp(0.0, JOG_QUEUE_LIMIT_MM),
                    (from[1] + dy).clamp(0.0, JOG_QUEUE_LIMIT_MM),
                ],
                started: now,
            });
        }
        let expected = self.metadata.clone();
        let epoch = self.handle.device().connection.epoch;
        let device = cmd::DistanceDeviceArgs {
            expected_preparation_revision,
            expected_connection_epoch: epoch,
        };
        let command = match action {
            HeadAction::Measure => cmd::Command::AutomaticDistanceBegin(device),
            HeadAction::Home => cmd::Command::HomeDevice(device),
            HeadAction::Jog(dx_mm, dy_mm) => cmd::Command::JogDevice(cmd::JogDeviceArgs {
                expected_preparation_revision,
                expected_connection_epoch: epoch,
                dx_mm,
                dy_mm,
            }),
        };
        let handle = self.handle.clone();
        cx.spawn(async move |view, cx| {
            // The click owns priority over optional telemetry. Drain only the
            // already admitted passive read, then submit the original guarded
            // request exactly once. Never retry an admitted measurement.
            let waiting_since = Instant::now();
            while automatic_distance_ui::wait_for_passive_position(
                &handle.device().connection,
                epoch,
                waiting_since.elapsed(),
            ) {
                cx.background_executor()
                    .timer(Duration::from_millis(10))
                    .await;
            }
            let reply = cx
                .background_executor()
                .spawn(async move {
                    handle.request(CommandRequest {
                        command,
                        expected_document_id: Some(expected.document_id),
                        expected_revision: Some(expected.revision),
                        discard_document_id: None,
                    })
                })
                .await;
            let _ = view.update(cx, |studio, cx| {
                if studio.automatic_distance.accept_action(generation, &reply) {
                    if reply.ok {
                        match action {
                            HeadAction::Home => {
                                studio.automatic_distance.message =
                                    Notice::progress("Checking device before homing…");
                            }
                            HeadAction::Jog(..) => {
                                studio.automatic_distance.message =
                                    Notice::progress(automatic_distance_ui::JOG_MOVING);
                            }
                            HeadAction::Measure => {}
                        }
                    }
                    if !(reply.ok && matches!(action, HeadAction::Jog(..))) {
                        studio.message = studio.automatic_distance.message.clone();
                    }
                    studio.invalidate_upload_candidate();
                    studio.observe_distance(cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn automatic_distance_blocker(&self) -> Option<&'static str> {
        use lasercraft::device::ConnectionState;
        let connected = self.handle.device().connection.state == ConnectionState::Connected;
        if self.upload.mode != PreparationMode::Offline {
            return Some("Return to flat-surface setup first");
        }
        if !automatic_distance_ui::suffix_context_eligible(true, connected) {
            return Some("Connect the device first");
        }
        if self.automatic_distance.status_uncertain {
            return Some("Wait for the current Distance status");
        }
        if self.file_busy
            || self.pending_replacement.is_some()
            || self.upload.busy
            || self.upload.begin_pending
            || self.framing.pending_prepare.is_some()
            || self.framing.pending_control.is_some()
            || self.framing.attempt.as_ref().is_some_and(|attempt| {
                attempt.stage != lasercraft::frame_attempt::FrameAttemptStage::Terminal
            })
            || self.marking.draft.is_some()
            || self.marking.pending.is_some()
            || self.automatic_distance.pending.is_some()
            || self
                .automatic_distance
                .current
                .as_ref()
                .is_some_and(|v| v.busy())
        {
            return Some("Finish the current action first");
        }
        if self.automatic_distance.uncommitted || self.automatic_distance.queued_manual.is_some() {
            return Some("Finish editing Distance first");
        }
        None
    }
    pub(super) fn observe_placement(&mut self) -> bool {
        let connection = self.handle.device().connection.clone();
        let mut changed = self.placement.observe_epoch(connection.epoch);
        if changed && self.upload.mode == PreparationMode::RetainedPlacement {
            self.invalidate_upload_candidate();
        }
        let current = self.handle.placement_observation_review().ok();
        let signature =
            |value: &Option<lasercraft::placement_evidence::PlacementObservationSummary>| {
                value.as_ref().map(|value| {
                    (
                        value.observation_id.clone(),
                        value.fresh,
                        value.current_binding,
                    )
                })
            };
        let observation_changed = signature(&self.placement.observation) != signature(&current);
        if observation_changed
            && self.upload.mode == PreparationMode::RetainedPlacement
            && self
                .local_upload
                .placement_change_invalidates(current.is_some())
        {
            self.invalidate_upload_candidate();
        }
        changed |= observation_changed;
        self.placement.observation = current;
        if self.upload.mode == PreparationMode::RetainedPlacement
            && !self.local_upload.defer_slot_absence()
            && let Some(candidate) = self.upload.candidate.as_ref()
        {
            changed |= self.upload.observe_placed(
                self.handle
                    .placement_candidate_review(&candidate.candidate_id),
            );
        }
        changed | self.placement.age_repaint_due(std::time::Instant::now())
    }
    pub(super) fn current_placed_review(&mut self) -> bool {
        if self.upload.mode != PreparationMode::RetainedPlacement {
            return true;
        }
        let Some(candidate) = self.upload.candidate.as_ref() else {
            self.upload.message = "Prepare the job first".into();
            return false;
        };
        self.upload.observe_placed(
            self.handle
                .placement_candidate_review(&candidate.candidate_id),
        );
        if !self.upload.placement_current {
            self.upload.message =
                "Placement review expired or changed; inspect current state".into();
            return false;
        }
        true
    }
    pub(super) fn review_process_candidate(&mut self) {
        if !self.current_placed_review() {
            return;
        }
        self.upload.observe_review(
            self.handle.job().upload_review(),
            &self.metadata.document_id,
            self.metadata.revision,
        );
        if self.upload.preview.is_some() && !self.upload.busy {
            self.upload.reviewed = true;
            self.upload.message = "Job reviewed".into();
        } else {
            self.upload.message = "Prepare and inspect a matching shared path first".into();
        }
    }
    /// Prepares the repeat once its reconnect is published.
    pub(super) fn resume_repeat_reconnect(&mut self, cx: &mut Context<Self>) {
        let Some((serial, attempt)) = self.repeat_reconnect.clone() else {
            return;
        };
        if !self.process_completion_current(serial) || self.scene != Scene::Process {
            self.cancel_process_intent();
            return;
        }
        if self.upload.busy {
            return;
        }
        let connection = self.handle.device().connection.clone();
        if connection.state == lasercraft::device::ConnectionState::Connecting {
            return;
        }
        let repeat_epoch = self
            .handle
            .repeat_connection_epoch(attempt.attempt_id, attempt.connection_epoch);
        if connection.state != lasercraft::device::ConnectionState::Connected
            || repeat_epoch.ok() != attempt.connection_epoch.checked_add(1)
        {
            self.cancel_process_intent();
            self.upload.message =
                "Repeat connection changed or failed; return to the editor".into();
            cx.notify();
            return;
        }
        let admitted = self.handle.editor().metadata.clone();
        self.repeat_reconnect = None;
        if !self.prepare_ordinary_process_or_repeat(cx, admitted, Some(serial), Some(attempt)) {
            self.cancel_process_intent();
        }
        cx.notify();
    }

    pub(super) fn connection_action(&mut self, connect: bool, cx: &mut Context<Self>) {
        self.invalidate_frame_candidate();
        if self.upload.busy {
            self.message = Notice::info("A device operation is still pending; wait and try again");
            cx.notify();
            return;
        }
        if connect && !self.handle.device().connection.configured {
            self.upload.message =
                "No device profile configured. Load and Configure a reviewed setup first.".into();
            return;
        }
        let repeat = connect
            .then(|| self.upload.attempt.clone())
            .flatten()
            .filter(|attempt| {
                self.process_preparation_cancel.is_some()
                    && self.processing_repeat
                        == Some((attempt.attempt_id, attempt.connection_epoch))
                    && self.upload.candidate.is_some()
            });
        let repeat_serial = repeat.as_ref().map(|attempt| {
            let serial = self.reserve_repeat_preparation();
            self.repeat_reconnect = Some((serial, attempt.clone()));
            serial
        });
        let command = if connect {
            cmd::Command::ConnectDevice(cmd::ConnectDeviceArgs {
                expected_connection_epoch: repeat.as_ref().map(|attempt| attempt.connection_epoch),
            })
        } else {
            cmd::Command::DisconnectDevice(cmd::NoArgs {})
        };
        self.invalidate_upload_candidate();
        self.upload.busy = true;
        let handle = self.handle.clone();
        cx.spawn(async move |view, cx| {
            let reply = cx
                .background_executor()
                .spawn(async move { handle.request(command) })
                .await;
            let _ = view.update(cx, |studio, cx| {
                if repeat_serial.is_some_and(|serial| !studio.process_completion_current(serial)) {
                    return;
                }
                studio.upload.busy = false;
                studio.upload.message = if reply.ok {
                    if connect {
                        "Connection requested; inspect local status"
                    } else {
                        "Disconnect requested"
                    }
                    .into()
                } else {
                    reply.error.unwrap_or_else(|| "Device action failed".into())
                };
                if !reply.ok {
                    if repeat_serial.is_some() {
                        studio.cancel_process_intent();
                    }
                    studio.message = Notice::error(studio.upload.message.clone());
                }
                studio.resume_repeat_reconnect(cx);
                cx.notify();
            });
        })
        .detach();
    }
}
