use clap::Parser;
use lasercraft_verification::support::clipboard_transfer;
use std::{
    fs,
    io::{Read, Write},
    path::PathBuf,
};
#[derive(Parser)]
struct Args {
    archive: Option<PathBuf>,
    #[arg(long)]
    self_test: bool,
    #[arg(long)]
    output: Option<PathBuf>,
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let a = Args::parse();
    if a.self_test == a.archive.is_some() {
        return Err("choose archive or --self-test".into());
    }
    let mut report = if a.self_test {
        clipboard_transfer::self_test()?
    } else {
        let path = a.archive.unwrap();
        let file = fs::File::open(&path)?;
        if file.metadata()?.len() > clipboard_transfer::MAX_ARCHIVE as u64 {
            return Err("archive exceeds bound".into());
        }
        let mut b = vec![];
        file.take(clipboard_transfer::MAX_ARCHIVE as u64 + 1)
            .read_to_end(&mut b)?;
        let mut r = clipboard_transfer::verify(&b)?;
        r["rejected_mutations"] = serde_json::json!(clipboard_transfer::mutation_checks(&b)?);
        r["received_archive_path"] = serde_json::json!(fs::canonicalize(path)?);
        r
    };
    report["implementation"] = serde_json::json!("independent Rust clipboard fixed oracle");
    let text = serde_json::to_string_pretty(&report)? + "\n";
    if let Some(path) = a.output {
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)?
            .write_all(text.as_bytes())?;
    }
    print!("{text}");
    Ok(())
}
