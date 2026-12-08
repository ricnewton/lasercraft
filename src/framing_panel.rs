//! Phase-specific Framing presentation. All effects retain shared controller guards.
use super::*;
use framing_ui::{FramePresentation, PrimaryAction};

gpui::actions!(framing_panel_keys, [FramingNext, FramingPrevious]);
const KEY_CONTEXT: &str = "Framing";
/// Width of the footer's primary button, whatever its label.
const PRIMARY_WIDTH: f32 = 150.;

pub(super) fn key_bindings() -> [KeyBinding; 2] {
    [
        KeyBinding::new("tab", FramingNext, Some(KEY_CONTEXT)),
        KeyBinding::new("shift-tab", FramingPrevious, Some(KEY_CONTEXT)),
    ]
}

pub(super) struct FrameQueue {
    document_id: String,
    revision: u64,
    epoch: u64,
    last_action: Option<PrimaryAction>,
    dismiss_attempt: Option<u64>,
    deadline: std::time::Instant,
    /// Wait before the next step (the machine was briefly busy).
    retry_at: Option<std::time::Instant>,
}

#[derive(Clone, Copy)]
enum Action {
    Primary(PrimaryAction),
    Back,
    Reconnect,
    RegionMode(lasercraft::framing::FrameRegionMode),
    RegionGap(f64),
}

fn focus_order(view: FramePresentation, reconnect: bool) -> Vec<usize> {
    let mut order = vec![3]; // Details is always available, including during Stop.
    if view.can_back {
        order.push(1);
    }
    if (view.action_enabled && view.action != PrimaryAction::None) || reconnect {
        order.push(2);
    }
    order
}

fn region_focus_order(
    view: FramePresentation,
    reconnect: bool,
    editable: bool,
    auto_regions: bool,
    gap_mm: f64,
) -> Vec<usize> {
    let mut order = focus_order(view, reconnect);
    if editable {
        // Visual order: One frame, Auto regions, then gap controls (Auto only).
        let mut choices = vec![5, 4];
        if auto_regions && gap_mm > 0. {
            choices.push(6);
        }
        if auto_regions && gap_mm < 300. {
            choices.push(7);
        }
        order.splice(1..1, choices);
    }
    order
}

fn next_focus(order: &[usize], current: Option<usize>, reverse: bool) -> Option<usize> {
    if order.is_empty() {
        return None;
    }
    let index = current.and_then(|current| order.iter().position(|id| *id == current));
    Some(match index {
        Some(index) if reverse => order[(index + order.len() - 1) % order.len()],
        Some(index) => order[(index + 1) % order.len()],
        None if reverse => *order.last().unwrap(),
        None => order[0],
    })
}

fn reconnect_available(
    can_back: bool,
    configured: bool,
    disconnected: bool,
    pending: bool,
    busy: bool,
) -> bool {
    can_back && configured && disconnected && !pending && !busy
}

impl Studio {
    fn advance_frame_focus(&mut self, reverse: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.scene != Scene::Framing {
            return;
        }
        let order = region_focus_order(
            self.frame_presentation(),
            self.frame_reconnect_available(),
            self.frame_region_controls_editable(),
            self.framing.region_mode == lasercraft::framing::FrameRegionMode::AutoRegions,
            self.framing.region_gap_mm,
        );
        if let Some(focus) = self.framing_focus.as_ref() {
            let current = order
                .iter()
                .copied()
                .find(|index| focus[*index].is_focused(window));
            if let Some(next) = next_focus(&order, current, reverse) {
                focus[next].focus(window, cx);
            }
        }
        cx.notify();
    }

    pub(super) fn open_framing(&mut self) {
        // The design may have changed since the last preview.
        self.frame_last_preview.clear();
        self.frame_last_summary.clear();
        self.observe_frame();
        let epoch = self.handle.device().connection.epoch;
        self.framing.reopen_after_reconnect(epoch);
        self.frame_details_open = false;
        if self.scene != Scene::Framing {
            self.frame_return_scene = self.scene;
        }
        self.scene = Scene::Framing;
        self.start_frame_queue();
    }

    pub(super) fn start_frame_queue(&mut self) {
        let dismiss_attempt = self
            .framing
            .attempt
            .as_ref()
            .filter(|attempt| {
                attempt.stage == lasercraft::frame_attempt::FrameAttemptStage::Terminal
                    && attempt.progress.as_ref().is_some_and(|progress| {
                        matches!(
                            progress.outcome,
                            Some(
                                lasercraft::upload::FrameOutcome::StopAcknowledgedIdleObserved
                                    | lasercraft::upload::FrameOutcome::DeviceNotIdle
                                    | lasercraft::upload::FrameOutcome::HomingInterrupted
                                    | lasercraft::upload::FrameOutcome::PositionChanged
                                    | lasercraft::upload::FrameOutcome::PreflightRefused
                                    | lasercraft::upload::FrameOutcome::CancelledBeforeSend
                            )
                        )
                    })
            })
            .map(|attempt| attempt.attempt_id);
        if self.framing.attempt.is_none() || dismiss_attempt.is_some() {
            self.frame_queue = Some(FrameQueue {
                document_id: self.metadata.document_id.clone(),
                revision: self.metadata.revision,
                epoch: self.handle.device().connection.epoch,
                last_action: None,
                dismiss_attempt,
                deadline: std::time::Instant::now() + std::time::Duration::from_secs(30),
                retry_at: None,
            });
        }
    }

