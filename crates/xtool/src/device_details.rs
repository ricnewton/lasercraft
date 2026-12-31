//! Everything the machine says about itself beyond the public identity: serial
//! numbers, network, usage counters, calibration and fitted accessories.
//! Fixed reads only. The values identify one machine, so they are shown in the
//! app and never reach automation, logs or saved evidence.

use crate::identity::FixedGet;
use serde_json::Value;

const MAX_TEXT_BYTES: usize = 128;

/// One fixed read of the details observation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DetailRead {
    Machine,
    Statistics,
    LaserSerial,
    Head,
    Drawer,
    Cover,
    SafetyKey,
    Riser,
    HeadTemperature,
    /// `drivingLaser` calibration offset 1 to 3.
    LaserPoint(u8),
    /// `Zcontrol` calibration offset 1 to 4.
    ToolPoint(u8),
}

/// The reads in wire order.
pub const DETAIL_READS: [DetailRead; 16] = [
    DetailRead::Machine,
    DetailRead::Statistics,
    DetailRead::LaserSerial,
    DetailRead::Head,
    DetailRead::Drawer,
    DetailRead::Cover,
    DetailRead::SafetyKey,
    DetailRead::Riser,
    DetailRead::HeadTemperature,
    DetailRead::LaserPoint(1),
    DetailRead::LaserPoint(2),
    DetailRead::LaserPoint(3),
    DetailRead::ToolPoint(1),
    DetailRead::ToolPoint(2),
    DetailRead::ToolPoint(3),
    DetailRead::ToolPoint(4),
];

impl DetailRead {
    pub(crate) fn getter(self) -> FixedGet {
        match self {
            Self::Machine => FixedGet::Identity,
            Self::Statistics => FixedGet::Statistics,
            Self::LaserSerial => FixedGet::LaserSerial,
            Self::Head => FixedGet::InstalledHead,
            Self::Drawer => FixedGet::Drawer,
            Self::Cover => FixedGet::Cover,
            Self::SafetyKey => FixedGet::SafetyKey,
            Self::Riser => FixedGet::Riser,
            Self::HeadTemperature => FixedGet::HeadTemperature,
            Self::LaserPoint(1) => FixedGet::LaserPointOne,
            Self::LaserPoint(2) => FixedGet::LaserPointTwo,
            Self::LaserPoint(_) => FixedGet::LaserPointThree,
            Self::ToolPoint(1) => FixedGet::HotPenRedCross,
            Self::ToolPoint(2) => FixedGet::ToolPointTwo,
            Self::ToolPoint(3) => FixedGet::HotPenZ,
            Self::ToolPoint(_) => FixedGet::ToolPointFour,
        }
    }
}

/// Lifetime counters. Durations are seconds.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UsageCounters {
    pub powered_seconds: Option<u64>,
    pub working_seconds: Option<u64>,
    pub online_jobs: Option<u64>,
    pub offline_jobs: Option<u64>,
    /// How often each module was fitted, in display order.
    pub fitted: Vec<(&'static str, u64)>,
}

/// What the machine reported; anything it did not answer stays `None`.
#[derive(Clone, Default, PartialEq)]
pub struct DeviceDetails {
    pub serial_number: Option<String>,
    pub device_id: Option<String>,
    pub hardware_id: Option<String>,
    pub mac_address: Option<String>,
    pub bluetooth_name: Option<String>,
    pub laser_type: Option<String>,
    pub laser_serial: Option<String>,
    pub ip_address: Option<String>,
    pub wifi_name: Option<String>,
    pub wifi_signal_dbm: Option<i64>,
    pub firmware_build: Option<String>,
    /// Firmware of each board and connected accessory that reports one.
    pub firmware_parts: Vec<(&'static str, String)>,
    pub usage: UsageCounters,
    pub head_module: Option<i64>,
    pub head_tool: Option<i64>,
    pub drawer_in_place: Option<bool>,
    pub cover_closed: Option<bool>,
    pub safety_key_inserted: Option<bool>,
    pub riser_fitted: Option<bool>,
    pub head_temperature_c: Option<f64>,
    pub laser_points: [Option<[f64; 3]>; 3],
    pub tool_points: [Option<[f64; 3]>; 4],
}

/// Identifiers never reach diagnostic output.
impl std::fmt::Debug for DeviceDetails {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeviceDetails").finish_non_exhaustive()
    }
}

