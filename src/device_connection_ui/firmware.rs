//! Native presentation of the shared firmware workflow.
use super::*;
use lasercraft::firmware_update::{Phase, Snapshot};
use lasercraft::session::{FirmwareCataloguePhase, FirmwareCatalogueSnapshot};

#[derive(Default)]
pub(super) struct FirmwareUi {
    catalogue: Option<FirmwareCatalogueSnapshot>,
    update: Option<Snapshot>,
    connection: Option<ConnectionSnapshot>,
    installed_firmware: Option<String>,
    installation_supported: bool,
    polling: bool,
    polled_at: Option<Instant>,
    pending: bool,
    error: Option<String>,
    focus: Option<[FocusHandle; 8]>,
    scroll: ScrollHandle,
}

fn acceptance_available(
    pending: bool,
    phase: Option<Phase>,
    connection: Option<&ConnectionSnapshot>,
) -> bool {
    !pending
        && connection.is_some_and(|connection| connection.pending_operation.is_none())
        && matches!(
            phase,
            Some(Phase::IdentityReview | Phase::PreviousIdentityReview)
        )
}

impl Studio {
    /// The last firmware action's refusal, for window tests.
    #[cfg(test)]
    pub(crate) fn firmware_error(&self) -> Option<&str> {
        let ui = &self.device_connection.firmware;
        (!ui.pending).then_some(ui.error.as_deref()).flatten()
    }

    pub(super) fn check_firmware_from_settings(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_firmware(window, cx);
        self.firmware_action("firmware_check", json!({}), cx);
    }

    pub(super) fn open_firmware(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.device_connection.state.dialog = Some(Dialog::Firmware);
        self.device_connection.state.menu_open = false;
        self.device_connection
            .overlay_focus
            .get_or_insert_with(|| cx.focus_handle().tab_stop(false));
        let ui = &mut self.device_connection.firmware;
        let focus = ui.focus.get_or_insert_with(|| {
            std::array::from_fn(|i| cx.focus_handle().tab_stop(true).tab_index(i as isize))
        });
        focus[0].focus(window, cx);
        ui.polled_at = None;
        self.poll_firmware(cx);
        cx.notify();
    }

    pub(super) fn poll_firmware(&mut self, cx: &mut Context<Self>) {
        let ui = &mut self.device_connection.firmware;
        if self.device_connection.state.dialog != Some(Dialog::Firmware)
            || ui.polling
            || ui
                .polled_at
                .is_some_and(|t| t.elapsed() < Duration::from_millis(250))
        {
            return;
        }
        ui.polling = true;
        let handle = self.handle.clone();
        cx.spawn(async move |view, cx| {
            let (catalogue, update, connection, installed_firmware, installation_supported) = cx
                .background_executor()
                .spawn(async move {
                    let connection = handle.device().connection.clone();
                    let identity = handle.device_identity_snapshot();
                    let current_connection = handle.device().connection.clone();
                    let installed_firmware = (connection.state == ConnectionState::Connected
                        && current_connection.state == ConnectionState::Connected
                        && connection.epoch == current_connection.epoch)
                        .then(|| identity.last_success.and_then(|s| s.identity.firmware))
                        .flatten();
                    (
                        handle.firmware_catalogue_status(),
                        handle.firmware_update_status(),
                        current_connection.clone(),
                        installed_firmware,
                        handle.firmware_install_supported(current_connection.epoch),
                    )
                })
                .await;
            let _ = view.update(cx, |this, cx| {
                let ui = &mut this.device_connection.firmware;
                if ui.update.as_ref().map(|u| (&u.binding, &u.phase))
                    != update.as_ref().map(|u| (&u.binding, &u.phase))
                {
                    ui.scroll.set_offset(point(px(0.), px(0.)));
                }
                ui.catalogue = Some(catalogue);
                ui.update = update;
                ui.connection = Some(connection);
                ui.installed_firmware = installed_firmware;
                ui.installation_supported = installation_supported;
                ui.polling = false;
                ui.polled_at = Some(Instant::now());
                cx.notify();
            });
        })
        .detach();
    }

