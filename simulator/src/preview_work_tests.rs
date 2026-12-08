use super::*;
use serde_json::json;
use std::{
    io::{BufRead, BufReader, Write},
    net::{Ipv4Addr, TcpListener},
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
}
fn page(id: u64, offset: u64, total: u64, next: Option<u64>) -> Value {
    json!({"ok":true,"playback":{"available":true,"id":id,"offset":offset,"total_segments":total,
        "segments":[{"literal":17}],"next_offset":next}})
}
struct Peer {
    port: u16,
    listener: TcpListener,
    seen: mpsc::Receiver<Value>,
    release: mpsc::Sender<()>,
    worker: thread::JoinHandle<Result<Value, String>>,
}
fn peer(reply: Value) -> Peer {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    let observer = listener.try_clone().unwrap();
    // A Windows copy doesn't keep the listener's non-blocking mode, and the
    // test's last accept must not wait for a client that never comes.
    observer.set_nonblocking(true).unwrap();
    let (seen_tx, seen) = mpsc::channel();
    let (release, gate) = mpsc::channel();
    let worker = thread::spawn(move || {
        let until = std::time::Instant::now() + Duration::from_secs(3);
        let mut stream = loop {
            match listener.accept() {
                Ok((s, _)) => {
                    // macOS and Windows hand out the listener's non-blocking mode.
                    s.set_nonblocking(false).unwrap();
                    break s;
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    if std::time::Instant::now() >= until {
                        return Err("no admitted client".into());
                    }
                    thread::sleep(Duration::from_millis(1));
                }
                Err(e) => return Err(e.to_string()),
            }
        };
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .map_err(|e| e.to_string())?;
        let mut line = String::new();
        BufReader::new(&mut stream)
            .read_line(&mut line)
            .map_err(|e| e.to_string())?;
        let request: Value = serde_json::from_str(&line).map_err(|e| e.to_string())?;
        seen_tx.send(request.clone()).map_err(|e| e.to_string())?;
        gate.recv_timeout(Duration::from_secs(5))
            .map_err(|e| e.to_string())?;
        writeln!(stream, "{reply}").map_err(|e| e.to_string())?;
        Ok(request)
    });
    Peer {
        port,
        listener: observer,
        seen,
        release,
        worker,
    }
}
fn drop_owner(
    rt: tokio::runtime::Runtime,
) -> (
    mpsc::Receiver<()>,
    mpsc::Receiver<()>,
    thread::JoinHandle<()>,
) {
    let (enter_tx, entered) = mpsc::channel();
    let (return_tx, returned) = mpsc::channel();
    let worker = thread::spawn(move || {
        enter_tx.send(()).unwrap();
        drop(rt); // Same runtime-owner destruction that precedes CLI worker.join.
        return_tx.send(()).unwrap();
    });
    (entered, returned, worker)
}
fn exact_request(value: &Value, id: u64) {
    assert_eq!(
        *value,
        json!({"action":"preview","id":id,"offset":0,"limit":1024})
    );
}

#[test]
fn runtime_owner_join_waits_held_actual_preview_client_after_ui_waiter_is_dropped() {
    let p = peer(page(7, 0, 1, None));
    let rt = runtime();
    let output = ClientOutput::new();
    let weak = Arc::downgrade(&output);
    let shutdown = Arc::new(AtomicBool::new(false));
    let task = spawn(rt.handle(), shutdown.clone(), p.port, 7, &output, |v| v);
    let seen = p.seen.recv_timeout(Duration::from_secs(3));
    output.close();
    drop(output);
    drop(task);
    shutdown.store(true, Ordering::Release);
    let (entered, returned, owner) = drop_owner(rt);
    let entered_result = entered.recv_timeout(Duration::from_secs(3));
    let early = returned.recv_timeout(Duration::from_millis(50));
    // Release and join every test owner before checking any observation.
    let released = p.release.send(());
    let peer_result = p.worker.join();
    let owner_result = owner.join();
    let terminal = returned.recv_timeout(Duration::from_secs(1));
    assert!(entered_result.is_ok());
    assert!(released.is_ok());
    assert!(
        early.is_err(),
        "runtime owner returned with actual client IO still held"
    );
    assert!(terminal.is_ok());
    owner_result.unwrap();
    exact_request(&seen.unwrap(), 7);
    exact_request(&peer_result.unwrap().unwrap(), 7);
    assert!(
        weak.upgrade().is_none(),
        "passive waiter must not retain result storage"
    );
    // A new runtime/client remains usable after the old owner has actually joined.
    let p = peer(page(8, 0, 1, None));
    let rt = runtime();
    let output = ClientOutput::new();
    let task = spawn(
        rt.handle(),
        Arc::new(AtomicBool::new(false)),
        p.port,
        8,
        &output,
        |v| v,
    );
    let seen = p.seen.recv_timeout(Duration::from_secs(3));
    let released = p.release.send(());
    let joined = rt.block_on(task);
    let peer_result = p.worker.join();
    drop(rt);
    released.unwrap();
    joined.unwrap();
    exact_request(&seen.unwrap(), 8);
    peer_result.unwrap().unwrap();
    assert_eq!(
        output.take().unwrap()["playback"]["segments"],
        json!([{"literal":17}])
    );
}

