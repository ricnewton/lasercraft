//! MCP 2025-11-25 server core for standalone or explicitly attached sessions;
//! `lasercraft-mcp` serves it over stdio.
use crate::platform::UnixStream;
use crate::{
    Controller, ErrorCode, automation,
    command::{self, Command},
    session::{LiveRequest, SessionClient, SessionClientError, SnapshotKind},
};
use serde_json::{Value, json};
use std::{collections::HashSet, sync::Arc};

/// Writes one server-initiated message (a notification) to the client.
pub type Notify = Arc<dyn Fn(Value) + Send + Sync>;

/// The session snapshots served as MCP resources.
const RESOURCES: [(SnapshotKind, &str, &str, &str); 3] = [
    (
        SnapshotKind::Editor,
        "lasercraft://session/editor",
        "editor",
        "The open document: identity, revision, shape count and selection.",
    ),
    (
        SnapshotKind::Device,
        "lasercraft://session/device",
        "device",
        "The laser: connection, upload, frame and processing progress, and the marking and distance phases.",
    ),
    (
        SnapshotKind::Job,
        "lasercraft://session/job",
        "job",
        "The job being prepared: upload candidate, mark area, distance and time estimate.",
    ),
];

fn resource_uri(snapshot: SnapshotKind) -> &'static str {
    RESOURCES
        .iter()
        .find(|r| r.0 == snapshot)
        .expect("every snapshot is a resource")
        .1
}

fn resources_list(attached: bool) -> Value {
    let resources: Vec<Value> = RESOURCES
        .iter()
        .filter(|_| attached)
        .map(|(_, uri, name, description)| {
            json!({"uri":uri,"name":name,"description":description,"mimeType":"application/json"})
        })
        .collect();
    json!({"resources":resources})
}

fn tools_list(attached: bool) -> Value {
    let tools: Vec<Value> = command::specs()
        .iter()
        .filter(|spec| attached || !spec.hints.attached)
        .map(|spec| {
            let mut schema = spec.arguments.clone();
            for &(field, _, _) in command::LIVE_GUARDS {
                if attached && spec.required().any(|name| name == field) {
                    schema["required"].as_array_mut().unwrap().retain(|name| name != field);
                    schema["properties"][field]["description"] =
                        json!("Optional guard; when omitted the session's current value is used.");
                }
            }
            if attached && spec.hints.guarded {
                schema["properties"]["expected_document_id"] = json!({"type":"string","minLength":1,"description":"Document identity from the latest session query; required for guarded document operations."});
                schema["properties"]["expected_revision"] = json!({"type":"integer","minimum":0,"description":"Revision from the latest session query; stale values fail without applying the action."});
                let required = schema["required"].as_array_mut();
                let guards = [json!("expected_document_id"), json!("expected_revision")];
                match required {
                    Some(required) => required.extend(guards),
                    None => schema["required"] = json!(guards),
                }
                if spec.hints.replaces_document {
                    schema["properties"]["discard_document_id"] = json!({"type":"string","minLength":1,"description":"Explicit acknowledgment of the current dirty document, required when replacing it."});
                }
            }
            let mut tool = json!({"name":spec.name,"description":spec.description,"inputSchema":schema});
            if let Some(annotations) = spec.hints.annotations() {
                tool["annotations"] = annotations;
            }
            tool
        })
        .collect();
    json!({"tools":tools})
}

fn result(id: Value, value: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"result":value})
}
fn error(id: Value, code: i32, message: impl AsRef<str>) -> Value {
    let mut response = json!({"jsonrpc":"2.0","error":{"code":code,"message":message.as_ref()}});
    if !id.is_null() {
        response["id"] = id;
    }
    response
}
fn tool_result(id: Value, value: Result<Value, Value>) -> Value {
    match value {
        Ok(mut value) => {
            // A picture travels as image content, not inside the JSON.
            let picture = match value.get_mut("result") {
                Some(attached) => attached.as_object_mut(),
                None => value.as_object_mut(),
            }
            .and_then(|object| object.remove("png_base64"));
            let mut content: Vec<Value> = picture
                .map(|png| json!({"type":"image","data":png,"mimeType":"image/png"}))
                .into_iter()
                .collect();
            content.push(json!({"type":"text","text":value.to_string()}));
            result(
                id,
                json!({"content":content,"structuredContent":value,"isError":false}),
            )
        }
        Err(failure) => {
            let message = failure["message"].as_str().unwrap_or("Tool error");
            result(
                id,
                json!({"content":[{"type":"text","text":message}],"structuredContent":failure,"isError":true}),
            )
        }
    }
}

