use clap::Parser;
use rand::Rng;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicI32, AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use lasercraft_verification::support::capture;
#[path = "window_close.rs"]
mod window_close;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
static COMMAND_SEQUENCE: AtomicU64 = AtomicU64::new(0);
static CANCELLED_SIGNAL: AtomicI32 = AtomicI32::new(0);

extern "C" fn mark_cancelled(signal: libc::c_int) {
    CANCELLED_SIGNAL.store(signal, Ordering::SeqCst);
}

fn install_signal_handlers() -> Result<()> {
    // SAFETY: the C signal handler only writes a lock-free atomic value.
    unsafe {
        if libc::signal(
            libc::SIGINT,
            mark_cancelled as *const () as libc::sighandler_t,
        ) == libc::SIG_ERR
            || libc::signal(
                libc::SIGTERM,
                mark_cancelled as *const () as libc::sighandler_t,
            ) == libc::SIG_ERR
        {
            return Err(io::Error::last_os_error().into());
        }
    }
    Ok(())
}

fn check_cancelled() -> Result<()> {
    let signal = CANCELLED_SIGNAL.load(Ordering::SeqCst);
    if signal != 0 {
        return Err(err(format!("cancelled by signal {signal}")));
    }
    Ok(())
}

#[derive(Parser, Debug)]
#[command(about = "Run GPUI and its simulator on an owned private X11 session")]
struct Args {
    #[arg(long)]
    output: PathBuf,
    #[arg(long)]
    binary: PathBuf,
    #[arg(long)]
    simulator: PathBuf,
    #[arg(long)]
    driver: Option<PathBuf>,
    #[arg(long = "driver-arg")]
    driver_args: Vec<String>,
    #[arg(long)]
    restart_between_stages: bool,
    #[arg(long)]
    discoverable_simulator: bool,
    #[arg(long, default_value_t = 1100)]
    width: u32,
    #[arg(long, default_value_t = 740)]
    height: u32,
    #[arg(long, default_value_t = 900)]
    max_seconds: u64,
    #[arg(long, default_value = "/usr/share/vulkan/icd.d/lvp_icd.json")]
    software_vulkan: PathBuf,
    #[arg(long, hide = true)]
    internal: bool,
}

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_path_buf()
}

fn err(message: impl Into<String>) -> Box<dyn std::error::Error> {
    io::Error::other(message.into()).into()
}

fn hash(path: &Path) -> Result<String> {
    let mut input = File::open(path)?;
    let mut digest = Sha256::new();
    let mut buffer = [0; 1024 * 1024];
    loop {
        check_cancelled()?;
        let count = input.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        digest.update(&buffer[..count]);
    }
    Ok(format!("{:x}", digest.finalize()))
}

fn pin_executable(source: &Path, destination: &Path) -> Result<String> {
    if fs::metadata(source)?.len() > 2 * 1024 * 1024 * 1024 {
        return Err(err(format!(
            "executable exceeds 2 GiB pin limit: {}",
            source.display()
        )));
    }
    let mut input = File::open(source)?;
    let mut output = File::create(destination)?;
    let mut digest = Sha256::new();
    let mut buffer = vec![0; 1024 * 1024];
    loop {
        check_cancelled()?;
        let count = input.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        output.write_all(&buffer[..count])?;
        digest.update(&buffer[..count]);
    }
    drop(output);
    fs::set_permissions(destination, fs::Permissions::from_mode(0o700))?;
    let copied_hash = format!("{:x}", digest.finalize());
    if hash(destination)? != copied_hash {
        return Err(err(format!(
            "pinned executable copy changed: {}",
            destination.display()
        )));
    }
    Ok(copied_hash)
}

fn require_executable(path: &Path, label: &str) -> Result<PathBuf> {
    let canonical = path.canonicalize()?;
    let metadata = fs::metadata(&canonical)?;
    if !metadata.is_file() || metadata.permissions().mode() & 0o111 == 0 {
        return Err(err(format!(
            "{label} is not an executable file: {}",
            path.display()
        )));
    }
    Ok(canonical)
}

fn find_program(name: &str) -> Result<PathBuf> {
    let search = env::var_os("PATH").ok_or_else(|| err("PATH is unset"))?;
    for dir in env::split_paths(&search) {
        let path = dir.join(name);
        if path.is_file() && fs::metadata(&path)?.permissions().mode() & 0o111 != 0 {
            return Ok(path);
        }
    }
    Err(err(format!("missing prerequisite: {name}")))
}

fn portal_program(name: &str) -> Result<PathBuf> {
    find_program(name).or_else(|_| require_executable(&Path::new("/usr/libexec").join(name), name))
}

fn available_memory_kib() -> Result<u64> {
    let meminfo = fs::read_to_string("/proc/meminfo")?;
    let line = meminfo
        .lines()
        .find(|line| line.starts_with("MemAvailable:"))
        .ok_or_else(|| err("MemAvailable is missing"))?;
    Ok(line
        .split_whitespace()
        .nth(1)
        .ok_or_else(|| err("bad MemAvailable"))?
        .parse()?)
}

fn socket_bytes(runtime: &Path) -> usize {
    runtime
        .join(format!(
            "lasercraft-{}/session-{}/control.sock",
            unsafe { libc::getuid() },
            "0".repeat(32)
        ))
        .as_os_str()
        .as_bytes()
        .len()
}

fn output_path(path: &Path, repository: &Path) -> Result<PathBuf> {
    let base = repository.join("target/native-e2e/runs");
    fs::create_dir_all(&base)?;
    let base = base.canonicalize()?;
    let parent = path
        .parent()
        .ok_or_else(|| err("output needs a parent directory"))?;
    let parent = parent.canonicalize()?;
    if parent != base || path.file_name().is_none() || path.exists() {
        return Err(err(
            "output must be a new direct child of target/native-e2e/runs",
        ));
    }
    Ok(parent.join(path.file_name().unwrap()))
}

