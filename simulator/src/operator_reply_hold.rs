//! Private, opt-in reply-boundary fixture. Effects still pass through the independent model.
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::VecDeque, sync::Mutex, time::Duration};
use tokio::{sync::Notify, time::Instant};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Token {
    activation: u64,
    request: u64,
}
struct Slot {
    action: &'static str,
    token: Option<Token>,
    phase: &'static str,
    error: bool,
}
struct State {
    activation: u64,
    next_request: u64,
    next_receipt: u64,
    deadline: Option<Instant>,
    slots: Vec<Slot>,
    receipts: VecDeque<Value>,
    closed: bool,
}
pub(crate) struct ReplyHold {
    enabled: bool,
    started: Instant,
    state: Mutex<State>,
    wake: Notify,
    emit: Box<dyn Fn(Value) + Send + Sync>,
}
impl ReplyHold {
    pub(crate) fn new(enabled: bool, emit: impl Fn(Value) + Send + Sync + 'static) -> Self {
        Self {
            enabled,
            started: Instant::now(),
            state: Mutex::new(State {
                activation: 0,
                next_request: 0,
                next_receipt: 0,
                deadline: None,
                slots: Vec::new(),
                receipts: VecDeque::new(),
                closed: false,
            }),
            wake: Notify::new(),
            emit: Box::new(emit),
        }
    }
    fn receipt(&self, s: &mut State, phase: &str, action: &str, token: Option<Token>) {
        let row = json!({"activation":s.activation,"request_id":token.map(|t|t.request),"action":action,"phase":phase});
        self.record(s, row);
    }
    fn record(&self, s: &mut State, mut row: Value) {
        s.next_receipt += 1;
        row["sequence"] = json!(s.next_receipt);
        row["elapsed_ms"] = json!(self.started.elapsed().as_millis() as u64);
        if s.receipts.len() == 256 {
            s.receipts.pop_front();
        }
        s.receipts.push_back(row.clone());
        (self.emit)(row);
    }
    fn discard(&self, s: &mut State, reason: &str) {
        for i in 0..s.slots.len() {
            if matches!(s.slots[i].phase, "armed" | "received" | "held" | "released") {
                s.slots[i].phase = "discarded";
                self.receipt(s, reason, s.slots[i].action, s.slots[i].token);
            }
        }
        self.wake.notify_waiters();
    }
    fn expire(&self, s: &mut State) {
        if s.deadline.is_some_and(|d| Instant::now() >= d) {
            self.discard(s, "expired");
        }
    }
    pub(crate) fn control(&self, c: &Value) -> Result<Value, String> {
        if !self.enabled {
            return Err("Operator reply fixture disabled".into());
        }
        let mut s = self.state.lock().map_err(|_| "Operator fixture poisoned")?;
        self.expire(&mut s);
        match c["action"].as_str() {
            Some("operator_reply_arm") => {
                if s.closed
                    || s.slots
                        .iter()
                        .any(|x| matches!(x.phase, "armed" | "received" | "held" | "released"))
                {
                    return Err("Operator fixture closed or active".into());
                }
                let ms = c["deadline_ms"]
                    .as_u64()
                    .filter(|n| (1..=4000).contains(n))
                    .ok_or("Expected deadline_ms in 1..=4000")?;
                let actions: &[&'static str] = match c.get("target").and_then(Value::as_str) {
                    None if c.get("target").is_none() => &["pause", "stop"],
                    Some("preview_final") => &["preview"],
                    _ => return Err("Expected absent target or preview_final".into()),
                };
                s.activation = s.activation.checked_add(1).ok_or("Activation exhausted")?;
                s.deadline = Some(Instant::now() + Duration::from_millis(ms));
                s.slots = actions
                    .iter()
                    .copied()
                    .map(|action| Slot {
                        action,
                        token: None,
                        phase: "armed",
                        error: false,
                    })
                    .collect();
                for action in actions {
                    self.receipt(&mut s, "armed", action, None);
                }
            }
            Some("operator_reply_release") => {
                let activation = c["activation"].as_u64().ok_or("Missing activation")?;
                let request = c["request_id"].as_u64().ok_or("Missing request_id")?;
                if activation != s.activation {
                    return Err("Stale operator activation".into());
                }
                let i = s
                    .slots
                    .iter()
                    .position(|x| {
                        x.token
                            == Some(Token {
                                activation,
                                request,
                            })
                            && x.phase == "held"
                    })
                    .ok_or("No exact held reply")?;
                let error = match c["outcome"].as_str() {
                    Some("original") => false,
                    Some("error") => true,
                    _ => return Err("Expected original or error outcome".into()),
                };
                s.slots[i].error = error;
                s.slots[i].phase = "released";
                let action = s.slots[i].action;
                let token = s.slots[i].token;
                self.receipt(
                    &mut s,
                    if error { "released_error" } else { "released" },
                    action,
                    token,
                );
                self.wake.notify_waiters();
            }
            Some("operator_reply_reset") => {
                self.discard(&mut s, "reset_discarded");
            }
            Some("operator_reply_query") => {}
            _ => return Err("Unknown operator fixture control".into()),
        }
        Ok(
            json!({"ok":true,"activation":s.activation,"closed":s.closed,"slots":s.slots.iter().map(|x|json!({"action":x.action,"request_id":x.token.map(|t|t.request),"phase":x.phase})).collect::<Vec<_>>(),"receipts":s.receipts}),
        )
    }
    pub(crate) fn received(&self, action: &str, raw: &[u8]) -> Result<Option<Token>, String> {
        if !self.enabled || !matches!(action, "pause" | "stop" | "start" | "resume") {
            return Ok(None);
        }
        let mut s = self.state.lock().map_err(|_| "Operator fixture poisoned")?;
        self.expire(&mut s);
        s.next_request = s
            .next_request
            .checked_add(1)
            .ok_or("Request IDs exhausted")?;
        let token = Token {
            activation: s.activation,
            request: s.next_request,
        };
        self.record(&mut s, json!({"phase":"received", "activation":token.activation, "request_id":token.request, "action":action, "wire_base64":STANDARD.encode(raw), "wire_sha256":format!("{:x}",Sha256::digest(raw)), "wire_bytes":raw.len()}));
        if s.closed {
            return Err("Operator fixture closed".into());
        }
        if let Some(x) = s
            .slots
            .iter_mut()
            .find(|x| x.action == action && x.phase == "armed")
        {
            x.token = Some(token);
            x.phase = "received";
            Ok(Some(token))
        } else {
            Ok(None)
        }
    }
    /// Capture only a successful final immutable page, after independent model
    /// validation. Non-final reads and failed/stale requests cannot consume the slot.
    pub(crate) fn preview_snapshot(
        &self,
        command: &Value,
        raw: &[u8],
        response: &Value,
    ) -> Result<Option<Token>, String> {
        if !self.enabled {
            return Ok(None);
        }
        let mut s = self.state.lock().map_err(|_| "Operator fixture poisoned")?;
        self.expire(&mut s);
        let Some(index) = s
            .slots
            .iter()
            .position(|x| x.action == "preview" && x.phase == "armed")
        else {
            return Ok(None);
        };
        if s.closed {
            return Err("Operator fixture closed".into());
        }
        let page = &response["playback"];
        let Some(id) = page["id"].as_u64() else {
            return Ok(None);
        };
        let Some(offset) = page["offset"].as_u64() else {
            return Ok(None);
        };
        let Some(total) = page["total_segments"].as_u64() else {
            return Ok(None);
        };
        let Some(segments) = page["segments"].as_array() else {
            return Ok(None);
        };
        if command["action"] != "preview"
            || command["id"] != id
            || command["offset"] != offset
            || response["ok"] != true
            || page["available"] != true
            || total == 0
            || segments.is_empty()
            || segments.len() > 1024
            || offset.checked_add(segments.len() as u64) != Some(total)
            || !page["next_offset"].is_null()
        {
            return Ok(None);
        }
        s.next_request = s
            .next_request
            .checked_add(1)
            .ok_or("Request IDs exhausted")?;
        let token = Token {
            activation: s.activation,
            request: s.next_request,
        };
        s.slots[index].token = Some(token);
        s.slots[index].phase = "received";
        let body = serde_json::to_vec(response).map_err(|e| e.to_string())?;
        self.record(&mut s,json!({"phase":"received","activation":token.activation,"request_id":token.request,"action":"preview","preview_id":id,"offset":offset,"total_segments":total,"wire_base64":STANDARD.encode(raw),"wire_sha256":format!("{:x}",Sha256::digest(raw)),"wire_bytes":raw.len(),"response_sha256":format!("{:x}",Sha256::digest(&body)),"response_bytes":body.len()}));
        Ok(Some(token))
    }
    pub(crate) async fn applied(&self, token: Token, success: bool) -> Result<(), String> {
        let deadline = {
            let mut s = self.state.lock().map_err(|_| "Operator fixture poisoned")?;
            self.expire(&mut s);
            let Some(i) = s
                .slots
                .iter()
                .position(|x| x.token == Some(token) && x.phase == "received")
            else {
                return Err("Operator reply discarded before hold".into());
            };
            let action = s.slots[i].action;
            self.receipt(
                &mut s,
                if success { "applied" } else { "action_error" },
                action,
                Some(token),
            );
            if !success {
                s.slots[i].phase = "error";
                return Ok(());
            }
            s.slots[i].phase = "held";
            self.receipt(&mut s, "held", action, Some(token));
            s.deadline.ok_or("Missing fixture deadline")?
        };
        loop {
            let notified = self.wake.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            {
                let mut s = self.state.lock().map_err(|_| "Operator fixture poisoned")?;
                self.expire(&mut s);
                let index = s
                    .slots
                    .iter()
                    .position(|x| x.token == Some(token))
                    .ok_or("Operator activation replaced")?;
                match s.slots[index].phase {
                    "released" => {
                        let error = s.slots[index].error;
                        let action = s.slots[index].action;
                        s.slots[index].phase = "reply_ready";
                        self.receipt(&mut s, "reply_ready", action, Some(token));
                        return if error {
                            Err("Injected operator reply failure".into())
                        } else {
                            Ok(())
                        };
                    }
                    "held" => {}
                    _ => return Err("Operator reply discarded or expired".into()),
                }
            }
            tokio::select! { _=&mut notified=>{}, _=tokio::time::sleep_until(deadline)=>{} }
        }
    }
    pub(crate) fn reset(&self) {
        if let Ok(mut s) = self.state.lock() {
            self.discard(&mut s, "model_reset_discarded");
        }
    }
    pub(crate) fn close(&self) {
        if let Ok(mut s) = self.state.lock() {
            s.closed = true;
            self.discard(&mut s, "shutdown_discarded");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    fn fixture() -> Arc<ReplyHold> {
        Arc::new(ReplyHold::new(true, |_| {}))
    }
    fn arm(h: &ReplyHold) -> u64 {
        h.control(&json!({"action":"operator_reply_arm","deadline_ms":4000}))
            .unwrap()["activation"]
            .as_u64()
            .unwrap()
    }
    async fn held(
        h: &Arc<ReplyHold>,
        action: &str,
    ) -> (Token, tokio::task::JoinHandle<Result<(), String>>) {
        let raw = format!("{{\"action\":\"{action}\"}}\n");
        let token = h.received(action, raw.as_bytes()).unwrap().unwrap();
        let work = h.clone();
        let task = tokio::spawn(async move { work.applied(token, true).await });
        // Cooperative barrier: exact held transition, not a wall-time sleep.
        for _ in 0..100 {
            if h.state
                .lock()
                .unwrap()
                .slots
                .iter()
                .any(|x| x.token == Some(token) && x.phase == "held")
            {
                return (token, task);
            }
            tokio::task::yield_now().await;
        }
        task.abort();
        let _ = task.await;
        panic!("hold task did not enter held phase");
    }
    fn release(h: &ReplyHold, t: Token, outcome: &str) -> Result<Value, String> {
        h.control(&json!({"action":"operator_reply_release","activation":t.activation,"request_id":t.request,"outcome":outcome}))
    }
    #[test]
    fn disabled_and_invalid_controls_never_arm() {
        let h = ReplyHold::new(false, |_| panic!("disabled fixture emitted"));
        assert!(
            h.control(&json!({"action":"operator_reply_arm","deadline_ms":1}))
                .is_err()
        );
        assert_eq!(h.received("pause", b"x").unwrap(), None);
        let h = fixture();
        for ms in [0, 4001, u64::MAX] {
            assert!(
                h.control(&json!({"action":"operator_reply_arm","deadline_ms":ms}))
                    .is_err()
            );
        }
        assert_eq!(h.received("query", b"x").unwrap(), None);
        assert_eq!(
            h.received("start", b"{\"action\":\"start\"}\n").unwrap(),
            None
        );
        assert_eq!(
            h.received("resume", b"{\"action\":\"resume\"}\n").unwrap(),
            None
        );
        assert_eq!(h.state.lock().unwrap().receipts.len(), 2);
    }
    #[tokio::test(start_paused = true)]
    async fn two_exact_after_effect_holds_release_and_error_with_wire_receipts() {
        let h = fixture();
        arm(&h);
        let (p, pt) = held(&h, "pause").await;
        let (s, st) = held(&h, "stop").await;
        assert!(
            h.received("stop", b"{\"action\":\"stop\"}\n")
                .unwrap()
                .is_none()
        );
        assert!(
            h.control(&json!({"action":"operator_reply_arm","deadline_ms":1}))
                .is_err()
        );
        release(&h, s, "original").unwrap();
        assert_eq!(st.await.unwrap(), Ok(()));
        assert!(!pt.is_finished());
        release(&h, p, "error").unwrap();
        assert!(
            h.control(&json!({"action":"operator_reply_arm","deadline_ms":1}))
                .is_err()
        );
        assert_eq!(
            pt.await.unwrap(),
            Err("Injected operator reply failure".into())
        );
        assert!(release(&h, p, "original").is_err());
        let state = h.state.lock().unwrap();
        assert_eq!(state.slots.len(), 2);
        let rows: Vec<_> = state
            .receipts
            .iter()
            .filter(|r| r["request_id"] == p.request)
            .collect();
        assert_eq!(
            rows.iter()
                .map(|r| r["phase"].as_str().unwrap())
                .collect::<Vec<_>>(),
            [
                "received",
                "applied",
                "held",
                "released_error",
                "reply_ready"
            ]
        );
        let raw = STANDARD
            .decode(rows[0]["wire_base64"].as_str().unwrap())
            .unwrap();
        assert_eq!(raw, b"{\"action\":\"pause\"}\n");
        assert_eq!(
            rows[0]["wire_sha256"],
            format!("{:x}", Sha256::digest(&raw))
        );
    }
    #[tokio::test(start_paused = true)]
    async fn expiry_reset_shutdown_discard_and_stale_release_cannot_touch_new_activation() {
        let h = fixture();
        arm(&h);
        let (old, task) = held(&h, "pause").await;
        tokio::time::advance(Duration::from_millis(4000)).await;
        assert!(task.await.unwrap().is_err());
        assert!(release(&h, old, "original").is_err());
        let next = arm(&h);
        assert!(next > old.activation);
        let (new, task) = held(&h, "pause").await;
        assert!(release(&h, old, "original").is_err());
        assert!(!task.is_finished());
        h.reset();
        assert!(task.await.unwrap().is_err());
        arm(&h);
        let (_, task) = held(&h, "stop").await;
        h.close();
        assert!(task.await.unwrap().is_err());
        assert!(release(&h, new, "original").is_err());
        assert!(
            h.control(&json!({"action":"operator_reply_arm","deadline_ms":1}))
                .is_err()
        );
    }
    #[tokio::test(start_paused = true)]
    async fn action_failure_never_becomes_held_and_received_history_is_bounded() {
        let h = fixture();
        arm(&h);
        let t = h.received("pause", b"pause").unwrap().unwrap();
        assert!(h.applied(t, false).await.is_ok());
        assert!(release(&h, t, "original").is_err());
        for _ in 0..300 {
            h.received("pause", b"pause").unwrap();
        }
        let s = h.state.lock().unwrap();
        assert_eq!(s.receipts.len(), 256);
        assert!(s.receipts.front().unwrap()["sequence"].as_u64().unwrap() > 1);
        assert_eq!(s.slots.len(), 2);
    }
}