enum Backend {
    Standalone(
        Box<Controller>,
        crate::processing_clipboard::ProcessingClipboard,
    ),
    Attached(SessionClient),
    Unavailable(String),
}

/// One MCP connection: a standalone document or an attached GUI session.
pub struct Server {
    initialized: bool,
    ready: bool,
    backend: Backend,
    attached: bool,
    /// Find the running app before a call whenever it isn't connected.
    find_app: bool,
    notify: Option<Notify>,
    /// Subscribed resources, shared with the watcher thread.
    subscribed: Subscribed,
    /// The session watch behind the subscriptions, while there are any.
    watcher: Option<(UnixStream, std::thread::JoinHandle<()>)>,
}

/// The one running app's session, or why there is none to attach to.
fn running_app() -> Backend {
    let sessions = crate::session::discover_sessions().unwrap_or_default();
    let live: Vec<_> = sessions.iter().filter(|s| s.session.is_some()).collect();
    match live.as_slice() {
        [one] => SessionClient::connect(&one.socket_path)
            .map_or_else(|error| Backend::Unavailable(error.to_string()), Backend::Attached),
        [] => Backend::Unavailable("Lasercraft isn't running: open the app and try again".into()),
        _ => Backend::Unavailable(
            "More than one Lasercraft app is running: close the others, or start the MCP server with --socket".into(),
        ),
    }
}

impl Server {
    pub fn new(socket: Option<String>) -> Self {
        let attached = socket.is_some();
        let backend = match socket {
            Some(path) => match SessionClient::connect(path) {
                Ok(client) => Backend::Attached(client),
                Err(error) => Backend::Unavailable(error.to_string()),
            },
            None => Backend::Standalone(Box::default(), Default::default()),
        };
        Self {
            initialized: false,
            ready: false,
            backend,
            attached,
            find_app: false,
            notify: None,
            subscribed: Default::default(),
            watcher: None,
        }
    }

    /// Where resource update notifications go; without it subscribing fails.
    pub fn with_notify(mut self, notify: Notify) -> Self {
        self.notify = Some(notify);
        self
    }

    /// Attach to the one running app, finding it again after it restarts.
    pub fn find_app() -> Self {
        Self {
            initialized: false,
            ready: false,
            backend: Backend::Unavailable(String::new()),
            attached: true,
            find_app: true,
            notify: None,
            subscribed: Default::default(),
            watcher: None,
        }
    }

    fn find(&mut self) {
        if self.find_app && !matches!(self.backend, Backend::Attached(_)) {
            self.backend = running_app();
        }
        self.resume_following();
    }

    /// Subscriptions outlive the app they followed: once an app is attached
    /// again, the watch restarts for them.
    fn resume_following(&mut self) {
        let finished = self
            .watcher
            .as_ref()
            .is_none_or(|(_, thread)| thread.is_finished());
        if !finished || self.subscribed.lock().is_empty() {
            return;
        }
        let (Backend::Attached(client), Some(notify)) = (&self.backend, self.notify.clone()) else {
            return;
        };
        match follow(client, notify, self.subscribed.clone()) {
            Ok(watcher) => self.watcher = Some(watcher),
            Err(_) if self.find_app => self.backend = Backend::Unavailable(String::new()),
            Err(_) => {}
        }
    }

    fn call(&mut self, name: &str, args: Value) -> Result<Value, Value> {
        self.find();
        let result = self.run(name, args);
        // A failure without session metadata never reached the app.
        if self.find_app
            && result
                .as_ref()
                .is_err_and(|failure| failure.get("session").is_none())
        {
            self.backend = Backend::Unavailable(String::new());
        }
        result
    }

