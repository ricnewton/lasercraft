//! Shared-controller/CLI/MCP simulator acceptance. No GUI actions are claimed.
//! Each run gets a private user and network namespace (`unshare`), so the
//! check is Linux only.
#[cfg(target_os = "linux")]
#[path = "simulator_workflow_check_linux.rs"]
mod linux;

#[cfg(target_os = "linux")]
fn main() {
    if let Err(error) = linux::main() {
        eprintln!("simulator workflow check: {error}");
        std::process::exit(1);
    }
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("simulator-workflow-check needs Linux namespaces");
    std::process::exit(2);
}
