//! Independent fixed-square Process transfer check.
use clap::Parser;
use lasercraft_verification::support::planned_transfer;
use std::{fs::File, io::Read, path::PathBuf};
#[derive(Parser)]
struct Args {
    #[arg(required_unless_present = "self_test")]
    archive: Option<PathBuf>,
    #[arg(long)]
    self_test: bool,
}
fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args = Args::parse();
    if args.self_test {
        planned_transfer::self_test()?;
        println!("PASS: valid archive and five rejected mutations");
        return Ok(());
    }
    let mut bytes = Vec::new();
    File::open(
        args.archive
            .ok_or("provide received archive or --self-test")?,
    )?
    .take(planned_transfer::MAX_ARCHIVE as u64 + 1)
    .read_to_end(&mut bytes)?;
    let result = planned_transfer::verify(&bytes)?;
    println!("{}", serde_json::to_string_pretty(&result)?);
    Ok(())
}
fn main() {
    if let Err(error) = run() {
        eprintln!("planned transfer check failed: {error}");
        std::process::exit(1);
    }
}
