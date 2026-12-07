//! Bounded headless frame-and-Stop harness. `inspect` is offline only.
//! `run` requires an explicit private guest profile and local attended review.
//! This harness does not claim physical framing qualification or verified rest.
//! It reads the operator's answers from a terminal, so it is Unix only.
#[cfg(unix)]
#[path = "attended_frame_qualification_unix.rs"]
mod unix;

#[cfg(unix)]
fn main() {
    unix::main()
}

#[cfg(not(unix))]
fn main() {
    eprintln!("attended frame qualification requires Unix private-file permissions");
    std::process::exit(2);
}
