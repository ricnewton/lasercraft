use lasercraft::{
    command::Command,
    mcp,
    session::{CommandRequest, SessionOwner, SessionServer},
};
use serde_json::{Value, json};
use std::{sync::Arc, sync::mpsc, time::Duration};

fn send(server: &mut mcp::Server, message: Value) -> Option<Value> {
    server.reply(Ok(serde_json::to_vec(&message).unwrap()))
}

fn call(server: &mut mcp::Server, id: u64, method: &str, params: Value) -> Value {
    send(
        server,
        json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}),
    )
    .unwrap()
}

fn initialize(server: &mut mcp::Server) -> Value {
    let reply = call(
        server,
        1,
        "initialize",
        json!({"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"test","version":"1"}}),
    );
    assert!(
        send(
            server,
            json!({"jsonrpc":"2.0","method":"notifications/initialized"})
        )
        .is_none()
    );
    reply
}

const EDITOR: &str = "lasercraft://session/editor";

#[test]
fn mcp_resources_follow_the_attached_session_without_polling() {
    let owner = SessionOwner::new().unwrap();
    let handle = owner.client();
    let session = SessionServer::start(handle.clone(), None).unwrap();
    let (sender, notifications) = mpsc::channel();
    let mut server = mcp::Server::new(Some(session.socket_path().display().to_string()))
        .with_notify(Arc::new(move |message| {
            let _ = sender.send(message);
        }));
    let reply = initialize(&mut server);
    assert_eq!(
        reply["result"]["capabilities"]["resources"],
        json!({"subscribe":true,"listChanged":false})
    );
    let resources = call(&mut server, 2, "resources/list", json!({}));
    let uris: Vec<&str> = resources["result"]["resources"]
        .as_array()
        .unwrap()
        .iter()
        .map(|resource| {
            assert_eq!(resource["mimeType"], "application/json");
            assert!(resource["name"].is_string() && resource["description"].is_string());
            resource["uri"].as_str().unwrap()
        })
        .collect();
    assert_eq!(
        uris,
        [
            EDITOR,
            "lasercraft://session/device",
            "lasercraft://session/job"
        ]
    );
    let read = |server: &mut mcp::Server, uri: &str| -> Value {
        let reply = call(server, 3, "resources/read", json!({"uri":uri}));
        let content = &reply["result"]["contents"][0];
        assert_eq!(content["uri"], uri);
        assert_eq!(content["mimeType"], "application/json");
        serde_json::from_str(content["text"].as_str().unwrap()).unwrap()
    };
    let editor = read(&mut server, EDITOR);
    assert_eq!(editor["sequence"], handle.editor().sequence);
    assert_eq!(editor["shape_count"], 0);
    for uri in &uris[1..] {
        assert!(read(&mut server, uri)["sequence"].is_u64());
    }
    let missing = call(
        &mut server,
        4,
        "resources/read",
        json!({"uri":"lasercraft://nope"}),
    );
    assert_eq!(missing["error"]["code"], -32002);

    assert_eq!(
        call(&mut server, 5, "resources/subscribe", json!({"uri":EDITOR}))["result"],
        json!({})
    );
    let edit = || {
        let session = handle.metadata();
        let reply = handle.request(CommandRequest {
            command: Command::parse("add_rectangle", json!({"x":1,"y":2,"width":3,"height":4}))
                .unwrap(),
            expected_document_id: Some(session.document_id),
            expected_revision: Some(session.revision),
            discard_document_id: None,
        });
        assert!(reply.ok, "{reply:?}");
    };
    edit();
    let notification = notifications
        .recv_timeout(Duration::from_secs(10))
        .expect("an update for the edit");
    assert_eq!(
        notification,
        json!({"jsonrpc":"2.0","method":"notifications/resources/updated","params":{"uri":EDITOR}})
    );
    assert_eq!(read(&mut server, EDITOR)["shape_count"], 1);
    // Let the edit's republications settle, then stop following.
    while notifications
        .recv_timeout(Duration::from_millis(300))
        .is_ok()
    {}
    assert_eq!(
        call(
            &mut server,
            6,
            "resources/unsubscribe",
            json!({"uri":EDITOR})
        )["result"],
        json!({})
    );
    edit();
    assert!(
        notifications
            .recv_timeout(Duration::from_millis(500))
            .is_err(),
        "no update after unsubscribe"
    );
}

#[test]
fn mcp_resource_subscriptions_need_the_running_app() {
    let mut server = mcp::Server::new(None).with_notify(Arc::new(|_| {}));
    initialize(&mut server);
    assert_eq!(
        call(&mut server, 2, "resources/list", json!({}))["result"]["resources"],
        json!([])
    );
    let refused = call(&mut server, 3, "resources/subscribe", json!({"uri":EDITOR}));
    assert!(
        refused["error"]["message"]
            .as_str()
            .unwrap()
            .contains("running app"),
        "{refused}"
    );
}

#[test]
fn a_subscription_fails_when_the_session_closes_or_stalls_before_its_snapshots() {
    use std::io::{BufRead, Write};
    for stall in [false, true] {
        // A short base: under scripts/isolated.sh the temp folder is deep
        // enough that `session.sock` passes the Unix socket path limit.
        let base = if cfg!(unix) {
            std::path::PathBuf::from("/tmp")
        } else {
            std::env::temp_dir()
        };
        let folder = base.join(format!("lc-mcp-{}-{stall}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir(&folder).unwrap();
        let path = folder.join("session.sock");
        let listener = lasercraft::platform::UnixListener::bind(&path).unwrap();
        // One of the snapshots, then the session closes (or goes quiet).
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let mut line = String::new();
                let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
                if reader.read_line(&mut line).unwrap_or(0) == 0 {
                    continue;
                }
                let _ = stream.write_all(b"{\"snapshot\":\"editor\",\"sequence\":1}\n");
                if stall {
                    std::thread::sleep(Duration::from_secs(5));
                }
            }
        });
        let mut server =
            mcp::Server::new(Some(path.display().to_string())).with_notify(Arc::new(|_| {}));
        initialize(&mut server);
        let started = std::time::Instant::now();
        let refused = call(&mut server, 2, "resources/subscribe", json!({"uri":EDITOR}));
        assert!(refused["error"].is_object(), "{refused}");
        assert!(started.elapsed() < Duration::from_secs(4));
        let _ = std::fs::remove_dir_all(&folder);
    }
}