    fn firmware_action(
        &mut self,
        action: &'static str,
        arguments: serde_json::Value,
        cx: &mut Context<Self>,
    ) {
        if self.device_connection.firmware.pending {
            return;
        }
        self.device_connection.firmware.pending = true;
        self.device_connection.firmware.error = None;
        let handle = self.handle.clone();
        cx.spawn(async move |view, cx| {
            let reply = cx
                .background_executor()
                .spawn(async move { handle.action(action, arguments, false) })
                .await;
            let _ = view.update(cx, |this, cx| {
                this.device_connection.firmware.pending = false;
                this.device_connection.firmware.error = reply.error;
                this.device_connection.firmware.polled_at = None;
                this.poll_firmware(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn firmware_dialog(&self, cx: &mut Context<Self>) -> AnyElement {
        let ui = &self.device_connection.firmware;
        let focus = ui.focus.as_ref().expect("firmware focus");
        let connection = ui.connection.as_ref();
        let connected = connection.is_some_and(|c| {
            c.state == ConnectionState::Connected && c.pending_operation.is_none()
        });
        let network_busy = ui.catalogue.as_ref().is_some_and(|c| c.worker_running);
        let package_available = ui
            .catalogue
            .as_ref()
            .and_then(|c| c.package.as_ref().or(c.cached_package.as_ref()))
            .is_some_and(|package| {
                ui.installed_firmware.as_deref()
                    != Some(
                        package
                            .application_version
                            .as_deref()
                            .unwrap_or(&package.release_version),
                    )
            });
        let update_action = if ui.catalogue.as_ref().is_some_and(|c| {
            c.sha256.is_some() || (c.package.is_none() && c.cached_package.is_some())
        }) {
            "firmware_update"
        } else {
            "firmware_download_and_update"
        };
        let update_busy = ui.update.as_ref().is_some_and(|u| {
            !matches!(
                u.phase,
                Phase::Succeeded | Phase::NotInstalled | Phase::Failed | Phase::Cancelled
            )
        });
        let title = if ui
            .catalogue
            .as_ref()
            .is_some_and(|c| c.phase == FirmwareCataloguePhase::Available)
            && !update_busy
        {
            "New firmware version found"
        } else {
            "Update firmware"
        };
        // Only measured download/transfer bytes have a percentage. An uploaded
        // image is not evidence that installation has completed.
        let progress = ui
            .update
            .as_ref()
            .filter(|update| update.phase == Phase::Transferring)
            .map(|update| (update.transferred, update.size))
            .or_else(|| {
                ui.catalogue.as_ref().and_then(|catalogue| {
                    (catalogue.phase == FirmwareCataloguePhase::Downloading)
                        .then(|| {
                            catalogue
                                .package
                                .as_ref()
                                .map(|package| (catalogue.downloaded_bytes, package.size))
                        })
                        .flatten()
                })
            })
            .filter(|(_, total)| *total > 0)
            .map(|(done, total)| (u128::from(done.min(total)) * 100 / u128::from(total)) as u32);
        let mut body = div()
            .id("firmware-content")
            .track_scroll(&ui.scroll)
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(14.))
            .p(px(24.));
        body = body.child(
            div()
                .text_size(px(12.))
                .text_color(rgb(palette().text_muted))
                .child("M1 Ultra · Firmware update status"),
        );
        if connected && !ui.installation_supported {
            body = body.child(div().text_size(px(12.)).child(
                "Firmware installation is not supported for this device in Lasercraft. Use the manufacturer's application to update it."
            ));
        }
        if let Some(percent) = progress {
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(div().text_center().child(format!("{percent}%")))
                    .child(
                        div().w_full().h(px(4.)).bg(rgb(palette().track)).child(
                            div()
                                .h_full()
                                .w(relative(percent as f32 / 100.))
                                .bg(rgb(palette().success)),
                        ),
                    ),
            );
        }
        if let Some(update) = &ui.update {
            body = body.child(settings_row("Installed before update", update.previous_version.clone()))
                .child(settings_row("Target firmware", update.target_version.clone()))
                .child(div().child(match update.phase {
                    Phase::Interrupted => "Update interrupted before installation. Check the installed version before continuing.".into(),
                    Phase::PreviousIdentityReview => "Previous firmware verified and device idle. Clear the interrupted update to reconnect.".into(),
                    Phase::NotInstalled if connection.is_some_and(|c| c.state == ConnectionState::Connected) => "Interrupted update cleared. Device connected.".into(),
                    Phase::NotInstalled => "Interrupted update cleared. Reconnect to continue.".into(),
                    Phase::Preparing => "Preparing firmware update…".into(),
                    Phase::Transferring => format!("Uploading firmware: {} / {} bytes", update.transferred, update.size),
                    Phase::Staged => "Firmware uploaded; preparing installation…".into(),
                    Phase::CommitPending => "Starting installation…".into(),
                    Phase::Upgrading | Phase::Verifying => "Updating firmware. Check the installed version when the device is ready.".into(),
                    Phase::IdentityReview => "Target firmware observed. Accept this version to reconnect.".into(),
                    Phase::Succeeded if connection.is_some_and(|c| c.state == ConnectionState::Connected) => "Firmware updated. Device connected.".into(),
                    Phase::Succeeded if connection.is_some_and(|c| c.state == ConnectionState::Connecting) => "Firmware updated. Reconnecting…".into(),
                    Phase::Succeeded => "Firmware updated. Reconnect to continue.".into(),
                    Phase::Failed => "Firmware update failed before installation.".into(),
                    Phase::Cancelled => "Firmware update cancelled before installation.".into(),
                    Phase::OutcomeUnknown => "Update outcome unknown. Check the installed version before continuing.".into(),
                }));
        }
        if let Some(catalogue) = &ui.catalogue {
            let status = match catalogue.phase {
                FirmwareCataloguePhase::Idle => "Check for new firmware",
                FirmwareCataloguePhase::Restoring => "Verifying previously downloaded firmware…",
                FirmwareCataloguePhase::Checking => "Checking for updates…",
                FirmwareCataloguePhase::Available => "New firmware available",
                FirmwareCataloguePhase::UpToDate => "Firmware is up to date",
                FirmwareCataloguePhase::Downloading => "Downloading firmware…",
                FirmwareCataloguePhase::Ready => "Firmware downloaded and verified",
                FirmwareCataloguePhase::Cancelled => "Download cancelled",
                FirmwareCataloguePhase::Failed => "Firmware download or check failed",
            };
            body = body.child(div().child(status));
            if let Some(package) = &catalogue.package {
                body = body.child(settings_row(
                    "New firmware",
                    package.release_version.clone(),
                ));
                if !package.release_notes.is_empty() && !network_busy && !update_busy {
                    body = body.child(
                        div()
                            .text_size(px(12.))
                            .child(package.release_notes.clone()),
                    );
                }
                if catalogue.phase == FirmwareCataloguePhase::Downloading {
                    body = body.child(div().child(format!(
                        "{} / {} bytes downloaded",
                        catalogue.downloaded_bytes, package.size
                    )));
                }
            }
            if let Some(package) = &catalogue.cached_package {
                body = body.child(settings_row(
                    "Previously downloaded firmware",
                    package.release_version.clone(),
                ));
                if catalogue.package.is_none()
                    && package_available
                    && !network_busy
                    && !update_busy
                    && !package.release_notes.is_empty()
                {
                    body = body.child(
                        div()
                            .text_size(px(12.))
                            .child(package.release_notes.clone()),
                    );
                }
            }
            if let Some(error) = &catalogue.error {
                body = body.child(div().text_color(rgb(palette().danger)).child(error.clone()));
            }
            if let Some(error) = &catalogue.cache_error {
                body = body.child(div().text_color(rgb(palette().danger)).child(error.clone()));
            }
        }
        if let Some(error) = &ui.error {
            body = body.child(div().text_color(rgb(palette().danger)).child(error.clone()));
        }
        let epoch = connection.map_or(0, |c| c.epoch);
        let binding = ui
            .update
            .as_ref()
            .map(|u| serde_json::to_value(u.binding).expect("firmware binding"));
        let can_probe = !ui.pending
            && connection.is_some_and(|c| c.pending_operation.is_none())
            && ui.update.as_ref().is_some_and(|u| {
                matches!(
                    u.phase,
                    Phase::Upgrading
                        | Phase::Verifying
                        | Phase::OutcomeUnknown
                        | Phase::Interrupted
                )
            });
        let actions = [
            (
                "firmware-check",
                "Check for updates",
                "firmware_check",
                json!({}),
                connected && !network_busy && !update_busy,
            ),
            (
                "firmware-update",
                "Update",
                update_action,
                json!({"expected_connection_epoch":epoch}),
                connected
                    && ui.installation_supported
                    && !network_busy
                    && !update_busy
                    && package_available,
            ),
            (
                "firmware-cancel",
                "Cancel",
                "firmware_cancel",
                json!({}),
                network_busy || update_busy,
            ),
            (
                "firmware-probe",
                "Check installed version",
                "firmware_probe",
                binding.clone().unwrap_or_default(),
                can_probe,
            ),
            (
                "firmware-accept",
                if ui
                    .update
                    .as_ref()
                    .is_some_and(|u| u.phase == Phase::PreviousIdentityReview)
                {
                    "Clear interrupted update"
                } else {
                    "Accept version"
                },
                "firmware_accept_identity",
                binding.unwrap_or_default(),
                acceptance_available(ui.pending, ui.update.as_ref().map(|u| u.phase), connection),
            ),
            (
                "firmware-reconnect",
                "Reconnect",
                "connect_device",
                json!({"expected_connection_epoch":epoch}),
                connection.is_some_and(|c| c.state == ConnectionState::Disconnected)
                    && !update_busy,
            ),
        ];
        let mut footer = div()
            .flex()
            .flex_wrap()
            .gap(px(8.))
            .p(px(16.))
            .border_t_1()
            .border_color(rgb(palette().divider));
        for (index, (id, label, action, arguments, enabled)) in actions.into_iter().enumerate() {
            let visible = match action {
                "firmware_check" => !network_busy && !update_busy,
                "firmware_update" | "firmware_download_and_update" => {
                    !network_busy && !update_busy && package_available
                }
                "firmware_cancel" => {
                    network_busy
                        || ui.update.as_ref().is_some_and(|u| {
                            matches!(
                                u.phase,
                                Phase::Preparing
                                    | Phase::Transferring
                                    | Phase::Staged
                                    | Phase::CommitPending
                            )
                        })
                }
                "firmware_probe" => ui.update.as_ref().is_some_and(|u| {
                    matches!(
                        u.phase,
                        Phase::Upgrading
                            | Phase::Verifying
                            | Phase::OutcomeUnknown
                            | Phase::Interrupted
                    )
                }),
                "firmware_accept_identity" => ui.update.as_ref().is_some_and(|u| {
                    matches!(
                        u.phase,
                        Phase::IdentityReview | Phase::PreviousIdentityReview
                    )
                }),
                "connect_device" => {
                    ui.update
                        .as_ref()
                        .is_some_and(|u| matches!(u.phase, Phase::Succeeded | Phase::NotInstalled))
                        && !connected
                }
                _ => false,
            };
            if !visible {
                continue;
            }
            let enabled = enabled && !ui.pending;
            let keyboard_arguments = arguments.clone();
            footer = footer.child(
                control(id, label)
                    .track_focus(&focus[index + 1])
                    .opacity(if enabled { 1. } else { 0.45 })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if enabled {
                            this.firmware_action(action, arguments.clone(), cx);
                        }
                    }))
                    .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                        if enabled && matches!(event.keystroke.key.as_str(), "enter" | "space") {
                            this.firmware_action(action, keyboard_arguments.clone(), cx);
                            cx.stop_propagation();
                        }
                    })),
            );
        }
        div()
            .absolute()
            .inset_0()
            .occlude()
            .bg(gpui::black().opacity(0.25))
            .flex()
            .items_center()
            .justify_center()
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    this.close_devices(window, cx);
                    cx.stop_propagation();
                }
            }))
            .child(
                div()
                    .w(px(720.))
                    .max_w_full()
                    .h(px(if progress.is_some() { 400. } else { 480. }))
                    .max_h_full()
                    .bg(rgb(palette().panel))
                    .rounded(px(10.))
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .items_center()
                            .p(px(16.))
                            .child(title)
                            .child(
                                control("firmware-close", "Close")
                                    .track_focus(&focus[0])
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.close_devices(window, cx)
                                    }))
                                    .on_key_down(cx.listener(
                                        |this, event: &KeyDownEvent, window, cx| {
                                            if matches!(
                                                event.keystroke.key.as_str(),
                                                "enter" | "space"
                                            ) {
                                                this.close_devices(window, cx);
                                                cx.stop_propagation();
                                            }
                                        },
                                    )),
                            ),
                    )
                    .child(body)
                    .child(footer),
            )
            .focus_trap(
                "firmware-focus-trap",
                self.device_connection
                    .overlay_focus
                    .as_ref()
                    .expect("firmware overlay focus"),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::acceptance_available;
    use lasercraft::device::PendingOperation;
    use lasercraft::firmware_update::Phase;
    use lasercraft::machine::Machine;

    #[test]
    fn firmware_acceptance_waits_for_worker_terminal_without_reinterpreting_phase() {
        let connection_owner = lasercraft::device::DeviceOwner::new(None);
        let mut connection = connection_owner.client().connection_snapshot();
        for phase in [Phase::IdentityReview, Phase::PreviousIdentityReview] {
            assert!(acceptance_available(false, Some(phase), Some(&connection)));
            connection.pending_operation = Some(PendingOperation::Firmware);
            assert!(!acceptance_available(false, Some(phase), Some(&connection)));
            connection.pending_operation = None;
            assert!(acceptance_available(false, Some(phase), Some(&connection)));
            assert!(!acceptance_available(true, Some(phase), Some(&connection)));
            assert!(!acceptance_available(false, Some(phase), None));
        }
        assert!(!acceptance_available(
            false,
            Some(Phase::OutcomeUnknown),
            Some(&connection)
        ));
    }
}
