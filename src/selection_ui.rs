//! Source-derived selection policy. Shared ordered selection and epoch remain authority.
use lasercraft::{
    composition::SelectionTarget as T,
    controller::VectorState,
    model::Document,
    session::{LiveReply, SessionMetadata},
};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Observed {
    pub document_id: String,
    pub revision: u64,
    pub targets: Vec<T>,
    pub epoch: u64,
}
impl Observed {
    pub fn snapshot(vector: &VectorState, metadata: &SessionMetadata) -> Self {
        Self {
            document_id: metadata.document_id.clone(),
            revision: metadata.revision,
            targets: vector.selection_targets.clone(),
            epoch: vector.selection_epoch,
        }
    }
    pub fn reply(reply: &LiveReply) -> Option<Self> {
        if !reply.ok {
            return None;
        }
        let vector = reply.result.as_ref()?.get("vector_state")?;
        Some(Self {
            document_id: reply.session.document_id.clone(),
            revision: reply.session.revision,
            targets: serde_json::from_value(vector.get("selection_targets")?.clone()).ok()?,
            epoch: vector.get("selection_epoch")?.as_u64()?,
        })
    }
    /// Composition commits advance exactly one epoch (Controller::commit_composition).
    /// The later authoritative snapshot must match all four fields before intent is adopted.
    pub fn composition_reply(reply: &LiveReply, origin: &Self) -> Option<Self> {
        if !reply.ok
            || reply.session.document_id != origin.document_id
            || reply.session.revision != origin.revision.checked_add(1)?
        {
            return None;
        }
        Some(Self {
            document_id: reply.session.document_id.clone(),
            revision: reply.session.revision,
            targets: serde_json::from_value(
                reply.result.as_ref()?.get("selection_targets")?.clone(),
            )
            .ok()?,
            epoch: origin.epoch.checked_add(1)?,
        })
    }
}
#[derive(Clone, Debug)]
pub enum Transition {
    Selected { last: Option<T>, shift: bool },
    Aligned,
    Distributed,
    LayerOrdered,
    Flipped,
    Transformed,
    Duplicated,
    Composed,
}
#[derive(Clone, Debug, Default)]
pub struct SelectionUi {
    pub observed: Observed,
    pub last: Option<T>,
    pub shift: bool,
}
impl SelectionUi {
    pub fn observe(&mut self, current: Observed) {
        if self.observed.document_id != current.document_id
            || self.observed.targets != current.targets
            || self.observed.epoch != current.epoch
        {
            self.last = None;
            self.shift = false;
        }
        self.observed = current;
    }
    /// An accepted reply is insufficient if an intervening writer changed state.
    pub fn accept(
        &mut self,
        accepted: &Observed,
        current: Observed,
        transition: Transition,
    ) -> bool {
        self.observe(current);
        if &self.observed != accepted {
            return false;
        }
        match transition {
            Transition::Selected { last, shift } => {
                self.last = last;
                self.shift = shift;
            }
            Transition::LayerOrdered | Transition::Flipped | Transition::Transformed => {}
            Transition::Aligned | Transition::Distributed => {
                self.shift = false;
                self.last = self
                    .last
                    .filter(|target| self.observed.targets.contains(target));
            }
            Transition::Duplicated | Transition::Composed => {
                self.shift = false;
                self.last = match self.observed.targets.as_slice() {
                    [target] => Some(*target),
                    _ => None,
                };
            }
        }
        true
    }
    pub fn singleton(&self) -> u64 {
        match self.observed.targets.as_slice() {
            [T::Shape { id }] => *id,
            _ => 0,
        }
    }
    /// The shapes shown as selected.
    pub fn highlighted(&self, document: &Document) -> std::collections::HashSet<u64> {
        lasercraft::controller::resolve_target_leaf_ids(document, &self.observed.targets)
            .map(|ids| ids.into_iter().collect())
            .unwrap_or_default()
    }
    pub fn click(
        &self,
        document: &Document,
        id: u64,
        shift: bool,
    ) -> Result<(Vec<T>, Transition), String> {
        self.click_deep(document, id, shift, false)
    }
    pub fn click_deep(
        &self,
        document: &Document,
        id: u64,
        shift: bool,
        deep: bool,
    ) -> Result<(Vec<T>, Transition), String> {
        if !document.shapes.iter().any(|shape| shape.id() == id) {
            return Err("Outline is no longer available".into());
        }
        let clicked = lasercraft::controller::selection_target_for_shape(document, id, deep)
            .map_err(|error| error.to_string())?;
        if !shift {
            return Ok((
                vec![clicked],
                Transition::Selected {
                    last: Some(clicked),
                    shift: false,
                },
            ));
        }
        let mut targets = self.observed.targets.clone();
        let last = if let Some(index) = targets.iter().position(|target| *target == clicked) {
            targets.remove(index);
            document
                .shapes
                .iter()
                .rev()
                .find_map(|shape| target_containing(document, &targets, shape.id()))
        } else {
            targets.push(clicked);
            Some(clicked)
        };
        Ok((targets, Transition::Selected { last, shift: true }))
    }
    pub fn all_roots(document: &Document) -> Result<Vec<T>, String> {
        let mut targets = Vec::new();
        for shape in &document.shapes {
            let target =
                lasercraft::controller::selection_target_for_shape(document, shape.id(), false)
                    .map_err(|error| error.to_string())?;
            if !targets.contains(&target) {
                targets.push(target);
            }
        }
        Ok(targets)
    }
    /// Enclose whole roots, never silently pull hidden children into a canvas selection.
    pub fn enclosed_roots(
        document: &Document,
        rectangle: lasercraft::composition::TargetBounds,
    ) -> Result<Vec<T>, String> {
        let mut selected = Vec::new();
        for target in Self::all_roots(document)? {
            let leaves = lasercraft::controller::resolve_target_leaf_ids(document, &[target])
                .map_err(|error| error.to_string())?;
            if leaves.iter().any(|id| !document.pickable(*id)) {
                continue;
            }
            let b = lasercraft::controller::targets_bounds_in(document, &[target])
                .map_err(|error| error.to_string())?;
            if b.x >= rectangle.x
                && b.y >= rectangle.y
                && b.x + b.width <= rectangle.x + rectangle.width
                && b.y + b.height <= rectangle.y + rectangle.height
            {
                selected.push(target);
            }
        }
        Ok(selected)
    }
    pub fn can_group(&self) -> bool {
        self.observed.targets.len() >= 2
    }
    pub fn can_ungroup(&self) -> bool {
        self.observed
            .targets
            .iter()
            .any(|target| matches!(target, T::Group { .. }))
    }
    /// One object aligns to the bed; more align to each other.
    pub fn can_align(&self) -> bool {
        !self.observed.targets.is_empty()
    }
    pub fn can_distribute(&self) -> bool {
        self.observed.targets.len() >= 3
    }
}
fn target_containing(document: &Document, roots: &[T], id: u64) -> Option<T> {
    roots.iter().copied().find(|target| {
        lasercraft::controller::resolve_target_leaf_ids(document, &[*target])
            .is_ok_and(|ids| ids.contains(&id))
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    use lasercraft::model::{GroupMember, Shape};
    fn t(id: u64) -> T {
        T::Shape { id }
    }
    fn doc() -> Document {
        let mut c = lasercraft::Controller::new();
        c.load_json(br#"{"version":28,"width_mm":300.0,"height_mm":300.0,"shapes":[{"kind":"rectangle","id":9,"x":80.0,"y":20.0,"width":30.0,"height":20.0},{"kind":"rectangle","id":2,"x":20.0,"y":60.0,"width":40.0,"height":25.0},{"kind":"rectangle","id":7,"x":130.0,"y":100.0,"width":20.0,"height":15.0}],"processing_settings":[{"shape_id":9,"active_operation":"score","score":{"settings":{"power_percent":1.0,"speed_mm_s":20.0,"passes":1},"origin":{"kind":"custom"}},"fill":{"settings":{"power_percent":1.0,"speed_mm_s":80.0,"passes":1,"laser":"laser_20W","process_head":"LASER","density_lines_per_cm":60,"scan_mode":"zMode","scan_angle_degrees":0.0,"angle_type":"incremental","cross_angle":false,"kerf_enabled":false,"kerf_distance_mm":0.0,"defocus_enabled":false,"defocus_distance_mm":3.0,"ramp_enabled":false,"ramp_length_mm":0.5,"ramp_min_power_percent":1.0,"ramp_outer_edge":false,"fill_type":"regular","offset_fill_direction":"IN_TO_OUT"},"origin":{"kind":"software_default"}},"cut":{"settings":{"power_percent":1.0,"speed_mm_s":16.0,"passes":1},"origin":{"kind":"custom"}}},{"shape_id":2,"active_operation":"score","score":{"settings":{"power_percent":1.0,"speed_mm_s":20.0,"passes":1},"origin":{"kind":"custom"}},"fill":{"settings":{"power_percent":1.0,"speed_mm_s":80.0,"passes":1,"laser":"laser_20W","process_head":"LASER","density_lines_per_cm":60,"scan_mode":"zMode","scan_angle_degrees":0.0,"angle_type":"incremental","cross_angle":false,"kerf_enabled":false,"kerf_distance_mm":0.0,"defocus_enabled":false,"defocus_distance_mm":3.0,"ramp_enabled":false,"ramp_length_mm":0.5,"ramp_min_power_percent":1.0,"ramp_outer_edge":false,"fill_type":"regular","offset_fill_direction":"IN_TO_OUT"},"origin":{"kind":"software_default"}},"cut":{"settings":{"power_percent":1.0,"speed_mm_s":16.0,"passes":1},"origin":{"kind":"custom"}}},{"shape_id":7,"active_operation":"score","score":{"settings":{"power_percent":1.0,"speed_mm_s":20.0,"passes":1},"origin":{"kind":"custom"}},"fill":{"settings":{"power_percent":1.0,"speed_mm_s":80.0,"passes":1,"laser":"laser_20W","process_head":"LASER","density_lines_per_cm":60,"scan_mode":"zMode","scan_angle_degrees":0.0,"angle_type":"incremental","cross_angle":false,"kerf_enabled":false,"kerf_distance_mm":0.0,"defocus_enabled":false,"defocus_distance_mm":3.0,"ramp_enabled":false,"ramp_length_mm":0.5,"ramp_min_power_percent":1.0,"ramp_outer_edge":false,"fill_type":"regular","offset_fill_direction":"IN_TO_OUT"},"origin":{"kind":"software_default"}},"cut":{"settings":{"power_percent":1.0,"speed_mm_s":16.0,"passes":1},"origin":{"kind":"custom"}}}],"material_contexts":[],"groups":[],"processing_ordering":"document_order","planning_assignments":[],"output_scopes":[]}"#).unwrap();
        c.document().clone()
    }
    fn observed(targets: Vec<T>, epoch: u64) -> Observed {
        Observed {
            document_id: "doc".into(),
            revision: 4,
            targets,
            epoch,
        }
    }
    fn grouped_doc() -> Document {
        let mut d = doc();
        d.groups.push(lasercraft::model::ShapeGroup {
            id: 10,
            members: vec![GroupMember::Shape { id: 9 }, GroupMember::Shape { id: 7 }],
        });
        d
    }
    #[test]
    fn marquee_requires_whole_shown_unlocked_roots_and_accepts_open_paths() {
        use lasercraft::composition::TargetBounds;
        let mut d = grouped_doc();
        let r = TargetBounds {
            x: 0.,
            y: 0.,
            width: 160.,
            height: 120.,
        };
        assert_eq!(
            SelectionUi::enclosed_roots(&d, r).unwrap(),
            [T::Group { id: 10 }, t(2)]
        );
        let small = TargetBounds { width: 120., ..r };
        assert_eq!(SelectionUi::enclosed_roots(&d, small).unwrap(), [t(2)]);
        for (hidden, locked) in [(Some(true), None), (Some(false), Some(true))] {
            d.set_object_state(&[9], hidden, locked);
            assert_eq!(SelectionUi::enclosed_roots(&d, r).unwrap(), [t(2)]);
        }
        d.set_object_state(&[9], None, Some(false));
        d.shapes[1] = Shape::Path {
            id: 2,
            transform: Default::default(),
            points: vec![
                lasercraft::model::Point { x: 20., y: 60. },
                lasercraft::model::Point { x: 60., y: 60. },
            ],
        };
        assert_eq!(SelectionUi::enclosed_roots(&d, small).unwrap(), [t(2)]);
    }
    #[test]
    fn shift_click_on_a_grouped_leaf_adds_the_group_and_admits_alignment() {
        let d = grouped_doc();
        let group = T::Group { id: 10 };
        let mut s = SelectionUi::default();
        s.observe(observed(vec![t(2)], 1));
        let (targets, event) = s.click(&d, 9, true).unwrap();
        assert_eq!(targets, [t(2), group]);
        let accepted = observed(targets, 2);
        assert!(s.accept(&accepted, accepted.clone(), event));
        assert_eq!(s.last, Some(group));
        assert!(s.can_align());
        assert!(s.accept(&accepted, accepted.clone(), Transition::Aligned));
        assert!(!s.shift);
        assert_eq!(s.last, Some(group));
        let other = observed(vec![t(9), t(2)], 3);
        s.observe(other);
        assert!(s.last.is_none());
    }
    #[test]
    fn group_removal_and_deep_click_keep_only_current_typed_targets() {
        let d = grouped_doc();
        let group = T::Group { id: 10 };
        let mut s = SelectionUi::default();
        s.observe(observed(vec![group, t(2)], 1));
        let (targets, event) = s.click(&d, 7, true).unwrap();
        assert_eq!(targets, [t(2)]);
        let accepted = observed(targets, 2);
        s.accept(&accepted, accepted.clone(), event);
        assert_eq!(s.last, Some(t(2)));
        let (targets, _) = s.click_deep(&d, 9, true, true).unwrap();
        assert_eq!(targets, [t(2), t(9)]);
        s.observe(observed(vec![group, t(2)], 3));
        assert!(s.can_align());
    }
    #[test]
    fn shift_click_order_is_separate_from_ids() {
        let d = doc();
        let mut s = SelectionUi::default();
        s.observe(observed(vec![t(7), t(2), t(9)], 1));
        assert!(s.can_align());
        let (targets, event) = s.click(&d, 2, true).unwrap();
        assert_eq!(targets, [t(7), t(9)]);
        let accepted = observed(targets, 2);
        assert!(s.accept(&accepted, accepted.clone(), event));
        assert_eq!(s.last, Some(t(7)));
        let (targets, event) = s.click(&d, 2, true).unwrap();
        assert_eq!(targets, [t(7), t(9), t(2)]);
        let accepted = observed(targets, 3);
        s.accept(&accepted, accepted.clone(), event);
        assert_eq!(s.last, Some(t(2)));
        s.accept(&accepted, accepted.clone(), Transition::Aligned);
        assert!(!s.shift);
        assert_eq!(s.last, Some(t(2)));
        let (targets, event) = s.click(&d, 2, false).unwrap();
        let accepted = observed(targets, 4);
        s.accept(&accepted, accepted.clone(), event);
        assert_eq!(s.last, Some(t(2)));
        assert!(s.can_align() && !s.can_distribute());
    }
    #[test]
    fn accepted_reply_cannot_install_intent_after_external_epoch_or_source_change() {
        let accepted = observed(vec![t(9), t(2)], 3);
        let mut s = SelectionUi::default();
        let newer = observed(vec![t(7)], 4);
        assert!(!s.accept(&accepted, newer.clone(), Transition::Aligned));
        assert_eq!(s.observed, newer);
        assert!(s.last.is_none());
        let mut replaced = accepted.clone();
        replaced.document_id = "replacement".into();
        assert!(!s.accept(
            &accepted,
            replaced,
            Transition::Selected {
                last: Some(t(9)),
                shift: true
            }
        ));
        assert!(!s.shift);
        let mut edited = accepted.clone();
        edited.revision += 1;
        assert!(!s.accept(&accepted, edited, Transition::Aligned));
        assert!(s.last.is_none());
    }
    #[test]
    fn shift_click_mixes_kinds() {
        let mut d = doc();
        d.shapes[2] = Shape::Path {
            transform: Default::default(),
            id: 7,
            points: vec![
                lasercraft::model::Point { x: 130.0, y: 100.0 },
                lasercraft::model::Point { x: 140.0, y: 100.0 },
            ],
        };
        let mut s = SelectionUi::default();
        s.observe(observed(vec![t(9)], 1));
        assert!(s.can_align());
        assert_eq!(s.click(&d, 7, true).unwrap().0, [t(9), t(7)]);
        assert_eq!(s.observed.targets, [t(9)]);
        s.observe(observed(vec![t(7)], 2));
        assert_eq!(s.click(&d, 9, true).unwrap().0, [t(7), t(9)]);
        assert!(s.can_align());
        assert!(s.click(&d, 9, false).is_ok());
    }
    #[test]
    fn distribution_resets_shift_preserves_valid_keys_and_binds_exact_acceptance() {
        let mut s = SelectionUi::default();
        let initial = observed(vec![t(7), t(9), t(2)], 4);
        s.observe(initial.clone());
        assert!(s.can_distribute());
        s.last = Some(t(2));
        s.shift = true;
        let mut accepted = initial;
        accepted.revision += 1;
        assert!(s.accept(&accepted, accepted.clone(), Transition::Distributed));
        assert!(!s.shift);
        assert_eq!(s.last, Some(t(2)));
        s.last = Some(t(999));
        s.shift = true;
        assert!(s.accept(&accepted, accepted.clone(), Transition::Distributed));
        assert!(s.last.is_none());
        let newer = observed(vec![t(9)], 5);
        assert!(!s.accept(&accepted, newer, Transition::Distributed));
        assert!(!s.can_distribute());
    }
    #[test]
    fn flipped_acceptance_preserves_selection_intent_only_for_exact_reply() {
        let mut s = SelectionUi::default();
        let mut accepted = observed(vec![t(9), t(2)], 4);
        s.observe(accepted.clone());
        s.last = Some(t(2));
        s.shift = true;
        accepted.revision += 1;
        assert!(s.accept(&accepted, accepted.clone(), Transition::Flipped));
        assert_eq!(s.last, Some(t(2)));
        assert!(s.shift);
        let newer = observed(vec![t(7)], 5);
        assert!(!s.accept(&accepted, newer, Transition::Flipped));
        assert!(s.last.is_none());
    }
}
