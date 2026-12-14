use lasercraft::job_archive::{
    DESCRIPTION_FILENAME, LASER_TASK_FILENAME, MAX_ARCHIVE_BYTES, MAX_LASER_TASK_BYTES,
    TaskArchiveError, build_single_task_archive,
};
use std::io::{Cursor, Read};
use zip::{CompressionMethod, ZipArchive};

const DESCRIPTION: &[u8] = br#"{"task_total":1,"task_list":["t_0"],"t_0":{"cycle_num":1,"tool_type":"Laser","file_name":"1-laser_gcode.txt"}}"#;

fn verify_entries(task: &[u8]) {
    let result = build_single_task_archive(task).unwrap();
    assert!(!result.machine_sequence_verified);
    assert!(!result.device_acceptance_verified);
    assert_eq!(result.description.t_0.cycle_num, 1);
    assert_eq!(
        serde_json::to_vec(&result.description).unwrap(),
        DESCRIPTION
    );
    assert!(result.zip_bytes.len() <= MAX_ARCHIVE_BYTES);
    let mut archive = ZipArchive::new(Cursor::new(result.zip_bytes)).unwrap();
    assert_eq!(archive.len(), 2);
    for (index, (name, expected)) in [
        (LASER_TASK_FILENAME, task),
        (DESCRIPTION_FILENAME, DESCRIPTION),
    ]
    .into_iter()
    .enumerate()
    {
        let mut entry = archive.by_index(index).unwrap();
        assert_eq!(entry.name().unwrap(), name);
        assert_eq!(entry.compression(), CompressionMethod::Deflated);
        let timestamp = entry.last_modified().unwrap();
        assert_eq!(
            (
                timestamp.year(),
                timestamp.month(),
                timestamp.day(),
                timestamp.hour(),
                timestamp.minute(),
                timestamp.second()
            ),
            (1980, 1, 1, 0, 0, 0)
        );
        assert_eq!(entry.unix_mode().unwrap() & 0o777, 0o644);
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes).unwrap(); // Reader validates the entry CRC on completion.
        assert_eq!(bytes, expected);
    }
}

#[test]
fn archive_preserves_arbitrary_owned_bytes_and_exact_description() {
    verify_entries(b"G1 X2 Y3\n\0\xff\x80\r\n");
}
#[test]
fn repeated_motion_content_does_not_change_task_cycle() {
    let task = b"G1 X10\nG1 X20\n".repeat(3);
    verify_entries(&task);
}
#[test]
fn fixed_local_metadata_makes_repeated_builds_deterministic() {
    let task = b"; prepared task\nG1 X12.5 Y3 F1000\n";
    assert_eq!(
        build_single_task_archive(task).unwrap(),
        build_single_task_archive(task).unwrap()
    );
}
#[test]
fn empty_and_oversized_tasks_are_typed_errors() {
    assert_eq!(
        build_single_task_archive(b"").unwrap_err(),
        TaskArchiveError::EmptyTask
    );
    let bytes = vec![0; MAX_LASER_TASK_BYTES + 1];
    assert_eq!(
        build_single_task_archive(&bytes).unwrap_err(),
        TaskArchiveError::TaskTooLarge {
            size: bytes.len(),
            maximum: MAX_LASER_TASK_BYTES
        }
    );
}
#[test]
fn maximum_input_with_incompressible_content_fits_output_bound() {
    // Deterministic xorshift avoids a deceptively compressible all-zero limit fixture.
    let mut value = 0x4321_abcd_u32;
    let task: Vec<u8> = (0..MAX_LASER_TASK_BYTES)
        .map(|_| {
            value ^= value << 13;
            value ^= value >> 17;
            value ^= value << 5;
            value as u8
        })
        .collect();
    verify_entries(&task);
}
