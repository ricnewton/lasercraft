//! Bounded CLI for the independent source-derived native SVG A model.
use lasercraft_verification::support::arc_model;

use clap::{Parser, ValueEnum};
use serde_json::Value;
use std::{io::Read, path::PathBuf};

#[derive(Clone, Copy, ValueEnum)]
enum Action {
    SelfTest,
    QuarterJson,
    Summary,
}

#[derive(Parser)]
struct Args {
    /// Original model action: self-test, quarter-json, or summary.
    #[arg(value_enum, conflicts_with = "case_json")]
    action: Option<Action>,
    /// JSON object with start [x,y], arc token, count_rule, close, uniform.
    #[arg(long)]
    case_json: Option<PathBuf>,
}

fn main() {
    if let Err(error) = run() {
        eprintln!("native arc check failed: {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args = Args::parse();
    if let Some(path) = args.case_json {
        let mut bytes = Vec::new();
        std::fs::File::open(path)?
            .take(1024 * 1024 + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() > 1024 * 1024 {
            return Err("arc case JSON exceeds 1 MiB".into());
        }
        let data: Value = serde_json::from_slice(&bytes)?;
        println!(
            "{}",
            serde_json::to_string_pretty(&arc_model::case_report(&data)?)?
        );
        return Ok(());
    }
    match args.action.ok_or("provide an action or --case-json PATH")? {
        Action::SelfTest => {
            arc_model::self_test()?;
            println!("arc model self-test PASS");
        }
        Action::QuarterJson => println!(
            "{}",
            serde_json::to_string_pretty(&arc_model::quarter_report()?)?
        ),
        Action::Summary => {
            for (name, rule) in [
                ("source_plus_one", arc_model::CountRule::SourcePlusOne),
                ("ceil", arc_model::CountRule::Ceil),
            ] {
                let q = arc_model::quarter(rule)?;
                println!(
                    "{name} arc_groups {} all_groups {} G1 {} stored_end [{}, {}] cursor [{}, {}]",
                    q["arc"]["segments"],
                    q["group_count"],
                    q["g1_count"],
                    q["arc_stored_end_before_Z"][0],
                    q["arc_stored_end_before_Z"][1],
                    q["arc"]["cursor"][0],
                    q["arc"]["cursor"][1]
                );
            }
        }
    }
    Ok(())
}
