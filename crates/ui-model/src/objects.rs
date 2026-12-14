//! The Objects panel's view model: the object tree derived from the
//! document, the operation filter and which groups are folded. Grouping and
//! processing stay owned by the document.
use lasercraft_model::index::DocumentIndex;
use lasercraft_model::{
    composition::{self, SelectionTarget},
    material_context::VectorOperation,
    model::{Document, GroupMember, Shape},
    output::{self, OutputScope, OutputState},
};
use std::collections::{HashMap, HashSet};

pub fn operation(document: &Document, id: u64) -> VectorOperation {
    operations(document)(id)
}
/// Each shape's operation, looked up by id.
pub fn operations(document: &Document) -> impl Fn(u64) -> VectorOperation + '_ {
    let operations: HashMap<u64, VectorOperation> = document
        .processing_settings
        .iter()
        .map(|binding| (binding.shape_id, binding.active_operation))
        .collect();
    move |id| {
        operations
            .get(&id)
            .copied()
            .unwrap_or(VectorOperation::Fill)
    }
}
/// Marker colour for an operation in the Objects panel.
pub fn colour(operation: VectorOperation) -> u32 {
    match operation {
        VectorOperation::Score => 0x2563eb,
        VectorOperation::Cut => 0xdc2626,
        VectorOperation::Fill => 0xd97706,
        VectorOperation::Foil => 0xca8a04,
        // Neutral grey: a note, not a burn.
        VectorOperation::Info => 0x6b7280,
    }
}
pub fn subset(
    document: &Document,
    operation_filter: Option<VectorOperation>,
) -> Vec<SelectionTarget> {
    let operation = operations(document);
    document
        .shapes
        .iter()
        .filter(|shape| operation_filter.is_none_or(|op| operation(shape.id()) == op))
        .map(|shape| SelectionTarget::Shape { id: shape.id() })
        .collect()
}
/// Root-to-leaf group path shared by every selected target. A selected group
/// includes itself; selecting a child therefore keeps a route back to its group.
pub fn group_path(document: &Document, targets: &[SelectionTarget]) -> Vec<u64> {
    fn path(document: &Document, target: SelectionTarget) -> Vec<u64> {
        let mut member = match target {
            SelectionTarget::Shape { id } => GroupMember::Shape { id },
            SelectionTarget::Group { id } => GroupMember::Group { id },
        };
        let mut result = match target {
            SelectionTarget::Group { id } => vec![id],
            _ => Vec::new(),
        };
        while let Some(parent) = document.groups.iter().find(|g| g.members.contains(&member)) {
            if result.contains(&parent.id) {
                break;
            }
            result.push(parent.id);
            member = GroupMember::Group { id: parent.id };
        }
        result.reverse();
        result
    }
    let Some(first) = targets.first() else {
        return Vec::new();
    };
    let mut common = path(document, *first);
    for target in &targets[1..] {
        let other = path(document, *target);
        let shared = common
            .iter()
            .zip(&other)
            .take_while(|(a, b)| a == b)
            .count();
        common.truncate(shared);
    }
    common
}

pub fn scope_targets(document: &Document, targets: &[SelectionTarget]) -> Vec<SelectionTarget> {
    if let Some(id) = group_path(document, targets).last() {
        vec![SelectionTarget::Group { id: *id }]
    } else {
        rows(document, &HashSet::new())
            .into_iter()
            .filter(|row| row.depth == 0)
            .map(|row| row.target)
            .collect()
    }
}

