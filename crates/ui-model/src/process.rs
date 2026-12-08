//! The Properties panel's process view model: the local draft of the shared
//! Process selection, and the job progress labels.
use lasercraft_xtool::transport::upload_session::{ProcessingElapsedBasis, ProcessingSnapshot};

/// Render only the shared observation: this adapter owns no clock or attempt cache.
pub fn processing_elapsed_label(status: &ProcessingSnapshot) -> Option<String> {
    let observation = status.elapsed.as_ref()?;
    let seconds = observation.elapsed_ms / 1_000;
    let label = if status.error.is_some()
        || !matches!(
            status.state.as_str(),
            "working" | "paused" | "finished" | "stopped"
        ) {
        "Last elapsed"
    } else {
        "Elapsed"
    };
    Some(format!(
        "{label}: {:02}:{:02}:{:02}",
        seconds / 3_600,
        seconds / 60 % 60,
        seconds % 60
    ))
}

/// A modelled countdown is distinct from confirmed machine completion.
pub fn processing_remaining_label(status: &ProcessingSnapshot) -> Option<String> {
    if status.error.is_some() || matches!(status.state.as_str(), "unknown" | "interrupted") {
        return Some("Remaining time unavailable".into());
    }
    if status.state == "finished" {
        return Some("Remaining: 00:00:00".into());
    }
    if status.state == "stopped" {
        return processing_elapsed_label(status);
    }
    let Some(ms) = status
        .elapsed
        .as_ref()
        .and_then(|elapsed| elapsed.estimated_remaining_ms)
    else {
        return matches!(status.state.as_str(), "working" | "paused")
            .then(|| "Remaining time unavailable".into());
    };
    let seconds = ms.div_ceil(1000);
    Some(format!(
        "Approx. remaining: {:02}:{:02}:{:02}",
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60
    ))
}

/// Whole percent done from a job's modelled `fraction` (0 to 1); 100% only
/// once the device reports the job finished, which is when `fraction` is 1.
pub fn processing_progress_label(fraction: f64) -> String {
    let percent = (fraction * 100.).floor();
    format!("{percent:.0}% done")
}

