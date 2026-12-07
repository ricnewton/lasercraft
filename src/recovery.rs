//! Crash recovery: copies of projects with unsaved changes, kept in application
//! data as ordinary project files. A copy is only ever opened as a new unsaved
//! project; nothing here writes to a project's own file.
use crate::io::{FileError, write_atomic};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Recovery copies kept; the oldest goes first.
pub const MAX_SNAPSHOTS: usize = 10;
/// The largest copy kept, the same budget as an opened project file.
pub const MAX_SNAPSHOT_BYTES: usize = 36 * 1024 * 1024;
const MAX_INFO_BYTES: u64 = 64 * 1024;
/// Present while a run owns the store; left behind when it did not exit cleanly.
const RUNNING: &str = "running";

/// One recovery copy: which project it is and when it was taken.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotInfo {
    /// The project's document id when the copy was taken.
    pub id: String,
    pub title: String,
    /// The project's own file, if it was saved before.
    pub path: Option<String>,
    pub revision: u64,
    /// Milliseconds since the Unix epoch.
    pub saved_at_ms: u64,
    /// The application run that took it.
    pub run: String,
}

/// Recovery copies in one directory: `<id>.lcraft` with its `<id>.json`.
#[derive(Debug)]
pub struct RecoveryStore {
    dir: PathBuf,
    run: String,
    interrupted: bool,
    closed: AtomicBool,
}

fn valid_id(id: &str) -> bool {
    (1..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric())
}