/// Tree gestures operate on visible row order; processing settings are untouched.
/// `visible` is the tree as shown, so a range never takes in filtered rows.
pub fn row_selection(
    document: &Document,
    visible: &[Row],
    current: &[SelectionTarget],
    anchor: Option<SelectionTarget>,
    target: SelectionTarget,
    toggle: bool,
    range: bool,
) -> Vec<SelectionTarget> {
    let normalize = |targets: Vec<SelectionTarget>| {
        composition::normalize_targets(document, &targets).unwrap_or_default()
    };
    if range {
        let end = visible.iter().position(|r| r.target == target);
        let start = anchor
            .and_then(|a| visible.iter().position(|r| r.target == a))
            .or(end);
        if let (Some(start), Some(end)) = (start, end) {
            let mut targets = if toggle { current.to_vec() } else { Vec::new() };
            targets.extend(
                visible[start.min(end)..=start.max(end)]
                    .iter()
                    .map(|r| r.target),
            );
            return normalize(targets);
        }
    }
    if toggle {
        let selected = resolve_target_leaf_ids(document, current).unwrap_or_default();
        let clicked = resolve_target_leaf_ids(document, &[target]).unwrap_or_default();
        if !clicked.is_empty() && clicked.iter().all(|id| selected.contains(id)) {
            // Deselecting a child of a selected group must actually remove it.
            return selected
                .into_iter()
                .filter(|id| !clicked.contains(id))
                .map(|id| SelectionTarget::Shape { id })
                .collect();
        }
        let mut targets = current.to_vec();
        targets.push(target);
        return normalize(targets);
    }
    vec![target]
}

pub fn summary(document: &Document, targets: &[SelectionTarget]) -> String {
    let ids = resolve_target_leaf_ids(document, targets).unwrap_or_default();
    let operation = operations(document);
    [
        VectorOperation::Fill,
        VectorOperation::Cut,
        VectorOperation::Score,
    ]
    .into_iter()
    .filter_map(|op| {
        let count = ids.iter().filter(|id| operation(**id) == op).count();
        (count > 0).then(|| format!("{count} {}", op.label()))
    })
    .collect::<Vec<_>>()
    .join(" · ")
}
pub fn name(shape: &Shape) -> String {
    let kind = match shape {
        Shape::Ellipse {
            radius_x, radius_y, ..
        } if (radius_x - radius_y).abs() < 1e-6 => "Circle",
        Shape::Ellipse { .. } => "Ellipse",
        Shape::Rectangle { .. } => "Rectangle",
        Shape::Line { .. } => "Line",
        Shape::RegularPolygon { count: 6, .. } => "Hexagon",
        Shape::RegularPolygon { .. } => "Polygon",
        Shape::Star { .. } => "Star",
        Shape::Bitmap { .. } => "Image",
        Shape::Text { .. } => "Text",
        Shape::Path { .. } => "Path",
        Shape::CurvePath { .. } => "Curve",
        Shape::Outline { .. } => "Outline",
        Shape::Code { spec, .. } => spec.kind.label(),
    };
    format!("{kind} #{}", shape.id())
}
pub fn title(document: &Document, target: SelectionTarget) -> String {
    let member = composition::member(target);
    if let Some(name) = document.object_name(member) {
        return name.to_owned();
    }
    match target {
        SelectionTarget::Shape { id } => document
            .shapes
            .iter()
            .find(|s| s.id() == id)
            .map(name)
            .unwrap_or_else(|| "Missing object".into()),
        SelectionTarget::Group { id } => format!("Group #{id}"),
    }
}
pub struct Row {
    pub target: SelectionTarget,
    pub depth: usize,
    pub title: String,
    pub leaves: Vec<u64>,
}
pub fn rows(document: &Document, collapsed: &HashSet<u64>) -> Vec<Row> {
    struct Tree<'a> {
        document: &'a Document,
        index: DocumentIndex<'a>,
        names: HashMap<GroupMember, &'a str>,
        collapsed: &'a HashSet<u64>,
        rows: Vec<Row>,
    }
    impl Tree<'_> {
        fn visit(&mut self, target: SelectionTarget, depth: usize) {
            let member = composition::member(target);
            if !self.index.contains(member) {
                return;
            }
            let title = match (self.names.get(&member), target) {
                (Some(name), _) => (*name).to_owned(),
                (None, SelectionTarget::Shape { id }) => self.index.shape_position(id).map_or_else(
                    || "Missing object".into(),
                    |i| name(&self.document.shapes[i]),
                ),
                (None, SelectionTarget::Group { id }) => format!("Group #{id}"),
            };
            self.rows.push(Row {
                target,
                depth,
                title,
                leaves: self.index.leaf_ids(member).unwrap_or_default(),
            });
            if let SelectionTarget::Group { id } = target
                && !self.collapsed.contains(&id)
                && let Some(group) = self.index.group(id)
            {
                for member in &group.members {
                    self.visit(composition::target(*member), depth + 1);
                }
            }
        }
    }
    let mut tree = Tree {
        document,
        index: DocumentIndex::new(document),
        names: document
            .object_names
            .iter()
            .map(|entry| (entry.target, entry.name.as_str()))
            .collect(),
        collapsed,
        rows: Vec::new(),
    };
    if let Ok(roots) = lasercraft_model::layer_ordering::ordered_children(document, None) {
        for target in roots {
            tree.visit(target, 0);
        }
    }
    tree.rows
}

