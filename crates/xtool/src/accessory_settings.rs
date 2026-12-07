//! Fixed, read-only accessory settings observation. No transport or defaults.

use crate::identity::{self, FixedGet};
pub use crate::identity::{ReceiveClassification, StartError};
use serde::Serialize;
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsRead {
    Configs,
    State,
}

pub fn start_settings_read(
    read: SettingsRead,
    timestamp_ms: u64,
    transaction_id: u64,
) -> Result<(Vec<u8>, PendingSettingsRead), StartError> {
    let getter = match read {
        SettingsRead::Configs => FixedGet::AirAssistConfigs,
        SettingsRead::State => FixedGet::AirAssistState,
    };
    let (frame, pending) = identity::start_fixed_get(getter, timestamp_ms, transaction_id)?;
    Ok((frame, PendingSettingsRead(pending)))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "status", content = "value", rename_all = "snake_case")]
pub enum Observed<T> {
    Missing,
    /// Parent containers were valid objects, but this key was absent.
    Absent,
    Invalid,
    Value(T),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AirAssistState {
    On,
    Off,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AccessorySettings {
    pub state: Observed<AirAssistState>,
    pub cut_level: Observed<u8>,
    pub score_level: Observed<u8>,
    /// Source predicate, not attachment or pump operation.
    pub v2_app: Observed<bool>,
    /// Defined only when the firmware/accessories objects were observed.
    pub v2_source_predicate: Option<bool>,
    pub head_air_enabled: Option<bool>,
    pub complete_head_air_levels: bool,
}

pub fn project_settings(
    identity: &Value,
    configs: &Value,
    peripheral: &Value,
) -> AccessorySettings {
    let v2_app = match identity.get("firmware") {
        None => Observed::Missing,
        Some(Value::Object(firmware)) => match firmware.get("accessories") {
            None => Observed::Missing,
            Some(Value::Object(accessories)) => {
                observed_js_truthiness(accessories.get("airassistV2_app"))
            }
            Some(_) => Observed::Invalid,
        },
        Some(_) => Observed::Invalid,
    };
    let v2_source_predicate = match &v2_app {
        Observed::Absent => Some(false),
        Observed::Value(value) => Some(*value),
        Observed::Missing | Observed::Invalid => None,
    };
    let state = match peripheral.get("state") {
        None => Observed::Missing,
        Some(Value::String(value)) if value == "on" => Observed::Value(AirAssistState::On),
        Some(Value::String(value)) if value == "off" => Observed::Value(AirAssistState::Off),
        Some(_) => Observed::Invalid,
    };
    let cut_level = observed_level(configs.get("airassistCut"));
    let score_level = observed_level(configs.get("airassistGrave"));
    let head_air_enabled = match state {
        Observed::Value(AirAssistState::On) => Some(true),
        Observed::Value(AirAssistState::Off) => Some(false),
        _ => None,
    };
    let complete_head_air_levels = matches!(cut_level, Observed::Value(_))
        && matches!(score_level, Observed::Value(_))
        && head_air_enabled.is_some();
    AccessorySettings {
        state,
        cut_level,
        score_level,
        v2_app,
        v2_source_predicate,
        head_air_enabled,
        complete_head_air_levels,
    }
}

fn observed_level(value: Option<&Value>) -> Observed<u8> {
    match value {
        None => Observed::Missing,
        Some(Value::Number(v)) => {
            match v
                .as_f64()
                .filter(|n| n.is_finite() && (0.0..=4.0).contains(n) && n.fract() == 0.0)
            {
                Some(n) => Observed::Value(n as u8),
                None => Observed::Invalid,
            }
        }
        Some(_) => Observed::Invalid,
    }
}

/// JavaScript truthiness of a present JSON value. Absent key remains explicit.
fn observed_js_truthiness(value: Option<&Value>) -> Observed<bool> {
    match value {
        None => Observed::Absent,
        Some(Value::Null) | Some(Value::Bool(false)) => Observed::Value(false),
        Some(Value::Bool(true)) => Observed::Value(true),
        Some(Value::Number(n)) => Observed::Value(n.as_f64().is_some_and(|n| n != 0.0)),
        Some(Value::String(s)) => Observed::Value(!s.is_empty()),
        Some(Value::Array(_)) | Some(Value::Object(_)) => Observed::Value(true),
    }
}

#[derive(Clone, PartialEq)]
pub struct SettingsReadResponse {
    code: i64,
    successful_reply: Option<Value>,
}
impl std::fmt::Debug for SettingsReadResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SettingsReadResponse")
            .field("code", &self.code)
            .finish_non_exhaustive()
    }
}
impl SettingsReadResponse {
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

pub struct PendingSettingsRead(identity::PendingExchange);
pub struct SettingsReadResult {
    pub classification: ReceiveClassification,
    pub response: Option<SettingsReadResponse>,
}
impl PendingSettingsRead {
    pub fn receive(&mut self, bytes: &[u8]) -> SettingsReadResult {
        let result = self.0.receive(bytes);
        SettingsReadResult {
            classification: result.classification,
            response: result.response.map(|response| SettingsReadResponse {
                code: response.code,
                successful_reply: (response.code == 0).then_some(response.reply),
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn projection_preserves_missing_zero_invalid_and_v2_presence() {
        let empty = json!({});
        let zero = project_settings(
            &empty,
            &json!({"airassistCut":0,"airassistGrave":1}),
            &json!({"state":"off"}),
        );
        assert_eq!(zero.cut_level, Observed::Value(0));
        assert_eq!(zero.score_level, Observed::Value(1));
        assert_eq!(zero.head_air_enabled, Some(false));
        assert_eq!(zero.v2_app, Observed::Missing);
        assert_eq!(zero.v2_source_predicate, None);
        let missing = project_settings(&empty, &empty, &empty);
        assert_eq!(missing.cut_level, Observed::Missing);
        assert!(!missing.complete_head_air_levels);
        let invalid = project_settings(
            &empty,
            &json!({"airassistCut":4.5,"airassistGrave":5}),
            &json!({"state":"auto"}),
        );
        assert_eq!(invalid.cut_level, Observed::Invalid);
        assert_eq!(invalid.score_level, Observed::Invalid);
        assert_eq!(invalid.state, Observed::Invalid);
        for (value, expected) in [
            (json!(null), false),
            (json!(false), false),
            (json!(0), false),
            (json!(""), false),
            (json!("false"), true),
            (json!({}), true),
            (json!([]), true),
        ] {
            let projected = project_settings(
                &json!({"firmware":{"accessories":{"airassistV2_app":value}}}),
                &empty,
                &empty,
            );
            assert_eq!(projected.v2_app, Observed::Value(expected));
            assert_eq!(projected.v2_source_predicate, Some(expected));
        }
    }

    #[test]
    fn v2_absent_key_is_known_source_false_but_missing_or_malformed_container_is_unknown() {
        let empty = json!({});
        let absent = project_settings(&json!({"firmware":{"accessories":{}}}), &empty, &empty);
        assert_eq!(absent.v2_app, Observed::Absent);
        assert_eq!(absent.v2_source_predicate, Some(false));
        for identity in [json!({}), json!({"firmware":{}})] {
            let projected = project_settings(&identity, &empty, &empty);
            assert_eq!(projected.v2_app, Observed::Missing);
            assert_eq!(projected.v2_source_predicate, None);
        }
        for identity in [
            json!({"firmware":null}),
            json!({"firmware":{"accessories":[]}}),
        ] {
            let projected = project_settings(&identity, &empty, &empty);
            assert_eq!(projected.v2_app, Observed::Invalid);
            assert_eq!(projected.v2_source_predicate, None);
        }
    }

    #[test]
    fn levels_accept_integral_json_numbers_and_reject_strings_fractions_and_range() {
        let identity = json!({"firmware":{"accessories":{}}});
        for data in [
            r#"{"airassistCut":4.0,"airassistGrave":1e0}"#,
            r#"{"airassistCut":0.0,"airassistGrave":4}"#,
        ] {
            let configs: Value = serde_json::from_str(data).unwrap();
            let projected = project_settings(&identity, &configs, &json!({"state":"on"}));
            assert!(projected.complete_head_air_levels);
            assert_eq!(projected.v2_source_predicate, Some(false));
        }
        for data in [
            r#"{"airassistCut":"4","airassistGrave":1}"#,
            r#"{"airassistCut":4.1,"airassistGrave":1}"#,
            r#"{"airassistCut":-1,"airassistGrave":1}"#,
            r#"{"airassistCut":5,"airassistGrave":1}"#,
        ] {
            let configs: Value = serde_json::from_str(data).unwrap();
            assert!(
                !project_settings(&identity, &configs, &json!({"state":"on"}))
                    .complete_head_air_levels
            );
        }
    }
}
