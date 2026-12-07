//! Command-line interface for standalone and explicitly attached sessions.
#[path = "cli/args.rs"]
mod args;
use lasercraft::{
    Controller, ErrorCode,
    automation::{ActionError, read_record, run_action_with_processing_clipboard},
    command,
    session::{LiveReply, LiveRequest, SessionClient, discover_sessions},
};
use serde_json::{Value, json};
use std::io::{self, Write};

enum Backend {
    Standalone(
        Box<Controller>,
        lasercraft::processing_clipboard::ProcessingClipboard,
    ),
    Attached(SessionClient),
}

fn action_known(action: &str, attached: bool) -> bool {
    command::spec(action).is_some_and(|spec| attached || !spec.hints.attached)
}

fn reply_json(reply: LiveReply) -> Value {
    if reply.ok {
        json!({"ok":true,"result":reply.result,"session":reply.session})
    } else {
        json!({"ok":false,"code":reply.code,"error":reply.error,"session":reply.session})
    }
}

fn execute(backend: &mut Backend, mut envelope: LiveRequest) -> Value {
    let error = |error: ActionError| json!({"ok":false,"code":error.code,"error":error.message});
    if !action_known(&envelope.action, matches!(backend, Backend::Attached(_))) {
        let message = format!("Unknown action: {}", envelope.action);
        return error(ActionError::new("unknown_action", message));
    }
    match backend {
        Backend::Standalone(controller, clipboard) => match envelope.parse().and_then(|request| {
            run_action_with_processing_clipboard(controller, clipboard, request.command)
        }) {
            Ok(result) => json!({"ok":true,"result":result}),
            Err(failure) => error(failure),
        },
        // The session types the arguments, so refusals carry its metadata.
        Backend::Attached(client) => match client
            .fill_live_guards(&mut envelope)
            .and_then(|()| client.request(envelope))
        {
            Ok(reply) => reply_json(reply),
            Err(error) => json!({"ok":false,"code":error.code(),"error":error.to_string()}),
        },
    }
}

fn stream(backend: &mut Backend) -> io::Result<()> {
    let stdin = io::stdin();
    let mut input = stdin.lock();
    let mut output = io::stdout().lock();
    while let Some(record) = read_record(&mut input)? {
        let response = match record {
            Err(error) => json!({"ok":false,"code":"input_too_large","error":error}),
            Ok(bytes) => match serde_json::from_slice::<LiveRequest>(&bytes) {
                Ok(command) => execute(backend, command),
                Err(error) => {
                    json!({"ok":false,"code":"invalid_command","error":format!("Invalid command: {error}")})
                }
            },
        };
        serde_json::to_writer(&mut output, &response)?;
        output.write_all(b"\n")?;
        output.flush()?;
    }
    Ok(())
}

fn main() {
    let matches = args::cli().get_matches();
    if matches.subcommand().is_none() {
        args::cli().print_help().expect("write CLI help");
        println!();
        return;
    }
    let outcome = (|| -> Result<(), ActionError> {
        let socket = matches.get_one::<String>("socket").cloned();
        let expected_document_id = matches.get_one::<String>("expected-document-id").cloned();
        let expected_revision = matches.get_one::<u64>("expected-revision").copied();
        let discard_document_id = matches.get_one::<String>("discard-document-id").cloned();
        let mut operation = args::operation(&matches).map_err(|error| {
            ActionError::new(
                "invalid_arguments",
                format!("Invalid JSON arguments: {error}"),
            )
        })?;
        if socket.is_some()
            && let Some(project) = matches.subcommand_matches("project")
            && let args::Operation::Action { name, arguments } = &mut operation
        {
            match project.subcommand_name() {
                Some("new") => {
                    *name = "new_project".into();
                    if arguments.is_null() {
                        *arguments = json!({});
                    }
                }
                Some("open") => *name = "open_project".into(),
                _ => {}
            }
        }
        match operation {
            args::Operation::Sessions => {
                if socket.is_some() {
                    return Err(ActionError::new(
                        "invalid_arguments",
                        "session list does not accept --socket; use session show",
                    ));
                }
                let sessions = discover_sessions()
                    .map_err(|error| ActionError::new("transport_error", error.to_string()))?;
                println!("{}", json!({"ok":true,"result":{"sessions":sessions}}));
                return Ok(());
            }
            args::Operation::Actions => {
                let examples = |attached: bool| -> serde_json::Map<String, Value> {
                    command::specs()
                        .iter()
                        .filter(|spec| spec.hints.attached == attached)
                        .map(|spec| (spec.name.clone(), spec.example()))
                        .collect()
                };
                println!(
                    "{}",
                    json!({"ok":true,"result":{"document":examples(false),"attached":examples(true)}})
                );
                return Ok(());
            }
            args::Operation::Schema(name) => {
                let spec = command::spec(&name).expect("parser accepts only known actions");
                let live: Vec<&str> = command::LIVE_GUARDS
                    .iter()
                    .map(|guard| guard.0)
                    .filter(|field| spec.required().any(|name| name == *field))
                    .collect();
                println!(
                    "{}",
                    json!({"ok":true,"result":{
                        "action":spec.name,
                        "description":spec.description,
                        "attached_only":spec.hints.attached,
                        "document_guards":spec.hints.guarded,
                        "live_guards":live,
                        "example":spec.example(),
                        "schema":spec.arguments,
                    }})
                );
                return Ok(());
            }
            _ => {}
        }
        let attached = socket.is_some();
        if let args::Operation::Action { ref name, .. } = operation
            && !action_known(name, attached)
        {
            return Err(ActionError::new(
                "session_required",
                "This command requires --socket; use session list to find a GUI session",
            ));
        }
        let mut backend = match socket {
            Some(path) => Backend::Attached(SessionClient::connect(path)?),
            None => Backend::Standalone(Box::default(), Default::default()),
        };
        let args::Operation::Action { name, arguments } = operation else {
            return stream(&mut backend)
                .map_err(|error| ActionError::new("transport_error", error.to_string()));
        };
        let response = execute(
            &mut backend,
            LiveRequest {
                action: name,
                arguments,
                expected_document_id,
                expected_revision,
                discard_document_id,
            },
        );
        println!("{response}");
        if response["ok"] == false {
            std::process::exit(2);
        }
        Ok(())
    })();
    if let Err(error) = outcome {
        eprintln!("{error}");
        std::process::exit(2);
    }
}