    pub(super) fn poll_frame_queue(&mut self, cx: &mut Context<Self>) {
        let Some(queue) = self.frame_queue.as_ref() else {
            // Only once nothing is still getting the frame ready (a region
            // change clearing the old frame has no queue yet).
            if self.frame_start_requested
                && self.scene == Scene::Framing
                && self.framing.attempt.is_none()
                && !self.frame_getting_ready()
                && self.handle.device().connection.pending_operation.is_none()
            {
                self.start_if_requested(cx);
                cx.notify();
            }
            return;
        };
        if self.scene != Scene::Framing
            || self
                .framing
                .attempt
                .as_ref()
                .is_some_and(|attempt| Some(attempt.attempt_id) != queue.dismiss_attempt)
            || queue.document_id != self.metadata.document_id
            || queue.revision != self.metadata.revision
            || queue.epoch != self.handle.device().connection.epoch
        {
            self.frame_queue = None;
            return;
        }
        if std::time::Instant::now() >= queue.deadline {
            self.frame_queue = None;
            self.frame_start_requested = false;
            self.framing.message =
                "Preparing framing timed out. Check the connection and try again.".into();
            cx.notify();
            return;
        }
        if queue
            .retry_at
            .is_some_and(|at| std::time::Instant::now() < at)
        {
            return;
        }
        if self
            .handle
            .device()
            .connection
            .clone()
            .pending_operation
            .is_some()
            || self.framing.position_read_pending
            || self.framing.pending_prepare.is_some()
            || self.frame_simulated_pending
        {
            return;
        }
        if queue.dismiss_attempt.is_some() {
            let epoch = queue.epoch;
            if !self.framing.reopen_after_reconnect(epoch) {
                return;
            }
            self.frame_queue.as_mut().unwrap().dismiss_attempt = None;
        }
        let queue = self.frame_queue.as_ref().unwrap();
        if queue.last_action == Some(PrimaryAction::Prepare) && self.framing.candidate.is_some() {
            // Preparation is read-only device work. Only a press of Start framing
            // (now or while preparing) sends anything that can move the head.
            self.frame_queue = None;
            self.start_if_requested(cx);
            cx.notify();
            return;
        }
        if queue.last_action.is_none() {
            self.frame_queue.as_mut().unwrap().last_action = Some(PrimaryAction::ReadPosition);
            self.read_frame_position(cx);
            cx.notify();
            return;
        }
        let view = self.framing.presentation(
            &self.metadata.document_id,
            self.metadata.revision,
            &self.selected_frame_ids(),
            queue.epoch,
            self.synthetic_simulator,
            false,
        );
        if !view.action_enabled {
            return;
        }
        if queue.last_action == Some(view.action) {
            // The step did not move framing forward (for example preparation
            // failed); its guidance or message says why.
            self.frame_queue = None;
            self.frame_start_requested = false;
            cx.notify();
            return;
        }
        self.frame_queue.as_mut().unwrap().last_action = Some(view.action);
        match view.action {
            PrimaryAction::ReadPosition => self.read_frame_position(cx),
            PrimaryAction::Prepare => self.prepare_frame(cx),
            PrimaryAction::ConfigureFrame => {
                self.frame_queue = None;
                self.start_if_requested(cx);
            }
            _ => {
                self.frame_queue = None;
                self.frame_start_requested = false;
            }
        }
        cx.notify();
    }

    /// The position read found the machine briefly busy (for example just
    /// after a frame ended, or during the status bar's own position read):
    /// read again shortly instead of stopping. Returns whether it will.
    pub(super) fn retry_frame_queue_when_busy(&mut self) -> bool {
        let Some(queue) = self.frame_queue.as_mut() else {
            return false;
        };
        if queue.last_action != Some(PrimaryAction::ReadPosition) {
            return false;
        }
        queue.last_action = None;
        queue.retry_at = Some(std::time::Instant::now() + std::time::Duration::from_millis(250));
        true
    }

    /// Keeps the last frame preview so the panel can show it while the next
    /// frame is being got ready, instead of flashing back to the machine
    /// picture.
    pub(super) fn remember_frame_preview(&mut self) {
        let regions = self.framing.preview_regions();
        if !regions.is_empty() {
            self.frame_last_preview = regions;
            self.frame_last_summary = self.frame_summary();
        }
    }

