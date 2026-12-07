//! Independent validation of the fixed canonical Process transfer fixture.
use clap::Parser;
use lasercraft_verification::support::canonical_transfer;
use std::{
    fs::{File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
};
#[derive(Parser)]
struct Args {
    #[arg(
        long,
        default_value = "target/native-canonical-20261016/native03/simulator/last-transfer.bin"
    )]
    archive: PathBuf,
    #[arg(
        long,
        default_value = "target/native-canonical-20261016/native03/authored-document.json"
    )]
    document: PathBuf,
    /// Explicit admitted recipe. Birch1137 also requires its official provenance.
    #[arg(long, value_enum, default_value = "canonical")]
    recipe: canonical_transfer::Recipe,
    /// Qualify all setup/tail bytes against the independently supplied context.
    #[arg(long, requires = "context", conflicts_with = "self_test")]
    complete_job: bool,
    #[arg(long, requires = "complete_job")]
    context: Option<PathBuf>,
    #[arg(long)]
    self_test: bool,
    #[arg(long)]
    result_json: Option<PathBuf>,
}
fn read(path: &Path) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let mut bytes = Vec::new();
    File::open(path)?
        .take(canonical_transfer::MAX_INPUT as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > canonical_transfer::MAX_INPUT {
        return Err("input exceeds 1 MiB".into());
    }
    Ok(bytes)
}
fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args = Args::parse();
    let archive = read(&args.archive)?;
    let document = read(&args.document)?;
    let result = if args.self_test {
        if args.recipe != canonical_transfer::Recipe::Canonical {
            return Err("--self-test supports the canonical recipe; Birch1137 has separate adapter regression tests".into());
        }
        canonical_transfer::self_test(&archive, &document)?
    } else if args.complete_job {
        canonical_transfer::verify_complete_job(
            &archive,
            &document,
            &read(args.context.as_deref().ok_or("missing setup context")?)?,
            args.recipe,
        )?
    } else {
        canonical_transfer::verify_with_recipe(&archive, &document, args.recipe)?
    };
    let data = serde_json::to_string_pretty(&result)? + "\n";
    if let Some(path) = args.result_json {
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)?
            .write_all(data.as_bytes())?;
    }
    print!("{data}");
    Ok(())
}
fn main() {
    if let Err(error) = run() {
        eprintln!("canonical transfer check failed: {error}");
        std::process::exit(1);
    }
}
