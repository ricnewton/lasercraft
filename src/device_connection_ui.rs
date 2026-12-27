//! Native connection presentation. Discovery and connection authority stay in Session.
mod firmware;
use super::*;
use gpui_kit::base::FocusTrapElement;
use lasercraft::device::{ConnectionSnapshot, ConnectionState, IdentityState, RuntimeSnapshot};
use lasercraft::device_discovery::DiscoveryPhase;
use lasercraft::device_settings::{DeviceSettingEdit, DeviceSettings, WorkingMode};
use lasercraft_ui_model::device_connection::{
    DeviceConnectionState, StatusTone, candidate_labels, device_ip_address, edit_outcome_message,
    observed_value, settings_need_initial_read, settings_refresh_available, status_at,
    timeout_draft, timeout_observation,
};
pub use lasercraft_ui_model::device_connection::{Dialog, IpSearch, SettingsTab};
use lasercraft_xtool::device_details::DeviceDetails;

/// The connection dialog's GPUI handles; its workflow state and rules live
/// in [`DeviceConnectionState`].
#[derive(Default)]
pub struct DeviceConnectionUi {
    pub state: DeviceConnectionState,
    focus: Option<[FocusHandle; 5]>,
    menu_focus: Option<[FocusHandle; 4]>,
    firmware: firmware::FirmwareUi,
    overlay_focus: Option<FocusHandle>,
    settings_focus: Option<[FocusHandle; 5]>,
    settings_retry_focus: Option<FocusHandle>,
    firmware_check_focus: Option<FocusHandle>,
    settings_scroll: ScrollHandle,
    settings_tabs_scroll: ScrollHandle,
    settings_tab_reveal: Option<[SettingsFocusReveal; 5]>,
    settings_radio_reveal: Option<[SettingsFocusReveal; 10]>,
    timeout_reveal: Option<SettingsFocusReveal>,
    settings_radio_focus: Option<[FocusHandle; 10]>,
    timeout_input: Option<Entity<InputState>>,
    timeout_subscription: Option<Subscription>,
    ip_input: Option<Entity<InputState>>,
    ip_subscription: Option<Subscription>,
}

// Retain the subscription alongside its anchor so keyboard traversal reveals
// controls inside either independently scrolling settings pane.
struct SettingsFocusReveal {
    anchor: ScrollAnchor,
    _subscription: Subscription,
}

impl SettingsFocusReveal {
    fn new(
        focus: &FocusHandle,
        scroll: &ScrollHandle,
        window: &mut Window,
        cx: &mut Context<Studio>,
    ) -> Self {
        let anchor = ScrollAnchor::for_handle(scroll.clone());
        let reveal = anchor.clone();
        let subscription = cx.on_focus(focus, window, move |_, window, cx| {
            if window.last_input_was_keyboard() {
                reveal.scroll_to(window, cx);
                cx.notify();
            }
        });
        Self {
            anchor,
            _subscription: subscription,
        }
    }
}

fn status(
    connection: &ConnectionSnapshot,
    runtime: Option<&(u64, RuntimeSnapshot)>,
) -> (&'static str, u32) {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .map(|now| now.as_millis());
    let (label, tone) = status_at(connection, runtime, now);
    let color = match tone {
        StatusTone::Success => palette().success,
        StatusTone::Warning => palette().warning_text,
        StatusTone::Danger => palette().danger,
        StatusTone::Muted => palette().text_muted,
    };
    (label, color)
}

/// Independently drawn miniature of the device: amber lid, white chassis, dark window.
fn machine_thumbnail() -> Div {
    machine_illustration(1.)
}

pub(super) fn machine_illustration(scale: f32) -> Div {
    div()
        .w(px(42. * scale))
        .h(px(28. * scale))
        .flex_shrink_0()
        .relative()
        .child(
            div()
                .absolute()
                .top(px(6. * scale))
                .left(px(1. * scale))
                .w(px(40. * scale))
                .h(px(16. * scale))
                .rounded(px(2. * scale))
                .border_1()
                .border_color(rgb(palette().border_strong))
                .bg(rgb(palette().raised)),
        )
        .child(
            div()
                .absolute()
                .top(px(7. * scale))
                .left(px(3. * scale))
                .w(px(36. * scale))
                .h(px(7. * scale))
                .border_1()
                .border_color(rgb(0x80532e))
                .bg(rgb(0xbd783c)),
        )
        .child(
            div()
                .absolute()
                .top(px(9. * scale))
                .left(px(5. * scale))
                .w(px(32. * scale))
                .h(px(3. * scale))
                .bg(rgb(0x3d2b20)),
        )
        .child(
            div()
                .absolute()
                .top(px(18. * scale))
                .left(px(5. * scale))
                .w(px(10. * scale))
                .h(px(1. * scale))
                .bg(rgb(0xa1a7ae)),
        )
        .child(
            div()
                .absolute()
                .top(px(18. * scale))
                .right(px(5. * scale))
                .w(px(2. * scale))
                .h(px(2. * scale))
                .rounded_full()
                .bg(rgb(0x7f8790)),
        )
}

fn control(id: &'static str, label: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .h(px(32.))
        .px(px(12.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(5.))
        .border_1()
        .border_color(rgb(palette().border))
        .cursor_pointer()
        .text_size(px(12.))
        .focus_visible(|style| style.border_color(rgb(palette().accent)))
        .when(id != "device-ip-connect", |element| {
            element.hover(|style| style.border_color(rgb(palette().border_strong)))
        })
        .child(label)
}

/// The tabs filled by the details read. The others never start it: a read in
/// flight disables their controls.
fn shows_device_details(tab: SettingsTab) -> bool {
    matches!(
        tab,
        SettingsTab::Basic | SettingsTab::Working | SettingsTab::Calibration
    )
}

fn known(value: Option<String>) -> String {
    value.unwrap_or_else(|| "Not available".into())
}

fn yes_no(value: Option<bool>, yes: &'static str, no: &'static str) -> String {
    known(value.map(|value| if value { yes } else { no }.to_owned()))
}

/// Rows of the details panes: long identifiers wrap instead of overflowing.
fn detail_rows(rows: impl IntoIterator<Item = (&'static str, String)>) -> Div {
    div().flex().flex_col().gap(px(4.)).children(
        rows.into_iter()
            .map(|(label, value)| settings_row(label, value)),
    )
}

fn section(title: &'static str) -> Div {
    div().mt(px(8.)).text_size(px(15.)).child(title)
}

fn basic_details_content(details: &DeviceDetails) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(detail_rows([
            (
                "Laser module serial number",
                known(details.laser_serial.clone()),
            ),
            ("Laser type", known(details.laser_type.clone())),
            ("Device ID", known(details.device_id.clone())),
            ("Hardware ID", known(details.hardware_id.clone())),
        ]))
        .child(section("Network"))
        .child(detail_rows([
            ("Wi-Fi network", known(details.wifi_name.clone())),
            (
                "Wi-Fi signal",
                known(details.wifi_signal_dbm.map(|value| format!("{value} dBm"))),
            ),
            ("IP address", known(details.ip_address.clone())),
            ("MAC address", known(details.mac_address.clone())),
            ("Bluetooth name", known(details.bluetooth_name.clone())),
        ]))
        .child(section("Firmware components"))
        .child(detail_rows([(
            "Build date",
            known(details.firmware_build.clone()),
        )]))
        .child(detail_rows(details.firmware_parts.clone()))
}

fn working_info_content(details: &DeviceDetails) -> Div {
    let usage = &details.usage;
    let count = |value: Option<u64>| known(value.map(|value| value.to_string()));
    div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(section("Current state"))
        .child(detail_rows([
            ("Fitted module", head_module_label(details.head_module)),
            ("Fitted accessory tool", head_tool_label(details.head_tool)),
            ("Cover", yes_no(details.cover_closed, "Closed", "Open")),
            (
                "Drawer",
                yes_no(details.drawer_in_place, "In place", "Pulled out"),
            ),
            (
                "USB safety key",
                yes_no(details.safety_key_inserted, "Inserted", "Removed"),
            ),
            (
                "Riser base",
                yes_no(details.riser_fitted, "Fitted", "Not fitted"),
            ),
            (
                "Head temperature",
                known(
                    details
                        .head_temperature_c
                        .map(|value| format!("{value:.0} °C")),
                ),
            ),
        ]))
        .child(section("Usage"))
        .child(detail_rows([
            (
                "Powered on",
                known(usage.powered_seconds.map(duration_label)),
            ),
            (
                "Processing",
                known(usage.working_seconds.map(duration_label)),
            ),
            ("Jobs sent from an app", count(usage.online_jobs)),
            ("Offline jobs", count(usage.offline_jobs)),
        ]))
        .child(section("Times each module was fitted"))
        .child(detail_rows(
            usage
                .fitted
                .iter()
                .map(|(label, count)| (*label, count.to_string())),
        ))
}

fn calibration_content(details: &DeviceDetails) -> Div {
    let point = |value: Option<[f64; 3]>| {
        value.map_or_else(
            || "Not calibrated".to_owned(),
            |xyz| {
                // Adding zero turns the machine's "-0.0" into a plain 0.
                let [x, y, z] = xyz.map(|value| value + 0.);
                format!("{x}, {y}, {z}")
            },
        )
    };
    let [laser_1, laser_2, laser_3] = details.laser_points;
    let [tool_1, tool_2, tool_3, tool_4] = details.tool_points;
    div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(section("Laser module"))
        .child(detail_rows([
            ("Point 1", point(laser_1)),
            ("Point 2", point(laser_2)),
            ("Point 3", point(laser_3)),
        ]))
        .child(section("Accessory tools"))
        .child(detail_rows([
            ("Point 1", point(tool_1)),
            ("Point 2", point(tool_2)),
            ("Point 3", point(tool_3)),
            ("Point 4", point(tool_4)),
        ]))
}

/// Module codes read on M1 Ultra hardware; 3 is the 20 W code this app was
/// first qualified with. An unknown code is shown as is.
fn head_module_label(code: Option<i64>) -> String {
    match code {
        None => "Not available".into(),
        Some(0) => "None".into(),
        Some(15) => "10 W laser".into(),
        Some(3 | 16) => "20 W laser".into(),
        Some(29) => "Multi-function module".into(),
        Some(31) => "Inkjet module".into(),
        Some(code) => format!("Unknown (code {code})"),
    }
}

fn head_tool_label(code: Option<i64>) -> String {
    match code {
        None => "Not available".into(),
        Some(41) => "None".into(),
        Some(42) => "Fine-point pen".into(),
        Some(43) => "Fine-point blade".into(),
        Some(44) => "Hot foil pen".into(),
        Some(code) => format!("Unknown (code {code})"),
    }
}

fn duration_label(seconds: u64) -> String {
    format!("{} h {:02} min", seconds / 3600, seconds / 60 % 60)
}

/// The last connection problem in plain words.
fn connection_problem(kind: &str) -> String {
    match kind {
        "timeout" => "The machine did not answer in time. Check that it is on and on the same network, then connect again.".into(),
        "disconnected" | "transport" => "The connection to the machine was lost. Check that it is on and on the same network, then connect again.".into(),
        "identity_mismatch" => "The machine is not the one expected: its model, firmware or laser module is different. Choose it again with Select device.".into(),
        "device_refused" => "The machine refused the request. Close xTool Studio if it is connected, then connect again.".into(),
        "trusted_device_storage_failed" => "Connected, but this machine could not be remembered. It may need confirmation after restarting.".into(),
        other => format!("The connection failed ({}). Connect again.", other.replace('_', " ")),
    }
}

fn module_label(power_w: f64) -> String {
    format!("{power_w} W laser")
}

fn settings_row(label: &'static str, value: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(20.))
        .min_h(px(40.))
        .child(div().flex_1().child(label))
        .child(div().w(px(210.)).child(value.into()))
}

fn settings_number(label: &'static str, value: Option<u32>, unit: &'static str) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(20.))
        .min_h(px(56.))
        .child(div().flex_1().child(label))
        .child(
            div()
                .w(px(210.))
                .h(px(32.))
                .px(px(8.))
                .rounded(px(6.))
                .bg(rgb(palette().window))
                .flex()
                .items_center()
                .justify_between()
                .child(value.map_or_else(|| "Not available".into(), |n| n.to_string()))
                .child(div().text_color(rgb(palette().text_muted)).child(unit)),
        )
}

