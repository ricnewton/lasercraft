//! The session metadata and reply every front end reads after a command.
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionMetadata {
    pub protocol_version: u32,
    pub session_id: String,
    pub document_id: String,
    #[serde(default = "initial_sheet_id")]
    pub active_sheet_id: u64,
    pub revision: u64,
    pub dirty: bool,
    pub can_undo: bool,
    pub can_redo: bool,
    pub units: String,
    pub path: Option<String>,
}

fn initial_sheet_id() -> u64 {
    1
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LiveReply {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub session: SessionMetadata,
}
