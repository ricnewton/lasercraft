//! Production archive builder adapter for process-level verification.
//! Explicit stdin/stdout only; the independent reader lives in job-archive-check.
use lasercraft::job_archive::{MAX_LASER_TASK_BYTES, build_single_laser_archive};
use std::io::{self, Read, Write};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut task = Vec::new();
    io::stdin()
        .lock()
        .take((MAX_LASER_TASK_BYTES + 1) as u64)
        .read_to_end(&mut task)?;
    let archive = build_single_laser_archive(&task)?;
    io::stdout().lock().write_all(&archive.zip_bytes)?;
    Ok(())
}
