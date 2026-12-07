//! Offline fixed runtime-infos exchange; no transport or device operations.
use crate::identity::{self, FixedGet};
pub use crate::identity::{ReceiveClassification, StartError};
use serde::Serialize;
use serde_json::Value;

/// Construct only the captured GET with empty params/data and no type member.
pub fn start_runtime(
    timestamp_ms: u64,
    transaction_id: u64,
) -> Result<(Vec<u8>, PendingRuntime), StartError> {
    let (frame, pending) =
        identity::start_fixed_get(FixedGet::RuntimeInfos, timestamp_ms, transaction_id)?;
    Ok((frame, PendingRuntime(pending)))
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PublicRuntime {
    /// Raw observed mode string; no Ready or processing-state interpretation.
    pub mode: Option<String>,
    pub sub_mode: Option<String>,
    /// Numeric sensor report. Units and valid range are not yet established.
    pub cpu_temperature_raw: Option<f64>,
}

/// Unknown fields are retained privately and require explicit access.
pub struct RuntimeResponse {
    pub code: i64,
    reply: Value,
}

impl RuntimeResponse {
    pub fn reply(&self) -> &Value {
        &self.reply
    }

    pub fn public(&self) -> Option<PublicRuntime> {
        if self.code != 0 {
            return None;
        }
        let data = self.reply.get("data")?;
        Some(PublicRuntime {
            mode: bounded_string(data.get("curMode").and_then(|mode| mode.get("mode")))
                .filter(|mode| !mode.is_empty()),
            sub_mode: bounded_string(data.get("curMode").and_then(|mode| mode.get("subMode"))),
            cpu_temperature_raw: data
                .get("cpuTemp")
                .and_then(Value::as_f64)
                .filter(|v| v.is_finite()),
        })
    }
}

impl std::fmt::Debug for RuntimeResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RuntimeResponse")
            .field("code", &self.code)
            .finish_non_exhaustive()
    }
}

fn bounded_string(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .filter(|s| s.len() <= 80)
        .map(str::to_owned)
}

#[derive(Debug)]
pub struct RuntimeResult {
    pub classification: ReceiveClassification,
    pub response: Option<RuntimeResponse>,
}

pub struct PendingRuntime(identity::PendingExchange);

impl PendingRuntime {
    pub fn receive(&mut self, bytes: &[u8]) -> RuntimeResult {
        let result = self.0.receive(bytes);
        RuntimeResult {
            classification: result.classification,
            response: result.response.map(|response| RuntimeResponse {
                code: response.code,
                reply: response.reply,
            }),
        }
    }
    pub fn abandon(&mut self) {
        self.0.abandon();
    }
    pub fn is_complete(&self) -> bool {
        self.0.is_complete()
    }
}
