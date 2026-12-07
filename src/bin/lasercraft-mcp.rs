//! MCP stdio adapter for standalone or explicitly attached sessions.
use lasercraft::{automation, mcp};
use std::io::{self, Write};
use std::sync::Arc;

/// Write one JSON-RPC message. Replies and notifications from the watcher
/// thread share the stdout lock, so their lines never interleave.
fn write(message: &serde_json::Value) -> io::Result<()> {
    let mut output = io::stdout().lock();
    serde_json::to_writer(&mut output, message)?;
    output.write_all(b"\n")?;
    output.flush()
}

fn serve(server: mcp::Server) -> io::Result<()> {
    let mut server = server.with_notify(Arc::new(|message| {
        let _ = write(&message);
    }));
    let stdin = io::stdin();
    let mut input = stdin.lock();
    while let Some(record) = automation::read_record(&mut input)? {
        if let Some(response) = server.reply(record) {
            write(&response)?;
        }
    }
    Ok(())
}

fn main() {
    let matches = clap::Command::new("lasercraft-mcp")
        .version(env!("CARGO_PKG_VERSION"))
        .about("Serve Lasercraft MCP over stdin/stdout")
        .after_help("Without --socket or --attach, owns an isolated standalone document. With --socket, attaches to that GUI session and never falls back. With --attach, attaches to the one running app, finding it again after it restarts. Normal server output is JSON-RPC only.")
        .arg(clap::Arg::new("socket")
            .long("socket")
            .value_name("PATH")
            .value_parser(clap::builder::NonEmptyStringValueParser::new())
            .help("Attach to this running GUI session"))
        .arg(clap::Arg::new("attach")
            .long("attach")
            .action(clap::ArgAction::SetTrue)
            .conflicts_with("socket")
            .help("Attach to the one running app"))
        .get_matches();
    let server = if matches.get_flag("attach") {
        mcp::Server::find_app()
    } else {
        mcp::Server::new(matches.get_one::<String>("socket").cloned())
    };
    if let Err(error) = serve(server) {
        eprintln!("LaserCraft MCP transport error: {error}");
        std::process::exit(1);
    }
}