fn check_namespace() -> Result<Value> {
    let parent_namespace = env::var("LASERCRAFT_PARENT_NET_NS")?;
    if fs::read_link("/proc/self/ns/net")?.to_string_lossy() == parent_namespace {
        return Err(err("runner is not in a private network namespace"));
    }
    let links: Value = serde_json::from_slice(
        &Command::new("ip")
            .args(["-j", "link", "show"])
            .output()?
            .stdout,
    )?;
    let interfaces = links
        .as_array()
        .ok_or_else(|| err("invalid link inventory"))?;
    if interfaces.len() != 1
        || interfaces[0]["ifname"] != "lo"
        || !interfaces[0]["flags"]
            .as_array()
            .is_some_and(|flags| flags.iter().any(|flag| flag == "UP"))
    {
        return Err(err(
            "private namespace must have only an UP loopback interface",
        ));
    }
    let routes = Command::new("ip").args(["-j", "route", "show"]).output()?;
    if !routes.status.success()
        || serde_json::from_slice::<Value>(&routes.stdout)?
            .as_array()
            .is_none_or(|list| !list.is_empty())
    {
        return Err(err(
            "private namespace has outbound routes or route check failed",
        ));
    }
    Ok(links)
}

fn private_dir(path: &Path) -> Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_dir()
        || metadata.file_type().is_symlink()
        || metadata.uid() != unsafe { libc::getuid() }
        || metadata.permissions().mode() & 0o777 != 0o700
    {
        return Err(err(format!(
            "private directory owner/mode mismatch: {}",
            path.display()
        )));
    }
    Ok(())
}

fn write_json(path: &Path, value: &Value) -> Result<()> {
    fs::write(path, format!("{}\n", serde_json::to_string_pretty(value)?))?;
    Ok(())
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

struct Owned {
    children: Vec<Child>,
    retired_groups: BTreeSet<usize>,
    runtime: PathBuf,
    output: PathBuf,
    env: BTreeMap<String, String>,
    app_args: Vec<String>,
}

impl Owned {
    fn new(runtime: PathBuf, output: PathBuf) -> Self {
        Self {
            children: Vec::new(),
            retired_groups: BTreeSet::new(),
            runtime,
            output,
            env: BTreeMap::new(),
            app_args: Vec::new(),
        }
    }

    fn spawn(&mut self, name: &str, program: &Path, args: &[String], pipe: bool) -> Result<usize> {
        check_cancelled()?;
        let log = File::create(self.output.join(format!("{name}.log")))?;
        let mut command = Command::new(program);
        command
            .args(args)
            .env_clear()
            .envs(&self.env)
            .stderr(Stdio::from(log));
        command.stdout(if pipe {
            Stdio::piped()
        } else {
            Stdio::from(File::create(self.output.join(format!("{name}.out")))?)
        });
        // SAFETY: setsid is async-signal-safe and gives every launched service an owned group.
        unsafe {
            command.pre_exec(|| {
                if libc::setsid() == -1 {
                    Err(io::Error::last_os_error())
                } else {
                    Ok(())
                }
            });
        }
        let child = command.spawn()?;
        let index = self.children.len();
        self.children.push(child);
        Ok(index)
    }

    fn line(&mut self, index: usize, timeout: Duration) -> Result<String> {
        let child = &mut self.children[index];
        let pipe = child
            .stdout
            .as_mut()
            .ok_or_else(|| err("missing startup pipe"))?;
        let fd = pipe.as_raw_fd();
        let mut pollfd = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        let deadline = Instant::now() + timeout;
        let mut bytes = Vec::new();
        loop {
            check_cancelled()?;
            let remaining = deadline.saturating_duration_since(Instant::now());
            let milliseconds = i32::try_from(remaining.as_millis()).unwrap_or(i32::MAX);
            if milliseconds == 0 {
                return Err(err("service startup line timed out"));
            }
            // SAFETY: pollfd points to one valid stack value and fd is owned by child stdout.
            let polled = unsafe { libc::poll(&mut pollfd, 1, milliseconds) };
            if polled < 0 && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                continue;
            }
            if polled <= 0 {
                return Err(err("service startup pipe timed out or failed"));
            }
            let mut byte = [0];
            pipe.read_exact(&mut byte)?;
            if byte[0] == b'\n' {
                break;
            }
            bytes.push(byte[0]);
            if bytes.len() > 4096 {
                return Err(err("service startup line too long"));
            }
        }
        Ok(String::from_utf8(bytes)?)
    }

    fn command(&self, program: &str, args: &[&str], timeout: Duration) -> Result<String> {
        check_cancelled()?;
        let sequence = COMMAND_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let stdout_path = self.output.join(format!(".command-{sequence}.stdout"));
        let stderr_path = self.output.join(format!(".command-{sequence}.stderr"));
        let mut command = Command::new(program);
        command
            .args(args)
            .env_clear()
            .envs(&self.env)
            .stdout(Stdio::from(File::create(&stdout_path)?))
            .stderr(Stdio::from(File::create(&stderr_path)?));
        // SAFETY: setsid is async-signal-safe and isolates command descendants for timeout cleanup.
        unsafe {
            command.pre_exec(|| {
                if libc::setsid() == -1 {
                    Err(io::Error::last_os_error())
                } else {
                    Ok(())
                }
            });
        }
        let mut child = command.spawn()?;
        let pid = child.id() as i32;
        let deadline = Instant::now() + timeout;
        let status = loop {
            if let Err(error) = check_cancelled() {
                // SAFETY: the helper created this distinct process group in pre_exec.
                unsafe {
                    libc::kill(-pid, libc::SIGKILL);
                }
                child.wait()?;
                return Err(error);
            }
            if let Some(status) = child.try_wait()? {
                break status;
            }
            if Instant::now() >= deadline {
                // SAFETY: the child created this distinct process group in pre_exec.
                unsafe {
                    libc::kill(-pid, libc::SIGKILL);
                }
                child.wait()?;
                return Err(err(format!(
                    "{program} timed out; output: {}",
                    stderr_path.display()
                )));
            }
            thread::sleep(Duration::from_millis(25));
        };
        if fs::metadata(&stdout_path)?.len() > 1_048_576
            || fs::metadata(&stderr_path)?.len() > 1_048_576
        {
            return Err(err(format!(
                "{program} output exceeded 1 MiB; inspect {}",
                self.output.display()
            )));
        }
        let stdout = fs::read(&stdout_path)?;
        let stderr = fs::read(&stderr_path)?;
        fs::remove_file(&stdout_path)?;
        fs::remove_file(&stderr_path)?;
        if !status.success() {
            return Err(err(format!(
                "{program} failed: {}",
                String::from_utf8_lossy(&stderr)
            )));
        }
        Ok(String::from_utf8(stdout)?.trim().to_owned())
    }

    fn xdo(&self, args: &[&str]) -> Result<String> {
        self.command("xdotool", args, Duration::from_secs(10))
    }

    fn screenshot(&self, window: &str, name: &str) -> Result<()> {
        let display = self
            .env
            .get("DISPLAY")
            .ok_or_else(|| err("missing DISPLAY"))?;
        capture::capture_window(display, window, &self.output.join(name))?;
        Ok(())
    }

    fn cleanup(&mut self) -> Result<Value> {
        let mut results = Vec::new();
        for (index, child) in self.children.iter_mut().enumerate().rev() {
            let pid = child.id() as i32;
            if self.retired_groups.contains(&index) {
                let status = child.wait()?;
                results.push(
                    json!({"pid":pid,"exit_code":status.code(),"group_absent":true,
                    "retired_after_verified_absence":true}),
                );
                continue;
            }
            // SAFETY: negative pid targets only the process group created by setsid above.
            unsafe {
                libc::kill(-pid, libc::SIGTERM);
            }
            let deadline = Instant::now() + Duration::from_secs(5);
            while Instant::now() < deadline {
                // Reap a stopped leader promptly so it no longer keeps its group visible.
                child.try_wait()?;
                if group_absent(pid) {
                    break;
                }
                thread::sleep(Duration::from_millis(100));
            }
            if !group_absent(pid) {
                // A child may outlive its group leader, including a portal helper.
                unsafe {
                    libc::kill(-pid, libc::SIGKILL);
                }
                for _ in 0..20 {
                    if group_absent(pid) {
                        break;
                    }
                    thread::sleep(Duration::from_millis(100));
                }
            }
            let status = child.wait()?;
            let absent = group_absent(pid);
            results.push(json!({"pid":pid,"exit_code":status.code(),"group_absent":absent}));
        }
        let all = results.iter().all(|entry| entry["group_absent"] == true);
        if all && self.runtime.exists() {
            private_dir(&self.runtime)?;
            fs::remove_dir_all(&self.runtime)?;
        }
        Ok(
            json!({"processes":results,"all_groups_absent":all,"runtime_removed":!self.runtime.exists()}),
        )
    }

    fn retire_group(&mut self, index: usize) -> Result<()> {
        let child = &mut self.children[index];
        let pid = child.id() as i32;
        if child.try_wait()?.is_none() || !group_absent(pid) {
            return Err(err(
                "owned process group is still active; cannot retire PID",
            ));
        }
        self.retired_groups.insert(index);
        Ok(())
    }
}

