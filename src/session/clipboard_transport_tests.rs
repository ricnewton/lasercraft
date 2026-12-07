use super::*;
#[test]
fn admitted_request_timeout_is_unknown_and_can_complete_later() {
    let handle_owner = crate::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    let metadata = handle.metadata();
    let (mut client, stream) = UnixStream::pair().unwrap();
    client
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let (tx, rx) = mpsc::sync_channel(1);
    let server_handle = handle.clone();
    let held = handle.state.lock();
    let server = thread::spawn(move || {
        serve_one_with_timeout(stream, &tx, &server_handle, None, Duration::from_millis(20))
    });
    let request = CommandRequest {
        command: crate::command::Command::parse(
            "add_rectangle",
            json!({"x":1.,"y":2.,"width":3.,"height":4.}),
        )
        .unwrap(),
        expected_document_id: Some(metadata.document_id),
        expected_revision: Some(metadata.revision),
        discard_document_id: None,
    };
    writeln!(client, "{}", serde_json::to_string(&request).unwrap()).unwrap();
    let mut line = String::new();
    BufReader::new(client).read_line(&mut line).unwrap();
    assert!(matches!(
        decode_session_reply(line.as_bytes()),
        Err(SessionClientError::Session {
            failure: SessionTransportFailure::OutcomeUnknown,
            ..
        })
    ));
    server.join().unwrap().unwrap(); // Does not block trying to read held metadata.
    let (request, answer) = rx.recv().unwrap();
    drop(held);
    let reply = handle.request(request);
    assert!(reply.ok, "{:?}", reply.error);
    assert!(answer.send(reply).is_err()); // Caller has gone; mutation still happened.
    assert_eq!(handle.document().shapes.len(), 1);
}

#[test]
fn queue_refusal_does_not_wait_for_document_lock_or_admit_work() {
    for unavailable in [false, true] {
        let handle_owner = crate::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        let (mut client, stream) = UnixStream::pair().unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let (tx, rx) = mpsc::sync_channel(0);
        let rx = (!unavailable).then_some(rx);
        let held = handle.state.lock();
        let server_handle = handle.clone();
        let server = thread::spawn(move || serve_one(stream, &tx, &server_handle, None));
        writeln!(
            client,
            "{}",
            serde_json::to_string(&CommandRequest {
                command: crate::command::Command::parse("session", json!({})).unwrap(),
                expected_document_id: None,
                expected_revision: None,
                discard_document_id: None,
            })
            .unwrap()
        )
        .unwrap();
        let mut line = String::new();
        BufReader::new(client).read_line(&mut line).unwrap();
        let expected = if unavailable {
            SessionTransportFailure::SessionUnavailable
        } else {
            SessionTransportFailure::SessionBusy
        };
        assert!(matches!(
            decode_session_reply(line.as_bytes()),
            Err(SessionClientError::Session { failure, .. }) if failure == expected
        ));
        server.join().unwrap().unwrap();
        assert!(rx.is_none_or(|rx| rx.try_recv().is_err()));
        drop(held);
    }
}

#[test]
fn dropped_client_closure_releases_its_admission_reservation() {
    let count = Arc::new(AtomicUsize::new(1));
    let guard = ActiveSessionClient(count.clone());
    let handler = move || drop(guard);
    drop(handler); // Same ownership drop as a failed Builder::spawn.
    assert_eq!(count.load(Ordering::Acquire), 0);
}

#[test]
fn transport_failure_is_strict_and_not_a_live_reply() {
    let valid = br#"{"transport_failure":{"code":"session_busy","message":"busy"}}"#;
    assert_eq!(
        decode_session_reply(valid).unwrap_err().to_string(),
        "session_busy: busy"
    );
    for value in [
        json!({"transport_failure":{"code":"other","message":"busy"}}),
        json!({"transport_failure":{"code":"session_busy","message":""}}),
        json!({"transport_failure":{"code":"session_busy","message":"busy","extra":1}}),
        json!({"transport_failure":{"code":"session_busy","message":"busy"},"session":{}}),
    ] {
        assert!(matches!(
            decode_session_reply(&serde_json::to_vec(&value).unwrap()),
            Err(SessionClientError::Transport(message)) if message.starts_with("Invalid")
        ));
    }
}
#[test]
fn attached_clipboard_contention_returns_terminal_busy_without_queued_mutation() {
    let handle_owner = crate::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    handle.add_rectangle(20., 20., 10., 10.).unwrap();
    let server = SessionServer::start(handle.clone(), None).unwrap();
    let metadata = handle.metadata();
    let before = handle.document();
    let held = handle.state.lock();
    let mut client = SessionClient::connect(server.socket_path()).unwrap();
    let now = Instant::now();
    let error=client.request(CommandRequest{command: crate::command::Command::parse("prepare_cut_fragment", json!({"targets":[{"kind":"shape","id":1}],"path":"must-not-be-written.clip","replace":false})).unwrap(),expected_document_id:Some(metadata.document_id),expected_revision:Some(metadata.revision),discard_document_id:None}).unwrap_err();
    assert!(
        matches!(
            error,
            SessionClientError::Session {
                failure: SessionTransportFailure::SessionBusy,
                ..
            }
        ),
        "{error}"
    );
    assert!(now.elapsed() < Duration::from_secs(2));
    drop(held);
    assert_eq!(handle.document(), before);
    assert!(!Path::new("must-not-be-written.clip").exists());
}