struct Payload(Arc<AtomicUsize>);
impl Drop for Payload {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}
#[test]
fn runtime_owner_join_waits_actual_client_body_tail_and_discards_closed_payload() {
    let p = peer(page(9, 0, 1, None));
    let rt = runtime();
    let output = ClientOutput::new();
    let drops = Arc::new(AtomicUsize::new(0));
    let body_drops = drops.clone();
    let (entered_tx, entered) = mpsc::channel();
    let (release, gate) = mpsc::channel();
    let task = spawn(
        rt.handle(),
        Arc::new(AtomicBool::new(false)),
        p.port,
        9,
        &output,
        move |_| {
            let payload = Payload(body_drops);
            entered_tx.send(()).unwrap();
            gate.recv_timeout(Duration::from_secs(5)).unwrap();
            payload
        },
    );
    let seen = p.seen.recv_timeout(Duration::from_secs(3));
    let server_release = p.release.send(());
    let body_entered = entered.recv_timeout(Duration::from_secs(3));
    output.close();
    drop(task);
    let (dropping, returned, owner) = drop_owner(rt);
    let dropping = dropping.recv_timeout(Duration::from_secs(3));
    let early = returned.recv_timeout(Duration::from_millis(50));
    let released = release.send(());
    let peer_result = p.worker.join();
    let owner_result = owner.join();
    let terminal = returned.recv_timeout(Duration::from_secs(1));
    server_release.unwrap();
    released.unwrap();
    peer_result.unwrap().unwrap();
    owner_result.unwrap();
    assert!(body_entered.is_ok() && dropping.is_ok());
    assert!(
        early.is_err(),
        "runtime owner returned before actual preview body tail"
    );
    assert!(terminal.is_ok());
    exact_request(&seen.unwrap(), 9);
    assert_eq!(drops.load(Ordering::SeqCst), 1);
    assert!(output.take().is_err());
}

#[test]
fn close_discards_already_published_payload_and_rejects_late_success() {
    let drops = Arc::new(AtomicUsize::new(0));
    let output = ClientOutput::new();
    output.publish(Ok(Payload(drops.clone())));
    assert_eq!(drops.load(Ordering::SeqCst), 0);
    output.close();
    assert_eq!(drops.load(Ordering::SeqCst), 1);
    output.publish(Ok(Payload(drops.clone())));
    assert_eq!(drops.load(Ordering::SeqCst), 2);
    assert!(output.take().is_err());
    output.close();
    assert_eq!(drops.load(Ordering::SeqCst), 2);
}

#[test]
fn closed_before_admission_sends_nothing_and_close_between_pages_stops_next_page() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let rt = runtime();
    let output = ClientOutput::new();
    let stop = Arc::new(AtomicBool::new(true));
    rt.block_on(spawn(
        rt.handle(),
        stop,
        listener.local_addr().unwrap().port(),
        1,
        &output,
        |v| v,
    ))
    .unwrap();
    assert_eq!(output.take().unwrap_err(), "Preview IO closed");
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    drop(rt);
    let p = peer(page(2, 0, 2, Some(1)));
    let rt = runtime();
    let output = ClientOutput::new();
    let stop = Arc::new(AtomicBool::new(false));
    let task = spawn(rt.handle(), stop.clone(), p.port, 2, &output, |v| v);
    let seen = p.seen.recv_timeout(Duration::from_secs(3));
    stop.store(true, Ordering::Release);
    let released = p.release.send(());
    let joined = rt.block_on(task);
    let peer_result = p.worker.join();
    drop(rt);
    released.unwrap();
    joined.unwrap();
    peer_result.unwrap().unwrap();
    exact_request(&seen.unwrap(), 2);
    assert_eq!(output.take().unwrap_err(), "Preview IO closed");
    assert_eq!(
        p.listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock,
        "no second page was sent"
    );
}

#[test]
fn malformed_reply_and_panicking_conversion_have_explicit_results_and_runtime_drains() {
    for panic in [false, true] {
        let p = peer(if panic {
            page(3, 0, 1, None)
        } else {
            json!({"ok":false})
        });
        let rt = runtime();
        let output = ClientOutput::new();
        let task = spawn(
            rt.handle(),
            Arc::new(AtomicBool::new(false)),
            p.port,
            3,
            &output,
            move |v| {
                assert!(!panic, "injected conversion panic");
                v
            },
        );
        let seen = p.seen.recv_timeout(Duration::from_secs(3));
        let released = p.release.send(());
        let result = rt.block_on(task);
        let peer_result = p.worker.join();
        drop(rt);
        released.unwrap();
        peer_result.unwrap().unwrap();
        exact_request(&seen.unwrap(), 3);
        if panic {
            assert!(result.unwrap_err().is_panic());
        } else {
            result.unwrap();
            assert!(output.take().is_err());
        }
    }
}
