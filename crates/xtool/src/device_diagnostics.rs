//! Opt-in, bounded device diagnostics. Never records credentials or arbitrary
//! wire payloads; the launcher captures stderr in an owner-only directory.
use serde_json::{Value, json};
use std::sync::{
    OnceLock,
    atomic::{AtomicU64, Ordering},
};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

pub fn event(kind: &str, detail: Value) {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    static START: OnceLock<Instant> = OnceLock::new();
    static COUNT: AtomicU64 = AtomicU64::new(0);
    if !*ENABLED
        .get_or_init(|| std::env::var_os("LASERCRAFT_DEVICE_TRACE").is_some_and(|v| v == "1"))
    {
        return;
    }
    let sequence = COUNT.fetch_add(1, Ordering::Relaxed);
    if sequence > 20_000 {
        return;
    }
    let elapsed = START.get_or_init(Instant::now).elapsed().as_micros();
    let record = if sequence == 20_000 {
        json!({"event":"trace_limit_reached","sequence":sequence})
    } else {
        json!({"event":kind,"sequence":sequence,"elapsed_us":elapsed,
            "unix_ms":SystemTime::now().duration_since(UNIX_EPOCH).ok().map(|d|d.as_millis()),
            "detail":detail})
    };
    eprintln!("LASERCRAFT_DEVICE_TRACE {record}");
}

fn summary(bytes: &[u8]) -> Value {
    let mut result = json!({"bytes":bytes.len()});
    if bytes.len() > 8192 {
        return result;
    }
    let Some(body) = bytes.get(10..) else {
        return result;
    };
    let Ok(value) = serde_json::from_slice::<Value>(body) else {
        return result;
    };
    // Strict allowlist: identity, credentials, project contents and arbitrary
    // response bodies are deliberately excluded.
    for key in ["method", "url", "type", "transactionId", "code"] {
        if let Some(v) = value
            .get(key)
            .filter(|v| v.is_number() || v.as_str().is_some_and(|s| s.len() <= 128))
        {
            result[key] = v.clone();
        }
    }
    for path in [
        "/params/type",
        "/data/action",
        "/data/module",
        "/data/type",
        "/data/info/x",
        "/data/info/y",
        "/data/X",
        "/data/Y",
        "/data/resetinterrupt",
        "/data/curMode/mode",
    ] {
        if let Some(v) = value.pointer(path).filter(|v| {
            v.is_number() || v.is_boolean() || v.as_str().is_some_and(|s| s.len() <= 64)
        }) {
            result[path] = v.clone();
        }
    }
    result
}

pub fn packet(direction: &str, bytes: &[u8]) {
    // Avoid parsing ordinary packets unless explicitly enabled.
    if std::env::var_os("LASERCRAFT_DEVICE_TRACE").is_some_and(|v| v == "1") {
        event(direction, summary(bytes));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn packet_summary_keeps_coordinates_and_correlation_but_not_secrets() {
        let value = json!({"method":"NOTIFY","url":"/laser_head/status","transactionId":70000,
            "credential":"secret","data":{"module":"LASER_HEAD","type":"MODE_CHANGE",
            "info":{"x":84.8,"y":-1.32,"token":"secret"},"serial":"secret"}});
        let mut frame = vec![0; 10];
        frame.extend(serde_json::to_vec(&value).unwrap());
        let got = summary(&frame);
        assert_eq!(got["/data/info/y"], -1.32);
        assert_eq!(got["transactionId"], 70000);
        assert!(!got.to_string().contains("secret"));
        assert_eq!(summary(&[0; 9]), json!({"bytes":9}));
        assert_eq!(summary(&[0; 8193]), json!({"bytes":8193}));
    }
}
