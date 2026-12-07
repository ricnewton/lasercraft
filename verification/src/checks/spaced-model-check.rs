//! Bounded CLI for the independent Float32 cubic spacing model.
use lasercraft_verification::support::spaced_model;

use clap::Parser;
use serde_json::Value;
use std::{io::Read, path::PathBuf};

#[derive(Parser)]
struct Args {
    /// Run the source model's fixed sanity checks.
    #[arg(long, conflicts_with = "groups_json")]
    self_test: bool,
    /// JSON array of cubic groups, or an object with groups, step and count.
    #[arg(long)]
    groups_json: Option<PathBuf>,
    /// Requested spacing (staged once as Float32); zero uses count fallback.
    #[arg(long)]
    step: Option<f64>,
    /// Fallback count for nonpositive step.
    #[arg(long)]
    count: Option<i32>,
}

fn main() {
    if let Err(error) = run() {
        eprintln!("spaced model check failed: {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args = Args::parse();
    let result = if args.self_test {
        spaced_model::self_test()?
    } else if let Some(path) = args.groups_json {
        let mut bytes = Vec::new();
        std::fs::File::open(path)?
            .take(1024 * 1024 + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() > 1024 * 1024 {
            return Err("groups JSON exceeds 1 MiB".into());
        }
        let data: Value = serde_json::from_slice(&bytes)?;
        let groups = spaced_model::groups_from_json(data.get("groups").unwrap_or(&data))?;
        let step = match (args.step, data.get("step")) {
            (Some(step), _) => step,
            (None, Some(step)) => step.as_f64().ok_or("step must be numeric")?,
            (None, None) => 0.1,
        };
        let count = match (args.count, data.get("count")) {
            (Some(count), _) => count,
            (None, Some(count)) => i32::try_from(count.as_i64().ok_or("count must be integer")?)?,
            (None, None) => 256,
        };
        spaced_model::sample(&groups, step, count)?
    } else {
        return Err("provide --self-test or --groups-json PATH".into());
    };
    println!("{}", serde_json::to_string_pretty(&result)?);
    Ok(())
}
