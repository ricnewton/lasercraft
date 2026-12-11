//! Independent portable artwork fragments. No OS clipboard, paths or document authority.
use crate::{
    composition::SelectionTarget,
    composition::{self, CompositionError},
    controller::DuplicateResult,
    model::{Document, GroupMember, Point, Shape, ShapeGroup},
    project, raster,
    text::FontRegistry,
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};

pub type ClipboardError = CompositionError;
fn invalid(message: impl Into<String>) -> ClipboardError {
    ClipboardError::InvalidClipboard(message.into())
}
fn codec(e: project::ProjectError) -> ClipboardError {
    match e {
        project::ProjectError::Invalid => invalid("Invalid clipboard container"),
        project::ProjectError::ResourceLimit => ClipboardError::ClipboardResourceLimit,
        other => ClipboardError::Project(Box::new(other)),
    }
}
pub(crate) fn uuid() -> Result<String, ClipboardError> {
    crate::identity::uuid().ok_or_else(|| invalid("Secure randomness unavailable"))
}
fn valid_uuid(s: &str) -> bool {
    s.len() == 36
        && s.bytes().enumerate().all(|(i, c)| {
            if [8, 13, 18, 23].contains(&i) {
                c == b'-'
            } else {
                c.is_ascii_digit() || (b'a'..=b'f').contains(&c)
            }
        })
        && s.as_bytes()[14] == b'4'
        && matches!(s.as_bytes()[19], b'8' | b'9' | b'a' | b'b')
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClipboardIntent {
    Copy,
    Cut,
}
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
pub enum PastePlacement {
    Ordinary,
    Pointer { position: Point },
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Wire {
    format_version: u32,
    units: String,
    content_id: String,
    source_incarnation: String,
    intent: ClipboardIntent,
    roots: Vec<SelectionTarget>,
    artwork: serde_json::Value,
}
/// Fields are private: decoding validates structure, raster closure and destination fonts.
#[derive(Clone)]
pub struct ClipboardFragment {
    content_id: String,
    source_incarnation: String,
    intent: ClipboardIntent,
    roots: Vec<SelectionTarget>,
    artwork: Document,
    encoded: Option<std::sync::Arc<[u8]>>,
}
impl ClipboardFragment {
    pub(crate) fn resolved_fonts(&self, fonts: &FontRegistry) -> Result<Self, ClipboardError> {
        let mut resolved = self.clone();
        for shape in &mut resolved.artwork.shapes {
            if let Shape::Text { spec, layout, .. } = shape {
                *layout = fonts
                    .resolve(spec, Some(&layout.saved()))
                    .map_err(|e| ClipboardError::Text(Box::new(e)))?
                    .0;
            }
        }
        Ok(resolved)
    }
    pub fn content_id(&self) -> &str {
        &self.content_id
    }
    pub fn intent(&self) -> ClipboardIntent {
        self.intent
    }
    pub fn roots(&self) -> &[SelectionTarget] {
        &self.roots
    }
    pub fn encode(&self) -> Result<Vec<u8>, ClipboardError> {
        if let Some(encoded) = &self.encoded {
            return Ok(encoded.to_vec());
        }
        self.validate()?;
        let metadata = serde_json::to_vec(&Wire {
            format_version: 1,
            units: "mm".into(),
            content_id: self.content_id.clone(),
            source_incarnation: self.source_incarnation.clone(),
            intent: self.intent,
            roots: self.roots.clone(),
            artwork: serde_json::to_value(&self.artwork).map_err(|e| invalid(e.to_string()))?,
        })
        .map_err(|e| invalid(e.to_string()))?;
        project::encode_container(
            "fragment.json",
            &metadata,
            &raster::assets(&self.artwork).map_err(|e| invalid(e.to_string()))?,
            &self.artwork.saved_outlines(),
        )
        .map_err(codec)
    }
    pub fn decode(bytes: &[u8], fonts: &FontRegistry) -> Result<Self, ClipboardError> {
        let (metadata, assets, outlines) =
            project::decode_container(bytes, "fragment.json").map_err(codec)?;
        let wire: Wire = serde_json::from_slice(&metadata).map_err(|e| invalid(e.to_string()))?;
        if wire.format_version != 1
            || wire.units != "mm"
            || !valid_uuid(&wire.content_id)
            || !valid_uuid(&wire.source_incarnation)
        {
            return Err(invalid("Unsupported clipboard version, units or identity"));
        }
        // Fragments, like project files, accept only the current strict document format.
        let _: Document =
            serde_json::from_value(wire.artwork.clone()).map_err(|e| invalid(e.to_string()))?;
        if wire.artwork["version"] != crate::model::DOCUMENT_VERSION {
            return Err(invalid("Unsupported fragment artwork version"));
        }
        let artwork = Document::from_metadata_with_assets(
            &serde_json::to_vec(&wire.artwork).map_err(|e| invalid(e.to_string()))?,
            fonts,
            &assets,
            &outlines,
        )
        .map_err(|e| codec(project::ProjectError::Document(e)))?;
        let used = raster::assets(&artwork).map_err(|e| invalid(e.to_string()))?;
        if used.len() != assets.len() || used.keys().any(|h| !assets.contains_key(h)) {
            return Err(invalid("Unreferenced clipboard asset"));
        }
        let result = Self {
            content_id: wire.content_id,
            source_incarnation: wire.source_incarnation,
            intent: wire.intent,
            roots: wire.roots,
            artwork,
            encoded: Some(bytes.into()),
        };
        result.validate()?;
        Ok(result)
    }
    fn validate(&self) -> Result<(), ClipboardError> {
        self.artwork.metadata_json()?;
        let normalized = composition::normalize_targets(&self.artwork, &self.roots)?;
        if normalized != self.roots || normalized.is_empty() {
            return Err(invalid("Invalid clipboard roots"));
        }
        let ids = composition::resolve_targets(&self.artwork, &self.roots)?;
        if ids.len() != self.artwork.shapes.len() {
            return Err(invalid("Unreferenced clipboard shape"));
        }
        let groups = descendant_groups(&self.artwork, &self.roots)?;
        if groups.len() != self.artwork.groups.len() {
            return Err(invalid("Unreferenced clipboard group"));
        }
        Ok(())
    }
    pub(crate) fn capture(
        document: &Document,
        roots: &[SelectionTarget],
        source_incarnation: String,
        intent: ClipboardIntent,
    ) -> Result<Self, ClipboardError> {
        let mut roots = composition::normalize_targets(document, roots)?;
        let ids = composition::resolve_targets(document, &roots)?;
        roots.sort_by_key(|root| {
            composition::resolve_targets(document, &[*root])
                .ok()
                .and_then(|v| v.first().copied())
                .and_then(|id| ids.iter().position(|v| *v == id))
                .unwrap_or(usize::MAX)
        });
        let groups = descendant_groups(document, &roots)?;
        let mut artwork = document.clone();
        // The bed photo belongs to its sheet, never to copied artwork.
        artwork.bed_photo = None;
        artwork.shapes.retain(|s| ids.contains(&s.id()));
        artwork.groups.retain(|g| groups.contains(&g.id));
        artwork.object_names.retain(|entry| match entry.target {
            GroupMember::Shape { id } => ids.contains(&id),
            GroupMember::Group { id } => groups.contains(&id),
        });
        artwork
            .processing_settings
            .retain(|p| ids.contains(&p.shape_id));
        artwork
            .planning_assignments
            .retain(|p| ids.contains(&p.shape_id));
        artwork.retain_shape_state(|id| ids.contains(&id));
        artwork.layers.retain(|entry| {
            artwork
                .processing_settings
                .iter()
                .any(|p| p.layer == entry.layer)
        });
        let result = Self {
            content_id: uuid()?,
            source_incarnation,
            intent,
            roots,
            artwork,
            encoded: None,
        };
        result.validate()?;
        Ok(result)
    }
}
fn descendant_groups(
    document: &Document,
    roots: &[SelectionTarget],
) -> Result<HashSet<u64>, ClipboardError> {
    let mut stack = roots
        .iter()
        .filter_map(|r| match r {
            SelectionTarget::Group { id } => Some(*id),
            _ => None,
        })
        .collect::<Vec<_>>();
    let mut seen = HashSet::new();
    while let Some(id) = stack.pop() {
        if !seen.insert(id) {
            continue;
        }
        let g = document
            .groups
            .iter()
            .find(|g| g.id == id)
            .ok_or_else(|| invalid("Missing group"))?;
        stack.extend(g.members.iter().filter_map(|m| match m {
            GroupMember::Group { id } => Some(*id),
            _ => None,
        }));
    }
    Ok(seen)
}
#[derive(Clone, Debug, Serialize)]
pub struct CutReceipt {
    pub ticket: String,
    pub digest: String,
    pub content_id: String,
}
pub(crate) struct PendingCut {
    pub receipt: CutReceipt,
    pub generation: u64,
    pub selection_epoch: u64,
    pub roots: Vec<SelectionTarget>,
}
#[derive(Default)]
pub(crate) struct ClipboardState {
    pub incarnation: Option<String>,
    pub generation: u64,
    pub pending: Option<PendingCut>,
    counters: VecDeque<((String, String), u64)>,
}
impl ClipboardState {
    pub fn edited(&mut self) {
        self.generation = self.generation.saturating_add(1);
        self.pending = None;
    }
    pub fn replaced(&mut self) {
        self.edited();
        self.incarnation = None;
        self.counters.clear();
    }
    pub fn incarnation(&mut self) -> Result<String, ClipboardError> {
        if self.generation == u64::MAX {
            return Err(invalid("Clipboard edit generation exhausted"));
        }
        if self.incarnation.is_none() {
            self.incarnation = Some(uuid()?);
        }
        Ok(self.incarnation.clone().unwrap())
    }
    fn displacement(&self, f: &ClipboardFragment, digest: &str) -> f64 {
        let count = self
            .counters
            .iter()
            .find(|((id, hash), _)| id == &f.content_id && hash == digest)
            .map_or(0, |(_, count)| *count);
        let initial = if self.incarnation.as_deref() == Some(&f.source_incarnation)
            && f.intent == ClipboardIntent::Copy
        {
            4.0
        } else {
            0.0
        };
        initial + count as f64 * 4.0
    }
    pub fn pasted(&mut self, f: &ClipboardFragment, digest: &str) {
        let index = self
            .counters
            .iter()
            .position(|((id, hash), _)| id == &f.content_id && hash == digest);
        let count = index
            .and_then(|i| self.counters.remove(i))
            .map_or(0, |(_, count)| count);
        self.counters.push_back((
            (f.content_id.clone(), digest.into()),
            count.saturating_add(1),
        ));
        if self.counters.len() > 128 {
            self.counters.pop_front();
        }
    }
}
#[derive(Debug, Serialize)]
pub struct PasteResult {
    #[serde(flatten)]
    pub inserted: DuplicateResult,
    pub material_context_mismatch: bool,
    pub delta: Point,
}
pub(crate) fn candidate(
    document: &Document,
    selection: &[SelectionTarget],
    fragment: &ClipboardFragment,
    digest: &str,
    state: &ClipboardState,
    placement: PastePlacement,
) -> Result<(Document, PasteResult), ClipboardError> {
    let mut source = fragment.artwork.clone();
    let delta = match placement {
        PastePlacement::Ordinary => {
            let d = state.displacement(fragment, digest);
            Point { x: d, y: d }
        }
        PastePlacement::Pointer { position } => {
            let b = crate::controller::targets_bounds_in(&source, &fragment.roots)?;
            Point {
                x: position.x - b.x,
                y: position.y - b.y,
            }
        }
    };
    // Destination limits apply to translation, not the source canvas dimensions.
    source.width_mm = source.width_mm.max(document.width_mm);
    source.height_mm = source.height_mm.max(document.height_mm);
    source =
        crate::controller::preview_targets_translation(&source, &fragment.roots, delta.x, delta.y)?;
    let mut next = document.clone();
    let mut shape_map = HashMap::new();
    let mut group_map = HashMap::new();
    let first = document.next_id()?;
    let group_first = if source.groups.is_empty() {
        0
    } else {
        document.next_group_id()?
    };
    for (i, s) in source.shapes.iter().enumerate() {
        shape_map.insert(
            s.id(),
            first
                .checked_add(i as u64)
                .ok_or_else(|| invalid("Shape IDs exhausted"))?,
        );
    }
    for (i, g) in source.groups.iter().enumerate() {
        group_map.insert(
            g.id,
            group_first
                .checked_add(i as u64)
                .ok_or_else(|| invalid("Group IDs exhausted"))?,
        );
    }
    let selected = composition::resolve_targets(document, selection)?;
    let insert = document
        .shapes
        .iter()
        .rposition(|s| selected.contains(&s.id()))
        .map_or(document.shapes.len(), |i| i + 1);
    for s in &mut source.shapes {
        let fresh = shape_map[&s.id()];
        match s {
            Shape::Rectangle { id, .. }
            | Shape::Line { id, .. }
            | Shape::RegularPolygon { id, .. }
            | Shape::Star { id, .. }
            | Shape::Ellipse { id, .. }
            | Shape::Path { id, .. }
            | Shape::CurvePath { id, .. }
            | Shape::Text { id, .. }
            | Shape::Outline { id, .. }
            | Shape::Code { id, .. }
            | Shape::Bitmap { id, .. } => *id = fresh,
        };
    }
    next.shapes.splice(insert..insert, source.shapes);
    // A layer the destination lacks arrives as it was, Output state included,
    // so artwork left out of the source job stays out here too.
    for entry in source.layers {
        if !next.layers.iter().any(|e| e.layer == entry.layer) {
            next.layers.push(entry);
        }
    }
    for mut p in source.processing_settings {
        p.shape_id = shape_map[&p.shape_id];
        next.processing_settings.push(p);
    }
    // Fresh ids follow stacking order, not the source's id order.
    next.processing_settings.sort_by_key(|p| p.shape_id);
    for mut p in source.planning_assignments {
        p.shape_id = shape_map[&p.shape_id];
        next.planning_assignments.push(p);
    }
    for g in source.groups {
        next.groups.push(ShapeGroup {
            id: group_map[&g.id],
            members: g
                .members
                .iter()
                .map(|m| match m {
                    GroupMember::Shape { id } => GroupMember::Shape { id: shape_map[id] },
                    GroupMember::Group { id } => GroupMember::Group { id: group_map[id] },
                })
                .collect(),
        });
    }
    for entry in source.object_names {
        let target = match entry.target {
            GroupMember::Shape { id } => GroupMember::Shape { id: shape_map[&id] },
            GroupMember::Group { id } => GroupMember::Group { id: group_map[&id] },
        };
        next.object_names.push(crate::model::ObjectName {
            target,
            name: entry.name,
        });
    }
    for (old, fresh) in &shape_map {
        next.copy_shape_state(&fragment.artwork, *old, &[*fresh]);
    }
    next.copy_clip_masks(&fragment.artwork, &shape_map);
    // Deduplicate equal immutable raster assets and enforce aggregate limits on the complete candidate.
    let assets = raster::assets(&next).map_err(|e| invalid(e.to_string()))?;
    for shape in &mut next.shapes {
        if let Shape::Bitmap { .. } = shape {
            dedup_bitmap(shape, &assets)?;
        }
    }
    next.metadata_json()?;
    let roots = fragment
        .roots
        .iter()
        .map(|r| match r {
            SelectionTarget::Shape { id } => SelectionTarget::Shape { id: shape_map[id] },
            SelectionTarget::Group { id } => SelectionTarget::Group { id: group_map[id] },
        })
        .collect();
    let result = PasteResult {
        inserted: DuplicateResult {
            shape_ids: fragment
                .artwork
                .shapes
                .iter()
                .map(|s| shape_map[&s.id()])
                .collect(),
            group_ids: fragment
                .artwork
                .groups
                .iter()
                .map(|g| group_map[&g.id])
                .collect(),
            selection_targets: roots,
        },
        material_context_mismatch: fragment.artwork.material_contexts != document.material_contexts,
        delta,
    };
    Ok((next, result))
}
fn dedup_bitmap(
    shape: &mut Shape,
    assets: &project::ContainerAssets,
) -> Result<(), ClipboardError> {
    if let Shape::Bitmap { asset, .. } = shape {
        asset
            .attach(assets[&asset.info.sha256].clone())
            .map_err(|e| invalid(e.to_string()))?;
    }
    Ok(())
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ClipboardGuard {
    pub incarnation: String,
    pub generation: u64,
    pub selection_epoch: u64,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn deterministic_lru_is_bounded_and_eviction_resets_only_evicted_key() {
        let mut c = crate::Controller::new();
        let id = c.add_rectangle(20., 20., 10., 10.).unwrap();
        let root = [SelectionTarget::Shape { id }];
        let first = c.copy_fragment(&root).unwrap();
        let mut state = ClipboardState {
            incarnation: Some(first.source_incarnation.clone()),
            ..Default::default()
        };
        let digest = raster::sha256(&first.encode().unwrap());
        state.pasted(&first, &digest);
        assert_eq!(state.displacement(&first, &digest), 8.);
        for _ in 0..127 {
            let f = c.copy_fragment(&root).unwrap();
            state.pasted(&f, "hash");
        }
        assert_eq!(state.counters.len(), 128);
        assert_eq!(state.displacement(&first, &digest), 8.);
        state.pasted(&first, &digest);
        let f = c.copy_fragment(&root).unwrap();
        state.pasted(&f, "hash");
        assert_eq!(state.counters.len(), 128);
        assert_eq!(state.displacement(&first, &digest), 12.);
        for _ in 0..128 {
            let f = c.copy_fragment(&root).unwrap();
            state.pasted(&f, "hash");
        }
        assert_eq!(state.displacement(&first, &digest), 4.);
    }
}
