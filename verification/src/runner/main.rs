//! The native runner drives the real app under Xvfb and an isolated network
//! namespace, so it is Linux only.
#[cfg(target_os = "linux")]
mod linux;

#[cfg(target_os = "linux")]
fn main() {
    linux::main()
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("native-runner drives the app under Xvfb and runs on Linux only");
    std::process::exit(2);
}
