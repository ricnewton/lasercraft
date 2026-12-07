//! A single distance gesture: one request in flight and one replaceable target.
#[derive(Clone, Debug, PartialEq)]
pub struct Binding {
    pub document: String,
    pub revision: u64,
    pub context: u64,
    pub candidate: String,
    pub generation: String,
    pub total: f64,
}

#[derive(Debug)]
pub struct Scrub {
    pub id: u64,
    pub binding: Binding,
    pub revision: u64,
    pub target: f64,
    pub in_flight: bool,
    pub released: bool,
    latest: Option<f64>,
    pub acknowledged_revision: Option<u64>,
}
impl Scrub {
    pub fn new(id: u64, binding: Binding, revision: u64, target: f64) -> Self {
        Self {
            id,
            binding,
            revision,
            target,
            in_flight: false,
            released: false,
            latest: None,
            acknowledged_revision: None,
        }
    }
    pub fn update(&mut self, target: f64) {
        self.target = target;
        self.latest = Some(target);
    }
    pub fn dispatch(&mut self) -> f64 {
        self.in_flight = true;
        self.latest = None;
        self.target
    }
    /// Retain only a successful, well-formed command receipt. This does not
    /// advance CAS or authorize a queued seek until a coherent view agrees.
    pub fn retain_acknowledgement(&mut self, ack: Option<u64>) -> Result<(), ()> {
        let ack = ack.ok_or(())?;
        if !self.in_flight || (ack != self.revision && self.revision.checked_add(1) != Some(ack)) {
            return Err(());
        }
        self.acknowledged_revision = Some(ack);
        Ok(())
    }
    /// Only an exact acknowledgement observed on the same binding advances CAS.
    pub fn acknowledge(
        &mut self,
        binding: &Binding,
        observed: u64,
        acknowledged: u64,
    ) -> Result<Option<f64>, ()> {
        if !self.in_flight
            || binding != &self.binding
            || observed != acknowledged
            || (acknowledged != self.revision && self.revision.checked_add(1) != Some(acknowledged))
        {
            return Err(());
        }
        self.acknowledged_revision = None;
        self.revision = acknowledged;
        self.in_flight = false;
        Ok(self.latest.take())
    }
}
/// A released gesture owns its final target until acknowledgement; new presses
/// must neither replace it nor acquire focus that would cancel its continuation.
pub fn pointer_enabled(bound: bool, pending: bool, scrub: Option<&Scrub>) -> bool {
    bound && !scrub.is_some_and(|s| s.released) && (!pending || scrub.is_some())
}
pub fn distance(ratio: f64, total: f64) -> Option<f64> {
    (ratio.is_finite() && total.is_finite() && total > 0.).then(|| ratio.clamp(0., 1.) * total)
}
#[cfg(test)]
mod tests {
    use super::*;
    fn binding() -> Binding {
        Binding {
            document: "d".into(),
            revision: 4,
            context: 7,
            candidate: "c".into(),
            generation: "g".into(),
            total: 50.,
        }
    }
    #[test]
    fn latest_target_is_bounded_and_release_preserves_final_seek() {
        let mut s = Scrub::new(1, binding(), 8, 1.);
        assert_eq!(s.dispatch(), 1.);
        for i in 2..1000 {
            s.update(i as f64 / 20.);
        }
        s.released = true;
        assert_eq!(s.acknowledge(&binding(), 9, 9), Ok(Some(49.95)));
        assert_eq!(s.dispatch(), 49.95);
        assert_eq!(s.acknowledge(&binding(), 10, 10), Ok(None));
        assert!(s.released);
    }
    #[test]
    fn external_revision_and_replacement_cannot_replay() {
        for field in 0..6 {
            let mut s = Scrub::new(1, binding(), 8, 1.);
            s.dispatch();
            s.update(25.);
            let mut changed = binding();
            match field {
                0 => changed.document.push('x'),
                1 => changed.revision += 1,
                2 => changed.context += 1,
                3 => changed.candidate.push('x'),
                4 => changed.generation.push('x'),
                _ => changed.total += 1.,
            }
            assert!(s.acknowledge(&changed, 9, 9).is_err());
        }
        let mut s = Scrub::new(1, binding(), 8, 1.);
        s.dispatch();
        s.update(25.);
        assert!(s.acknowledge(&binding(), 10, 9).is_err());
        assert!(s.acknowledge(&binding(), 10, 10).is_err());
    }
    #[test]
    fn unchanged_revision_is_valid_for_an_acknowledged_noop_seek() {
        let mut s = Scrub::new(1, binding(), 8, 1.);
        s.dispatch();
        s.update(2.);
        assert_eq!(s.acknowledge(&binding(), 8, 8), Ok(Some(2.)));
        assert_eq!(s.revision, 8);
    }
    #[test]
    fn released_gesture_refuses_new_press_until_final_ack() {
        let mut s = Scrub::new(1, binding(), 8, 1.);
        s.dispatch();
        s.update(30.);
        s.released = true;
        // The real pointer handler checks this predicate before focus or update.
        assert!(!pointer_enabled(true, true, Some(&s)));
        if pointer_enabled(true, true, Some(&s)) {
            s.update(45.);
        }
        assert_eq!(s.target, 30.);
        assert_eq!(s.acknowledge(&binding(), 9, 9), Ok(Some(30.)));
        assert_eq!(s.dispatch(), 30.);
        assert!(!pointer_enabled(true, true, Some(&s)));
        assert_eq!(s.acknowledge(&binding(), 10, 10), Ok(None));
        // The completion route now retires the released gesture.
        assert!(pointer_enabled(true, false, None));
        assert!(!pointer_enabled(true, true, None));
        assert!(!pointer_enabled(false, false, None));
    }
    #[test]
    fn retained_ack_waits_without_replaying_and_rejects_changed_authority() {
        for changed_revision in [false, true] {
            let mut s = Scrub::new(75, binding(), 18, 25.);
            assert_eq!(s.dispatch(), 25.);
            s.update(37.5);
            s.released = true;
            assert_eq!(s.retain_acknowledgement(Some(19)), Ok(()));
            // Arbitrarily many unavailable snapshots do not change CAS or
            // dispatch a second command. Only a coherent observation may act.
            for _ in 0..8 {
                assert_eq!(s.revision, 18);
                assert_eq!(s.acknowledged_revision, Some(19));
                assert!(s.in_flight);
                assert_eq!(s.target, 37.5);
            }
            let mut current = binding();
            if !changed_revision {
                current.generation.push('x');
            }
            assert!(
                s.acknowledge(&current, if changed_revision { 20 } else { 19 }, 19)
                    .is_err()
            );
        }
    }

    #[test]
    fn endpoints_and_invalid_ranges() {
        assert_eq!(distance(0., 23.4), Some(0.));
        assert_eq!(distance(1., 23.4), Some(23.4));
        assert_eq!(distance(0.5, 23.4), Some(11.7));
        for total in [0., -1., f64::NAN, f64::INFINITY] {
            assert_eq!(distance(0.5, total), None);
        }
        assert_eq!(distance(f64::NAN, 1.), None);
    }
}
