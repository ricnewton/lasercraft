//! Bounded headless frame-and-Stop harness. `inspect` is offline only.
//! `run` requires an explicit private guest profile and local attended review.
//! This harness does not claim physical framing qualification or verified rest.
//! It keeps private files through /proc, so it is Linux only.
#[cfg(target_os = "linux")]
#[path = "attended_frame_qualification_unix.rs"]
mod unix;

#[cfg(target_os = "linux")]
fn main() {
    unix::main()
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("attended frame qualification needs Linux (private files through /proc)");
    std::process::exit(2);
}