    fn run(&mut self, name: &str, mut args: Value) -> Result<Value, Value> {
        let invalid =
            |error: automation::ActionError| json!({"code":error.code,"message":error.message});
        match &mut self.backend {
            Backend::Standalone(controller, clipboard) => {
                let command = Command::parse(name, args).map_err(invalid)?;
                automation::run_action_with_processing_clipboard(controller, clipboard, command)
                    .map_err(invalid)
            }
            Backend::Attached(client) => {
                let hints = command::spec(name).expect("listed tool").hints;
                let object = args.as_object_mut().expect("validated object arguments");
                let mut guard =
                    |key: &str, guarded: bool| guarded.then(|| object.remove(key)).flatten();
                let expected_document_id = guard("expected_document_id", hints.guarded);
                let expected_revision = guard("expected_revision", hints.guarded);
                let discard_document_id = guard("discard_document_id", hints.replaces_document);
                // The session types the arguments, so refusals carry its metadata.
                let mut request = LiveRequest {
                    action: name.into(),
                    arguments: args,
                    expected_document_id: expected_document_id
                        .and_then(|value| value.as_str().map(str::to_owned)),
                    expected_revision: expected_revision.and_then(|value| value.as_u64()),
                    discard_document_id: discard_document_id
                        .and_then(|value| value.as_str().map(str::to_owned)),
                };
                let reply = client
                    .fill_live_guards(&mut request)
                    .and_then(|()| client.request(request))
                    .map_err(|error| json!({"code":error.code(),"message":error.to_string()}))?;
                if reply.ok {
                    Ok(json!({"result":reply.result,"session":reply.session}))
                } else {
                    let code = reply.code.unwrap_or_else(|| "session_error".into());
                    let message = reply
                        .error
                        .unwrap_or_else(|| "Attached session rejected the action".into());
                    Err(json!({"code":code,"message":message,"session":reply.session}))
                }
            }
            Backend::Unavailable(error) => Err(json!({"code":"transport_error","message":error})),
        }
    }
}

type Subscribed = Arc<parking_lot::Mutex<HashSet<SnapshotKind>>>;

/// Watch the session's snapshots on a thread that notifies each subscribed
/// resource whose sequence changes. Returns the watch socket, to stop it.
fn follow(
    client: &SessionClient,
    notify: Notify,
    subscribed: Subscribed,
) -> Result<(UnixStream, std::thread::JoinHandle<()>), SessionClientError> {
    let mut changes = client.watch()?;
    let socket = changes.socket()?;
    // The watch starts with each snapshot's current sequence. A session that
    // closes or stalls before sending all of them fails the subscription
    // instead of acknowledging one that never updates or blocking requests.
    socket.set_read_timeout(Some(std::time::Duration::from_secs(2)))?;
    let mut seen: std::collections::HashMap<_, _> = changes
        .by_ref()
        .take(RESOURCES.len())
        .map(|change| (change.snapshot, change.sequence))
        .collect();
    if seen.len() != RESOURCES.len() {
        let _ = socket.shutdown(std::net::Shutdown::Both);
        return Err(SessionClientError::Transport(
            "The session closed before its snapshots arrived".into(),
        ));
    }
    socket.set_read_timeout(None)?;
    let thread = std::thread::spawn(move || {
        for change in changes {
            if seen.insert(change.snapshot, change.sequence) != Some(change.sequence)
                && subscribed.lock().contains(&change.snapshot)
            {
                notify(
                    json!({"jsonrpc":"2.0","method":"notifications/resources/updated","params":{"uri":resource_uri(change.snapshot)}}),
                );
            }
        }
    });
    Ok((socket, thread))
}