fn settings_switch(label: &'static str, value: Option<bool>) -> Div {
    let state = match value {
        None => div()
            .text_color(rgb(palette().text_muted))
            .child("Not available"),
        Some(on) => div()
            .w(px(36.))
            .h(px(20.))
            .rounded_full()
            .bg(rgb(if on {
                palette().success
            } else {
                palette().raised
            }))
            .flex()
            .items_center()
            .px(px(2.))
            .when(on, |row| row.justify_end())
            .child(
                div()
                    .w(px(16.))
                    .h(px(16.))
                    .rounded_full()
                    .bg(rgb(palette().panel)),
            ),
    };
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(20.))
        .min_h(px(40.))
        .child(label)
        .child(state)
}

fn settings_radios(label: &'static str, choices: &[&'static str], selected: Option<usize>) -> Div {
    let mut row = div().flex().items_center().gap(px(22.)).flex_wrap();
    for (index, label) in choices.iter().enumerate() {
        row = row.child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .w(px(16.))
                        .h(px(16.))
                        .rounded_full()
                        .border_color(rgb(if selected == Some(index) {
                            palette().success
                        } else {
                            palette().border
                        }))
                        .when(selected == Some(index), |circle| circle.border_3())
                        .when(selected != Some(index), |circle| circle.border_1()),
                )
                .child(*label),
        );
    }
    div()
        .flex()
        .flex_col()
        .gap(px(16.))
        .py(px(12.))
        .when(!label.is_empty(), |group| group.child(label))
        .child(row)
        .when(selected.is_none(), |group| {
            group.child(
                div()
                    .text_color(rgb(palette().text_muted))
                    .child("Not available"),
            )
        })
}

fn device_settings_content(settings: &DeviceSettings) -> Div {
    let flame = observed_value(&settings.flame_level_hl_select);
    let fan = observed_value(&settings.purifier_speed).and_then(|value| {
        [105, 150, 200, 255]
            .iter()
            .position(|choice| *choice == value)
    });
    let light = observed_value(&settings.fill_light_brightness)
        .filter(|value| *value <= 255)
        .map(|value| (f64::from(value) / 255. * 100.).round() as u32);
    div()
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(settings_switch(
            "Flame alarm",
            flame.map(|value| value != 0),
        ))
        .child(settings_radios(
            "",
            &["Low sensitivity", "High sensitivity"],
            match flame {
                Some(1) => Some(0),
                Some(3) => Some(1),
                _ => None,
            },
        ))
        .child(settings_switch(
            "Stops when moved",
            observed_value(&settings.working_mode).map(|mode| mode == WorkingMode::Normal),
        ))
        .child(
            div()
                .mt(px(10.))
                .child("Exhaust fan (for laser processing)"),
        )
        .child(
            div()
                .text_size(px(12.))
                .text_color(rgb(palette().text_muted))
                .child("Fan availability not available"),
        )
        .child(settings_number(
            "Exhaust time after processing",
            observed_value(&settings.purifier_timeout_seconds),
            "S",
        ))
        .child(settings_switch(
            "Fan blocking detection",
            observed_value(&settings.purifier_block_alarm),
        ))
        .child(settings_radios(
            "Exhaust fan speed setting",
            &["1", "2", "3", "4"],
            fan,
        ))
        .child(settings_row("Ink module test", "Not available"))
        .child(settings_number("Fill light brightness", light, "%"))
        .child(settings_switch(
            "Buzzer",
            observed_value(&settings.beep_enable),
        ))
}

