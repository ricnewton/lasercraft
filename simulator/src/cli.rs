//! Workspace binary entry and headless operator commands.
use clap::{Arg, ArgAction, ArgMatches, Command, value_parser};
use serde_json::{Value, json};
use std::{
    net::{Ipv4Addr, UdpSocket},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
#[derive(Clone)]
pub struct Config {
    pub output: PathBuf,
    /// Optional self-stop after this many seconds. Manual runs have none;
    /// tests pass one so a leaked simulator cannot outlive them.
    pub lifetime: Option<u64>,
    pub port: u16,
    pub bind: Ipv4Addr,
    pub advertise: Ipv4Addr,
    pub automatic_network: bool,
    pub discovery: bool,
    pub multicast: bool,
    pub studio_events: bool,
    pub record_wire: bool,
    pub gui: bool,
    pub manual_clock: bool,
}
fn parser() -> Command {
    let mut control = Command::new("operator")
        .about("Control an already running simulator without opening a window")
        .arg(
            Arg::new("ready")
                .long("ready")
                .required(true)
                .help("The ready.json file written by the running simulator")
                .value_parser(value_parser!(PathBuf)),
        )
        .subcommand_required(true);
    for (name, about) in [
        ("query", "Print the simulated machine state as JSON"),
        ("start", "Press the device button to start a waiting job"),
        ("pause", "Pause the running job"),
        ("resume", "Resume a paused job"),
        ("stop", "Stop the current job"),
        ("shutdown", "Stop the simulator"),
        (
            "reset",
            "Reset the simulated machine and drop device connections",
        ),
    ] {
        control = control.subcommand(Command::new(name).about(about));
    }
    control = control
        .subcommand(
            Command::new("move")
                .about("Move the laser head to a position in millimetres")
                .arg(
                    Arg::new("x")
                        .long("x")
                        .required(true)
                        .value_parser(value_parser!(f64)),
                )
                .arg(
                    Arg::new("y")
                        .long("y")
                        .required(true)
                        .value_parser(value_parser!(f64)),
                ),
        )
        .subcommand(
            Command::new("distance")
                .about("Set the simulated distance sensor reading in millimetres")
                .arg(
                    Arg::new("mm")
                        .required(true)
                        .value_parser(value_parser!(f64)),
                ),
        )
        .subcommand(
            Command::new("advance")
                .about("Advance the manual clock by this many milliseconds")
                .arg(
                    Arg::new("ms")
                        .required(true)
                        .value_parser(value_parser!(u64)),
                ),
        )
        .subcommand(
            Command::new("request")
                .about("Send a bounded advanced JSON operator action")
                .arg(Arg::new("json").required(true)),
        );
    Command::new("lasercraft-simulator")
        .about("Independent M1 Ultra simulator with a native GPUI operator window")
        .subcommand(control)
        .arg(
            Arg::new("operator-reply-hold")
                .long("operator-reply-hold")
                .hide(true)
                .action(ArgAction::SetTrue),
        )
        .arg(
            Arg::new("resource-diagnostics")
                .long("resource-diagnostics")
                .hide(true)
                .action(ArgAction::SetTrue),
        )
        .arg(
            Arg::new("cli")
                .long("cli")
                .action(ArgAction::SetTrue)
                .help("Run headlessly; the native GPUI window is the default"),
        )
        .arg(
            Arg::new("loopback")
                .long("loopback")
                .action(ArgAction::SetTrue)
                .conflicts_with("address")
                .help("Restrict device sockets and discovery to loopback"),
        )
        .arg(
            Arg::new("address")
                .long("address")
                .value_parser(value_parser!(Ipv4Addr))
                .help("Assigned local IPv4 advertised on the LAN"),
        )
        .arg(
            Arg::new("bind-address")
                .long("bind-address")
                .value_parser(network_address)
                .hide(true),
        )
        .arg(
            Arg::new("advertise-address")
                .long("advertise-address")
                .value_parser(network_address)
                .hide(true),
        )
        .arg(
            Arg::new("output")
                .long("output")
                .visible_alias("output-dir")
                .value_parser(value_parser!(PathBuf))
                .help("Fresh simulator output directory"),
        )
        .arg(
            Arg::new("lifetime")
                .long("lifetime")
                .value_parser(value_parser!(u64).range(1..))
                .help("Stop automatically after this many seconds; by default the simulator runs until the window is closed or Ctrl+C"),
        )
        .arg(
            Arg::new("manual-clock")
                .long("manual-clock")
                .action(ArgAction::SetTrue)
                .help("Advance virtual time only through operator actions (deterministic tests)"),
        )
        .arg(
            Arg::new("port")
                .long("port")
                .default_value("28900")
                .value_parser(value_parser!(u16))
                .help("Device WSS port; 0 chooses a free test port"),
        )
        .arg(
            Arg::new("no-discovery")
                .long("no-discovery")
                .action(ArgAction::SetTrue)
                .help("Disable UDP discovery for isolated protocol tests"),
        )
        .arg(
            Arg::new("studio-discovery")
                .long("studio-discovery")
                .action(ArgAction::SetTrue)
                .hide(true),
        )
        .arg(
            Arg::new("studio-multicast")
                .long("studio-multicast")
                .action(ArgAction::SetTrue)
                .hide(true),
        )
        .arg(
            Arg::new("no-studio-events")
                .long("no-studio-events")
                .action(ArgAction::SetTrue)
                .help("Use model diagnostic events instead of Studio notifications"),
        )
        .arg(
            Arg::new("studio-events")
                .long("studio-events")
                .action(ArgAction::SetTrue)
                .hide(true),
        )
        .arg(
            Arg::new("record-wire")
                .long("record-wire")
                .action(ArgAction::SetTrue)
                .help("Retain bounded private exact protocol payloads"),
        )
}
fn network_address(value: &str) -> Result<Ipv4Addr, String> {
    value
        .parse()
        .map_err(|error| format!("invalid network addresses: {error}"))
}

fn network(m: &ArgMatches) -> Result<(Ipv4Addr, Ipv4Addr, bool), String> {
    let loopback = m.get_flag("loopback");
    let legacy = m.get_one::<Ipv4Addr>("bind-address").is_some()
        || m.get_one::<Ipv4Addr>("advertise-address").is_some()
        || m.get_flag("studio-multicast");
    if legacy && (loopback || m.get_one::<Ipv4Addr>("address").is_some()) {
        return Err("use either public network options or legacy network options".into());
    }
    let bind = m
        .get_one::<Ipv4Addr>("bind-address")
        .copied()
        .unwrap_or(if loopback || legacy {
            Ipv4Addr::LOCALHOST
        } else {
            Ipv4Addr::UNSPECIFIED
        });
    let advertise = if let Some(ip) = m
        .get_one::<Ipv4Addr>("advertise-address")
        .or(m.get_one("address"))
    {
        *ip
    } else if !bind.is_unspecified() {
        bind
    } else if legacy {
        return Err("wildcard bind requires --advertise-address".into());
    } else {
        #[cfg(not(target_os = "linux"))]
        return Err(
            "automatic interface selection is unsupported on this platform; use --loopback or an explicit assigned address".into(),
        );
        #[cfg(target_os = "linux")]
        {
            let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).map_err(|e| e.to_string())?;
            if socket.connect((Ipv4Addr::new(192, 0, 2, 1), 9)).is_ok() {
                match socket.local_addr().map_err(|e| e.to_string())?.ip() {
                    std::net::IpAddr::V4(ip) => ip,
                    _ => return Err("no local IPv4 address".into()),
                }
            } else {
                // Host-only VM networks need not have a default route.
                crate::discovery::interfaces()?
                    .into_iter()
                    .next()
                    .ok_or("no active IPv4 interface; use --loopback for an isolated run")?
            }
        }
    };
    if advertise.is_unspecified()
        || advertise.is_multicast()
        || advertise.is_broadcast()
        || bind.is_multicast()
        || bind.is_broadcast()
        || (!bind.is_unspecified() && bind != advertise)
    {
        return Err("invalid local bind/advertise addresses".into());
    }
    let multicast = if legacy {
        if m.get_flag("studio-multicast")
            && (!m.get_flag("studio-discovery")
                || m.get_flag("no-discovery")
                || !bind.is_unspecified())
        {
            return Err(
                "--studio-multicast requires --studio-discovery and --bind-address 0.0.0.0".into(),
            );
        }
        m.get_flag("studio-multicast")
    } else {
        !loopback && !m.get_flag("no-discovery")
    };
    UdpSocket::bind((advertise, 0))
        .map_err(|e| format!("advertised address is not assigned locally: {e}"))?;
    Ok((bind, advertise, multicast))
}