    /// One line under the region choice: regions, overall size and speed of
    /// the prepared (or running) frame.
    fn frame_summary(&self) -> String {
        let candidate = if self.framing.active_attempt() {
            self.framing
                .attempt
                .as_ref()
                .map(|attempt| &attempt.candidate)
        } else {
            self.framing.candidate.as_ref()
        };
        let regions = self.framing.preview_regions().len();
        match candidate {
            Some(candidate) if regions > 0 => format!(
                "{regions} region{} · {:.1} × {:.1} mm overall · {:.0} mm/s · one cycle",
                if regions == 1 { "" } else { "s" },
                candidate.bounds.max_x - candidate.bounds.min_x,
                candidate.bounds.max_y - candidate.bounds.min_y,
                candidate.speed_mm_s
            ),
            _ => String::new(),
        }
    }

    fn start_if_requested(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.frame_start_requested)
            && self.frame_presentation().action == PrimaryAction::ConfigureFrame
        {
            self.begin_frame(cx);
        }
    }

    /// Read-only work that gets the frame ready (position read, preparation,
    /// clearing an old frame after a settings change) with no frame running.
    /// The panel keeps its controls looking as they will once it is done.
    fn frame_getting_ready(&self) -> bool {
        // Once the machine reports the outline traced, the attempt is only
        // being closed: the panel already shows the next Start framing.
        if self.framing.device_finishing() {
            return true;
        }
        (self.frame_queue.is_some()
            || self.framing.region_change_pending
            || self.framing.pending_prepare.is_some()
            || self.framing.position_read_pending)
            && !self.framing.active_attempt()
            && self.framing.pending_control.is_none()
            && !self.frame_simulated_pending
    }

    /// Label and enabled state of the footer's primary button.
    pub(super) fn frame_primary(&self, view: FramePresentation) -> (&'static str, bool) {
        let getting_ready = self.frame_getting_ready();
        // One primary button stays in place for the whole flow; only its
        // label and state change. Reading the position and preparing the
        // frame are part of Start framing, not steps of their own.
        let label = match view.action {
            PrimaryAction::ReadPosition
            | PrimaryAction::Prepare
            | PrimaryAction::ConfigureFrame => "Start framing",
            PrimaryAction::Stop => "Stop framing",
            PrimaryAction::CancelTransfer => "Cancel transfer",
            PrimaryAction::Home => "Home the laser",
            PrimaryAction::None
                if self.framing.pending_control.is_some()
                    || (self.framing.active_attempt() && !self.framing.device_finishing()) =>
            {
                "Stop framing"
            }
            PrimaryAction::None => "Start framing",
        };
        // While the frame is only being got ready, Start can already be
        // pressed: framing begins as soon as the frame is ready.
        let enabled = view.action_enabled || (getting_ready && view.action == PrimaryAction::None);
        (label, enabled)
    }

    fn frame_reconnect_available(&self) -> bool {
        let connection = self.handle.device().connection.clone();
        reconnect_available(
            self.frame_presentation().can_back,
            connection.configured,
            connection.state == lasercraft::device::ConnectionState::Disconnected,
            connection.pending_operation.is_some(),
            self.upload.busy || self.frame_simulated_pending,
        )
    }

    pub(super) fn frame_presentation(&self) -> FramePresentation {
        if self.frame_queue.is_some()
            && (self.framing.attempt.is_none()
                || self
                    .frame_queue
                    .as_ref()
                    .is_some_and(|queue| queue.dismiss_attempt.is_some()))
        {
            return FramePresentation {
                title: "Framing",
                guidance: "Getting the frame ready (laser off).",
                action: PrimaryAction::None,
                action_enabled: false,
                can_back: !self.frame_simulated_pending,
                button_guidance: false,
            };
        }
        self.framing.presentation(
            &self.metadata.document_id,
            self.metadata.revision,
            &self.selected_frame_ids(),
            self.handle.device().connection.epoch,
            self.synthetic_simulator,
            self.frame_simulated_pending,
        )
    }

    fn frame_region_controls_editable(&self) -> bool {
        self.frame_presentation().can_back
            && self.frame_queue.is_none()
            && self.framing.pending_prepare.is_none()
            && !self.framing.region_change_pending
            && !self.framing.position_read_pending
            && self.framing.pending_control.is_none()
            && !self.frame_simulated_pending
    }
    fn change_frame_regions(
        &mut self,
        mode: lasercraft::framing::FrameRegionMode,
        gap: f64,
        cx: &mut Context<Self>,
    ) {
        if !self.frame_region_controls_editable()
            || (self.framing.region_mode == mode && self.framing.region_gap_mm == gap)
        {
            return;
        }
        self.local_frame.withdraw(&self.handle);
        let Some(candidate) = self.framing.candidate.clone() else {
            if self.framing.set_region_options(mode, gap) {
                self.framing.message.clear();
                self.start_frame_queue();
            }
            cx.notify();
            return;
        };
        // Revoke local Start immediately; do not apply the new choice or prepare
        // again until the exact shared candidate has been withdrawn.
        let ticket = self.framing.reserve_region_change();
        let handle = self.handle.clone();
        cx.spawn(async move |view, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    handle.discard_frame_candidate(
                        &candidate.candidate_id,
                        &candidate.document_id,
                        candidate.revision,
                    )
                })
                .await;
            let _ = view.update(cx, |studio, cx| {
                if studio
                    .framing
                    .finish_region_change(ticket, mode, gap, result.is_ok())
                {
                    match result {
                        // Prepare the new frame straight away; no separate step.
                        Ok(_) => {
                            studio.framing.message.clear();
                            studio.start_frame_queue();
                        }
                        Err(error) => {
                            studio.frame_start_requested = false;
                            studio.framing.message =
                                format!("Frame settings were not changed: {error}");
                        }
                    }
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }
    fn frame_region_preview(&self, regions: &[lasercraft::framing::FrameBounds]) -> Div {
        let mut bed = div()
            .id("frame-region-preview")
            .relative()
            .w(px(210.))
            .h(px(210.))
            .flex_shrink_0()
            .border_1()
            .border_color(rgb(palette().border))
            .bg(rgb(palette().window));
        for (index, b) in regions.iter().enumerate() {
            bed = bed.child(
                div()
                    .id(("frame-region", index))
                    .absolute()
                    .left(px((b.min_x * 0.7) as f32))
                    .top(px((b.min_y * 0.7) as f32))
                    .w(px(((b.max_x - b.min_x) * 0.7) as f32))
                    .h(px(((b.max_y - b.min_y) * 0.7) as f32))
                    .border_1()
                    .border_color(rgb(palette().success_text))
                    .text_color(rgb(palette().success_text))
                    .child(
                        div()
                            .absolute()
                            .left(px(1.))
                            .top(px(1.))
                            .px(px(2.))
                            .bg(rgb(palette().panel))
                            .text_size(px(11.))
                            .child((index + 1).to_string()),
                    ),
            );
        }
        div().w(px(210.)).h(px(210.)).child(bed)
    }
    fn frame_panel_action(&mut self, action: Action, cx: &mut Context<Self>) {
        if self.scene != Scene::Framing {
            return;
        }
        let presentation = self.frame_presentation();
        match action {
            Action::RegionMode(mode) if self.frame_region_controls_editable() => {
                self.change_frame_regions(mode, self.framing.region_gap_mm, cx);
            }
            Action::RegionGap(delta) if self.frame_region_controls_editable() => {
                self.change_frame_regions(
                    self.framing.region_mode,
                    (self.framing.region_gap_mm + delta).clamp(0., 300.),
                    cx,
                );
            }
            Action::Back if presentation.can_back => {
                self.frame_queue = None;
                self.frame_start_requested = false;
                self.local_frame.withdraw(&self.handle);
                self.scene = self.frame_return_scene;
            }
            Action::Reconnect if self.frame_reconnect_available() => {
                self.connection_action(true, cx);
            }
            // Start framing pressed while the frame is still being got ready:
            // set it up as soon as it is.
            Action::Primary(PrimaryAction::None) if self.frame_getting_ready() => {
                self.frame_start_requested = true;
            }
            Action::Primary(primary)
                if presentation.action == primary && presentation.action_enabled =>
            {
                match primary {
                    // Reading the position and preparing are part of Start framing.
                    PrimaryAction::ReadPosition | PrimaryAction::Prepare => {
                        self.frame_start_requested = true;
                        self.start_frame_queue();
                        if self.frame_queue.is_none() {
                            self.frame_start_requested = false;
                        }
                    }
                    // A background status read is finishing: start right after it.
                    PrimaryAction::ConfigureFrame
                        if self.handle.device().connection.pending_operation.is_some() =>
                    {
                        self.frame_start_requested = true;
                    }
                    PrimaryAction::ConfigureFrame => self.begin_frame(cx),
                    PrimaryAction::Stop => self.frame_control(FrameControlKind::Stop, cx),
                    PrimaryAction::CancelTransfer => {
                        self.frame_control(FrameControlKind::CancelTransfer, cx)
                    }
                    PrimaryAction::Home => self.begin_head_action(HeadAction::Home, cx),
                    PrimaryAction::None => {}
                }
            }
            _ => {}
        }
        cx.notify();
    }

    #[allow(clippy::too_many_arguments)] // Enabled and faded are separate on purpose.
    fn frame_panel_button(
        &self,
        id: &'static str,
        label: &'static str,
        enabled: bool,
        dim: bool,
        primary: bool,
        action: Action,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        div()
            .id(id)
            .debug_selector(move || id.into())
            .px(px(16.))
            .h(px(34.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(5.))
            .border_1()
            .border_color(rgb(if primary {
                palette().primary
            } else {
                palette().border
            }))
            .bg(rgb(if primary {
                palette().primary
            } else {
                palette().panel
            }))
            .text_color(rgb(if primary {
                palette().on_accent
            } else {
                palette().text
            }))
            .child(label)
            .when(dim, |el| el.opacity(0.45))
            .when(enabled, |el| {
                el.cursor_pointer()
                    .track_focus(
                        &self
                            .framing_focus
                            .as_ref()
                            .expect("Framing focus initialized")
                            [match action {
                                Action::Back => 1,
                                Action::Primary(_) | Action::Reconnect => 2,
                                Action::RegionMode(
                                    lasercraft::framing::FrameRegionMode::AutoRegions,
                                ) => 4,
                                Action::RegionMode(
                                    lasercraft::framing::FrameRegionMode::OneFrame,
                                ) => 5,
                                Action::RegionGap(delta) => {
                                    if delta < 0. {
                                        6
                                    } else {
                                        7
                                    }
                                }
                            }],
                    )
                    .focus_visible(|s| s.border_color(rgb(palette().success)).border_2())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.frame_panel_action(action, cx);
                    }))
                    .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                        if event.keystroke.key == "enter" || event.keystroke.key == "space" {
                            this.frame_panel_action(action, cx);
                            cx.stop_propagation();
                        }
                    }))
            })
    }

    pub(super) fn framing_overlay(&self, cx: &mut Context<Self>) -> Div {
        let view = self.frame_presentation();
        let connection = self.framing.connection.as_ref();
        let epoch = connection.map_or(0, |snapshot| snapshot.epoch);
        let selected_ids = self.selected_frame_ids();
        let getting_ready = self.frame_getting_ready();
        let (primary_label, primary_enabled) = self.frame_primary(view);
        let mut preview_regions = self.framing.preview_regions();
        let stale_preview = preview_regions.is_empty() && getting_ready;
        if stale_preview {
            preview_regions = self.frame_last_preview.clone();
        }
        let mut status = div()
            .id("frame-status")
            .flex_1()
            .min_w(px(0.))
            .h_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(view.guidance);
        if view.button_guidance && !preview_regions.is_empty() {
            status = status.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(device_connection_ui::machine_illustration(1.5))
                    .child("▷ Use the physical Start button"),
            );
        }
        if self.framing.attempt.as_ref().is_some_and(|attempt| {
            attempt.stage == lasercraft::frame_attempt::FrameAttemptStage::Terminal
        }) && !self.framing.device_finished()
            && !getting_ready
        {
            status = status.child(div().text_color(rgb(palette().text_muted)).child(
                if connection.is_some_and(|state| {
                    state.state == lasercraft::device::ConnectionState::Connected
                }) {
                    "To frame again, go back and reopen Framing."
                } else {
                    "To frame again, reconnect the device, go back, and reopen Framing."
                },
            ));
        }
        if !self.framing.message.is_empty()
            && (self.frame_details_open
                || (self.frame_queue.is_none() && self.framing.attempt.is_none()))
        {
            status = status.child(
                div()
                    .text_color(rgb(palette().text_muted))
                    .child(self.framing.message.clone()),
            );
        }
        if let Some(error) = self.framing.attempt.as_ref().and_then(|a| a.error.as_ref()) {
            status = status.child(div().text_color(rgb(palette().danger)).child(error.clone()));
        }
        let mut body = div()
            .id("framing-review-body")
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .p(px(24.))
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(
                // Fixed size: the preview and the status text beside it never
                // move the controls below.
                div()
                    .h(px(220.))
                    .flex_shrink_0()
                    .flex()
                    .items_start()
                    .gap(px(32.))
                    .child(
                        div()
                            .id("frame-preview")
                            .debug_selector(|| "frame-preview".into())
                            .w(px(220.))
                            .h(px(220.))
                            .flex_shrink_0()
                            .relative()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(if preview_regions.is_empty() {
                                device_connection_ui::machine_illustration(4.5)
                            } else {
                                self.frame_region_preview(&preview_regions)
                            })
                            .when(view.button_guidance && preview_regions.is_empty(), |el| {
                                el.child(
                                    div()
                                        .absolute()
                                        .right(px(0.))
                                        .bottom(px(0.))
                                        .w(px(66.))
                                        .h(px(66.))
                                        .rounded(px(33.))
                                        .border_2()
                                        .border_color(rgb(palette().success))
                                        .bg(rgb(palette().raised))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_size(px(28.))
                                        .child("▷"),
                                )
                            }),
                    )
                    .child(status),
            );
        let editable = self.frame_region_controls_editable();
        // Getting the frame ready is quick read-only work: the choices keep
        // their look meanwhile instead of greying out for a moment.
        let choice_dim = !editable && !getting_ready;
        use lasercraft::framing::FrameRegionMode;
        let auto_regions = self.framing.region_mode == FrameRegionMode::AutoRegions;
        // The gap controls keep their place in One frame mode, hidden, so
        // switching modes never moves anything.
        let gap_controls = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .when(!auto_regions, |el| el.invisible())
            .child(self.frame_panel_button(
                "frame-gap-minus",
                "Gap −",
                auto_regions && editable && self.framing.region_gap_mm > 0.,
                choice_dim || self.framing.region_gap_mm <= 0.,
                false,
                Action::RegionGap(-1.),
                cx,
            ))
            .child(
                div()
                    .w(px(96.))
                    .flex()
                    .justify_center()
                    .child(format!("Join gap {:.0} mm", self.framing.region_gap_mm)),
            )
            .child(self.frame_panel_button(
                "frame-gap-plus",
                "Gap +",
                auto_regions && editable && self.framing.region_gap_mm < 300.,
                choice_dim || self.framing.region_gap_mm >= 300.,
                false,
                Action::RegionGap(1.),
                cx,
            ));
        body = body.child(
            div()
                .flex()
                .flex_shrink_0()
                .items_center()
                .gap(px(8.))
                .child(self.frame_panel_button(
                    "frame-one-frame",
                    "One frame",
                    editable,
                    choice_dim,
                    !auto_regions,
                    Action::RegionMode(FrameRegionMode::OneFrame),
                    cx,
                ))
                .child(self.frame_panel_button(
                    "frame-auto-regions",
                    "Auto regions",
                    editable,
                    choice_dim,
                    auto_regions,
                    Action::RegionMode(FrameRegionMode::AutoRegions),
                    cx,
                ))
                .child(gap_controls),
        );
        // One line, always present, so the rows below never move.
        let summary = if stale_preview {
            self.frame_last_summary.clone()
        } else {
            self.frame_summary()
        };
        body = body.child(
            div()
                .id("frame-summary")
                .debug_selector(|| "frame-summary".into())
                .h(px(18.))
                .flex_shrink_0()
                .text_color(rgb(palette().text_muted))
                .child(summary),
        );
        body = body.child(
            div()
                .id("frame-details-toggle")
                .debug_selector(|| "frame-details-toggle".into())
                .cursor_pointer()
                .track_focus(
                    &self
                        .framing_focus
                        .as_ref()
                        .expect("Framing focus initialized")[3],
                )
                .focus_visible(|s| s.bg(rgb(palette().accent_soft)))
                .child(if self.frame_details_open {
                    "Hide details"
                } else {
                    "Details"
                })
                .on_click(cx.listener(|this, _, _, cx| {
                    this.frame_details_open = !this.frame_details_open;
                    cx.notify();
                })),
        );
        if self.frame_details_open {
            if !self.synthetic_simulator
                && self.framing.can_review(
                    &self.metadata.document_id,
                    self.metadata.revision,
                    &selected_ids,
                    epoch,
                )
            {
                // The attended physical review only applies with Details open
                // (see begin_frame), so it lives here, not in the main view.
                body = body.child(self.local_frame_controls(cx));
            }
            body = body.child(self.frame_panel_details(epoch, &selected_ids, cx));
        }
        let mut footer = div()
            .flex_shrink_0()
            .h(px(64.))
            .px(px(24.))
            .border_t_1()
            .border_color(rgb(palette().divider))
            .flex()
            .items_center()
            .justify_end()
            .gap(px(12.))
            .child(self.frame_panel_button(
                "frame-back",
                if self.frame_return_scene == Scene::Process {
                    "Back to processing"
                } else {
                    "Back to editor"
                },
                view.can_back,
                !view.can_back && !getting_ready,
                false,
                Action::Back,
                cx,
            ));
        // The primary slot has a fixed width so the footer never shifts.
        footer = footer.child(if self.frame_reconnect_available() {
            self.frame_panel_button(
                "frame-reconnect",
                "Reconnect",
                true,
                false,
                true,
                Action::Reconnect,
                cx,
            )
            .w(px(PRIMARY_WIDTH))
        } else {
            self.frame_panel_button(
                "frame-primary",
                primary_label,
                primary_enabled,
                !primary_enabled,
                true,
                Action::Primary(view.action),
                cx,
            )
            .w(px(PRIMARY_WIDTH))
        });
        div()
            .absolute()
            .inset_0()
            .occlude()
            .p(px(24.))
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x11182799))
            .track_focus(
                &self
                    .framing_focus
                    .as_ref()
                    .expect("Framing focus initialized")[0],
            )
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .key_context(KEY_CONTEXT)
            .on_action(cx.listener(|this, _: &FramingNext, window, cx| {
                this.advance_frame_focus(false, window, cx);
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|this, _: &FramingPrevious, window, cx| {
                this.advance_frame_focus(true, window, cx);
                cx.stop_propagation();
            }))
            .child(
                div()
                    .id("framing-review-panel")
                    .w(px(720.))
                    .h(px(510.))
                    .max_h_full()
                    .flex()
                    .flex_col()
                    .rounded(px(10.))
                    .overflow_hidden()
                    .bg(rgb(palette().panel))
                    .text_size(px(12.))
                    .child(
                        div()
                            .h(px(56.))
                            .flex_shrink_0()
                            .px(px(24.))
                            .border_b_1()
                            .border_color(rgb(palette().divider))
                            .flex()
                            .items_center()
                            .text_size(px(16.))
                            .child(view.title),
                    )
                    .child(body)
                    .child(footer),
            )
    }

    fn frame_panel_details(
        &self,
        epoch: u64,
        selected_ids: &[u64],
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let mut details = div()
            .id("frame-diagnostics")
            .flex()
            .flex_col()
            .flex_shrink_0()
            .gap(px(12.))
            .text_color(rgb(palette().text_muted))
            .child(format!(
                "Connection epoch {epoch} · leaf IDs {selected_ids:?}"
            ))
            .child(self.framing.status_label())
            .child(self.placement.message.clone())
            .child(self.upload.message.clone())
            .child(
                div()
                    .flex()
                    .gap(px(12.))
                    .child(
                        div()
                            .id("frame-load-connection")
                            .cursor_pointer()
                            .child("Load connection setup")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.load_connection_profile(cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .id("frame-configure-connection")
                            .cursor_pointer()
                            .child("Configure reviewed setup")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.configure_connection_profile(cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .id("frame-connect")
                            .cursor_pointer()
                            .child("Connect")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.connection_action(true, cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .id("frame-disconnect")
                            .cursor_pointer()
                            .child("Disconnect")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.connection_action(false, cx);
                                cx.notify();
                            })),
                    ),
            );
        let speed_editable = self.frame_presentation().can_back;
        details =
            details.child(
                div()
                    .flex()
                    .gap(px(12.))
                    .child(div().id("frame-speed-minus").child("Speed −").when(
                        speed_editable,
                        |el| {
                            el.cursor_pointer().on_click(cx.listener(|this, _, _, cx| {
                                if this.frame_presentation().can_back {
                                    this.local_frame.withdraw(&this.handle);
                                    this.framing
                                        .set_speed_mm_s(this.framing.speed_mm_s.saturating_sub(10));
                                    cx.notify();
                                }
                            }))
                        },
                    ))
                    .child(format!(
                        "Frame speed {} mm/s (80–180)",
                        self.framing.speed_mm_s
                    ))
                    .child(div().id("frame-speed-plus").child("Speed +").when(
                        speed_editable,
                        |el| {
                            el.cursor_pointer().on_click(cx.listener(|this, _, _, cx| {
                                if this.frame_presentation().can_back {
                                    this.local_frame.withdraw(&this.handle);
                                    this.framing
                                        .set_speed_mm_s(this.framing.speed_mm_s.saturating_add(10));
                                    cx.notify();
                                }
                            }))
                        },
                    )),
            );
        if let Some(position) = self
            .framing
            .observed_position
            .as_ref()
            .and_then(|s| s.observation.as_ref())
        {
            details = details.child(format!(
                "Observed XY ({:.4}, {:.4}) mm · fresh {} · current owner {}",
                position.xy_mm[0], position.xy_mm[1], position.fresh, position.current_binding
            ));
        }
        if let Some(candidate) = &self.framing.candidate {
            details = details.child(format!("Candidate {} · document {} revision {} · selected {:?}\nG-code {} bytes · SHA-256 {}\nPosition observation SHA-256 {}\nBounds ({:.3}, {:.3})–({:.3}, {:.3}) · return ({:.4}, {:.4})",candidate.candidate_id,candidate.document_id,candidate.revision,candidate.selected_ids,candidate.gcode_bytes,candidate.gcode_sha256,candidate.position_observation_sha256,candidate.bounds.min_x,candidate.bounds.min_y,candidate.bounds.max_x,candidate.bounds.max_y,candidate.return_xy_mm[0],candidate.return_xy_mm[1]));
        }
        if let Some(program) = &self.framing.program {
            details = details.child(
                div()
                    .id("frame-exact-program")
                    .h(px(180.))
                    .min_h(px(180.))
                    .flex_shrink_0()
                    .overflow_y_scroll()
                    .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
                    .p(px(8.))
                    .bg(rgb(palette().window))
                    .text_size(px(10.))
                    .child(program.clone()),
            );
        }
        details
    }
}

