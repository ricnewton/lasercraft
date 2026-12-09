//! Presentation-only state for the shared preparation Distance controller.
//! A network attempt, accepted value and provenance are authoritative only in SessionHandle.
use crate::notice_ui::Notice;
use lasercraft::session::LiveReply;
use serde_json::Value;

/// Wait only for optional telemetry; other owners and changed connections go
/// directly to normal admission guards. The retained getter has an 8s deadline.
pub fn wait_for_passive_position(
    connection: &lasercraft::device::ConnectionSnapshot,
    epoch: u64,
    elapsed: std::time::Duration,
) -> bool {
    use lasercraft::device::ConnectionState;
    // A passive position or runtime read finishes on its own; a click that
    // lands during one waits for it instead of being refused as busy.
    connection.state == ConnectionState::Connected
        && connection.epoch == epoch
        && connection
            .pending_operation
            .is_some_and(|operation| operation.is_passive_telemetry())
        && elapsed < std::time::Duration::from_secs(9)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Preparation {
    pub document_id: String,
    pub revision: u64,
    pub governed: bool,
    pub value_mm: Option<f64>,
    pub provenance: Option<Value>,
    pub attempt_id: Option<String>,
    pub attempt_phase: Option<String>,
    pub home_only: bool,
    /// The attempt moves the head by one jog step; it never measures.
    pub jog: bool,
    pub attempt_epoch: Option<u64>,
    pub attempt_error: Option<String>,
    pub last_exchange_stage: Option<String>,
    pub last_exchange_error: Option<String>,
    pub position_known: Option<bool>,
    pub recovery_confirmed: Option<bool>,
}

impl Preparation {
    fn parse(value: &Value) -> Option<Self> {
        let attempt = value.get("attempt").filter(|v| !v.is_null());
        Some(Self {
            document_id: value.get("document_id")?.as_str()?.into(),
            revision: value.get("revision")?.as_u64()?,
            governed: value.get("governed")?.as_bool()?,
            value_mm: value.get("value_mm").and_then(Value::as_f64),
            provenance: value.get("provenance").filter(|v| !v.is_null()).cloned(),
            attempt_id: attempt
                .and_then(|v| v.get("id"))
                .and_then(Value::as_str)
                .map(str::to_owned),
            attempt_phase: attempt
                .and_then(|v| v.get("phase"))
                .and_then(Value::as_str)
                .map(str::to_owned),
            home_only: attempt
                .and_then(|v| v.get("home_only"))
                .and_then(Value::as_bool)
                .unwrap_or(false),
            jog: attempt
                .and_then(|v| v.get("jog"))
                .is_some_and(|v| !v.is_null()),
            attempt_epoch: attempt
                .and_then(|v| v.get("connection_epoch"))
                .and_then(Value::as_u64),
            attempt_error: attempt
                .and_then(|v| v.get("error"))
                .and_then(Value::as_str)
                .map(str::to_owned),
            last_exchange_stage: attempt
                .and_then(|v| v.pointer("/diagnostics/exchanges"))
                .and_then(Value::as_array)
                .and_then(|v| v.last())
                .and_then(|v| v.get("stage"))
                .and_then(Value::as_str)
                .map(str::to_owned),
            last_exchange_error: attempt
                .and_then(|v| v.pointer("/diagnostics/exchanges"))
                .and_then(Value::as_array)
                .and_then(|v| v.last())
                .and_then(|v| v.get("error"))
                .and_then(Value::as_str)
                .map(str::to_owned),
            position_known: attempt
                .and_then(|v| v.get("position_known"))
                .and_then(Value::as_bool),
            recovery_confirmed: attempt
                .and_then(|v| v.get("recovery_confirmed"))
                .and_then(Value::as_bool),
        })
    }

    pub fn busy(&self) -> bool {
        self.attempt_phase
            .as_deref()
            .is_some_and(|phase| !matches!(phase, "complete" | "failed"))
    }

    pub fn provenance_label(&self) -> &'static str {
        match self
            .provenance
            .as_ref()
            .and_then(|v| v.get("kind"))
            .and_then(Value::as_str)
        {
            Some("manual") => "Manual Distance",
            Some("simulator_automatic" | "device_automatic") => "Auto-measured Distance",
            _ => "Distance not set",
        }
    }

    pub fn accepted_automatic_complete(&self) -> bool {
        self.attempt_phase.as_deref() == Some("complete")
            && self.value_mm.is_some()
            && self.provenance.as_ref().is_some_and(|provenance| {
                matches!(
                    provenance.get("kind").and_then(Value::as_str),
                    Some("simulator_automatic" | "device_automatic")
                ) && provenance.get("attempt_id").and_then(Value::as_str)
                    == self.attempt_id.as_deref()
                    && provenance.get("owner_epoch").and_then(Value::as_u64) == self.attempt_epoch
            })
    }
}