impl RecoveryStore {
    /// Takes the store for this run. `interrupted` reports whether the run
    /// before it ended without `close_cleanly`. Unfinished writes are removed.
    pub fn open(dir: PathBuf) -> io::Result<Self> {
        fs::create_dir_all(&dir)?;
        let marker = dir.join(RUNNING);
        let interrupted = marker.try_exists()?;
        let run = format!("{:032x}", rand::random::<u128>());
        write_atomic(&marker, run.as_bytes()).map_err(io::Error::other)?;
        let store = Self {
            dir,
            run,
            interrupted,
            closed: AtomicBool::new(false),
        };
        let complete: BTreeSet<String> = store.list().into_iter().map(|info| info.id).collect();
        for entry in fs::read_dir(&store.dir)? {
            let path = entry?.path();
            let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
            let pair = matches!(
                path.extension().and_then(|e| e.to_str()),
                Some("json" | "lcraft")
            );
            if path.file_name() != Some(RUNNING.as_ref()) && !(pair && complete.contains(stem)) {
                let _ = fs::remove_file(path);
            }
        }
        Ok(store)
    }
    pub fn run(&self) -> &str {
        &self.run
    }
    /// The previous run did not exit cleanly.
    pub fn interrupted(&self) -> bool {
        self.interrupted
    }
    fn data(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.lcraft"))
    }
    fn info(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.json"))
    }
    fn read_info(path: &Path) -> Option<SnapshotInfo> {
        if fs::metadata(path).ok()?.len() > MAX_INFO_BYTES {
            return None;
        }
        let info: SnapshotInfo = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
        (path.file_stem()? == info.id.as_str() && valid_id(&info.id)).then_some(info)
    }
    /// Complete copies, newest first.
    pub fn list(&self) -> Vec<SnapshotInfo> {
        let Ok(entries) = fs::read_dir(&self.dir) else {
            return Vec::new();
        };
        let mut list: Vec<SnapshotInfo> = entries
            .filter_map(|entry| {
                let path = entry.ok()?.path();
                if path.extension()? != "json" {
                    return None;
                }
                let info = Self::read_info(&path)?;
                self.data(&info.id).is_file().then_some(info)
            })
            .collect();
        list.sort_by(|a, b| (b.saved_at_ms, &b.id).cmp(&(a.saved_at_ms, &a.id)));
        list
    }
    /// Copies left by earlier runs, newest first.
    pub fn earlier(&self) -> Vec<SnapshotInfo> {
        let mut list = self.list();
        list.retain(|info| info.run != self.run);
        list
    }
    /// Replace the copy for `info.id`, data first so a listed copy is always
    /// complete, then drop the oldest copies past `MAX_SNAPSHOTS`.
    pub fn write(&self, info: &SnapshotInfo, bytes: &[u8]) -> Result<(), FileError> {
        if self.closed.load(Ordering::Acquire) {
            return Ok(());
        }
        if !valid_id(&info.id) {
            return Err(io::Error::other("Invalid recovery id").into());
        }
        if bytes.len() > MAX_SNAPSHOT_BYTES {
            return Err(FileError::TooLarge(MAX_SNAPSHOT_BYTES));
        }
        let info = SnapshotInfo {
            run: self.run.clone(),
            saved_at_ms: now_ms(),
            ..info.clone()
        };
        write_atomic(self.data(&info.id), bytes)?;
        write_atomic(
            self.info(&info.id),
            &serde_json::to_vec(&info).map_err(io::Error::other)?,
        )?;
        for old in self.list().iter().skip(MAX_SNAPSHOTS) {
            self.remove(&old.id)?;
        }
        Ok(())
    }
    /// The copy and its project bytes.
    pub fn read(&self, id: &str) -> Result<(SnapshotInfo, Vec<u8>), FileError> {
        let info = valid_id(id)
            .then(|| Self::read_info(&self.info(id)))
            .flatten()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "No such recovery copy"))?;
        Ok((info, crate::io::read_project(self.data(id))?))
    }
    pub fn remove(&self, id: &str) -> io::Result<()> {
        if !valid_id(id) {
            return Err(io::Error::other("Invalid recovery id"));
        }
        for path in [self.info(id), self.data(id)] {
            match fs::remove_file(path) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
                _ => {}
            }
        }
        Ok(())
    }
    /// Keep a recovered copy under its new project's id and this run, so it
    /// stays until that project is saved or closed. Every step leaves at least
    /// one complete copy.
    pub fn adopt(&self, info: &SnapshotInfo, id: &str) -> io::Result<()> {
        if !valid_id(id) {
            return Err(io::Error::other("Invalid recovery id"));
        }
        fs::hard_link(self.data(&info.id), self.data(id))?;
        let adopted = SnapshotInfo {
            id: id.to_owned(),
            run: self.run.clone(),
            ..info.clone()
        };
        write_atomic(
            self.info(id),
            &serde_json::to_vec(&adopted).map_err(io::Error::other)?,
        )
        .map_err(io::Error::other)?;
        self.remove(&info.id)
    }
    /// Clean exit: this run's copies go, then the running marker. Later writes
    /// are ignored.
    pub fn close_cleanly(&self) -> io::Result<()> {
        self.closed.store(true, Ordering::Release);
        for info in self.list() {
            if info.run == self.run {
                self.remove(&info.id)?;
            }
        }
        fs::remove_file(self.dir.join(RUNNING))
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// How often autosave looks at the projects and how long editing must pause
/// before a copy is taken.
#[derive(Clone, Copy, Debug)]
pub struct AutosaveTiming {
    pub quiet: Duration,
    pub tick: Duration,
}
impl Default for AutosaveTiming {
    fn default() -> Self {
        Self {
            quiet: Duration::from_secs(3),
            tick: Duration::from_millis(500),
        }
    }
}

/// When to take copies: after a quiet period, or once changes have waited a
/// whole interval, at most once per interval, of each project whose unsaved
/// revision has no copy yet.
#[derive(Debug, Default)]
pub struct Debounce {
    /// Last revision seen of each dirty project; `None` when it was edited
    /// while parked, so its revision is unknown until a copy is written.
    seen: HashMap<String, Option<u64>>,
    written: HashMap<String, u64>,
    active: Option<String>,
    changed_at: Option<Instant>,
    /// When the oldest change without a copy happened.
    pending_since: Option<Instant>,
    last_write: Option<Instant>,
}
impl Debounce {
    /// `dirty` are the open projects with unsaved changes; `active` is the
    /// active project's id and revision. Parked projects cannot change, but one
    /// may have been edited just before it was parked, between two looks.
    pub fn observe(&mut self, now: Instant, dirty: &BTreeSet<String>, active: (&str, u64)) {
        self.seen.retain(|id, _| dirty.contains(id));
        self.written.retain(|id, _| dirty.contains(id));
        let (id, revision) = active;
        let mut changed = false;
        if self.active.as_deref() != Some(id)
            && let Some(parked) = self.active.replace(id.to_owned())
            && dirty.contains(&parked)
        {
            changed |= self.seen.insert(parked, None) != Some(None);
        }
        for parked in dirty.iter().filter(|p| *p != id) {
            if !self.seen.contains_key(parked) {
                self.seen.insert(parked.clone(), None);
                changed = true;
            }
        }
        if dirty.contains(id)
            && self.seen.insert(id.to_owned(), Some(revision)) != Some(Some(revision))
        {
            changed = true;
        }
        if changed {
            self.changed_at = Some(now);
        }
        self.settle(now);
    }
    /// Projects whose current revision has no copy.
    pub fn pending(&self) -> Vec<String> {
        let mut ids: Vec<String> = self
            .seen
            .iter()
            .filter(|(id, revision)| revision.is_none_or(|r| self.written.get(*id) != Some(&r)))
            .map(|(id, _)| id.clone())
            .collect();
        ids.sort();
        ids
    }
    pub fn due(&self, now: Instant, quiet: Duration, interval: Duration) -> bool {
        let waited = |at: &Instant, wait| now.saturating_duration_since(*at) >= wait;
        !self.pending().is_empty()
            && self
                .last_write
                .as_ref()
                .is_none_or(|at| waited(at, interval))
            && (self.changed_at.as_ref().is_some_and(|at| waited(at, quiet))
                || self
                    .pending_since
                    .as_ref()
                    .is_some_and(|at| waited(at, interval)))
    }
    /// A write was attempted now; `written` names the copy that succeeded.
    pub fn wrote(&mut self, now: Instant, written: Option<(&str, u64)>) {
        self.last_write = Some(now);
        if let Some((id, revision)) = written {
            self.written.insert(id.to_owned(), revision);
            if let Some(seen @ None) = self.seen.get_mut(id) {
                *seen = Some(revision);
            }
        }
        self.settle(now);
    }
    fn settle(&mut self, now: Instant) {
        if self.pending().is_empty() {
            self.pending_since = None;
        } else {
            self.pending_since.get_or_insert(now);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn directory() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/recovery-tests")
            .join(format!(
                "{}-{:x}",
                std::process::id(),
                rand::random::<u64>()
            ))
    }
    fn info(id: &str) -> SnapshotInfo {
        SnapshotInfo {
            id: id.into(),
            title: format!("Project {id}"),
            path: None,
            revision: 1,
            saved_at_ms: 0,
            run: String::new(),
        }
    }

    #[test]
    fn copies_are_atomic_bounded_and_survive_only_an_unclean_exit() {
        let dir = directory();
        let store = RecoveryStore::open(dir.clone()).unwrap();
        assert!(!store.interrupted());
        store.write(&info("a"), b"first").unwrap();
        store.write(&info("a"), b"second").unwrap();
        assert_eq!(store.read("a").unwrap().1, b"second");
        // No temporary files are left beside the pair and the marker.
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 3);
        for id in ["b", "c", "d", "e", "f", "g", "h", "i", "j", "k"] {
            std::thread::sleep(Duration::from_millis(2));
            store.write(&info(id), id.as_bytes()).unwrap();
        }
        let ids: Vec<String> = store.list().into_iter().map(|i| i.id).collect();
        assert_eq!(ids.len(), MAX_SNAPSHOTS);
        assert!(!ids.contains(&"a".to_owned()), "the oldest is dropped");
        assert_eq!(ids[0], "k");
        assert!(store.earlier().is_empty());
        for bad in ["../x", "", "a.b"] {
            assert!(store.write(&info(bad), b"x").is_err());
            assert!(store.read(bad).is_err());
        }
        assert!(matches!(
            store.write(&info("big"), &vec![0; MAX_SNAPSHOT_BYTES + 1]),
            Err(FileError::TooLarge(_))
        ));

        // A crash leaves the marker: the next run sees the copies as earlier.
        // A torn write (data without its record) and a temporary file are removed.
        fs::write(dir.join("torn.lcraft"), b"x").unwrap();
        fs::write(dir.join("b.json.tmp-1-1"), b"x").unwrap();
        drop(store);
        let next = RecoveryStore::open(dir.clone()).unwrap();
        assert!(next.interrupted());
        assert_eq!(next.earlier().len(), MAX_SNAPSHOTS);
        assert!(!dir.join("torn.lcraft").exists());
        assert!(!dir.join("b.json.tmp-1-1").exists());

        // Adopting moves an earlier copy into this run under the new id.
        let (k, bytes) = next.read("k").unwrap();
        next.adopt(&k, "n").unwrap();
        assert!(next.read("k").is_err());
        let (n, adopted) = next.read("n").unwrap();
        assert_eq!((n.run.as_str(), adopted), (next.run(), bytes));
        assert_eq!(next.earlier().len(), MAX_SNAPSHOTS - 1);

        // A clean exit removes this run's copies and the marker, and writes stop.
        next.close_cleanly().unwrap();
        next.write(&info("late"), b"x").unwrap();
        assert!(next.read("n").is_err() && next.read("late").is_err());
        let after = RecoveryStore::open(dir.clone()).unwrap();
        assert!(!after.interrupted());
        assert_eq!(after.earlier().len(), MAX_SNAPSHOTS - 1);
        after.remove("j").unwrap();
        after.remove("j").unwrap();
        assert!(after.read("j").is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn copies_wait_for_a_quiet_period_and_the_interval() {
        let quiet = Duration::from_secs(3);
        let interval = Duration::from_secs(30);
        let start = Instant::now();
        let at = |s: u64| start + Duration::from_secs(s);
        let dirty: BTreeSet<String> = ["a".to_owned()].into();
        let mut d = Debounce::default();
        d.observe(at(0), &dirty, ("a", 1));
        assert!(!d.due(at(2), quiet, interval), "still editing");
        d.observe(at(2), &dirty, ("a", 2));
        assert!(!d.due(at(4), quiet, interval));
        assert!(d.due(at(5), quiet, interval));
        assert_eq!(d.pending(), ["a"]);
        d.wrote(at(5), Some(("a", 2)));
        assert!(d.pending().is_empty());
        d.observe(at(6), &dirty, ("a", 3));
        assert!(!d.due(at(20), quiet, interval), "at most once per interval");
        assert!(d.due(at(35), quiet, interval));
        // A failed write waits for the interval too.
        d.wrote(at(35), None);
        assert!(!d.due(at(40), quiet, interval));
        // A parked project keeps its pending revision; a saved one has none.
        let both: BTreeSet<String> = ["a".to_owned(), "b".to_owned()].into();
        d.observe(at(70), &both, ("b", 1));
        assert_eq!(d.pending(), ["a", "b"]);
        d.observe(at(71), &["b".to_owned()].into(), ("b", 1));
        assert_eq!(d.pending(), ["b"]);
        d.observe(at(72), &BTreeSet::new(), ("b", 2));
        assert!(d.pending().is_empty() && !d.due(at(200), quiet, interval));
    }

    #[test]
    fn continuous_edits_are_copied_once_the_interval_has_passed() {
        let quiet = Duration::from_secs(3);
        let interval = Duration::from_secs(30);
        let start = Instant::now();
        let at = |s: u64| start + Duration::from_secs(s);
        let dirty: BTreeSet<String> = ["a".to_owned()].into();
        let mut d = Debounce::default();
        // An edit every second never leaves a quiet period.
        for s in 0..30 {
            d.observe(at(s), &dirty, ("a", s + 1));
            assert!(!d.due(at(s), quiet, interval), "{s}");
        }
        d.observe(at(30), &dirty, ("a", 31));
        assert!(d.due(at(30), quiet, interval), "before the first write");
        d.wrote(at(30), Some(("a", 31)));
        // The next change waits a whole interval too.
        for s in 31..61 {
            d.observe(at(s), &dirty, ("a", s + 1));
            assert!(!d.due(at(s), quiet, interval), "{s}");
        }
        d.observe(at(61), &dirty, ("a", 62));
        assert!(d.due(at(61), quiet, interval), "after a write");
    }

    #[test]
    fn projects_edited_just_before_parking_are_copied() {
        let quiet = Duration::from_secs(3);
        let interval = Duration::from_secs(30);
        let start = Instant::now();
        let at = |s: u64| start + Duration::from_secs(s);
        let mut d = Debounce::default();
        d.observe(at(0), &BTreeSet::new(), ("a", 1));
        // "a" was edited and "b" activated before the next look.
        let dirty: BTreeSet<String> = ["a".to_owned()].into();
        d.observe(at(1), &dirty, ("b", 1));
        assert_eq!(d.pending(), ["a"]);
        assert!(d.due(at(4), quiet, interval));
        d.wrote(at(4), Some(("a", 2)));
        assert!(d.pending().is_empty());
        // A dirty project edited again just before parking is copied again.
        d.observe(at(40), &dirty, ("a", 2));
        assert!(d.pending().is_empty());
        d.observe(at(41), &dirty, ("b", 1));
        assert_eq!(d.pending(), ["a"]);
        d.wrote(at(44), Some(("a", 3)));
        d.observe(at(45), &dirty, ("b", 1));
        assert!(d.pending().is_empty());
    }
}