fn group_absent(pid: i32) -> bool {
    // SAFETY: signal zero only checks group existence.
    (unsafe { libc::kill(-pid, 0) }) == -1
        && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
}

fn wait_for_file(path: &Path, child: &mut Child, timeout: Duration) -> Result<()> {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        check_cancelled()?;
        if path.is_file() {
            return Ok(());
        }
        if let Some(status) = child.try_wait()? {
            return Err(err(format!("service exited before ready: {status}")));
        }
        thread::sleep(Duration::from_millis(100));
    }
    Err(err(format!("readiness timed out: {}", path.display())))
}

fn run(args: Args) -> Result<()> {
    let repository = root().canonicalize()?;
    let output = output_path(&args.output, &repository)?;
    if !(800..=3840).contains(&args.width)
        || !(560..=2160).contains(&args.height)
        || !(1..=1800).contains(&args.max_seconds)
    {
        return Err(err("viewport or deadline outside supported bounds"));
    }
    let available = available_memory_kib()?;
    if available < 2 * 1024 * 1024 {
        return Err(err("less than 2 GiB available memory"));
    }
    for name in ["Xvfb", "xdotool", "dbus-daemon", "ip"] {
        find_program(name)?;
    }
    let binary = require_executable(&args.binary, "GPUI binary")?;
    let simulator = require_executable(&args.simulator, "simulator")?;
    let driver = args
        .driver
        .as_ref()
        .map(|path| require_executable(path, "driver"))
        .transpose()?;
    if driver.as_ref().is_some_and(|path| {
        fs::metadata(path).is_ok_and(|metadata| metadata.len() > 64 * 1024 * 1024)
    }) {
        return Err(err("driver exceeds 64 MiB copy limit"));
    }
    validate_driver_request(
        driver.is_some(),
        &args.driver_args,
        args.restart_between_stages,
    )?;
    if !args.software_vulkan.is_file() {
        return Err(err("software Vulkan ICD missing"));
    }
    let interfaces = check_namespace()?;
    let runtime_name = format!(".w{:04x}", rand::rng().random::<u16>());
    let mut runtime = repository.join(&runtime_name);
    if socket_bytes(&runtime) > 107 {
        // Deep checkouts (CI runners) need a short socket directory elsewhere.
        runtime = Path::new("/tmp").join(format!("lc{runtime_name}"));
    }
    if socket_bytes(&runtime) > 107 || runtime.join("bus").as_os_str().as_bytes().len() > 107 {
        return Err(err("private Unix socket path exceeds 107 bytes"));
    }
    if runtime.exists() {
        return Err(err("private runtime collision"));
    }
    fs::create_dir(&output)?;
    fs::set_permissions(&output, fs::Permissions::from_mode(0o700))?;
    fs::create_dir(&runtime)?;
    fs::set_permissions(&runtime, fs::Permissions::from_mode(0o700))?;
    private_dir(&runtime)?;
    let mut receipt = json!({"status":"starting","started_unix":now_secs(),"shell":env::var("SHELL").ok(),
        "repository_revision":Command::new("git").args(["rev-parse","HEAD"]).current_dir(&repository).output().ok().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned()),
        "binary_source":binary,"simulator_source":simulator,"driver_source":driver,
        "memory_available_kib":available,"socket_path_bytes":socket_bytes(&runtime),"network_interfaces":interfaces,
        "network_policy":"private user/network namespace; loopback only; no routes; Xvfb TCP disabled",
        "viewport":[args.width,args.height],"actions":[],"limits":"X11 canary only; no Studio comparison or physical qualification"});
    let mut owned = Owned::new(runtime, output.clone());
    let work = (|| {
        let pinned_binary = output.join("binary-pin");
        let binary_hash = pin_executable(&binary, &pinned_binary)?;
        receipt["binary"] = json!(pinned_binary);
        receipt["binary_sha256"] = json!(binary_hash);
        let pinned_simulator = output.join("simulator-pin");
        let simulator_hash = pin_executable(&simulator, &pinned_simulator)?;
        receipt["simulator_binary"] = json!(pinned_simulator);
        receipt["simulator_sha256"] = json!(simulator_hash);
        let pinned_driver = if let Some(source) = &driver {
            let destination = output.join("driver-pin");
            receipt["driver_sha256"] = json!(pin_executable(source, &destination)?);
            receipt["driver"] = json!(destination);
            Some(destination)
        } else {
            None
        };
        check_cancelled()?;
        launch_and_drive(
            &args,
            &pinned_binary,
            &pinned_simulator,
            pinned_driver.as_deref(),
            &mut owned,
            &mut receipt,
        )
    })();
    let work = work.and_then(|()| check_cancelled());
    let cleanup = owned.cleanup();
    receipt["ended_unix"] = json!(now_secs());
    match &work {
        Ok(()) => receipt["status"] = json!("passed"),
        Err(error) => {
            receipt["status"] = json!(if CANCELLED_SIGNAL.load(Ordering::SeqCst) != 0 {
                "cancelled"
            } else {
                "failed"
            });
            receipt["error"] = json!(error.to_string());
        }
    }
    match cleanup {
        Ok(value) => {
            if value["all_groups_absent"] != true || value["runtime_removed"] != true {
                receipt["status"] = json!("failed");
            }
            receipt["cleanup"] = value;
        }
        Err(error) => {
            receipt["status"] = json!("failed");
            receipt["cleanup_error"] = json!(error.to_string());
        }
    }
    if CANCELLED_SIGNAL.load(Ordering::SeqCst) != 0 {
        receipt["status"] = json!("cancelled");
        receipt["error"] = json!(format!(
            "cancelled by signal {}",
            CANCELLED_SIGNAL.load(Ordering::SeqCst)
        ));
    }
    write_json(&output.join("receipt.json"), &receipt)?;
    if receipt["status"] != "passed" {
        return Err(err(format!(
            "private run failed; inspect {}",
            output.join("receipt.json").display()
        )));
    }
    println!(
        "Private GPUI run passed: {}",
        output.join("receipt.json").display()
    );
    Ok(())
}

