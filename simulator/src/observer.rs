//! Bounded independent diagnostics; private raw bytes and redacted UI projection.
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, VecDeque},
    fs::{File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    time::{Instant, SystemTime, UNIX_EPOCH},
};
const CAP: usize = 32 * 1024 * 1024;
pub struct Observer {
    trace: File,
    raw: Option<Box<dyn Write + Send>>,
    out: PathBuf,
    rows: VecDeque<Value>,
    seq: u64,
    frame_seq: u64,
    status_suppressed: u64,
    last_modelled_status: Option<(u64, String)>,
    bytes: usize,
    dropped: u64,
    recorded_frames: u64,
    last_recorded_sequence: u64,
    write_errors: u64,
    flush_errors: u64,
    serialization_errors: u64,
    cap_dropped_frames: u64,
    capture_failed: bool,
    summary_write_errors: u64,
    trace_io_errors: u64,
    post_finish_frames: u64,
    start: Instant,
    discovery_counts: BTreeMap<String, u64>,
    last_clock: u64,
    finished: bool,
}
fn text(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}
fn redact(v: &Value, depth: usize) -> Value {
    if depth > 8 {
        return json!("[depth limit]");
    }
    match v {
        Value::Object(o) => Value::Object(
            o.iter()
                .take(64)
                .map(|(k, v)| {
                    let n: String = k
                        .chars()
                        .filter(|c| c.is_alphanumeric())
                        .flat_map(char::to_lowercase)
                        .collect();
                    let secret = [
                        "password",
                        "secret",
                        "token",
                        "authorization",
                        "cookie",
                        "credential",
                    ]
                    .iter()
                    .any(|s| n.contains(s))
                        || [
                            "key",
                            "userkey",
                            "apikey",
                            "sessionkey",
                            "clientkey",
                            "accesskey",
                            "refreshkey",
                        ]
                        .contains(&n.as_str());
                    (
                        text(k, 80),
                        if secret {
                            json!("[redacted]")
                        } else {
                            redact(v, depth + 1)
                        },
                    )
                })
                .collect(),
        ),
        Value::Array(a) => Value::Array(a.iter().take(64).map(|v| redact(v, depth + 1)).collect()),
        Value::String(s) => json!(text(s, 512)),
        _ => v.clone(),
    }
}
impl Observer {
    pub fn new(out: &Path, record: bool) -> Result<Self, String> {
        let open = |n: &str| {
            OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(out.join(n))
                .map_err(|e| e.to_string())
        };
        Ok(Self {
            trace: open("trace.jsonl")?,
            raw: if record {
                Some(Box::new(open("wire.jsonl")?))
            } else {
                None
            },
            out: out.into(),
            rows: VecDeque::new(),
            seq: 0,
            frame_seq: 0,
            status_suppressed: 0,
            last_modelled_status: None,
            bytes: 0,
            dropped: 0,
            recorded_frames: 0,
            last_recorded_sequence: 0,
            write_errors: 0,
            flush_errors: 0,
            serialization_errors: 0,
            cap_dropped_frames: 0,
            capture_failed: false,
            summary_write_errors: 0,
            trace_io_errors: 0,
            post_finish_frames: 0,
            start: Instant::now(),
            discovery_counts: BTreeMap::new(),
            last_clock: 0,
            finished: false,
        })
    }
    pub fn event(&mut self, clock: u64, kind: &str, fields: Value) {
        if self.finished {
            return;
        }
        self.last_clock = clock;
        if matches!(
            kind,
            "discovery_response" | "discovery_refused" | "discovery_ignored_shape"
        ) {
            let count = self.discovery_counts.entry(kind.to_owned()).or_default();
            *count = count.saturating_add(1);
            let count = *count;
            if kind == "discovery_ignored_shape" {
                return;
            }
            if count > 128 {
                if count == 129 {
                    self.event(
                        clock,
                        "discovery_trace_limited",
                        json!({"category":kind,"limit":128}),
                    );
                }
                return;
            }
        }
        let mut v = fields.as_object().cloned().unwrap_or_default();
        v.insert("kind".into(), json!(kind));
        v.insert("clock_ms".into(), json!(clock));
        if let Ok(s) = serde_json::to_string(&v)
            && writeln!(self.trace, "{s}")
                .and_then(|()| self.trace.flush())
                .is_err()
        {
            self.trace_io_errors = self.trace_io_errors.saturating_add(1);
        }
    }
    pub fn log(&mut self, direction: &str, channel: &str, summary: &str, detail: &str) {
        self.seq = self.seq.saturating_add(1);
        let ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        self.rows.push_back(json!({"seq":self.seq,"time":ms.to_string(),"direction":direction,"channel":text(channel,80),"summary":text(summary,200),"detail":text(detail,2048)}));
        if self.rows.len() > 1000 {
            self.rows.pop_front();
        }
    }
    pub fn frame(
        &mut self,
        direction: &str,
        channel: &str,
        raw: &[u8],
        connection: u64,
        decoded: Option<&Value>,
    ) {
        if self.finished {
            self.post_finish_frames = self.post_finish_frames.saturating_add(1);
            return;
        }
        let hash = format!("{:x}", Sha256::digest(raw));
        let parsed = if decoded.is_none() {
            let data = if raw.starts_with(&[0xba, 0xbe]) && raw.len() >= 10 {
                &raw[10..]
            } else {
                raw
            };
            if data.len() <= 65536 {
                crate::wire::parse(data).ok()
            } else {
                None
            }
        } else {
            None
        };
        let obj = decoded.or(parsed.as_ref());
        let summary = if let Some(o) = obj {
            format!(
                "{} {} id={} · {} bytes",
                o["method"]
                    .as_str()
                    .or(o["type"].as_str())
                    .unwrap_or("JSON"),
                o["url"].as_str().unwrap_or(""),
                o.get("transactionId").unwrap_or(&Value::Null),
                raw.len()
            )
        } else {
            format!("{} bytes · SHA256 {}", raw.len(), &hash[..12])
        };
        let detail = obj
            .map(|o| redact(o, 0).to_string())
            .unwrap_or_else(|| format!("Binary prefix: {:02x?}", &raw[..raw.len().min(64)]));
        // Keep routine telemetry on the wire, without pushing real commands,
        // errors and lifecycle transitions out of the operator's readable log.
        let routine_status = direction == "simulator → client"
            && obj.is_some_and(|o| {
                if o["method"] == "NOTIFY"
                    && o["url"] == "/laser_head/status"
                    && o["data"]["module"] == "LASER_HEAD"
                    && o["data"]["type"] == "MODE_REPORT"
                {
                    return true;
                }
                if o["type"] == "event"
                    && o["url"] == "/simulator/modelled-status"
                    && let Some(status) = o["data"]["status"].as_str()
                {
                    let current = (connection, status.to_owned());
                    let repeated = self.last_modelled_status.as_ref() == Some(&current);
                    self.last_modelled_status = Some(current);
                    return repeated;
                }
                false
            });
        if routine_status {
            self.status_suppressed = self.status_suppressed.saturating_add(1);
        } else {
            self.log(direction, channel, &summary, &detail);
        }
        self.frame_seq = self.frame_seq.saturating_add(1);
        if let Some(file) = self.raw.as_mut() {
            let record = json!({"seq":self.frame_seq,"time":SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis().to_string(),"monotonic_ns":self.start.elapsed().as_nanos(),"direction":direction,"channel":channel,"connection":connection,"size":raw.len(),"sha256":hash,"payload_base64":STANDARD.encode(raw),"payload_type":"binary"});
            if self.capture_failed {
                self.dropped = self.dropped.saturating_add(1);
                return;
            }
            let mut line = match serde_json::to_vec(&record) {
                Ok(line) => line,
                Err(_) => {
                    self.serialization_errors = self.serialization_errors.saturating_add(1);
                    self.dropped = self.dropped.saturating_add(1);
                    self.capture_failed = true;
                    return;
                }
            };
            line.push(b'\n');
            if line.len() > CAP.saturating_sub(self.bytes) {
                self.dropped = self.dropped.saturating_add(1);
                self.cap_dropped_frames = self.cap_dropped_frames.saturating_add(1);
                return;
            }
            // A partial write can leave an incomplete line; a failed flush can
            // leave a full but unconfirmed line. Neither is a committed frame.
            // Stop further writes so errors cannot exceed the remaining budget
            // or accidentally turn a damaged suffix into apparently valid data.
            if file.write_all(&line).is_err() {
                self.write_errors = self.write_errors.saturating_add(1);
                self.dropped = self.dropped.saturating_add(1);
                self.capture_failed = true;
            } else if file.flush().is_err() {
                self.flush_errors = self.flush_errors.saturating_add(1);
                self.dropped = self.dropped.saturating_add(1);
                self.capture_failed = true;
            } else {
                self.bytes += line.len();
                self.recorded_frames = self.recorded_frames.saturating_add(1);
                self.last_recorded_sequence = self.frame_seq;
            }
        }
    }
    pub(crate) fn resource_storage(&self) -> crate::resource_diagnostics::Storage {
        let mut storage = crate::resource_diagnostics::Storage {
            rows: self.rows.len(),
            row_capacity: self.rows.capacity(),
            ..Default::default()
        };
        for row in &self.rows {
            storage.value(row);
        }
        storage
    }
    fn capture_status(&self) -> Value {
        json!({"recording_enabled":self.raw.is_some(),"finalized":self.finished,
            "post_finish_frames":self.post_finish_frames,"recorded_bytes":self.bytes,
            "attempted_frames":self.frame_seq,"recorded_frames":self.recorded_frames,
            "last_recorded_sequence":self.last_recorded_sequence,"dropped_frames":self.dropped,
            "write_errors":self.write_errors,"flush_errors":self.flush_errors,
            "serialization_errors":self.serialization_errors,"cap_dropped_frames":self.cap_dropped_frames,
            "capture_failed":self.capture_failed,"summary_write_errors":self.summary_write_errors,
            "trace_io_errors":self.trace_io_errors,"status_updates_hidden":self.status_suppressed,
            "budget_bytes":CAP,"format":"application WebSocket/UDP payloads, not TLS packet capture"})
    }
    pub fn query(&self, cursor: u64) -> Value {
        let first = self
            .rows
            .front()
            .and_then(|r| r["seq"].as_u64())
            .unwrap_or(self.seq.saturating_add(1));
        let entries: Vec<_> = self
            .rows
            .iter()
            .filter(|r| r["seq"].as_u64().unwrap_or(0) > cursor)
            .take(100)
            .cloned()
            .collect();
        let last = entries
            .last()
            .and_then(|r| r["seq"].as_u64())
            .unwrap_or(self.seq);
        json!({"ok":true,"entries":entries,"cursor":last,"dropped":first.saturating_sub(cursor.saturating_add(1)),"capture_dropped":self.dropped,"status_suppressed":self.status_suppressed,"capture":self.capture_status()})
    }
    pub fn finish(&mut self) {
        if self.finished {
            return;
        }
        self.event(
            self.last_clock,
            "discovery_summary",
            json!({"counts": self.discovery_counts}),
        );
        self.finished = true;
        if self.raw.is_some() {
            // A failing summary cannot reliably record its own failure on disk.
            // The live query exposes it; missing/truncated summaries are invalid.
            if std::fs::write(
                self.out.join("wire-summary.json"),
                self.capture_status().to_string(),
            )
            .is_err()
            {
                self.summary_write_errors = self.summary_write_errors.saturating_add(1);
            }
        }
    }
}
impl Drop for Observer {
    fn drop(&mut self) {
        self.finish();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn output(name: &str) -> PathBuf {
        let out = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../target")
            .join(format!(
                "observer-{name}-{}-{}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
        std::fs::create_dir_all(&out).unwrap();
        out
    }

    #[test]
    fn failed_final_wire_write_is_reported_in_summary() {
        let out = output("final-write-failure");
        let mut observer = Observer::new(&out, true).unwrap();
        observer.frame("client → simulator", "instruction", b"first", 1, None);
        // Read-only descriptor injects a real deterministic write failure; no
        // filesystem exhaustion, permissions race, physical or network device.
        observer.raw = Some(Box::new(File::open(out.join("wire.jsonl")).unwrap()));
        observer.frame(
            "client → simulator",
            "instruction",
            b"missing-final",
            1,
            None,
        );
        observer.finish();
        let summary: Value =
            serde_json::from_slice(&std::fs::read(out.join("wire-summary.json")).unwrap()).unwrap();
        let wire = std::fs::read(out.join("wire.jsonl")).unwrap();
        assert!(wire.ends_with(b"\n"));
        assert_eq!(
            wire.split(|b| *b == b'\n')
                .filter(|line| !line.is_empty())
                .count(),
            1
        );
        assert_eq!(summary["recorded_bytes"], wire.len());
        assert_eq!(
            summary["dropped_frames"], 1,
            "missing final record must invalidate capture"
        );
    }

    #[derive(Default)]
    struct SinkState {
        bytes: Vec<u8>,
        writes: usize,
        flushes: usize,
    }
    struct FaultSink {
        state: std::sync::Arc<std::sync::Mutex<SinkState>>,
        partial: bool,
    }
    impl Write for FaultSink {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            let mut state = self.state.lock().unwrap();
            state.writes += 1;
            if self.partial && state.writes > 1 {
                return Err(std::io::Error::other("injected write error after prefix"));
            }
            let n = if self.partial {
                bytes.len().min(7)
            } else {
                bytes.len()
            };
            state.bytes.extend_from_slice(&bytes[..n]);
            Ok(n)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            self.state.lock().unwrap().flushes += 1;
            Err(std::io::Error::other("injected flush failure"))
        }
    }
    #[test]
    fn partial_write_and_flush_failures_latch_without_retrying_or_exceeding_budget() {
        for partial in [true, false] {
            let out = output("injected-io");
            let mut observer = Observer::new(&out, true).unwrap();
            observer.frame("client → simulator", "instruction", b"committed", 1, None);
            let committed = observer.bytes;
            let state = std::sync::Arc::new(std::sync::Mutex::new(SinkState::default()));
            observer.raw = Some(Box::new(FaultSink {
                state: state.clone(),
                partial,
            }));
            observer.frame("client → simulator", "instruction", b"failed", 1, None);
            let size = state.lock().unwrap().bytes.len();
            for _ in 0..100 {
                observer.frame("client → simulator", "instruction", b"rejected", 1, None);
            }
            assert_eq!(
                state.lock().unwrap().bytes.len(),
                size,
                "failed stream was reused"
            );
            assert!(committed + size <= CAP);
            observer.finish();
            let summary: Value =
                serde_json::from_slice(&std::fs::read(out.join("wire-summary.json")).unwrap())
                    .unwrap();
            assert_eq!(summary["attempted_frames"], 102);
            assert_eq!(summary["recorded_frames"], 1);
            assert_eq!(summary["last_recorded_sequence"], 1);
            assert_eq!(summary["dropped_frames"], 101);
            assert_eq!(summary["recorded_bytes"], committed);
            assert_eq!(summary["write_errors"], u64::from(partial));
            assert_eq!(summary["flush_errors"], u64::from(!partial));
            assert_eq!(summary["capture_failed"], true);
            assert_eq!(summary["cap_dropped_frames"], 0);
            assert_eq!(state.lock().unwrap().writes, if partial { 2 } else { 1 });
            assert_eq!(state.lock().unwrap().flushes, usize::from(!partial));
        }
    }
    #[test]
    fn cap_refusal_is_distinct_from_io_failure() {
        let out = output("cap");
        let mut observer = Observer::new(&out, true).unwrap();
        // Exact remaining-cap boundary without allocating32MiB in this unit.
        observer.bytes = CAP - 1;
        observer.frame(
            "client → simulator",
            "instruction",
            b"does-not-fit",
            1,
            None,
        );
        let status = observer.query(0)["capture"].clone();
        assert_eq!(status["attempted_frames"], 1);
        assert_eq!(status["dropped_frames"], 1);
        assert_eq!(status["cap_dropped_frames"], 1);
        assert_eq!(status["capture_failed"], false);
        assert_eq!(status["write_errors"], 0);
        assert_eq!(status["recorded_frames"], 0);
        assert_eq!(std::fs::metadata(out.join("wire.jsonl")).unwrap().len(), 0);
    }
    #[test]
    fn summary_failure_is_observable_but_not_claimed_durable() {
        let out = output("summary-error");
        let mut observer = Observer::new(&out, true).unwrap();
        observer.frame("client → simulator", "instruction", b"ok", 1, None);
        std::fs::create_dir(out.join("wire-summary.json")).unwrap();
        observer.finish();
        observer.finish();
        assert_eq!(observer.query(0)["capture"]["summary_write_errors"], 1);
        assert!(!out.join("wire-summary.json").is_file());
    }
    #[test]
    fn finish_is_terminal_for_wire_and_trace_and_reports_rejected_frame_live() {
        let out = output("terminal");
        let mut observer = Observer::new(&out, true).unwrap();
        observer.frame("client → simulator", "instruction", b"ok", 1, None);
        observer.finish();
        let wire = std::fs::read(out.join("wire.jsonl")).unwrap();
        let summary = std::fs::read(out.join("wire-summary.json")).unwrap();
        let trace = std::fs::read(out.join("trace.jsonl")).unwrap();
        observer.frame("client → simulator", "instruction", b"too-late", 1, None);
        observer.event(2, "late-event", json!({}));
        observer.finish();
        assert_eq!(std::fs::read(out.join("wire.jsonl")).unwrap(), wire);
        assert_eq!(
            std::fs::read(out.join("wire-summary.json")).unwrap(),
            summary
        );
        assert_eq!(std::fs::read(out.join("trace.jsonl")).unwrap(), trace);
        let status = observer.query(0)["capture"].clone();
        assert_eq!(status["post_finish_frames"], 1);
        assert_eq!(status["attempted_frames"], 1);
        assert_eq!(status["recorded_frames"], 1);
        assert_eq!(status["finalized"], true);
    }
    #[test]
    fn trace_write_failure_is_separately_visible() {
        let out = output("trace-error");
        let mut observer = Observer::new(&out, true).unwrap();
        observer.trace = File::open(out.join("trace.jsonl")).unwrap();
        observer.event(1, "lost", json!({}));
        assert_eq!(observer.query(0)["capture"]["trace_io_errors"], 1);
        observer.finish();
        let summary: Value =
            serde_json::from_slice(&std::fs::read(out.join("wire-summary.json")).unwrap()).unwrap();
        assert_eq!(summary["trace_io_errors"], 2); // includes final discovery summary
        assert_eq!(summary["dropped_frames"], 0); // wire loss is distinct
    }

    #[test]
    fn routine_telemetry_is_hidden_but_wire_and_lifecycle_are_preserved() {
        let out = output("status");
        let mut observer = Observer::new(&out, true).unwrap();
        let status = json!({"method":"NOTIFY","url":"/laser_head/status",
            "data":{"module":"LASER_HEAD","type":"MODE_REPORT","info":{"x":2,"y":3}}});
        for _ in 0..1500 {
            observer.frame(
                "simulator → client",
                "instruction",
                b"status",
                1,
                Some(&status),
            );
        }
        let lifecycle = json!({"method":"REPORT","url":"/work/mode",
            "data":{"module":"STATUS_CONTROLLER","type":"WORK_FINISHED"}});
        observer.frame(
            "simulator → client",
            "instruction",
            b"finished",
            1,
            Some(&lifecycle),
        );
        // Marking points are NOT routine status and must remain visible.
        let point = json!({"method":"NOTIFY","url":"/laser_head/status",
            "data":{"module":"LASER_HEAD","type":"MODE_CHANGE"}});
        observer.frame(
            "simulator → client",
            "instruction",
            b"point",
            1,
            Some(&point),
        );
        let query = observer.query(0);
        assert_eq!(query["status_suppressed"], 1500);
        assert_eq!(query["entries"].as_array().unwrap().len(), 2);
        assert_eq!(query["dropped"], 0);
        drop(observer);
        let raw: Vec<Value> = std::fs::read_to_string(out.join("wire.jsonl"))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(raw.len(), 1502);
        assert_eq!(raw.last().unwrap()["seq"], 1502);
        assert_eq!(raw[0]["payload_base64"], STANDARD.encode(b"status"));
        let summary: Value =
            serde_json::from_slice(&std::fs::read(out.join("wire-summary.json")).unwrap()).unwrap();
        assert_eq!(summary["recording_enabled"], true);
        assert_eq!(summary["finalized"], true);
        assert_eq!(summary["capture_failed"], false);
        for key in [
            "attempted_frames",
            "recorded_frames",
            "last_recorded_sequence",
        ] {
            assert_eq!(summary[key], 1502, "{key}");
        }
        for key in [
            "dropped_frames",
            "write_errors",
            "flush_errors",
            "serialization_errors",
            "cap_dropped_frames",
            "summary_write_errors",
            "trace_io_errors",
            "post_finish_frames",
        ] {
            assert_eq!(summary[key], 0, "{key}");
        }
        assert_eq!(
            summary["recorded_bytes"],
            std::fs::metadata(out.join("wire.jsonl")).unwrap().len()
        );
        std::fs::remove_dir_all(out).unwrap();
    }

    #[test]
    fn diagnostic_mode_keeps_each_lifecycle_change_and_reconnect() {
        let out = output("diagnostic-status");
        let mut observer = Observer::new(&out, false).unwrap();
        for status in ["IDLE", "WORK_STARTED", "WORK_PAUSED", "WORK_FINISHED"] {
            for _ in 0..10 {
                observer.frame("simulator → client", "instruction", b"status", 1,
                    Some(&json!({"type":"event","url":"/simulator/modelled-status","data":{"status":status}})));
            }
        }
        observer.frame("simulator → client", "instruction", b"status", 2,
            Some(&json!({"type":"event","url":"/simulator/modelled-status","data":{"status":"WORK_FINISHED"}})));
        let query = observer.query(0);
        assert_eq!(query["entries"].as_array().unwrap().len(), 5);
        assert_eq!(query["status_suppressed"], 36);
        drop(observer);
        std::fs::remove_dir_all(out).unwrap();
    }

    #[test]
    fn maximum_cursor_does_not_overflow_or_report_dropped_rows() {
        let out = output("cursor");
        let mut observer = Observer::new(&out, false).unwrap();
        let empty = observer.query(u64::MAX);
        assert_eq!(empty["dropped"], 0);
        assert_eq!(empty["entries"], json!([]));
        observer.log("client → simulator", "test", "row", "detail");
        let populated = observer.query(u64::MAX);
        assert_eq!(populated["dropped"], 0);
        assert_eq!(populated["entries"], json!([]));
        drop(observer);
        std::fs::remove_dir_all(out).unwrap();
    }

    #[test]
    fn discovery_categories_have_independent_budgets_and_complete_summary() {
        let out = output("discovery");
        let mut observer = Observer::new(&out, false).unwrap();
        for _ in 0..134 {
            observer.event(1, "discovery_refused", json!({"reason":"padding"}));
            observer.event(1, "discovery_response", json!({"request_id":42}));
            observer.event(1, "discovery_ignored_shape", json!({}));
        }
        observer.finish();
        observer.finish();
        drop(observer);
        let trace: Vec<Value> = std::fs::read_to_string(out.join("trace.jsonl"))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        for kind in ["discovery_refused", "discovery_response"] {
            assert_eq!(trace.iter().filter(|v| v["kind"] == kind).count(), 128);
            assert_eq!(
                trace
                    .iter()
                    .filter(|v| v["kind"] == "discovery_trace_limited" && v["category"] == kind)
                    .count(),
                1
            );
        }
        assert!(!trace.iter().any(|v| v["kind"] == "discovery_ignored_shape"));
        let summaries: Vec<_> = trace
            .iter()
            .filter(|v| v["kind"] == "discovery_summary")
            .collect();
        assert_eq!(summaries.len(), 1);
        for kind in [
            "discovery_refused",
            "discovery_response",
            "discovery_ignored_shape",
        ] {
            assert_eq!(summaries[0]["counts"][kind], 134);
        }
        std::fs::remove_dir_all(out).unwrap();
    }
}