impl Server {
    /// `resources/read`, `resources/subscribe` and `resources/unsubscribe`.
    fn resource(&mut self, method: &str, params: Option<&Value>) -> Result<Value, (i32, String)> {
        let uri = params
            .and_then(|params| params.get("uri")?.as_str())
            .unwrap_or_default();
        let Some(&(snapshot, ..)) = RESOURCES.iter().find(|resource| resource.1 == uri) else {
            return Err((-32002, format!("Resource not found: {uri}")));
        };
        if method == "resources/unsubscribe" {
            let mut subscribed = self.subscribed.lock();
            subscribed.remove(&snapshot);
            if subscribed.is_empty() {
                drop(subscribed);
                self.stop_following();
            }
            return Ok(json!({}));
        }
        self.find();
        let client = match &mut self.backend {
            Backend::Attached(client) => client,
            Backend::Unavailable(error) if !error.is_empty() => {
                return Err((-32000, error.clone()));
            }
            _ => {
                return Err((
                    -32000,
                    "Resources follow the running app: start lasercraft-mcp with --attach or --socket"
                        .into(),
                ));
            }
        };
        let result = if method == "resources/read" {
            client.snapshot_summary(snapshot).map(|summary| {
                json!({"contents":[{"uri":uri,"mimeType":"application/json","text":summary.to_string()}]})
            })
        } else {
            let notify = self
                .notify
                .clone()
                .ok_or((-32603, "This server cannot send notifications".to_string()))?;
            let following = self
                .watcher
                .as_ref()
                .is_some_and(|(_, thread)| !thread.is_finished());
            let started = if following {
                Ok(())
            } else {
                follow(client, notify, self.subscribed.clone())
                    .map(|watcher| self.watcher = Some(watcher))
            };
            started.map(|()| {
                self.subscribed.lock().insert(snapshot);
                json!({})
            })
        };
        if result.is_err() && self.find_app {
            self.backend = Backend::Unavailable(String::new());
        }
        result.map_err(|error| (-32603, error.to_string()))
    }

