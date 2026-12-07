//! Process-lifetime, typed processing settings clipboard; never project or OS data.
use crate::{
    Controller,
    composition::SelectionTarget,
    controller::CompositionError,
    material_context::{RetainedProfile, SoftwareTarget},
    model::{Document, ProcessSettings, ProcessingMode},
    output::OutputScope,
};
use serde::Serialize;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Compatibility {
    family: SoftwareTarget,
    scope: OutputScope,
    material_id: i64,
}
impl Compatibility {
    pub(crate) fn capture(document: &Document) -> Result<Self, CompositionError> {
        // The native model's absent primary context is the ordinary Unknown slot.
        // Material ID is our explicit scalar analogue, not foreign object equality.
        let contexts = &document.material_contexts;
        if contexts.len() > 1
            || contexts
                .first()
                .is_some_and(|c| c.scope != OutputScope::PRIMARY)
        {
            return Err(CompositionError::validation(
                "Unsupported processing clipboard context",
            ));
        }
        Ok(Self {
            family: contexts
                .first()
                .map_or(SoftwareTarget::M1Ultra20WPlanar, |c| c.software_target),
            scope: OutputScope::PRIMARY,
            material_id: contexts
                .first()
                .and_then(|c| c.material.as_ref())
                .map_or(0, |m| m.id),
        })
    }
}
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Payload {
    pub operation: ProcessingMode,
    pub profile: RetainedProfile<ProcessSettings>,
    pub output_enabled: bool,
    pub context: Compatibility,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct ClipboardStatus {
    pub available: bool,
    pub generation: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub operation: Option<ProcessingMode>,
}
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SkippedTarget {
    pub id: u64,
    pub reason: &'static str,
}
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PasteResult {
    pub status: &'static str,
    pub changed: bool,
    pub applied_ids: Vec<u64>,
    pub skipped: Vec<SkippedTarget>,
}
#[derive(Default)]
pub struct ProcessingClipboard {
    payload: Option<Payload>,
    generation: u64,
}
impl ProcessingClipboard {
    pub fn status(&self) -> ClipboardStatus {
        ClipboardStatus {
            available: self.payload.is_some(),
            generation: self.generation,
            operation: self.payload.as_ref().map(|p| p.operation),
        }
    }
    pub fn copy(
        &mut self,
        controller: &Controller,
        targets: &[SelectionTarget],
    ) -> Result<ClipboardStatus, CompositionError> {
        let payload = controller.capture_processing_clipboard(targets)?;
        let generation = self.generation.checked_add(1).ok_or_else(|| {
            CompositionError::validation("Processing clipboard generation exhausted")
        })?;
        self.payload = Some(payload);
        self.generation = generation;
        Ok(self.status())
    }
    pub fn paste(
        &self,
        controller: &mut Controller,
        targets: &[SelectionTarget],
        expected_generation: u64,
    ) -> Result<PasteResult, CompositionError> {
        if self.generation != expected_generation {
            return Err(CompositionError::ClipboardChanged);
        }
        let payload = self
            .payload
            .as_ref()
            .ok_or_else(|| CompositionError::validation("No processing settings copied"))?;
        controller.apply_processing_clipboard(targets, payload)
    }
}