impl DeviceDetails {
    /// Merge the `data` of one successful reply.
    pub fn observe(&mut self, read: DetailRead, data: &Value) {
        let on = || match data.get("state").and_then(Value::as_str) {
            Some("on") => Some(true),
            Some("off") => Some(false),
            _ => None,
        };
        match read {
            DetailRead::Machine => self.observe_machine(data),
            DetailRead::Statistics => {
                let count = |key: &str| data.get(key).and_then(Value::as_u64);
                self.usage = UsageCounters {
                    powered_seconds: count("timeSystemWork"),
                    working_seconds: count("timeModeWorking"),
                    online_jobs: count("numOnlineWorking"),
                    offline_jobs: count("numOfflineWorking"),
                    fitted: [
                        ("5 W laser", "hotPlugNumLaser5W"),
                        ("10 W laser", "hotPlugNumLaser10W"),
                        ("20 W laser", "hotPlugNumLaser20W"),
                        ("Multi-function module", "hotPlugNumDrivingKnife"),
                        ("Fine-point blade", "hotPlugNumDrivedKnife"),
                        ("Fine-point pen", "hotPlugNumDrivedBrush"),
                        ("Inkjet module", "hotPlugNumInkjetPrinter"),
                    ]
                    .into_iter()
                    .filter_map(|(label, key)| Some((label, count(key)?)))
                    .collect(),
                };
            }
            DetailRead::LaserSerial => self.laser_serial = text(data.get("sn")),
            DetailRead::Head => {
                self.head_module = data.get("driving").and_then(Value::as_i64);
                self.head_tool = data.get("drived").and_then(Value::as_i64);
            }
            DetailRead::Drawer => self.drawer_in_place = on(),
            DetailRead::Cover => self.cover_closed = on(),
            DetailRead::SafetyKey => self.safety_key_inserted = on(),
            DetailRead::Riser => self.riser_fitted = on(),
            DetailRead::HeadTemperature => {
                self.head_temperature_c = data
                    .get("value")
                    .and_then(Value::as_f64)
                    .filter(|value| value.is_finite());
            }
            DetailRead::LaserPoint(n) => set_point(&mut self.laser_points, n, data),
            DetailRead::ToolPoint(n) => set_point(&mut self.tool_points, n, data),
        }
    }

    fn observe_machine(&mut self, data: &Value) {
        let at = |path: &str| text(data.pointer(path));
        self.serial_number = at("/sn");
        self.device_id = at("/deviceId");
        self.hardware_id = at("/uuid");
        self.mac_address = at("/mac");
        self.bluetooth_name = at("/ble/name");
        self.laser_type = at("/laserType/0").or_else(|| at("/laserType"));
        self.ip_address = at("/wlan/ip").or_else(|| at("/ip/wlan0-ip"));
        self.wifi_name = at("/wlan/ssid");
        // The machine words the signal as a string.
        self.wifi_signal_dbm = data.pointer("/wlan/rssi").and_then(|value| {
            value
                .as_i64()
                .or_else(|| value.as_str()?.trim().parse().ok())
        });
        self.firmware_build = at("/firmware/build_time");
        self.firmware_parts = [
            ("Main board", "/firmware/version/master_h3_img"),
            ("Laser service", "/firmware/version/master_h3_laserservice"),
            ("Motion board", "/firmware/version/motion_gd450_app"),
            ("WCB board", "/firmware/version/wcb_gd330_app"),
            ("Air assist", "/firmware/accessories/airassist_app"),
            ("Air assist V2", "/firmware/accessories/airassistV2_app"),
            ("Air purifier", "/firmware/accessories/extperifier_app"),
            ("Adsorption mat", "/firmware/accessories/adsorption_mat_app"),
        ]
        .into_iter()
        .filter_map(|(label, path)| Some((label, at(path)?)))
        .collect();
    }
}

