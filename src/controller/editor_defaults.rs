//! Application editing choices only. No artwork, placement or device authority.
use super::*;
use crate::material_context::{MaterialContext, ProfileOrigin, VectorAssignment};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct EditorDefaults {
    schema_version: u32,
    material: MaterialContext,
    pub(super) profile: VectorAssignment,
}
impl Default for EditorDefaults {
    fn default() -> Self {
        Self {
            schema_version: 1,
            material: MaterialContext::default(),
            profile: VectorAssignment::defaults(0),
        }
    }
}
impl EditorDefaults {
    pub(super) fn decode(bytes: &[u8]) -> Result<Self, DocumentError> {
        let value: Self = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
        value.validate()?;
        Ok(value)
    }
    fn validate(&self) -> Result<(), DocumentError> {
        if self.schema_version != 1 || self.profile.shape_id != 0 {
            return Err("Invalid editor default schema or profile template".into());
        }
        self.material.validate()?;
        self.profile.validate()
    }
}
impl Controller {
    pub(super) fn fresh_document(&self) -> Document {
        let mut doc = Document::default();
        if let Some(defaults) = &self.editor_defaults {
            doc.material_contexts = vec![defaults.material.clone()];
        }
        doc
    }
    /// Only missing bindings are new artwork. Saved, pasted and duplicated bindings survive.
    pub(super) fn initialize_new_vector_bindings(&self, next: &mut Document) {
        let bound: std::collections::HashSet<u64> = next
            .processing_settings
            .iter()
            .map(|b| b.shape_id)
            .collect();
        let missing: std::collections::HashSet<u64> = next
            .shapes
            .iter()
            .filter(|s| !matches!(s, Shape::Bitmap { .. }) && !bound.contains(&s.id()))
            .map(Shape::id)
            .collect();
        let defaults = self.active_processing_defaults();
        // Fill falls back to Outline for shapes that can't be filled.
        let unfillable: std::collections::HashSet<u64> =
            if defaults.active_operation == crate::material_context::VectorOperation::Fill {
                next.shapes
                    .iter()
                    .filter(|shape| {
                        missing.contains(&shape.id())
                            && crate::engraving_geometry::shape_geometry(shape)
                                .is_ok_and(|g| !g.fill_eligible)
                    })
                    .map(Shape::id)
                    .collect()
            } else {
                Default::default()
            };
        // Also keeps the bindings in shape id order.
        next.initialize_vector_bindings();
        if missing.is_empty() {
            return;
        }
        for binding in &mut next.processing_settings {
            let id = binding.shape_id;
            if !missing.contains(&id) {
                continue;
            }
            *binding = defaults.clone();
            binding.shape_id = id;
            if unfillable.contains(&id) {
                binding.fill.settings.engraving_style =
                    crate::material_context::EngravingStyle::Outline;
                binding.fill.origin = ProfileOrigin::Custom;
            }
            // A profile can originate in another open project. Do not attribute its
            // values to this document's selected material.
            for origin in [
                &mut binding.score.origin,
                &mut binding.fill.origin,
                &mut binding.cut.origin,
            ] {
                if let ProfileOrigin::OfficialRecipe { provenance } = origin {
                    let matches = next
                        .material_contexts
                        .first()
                        .and_then(|c| c.material.as_ref())
                        .is_some_and(|m| {
                            m.id == provenance.recipe_key.material_id
                                && m.catalogue_snapshot_sha256
                                    == provenance.catalogue_snapshot_sha256
                                && m.source_detail_sha256 == provenance.source_detail_sha256
                        });
                    if !matches {
                        *origin = ProfileOrigin::Custom;
                    }
                }
            }
        }
    }
    pub(super) fn remember_operation(
        &mut self,
        operation: crate::material_context::VectorOperation,
    ) -> Result<(), DocumentError> {
        // New artwork never starts as an Info note: a shape drawn after
        // labelling must still cut unless it is marked Info itself.
        if !operation.is_output() {
            return Ok(());
        }
        let mut profile = self.active_processing_defaults().clone();
        profile.active_operation = operation;
        if profile == *self.active_processing_defaults() {
            return Ok(());
        }
        self.validate_profile_candidate(self.document(), &profile)?;
        let mut defaults = self.editor_defaults.clone().unwrap_or_default();
        defaults.profile = profile.clone();
        let before = self.snapshot();
        let stamp = self.reserve_history_stamp()?;
        self.save_editor_defaults(defaults)?;
        *self.active_processing_defaults_mut() = profile;
        self.push_history(before, self.snapshot(), None, stamp);
        Ok(())
    }
    pub(super) fn save_editor_defaults(
        &mut self,
        defaults: EditorDefaults,
    ) -> Result<(), DocumentError> {
        defaults.validate()?;
        if self.editor_defaults.as_ref() == Some(&defaults) {
            return Ok(());
        }
        if let Some(path) = &self.application_storage {
            let bytes = serde_json::to_vec(&defaults).map_err(|e| e.to_string())?;
            crate::application_storage::save_editor_defaults(path, &bytes)
                .map_err(|e| e.to_string())?;
        }
        self.editor_defaults = Some(defaults);
        Ok(())
    }
    /// Called only after the entire guarded candidate has validated, before commit.
    pub(super) fn remember_processing_changes(
        &mut self,
        next: &Document,
    ) -> Result<(), DocumentError> {
        let mut defaults = self.editor_defaults.clone().unwrap_or_default();
        defaults.profile = self.active_processing_defaults().clone();
        let mut changed = false;
        for binding in &next.processing_settings {
            let Some(old) = self
                .document
                .processing_settings
                .iter()
                .find(|b| b.shape_id == binding.shape_id)
            else {
                continue;
            };
            // Info is never remembered: artwork drawn after a label still cuts.
            if binding != old && binding.active_operation.is_output() {
                defaults.profile.active_operation = binding.active_operation;
            }
            if binding.active_operation != old.active_operation
                && binding.active_operation.is_output()
            {
                defaults.profile.active_operation = binding.active_operation;
                changed = true;
            }
            if binding.score != old.score {
                defaults.profile.score = binding.score.clone();
                changed = true;
            }
            if binding.fill != old.fill {
                defaults.profile.fill = binding.fill.clone();
                changed = true;
            }
            if binding.cut != old.cut {
                defaults.profile.cut = binding.cut.clone();
                changed = true;
            }
        }
        if changed {
            let profile = defaults.profile.clone();
            self.validate_profile_candidate(next, &profile)?;
            self.save_editor_defaults(defaults)?;
            *self.active_processing_defaults_mut() = profile;
        }
        Ok(())
    }
    pub(super) fn material_defaults_candidate(
        &self,
        next: &Document,
    ) -> Result<EditorDefaults, DocumentError> {
        let mut defaults = self.editor_defaults.clone().unwrap_or_default();
        defaults.profile = self.active_processing_defaults().clone();
        defaults.material = next.material_contexts.first().cloned().unwrap_or_default();
        let applied = defaults.material.defaults.as_ref();
        macro_rules! remember_applied {
            ($slot:ident) => {
                if let Some(profile) = applied
                    .map(|p| &p.$slot)
                    .filter(|p| matches!(p.origin, ProfileOrigin::OfficialRecipe { .. }))
                {
                    defaults.profile.$slot = profile.clone();
                } else if applied.is_none()
                    || matches!(
                        defaults.profile.$slot.origin,
                        ProfileOrigin::OfficialRecipe { .. }
                    )
                {
                    defaults.profile.$slot.origin = ProfileOrigin::Custom;
                }
            };
        }
        remember_applied!(score);
        let style = defaults.profile.fill.settings.engraving_style;
        let width = defaults.profile.fill.settings.outline_width_mm;
        remember_applied!(fill);
        if defaults.profile.fill.settings.engraving_style != style
            || defaults.profile.fill.settings.outline_width_mm != width
        {
            defaults.profile.fill.settings.engraving_style = style;
            defaults.profile.fill.settings.outline_width_mm = width;
            defaults.profile.fill.origin = ProfileOrigin::Custom;
        }
        remember_applied!(cut);
        defaults.validate()?;
        Ok(defaults)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::material_context::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    fn database() -> std::path::PathBuf {
        let directory = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/editor-default-tests")
            .join(format!(
                "{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
        std::fs::create_dir_all(&directory).unwrap();
        directory.join("library.sqlite3")
    }
    fn owner(path: &Path) -> Controller {
        let mut controller = Controller::new();
        controller
            .use_application_storage(path.to_path_buf())
            .unwrap();
        controller
    }
    fn material(c: &mut Controller) -> ApplyCanvasMaterial {
        let catalogue: Catalogue = serde_json::from_str(include_str!(
            "../../tests/fixtures/material-context/birch1137.json"
        ))
        .unwrap();
        let digest = catalogue.snapshot_sha256().unwrap();
        c.material_catalogue = Some((Arc::new(catalogue), digest.clone()));
        ApplyCanvasMaterial {
            scope: crate::output::OutputScope::PRIMARY,
            material_choice: MaterialChoice::Catalogue { material_id: 1137 },
            explicit_variants: Vec::new(),
            laser_power_code: None,
            expected_catalogue_sha256: Some(digest),
            expected_selection_epoch: c.selection_epoch,
            expected_context_fingerprint: c.document().material_context_fingerprint(),
        }
    }
    #[test]
    fn material_change_preserves_outline_intent_for_existing_new_and_restarted_shapes() {
        let path = database();
        let mut c = owner(&path);
        let a = c.add_ellipse(20., 20., 10., 10.).unwrap();
        c.set_vector_operation(a, VectorOperation::Fill, c.selection_epoch)
            .unwrap();
        c.set_fill_settings(
            a,
            FillSettings {
                engraving_style: EngravingStyle::Outline,
                outline_width_mm: 0.8,
                ..Default::default()
            },
            c.selection_epoch,
        )
        .unwrap();
        let request = material(&mut c);
        c.apply_canvas_material(&request).unwrap();
        let b = c.add_ellipse(40., 20., 10., 10.).unwrap();
        for id in [a, b] {
            let f = &c.document().vector_assignment(id).unwrap().fill.settings;
            assert_eq!(f.engraving_style, EngravingStyle::Outline);
            assert_eq!(f.outline_width_mm, 0.8);
        }
        drop(c);
        let mut c = owner(&path);
        let id = c.add_ellipse(20., 20., 10., 10.).unwrap();
        let f = &c.document().vector_assignment(id).unwrap().fill.settings;
        assert_eq!(f.engraving_style, EngravingStyle::Outline);
        assert_eq!(f.outline_width_mm, 0.8);
    }

    #[test]
    fn reapplying_same_material_is_undoable_when_it_changes_only_the_sheet_profile() {
        let mut c = Controller::new();
        let request = material(&mut c);
        c.apply_canvas_material(&request).unwrap();
        let id = c.add_rectangle(1., 2., 10., 10.).unwrap();
        c.set_process_settings(
            id,
            ProcessingMode::Score,
            ProcessSettings {
                power_percent: 37.,
                speed_mm_s: 60.,
                passes: 2,
                cut_options: Default::default(),
            },
        )
        .unwrap();
        let custom_profile = c.active_processing_defaults().clone();
        c.delete_targets(&[SelectionTarget::Shape { id }]).unwrap();
        let request = material(&mut c);
        let response = c.apply_canvas_material(&request).unwrap();
        assert_eq!(response["changed"], true);
        assert!(c.document().shapes.is_empty());
        assert_ne!(c.active_processing_defaults(), &custom_profile);
        assert!(c.undo());
        assert_eq!(c.active_processing_defaults(), &custom_profile);
        let future_id = c.add_rectangle(1., 2., 10., 10.).unwrap();
        assert_eq!(
            c.document()
                .vector_assignment(future_id)
                .unwrap()
                .score
                .settings
                .power_percent,
            37.
        );
    }
    #[test]
    fn remembered_defaults_restart_new_document_all_profiles_and_saved_project_isolation() {
        let path = database();
        let mut c = owner(&path);
        let id = c.add_rectangle(1., 2., 10., 10.).unwrap();
        let original = c.document().to_json().unwrap();
        let request = material(&mut c);
        c.apply_canvas_material(&request).unwrap();
        c.set_process_settings(
            id,
            ProcessingMode::Score,
            ProcessSettings {
                power_percent: 42.,
                speed_mm_s: 60.,
                passes: 1,
                cut_options: Default::default(),
            },
        )
        .unwrap();
        c.set_vector_operation(id, VectorOperation::Fill, c.selection_epoch)
            .unwrap();
        c.set_fill_settings(
            id,
            FillSettings {
                power_percent: 35.,
                speed_mm_s: 80.,
                passes: 3,
                ..FillSettings::default()
            },
            c.selection_epoch,
        )
        .unwrap();
        c.set_vector_operation(id, VectorOperation::Cut, c.selection_epoch)
            .unwrap();
        c.set_process_settings(
            id,
            ProcessingMode::Cut,
            ProcessSettings {
                power_percent: 71.,
                speed_mm_s: 9.,
                passes: 2,
                cut_options: Default::default(),
            },
        )
        .unwrap();
        let expected = c.document().vector_assignment(id).unwrap().clone();
        let mut peer = c.application_peer();
        assert!(peer.document().shapes.is_empty());
        let peer_id = peer.add_rectangle(0., 0., 3., 3.).unwrap();
        assert_eq!(
            peer.document().vector_assignment(peer_id).unwrap().score,
            expected.score
        );
        c.clear();
        assert!(c.document().shapes.is_empty());
        assert_eq!(
            c.document().material_contexts[0]
                .material
                .as_ref()
                .unwrap()
                .id,
            1137
        );
        let id = c.add_rectangle(0., 0., 4., 4.).unwrap();
        assert_eq!(c.document().vector_assignment(id).unwrap(), &expected);
        let mut restarted = owner(&path);
        assert!(restarted.document().shapes.is_empty());
        assert_eq!(
            restarted.document().material_contexts[0]
                .material
                .as_ref()
                .unwrap()
                .id,
            1137
        );
        let id = restarted.add_rectangle(0., 0., 4., 4.).unwrap();
        assert_eq!(
            restarted.document().vector_assignment(id).unwrap(),
            &expected
        );
        restarted.load_json(&original).unwrap();
        assert_eq!(restarted.document().to_json().unwrap(), original);
        let second = restarted.add_rectangle(1., 1., 2., 2.).unwrap();
        assert_eq!(
            restarted
                .document()
                .vector_assignment(second)
                .unwrap()
                .active_operation,
            VectorOperation::Cut
        );
        assert_eq!(
            restarted
                .document()
                .vector_assignment(1)
                .unwrap()
                .active_operation,
            VectorOperation::Score
        );
        // Merely opening another project cannot rewrite application preferences.
        assert_eq!(owner(&path).editor_defaults, c.editor_defaults);
        assert!(Controller::new().editor_defaults.is_none());
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }
    #[test]
    fn remembered_defaults_refused_preview_stale_and_storage_failures_are_atomic() {
        let path = database();
        let mut c = owner(&path);
        let id = c.add_rectangle(0., 0., 5., 5.).unwrap();
        c.set_vector_operation(id, VectorOperation::Cut, c.selection_epoch)
            .unwrap();
        let saved = crate::application_storage::editor_defaults(&path).unwrap();
        let request = material(&mut c);
        c.preview_canvas_material(&request).unwrap();
        let mut stale = request.clone();
        stale.expected_selection_epoch += 1;
        assert!(c.apply_canvas_material(&stale).is_err());
        assert!(
            c.set_fill_settings(
                id,
                FillSettings {
                    power_percent: 101.,
                    ..FillSettings::default()
                },
                c.selection_epoch
            )
            .is_err()
        );
        assert!(
            c.set_vector_operation(id, VectorOperation::Score, c.selection_epoch + 1)
                .is_err()
        );
        assert_eq!(
            crate::application_storage::editor_defaults(&path).unwrap(),
            saved
        );
        let before = c.document().to_json().unwrap();
        let invalid_database = path.parent().unwrap().join("directory.sqlite3");
        std::fs::create_dir(&invalid_database).unwrap();
        c.application_storage = Some(invalid_database);
        assert!(
            c.set_vector_operation(id, VectorOperation::Score, c.selection_epoch)
                .is_err()
        );
        assert_eq!(c.document().to_json().unwrap(), before);
        assert_eq!(c.editor_defaults, owner(&path).editor_defaults);
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }
    #[test]
    fn remembered_defaults_operation_intent_active_profile_edits_and_tab_authority() {
        let mut c = Controller::new();
        let first = c.add_rectangle(0., 0., 3., 3.).unwrap();
        let second = c.add_rectangle(4., 0., 3., 3.).unwrap();
        c.set_vector_operation(first, VectorOperation::Cut, c.selection_epoch)
            .unwrap();
        assert!(
            !c.set_vector_operation(second, VectorOperation::Score, c.selection_epoch)
                .unwrap()
        );
        assert_eq!(
            c.editor_defaults.as_ref().unwrap().profile.active_operation,
            VectorOperation::Score
        );
        c.set_vector_operation(first, VectorOperation::Fill, c.selection_epoch)
            .unwrap();
        c.set_process_settings(
            second,
            ProcessingMode::Score,
            ProcessSettings {
                power_percent: 33.,
                speed_mm_s: 40.,
                passes: 2,
                cut_options: Default::default(),
            },
        )
        .unwrap();
        assert_eq!(
            c.editor_defaults.as_ref().unwrap().profile.active_operation,
            VectorOperation::Score
        );
        let mut peer = c.application_peer();
        let id = peer.add_rectangle(0., 0., 3., 3.).unwrap();
        peer.set_vector_operation(id, VectorOperation::Cut, peer.selection_epoch)
            .unwrap();
        let original = c.document().to_json().unwrap();
        c.sync_application_from(&peer);
        assert_eq!(c.document().to_json().unwrap(), original);
        let id = c.add_rectangle(0., 0., 3., 3.).unwrap();
        assert_eq!(
            c.document().vector_assignment(id).unwrap().active_operation,
            VectorOperation::Score,
            "new artwork follows this sheet's saved profile, not the application's changed profile"
        );
    }
    #[test]
    fn remembered_defaults_unknown_and_sparse_material_preserve_unapplied_profiles() {
        let mut c = Controller::new();
        let id = c.add_rectangle(0., 0., 3., 3.).unwrap();
        let req = material(&mut c);
        c.apply_canvas_material(&req).unwrap();
        c.set_process_settings(
            id,
            ProcessingMode::Score,
            ProcessSettings {
                power_percent: 37.,
                speed_mm_s: 60.,
                passes: 2,
                cut_options: Default::default(),
            },
        )
        .unwrap();
        c.set_fill_settings(
            id,
            FillSettings {
                power_percent: 27.,
                ..FillSettings::default()
            },
            c.selection_epoch,
        )
        .unwrap();
        let unknown = ApplyCanvasMaterial {
            material_choice: MaterialChoice::Unknown,
            expected_catalogue_sha256: None,
            expected_context_fingerprint: c.document().material_context_fingerprint(),
            ..req
        };
        c.apply_canvas_material(&unknown).unwrap();
        let id = c.add_rectangle(0., 0., 3., 3.).unwrap();
        assert_eq!(
            c.document()
                .vector_assignment(id)
                .unwrap()
                .score
                .settings
                .power_percent,
            37.
        );
        assert_eq!(
            c.document()
                .vector_assignment(id)
                .unwrap()
                .fill
                .settings
                .power_percent,
            27.
        );
        assert_eq!(
            c.document().vector_assignment(id).unwrap().cut.origin,
            ProfileOrigin::Custom
        );
        let mut catalogue = (*c.material_catalogue.as_ref().unwrap().0).clone();
        catalogue.materials[0].raw_detail["machineParas"]
            .as_array_mut()
            .unwrap()
            .retain(|row| row["processingType"]["code"] != "FILL_VECTOR_ENGRAVING");
        let digest = catalogue.snapshot_sha256().unwrap();
        c.material_catalogue = Some((Arc::new(catalogue), digest.clone()));
        let sparse = ApplyCanvasMaterial {
            material_choice: MaterialChoice::Catalogue { material_id: 1137 },
            expected_catalogue_sha256: Some(digest),
            expected_context_fingerprint: c.document().material_context_fingerprint(),
            ..unknown
        };
        c.apply_canvas_material(&sparse).unwrap();
        c.clear();
        let id = c.add_rectangle(0., 0., 3., 3.).unwrap();
        let binding = c.document().vector_assignment(id).unwrap();
        assert_eq!(binding.score.settings.power_percent, 50.);
        assert_eq!(binding.fill.settings.power_percent, 27.);
        assert_eq!(binding.fill.origin, ProfileOrigin::Custom);
        assert!(matches!(
            binding.score.origin,
            ProfileOrigin::OfficialRecipe { .. }
        ));
    }
    #[test]
    fn remembered_defaults_validated_bounded_and_no_document_or_device_fields() {
        let path = database();
        let mut c = owner(&path);
        let req = material(&mut c);
        c.apply_canvas_material(&req).unwrap();
        let bytes = crate::application_storage::editor_defaults(&path)
            .unwrap()
            .unwrap();
        let mut value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        value["placement_setup"] = serde_json::json!({});
        assert!(EditorDefaults::decode(&serde_json::to_vec(&value).unwrap()).is_err());
        value.as_object_mut().unwrap().remove("placement_setup");
        value["profile"]["cut"]["settings"]["speed_mm_s"] = serde_json::json!(-1);
        assert!(EditorDefaults::decode(&serde_json::to_vec(&value).unwrap()).is_err());
        assert!(crate::application_storage::save_editor_defaults(&path, &vec![0; 65537]).is_err());
        // Official profiles only retain their attribution in a matching material document.
        let mut other = c.application_peer();
        other
            .load_json(&Document::default().to_json().unwrap())
            .unwrap();
        let id = other.add_rectangle(0., 0., 3., 3.).unwrap();
        assert_eq!(
            other.document().vector_assignment(id).unwrap().cut.origin,
            ProfileOrigin::Custom
        );
        assert_eq!(
            crate::application_storage::editor_defaults(&path)
                .unwrap()
                .unwrap(),
            bytes
        );
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }
    /// Every way of making new vector artwork gets the same binding: the same
    /// operation, and the selected material's recipe power once one is applied.
    #[test]
    fn drawn_and_imported_artwork_share_default_operation_and_material_power() {
        const SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" width="100mm" height="100mm" viewBox="0 0 100 100" fill="none" stroke="#000"><rect x="10" y="15" width="20" height="10"/><path d="M40 40 L60 40 L60 60 Z"/></svg>"##;
        fn create_all(c: &mut Controller) -> Vec<u64> {
            let mut ids = vec![
                c.create_rectangle(10., 10., 20., 10., Default::default(), c.selection_epoch)
                    .unwrap(),
                c.add_ellipse(40., 10., 10., 10.).unwrap(),
                c.create_line(
                    Point { x: 10., y: 40. },
                    Point { x: 30., y: 40. },
                    c.selection_epoch,
                )
                .unwrap(),
                c.create_polygon(60., 10., 10., 10., c.selection_epoch)
                    .unwrap(),
                c.create_star(80., 10., 10., 10., c.selection_epoch)
                    .unwrap(),
                c.add_path(vec![
                    Point { x: 10., y: 60. },
                    Point { x: 20., y: 60. },
                    Point { x: 20., y: 70. },
                    Point { x: 10., y: 60. },
                ])
                .unwrap(),
            ];
            ids.extend(c.import_svg_design(SVG).unwrap().shape_ids);
            ids
        }
        fn assert_same(c: &Controller, ids: &[u64]) -> VectorAssignment {
            let mut expected = c.document().vector_assignment(ids[0]).unwrap().clone();
            expected.shape_id = 0;
            for id in ids {
                let mut binding = c.document().vector_assignment(*id).unwrap().clone();
                binding.shape_id = 0;
                assert_eq!(binding, expected, "shape {id} got a different default");
            }
            expected
        }
        let mut c = Controller::new();
        let ids = create_all(&mut c);
        let fresh = assert_same(&c, &ids);
        assert_eq!(fresh, VectorAssignment::defaults(0));

        // A remembered operation applies to imported artwork as much as drawn.
        let first = c.document().shapes[0].id();
        c.set_vector_operation(first, VectorOperation::Cut, c.selection_epoch)
            .unwrap();
        let ids = create_all(&mut c);
        let remembered = assert_same(&c, &ids);
        assert_eq!(remembered.active_operation, VectorOperation::Cut);

        // Once a material is chosen, new artwork uses its recipe, not 1%.
        let request = material(&mut c);
        c.apply_canvas_material(&request).unwrap();
        let ids = create_all(&mut c);
        let recipe = assert_same(&c, &ids);
        assert_eq!(recipe.active_operation, VectorOperation::Cut);
        assert_eq!(recipe.score.settings.power_percent, 50.);
        assert_eq!(recipe.fill.settings.power_percent, 40.);
        assert_eq!(recipe.cut.settings.power_percent, 90.);
        for origin in [
            &recipe.score.origin,
            &recipe.fill.origin,
            &recipe.cut.origin,
        ] {
            assert!(matches!(origin, ProfileOrigin::OfficialRecipe { .. }));
        }
    }

    const BIRCH: i64 = 1137;
    const WALNUT: i64 = 1138;
    /// Birch with a second, slower Cut recipe, and a Walnut of the same 3 mm
    /// whose Cut recipe runs at 80 % power.
    fn birch_and_walnut(c: &mut Controller) {
        let mut catalogue: Catalogue = serde_json::from_str(include_str!(
            "../../tests/fixtures/material-context/birch1137.json"
        ))
        .unwrap();
        let rows = catalogue.materials[0].raw_detail["machineParas"]
            .as_array_mut()
            .unwrap();
        let mut slow = rows.iter().find(|r| r["id"] == 1087248).unwrap().clone();
        slow["id"] = 1087999.into();
        slow["speed"] = 4.into();
        rows.push(slow);
        let mut walnut = catalogue.materials[0].clone();
        walnut.id = WALNUT;
        walnut.raw_detail["id"] = WALNUT.into();
        walnut.raw_detail["name"] = "Walnut".into();
        for row in walnut.raw_detail["machineParas"].as_array_mut().unwrap() {
            row["id"] = (row["id"].as_i64().unwrap() + 1_000_000).into();
            row["materialId"] = WALNUT.into();
            if row["processingType"]["code"] == "VECTOR_CUTTING" {
                row["power"] = 80.into();
            }
        }
        catalogue.materials.push(walnut);
        let digest = catalogue.snapshot_sha256().unwrap();
        c.material_catalogue = Some((Arc::new(catalogue), digest));
    }
    fn apply(c: &mut Controller, material_id: i64, cut_variant: Option<i64>) -> serde_json::Value {
        let digest = c.material_catalogue().unwrap().1.to_owned();
        let explicit_variants = cut_variant
            .map(|id| VariantChoice {
                operation: VectorOperation::Cut,
                recipe_key: cut_key(c, material_id, id),
                variant_id: id,
            })
            .into_iter()
            .collect();
        c.apply_canvas_material(&ApplyCanvasMaterial {
            scope: crate::output::OutputScope::PRIMARY,
            material_choice: MaterialChoice::Catalogue { material_id },
            explicit_variants,
            laser_power_code: None,
            expected_catalogue_sha256: Some(digest),
            expected_selection_epoch: c.selection_epoch,
            expected_context_fingerprint: c.document().material_context_fingerprint(),
        })
        .unwrap()
    }
    fn cut_key(
        c: &Controller,
        material_id: i64,
        variant: i64,
    ) -> crate::material_catalogue::RecipeKey {
        let catalogue = c.material_catalogue().unwrap().0;
        catalogue
            .variants(material_id)
            .unwrap()
            .into_iter()
            .find(|v| v.id == variant)
            .unwrap()
            .key
    }
    /// Picks an official Cut recipe for one object, as the library does.
    fn pick_cut(c: &mut Controller, id: u64, material_id: i64, variant: i64) {
        let key = cut_key(c, material_id, variant);
        let digest = c.material_catalogue().unwrap().1.to_owned();
        c.apply_material_recipe(&[SelectionTarget::Shape { id }], &digest, &key, variant)
            .unwrap();
    }
    fn cut_recipe(c: &Controller, id: u64) -> (i64, i64) {
        match &c.document().vector_assignment(id).unwrap().cut.origin {
            ProfileOrigin::OfficialRecipe { provenance } => {
                (provenance.recipe_key.material_id, provenance.variant_id)
            }
            other => panic!("Cut is not an official recipe: {other:?}"),
        }
    }

    /// The attended session: the canvas material was still Walnut (remembered
    /// from an earlier job) while the artwork had a Birch recipe. Applying the
    /// canvas material gave the artwork Walnut's recipe and said nothing.
    /// A recipe is made for one material, so Walnut still replaces it, but
    /// the preview and the result now say so.
    #[test]
    fn applying_another_material_replaces_and_reports_the_old_recipe() {
        let mut c = Controller::new();
        birch_and_walnut(&mut c);
        apply(&mut c, WALNUT, None);
        let id = c.add_rectangle(0., 0., 10., 10.).unwrap();
        pick_cut(&mut c, id, BIRCH, 1087248);
        assert_eq!(cut_recipe(&c, id), (BIRCH, 1087248));
        let result = apply(&mut c, WALNUT, None);
        assert_eq!(cut_recipe(&c, id), (WALNUT, 2087248));
        let binding = c.document().vector_assignment(id).unwrap();
        assert_eq!(binding.cut.settings.power_percent, 80.);
        assert_eq!(
            result["changes"],
            serde_json::json!([
                "Cut recipe of 1 object changed from 1/8\"(3mm) Birch Plywood to Walnut, because a recipe is made for one material."
            ])
        );
        let result = apply(&mut c, BIRCH, None);
        assert_eq!(cut_recipe(&c, id), (BIRCH, 1087248));
        assert_eq!(
            result["changes"][0],
            "Material changed from Walnut to 1/8\"(3mm) Birch Plywood."
        );
    }

    /// A material with no Cut recipe keeps the old numbers as custom settings
    /// and says so, instead of claiming its recipe was applied.
    #[test]
    fn a_material_without_a_matching_recipe_reports_kept_custom_settings() {
        let mut c = Controller::new();
        birch_and_walnut(&mut c);
        let (mut catalogue, _) = c.material_catalogue.take().unwrap();
        let catalogue_mut = Arc::make_mut(&mut catalogue);
        let mut oak = catalogue_mut.materials[1].clone();
        oak.id = 1139;
        oak.raw_detail["id"] = 1139.into();
        oak.raw_detail["name"] = "Oak".into();
        let rows = oak.raw_detail["machineParas"].as_array_mut().unwrap();
        rows.retain(|row| row["processingType"]["code"] != "VECTOR_CUTTING");
        for row in rows.iter_mut() {
            row["id"] = (row["id"].as_i64().unwrap() + 1_000_000).into();
            row["materialId"] = 1139.into();
        }
        catalogue_mut.materials.push(oak);
        let digest = catalogue_mut.snapshot_sha256().unwrap();
        c.material_catalogue = Some((catalogue, digest));
        let id = c.add_rectangle(0., 0., 10., 10.).unwrap();
        pick_cut(&mut c, id, BIRCH, 1087248);
        let before = c.document().vector_assignment(id).unwrap().cut.settings;
        let result = apply(&mut c, 1139, None);
        assert_eq!(
            c.document().vector_assignment(id).unwrap().cut.settings,
            before
        );
        let changes = result["changes"].to_string();
        assert!(
            changes.contains(
                "Cut settings of 1 object kept as custom settings: Oak has no Cut recipe"
            ),
            "{changes}"
        );
        assert!(!changes.contains("Cut recipe of"), "{changes}");
    }

    #[test]
    fn applying_the_same_material_keeps_the_recipe_the_user_picked() {
        let mut c = Controller::new();
        birch_and_walnut(&mut c);
        let first = c.add_rectangle(0., 0., 10., 10.).unwrap();
        let result = apply(&mut c, BIRCH, Some(1087999));
        assert_eq!(
            result["changes"],
            serde_json::json!([
                "Material set to 1/8\"(3mm) Birch Plywood.",
                "Score settings of 1 object now use the 1/8\"(3mm) Birch Plywood recipe."
            ])
        );
        let second = c.add_rectangle(20., 0., 10., 10.).unwrap();
        pick_cut(&mut c, first, BIRCH, 1087999);
        pick_cut(&mut c, second, BIRCH, 1087248);
        // Again without choosing: the canvas and each object keep their recipe.
        let result = apply(&mut c, BIRCH, None);
        assert_eq!(result["changes"], serde_json::json!([]));
        assert_eq!(cut_recipe(&c, first), (BIRCH, 1087999));
        assert_eq!(cut_recipe(&c, second), (BIRCH, 1087248));
        let defaults = c.document().material_contexts[0].defaults.clone().unwrap();
        assert!(matches!(&defaults.cut.origin,
            ProfileOrigin::OfficialRecipe { provenance } if provenance.variant_id == 1087999));
        // Choosing a recipe in Material applies it to every object.
        let result = apply(&mut c, BIRCH, Some(1087248));
        assert_eq!(cut_recipe(&c, first), (BIRCH, 1087248));
        assert_eq!(
            result["changes"],
            serde_json::json!([
                "Cut settings of 1 object now use the 1/8\"(3mm) Birch Plywood recipe."
            ])
        );
    }
}