impl Studio {
    fn bind_timeout_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let connection = self.handle.device().connection.clone();
        let Some(snapshot) = self
            .device_connection
            .state
            .settings
            .as_ref()
            .filter(|snapshot| {
                snapshot.connection_epoch == connection.epoch
                    && snapshot.state == IdentityState::Succeeded
                    && connection.state == ConnectionState::Connected
            })
        else {
            return;
        };
        let Some(observation) = snapshot.last_success.as_ref() else {
            return;
        };
        let binding = (
            self.device_connection.state.generation,
            connection.epoch,
            snapshot.attempt_id.unwrap_or(0),
            observation.observed_at_ms,
        );
        if self.device_connection.state.timeout_binding == Some(binding) {
            return;
        }
        let value = timeout_observation(&observation.settings)
            .map_or_else(String::new, |value| value.to_string());
        self.device_connection.state.timeout_binding = Some(binding);
        if let Some(input) = self.device_connection.timeout_input.as_ref() {
            if !self.device_connection.state.timeout_dirty {
                input.update(cx, |state, cx| state.set_value(value, window, cx));
            }
            return;
        }
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(value)
                .placeholder("1–600")
                .validate(|text, _| text.len() <= 12)
        });
        self.device_connection.timeout_subscription = Some(cx.subscribe_in(
            &input,
            window,
            |this, input, event, _, cx| {
                if this.device_connection.state.dialog != Some(Dialog::Settings) {
                    return;
                }
                match event {
                    InputEvent::Change => {
                        this.device_connection.state.timeout_dirty = true;
                        this.device_connection.state.settings_edit_error = None;
                    }
                    InputEvent::PressEnter {
                        secondary: false,
                        shift: false,
                    } => match timeout_draft(&input.read(cx).value()) {
                        Ok(value) => this
                            .submit_device_setting(DeviceSettingEdit::PurifierTimeout(value), cx),
                        Err(error) => {
                            this.device_connection.state.settings_edit_error = Some(error.into())
                        }
                    },
                    _ => {}
                }
                cx.notify();
            },
        ));
        self.device_connection.timeout_reveal = Some(SettingsFocusReveal::new(
            &input.read(cx).focus_handle(cx),
            &self.device_connection.settings_scroll,
            window,
            cx,
        ));
        self.device_connection.timeout_input = Some(input);
    }

    fn setting_edit_enabled(&self, edit: DeviceSettingEdit) -> bool {
        let connection = self.handle.device().connection.clone();
        if connection.state != ConnectionState::Connected
            || connection.pending_operation.is_some()
            || self.device_connection.state.settings_request_pending
            || self.device_connection.state.settings_error.is_some()
        {
            return false;
        }
        self.device_connection
            .state
            .settings
            .as_ref()
            .is_some_and(|snapshot| {
                snapshot.connection_epoch == connection.epoch
                    && snapshot.state == IdentityState::Succeeded
                    && snapshot.last_success.as_ref().is_some_and(|observation| {
                        observation.accessories.as_ref().is_some_and(|accessories| {
                            edit.eligible(&observation.settings, accessories)
                        })
                    })
            })
    }

    fn submit_device_setting(&mut self, edit: DeviceSettingEdit, cx: &mut Context<Self>) {
        if self.device_connection.state.dialog != Some(Dialog::Settings)
            || !self.setting_edit_enabled(edit)
        {
            return;
        }
        if self
            .device_connection
            .state
            .settings
            .as_ref()
            .and_then(|snapshot| snapshot.last_success.as_ref())
            .is_some_and(|observation| edit.confirmed_by(&observation.settings))
        {
            return;
        }
        let epoch = self.handle.device().connection.epoch;
        let generation = self.device_connection.state.generation;
        self.device_connection.state.settings_request_pending = true;
        self.device_connection.state.settings_edit_error = None;
        if matches!(edit, DeviceSettingEdit::PurifierTimeout(_)) {
            self.device_connection.state.timeout_dirty = false;
        }
        let handle = self.handle.clone();
        cx.spawn(async move |view, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { handle.set_device_setting_connected(epoch, edit) })
                .await;
            let _ = view.update(cx, |studio, cx| {
                if studio.device_connection.state.dialog != Some(Dialog::Settings)
                    || studio.device_connection.state.generation != generation
                    || studio.device_connection.state.settings_epoch != Some(epoch)
                {
                    return;
                }
                studio.device_connection.state.settings_request_pending = false;
                let connection = studio.handle.device().connection.clone();
                if connection.epoch != epoch || connection.state != ConnectionState::Connected {
                    studio.device_connection.state.settings = None;
                    studio.device_connection.state.settings_error = Some(
                        "Connection changed. Reconnect and refresh settings to check the value."
                            .into(),
                    );
                } else {
                    match result {
                        Ok(snapshot) => studio.device_connection.state.settings = Some(snapshot),
                        Err(_) => {
                            studio.device_connection.state.settings_edit_error = Some(
                                "The edit was not admitted. Refresh settings before trying again."
                                    .into(),
                            )
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn accessory_editing_content(&self, settings: &DeviceSettings, cx: &mut Context<Self>) -> Div {
        let mut content = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child("Auto-adjustment for the air assist set");
        let handles = self
            .device_connection
            .settings_radio_focus
            .as_ref()
            .expect("settings radio focus");
        for (group, label, observed) in [
            (0, "Cut", observed_value(&settings.airassist_cut)),
            (1, "Engrave", observed_value(&settings.airassist_grave)),
        ] {
            let mut row = div().flex().items_center().gap(px(22.));
            for level in 0..=4u8 {
                let edit = if group == 0 {
                    DeviceSettingEdit::CutLevel(level)
                } else {
                    DeviceSettingEdit::EngraveLevel(level)
                };
                let enabled = self.setting_edit_enabled(edit);
                let selected = observed == Some(level);
                let item = div()
                    .id(SharedString::from(format!(
                        "accessory-level-{group}-{level}"
                    )))
                    .debug_selector(move || format!("accessory-level-{group}-{level}"))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .py(px(4.))
                    .anchor_scroll(Some(
                        self.device_connection
                            .settings_radio_reveal
                            .as_ref()
                            .expect("settings radio reveal")[group * 5 + usize::from(level)]
                        .anchor
                        .clone(),
                    ))
                    .when(enabled, |item| {
                        item.track_focus(&handles[group * 5 + usize::from(level)])
                            .cursor_pointer()
                    })
                    .when(!enabled, |item| item.opacity(0.55))
                    .focus_visible(|style| style.bg(rgb(palette().accent_soft)).rounded(px(3.)))
                    .child(
                        div()
                            .w(px(16.))
                            .h(px(16.))
                            .rounded_full()
                            .border_color(rgb(if selected {
                                palette().success
                            } else {
                                palette().border
                            }))
                            .when(selected, |circle| circle.border_3())
                            .when(!selected, |circle| circle.border_1()),
                    )
                    .child(level.to_string())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if enabled {
                            this.submit_device_setting(edit, cx);
                        }
                    }));
                row = row.child(item);
            }
            content = content.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(16.))
                    .py(px(12.))
                    .child(label)
                    .child(row),
            );
        }
        let timeout_enabled = self.setting_edit_enabled(DeviceSettingEdit::PurifierTimeout(1));
        let mut timeout = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(20.))
            .min_h(px(56.))
            .child(
                div()
                    .flex_1()
                    .child("Purifier working time after processing"),
            );
        if let Some(input) = &self.device_connection.timeout_input {
            input.update(cx, |state, cx| state.set_disabled(!timeout_enabled, cx));
            let focus_input = input.clone();
            timeout = timeout.child(
                div()
                    .id("accessory-timeout-input")
                    .anchor_scroll(
                        self.device_connection
                            .timeout_reveal
                            .as_ref()
                            .map(|reveal| reveal.anchor.clone()),
                    )
                    .w(px(210.))
                    .h(px(32.))
                    .px(px(8.))
                    .rounded(px(6.))
                    .bg(rgb(palette().window))
                    .border_1()
                    .border_color(rgba(0x00000000))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .when(timeout_enabled, |field| {
                        field
                            .track_focus(&input.read(cx).focus_handle(cx))
                            .in_focus(|style| style.border_color(rgb(palette().success)))
                            .cursor(CursorStyle::IBeam)
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |_, _, window, cx| {
                            if timeout_enabled {
                                focus_input.update(cx, |state, cx| state.focus(window, cx));
                            }
                        }),
                    )
                    .child(div().flex_1().min_w_0().child(Input::new(input)))
                    .child("S"),
            );
        } else {
            timeout = timeout.child("Not available");
        }
        content = content.child(timeout).child(
            div()
                .text_size(px(12.))
                .text_color(rgb(
                    if self.device_connection.state.settings_edit_error.is_some() {
                        palette().danger
                    } else {
                        palette().text_muted
                    },
                ))
                .child(
                    self.device_connection
                        .state
                        .settings_edit_error
                        .clone()
                        .unwrap_or_else(|| {
                            "Enter to save. Values are checked with the device.".into()
                        }),
                ),
        );
        if !self.setting_edit_enabled(DeviceSettingEdit::CutLevel(0))
            && !self.device_connection.state.settings_request_pending
            && self
                .device_connection
                .state
                .settings
                .as_ref()
                .is_some_and(|snapshot| snapshot.state == IdentityState::Succeeded)
        {
            content = content.child(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(palette().text_muted))
                    .child("Air assist editing is unavailable for the observed accessory state."),
            );
        }
        content
    }

    fn open_device_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let connection = self.handle.device().connection.clone();
        if connection.state != ConnectionState::Connected {
            self.open_devices(window, cx);
            return;
        }
        if let Some(reason) = self.selection_blocker() {
            self.message = Notice::info(reason);
            cx.notify();
            return;
        }
        self.device_connection.state.menu_open = false;
        self.device_connection.state.dialog = Some(Dialog::Settings);
        self.device_connection.state.generation =
            self.device_connection.state.generation.wrapping_add(1);
        self.device_connection.state.settings_tab = SettingsTab::Basic;
        self.device_connection.state.details_requested = false;
        self.device_connection.state.settings_request_pending = false;
        // Opening during a retained write observes that operation instead of
        // attempting another read or mistaking an unset epoch for disconnect.
        self.device_connection.state.settings_epoch = Some(connection.epoch);
        self.device_connection.state.settings = Some(self.handle.device().settings.clone());
        self.device_connection.state.settings_error = None;
        self.device_connection.state.settings_edit_error = None;
        self.device_connection.timeout_input = None;
        self.device_connection.timeout_subscription = None;
        self.device_connection.timeout_reveal = None;
        self.device_connection.state.timeout_binding = None;
        self.device_connection.state.timeout_dirty = false;
        self.device_connection
            .settings_radio_focus
            .get_or_insert_with(|| {
                std::array::from_fn(|index| {
                    cx.focus_handle()
                        .tab_stop(true)
                        .tab_index(index as isize + 7)
                })
            });
        self.device_connection
            .overlay_focus
            .get_or_insert_with(|| cx.focus_handle().tab_stop(false));
        let focus = self.device_connection.focus.get_or_insert_with(|| {
            std::array::from_fn(|index| cx.focus_handle().tab_stop(true).tab_index(index as isize))
        });
        focus[0].focus(window, cx);
        self.device_connection
            .settings_focus
            .get_or_insert_with(|| {
                std::array::from_fn(|index| {
                    cx.focus_handle()
                        .tab_stop(true)
                        .tab_index(index as isize + 1)
                })
            });
        self.device_connection
            .firmware_check_focus
            .get_or_insert_with(|| cx.focus_handle().tab_stop(true).tab_index(6));
        self.device_connection
            .settings_retry_focus
            .get_or_insert_with(|| cx.focus_handle().tab_stop(true).tab_index(6));
        let ui = &mut self.device_connection;
        ui.settings_scroll.set_offset(point(px(0.), px(0.)));
        ui.settings_tabs_scroll.set_offset(point(px(0.), px(0.)));
        ui.settings_tab_reveal = Some(std::array::from_fn(|index| {
            SettingsFocusReveal::new(
                &ui.settings_focus.as_ref().expect("settings tab focus")[index],
                &ui.settings_tabs_scroll,
                window,
                cx,
            )
        }));
        ui.settings_radio_reveal = Some(std::array::from_fn(|index| {
            SettingsFocusReveal::new(
                &ui.settings_radio_focus
                    .as_ref()
                    .expect("settings radio focus")[index],
                &ui.settings_scroll,
                window,
                cx,
            )
        }));
        self.refresh_device_settings(cx);
        cx.notify();
    }

    /// Read the machine details once per opened dialog, after the settings
    /// read. A busy device is asked again on its next update.
    fn request_device_details(&mut self) {
        let state = &self.device_connection.state;
        let connection = &self.handle.device().connection;
        if state.dialog != Some(Dialog::Settings)
            || state.details_requested
            || !shows_device_details(state.settings_tab)
            || !settings_refresh_available(connection, state.settings_request_pending)
        {
            return;
        }
        self.device_connection.state.details_requested = self
            .handle
            .refresh_device_details_connected(connection.epoch)
            .is_ok();
    }

    fn refresh_device_settings(&mut self, cx: &mut Context<Self>) {
        if self.device_connection.state.dialog != Some(Dialog::Settings)
            || self.device_connection.state.settings_request_pending
        {
            return;
        }
        let connection = self.handle.device().connection.clone();
        if connection.state != ConnectionState::Connected {
            self.device_connection.state.settings = None;
            self.device_connection.state.settings_error =
                Some("Device disconnected. Reconnect to read settings.".into());
            cx.notify();
            return;
        }
        // Admission completion is not operation completion. Preserve the active
        // observation/outcome until the shared owner releases its reservation.
        if !settings_refresh_available(
            &connection,
            self.device_connection.state.settings_request_pending,
        ) {
            return;
        }
        let epoch = connection.epoch;
        let generation = self.device_connection.state.generation;
        self.device_connection.state.settings_error = None;
        self.device_connection.state.settings_edit_error = None;
        self.device_connection.state.timeout_dirty = false;
        self.device_connection.state.timeout_binding = None;
        self.device_connection.state.settings_epoch = Some(epoch);
        self.device_connection.state.settings_request_pending = true;
        let handle = self.handle.clone();
        cx.spawn(async move |view, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { handle.refresh_device_settings_connected(epoch) })
                .await;
            let _ = view.update(cx, |studio, cx| {
                if studio.device_connection.state.dialog != Some(Dialog::Settings)
                    || studio.device_connection.state.generation != generation
                    || studio.device_connection.state.settings_epoch != Some(epoch)
                {
                    return;
                }
                studio.device_connection.state.settings_request_pending = false;
                let current = studio.handle.device().connection.clone();
                if current.epoch != epoch || current.state != ConnectionState::Connected {
                    studio.device_connection.state.settings = None;
                    studio.device_connection.state.settings_error =
                        Some("Connection changed. Reopen Device settings.".into());
                } else {
                    match result {
                        Ok(snapshot) => studio.device_connection.state.settings = Some(snapshot),
                        Err(error) if error.code == "device_busy" => {
                            let snapshot = studio.handle.device().settings.clone();
                            studio
                                .device_connection
                                .state
                                .recover_busy_settings_refresh(Some(snapshot));
                        }
                        Err(_) => {
                            studio.device_connection.state.settings_error =
                                Some("Could not read device settings. Try again.".into())
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn open_devices(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(reason) = self.selection_blocker() {
            self.message = Notice::info(reason);
            cx.notify();
            return;
        }
        self.cancel_clipboard();
        self.cancel_pending_delete();
        self.device_connection.state.menu_open = false;
        self.device_connection
            .overlay_focus
            .get_or_insert_with(|| cx.focus_handle().tab_stop(false));
        self.device_connection.state.dialog = Some(Dialog::Devices);
        self.device_connection.state.generation =
            self.device_connection.state.generation.wrapping_add(1);
        self.device_connection.state.message = None;
        let focus = self.device_connection.focus.get_or_insert_with(|| {
            std::array::from_fn(|index| cx.focus_handle().tab_stop(true).tab_index(index as isize))
        });
        focus[2].focus(window, cx);
        self.refresh_devices(cx);
        self.observe_discovery(cx);
    }

    pub(super) fn close_devices(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.device_connection.state.dialog = None;
        self.device_connection.state.connection_review = None;
        self.device_connection.state.menu_open = false;
        self.device_connection.state.generation =
            self.device_connection.state.generation.wrapping_add(1);
        self.device_connection.state.pending = false;
        self.device_connection.state.ip_search = None;
        self.device_connection.ip_input = None;
        self.device_connection.ip_subscription = None;
        self.device_connection.state.settings = None;
        self.device_connection.state.settings_epoch = None;
        self.device_connection.state.settings_request_pending = false;
        self.device_connection.state.settings_error = None;
        if let Some(focus) = &self.editor_root_focus {
            focus.focus(window, cx);
        }
        cx.notify();
    }

    fn refresh_devices(&mut self, cx: &mut Context<Self>) {
        if self.device_connection.state.pending
            || self.handle.device_discovery_snapshot().phase == DiscoveryPhase::Searching
        {
            return;
        }
        self.device_connection.state.pending = true;
        self.device_connection.state.connecting = false;
        self.device_connection.state.message = None;
        self.device_connection.state.selected = None;
        self.device_connection.state.connection_review = None;
        let generation = self.device_connection.state.generation;
        let epoch = self.handle.device().connection.epoch;
        self.device_connection.state.discovery_epoch = Some(epoch);
        let handle = self.handle.clone();
        cx.spawn(async move |view, cx| {
            let reply = cx
                .background_executor()
                .spawn(async move {
                    handle.action(
                        "discover_devices",
                        json!({"expected_connection_epoch":epoch}),
                        false,
                    )
                })
                .await;
            let _ = view.update(cx, |studio, cx| {
                if studio.device_connection.state.generation != generation {
                    return;
                }
                studio.device_connection.state.pending = false;
                if studio.handle.device().connection.epoch != epoch {
                    studio.device_connection.state.message =
                        Some("Connection changed. Refresh the device list.".into());
                } else if !reply.ok {
                    studio.device_connection.state.message = Some(
                        reply
                            .error
                            .unwrap_or_else(|| "Device search failed. Refresh to retry.".into()),
                    );
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn select_device(&mut self, cx: &mut Context<Self>) {
        if self.device_connection.state.pending {
            return;
        }
        if self.handle.device().connection.state == ConnectionState::Connected {
            self.device_connection.state.message = Some(
                "Disconnect the current device from its menu before connecting another device."
                    .into(),
            );
            cx.notify();
            return;
        }
        let Some(snapshot) = &self.device_connection.state.snapshot else {
            return;
        };
        let Some(candidate) = snapshot.candidates.iter().find(|candidate| {
            Some(&candidate.id) == self.device_connection.state.selected.as_ref()
        }) else {
            return;
        };
        if candidate.device_code != "ZH009" {
            self.device_connection.state.message =
                Some("Choose an M1 Ultra; this device model is not supported.".into());
            cx.notify();
            return;
        }
        let id = candidate.id.clone();
        let name = candidate.name.clone();
        let discovery_generation = snapshot.generation;
        let epoch = self.handle.device().connection.epoch;
        let request = if let Some(review) = self.device_connection.state.connection_review.take() {
            if review.address != candidate.address
                || review.discovery_generation != discovery_generation
                || review.connection_epoch != epoch
            {
                self.device_connection.state.message =
                    Some("Device selection changed. Connect again to review it.".into());
                cx.notify();
                return;
            }
            (
                "trust_discovered_device",
                json!({"review_id":review.review_id,
                "expected_discovery_generation":review.discovery_generation,
                "expected_connection_epoch":review.connection_epoch}),
            )
        } else {
            (
                "select_discovered_device",
                json!({"candidate_id":id,
                "expected_discovery_generation":discovery_generation,"expected_connection_epoch":epoch}),
            )
        };
        self.invalidate_frame_candidate();
        self.invalidate_upload_candidate();
        self.device_connection.state.pending = true;
        self.device_connection.state.connecting = true;
        self.device_connection.state.message = None;
        let generation = self.device_connection.state.generation;
        let handle = self.handle.clone();
        cx.spawn(async move |view, cx| {
            let reply = cx
                .background_executor()
                .spawn(async move { handle.action(request.0, request.1, false) })
                .await;
            let _ = view.update(cx, |studio, cx| {
                if studio.device_connection.state.generation != generation {
                    return;
                }
                studio.device_connection.state.pending = false;
                if reply.ok {
                    if let Some(review) = reply
                        .result
                        .as_ref()
                        .and_then(|v| v.get("connection_review"))
                        .and_then(|v| {
                            serde_json::from_value::<
                                    lasercraft::device_discovery::ConnectionReview,
                                >(v.clone())
                                .ok()
                        })
                    {
                        if studio.handle.device().connection.epoch == review.connection_epoch {
                            studio.device_connection.state.connection_review = Some(review);
                            studio.device_connection.state.dialog = Some(Dialog::Devices);
                        } else {
                            studio.device_connection.state.message =
                                Some("Connection changed. Select the device again.".into());
                        }
                        cx.notify();
                        return;
                    }
                    let current = studio.handle.device().connection.clone();
                    let accepted_epoch = reply
                        .result
                        .as_ref()
                        .and_then(|value| value.get("epoch"))
                        .and_then(|value| value.as_u64());
                    if accepted_epoch == Some(current.epoch) {
                        studio.device_connection.state.connected_name = Some((current.epoch, name));
                        studio.device_connection.state.dialog = None;
                        studio.device_connection.state.ip_search = None;
                        studio.device_connection.ip_input = None;
                        studio.device_connection.ip_subscription = None;
                    } else {
                        studio.device_connection.state.message =
                            Some("Connection changed. Refresh the device list.".into());
                    }
                } else {
                    studio.device_connection.state.message =
                        Some(reply.error.unwrap_or_else(|| {
                            "Connection failed. Select a device and try again.".into()
                        }));
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn open_ip_connection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.device_connection.state.generation =
            self.device_connection.state.generation.wrapping_add(1);
        self.device_connection
            .overlay_focus
            .get_or_insert_with(|| cx.focus_handle().tab_stop(false));
        self.device_connection.state.dialog = Some(Dialog::Ip);
        self.device_connection.state.pending = false;
        self.device_connection.state.ip_search = None;
        self.device_connection.state.message = None;
        self.device_connection.state.ip_draft.clear();
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Please enter the ip address")
                .validate(|text, _| text.len() <= 64)
        });
        self.device_connection.ip_subscription = Some(cx.subscribe_in(
            &input,
            window,
            |this, input, event, _, cx| {
                if this.device_connection.state.dialog != Some(Dialog::Ip) {
                    return;
                }
                match event {
                    InputEvent::Change => {
                        this.device_connection.state.ip_draft = input.read(cx).value().to_string();
                        this.device_connection.state.generation =
                            this.device_connection.state.generation.wrapping_add(1);
                        this.device_connection.state.ip_search = None;
                        this.device_connection.state.pending = false;
                        this.device_connection.state.message = None;
                    }
                    InputEvent::PressEnter {
                        secondary: false,
                        shift: false,
                    } => this.connect_ip_address(cx),
                    _ => {}
                }
                cx.notify();
            },
        ));
        input.read(cx).focus_handle(cx).focus(window, cx);
        self.device_connection.ip_input = Some(input);
        self.observe_discovery(cx);
        cx.notify();
    }

    pub(super) fn cancel_ip_connection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.device_connection.state.generation =
            self.device_connection.state.generation.wrapping_add(1);
        self.device_connection.state.dialog = Some(Dialog::Devices);
        self.device_connection.state.pending = false;
        self.device_connection.state.ip_search = None;
        self.device_connection.ip_input = None;
        self.device_connection.ip_subscription = None;
        self.device_connection.state.message = None;
        if let Some(focus) = &self.device_connection.focus {
            focus[2].focus(window, cx);
        }
        cx.notify();
    }

    fn connect_ip_address(&mut self, cx: &mut Context<Self>) {
        if self.device_connection.state.pending {
            return;
        }
        let address = match device_ip_address(&self.device_connection.state.ip_draft) {
            Ok(address) => address,
            Err(error) => {
                self.device_connection.state.message = Some(error.into());
                cx.notify();
                return;
            }
        };
        let connection = self.handle.device().connection.clone();
        if connection.state == ConnectionState::Connected {
            self.device_connection.state.message = Some(
                "Disconnect the current device from its menu before connecting another device."
                    .into(),
            );
            cx.notify();
            return;
        }
        self.device_connection.state.pending = true;
        self.device_connection.state.connecting = false;
        self.device_connection.state.message = None;
        let generation = self.device_connection.state.generation;
        let epoch = connection.epoch;
        if self.handle.device_discovery_snapshot().phase == DiscoveryPhase::Searching {
            self.device_connection.state.ip_search = Some(IpSearch {
                started: Instant::now(),
                generation,
                connection_epoch: epoch,
                discovery_generation: 0,
                address,
            });
            cx.notify();
            return;
        }
        let handle = self.handle.clone();
        cx.spawn(async move |view, cx| {
            let reply = cx
                .background_executor()
                .spawn(async move {
                    handle.action(
                        "discover_devices",
                        json!({"address":address,"expected_connection_epoch":epoch}),
                        false,
                    )
                })
                .await;
            let _ = view.update(cx, |studio, cx| {
                if studio.device_connection.state.generation != generation
                    || studio.device_connection.state.dialog != Some(Dialog::Ip)
                {
                    return;
                }
                let discovered = reply
                    .result
                    .as_ref()
                    .and_then(|value| value.get("generation"))
                    .and_then(|value| value.as_u64());
                if studio.handle.device().connection.epoch != epoch {
                    studio.device_connection.state.pending = false;
                    studio.device_connection.state.message =
                        Some("Connection changed. Check the address and try Connect again.".into());
                } else if reply.ok
                    && let Some(discovery_generation) = discovered
                {
                    studio.device_connection.state.ip_search = Some(IpSearch {
                        started: Instant::now(),
                        generation,
                        connection_epoch: epoch,
                        discovery_generation,
                        address,
                    });
                } else {
                    studio.device_connection.state.pending = false;
                    studio.device_connection.state.message = Some(
                        reply
                            .error
                            .unwrap_or_else(|| "IP search failed. Try Connect again.".into()),
                    );
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn poll_ip_search(&mut self, epoch: u64, cx: &mut Context<Self>) {
        let Some(search) = &self.device_connection.state.ip_search else {
            return;
        };
        if self.device_connection.state.dialog != Some(Dialog::Ip)
            || self.device_connection.state.generation != search.generation
        {
            self.device_connection.state.ip_search = None;
            return;
        }
        let Some(snapshot) = &self.device_connection.state.snapshot else {
            return;
        };
        if search.discovery_generation == 0 && epoch == search.connection_epoch {
            if search.started.elapsed() > Duration::from_secs(3) {
                self.device_connection.state.ip_search = None;
                self.device_connection.state.pending = false;
                self.device_connection.state.message =
                    Some("Device search is still busy. Try Connect again.".into());
            } else if snapshot.phase != DiscoveryPhase::Searching {
                self.device_connection.state.ip_search = None;
                self.device_connection.state.pending = false;
                self.connect_ip_address(cx);
            }
            return;
        }
        let outcome = if epoch != search.connection_epoch
            || snapshot.generation != search.discovery_generation
        {
            Err("Connection or device search changed. Try Connect again.".to_owned())
        } else if snapshot.phase == DiscoveryPhase::Searching {
            return;
        } else if snapshot.phase == DiscoveryPhase::Failed {
            Err(snapshot
                .error
                .clone()
                .unwrap_or_else(|| "IP search failed. Try Connect again.".into()))
        } else if let Some(candidate) = snapshot
            .candidates
            .iter()
            .find(|candidate| candidate.address == search.address)
        {
            if candidate.device_code == "ZH009" {
                Ok(candidate.id.clone())
            } else {
                Err("Choose an M1 Ultra; this device model is not supported.".into())
            }
        } else {
            Err(
                "No device found at this IP address. Check the address and try Connect again."
                    .into(),
            )
        };
        self.device_connection.state.ip_search = None;
        self.device_connection.state.pending = false;
        match outcome {
            Ok(id) => {
                self.device_connection.state.selected = Some(id);
                self.select_device(cx);
            }
            Err(error) => self.device_connection.state.message = Some(error),
        }
        cx.notify();
    }

    fn ip_connection_dialog(&self, cx: &mut Context<Self>) -> AnyElement {
        let connect_enabled = !self.device_connection.state.pending
            && !self.device_connection.state.ip_draft.trim().is_empty();
        let input = self
            .device_connection
            .ip_input
            .as_ref()
            .expect("IP input initialized");
        let focus = self
            .device_connection
            .focus
            .as_ref()
            .expect("device dialog focus");
        let mut body = div()
            .flex_1()
            .min_h_0()
            .p(px(24.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .child("Enter the IP address of the device")
            .child(
                div()
                    .id("device-ip-input")
                    .h(px(32.))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .border_1()
                    .border_color(rgb(palette().border))
                    .rounded(px(6.))
                    .track_focus(&input.read(cx).focus_handle(cx))
                    .in_focus(|style| style.border_color(rgb(palette().success)))
                    .cursor(CursorStyle::IBeam)
                    .child(div().flex_1().min_w_0().child(Input::new(input)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| {
                            if let Some(input) = &this.device_connection.ip_input {
                                input.read(cx).focus_handle(cx).focus(window, cx);
                            }
                        }),
                    ),
            );
        if let Some(message) = &self.device_connection.state.message {
            body = body.child(
                div()
                    .text_color(rgb(palette().danger))
                    .child(message.clone()),
            );
        }
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x00000066))
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    this.cancel_ip_connection(window, cx);
                } else {
                    return; // Keep input text, clipboard and activation handling intact.
                }
                cx.stop_propagation();
            }))
            .child(
                div()
                    .w(px(720.))
                    .h(px(480.))
                    .max_w(relative(0.95))
                    .max_h(relative(0.9))
                    .flex()
                    .flex_col()
                    .bg(rgb(palette().panel))
                    .rounded(px(12.))
                    .shadow_lg()
                    .text_size(px(13.))
                    .text_color(rgb(palette().text))
                    .child(
                        div()
                            .h(px(52.))
                            .flex_shrink_0()
                            .px(px(24.))
                            .flex()
                            .items_center()
                            .border_b_1()
                            .border_color(rgb(palette().divider))
                            .text_size(px(16.))
                            .child("IP connection"),
                    )
                    .child(body)
                    .child(
                        div()
                            .h(px(64.))
                            .flex_shrink_0()
                            .px(px(24.))
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap(px(12.))
                            .border_t_1()
                            .border_color(rgb(palette().divider))
                            .child(
                                control("device-ip-cancel", "Cancel")
                                    .track_focus(&focus[0])
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.cancel_ip_connection(window, cx)
                                    })),
                            )
                            .child(
                                control(
                                    "device-ip-connect",
                                    if self.device_connection.state.pending {
                                        "Connecting…"
                                    } else {
                                        "Connect"
                                    },
                                )
                                .track_focus(&focus[3])
                                .bg(rgb(if connect_enabled {
                                    palette().primary
                                } else {
                                    palette().track
                                }))
                                .text_color(rgb(palette().on_accent))
                                .when(!connect_enabled, |button| button.cursor(CursorStyle::Arrow))
                                .hover(move |style| {
                                    style.bg(rgb(if connect_enabled {
                                        palette().primary_hover
                                    } else {
                                        palette().track
                                    }))
                                })
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        if connect_enabled {
                                            this.connect_ip_address(cx);
                                        }
                                    },
                                )),
                            ),
                    ),
            )
            .focus_trap(
                "device-ip-focus-trap",
                self.device_connection
                    .overlay_focus
                    .as_ref()
                    .expect("device overlay focus"),
            )
            .into_any_element()
    }

    /// Applies one published device snapshot: settings, simulator authority,
    /// processing status, the upload review's connection binding, the passive
    /// position, placement, discovery's connection binding and a pending repeat.
    pub(super) fn observe_device(&mut self, cx: &mut Context<Self>) {
        let device = self.handle.device();
        let connection = &device.connection;
        let ui = &mut self.device_connection;
        if ui.state.dialog == Some(Dialog::Settings) {
            if connection.state != ConnectionState::Connected
                || ui.state.settings_epoch != Some(connection.epoch)
            {
                ui.state.settings = Some(device.settings.clone());
                ui.state.settings_error = Some(
                    "Connection changed. Reconnect and refresh settings to check the value.".into(),
                );
            } else if !ui.state.settings_request_pending && ui.state.settings_error.is_none() {
                ui.state.settings = Some(device.settings.clone());
            }
            if settings_need_initial_read(
                connection,
                self.device_connection.state.settings.as_ref(),
                self.device_connection.state.settings_request_pending,
                self.device_connection.state.settings_error.is_some(),
            ) {
                self.refresh_device_settings(cx);
            }
        }
        self.request_device_details();
        self.synthetic_simulator = device.simulator_authorized;
        self.observe_processing_status(device.processing.clone());
        self.show_session_processing();
        self.upload.observe_connection(connection.clone());
        self.observe_hardware_position();
        self.observe_placement();
        self.observe_discovery(cx);
        self.resume_repeat_reconnect(cx);
        cx.notify();
    }

    /// Applies the published discovery snapshot to the open Devices or IP dialog.
    pub(super) fn observe_discovery(&mut self, cx: &mut Context<Self>) {
        let connection = self.handle.device().connection.clone();
        if matches!(
            self.device_connection.state.dialog,
            Some(Dialog::Devices | Dialog::Ip)
        ) {
            let snapshot = self.handle.device_discovery_snapshot();
            let mut changed = self.device_connection.state.snapshot.as_ref() != Some(&snapshot);
            if self
                .device_connection
                .state
                .connection_review
                .as_ref()
                .is_some_and(|review| {
                    review.discovery_generation != snapshot.generation
                        || review.connection_epoch != connection.epoch
                })
            {
                self.device_connection.state.connection_review = None;
                changed = true;
            }
            if self
                .device_connection
                .state
                .selected
                .as_ref()
                .is_some_and(|id| {
                    !snapshot
                        .candidates
                        .iter()
                        .any(|candidate| &candidate.id == id)
                })
            {
                self.device_connection.state.selected = None;
            }
            if self.device_connection.state.dialog == Some(Dialog::Devices)
                && snapshot.phase == DiscoveryPhase::Complete
                && self.device_connection.state.discovery_epoch == Some(connection.epoch)
                && self
                    .device_connection
                    .state
                    .snapshot
                    .as_ref()
                    .is_some_and(|previous| {
                        previous.generation == snapshot.generation
                            && previous.phase == DiscoveryPhase::Searching
                    })
                && snapshot.candidates.len() == 1
                && snapshot.candidates[0].device_code == "ZH009"
            {
                self.device_connection.state.selected = Some(snapshot.candidates[0].id.clone());
            }
            self.device_connection.state.snapshot = Some(snapshot);
            self.poll_ip_search(connection.epoch, cx);
            if changed {
                cx.notify();
            }
        }
    }

    /// The connected device's passive reads, the firmware dialog and the IP
    /// search deadline change with time.
    pub(super) fn device_clock_wanted(&self) -> bool {
        self.handle.device().connection.state == ConnectionState::Connected
            || self.device_connection.state.dialog == Some(Dialog::Firmware)
            || self.device_connection.state.ip_search.is_some()
    }

    /// Reads the connected device's position every 500 ms and runtime every
    /// 10 s, refreshes the firmware dialog and expires the IP search.
    pub(super) fn device_clock_tick(&mut self, cx: &mut Context<Self>) {
        self.poll_firmware(cx);
        let connection = self.handle.device().connection.clone();
        if self.device_connection.state.ip_search.is_some() {
            self.poll_ip_search(connection.epoch, cx);
            cx.notify();
        }
        let refresh_due =
            self.device_connection
                .state
                .runtime_request
                .is_none_or(|(epoch, started)| {
                    epoch != connection.epoch || started.elapsed() >= Duration::from_secs(10)
                });
        if connection.state == ConnectionState::Connected
            && !matches!(
                self.device_connection.state.dialog,
                Some(Dialog::Settings | Dialog::Firmware)
            )
            && connection.pending_operation.is_none()
            && refresh_due
        {
            let epoch = connection.epoch;
            self.device_connection.state.runtime_request = Some((epoch, Instant::now()));
            let handle = self.handle.clone();
            cx.background_executor()
                .spawn(async move {
                    let _ = handle.refresh_runtime_connected(epoch);
                })
                .detach();
        } else if connection.state == ConnectionState::Connected {
            // Never beside a runtime read: the device takes one read at a
            // time, so the loser would be refused and the status stay unknown.
            self.request_hardware_position(cx);
        }
    }

    fn device_display_name(&self, connection: &ConnectionSnapshot) -> String {
        self.device_connection
            .state
            .connected_name
            .as_ref()
            .filter(|(epoch, _)| *epoch == connection.epoch)
            .map(|(_, name)| {
                if self.synthetic_simulator && name == "Lasercraft M1 Ultra simulator" {
                    "xTool M1 Ultra".into()
                } else {
                    name.clone()
                }
            })
            .unwrap_or_else(|| "xTool M1 Ultra".into())
    }

    pub(super) fn device_card(&self, cx: &mut Context<Self>) -> Div {
        let device = self.handle.device();
        let connection = &device.connection;
        if !connection.configured {
            return div()
                .h(px(64.))
                .flex_shrink_0()
                .flex()
                .flex_col()
                .justify_center()
                .px(px(16.))
                .border_b_1()
                .border_color(rgb(palette().divider))
                .child(
                    control("device-select", "+  Select device")
                        .w_full()
                        .focusable()
                        .tab_stop(true)
                        .on_hover(Studio::hint("Search for and connect a device", cx))
                        .on_click(cx.listener(|this, _, window, cx| this.open_devices(window, cx))),
                );
        }
        let (label, color) = status(
            connection,
            Some(&(connection.epoch, device.runtime.clone())),
        );
        let name = self.device_display_name(connection);
        div()
            .h(px(64.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .px(px(12.))
            .gap(px(7.))
            .border_b_1()
            .border_color(rgb(palette().divider))
            .child(machine_thumbnail())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .text_size(px(12.))
                    .child(div().truncate().child(name))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.))
                            .text_color(rgb(palette().text_muted))
                            .text_size(px(11.))
                            .child(div().w(px(7.)).h(px(7.)).rounded_full().bg(rgb(color)))
                            .child(label),
                    ),
            )
            .child(
                div()
                    .id("device-switch")
                    .w(px(28.))
                    .h(px(32.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .focusable()
                    .tab_stop(true)
                    .cursor_pointer()
                    .rounded(px(4.))
                    .focus_visible(|style| style.bg(rgb(palette().accent_soft)))
                    .hover(|style| style.bg(rgb(palette().raised)))
                    .child("⇄")
                    .on_hover(Studio::hint("Switch device", cx))
                    .on_click(cx.listener(|this, _, window, cx| this.open_devices(window, cx))),
            )
            .child(
                div()
                    .id("device-settings")
                    .debug_selector(|| "device-settings".into())
                    .w(px(24.))
                    .h(px(32.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .focusable()
                    .tab_stop(true)
                    .cursor_pointer()
                    .rounded(px(4.))
                    .focus_visible(|style| style.bg(rgb(palette().accent_soft)))
                    .hover(|style| style.bg(rgb(palette().raised)))
                    .child(icon(Icon::Gear, palette().text))
                    .on_hover(Studio::hint("Device settings", cx))
                    .on_click(cx.listener(|this, _, window, cx| {
                        if this.selection_blocker().is_none() {
                            this.device_menu_action(0, window, cx);
                        }
                    })),
            )
            .child(
                div()
                    .id("device-menu")
                    .w(px(24.))
                    .h(px(32.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .focusable()
                    .tab_stop(true)
                    .cursor_pointer()
                    .rounded(px(4.))
                    .focus_visible(|style| style.bg(rgb(palette().accent_soft)))
                    .hover(|style| style.bg(rgb(palette().raised)))
                    .child("···")
                    .on_hover(Studio::hint("Device settings and connection options", cx))
                    .on_click(
                        cx.listener(|this, _, window, cx| this.toggle_device_menu(window, cx)),
                    ),
            )
    }

    fn toggle_device_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.device_connection.state.menu_open {
            self.close_devices(window, cx);
            return;
        }
        if let Some(reason) = self.selection_blocker() {
            self.message = Notice::info(reason);
            cx.notify();
            return;
        }
        self.device_connection
            .overlay_focus
            .get_or_insert_with(|| cx.focus_handle().tab_stop(false));
        self.device_connection.state.menu_open = true;
        let focus = self.device_connection.menu_focus.get_or_insert_with(|| {
            std::array::from_fn(|index| cx.focus_handle().tab_stop(true).tab_index(index as isize))
        });
        focus[0].focus(window, cx);
        cx.notify();
    }

    pub(super) fn open_connection_details(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.device_connection
            .overlay_focus
            .get_or_insert_with(|| cx.focus_handle().tab_stop(false));
        self.device_connection.state.dialog = Some(Dialog::Details);
        let focus = self.device_connection.focus.get_or_insert_with(|| {
            std::array::from_fn(|index| cx.focus_handle().tab_stop(true).tab_index(index as isize))
        });
        focus[0].focus(window, cx);
    }

    fn device_menu_action(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.device_connection.state.menu_open = false;
        if index == 3 {
            self.open_firmware(window, cx);
            return;
        }
        if index == 0 {
            self.open_device_settings(window, cx);
            return;
        }
        if index == 1 {
            self.connection_action(
                self.handle.device().connection.state == ConnectionState::Disconnected,
                cx,
            );
            if let Some(focus) = &self.editor_root_focus {
                focus.focus(window, cx);
            }
        } else {
            self.open_connection_details(window, cx);
        }
        cx.notify();
    }

    pub(super) fn device_menu(&self, cx: &mut Context<Self>) -> AnyElement {
        let focus = self
            .device_connection
            .menu_focus
            .as_ref()
            .expect("device menu focus");
        let mut menu = div()
            .absolute()
            .top(px(106.))
            .right(px(12.))
            .w(px(210.))
            .p(px(5.))
            .bg(rgb(palette().panel))
            .rounded(px(6.))
            .shadow_md()
            .border_1()
            .border_color(rgb(palette().divider))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        for (index, (id, label)) in [
            ("device-information", "Device settings"),
            (
                "device-disconnect",
                if self.handle.device().connection.state == ConnectionState::Disconnected {
                    "Connect"
                } else {
                    "Disconnect"
                },
            ),
            ("device-connection-details", "Connection details"),
            ("device-firmware", "Firmware update"),
        ]
        .into_iter()
        .enumerate()
        {
            menu = menu.child(
                control(id, label)
                    .track_focus(&focus[index])
                    .w_full()
                    .mt(px(3.))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.device_menu_action(index, window, cx)
                    })),
            );
        }
        div()
            .absolute()
            .inset_0()
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| this.close_devices(window, cx)),
            )
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let Some(focus) = &this.device_connection.menu_focus else {
                    return;
                };
                let index = focus
                    .iter()
                    .position(|item| item.is_focused(window))
                    .unwrap_or(0);
                match event.keystroke.key.as_str() {
                    "escape" => this.close_devices(window, cx),
                    "enter" | "space" => this.device_menu_action(index, window, cx),
                    "up" | "down" => {
                        let backward = event.keystroke.key == "up";
                        focus[(index + if backward { 3 } else { 1 }) % 4].focus(window, cx);
                    }
                    _ => {}
                }
                cx.stop_propagation();
            }))
            .child(menu)
            .focus_trap(
                "device-menu-focus-trap",
                self.device_connection
                    .overlay_focus
                    .as_ref()
                    .expect("device overlay focus"),
            )
            .into_any_element()
    }

    /// What the connection is and, when it failed, what to do about it.
    fn connection_details_content(&self, cx: &mut Context<Self>) -> Div {
        let snapshot = self.handle.device();
        let connection = &snapshot.connection;
        let connected = connection.state == ConnectionState::Connected;
        let identity = self.handle.device_identity_snapshot();
        let identity = identity
            .last_success
            .as_ref()
            .filter(|_| connected)
            .map(|observed| &observed.identity);
        let status = match connection.state {
            ConnectionState::Connected => "Connected",
            ConnectionState::Connecting => "Connecting…",
            ConnectionState::Disconnecting => "Disconnecting…",
            ConnectionState::Failed => "Connection failed",
            ConnectionState::Disconnected | ConnectionState::Unconfigured => "Not connected",
        };
        let position = self
            .handle
            .hardware_position_status()
            .filter(|_| connected)
            .map(|position| format!("X {:.1} mm, Y {:.1} mm", position.xy[0], position.xy[1]));
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(detail_rows([
                ("Status", status.to_owned()),
                ("Machine", self.device_display_name(connection).to_string()),
                (
                    "IP address",
                    known(self.handle.device_address().map(|ip| ip.to_string())),
                ),
                (
                    "Laser module",
                    known(
                        identity
                            .and_then(|value| value.laser_power)
                            .map(module_label),
                    ),
                ),
                (
                    "Firmware",
                    known(identity.and_then(|value| value.firmware.clone())),
                ),
                ("Head position", known(position)),
            ]))
            .when_some(connection.last_error.as_ref(), |content, error| {
                content.child(
                    div()
                        .text_color(rgb(palette().danger))
                        .child(connection_problem(error.kind)),
                )
            })
            .when(
                connection.configured
                    && matches!(
                        connection.state,
                        ConnectionState::Disconnected | ConnectionState::Failed
                    ),
                |content| {
                    content.child(
                        control("device-details-connect", "Connect")
                            .debug_selector(|| "device-details-connect".into())
                            .on_click(
                                cx.listener(|this, _, _, cx| this.connection_action(true, cx)),
                            ),
                    )
                },
            )
            .when(!connection.configured, |content| {
                content.child("No machine chosen yet. Close this window and use Select device.")
            })
    }

    fn device_settings_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.bind_timeout_input(window, cx);
        let connection = self.handle.device().connection.clone();
        let ui = &self.device_connection;
        let tab_focus = ui.settings_focus.as_ref().expect("settings tab focus");
        let focus = ui.focus.as_ref().expect("settings close focus");
        let name = self.device_display_name(&connection);
        let mut sidebar = div()
            .w(px(164.))
            .flex_shrink_0()
            .h_full()
            .border_r_1()
            .border_color(rgb(palette().divider))
            .flex()
            .flex_col()
            .px(px(16.))
            .pt(px(40.))
            .child(
                div()
                    .h(px(60.))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(machine_illustration(2.5)),
            )
            .child(
                div()
                    .mt(px(20.))
                    .min_h(px(60.))
                    .flex_shrink_0()
                    .text_size(px(16.))
                    .child(name.clone()),
            );
        let mut tabs = div()
            .id("device-settings-tabs")
            .track_scroll(&ui.settings_tabs_scroll)
            .mt(px(20.))
            .flex_1()
            .min_h_0()
            .overflow_y_scroll();
        for (index, (label, tab)) in [
            ("Basic info", SettingsTab::Basic),
            ("Working info", SettingsTab::Working),
            ("Device settings", SettingsTab::Device),
            ("Accessory Information", SettingsTab::Accessories),
            ("Calibration", SettingsTab::Calibration),
        ]
        .into_iter()
        .enumerate()
        {
            let row = div()
                .h(px(44.))
                .px(px(8.))
                .flex()
                .items_center()
                .rounded(px(7.))
                .text_size(px(14.));
            tabs = tabs.child(
                row.id(SharedString::from(format!("device-settings-tab-{index}")))
                    .debug_selector(move || format!("device-settings-tab-{index}"))
                    .track_focus(&tab_focus[index])
                    .anchor_scroll(Some(
                        ui.settings_tab_reveal
                            .as_ref()
                            .expect("settings tab reveal")[index]
                            .anchor
                            .clone(),
                    ))
                    .cursor_pointer()
                    .bg(rgb(if ui.state.settings_tab == tab {
                        palette().window
                    } else {
                        palette().panel
                    }))
                    .focus_visible(|style| style.border_1().border_color(rgb(palette().accent)))
                    .child(div().truncate().child(label))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.device_connection.state.settings_tab = tab;
                        this.device_connection
                            .settings_scroll
                            .set_offset(point(px(0.), px(0.)));
                        this.request_device_details();
                        cx.notify();
                    })),
            );
        }
        sidebar = sidebar.child(tabs);
        let title = match ui.state.settings_tab {
            SettingsTab::Basic => "Basic info",
            SettingsTab::Working => "Working info",
            SettingsTab::Calibration => "Calibration",
            SettingsTab::Device => "Device settings",
            SettingsTab::Accessories => "Accessory Information",
        };
        let mut recovery = None;
        let mut content = div()
            .id("device-settings-content")
            .track_scroll(&ui.settings_scroll)
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_y_scroll()
            .px(px(40.))
            .py(px(24.))
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(div().text_size(px(16.)).child(title))
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(palette().text_muted))
                    .child(match ui.state.settings_tab {
                        SettingsTab::Accessories => "Device accessory settings",
                        SettingsTab::Device => "Settings are read-only",
                        SettingsTab::Calibration => {
                            "Points stored in the machine, in millimetres (X, Y, Z)"
                        }
                        SettingsTab::Basic | SettingsTab::Working => "Read from the machine",
                    }),
            );
        let details_read = self.handle.device_details_status().filter(|read| {
            connection.state == ConnectionState::Connected
                && read.connection_epoch == connection.epoch
        });
        let details = details_read
            .as_ref()
            .and_then(|read| read.result.as_ref()?.as_ref().ok())
            .cloned();
        if shows_device_details(ui.state.settings_tab) {
            let reading = details_read
                .as_ref()
                .is_some_and(|read| read.result.is_none());
            if details_read
                .as_ref()
                .is_some_and(|read| matches!(read.result, Some(Err(_))))
            {
                content = content.child(
                    div()
                        .text_color(rgb(palette().danger))
                        .child("Could not read the machine information. Try again."),
                );
            } else if details.is_none() && connection.state == ConnectionState::Connected {
                content = content.child(
                    div()
                        .text_color(rgb(palette().text_muted))
                        .child("Reading machine information…"),
                );
            }
            if !reading && settings_refresh_available(&connection, false) {
                recovery = Some(
                    control("device-details-refresh", "Refresh")
                        .track_focus(
                            ui.settings_retry_focus
                                .as_ref()
                                .expect("details refresh focus"),
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.device_connection.state.details_requested = false;
                            this.request_device_details();
                            cx.notify();
                        }))
                        .into_any_element(),
                );
            }
        }
        if ui.state.settings_tab == SettingsTab::Working {
            content = content.children(details.as_deref().map(working_info_content));
        } else if ui.state.settings_tab == SettingsTab::Calibration {
            content = content.children(details.as_deref().map(calibration_content));
        } else if ui.state.settings_tab == SettingsTab::Basic {
            let identity = self.handle.device_identity_snapshot();
            let observed = identity
                .last_success
                .as_ref()
                .filter(|value| {
                    connection.state == ConnectionState::Connected
                        && connection
                            .connected_at_ms
                            .is_some_and(|since| value.observed_at_ms >= since)
                })
                .map(|value| &value.identity);
            content = content
                .child(settings_row("Device name", name))
                .child(settings_row(
                    "Processing module",
                    observed
                        .and_then(|value| value.laser_power)
                        .map_or_else(|| "Not available".into(), module_label),
                ))
                .child(settings_row(
                    "Serial number",
                    known(
                        details
                            .as_ref()
                            .and_then(|value| value.serial_number.clone()),
                    ),
                ))
                .child(settings_row(
                    "Firmware version",
                    observed
                        .and_then(|value| value.firmware.clone())
                        .unwrap_or_else(|| "Not available".into()),
                ))
                .child(
                    control("settings-check-firmware", "Check for updates")
                        .track_focus(
                            ui.firmware_check_focus
                                .as_ref()
                                .expect("firmware check focus"),
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.check_firmware_from_settings(window, cx)
                        }))
                        .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                            if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                                this.check_firmware_from_settings(window, cx);
                                cx.stop_propagation();
                            }
                        })),
                )
                .children(details.as_deref().map(basic_details_content));
        } else {
            let snapshot = ui.state.settings.as_ref().filter(|snapshot| {
                snapshot.connection_epoch == connection.epoch
                    && connection.state == ConnectionState::Connected
            });
            if ui.state.settings_tab != SettingsTab::Accessories
                && let Some(message) = ui.state.settings_edit_error.as_deref()
            {
                content = content.child(
                    div()
                        .text_color(rgb(palette().danger))
                        .child(message.to_string()),
                );
            }
            if ui.state.settings_request_pending {
                content = content.child(
                    div()
                        .text_color(rgb(palette().text_muted))
                        .child("Checking device settings…"),
                );
            } else if let Some(edit) = ui
                .state
                .settings
                .as_ref()
                .and_then(|snapshot| snapshot.last_edit.as_ref())
            {
                content = content.child(
                    div()
                        .text_size(px(12.))
                        .child(edit_outcome_message(edit.outcome)),
                );
            }
            let loaded = snapshot
                .filter(|snapshot| {
                    matches!(
                        snapshot.state,
                        IdentityState::Succeeded | IdentityState::Pending
                    )
                })
                .and_then(|snapshot| snapshot.last_success.as_ref());
            if let Some(observation) = loaded.filter(|_| ui.state.settings_error.is_none()) {
                content = content.child(match ui.state.settings_tab {
                    SettingsTab::Accessories => {
                        self.accessory_editing_content(&observation.settings, cx)
                    }
                    _ => device_settings_content(&observation.settings),
                });
                if ui.state.settings_tab == SettingsTab::Accessories
                    && settings_refresh_available(&connection, ui.state.settings_request_pending)
                {
                    recovery = Some(
                        control("device-settings-refresh", "Refresh settings")
                            .track_focus(
                                ui.settings_retry_focus
                                    .as_ref()
                                    .expect("settings refresh focus"),
                            )
                            .on_click(
                                cx.listener(|this, _, _, cx| this.refresh_device_settings(cx)),
                            )
                            .into_any_element(),
                    );
                }
            } else if ui.state.settings_error.is_some()
                || snapshot.is_some_and(|snapshot| snapshot.state == IdentityState::Failed)
            {
                content = content.child(
                    div().text_color(rgb(palette().danger)).child(
                        ui.state
                            .settings_error
                            .clone()
                            .unwrap_or_else(|| "Could not read device settings. Try again.".into()),
                    ),
                );
                recovery = Some(
                    control(
                        "device-settings-retry",
                        if connection.state == ConnectionState::Connected {
                            "Retry"
                        } else {
                            "My devices"
                        },
                    )
                    .track_focus(
                        ui.settings_retry_focus
                            .as_ref()
                            .expect("settings retry focus"),
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        if this.handle.device().connection.state == ConnectionState::Connected {
                            this.refresh_device_settings(cx);
                        } else {
                            // Retire Settings before entering guarded device selection.
                            // Closing also invalidates any outstanding settings read.
                            this.close_devices(window, cx);
                            this.open_devices(window, cx);
                        }
                    }))
                    .into_any_element(),
                );
            } else {
                content = content.child(
                    div()
                        .text_color(rgb(palette().text_muted))
                        .child("Loading settings…"),
                );
            }
        }
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x00000066))
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    this.close_devices(window, cx);
                } else {
                    return; // Preserve toolkit input text, clipboard and activation handling.
                }
                cx.stop_propagation();
            }))
            .child(
                div()
                    .w(px(720.))
                    .h(px(480.))
                    .max_w(relative(0.95))
                    .max_h(relative(0.9))
                    .flex()
                    .flex_col()
                    .bg(rgb(palette().panel))
                    .rounded(px(12.))
                    .shadow_lg()
                    .text_size(px(14.))
                    .text_color(rgb(palette().text))
                    .child(
                        div()
                            .h(px(60.))
                            .flex_shrink_0()
                            .px(px(16.))
                            .flex()
                            .items_center()
                            .justify_between()
                            .border_b_1()
                            .border_color(rgb(palette().divider))
                            .child(div().flex_1().text_size(px(16.)).child("Device settings"))
                            .gap(px(12.))
                            .children(recovery)
                            .child(
                                div()
                                    .id("device-settings-close")
                                    .track_focus(&focus[0])
                                    .w(px(28.))
                                    .h(px(32.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .focus_visible(|style| style.bg(rgb(palette().accent_soft)))
                                    .child(icon(Icon::Close, palette().text))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.close_devices(window, cx)
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .flex()
                            .child(sidebar)
                            .child(content),
                    ),
            )
            .focus_trap(
                "device-settings-focus-trap",
                ui.overlay_focus.as_ref().expect("settings overlay focus"),
            )
            .into_any_element()
    }

    pub(super) fn device_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.device_connection.state.dialog == Some(Dialog::Firmware) {
            return self.firmware_dialog(cx);
        }
        if self.device_connection.state.dialog == Some(Dialog::Ip) {
            return self.ip_connection_dialog(cx);
        }
        if self.device_connection.state.dialog == Some(Dialog::Settings) {
            return self.device_settings_dialog(window, cx);
        }
        let details = self.device_connection.state.dialog == Some(Dialog::Details);
        let focus = self
            .device_connection
            .focus
            .as_ref()
            .expect("device dialog focus");
        let snapshot = self.device_connection.state.snapshot.as_ref();
        let searching = (self.device_connection.state.pending
            && !self.device_connection.state.connecting)
            || snapshot.is_some_and(|snapshot| snapshot.phase == DiscoveryPhase::Searching);
        let candidates = snapshot
            .map(|snapshot| snapshot.candidates.as_slice())
            .unwrap_or_default();
        let connect_enabled = !self.device_connection.state.pending
            && !searching
            && candidates.iter().any(|candidate| {
                Some(&candidate.id) == self.device_connection.state.selected.as_ref()
                    && candidate.device_code == "ZH009"
            });
        let mut content = div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .px(px(24.))
            .py(px(16.))
            .gap(px(16.));
        if details {
            content = content.child(
                div()
                    .id("device-details-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(self.connection_details_content(cx)),
            );
        } else {
            content = content.child(
                div()
                    .h(px(32.))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .text_size(px(12.))
                    .child(
                        div()
                            .text_color(rgb(palette().accent_text))
                            .child(format!("Available devices ({})", candidates.len())),
                    )
                    .when(searching, |row| {
                        row.child(
                            div()
                                .text_color(rgb(palette().text_muted))
                                .child("Searching…"),
                        )
                    })
                    .child(
                        div()
                            .id("device-refresh")
                            .track_focus(&focus[1])
                            .w(px(28.))
                            .h(px(28.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .rounded(px(4.))
                            .text_size(px(19.))
                            .text_color(rgb(palette().text_muted))
                            .child("↻")
                            .focus_visible(|style| style.bg(rgb(palette().accent_soft)))
                            .hover(|style| style.bg(rgb(palette().window)))
                            .opacity(if searching { 0.5 } else { 1.0 })
                            .on_hover(Studio::hint("Search again", cx))
                            .on_click(cx.listener(|this, _, _, cx| this.refresh_devices(cx))),
                    )
                    .child(div().flex_1())
                    .child(
                        div()
                            .id("device-filter-unavailable")
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .text_color(rgb(palette().text_muted))
                            .opacity(0.55)
                            .child(icon(Icon::Filter, palette().text_muted))
                            .child("Filter")
                            .on_hover(Studio::hint(
                                "Device filtering and USB discovery are not available",
                                cx,
                            )),
                    )
                    .child(div().h(px(14.)).w(px(1.)).bg(rgb(palette().raised)))
                    .child(
                        div()
                            .id("device-ip-connection")
                            .debug_selector(|| "device-ip-connection".into())
                            .track_focus(&focus[4])
                            .h(px(28.))
                            .px(px(4.))
                            .flex()
                            .items_center()
                            .text_color(rgb(palette().accent_text))
                            .cursor_pointer()
                            .rounded(px(4.))
                            .child("IP connection")
                            .focus_visible(|style| style.bg(rgb(palette().accent_soft)))
                            .hover(|style| style.bg(rgb(palette().window)))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_ip_connection(window, cx)
                            })),
                    ),
            );
            let mut list = div()
                .id("device-discovery-list")
                .track_focus(&focus[2])
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .focus_visible(|style| style.bg(rgb(palette().accent_soft)));
            if candidates.is_empty() {
                list = list.child(
                    div()
                        .h(px(72.))
                        .border_1()
                        .border_color(rgb(palette().divider))
                        .rounded(px(7.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(rgb(palette().text_muted))
                        .child(if searching {
                            "Searching for available devices…"
                        } else {
                            "No devices found. Check the network and refresh."
                        }),
                );
            }
            for candidate in candidates {
                let id = candidate.id.clone();
                let labels = candidate_labels(candidate);
                let selected =
                    self.device_connection.state.selected.as_ref() == Some(&candidate.id);
                list = list.child(
                    div()
                        .id(SharedString::from(format!("device-{}", candidate.id)))
                        .border_1()
                        .border_color(rgb(if selected {
                            palette().accent
                        } else {
                            palette().divider
                        }))
                        .rounded(px(7.))
                        .mb(px(8.))
                        .p(px(16.))
                        .flex()
                        .items_center()
                        .gap(px(14.))
                        .bg(rgb(if selected {
                            palette().accent_soft
                        } else {
                            palette().panel
                        }))
                        .cursor_pointer()
                        .child(machine_thumbnail())
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(5.))
                                .child(div().truncate().child(labels.name))
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .text_color(rgb(palette().text_muted))
                                        .child(labels.place),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(rgb(palette().text_muted))
                                        .child(labels.kind),
                                ),
                        )
                        .when(selected, |row| {
                            row.child(icon(Icon::Check, palette().accent))
                        })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if !this.device_connection.state.pending {
                                if this.device_connection.state.selected.as_ref() != Some(&id) {
                                    this.device_connection.state.connection_review = None;
                                }
                                this.device_connection.state.selected = Some(id.clone());
                            }
                            if let Some(focus) = &this.device_connection.focus {
                                focus[2].focus(window, cx);
                            }
                            cx.notify();
                        })),
                );
            }
            content = content.child(list);
            if let Some(review) = &self.device_connection.state.connection_review {
                content = content.child(div().p(px(12.)).rounded(px(6.)).bg(rgb(palette().accent_soft))
                    .flex().flex_col().gap(px(8.))
                    .child("Trust and remember this device?")
                    .child(div().text_size(px(12.)).child(format!("{} · {}", review.name, review.address)))
                    .child(div().text_size(px(12.)).child("This is the first connection to this device. Confirm that this address belongs to your laser. The connection will check its certificate and model; it will not move or fire the laser."))
                    .child(div().text_size(px(11.)).text_color(rgb(palette().text_muted)).child(format!("Certificate SHA-256: {}", review.certificate_sha256)))
                );
            }
            if self
                .handle
                .device()
                .connection
                .last_error
                .as_ref()
                .is_some_and(|error| error.kind == "trusted_device_storage_failed")
            {
                content = content.child(div().text_color(rgb(palette().danger)).child("Connected, but device trust could not be saved. It may need confirmation after restarting."));
            }
            if let Some(error) = self
                .device_connection
                .state
                .message
                .as_ref()
                .or_else(|| snapshot.and_then(|snapshot| snapshot.error.as_ref()))
            {
                content = content.child(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(palette().danger))
                        .child(error.clone()),
                );
            }
            content = content.child(
                div().flex().justify_end().child(
                    control(
                        "device-connect",
                        if self.device_connection.state.pending
                            && self.device_connection.state.connecting
                        {
                            "Connecting…"
                        } else if self.device_connection.state.connection_review.is_some() {
                            "Trust and connect"
                        } else {
                            "Connect"
                        },
                    )
                    .track_focus(&focus[3])
                    .bg(rgb(palette().primary))
                    .text_color(rgb(palette().on_accent))
                    .opacity(if connect_enabled { 1.0 } else { 0.45 })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if connect_enabled {
                            this.select_device(cx);
                        }
                    })),
                ),
            );
        }
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x00000066))
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                let Some(focus) = this.device_connection.focus.as_ref() else {
                    return;
                };
                match event.keystroke.key.as_str() {
                    "escape" => this.close_devices(window, cx),
                    "up" | "down" if !details && !this.device_connection.state.pending => {
                        if let Some(snapshot) = &this.device_connection.state.snapshot
                            && !snapshot.candidates.is_empty()
                        {
                            let count = snapshot.candidates.len();
                            let current = snapshot.candidates.iter().position(|candidate| {
                                Some(&candidate.id)
                                    == this.device_connection.state.selected.as_ref()
                            });
                            let next = match (current, event.keystroke.key.as_str()) {
                                (Some(index), "up") => (index + count - 1) % count,
                                (Some(index), _) => (index + 1) % count,
                                _ => 0,
                            };
                            this.device_connection.state.connection_review = None;
                            this.device_connection.state.selected =
                                Some(snapshot.candidates[next].id.clone());
                            cx.notify();
                        }
                    }
                    // Buttons activate through GPUI's click-on-release route.
                    // The list itself has no click action, so Enter/Space selects it.
                    "enter" | "space"
                        if focus[2].is_focused(window)
                            && !event.keystroke.modifiers.modified()
                            && !event.is_held
                            && connect_enabled =>
                    {
                        this.select_device(cx);
                    }
                    _ => {}
                }
                cx.stop_propagation();
            }))
            .child(
                div()
                    .w(px(720.))
                    .h(px(480.))
                    .max_w(relative(0.95))
                    .max_h(relative(0.9))
                    .flex()
                    .flex_col()
                    .bg(rgb(palette().panel))
                    .rounded(px(12.))
                    .shadow_lg()
                    .text_size(px(13.))
                    .text_color(rgb(palette().text))
                    .child(
                        div()
                            .h(px(52.))
                            .flex_shrink_0()
                            .px(px(24.))
                            .flex()
                            .items_center()
                            .gap(px(28.))
                            .border_b_1()
                            .border_color(rgb(palette().divider))
                            .child(
                                div()
                                    .h_full()
                                    .flex()
                                    .items_center()
                                    .when(!details, |title| {
                                        title.border_b_2().border_color(rgb(palette().text))
                                    })
                                    .text_size(px(16.))
                                    .child(if details {
                                        "Connection details"
                                    } else {
                                        "My devices"
                                    }),
                            )
                            .when(!details, |header| {
                                header.child(
                                    div()
                                        .id("device-library-unavailable")
                                        .text_size(px(16.))
                                        .text_color(rgb(palette().text_muted))
                                        .opacity(0.65)
                                        .child("Device library")
                                        .on_hover(Studio::hint(
                                            "Device library is not available",
                                            cx,
                                        )),
                                )
                            })
                            .child(div().flex_1())
                            .child(
                                div()
                                    .id("device-dialog-close")
                                    .track_focus(&focus[0])
                                    .w(px(28.))
                                    .h(px(32.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .focus_visible(|style| style.bg(rgb(palette().accent_soft)))
                                    .child(icon(Icon::Close, palette().text))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.close_devices(window, cx)
                                    })),
                            ),
                    )
                    .child(content),
            )
            .focus_trap(
                "device-dialog-focus-trap",
                self.device_connection
                    .overlay_focus
                    .as_ref()
                    .expect("device overlay focus"),
            )
            .into_any_element()
    }
}