fn simulator_args(args: &Args, sim_output: &Path) -> Vec<String> {
    let mut sim_args = vec![
        "--output-dir".into(),
        sim_output.to_string_lossy().into_owned(),
        "--lifetime".into(),
        (args.max_seconds + 30).to_string(),
    ];
    sim_args.extend(["--bind-address".into(), "127.0.0.1".into()]);
    sim_args.push("--manual-clock".into());
    sim_args.extend(simulator_network_args(args.discoverable_simulator));
    sim_args.extend(["--cli".into(), "--no-studio-events".into()]);
    sim_args
}

fn simulator_network_args(discoverable: bool) -> Vec<String> {
    if discoverable {
        vec!["--port".into(), "28900".into()]
    } else {
        vec!["--port".into(), "0".into(), "--no-discovery".into()]
    }
}

fn validate_simulator_network(discoverable: bool, ready: &Value) -> Result<()> {
    if ready["bind_address"] != "127.0.0.1"
        || ready["advertise_address"] != "127.0.0.1"
        || ready["discovery_multicast"] != json!([])
        || if discoverable {
            ready["port"] != 28900 || ready["discovery_ports"] != json!([25353, 25454])
        } else {
            ready["discovery_ports"] != json!([])
        }
    {
        return Err(err(
            "simulator discovery mode escaped private loopback contract",
        ));
    }
    Ok(())
}

/// A discoverable simulator is found through normal discovery; otherwise the app
/// is handed its profile.
fn simulator_profile_args(profile_path: &Path, discoverable: bool) -> Vec<String> {
    if discoverable {
        Vec::new()
    } else {
        vec![
            "--simulator-profile".into(),
            profile_path.to_string_lossy().into_owned(),
        ]
    }
}

