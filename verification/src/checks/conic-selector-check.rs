//! Independent native-style conic selector fixture and staged-group checker.
use lasercraft_verification::support::conic_selector;

use clap::Parser;
use serde_json::{Value, json};
use std::io::Read;
use std::path::PathBuf;

#[derive(Parser)]
struct Args {
    /// JSON array of staged cubic groups, or an object containing `groups`.
    #[arg(long)]
    groups_json: Option<PathBuf>,
    /// Residual bound; defaults to the native-style Float32 0.2 fixture value.
    #[arg(long)]
    bound: Option<f64>,
}

fn main() {
    if let Err(error) = run() {
        eprintln!("conic selector check failed: {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args = Args::parse();
    let result = if let Some(path) = args.groups_json {
        let mut bytes = Vec::new();
        std::fs::File::open(path)?
            .take(1024 * 1024 + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() > 1024 * 1024 {
            return Err("groups JSON exceeds 1 MiB".into());
        }
        let data: Value = serde_json::from_slice(&bytes)?;
        let groups = conic_selector::groups_from_json(data.get("groups").unwrap_or(&data))?;
        let bound = match (args.bound, data.get("bound")) {
            (Some(bound), _) => bound,
            (None, Some(bound)) => bound.as_f64().ok_or("bound must be numeric")?,
            (None, None) => conic_selector::DEFAULT_BOUND,
        };
        conic_selector::classify(&groups, bound)?
    } else if let Some(bound) = args.bound {
        let mut report = serde_json::Map::new();
        for (name, groups) in conic_selector::fixtures() {
            report.insert(name.to_owned(), conic_selector::classify(&groups, bound)?);
        }
        Value::Object(report)
    } else {
        conic_selector::fixture_report()?
    };
    println!("{}", serde_json::to_string_pretty(&json!(result))?);
    Ok(())
}
