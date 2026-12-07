//! Project-wide sheet state and guarded sheet operations.
use super::*;
use crate::design::{Design, DesignError, DesignSheet};

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SheetSummary {
    pub id: u64,
    pub name: String,
    pub active: bool,
    pub shape_count: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SheetChange {
    pub changed: bool,
    pub active_sheet_id: u64,
}

#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum SheetError {
    #[error("{0}")]
    Invalid(String),
    /// Names the refused sheet operation.
    #[error("Finish or discard the current Vector before {0}")]
    UnfinishedEdit(&'static str),
    #[error("{0} exhausted")]
    RevisionExhausted(&'static str),
    #[error("History sequence exhausted")]
    HistorySequenceExhausted,
    #[error("No sheet IDs remain")]
    SheetIdsExhausted,
    #[error("Design or retained history resource limit reached")]
    ResourceLimit,
    #[error("A design must keep at least one sheet")]
    LastSheet,
    #[error("Confirm deletion of the populated sheet")]
    ConfirmationRequired,
    #[error(transparent)]
    Design(DesignError),
}

impl ErrorCode for SheetError {
    fn code(&self) -> &'static str {
        match self {
            Self::Invalid(_) | Self::Design(DesignError::Invalid) => "invalid_sheet",
            Self::UnfinishedEdit(_) => "unfinished_edit",
            Self::RevisionExhausted(_) => "revision_exhausted",
            Self::HistorySequenceExhausted => "history_sequence_exhausted",
            Self::SheetIdsExhausted => "sheet_id_exhausted",
            Self::ResourceLimit | Self::Design(DesignError::ResourceLimit) => {
                "design_resource_limit"
            }
            Self::LastSheet => "last_sheet",
            Self::ConfirmationRequired => "confirmation_required",
            Self::Design(DesignError::Project(error)) => error.code(),
            Self::Design(_) => "unsupported_design",
        }
    }
}

#[derive(Clone)]
pub(super) struct SheetEditorState {
    document: Arc<Document>,
    vector: Option<VectorDraft>,
    selected_id: Option<u64>,
    selection: Option<SelectionTarget>,
    selection_targets: Vec<SelectionTarget>,
    history: EditorHistory,
    next_vector_group: u64,
    import_center: Point,
    import_view: ImportView,
}

pub(super) struct SheetRecord {
    pub(super) id: u64,
    pub(super) name: String,
    pub(super) processing_defaults: crate::material_context::VectorAssignment,
    pub(super) parked: Option<SheetEditorState>,
}

pub(super) struct DeletedSheet {
    record: SheetRecord,
    state: SheetEditorState,
    index: usize,
}

pub(super) struct NameChange {
    pub(super) before: Option<String>,
    pub(super) after: Option<String>,
    pub(super) applied_sequence: u64,
    pub(super) undone_sequence: Option<u64>,
}

pub(super) struct ProjectSheets {
    pub(super) project_name: Option<String>,
    pub(super) active_sheet_id: u64,
    pub(super) next_sheet_id: u64,
    pub(super) records: Vec<SheetRecord>,
    pub(super) deleted: Option<DeletedSheet>,
    sequence: u64,
    pub(super) name_undo: Vec<NameChange>,
    pub(super) name_redo: Vec<NameChange>,
}

impl Default for ProjectSheets {
    fn default() -> Self {
        Self::single(None, crate::material_context::VectorAssignment::defaults(0))
    }
}

impl ProjectSheets {
    pub(super) fn single(
        project_name: Option<String>,
        processing_defaults: crate::material_context::VectorAssignment,
    ) -> Self {
        Self {
            project_name,
            active_sheet_id: 1,
            next_sheet_id: 2,
            records: vec![SheetRecord {
                id: 1,
                name: "Sheet 1".to_owned(),
                processing_defaults,
                parked: None,
            }],
            deleted: None,
            sequence: 0,
            name_undo: Vec::new(),
            name_redo: Vec::new(),
        }
    }

    pub(super) fn from_design(design: Design) -> (Self, SheetEditorState) {
        let active_sheet_id = design.active_sheet_id;
        let project_name = design.name.clone();
        let mut records = Vec::with_capacity(design.sheets.len());
        let mut active_state = None;
        for sheet in design.sheets {
            let state = SheetEditorState::empty(Arc::new(sheet.document));
            let record = SheetRecord {
                id: sheet.id,
                name: sheet.name,
                processing_defaults: sheet.processing_defaults,
                parked: if sheet.id == active_sheet_id {
                    None
                } else {
                    Some(state.clone())
                },
            };
            if sheet.id == active_sheet_id {
                active_state = Some(state);
            }
            records.push(record);
        }
        let next_sheet_id = records
            .iter()
            .map(|record| record.id)
            .max()
            .unwrap_or(0)
            .saturating_add(1);
        (
            Self {
                project_name,
                active_sheet_id,
                next_sheet_id,
                records,
                deleted: None,
                sequence: 0,
                name_undo: Vec::new(),
                name_redo: Vec::new(),
            },
            active_state.expect("validated design must contain its active sheet"),
        )
    }

    fn active_index(&self) -> usize {
        self.records
            .iter()
            .position(|record| record.id == self.active_sheet_id)
            .expect("active sheet is retained")
    }

    fn active(&self) -> &SheetRecord {
        &self.records[self.active_index()]
    }

    fn active_mut(&mut self) -> &mut SheetRecord {
        let index = self.active_index();
        &mut self.records[index]
    }

    fn reserve_sequence(&mut self) -> Result<u64, SheetError> {
        let next = self
            .sequence
            .checked_add(1)
            .ok_or(SheetError::HistorySequenceExhausted)?;
        self.sequence = next;
        Ok(next)
    }

    fn clear_parked_redo(&mut self) {
        self.name_redo.clear();
        for record in &mut self.records {
            if let Some(state) = &mut record.parked {
                state.history.redo.clear();
            }
        }
        if let Some(deleted) = &mut self.deleted {
            deleted.state.history.redo.clear();
        }
    }

    pub(super) fn design(&self, active_document: &Document) -> Design {
        let sheets = self
            .records
            .iter()
            .map(|record| {
                let source = if record.id == self.active_sheet_id {
                    active_document
                } else {
                    record
                        .parked
                        .as_ref()
                        .expect("inactive sheets are parked")
                        .document
                        .as_ref()
                };
                let mut document = source.clone();
                document.name = None;
                DesignSheet {
                    id: record.id,
                    name: record.name.clone(),
                    processing_defaults: record.processing_defaults.clone(),
                    document,
                }
            })
            .collect();
        Design {
            format: crate::design::DESIGN_FORMAT.to_owned(),
            version: crate::design::DESIGN_VERSION,
            name: self.project_name.clone(),
            active_sheet_id: self.active_sheet_id,
            sheets,
        }
    }

    fn historical_documents(&self) -> Vec<Arc<Document>> {
        fn add_state(state: &SheetEditorState, out: &mut Vec<Arc<Document>>) {
            out.push(state.document.clone());
            for entry in state.history.undo.iter().chain(&state.history.redo) {
                out.push(entry.before.document.clone());
                out.push(entry.after.document.clone());
            }
        }
        let mut out = Vec::new();
        for record in &self.records {
            if let Some(state) = &record.parked {
                add_state(state, &mut out);
            }
        }
        if let Some(deleted) = &self.deleted {
            add_state(&deleted.state, &mut out);
        }
        out
    }
}

impl SheetEditorState {
    fn empty(document: Arc<Document>) -> Self {
        Self {
            document,
            vector: None,
            selected_id: None,
            selection: None,
            selection_targets: Vec::new(),
            history: EditorHistory::default(),
            next_vector_group: 1,
            import_center: Point { x: 150.0, y: 150.0 },
            import_view: ImportView {
                min: Point { x: 0.0, y: 0.0 },
                max: Point { x: 300.0, y: 300.0 },
            },
        }
    }

    fn capture(controller: &mut Controller) -> Self {
        Self {
            document: controller.document.clone(),
            // A nonempty vector is refused before capture; empty drafts are discarded.
            vector: None,
            selected_id: controller.selected_id,
            selection: controller.selection,
            selection_targets: controller.selection_targets.clone(),
            history: std::mem::take(&mut controller.history),
            next_vector_group: controller.next_vector_group,
            import_center: controller.import_center,
            import_view: controller.import_view,
        }
    }

    fn install(self, controller: &mut Controller, project_name: &Option<String>) {
        let mut document = self.document.as_ref().clone();
        document.name = project_name.clone();
        controller.document = Arc::new(document);
        controller.vector = self.vector;
        controller.selected_id = self.selected_id;
        controller.selection = self.selection;
        controller.selection_targets = self.selection_targets;
        controller.history = self.history;
        controller.next_vector_group = self.next_vector_group;
        controller.import_center = self.import_center;
        controller.import_view = self.import_view;
    }
}

impl Controller {
    /// Bring the candidate's layers in line with the edit, then validate it.
    pub(super) fn validate_document_candidate(
        &self,
        document: &mut Document,
    ) -> Result<(), DocumentError> {
        document.sync_layers(&self.document);
        self.document.check_locked_unchanged(document)?;
        // The other sheets were validated when they were made; check only the
        // candidate, then the aggregate it joins.
        document.validate()?;
        self.sheets
            .design(document)
            .validate_aggregate()
            .map_err(|error| error.to_string().into())
    }

    /// Check `profile` as the active sheet's defaults. `document` is the
    /// current document or a candidate already validated on its own path.
    pub(super) fn validate_profile_candidate(
        &self,
        document: &Document,
        profile: &crate::material_context::VectorAssignment,
    ) -> Result<(), DocumentError> {
        let mut design = self.sheets.design(document);
        design.sheets[self.sheets.active_index()].processing_defaults = profile.clone();
        design
            .validate_aggregate()
            .map_err(|error| error.to_string().into())
    }

    pub fn project_name(&self) -> Option<&str> {
        self.sheets.project_name.as_deref()
    }

    pub fn active_sheet_id(&self) -> u64 {
        self.sheets.active_sheet_id
    }

    /// Return a canonical sheet document copy. `Document.name` is cleared because
    /// project naming belongs to the aggregate and must not vary by sheet.
    pub fn sheet_document(&self, id: u64) -> Option<Document> {
        let record = self.sheets.records.iter().find(|record| record.id == id)?;
        let mut document = if id == self.sheets.active_sheet_id {
            self.document().clone()
        } else {
            record.parked.as_ref()?.document.as_ref().clone()
        };
        document.name = None;
        Some(document)
    }

    /// Fonts the project's text names that aren't installed, in sheet and
    /// shape order. That text draws its saved outline until another font is
    /// picked for it.
    pub fn missing_fonts(&self) -> Vec<FontRef> {
        let installed = self.fonts.list();
        let mut missing = Vec::new();
        for record in &self.sheets.records {
            let document = match &record.parked {
                Some(parked) if record.id != self.sheets.active_sheet_id => &parked.document,
                _ => &self.document,
            };
            for shape in &document.shapes {
                if let Shape::Text { spec, .. } = shape
                    && spec.font.find_in(installed.iter()).is_none()
                    && !missing.contains(&spec.font)
                {
                    missing.push(spec.font.clone());
                }
            }
        }
        missing
    }

    pub fn sheets(&self) -> Vec<SheetSummary> {
        self.sheets
            .records
            .iter()
            .map(|record| {
                let document = if record.id == self.sheets.active_sheet_id {
                    &self.document
                } else {
                    &record
                        .parked
                        .as_ref()
                        .expect("inactive sheets are parked")
                        .document
                };
                SheetSummary {
                    id: record.id,
                    name: record.name.clone(),
                    active: record.id == self.sheets.active_sheet_id,
                    shape_count: document.shapes.len(),
                }
            })
            .collect()
    }

    fn preflight_activation(&self) -> Result<(u64, u64), SheetError> {
        if self.has_unfinished_geometry() {
            return Err(SheetError::UnfinishedEdit("changing sheets"));
        }
        Ok((
            self.selection_epoch
                .checked_add(1)
                .ok_or(SheetError::RevisionExhausted("Selection epoch"))?,
            self.prepared_slot_revision
                .checked_add(1)
                .ok_or(SheetError::RevisionExhausted("Prepared view revision"))?,
        ))
    }

    fn install_sheet_state(&mut self, target_id: u64, state: SheetEditorState, epochs: (u64, u64)) {
        let current_id = self.sheets.active_sheet_id;
        let current_state = SheetEditorState::capture(self);
        let current_index = self
            .sheets
            .records
            .iter()
            .position(|r| r.id == current_id)
            .unwrap();
        self.sheets.records[current_index].parked = Some(current_state);
        let target_index = self
            .sheets
            .records
            .iter()
            .position(|r| r.id == target_id)
            .unwrap();
        self.sheets.records[target_index].parked = None;
        self.sheets.active_sheet_id = target_id;
        state.install(self, &self.sheets.project_name.clone());
        self.vector = None;
        self.clipboard.edited();
        self.playback = None;
        self.selection_epoch = epochs.0;
        self.prepared_slot_revision = epochs.1;
    }

    fn candidate_design(&self) -> Result<(), SheetError> {
        Ok(self.sheets.design(self.document()).validate_aggregate()?)
    }

    pub fn switch_sheet(&mut self, id: u64) -> Result<SheetChange, SheetError> {
        if id == self.sheets.active_sheet_id {
            return Ok(SheetChange {
                changed: false,
                active_sheet_id: id,
            });
        }
        let target = self
            .sheets
            .records
            .iter()
            .find(|r| r.id == id)
            .ok_or_else(|| SheetError::Invalid("Unknown sheet ID".into()))?;
        let state = target
            .parked
            .as_ref()
            .expect("inactive sheets are parked")
            .clone();
        let epochs = self.preflight_activation()?;
        self.candidate_design()?;
        self.install_sheet_state(id, state, epochs);
        Ok(SheetChange {
            changed: true,
            active_sheet_id: id,
        })
    }

    pub fn add_sheet(&mut self) -> Result<SheetChange, SheetError> {
        self.add_sheet_with_artwork(None)
    }

    pub fn duplicate_sheet(&mut self, id: u64) -> Result<SheetChange, SheetError> {
        self.add_duplicate(id)
    }

    pub fn rename_sheet(&mut self, id: u64, name: &str) -> Result<SheetChange, SheetError> {
        let normalized = crate::design::normalize_sheet_name(name)
            .map_err(|e| SheetError::Invalid(e.to_string()))?;
        let index = self
            .sheets
            .records
            .iter()
            .position(|r| r.id == id)
            .ok_or_else(|| SheetError::Invalid("Unknown sheet ID".into()))?;
        if self.sheets.records[index].name == normalized {
            return Ok(SheetChange {
                changed: false,
                active_sheet_id: self.sheets.active_sheet_id,
            });
        }
        if self.has_unfinished_geometry() {
            return Err(SheetError::UnfinishedEdit("renaming a sheet"));
        }
        let mut candidate = self.sheets.design(self.document());
        candidate.sheets[index].name = normalized.clone();
        candidate.validate_aggregate()?;
        self.sheets.records[index].name = normalized;
        self.clear_project_redo();
        Ok(SheetChange {
            changed: true,
            active_sheet_id: self.sheets.active_sheet_id,
        })
    }

    pub fn move_sheet(
        &mut self,
        id: u64,
        destination_index: usize,
    ) -> Result<SheetChange, SheetError> {
        let index = self
            .sheets
            .records
            .iter()
            .position(|r| r.id == id)
            .ok_or_else(|| SheetError::Invalid("Unknown sheet ID".into()))?;
        if destination_index >= self.sheets.records.len() {
            return Err(SheetError::Invalid(
                "Destination sheet index is out of range".into(),
            ));
        }
        if index == destination_index {
            return Ok(SheetChange {
                changed: false,
                active_sheet_id: self.sheets.active_sheet_id,
            });
        }
        if self.has_unfinished_geometry() {
            return Err(SheetError::UnfinishedEdit("moving a sheet"));
        }
        let mut candidate = self.sheets.design(self.document());
        let moved = candidate.sheets.remove(index);
        candidate.sheets.insert(destination_index, moved);
        candidate.validate_aggregate()?;
        let record = self.sheets.records.remove(index);
        self.sheets.records.insert(destination_index, record);
        self.clear_project_redo();
        Ok(SheetChange {
            changed: true,
            active_sheet_id: self.sheets.active_sheet_id,
        })
    }

    fn add_sheet_with_artwork(
        &mut self,
        duplicate_from: Option<u64>,
    ) -> Result<SheetChange, SheetError> {
        let epochs = self.preflight_activation()?;
        let id = self.sheets.next_sheet_id;
        let next_id = id.checked_add(1).ok_or(SheetError::SheetIdsExhausted)?;
        if id == 0 || self.sheets.records.len() >= crate::design::MAX_SHEETS {
            return Err(SheetError::ResourceLimit);
        }
        let source_id = duplicate_from.unwrap_or(self.sheets.active_sheet_id);
        let source_index = self
            .sheets
            .records
            .iter()
            .position(|r| r.id == source_id)
            .ok_or_else(|| SheetError::Invalid("Unknown sheet ID".into()))?;
        let source_record = &self.sheets.records[source_index];
        let source_document = if source_id == self.sheets.active_sheet_id {
            self.document()
        } else {
            source_record
                .parked
                .as_ref()
                .expect("inactive sheets are parked")
                .document
                .as_ref()
        };
        let duplicate = duplicate_from.is_some();
        let mut source_doc = if duplicate {
            source_document.clone()
        } else {
            Document {
                width_mm: source_document.width_mm,
                height_mm: source_document.height_mm,
                material_contexts: source_document.material_contexts.clone(),
                processing_ordering: source_document.processing_ordering,
                ..Document::default()
            }
        };
        source_doc.name = None;
        let source_profile = source_record.processing_defaults.clone();
        let base = if duplicate {
            format!("{} copy", source_record.name)
        } else {
            format!("Sheet {}", self.sheets.records.len() + 1)
        };
        let name = unique_sheet_name(&base, self.sheets.records.iter().map(|r| r.name.as_str()))?;
        let mut records = self
            .sheets
            .records
            .iter()
            .map(|record| {
                let mut document = if record.id == self.sheets.active_sheet_id {
                    self.document().clone()
                } else {
                    record.parked.as_ref().unwrap().document.as_ref().clone()
                };
                document.name = None;
                DesignSheet {
                    id: record.id,
                    name: record.name.clone(),
                    processing_defaults: record.processing_defaults.clone(),
                    document,
                }
            })
            .collect::<Vec<_>>();
        let insert_at = if duplicate {
            source_index + 1
        } else {
            self.sheets.records.len()
        };
        records.insert(
            insert_at,
            DesignSheet {
                id,
                name: name.clone(),
                processing_defaults: source_profile.clone(),
                document: source_doc.clone(),
            },
        );
        Design {
            format: crate::design::DESIGN_FORMAT.to_owned(),
            version: crate::design::DESIGN_VERSION,
            name: self.sheets.project_name.clone(),
            active_sheet_id: id,
            sheets: records,
        }
        .validate()?;
        let mut state = SheetEditorState::empty(Arc::new(source_doc));
        if duplicate {
            // Duplicate artwork and settings, but begin with a fresh editor history/selection.
            state.document = Arc::new(state.document.as_ref().clone());
        }
        let record = SheetRecord {
            id,
            name,
            processing_defaults: source_profile,
            parked: None,
        };
        let old_id = self.sheets.active_sheet_id;
        let old_state = SheetEditorState::capture(self);
        let old_index = self
            .sheets
            .records
            .iter()
            .position(|r| r.id == old_id)
            .unwrap();
        self.sheets.records[old_index].parked = Some(old_state);
        self.sheets.records.insert(insert_at, record);
        self.sheets.next_sheet_id = next_id;
        self.sheets.active_sheet_id = id;
        state.install(self, &self.sheets.project_name.clone());
        self.clear_project_redo();
        self.clipboard.edited();
        self.playback = None;
        self.selection_epoch = epochs.0;
        self.prepared_slot_revision = epochs.1;
        Ok(SheetChange {
            changed: true,
            active_sheet_id: id,
        })
    }

    fn add_duplicate(&mut self, id: u64) -> Result<SheetChange, SheetError> {
        self.add_sheet_with_artwork(Some(id))
    }

    pub(super) fn clear_project_redo(&mut self) {
        self.history.redo.clear();
        self.sheets.clear_parked_redo();
    }

    pub fn can_recover_deleted_sheet(&self) -> bool {
        self.sheets.deleted.is_some()
    }

    pub fn delete_sheet(
        &mut self,
        id: u64,
        confirm_populated: bool,
    ) -> Result<SheetChange, SheetError> {
        if self.sheets.records.len() <= 1 {
            return Err(SheetError::LastSheet);
        }
        let index = self
            .sheets
            .records
            .iter()
            .position(|record| record.id == id)
            .ok_or_else(|| SheetError::Invalid("Unknown sheet ID".into()))?;
        let is_active = id == self.sheets.active_sheet_id;
        let document = if is_active {
            self.document()
        } else {
            self.sheets.records[index]
                .parked
                .as_ref()
                .unwrap()
                .document
                .as_ref()
        };
        if !document.shapes.is_empty() && !confirm_populated {
            return Err(SheetError::ConfirmationRequired);
        }
        if is_active && self.has_unfinished_geometry() {
            return Err(SheetError::UnfinishedEdit("deleting a sheet"));
        }
        let epochs = if is_active {
            Some(self.preflight_activation()?)
        } else {
            None
        };
        let mut candidate = self.sheets.design(self.document());
        candidate.sheets.remove(index);
        if candidate.active_sheet_id == id {
            candidate.active_sheet_id = candidate.sheets[index.min(candidate.sheets.len() - 1)].id;
        }
        candidate.validate_aggregate()?;
        if self.sheets.deleted.is_some() && is_active { /* replacement of recovery slot is intentional */
        }
        let record = self.sheets.records.remove(index);
        let state = if is_active {
            SheetEditorState::capture(self)
        } else {
            record.parked.as_ref().unwrap().clone()
        };
        self.sheets.deleted = Some(DeletedSheet {
            record,
            state,
            index,
        });
        if is_active {
            let target = self.sheets.records[index.min(self.sheets.records.len() - 1)].id;
            let target_state = self
                .sheets
                .records
                .iter_mut()
                .find(|r| r.id == target)
                .unwrap()
                .parked
                .take()
                .unwrap();
            self.sheets.active_sheet_id = target;
            target_state.install(self, &self.sheets.project_name.clone());
            let epochs = epochs.unwrap();
            self.selection_epoch = epochs.0;
            self.prepared_slot_revision = epochs.1;
            self.clipboard.edited();
            self.playback = None;
        }
        self.clear_project_redo();
        Ok(SheetChange {
            changed: true,
            active_sheet_id: self.sheets.active_sheet_id,
        })
    }

    pub fn recover_deleted_sheet(&mut self) -> Result<SheetChange, SheetError> {
        let epochs = self.preflight_activation()?;
        let deleted =
            self.sheets.deleted.as_ref().ok_or_else(|| {
                SheetError::Invalid("There is no deleted sheet to restore".into())
            })?;
        let id = deleted.record.id;
        let mut candidate = self.sheets.design(self.document());
        let mut state_doc = deleted.state.document.as_ref().clone();
        state_doc.name = None;
        candidate.sheets.insert(
            deleted.index.min(candidate.sheets.len()),
            DesignSheet {
                id,
                name: deleted.record.name.clone(),
                processing_defaults: deleted.record.processing_defaults.clone(),
                document: state_doc,
            },
        );
        candidate.active_sheet_id = id;
        candidate.validate_aggregate()?;
        let deleted = self.sheets.deleted.take().unwrap();
        let insert_at = deleted.index.min(self.sheets.records.len());
        let active_index = self.sheets.active_index();
        let active_state = SheetEditorState::capture(self);
        self.sheets.records[active_index].parked = Some(active_state);
        let mut record = deleted.record;
        record.parked = None;
        self.sheets.records.insert(insert_at, record);
        self.sheets.active_sheet_id = id;
        deleted
            .state
            .install(self, &self.sheets.project_name.clone());
        self.clear_project_redo();
        self.clipboard.edited();
        self.playback = None;
        self.selection_epoch = epochs.0;
        self.prepared_slot_revision = epochs.1;
        Ok(SheetChange {
            changed: true,
            active_sheet_id: id,
        })
    }

    pub(super) fn reserve_history_stamp(&mut self) -> Result<u64, DocumentError> {
        self.sheets
            .reserve_sequence()
            .map_err(|error| DocumentError::Invalid(error.to_string()))
    }

    pub(super) fn push_history(
        &mut self,
        before: EditorSnapshot,
        after: EditorSnapshot,
        group: Option<u64>,
        sequence: u64,
    ) {
        self.clear_project_redo();
        let label = self.edit_label.clone();
        self.history
            .push_entry(label, before, after, group, false, sequence);
    }

    pub(super) fn push_retained_history(
        &mut self,
        before: EditorSnapshot,
        after: EditorSnapshot,
        sequence: u64,
    ) {
        self.clear_project_redo();
        let label = self.edit_label.clone();
        self.history
            .push_entry(label, before, after, None, true, sequence);
    }

    pub(super) fn record_name_change(
        &mut self,
        before: Option<String>,
        after: Option<String>,
        stamp: u64,
    ) {
        if self.sheets.name_undo.len() == HISTORY_LIMIT {
            self.sheets.name_undo.remove(0);
        }
        self.sheets.name_undo.push(NameChange {
            before,
            after,
            applied_sequence: stamp,
            undone_sequence: None,
        });
        self.sheets.name_redo.clear();
    }

    pub(super) fn project_name_undo_sequence(&self) -> Option<u64> {
        self.sheets
            .name_undo
            .last()
            .map(|entry| entry.applied_sequence)
    }
    pub(super) fn project_name_redo_sequence(&self) -> Option<u64> {
        self.sheets
            .name_redo
            .last()
            .and_then(|entry| entry.undone_sequence)
    }
    pub(super) fn take_name_undo(&mut self, stamp: u64) -> Option<NameChange> {
        self.sheets.name_undo.pop().map(|mut change| {
            change.undone_sequence = Some(stamp);
            change
        })
    }
    pub(super) fn take_name_redo(&mut self, stamp: u64) -> Option<NameChange> {
        self.sheets.name_redo.pop().map(|mut change| {
            change.applied_sequence = stamp;
            change.undone_sequence = None;
            change
        })
    }
    pub(super) fn push_name_redo(&mut self, change: NameChange) {
        self.sheets.name_redo.push(change);
    }
    pub(super) fn push_name_undo(&mut self, change: NameChange) {
        self.sheets.name_undo.push(change);
    }
    pub(super) fn set_project_name(&mut self, name: Option<String>) {
        self.sheets.project_name = name.clone();
        let mut document = self.document.as_ref().clone();
        document.name = name;
        self.document = Arc::new(document);
    }
    pub(super) fn active_processing_defaults(&self) -> &crate::material_context::VectorAssignment {
        &self.sheets.active().processing_defaults
    }
    pub(super) fn active_processing_defaults_mut(
        &mut self,
    ) -> &mut crate::material_context::VectorAssignment {
        &mut self.sheets.active_mut().processing_defaults
    }
    pub(super) fn set_single_design(
        &mut self,
        document: Document,
        project_name: Option<String>,
        profile: crate::material_context::VectorAssignment,
    ) {
        let sequence = self.sheets.sequence;
        self.sheets = ProjectSheets::single(project_name, profile);
        self.sheets.sequence = sequence;
        self.document = Arc::new(document);
    }
    pub(super) fn set_loaded_design(&mut self, design: Design) {
        let sequence = self.sheets.sequence;
        let (sheets, active) = ProjectSheets::from_design(design);
        self.sheets = sheets;
        self.sheets.sequence = sequence;
        let name = self.sheets.project_name.clone();
        active.install(self, &name);
    }
    pub(super) fn persisted_design(&self) -> Design {
        self.sheets.design(self.document())
    }
    pub(super) fn historical_documents(&self) -> Vec<Arc<Document>> {
        self.sheets.historical_documents()
    }
    pub(super) fn replace_name_with_canonical(&mut self, document: &Document) -> Arc<Document> {
        if document.name == self.sheets.project_name {
            return Arc::new(document.clone());
        }
        let mut document = document.clone();
        document.name = self.sheets.project_name.clone();
        Arc::new(document)
    }
}

pub(super) fn project_error(error: DesignError) -> crate::project::ProjectError {
    match error {
        DesignError::Project(error) => error,
        DesignError::ResourceLimit => crate::project::ProjectError::ResourceLimit,
        DesignError::Invalid
        | DesignError::UnsupportedFormat
        | DesignError::UnsupportedVersion(_) => crate::project::ProjectError::Invalid,
    }
}

fn unique_sheet_name<'a>(
    base: &str,
    existing: impl Iterator<Item = &'a str>,
) -> Result<String, SheetError> {
    let existing = existing
        .map(str::to_lowercase)
        .collect::<std::collections::HashSet<_>>();
    for suffix in 1..=(crate::design::MAX_SHEETS + 1) {
        let suffix_text = if suffix == 1 {
            String::new()
        } else {
            format!(" {suffix}")
        };
        let base_budget =
            crate::design::MAX_SHEET_NAME_CHARS.saturating_sub(suffix_text.chars().count());
        let candidate = format!("{}{}", truncate_name(base, base_budget), suffix_text);
        if !existing.contains(&candidate.to_lowercase()) {
            return crate::design::normalize_sheet_name(&candidate)
                .map_err(|e| SheetError::Invalid(e.to_string()));
        }
    }
    Err(SheetError::ResourceLimit)
}

