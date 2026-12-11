//! Id lookups over a [`Document`], built once in linear time.
//!
//! A document keeps shapes and groups in plain vectors, which is right for
//! order and serialisation but makes "find id" a scan. Code that looks up
//! many ids (validation, selection, grouping) builds one `DocumentIndex` and
//! asks it, so the work stays linear in the size of the document instead of
//! quadratic.
use crate::model::{Document, DocumentError, GroupMember, MAX_GROUP_DEPTH, ShapeGroup};
use std::collections::{HashMap, HashSet};

pub struct DocumentIndex<'a> {
    document: &'a Document,
    shapes: HashMap<u64, usize>,
    groups: HashMap<u64, &'a ShapeGroup>,
    parents: HashMap<GroupMember, u64>,
}

impl<'a> DocumentIndex<'a> {
    pub fn new(document: &'a Document) -> Self {
        let shapes = document
            .shapes
            .iter()
            .enumerate()
            .map(|(i, s)| (s.id(), i))
            .collect();
        let groups = document.groups.iter().map(|g| (g.id, g)).collect();
        let parents = document
            .groups
            .iter()
            .flat_map(|g| g.members.iter().map(move |m| (*m, g.id)))
            .collect();
        Self {
            document,
            shapes,
            groups,
            parents,
        }
    }

    /// The position of shape `id` in document order.
    pub fn shape_position(&self, id: u64) -> Option<usize> {
        self.shapes.get(&id).copied()
    }

    pub fn group(&self, id: u64) -> Option<&'a ShapeGroup> {
        self.groups.get(&id).copied()
    }

    pub fn contains(&self, member: GroupMember) -> bool {
        match member {
            GroupMember::Shape { id } => self.shapes.contains_key(&id),
            GroupMember::Group { id } => self.groups.contains_key(&id),
        }
    }

    /// The group that holds `member` directly.
    pub fn parent(&self, member: GroupMember) -> Option<u64> {
        self.parents.get(&member).copied()
    }

    /// Whether `ancestor` is `member` or one of the groups above it.
    pub fn is_within(&self, member: GroupMember, ancestor: GroupMember) -> bool {
        let mut current = member;
        for _ in 0..=MAX_GROUP_DEPTH + 1 {
            if current == ancestor {
                return true;
            }
            match self.parent(current) {
                Some(id) => current = GroupMember::Group { id },
                None => return false,
            }
        }
        false
    }

    /// The shape ids under `member`, in document order. Fails for a missing
    /// member, a group nested deeper than the limit, or a cycle.
    pub fn leaf_ids(&self, member: GroupMember) -> Result<Vec<u64>, DocumentError> {
        let mut leaves = Vec::new();
        let mut visited = HashSet::new();
        let mut stack = vec![(member, 0usize)];
        while let Some((item, depth)) = stack.pop() {
            match item {
                GroupMember::Shape { id } => {
                    let position = self.shape_position(id).ok_or("Shape does not exist")?;
                    leaves.push(position);
                }
                GroupMember::Group { id } => {
                    if depth >= MAX_GROUP_DEPTH || !visited.insert(id) {
                        return Err("Invalid group traversal".into());
                    }
                    let group = self.group(id).ok_or("Group does not exist")?;
                    stack.extend(group.members.iter().map(|m| (*m, depth + 1)));
                }
            }
        }
        leaves.sort_unstable();
        leaves.dedup();
        Ok(leaves
            .into_iter()
            .map(|i| self.document.shapes[i].id())
            .collect())
    }

    /// The document position of the first shape under `member`.
    pub fn first_position(&self, member: GroupMember) -> Result<usize, DocumentError> {
        let first = *self
            .leaf_ids(member)?
            .first()
            .ok_or("Group has no leaves")?;
        Ok(self.shapes[&first])
    }
}
