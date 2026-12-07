//! Fixed main-channel maintenance; never a command or machine-readiness gate.
use super::{MAX_BINARY_PAYLOAD, StageFailure};
use crate::upload_protocol;
use serde_json::json;
use std::time::{Duration, Instant};

pub(super) const ID: u64 = 65_510;
const INTERVAL: Duration = Duration::from_secs(3);
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(11);

pub(super) struct MainHeartbeat {
    next_due: Instant,
    response_deadline: Option<Instant>,
    pong_window: Instant,
    pongs: u16,
}
impl MainHeartbeat {
    pub(super) fn new(now: Instant) -> Self {
        Self {
            next_due: now + INTERVAL,
            response_deadline: None,
            pong_window: now,
            pongs: 0,
        }
    }
    pub(super) fn response_deadline(&self) -> Option<Instant> {
        self.response_deadline
    }
    pub(super) fn due(&self, now: Instant) -> bool {
        self.response_deadline.is_none() && now >= self.next_due
    }
    pub(super) fn check(&self, now: Instant) -> Result<(), StageFailure> {
        if self
            .response_deadline
            .is_some_and(|deadline| now >= deadline)
        {
            Err(StageFailure::Timeout)
        } else {
            Ok(())
        }
    }
    pub(super) fn sent(&mut self, now: Instant) {
        self.response_deadline = Some(now + RESPONSE_TIMEOUT);
    }
    pub(super) fn withdraw_unsubmitted(&mut self) {
        self.response_deadline = None;
    }
    pub(super) fn pong(&mut self, now: Instant) -> Result<(), StageFailure> {
        if now.duration_since(self.pong_window) >= Duration::from_secs(60) {
            self.pong_window = now;
            self.pongs = 0;
        }
        self.pongs += 1;
        if self.pongs > 1_024 {
            return Err(StageFailure::TooManyUnsolicitedMessages);
        }
        self.response_deadline = None;
        self.next_due = now + INTERVAL;
        Ok(())
    }
}

pub(super) fn encode(timestamp: u64) -> Result<Vec<u8>, StageFailure> {
    if timestamp > 9_007_199_254_740_991 {
        return Err(StageFailure::InvalidRequest);
    }
    let body = serde_json::to_vec(&json!({"type":"request","method":"GET","url":"/v1/user/ping","transactionId":ID,"params":{},"data":{},"timestamp":timestamp})).map_err(|_| StageFailure::InvalidRequest)?;
    upload_protocol::encode(4, &body).map_err(|_| StageFailure::InvalidRequest)
}

pub(super) fn is_pong(frame: &[u8]) -> bool {
    if frame.len() > MAX_BINARY_PAYLOAD || frame.get(5) != Some(&4) {
        return false;
    }
    let Ok(body) = upload_protocol::body(frame, 4) else {
        return false;
    };
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(body) else {
        return false;
    };
    value
        .as_object()
        .and_then(|o| o.get("transactionId"))
        .and_then(serde_json::Value::as_f64)
        == Some(ID as f64)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fixed_codec_and_native_id_only_recognition() {
        let frame = encode(123).unwrap();
        let value: serde_json::Value =
            serde_json::from_slice(upload_protocol::body(&frame, 4).unwrap()).unwrap();
        assert_eq!(
            value,
            json!({"type":"request","method":"GET","url":"/v1/user/ping","transactionId":65510,"params":{},"data":{},"timestamp":123})
        );
        assert!(
            is_pong(&frame),
            "native recognition intentionally does not require response type"
        );
        for value in [
            json!([]),
            json!({"transactionId":"65510"}),
            json!({"data":{"transactionId":65510}}),
            json!({"transactionId":3}),
        ] {
            assert!(!is_pong(
                &upload_protocol::encode(4, &serde_json::to_vec(&value).unwrap()).unwrap()
            ));
        }
        let mut bad = frame.clone();
        bad[6] ^= 1;
        assert!(!is_pong(&bad));
        let mut bad = frame.clone();
        bad.pop();
        assert!(!is_pong(&bad));
        assert!(!is_pong(
            &upload_protocol::encode(5, &serde_json::to_vec(&value).unwrap()).unwrap()
        ));
    }
    #[test]
    fn monotonic_schedule_no_retry_and_unsolicited_reset() {
        let now = Instant::now();
        let mut heartbeat = MainHeartbeat::new(now);
        assert!(!heartbeat.due(now + Duration::from_millis(2999)));
        assert!(heartbeat.due(now + INTERVAL));
        heartbeat.sent(now + INTERVAL);
        assert!(!heartbeat.due(now + Duration::from_secs(13)));
        assert!(heartbeat.check(now + Duration::from_millis(13999)).is_ok());
        assert_eq!(
            heartbeat.check(now + Duration::from_secs(14)),
            Err(StageFailure::Timeout)
        );
        heartbeat.pong(now + Duration::from_secs(14)).unwrap();
        assert!(!heartbeat.due(now + Duration::from_millis(16999)));
        assert!(heartbeat.due(now + Duration::from_secs(17)));
        heartbeat.pong(now + Duration::from_secs(16)).unwrap();
        assert!(!heartbeat.due(now + Duration::from_secs(17)));
    }
    #[test]
    fn repeated_pongs_remain_bounded() {
        let now = Instant::now();
        let mut heartbeat = MainHeartbeat::new(now);
        for _ in 0..1024 {
            heartbeat.pong(now).unwrap();
        }
        assert_eq!(
            heartbeat.pong(now),
            Err(StageFailure::TooManyUnsolicitedMessages)
        );
    }
}