/// Print one line to stdout. A reader that closed early (`| head`) is not an
/// error, so piping operator output never panics.
pub(crate) fn print_line(line: impl std::fmt::Display) -> Result<(), String> {
    use std::io::Write;
    let mut out = std::io::stdout().lock();
    match writeln!(out, "{line}").and_then(|()| out.flush()) {
        Err(error) if error.kind() != std::io::ErrorKind::BrokenPipe => Err(error.to_string()),
        _ => Ok(()),
    }
}

pub fn run() -> Result<(), String> {
    let m = parser().get_matches();
    if let Some(op) = m.subcommand_matches("operator") {
        let path = op.get_one::<PathBuf>("ready").ok_or("Missing ready file")?;
        let metadata = std::fs::symlink_metadata(path).map_err(|e| e.to_string())?;
        if !metadata.is_file() {
            return Err("Ready file must be regular".into());
        }
        let ready: Value = serde_json::from_slice(&std::fs::read(path).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
        let port = ready["operator_port"]
            .as_u64()
            .and_then(|n| u16::try_from(n).ok())
            .filter(|p| *p > 0)
            .ok_or("Invalid operator port")?;
        let (name, args) = op.subcommand().ok_or("Missing operator command")?;
        let command = match name {
            "move" => {
                json!({"action":"move","units":"mm","x":args.get_one::<f64>("x"),"y":args.get_one::<f64>("y")})
            }
            "distance" => {
                json!({"action":"distance","units":"mm","value":args.get_one::<f64>("mm")})
            }
            "advance" => json!({"action":"advance","ms":args.get_one::<u64>("ms")}),
            "request" => crate::wire::parse(
                args.get_one::<String>("json")
                    .ok_or("Missing JSON")?
                    .as_bytes(),
            )?,
            _ => json!({"action":name}),
        };
        let result = crate::operator::request(port, command)?;
        print_line(&result)?;
        return if result["ok"] == true {
            Ok(())
        } else {
            Err(result["error"]
                .as_str()
                .unwrap_or("Operator refused")
                .into())
        };
    }
    let gui = !m.get_flag("cli");
    #[cfg(not(all(target_os = "linux", feature = "desktop")))]
    if gui {
        return Err(
            "the native simulator window requires Linux and the desktop feature; use --cli for headless operation".into(),
        );
    }
    let (bind, advertise, multicast) = network(&m).unwrap_or_else(|error| {
        parser()
            .error(
                clap::error::ErrorKind::ValueValidation,
                format!("invalid network addresses: {error}"),
            )
            .exit()
    });
    let output = m.get_one::<PathBuf>("output").cloned().unwrap_or_else(|| {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("target/simulator")
            .join(format!(
                "rust-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs()
            ))
    });
    let config = Config {
        output: std::path::absolute(output).map_err(|e| e.to_string())?,
        lifetime: m.get_one::<u64>("lifetime").copied(),
        port: *m.get_one("port").unwrap(),
        bind,
        advertise,
        automatic_network: !m.get_flag("loopback")
            && m.get_one::<Ipv4Addr>("address").is_none()
            && m.get_one::<Ipv4Addr>("bind-address").is_none()
            && m.get_one::<Ipv4Addr>("advertise-address").is_none()
            && !m.get_flag("studio-multicast"),
        discovery: !m.get_flag("no-discovery"),
        multicast,
        studio_events: !m.get_flag("no-studio-events"),
        record_wire: gui || m.get_flag("record-wire"),
        gui,
        manual_clock: m.get_flag("manual-clock"),
    };
    crate::resource_diagnostics::validate_startup(
        m.get_flag("resource-diagnostics"),
        m.get_flag("loopback"),
        gui,
    )?;
    if m.get_flag("resource-diagnostics") {
        crate::resource_diagnostics::enable()?;
    }
    let operator_reply_hold = m.get_flag("operator-reply-hold");
    if operator_reply_hold && !m.get_flag("loopback") {
        return Err("Operator reply fixture requires explicit --loopback".into());
    }
    let shutdown = Arc::new(AtomicBool::new(false));
    let stop = shutdown.clone();
    let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel(1);
    let output = config.output.clone();
    #[cfg(all(target_os = "linux", feature = "desktop"))]
    let manual_clock = config.manual_clock;
    // This runtime owns both server work and GUI preview client IO. Its normal
    // Drop drains blocking jobs before the existing worker join can succeed.
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    #[cfg(all(target_os = "linux", feature = "desktop"))]
    let preview_runtime = runtime.handle().clone();
    let worker = std::thread::spawn(move || {
        runtime.block_on(crate::runtime::run_with_operator_reply_hold(
            config,
            stop,
            ready_tx,
            operator_reply_hold,
        ))
    });
    let ready = match ready_rx.recv_timeout(std::time::Duration::from_secs(15)) {
        Ok(port) => port,
        Err(error) => {
            shutdown.store(true, Ordering::SeqCst);
            // Preserve startup diagnostics and finalization before main exits.
            worker
                .join()
                .map_err(|_| "Simulator runtime panicked".to_owned())??;
            return Err(format!("Simulator startup failed: {error}"));
        }
    };
    #[cfg(all(target_os = "linux", feature = "desktop"))]
    let result = if gui {
        crate::ui::run_with_preview_receipts(
            ready,
            output,
            shutdown.clone(),
            manual_clock,
            operator_reply_hold,
            preview_runtime,
        )
    } else {
        Ok(())
    };
    #[cfg(not(all(target_os = "linux", feature = "desktop")))]
    let result: Result<(), String> = {
        let _ = (ready, output);
        Ok(())
    };
    if gui {
        shutdown.store(true, Ordering::SeqCst)
    }
    let runtime_result = worker
        .join()
        .map_err(|_| "Simulator runtime panicked".to_owned())?;
    result.and(runtime_result)
}

#[cfg(test)]
mod tests {
    #[test]
    fn commands_are_valid_and_gui_is_the_default() {
        super::parser().debug_assert();
        let gui = super::parser().try_get_matches_from(["simulator"]).unwrap();
        assert!(!gui.get_flag("cli"));
        let headless = super::parser()
            .try_get_matches_from(["simulator", "--cli"])
            .unwrap();
        assert!(headless.get_flag("cli"));
        assert!(
            super::parser()
                .try_get_matches_from(["simulator", "operator", "--ready", "ready.json", "query"])
                .is_ok()
        );
    }

    #[test]
    fn manual_runs_have_no_lifetime_and_tests_can_set_any() {
        let lifetime = |args: &[&str]| {
            super::parser()
                .try_get_matches_from(args)
                .map(|m| m.get_one::<u64>("lifetime").copied())
        };
        assert_eq!(lifetime(&["simulator", "--cli"]).unwrap(), None);
        assert_eq!(
            lifetime(&["simulator", "--cli", "--lifetime", "30000"]).unwrap(),
            Some(30_000)
        );
        assert!(lifetime(&["simulator", "--cli", "--lifetime", "0"]).is_err());
    }

    #[test]
    fn explicit_loopback_needs_no_interface_enumeration() {
        let arguments = super::parser()
            .try_get_matches_from(["simulator", "--cli", "--loopback"])
            .unwrap();
        let (bind, advertise, multicast) = super::network(&arguments).unwrap();
        assert_eq!(bind, std::net::Ipv4Addr::LOCALHOST);
        assert_eq!(advertise, std::net::Ipv4Addr::LOCALHOST);
        assert!(!multicast);
    }

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn automatic_interface_selection_refuses_without_platform_support() {
        let arguments = super::parser()
            .try_get_matches_from(["simulator", "--cli"])
            .unwrap();
        assert!(
            super::network(&arguments)
                .unwrap_err()
                .contains("automatic interface selection is unsupported")
        );
    }
}