    fn stop_following(&mut self) {
        if let Some((socket, _)) = self.watcher.take() {
            let _ = socket.shutdown(std::net::Shutdown::Both);
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop_following();
    }
}

const DESIGN_ARGUMENTS: [(&str, &str, bool); 4] = [
    ("description", "What to make, in your own words.", true),
    ("width_mm", "Rough width in millimetres.", false),
    ("height_mm", "Rough height in millimetres.", false),
    (
        "material",
        "What it will be cut from, such as 3 mm plywood.",
        false,
    ),
];

fn design_prompt_spec() -> Value {
    let arguments: Vec<Value> = DESIGN_ARGUMENTS
        .iter()
        .map(|(name, description, required)| {
            json!({"name":name,"description":description,"required":required})
        })
        .collect();
    json!({"name":"design","title":"Design something to laser","description":"Describe it and the assistant draws it on the Lasercraft bed, checks a picture of it and groups the result.","arguments":arguments})
}

/// How to draw in Lasercraft, for `description` on a `bed` (width, height) in
/// millimetres. Backticks mark tool names only.
fn design_text(
    description: &str,
    size: (Option<f64>, Option<f64>),
    material: Option<&str>,
    bed: (f64, f64),
    attached: bool,
) -> String {
    let mut text = format!("Design this in Lasercraft and draw it on the bed: {description}\n");
    match size {
        (Some(w), Some(h)) => text += &format!("Make it about {w} × {h} mm.\n"),
        (Some(w), None) => text += &format!("Make it about {w} mm wide.\n"),
        (None, Some(h)) => text += &format!("Make it about {h} mm tall.\n"),
        (None, None) => {}
    }
    if let Some(material) = material {
        text += &format!("It will be cut from {material}.\n");
    }
    let guards = if attached {
        "Edits in the running app take expected_document_id and expected_revision from the latest reply's session (or from `session`)."
    } else {
        "Edits that need expected_selection_epoch take the latest selection_epoch, which `vector_state` reports."
    };
    text + &format!(
        "\nHow to draw in Lasercraft with its tools:
- Units are millimetres. The origin is the bed's top-left corner; x grows to the right and y grows downward. The bed is {} × {} mm: keep every part inside it. {guards}
- Simple shapes: `create_rectangle`, `add_ellipse`, `create_polygon`, `create_star`, `create_line` and `add_path` (straight polylines).
- Freeform art (animals, logos, ornaments): write an SVG and import it with `import_svg_design`. Give the root a width and height in mm with a matching viewBox, such as width=\"80mm\" height=\"60mm\" viewBox=\"0 0 80 60\". Paths, rects, circles, ellipses, lines, polylines and polygons import as their outlines, filled or stroked (colours are ignored); curves, arcs, groups, <use> clones and <symbol>s are kept, a path with several subpaths (a ring, a letter O) stays one object whose holes Fill leaves empty, and an id or inkscape:label names the object. Leave text, images, gradients and filters out. The import lands centred on the bed, grouped when it has several parts.
- Text: pick a family from `list_fonts`, then `add_text` (size in points, placed by the middle of its baseline or by its top-left).
- Ready-made parts: `generate` makes a box, joint fit test (to pick the kerf before cutting a box), jigsaw puzzle or tag; `add_code` adds a QR code or barcode.
- Shape building: `combine_targets` welds, subtracts, intersects or excludes closed shapes; `offset_targets` adds an outline around shapes or text.
- Arranging: `targets_bounds` reads sizes; `set_targets_bounds`, `set_targets_position`, `align_targets`, `rotate_targets` and `delete_targets` change them.
- Laser operations: select the parts with `select_targets` (change \"replace\"), then give those same targets to `set_targets_vector_operation` with \"cut\" (cuts through), \"score\" (a line on the surface) or \"fill\" (engraves the area inside closed outlines). Engraved text usually uses fill; the outline that frees the piece uses cut.
- Check your work: `render_canvas` returns a picture (Cut red, Score blue, Fill black, 10 mm grid) and `preview` lists every shape's id, kind, bounds and operation. Look, then fix what is wrong.
- Finish by grouping all the parts with `group_targets`, then say what you made and how big it is. Don't prepare or start a job: the owner does that in the app.",
        bed.0, bed.1
    )
}

impl Server {
    /// The reply to one input record, or `None` for notifications and client
    /// responses. `Err` is a record the transport refused, such as an
    /// oversized line.
    pub fn reply(&mut self, record: Result<Vec<u8>, String>) -> Option<Value> {
        match record {
            Err(message) => Some(error(Value::Null, -32600, message)),
            Ok(bytes) => match serde_json::from_slice::<Value>(&bytes) {
                Ok(message) => request(message, self),
                Err(_) => Some(error(Value::Null, -32700, "Parse error")),
            },
        }
    }

    /// `prompts/get` for the `design` prompt, sized to the active sheet.
    fn design_prompt(&mut self, params: Option<&Value>) -> Result<Value, (i32, String)> {
        let invalid = |message: String| (-32602, message);
        let params = params.and_then(Value::as_object);
        let name = params.and_then(|params| params.get("name")?.as_str());
        if name != Some("design") {
            return Err(invalid(format!("Unknown prompt: {}", name.unwrap_or(""))));
        }
        let empty = serde_json::Map::new();
        let arguments = match params.and_then(|params| params.get("arguments")) {
            None => &empty,
            Some(Value::Object(arguments)) => arguments,
            Some(_) => return Err(invalid("Prompt arguments must be an object".into())),
        };
        let mut values = [None; 4];
        for (key, value) in arguments {
            let Some(index) = DESIGN_ARGUMENTS.iter().position(|(name, ..)| name == key) else {
                return Err(invalid(format!("Unknown argument: {key}")));
            };
            let Some(value) = value.as_str().map(str::trim) else {
                return Err(invalid(format!("{key} must be a string")));
            };
            values[index] = (!value.is_empty()).then_some(value);
        }
        let [Some(description), width, height, material] = values else {
            return Err(invalid("description is required".into()));
        };
        if description.chars().count() > 2000 || material.is_some_and(|m| m.chars().count() > 200) {
            return Err(invalid(
                "description is limited to 2000 characters and material to 200".into(),
            ));
        }
        let document = self.call("document", json!({})).map_err(|failure| {
            (
                -32603,
                failure["message"]
                    .as_str()
                    .unwrap_or("Document unavailable")
                    .to_owned(),
            )
        })?;
        let document = document.get("result").unwrap_or(&document)["document"].clone();
        let bed = (
            document["width_mm"].as_f64().unwrap_or_default(),
            document["height_mm"].as_f64().unwrap_or_default(),
        );
        let size =
            |key: &str, value: Option<&str>, limit: f64| -> Result<Option<f64>, (i32, String)> {
                value
                .map(|value| match value.parse::<f64>() {
                    Ok(mm) if mm > 0. && mm <= limit => Ok(mm),
                    _ => Err(invalid(format!(
                        "{key} must be a number of millimetres from above 0 to {limit} (the bed)"
                    ))),
                })
                .transpose()
            };
        let size = (
            size("width_mm", width, bed.0)?,
            size("height_mm", height, bed.1)?,
        );
        let text = design_text(description, size, material, bed, self.attached);
        Ok(
            json!({"description":"Draw a design in Lasercraft","messages":[{"role":"user","content":{"type":"text","text":text}}]}),
        )
    }
}

fn request(message: Value, session: &mut Server) -> Option<Value> {
    let object = match message.as_object() {
        Some(object) => object,
        None => return Some(error(Value::Null, -32600, "Invalid Request")),
    };
    let id = object.get("id").cloned();
    let valid_id = id
        .as_ref()
        .is_some_and(|v| v.is_string() || v.as_i64().is_some() || v.as_u64().is_some());
    let response_id = if valid_id {
        id.clone().unwrap_or(Value::Null)
    } else {
        Value::Null
    };
    if object.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return Some(error(
            response_id,
            -32600,
            "Invalid Request: jsonrpc must be 2.0",
        ));
    }
    let Some(method) = object.get("method").and_then(Value::as_str) else {
        // A client response cannot be answered by this server.
        if object.contains_key("result") || object.contains_key("error") {
            return None;
        }
        return Some(error(
            response_id,
            -32600,
            "Invalid Request: missing method",
        ));
    };
    if id.is_some() && !valid_id {
        return Some(error(Value::Null, -32600, "Invalid Request: invalid id"));
    }
    if id.is_none() {
        if method == "notifications/initialized"
            && session.initialized
            && object.get("params").is_none_or(Value::is_object)
        {
            session.ready = true;
        }
        // Notifications have no response, including unknown notifications.
        return None;
    }
    if object
        .get("params")
        .is_some_and(|params| !params.is_object())
    {
        return Some(error(response_id, -32602, "params must be an object"));
    }
    match method {
        "initialize" => {
            if session.initialized {
                return Some(error(response_id, -32600, "Already initialized"));
            }
            let Some(params) = object.get("params").and_then(Value::as_object) else {
                return Some(error(response_id, -32602, "initialize requires params"));
            };
            let Some(version) = params.get("protocolVersion").and_then(Value::as_str) else {
                return Some(error(
                    response_id,
                    -32602,
                    "initialize requires protocolVersion",
                ));
            };
            if !params.get("capabilities").is_some_and(Value::is_object)
                || !params.get("clientInfo").is_some_and(|info| {
                    info.get("name").is_some_and(Value::is_string)
                        && info.get("version").is_some_and(Value::is_string)
                })
            {
                return Some(error(
                    response_id,
                    -32602,
                    "initialize requires capabilities and clientInfo with name and version",
                ));
            }
            let negotiated = if ["2025-11-25", "2025-06-18", "2025-03-26"].contains(&version) {
                version
            } else {
                "2025-11-25"
            };
            session.initialized = true;
            Some(result(
                response_id,
                json!({"protocolVersion":negotiated,"capabilities":{"tools":{},"prompts":{},"resources":{"subscribe":true,"listChanged":false}},"serverInfo":{"name":"lasercraft","version":env!("CARGO_PKG_VERSION")},"instructions":"Vector layout and job preparation are local. Attached sessions can explicitly connect and refresh cached device observations. Upload candidates require document guards and explicit manual distance; Begin additionally requires a qualified connection. Ordinary sessions reject unqualified uploads. Configuration acknowledgement is not physical start or cut completion. Cancel uses attempt identity and connection epoch, independently of document revision, and does not prove physical stop. No automatic device polling or upload retries."}),
            ))
        }
        "ping" => Some(result(response_id, json!({}))),
        _ if !session.ready => Some(error(response_id, -32000, "Server is not initialized")),
        "tools/list" => Some(result(response_id, tools_list(session.attached))),
        "resources/list" => Some(result(response_id, resources_list(session.attached))),
        "resources/read" | "resources/subscribe" | "resources/unsubscribe" => {
            Some(match session.resource(method, object.get("params")) {
                Ok(value) => result(response_id, value),
                Err((code, message)) => error(response_id, code, message),
            })
        }
        "prompts/list" => Some(result(
            response_id,
            json!({"prompts":[design_prompt_spec()]}),
        )),
        "prompts/get" => Some(match session.design_prompt(object.get("params")) {
            Ok(prompt) => result(response_id, prompt),
            Err((code, message)) => error(response_id, code, message),
        }),
        "tools/call" => {
            let Some(params) = object.get("params").and_then(Value::as_object) else {
                return Some(error(response_id, -32602, "tools/call requires params"));
            };
            let Some(name) = params.get("name").and_then(Value::as_str) else {
                return Some(error(
                    response_id,
                    -32602,
                    "tools/call requires a tool name",
                ));
            };
            if command::spec(name).is_none_or(|spec| spec.hints.attached && !session.attached) {
                return Some(error(response_id, -32602, format!("Unknown tool: {name}")));
            }
            let args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            if !args.is_object() {
                return Some(error(
                    response_id,
                    -32602,
                    "Tool arguments must be an object",
                ));
            }
            Some(tool_result(response_id, session.call(name, args)))
        }
        _ => Some(error(
            response_id,
            -32601,
            format!("Method not found: {method}"),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::{CommandRequest, SessionOwner, SessionServer};
    use std::{sync::mpsc, time::Duration};

    fn add_rectangle(handle: &crate::session::SessionHandle) {
        let session = handle.metadata();
        let reply = handle.request(CommandRequest {
            command: Command::parse("add_rectangle", json!({"x":1,"y":2,"width":3,"height":4}))
                .unwrap(),
            expected_document_id: Some(session.document_id),
            expected_revision: Some(session.revision),
            discard_document_id: None,
        });
        assert!(reply.ok, "{reply:?}");
    }

    #[test]
    #[cfg_attr(windows, ignore = "Windows socket path too long, see #94")]
    fn subscriptions_resume_when_a_restarted_app_is_attached() {
        let first = SessionOwner::new().unwrap();
        let first_server = SessionServer::start(first.client(), None).unwrap();
        let (sender, notifications) = mpsc::channel();
        let mut server = Server::new(Some(first_server.socket_path().display().to_string()))
            .with_notify(Arc::new(move |message| {
                let _ = sender.send(message);
            }));
        let uri = resource_uri(RESOURCES[0].0);
        server
            .resource("resources/subscribe", Some(&json!({"uri":uri})))
            .unwrap();
        // The followed app exits; the watch ends but the subscription stays.
        drop(first_server);
        drop(first);
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !server.watcher.as_ref().unwrap().1.is_finished() {
            assert!(std::time::Instant::now() < deadline, "watch never ended");
            std::thread::sleep(Duration::from_millis(5));
        }
        while notifications.try_recv().is_ok() {}
        // A restarted app is found again (as --attach does) on the next call.
        let second = SessionOwner::new().unwrap();
        let second_server = SessionServer::start(second.client(), None).unwrap();
        server.backend =
            Backend::Attached(SessionClient::connect(second_server.socket_path()).unwrap());
        server.find();
        add_rectangle(&second.client());
        assert_eq!(
            notifications.recv_timeout(Duration::from_secs(10)).unwrap(),
            json!({"jsonrpc":"2.0","method":"notifications/resources/updated","params":{"uri":uri}})
        );
    }
}