fn launch_and_drive(
    args: &Args,
    binary: &Path,
    simulator: &Path,
    driver: Option<&Path>,
    owned: &mut Owned,
    receipt: &mut Value,
) -> Result<()> {
    for name in ["home", "config", "data", "cache"] {
        let path = owned.output.join(name);
        fs::create_dir(&path)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700))?;
        owned.env.insert(
            match name {
                "home" => "HOME",
                "config" => "XDG_CONFIG_HOME",
                "data" => "XDG_DATA_HOME",
                _ => "XDG_CACHE_HOME",
            }
            .into(),
            path.to_string_lossy().into_owned(),
        );
    }
    for key in ["PATH", "LANG", "LC_ALL", "USER", "LOGNAME"] {
        if let Ok(value) = env::var(key) {
            owned.env.insert(key.into(), value);
        }
    }
    owned.env.extend([
        (
            "XDG_RUNTIME_DIR".into(),
            owned.runtime.to_string_lossy().into_owned(),
        ),
        ("XDG_SESSION_TYPE".into(), "x11".into()),
        ("XDG_CURRENT_DESKTOP".into(), "GNOME".into()),
        ("RUST_FONTCONFIG_DLOPEN".into(), "1".into()),
        ("LASERCRAFT_MATERIAL_NETWORK".into(), "0".into()),
        (
            "VK_ICD_FILENAMES".into(),
            args.software_vulkan.to_string_lossy().into_owned(),
        ),
    ]);
    let xvfb = find_program("Xvfb")?;
    let screen = format!("{}x{}x24", args.width.max(1600), args.height.max(1000));
    let x = owned.spawn(
        "xvfb",
        &xvfb,
        &[
            "-displayfd".into(),
            "1".into(),
            "-screen".into(),
            "0".into(),
            screen,
            "-nolisten".into(),
            "tcp".into(),
            "-ac".into(),
        ],
        true,
    )?;
    let display_number = owned.line(x, Duration::from_secs(20))?;
    if !display_number.chars().all(|ch| ch.is_ascii_digit()) || display_number.is_empty() {
        return Err(err("invalid Xvfb display number"));
    }
    owned
        .env
        .insert("DISPLAY".into(), format!(":{display_number}"));
    let bus = find_program("dbus-daemon")?;
    let bus_address = format!("unix:path={}", owned.runtime.join("bus").display());
    let b = owned.spawn(
        "dbus",
        &bus,
        &[
            "--session".into(),
            "--nofork".into(),
            format!("--address={bus_address}"),
            "--print-address=1".into(),
        ],
        true,
    )?;
    let actual_bus = owned.line(b, Duration::from_secs(20))?;
    if !actual_bus.starts_with(&bus_address) {
        return Err(err("D-Bus address escaped private runtime"));
    }
    owned
        .env
        .insert("DBUS_SESSION_BUS_ADDRESS".into(), actual_bus);
    // Explicit portals keep native file choosers on this private session bus.
    for name in ["xdg-desktop-portal-gtk", "xdg-desktop-portal"] {
        let portal = portal_program(name)?;
        owned.spawn(name, &portal, &[], false)?;
    }
    let sim_output = owned.output.join("simulator");
    let sim_args = simulator_args(args, &sim_output);
    let s = owned.spawn("simulator", simulator, &sim_args, false)?;
    wait_for_file(
        &sim_output.join("ready.json"),
        &mut owned.children[s],
        Duration::from_secs(15),
    )?;
    let ready: Value = serde_json::from_slice(&fs::read(sim_output.join("ready.json"))?)?;
    let profile_path = sim_output.join("guest.json");
    if Path::new(
        ready["guest_profile"]
            .as_str()
            .ok_or_else(|| err("simulator profile path missing"))?,
    )
    .canonicalize()?
        != profile_path.canonicalize()?
    {
        return Err(err("simulator profile escaped owned output"));
    }
    let profile: Value = serde_json::from_slice(&fs::read(&profile_path)?)?;
    let ip: std::net::IpAddr = profile["ip"]
        .as_str()
        .ok_or_else(|| err("profile IP missing"))?
        .parse()?;
    if !ip.is_loopback()
        || ready["pid"] != owned.children[s].id()
        || ready["port"] != profile["port"]
        || !valid_port(&ready["port"])
        || !valid_port(&ready["operator_port"])
    {
        return Err(err("simulator endpoint is non-loopback or mismatched"));
    }
    validate_simulator_network(args.discoverable_simulator, &ready)?;
    owned.app_args = vec![
        "--width".into(),
        args.width.to_string(),
        "--height".into(),
        args.height.to_string(),
    ];
    if driver.is_none() {
        owned.app_args.push("--demo".into());
    }
    owned.app_args.extend(simulator_profile_args(
        &profile_path,
        args.discoverable_simulator,
    ));
    receipt["simulator"] = json!({"ready":ready,"profile_sha256":hash(&profile_path)?,
        "discovery_enabled":args.discoverable_simulator,
        "profile_injected":!args.discoverable_simulator});
    let overall_deadline = Instant::now() + Duration::from_secs(args.max_seconds);
    let first_start_deadline = if args.restart_between_stages {
        overall_deadline
    } else {
        Instant::now() + Duration::from_secs(30)
    };
    let (g, window, socket) = start_gpui(owned, binary, "gpui", first_start_deadline)?;
    let state = gui_state(owned, receipt, binary, g, &window, &socket)?;
    write_json(&owned.output.join("state.json"), &state)?;
    receipt["state"] = state.clone();
    if let Some(driver) = driver {
        if args.restart_between_stages {
            let first_state_path = owned.output.join("state.json");
            run_driver_stage(
                owned,
                driver,
                DriverRun {
                    state_path: &first_state_path,
                    stage: Some("save"),
                    args: &args.driver_args,
                    gui: g,
                    deadline: driver_deadline(
                        true,
                        Instant::now(),
                        overall_deadline,
                        args.max_seconds,
                    ),
                },
                receipt,
            )?;
            let old_exit_code =
                close_gpui_for_restart(owned, g, &window, &socket, overall_deadline)?;
            let (restarted, new_window, new_socket) =
                start_gpui(owned, binary, "gpui-restarted", overall_deadline)?;
            if restarted == g
                || new_socket == socket
                || owned.children[restarted].id() == owned.children[g].id()
            {
                return Err(err("restart reused old GPUI identity"));
            }
            let reopened_state =
                gui_state(owned, receipt, binary, restarted, &new_window, &new_socket)?;
            write_json(&owned.output.join("state-restarted.json"), &reopened_state)?;
            receipt["restart"] = json!({
                "old_gui_pid":owned.children[g].id(),
                "old_gui_exit_code":old_exit_code,
                "old_session_socket":socket,
                "new_gui_pid":owned.children[restarted].id(),
                "new_session_socket":new_socket,
                "same_binary_sha256":state["binary_sha256"] == reopened_state["binary_sha256"],
                "same_environment":state["environment"] == reopened_state["environment"],
                "old_group_absent":owned.retired_groups.contains(&g),
                "old_socket_absent":!socket.exists(),
                "state":reopened_state,
            });
            if receipt["restart"]["same_binary_sha256"] != true
                || receipt["restart"]["same_environment"] != true
            {
                return Err(err("restart changed pinned binary or isolated environment"));
            }
            let second_state_path = owned.output.join("state-restarted.json");
            run_driver_stage(
                owned,
                driver,
                DriverRun {
                    state_path: &second_state_path,
                    stage: Some("reopen"),
                    args: &args.driver_args,
                    gui: restarted,
                    deadline: driver_deadline(
                        true,
                        Instant::now(),
                        overall_deadline,
                        args.max_seconds,
                    ),
                },
                receipt,
            )?;
        } else {
            let state_path = owned.output.join("state.json");
            run_driver_stage(
                owned,
                driver,
                DriverRun {
                    state_path: &state_path,
                    stage: None,
                    args: &args.driver_args,
                    gui: g,
                    deadline: driver_deadline(
                        false,
                        Instant::now(),
                        overall_deadline,
                        args.max_seconds,
                    ),
                },
                receipt,
            )?;
        }
    } else {
        canary(owned, &window, args, receipt)?;
    }
    receipt["owned_process_groups"] =
        json!(owned.children.iter().map(Child::id).collect::<Vec<_>>());
    check_cancelled()?;
    if args.restart_between_stages && Instant::now() >= overall_deadline {
        return Err(err("restart journey exceeded its overall deadline"));
    }
    Ok(())
}

fn start_gpui(
    owned: &mut Owned,
    binary: &Path,
    name: &str,
    overall_deadline: Instant,
) -> Result<(usize, String, PathBuf)> {
    if Instant::now() >= overall_deadline {
        return Err(err("private journey deadline expired before GPUI startup"));
    }
    let app_args = owned.app_args.clone();
    let g = owned.spawn(name, binary, &app_args, false)?;
    let startup_deadline = (Instant::now() + Duration::from_secs(30)).min(overall_deadline);
    let (window, socket) = loop {
        check_cancelled()?;
        if Instant::now() >= startup_deadline {
            return Err(err("GPUI window/session startup timed out"));
        }
        if let Some(status) = owned.children[g].try_wait()? {
            return Err(err(format!("GPUI exited before window: {status}")));
        }
        let sockets = walk_sockets(&owned.runtime)?;
        let windows = owned
            .xdo(&[
                "search",
                "--onlyvisible",
                "--pid",
                &owned.children[g].id().to_string(),
            ])
            .unwrap_or_default();
        if sockets.len() == 1 && !windows.is_empty() {
            break (
                windows.lines().next().unwrap().to_owned(),
                sockets[0].clone(),
            );
        }
        thread::sleep(Duration::from_millis(200));
    };
    owned.xdo(&["windowmove", &window, "0", "0"])?;
    owned.xdo(&["windowfocus", "--sync", &window])?;
    if owned.xdo(&["getwindowfocus"])? != window {
        return Err(err("GPUI focus mismatch"));
    }
    Ok((g, window, socket))
}

