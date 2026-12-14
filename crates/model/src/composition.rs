//! Bounded, pure composition resolution and contour selection.
use crate::index::DocumentIndex;
use crate::model::{
    Document, DocumentError, GroupMember, MAX_GROUPS, MAX_SHAPES, Point, ResolvedProcessing, Shape,
};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum SelectionTarget {
    Shape {
        #[schemars(range(min = 1))]
        id: u64,
    },
    Group {
        #[schemars(range(min = 1))]
        id: u64,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TargetBounds {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// A composition or clipboard refusal.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum CompositionError {
    #[error("{0}")]
    Invalid(String),
    #[error("{0}")]
    SelectionChanged(&'static str),
    #[error("Finish or discard the active Vector before composition")]
    UnfinishedVector,
    #[error("{0}")]
    StaleClipboardTicket(&'static str),
    #[error("Paste destination or selection changed")]
    StaleClipboardDestination,
    #[error("Processing clipboard changed; inspect its status before retrying")]
    ClipboardChanged,
    #[error("{0}")]
    InvalidClipboard(String),
    #[error("Clipboard container resource limit reached")]
    ClipboardResourceLimit,
    #[error(transparent)]
    Project(Box<crate::project::ProjectError>),
    #[error(transparent)]
    Text(Box<crate::text::TextError>),
    #[error(transparent)]
    Document(Box<DocumentError>),
    #[error(transparent)]
    Trace(#[from] crate::trace::TraceError),
}
impl From<String> for CompositionError {
    fn from(message: String) -> Self {
        Self::Invalid(message)
    }
}
impl From<DocumentError> for CompositionError {
    fn from(error: DocumentError) -> Self {
        match error {
            DocumentError::Invalid(message) => Self::Invalid(message),
            error => Self::Document(Box::new(error)),
        }
    }
}
impl CompositionError {
    pub fn validation(message: impl Into<String>) -> Self {
        message.into().into()
    }
}
impl crate::ErrorCode for CompositionError {
    fn code(&self) -> &'static str {
        match self {
            Self::Invalid(_) => "validation_error",
            Self::SelectionChanged(_) => "selection_changed",
            Self::UnfinishedVector => "unfinished_vector",
            Self::StaleClipboardTicket(_) => "stale_clipboard_ticket",
            Self::StaleClipboardDestination => "stale_clipboard_destination",
            Self::ClipboardChanged => "clipboard_changed",
            Self::InvalidClipboard(_) => "invalid_clipboard",
            Self::ClipboardResourceLimit => "clipboard_resource_limit",
            Self::Project(error) => crate::ErrorCode::code(&**error),
            Self::Text(error) => crate::ErrorCode::code(&**error),
            Self::Document(error) => crate::ErrorCode::code(&**error),
            Self::Trace(error) => crate::ErrorCode::code(error),
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SelectionChange {
    Replace,
    Toggle,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DuplicateResult {
    pub shape_ids: Vec<u64>,
    pub group_ids: Vec<u64>,
    pub selection_targets: Vec<SelectionTarget>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct GroupResult {
    pub group_id: u64,
    pub selection_targets: Vec<SelectionTarget>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct UngroupResult {
    pub removed_group_ids: Vec<u64>,
    pub selection_targets: Vec<SelectionTarget>,
}
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MarqueeArea {
    pub min: Point,
    pub max: Point,
}
pub fn member(target: SelectionTarget) -> GroupMember {
    match target {
        SelectionTarget::Shape { id } => GroupMember::Shape { id },
        SelectionTarget::Group { id } => GroupMember::Group { id },
    }
}
pub fn target(member: GroupMember) -> SelectionTarget {
    match member {
        GroupMember::Shape { id } => SelectionTarget::Shape { id },
        GroupMember::Group { id } => SelectionTarget::Group { id },
    }
}
pub fn parent(document: &Document, item: GroupMember) -> Option<u64> {
    document
        .groups
        .iter()
        .find(|g| g.members.contains(&item))
        .map(|g| g.id)
}
/// `targets` without duplicates and without any target inside another
/// target's group, in first-mention order.
pub fn normalize_targets(
    document: &Document,
    targets: &[SelectionTarget],
) -> Result<Vec<SelectionTarget>, CompositionError> {
    normalized(&DocumentIndex::new(document), targets)
}
fn normalized(
    index: &DocumentIndex,
    targets: &[SelectionTarget],
) -> Result<Vec<SelectionTarget>, CompositionError> {
    if targets.len() > MAX_SHAPES + MAX_GROUPS {
        return Err(CompositionError::validation("Too many selection targets"));
    }
    let named: HashSet<GroupMember> = targets.iter().map(|t| member(*t)).collect();
    let mut seen = HashSet::new();
    let mut result = Vec::new();
    for item in targets {
        let item_member = member(*item);
        index.leaf_ids(item_member)?;
        let mut ancestor = index.parent(item_member);
        let mut inside = false;
        for _ in 0..=crate::model::MAX_GROUP_DEPTH {
            let Some(id) = ancestor else { break };
            let group = GroupMember::Group { id };
            if named.contains(&group) {
                inside = true;
                break;
            }
            ancestor = index.parent(group);
        }
        if !inside && seen.insert(*item) {
            result.push(*item);
        }
    }
    Ok(result)
}
pub fn resolve_targets(
    document: &Document,
    targets: &[SelectionTarget],
) -> Result<Vec<u64>, CompositionError> {
    // Plain shape selections, the common case, need no group index.
    let shapes: Option<HashSet<u64>> = targets
        .iter()
        .map(|t| match t {
            SelectionTarget::Shape { id } => Some(*id),
            SelectionTarget::Group { .. } => None,
        })
        .collect();
    if let Some(wanted) = shapes {
        let ids: Vec<u64> = document
            .shapes
            .iter()
            .map(Shape::id)
            .filter(|id| wanted.contains(id))
            .collect();
        if ids.len() != wanted.len() {
            return Err(DocumentError::from("Shape does not exist").into());
        }
        return Ok(ids);
    }
    let index = DocumentIndex::new(document);
    let mut positions = Vec::new();
    for item in normalized(&index, targets)? {
        for id in index.leaf_ids(member(item))? {
            positions.extend(index.shape_position(id));
        }
    }
    positions.sort_unstable();
    positions.dedup();
    Ok(positions
        .into_iter()
        .map(|i| document.shapes[i].id())
        .collect())
}
pub fn outermost_target(
    document: &Document,
    shape_id: u64,
) -> Result<SelectionTarget, CompositionError> {
    let index = DocumentIndex::new(document);
    let mut current = GroupMember::Shape { id: shape_id };
    index.leaf_ids(current)?;
    for _ in 0..=crate::model::MAX_GROUP_DEPTH {
        let Some(id) = index.parent(current) else {
            return Ok(target(current));
        };
        current = GroupMember::Group { id };
    }
    Err(CompositionError::validation("Group depth exceeds limit"))
}
pub fn targets_bounds(
    document: &Document,
    targets: &[SelectionTarget],
) -> Result<TargetBounds, CompositionError> {
    let ids = resolve_targets(document, targets)?;
    if ids.is_empty() {
        return Err(CompositionError::validation("Selection is empty"));
    }
    let (mut x, mut y, mut max_x, mut max_y) = (
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    );
    for s in document.shapes.iter().filter(|s| ids.contains(&s.id())) {
        let (a, b, w, h) = s.bounds();
        x = x.min(a);
        y = y.min(b);
        max_x = max_x.max(a + w);
        max_y = max_y.max(b + h);
    }
    Ok(TargetBounds {
        x,
        y,
        width: max_x - x,
        height: max_y - y,
    })
}
pub fn targets_processing_settings(
    document: &Document,
    targets: &[SelectionTarget],
) -> Result<Option<ResolvedProcessing>, CompositionError> {
    let ids = resolve_targets(document, targets)?;
    let Some(first) = ids.first() else {
        return Err(CompositionError::validation("Selection is empty"));
    };
    let value = document.processing_settings(*first)?;
    for id in &ids[1..] {
        if document.processing_settings(*id)? != value {
            return Ok(None);
        }
    }
    Ok(Some(value))
}
fn segment_hits(a: Point, b: Point, area: MarqueeArea) -> bool {
    let mut low: f64 = 0.0;
    let mut high: f64 = 1.0;
    for (origin, delta, min, max) in [
        (a.x, b.x - a.x, area.min.x, area.max.x),
        (a.y, b.y - a.y, area.min.y, area.max.y),
    ] {
        if delta == 0.0 {
            if origin < min || origin > max {
                return false;
            }
        } else {
            let p = (min - origin) / delta;
            let q = (max - origin) / delta;
            low = low.max(p.min(q));
            high = high.min(p.max(q));
            if low > high {
                return false;
            }
        }
    }
    true
}
// Nonzero winding across all contours preserves counters and disconnected glyphs.
fn nonzero_contains(contours: &[Vec<Point>], point: Point) -> bool {
    let mut winding = 0i64;
    for contour in contours {
        for edge in contour.windows(2) {
            let [a, b] = [edge[0], edge[1]];
            let side = (b.x - a.x) * (point.y - a.y) - (point.x - a.x) * (b.y - a.y);
            if a.y <= point.y && b.y > point.y && side > 0.0 {
                winding += 1;
            }
            if a.y > point.y && b.y <= point.y && side < 0.0 {
                winding -= 1;
            }
        }
    }
    winding != 0
}
pub fn marquee_targets(
    document: &Document,
    area: MarqueeArea,
    deep: bool,
) -> Result<Vec<SelectionTarget>, CompositionError> {
    document.validate()?;
    if ![area.min.x, area.min.y, area.max.x, area.max.y]
        .into_iter()
        .all(f64::is_finite)
        || area.min.x >= area.max.x
        || area.min.y >= area.max.y
    {
        return Err(CompositionError::validation(
            "Marquee area must be finite and ordered",
        ));
    }
    let mut hits = Vec::new();
    for s in &document.shapes {
        let (x, y, w, h) = s.bounds();
        if !(x < area.max.x && x + w > area.min.x && y < area.max.y && y + h > area.min.y) {
            continue;
        }
        let contained =
            x >= area.min.x && y >= area.min.y && x + w <= area.max.x && y + h <= area.max.y;
        let contours = match s {
            Shape::Rectangle { corners, .. } if corners.is_sharp() => {
                vec![s.world_rectangle_corners()?.to_vec()]
            }
            Shape::Ellipse { .. } | Shape::Rectangle { .. } => vec![
                s.curve_outline()
                    .expect("curve outline")
                    .and_then(|(geometry, transform)| {
                        crate::curves::world_layout_polyline(&geometry, transform)
                    })
                    .map_err(|e| CompositionError::validation(e.to_string()))?,
            ],
            Shape::Bitmap { .. } => vec![vec![
                Point { x, y },
                Point { x: x + w, y },
                Point { x: x + w, y: y + h },
                Point { x, y: y + h },
                Point { x, y },
            ]],
            Shape::Path { .. } => vec![s.world_path_points()?],
            Shape::Line { .. } => vec![s.world_line_endpoints()?.to_vec()],
            Shape::RegularPolygon {
                nominal_width,
                nominal_height,
                count,
                transform,
                ..
            } => {
                let mut points = crate::primitives::world_vertices(
                    *nominal_width,
                    *nominal_height,
                    *count,
                    None,
                    *transform,
                )
                .map_err(|e| CompositionError::validation(e.to_string()))?;
                points.push(points[0]);
                vec![points]
            }
            Shape::Star {
                nominal_width,
                nominal_height,
                count,
                inner_scale,
                transform,
                ..
            } => {
                let mut points = crate::primitives::world_vertices(
                    *nominal_width,
                    *nominal_height,
                    *count,
                    Some(*inner_scale),
                    *transform,
                )
                .map_err(|e| CompositionError::validation(e.to_string()))?;
                points.push(points[0]);
                vec![points]
            }
            Shape::CurvePath {
                geometry,
                transform,
                ..
            } => vec![
                crate::curves::world_layout_polyline(geometry, *transform)
                    .map_err(|e| CompositionError::validation(e.to_string()))?,
            ],
            Shape::Text {
                layout: crate::text::TextLayout { outline, .. },
                transform,
                ..
            }
            | Shape::Outline {
                outline, transform, ..
            }
            | Shape::Code {
                outline, transform, ..
            } => outline
                .world_layout_contours(*transform)
                .map_err(|e| CompositionError::validation(e.to_string()))?,
        };
        let filled = (matches!(s, Shape::Bitmap { .. })
            || s.compound().is_some_and(|(outline, _)| outline.is_closed()))
            && nonzero_contains(&contours, area.min);
        if contained
            || filled
            || contours
                .iter()
                .any(|points| points.windows(2).any(|p| segment_hits(p[0], p[1], area)))
        {
            hits.push(if deep {
                SelectionTarget::Shape { id: s.id() }
            } else {
                outermost_target(document, s.id())?
            });
        }
    }
    normalize_targets(document, &hits)
}
/// Cleanup after deletion or reparenting, preserving existing unary groups.
pub fn cleanup_groups(document: &mut Document, before: &Document) {
    let unary_ids: HashSet<_> = before
        .groups
        .iter()
        .filter(|group| group.members.len() == 1)
        .map(|group| group.id)
        .collect();
    while let Some(index) = document.groups.iter().position(|group| {
        group.members.is_empty() || (group.members.len() == 1 && !unary_ids.contains(&group.id))
    }) {
        let removed = document.groups.remove(index);
        for group in &mut document.groups {
            if let Some(i) = group
                .members
                .iter()
                .position(|m| *m == GroupMember::Group { id: removed.id })
            {
                group.members.splice(i..=i, removed.members.iter().copied());
            }
        }
    }
}
pub fn sort_members(document: &mut Document) -> Result<(), CompositionError> {
    let index = DocumentIndex::new(document);
    let mut order = std::collections::HashMap::new();
    for group in &document.groups {
        for member in &group.members {
            let first = index.leaf_ids(*member)?.first().copied();
            order.insert(
                *member,
                first
                    .and_then(|id| index.shape_position(id))
                    .unwrap_or(usize::MAX),
            );
        }
    }
    drop(index);
    for g in &mut document.groups {
        g.members.sort_by_key(|m| order[m]);
    }
    Ok(())
}