#[cfg(test)]
mod tests {
    use super::{FramePresentation, PrimaryAction, focus_order, next_focus, reconnect_available};

    #[test]
    fn framing_keymap_overrides_root_only_inside_modal_context() {
        use super::gpui::{KeyBinding, KeyContext, Keymap, Keystroke};
        let mut keymap = Keymap::new(vec![
            KeyBinding::new("tab", super::InputEscape, Some("Root")),
            KeyBinding::new("shift-tab", super::InputEscape, Some("Root")),
            KeyBinding::new("tab", super::IndentInline, Some("Input")),
            KeyBinding::new("shift-tab", super::OutdentInline, Some("Input")),
        ]);
        keymap.add_bindings(super::key_bindings());
        let contexts = |values: &[&str]| {
            values
                .iter()
                .map(|s| KeyContext::parse(s).unwrap())
                .collect::<Vec<_>>()
        };
        for (key, reverse) in [("shift-tab", true), ("tab", false)] {
            let keys = [Keystroke::parse(key).unwrap()];
            let (outside, _) = keymap.bindings_for_input(&keys, &contexts(&["Root"]));
            assert!(outside[0].action().as_any().is::<super::InputEscape>());
            let (inside, pending) =
                keymap.bindings_for_input(&keys, &contexts(&["Root", super::KEY_CONTEXT]));
            assert!(!pending);
            if reverse {
                assert!(inside[0].action().as_any().is::<super::FramingPrevious>());
            } else {
                assert!(inside[0].action().as_any().is::<super::FramingNext>());
            }
            let (input, _) =
                keymap.bindings_for_input(&keys, &contexts(&["Root", super::KEY_CONTEXT, "Input"]));
            if reverse {
                assert!(input[0].action().as_any().is::<super::OutdentInline>());
            } else {
                assert!(input[0].action().as_any().is::<super::IndentInline>());
            }
        }
        let (bindings, _) = keymap.bindings_for_input(
            &[Keystroke::parse("ctrl-tab").unwrap()],
            &contexts(&["Root", super::KEY_CONTEXT]),
        );
        assert!(bindings.is_empty());
    }

