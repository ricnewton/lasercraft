//! Source-derived sibling ordering. Paint order is document encounter order.
use crate::{
    composition::SelectionTarget,
    composition::{self, CompositionError},
    model::{Document, GroupMember},
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReorderOperation {
    BringToFront,
    SendToBack,
    BringForward,
    SendBackward,
}

fn reorder_siblings(
    children: &mut Vec<GroupMember>,
    selected: &HashSet<GroupMember>,
    operation: ReorderOperation,
) {
    match operation {
        ReorderOperation::BringToFront | ReorderOperation::SendToBack => {
            let (mut selected_children, mut others): (Vec<_>, Vec<_>) = children
                .drain(..)
                .partition(|child| selected.contains(child));
            if operation == ReorderOperation::BringToFront {
                others.append(&mut selected_children);
                *children = others;
            } else {
                selected_children.append(&mut others);
                *children = selected_children;
            }
        }
        ReorderOperation::BringForward => {
            for index in (0..children.len().saturating_sub(1)).rev() {
                if selected.contains(&children[index]) && !selected.contains(&children[index + 1]) {
                    children.swap(index, index + 1);
                }
            }
        }
        ReorderOperation::SendBackward => {
            for index in 1..children.len() {
                if selected.contains(&children[index]) && !selected.contains(&children[index - 1]) {
                    children.swap(index, index - 1);
                }
            }
        }
    }
}

fn children_by_parent(document: &Document) -> HashMap<Option<u64>, Vec<GroupMember>> {
    let parents: HashMap<_, _> = document
        .groups
        .iter()
        .flat_map(|group| group.members.iter().map(move |member| (*member, group.id)))
        .collect();
    let mut children: HashMap<Option<u64>, Vec<GroupMember>> = HashMap::new();
    let mut seen = HashSet::new();
    for shape in &document.shapes {
        let mut path = vec![GroupMember::Shape { id: shape.id() }];
        while let Some(parent) = parents.get(path.last().unwrap()) {
            path.push(GroupMember::Group { id: *parent });
        }
        for member in path.into_iter().rev() {
            if seen.insert(member) {
                children
                    .entry(parents.get(&member).copied())
                    .or_default()
                    .push(member);
            }
        }
    }
    children
}

pub fn ordered_children(
    document: &Document,
    parent_group_id: Option<u64>,
) -> Result<Vec<SelectionTarget>, CompositionError> {
    if let Some(id) = parent_group_id
        && !document.groups.iter().any(|group| group.id == id)
    {
        return Err(CompositionError::validation("Missing parent group"));
    }
    Ok(children_by_parent(document)
        .remove(&parent_group_id)
        .unwrap_or_default()
        .into_iter()
        .map(composition::target)
        .collect())
}

/// The unvalidated candidate: the edit that admits it validates it once.
fn flatten(
    document: &Document,
    children: &HashMap<Option<u64>, Vec<GroupMember>>,
) -> Result<Document, CompositionError> {
    let mut next = document.clone();
    next.groups.retain(|group| {
        children
            .get(&Some(group.id))
            .is_some_and(|members| !members.is_empty())
    });
    for group in &mut next.groups {
        group.members = children.get(&Some(group.id)).cloned().unwrap_or_default();
    }
    let mut shapes: HashMap<_, _> = next
        .shapes
        .drain(..)
        .map(|shape| (shape.id(), shape))
        .collect();
    let mut stack: Vec<_> = children
        .get(&None)
        .into_iter()
        .flatten()
        .rev()
        .copied()
        .collect();
    while let Some(member) = stack.pop() {
        match member {
            GroupMember::Shape { id } => next.shapes.push(
                shapes
                    .remove(&id)
                    .ok_or_else(|| CompositionError::validation("Shape is missing"))?,
            ),
            GroupMember::Group { id } => {
                let members = children
                    .get(&Some(id))
                    .ok_or_else(|| CompositionError::validation("Group is missing"))?;
                stack.extend(members.iter().rev().copied());
            }
        }
    }
    if !shapes.is_empty() || next.shapes.len() != document.shapes.len() {
        return Err(CompositionError::validation(
            "Tree does not cover every shape",
        ));
    }
    next.object_names.retain(|entry| match entry.target {
        GroupMember::Shape { id } => next.shapes.iter().any(|shape| shape.id() == id),
        GroupMember::Group { id } => next.groups.iter().any(|group| group.id == id),
    });
    Ok(next)
}

pub fn moved_document(
    document: &Document,
    targets: &[SelectionTarget],
    parent_group_id: Option<u64>,
    before: Option<SelectionTarget>,
) -> Result<Document, CompositionError> {
    let roots = composition::normalize_targets(document, targets)?;
    if roots.is_empty() {
        return Err(CompositionError::validation("Move requires a target"));
    }
    if let Some(id) = parent_group_id {
        if !document.groups.iter().any(|group| group.id == id) {
            return Err(CompositionError::validation("Missing parent group"));
        }
        for root in &roots {
            if let SelectionTarget::Group { id: source } = root {
                let mut cursor = Some(id);
                while let Some(current) = cursor {
                    if current == *source {
                        return Err(CompositionError::validation(
                            "Cannot move a group into itself or a descendant",
                        ));
                    }
                    cursor = composition::parent(document, GroupMember::Group { id: current });
                }
            }
        }
    }
    let mut children = children_by_parent(document);
    let moved: HashSet<_> = roots.iter().copied().map(composition::member).collect();
    if let Some(anchor) = before {
        let member = composition::member(anchor);
        if moved.contains(&member) {
            return Err(CompositionError::validation("Before target is being moved"));
        }
        if !children
            .get(&parent_group_id)
            .is_some_and(|siblings| siblings.contains(&member))
        {
            return Err(CompositionError::validation(
                "Before target is not a destination sibling",
            ));
        }
    }
    let order: HashMap<_, _> = document
        .shapes
        .iter()
        .enumerate()
        .map(|(i, s)| (s.id(), i))
        .collect();
    let mut roots = roots;
    roots.sort_by_key(|root| {
        document
            .member_leaf_ids(composition::member(*root))
            .ok()
            .and_then(|ids| ids.iter().filter_map(|id| order.get(id)).min().copied())
            .unwrap_or(usize::MAX)
    });
    for siblings in children.values_mut() {
        siblings.retain(|member| !moved.contains(member));
    }
    let destination = children.entry(parent_group_id).or_default();
    let index = before
        .and_then(|target| {
            destination
                .iter()
                .position(|m| *m == composition::member(target))
        })
        .unwrap_or(destination.len());
    destination.splice(index..index, roots.into_iter().map(composition::member));
    // Empty source groups have no leaf and cannot be retained by the document format.
    loop {
        let empty: HashSet<_> = children
            .iter()
            .filter_map(|(parent, members)| parent.filter(|_| members.is_empty()))
            .collect();
        if empty.is_empty() {
            break;
        }
        for siblings in children.values_mut() {
            siblings.retain(
                |member| !matches!(member, GroupMember::Group { id } if empty.contains(id)),
            );
        }
        for id in empty {
            children.remove(&Some(id));
        }
    }
    flatten(document, &children)
}

pub fn reordered_document(
    document: &Document,
    targets: &[SelectionTarget],
    operation: ReorderOperation,
) -> Result<Document, CompositionError> {
    let selected = composition::normalize_targets(document, targets)?;
    if selected.is_empty() {
        return Err(CompositionError::validation(
            "Arrange requires at least one target",
        ));
    }
    let parents: HashMap<_, _> = document
        .groups
        .iter()
        .flat_map(|group| group.members.iter().map(move |member| (*member, group.id)))
        .collect();
    let mut children = children_by_parent(document);
    let mut selected_by_parent: HashMap<Option<u64>, HashSet<GroupMember>> = HashMap::new();
    for target in selected {
        let member = composition::member(target);
        selected_by_parent
            .entry(parents.get(&member).copied())
            .or_default()
            .insert(member);
    }
    for (parent, selected) in selected_by_parent {
        if let Some(siblings) = children.get_mut(&parent) {
            reorder_siblings(siblings, &selected, operation);
        }
    }
    flatten(document, &children)
}