fn gui_state(
    owned: &Owned,
    receipt: &Value,
    binary: &Path,
    g: usize,
    window: &str,
    socket: &Path,
) -> Result<Value> {
    Ok(
        json!({"display":owned.env["DISPLAY"],"window":window,"socket":socket,"gui_pid":owned.children[g].id(),
        "simulator":receipt["simulator"],"environment":owned.env,"app_args":owned.app_args,"viewport":owned.xdo(&["getwindowgeometry","--shell",window])?,
        "binary_sha256":hash(binary)?}),
    )
}

fn driver_argv(state_path: &Path, stage: Option<&str>, args: &[String]) -> Vec<String> {
    let mut argv = vec![state_path.to_string_lossy().into_owned()];
    if let Some(stage) = stage {
        argv.push(stage.to_owned());
    }
    argv.extend(args.iter().cloned());
    argv
}

fn validate_driver_request(has_driver: bool, args: &[String], restart: bool) -> Result<()> {
    if !has_driver && (!args.is_empty() || restart) {
        return Err(err("driver args and restart stages require --driver"));
    }
    Ok(())
}

fn driver_deadline(restart: bool, now: Instant, overall: Instant, seconds: u64) -> Instant {
    if restart {
        overall
    } else {
        now + Duration::from_secs(seconds)
    }
}

struct DriverRun<'a> {
    state_path: &'a Path,
    stage: Option<&'a str>,
    args: &'a [String],
    gui: usize,
    deadline: Instant,
}

fn run_driver_stage(
    owned: &mut Owned,
    driver: &Path,
    run: DriverRun<'_>,
    receipt: &mut Value,
) -> Result<()> {
    let DriverRun {
        state_path,
        stage,
        args,
        gui,
        deadline,
    } = run;
    if Instant::now() >= deadline {
        return Err(err("driver deadline expired before stage"));
    }
    let name = match stage {
        Some("save") => "driver-save",
        Some("reopen") => "driver-reopen",
        None => "driver",
        Some(_) => return Err(err("unknown restart stage")),
    };
    let argv = driver_argv(state_path, stage, args);
    let d = owned.spawn(name, driver, &argv, false)?;
    loop {
        check_cancelled()?;
        if Instant::now() >= deadline {
            return Err(err("driver deadline expired"));
        }
        if let Some(status) = owned.children[d].try_wait()? {
            receipt[format!("{name}_exit_code")] = json!(status.code());
            if !status.success() {
                return Err(err(format!("{name} failed: {status}")));
            }
            break;
        }
        if owned.children[gui].try_wait()?.is_some() {
            return Err(err("GPUI exited during driver"));
        }
        thread::sleep(Duration::from_millis(100));
    }
    if owned.children[gui].try_wait()?.is_some() {
        return Err(err("GPUI exited before driver stage completed"));
    }
    if stage.is_some() {
        owned.retire_group(d)?;
    }
    Ok(())
}

fn close_gpui_for_restart(
    owned: &mut Owned,
    gui: usize,
    window: &str,
    socket: &Path,
    overall_deadline: Instant,
) -> Result<i32> {
    if owned.children[gui].try_wait()?.is_some() {
        return Err(err("GPUI exited before restart close request"));
    }
    let owned_windows = owned.xdo(&[
        "search",
        "--onlyvisible",
        "--pid",
        &owned.children[gui].id().to_string(),
    ])?;
    if !owned_windows.lines().any(|id| id == window) {
        return Err(err("restart window no longer belongs to owned GUI"));
    }
    let geometry = owned.xdo(&["getwindowgeometry", "--shell", window])?;
    let width = shell_dimension(&geometry, "WIDTH")?;
    let height = shell_dimension(&geometry, "HEIGHT")?;
    if width < 800 || height < 560 {
        return Err(err("restart close viewport outside qualified bounds"));
    }
    owned.xdo(&["windowfocus", "--sync", window])?;
    if owned.xdo(&["getwindowfocus"])? != window {
        return Err(err("restart close focus mismatch"));
    }
    owned.screenshot(window, "restart-before-window-close.png")?;
    let display = owned
        .env
        .get("DISPLAY")
        .ok_or_else(|| err("missing DISPLAY"))?;
    window_close::request_window_close(display, window)?;
    let deadline = (Instant::now() + Duration::from_secs(20)).min(overall_deadline);
    let pid = owned.children[gui].id() as i32;
    loop {
        check_cancelled()?;
        if Instant::now() >= deadline {
            let status = owned.children[gui].try_wait()?;
            return Err(err(format!(
                "old GPUI did not exit cleanly before restart: leader={status:?}, group_absent={}, socket_absent={}",
                group_absent(pid),
                !socket.exists()
            )));
        }
        let status = owned.children[gui].try_wait()?;
        if let Some(status) = status {
            if !status.success() {
                return Err(err(format!(
                    "native close exited GPUI unsuccessfully: {status}"
                )));
            }
            if group_absent(pid) && !socket.exists() {
                owned.retire_group(gui)?;
                return Ok(status.code().unwrap_or(0));
            }
        }
        thread::sleep(Duration::from_millis(100));
    }
}

fn shell_dimension(geometry: &str, name: &str) -> Result<u32> {
    let prefix = format!("{name}=");
    geometry
        .lines()
        .find_map(|line| line.strip_prefix(&prefix))
        .ok_or_else(|| err(format!("missing {name} in window geometry")))?
        .parse::<u32>()
        .map_err(|e| err(format!("invalid {name} in window geometry: {e}")))
}

fn valid_port(value: &Value) -> bool {
    value
        .as_u64()
        .is_some_and(|port| (1..=65535).contains(&port))
}

