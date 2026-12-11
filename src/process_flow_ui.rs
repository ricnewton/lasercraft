//! Preparing, framing, uploading and controlling a job, from Process to Start.
use super::*;

impl Studio {
    pub(super) fn request_candidate_provenance(&mut self, offset: usize, cx: &mut Context<Self>) {
        let Some(ticket) = self.upload.begin_provenance_page(
            offset,
            &self.metadata.document_id,
            self.metadata.revision,
        ) else {
            return;
        };
        let handle = self.handle.clone();
        let candidate = self.upload.candidate.as_ref().unwrap().clone();
        cx.spawn(async move |view, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    handle
                        .get_upload_candidate_provenance(
                            &candidate.candidate_id,
                            &candidate.document_id,
                            candidate.revision,
                            offset,
                        )
                        .map_err(|error| {
                            if error.code == "provenance_unavailable" {
                                "No settings source was saved for this job".into()
                            } else {
                                format!("Could not load the settings source: {error}")
                            }
                        })
                })
                .await;
            let _ = view.update(cx, |studio, cx| {
                if studio.upload.finish_provenance_page(
                    &ticket,
                    result,
                    &studio.metadata.document_id,
                    studio.metadata.revision,
                ) {
                    cx.notify();
                }
            });
        })
        .detach();
    }
    pub(super) fn candidate_provenance_panel(&self, cx: &mut Context<Self>) -> Div {
        let provenance = &self.upload.provenance;
        let page = provenance.pages.get(&provenance.offset);
        let mut panel = div().flex().flex_col().gap_2().child("Where the job's settings came from · library settings have not been tested on your machine").child(provenance.message.clone());
        if provenance.pending.is_some() {
            panel = panel.child("Loading settings source…");
        }
        if let Some(page) = page {
            panel = panel.child(format!(
                "{} saved assignments · page offset {} · attribution SHA-256 {}",
                page.attribution_count, page.offset, page.attribution_sha256
            ));
            let previous = provenance
                .pages
                .range(..page.offset)
                .next_back()
                .map(|(offset, _)| *offset);
            let next = page.next_offset;
            panel = panel.child(
                div()
                    .flex()
                    .gap_2()
                    .when_some(previous, |el, offset| {
                        el.child(
                            div()
                                .id("upload-provenance-previous")
                                .cursor_pointer()
                                .child("Previous recipe page")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.request_candidate_provenance(offset, cx);
                                    cx.notify();
                                })),
                        )
                    })
                    .when_some(next, |el, offset| {
                        el.child(
                            div()
                                .id("upload-provenance-next")
                                .cursor_pointer()
                                .child("Next recipe page")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.request_candidate_provenance(offset, cx);
                                    cx.notify();
                                })),
                        )
                    }),
            );
            if !page.entries.is_empty() || !page.fill_entries.is_empty() {
                let mut records = div()
                    .id("upload-provenance-records")
                    .h(px(280.))
                    .min_h(px(280.))
                    .flex_shrink_0()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .overflow_y_scroll()
                    .on_scroll_wheel(|_, _, cx| cx.stop_propagation());
                for entry in &page.entries {
                    records = records.child(div().flex_shrink_0().flex().flex_col().gap_2()
                        .child(format!("Source #{} · {:?} · power {}% · speed {} mm/s · {} passes · recipe variant {}", entry.shape_id, entry.mode, entry.applied_settings.power_percent, entry.applied_settings.speed_mm_s, entry.applied_settings.passes, entry.variant_id))
                        .child(format!("Exact recipe key: {:?}", entry.recipe_key))
                        .child(format!("Snapshot {} · manifest {} · detail {} · recipe {}", entry.catalogue_snapshot_sha256, entry.source_manifest_sha256, entry.source_detail_sha256, entry.recipe_sha256)));
                }
                for entry in &page.fill_entries {
                    use lasercraft::material_context::ProfileOrigin;
                    let settings = &entry.applied_settings;
                    let origin = match &entry.origin {
                        ProfileOrigin::SoftwareDefault => "Software default",
                        ProfileOrigin::Custom => "User-defined",
                        ProfileOrigin::OfficialRecipe { .. } => "Material recipe",
                    };
                    let mut record = div().flex_shrink_0().flex().flex_col().gap_2()
                        .child(format!("Source #{} · Engrave · power {}% · speed {} mm/s · {} passes · {} lines per cm", entry.shape_id, settings.power_percent, settings.speed_mm_s, settings.passes, settings.density_lines_per_cm))
                        .child(origin);
                    if let ProfileOrigin::OfficialRecipe { provenance } = &entry.origin {
                        record = record
                            .child(format!(
                                "Exact recipe key: {:?} · variant {}",
                                provenance.recipe_key, provenance.variant_id
                            ))
                            .child(format!(
                                "Snapshot {} · manifest {} · detail {} · recipe {}",
                                provenance.catalogue_snapshot_sha256,
                                provenance.source_manifest_sha256,
                                provenance.source_detail_sha256,
                                provenance.recipe_sha256
                            ));
                    }
                    records = records.child(record);
                }
                panel = panel.child(records);
            }
        }
        panel
    }

    pub(super) fn prepare_upload(&mut self, cx: &mut Context<Self>) {
        if self.upload.mode == PreparationMode::Offline {
            self.prepare_ordinary_process(cx);
            return;
        }
        if !self
            .automatic_distance
            .ready(self.upload.setup.distance_mm().ok())
        {
            self.upload.message = "Finish or review the accepted Distance before Process".into();
            return;
        }
        if self.text_creation.active {
            self.upload.message = "Accept or Cancel the text draft before preparation".into();
            return;
        }
        if self.editor_settings_pending() {
            self.upload.message = "Return to Design and Apply processing settings first".into();
            return;
        }
        if self.upload.busy {
            return;
        }
        let retained = if self.upload.mode == PreparationMode::RetainedPlacement {
            self.observe_placement();
            let distance = match self.upload.setup.distance_mm() {
                Ok(value) => value,
                Err(error) => {
                    self.upload.message = error.into();
                    return;
                }
            };
            let epoch = self.handle.device().connection.epoch;
            let (id, capsule) = match self.placement.ready(epoch, distance) {
                Ok(value) => value,
                Err(error) => {
                    self.upload.message = error.into();
                    return;
                }
            };
            let Some(accessories) = self.upload.accessories else {
                self.upload.message = "Choose explicitly reviewed accessories".into();
                return;
            };
            let material = self.upload.material.unwrap_or_default();
            Some((
                id,
                epoch,
                capsule,
                lasercraft::job::PlanarSetupProfile::M1Ultra20WExplicitPlanar(accessories),
                material,
            ))
        } else {
            None
        };
        let offline_context = if retained.is_none() {
            match self.upload.context() {
                Ok(context) => Some(context),
                Err(error) => {
                    self.upload.message = error.into();
                    return;
                }
            }
        } else {
            None
        };
        let current = self.handle.editor().metadata.clone();
        if current.document_id != self.metadata.document_id
            || current.revision != self.metadata.revision
        {
            self.refresh();
            self.upload.message = "Document changed; review setup again".into();
            return;
        }
        self.invalidate_upload_candidate();
        let context_generation = self.upload.context_generation;
        self.upload.busy = true;
        self.upload.message = "Preparing shared path and local archive; no device send".into();
        let handle = self.handle.clone();
        let document_id = self.metadata.document_id.clone();
        let revision = self.metadata.revision;
        cx.spawn(async move |view, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let retained_program = if let Some((observation_id,epoch,capsule,profile,material))=retained {
                        let head=lasercraft::placement_evidence::ReviewedInstalledHead {driving:3,drived:41,driving_lock:1,driving_error:0};
                        let setup=handle.adopt_current_placement_observation(&observation_id,epoch,head,&capsule).map_err(|error|error.to_string())?;
                        let review=handle.prepare_upload_with_placement(&document_id,revision,&setup.setup_id,profile,material).map_err(|error|error.to_string())?;
                        let program=handle.placement_candidate_gcode(&review.candidate.candidate_id,&setup.setup_id,epoch).map_err(|error|error.to_string())?;
                        Some(program)
                    } else {None};
                    let context=retained_program.as_ref().map(|(review,_)|review.candidate.context).or(offline_context).ok_or("Missing preparation context")?;
                    let reply = handle.request(CommandRequest {
                        command: cmd::Command::BeginPreparedPreview(cmd::PrepareJobArgs { context }),
                        expected_document_id: Some(document_id.clone()),
                        expected_revision: Some(revision),
                        discard_document_id: None,
                    });
                    if !reply.ok {
                        return Err(reply
                            .error
                            .unwrap_or_else(|| "Shared preview failed".into()));
                    }
                    let response = reply
                        .result
                        .as_ref()
                        .and_then(|result| result.get("prepared_preview"));
                    let generation = response
                        .and_then(|value| value.get("generation"))
                        .and_then(|value| value.as_str())
                        .ok_or("Missing shared preview generation")?
                        .to_owned();
                    let hash = response
                        .and_then(|value| value.get("gcode_sha256"))
                        .and_then(|value| value.as_str())
                        .ok_or("Missing shared preview hash")?
                        .to_owned();
                    let candidate = if let Some((review,_))=&retained_program {review.candidate.clone()} else {handle.prepare_upload(&document_id,revision,context).map_err(|error|error.to_string())?};
                    let view = handle
                        .prepared_preview_data()
                        .ok_or("Shared preview closed during preparation")?;
                    if view.snapshot.generation != generation
                        || view.snapshot.gcode_sha256 != hash
                        || view.snapshot.context != context
                        || candidate.gcode_sha256 != hash
                    {
                        return Err("The preview and job differ; prepare again".into());
                    }
                    if let Some((review,_))=&retained_program {
                        let current=handle.placement_candidate_review(&candidate.candidate_id).map_err(|error|error.to_string())?;
                        if current.candidate!=review.candidate || current.setup.setup_id!=review.setup.setup_id {return Err("The job changed while the preview was loading; prepare again".into());}
                    }
                    Ok((candidate, view, retained_program))
                })
                .await;
            let _ = view.update(cx, |studio, cx| {
                studio.upload.busy = false;
                studio.refresh();
                match result {
                    Ok((candidate, preview, retained_program)) => {
                        studio.upload.message = if studio.accept_preparation(context_generation,candidate,preview,retained_program) {
                            "Job prepared. Check the preview and the full machine program before you mark the job as reviewed."
                        } else {"The design, placement or setup changed; prepare the job again"}.into();
                    }
                    Err(error) => studio.upload.message = format!("Prepare: {error}"),
                }
                studio.request_candidate_provenance(0, cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn prepare_ordinary_process(&mut self, cx: &mut Context<Self>) {
        let admitted = self.handle.editor().metadata.clone();
        self.prepare_ordinary_process_admitted(cx, admitted, None);
    }

    pub(super) fn prepare_ordinary_process_admitted(
        &mut self,
        cx: &mut Context<Self>,
        admitted: SessionMetadata,
        process_intent: Option<u64>,
    ) -> bool {
        self.prepare_ordinary_process_or_repeat(cx, admitted, process_intent, None)
    }

    pub(super) fn process_again_available(&self) -> bool {
        !self.upload.busy
            && !self.upload.begin_pending
            && self.upload.pending_control.is_none()
            && self.processing_command_pending.is_none()
            && self.upload.candidate.is_none()
            && self.upload.attempt.as_ref().is_some_and(|attempt| {
                ordinary_process_ui::repeat_terminal_matches(
                    attempt,
                    self.processing_status.as_ref(),
                    &self.metadata.document_id,
                    self.metadata.revision,
                    &self.handle.device().connection,
                ) && self
                    .handle
                    .repeat_connection_epoch(attempt.attempt_id, attempt.connection_epoch)
                    .is_ok()
            })
    }

    pub(super) fn reserve_repeat_preparation(&mut self) -> u64 {
        self.process_intent_serial = self.process_intent_serial.wrapping_add(1);
        let serial = self.process_intent_serial;
        self.active_process_intent = Some(serial);
        self.process_preparation_cancel
            .get_or_insert_with(|| Arc::new(Default::default()));
        serial
    }

    pub(super) fn process_again(&mut self, cx: &mut Context<Self>) {
        self.processing_repeat = self
            .upload
            .attempt
            .as_ref()
            .map(|attempt| (attempt.attempt_id, attempt.connection_epoch));
        if !self.process_again_available() {
            self.upload.message = "The completed attempt changed; return to the editor".into();
            return;
        }
        let admitted = self.handle.editor().metadata.clone();
        let attempt = self.upload.attempt.clone();
        let serial = self.reserve_repeat_preparation();
        if !self.prepare_ordinary_process_or_repeat(cx, admitted, Some(serial), attempt) {
            self.release_process_reservation(serial);
            if let Some(cancellation) = self.process_preparation_cancel.take() {
                self.handle.cancel_process_preparation(&cancellation);
            }
        }
    }

    pub(super) fn prepare_ordinary_process_or_repeat(
        &mut self,
        cx: &mut Context<Self>,
        admitted: SessionMetadata,
        process_intent: Option<u64>,
        repeat: Option<lasercraft::upload_attempt::UploadAttemptSnapshot>,
    ) -> bool {
        if !self
            .automatic_distance
            .ready(self.upload.setup.distance_mm().ok())
        {
            self.upload.message = "Finish or review the accepted Distance before Process".into();
            return false;
        }
        if self.upload.busy || self.text_creation.active || self.editor_settings_pending() {
            self.upload.message = "Finish the current edit before Process".into();
            return false;
        }
        self.upload
            .observe_connection(self.handle.device().connection.clone());
        let selection = match self.upload.ordinary_selection() {
            Ok(selection) => selection,
            Err(error) => {
                self.upload.message = error.into();
                return false;
            }
        };
        let (selection_revision, selection, needs_set) =
            match self.ordinary_process.prepare_plan(selection) {
                Ok(plan) => plan,
                Err(error) => {
                    self.upload.message = error.into();
                    return false;
                }
            };
        if repeat.is_some() && (needs_set || self.ordinary_process.dirty) {
            self.upload.message = "Process settings changed; return to the editor".into();
            return false;
        }
        let Some(distance_revision) = self
            .automatic_distance
            .current
            .as_ref()
            .map(|value| value.revision)
        else {
            self.upload.message = "Wait for current Distance status before Process".into();
            return false;
        };
        if admitted.document_id != self.metadata.document_id
            || admitted.revision != self.metadata.revision
        {
            self.refresh();
            self.publish_ordinary_feedback(
                self.ordinary_process.generation,
                &admitted.document_id,
                "Design changed; review Process again".into(),
            );
            return false;
        }
        self.invalidate_upload_candidate();
        let context_generation = self.upload.context_generation;
        let selection_generation = self.ordinary_process.begin_prepare();
        self.upload.busy = true;
        self.ordinary_feedback_binding = None;
        self.publish_ordinary_feedback(
            selection_generation,
            &admitted.document_id,
            "Preparing Process path and preview…".into(),
        );
        let handle = self.handle.clone();
        let cancellation = Arc::clone(
            self.process_preparation_cancel
                .get_or_insert_with(|| Arc::new(Default::default())),
        );
        let document_id = self.metadata.document_id.clone();
        let revision = self.metadata.revision;
        cx.spawn(async move |view, cx| {
            let requested_document_id = document_id.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let selected_revision = if needs_set {
                        handle
                            .set_ordinary_process_context(
                                &requested_document_id,
                                revision,
                                selection,
                                selection_revision,
                            )
                            .map_err(|error| error.to_string())?
                            .selection_revision
                    } else {
                        selection_revision
                    };
                    let prepared = if let Some(attempt) = repeat.as_ref() {
                        handle
                            .prepare_ordinary_process_again_cancelable(attempt, Some(&cancellation))
                    } else {
                        handle.prepare_ordinary_process_cancelable(
                            &requested_document_id,
                            revision,
                            selected_revision,
                            distance_revision,
                            &cancellation,
                        )
                    }
                    .map_err(|error| error.to_string())?;
                    let candidate = prepared.candidate;
                    if candidate
                        .ordinary_process_binding
                        .as_ref()
                        .map(|binding| binding.selection)
                        != Some(selection)
                        || candidate
                            .preparation_distance
                            .as_ref()
                            .map(|binding| binding.preparation_revision)
                            != Some(distance_revision)
                        || candidate.gcode_sha256 != prepared.prepared_preview.gcode_sha256
                    {
                        return Err("The job and preview changed; prepare again".to_string());
                    }
                    let preview = handle
                        .prepared_preview_data()
                        .ok_or("Shared Process preview closed during preparation")?;
                    if preview.snapshot != prepared.prepared_preview {
                        return Err("Process preview changed during preparation".to_string());
                    }
                    Ok((candidate, preview, selected_revision))
                })
                .await;
            let _ = view.update(cx, |studio, cx| {
                if !studio.begin_process_completion(
                    process_intent,
                    selection_generation,
                    &document_id,
                ) {
                    cx.notify();
                    return;
                }
                if let Ok((_, _, selected_revision)) = &result {
                    studio.ordinary_process.accepted(
                        selection_generation,
                        *selected_revision,
                        selection,
                    );
                }
                match result {
                    Ok((candidate, preview, _)) => {
                        let accepted =
                            studio.accept_preparation(context_generation, candidate, preview, None);
                        studio.upload.busy = false;
                        studio.publish_ordinary_feedback(
                            selection_generation,
                            &document_id,
                            if accepted {
                                "Process path and preview prepared; review before Start".into()
                            } else {
                                "Design, Distance or setup changed; prepare Process again".into()
                            },
                        );
                        if accepted {
                            studio.request_candidate_provenance(0, cx);
                        }
                    }
                    Err(error) => {
                        studio.refuse_ordinary_preparation(
                            selection_generation,
                            &document_id,
                            error,
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
        true
    }

    pub(super) fn accept_preparation(
        &mut self,
        generation: u64,
        candidate: lasercraft::upload_attempt::UploadCandidateSummary,
        preview: lasercraft::playback::LocalPlaybackView,
        retained: Option<(
            lasercraft::placement_setup::PlacementCandidateReview,
            String,
        )>,
    ) -> bool {
        let snapshot = self.handle.job().upload_review();
        self.accept_preparation_with_snapshot(generation, candidate, preview, retained, snapshot)
    }

    pub(super) fn accept_preparation_with_snapshot(
        &mut self,
        generation: u64,
        candidate: lasercraft::upload_attempt::UploadCandidateSummary,
        preview: lasercraft::playback::LocalPlaybackView,
        retained: Option<(
            lasercraft::placement_setup::PlacementCandidateReview,
            String,
        )>,
        snapshot: UploadReviewSnapshot,
    ) -> bool {
        if self.editor_settings_pending()
            || self.text_creation.active
            || generation != self.upload.context_generation
        {
            return false;
        }
        if let Some(ordinary) = candidate.ordinary_process_binding.as_ref() {
            let distance = candidate.preparation_distance.as_ref();
            if self.ordinary_process.dirty
                || self.ordinary_process.conflict
                || self.ordinary_process.pending
                || self
                    .ordinary_process
                    .observed
                    .as_ref()
                    .is_none_or(|observed| {
                        observed.revision != ordinary.selection_revision
                            || observed.selection != Some(ordinary.selection)
                    })
                || self.automatic_distance.status_uncertain
                || distance.is_none_or(|distance| {
                    self.automatic_distance
                        .current
                        .as_ref()
                        .is_none_or(|current| {
                            !matches_current_distance(distance, current, &self.metadata.document_id)
                        })
                })
                || !matches_current_connection(
                    ordinary.offline_connection,
                    self.upload
                        .connection
                        .as_ref()
                        .map(|connection| (connection.state, connection.epoch)),
                )
            {
                return false;
            }
        }
        let (current, shared_candidate, shared_preview) = snapshot;
        if current.document_id != candidate.document_id
            || current.revision != candidate.revision
            || shared_candidate.as_ref() != Some(&candidate)
            || !shared_preview.as_ref().is_some_and(|view| {
                view.snapshot.generation == preview.snapshot.generation
                    && view.snapshot.gcode_sha256 == candidate.gcode_sha256
            })
        {
            return false;
        }
        let accepted = if let Some((review, gcode)) = retained {
            let Ok(current) = self
                .handle
                .placement_candidate_review(&candidate.candidate_id)
            else {
                return false;
            };
            if current.candidate != candidate
                || current.setup.setup_id != review.setup.setup_id
                || review.candidate != candidate
            {
                return false;
            }
            self.upload.accept_placed(
                &self.document,
                review,
                gcode,
                generation,
                &self.metadata.document_id,
                self.metadata.revision,
            )
        } else {
            if self.upload.mode != PreparationMode::Offline {
                return false;
            }
            self.upload.accept_prepared(
                &self.document,
                candidate,
                generation,
                &self.metadata.document_id,
                self.metadata.revision,
            )
        };
        accepted
            && self.upload.accept_preview(
                preview,
                generation,
                &self.metadata.document_id,
                self.metadata.revision,
            )
    }

    pub(super) fn selected_frame_ids(&self) -> Vec<u64> {
        // Match the shared regional planner's active-document Output scope.
        let mut ids: Vec<_> = self
            .document
            .output_shapes(lasercraft::output::OutputScope::PRIMARY)
            .map(Shape::id)
            .collect();
        ids.sort_unstable();
        ids
    }
    pub(super) fn invalidate_frame_candidate(&mut self) {
        self.local_frame.withdraw(&self.handle);
        self.framing.invalidate_preparation();
    }
    pub(super) fn read_frame_position(&mut self, cx: &mut Context<Self>) {
        self.invalidate_frame_candidate();
        let connection = self.handle.device().connection.clone();
        self.framing.observe_connection(connection.clone());
        if self.framing.position_read_pending
            || connection.state != lasercraft::device::ConnectionState::Connected
            || connection.pending_operation.is_some()
        {
            self.framing.message = "Connect an idle guest session before reading position".into();
            return;
        }
        self.framing.position_read_pending = true;
        let epoch = connection.epoch;
        let handle = self.handle.clone();
        cx.spawn(async move |view, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { handle.refresh_frame_position(epoch) })
                .await;
            let _ = view.update(cx, |studio, cx| {
                if studio.handle.device().connection.epoch != epoch {
                    return;
                }
                studio.framing.position_read_pending = false;
                studio.framing.message = match result {
                    // Pending/failed/ready guidance comes from the observed state.
                    // Do not leave a queued message under a completed refusal.
                    Ok(_) => String::new(),
                    Err(error)
                        if error.code == "device_busy" && studio.retry_frame_queue_when_busy() =>
                    {
                        String::new()
                    }
                    Err(error) => format!("Position read: {error}"),
                };
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn prepare_frame(&mut self, cx: &mut Context<Self>) {
        if self.editor_settings_pending()
            || self.text_creation.active
            || self.file_busy
            || self.local_frame.defer_slot_absence()
        {
            self.framing.message =
                "Finish pending edits or current frame attempt before preparing".into();
            return;
        }
        let current = self.handle.editor().metadata.clone();
        if current.document_id != self.metadata.document_id
            || current.revision != self.metadata.revision
        {
            self.refresh();
            self.framing.message = "Document changed; prepare the entire design again".into();
            return;
        }
        let selected_ids = self.selected_frame_ids();
        let epoch = self.handle.device().connection.epoch;
        let Some(ticket) = self.framing.reserve_prepare(
            &current.document_id,
            current.revision,
            &selected_ids,
            epoch,
        ) else {
            self.framing.message =
                "Read a fresh position and retain a nonempty design before preparing".into();
            return;
        };
        let observation_id = self
            .framing
            .observed_position
            .as_ref()
            .and_then(|snapshot| snapshot.observation.as_ref())
            .map(|position| position.observation_id.clone())
            .unwrap();
        self.local_frame.withdraw(&self.handle);
        let speed = self.framing.speed_mm_s;
        let mode = self.framing.region_mode;
        let gap_mm = self.framing.region_gap_mm;
        let document_id = current.document_id;
        let revision = current.revision;
        let handle = self.handle.clone();
        self.framing.message.clear();
        cx.spawn(async move |view, cx| {
            let result = cx.background_executor().spawn(async move {
                let candidate = handle.prepare_observed_regional_frame_candidate(&document_id, revision,
                    mode, gap_mm, speed, &observation_id, epoch)?;
                let program = handle.get_frame_candidate_program(&candidate.candidate_id, &document_id, revision)?;
                if program.candidate != candidate || !framing_ui::valid_program(&program) { return Err(lasercraft::automation::ActionError::new("stale_frame_candidate", "Exact frame program changed or exceeded the review bound")); }
                Ok(program)
            }).await;
            let _ = view.update(cx, |studio, cx| {
                studio.refresh();
                if !studio.framing.pending_preparation_is(&ticket) { return; }
                match result {
                    Ok(program) => {
                        // Ready needs no message: the guidance and preview say so.
                        if studio.framing.accept_prepared(&ticket, program.candidate,
                            &studio.metadata.document_id, studio.metadata.revision,
                            &studio.selected_frame_ids(), studio.handle.device().connection.epoch) {
                            studio.framing.program = Some(program.gcode);
                            studio.framing.message.clear();
                            studio.remember_frame_preview();
                        } else {
                            studio.framing.message = "The design, frame area, connection or head position changed. Press Start framing to try again.".into();
                        }
                    }
                    Err(error) => {
                        studio.framing.fail_prepared(&ticket);
                        studio.framing.message = framing_ui::preparation_error_message(&error);
                    }
                }
                cx.notify();
            });
        }).detach();
    }

    pub(super) fn observe_frame(&mut self) -> bool {
        let mut changed = false;
        let job = self.handle.job();
        let device = self.handle.device();
        if let Some(attempt) = device.frame.clone() {
            self.local_frame.observe_attempt(&attempt);
            changed |= self.framing.observe_shared_attempt(attempt);
            // The device finished the outline: go back to Start framing.
            if self.scene == Scene::Framing
                && self.frame_queue.is_none()
                && self.framing.device_finished()
            {
                self.start_frame_queue();
            }
        }
        let connection = device.connection.clone();
        if self.local_frame.token_current(&job) == Some(false)
            || !self.local_frame.binding_current(
                &job.metadata,
                self.framing.candidate.as_ref(),
                connection.epoch,
                connection.state,
                self.framing.generation(),
            )
        {
            self.local_frame.withdraw(&self.handle);
            changed = true;
        }
        changed |= self.framing.observe_connection(connection);
        let position = self.handle.frame_position_status();
        let previous = self
            .framing
            .observed_position
            .as_ref()
            .and_then(|v| v.observation.as_ref())
            .map(|v| (&v.observation_id, &v.parsed_response_sha256));
        let incoming = position
            .observation
            .as_ref()
            .map(|v| (&v.observation_id, &v.parsed_response_sha256));
        if previous != incoming
            && self
                .local_frame
                .position_change_invalidates(incoming.is_some())
        {
            self.local_frame.withdraw(&self.handle);
        }
        if incoming.is_some() || !self.local_frame.defer_slot_absence() {
            changed |= self.framing.observe_position(position);
        }
        let before = self.local_frame.runtime.clone();
        let before_message = self.local_frame.runtime_message.clone();
        match self.handle.runtime_admission_review() {
            Ok(summary) => {
                if self.local_frame.runtime_replaced(&summary) {
                    self.local_frame.withdraw(&self.handle);
                }
                if !self.local_frame.defer_slot_absence()
                    && !summary.fresh
                    && self.local_frame.phase != LocalFramePhase::None
                {
                    self.local_frame.withdraw(&self.handle);
                }
                self.local_frame.runtime = Some(summary);
            }
            Err(error) => {
                self.local_frame.runtime = None;
                self.local_frame.runtime_message = error.to_string();
                if !self.local_frame.defer_slot_absence()
                    && self.local_frame.phase != LocalFramePhase::None
                {
                    self.local_frame.withdraw(&self.handle);
                }
            }
        }
        changed
            || before != self.local_frame.runtime
            || before_message != self.local_frame.runtime_message
    }
    pub(super) fn read_frame_runtime(&mut self, cx: &mut Context<Self>) {
        let checks = self.local_frame.checks;
        self.local_frame.withdraw(&self.handle);
        self.local_frame.checks = checks;
        let epoch = self.handle.device().connection.epoch;
        let handle = self.handle.clone();
        cx.spawn(async move |view, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { handle.refresh_runtime_connected(epoch) })
                .await;
            let _ = view.update(cx, |studio, cx| {
                studio.local_frame.message = result.map_or_else(
                    |e| format!("Runtime read: {e}"),
                    |_| "Explicit runtime read queued; original admission time retained".into(),
                );
                studio.observe_frame();
                cx.notify();
            });
        })
        .detach();
    }
    pub(super) fn current_frame_review(&mut self) -> bool {
        self.observe_frame();
        let metadata = self.handle.editor().metadata.clone();
        let epoch = self.handle.device().connection.epoch;
        metadata.document_id == self.metadata.document_id
            && metadata.revision == self.metadata.revision
            && !self.editor_settings_pending()
            && !self.text_creation.active
            && !self.file_busy
            && self.framing.program.is_some()
            && self.framing.can_review(
                &metadata.document_id,
                metadata.revision,
                &self.selected_frame_ids(),
                epoch,
            )
    }
    pub(super) fn record_frame_review(&mut self) {
        if !self.current_frame_review() {
            self.local_frame.message =
                "Prepare and inspect the current entire-design program before review".into();
            return;
        }
        let candidate = self.framing.candidate.as_ref().unwrap().clone();
        let connection = self.handle.device().connection.clone();
        let digest = local_frame_ui::setup_digest(
            &candidate,
            &connection,
            self.local_frame.runtime.as_ref(),
            self.local_frame.checks,
        );
        if let Err(error) = self.local_frame.record(
            &self.handle,
            &candidate,
            connection.epoch,
            self.framing.generation(),
            &digest,
        ) {
            self.local_frame.message = format!("Frame review: {error}");
        }
    }
    pub(super) fn arm_frame_review(&mut self) {
        if !self.current_frame_review() {
            self.local_frame.message = "Review the frame for the whole design first".into();
            return;
        }
        let candidate = self.framing.candidate.as_ref().unwrap().clone();
        let epoch = self.handle.device().connection.epoch;
        if let Err(error) =
            self.local_frame
                .arm(&self.handle, &candidate, epoch, self.framing.generation())
        {
            self.local_frame.message = format!("Frame Arm: {error}");
        }
    }
    pub(super) fn begin_frame(&mut self, cx: &mut Context<Self>) {
        if self.frame_simulated_pending {
            self.framing.message = "Frame request pending; inspect its shared status".into();
            return;
        }
        if !self.current_frame_review() {
            self.framing.message = "Configure refused: current exact frame review required".into();
            return;
        }
        let candidate = self.framing.candidate.as_ref().unwrap().clone();
        let epoch = self.handle.device().connection.epoch;
        let attended = self.frame_details_open
            && !self.synthetic_simulator
            && self
                .local_frame
                .reserve_begin(&candidate, epoch, self.framing.generation());
        self.frame_simulated_pending = true;
        self.frame_start_requested = false;
        self.framing.message.clear();
        let simulated = self.synthetic_simulator;
        let handle = self.handle.clone();
        cx.spawn(async move |view, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    if simulated || attended {
                        handle.begin_frame(
                            &candidate.candidate_id,
                            &candidate.document_id,
                            candidate.revision,
                            epoch,
                        )
                    } else {
                        handle.begin_ordinary_frame(
                            &candidate.candidate_id,
                            &candidate.document_id,
                            candidate.revision,
                            epoch,
                        )
                    }
                })
                .await;
            let _ = view.update(cx, |studio, cx| {
                studio.frame_simulated_pending = false;
                match result {
                    Ok(attempt) => {
                        if attended {
                            studio.local_frame.observe_attempt(&attempt);
                        }
                        studio.framing.observe_shared_attempt(attempt);
                        studio.framing.message.clear();
                    }
                    Err(error) => {
                        studio.observe_frame();
                        studio.framing.message = format!(
                            "Framing setup failed: {error}; check device status before retrying"
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn frame_control(&mut self, kind: FrameControlKind, cx: &mut Context<Self>) {
        let epoch = self.handle.device().connection.epoch;
        let ticket = match kind {
            FrameControlKind::Stop => self.framing.reserve_stop(epoch),
            FrameControlKind::CancelTransfer => self.framing.reserve_cancel_transfer(epoch),
        };
        let Some(ticket) = ticket else {
            self.framing.message = match kind {
                FrameControlKind::Stop => {
                    "Stop is available only while the frame is being set up or ready"
                }
                FrameControlKind::CancelTransfer => {
                    "Transfer cancel is available only before configuration"
                }
            }
            .into();
            return;
        };
        if kind == FrameControlKind::CancelTransfer {
            self.local_frame.withdraw(&self.handle);
        }
        let handle = self.handle.clone();
        cx.spawn(async move |view, cx| {
            let result = cx.background_executor().spawn(async move {
                match kind {
                    FrameControlKind::Stop => handle.stop_frame(ticket.attempt_id, ticket.connection_epoch),
                    FrameControlKind::CancelTransfer => handle.cancel_frame_transfer(ticket.attempt_id, ticket.connection_epoch),
                }
            }).await;
            let _ = view.update(cx, |studio, cx| {
                if !studio.framing.finish_control(ticket) { return; }
                studio.framing.message = match result {
                    Ok(snapshot) => {
                        studio.framing.observe_shared_attempt(snapshot);
                        match kind {
                            FrameControlKind::Stop => "Stop sent; waiting for the machine to answer. Check that the head has stopped".into(),
                            FrameControlKind::CancelTransfer => "Cancelling sending; check the machine before you continue".into(),
                        }
                    }
                    Err(error) => format!("Frame control: {error}"),
                };
                cx.notify();
            });
        }).detach();
    }
    pub(super) fn invalidate_upload_candidate(&mut self) {
        self.local_upload.withdraw(&self.handle);
        self.upload.invalidate_candidate();
    }
    pub(super) fn change_upload_context(&mut self, edit: impl FnOnce(&mut UploadUi)) -> bool {
        if self.upload.begin_pending {
            return false;
        }
        self.cancel_process_intent();
        self.local_upload.withdraw(&self.handle);
        let changed = self.upload.update_context(edit);
        if changed && self.upload.mode == PreparationMode::Offline {
            self.ordinary_process.local_edit();
        }
        changed
    }
    pub(super) fn change_upload_mode(&mut self, mode: PreparationMode) {
        if self.upload.mode != mode && !self.upload.begin_pending {
            self.cancel_process_intent();
            self.local_upload.withdraw(&self.handle);
            self.upload.select_mode(mode);
        }
    }
    pub(super) fn change_upload_translation(&mut self, choice: TranslationChoice) {
        if self.upload.mode == PreparationMode::Offline
            && self.upload.setup.translation != choice
            && !self.upload.begin_pending
        {
            self.cancel_process_intent();
            self.local_upload.withdraw(&self.handle);
            if self.upload.select_translation(choice) {
                self.ordinary_process.local_edit();
            }
        }
    }
    pub(super) fn observe_local_upload(&mut self) -> bool {
        let phase = self.local_upload.phase;
        // The job snapshot is read before the device snapshot: candidate absence
        // after Begin is paired with its already-published exact accepted flight.
        let job = self.handle.job();
        let device = self.handle.device();
        let candidate = job.upload_candidate();
        if let Some(attempt) = device.upload.clone() {
            if self.upload.message == UPLOAD_PENDING {
                self.upload.message =
                    upload_request_feedback(attempt.outcome, attempt.error.as_deref());
            }
            self.local_upload.observe_attempt(&attempt);
        }
        let connection = &device.connection;
        if self.local_upload.token_current(&job) == Some(false)
            || !self.local_upload.binding_current(
                &job.metadata,
                candidate.as_ref(),
                connection.epoch,
                connection.state,
                self.upload.context_generation,
            )
        {
            self.local_upload.withdraw(&self.handle);
            self.local_upload.message = "Review cleared because the design or connection changed; any job already sent is unaffected".into();
        }
        let before = self.local_upload.runtime.clone();
        let before_message = self.local_upload.runtime_message.clone();
        match self.handle.runtime_admission_review() {
            Ok(summary) => {
                if !self.local_upload.consumed()
                    && (!summary.fresh || !summary.current_binding)
                    && !matches!(self.local_upload.phase, LocalUploadPhase::None)
                {
                    self.local_upload.withdraw(&self.handle);
                }
                self.local_upload.runtime = Some(summary);
            }
            Err(error) => {
                self.local_upload.runtime = None;
                self.local_upload.runtime_message = error.to_string();
                if !self.local_upload.defer_slot_absence()
                    && !matches!(self.local_upload.phase, LocalUploadPhase::None)
                {
                    self.local_upload.withdraw(&self.handle);
                }
            }
        }
        phase != self.local_upload.phase
            || before != self.local_upload.runtime
            || before_message != self.local_upload.runtime_message
    }
    pub(super) fn read_upload_runtime(&mut self, cx: &mut Context<Self>) {
        if self.upload.busy || self.upload.begin_pending {
            return;
        }
        let checks = self.local_upload.checks;
        self.local_upload.withdraw(&self.handle);
        self.local_upload.checks = checks; // Physical declarations were not renewed.
        let epoch = self.handle.device().connection.epoch;
        self.upload.busy = true;
        let handle = self.handle.clone();
        cx.spawn(async move |view, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { handle.refresh_runtime_connected(epoch) })
                .await;
            let _ = view.update(cx, |studio, cx| {
                studio.upload.busy = false;
                studio.local_upload.message = match result {
                    Ok(_) => {
                        "Runtime read requested; inspect original admission status before review"
                            .into()
                    }
                    Err(error) => format!("Runtime read: {error}"),
                };
                studio.observe_local_upload();
                cx.notify();
            });
        })
        .detach();
    }
    pub(super) fn record_upload_observations(&mut self, cx: &mut Context<Self>) {
        let Some(ticket) = self.upload.begin_observation_record() else {
            return;
        };
        let handle = self.handle.clone();
        cx.spawn(async move |view, cx| {
            let input = ticket.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    handle
                        .record_upload_operator_observation(
                            input.binding,
                            input.expected_revision,
                            input.observations,
                        )
                        .map_err(|error| error.to_string())
                })
                .await;
            let _ = view.update(cx, |studio, cx| {
                studio.upload.queue_observation_result(ticket, result);
                let current = studio.handle.published_operator_observation();
                if studio.upload.poll_operator_view(current) {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn record_upload_review(&mut self) {
        self.observe_local_upload();
        if self.upload.mode != PreparationMode::RetainedPlacement
            || !self.current_placed_review()
            || !self.upload.can_begin_retained(
                &self.document,
                &self.metadata.document_id,
                self.metadata.revision,
            )
            || self.editor_settings_pending()
            || self.text_creation.active
            || self.file_busy
        {
            self.local_upload.message = "Prepare and review the job first".into();
            return;
        }
        let Some(candidate) = self.upload.candidate.clone() else {
            return;
        };
        let Some(accessories) = self.upload.accessories else {
            return;
        };
        let epoch = self.handle.device().connection.epoch;
        if let Err(error) = self.local_upload.record(
            &self.handle,
            &candidate,
            epoch,
            self.upload.context_generation,
            accessories,
        ) {
            self.local_upload.message = format!("Local review: {error}");
        }
    }
    pub(super) fn arm_upload_review(&mut self) {
        self.observe_local_upload();
        if self.upload.mode != PreparationMode::RetainedPlacement
            || !self.current_placed_review()
            || !self.upload.can_begin_retained(
                &self.document,
                &self.metadata.document_id,
                self.metadata.revision,
            )
            || self.editor_settings_pending()
            || self.text_creation.active
            || self.file_busy
        {
            self.local_upload.message = "Review the job first".into();
            return;
        }
        let Some(candidate) = self.upload.candidate.clone() else {
            return;
        };
        let epoch = self.handle.device().connection.epoch;
        if let Err(error) = self.local_upload.arm(
            &self.handle,
            &candidate,
            epoch,
            self.upload.context_generation,
        ) {
            self.local_upload.message = format!("Arm: {error}");
        }
    }

    pub(super) fn begin_upload(&mut self, cx: &mut Context<Self>) {
        self.upload_admission_readiness = self.handle.upload_admission_readiness();
        if self.upload_admission_readiness != lasercraft::device::UploadAdmissionReadiness::Ready {
            self.upload.message = upload_admission_hint(self.upload_admission_readiness).into();
            return;
        }
        self.observe_local_upload();
        let current = self.handle.job().upload_review();
        self.upload
            .observe_review(current, &self.metadata.document_id, self.metadata.revision);
        let retained = self.upload.mode == PreparationMode::RetainedPlacement;
        let current = if retained {
            self.current_placed_review()
                && self.upload.can_begin_retained(
                    &self.document,
                    &self.metadata.document_id,
                    self.metadata.revision,
                )
        } else {
            self.upload.can_begin(
                &self.document,
                &self.metadata.document_id,
                self.metadata.revision,
            )
        };
        if !current || self.editor_settings_pending() || self.text_creation.active || self.file_busy
        {
            self.upload.message = "Review the job before sending it".into();
            return;
        }
        let candidate = self.upload.candidate.as_ref().unwrap().clone();
        let reviewed_picture = self.upload.preview.clone();
        let epoch = self.handle.device().connection.epoch;
        if retained
            && !self.synthetic_simulator
            && !self
                .local_upload
                .reserve_begin(&candidate, epoch, self.upload.context_generation)
        {
            self.upload.message =
                "Upload refused: record actual local review and Arm this exact candidate first"
                    .into();
            return;
        }
        self.setup_frozen.store(true, Ordering::Release);
        if let Some(inputs) = &self.setup_inputs {
            for input in inputs {
                input.update(cx, |state, cx| state.set_disabled(true, cx));
            }
        }
        self.upload.begin_pending = true;
        self.upload.busy = true;
        let policy = if self.synthetic_simulator {
            CompletionPolicy::SimulatedCut
        } else if !retained {
            CompletionPolicy::PhysicalProcess
        } else {
            CompletionPolicy::Configure
        };
        let handle = self.handle.clone();
        cx.spawn(async move |view, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    if !retained && policy == CompletionPolicy::PhysicalProcess {
                        handle.begin_ordinary_process(
                            &candidate.candidate_id,
                            &candidate.document_id,
                            candidate.revision,
                            epoch,
                        )
                    } else {
                        handle.begin_upload(
                            &candidate.candidate_id,
                            &candidate.document_id,
                            candidate.revision,
                            epoch,
                            policy,
                        )
                    }
                })
                .await;
            let _ = view.update(cx, |studio, cx| {
                studio.upload.busy = false;
                studio.upload.begin_pending = false;
                studio.setup_frozen.store(false, Ordering::Release);
                if let Some(inputs) = &studio.setup_inputs {
                    for input in inputs {
                        input.update(cx, |state, cx| state.set_disabled(false, cx));
                    }
                }
                match result {
                    Ok(attempt) => {
                        let latest = studio.handle.upload_status().unwrap_or(attempt);
                        let feedback =
                            upload_request_feedback(latest.outcome, latest.error.as_deref());
                        studio.local_upload.observe_attempt(&latest);
                        studio.attempt_picture = reviewed_picture
                            .filter(|picture| {
                                picture.candidate_id == latest.candidate.candidate_id
                                    && picture.gcode_sha256 == latest.candidate.gcode_sha256
                                    && picture.document_id == latest.candidate.document_id
                                    && picture.revision == latest.candidate.revision
                            })
                            .map(|picture| (latest.attempt_id, picture));
                        studio.upload.attempt = Some(latest);
                        studio.upload.invalidate_candidate(); // Intentional consumption, not withdrawal.
                        studio.upload.message = feedback;
                    }
                    Err(error) => {
                        studio.observe_local_upload();
                        if !studio.local_upload.consumed() {
                            studio.local_upload.withdraw(&studio.handle);
                        }
                        studio.upload.message = format!(
                            "Upload: {error}; inspect shared attempt status before another review"
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
    pub(super) fn refresh_processing_status(&mut self) -> bool {
        let processing = self.handle.device().processing.clone();
        self.observe_processing_status(processing)
    }
    pub(super) fn observe_processing_status(
        &mut self,
        snapshot: Option<ProcessingSnapshot>,
    ) -> bool {
        let settled_command = self
            .processing_command_pending
            .is_some_and(|pending| !pending.waiting_on(snapshot.as_ref()));
        if settled_command {
            self.processing_command_pending = None;
        }
        let clear_waiting = !self.upload.message.is_empty()
            && !current_process_operation(&self.upload.message, snapshot.as_ref());
        if clear_waiting {
            self.upload.message.clear();
        }
        if self.processing_status == snapshot {
            return clear_waiting || settled_command;
        }
        if snapshot.as_ref().is_none_or(|status| {
            status.state != "paused"
                || self.processing_continue != Some((status.attempt_id, status.connection_epoch))
        }) {
            self.processing_continue = None;
        }
        if snapshot.as_ref().is_none_or(|status| {
            !process_command_available("stop", &status.state)
                || self.processing_cancel != Some((status.attempt_id, status.connection_epoch))
        }) {
            self.processing_cancel = None;
        }
        // A fresh elapsed observation repaints the timer but does not dismiss
        // command feedback. Compare every other field, including attempt/epoch.
        let only_elapsed_changed = self
            .processing_status
            .as_ref()
            .zip(snapshot.as_ref())
            .is_some_and(|(previous, next)| {
                let mut previous = previous.clone();
                previous.elapsed = next.elapsed.clone();
                previous == *next
            });
        if !only_elapsed_changed {
            self.processing_feedback = None;
        }
        self.processing_status = snapshot;
        true
    }
    pub(super) fn acknowledge_processing_continue(&mut self) {
        if let Some(status) = self.processing_status.as_ref()
            && status.state == "paused"
            && self.processing_command_pending.is_none()
            && self.upload.candidate.is_none()
            && self
                .upload
                .attempt
                .as_ref()
                .is_some_and(|attempt| attempt.attempt_id == status.attempt_id)
        {
            self.processing_continue = Some((status.attempt_id, status.connection_epoch));
        }
    }
    pub(super) fn confirm_processing_cancel(&mut self, cx: &mut Context<Self>) {
        let confirm = self.processing_cancel.take();
        if self
            .processing_status
            .as_ref()
            .is_some_and(|status| confirm == Some((status.attempt_id, status.connection_epoch)))
        {
            self.close_after_process = self.processing_close == confirm;
            self.processing_command("stop", cx);
        }
        cx.notify();
    }

    pub(super) fn processing_command(&mut self, command: &'static str, cx: &mut Context<Self>) {
        if self.processing_command_pending.is_some() {
            return;
        }
        let Some(status) = self.processing_status.as_ref() else {
            self.upload.message = "No current processing attempt".into();
            return;
        };
        if !process_command_available(command, &status.state) {
            return;
        }
        let attempt_id = status.attempt_id;
        let expected_connection_epoch = status.connection_epoch;
        self.processing_command_serial = self.processing_command_serial.wrapping_add(1);
        let ticket = PendingProcessCommand {
            serial: self.processing_command_serial,
            attempt_id,
            epoch: expected_connection_epoch,
            command,
        };
        self.processing_command_pending = Some(ticket);
        self.processing_feedback = None;
        let handle = self.handle.clone();
        cx.spawn(async move |view, cx| {
            let reply = cx
                .background_executor()
                .spawn(async move {
                    handle.request(CommandRequest {
                        command: cmd::Command::ProcessingCommand(cmd::ProcessingCommandArgs {
                            attempt_id,
                            expected_connection_epoch,
                            command: command.into(),
                        }),
                        expected_document_id: None,
                        expected_revision: None,
                        discard_document_id: None,
                    })
                })
                .await;
            let _ = view.update(cx, |studio, cx| {
                let changed = studio.refresh_processing_status();
                if changed {
                    cx.notify();
                }
                if studio.processing_command_pending != Some(ticket) {
                    return;
                }
                studio.upload.message = if reply.ok {
                    format!("{command} requested; waiting for machine state")
                } else {
                    studio.processing_command_pending = None;
                    studio.processing_feedback = Some((
                        attempt_id,
                        expected_connection_epoch,
                        if command == "pause" {
                            "Pause could not be requested. Check the connection and retry."
                        } else {
                            "Cancellation could not be requested. Check the connection and retry."
                        },
                    ));
                    reply.error.unwrap_or_else(|| format!("{command} refused"))
                };
                studio.refresh_processing_status();
                cx.notify();
            });
        })
        .detach();
    }
    pub(super) fn control_prepared(
        &mut self,
        command: PlaybackCommand,
        cx: &mut Context<Self>,
    ) -> bool {
        self.process_scrub = None;
        self.process_playback_open = false;
        self.control_prepared_owned(command, None, cx)
    }
    pub(super) fn control_prepared_owned(
        &mut self,
        command: PlaybackCommand,
        scrub_id: Option<u64>,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.current_placed_review() {
            return false;
        }
        if self.upload.pending_control.is_some() {
            self.upload.message = "Viewer control pending; wait for its result".into();
            return false;
        }
        let current = self.handle.job().upload_review();
        self.upload
            .observe_review(current, &self.metadata.document_id, self.metadata.revision);
        let Some(binding) = self.upload.preview.as_ref() else {
            self.upload.message = "Shared viewer changed; prepare again".into();
            return false;
        };
        if let Some(id) = scrub_id {
            let current = self.process_scrub_binding();
            if !self.process_scrub.as_ref().is_some_and(|scrub| {
                scrub.id == id
                    && current.as_ref().is_some_and(|(binding, revision)| {
                        *binding == scrub.binding && *revision == scrub.revision
                    })
            }) {
                self.process_scrub = None;
                return false;
            }
        }
        let snapshot = &binding.view.snapshot;
        let handle = self.handle.clone();
        let document_id = self.metadata.document_id.clone();
        let revision = self.metadata.revision;
        let generation = snapshot.generation.clone();
        let control_revision = snapshot.control_revision;
        let Some(ticket) = self.upload.reserve_control() else {
            return false;
        };
        self.upload.message = "Applying local viewer control…".into();
        cx.spawn(async move |view, cx| {
            let reply = cx
                .background_executor()
                .spawn(async move {
                    handle.request(CommandRequest {
                        command: cmd::Command::ControlPreparedPreview(cmd::PlaybackControlArgs {
                            expected_generation: generation,
                            expected_control_revision: control_revision,
                            command,
                        }),
                        expected_document_id: Some(document_id),
                        expected_revision: Some(revision),
                        discard_document_id: None,
                    })
                })
                .await;
            let _ = view.update(cx, |studio, cx| {
                if !studio.upload.finish_control(&ticket) {
                    studio.cancel_process_scrub(scrub_id);
                    return;
                }
                let scrub_ack = reply
                    .result
                    .as_ref()
                    .and_then(|result| result.get("prepared_preview"))
                    .and_then(|snapshot| snapshot.get("control_revision"))
                    .and_then(serde_json::Value::as_u64);
                studio.retain_process_scrub_ack(scrub_id, reply.ok.then_some(scrub_ack).flatten());
                if !studio.observe_control_review(scrub_id, studio.handle.job().upload_review()) {
                    studio.upload.message = "The preview or job changed; prepare again".into();
                    cx.notify();
                    return;
                }
                studio.resume_process_scrub(cx);
                studio.upload.message = if reply.ok {
                    "Preview updated; this does not show what the machine did".into()
                } else {
                    reply
                        .error
                        .unwrap_or_else(|| "Viewer control failed".into())
                };
                if studio.upload.back_requested {
                    if reply.ok {
                        studio.request_upload_back(cx);
                    } else {
                        studio.upload.back_requested = false;
                        studio.upload.back_pause_issued = false;
                    }
                }
                cx.notify();
            });
        })
        .detach();
        true
    }
    pub(super) fn begin_process_escape(&mut self) -> bool {
        if self.file_dialog_open {
            return false;
        }
        if self.process_playback_open || self.process_scrub.is_some() {
            self.process_playback_open = false;
            self.process_scrub = None;
            return false;
        }
        self.begin_upload_back()
    }
    pub(super) fn request_process_escape(&mut self, cx: &mut Context<Self>) {
        if self.begin_process_escape() {
            self.pause_for_back(cx);
        }
    }

    pub(super) fn request_upload_back(&mut self, cx: &mut Context<Self>) {
        if self.begin_upload_back() {
            self.pause_for_back(cx);
        }
    }

    /// Back closes a playing viewer after its Pause is acknowledged.
    pub(super) fn pause_for_back(&mut self, cx: &mut Context<Self>) {
        if self.control_prepared(PlaybackCommand::Pause, cx) {
            self.upload.back_pause_issued = true;
        } else {
            self.upload.back_requested = false;
        }
    }

    /// A fully accepted viewer is no longer a pending preparation. Dismissing
    /// it retires only our cancellation reference; explicit context/source
    /// cancellation and repeat reconnect keep their existing authority until then.
    pub(super) fn retire_completed_preparation_for_back(&mut self) {
        if self.upload.busy
            || self.ordinary_process.pending
            || self.active_process_intent.is_some()
            || self.repeat_reconnect.is_some()
        {
            return;
        }
        let accepted = self.upload.candidate.as_ref().is_some_and(|candidate| {
            candidate.ordinary_process_binding.is_some()
                && self.upload.preview.as_ref().is_some_and(|binding| {
                    binding.matches(
                        candidate,
                        self.upload.context_generation,
                        &self.metadata.document_id,
                        self.metadata.revision,
                        &binding.view.snapshot,
                    )
                })
        });
        if accepted {
            self.process_preparation_cancel = None;
        }
    }

    /// Reconcile the existing viewer before dismissal. A true result requests
    /// its guarded Pause operation; it never authorizes cancelling an upload.
    pub(super) fn begin_upload_back(&mut self) -> bool {
        self.process_scrub = None;
        self.process_playback_open = false;
        self.retire_completed_preparation_for_back();
        self.cancel_process_intent();
        self.local_upload.withdraw(&self.handle);
        if self.upload.pending_control.is_some() {
            self.upload.back_requested = true;
            self.upload.message = "Waiting for local viewer control before closing".into();
            return false;
        }
        let current = self.handle.job().upload_review();
        self.upload
            .observe_review(current, &self.metadata.document_id, self.metadata.revision);
        let Some(binding) = self.upload.preview.as_ref() else {
            self.upload.back_requested = false;
            self.upload.back_pause_issued = false;
            self.offline_process_preview = None;
            self.scene = Scene::Editor;
            return false;
        };
        if self.upload.back_pause_issued {
            if binding.view.snapshot.playing {
                self.upload.back_requested = false;
                self.upload.back_pause_issued = false;
                self.upload.message = "Viewer resumed before closing; retry Back".into();
            } else {
                self.upload.preview = None;
                self.upload.reviewed = false;
                self.upload.back_requested = false;
                self.upload.back_pause_issued = false;
                self.scene = Scene::Editor;
            }
            return false;
        }
        if binding.view.snapshot.mode == PlaybackMode::Path {
            self.upload.back_requested = true;
            true
        } else {
            self.upload.preview = None;
            self.upload.reviewed = false;
            self.upload.back_requested = false;
            self.scene = Scene::Editor;
            false
        }
    }
    pub(super) fn cancel_upload(&mut self, cx: &mut Context<Self>) {
        self.local_upload.withdraw(&self.handle);
        let Some((id, epoch)) = self.upload.reserve_cancel() else {
            return;
        };
        let handle = self.handle.clone();
        cx.spawn(async move |view, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { handle.cancel_upload(id, epoch) })
                .await;
            let _ = view.update(cx, |studio, cx| {
                studio.upload.cancel_pending = false;
                match result {
                    Ok(attempt) => studio.upload.attempt = Some(attempt),
                    Err(error) => studio.upload.message = format!("Cancel: {error}"),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Studio {
    pub(super) fn open_upload_review(&mut self) {
        if self.queued_history.is_some() {
            self.message = Notice::info("Wait for Undo or Redo before Process");
            return;
        }
        if self.text_creation.active {
            self.message = Notice::info("Accept or Cancel the text draft before reviewing the job");
            return;
        }
        if self.editor_settings_pending() {
            self.message =
                Notice::info("Apply or resolve pending settings before reviewing the prepared job");
        } else if self.file_busy || self.file_dialog_open || self.pending_replacement.is_some() {
            self.message = Notice::info("Finish the file action before reviewing the prepared job");
        } else {
            self.select_upload_details_section(UploadDetailsSection::Preparation);
            self.scene = Scene::Upload;
        }
    }
    pub(super) fn process_preflight(&mut self) -> bool {
        if self.queued_selection.is_some() {
            self.message = Notice::info("Wait for selection to finish or press Escape");
            return false;
        }
        if self.editor_settings_pending() {
            self.message = Notice::info("Apply or resolve pending settings before Process");
            return false;
        }
        self.upload
            .observe_connection(self.handle.device().connection.clone());
        if !self
            .automatic_distance
            .ready(self.upload.setup.distance_mm().ok())
        {
            self.message = if self.automatic_distance.status_uncertain {
                Notice::progress("Checking current Distance…")
            } else {
                Notice::info("Accept a valid Distance before Process")
            };
            return false;
        }
        self.open_upload_review();
        if self.scene != Scene::Upload {
            return false;
        }
        if let Err(error) = self.upload.setup.distance_mm() {
            self.message = Notice::error(error);
            self.scene = Scene::Editor;
            return false;
        }
        if self.upload.mode == PreparationMode::Offline
            && let Err(error) = self
                .upload
                .ordinary_selection()
                .and_then(|selection| self.ordinary_process.prepare_plan(selection).map(|_| ()))
        {
            self.message = Notice::error(error);
            self.scene = Scene::Editor;
            return false;
        }
        self.scene = Scene::Editor;
        // Both currently admitted planar preparation modes compile this same
        // retained Output scope. Refuse before opening the low-power Tips UI;
        // later preparation still performs its source-bound compiler admission.
        if self
            .document
            .output_shapes(lasercraft::output::OutputScope::PRIMARY)
            .next()
            .is_none()
        {
            self.message =
                Notice::info(lasercraft::processing::ProcessingError::EmptyDocument.to_string());
            return false;
        }
        true
    }
    pub(super) fn low_power_tip_required(&self) -> bool {
        self.document
            .output_shapes(lasercraft::output::OutputScope::PRIMARY)
            .any(|shape| {
                self.document
                    .processing_settings(shape.id())
                    .is_ok_and(|resolved| resolved.active_settings().power_percent == 1.0)
            })
    }
    pub(super) fn enter_process(&mut self) -> bool {
        if !self.process_preflight() {
            return false;
        }
        if self.upload.mode == PreparationMode::RetainedPlacement
            && let Err(error) = self.upload.context()
        {
            self.message = Notice::error(error);
            self.scene = Scene::Editor;
            return false;
        }
        self.scene = Scene::Process;
        self.upload.message.clear();
        self.process_preview = None;
        self.offline_process_preview = None;
        self.message.clear();
        true
    }
    pub(super) fn start_process(&mut self, cx: &mut Context<Self>) {
        if self.active_process_intent.is_some() {
            return;
        }
        if !self.process_preflight() {
            if self.automatic_distance.status_uncertain {
                self.observe_distance(cx);
            }
            return;
        }
        if self.low_power_tip_required() {
            self.process_tip_open =
                Some((self.metadata.document_id.clone(), self.metadata.revision));
            return;
        }
        self.continue_process(cx);
    }
    pub(super) fn continue_process(&mut self, cx: &mut Context<Self>) {
        let Some((serial, admitted)) = self.admit_process() else {
            return;
        };
        let offline = self.upload.mode == PreparationMode::Offline;
        if !self.enter_process()
            || offline && !self.prepare_ordinary_process_admitted(cx, admitted, Some(serial))
        {
            self.release_process_reservation(serial);
        } else if !offline {
            self.prepare_upload(cx);
        }
    }
    /// Admits Process against the published editor state this window shows and
    /// reserves its intent; an offline Process owns that intent until it settles.
    pub(super) fn admit_process(&mut self) -> Option<(u64, SessionMetadata)> {
        if self.active_process_intent.is_some() {
            return None;
        }
        if self.upload.setup.distance_mm().is_err() {
            self.message = Notice::info("Enter a valid Distance before Process");
            return None;
        }
        let offline = self.upload.mode == PreparationMode::Offline;
        if offline && let Err(error) = self.upload.ordinary_selection() {
            self.message = Notice::error(error);
            return None;
        }
        self.process_tip_open = None;
        let admitted = self.handle.editor().metadata.clone();
        if admitted.document_id != self.metadata.document_id
            || admitted.revision != self.metadata.revision
        {
            self.cancel_process_intent();
            self.refresh();
            self.message = Notice::warning(
                "Document, Distance or Process context changed; review Process again",
            );
            return None;
        }
        self.process_intent_serial = self.process_intent_serial.wrapping_add(1);
        let serial = self.process_intent_serial;
        if offline {
            self.active_process_intent = Some(serial);
        }
        Some((serial, admitted))
    }
    pub(super) fn cancel_process_intent(&mut self) {
        self.repeat_reconnect = None;
        if let Some(cancellation) = self.process_preparation_cancel.take() {
            self.handle.cancel_process_preparation(&cancellation);
        }
        if self.active_process_intent.take().is_none() {
            return;
        }
        self.process_intent_serial = self.process_intent_serial.wrapping_add(1);
        self.ordinary_process
            .finish_prepare(self.ordinary_process.generation);
        self.invalidate_upload_candidate();
        self.upload.busy = false;
    }
    // Bind feedback to its originating document even after its operation retires.
    // Exact-message checks preserve unrelated feedback published in the meantime.
    pub(super) fn reconcile_process_feedback(&mut self, document_id: &str) -> bool {
        if self
            .ordinary_feedback_binding
            .as_ref()
            .is_none_or(|value| value.document_id == document_id)
        {
            return false;
        }
        let owned = self.ordinary_feedback_binding.take().unwrap();
        if self.upload.message != owned.message {
            return false;
        }
        self.upload.message.clear();
        true
    }
    pub(super) fn publish_ordinary_feedback(
        &mut self,
        generation: u64,
        document_id: &str,
        message: String,
    ) {
        if self.metadata.document_id != document_id {
            return;
        }
        if self
            .ordinary_feedback_binding
            .as_ref()
            .is_some_and(|binding| {
                binding.serial == generation && self.upload.message != binding.message
            })
        {
            return;
        }
        self.ordinary_feedback_binding = Some(HistoryFeedbackBinding {
            serial: generation,
            document_id: document_id.into(),
            message: message.clone(),
        });
        self.upload.message = message;
    }
    /// Process keeps the exact refusal for Details. A job that would leave the
    /// bed is fixed in the editor, so it also explains the move there.
    pub(super) fn refuse_ordinary_preparation(
        &mut self,
        generation: u64,
        document_id: &str,
        error: String,
    ) {
        self.upload.busy = false;
        if self.metadata.document_id == document_id && error.starts_with("job_outside_bed: ") {
            self.message = Notice::error(plain_summary(&error));
        }
        self.publish_ordinary_feedback(generation, document_id, error);
    }
    pub(super) fn begin_process_completion(
        &mut self,
        process_intent: Option<u64>,
        selection_generation: u64,
        document_id: &str,
    ) -> bool {
        if let Some(serial) = process_intent {
            if !self.process_completion_current(serial) {
                return false;
            }
            self.active_process_intent = None;
        }
        if !self.ordinary_process.finish_prepare(selection_generation) {
            return false;
        }
        // Release only this worker's busy state before installing a replacement.
        self.upload.busy = false;
        self.refresh();
        self.metadata.document_id == document_id
    }
    pub(super) fn process_completion_current(&self, serial: u64) -> bool {
        self.active_process_intent == Some(serial) && self.process_intent_serial == serial
    }
    pub(super) fn release_process_reservation(&mut self, serial: u64) {
        if self.active_process_intent == Some(serial) {
            self.active_process_intent = None;
        }
    }
}
