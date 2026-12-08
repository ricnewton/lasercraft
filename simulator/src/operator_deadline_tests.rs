use super::*;
use std::{
    io::{BufRead, BufReader},
    net::TcpListener,
    sync::mpsc,
    thread,
    time::Instant,
};
#[test]
fn trickled_reply_cannot_restart_absolute_budget_and_next_call_recovers() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let (held_tx, held) = mpsc::channel();
    let (release, gate) = mpsc::channel();
    let server = thread::spawn(move || {
        let (mut socket, _) = accept_bounded(&listener);
        socket
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut line = String::new();
        BufReader::new(&socket).read_line(&mut line).unwrap();
        held_tx.send(line).unwrap();
        while gate.try_recv().is_err() {
            if socket.write_all(b" ").is_err() {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
    });
    let (done_tx, done) = mpsc::channel();
    let client = thread::spawn(move || {
        let result = request_until(
            port,
            serde_json::json!({"action":"query"}),
            Instant::now() + Duration::from_millis(100),
        );
        done_tx.send(result).unwrap();
    });
    let request_row = held.recv_timeout(Duration::from_secs(2));
    let terminal = done.recv_timeout(Duration::from_secs(1));
    let _ = release.send(());
    let server_join = server.join();
    let client_join = client.join();
    server_join.unwrap();
    client_join.unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&request_row.unwrap()).unwrap(),
        serde_json::json!({"action":"query"})
    );
    assert!(
        terminal
            .expect("trickle must terminate before peer release")
            .is_err()
    );
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = thread::spawn(move || {
        let (mut socket, _) = accept_bounded(&listener);
        let mut line = String::new();
        BufReader::new(&socket).read_line(&mut line).unwrap();
        socket.write_all(b"{\"ok\":true,\"literal\":91}\n").unwrap();
    });
    let result = request(port, serde_json::json!({"action":"query"}));
    let joined = server.join();
    joined.unwrap();
    assert_eq!(result.unwrap(), serde_json::json!({"ok":true,"literal":91}));
}
#[test]
fn already_expired_deadline_sends_no_request() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    assert!(
        request_until(
            listener.local_addr().unwrap().port(),
            serde_json::json!({"action":"query"}),
            Instant::now()
        )
        .is_err()
    );
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

fn accept_bounded(listener: &TcpListener) -> (std::net::TcpStream, std::net::SocketAddr) {
    listener.set_nonblocking(true).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    loop {
        match listener.accept() {
            Ok(value) => {
                // macOS and Windows hand out the listener's non-blocking mode.
                value.0.set_nonblocking(false).unwrap();
                return value;
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                assert!(
                    std::time::Instant::now() < deadline,
                    "missing fixture client"
                );
                thread::sleep(Duration::from_millis(1));
            }
            Err(error) => panic!("fixture accept: {error}"),
        }
    }
}