fn resolve_target_leaf_ids(
    document: &Document,
    targets: &[SelectionTarget],
) -> Result<Vec<u64>, composition::CompositionError> {
    composition::resolve_targets(document, targets)
}

/// What the Objects panel keeps between frames: the operation it filters
/// on and the groups folded shut.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ObjectsPanel {
    pub filter: Option<VectorOperation>,
    pub collapsed: HashSet<u64>,
}

/// One segment of the filter: All, or one operation in use, with its count.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Segment {
    pub operation: Option<VectorOperation>,
    pub label: &'static str,
    pub count: usize,
    pub active: bool,
}

/// One tree row as drawn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RowView {
    pub target: SelectionTarget,
    pub depth: usize,
    pub title: String,
    pub leaves: Vec<u64>,
    /// Folded shut (groups only).
    pub collapsed: bool,
    /// The object's operation (objects only; a group shows none).
    pub operation: Option<VectorOperation>,
    pub output: OutputState,
    pub selected: bool,
    pub hidden: bool,
    pub locked: bool,
}

impl RowView {
    pub fn is_group(&self) -> bool {
        matches!(self.target, SelectionTarget::Group { .. })
    }
}

/// Everything the Objects panel draws.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ObjectsView {
    pub segments: Vec<Segment>,
    pub rows: Vec<RowView>,
}

impl ObjectsPanel {
    /// The filter, or None once nothing is left on its operation.
    pub fn active_filter(&self, document: &Document) -> Option<VectorOperation> {
        self.filter
            .filter(|op| !subset(document, Some(*op)).is_empty())
    }

    /// Tree rows under the filter: a group stays while any of its objects
    /// matches.
    pub fn rows(&self, document: &Document) -> Vec<Row> {
        let mut rows = rows(document, &self.collapsed);
        if let Some(op) = self.active_filter(document) {
            let operation = operations(document);
            rows.retain(|row| row.leaves.iter().any(|id| operation(*id) == op));
        }
        rows
    }

    /// Folds a group shut or opens it.
    pub fn toggle_group(&mut self, id: u64) {
        if !self.collapsed.insert(id) {
            self.collapsed.remove(&id);
        }
    }

    /// The filter's segments: All and each operation in use.
    pub fn segments(&self, document: &Document) -> Vec<Segment> {
        let active = self.active_filter(document);
        [
            None,
            Some(VectorOperation::Fill),
            Some(VectorOperation::Cut),
            Some(VectorOperation::Score),
        ]
        .into_iter()
        .filter_map(|op| {
            let count = subset(document, op).len();
            (count > 0).then_some(Segment {
                operation: op,
                label: op.map_or("All", VectorOperation::label),
                count,
                active: active == op,
            })
        })
        .collect()
    }

