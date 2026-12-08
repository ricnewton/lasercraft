use super::*;
use std::{
    io::{BufRead, BufReader, Write},
    net::{Ipv4Addr, TcpListener},
    sync::mpsc,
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
#[test]
fn held_command_query_and_log_are_owned_and_closed_results_cannot_publish() {
    for mode in 0..3 {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let observer = listener.try_clone().unwrap();
        observer.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let (seen_tx, seen) = mpsc::channel();
        let (release, gate) = mpsc::channel();
        let server = thread::spawn(move || -> Result<Vec<Value>, String> {
            let mut rows = Vec::new();
            for index in 0..(if mode == 2 { 2 } else { 1 }) {
                let until = std::time::Instant::now() + Duration::from_secs(3);
                let (mut socket, _) = loop {
                    match listener.accept() {
                        Ok(v) => break v,
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            if std::time::Instant::now() >= until {
                                return Err("missing request".into());
                            }
                            thread::sleep(Duration::from_millis(1));
                        }
                        Err(e) => return Err(e.to_string()),
                    }
                };
                socket
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let mut line = String::new();
                BufReader::new(&socket)
                    .read_line(&mut line)
                    .map_err(|e| e.to_string())?;
                rows.push(serde_json::from_str(&line).map_err(|e| e.to_string())?);
                if mode != 2 || index == 1 {
                    seen_tx.send(()).unwrap();
                    gate.recv_timeout(Duration::from_secs(5))
                        .map_err(|e| e.to_string())?;
                }
                writeln!(socket, "{{\"ok\":true,\"literal\":42}}").map_err(|e| e.to_string())?;
            }
            Ok(rows)
        });
        let rt = runtime();
        let stop = Arc::new(AtomicBool::new(false));
        let command_output = ClientOutput::new();
        let poll_output = ClientOutput::new();
        let task = if mode == 0 {
            command(
                rt.handle(),
                stop.clone(),
                port,
                json!({"action":"pause"}),
                &command_output,
            )
        } else {
            poll(rt.handle(), stop.clone(), port, 17, true, &poll_output)
        };
        let held = seen.recv_timeout(Duration::from_secs(3));
        stop.store(true, Ordering::Release);
        command_output.close();
        poll_output.close();
        drop(task);
        let (enter_tx, entered) = mpsc::channel();
        let (done_tx, done) = mpsc::channel();
        let owner = thread::spawn(move || {
            enter_tx.send(()).unwrap();
            drop(rt);
            done_tx.send(()).unwrap();
        });
        let entered = entered.recv_timeout(Duration::from_secs(3));
        let early = done.recv_timeout(Duration::from_millis(50));
        let released = release.send(());
        let rows = server.join();
        let joined = owner.join();
        let terminal = done.recv_timeout(Duration::from_secs(1));
        released.unwrap();
        joined.unwrap();
        let rows = rows.unwrap().unwrap();
        assert!(held.is_ok() && entered.is_ok());
        assert!(early.is_err(), "owner returned before held IO finished");
        assert!(terminal.is_ok());
        assert!(command_output.take().is_err() && poll_output.take().is_err());
        let expected = match mode {
            0 => vec![json!({"action":"pause"})],
            1 => vec![json!({"action":"query"})],
            _ => vec![
                json!({"action":"query"}),
                json!({"action":"log","cursor":17}),
            ],
        };
        assert_eq!(rows, expected);
        assert_eq!(
            observer.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock,
            "no next stage after close"
        );
    }
}
#[test]
fn closed_command_and_poll_refuse_before_wire_and_new_owner_can_query() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    let rt = runtime();
    let stop = Arc::new(AtomicBool::new(true));
    let output = ClientOutput::new();
    rt.block_on(command(
        rt.handle(),
        stop.clone(),
        port,
        json!({"action":"stop"}),
        &output,
    ))
    .unwrap();
    assert_eq!(output.take().unwrap_err(), "Operator IO closed");
    let output = ClientOutput::new();
    rt.block_on(poll(rt.handle(), stop, port, 0, true, &output))
        .unwrap();
    let result = output.take().unwrap();
    assert_eq!(result.0.unwrap_err(), "Operator IO closed");
    assert_eq!(result.1.unwrap().unwrap_err(), "Operator IO closed");
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    drop(rt);
    listener.set_nonblocking(true).unwrap();
    let server = thread::spawn(move || {
        let (mut socket, _) = accept_bounded(&listener);
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut line = String::new();
        BufReader::new(&socket).read_line(&mut line).unwrap();
        writeln!(socket, "{{\"ok\":true,\"literal\":71}}").unwrap();
        serde_json::from_str::<Value>(&line).unwrap()
    });
    let rt = runtime();
    let output = ClientOutput::new();
    let task = poll(
        rt.handle(),
        Arc::new(AtomicBool::new(false)),
        port,
        0,
        false,
        &output,
    );
    let result = rt.block_on(receive(task, Arc::downgrade(&output)));
    let request = server.join();
    drop(rt);
    assert_eq!(request.unwrap(), json!({"action":"query"}));
    assert_eq!(result.unwrap().0.unwrap(), json!({"ok":true,"literal":71}));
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
