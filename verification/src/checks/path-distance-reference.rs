//! Independent retained JOB-011 Float32 LINE reference check.
use clap::Parser;
use lasercraft_verification::support::path_distance_reference;
use std::path::PathBuf;

#[derive(Parser)]
struct Args {
    /// Directory containing the two immutable JOB-011 JSON fixtures.
    #[arg(long, default_value = concat!(env!("CARGO_MANIFEST_DIR"), "/../tests/fixtures/specs/draft/fixtures/JOB-011"))]
    fixtures: PathBuf,
}
fn main() {
    match path_distance_reference::check(&Args::parse().fixtures) {
        Ok(report) => println!("{}", serde_json::to_string_pretty(&report).unwrap()),
        Err(error) => {
            eprintln!("path distance reference failed: {error}");
            std::process::exit(1);
        }
    }
}