fn walk_sockets(runtime: &Path) -> Result<Vec<PathBuf>> {
    let mut sockets = Vec::new();
    for user in fs::read_dir(runtime)? {
        let user = user?.path();
        if !user.is_dir() {
            continue;
        }
        for session in fs::read_dir(user)? {
            let session = session?.path();
            let path = session.join("control.sock");
            if path.exists() {
                sockets.push(path);
            }
        }
    }
    Ok(sockets)
}

fn canary(owned: &Owned, window: &str, args: &Args, receipt: &mut Value) -> Result<()> {
    owned.screenshot(window, "00-initial.png")?;
    let mut actions =
        vec![json!({"action":"focus","window":window,"focused":owned.xdo(&["getwindowfocus"])?})];
    for (name, x, y) in [("tool-hover", "25", "145"), ("canvas-hover", "560", "350")] {
        owned.xdo(&["mousemove", x, y])?;
        thread::sleep(Duration::from_millis(700));
        actions.push(json!({"action":name,"position":[x,y],"pointer":owned.xdo(&["getmouselocation","--shell"])?}));
        owned.screenshot(window, &format!("{name}.png"))?;
    }
    owned.xdo(&["click", "1"])?;
    actions.push(json!({"action":"canvas-click","focused":owned.xdo(&["getwindowfocus"])?}));
    owned.xdo(&["windowfocus", "--sync", window])?;
    owned.xdo(&["key", "Escape"])?;
    actions.push(json!({"action":"key","key":"Escape","focused":owned.xdo(&["getwindowfocus"])?}));
    owned.xdo(&["mousemove", "560", "350"])?;
    owned.xdo(&["click", "--repeat", "3", "--delay", "120", "5"])?;
    actions.push(json!({"action":"scroll","button":5,"count":3}));
    owned.screenshot(window, "after-input.png")?;
    let width = args.width.saturating_add(300).max(1400).to_string();
    let height = args.height.saturating_add(120).max(860).to_string();
    owned.xdo(&["windowsize", window, &width, &height])?;
    let geometry = owned.xdo(&["getwindowgeometry", "--shell", window])?;
    if !geometry.contains(&format!("WIDTH={width}"))
        || !geometry.contains(&format!("HEIGHT={height}"))
    {
        return Err(err("resize did not reach expected viewport"));
    }
    actions.push(json!({"action":"resize","size":[width,height],"geometry":geometry}));
    owned.xdo(&["windowfocus", "--sync", window])?;
    owned.xdo(&["mousemove", "35", "150"])?;
    owned.xdo(&["click", "1"])?;
    actions.push(json!({"action":"post-resize-click","position":[35,150],"focused":owned.xdo(&["getwindowfocus"])?}));
    owned.screenshot(window, "resized-click.png")?;
    receipt["actions"] = json!(actions);
    Ok(())
}

pub(crate) fn main() {
    if let Err(error) = main_result() {
        eprintln!("{error}");
        std::process::exit(1);
    }
}

