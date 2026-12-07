use clap::Parser;
use lasercraft_verification::support::vector_output;
use std::path::PathBuf;
#[derive(Parser)]
#[command(about = "Independently check compact G0/G1 motion against retained native edges")]
struct Args {
    #[arg(required_unless_present = "self_test")]
    program: Option<PathBuf>,
    #[arg(required_unless_present = "self_test")]
    expected: Option<PathBuf>,
    #[arg(long)]
    self_test: bool,
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = Args::parse();
    if args.self_test {
        vector_output::self_test()?;
        println!("self-test passed (valid case and 6 negative mutations)");
    } else {
        let program = std::fs::read_to_string(args.program.ok_or("missing program")?)?;
        let expected =
            serde_json::from_slice(&std::fs::read(args.expected.ok_or("missing expected")?)?)?;
        println!(
            "{}",
            serde_json::to_string_pretty(&vector_output::verify(&program, &expected)?)?
        );
    }
    Ok(())
}
