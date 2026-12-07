//! Out-of-band operator client, separate from the vendor protocol.
use serde_json::Value;
use std::{
    io::{Read, Write},
    net::{Ipv4Addr, SocketAddrV4, TcpStream},
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

/// Fetch immutable geometry in bounded messages, rejecting mixed job revisions.
/// Query/log replies retain their existing small size limit.
pub fn preview(port: u16, id: u64) -> Result<Value, String> {
    preview_with_shutdown(port, id, &AtomicBool::new(false))
}

/// A page admitted before shutdown may finish; no subsequent page is admitted.
pub(crate) fn preview_with_shutdown(
    port: u16,
    id: u64,
    shutdown: &AtomicBool,
) -> Result<Value, String> {
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    let mut offset = 0;
    let mut segments = Vec::new();
    let mut result: Option<Value> = None;
    loop {
        if shutdown.load(Ordering::Acquire) {
            return Err("Preview IO closed".into());
        }
        if std::time::Instant::now() >= deadline {
            return Err("Toolpath geometry fetch timed out".into());
        }
        let reply = request_until(
            port,
            serde_json::json!({"action":"preview","id":id,"offset":offset,"limit":1024}),
            deadline.min(std::time::Instant::now() + Duration::from_secs(11)),
        )?;
        let page = &reply["playback"];
        let count = page["total_segments"]
            .as_u64()
            .ok_or("Missing toolpath size")?;
        let chunk = page["segments"].as_array().ok_or("Missing toolpath page")?;
        if reply["ok"] != true
            || page["available"] != true
            || page["id"] != id
            || page["offset"] != offset
            || count > crate::toolpath::MAX_BYTES as u64
            || chunk.len() > 1024
            || offset + chunk.len() as u64 > count
            || result
                .as_ref()
                .is_some_and(|first| first["playback"]["total_segments"] != count)
        {
            return Err("Toolpath changed or invalid geometry page".into());
        }
        offset += chunk.len() as u64;
        segments.extend(chunk.iter().cloned());
        if result.is_none() {
            result = Some(reply.clone());
        }
        if offset == count {
            if !page["next_offset"].is_null() {
                return Err("Invalid final toolpath page".into());
            }
            let mut result = result.ok_or("Missing toolpath")?;
            result["playback"]["segments"] = Value::Array(segments);
            result["playback"]["next_offset"] = Value::Null;
            return Ok(result);
        }
        if chunk.is_empty() || page["next_offset"] != offset {
            return Err("Toolpath page did not advance".into());
        }
    }
}
pub fn request(port: u16, command: Value) -> Result<Value, String> {
    request_until(
        port,
        command,
        std::time::Instant::now() + Duration::from_secs(11),
    )
}
fn remaining(deadline: std::time::Instant) -> Result<Duration, String> {
    deadline
        .checked_duration_since(std::time::Instant::now())
        .filter(|d| !d.is_zero())
        .ok_or_else(|| "Operator IO deadline expired".to_owned())
}
// Absolute stage budgets preserve 3s connect / 3s write / 5s read ceilings.
// Trickle progress cannot restart these budgets.
fn request_until(port: u16, command: Value, deadline: std::time::Instant) -> Result<Value, String> {
    let mut encoded = serde_json::to_vec(&command).map_err(|e| e.to_string())?;
    if encoded.len() > 8192 {
        return Err("Operator command exceeds 8192 bytes".into());
    }
    encoded.push(b'\n');
    let mut stream = TcpStream::connect_timeout(
        &SocketAddrV4::new(Ipv4Addr::LOCALHOST, port).into(),
        remaining(deadline)?.min(Duration::from_secs(3)),
    )
    .map_err(|e| e.to_string())?;
    let write_deadline = deadline.min(std::time::Instant::now() + Duration::from_secs(3));
    let mut written = 0;
    while written < encoded.len() {
        stream
            .set_write_timeout(Some(remaining(write_deadline)?))
            .map_err(|e| e.to_string())?;
        match stream.write(&encoded[written..]) {
            Ok(0) => return Err("Operator command write stopped".into()),
            Ok(n) => written += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.to_string()),
        }
    }
    let read_deadline = deadline.min(std::time::Instant::now() + Duration::from_secs(5));
    let mut data = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        stream
            .set_read_timeout(Some(remaining(read_deadline)?))
            .map_err(|e| e.to_string())?;
        let limit = chunk.len().min(1_048_577 - data.len());
        let count = match stream.read(&mut chunk[..limit]) {
            Ok(0) => return Err("Operator reply incomplete or too large".into()),
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.to_string()),
        };
        remaining(read_deadline)?;
        if let Some(end) = chunk[..count].iter().position(|b| *b == b'\n') {
            data.extend_from_slice(&chunk[..=end]);
            return if data.len() <= 1_048_576 {
                crate::wire::parse(&data)
            } else {
                Err("Operator reply incomplete or too large".into())
            };
        }
        data.extend_from_slice(&chunk[..count]);
        if data.len() >= 1_048_577 {
            return Err("Operator reply incomplete or too large".into());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::{
        io::{BufRead, BufReader},
        net::TcpListener,
    };

    fn page(id: u64, offset: u64, total: u64, segments: Value, next: Value) -> Value {
        json!({"ok":true,"playback":{"id":id,"available":true,"offset":offset,
            "total_segments":total,"segments":segments,"next_offset":next}})
    }

    fn fetch(pages: Vec<Value>) -> Result<Value, String> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            for page in pages {
                let until = std::time::Instant::now() + Duration::from_secs(3);
                let mut stream = loop {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            break {
                                stream.set_nonblocking(false).unwrap();
                                stream
                            };
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            assert!(std::time::Instant::now() < until, "missing page request");
                            std::thread::sleep(Duration::from_millis(1));
                        }
                        Err(e) => panic!("{e}"),
                    }
                };
                stream
                    .set_read_timeout(Some(Duration::from_secs(1)))
                    .unwrap();
                let mut request = String::new();
                BufReader::new(&stream).read_line(&mut request).unwrap();
                let request: Value = serde_json::from_str(&request).unwrap();
                assert_eq!(request["id"], 7);
                assert_eq!(request["limit"], 1024);
                writeln!(stream, "{page}").unwrap();
            }
        });
        let result = preview(port, 7);
        server.join().unwrap();
        result
    }

    #[test]
    fn geometry_pages_assemble_without_silently_accepting_mixed_or_incomplete_jobs() {
        let first = page(7, 0, 3, json!([{"to":[1,2]},{"to":[3,4]}]), json!(2));
        let last = page(7, 2, 3, json!([{"to":[5,6]}]), Value::Null);
        let complete = fetch(vec![first.clone(), last.clone()]).unwrap();
        assert_eq!(
            complete["playback"]["segments"].as_array().unwrap().len(),
            3
        );
        assert_eq!(complete["playback"]["segments"][2]["to"], json!([5, 6]));
        for invalid in [
            page(8, 2, 3, json!([{}]), Value::Null),
            page(7, 1, 3, json!([{}]), Value::Null),
            page(7, 2, 4, json!([{}]), Value::Null),
            page(7, 2, 3, json!([]), json!(2)),
            page(7, 2, 3, json!([{}]), json!(3)),
        ] {
            assert!(fetch(vec![first.clone(), invalid]).is_err());
        }
    }
}

#[cfg(test)]
#[path = "operator_deadline_tests.rs"]
mod deadline_tests;