pub fn processing_elapsed_detail(status: &ProcessingSnapshot) -> Option<String> {
    let observation = status.elapsed.as_ref()?;
    let basis = match observation.basis {
        ProcessingElapsedBasis::HostMonotonicSinceFirstWorkingIncludingPauses => {
            "Host monotonic time since first observed working state, including pauses. Terminal or unavailable status freezes the observation; this is not machine execution time or a countdown."
        }
    };
    let countdown = if observation.estimated_remaining_ms.is_some() {
        " Countdown is approximate programmed XY travel/feed time, excluding observed pauses. It omits acceleration, focus motion and firmware overhead; it is not a machine-reported remaining time."
    } else {
        ""
    };
    Some(format!(
        "{} · {basis}{countdown}",
        processing_elapsed_label(status)?
    ))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ObservedSelection<S> {
    pub revision: u64,
    pub selection: Option<S>,
}

/// A local draft of a selection the engine shares between sessions (the
/// ordinary Process selection), bound to the revision it was read at. The
/// revision shown with a draft is the only one allowed to authorise it.
#[derive(Debug)]
pub struct SharedDraft<S> {
    pub observed: Option<ObservedSelection<S>>,
    pub dirty: bool,
    pub conflict: bool,
    pub needs_control_sync: bool,
    pub source_refresh_pending: bool,
    pub pending: bool,
    pending_generation: Option<u64>,
    pub generation: u64,
    document_id: String,
    document_revision: u64,
}

impl<S> Default for SharedDraft<S> {
    fn default() -> Self {
        Self {
            observed: None,
            dirty: false,
            conflict: false,
            needs_control_sync: false,
            source_refresh_pending: false,
            pending: false,
            pending_generation: None,
            generation: 0,
            document_id: String::new(),
            document_revision: 0,
        }
    }
}

impl<S: Copy + PartialEq> SharedDraft<S> {
    pub fn observe_document(&mut self, id: &str, revision: u64) {
        if self.document_id == id && self.document_revision == revision {
            return;
        }
        let replacement = self.document_id != id;
        self.document_id = id.into();
        self.document_revision = revision;
        self.generation = self.generation.wrapping_add(1);
        // Geometry/order edits do not change the shared setup selection. Keep
        // local drafts and their original CAS base, but require a fresh read for
        // this source revision before allowing preparation. Replacement clears
        // the entire context instead of carrying a draft to another document.
        self.source_refresh_pending = true;
        if replacement {
            self.observed = None;
            self.dirty = false;
            self.conflict = false;
            self.needs_control_sync = false;
        }
        self.pending = false;
        self.pending_generation = None;
    }

    pub fn local_edit(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.dirty = true;
        if self.observed.is_none() {
            self.conflict = true;
        }
    }

    pub fn accept_status(
        &mut self,
        id: &str,
        document_revision: u64,
        revision: u64,
        selection: Option<S>,
    ) -> bool {
        if self.pending || id != self.document_id || document_revision != self.document_revision {
            return false;
        }
        let next = ObservedSelection {
            revision,
            selection,
        };
        if self.observed.is_some_and(|current| {
            revision < current.revision
                || (revision == current.revision && selection != current.selection)
        }) {
            return false;
        }
        let refreshed = std::mem::replace(&mut self.source_refresh_pending, false);
        if self.observed == Some(next) {
            return refreshed;
        }
        if self.dirty {
            // Preserve the revision from which this local draft began. A newer
            // shared revision must be reviewed, never used to bless this draft.
            self.conflict = true;
            return true;
        }
        self.observed = Some(next);
        self.needs_control_sync = true;
        self.generation = self.generation.wrapping_add(1);
        true
    }

    pub fn prepare_plan(&self, local: S) -> Result<(u64, S, bool), &'static str> {
        if self.source_refresh_pending {
            return Err("Wait for current Process selection");
        }
        if self.conflict {
            return Err("The selection changed; check it in the editor");
        }
        let observed = self.observed.ok_or("Wait for current Process selection")?;
        if self.needs_control_sync {
            return Err("Wait for the selection to load");
        }
        if self.dirty {
            return Ok((observed.revision, local, true));
        }
        match observed.selection {
            Some(selection) if selection == local => Ok((observed.revision, selection, false)),
            Some(_) => Err("Process settings changed; check them in the editor"),
            None => Ok((observed.revision, local, true)),
        }
    }

    pub fn begin_prepare(&mut self) -> u64 {
        self.pending = true;
        self.pending_generation = Some(self.generation);
        self.generation
    }

    pub fn finish_prepare(&mut self, generation: u64) -> bool {
        if self.pending_generation != Some(generation) {
            return false;
        }
        self.pending = false;
        self.pending_generation = None;
        true
    }

    pub fn accepted(&mut self, generation: u64, revision: u64, selection: S) -> bool {
        if generation != self.generation {
            return false;
        }
        self.observed = Some(ObservedSelection {
            revision,
            selection: Some(selection),
        });
        self.dirty = false;
        self.conflict = false;
        self.needs_control_sync = false;
        true
    }

    pub fn use_shared(
        &mut self,
        id: &str,
        document_revision: u64,
        revision: u64,
        selection: Option<S>,
    ) -> bool {
        if id != self.document_id || document_revision != self.document_revision || self.pending {
            return false;
        }
        self.observed = Some(ObservedSelection {
            revision,
            selection,
        });
        self.source_refresh_pending = false;
        self.dirty = false;
        self.conflict = false;
        self.needs_control_sync = true;
        self.generation = self.generation.wrapping_add(1);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_draft_waits_for_its_source_and_keeps_its_base_revision() {
        let mut draft = SharedDraft::<u32>::default();
        draft.observe_document("doc", 1);
        assert_eq!(
            draft.prepare_plan(5),
            Err("Wait for current Process selection")
        );
        assert!(draft.accept_status("doc", 1, 3, Some(5)));
        assert!(draft.needs_control_sync);
        draft.needs_control_sync = false;
        assert_eq!(draft.prepare_plan(5), Ok((3, 5, false)));
        draft.local_edit();
        assert_eq!(draft.prepare_plan(6), Ok((3, 6, true)));
        // A newer shared value under a local draft is a conflict to review.
        assert!(draft.accept_status("doc", 1, 4, Some(7)));
        assert!(draft.conflict);
        assert!(draft.use_shared("doc", 1, 4, Some(7)));
        assert!(!draft.conflict && !draft.dirty);
    }

    #[test]
    fn progress_shows_whole_percent() {
        assert_eq!(processing_progress_label(0.999), "99% done");
        assert_eq!(processing_progress_label(1.), "100% done");
    }
}
