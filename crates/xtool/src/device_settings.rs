//! Fixed device configuration observation and three reviewed typed edits.
//! Values are observations, not defaults or commands. No transport is exposed here.

use crate::accessory_settings::Observed;
use crate::identity::{self, FixedGet, PendingExchange, ReceiveClassification, StartError};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub fn start_device_settings_read(
    timestamp_ms: u64,
    transaction_id: u64,
) -> Result<(Vec<u8>, PendingDeviceSettingsRead), StartError> {
    let (frame, pending) =
        identity::start_fixed_get(FixedGet::DeviceConfigs, timestamp_ms, transaction_id)?;
    Ok((frame, PendingDeviceSettingsRead(pending)))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceSettingsEditStartError {
    InvalidValue,
    Envelope(StartError),
}

pub fn start_device_settings_edit(
    edit: DeviceSettingEdit,
    timestamp_ms: u64,
    transaction_id: u64,
) -> Result<(Vec<u8>, PendingExchange), DeviceSettingsEditStartError> {
    edit.validate()
        .map_err(|_| DeviceSettingsEditStartError::InvalidValue)?;
    identity::start_device_settings_put(&edit.kv(), timestamp_ms, transaction_id)
        .map_err(DeviceSettingsEditStartError::Envelope)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(
    tag = "setting",
    content = "value",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum DeviceSettingEdit {
    CutLevel(#[schemars(range(max = 4))] u8),
    EngraveLevel(#[schemars(range(max = 4))] u8),
    /// Seconds.
    PurifierTimeout(#[schemars(range(min = 1, max = 600))] u16),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidDeviceSettingEdit;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SettingsWriteOutcome {
    Pending,
    NotSent,
    Rejected,
    Unconfirmed,
    Acknowledged,
    Confirmed,
    Mismatch,
}

impl DeviceSettingEdit {
    pub fn validate(self) -> Result<(), InvalidDeviceSettingEdit> {
        match self {
            Self::CutLevel(0..=4) | Self::EngraveLevel(0..=4) | Self::PurifierTimeout(1..=600) => {
                Ok(())
            }
            _ => Err(InvalidDeviceSettingEdit),
        }
    }
    pub fn eligible(
        self,
        settings: &DeviceSettings,
        accessories: &crate::accessory_settings::AccessorySettings,
    ) -> bool {
        match self {
            Self::CutLevel(_) | Self::EngraveLevel(_) => {
                accessories.head_air_enabled == Some(true)
                    && accessories.v2_source_predicate == Some(false)
            }
            Self::PurifierTimeout(_) => {
                matches!(settings.purifier_timeout_seconds, Observed::Value(_))
                    && matches!(settings.ext_purifier_timeout_seconds, Observed::Value(_))
            }
        }
    }
    pub fn confirmed_by(self, settings: &DeviceSettings) -> bool {
        match self {
            Self::CutLevel(value) => settings.airassist_cut == Observed::Value(value),
            Self::EngraveLevel(value) => settings.airassist_grave == Observed::Value(value),
            Self::PurifierTimeout(value) => {
                settings.purifier_timeout_seconds == Observed::Value(u32::from(value))
                    && settings.ext_purifier_timeout_seconds == Observed::Value(u32::from(value))
            }
        }
    }
    pub fn kv(self) -> Value {
        match self {
            Self::CutLevel(value) => serde_json::json!({"airassistCut":value}),
            Self::EngraveLevel(value) => serde_json::json!({"airassistGrave":value}),
            Self::PurifierTimeout(value) => {
                serde_json::json!({"purifierTimeout":value,"EXTPurifierTimeout":value})
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkingMode {
    Normal,
    Handle,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DeviceSettings {
    pub fill_light_brightness: Observed<u32>,
    pub purifier_timeout_seconds: Observed<u32>,
    pub working_mode: Observed<WorkingMode>,
    pub flame_level_hl_select: Observed<u8>,
    pub airassist_cut: Observed<u8>,
    pub airassist_grave: Observed<u8>,
    pub ext_purifier_timeout_seconds: Observed<u32>,
    pub purifier_speed: Observed<u32>,
    pub purifier_block_alarm: Observed<bool>,
    pub beep_enable: Observed<bool>,
    pub adsorption_mat_auto_control: Observed<bool>,
    pub is_abnormal_shaking_machine: Observed<bool>,
}

/// Preserve the distinction between an absent key, a missing data container,
/// and a malformed container/value. No setting is synthesized from another.
pub fn project_device_settings(data: Option<&Value>) -> DeviceSettings {
    let field = |key: &str| match data {
        None => Field::Missing,
        Some(Value::Object(map)) => map.get(key).map_or(Field::Absent, Field::Present),
        Some(_) => Field::Invalid,
    };
    DeviceSettings {
        fill_light_brightness: nonnegative_integer(field("fillLightBrightness")),
        purifier_timeout_seconds: nonnegative_integer(field("purifierTimeout")),
        working_mode: working_mode(field("workingMode")),
        flame_level_hl_select: flame_level(field("flameLevelHLSelect")),
        airassist_cut: assist_level(field("airassistCut")),
        airassist_grave: assist_level(field("airassistGrave")),
        ext_purifier_timeout_seconds: nonnegative_integer(field("EXTPurifierTimeout")),
        purifier_speed: nonnegative_integer(field("purifierSpeed")),
        purifier_block_alarm: boolean(field("purifierBlockAlarm")),
        beep_enable: boolean(field("beepEnable")),
        adsorption_mat_auto_control: boolean(field("adsorptionMatAutoControl")),
        is_abnormal_shaking_machine: boolean(field("isAbnormalShakingMachine")),
    }
}

enum Field<'a> {
    Missing,
    Absent,
    Invalid,
    Present(&'a Value),
}
fn project<T>(field: Field<'_>, parse: impl FnOnce(&Value) -> Option<T>) -> Observed<T> {
    match field {
        Field::Missing => Observed::Missing,
        Field::Absent => Observed::Absent,
        Field::Invalid => Observed::Invalid,
        Field::Present(value) => parse(value).map_or(Observed::Invalid, Observed::Value),
    }
}
fn nonnegative_integer(field: Field<'_>) -> Observed<u32> {
    project(field, integer)
}
fn assist_level(field: Field<'_>) -> Observed<u8> {
    project(field, |value| {
        integer(value)?
            .try_into()
            .ok()
            .filter(|level: &u8| *level <= 4)
    })
}
fn flame_level(field: Field<'_>) -> Observed<u8> {
    project(field, |value| {
        integer(value)?
            .try_into()
            .ok()
            .filter(|level: &u8| matches!(level, 0 | 1 | 3))
    })
}
fn integer(value: &Value) -> Option<u32> {
    let number = value.as_f64()?;
    (number.is_finite() && (0.0..=u32::MAX as f64).contains(&number) && number.fract() == 0.0)
        .then_some(number as u32)
}
fn working_mode(field: Field<'_>) -> Observed<WorkingMode> {
    project(field, |value| match value.as_str()? {
        "NORMAL" => Some(WorkingMode::Normal),
        "HANDLE" => Some(WorkingMode::Handle),
        _ => None,
    })
}
fn boolean(field: Field<'_>) -> Observed<bool> {
    project(field, Value::as_bool)
}

#[derive(Clone, PartialEq)]
pub struct DeviceSettingsReadResponse {
    code: i64,
    successful_reply: Option<Value>,
}
impl std::fmt::Debug for DeviceSettingsReadResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeviceSettingsReadResponse")
            .field("code", &self.code)
            .finish_non_exhaustive()
    }
}
impl DeviceSettingsReadResponse {
    pub fn code(&self) -> i64 {
        self.code
    }
    pub fn successful_reply(&self) -> Option<&Value> {
        self.successful_reply.as_ref()
    }
    pub fn successful_data(&self) -> Option<&Value> {
        self.successful_reply.as_ref()?.get("data")
    }
}

pub struct PendingDeviceSettingsRead(PendingExchange);
pub struct DeviceSettingsReadResult {
    pub classification: ReceiveClassification,
    pub response: Option<DeviceSettingsReadResponse>,
}
impl PendingDeviceSettingsRead {
    pub fn receive(&mut self, bytes: &[u8]) -> DeviceSettingsReadResult {
        let result = self.0.receive(bytes);
        DeviceSettingsReadResult {
            classification: result.classification,
            response: result.response.map(|response| DeviceSettingsReadResponse {
                code: response.code,
                successful_reply: (response.code == 0).then_some(response.reply),
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    #[test]
    fn typed_edits_match_independent_frozen_puts_and_reject_invalid_values() {
        let corpus: Value = serde_json::from_str(include_str!(
            "../../../simulator/tests/fixtures/device-settings-writes/corpus.json"
        ))
        .unwrap();
        for (index, edit) in [
            DeviceSettingEdit::CutLevel(2),
            DeviceSettingEdit::EngraveLevel(3),
            DeviceSettingEdit::PurifierTimeout(45),
        ]
        .into_iter()
        .enumerate()
        {
            let (frame, _) = start_device_settings_edit(edit, 100, 42).unwrap();
            let request: Value = serde_json::from_slice(&frame[10..]).unwrap();
            for key in ["method", "url", "params", "data"] {
                assert_eq!(request[key], corpus["cases"][index]["request"][key]);
            }
            assert_eq!(request["timestamp"], 100);
            assert_eq!(request["transactionId"], 42);
            assert_eq!(
                serde_json::from_value::<DeviceSettingEdit>(serde_json::to_value(edit).unwrap())
                    .unwrap(),
                edit
            );
        }
        for edit in [
            DeviceSettingEdit::CutLevel(5),
            DeviceSettingEdit::EngraveLevel(255),
            DeviceSettingEdit::PurifierTimeout(0),
            DeviceSettingEdit::PurifierTimeout(601),
        ] {
            assert!(start_device_settings_edit(edit, 100, 42).is_err());
        }
        assert!(start_device_settings_edit(DeviceSettingEdit::CutLevel(0), u64::MAX, 42).is_err());
        assert!(start_device_settings_edit(DeviceSettingEdit::CutLevel(0), 100, 65501).is_err());
        assert!(
            serde_json::from_value::<DeviceSettingEdit>(
                json!({"setting":"cut_level","value":2,"extra":0})
            )
            .is_err()
        );
    }
    #[test]
    fn eligibility_requires_current_source_predicate_and_timeout_pair_readback() {
        let settings = project_device_settings(Some(
            &json!({"purifierTimeout":30,"EXTPurifierTimeout":30,"airassistCut":2,"airassistGrave":3}),
        ));
        let project = |identity: Value, state: Value| {
            crate::accessory_settings::project_settings(
                &identity,
                &json!({"airassistCut":2,"airassistGrave":3}),
                &state,
            )
        };
        let eligible = project(
            json!({"firmware":{"accessories":{}}}),
            json!({"state":"on"}),
        );
        assert!(DeviceSettingEdit::CutLevel(2).eligible(&settings, &eligible));
        for accessories in [
            project(json!({}), json!({"state":"on"})),
            project(
                json!({"firmware":{"accessories":{"airassistV2_app":true}}}),
                json!({"state":"on"}),
            ),
            project(
                json!({"firmware":{"accessories":{}}}),
                json!({"state":"off"}),
            ),
        ] {
            assert!(!DeviceSettingEdit::CutLevel(2).eligible(&settings, &accessories));
            assert!(DeviceSettingEdit::PurifierTimeout(30).eligible(&settings, &accessories));
        }
        assert!(DeviceSettingEdit::PurifierTimeout(30).confirmed_by(&settings));
        let mismatch =
            project_device_settings(Some(&json!({"purifierTimeout":30,"EXTPurifierTimeout":31})));
        assert!(!DeviceSettingEdit::PurifierTimeout(30).confirmed_by(&mismatch));
        assert!(
            !DeviceSettingEdit::PurifierTimeout(30)
                .eligible(&project_device_settings(None), &eligible)
        );
    }

    #[test]
    fn exact_frozen_getter_and_modelled_corpus_values() {
        let corpus: Value = serde_json::from_str(include_str!(
            "../../../simulator/tests/fixtures/device-info-settings/corpus.json"
        ))
        .unwrap();
        let (frame, _) = start_device_settings_read(100, 42).unwrap();
        let request: Value = serde_json::from_slice(&frame[10..]).unwrap();
        for key in ["method", "url", "params", "data"] {
            assert_eq!(request[key], corpus["cases"][1]["request"][key], "{key}");
        }
        assert_eq!(request["timestamp"], 100);
        assert_eq!(request["transactionId"], 42);
        let observed = project_device_settings(Some(&corpus["cases"][1]["response"]));
        assert_eq!(observed.airassist_cut, Observed::Value(4));
        assert_eq!(observed.airassist_grave, Observed::Value(1));
        assert_eq!(observed.working_mode, Observed::Value(WorkingMode::Normal));
        assert_eq!(observed.flame_level_hl_select, Observed::Value(1));
        assert_eq!(observed.purifier_timeout_seconds, Observed::Value(30));
        assert_eq!(observed.ext_purifier_timeout_seconds, Observed::Value(30));
        assert_eq!(observed.purifier_speed, Observed::Value(200));
        assert_eq!(observed.fill_light_brightness, Observed::Value(128));
        assert_eq!(observed.purifier_block_alarm, Observed::Value(true));
        assert_eq!(observed.beep_enable, Observed::Value(true));
        assert_eq!(observed.adsorption_mat_auto_control, Observed::Value(false));
        assert_eq!(observed.is_abnormal_shaking_machine, Observed::Value(false));
    }

    #[test]
    fn absence_invalidity_and_zero_are_not_defaults() {
        let missing = project_device_settings(None);
        assert_eq!(missing.purifier_timeout_seconds, Observed::Missing);
        let absent = project_device_settings(Some(&json!({})));
        assert_eq!(absent.purifier_timeout_seconds, Observed::Absent);
        let invalid = project_device_settings(Some(&json!([])));
        assert_eq!(invalid.purifier_timeout_seconds, Observed::Invalid);
        let values = project_device_settings(Some(&json!({
            "purifierTimeout":0,"EXTPurifierTimeout":0,"airassistCut":5,
            "airassistGrave":"1","workingMode":"OTHER","flameLevelHLSelect":2,
            "fillLightBrightness":-1,"purifierSpeed":1.5,"beepEnable":1
        })));
        assert_eq!(values.purifier_timeout_seconds, Observed::Value(0));
        assert_eq!(values.ext_purifier_timeout_seconds, Observed::Value(0));
        assert_eq!(values.airassist_cut, Observed::Invalid);
        assert_eq!(values.airassist_grave, Observed::Invalid);
        assert_eq!(values.working_mode, Observed::Invalid);
        assert_eq!(values.flame_level_hl_select, Observed::Invalid);
        assert_eq!(values.fill_light_brightness, Observed::Invalid);
        assert_eq!(values.purifier_speed, Observed::Invalid);
        assert_eq!(values.beep_enable, Observed::Invalid);
        for level in [0, 1, 3] {
            assert_eq!(
                project_device_settings(Some(&json!({"flameLevelHLSelect":level})))
                    .flame_level_hl_select,
                Observed::Value(level)
            );
        }
        assert_eq!(
            project_device_settings(Some(&json!({"workingMode":"HANDLE"}))).working_mode,
            Observed::Value(WorkingMode::Handle)
        );
        let integral_decimals: Value = serde_json::from_str(
            r#"{"airassistCut":4.0,"purifierTimeout":1e0,"flameLevelHLSelect":3.0}"#,
        )
        .unwrap();
        let observed = project_device_settings(Some(&integral_decimals));
        assert_eq!(observed.airassist_cut, Observed::Value(4));
        assert_eq!(observed.purifier_timeout_seconds, Observed::Value(1));
        assert_eq!(observed.flame_level_hl_select, Observed::Value(3));
    }
}
