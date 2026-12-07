//! Offline plan inspection only: no transport, device, or firmware commands.
use lasercraft::{
    framing::{FramePlanInput, prepare_frame_plan},
    model::{Document, MAX_FILE_BYTES},
};
use std::{env, fs::File, io::Read, process::ExitCode};

fn run() -> Result<(), String> {
    let args: Vec<String> = env::args().collect();
    if args.len() != 11 {
        return Err("usage: inspect_frame_plan <document.json> <document-id> <revision> <selected-ids-comma-separated> <speed-mm-s> <return-x> <return-y> <observation-sha256> <observed-at-ms> <connection-epoch>".into());
    }
    let mut bytes = Vec::new();
    File::open(&args[1])
        .map_err(|_| "could not read document")?
        .take((MAX_FILE_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| "could not read document")?;
    if bytes.len() > MAX_FILE_BYTES {
        return Err("document exceeds size limit".into());
    }
    let document = Document::from_json(&bytes).map_err(|_| "invalid document")?;
    let revision = args[3].parse().map_err(|_| "invalid revision")?;
    let ids = args[4]
        .split(',')
        .map(|v| v.parse::<u64>().map_err(|_| "invalid selected IDs"))
        .collect::<Result<Vec<_>, _>>()?;
    let speed_mm_s = args[5].parse().map_err(|_| "invalid speed")?;
    let return_xy_mm = [
        args[6].parse().map_err(|_| "invalid return X")?,
        args[7].parse().map_err(|_| "invalid return Y")?,
    ];
    let position_observed_at_ms = args[9]
        .parse()
        .map_err(|_| "invalid observation timestamp")?;
    let connection_epoch = args[10].parse().map_err(|_| "invalid connection epoch")?;
    let plan = prepare_frame_plan(
        &document,
        FramePlanInput {
            document_id: &args[2],
            revision,
            selected_ids: &ids,
            speed_mm_s,
            return_xy_mm,
            position_observation_sha256: &args[8],
            position_observed_at_ms,
            connection_epoch,
        },
    )
    .map_err(|e| e.to_string())?;
    println!(
        "{}",
        serde_json::to_string_pretty(&plan).map_err(|_| "could not encode plan")?
    );
    Ok(())
}
fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