fn truncate_name(name: &str, max_chars: usize) -> String {
    name.chars().take(max_chars).collect()
}

impl From<DesignError> for SheetError {
    fn from(error: DesignError) -> Self {
        match error {
            DesignError::ResourceLimit => Self::ResourceLimit,
            error => Self::Design(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(controller: &mut Controller) -> u64 {
        controller.add_rectangle(1.0, 2.0, 10.0, 8.0).unwrap()
    }

    fn identified_material(id: i64, name: &str) -> crate::material_context::MaterialContext {
        use crate::material_context::{MaterialContext, MaterialIdentity, VectorAssignment};
        let hash = format!("{id:064x}");
        MaterialContext {
            material: Some(MaterialIdentity {
                id,
                name: name.to_owned(),
                category: "Sheet".to_owned(),
                catalogue_snapshot_sha256: hash.clone(),
                source_manifest_sha256: hash.clone(),
                source_detail_sha256: hash,
            }),
            effective_thickness_mm: 3.0,
            defaults: Some(VectorAssignment::defaults(0)),
            ..MaterialContext::default()
        }
    }

    fn document_with_rectangles(count: usize) -> Document {
        let mut document = Document::default();
        for id in 1..=count as u64 {
            document.shapes.push(crate::model::Shape::Rectangle {
                reflection: Default::default(),
                corners: Default::default(),
                transform: Default::default(),
                id,
                x: 1.0,
                y: 1.0,
                width: 2.0,
                height: 3.0,
            });
        }
        document.initialize_vector_bindings();
        document
    }

    fn repeated_design(document: &Document, sheet_count: usize, last_count: usize) -> Design {
        let mut sheets = (1..sheet_count)
            .map(|id| DesignSheet {
                id: id as u64,
                name: format!("Sheet {id}"),
                processing_defaults: crate::material_context::VectorAssignment::defaults(0),
                document: document.clone(),
            })
            .collect::<Vec<_>>();
        sheets.push(DesignSheet {
            id: sheet_count as u64,
            name: format!("Sheet {sheet_count}"),
            processing_defaults: crate::material_context::VectorAssignment::defaults(0),
            document: document_with_rectangles(last_count),
        });
        Design {
            format: crate::design::DESIGN_FORMAT.to_owned(),
            version: crate::design::DESIGN_VERSION,
            name: None,
            active_sheet_id: sheet_count as u64,
            sheets,
        }
    }

    #[test]
    fn add_is_blank_but_copies_material_and_profile_and_roundtrips_named_project() {
        let mut controller = Controller::new();
        rect(&mut controller);
        controller.rename_project("Cabinet").unwrap();
        let material_contexts = controller.document().material_contexts.clone();
        let mut profile = controller.active_processing_defaults().clone();
        profile.score.settings.power_percent = 31.0;
        *controller.active_processing_defaults_mut() = profile.clone();

        let change = controller.add_sheet().unwrap();
        assert!(change.changed);
        assert!(controller.document().shapes.is_empty());
        assert_eq!(controller.document().material_contexts, material_contexts);
        assert_eq!(controller.active_processing_defaults(), &profile);
        assert_eq!(controller.document().name.as_deref(), Some("Cabinet"));

        let bytes = controller.project_bytes().unwrap();
        let mut reopened = Controller::new();
        reopened.load_project_bytes(&bytes).unwrap();
        assert_eq!(reopened.project_name(), Some("Cabinet"));
        assert!(reopened.document().shapes.is_empty());
        assert_eq!(reopened.active_processing_defaults(), &profile);
        assert!(reopened.sheet_document(1).unwrap().name.is_none());
    }

    #[test]
    fn duplicate_inactive_sheet_does_not_switch_before_admission_and_uses_that_source() {
        let mut controller = Controller::new();
        let source_id = rect(&mut controller);
        controller.rename_project("Named").unwrap();
        let source_sheet = controller.active_sheet_id();
        controller.add_sheet().unwrap();
        let active_before = controller.active_sheet_id();
        controller.sheets.next_sheet_id = 0;
        assert!(controller.duplicate_sheet(source_sheet).is_err());
        assert_eq!(controller.active_sheet_id(), active_before);

        controller.sheets.next_sheet_id = 3;
        let duplicate = controller.duplicate_sheet(source_sheet).unwrap();
        assert_ne!(duplicate.active_sheet_id, source_sheet);
        assert_eq!(controller.document().shapes.len(), 1);
        assert_eq!(controller.document().shapes[0].id(), source_id);
        assert!(controller.document().name.is_some());
        assert!(controller.project_bytes().is_ok());
    }

    #[test]
    fn recovering_deleted_sheet_parks_edited_active_sheet_and_preserves_named_project() {
        let mut controller = Controller::new();
        rect(&mut controller);
        controller.rename_project("Project").unwrap();
        let sheet_a = controller.active_sheet_id();
        controller.add_sheet().unwrap();
        let sheet_b = controller.active_sheet_id();
        rect(&mut controller);
        controller.delete_sheet(sheet_b, true).unwrap();
        let a_shape_count = controller.document().shapes.len();
        rect(&mut controller);
        controller.recover_deleted_sheet().unwrap();
        assert_eq!(controller.active_sheet_id(), sheet_b);
        assert_eq!(
            controller.sheet_document(sheet_a).unwrap().shapes.len(),
            a_shape_count + 1
        );
        assert_eq!(controller.document().name.as_deref(), Some("Project"));
        controller.switch_sheet(sheet_a).unwrap();
        assert_eq!(controller.document().shapes.len(), a_shape_count + 1);
        assert!(controller.project_bytes().is_ok());
    }

    #[test]
    fn active_process_change_undo_restores_sheet_profile_and_future_binding_default() {
        let mut controller = Controller::new();
        let id = rect(&mut controller);
        let original = controller.active_processing_defaults().clone();
        controller
            .set_process_settings(
                id,
                ProcessingMode::Score,
                ProcessSettings {
                    power_percent: 33.0,
                    speed_mm_s: 72.0,
                    passes: 2,
                    cut_options: Default::default(),
                },
            )
            .unwrap();
        assert_eq!(
            controller
                .active_processing_defaults()
                .score
                .settings
                .power_percent,
            33.0
        );
        assert!(controller.undo());
        assert_eq!(controller.active_processing_defaults(), &original);
        let future_id = rect(&mut controller);
        assert_eq!(
            controller
                .document()
                .vector_assignment(future_id)
                .unwrap()
                .score
                .settings
                .power_percent,
            original.score.settings.power_percent
        );
    }

    #[test]
    fn long_duplicate_names_keep_suffix_within_name_limit() {
        let base = "界".repeat(crate::design::MAX_SHEET_NAME_CHARS);
        let existing = [base.as_str()];
        let duplicate = unique_sheet_name(&base, existing.into_iter()).unwrap();
        assert!(duplicate.chars().count() <= crate::design::MAX_SHEET_NAME_CHARS);
        assert!(duplicate.ends_with(" 2"));
    }

    #[test]
    fn project_rename_history_orders_with_active_sheet_content_history() {
        let mut controller = Controller::new();
        let shape = rect(&mut controller);
        controller.rename_project("Cabinet").unwrap();
        assert!(controller.can_undo());
        assert!(controller.undo());
        assert_eq!(controller.project_name(), None);
        assert_eq!(controller.document().shapes.len(), 1);
        assert!(controller.undo());
        assert!(controller.document().shapes.is_empty());
        assert!(controller.redo());
        assert_eq!(controller.document().shapes[0].id(), shape);
        assert!(controller.redo());
        assert_eq!(controller.project_name(), Some("Cabinet"));
        assert!(controller.can_undo());
    }

    #[test]
    fn exhausted_global_history_sequence_rejects_sheet_edits_atomically() {
        let mut controller = Controller::new();
        let before = controller.project_bytes().unwrap();
        controller.sheets.sequence = u64::MAX;
        assert!(controller.add_rectangle(1.0, 2.0, 10.0, 8.0).is_err());
        assert_eq!(controller.project_bytes().unwrap(), before);
        assert!(!controller.can_undo());
    }

    #[test]
    fn materials_are_independent_and_navigation_is_not_dirty_but_inactive_edits_are() {
        let mut controller = Controller::new();
        let mut document = controller.document().clone();
        document.material_contexts = vec![identified_material(1, "Birch")];
        controller.set_single_design(
            document,
            None,
            crate::material_context::VectorAssignment::defaults(0),
        );
        let first_sheet = controller.active_sheet_id();
        controller.add_sheet().unwrap();
        let second_sheet = controller.active_sheet_id();
        let mut second_doc = controller.document().clone();
        second_doc.material_contexts = vec![identified_material(2, "Acrylic")];
        controller.commit(second_doc).unwrap();
        let metadata = controller.metadata_for_comparison().unwrap();

        controller.switch_sheet(first_sheet).unwrap();
        assert_eq!(
            controller.document().material_contexts[0]
                .material
                .as_ref()
                .unwrap()
                .name,
            "Birch"
        );
        assert_eq!(controller.metadata_for_comparison().unwrap(), metadata);
        controller.switch_sheet(second_sheet).unwrap();
        assert_eq!(
            controller.document().material_contexts[0]
                .material
                .as_ref()
                .unwrap()
                .name,
            "Acrylic"
        );
        assert_eq!(controller.metadata_for_comparison().unwrap(), metadata);

        rect(&mut controller);
        assert_ne!(controller.metadata_for_comparison().unwrap(), metadata);
        controller.switch_sheet(first_sheet).unwrap();
        assert_ne!(controller.metadata_for_comparison().unwrap(), metadata);
        let bytes = controller.project_bytes().unwrap();
        let mut reopened = Controller::new();
        reopened.load_project_bytes(&bytes).unwrap();
        reopened.switch_sheet(second_sheet).unwrap();
        assert_eq!(
            reopened.document().material_contexts[0]
                .material
                .as_ref()
                .unwrap()
                .name,
            "Acrylic"
        );
    }

    #[test]
    fn undo_refuses_if_restored_snapshot_would_exceed_aggregate_metadata_limit() {
        let full_document = document_with_rectangles(crate::model::MAX_SHAPES);
        let mut sheet_count = 1;
        while sheet_count < crate::design::MAX_SHEETS
            && repeated_design(&full_document, sheet_count, crate::model::MAX_SHAPES)
                .validate()
                .is_ok()
        {
            sheet_count += 1;
        }
        assert!(
            sheet_count > 1,
            "fixture must approach the aggregate metadata limit"
        );
        assert!(
            repeated_design(&full_document, sheet_count, crate::model::MAX_SHAPES)
                .validate()
                .is_err()
        );

        let mut low = 0;
        let mut high = crate::model::MAX_SHAPES;
        while low < high {
            let middle = (low + high).div_ceil(2);
            if repeated_design(&full_document, sheet_count, middle)
                .validate()
                .is_ok()
            {
                low = middle;
            } else {
                high = middle - 1;
            }
        }
        assert!(low < crate::model::MAX_SHAPES);
        let current_design = repeated_design(&full_document, sheet_count, low);
        assert!(current_design.validate().is_ok());
        assert!(
            repeated_design(&full_document, sheet_count, low + 1)
                .validate()
                .is_err()
        );

        let mut controller = Controller::new();
        controller.set_loaded_design(current_design);
        let current_bytes = controller.project_bytes().unwrap();
        let before = EditorSnapshot {
            document: Arc::new(full_document),
            vector: None,
            selected_id: None,
            selection: None,
            selection_targets: Vec::new(),
            processing_defaults: controller.active_processing_defaults().clone(),
        };
        let after = controller.snapshot();
        controller.history.undo.push(HistoryEntry {
            label: "Edit".into(),
            retained_edit: false,
            applied_sequence: 1,
            undone_sequence: None,
            before,
            after,
            group: None,
        });
        controller.sheets.sequence = 1;
        // can_undo only says a step exists; undo validates and refuses.
        assert!(controller.can_undo());
        assert!(!controller.undo());
        assert_eq!(controller.project_bytes().unwrap(), current_bytes);
    }
}