    #[test]
    fn modal_tab_order_excludes_disabled_exit_and_pending_primary() {
        let mut view = FramePresentation {
            title: "Tips",
            guidance: "",
            action: PrimaryAction::Stop,
            action_enabled: true,
            can_back: false,
            button_guidance: true,
        };
        assert_eq!(focus_order(view, false), vec![3, 2]);
        view.action_enabled = false;
        assert_eq!(focus_order(view, false), vec![3]);
        view.action = PrimaryAction::None;
        view.can_back = true;
        assert_eq!(focus_order(view, false), vec![3, 1]);
    }

    #[test]
    fn reconnect_requires_configured_idle_disconnected_and_dismissible_frame() {
        assert!(reconnect_available(true, true, true, false, false));
        for args in [
            (false, true, true, false, false),
            (true, false, true, false, false),
            (true, true, false, false, false),
            (true, true, true, true, false),
            (true, true, true, false, true),
        ] {
            assert!(!reconnect_available(args.0, args.1, args.2, args.3, args.4));
        }
        let view = FramePresentation {
            title: "Framing",
            guidance: "",
            action: PrimaryAction::None,
            action_enabled: false,
            can_back: true,
            button_guidance: false,
        };
        assert_eq!(focus_order(view, true), vec![3, 1, 2]);
    }

