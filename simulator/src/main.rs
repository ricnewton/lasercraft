fn main() -> std::process::ExitCode {
    match lasercraft_simulator::cli::run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Simulator: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}