    /// The panel as drawn. `highlighted` says whether an object is shown as
    /// selected; a row is selected when all its objects are.
    pub fn view(&self, document: &Document, highlighted: impl Fn(u64) -> bool) -> ObjectsView {
        let segments = self.segments(document);
        let operation = operations(document);
        let rows = self
            .rows(document)
            .into_iter()
            .map(|row| {
                let all = |f: &dyn Fn(u64) -> bool| row.leaves.iter().all(|id| f(*id));
                RowView {
                    collapsed: matches!(row.target, SelectionTarget::Group { id } if self.collapsed.contains(&id)),
                    operation: match row.target {
                        SelectionTarget::Shape { id } => Some(operation(id)),
                        SelectionTarget::Group { .. } => None,
                    },
                    output: output::leaves_state(document, OutputScope::PRIMARY, &row.leaves)
                        .unwrap_or(OutputState::Off),
                    selected: all(&highlighted),
                    hidden: all(&|id| document.is_hidden(id)),
                    locked: all(&|id| document.is_locked(id)),
                    target: row.target,
                    depth: row.depth,
                    title: row.title,
                    leaves: row.leaves,
                }
            })
            .collect();
        ObjectsView { segments, rows }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lasercraft_model::model::ShapeGroup;

    fn document() -> (Document, [u64; 3]) {
        let mut doc = Document::default();
        let mut ids = [0; 3];
        for (i, id) in ids.iter_mut().enumerate() {
            *id = doc.next_id().unwrap();
            doc.shapes.push(Shape::Rectangle {
                reflection: Default::default(),
                corners: Default::default(),
                transform: Default::default(),
                id: *id,
                x: 10. + 20. * i as f64,
                y: 10.,
                width: 10.,
                height: 10.,
            });
        }
        (doc, ids)
    }

    #[test]
    fn the_view_lists_rows_with_their_state_and_counts_each_operation() {
        let (mut doc, [a, b, c]) = document();
        let group = doc.next_id().unwrap();
        doc.groups.push(ShapeGroup {
            id: group,
            members: vec![GroupMember::Shape { id: a }, GroupMember::Shape { id: b }],
        });
        let mut panel = ObjectsPanel::default();
        let view = panel.view(&doc, |id| id == a || id == b);
        let all = view
            .segments
            .iter()
            .find(|s| s.operation.is_none())
            .unwrap();
        assert_eq!((all.label, all.count, all.active), ("All", 3, true));
        let fill = view
            .segments
            .iter()
            .find(|s| s.operation == Some(VectorOperation::Fill));
        assert_eq!(fill.map(|s| s.label), Some("Engrave"));
        assert!(
            !view
                .segments
                .iter()
                .any(|s| s.operation == Some(VectorOperation::Cut))
        );

        let group_row = view
            .rows
            .iter()
            .find(|r| r.target == SelectionTarget::Group { id: group })
            .unwrap();
        assert!(group_row.is_group() && group_row.selected && !group_row.collapsed);
        assert_eq!(group_row.operation, None);
        let loose = view
            .rows
            .iter()
            .find(|r| r.target == SelectionTarget::Shape { id: c })
            .unwrap();
        assert!(!loose.selected && !loose.hidden && !loose.locked);
        assert_eq!(loose.operation, Some(VectorOperation::Fill));
        assert_eq!(view.rows.len(), 4);

        // Folding the group hides its children; unfolding brings them back.
        panel.toggle_group(group);
        let folded = panel.view(&doc, |_| false);
        assert_eq!(folded.rows.len(), 2);
        assert!(folded.rows.iter().any(|r| r.collapsed));
        panel.toggle_group(group);
        assert_eq!(panel.view(&doc, |_| false).rows.len(), 4);
    }

    #[test]
    fn a_filter_on_an_unused_operation_shows_everything() {
        let (doc, _) = document();
        let panel = ObjectsPanel {
            filter: Some(VectorOperation::Cut),
            ..Default::default()
        };
        assert_eq!(panel.active_filter(&doc), None);
        let view = panel.view(&doc, |_| false);
        assert_eq!(view.rows.len(), 3);
        assert!(
            view.segments
                .iter()
                .any(|s| s.operation.is_none() && s.active)
        );
        let panel = ObjectsPanel {
            filter: Some(VectorOperation::Fill),
            ..Default::default()
        };
        assert_eq!(panel.active_filter(&doc), Some(VectorOperation::Fill));
        assert_eq!(panel.view(&doc, |_| false).rows.len(), 3);
    }
}