fn text(value: Option<&Value>) -> Option<String> {
    let text = value?.as_str()?.trim();
    (!text.is_empty() && text.len() <= MAX_TEXT_BYTES && !text.chars().any(char::is_control))
        .then(|| text.to_owned())
}

/// Store calibration offset `n`, counted from 1; unusable text is unknown.
fn set_point(points: &mut [Option<[f64; 3]>], n: u8, data: &Value) {
    if let Some(slot) = usize::from(n)
        .checked_sub(1)
        .and_then(|index| points.get_mut(index))
    {
        *slot = crate::placement_reads::project_calibration_value(data)
            .and_then(|value| value.candidate_xyz);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Reply shapes of a real M1 Ultra 10 W, with invented identifiers.
    #[test]
    fn real_reply_shapes_are_read_and_unusable_values_stay_unknown() {
        let mut details = DeviceDetails::default();
        details.observe(
            DetailRead::Machine,
            &json!({"sn":"SERIAL-1","deviceId":"42","uuid":"abc","mac":"00:11:22:33:44:55",
                "ble":{"name":"xTool_TEST"},"laserType":["BLUE"],
                "ip":{"wlan0-ip":"192.0.2.7"},
                "wlan":{"ip":"192.0.2.7","ssid":"Workshop","rssi":"-69"},
                "firmware":{"build_time":"Jul 14 2026,18:19:30",
                    "version":{"motion_gd450_app":"V23","wcb_gd330_app":""},
                    "accessories":{"airassist_app":"B1"}}}),
        );
        assert_eq!(details.serial_number.as_deref(), Some("SERIAL-1"));
        assert_eq!(details.laser_type.as_deref(), Some("BLUE"));
        assert_eq!(details.wifi_signal_dbm, Some(-69));
        assert_eq!(
            details.firmware_parts,
            [
                ("Motion board", "V23".to_owned()),
                ("Air assist", "B1".to_owned())
            ]
        );
        details.observe(
            DetailRead::Statistics,
            &json!({"timeSystemWork":970800,"timeModeWorking":49828,"numOnlineWorking":113,
                "numOfflineWorking":0,"hotPlugNumLaser10W":12}),
        );
        assert_eq!(details.usage.powered_seconds, Some(970_800));
        assert_eq!(details.usage.fitted, [("10 W laser", 12)]);
        details.observe(
            DetailRead::LaserPoint(1),
            &json!({"value":"X-0.5Y0.2Z27.0"}),
        );
        details.observe(DetailRead::ToolPoint(4), &json!({"value":"XnanYnanZnan"}));
        assert_eq!(details.laser_points[0], Some([-0.5, 0.2, 27.0]));
        assert_eq!(details.tool_points[3], None);
        details.observe(DetailRead::Drawer, &json!({"state":"off"}));
        details.observe(DetailRead::Cover, &json!({"state":7}));
        assert_eq!(details.drawer_in_place, Some(false));
        assert_eq!(details.cover_closed, None);
        assert!(!format!("{details:?}").contains("SERIAL-1"));
    }

    #[test]
    fn every_read_is_a_plain_get() {
        for (index, read) in DETAIL_READS.into_iter().enumerate() {
            let (frame, _) =
                crate::identity::start_fixed_get(read.getter(), 1, index as u64).unwrap();
            let body: Value = serde_json::from_slice(&frame[10..]).unwrap();
            assert_eq!(body["method"], "GET", "{read:?}");
            let action = body["data"].get("action").and_then(Value::as_str);
            assert!(matches!(action, None | Some("get" | "getSN")), "{read:?}");
        }
    }
}
