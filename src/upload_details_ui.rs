//! Process details presentation. Section changes never mutate preparation or device state.
use super::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Section {
    #[default]
    Preparation,
    PreparedJob,
    Technical,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PreparationAction {
    AutoMeasure,
    MeasuredNow,
    PlacementUnchanged,
    DocumentCoordinates,
    ExplicitOffsets,
    OfflineMode,
    RetainedMode,
    Connect,
    Disconnect,
    LoadConnection,
    ConfigureConnection,
    ReadPlacement,
    NeutralAccessories,
    ExplicitNeutralAccessories,
    BirchAccessories,
    HeadAirOff,
    HeadAirLevels,
    CutMinus,
    CutPlus,
    ScoreMinus,
    ScorePlus,
    Wood,
    Plastic,
    DocumentOrder,
    StableOrder,
    AutoOrder,
    Prepare,
}

impl PreparationAction {
    const COUNT: usize = Self::Prepare as usize + 1;

    fn id(self) -> &'static str {
        match self {
            Self::AutoMeasure => "auto-measure-suffix",
            Self::MeasuredNow => "distance-measured",
            Self::PlacementUnchanged => "placement-unchanged",
            Self::DocumentCoordinates => "translation-document",
            Self::ExplicitOffsets => "translation-explicit",
            Self::OfflineMode => "mode-offline",
            Self::RetainedMode => "mode-retained",
            Self::Connect => "device-connect",
            Self::Disconnect => "device-disconnect",
            Self::LoadConnection => "device-load",
            Self::ConfigureConnection => "device-configure",
            Self::ReadPlacement => "placement-read",
            Self::NeutralAccessories => "accessory-neutral",
            Self::ExplicitNeutralAccessories => "accessory-explicit-neutral",
            Self::BirchAccessories => "accessory-birch",
            Self::HeadAirOff => "head-air-off",
            Self::HeadAirLevels => "head-air-levels",
            Self::CutMinus => "head-air-cut-minus",
            Self::CutPlus => "head-air-cut-plus",
            Self::ScoreMinus => "head-air-score-minus",
            Self::ScorePlus => "head-air-score-plus",
            Self::Wood => "material-wood",
            Self::Plastic => "material-plastic",
            Self::DocumentOrder => "ordering-document",
            Self::StableOrder => "ordering-stable",
            Self::AutoOrder => "ordering-auto",
            Self::Prepare => "upload-prepare",
        }
    }
}

pub(super) struct PreparationNavigation {
    focus: [FocusHandle; PreparationAction::COUNT],
    anchors: [ScrollAnchor; PreparationAction::COUNT],
}

