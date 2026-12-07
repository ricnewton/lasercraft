//! Bounded opt-in per-window diagnostics. No view reference or admission authority.
use serde_json::{Value, json};
use std::{
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Instant,
};
struct Ledger {
    rows: Vec<Value>,
    sequence: u64,
    failed: bool,
    overflow: bool,
    published: Option<u64>,
}
pub(crate) struct Receipts {
    path: PathBuf,
    started: Instant,
    ledger: Mutex<Ledger>,
    writing: Mutex<()>,
}
impl Receipts {
    pub(crate) fn open(output: &Path, enabled: bool) -> Result<Option<Arc<Self>>, String> {
        if !enabled {
            return Ok(None);
        }
        let root = output.canonicalize().map_err(|e| e.to_string())?;
        let path = root.join("ui-preview-receipts.json");
        if std::fs::symlink_metadata(&path).is_ok()
            || std::fs::symlink_metadata(root.join(".ui-preview-receipts.tmp")).is_ok()
        {
            return Err("Preview receipt output exists".into());
        }
        let this = Arc::new(Self {
            path,
            started: Instant::now(),
            ledger: Mutex::new(Ledger {
                rows: vec![],
                sequence: 0,
                failed: false,
                overflow: false,
                published: None,
            }),
            writing: Mutex::new(()),
        });
        this.flush();
        Ok(Some(this))
    }
    /// Memory only, safe during view update. Flush separately after releasing view.
    pub(crate) fn record(&self, mut row: Value) {
        if let Ok(mut l) = self.ledger.lock() {
            l.sequence += 1;
            if l.rows.len() == 64 {
                l.failed = true;
                l.overflow = true;
                return;
            }
            row["sequence"] = json!(l.sequence);
            row["elapsed_ns"] = json!(self.started.elapsed().as_nanos().to_string());
            l.rows.push(row);
        }
    }
    pub(crate) fn flush(&self) {
        let Ok(_writer) = self.writing.lock() else {
            return;
        };
        let (value, sequence) = match self.ledger.lock() {
            Ok(l) if l.published == Some(l.sequence) => return,
            Ok(l) => (
                json!({"enabled":true,"failed":l.failed,"overflow":l.overflow,"attempted_rows":l.sequence,"rows":l.rows}),
                l.sequence,
            ),
            Err(_) => (
                json!({"enabled":true,"failed":true,"error":"receipt ledger poisoned"}),
                0,
            ),
        };
        let tmp = self.path.with_file_name(".ui-preview-receipts.tmp");
        let result = (|| {
            let bytes = serde_json::to_vec(&value)?;
            let mut file = std::fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(&tmp)?;
            file.write_all(&bytes)?;
            drop(file);
            std::fs::rename(&tmp, &self.path)?;
            Ok::<_, Box<dyn std::error::Error>>(())
        })();
        if let Ok(mut l) = self.ledger.lock() {
            if result.is_err() {
                l.failed = true;
            } else {
                l.published = Some(sequence);
            }
        }
    }
    pub(crate) fn task(self: &Arc<Self>, id: u64) -> Completion {
        self.record(json!({"phase":"fetch_started","captured_id":id}));
        Completion {
            sink: self.clone(),
            id,
            done: false,
        }
    }
}
pub(crate) struct Completion {
    sink: Arc<Receipts>,
    id: u64,
    done: bool,
}
impl Completion {
    pub(crate) fn flush(&self) {
        self.sink.flush();
    }
    pub(crate) fn finish(&mut self, mut row: Value) {
        row["captured_id"] = json!(self.id);
        self.sink.record(row);
        self.done = true;
        self.sink.flush();
    }
}
impl Drop for Completion {
    fn drop(&mut self) {
        if !self.done {
            self.sink
                .record(json!({"phase":"task_dropped","captured_id":self.id}));
            self.sink.flush();
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn directory() -> PathBuf {
        let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../target/reliability/pending-preview/receipt-tests")
            .join(format!("{}-{}", std::process::id(), rand::random::<u64>()));
        std::fs::create_dir_all(&p).unwrap();
        p
    }
    #[test]
    fn disabled_does_not_touch_path_and_enabled_records_exact_completion() {
        let p = directory();
        assert!(Receipts::open(&p.join("absent"), false).unwrap().is_none());
        assert_eq!(std::fs::read_dir(&p).unwrap().count(), 0);
        let s = Receipts::open(&p, true).unwrap().unwrap();
        s.record(json!({"phase":"state_observed","current_id":2}));
        let mut c = s.task(1);
        c.finish(json!({"phase":"refused","current_id":2}));
        drop(c);
        let v: Value =
            serde_json::from_slice(&std::fs::read(p.join("ui-preview-receipts.json")).unwrap())
                .unwrap();
        assert_eq!(v["failed"], false);
        assert_eq!(v["attempted_rows"], 3);
        assert_eq!(v["rows"][2]["captured_id"], 1);
        assert_eq!(v["rows"][2]["phase"], "refused");
        assert!(Receipts::open(&p, true).is_err());
    }
    #[test]
    fn dropped_task_is_distinct_and_overflow_fails_qualification() {
        let p = directory();
        let s = Receipts::open(&p, true).unwrap().unwrap();
        drop(s.task(7));
        for _ in 0..64 {
            s.record(json!({"phase":"state_observed"}));
        }
        s.flush();
        let v: Value =
            serde_json::from_slice(&std::fs::read(p.join("ui-preview-receipts.json")).unwrap())
                .unwrap();
        assert_eq!(v["failed"], true);
        assert_eq!(v["overflow"], true);
        assert_eq!(v["rows"].as_array().unwrap().len(), 64);
        assert_eq!(v["rows"][1]["phase"], "task_dropped");
        assert_eq!(v["attempted_rows"], 66);
    }
}
