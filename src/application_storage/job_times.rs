//! Estimated against actual processing time for recent completed jobs, kept so
//! the motion-time model can be refitted from real runs.
use super::*;
use crate::transport::upload_session::ProcessingSnapshot;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};

/// Oldest runs are dropped beyond this many.
pub const MAX_JOB_TIMES: usize = 100;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JobTimeRecord {
    pub finished_unix_seconds: u64,
    /// Estimate shown before the run, from the motion model in `estimator`.
    pub estimated_ms: u64,
    /// From the first working status to the finished status, including pauses.
    pub actual_ms: u64,
    pub simulated: bool,
    pub estimator: String,
    pub gcode_sha256: String,
}

/// Recorded runs, oldest first.
pub fn job_time_history(path: &Path) -> Result<Vec<JobTimeRecord>, StorageError> {
    read_job_times(&open(path)?)
}

fn read_job_times(connection: &Connection) -> Result<Vec<JobTimeRecord>, StorageError> {
    let bytes: Option<Vec<u8>> = connection
        .query_row(
            "SELECT value FROM settings WHERE key='job_time_history' AND length(value)<=262144",
            [],
            |row| row.get(0),
        )
        .optional()?;
    let runs: Vec<JobTimeRecord> = bytes
        .map(|bytes| serde_json::from_slice(&bytes))
        .transpose()?
        .unwrap_or_default();
    if runs.len() > MAX_JOB_TIMES {
        return Err("Invalid job time history".into());
    }
    Ok(runs)
}

pub fn record_job_time(path: &Path, record: JobTimeRecord) -> Result<(), StorageError> {
    let mut connection = open(path)?;
    let transaction =
        connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let mut runs = read_job_times(&transaction)?;
    runs.push(record);
    let excess = runs.len().saturating_sub(MAX_JOB_TIMES);
    runs.drain(..excess);
    let bytes = serde_json::to_vec(&runs)?;
    transaction.execute("INSERT INTO settings(key,value) VALUES('job_time_history',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value", [bytes])?;
    transaction.commit()?;
    Ok(())
}

/// Watches one upload attempt's processing status and records it once, when
/// the device reports a natural finish. Stopped or failed runs are not times.
pub struct JobTimeRecorder {
    database: PathBuf,
    estimated_ms: u64,
    gcode_sha256: String,
    recorded: AtomicBool,
}

impl JobTimeRecorder {
    pub fn new(database: PathBuf, estimated_ms: u64, gcode_sha256: String) -> Self {
        Self {
            database,
            estimated_ms,
            gcode_sha256,
            recorded: AtomicBool::new(false),
        }
    }

    pub fn observe(&self, snapshot: Option<&ProcessingSnapshot>) {
        let Some((snapshot, elapsed)) = snapshot
            .filter(|s| s.state == "finished" && s.error.is_none())
            .and_then(|s| Some((s, s.elapsed.as_ref()?)))
        else {
            return;
        };
        if self.recorded.swap(true, Ordering::AcqRel) {
            return;
        }
        let record = JobTimeRecord {
            finished_unix_seconds: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs()),
            estimated_ms: self.estimated_ms,
            actual_ms: elapsed.elapsed_ms,
            simulated: snapshot.simulated,
            estimator: crate::process_estimator::motion::MODEL_VERSION.into(),
            gcode_sha256: self.gcode_sha256.clone(),
        };
        if let Err(error) = record_job_time(&self.database, record) {
            eprintln!("Could not record the job time: {error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transport::upload_session::{ProcessingElapsedBasis, ProcessingElapsedObservation};

    fn database(name: &str) -> PathBuf {
        let directory = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/job-times")
            .join(format!("{name}-{:032x}", rand::random::<u128>()));
        std::fs::create_dir_all(&directory).unwrap();
        directory.join("library.sqlite3")
    }

    fn snapshot(state: &str, elapsed_ms: Option<u64>) -> ProcessingSnapshot {
        ProcessingSnapshot {
            attempt_id: 1,
            connection_epoch: 1,
            state: state.into(),
            raw_mode: None,
            raw_sub_mode: None,
            command_acknowledged: None,
            command: None,
            error: None,
            simulated: false,
            elapsed: elapsed_ms.map(|elapsed_ms| ProcessingElapsedObservation {
                elapsed_ms,
                active_ms: elapsed_ms,
                basis: ProcessingElapsedBasis::HostMonotonicSinceFirstWorkingIncludingPauses,
                estimated_remaining_ms: Some(0),
            }),
        }
    }

    #[test]
    fn recorder_keeps_one_record_per_natural_finish() {
        let db = database("recorder");
        let recorder = JobTimeRecorder::new(db.clone(), 116_707, "a".repeat(64));
        recorder.observe(None);
        recorder.observe(Some(&snapshot("working", Some(1_000))));
        recorder.observe(Some(&snapshot("finished", None)));
        assert!(job_time_history(&db).unwrap().is_empty());
        let mut failed = snapshot("finished", Some(5));
        failed.error = Some("fault".into());
        recorder.observe(Some(&failed));
        recorder.observe(Some(&snapshot("stopped", Some(9))));
        assert!(job_time_history(&db).unwrap().is_empty());
        recorder.observe(Some(&snapshot("finished", Some(180_755))));
        recorder.observe(Some(&snapshot("finished", Some(180_999))));
        let runs = job_time_history(&db).unwrap();
        assert_eq!(runs.len(), 1);
        assert_eq!(
            (runs[0].estimated_ms, runs[0].actual_ms, runs[0].simulated),
            (116_707, 180_755, false)
        );
        assert_eq!(
            runs[0].estimator,
            crate::process_estimator::motion::MODEL_VERSION
        );
    }

    #[test]
    fn history_is_bounded_and_drops_the_oldest() {
        let db = database("bounded");
        for actual_ms in 0..MAX_JOB_TIMES as u64 + 5 {
            record_job_time(
                &db,
                JobTimeRecord {
                    finished_unix_seconds: actual_ms,
                    estimated_ms: 1,
                    actual_ms,
                    simulated: true,
                    estimator: "test".into(),
                    gcode_sha256: String::new(),
                },
            )
            .unwrap();
        }
        let runs = job_time_history(&db).unwrap();
        assert_eq!(runs.len(), MAX_JOB_TIMES);
        assert_eq!(runs[0].actual_ms, 5);
        assert_eq!(runs.last().unwrap().actual_ms, MAX_JOB_TIMES as u64 + 4);
    }
}