fn wire_matches_attempt(preparation: &Preparation, result: &Value) -> bool {
    let Some(wire) = result.get("wire").filter(|value| !value.is_null()) else {
        return true;
    };
    if !preparation.busy() {
        return true;
    }
    wire.get("id").and_then(Value::as_str) == preparation.attempt_id.as_deref()
        && wire.get("connection_epoch").and_then(Value::as_u64) == preparation.attempt_epoch
}

pub fn suffix_context_eligible(ordinary_planar: bool, connected: bool) -> bool {
    ordinary_planar && connected
}

pub const JOG_MOVING: &str = "Moving the laser head…";
const JOG_COMPLETE: &str = "Head moved. Distance is unchanged.";

/// The routine jog messages, which the Distance panel does not show.
pub fn is_jog_progress(message: &str) -> bool {
    matches!(message, JOG_MOVING | JOG_COMPLETE)
}

fn jog_failure(current: &Preparation) -> &'static str {
    match current.attempt_error.as_deref() {
        Some("runtime_not_idle") => "Wait until the device is idle before moving the head.",
        Some("usb_key_unavailable") => "Insert the safety key before moving the head.",
        Some("gap_unavailable") => "Close the cover before moving the head.",
        Some("support_unavailable") => "Check the baseplate or riser door before moving the head.",
        Some("head_incompatible") => {
            "Install and lock the supported 20W laser head before moving it."
        }
        Some("homing_active") => "The laser head is homing. Wait for it to finish.",
        Some("reset_interrupted") => "The laser head needs homing. Use Home, then move it.",
        Some("target_out_of_bed") => {
            "That step would leave the work area. Choose a smaller step or another direction."
        }
        Some("position_implausible") => {
            "The head's reported position is off the work area. Use Home, then move it."
        }
        Some("jog_too_short") => "Choose a step of at least 0.5 mm.",
        Some("return_position_mismatch" | "return_status_unverified" | "status_not_idle") => {
            "The head's new position could not be confirmed. Wait until the device is idle, then check it."
        }
        _ if current.position_known == Some(false) => {
            "The head stopped responding while moving; its position is unknown. Reconnect and use Home."
        }
        _ => "The head could not be moved. Check the device and try again.",
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pending {
    Manual,
    Begin,
}

#[derive(Default)]
pub struct AutomaticDistanceUi {
    pub current: Option<Preparation>,
    pub draft: String,
    pub uncommitted: bool,
    pub pending: Option<Pending>,
    pending_generation: Option<u64>,
    pub queued_manual: Option<f64>,
    manual_debounce_ready: bool,
    pub needs_input_sync: bool,
    pub status_uncertain: bool,
    pub message: Notice,
    pub generation: u64,
    document_id: String,
    document_revision: u64,
}

impl AutomaticDistanceUi {
    pub fn holds_telemetry_priority(&self) -> bool {
        self.pending == Some(Pending::Begin)
    }

    pub fn observe_document(&mut self, id: &str, revision: u64) -> bool {
        if self.document_id == id && self.document_revision == revision {
            return false;
        }
        // Completed Distance belongs to this document's machine setup, not its
        // artwork revision. Still retire all outstanding replies and recheck the
        // shared status before admitting another action.
        let retained = (self.document_id == id)
            .then(|| self.current.clone())
            .flatten()
            .filter(|value| value.value_mm.is_some() && !value.busy());
        self.document_id = id.into();
        self.document_revision = revision;
        self.generation = self.generation.wrapping_add(1);
        self.current = retained;
        self.draft = self
            .current
            .as_ref()
            .and_then(|value| value.value_mm)
            .map(|value| value.to_string())
            .unwrap_or_default();
        self.uncommitted = false;
        self.pending = None;
        self.pending_generation = None;
        self.queued_manual = None;
        self.manual_debounce_ready = false;
        self.needs_input_sync = true;
        self.status_uncertain = true;
        self.message.clear();
        true
    }

    pub fn edit(&mut self, text: &str, valid: Option<f64>) {
        self.generation = self.generation.wrapping_add(1);
        self.draft = text.into();
        self.uncommitted = true;
        self.queued_manual = valid;
        self.manual_debounce_ready = false;
        self.message = if valid.is_some() {
            Notice::default()
        } else {
            Notice::info("Enter a Distance from 0 to 33 mm")
        };
    }

    pub fn settled_edit(&mut self, generation: u64) -> bool {
        if generation != self.generation || !self.uncommitted || self.queued_manual.is_none() {
            return false;
        }
        self.manual_debounce_ready = true;
        true
    }

    pub fn ready(&self, local_mm: Option<f64>) -> bool {
        !self.status_uncertain
            && !self.uncommitted
            && self.pending.is_none()
            && self.queued_manual.is_none()
            && self.current.as_ref().is_some_and(|current| {
                let unknown_automatic_position = current.attempt_phase.as_deref() == Some("failed")
                    && current.position_known == Some(false)
                    && matches!(
                        current
                            .provenance
                            .as_ref()
                            .and_then(|v| v.get("kind"))
                            .and_then(Value::as_str),
                        Some("simulator_automatic" | "device_automatic")
                    );
                current.value_mm.is_some()
                    && current.value_mm == local_mm
                    && !current.busy()
                    && !unknown_automatic_position
            })
    }

    pub fn can_request_manual(&self) -> bool {
        !self.status_uncertain
            && self.manual_debounce_ready
            && self.pending.is_none()
            && self.queued_manual.is_some()
            && self.current.is_some()
    }

    pub fn start_manual(&mut self) -> Option<(u64, u64, f64)> {
        if !self.can_request_manual() {
            return None;
        }
        let value = self.queued_manual.take()?;
        let revision = self.current.as_ref()?.revision;
        self.pending = Some(Pending::Manual);
        self.manual_debounce_ready = false;
        self.generation = self.generation.wrapping_add(1);
        self.pending_generation = Some(self.generation);
        Some((self.generation, revision, value))
    }

    pub fn start_begin(&mut self) -> Option<(u64, u64)> {
        if self.status_uncertain
            || self.pending.is_some()
            || self.uncommitted
            || self.queued_manual.is_some()
        {
            return None;
        }
        let revision = self.current.as_ref()?.revision;
        self.pending = Some(Pending::Begin);
        self.generation = self.generation.wrapping_add(1);
        self.pending_generation = Some(self.generation);
        self.message = Notice::progress("Measuring Distance…");
        Some((self.generation, revision))
    }

    fn accept_preparation(&mut self, next: Preparation, from_status: bool) -> bool {
        if next.document_id != self.document_id
            || self
                .current
                .as_ref()
                .is_some_and(|old| next.revision < old.revision)
        {
            return false;
        }
        let changed = self.current.as_ref() != Some(&next);
        let old_revision = self.current.as_ref().map(|old| old.revision);
        self.current = Some(next);
        if changed
            && from_status
            && old_revision.is_some_and(|old| self.current.as_ref().unwrap().revision > old)
        {
            // External shared mutation supersedes even a locally invalid draft.
            self.generation = self.generation.wrapping_add(1);
            self.queued_manual = None;
            self.manual_debounce_ready = false;
            self.uncommitted = false;
            self.needs_input_sync = true;
            self.message =
                Notice::warning("Distance changed in this session; review before Process");
        } else if changed && !self.uncommitted {
            self.needs_input_sync = true;
        }
        changed
    }

    pub fn accept_status(&mut self, generation: u64, reply: &LiveReply) -> bool {
        if generation != self.generation
            || self.pending.is_some()
            || reply.session.document_id != self.document_id
            || reply.session.revision != self.document_revision
        {
            return false;
        }
        if !reply.ok {
            self.status_uncertain = true;
            self.message = Notice::error(
                reply
                    .error
                    .clone()
                    .unwrap_or_else(|| "Could not check the Distance; try again".into()),
            );
            return true;
        }
        let Some(result) = reply.result.as_ref() else {
            self.status_uncertain = true;
            self.message = Notice::error("Could not check the Distance; try again");
            return true;
        };
        let Some(next) = result.get("preparation").and_then(Preparation::parse) else {
            self.status_uncertain = true;
            self.message = Notice::error("Could not check the Distance; try again");
            return true;
        };
        if !wire_matches_attempt(&next, result) {
            self.status_uncertain = true;
            self.message =
                Notice::warning("The measurement changed elsewhere; waiting for an update");
            return true;
        }
        self.status_uncertain = false;
        let changed = self.accept_preparation(next, true);
        if changed && let Some(current) = self.current.as_ref() {
            match current.attempt_phase.as_deref() {
                Some("complete") if current.accepted_automatic_complete() => {
                    self.message = Notice::done("Auto-measured Distance accepted")
                }
                Some("complete") if current.home_only => {
                    self.message = Notice::done(
                        "Homing complete. Position the red cross over the material, then measure Distance.",
                    )
                }
                Some("complete") if current.jog => self.message = Notice::done(JOG_COMPLETE),
                Some("complete") => {}
                Some("failed") if current.provenance_label() == "Manual Distance" => {}
                Some("failed") => self.message.clear(),
                Some("homing") => self.message = Notice::progress("Homing the laser head…"),
                Some(_) if current.home_only => {
                    self.message = Notice::progress("Checking device before homing…")
                }
                Some(_) if current.jog => self.message = Notice::progress(JOG_MOVING),
                Some(_) => self.message = Notice::progress("Measuring Distance…"),
                None => {}
            }
        }
        changed
    }

    pub fn accept_action(&mut self, generation: u64, reply: &LiveReply) -> bool {
        if self.pending_generation != Some(generation)
            || reply.session.document_id != self.document_id
            || reply.session.revision != self.document_revision
        {
            return false;
        }
        self.pending_generation = None;
        let Some(pending) = self.pending.take() else {
            return false;
        };
        if !reply.ok {
            self.status_uncertain = true;
            self.queued_manual = None;
            self.manual_debounce_ready = false;
            self.message = Notice::error(
                reply
                    .error
                    .clone()
                    .unwrap_or_else(|| "Distance unavailable; refresh and try again".into()),
            );
            return true;
        }
        let result = reply.result.as_ref();
        let prep = if pending == Pending::Manual {
            result
        } else {
            result.and_then(|v| v.get("preparation"))
        };
        let Some(next) = prep.and_then(Preparation::parse) else {
            self.status_uncertain = true;
            self.message = Notice::error("Could not check the Distance; try again");
            return true;
        };
        if pending == Pending::Begin && result.is_some_and(|v| !wire_matches_attempt(&next, v)) {
            self.status_uncertain = true;
            self.message =
                Notice::warning("The measurement changed elsewhere; waiting for an update");
            return true;
        }
        self.status_uncertain = false;
        self.accept_preparation(next, false);
        if pending == Pending::Manual {
            let accepted = self.current.as_ref().and_then(|v| v.value_mm);
            if self.queued_manual.is_none() && self.draft.parse::<f64>().ok() == accepted {
                self.uncommitted = false;
            }
            self.message = if self.uncommitted {
                Notice::progress("Finishing latest Distance edit…")
            } else {
                Notice::done("Manual Distance accepted")
            };
        } else {
            self.message = Notice::progress("Measuring Distance…");
        }
        true
    }

    pub fn displayed_value(&self) -> String {
        self.current
            .as_ref()
            .and_then(|v| v.value_mm)
            .map_or_else(String::new, |v| v.to_string())
    }

    pub fn failure_label(&self) -> Option<&'static str> {
        let current = self.current.as_ref()?;
        if current.attempt_phase.as_deref() != Some("failed") {
            return None;
        }
        if current.jog {
            // A step at the edge of the bed does nothing and says nothing.
            return (current.attempt_error.as_deref() != Some("at_bed_edge"))
                .then(|| jog_failure(current));
        }
        if current.home_only {
            let guard = match current.attempt_error.as_deref() {
                Some("runtime_not_idle") => Some("Wait until the device is idle before homing."),
                Some("usb_key_unavailable") => Some("Insert the safety key before homing."),
                Some("gap_unavailable") => Some("Close the cover before homing."),
                Some("support_unavailable") => {
                    Some("Check the baseplate or riser door before homing.")
                }
                Some("head_incompatible") => {
                    Some("Install and lock the supported 20W laser head before homing.")
                }
                _ => None,
            };
            if guard.is_some() {
                return guard;
            }
        }
        if current.recovery_confirmed == Some(true) {
            return Some("Measurement failed; head recovery was confirmed");
        }
        if current.attempt_error.as_deref() == Some("Timeout") {
            if current.home_only || current.last_exchange_stage.as_deref() == Some("home") {
                return Some(
                    "Homing did not finish in time. Check the device and reconnect before trying Home again.",
                );
            }
            if current
                .last_exchange_error
                .as_deref()
                .is_some_and(|error| error.contains("heartbeat_timeout"))
            {
                return Some(
                    "The device stopped responding during measurement. Reconnect before measuring again.",
                );
            }
            return Some(match current.last_exchange_stage.as_deref() {
                Some("return_absolute") => {
                    "No reply to the head return command. Check its position and reconnect before measuring again."
                }
                Some("verify_position") => {
                    "No reply while checking the head's return position. Reconnect before measuring again."
                }
                Some("status") => {
                    "No reply while checking the final device status. Reconnect before measuring again."
                }
                Some("probe") => {
                    "The distance probe did not reply. Check the material and reconnect before measuring again."
                }
                _ => {
                    "The device did not reply during measurement. Reconnect before measuring again."
                }
            });
        }
        Some(match current.attempt_error.as_deref() {
            Some(
                "connection_retired_outcome_unknown"
                | "return_refused"
                | "deadline_exceeded"
                | "status_timeout",
            ) => "Measurement stopped; head position is unknown",
            Some("target_out_of_bed") => {
                "Move the head at least 16.5 mm from the left edge with the Move head arrows, then measure"
            }
            Some("guard_or_head_unavailable") => {
                "Check the laser head and machine readiness before measuring"
            }
            Some("runtime_not_idle") => "Wait until the device is idle before measuring",
            Some("reset_interrupted") => {
                "The laser head needs homing. Use Home, then measure Distance again."
            }
            Some("home_unverified") => {
                "Homing could not be confirmed. Check the device and reconnect before trying Home again."
            }
            Some("homing_active") => "The laser head is already homing. Wait for it to finish.",
            Some("usb_key_unavailable") => "Insert the safety key before measuring",
            Some("gap_unavailable") => "Close the cover before measuring",
            Some("support_unavailable") => "Check the baseplate or riser door before measuring",
            Some("head_incompatible") => {
                "Install and lock the supported 20W laser head before measuring"
            }
            Some("attitude_unavailable") => "Check that the device is level before measuring",
            Some("unsupported_distance_above_33") => {
                "Measured distance exceeds the supported 33 mm range"
            }
            Some("return_position_mismatch") => {
                "Distance was measured, but the head's return position could not be confirmed. Check its position before measuring again."
            }
            Some("return_status_unverified") => {
                "Distance was measured, but the final device status could not be confirmed. Wait until it is idle before measuring again."
            }
            Some("status_not_idle") => {
                "Distance was measured, but the device has not finished moving. Wait until it is idle before measuring again."
            }
            Some("manual_override") => "Manual Distance replaced the measurement",
            _ if current.home_only => {
                "Homing failed. Check the device and reconnect before trying Home again."
            }
            _ if current.position_known == Some(false) => {
                "Measurement failed; head position is unknown"
            }
            _ => "Automatic Distance failed; review the current value",
        })
    }

    /// Replace only this action's temporary editor message. Other editor
    /// feedback may have superseded it while the measurement was running.
    pub fn settled_editor_feedback(&self, current_message: &str) -> Option<Notice> {
        let current = self.current.as_ref();
        if current_message == "Auto-measured Distance accepted"
            && current.is_some_and(|value| !value.accepted_automatic_complete())
        {
            return Some(Notice::warning(
                "Distance changed in this session; review before Process",
            ));
        }
        if !matches!(
            current_message,
            "Measuring Distance…"
                | "Homing the laser head…"
                | "Checking device before homing…"
                | JOG_MOVING
        ) {
            return None;
        }
        if self.status_uncertain {
            return Some(self.message.clone());
        }
        match current?.attempt_phase.as_deref() {
            Some("homing") => Some(Notice::progress("Homing the laser head…")),
            Some("complete") if current?.jog => Some(Notice::done(JOG_COMPLETE)),
            // Homing says nothing when it works: the cross shows it.
            Some("complete") if current?.home_only => Some(Notice::default()),
            Some("complete") if current?.accepted_automatic_complete() => {
                Some(Notice::done("Auto-measured Distance accepted"))
            }
            Some("complete") => Some(Notice::warning(
                "Distance changed in this session; review before Process",
            )),
            Some("failed") => self.failure_label().map(Notice::error),
            Some(_) if current_message == "Homing the laser head…" && !current?.home_only => {
                Some(Notice::progress("Measuring Distance…"))
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lasercraft::session::SessionMetadata;

    /// E2E-018: a jog reports head movement, never a measurement, and
    /// explains a refused step in plain words.
    #[test]
    fn jog_feedback_keeps_distance_and_explains_refusals() {
        let mut ui = AutomaticDistanceUi::default();
        let mut value = prep(1, Some(10.), Some("moving"));
        value["attempt"]["jog"] = serde_json::json!({"dx_mm":10.0,"dy_mm":0.0});
        ui.current = Preparation::parse(&value);
        assert!(ui.current.as_ref().unwrap().jog);
        assert_eq!(ui.settled_editor_feedback(JOG_MOVING), None);
        value["attempt"]["phase"] = serde_json::json!("complete");
        ui.current = Preparation::parse(&value);
        assert_eq!(
            ui.settled_editor_feedback(JOG_MOVING).as_deref(),
            Some(JOG_COMPLETE)
        );
        assert_eq!(ui.displayed_value(), "10");
        value["attempt"]["phase"] = serde_json::json!("failed");
        for (error, expected) in [
            ("target_out_of_bed", "That step would leave the work area"),
            ("gap_unavailable", "Close the cover before moving the head."),
            ("reset_interrupted", "The laser head needs homing."),
        ] {
            value["attempt"]["error"] = serde_json::json!(error);
            ui.current = Preparation::parse(&value);
            assert!(
                ui.settled_editor_feedback(JOG_MOVING)
                    .unwrap()
                    .starts_with(expected),
                "{error}"
            );
        }
    }

    #[test]
    fn home_feedback_never_claims_a_distance_measurement() {
        let mut ui = AutomaticDistanceUi::default();
        let mut value = prep(1, None, Some("homing"));
        value["attempt"]["home_only"] = serde_json::json!(true);
        ui.current = Preparation::parse(&value);
        assert_eq!(
            ui.settled_editor_feedback("Checking device before homing…")
                .as_deref(),
            Some("Homing the laser head…")
        );
        value["attempt"]["phase"] = serde_json::json!("complete");
        ui.current = Preparation::parse(&value);
        assert!(!ui.current.as_ref().unwrap().accepted_automatic_complete());
        assert_eq!(
            ui.settled_editor_feedback("Homing the laser head…")
                .as_deref(),
            Some("")
        );
        value["attempt"]["phase"] = serde_json::json!("failed");
        value["attempt"]["error"] = serde_json::json!("Timeout");
        ui.current = Preparation::parse(&value);
        assert!(
            ui.failure_label()
                .unwrap()
                .contains("Homing did not finish")
        );
    }
    use serde_json::json;

    fn reply(result: Value) -> LiveReply {
        LiveReply {
            ok: true,
            result: Some(result),
            code: None,
            error: None,
            session: SessionMetadata {
                protocol_version: 1,
                session_id: "test".into(),
                document_id: "doc".into(),
                active_sheet_id: 1,
                revision: 2,
                dirty: false,
                can_undo: false,
                can_redo: false,
                units: "mm".into(),
                path: None,
            },
        }
    }
    fn prep(rev: u64, value: Option<f64>, phase: Option<&str>) -> Value {
        json!({"document_id":"doc","revision":rev,"governed":true,"value_mm":value,
            "provenance":{"kind":"manual"},"attempt":phase.map(|phase|json!({"id":"a","phase":phase,"connection_epoch":3,"position_known":false}))})
    }
    #[test]
    fn accepted_click_holds_priority_until_admission_resolves() {
        use lasercraft::device::{
            ConnectionSnapshot, ConnectionState, PendingOperation, ProfileMode,
        };
        use std::time::Duration;
        let mut ui = AutomaticDistanceUi::default();
        ui.observe_document("doc", 2);
        assert!(ui.accept_status(
            ui.generation,
            &reply(json!({"preparation":prep(1,None,None)}))
        ));
        let (generation, _) = ui.start_begin().unwrap();
        let mut connection = ConnectionSnapshot {
            configured: true,
            profile_mode: ProfileMode::Guest,
            state: ConnectionState::Connected,
            epoch: 3,
            attempt_id: None,
            connected_at_ms: None,
            last_error: None,
            pending_operation: Some(PendingOperation::HardwarePosition),
        };
        assert!(ui.holds_telemetry_priority());
        assert!(wait_for_passive_position(&connection, 3, Duration::ZERO));
        assert!(ui.start_begin().is_none());
        connection.pending_operation = None;
        assert!(!wait_for_passive_position(&connection, 3, Duration::ZERO));
        assert!(ui.holds_telemetry_priority()); // through the actual guarded admission
        assert!(ui.accept_action(
            generation,
            &reply(json!({"preparation":prep(1,None,Some("starting"))}))
        ));
        assert!(!ui.holds_telemetry_priority());
        connection.pending_operation = Some(PendingOperation::HardwarePosition);
        assert!(!wait_for_passive_position(&connection, 4, Duration::ZERO));
        assert!(!wait_for_passive_position(
            &connection,
            3,
            Duration::from_secs(9)
        ));
        connection.pending_operation = Some(PendingOperation::Upload);
        assert!(!wait_for_passive_position(&connection, 3, Duration::ZERO));
        // A passive runtime read is waited out too, not refused as busy.
        connection.pending_operation = Some(PendingOperation::Runtime);
        assert!(wait_for_passive_position(&connection, 3, Duration::ZERO));
    }

    #[test]
    fn timeout_feedback_identifies_failed_measurement_exchange() {
        for (stage, error, expected) in [
            ("return_absolute", "receive:Timeout", "return command"),
            ("verify_position", "receive:Timeout", "return position"),
            ("probe", "receive:Timeout", "probe did not reply"),
            ("status", "receive:heartbeat_timeout", "stopped responding"),
        ] {
            let mut ui = AutomaticDistanceUi::default();
            ui.observe_document("doc", 2);
            let mut preparation = prep(1, None, Some("failed"));
            preparation["attempt"]["error"] = json!("Timeout");
            preparation["attempt"]["diagnostics"] =
                json!({"exchanges":[{"stage":stage,"error":error}]});
            assert!(ui.accept_status(ui.generation, &reply(json!({"preparation":preparation}))));
            assert!(ui.failure_label().unwrap().contains(expected));
            assert!(!ui.ready(None));
        }
    }

    #[test]
    fn boundary_refusal_explains_recovery_without_replacing_distance() {
        let mut ui = AutomaticDistanceUi::default();
        ui.observe_document("doc", 2);
        let mut preparation = prep(1, Some(10.0), Some("failed"));
        preparation["attempt"]["error"] = json!("target_out_of_bed");
        preparation["attempt"]["position_known"] = json!(true);
        assert!(ui.accept_status(ui.generation, &reply(json!({"preparation":preparation}))));
        assert_eq!(ui.displayed_value(), "10");
        assert_eq!(
            ui.failure_label(),
            Some(
                "Move the head at least 16.5 mm from the left edge with the Move head arrows, then measure"
            )
        );
    }

    #[test]
    fn old_status_cannot_undo_begin_or_newer_external_preparation() {
        let mut ui = AutomaticDistanceUi::default();
        ui.observe_document("doc", 2);
        assert!(ui.accept_status(
            ui.generation,
            &reply(json!({"preparation":prep(1,Some(10.0),None)}))
        ));
        let old = ui.generation;
        let (begin, _) = ui.start_begin().unwrap();
        assert!(ui.accept_action(
            begin,
            &reply(json!({"preparation":prep(1,Some(10.0),Some("starting"))}))
        ));
        assert!(!ui.accept_status(old, &reply(json!({"preparation":prep(0,None,None)}))));
        assert_eq!(
            ui.current.as_ref().unwrap().attempt_phase.as_deref(),
            Some("starting")
        );
        assert!(ui.accept_status(
            ui.generation,
            &reply(json!({"preparation":prep(2,Some(12.0),Some("complete"))}))
        ));
        assert_eq!(ui.displayed_value(), "12");
        assert!(ui.needs_input_sync);
    }
    #[test]
    fn terminal_status_replaces_only_its_stale_measuring_editor_message() {
        let mut ui = AutomaticDistanceUi::default();
        ui.observe_document("doc", 2);
        assert!(ui.accept_status(
            ui.generation,
            &reply(json!({"preparation":prep(1,Some(10.0),Some("probing"))}))
        ));
        assert_eq!(ui.settled_editor_feedback("Measuring Distance…"), None);
        let mut complete = prep(2, Some(10.0), Some("complete"));
        complete["provenance"] =
            json!({"kind":"simulator_automatic","attempt_id":"a","owner_epoch":3});
        assert!(ui.accept_status(ui.generation, &reply(json!({"preparation":complete}))));
        assert_eq!(
            ui.settled_editor_feedback("Measuring Distance…").as_deref(),
            Some("Auto-measured Distance accepted")
        );
        assert_eq!(ui.settled_editor_feedback("Settings applied"), None);

        let mut failed = prep(3, Some(10.0), Some("failed"));
        failed["attempt"]["recovery_confirmed"] = json!(true);
        failed["attempt"]["error"] = json!("touch_failed");
        assert!(ui.accept_status(ui.generation, &reply(json!({"preparation":failed}))));
        assert_eq!(
            ui.settled_editor_feedback("Measuring Distance…").as_deref(),
            Some("Measurement failed; head recovery was confirmed")
        );

        let mut override_state = prep(4, Some(12.0), Some("failed"));
        override_state["attempt"]["error"] = json!("manual_override");
        assert!(ui.accept_status(ui.generation, &reply(json!({"preparation":override_state}))));
        assert_eq!(
            ui.settled_editor_feedback("Measuring Distance…").as_deref(),
            Some("Manual Distance replaced the measurement")
        );
        assert_eq!(ui.settled_editor_feedback("Manual Distance accepted"), None);
    }
    #[test]
    fn retained_complete_diagnostic_cannot_masquerade_as_current_auto_value_after_manual_override()
    {
        let mut ui = AutomaticDistanceUi::default();
        ui.observe_document("doc", 2);
        let mut automatic = prep(4, Some(10.0), Some("complete"));
        automatic["provenance"] =
            json!({"kind":"simulator_automatic","attempt_id":"a","owner_epoch":3});
        assert!(ui.accept_status(ui.generation, &reply(json!({"preparation":automatic}))));
        assert_eq!(
            ui.current.as_ref().unwrap().provenance_label(),
            "Auto-measured Distance"
        );
        assert_eq!(ui.message, "Auto-measured Distance accepted");
        let old_editor_message = ui.settled_editor_feedback("Measuring Distance…").unwrap();

        // The backend retains Complete as an attempt diagnostic while the
        // accepted value is now manual, even when the number stays 10 mm.
        let manual = prep(5, Some(10.0), Some("complete"));
        assert!(ui.accept_status(ui.generation, &reply(json!({"preparation":manual}))));
        assert_eq!(ui.current.as_ref().unwrap().value_mm, Some(10.0));
        assert_eq!(
            ui.current.as_ref().unwrap().attempt_phase.as_deref(),
            Some("complete")
        );
        assert_eq!(
            ui.current.as_ref().unwrap().provenance_label(),
            "Manual Distance"
        );
        assert_eq!(
            ui.message,
            "Distance changed in this session; review before Process"
        );
        assert_eq!(
            ui.settled_editor_feedback(&old_editor_message).as_deref(),
            Some("Distance changed in this session; review before Process")
        );
        assert_eq!(ui.settled_editor_feedback("Settings applied"), None);
    }
    #[test]
    fn manual_edits_serialize_and_invalid_draft_blocks_process() {
        let mut ui = AutomaticDistanceUi::default();
        ui.observe_document("doc", 2);
        ui.accept_status(
            ui.generation,
            &reply(json!({"preparation":prep(0,None,None)})),
        );
        ui.edit("1", Some(1.0));
        assert!(ui.settled_edit(ui.generation));
        let (first, rev, val) = ui.start_manual().unwrap();
        assert_eq!((rev, val), (0, 1.0));
        ui.edit("12", Some(12.0));
        assert!(!ui.ready(Some(12.0)));
        // The edit has advanced the generation: the previous action still owns
        // its accepted revision, while newer text stays queued for a serial write.
        assert!(ui.accept_action(first, &reply(prep(1, Some(1.0), None))));
        assert!(ui.settled_edit(ui.generation));
        let (_, rev, val) = ui.start_manual().unwrap();
        assert_eq!((rev, val), (1, 12.0));
    }
    #[test]
    fn invalid_final_draft_cancels_unsettled_valid_prefix() {
        let mut ui = AutomaticDistanceUi::default();
        ui.observe_document("doc", 2);
        ui.accept_status(
            ui.generation,
            &reply(json!({"preparation":prep(4,Some(12.0),None)})),
        );
        ui.draft = "12".into();
        ui.uncommitted = false;
        ui.edit("9", Some(9.0));
        let prefix = ui.generation;
        ui.edit("99", None);
        assert!(!ui.settled_edit(prefix));
        assert!(!ui.settled_edit(ui.generation));
        assert!(!ui.can_request_manual());
        assert_eq!(ui.current.as_ref().unwrap().value_mm, Some(12.0));
        assert!(!ui.ready(Some(99.0)));
    }
    #[test]
    fn same_number_external_origin_change_fences_process_and_replaces_draft() {
        let mut ui = AutomaticDistanceUi::default();
        ui.observe_document("doc", 2);
        let mut original = prep(4, Some(10.0), Some("complete"));
        original["provenance"] = json!({"kind":"simulator_automatic","attempt_id":"a"});
        ui.accept_status(ui.generation, &reply(json!({"preparation":original})));
        ui.draft = "10".into();
        ui.uncommitted = false;
        ui.needs_input_sync = false;
        let mut external = prep(5, Some(10.0), Some("failed"));
        external["attempt"]["error"] = json!("manual_override");
        assert!(ui.accept_status(ui.generation, &reply(json!({"preparation":external}))));
        assert!(ui.needs_input_sync);
        assert_eq!(
            ui.current.as_ref().unwrap().provenance_label(),
            "Manual Distance"
        );
    }
    #[test]
    fn artwork_revision_retains_completed_distance_but_retires_old_replies() {
        let mut ui = AutomaticDistanceUi::default();
        ui.observe_document("doc", 2);
        let mut complete = prep(3, Some(10.0), Some("complete"));
        complete["attempt"]["position_known"] = json!(true);
        complete["provenance"] =
            json!({"kind":"simulator_automatic", "attempt_id":"a", "owner_epoch":3});
        assert!(ui.accept_status(
            ui.generation,
            &reply(json!({"preparation":complete.clone()}))
        ));
        let old_generation = ui.generation;
        assert!(ui.observe_document("doc", 3));
        assert_eq!(ui.draft, "10");
        assert!(ui.current.as_ref().unwrap().accepted_automatic_complete());
        assert!(ui.status_uncertain);
        assert!(!ui.accept_status(old_generation, &reply(json!({"preparation":complete}))));
        ui.observe_document("next", 0);
        assert!(ui.current.is_none());
        assert!(ui.draft.is_empty());
    }

    #[test]
    fn document_replacement_rejects_late_action_and_status() {
        let mut ui = AutomaticDistanceUi::default();
        ui.observe_document("doc", 2);
        ui.accept_status(
            ui.generation,
            &reply(json!({"preparation":prep(0,None,None)})),
        );
        ui.edit("10", Some(10.0));
        assert!(ui.settled_edit(ui.generation));
        let (ticket, _, _) = ui.start_manual().unwrap();
        ui.observe_document("next", 0);
        assert!(!ui.accept_action(ticket, &reply(prep(1, Some(10.0), None))));
        assert!(!ui.accept_status(
            ticket,
            &reply(json!({"preparation":prep(1,Some(10.0),None)}))
        ));
        assert!(ui.current.is_none());
    }
    #[test]
    fn wrong_wire_id_or_epoch_does_not_replace_active_attempt() {
        let mut ui = AutomaticDistanceUi::default();
        ui.observe_document("doc", 2);
        let result = json!({"preparation":prep(0,None,Some("probing")),
            "wire":{"id":"other","connection_epoch":3}});
        assert!(ui.accept_status(ui.generation, &reply(result)));
        assert!(ui.current.is_none());
        let result = json!({"preparation":prep(0,None,Some("probing")),
            "wire":{"id":"a","connection_epoch":4}});
        assert!(ui.accept_status(ui.generation, &reply(result)));
        assert!(ui.current.is_none());
    }
    #[test]
    fn suffix_requires_ordinary_connected_device_context() {
        assert!(suffix_context_eligible(true, true));
        assert!(!suffix_context_eligible(false, true));
        assert!(!suffix_context_eligible(true, false));
    }
}
