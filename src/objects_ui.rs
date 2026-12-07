//! Derived object tree; grouping and processing remain owned by the document.
use lasercraft::{
    composition::SelectionTarget,
    controller::resolve_target_leaf_ids,
    material_context::VectorOperation,
    model::{Document, GroupMember, Shape},
};
use std::collections::HashSet;

pub fn operation(document: &Document, id: u64) -> VectorOperation {
    document
        .processing_settings
        .iter()
        .find(|binding| binding.shape_id == id)
        .map(|binding| binding.active_operation)
        .unwrap_or(VectorOperation::Fill)
}
pub fn label(operation: VectorOperation) -> &'static str {
    match operation {
        VectorOperation::Score => "Score",
        VectorOperation::Cut => "Cut",
        VectorOperation::Fill => "Engrave",
    }
}
/// Marker colour for an operation in the Objects panel.
pub fn colour(operation: VectorOperation) -> u32 {
    match operation {
        VectorOperation::Score => 0x2563eb,
        VectorOperation::Cut => 0xdc2626,
        VectorOperation::Fill => 0xd97706,
    }
}
pub fn subset(
    document: &Document,
    operation_filter: Option<VectorOperation>,
) -> Vec<SelectionTarget> {
    document
        .shapes
        .iter()
        .filter(|shape| operation_filter.is_none_or(|op| operation(document, shape.id()) == op))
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
        lasercraft::composition::normalize_targets(document, &targets).unwrap_or_default()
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
    [
        VectorOperation::Fill,
        VectorOperation::Cut,
        VectorOperation::Score,
    ]
    .into_iter()
    .filter_map(|op| {
        let count = ids
            .iter()
            .filter(|id| operation(document, **id) == op)
            .count();
        (count > 0).then(|| format!("{count} {}", label(op)))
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
    let member = lasercraft::composition::member(target);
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
    fn visit(
        document: &Document,
        target: SelectionTarget,
        depth: usize,
        collapsed: &HashSet<u64>,
        rows: &mut Vec<Row>,
    ) {
        let leaves = resolve_target_leaf_ids(document, &[target]).unwrap_or_default();
        match target {
            SelectionTarget::Shape { id } => {
                if document.shapes.iter().any(|shape| shape.id() == id) {
                    rows.push(Row {
                        target,
                        depth,
                        title: title(document, SelectionTarget::Shape { id }),
                        leaves,
                    });
                }
            }
            SelectionTarget::Group { id } => {
                if let Some(group) = document.groups.iter().find(|group| group.id == id) {
                    rows.push(Row {
                        target,
                        depth,
                        title: title(document, target),
                        leaves,
                    });
                    if !collapsed.contains(&id) {
                        for member in &group.members {
                            visit(
                                document,
                                match *member {
                                    GroupMember::Shape { id } => SelectionTarget::Shape { id },
                                    GroupMember::Group { id } => SelectionTarget::Group { id },
                                },
                                depth + 1,
                                collapsed,
                                rows,
                            );
                        }
                    }
                }
            }
        }
    }
    let mut rows = Vec::new();
    if let Ok(roots) = lasercraft::layer_ordering::ordered_children(document, None) {
        for target in roots {
            visit(document, target, 0, collapsed, &mut rows);
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rows_keep_mixed_root_order_and_persistent_names() {
        let mut c = lasercraft::Controller::new();
        let a = c.add_rectangle(1., 1., 2., 2.).unwrap();
        let b = c.add_rectangle(5., 1., 2., 2.).unwrap();
        let d = c.add_rectangle(9., 1., 2., 2.).unwrap();
        let shape = |id| SelectionTarget::Shape { id };
        let group = c.group_targets(&[shape(b), shape(d)]).unwrap().group_id;
        c.rename_object(shape(a), "Loose reference").unwrap();
        let tree = rows(c.document(), &HashSet::new());
        assert_eq!(tree[0].target, shape(a));
        assert_eq!(tree[0].title, "Loose reference");
        assert_eq!(tree[1].target, SelectionTarget::Group { id: group });
        assert_eq!(tree[2].depth, 1);
    }
    #[test]
    fn tree_gestures_toggle_children_and_select_visible_ranges() {
        let mut c = lasercraft::Controller::new();
        let a = c.add_rectangle(10., 10., 10., 10.).unwrap();
        let b = c.add_rectangle(30., 10., 10., 10.).unwrap();
        let d = c.add_rectangle(50., 10., 10., 10.).unwrap();
        let mut doc = c.document().clone();
        doc.groups.push(lasercraft::model::ShapeGroup {
            id: 7,
            members: vec![GroupMember::Shape { id: a }, GroupMember::Shape { id: b }],
        });
        let shape = |id| SelectionTarget::Shape { id };
        let group = SelectionTarget::Group { id: 7 };
        let open = HashSet::new();
        assert_eq!(
            row_selection(
                &doc,
                &rows(&doc, &open),
                &[shape(a)],
                Some(shape(a)),
                shape(b),
                true,
                false
            ),
            vec![shape(a), shape(b)]
        );
        assert_eq!(
            row_selection(
                &doc,
                &rows(&doc, &open),
                &[group],
                Some(group),
                shape(a),
                true,
                false
            ),
            vec![shape(b)]
        );
        assert_eq!(
            row_selection(
                &doc,
                &rows(&doc, &open),
                &[shape(a)],
                Some(shape(a)),
                shape(d),
                false,
                true
            ),
            vec![shape(a), shape(b), shape(d)]
        );
        assert_eq!(
            row_selection(
                &doc,
                &rows(&doc, &open),
                &[shape(d)],
                Some(shape(a)),
                shape(b),
                true,
                true
            ),
            vec![shape(d), shape(a), shape(b)]
        );
        assert_eq!(
            row_selection(
                &doc,
                &rows(&doc, &HashSet::from([7])),
                &[shape(a)],
                Some(shape(a)),
                shape(d),
                false,
                true
            ),
            vec![shape(d)]
        );
        assert_eq!(
            row_selection(
                &doc,
                &rows(&doc, &open),
                &[shape(d)],
                Some(shape(d)),
                group,
                false,
                true
            ),
            vec![group, shape(d)]
        );
    }

    #[test]
    fn nested_selection_keeps_ancestors_and_operation_scope() {
        let mut c = lasercraft::Controller::new();
        let a = c.add_rectangle(10., 10., 10., 10.).unwrap();
        let b = c.add_rectangle(30., 10., 10., 10.).unwrap();
        let outside = c.add_rectangle(50., 10., 10., 10.).unwrap();
        c.set_vector_operation(b, VectorOperation::Cut, c.vector_state().selection_epoch)
            .unwrap();
        c.set_vector_operation(
            outside,
            VectorOperation::Cut,
            c.vector_state().selection_epoch,
        )
        .unwrap();
        let mut doc = c.document().clone();
        doc.groups = vec![
            lasercraft::model::ShapeGroup {
                id: 10,
                members: vec![GroupMember::Group { id: 11 }, GroupMember::Shape { id: b }],
            },
            lasercraft::model::ShapeGroup {
                id: 11,
                members: vec![GroupMember::Shape { id: a }],
            },
        ];
        let shape = |id| SelectionTarget::Shape { id };
        let group = |id| SelectionTarget::Group { id };
        assert_eq!(group_path(&doc, &[shape(a)]), vec![10, 11]);
        assert_eq!(group_path(&doc, &[group(11)]), vec![10, 11]);
        assert_eq!(group_path(&doc, &[shape(a), shape(b)]), vec![10]);
        assert!(group_path(&doc, &[shape(a), shape(outside)]).is_empty());
        assert_eq!(scope_targets(&doc, &[shape(a)]), vec![group(11)]);
        assert_eq!(scope_targets(&doc, &[shape(b)]), vec![group(10)]);
        assert_eq!(scope_targets(&doc, &[]), vec![group(10), shape(outside)]);
        let tree = rows(&doc, &HashSet::new());
        assert_eq!(
            tree.iter().map(|r| (r.target, r.depth)).collect::<Vec<_>>(),
            vec![
                (group(10), 0),
                (group(11), 1),
                (shape(a), 2),
                (shape(b), 1),
                (shape(outside), 0)
            ]
        );
        assert_eq!(rows(&doc, &HashSet::from([11])).len(), 4);
    }

    #[test]
    fn operation_subsets_preserve_group_tree_and_collapsing_only_changes_rows() {
        let mut c = lasercraft::Controller::new();
        let a = c.add_rectangle(10., 10., 10., 10.).unwrap();
        let b = c.add_rectangle(30., 10., 10., 10.).unwrap();
        c.set_vector_operation(a, VectorOperation::Fill, c.vector_state().selection_epoch)
            .unwrap();
        c.set_vector_operation(b, VectorOperation::Cut, c.vector_state().selection_epoch)
            .unwrap();
        let mut doc = c.document().clone();
        doc.groups.push(lasercraft::model::ShapeGroup {
            id: 7,
            members: vec![GroupMember::Shape { id: a }, GroupMember::Shape { id: b }],
        });
        let before = doc.clone();
        assert_eq!(rows(&doc, &HashSet::new()).len(), 3);
        assert_eq!(rows(&doc, &HashSet::from([7])).len(), 1);
        assert_eq!(
            subset(&doc, Some(VectorOperation::Fill)),
            vec![SelectionTarget::Shape { id: a }]
        );
        assert_eq!(
            summary(&doc, &[SelectionTarget::Group { id: 7 }]),
            "1 Engrave · 1 Cut"
        );
        assert_eq!(doc, before);
    }
}
