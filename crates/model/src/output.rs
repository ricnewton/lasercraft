//! Retained processing eligibility, separate from artwork and physical connection.
use crate::model::{Document, Shape};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum OutputCanvas {
    Primary,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum OutputTarget {
    ProjectPrimary,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum OutputMode {
    LaserPlane,
}
/// The current project-local slot. Setup recipes and connections never name this slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OutputScope {
    pub canvas: OutputCanvas,
    pub target: OutputTarget,
    pub mode: OutputMode,
}
impl OutputScope {
    pub const PRIMARY: Self = Self {
        canvas: OutputCanvas::Primary,
        target: OutputTarget::ProjectPrimary,
        mode: OutputMode::LaserPlane,
    };
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutputScopeState {
    pub scope: OutputScope,
    pub disabled_shape_ids: Vec<u64>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OutputState {
    On,
    Off,
    Mixed,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct OutputSelectionState {
    pub state: OutputState,
    pub leaf_count: usize,
    pub enabled_count: usize,
}
impl Document {
    pub fn output_enabled(&self, scope: OutputScope, shape_id: u64) -> bool {
        !self.output_scopes.iter().any(|entry| {
            entry.scope == scope && entry.disabled_shape_ids.binary_search(&shape_id).is_ok()
        })
    }
    /// Whether the shape is an Info note: shown and saved, never output.
    pub fn is_info(&self, shape_id: u64) -> bool {
        self.processing_settings
            .iter()
            .any(|binding| binding.shape_id == shape_id && !binding.active_operation.is_output())
    }
    /// The shapes that go out with the job, in cut list order: layer by layer,
    /// document order within a layer. Layers with Output off are left out.
    ///
    /// Info objects are never in this list, whatever their Output switch says.
    /// Planning, job assembly, framing, estimates and the pre-Process check all
    /// start here, so this is the one place that keeps notes off the laser.
    pub fn output_shapes(&self, scope: OutputScope) -> impl Iterator<Item = &Shape> {
        let layers = self.shape_layers();
        let info: HashSet<u64> = self
            .processing_settings
            .iter()
            .filter(|binding| !binding.active_operation.is_output())
            .map(|binding| binding.shape_id)
            .collect();
        let mut shapes: Vec<_> = self
            .shapes
            .iter()
            .filter(|shape| {
                !info.contains(&shape.id())
                    && self.output_enabled(scope, shape.id())
                    && !self.is_hidden(shape.id())
                    && layers
                        .get(&shape.id())
                        .is_none_or(|layer| self.layer_output(*layer))
            })
            .collect();
        shapes.sort_by_cached_key(|shape| {
            layers
                .get(&shape.id())
                .map_or(0, |layer| self.layer_rank(*layer))
        });
        shapes.into_iter()
    }
    pub(crate) fn validate_output(&self) -> Result<(), crate::model::DocumentError> {
        if self.output_scopes.len() > 1 {
            return Err("Duplicate or unsupported Output scope".into());
        }
        let ids: HashSet<_> = self.shapes.iter().map(Shape::id).collect();
        for entry in &self.output_scopes {
            if entry.disabled_shape_ids.len() > self.shapes.len() {
                return Err("Output shape limit exceeded".into());
            }
            // Sorted and unique, so lookups can binary search.
            if !entry.disabled_shape_ids.is_sorted_by(|a, b| a < b)
                || entry.disabled_shape_ids.iter().any(|id| !ids.contains(id))
            {
                return Err("Output references a missing or duplicate shape".into());
            }
        }
        Ok(())
    }
    pub fn set_output_ids(&mut self, scope: OutputScope, ids: &[u64], enabled: bool) {
        let mut disabled = self
            .output_scopes
            .iter()
            .find(|entry| entry.scope == scope)
            .map(|entry| entry.disabled_shape_ids.clone())
            .unwrap_or_default();
        crate::object_state::set_ids(&mut disabled, ids, !enabled);
        self.output_scopes.retain(|entry| entry.scope != scope);
        if !disabled.is_empty() {
            self.output_scopes.push(OutputScopeState {
                scope,
                disabled_shape_ids: disabled,
            });
        }
    }
}

pub fn selection_state(
    document: &Document,
    scope: OutputScope,
    targets: &[crate::composition::SelectionTarget],
) -> Result<OutputSelectionState, crate::composition::CompositionError> {
    let ids = crate::composition::resolve_targets(document, targets)?;
    let state = leaves_state(document, scope, &ids)
        .ok_or_else(|| crate::composition::CompositionError::validation("Selection is empty"))?;
    Ok(OutputSelectionState {
        state,
        leaf_count: ids.len(),
        enabled_count: enabled_count(document, scope, &ids),
    })
}

/// Whether the shapes `ids` go out with the job: all, none or some.
/// `None` for no shapes.
pub fn leaves_state(document: &Document, scope: OutputScope, ids: &[u64]) -> Option<OutputState> {
    let enabled = enabled_count(document, scope, ids);
    match enabled {
        _ if ids.is_empty() => None,
        0 => Some(OutputState::Off),
        n if n == ids.len() => Some(OutputState::On),
        _ => Some(OutputState::Mixed),
    }
}

fn enabled_count(document: &Document, scope: OutputScope, ids: &[u64]) -> usize {
    ids.iter()
        .filter(|id| document.output_enabled(scope, **id))
        .count()
}