    #[test]
    fn reverse_from_modal_ancestor_stays_in_enabled_frame_controls() {
        let mut view = FramePresentation {
            title: "Framing",
            guidance: "",
            action: PrimaryAction::ConfigureFrame,
            action_enabled: true,
            can_back: true,
            button_guidance: false,
        };
        let order = super::region_focus_order(view, false, true, true, 10.);
        assert_eq!(order, vec![3, 5, 4, 6, 7, 1, 2]);
        // The ancestor or a retired control has no eligible child focus.
        for initial in [None, Some(0), Some(99)] {
            let mut current = initial;
            let mut visited = Vec::new();
            for _ in 0..order.len() {
                current = next_focus(&order, current, true);
                visited.push(current.unwrap());
            }
            assert_eq!(visited, vec![2, 1, 7, 6, 4, 5, 3]);
        }
        assert_eq!(
            super::region_focus_order(view, false, true, true, 0.),
            vec![3, 5, 4, 7, 1, 2]
        );
        assert_eq!(
            super::region_focus_order(view, false, true, true, 300.),
            vec![3, 5, 4, 6, 1, 2]
        );
        // One frame hides the gap controls, so they leave the tab order.
        assert_eq!(
            super::region_focus_order(view, false, true, false, 10.),
            vec![3, 5, 4, 1, 2]
        );
        view.action_enabled = false;
        view.can_back = false;
        let pending = super::region_focus_order(view, false, false, true, 10.);
        assert_eq!(pending, vec![3]);
        assert_eq!(next_focus(&pending, None, true), Some(3));
    }

    #[test]
    fn modal_tab_cycles_in_both_directions_and_recovers_retired_focus() {
        assert_eq!(next_focus(&[3, 2], None, false), Some(3));
        assert_eq!(next_focus(&[3, 2], None, true), Some(2));
        assert_eq!(next_focus(&[3, 2], Some(3), false), Some(2));
        assert_eq!(next_focus(&[3, 2], Some(2), false), Some(3));
        assert_eq!(next_focus(&[3, 2], Some(3), true), Some(2));
        assert_eq!(next_focus(&[3, 2], Some(1), false), Some(3));
        assert_eq!(next_focus(&[], None, false), None);
    }
}