impl PreparationNavigation {
    pub(super) fn new(scroll: &ScrollHandle, cx: &mut Context<Studio>) -> Self {
        Self {
            // The scoped modal traversal owns Tab order, including disabled
            // actions. Stable handles also retain focus when an increment
            // reaches its boundary, so the next Tab continues from that row.
            focus: std::array::from_fn(|_| cx.focus_handle().tab_stop(false)),
            anchors: std::array::from_fn(|_| ScrollAnchor::for_handle(scroll.clone())),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FocusTarget {
    Section(Section),
    Input(usize),
    Action(PreparationAction),
    Back,
}

#[derive(Clone, Copy)]
struct PreparationAvailability {
    editable: bool,
    device_idle: bool,
    profile_dialog_closed: bool,
    auto_measure: bool,
    head_air: Option<HeadAirAssist>,
}

impl PreparationAvailability {
    fn action_enabled(self, action: PreparationAction) -> bool {
        use PreparationAction::*;
        match action {
            AutoMeasure => self.auto_measure,
            Connect | Disconnect | LoadConnection | ReadPlacement => self.device_idle,
            ConfigureConnection => self.device_idle && self.profile_dialog_closed,
            Prepare | DocumentOrder | StableOrder | AutoOrder => self.editable && self.device_idle,
            HeadAirOff | HeadAirLevels => self.editable && self.head_air.is_some(),
            CutMinus | CutPlus | ScoreMinus | ScorePlus => {
                self.editable
                    && match self.head_air {
                        Some(HeadAirAssist::Levels(levels)) => match action {
                            CutMinus => levels.cut > 0,
                            CutPlus => levels.cut < 4,
                            ScoreMinus => levels.score > 0,
                            ScorePlus => levels.score < 4,
                            _ => unreachable!(),
                        },
                        _ => false,
                    }
            }
            _ => self.editable,
        }
    }

    fn target_enabled(self, target: FocusTarget) -> bool {
        match target {
            FocusTarget::Action(action) => self.action_enabled(action),
            FocusTarget::Input(_) => self.editable,
            _ => true,
        }
    }
}

impl Section {
    const ALL: [Self; 3] = [Self::Preparation, Self::PreparedJob, Self::Technical];

    fn label(self) -> &'static str {
        match self {
            Self::Preparation => "Preparation",
            Self::PreparedJob => "Prepared job",
            Self::Technical => "Technical details",
        }
    }

    fn focus_index(self) -> usize {
        match self {
            Self::Preparation => 2,
            Self::PreparedJob => 3,
            Self::Technical => 4,
        }
    }

    fn focus_targets(
        self,
        mode: PreparationMode,
        explicit_offsets: bool,
        automatic_order: bool,
    ) -> Vec<FocusTarget> {
        use PreparationAction::*;
        let mut targets = Self::ALL
            .into_iter()
            .map(FocusTarget::Section)
            .collect::<Vec<_>>();
        if self == Self::Preparation {
            targets.extend([FocusTarget::Input(0), FocusTarget::Action(AutoMeasure)]);
            if mode == PreparationMode::RetainedPlacement {
                targets.extend([MeasuredNow, PlacementUnchanged].map(FocusTarget::Action));
            } else {
                targets.extend([DocumentCoordinates, ExplicitOffsets].map(FocusTarget::Action));
                if explicit_offsets {
                    targets.extend([FocusTarget::Input(1), FocusTarget::Input(2)]);
                }
            }
            targets.extend(
                [
                    OfflineMode,
                    RetainedMode,
                    Connect,
                    Disconnect,
                    LoadConnection,
                    ConfigureConnection,
                    ReadPlacement,
                    NeutralAccessories,
                    ExplicitNeutralAccessories,
                    BirchAccessories,
                    HeadAirOff,
                    HeadAirLevels,
                    CutMinus,
                    CutPlus,
                    ScoreMinus,
                    ScorePlus,
                    Wood,
                    Plastic,
                    DocumentOrder,
                    StableOrder,
                    AutoOrder,
                ]
                .map(FocusTarget::Action),
            );
        }
        if self == Self::Preparation {
            if automatic_order && mode == PreparationMode::Offline {
                targets.extend([FocusTarget::Input(3), FocusTarget::Input(4)]);
            }
            targets.push(FocusTarget::Action(Prepare));
        }
        targets.push(FocusTarget::Back);
        targets
    }
}

// Find the next enabled target relative to the full visible order. Keeping the
// disabled current target in that order avoids jumping to the top after Cut +
// reaches its maximum, or while an asynchronous device action is pending.
fn next_focus_index(
    targets: &[FocusTarget],
    current: usize,
    reverse: bool,
    availability: PreparationAvailability,
) -> usize {
    (1..=targets.len())
        .map(|step| {
            if reverse {
                (current + targets.len() - step) % targets.len()
            } else {
                (current + step) % targets.len()
            }
        })
        .find(|&index| availability.target_enabled(targets[index]))
        .unwrap_or(current)
}

fn heading(text: &'static str) -> Div {
    div()
        .mt(px(8.))
        .text_size(px(13.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(text)
}

/// Plain connection state for Preparation; Technical details keeps the raw
/// state and epoch.
fn connection_state_label(state: lasercraft::device::ConnectionState) -> &'static str {
    use lasercraft::device::ConnectionState;
    match state {
        ConnectionState::Unconfigured => "no machine set up",
        ConnectionState::Disconnected => "not connected",
        ConnectionState::Connecting => "connecting…",
        ConnectionState::Connected => "connected",
        ConnectionState::Disconnecting => "disconnecting…",
        ConnectionState::Failed => "could not connect",
    }
}

impl Studio {
    fn preparation_availability(&self) -> PreparationAvailability {
        PreparationAvailability {
            editable: !self.upload.begin_pending,
            device_idle: !self.upload.busy,
            profile_dialog_closed: self.placement.dialog.is_none(),
            auto_measure: self.automatic_distance_blocker().is_none(),
            head_air: self
                .upload
                .accessories
                .map(|accessories| accessories.head_air_assist),
        }
    }

    fn preparation_controls_active(&self) -> bool {
        self.scene == Scene::Upload
            && self.upload_section == Section::Preparation
            && self.device_connection.state.dialog.is_none()
    }

    // Also used on the Distance suffix, whose existing shared pointer callback
    // remains in setup_input. Never add these modal handles to the editor row.
    pub(super) fn focus_preparation_action(
        &self,
        action: PreparationAction,
        button: Stateful<Div>,
    ) -> Stateful<Div> {
        if !self.preparation_controls_active() {
            return button;
        }
        let Some(navigation) = &self.upload_preparation_navigation else {
            return button;
        };
        button
            .track_focus(&navigation.focus[action as usize])
            .anchor_scroll(Some(navigation.anchors[action as usize].clone()))
            .focus_visible(|style| {
                style
                    .border_2()
                    .border_color(rgb(palette().accent))
                    .bg(rgb(palette().accent_soft))
            })
    }

    fn preparation_action(
        &self,
        action: PreparationAction,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let active = self.preparation_controls_active();
        let enabled = !active || self.preparation_availability().action_enabled(action);
        self.focus_preparation_action(
            action,
            div()
                .id(action.id())
                .debug_selector(move || action.id().into())
                .when(active, |button| {
                    button
                        .border_2()
                        .border_color(rgba(0x00000000))
                        .rounded(px(4.))
                        .px(px(4.))
                        .py(px(2.))
                }),
        )
        .when(!enabled, |button| {
            button.text_color(rgb(palette().text_muted))
        })
        .when(enabled, |button| button.cursor_pointer())
        // GPUI synthesizes one click on focused Enter/Space key-up. A
        // separate key-down activation would apply the same edit twice.
        .on_click(cx.listener(move |this, _, window, cx| {
            if this.preparation_controls_active() {
                if !this.preparation_availability().action_enabled(action) {
                    return;
                }
                if let Some(navigation) = &this.upload_preparation_navigation {
                    navigation.focus[action as usize].focus(window, cx);
                }
            }
            this.activate_preparation_action(action, cx);
            cx.notify();
        }))
    }

    fn activate_preparation_action(&mut self, action: PreparationAction, cx: &mut Context<Self>) {
        use PreparationAction::*;
        match action {
            AutoMeasure => self.begin_automatic_distance(cx),
            MeasuredNow => self.record_manual_distance(),
            PlacementUnchanged => {
                self.invalidate_upload_candidate();
                self.placement.unchanged = !self.placement.unchanged;
            }
            DocumentCoordinates => {
                self.change_upload_translation(TranslationChoice::DocumentCoordinates)
            }
            ExplicitOffsets => self.change_upload_translation(TranslationChoice::ExplicitOffline),
            OfflineMode => self.change_upload_mode(PreparationMode::Offline),
            RetainedMode => self.change_upload_mode(PreparationMode::RetainedPlacement),
            Connect => self.connection_action(true, cx),
            Disconnect => self.connection_action(false, cx),
            LoadConnection => self.load_connection_profile(cx),
            ConfigureConnection => self.configure_connection_profile(cx),
            ReadPlacement => self.read_placement(cx),
            NeutralAccessories => {
                self.change_upload_context(|upload| {
                    upload.accessories = None;
                    upload.ordinary_accessory_policy =
                        lasercraft::accessory_policy::ProcessAccessoryPolicy::NeutralOffline;
                });
            }
            ExplicitNeutralAccessories => {
                self.change_upload_context(|upload| {
                    upload.accessories = Some(PlanarAccessories::neutral())
                });
            }
            BirchAccessories => {
                self.change_upload_context(|upload| {
                    upload.accessories = Some(PlanarAccessories {
                        backpack: 100,
                        ap2_automatic: 500,
                        duct: 3,
                        purifier: 4,
                        purifier_later: 50,
                        head_air_assist: HeadAirAssist::Off,
                        air_pump_v2: false,
                        hot_pen: None,
                    })
                });
            }
            HeadAirOff => {
                self.change_upload_context(|upload| {
                    if let Some(accessories) = upload.accessories.as_mut() {
                        accessories.head_air_assist = HeadAirAssist::Off;
                    }
                });
            }
            HeadAirLevels => {
                self.change_upload_context(|upload| {
                    if let Some(accessories) = upload.accessories.as_mut() {
                        accessories.head_air_assist =
                            HeadAirAssist::Levels(HeadAirAssistLevels { cut: 4, score: 1 });
                    }
                });
            }
            CutMinus | CutPlus | ScoreMinus | ScorePlus => {
                self.change_upload_context(|upload| {
                    if let Some(accessories) = upload.accessories.as_mut()
                        && let HeadAirAssist::Levels(ref mut levels) = accessories.head_air_assist
                    {
                        match action {
                            CutMinus => levels.cut = levels.cut.saturating_sub(1),
                            CutPlus => levels.cut = levels.cut.saturating_add(1).min(4),
                            ScoreMinus => levels.score = levels.score.saturating_sub(1),
                            ScorePlus => levels.score = levels.score.saturating_add(1).min(4),
                            _ => unreachable!(),
                        }
                    }
                });
            }
            Wood => {
                self.change_upload_context(|upload| upload.material = Some(MaterialCategory::Wood));
            }
            Plastic => {
                self.change_upload_context(|upload| {
                    upload.material = Some(MaterialCategory::Plastic)
                });
            }
            DocumentOrder => {
                self.change_processing_ordering(ProcessingDocumentOrdering::DocumentOrder)
            }
            StableOrder => {
                self.change_processing_ordering(ProcessingDocumentOrdering::StableLayerPriority)
            }
            AutoOrder => {
                self.change_processing_ordering(ProcessingDocumentOrdering::AutoContainedNearby);
            }
            Prepare => self.prepare_upload(cx),
        }
    }

    pub(super) fn select_upload_details_section(&mut self, section: Section) {
        self.upload_section = section;
        self.upload_scroll.set_offset(point(px(0.), px(0.)));
    }

    pub(super) fn advance_upload_focus(
        &self,
        reverse: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(focus) = self.upload_focus.as_ref() else {
            return;
        };
        let targets = self.upload_section.focus_targets(
            self.upload.mode,
            self.upload.setup.translation == TranslationChoice::ExplicitOffline,
            self.planning_start_ready(),
        );
        let availability = self.preparation_availability();
        let handles = targets
            .iter()
            .filter_map(|target| match *target {
                FocusTarget::Section(section) => {
                    Some((target, focus[section.focus_index()].clone()))
                }
                FocusTarget::Back => Some((target, focus[1].clone())),
                FocusTarget::Action(action) => self
                    .upload_preparation_navigation
                    .as_ref()
                    .map(|navigation| (target, navigation.focus[action as usize].clone())),
                FocusTarget::Input(index) => self
                    .setup_inputs
                    .as_ref()
                    .map(|inputs| (target, inputs[index].read(cx).focus_handle(cx))),
            })
            .collect::<Vec<_>>();
        let current = handles
            .iter()
            .position(|(_, handle)| handle.is_focused(window))
            .unwrap_or(handles.len() - 1);
        let visible_targets = handles
            .iter()
            .map(|(target, _)| **target)
            .collect::<Vec<_>>();
        let next = next_focus_index(&visible_targets, current, reverse, availability);
        let (target, handle) = &handles[next];
        handle.focus(window, cx);
        match target {
            FocusTarget::Input(index) => self.upload_input_anchors[*index].scroll_to(window, cx),
            FocusTarget::Action(action) => {
                if let Some(navigation) = &self.upload_preparation_navigation {
                    navigation.anchors[*action as usize].scroll_to(window, cx);
                }
            }
            _ => {}
        }
        cx.notify();
    }

    pub(super) fn upload_overlay(&self, window_size: Size<Pixels>, cx: &mut Context<Self>) -> Div {
        let focus = self
            .upload_focus
            .as_ref()
            .expect("Upload focus initialized");
        let width = (f32::from(window_size.width) - 40.).clamp(1., 880.);
        let height = (f32::from(window_size.height) - 40.).clamp(1., 700.);
        let content_width = (width - 164. - 40.).max(1.);
        let content = match self.upload_section {
            Section::Preparation => self.upload_preparation_section(cx),
            Section::PreparedJob => self.upload_prepared_job_section(content_width, cx),
            Section::Technical => self.upload_technical_section(cx),
        };
        let mut navigation = div()
            .w(px(164.))
            .h_full()
            .flex_shrink_0()
            .px(px(12.))
            .py(px(16.))
            .flex()
            .flex_col()
            .gap(px(4.))
            .border_r_1()
            .border_color(rgb(palette().divider));
        for section in Section::ALL {
            navigation = navigation.child(
                div()
                    .id(SharedString::from(format!(
                        "upload-section-{}",
                        section.focus_index()
                    )))
                    .debug_selector(move || format!("upload-section-{}", section.focus_index()))
                    .track_focus(&focus[section.focus_index()])
                    .h(px(40.))
                    .flex_shrink_0()
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .rounded(px(6.))
                    .text_size(px(12.))
                    .cursor_pointer()
                    .bg(rgb(if self.upload_section == section {
                        palette().window
                    } else {
                        palette().panel
                    }))
                    .focus_visible(|style| {
                        style
                            .border_2()
                            .border_color(rgb(palette().accent))
                            .bg(rgb(palette().accent_soft))
                    })
                    .child(section.label())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.select_upload_details_section(section);
                        if let Some(focus) = this.upload_focus.as_ref() {
                            focus[section.focus_index()].focus(window, cx);
                        }
                        cx.notify();
                    })),
            );
        }
        div().absolute().inset_0().child(
            div()
                .id("upload-review-overlay")
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .occlude()
                .track_focus(&focus[0])
                .key_context(UPLOAD_DETAILS_KEY_CONTEXT)
                .bg(rgba(0x11182799))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(|_, _, cx| cx.stop_propagation())
                .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
                .on_action(cx.listener(|this, _: &UploadDetailsNext, window, cx| {
                    this.advance_upload_focus(false, window, cx);
                    cx.stop_propagation();
                }))
                .on_action(cx.listener(|this, _: &UploadDetailsPrevious, window, cx| {
                    this.advance_upload_focus(true, window, cx);
                    cx.stop_propagation();
                }))
                .capture_action::<IndentInline>(cx.listener(|this, _, window, cx| {
                    this.advance_upload_focus(false, window, cx);
                    cx.stop_propagation();
                }))
                .capture_action::<OutdentInline>(cx.listener(|this, _, window, cx| {
                    this.advance_upload_focus(true, window, cx);
                    cx.stop_propagation();
                }))
                .child(
                    div()
                        .id("upload-review-panel")
                        .w(px(width))
                        .h(px(height))
                        .flex()
                        .flex_col()
                        .overflow_hidden()
                        .bg(rgb(palette().panel))
                        .rounded(px(10.))
                        .text_size(px(12.))
                        .child(
                            div()
                                .h(px(64.))
                                .flex_shrink_0()
                                .px(px(20.))
                                .flex()
                                .items_center()
                                .border_b_1()
                                .border_color(rgb(palette().divider))
                                .child(div().text_size(px(18.)).child("Process details")),
                        )
                        .child(
                            div().flex_1().min_h(px(0.)).flex().child(navigation).child(
                                div()
                                    .id("upload-review-body")
                                    .debug_selector(|| "upload-review-body".into())
                                    .flex_1()
                                    .min_w(px(0.))
                                    .min_h(px(0.))
                                    .overflow_y_scroll()
                                    .track_scroll(&self.upload_scroll)
                                    .p(px(20.))
                                    .child(content),
                            ),
                        )
                        .child(
                            div()
                                .h(px(68.))
                                .flex_shrink_0()
                                .px(px(20.))
                                .flex()
                                .items_center()
                                .gap(px(16.))
                                .border_t_1()
                                .border_color(rgb(palette().divider))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w(px(0.))
                                        .text_size(px(11.))
                                        .text_color(rgb(palette().text_muted))
                                        .child(
                                            upload_close_feedback(
                                                self.upload.back_requested,
                                                &self.upload.message,
                                            )
                                            .to_owned(),
                                        ),
                                )
                                .child(
                                    div()
                                        .id("upload-back")
                                        .debug_selector(|| "upload-back".into())
                                        .track_focus(&focus[1])
                                        .cursor_pointer()
                                        .h(px(36.))
                                        .px(px(14.))
                                        .flex_shrink_0()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .rounded(px(5.))
                                        .border_1()
                                        .border_color(rgb(palette().border))
                                        .focus_visible(|style| {
                                            style
                                                .border_2()
                                                .border_color(rgb(palette().accent))
                                                .bg(rgb(palette().accent_soft))
                                        })
                                        .child("Back to editor")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.request_upload_back(cx);
                                            cx.notify();
                                        })),
                                ),
                        ),
                ),
        )
    }

    fn upload_preparation_section(&self, cx: &mut Context<Self>) -> Div {
        let material = self.upload.material.map_or(
            "Unknown (Studio's Plastic purifier deduction)".into(),
            |material| format!("{material:?}"),
        );
        let accessory_text = match self.upload.ordinary_accessory_policy {
            lasercraft::accessory_policy::ProcessAccessoryPolicy::SourceRecommended => {
                "Material accessory defaults (offline)".to_string()
            }
            _ => self
                .upload
                .accessories
                .map_or(
                    lasercraft::job::PlanarSetupProfile::M1Ultra20WNeutralOffline,
                    lasercraft::job::PlanarSetupProfile::M1Ultra20WExplicitPlanar,
                )
                .review_label(),
        };
        let connection = self.handle.device().connection.clone();
        let connection_summary = if connection.configured {
            format!("Connection: {}", connection_state_label(connection.state))
        } else {
            "Connection: no machine set up. Use Load connection setup below.".into()
        };
        div().flex().flex_col().gap(px(10.))
            .child(div().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).child("Preparation"))
            .child(heading("Distance"))
                .when_some(details_editor_feedback(&self.message, &self.automatic_distance.message), |panel, message| panel.child(message.to_owned()))
                .when_some(self.automatic_distance.current.as_ref(), |panel, current| panel.child(format!("Distance source: {}", current.provenance_label())))
                .when(!self.automatic_distance.message.is_empty(), |panel| panel.child(self.automatic_distance.message.text.clone()))
                .child(self.setup_input(0, if self.upload.mode==PreparationMode::RetainedPlacement {"Manual Distance (mm), >0–33"} else {"Manual Distance (mm), 0–33"}, false, cx))
                .when(self.upload.mode==PreparationMode::RetainedPlacement,|el|el
                    .child(div().flex().flex_wrap().gap(px(15.))
                        .child(self.preparation_action(PreparationAction::MeasuredNow, cx).child("I measured this now"))
                        .child(self.preparation_action(PreparationAction::PlacementUnchanged, cx).child(if self.placement.unchanged {"✓ Physical setup unchanged"} else {"Physical setup unchanged"})))
                    .child(self.placement.distance_label())
                    .child("Check the laser head and accessories yourself; Lasercraft does not detect them."))
            .child(heading("Placement"))
                .when(self.upload.setup.translation == TranslationChoice::PinnedOffline, |el| el
                    .child("Older placement (29, 0 mm), taken from saved settings"))
                .when(self.upload.mode==PreparationMode::Offline,|el|el
                .child(self.preparation_action(PreparationAction::DocumentCoordinates, cx)
                    .child(if self.upload.setup.translation == TranslationChoice::DocumentCoordinates { "✓ Document coordinates (0, 0 mm)" } else { "Choose document coordinates (0, 0 mm)" })
                    )
                .child(self.preparation_action(PreparationAction::ExplicitOffsets, cx)
                    .child(if self.upload.setup.translation == TranslationChoice::ExplicitOffline { "✓ Custom offsets (mm)" } else { "Choose custom offsets (mm)" })
                    )
                .when(self.upload.setup.translation == TranslationChoice::ExplicitOffline, |el| el
                    .child("The job is shifted by these amounts on the machine. Check the alignment before you start.")
                    .child(self.setup_input(1, "Signed X offset (mm)", false, cx))
                    .child(self.setup_input(2, "Signed Y offset (mm)", false, cx))))
            .child(heading("Preparation mode"))
                .child(div().flex().flex_wrap().gap(px(20.))
                    .child(self.preparation_action(PreparationAction::OfflineMode, cx).child(if self.upload.mode==PreparationMode::Offline {"✓ Prepare offline"} else {"Prepare offline"}))
                    .child(self.preparation_action(PreparationAction::RetainedMode, cx).child(if self.upload.mode==PreparationMode::RetainedPlacement {"✓ Use machine readings"} else {"Use machine readings"})))
            .child("Lasercraft can't check the machine for you. Before you start, make sure the machine is homed, the head and accessories are fitted, and nothing is in the laser's path.")
            .child(heading("Device connection"))
            .child(connection_summary)
                .child(div().flex().flex_wrap().gap(px(12.))
                    .child(self.preparation_action(PreparationAction::Connect, cx).child("Connect configured profile")
                        )
                    .child(self.preparation_action(PreparationAction::Disconnect, cx).child("Disconnect")
                        ))
            .child(self.upload_placement_controls(cx))
            .child(heading("Advanced setup"))
            .child("Material and accessory settings")
                .child(format!("Offline material category: {material}"))
                .child(accessory_text)
                .child(div().flex().flex_wrap().gap(px(12.))
                    .child(self.preparation_action(PreparationAction::NeutralAccessories, cx).child("Neutral accessories")
                        )
                    .child(self.preparation_action(PreparationAction::ExplicitNeutralAccessories, cx).child("Explicit 75/500/3/2/50"))
                    .child(self.preparation_action(PreparationAction::BirchAccessories, cx).child("Explicit Birch 100/500/3/4/50")
                        ))
                .child(div().flex().flex_wrap().gap(px(12.))
                    .child(self.preparation_action(PreparationAction::HeadAirOff, cx).child("Legacy air off")
                        )
                    .child(self.preparation_action(PreparationAction::HeadAirLevels, cx).child("Legacy Cut 4 / Score 1")
                        ))
                .child(div().flex().flex_wrap().gap(px(12.))
                    .child(self.preparation_action(PreparationAction::CutMinus, cx).child("Cut −")
                        )
                    .child(self.preparation_action(PreparationAction::CutPlus, cx).child("Cut +")
                        )
                    .child(self.preparation_action(PreparationAction::ScoreMinus, cx).child("Score −")
                        )
                    .child(self.preparation_action(PreparationAction::ScorePlus, cx).child("Score +")
                        ))
                .child(div().flex().flex_wrap().gap(px(12.))
                    .child(self.preparation_action(PreparationAction::Wood, cx).child("Wood")
                        )
                    .child(self.preparation_action(PreparationAction::Plastic, cx).child("Plastic")
                        ))
            .child(heading("Processing order"))
                .child(div().child(format!("Accepted ordering: {}", match self.document.processing_ordering { ProcessingDocumentOrdering::DocumentOrder => "Document order", ProcessingDocumentOrdering::StableLayerPriority => "Stable layer, then priority", ProcessingDocumentOrdering::AutoContainedNearby => "Auto: inner first, nearby eligible" })))
                .child(div().flex().flex_wrap().gap(px(14.))
                    .child(self.preparation_action(PreparationAction::DocumentOrder, cx).child("Document order"))
                    .child(self.preparation_action(PreparationAction::StableOrder, cx).child("Manual layer, then priority"))
                    .child(self.preparation_action(PreparationAction::AutoOrder, cx).child("Auto: inner first, nearby")))
                .when(self.document.processing_ordering == ProcessingDocumentOrdering::AutoContainedNearby && self.upload.mode == PreparationMode::Offline, |panel| panel
                    .child("Start point for ordering")
                    .child("Choose where ordering begins. This does not move the head or use its live position.")
                    .when(self.planning_start_ready(), |panel| panel
                        .child(self.setup_input(3, "Planning start X (mm)", false, cx))
                        .child(self.setup_input(4, "Planning start Y (mm)", false, cx)))
                    .when(!self.planning_start_ready(), |panel| panel.child(if self.ordinary_process.conflict { "The selection changed; go back to the editor to check it" } else { "Checking the selection…" })))
            .when(!self.upload.message.is_empty(), |panel| panel.child(self.upload.message.clone()))
                .child(self.preparation_action(PreparationAction::Prepare, cx).child("Prepare job")
                    )
    }

    fn upload_prepared_job_section(&self, width: f32, cx: &mut Context<Self>) -> Div {
        let candidate_summary = self.upload.candidate.as_ref().map_or_else(
            || "No job prepared yet".to_owned(),
            |candidate| {
                format!(
                    "{} · Distance {} mm · {}",
                    match candidate.context.material_category {
                        MaterialCategory::Wood => "Wood",
                        MaterialCategory::Plastic => "Plastic",
                    },
                    candidate
                        .context
                        .manual_distance_mm
                        .map_or("not set".into(), |distance| distance.to_string()),
                    if self.upload.reviewed {
                        "Job reviewed"
                    } else {
                        "Review required"
                    }
                )
            },
        );
        let playback = self.upload.preview.as_ref().map(|binding| {
            format!(
                "{:?} preview · {} · {}× · {:.1} / {:.1} mm",
                binding.view.snapshot.mode,
                if binding.view.snapshot.playing {
                    "Playing"
                } else {
                    "Paused"
                },
                binding.view.snapshot.speed_multiplier,
                binding.view.snapshot.distance_mm,
                binding.view.snapshot.total_distance_mm,
            )
        });
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
                    .text_size(px(16.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Prepared job"),
            )
            .child(candidate_summary)
            .when_some(
                self.upload
                    .candidate
                    .as_ref()
                    .and_then(|candidate| candidate.ordinary_process_binding.as_ref())
                    .and_then(|binding| binding.automatic_ordering.as_ref()),
                |panel, receipt| match receipt.start {
                    lasercraft::process_preparation::RoutingStartSelection::OfflineEmitted {
                        x_um,
                        y_um,
                    } => panel.child(format!(
                        "Prepared Auto order · planning start X {} mm, Y {} mm (offline)",
                        crate::upload_ui::planning_mm(x_um),
                        crate::upload_ui::planning_mm(y_um)
                    )),
                    _ => panel,
                },
            )
            .when_some(playback, |panel, label| panel.child(label))
            .child(self.prepared_picture_with_label(width.min(580.), 170., true, false))
            .child(self.prepared_controls(cx))
            .child(
                div()
                    .cursor_pointer()
                    .id("upload-review")
                    .child(if self.upload.reviewed {
                        "Job reviewed"
                    } else {
                        "Review this job"
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.review_process_candidate();
                        cx.notify();
                    })),
            )
            .when(self.upload.mode == PreparationMode::Offline, |el| {
                el.child(
                    div()
                        .cursor_pointer()
                        .id("upload-begin")
                        .child("Send reviewed job to the machine")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.begin_upload(cx);
                            cx.notify();
                        })),
                )
            })
            .when(
                self.upload.mode == PreparationMode::RetainedPlacement,
                |el| el.child(self.local_upload_controls(cx)),
            )
            .child(self.upload_details_attempt_summary())
            .child(self.upload_observation_panel(cx))
            .child(
                div()
                    .cursor_pointer()
                    .id("upload-cancel")
                    .child("Cancel sending")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.cancel_upload(cx);
                        cx.notify();
                    })),
            )
            .child(self.upload.message.clone())
    }

    fn upload_technical_section(&self, cx: &mut Context<Self>) -> Div {
        let connection = self.handle.device().connection.clone();
        let connection_text = if connection.configured {
            format!(
                "Connection: {:?} · epoch {}",
                connection.state, connection.epoch
            )
        } else {
            "Connection: no profile configured. Load and Configure a reviewed setup.".into()
        };
        let candidate_text = self.upload.candidate.as_ref().map_or_else(
            || "No reviewed candidate".into(),
            |candidate| format!("Candidate {} · document {} rev {}\n{} · {:?} · {:?} · Distance {:?} mm · preparation {:?}\nArchive {} bytes SHA-256 {}\nG-code {} bytes SHA-256 {}",
                candidate.candidate_id, candidate.document_id, candidate.revision,
                candidate.context.profile.review_label(), candidate.context.material_category, candidate.context.translation,
                candidate.context.manual_distance_mm, candidate.preparation_distance, candidate.archive_bytes,
                candidate.archive_sha256, candidate.gcode_bytes, candidate.gcode_sha256));
        div().flex().flex_col().gap(px(12.))
            .child(div().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).child("Technical details"))
            .child(heading("Candidate and source"))
            .child(connection_text)
                .when_some(self.processing_status.as_ref().filter(|status| self.upload.candidate.is_none() && self.upload.attempt.as_ref().is_some_and(|attempt| attempt.attempt_id == status.attempt_id && attempt.connection_epoch == status.connection_epoch)).and_then(ordinary_process_ui::processing_elapsed_detail), |panel, detail| panel.child(detail))
                .when_some(crate::ordinary_process_estimate_ui::detail(self.ordinary_estimate_binding().as_ref(), &self.handle.job().estimate),|panel,detail|panel.child(detail))
            .child(self.upload_placement_diagnostics())
            .when(self.upload.mode == PreparationMode::RetainedPlacement, |panel| panel.child(
                "Expects the 20W laser locked on the laser side (3/any/1/0); a pen or blade on the accessory side is allowed and requires local review. Accessories below are manually reviewed, not auto-detected."))
            .when(self.upload.preview.is_some(), |panel| panel.child(self.prepared_ordering_label()))
            .when_some(self.upload.preview.as_ref(), |panel, binding| panel.child(format!(
                "Path preview · {:?} · normalized artwork XY; Z flattened · object {:?} pass {:?} contour {:?} · {:.1}/{:.1} mm · {}× · {}",
                binding.view.snapshot.mode, binding.view.snapshot.object_id,
                binding.view.snapshot.pass_index, binding.view.snapshot.contour_index,
                binding.view.snapshot.distance_mm, binding.view.snapshot.total_distance_mm,
                binding.view.snapshot.speed_multiplier,
                if binding.view.snapshot.playing { "playing" } else { "paused" },
            )))
                .child(div().text_color(rgb(palette().text_muted)).child(candidate_text))
                .child(self.candidate_provenance_panel(cx))
                .when_some(self.upload.placement.as_ref(),|el,setup|el
                    .child(format!("Retained setup {} · epoch {}\nDistance {} mm observed {} ms UTC · placement {}–{} ms UTC\nInterpolated crosshair ({:.3}, {:.3}) · signed offset ({:.3}, {:.3}) mm\nSource page bounds X0–{:.3} Y0–{:.3}; machine XY = artwork XY minus offset. Full program below includes approach/cutting/return XYZ. Physical qualification false.",setup.setup_id,setup.connection_epoch,setup.distance_mm,setup.distance_observed_at_ms,setup.observation_started_at_ms,setup.observation_completed_at_ms,setup.derived_offset.interpolated_xy[0],setup.derived_offset.interpolated_xy[1],setup.derived_offset.translation.x_offset_mm,setup.derived_offset.translation.y_offset_mm,self.document.width_mm,self.document.height_mm)))
                .when(self.upload.machine_gcode.is_some(),|el|el
                    .child(div().id("machine-program-toggle").cursor_pointer().child("Full machine program (XYZ)").on_click(cx.listener(|this,_,_,cx|{this.upload.show_machine_program = !this.upload.show_machine_program;cx.notify();})))
                    .when(self.upload.show_machine_program,|el|el
                        .child(div().flex().flex_wrap().gap(px(12.))
                            .child(format!("Exact program page {}/{} · ≤16 KiB per page",self.upload.machine_program_page+1,self.upload.machine_program_page_count()))
                            .child(div().id("machine-program-previous").cursor_pointer().child("Previous").on_click(cx.listener(|this,_,_,cx|{this.upload.move_machine_program_page(false);cx.notify();})))
                            .child(div().id("machine-program-next").cursor_pointer().child("Next").on_click(cx.listener(|this,_,_,cx|{this.upload.move_machine_program_page(true);cx.notify();}))))
                        .child(div().id("machine-program").h(px(180.)).min_h(px(180.)).flex_shrink_0().flex().flex_col().overflow_y_scroll().on_scroll_wheel(|_, _, cx| cx.stop_propagation()).p(px(8.)).bg(rgb(palette().window)).text_size(px(10.)).child(div().flex_shrink_0().child(self.upload.machine_program_page_text())))))
            .child(self.upload.attempt_label())
            .child(self.upload_observation_binding_details())
    }

    // Device settings keeps its existing complete placement report. Process
    // details separates the same controls from optional protocol diagnostics.
    pub(super) fn placement_panel(&self, cx: &mut Context<Self>) -> Div {
        self.upload_placement_controls(cx)
            .child(self.upload_placement_diagnostics())
    }

    fn upload_placement_controls(&self, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .p(px(8.))
            .border_1()
            .border_color(rgb(palette().border))
            .child("Machine position · reading it does not move the machine")
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(14.))
                    .child(
                        self.preparation_action(PreparationAction::LoadConnection, cx)
                            .child("Load connection setup"),
                    )
                    .child(
                        self.preparation_action(PreparationAction::ConfigureConnection, cx)
                            .child("Configure reviewed setup"),
                    )
                    .child(
                        self.preparation_action(PreparationAction::ReadPlacement, cx)
                            .child("Read placement"),
                    ),
            )
            .when_some(self.placement.loaded.as_ref(), |el, profile| {
                el.child(format!("Loaded for review: {}", profile.label))
            })
            .child(self.placement.observation.as_ref().map_or(
                "Machine position not read yet",
                |observation| {
                    if !observation.current_binding {
                        "Machine position is from an earlier connection; read it again"
                    } else if !observation.fresh {
                        "Machine position is out of date; read it again"
                    } else {
                        "Machine position is up to date"
                    }
                },
            ))
            .child(self.placement.message.clone())
    }

    fn upload_placement_diagnostics(&self) -> String {
        let status = self.handle.frame_position_status();
        self.placement.observation.as_ref().map_or_else(||format!("No current retained placement · {:?} · error {:?}",status.state,status.last_error),|value|format!("{} · {:?} · {:?}\nHead {:?} · position {:?} · calibration {:?}\nObserved {}–{} ms UTC · {} · {} · bundle SHA-256 {}",value.observation_id,value.identity.machine_type,value.identity.firmware,value.installed_head,value.absolute_position,value.points_xyz_mm,value.observation_started_at_ms,value.observation_completed_at_ms,if value.fresh {"fresh (<5 minutes)"} else {"expired"},if value.current_binding {"current owner"} else {"owner changed"},value.parsed_bundle_sha256))
    }

    fn upload_observation_panel(&self, cx: &mut Context<Self>) -> Div {
        use lasercraft::upload_attempt::OperatorCuttingOutcome;
        let Some(draft) = &self.upload.observation_draft else {
            return div();
        };
        let reported = |value: Option<bool>| match value {
            Some(true) => "reported",
            Some(false) => "not reported",
            None => "not recorded",
        };
        let outcome = match draft.observations.cutting_outcome {
            None => "not recorded",
            Some(OperatorCuttingOutcome::Finished) => "finished",
            Some(OperatorCuttingOutcome::InterruptedOrFailed) => "interrupted or failed",
            Some(OperatorCuttingOutcome::Uncertain) => "uncertain",
        };
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child("Operator observations")
            .child(
                div()
                    .id("upload-observation-start")
                    .cursor_pointer()
                    .child(format!(
                        "I pressed the device's physical Start button: {}",
                        reported(draft.observations.physical_start_pressed)
                    ))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.upload.edit_observations(|values| {
                            values.physical_start_pressed = match values.physical_start_pressed {
                                None => Some(true),
                                Some(true) => Some(false),
                                Some(false) => None,
                            }
                        });
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .id("upload-observation-outcome")
                    .cursor_pointer()
                    .child(format!("Observed cutting outcome: {outcome}"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.upload.edit_observations(|values| {
                            values.cutting_outcome = match values.cutting_outcome {
                                None => Some(OperatorCuttingOutcome::Finished),
                                Some(OperatorCuttingOutcome::Finished) => {
                                    Some(OperatorCuttingOutcome::InterruptedOrFailed)
                                }
                                Some(OperatorCuttingOutcome::InterruptedOrFailed) => {
                                    Some(OperatorCuttingOutcome::Uncertain)
                                }
                                Some(OperatorCuttingOutcome::Uncertain) => None,
                            }
                        });
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .id("upload-observation-rest")
                    .cursor_pointer()
                    .child(format!(
                        "I observed the machine stationary with the laser off: {}",
                        reported(draft.observations.stationary_with_laser_off)
                    ))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.upload.edit_observations(|values| {
                            values.stationary_with_laser_off =
                                match values.stationary_with_laser_off {
                                    None => Some(true),
                                    Some(true) => Some(false),
                                    Some(false) => None,
                                }
                        });
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .id("upload-observation-record")
                    .cursor_pointer()
                    .child(if draft.pending {
                        "Recording observations…"
                    } else {
                        "Record observations"
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.record_upload_observations(cx);
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .id("upload-observation-reload")
                    .cursor_pointer()
                    .child("Reload recorded observations")
                    .on_click(cx.listener(|this, _, _, cx| {
                        let current = this.handle.published_operator_observation();
                        this.upload.reload_operator_view(current);
                        cx.notify();
                    })),
            )
            .child(draft.message.clone())
    }

    fn upload_observation_binding_details(&self) -> Div {
        let Some(draft) = &self.upload.observation_draft else {
            return div();
        };
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(format!(
                "Operator reported · attempt {} · candidate {} · source {} revision {}",
                draft.binding.attempt_id,
                draft.binding.candidate.candidate_id,
                draft.binding.candidate.document_id,
                draft.binding.candidate.revision
            ))
            .child(format!(
                "Archive {} · program {}",
                draft.binding.candidate.archive_sha256, draft.binding.candidate.gcode_sha256
            ))
            .child(format!(
                "Local report revision {} · application recording time {:?} ms since Unix epoch",
                draft.revision, draft.recorded_at_unix_ms
            ))
    }

    fn upload_details_attempt_summary(&self) -> &'static str {
        let Some(attempt) = self.upload.attempt.as_ref() else {
            return "No upload attempt accepted";
        };
        match attempt.outcome {
            Some(UploadAttemptOutcome::Configured) => {
                "Configuration acknowledged; execution unverified"
            }
            Some(UploadAttemptOutcome::Transferred) => {
                "Transfer complete; configuration not confirmed"
            }
            Some(UploadAttemptOutcome::CancelledBeforeSend) => "Cancelled before send",
            Some(UploadAttemptOutcome::AbortAcknowledged) => {
                "Transfer abort acknowledged; inspect device"
            }
            Some(UploadAttemptOutcome::PeerRejected) => "Device rejected upload",
            Some(UploadAttemptOutcome::Failed) => "Upload failed; inspect device",
            Some(UploadAttemptOutcome::RemoteOutcomeUnknown) => {
                "Remote outcome unknown; inspect device"
            }
            None => "Upload attempt pending",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        FocusTarget, HeadAirAssist, HeadAirAssistLevels, PreparationAction as Action,
        PreparationAvailability, PreparationMode, Section, next_focus_index,
    };

    fn available() -> PreparationAvailability {
        PreparationAvailability {
            editable: true,
            device_idle: true,
            profile_dialog_closed: true,
            auto_measure: false,
            head_air: None,
        }
    }

    #[test]
    fn automatic_planning_focus_follows_order_choices_and_precedes_prepare() {
        let targets = Section::Preparation.focus_targets(PreparationMode::Offline, false, true);
        let auto = targets
            .iter()
            .position(|v| *v == FocusTarget::Action(Action::AutoOrder))
            .unwrap();
        assert_eq!(
            &targets[auto + 1..auto + 4],
            &[
                FocusTarget::Input(3),
                FocusTarget::Input(4),
                FocusTarget::Action(Action::Prepare)
            ]
        );
        assert_eq!(
            next_focus_index(&targets, auto, false, available()),
            auto + 1
        );
        assert_eq!(
            next_focus_index(&targets, auto + 3, true, available()),
            auto + 2
        );
        for mode in [PreparationMode::Offline, PreparationMode::RetainedPlacement] {
            let hidden = Section::Preparation.focus_targets(
                mode,
                false,
                mode == PreparationMode::RetainedPlacement,
            );
            assert!(!hidden.contains(&FocusTarget::Input(3)));
            assert!(!hidden.contains(&FocusTarget::Input(4)));
        }
    }

    #[test]
    fn preparation_focus_includes_only_visible_setup_inputs() {
        let document = Section::Preparation.focus_targets(PreparationMode::Offline, false, false);
        let explicit = Section::Preparation.focus_targets(PreparationMode::Offline, true, false);
        assert!(document.contains(&FocusTarget::Input(0)));
        assert!(!document.contains(&FocusTarget::Input(1)));
        assert!(!document.contains(&FocusTarget::Input(2)));
        let offset_choice = explicit
            .iter()
            .position(|target| *target == FocusTarget::Action(Action::ExplicitOffsets))
            .unwrap();
        assert_eq!(
            &explicit[offset_choice + 1..offset_choice + 3],
            &[FocusTarget::Input(1), FocusTarget::Input(2)]
        );
        for explicit_offsets in [false, true] {
            let retained = Section::Preparation.focus_targets(
                PreparationMode::RetainedPlacement,
                explicit_offsets,
                false,
            );
            assert!(retained.contains(&FocusTarget::Action(Action::MeasuredNow)));
            assert!(retained.contains(&FocusTarget::Action(Action::PlacementUnchanged)));
            assert!(!retained.contains(&FocusTarget::Action(Action::DocumentCoordinates)));
            assert!(!retained.contains(&FocusTarget::Action(Action::ExplicitOffsets)));
            assert!(!retained.contains(&FocusTarget::Input(1)));
            assert!(!retained.contains(&FocusTarget::Input(2)));
        }
    }

    #[test]
    fn other_sections_never_focus_hidden_preparation_inputs_or_actions() {
        for section in [Section::PreparedJob, Section::Technical] {
            for mode in [PreparationMode::Offline, PreparationMode::RetainedPlacement] {
                for explicit_offsets in [false, true] {
                    assert_eq!(
                        section.focus_targets(mode, explicit_offsets, false),
                        vec![
                            FocusTarget::Section(Section::Preparation),
                            FocusTarget::Section(Section::PreparedJob),
                            FocusTarget::Section(Section::Technical),
                            FocusTarget::Back,
                        ]
                    );
                }
            }
        }
    }

    #[test]
    fn preparation_head_air_actions_require_explicit_accessories_and_valid_increment() {
        for head_air in [None, Some(HeadAirAssist::Off)] {
            let state = PreparationAvailability {
                head_air,
                ..available()
            };
            assert_eq!(
                state.action_enabled(Action::HeadAirLevels),
                head_air.is_some()
            );
            assert_eq!(state.action_enabled(Action::HeadAirOff), head_air.is_some());
            for action in [
                Action::CutMinus,
                Action::CutPlus,
                Action::ScoreMinus,
                Action::ScorePlus,
            ] {
                assert!(!state.action_enabled(action));
            }
        }
        for cut in 0..=4 {
            for score in 0..=4 {
                let state = PreparationAvailability {
                    head_air: Some(HeadAirAssist::Levels(HeadAirAssistLevels { cut, score })),
                    ..available()
                };
                assert_eq!(state.action_enabled(Action::CutMinus), cut > 0);
                assert_eq!(state.action_enabled(Action::CutPlus), cut < 4);
                assert_eq!(state.action_enabled(Action::ScoreMinus), score > 0);
                assert_eq!(state.action_enabled(Action::ScorePlus), score < 4);
            }
        }
    }

    #[test]
    fn preparation_traversal_continues_from_action_that_becomes_disabled() {
        let targets = Section::Preparation.focus_targets(PreparationMode::Offline, false, false);
        let state = PreparationAvailability {
            head_air: Some(HeadAirAssist::Levels(HeadAirAssistLevels {
                cut: 4,
                score: 1,
            })),
            ..available()
        };
        let cut_plus = targets
            .iter()
            .position(|target| *target == FocusTarget::Action(Action::CutPlus))
            .unwrap();
        assert!(!state.action_enabled(Action::CutPlus));
        assert_eq!(
            targets[next_focus_index(&targets, cut_plus, false, state)],
            FocusTarget::Action(Action::ScoreMinus)
        );
        assert_eq!(
            targets[next_focus_index(&targets, cut_plus, true, state)],
            FocusTarget::Action(Action::CutMinus)
        );
        let neutral = available();
        let birch = targets
            .iter()
            .position(|target| *target == FocusTarget::Action(Action::BirchAccessories))
            .unwrap();
        assert_eq!(
            targets[next_focus_index(&targets, birch, false, neutral)],
            FocusTarget::Action(Action::Wood)
        );
        let wood = targets
            .iter()
            .position(|target| *target == FocusTarget::Action(Action::Wood))
            .unwrap();
        assert_eq!(
            targets[next_focus_index(&targets, wood, true, neutral)],
            FocusTarget::Action(Action::BirchAccessories)
        );
        assert_eq!(
            next_focus_index(&targets, targets.len() - 1, false, neutral),
            0
        );
        assert_eq!(
            next_focus_index(&targets, 0, true, neutral),
            targets.len() - 1
        );
    }

    #[test]
    fn preparation_pending_work_skips_guarded_actions_without_losing_navigation() {
        let targets = Section::Preparation.focus_targets(PreparationMode::Offline, true, false);
        let pending = PreparationAvailability {
            editable: false,
            device_idle: false,
            ..available()
        };
        assert_eq!(
            targets
                .iter()
                .copied()
                .filter(|target| pending.target_enabled(*target))
                .collect::<Vec<_>>(),
            vec![
                FocusTarget::Section(Section::Preparation),
                FocusTarget::Section(Section::PreparedJob),
                FocusTarget::Section(Section::Technical),
                FocusTarget::Back,
            ]
        );
        let file_dialog = PreparationAvailability {
            profile_dialog_closed: false,
            ..available()
        };
        assert!(!file_dialog.action_enabled(Action::ConfigureConnection));
        assert!(file_dialog.action_enabled(Action::LoadConnection));
        assert!(!available().action_enabled(Action::AutoMeasure));
        assert!(
            PreparationAvailability {
                auto_measure: true,
                ..available()
            }
            .action_enabled(Action::AutoMeasure)
        );
    }
}
