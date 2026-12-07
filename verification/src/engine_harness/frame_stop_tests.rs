//! Selected faults prove failure after Stop acknowledgement, not at configuration.
use super::{begin, finish, fixture, wait};
use lasercraft::{
    device::ConnectionState,
    upload::{FrameOutcome, FramePhase},
};
use serde_json::{Value, json};

fn stop_confirmation_fault(kind: &str) {
    let (harness, handle, output, owner) = fixture();
    handle.add_rectangle(10., 10., 20., 20.).unwrap();
    let epoch = handle.device_connection_snapshot().epoch;
    let attempt = begin(&handle);
    wait(&handle, "frame configured", || {
        handle
            .frame_status()
            .and_then(|s| s.progress)
            .is_some_and(|p| p.phase == FramePhase::ConfigurationAcknowledgedExecutionUnknown)
    });
    harness.operator(json!({"action":"start"})).unwrap();
    wait(&handle, "frame working", || {
        handle
            .frame_status()
            .and_then(|s| s.progress)
            .is_some_and(|p| p.phase == FramePhase::SimulatedWorking)
    });
    let armed = harness
        .operator(json!({"action":"request_fault","kind":kind,"route":"/v1/device/runtime-infos"}))
        .unwrap()["request_fault"]
        .clone();
    handle.stop_frame(attempt.attempt_id, epoch).unwrap();
    wait(&handle, "failed Stop confirmation retires", || {
        handle.device_connection_snapshot().state == ConnectionState::Disconnected
            && handle
                .device_connection_snapshot()
                .pending_operation
                .is_none()
    });
    let progress = handle.frame_status().unwrap().progress.unwrap();
    assert_eq!(progress.outcome, Some(FrameOutcome::RemoteOutcomeUnknown));
    assert!(!progress.execution_verified);
    assert!(progress.retired);
    assert!(handle.refresh_device_settings_connected(epoch).is_err());
    let events: Vec<Value> = std::fs::read_to_string(output.join("trace.jsonl"))
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let fired: Vec<_> = events
        .iter()
        .filter(|e| e["kind"] == "request_fault_fired")
        .collect();
    assert_eq!(fired.len(), 1);
    assert_eq!(fired[0]["activation"], armed["activation"]);
    assert_eq!(fired[0]["connection"], armed["connection"]);
    assert_eq!(fired[0]["generation"], armed["generation"]);
    assert_eq!(fired[0]["route"], "/v1/device/runtime-infos");
    assert_eq!(fired[0]["fault_kind"], kind);
    let firing = events
        .iter()
        .position(|e| e["kind"] == "request_fault_fired")
        .unwrap();
    assert!(
        events[..firing].iter().any(|e| e["kind"] == "request"
            && e["route"] == "/v1/processing/state"
            && e["status"] == "WORK_STOPED"
            && e["code"] == 0),
        "Stop must be acknowledged before selected readback fault: {events:?}"
    );
    finish(harness, &owner);
}
#[test]
fn stop_confirmation_close_is_unknown_and_retires_same_owner() {
    stop_confirmation_fault("disconnect");
}
#[test]
fn stop_confirmation_malformed_is_unknown_and_retires_same_owner() {
    stop_confirmation_fault("malformed");
}
