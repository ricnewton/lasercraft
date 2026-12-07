//! Offline checker for immutable original-generator Arc/conic/spaced fixtures.
use clap::{Parser, Subcommand};
use lasercraft_verification::support::original_fixture;
use std::path::PathBuf;
#[derive(Parser)]
struct Args {
    #[arg(long, value_enum)]
    case: original_fixture::Case,
    #[command(subcommand)]
    command: Command,
}
#[derive(Subcommand)]
enum Command {
    Preview,
    SelfTest,
    Verify { generated: PathBuf },
    Prepare,
}
fn run() -> Result<(), String> {
    let args = Args::parse();
    if matches!(args.command, Command::Prepare) {
        return Err("prepare is an unimplemented historical action: existing immutable cases must not be recreated".into());
    }
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
    let frozen = original_fixture::load(&root, args.case)?;
    let mut result = match args.command {
        Command::Preview => original_fixture::preview(args.case, &frozen),
        Command::SelfTest => original_fixture::self_test(args.case, &frozen)?,
        Command::Verify { generated } => {
            original_fixture::verify(args.case, &frozen, &original_fixture::read(&generated)?)?
        }
        Command::Prepare => unreachable!(),
    };
    original_fixture::report_provenance(&mut result, &frozen);
    println!(
        "{}",
        serde_json::to_string_pretty(&result).map_err(|e| e.to_string())?
    );
    Ok(())
}
fn main() {
    if let Err(error) = run() {
        eprintln!("original fixture check failed: {error}");
        std::process::exit(1);
    }
}
