//! Shared-controller/CLI/MCP simulator acceptance. No GUI actions are claimed.
use clap::Parser;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    os::{
        fd::OwnedFd,
        unix::{fs::PermissionsExt, net::UnixStream},
    },
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const SCENARIOS: [&str; 8] = [
    "finish",
    "controller-stop",
    "operator-stop",
    "fault-disconnect",
    "fault-refuse",
    "fault-late",
    "fault-wrong-id",
    "adapter-controls",
];
#[derive(Parser)]
struct Args {
    #[arg(long)]
    simulator: PathBuf,
    #[arg(long)]
    workflow: PathBuf,
    #[arg(long)]
    cli: PathBuf,
    #[arg(long)]
    mcp: PathBuf,
    #[arg(long)]
    output: PathBuf,
    #[arg(long, default_value = "all")]
    scenario: String,
    #[arg(long, hide = true)]
    child_namespace: Option<String>,
}
struct Reap(Child);
impl Drop for Reap {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
fn ensure(ok: bool, message: impl Into<String>) -> Result<()> {
    if ok {
        Ok(())
    } else {
        Err(message.into().into())
    }
}
fn sha(path: &Path) -> Result<String> {
    Ok(format!("{:x}", Sha256::digest(fs::read(path)?)))
}
fn bounded_wait(child: &mut Child, duration: Duration) -> Result<std::process::ExitStatus> {
    let end = Instant::now() + duration;
    loop {
        if let Some(s) = child.try_wait()? {
            return Ok(s);
        }
        if Instant::now() >= end {
            return Err("child deadline".into());
        }
        thread::sleep(Duration::from_millis(20));
    }
}
fn json(path: &Path) -> Result<Value> {
    let bytes = fs::read(path)?;
    ensure(bytes.len() <= 1024 * 1024, "JSON over budget")?;
    Ok(serde_json::from_slice(&bytes)?)
}
fn write_json(path: &Path, value: &Value) -> Result<()> {
    fs::write(path, serde_json::to_vec_pretty(value)?)?;
    Ok(())
}
fn invoke(
    binary: &Path,
    args: &[&str],
    input: &str,
    out: &Path,
    sequence: &mut u64,
) -> Result<String> {
    *sequence += 1;
    let prefix = out.join(format!("adapter-{sequence}"));
    let stdout = prefix.with_extension("stdout");
    let mut child = Reap(
        Command::new(binary)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(fs::File::create(&stdout)?)
            .stderr(fs::File::create(prefix.with_extension("stderr"))?)
            .spawn()?,
    );
    child
        .0
        .stdin
        .take()
        .ok_or("stdin")?
        .write_all(input.as_bytes())?;
    let status = bounded_wait(&mut child.0, Duration::from_secs(8))?;
    ensure(status.success(), format!("adapter exit {status}"))?;
    ensure(
        fs::metadata(&stdout)?.len() <= 1024 * 1024,
        "adapter output over budget",
    )?;
    Ok(fs::read_to_string(stdout)?)
}
struct Adapters<'a> {
    args: &'a Args,
    socket: String,
    sequence: u64,
}
impl Adapters<'_> {
    fn cli(&mut self, action: &str, arguments: Value, allow_error: bool) -> Result<Value> {
        let output = invoke(
            &self.args.cli,
            &["--socket", &self.socket, "stream"],
            &(serde_json::to_string(&json!({"action":action,"arguments":arguments}))? + "\n"),
            &self.args.output,
            &mut self.sequence,
        )?;
        let value: Value = serde_json::from_str(&output)?;
        ensure(
            allow_error || value["ok"] == true,
            format!("CLI {action}: {value}"),
        )?;
        Ok(value)
    }
    fn mcp(&mut self, action: &str, arguments: Value) -> Result<Value> {
        let messages = [
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"simulator-workflow-check","version":"1"}}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":action,"arguments":arguments}}),
        ];
        let mut input = String::new();
        for message in messages {
            input.push_str(&serde_json::to_string(&message)?);
            input.push('\n');
        }
        let output = invoke(
            &self.args.mcp,
            &["--socket", &self.socket],
            &input,
            &self.args.output,
            &mut self.sequence,
        )?;
        let replies: Vec<Value> = output
            .lines()
            .map(serde_json::from_str)
            .collect::<std::result::Result<_, _>>()?;
        let matches: Vec<_> = replies.iter().filter(|v| v["id"] == 2).collect();
        ensure(matches.len() == 1, "MCP response ID count")?;
        ensure(
            matches[0]["jsonrpc"] == "2.0" && matches[0]["error"].is_null(),
            "MCP RPC error",
        )?;
        Ok(matches[0]["result"].clone())
    }
    fn status(&mut self) -> Result<Value> {
        Ok(self.cli("processing_status", json!({}), false)?["result"].clone())
    }
    fn mcp_status(&mut self) -> Result<Value> {
        let r = self.mcp("processing_status", json!({}))?;
        ensure(r["isError"] == false, format!("MCP status {r}"))?;
        Ok(r["structuredContent"]["result"].clone())
    }
}
fn event(reader: &mut BufReader<UnixStream>, deadline: Instant) -> Result<Value> {
    let remaining = deadline
        .checked_duration_since(Instant::now())
        .ok_or("example event deadline")?;
    reader.get_ref().set_read_timeout(Some(remaining))?;
    let mut bytes = Vec::new();
    std::io::Read::by_ref(reader)
        .take(1024 * 1024 + 1)
        .read_until(b'\n', &mut bytes)?;
    ensure(
        bytes.len() <= 1024 * 1024 && bytes.last() == Some(&b'\n'),
        "missing/oversized example event",
    )?;
    Ok(serde_json::from_slice(&bytes)?)
}
fn recorded_event(
    reader: &mut BufReader<UnixStream>,
    deadline: Instant,
    out: &Path,
) -> Result<Value> {
    let value = event(reader, deadline)?;
    let mut log = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(out.join("example-events.jsonl"))?;
    writeln!(log, "{}", serde_json::to_string(&value)?)?;
    Ok(value)
}
fn scenario(args: &Args) -> Result<Value> {
    let simout = args.output.join("simulator");
    // WR-04 operator-stop qualifies uncorroborated idle as interrupted. A
    // task-bound WORK_STOPED event instead proves stopped. Preserve that case's
    // original dialect; finish needs task-bound completion (16 October evidence).
    let studio_events = args.scenario != "operator-stop";
    let mut sim = Reap(
        Command::new(&args.simulator)
            .args([
                "--cli",
                "--manual-clock",
                "--loopback",
                "--port",
                "0",
                "--no-discovery",
                if studio_events {
                    "--studio-events"
                } else {
                    "--no-studio-events"
                },
                "--lifetime",
                "180",
                "--output",
            ])
            .arg(&simout)
            .stdin(Stdio::null())
            .stdout(fs::File::create(args.output.join("simulator.stdout"))?)
            .stderr(fs::File::create(args.output.join("simulator.stderr"))?)
            .spawn()?,
    );
    let end = Instant::now() + Duration::from_secs(15);
    let ready = loop {
        if let Ok(v) = json(&simout.join("ready.json")) {
            break v;
        }
        ensure(sim.0.try_wait()?.is_none(), "simulator exited before ready")?;
        ensure(Instant::now() < end, "simulator readiness deadline")?;
        thread::sleep(Duration::from_millis(50));
    };
    ensure(
        ready["clock_mode"] == "manual"
            && ready["studio_events"] == studio_events
            && ready["bind_address"] == "127.0.0.1",
        "simulator startup mismatch",
    )?;
    let profile = simout.join("guest.json");
    ensure(
        ready["guest_profile"] == profile.to_str().ok_or("profile path")?,
        "profile mismatch",
    )?;
    let gate = args.output.join("continue");
    ensure(!gate.exists(), "fresh gate required")?;
    let (read, write) = UnixStream::pair()?;
    let mut example = Reap(
        Command::new(&args.workflow)
            .arg(&profile)
            .arg(&gate)
            .arg(&args.scenario)
            .stdin(Stdio::null())
            .stdout(Stdio::from(OwnedFd::from(write)))
            .stderr(fs::File::create(args.output.join("example.stderr"))?)
            .spawn()?,
    );
    let mut reader = BufReader::new(read);
    let deadline = Instant::now() + Duration::from_secs(150);
    let first = recorded_event(&mut reader, deadline, &args.output)?;
    ensure(first["event"] == "socket", format!("first event {first}"))?;
    let second = recorded_event(&mut reader, deadline, &args.output)?;
    ensure(
        second["event"] == "configured_wait",
        format!("second event {second}"),
    )?;
    let socket = second["socket"].as_str().ok_or("socket event")?.to_owned();
    ensure(first["path"] == socket, "socket events disagree")?;
    let mut adapters = Adapters {
        args,
        socket,
        sequence: 0,
    };
    let configured = adapters.status()?;
    let configured_mcp = adapters.mcp_status()?;
    ensure(
        configured["state"] == "prepared"
            && configured == configured_mcp
            && configured == second["processing"],
        "prepared adapter/example mismatch",
    )?;
    let mut receipt = json!({"mode":"shared_controller_simulated_cut","scenario":args.scenario,"profile":profile,"configured":{"example":second,"cli":configured,"mcp":configured_mcp},"limits":["Controller and real CLI/MCP protocol acceptance; no GUI or physical-output claim"]});
    receipt["studio_events"] = json!(studio_events);
    if args.scenario == "finish" {
        let start = Instant::now();
        let mut reads = 0;
        let mut pairs = 1;
        while start.elapsed() < Duration::from_secs(66) {
            let current = adapters.status()?;
            ensure(
                current == configured,
                "prepared status changed before Start",
            )?;
            reads += 1;
            if reads % 5 == 0 {
                ensure(adapters.mcp_status()? == current, "MCP prepared mismatch")?;
                pairs += 1;
            }
            thread::sleep(Duration::from_millis(900));
        }
        ensure(
            start.elapsed() >= Duration::from_secs(65) && reads > 32,
            "insufficient real sustained wait",
        )?;
        receipt["sustained_pre_start"] = json!({"elapsed_seconds":start.elapsed().as_secs_f64(),"cli_status_reads":reads,"cli_mcp_equal_pairs":pairs,"state":"prepared"});
    }
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&gate)?;
    let mut terminal = recorded_event(&mut reader, deadline, &args.output)?;
    if args.scenario == "adapter-controls" {
        ensure(terminal["event"] == "working", "expected working event")?;
        let binding = json!({"attempt_id":second["attempt_id"],"expected_connection_epoch":second["epoch"],"command":"pause"});
        let mut stale = binding.clone();
        stale["attempt_id"] = json!(
            second["attempt_id"]
                .as_u64()
                .ok_or("attempt ID")?
                .checked_add(1)
                .ok_or("attempt overflow")?
        );
        let stale_cli = adapters.cli("processing_command", stale.clone(), true)?;
        let stale_mcp = adapters.mcp("processing_command", stale)?;
        ensure(
            stale_cli["ok"] == false
                && stale_cli["code"] == "processing_changed"
                && stale_mcp["isError"] == true
                && stale_mcp["structuredContent"]["code"] == "processing_changed",
            "stale binding refusal mismatch",
        )?;
        let pause = adapters.cli("processing_command", binding.clone(), false)?;
        let end = Instant::now() + Duration::from_secs(10);
        let paused = loop {
            let s = adapters.status()?;
            if s["state"] == "paused" {
                break s;
            }
            ensure(Instant::now() < end, "CLI Pause not observed")?;
            thread::sleep(Duration::from_millis(100));
        };
        let paused_mcp = adapters.mcp_status()?;
        let mut a = paused.clone();
        let mut b = paused_mcp.clone();
        a.as_object_mut().ok_or("paused object")?.remove("elapsed");
        b.as_object_mut()
            .ok_or("MCP paused object")?
            .remove("elapsed");
        ensure(
            a == b
                && paused["elapsed"]["basis"] == paused_mcp["elapsed"]["basis"]
                && paused_mcp["elapsed"]["elapsed_ms"]
                    .as_u64()
                    .ok_or("MCP elapsed")?
                    >= paused["elapsed"]["elapsed_ms"]
                        .as_u64()
                        .ok_or("CLI elapsed")?,
            "paused adapters disagree",
        )?;
        let mut stop = binding;
        stop["command"] = json!("stop");
        let stopped = adapters.mcp("processing_command", stop)?;
        ensure(stopped["isError"] == false, "MCP Stop refused")?;
        receipt["adapter_commands"] = json!({"stale_cli":stale_cli,"stale_mcp":stale_mcp,"cli_pause":pause,"paused_cli":paused,"paused_mcp":paused_mcp,"mcp_stop":stopped});
        terminal = recorded_event(&mut reader, deadline, &args.output)?;
    }
    let expected = match args.scenario.as_str() {
        "finish" => "finished",
        "controller-stop" | "adapter-controls" => "stopped",
        "operator-stop" => "interrupted",
        _ => "unknown",
    };
    ensure(
        terminal["event"]
            == if args.scenario == "finish" {
                "finished"
            } else {
                "terminal"
            },
        format!("terminal event {terminal}"),
    )?;
    let terminal_cli = adapters.status()?;
    let terminal_mcp = adapters.mcp_status()?;
    ensure(
        terminal_cli["state"] == expected
            && terminal_cli == terminal_mcp
            && terminal_cli == terminal["processing"],
        "terminal exact state disagreement",
    )?;
    if args.scenario == "finish" {
        ensure(
            terminal_cli["elapsed"]["basis"]
                == "host_monotonic_since_first_working_including_pauses",
            "elapsed provenance",
        )?;
        thread::sleep(Duration::from_millis(350));
        ensure(
            adapters.status()? == terminal_cli,
            "terminal elapsed did not freeze",
        )?;
    }
    receipt["terminal"] = json!({"example":terminal,"cli":terminal_cli,"mcp":terminal_mcp});
    if args.scenario.starts_with("fault-") {
        let recovery = recorded_event(&mut reader, deadline, &args.output)?;
        ensure(recovery["event"] == "recovered", "recovery event missing")?;
        let cli = adapters.cli("device_connection", json!({}), false)?["result"].clone();
        let mcp = adapters.mcp("device_connection", json!({}))?;
        ensure(
            mcp["isError"] == false
                && cli == recovery["connection"]
                && mcp["structuredContent"]["result"] == cli,
            "recovered connection mismatch",
        )?;
        receipt["recovered"] = json!({"example":recovery,"cli":cli,"mcp":mcp});
    }
    ensure(
        bounded_wait(&mut example.0, Duration::from_secs(5))?.success(),
        "example nonzero exit",
    )?;
    // Graceful simulator shutdown; namespace retirement remains the failure backstop.
    let port = ready["operator_port"].as_u64().ok_or("operator port")?;
    let address = std::net::SocketAddr::from(([127, 0, 0, 1], u16::try_from(port)?));
    let mut stream = std::net::TcpStream::connect_timeout(&address, Duration::from_secs(3))?;
    stream.set_write_timeout(Some(Duration::from_secs(3)))?;
    stream.write_all(b"{\"action\":\"shutdown\"}\n")?;
    ensure(
        bounded_wait(&mut sim.0, Duration::from_secs(5))?.success(),
        "simulator nonzero exit",
    )?;
    receipt["status"] = json!("passed");
    Ok(receipt)
}
fn main() -> Result<()> {
    let mut args = Args::parse();
    ensure(
        args.scenario == "all" || SCENARIOS.contains(&args.scenario.as_str()),
        "unsupported scenario",
    )?;
    if let Some(parent) = &args.child_namespace {
        ensure(
            std::fs::read_link("/proc/self/ns/net")?.to_string_lossy() != *parent,
            "private network namespace required",
        )?;
        let interfaces = Command::new("ip").args(["-j", "link", "show"]).output()?;
        ensure(interfaces.status.success(), "ip link failed")?;
        let links: Value = serde_json::from_slice(&interfaces.stdout)?;
        ensure(
            links.as_array().is_some_and(|v| v.len() == 1) && links[0]["ifname"] == "lo",
            "fresh lone-loopback namespace required",
        )?;
        ensure(
            Command::new("ip")
                .args(["link", "set", "lo", "up"])
                .status()?
                .success(),
            "loopback setup failed",
        )?;
        ensure(args.scenario != "all", "child requires one scenario")?;
        let result = scenario(&args);
        let receipt = match &result {
            Ok(v) => v.clone(),
            Err(e) => json!({"status":"failed","scenario":args.scenario,"error":e.to_string()}),
        };
        write_json(&args.output.join("example-receipt.json"), &receipt)?;
        return result.map(|_| ());
    }
    for path in [
        &mut args.simulator,
        &mut args.workflow,
        &mut args.cli,
        &mut args.mcp,
    ] {
        *path = path.canonicalize()?;
        ensure(path.is_file(), "binary is not a file")?;
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .ok_or("root")?
        .canonicalize()?;
    let parent = args
        .output
        .parent()
        .ok_or("output parent")?
        .canonicalize()?;
    ensure(
        parent.starts_with(root.join("target")),
        "output must be under repository target on SSD",
    )?;
    args.output = parent.join(args.output.file_name().ok_or("output filename")?);
    fs::create_dir(&args.output)?;
    let pins = json!({"simulator":{"path":args.simulator,"sha256":sha(&args.simulator)?},"workflow":{"path":args.workflow,"sha256":sha(&args.workflow)?},"cli":{"path":args.cli,"sha256":sha(&args.cli)?},"mcp":{"path":args.mcp,"sha256":sha(&args.mcp)?}});
    write_json(&args.output.join("pins.json"), &pins)?;
    let mut results = Vec::new();
    for (index, name) in SCENARIOS
        .iter()
        .enumerate()
        .filter(|(_, s)| args.scenario == "all" || args.scenario == **s)
    {
        let out = args.output.join(name);
        fs::create_dir(&out)?;
        // Keep Unix-domain socket paths short independently of evidence directory names.
        let private = root.join(format!(".w{:x}{index}", std::process::id()));
        // unshare -U -r maps this process to UID0 in the child. Include the
        // complete session suffix, not merely the runtime directory length.
        let socket_bytes = private
            .join(format!(
                "lasercraft-0/session-{}/control.sock",
                "0".repeat(32)
            ))
            .as_os_str()
            .as_encoded_bytes()
            .len();
        ensure(
            socket_bytes <= 107,
            format!("private session socket path would require {socket_bytes} bytes"),
        )?;
        fs::create_dir(&private)?;
        fs::set_permissions(&private, fs::Permissions::from_mode(0o700))?;
        for name in ["home", "config", "cache", "data", "tmp"] {
            let path = private.join(name);
            fs::create_dir(&path)?;
            fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
        }
        let mut child = Reap(
            Command::new("unshare")
                .args(["-Urnpf", "--kill-child", "--"])
                .arg(std::env::current_exe()?)
                .arg("--child-namespace")
                .arg(fs::read_link("/proc/self/ns/net")?)
                .arg("--scenario")
                .arg(name)
                .arg("--simulator")
                .arg(&args.simulator)
                .arg("--workflow")
                .arg(&args.workflow)
                .arg("--cli")
                .arg(&args.cli)
                .arg("--mcp")
                .arg(&args.mcp)
                .arg("--output")
                .arg(&out)
                .env("HOME", private.join("home"))
                .env("XDG_RUNTIME_DIR", &private)
                .env("XDG_CONFIG_HOME", private.join("config"))
                .env("XDG_CACHE_HOME", private.join("cache"))
                .env("XDG_DATA_HOME", private.join("data"))
                .env("TMPDIR", private.join("tmp"))
                .env_remove("DISPLAY")
                .env_remove("WAYLAND_DISPLAY")
                .env_remove("DBUS_SESSION_BUS_ADDRESS")
                .stdin(Stdio::null())
                .stdout(fs::File::create(out.join("driver.stdout"))?)
                .stderr(fs::File::create(out.join("driver.stderr"))?)
                .spawn()?,
        );
        let status = bounded_wait(&mut child.0, Duration::from_secs(180));
        if status.is_err() {
            child.0.kill()?;
            child.0.wait()?;
        }
        let success = status.as_ref().is_ok_and(|s| s.success());
        // Namespace init exit kills its descendants; remove only our own private tree.
        fs::remove_dir_all(&private)?;
        results.push(json!({"scenario":name,"success":success,"exit":status.as_ref().ok().and_then(|s|s.code()),"error":status.as_ref().err().map(ToString::to_string),"namespace_leader_reaped":true,"private_runtime_removed":!private.exists()}));
        write_json(
            &args.output.join("results.json"),
            &json!({"results":results,"pins":pins}),
        )?;
        ensure(
            success,
            format!("scenario {name} failed; see {}", out.display()),
        )?;
    }
    for (label, path) in [
        ("simulator", &args.simulator),
        ("workflow", &args.workflow),
        ("cli", &args.cli),
        ("mcp", &args.mcp),
    ] {
        ensure(
            pins[label]["sha256"] == sha(path)?,
            format!("{label} binary changed during run"),
        )?;
    }
    println!(
        "{}",
        serde_json::to_string(
            &json!({"status":"passed","scenarios":results.len(),"output":args.output})
        )?
    );
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn event_reader_accepts_one_record_and_refuses_closed_stream() {
        let (read, mut write) = UnixStream::pair().unwrap();
        write.write_all(b"{}\n").unwrap();
        let mut reader = BufReader::new(read);
        assert_eq!(
            event(&mut reader, Instant::now() + Duration::from_secs(1)).unwrap(),
            json!({})
        );
        drop(write);
        assert!(event(&mut reader, Instant::now() + Duration::from_secs(1)).is_err());
    }
    #[test]
    fn event_reader_bounds_silent_peer() {
        let (read, _write) = UnixStream::pair().unwrap();
        let mut reader = BufReader::new(read);
        assert!(event(&mut reader, Instant::now() + Duration::from_millis(30)).is_err());
    }
}