fn main_result() -> Result<()> {
    install_signal_handlers()?;
    let args = Args::parse();
    if !args.internal {
        find_program("unshare")?;
        let executable = env::current_exe()?;
        let parent_namespace = fs::read_link("/proc/self/ns/net")?;
        let mut command = Command::new("unshare");
        command
            .args([
                OsStr::new("-Urn"),
                OsStr::new("sh"),
                OsStr::new("-c"),
                OsStr::new("ip link set lo up && exec \"$@\""),
                OsStr::new("native-e2e"),
                executable.as_os_str(),
            ])
            .args(env::args_os().skip(1))
            .arg("--internal")
            .env("LASERCRAFT_PARENT_NET_NS", parent_namespace);
        // SAFETY: setsid is async-signal-safe and isolates the namespace launcher.
        unsafe {
            command.pre_exec(|| {
                if libc::setsid() == -1 {
                    Err(io::Error::last_os_error())
                } else {
                    Ok(())
                }
            });
        }
        check_cancelled()?;
        let mut child = command.spawn()?;
        let group = child.id() as i32;
        let mut cancellation_deadline = None;
        let status = loop {
            if let Some(status) = child.try_wait()? {
                break status;
            }
            if CANCELLED_SIGNAL.load(Ordering::SeqCst) != 0 && cancellation_deadline.is_none() {
                // SAFETY: the namespace launcher owns the process group created above.
                unsafe {
                    libc::kill(-group, libc::SIGTERM);
                }
                cancellation_deadline = Some(Instant::now() + Duration::from_secs(90));
            }
            if cancellation_deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                unsafe {
                    libc::kill(-group, libc::SIGKILL);
                }
                child.wait()?;
                return Err(err(
                    "cancelled namespace did not clean up within 90 seconds",
                ));
            }
            thread::sleep(Duration::from_millis(50));
        };
        check_cancelled()?;
        if !status.success() {
            return Err(err(format!("private namespace setup/run failed: {status}")));
        }
        return Ok(());
    }
    run(args)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn complete_simulator_argv_keeps_network_option_families_separate() {
        let base = [
            "native-e2e",
            "--output",
            "target/native-e2e/runs/argv",
            "--binary",
            "app",
            "--simulator",
            "sim",
            "--max-seconds",
            "120",
        ];
        for (extra, expected) in [
            (
                vec![],
                vec![
                    "--output-dir",
                    "target/simulator",
                    "--lifetime",
                    "150",
                    "--bind-address",
                    "127.0.0.1",
                    "--manual-clock",
                    "--port",
                    "0",
                    "--no-discovery",
                    "--cli",
                    "--no-studio-events",
                ],
            ),
            (
                vec!["--discoverable-simulator"],
                vec![
                    "--output-dir",
                    "target/simulator",
                    "--lifetime",
                    "150",
                    "--bind-address",
                    "127.0.0.1",
                    "--manual-clock",
                    "--port",
                    "28900",
                    "--cli",
                    "--no-studio-events",
                ],
            ),
        ] {
            let args = Args::try_parse_from(base.into_iter().chain(extra)).unwrap();
            let actual = simulator_args(&args, Path::new("target/simulator"));
            assert_eq!(actual, expected);
            assert!(
                !(actual.iter().any(|v| v == "--loopback")
                    && actual.iter().any(|v| matches!(
                        v.as_str(),
                        "--bind-address" | "--advertise-address" | "--studio-multicast"
                    )))
            );
        }
    }

    #[test]
    fn discoverable_simulator_is_explicit_and_never_injects_a_profile() {
        let argv = [
            "native-e2e",
            "--output",
            "target/native-e2e/runs/example",
            "--binary",
            "app",
            "--simulator",
            "simulator",
        ];
        assert!(!Args::try_parse_from(argv).unwrap().discoverable_simulator);
        let mut enabled = argv.to_vec();
        enabled.push("--discoverable-simulator");
        assert!(
            Args::try_parse_from(enabled)
                .unwrap()
                .discoverable_simulator
        );
        assert_eq!(
            simulator_network_args(false),
            vec!["--port", "0", "--no-discovery"]
        );
        assert_eq!(simulator_network_args(true), vec!["--port", "28900"]);
        let profile = Path::new("/owned/simulator/guest.json");
        assert_eq!(
            simulator_profile_args(profile, false),
            vec!["--simulator-profile", "/owned/simulator/guest.json"]
        );
        assert!(simulator_profile_args(profile, true).is_empty());
    }

    #[test]
    fn discoverable_readiness_requires_fixed_loopback_endpoint_and_udp_sockets() {
        let ready = json!({"bind_address":"127.0.0.1","advertise_address":"127.0.0.1",
            "port":28900,"discovery_ports":[25353,25454],"discovery_multicast":[]});
        validate_simulator_network(true, &ready).unwrap();
        assert!(validate_simulator_network(false, &ready).is_err());
        for field in ["bind_address", "advertise_address"] {
            let mut wrong = ready.clone();
            wrong[field] = json!("0.0.0.0");
            assert!(validate_simulator_network(true, &wrong).is_err());
        }
        let mut wrong = ready.clone();
        wrong["port"] = json!(28901);
        assert!(validate_simulator_network(true, &wrong).is_err());
        wrong = ready.clone();
        wrong["discovery_ports"] = json!([]);
        assert!(validate_simulator_network(true, &wrong).is_err());
        wrong = ready.clone();
        wrong["discovery_multicast"] = json!([["224.0.0.251", 5353]]);
        assert!(validate_simulator_network(true, &wrong).is_err());
        let quiet = json!({"bind_address":"127.0.0.1","advertise_address":"127.0.0.1",
            "port":12345,"discovery_ports":[],"discovery_multicast":[]});
        validate_simulator_network(false, &quiet).unwrap();
        assert!(validate_simulator_network(true, &quiet).is_err());
    }
    #[test]
    fn restart_requires_a_driver_and_closed_stage_arguments() {
        assert!(validate_driver_request(false, &[], true).is_err());
        assert!(validate_driver_request(false, &["x".into()], false).is_err());
        validate_driver_request(true, &[], true).unwrap();
        assert_eq!(
            driver_argv(Path::new("/owned/state.json"), Some("save"), &[]),
            ["/owned/state.json", "save"]
        );
        assert_eq!(
            driver_argv(
                Path::new("/owned/state-restarted.json"),
                Some("reopen"),
                &[]
            ),
            ["/owned/state-restarted.json", "reopen"]
        );
    }
    #[test]
    fn restart_stages_share_one_deadline_and_close_uses_current_viewport() {
        let started = Instant::now();
        let overall = started + Duration::from_secs(120);
        assert_eq!(driver_deadline(true, started, overall, 60), overall);
        assert_eq!(
            driver_deadline(true, started + Duration::from_secs(100), overall, 60),
            overall
        );
        assert_eq!(
            driver_deadline(false, started, overall, 60),
            started + Duration::from_secs(60)
        );
        assert_eq!(
            shell_dimension("WIDTH=1100\nHEIGHT=740\n", "WIDTH").unwrap(),
            1100
        );
        assert!(shell_dimension("WIDTH=bad\n", "WIDTH").is_err());
    }
    #[test]
    fn verified_retired_group_is_not_signalled_again_during_cleanup() {
        let directory = root().join("target/native-e2e").join(format!(
            "restart-retire-test-{:08x}",
            rand::rng().random::<u32>()
        ));
        let output = directory.join("output");
        let runtime = directory.join("runtime");
        fs::create_dir_all(&output).unwrap();
        fs::create_dir(&runtime).unwrap();
        fs::set_permissions(&runtime, fs::Permissions::from_mode(0o700)).unwrap();
        let mut owned = Owned::new(runtime, output);
        let index = owned
            .spawn(
                "quick-exit",
                Path::new("/bin/sh"),
                &["-c".into(), "exit 0".into()],
                false,
            )
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while owned.children[index].try_wait().unwrap().is_none() {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(10));
        }
        owned.retire_group(index).unwrap();
        let active = owned
            .spawn("active", Path::new("/bin/sleep"), &["30".into()], false)
            .unwrap();
        assert_ne!(active, index);
        // Retirement follows a stable child slot even if an old PID is reused.
        assert!(owned.retired_groups.contains(&index));
        assert!(!owned.retired_groups.contains(&active));
        let receipt = owned.cleanup().unwrap();
        assert_eq!(receipt["all_groups_absent"], true);
        assert_eq!(receipt["runtime_removed"], true);
        assert_eq!(
            receipt["processes"][0]["retired_after_verified_absence"],
            Value::Null
        );
        assert_eq!(
            receipt["processes"][1]["retired_after_verified_absence"],
            true
        );
        fs::remove_dir_all(directory).unwrap();
    }
    #[test]
    fn socket_preflight_uses_longest_session_name() {
        assert!(socket_bytes(&PathBuf::from("/home/user/code/lasercraft/.w1234")) <= 107);
        assert!(socket_bytes(&PathBuf::from("/a".repeat(60))) > 107);
    }
    #[test]
    fn endpoint_requires_real_port() {
        assert!(valid_port(&json!(28900)));
        assert!(!valid_port(&json!(0)));
        assert!(!valid_port(&json!("28900")));
    }
    #[test]
    fn executable_pin_preserves_launched_bytes_after_source_changes() {
        let directory = root()
            .join("target/native-e2e")
            .join(format!("pin-test-{:08x}", rand::rng().random::<u32>()));
        fs::create_dir_all(&directory).unwrap();
        let source = directory.join("source");
        let pinned = directory.join("pinned");
        fs::write(&source, b"#!/bin/sh\nexit 0\n").unwrap();
        fs::set_permissions(&source, fs::Permissions::from_mode(0o700)).unwrap();
        let original_hash = pin_executable(&source, &pinned).unwrap();
        fs::write(&source, b"#!/bin/sh\nexit 1\n").unwrap();
        assert_eq!(hash(&pinned).unwrap(), original_hash);
        assert_eq!(
            fs::metadata(&pinned).unwrap().permissions().mode() & 0o777,
            0o700
        );
        fs::remove_dir_all(directory).unwrap();
    }
}
