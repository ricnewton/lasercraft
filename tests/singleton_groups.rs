use lasercraft::composition::cleanup_groups;
use lasercraft::material_context::VectorAssignment;
use lasercraft::model::{
    Document, DocumentError, GroupMember as M, MAX_GROUP_DEPTH, MAX_GROUP_MEMBERSHIPS, MAX_GROUPS,
    Shape, ShapeGroup,
};

fn leaf(id: u64) -> M {
    M::Shape { id }
}
fn group(id: u64) -> M {
    M::Group { id }
}
fn node(id: u64, members: Vec<M>) -> ShapeGroup {
    ShapeGroup { id, members }
}
fn document(count: u64) -> Document {
    Document {
        shapes: (1..=count)
            .map(|id| Shape::Rectangle {
                reflection: Default::default(),
                corners: Default::default(),
                transform: Default::default(),
                id,
                x: id as f64 % 100.0,
                y: 1.0,
                width: 1.0,
                height: 1.0,
            })
            .collect(),
        processing_settings: (1..=count).map(VectorAssignment::defaults).collect(),
        ..Document::default()
    }
}
fn load(document: &Document) -> Result<Document, DocumentError> {
    Document::from_json(&serde_json::to_vec(document).unwrap())
}

#[test]
fn exact_schema_loads_literal_and_rejects_unknown_or_missing_fields() {
    let literal = br#"{"version":28,"width_mm":300.0,"height_mm":300.0,"shapes":[],"processing_settings":[],"material_contexts":[],"groups":[],"processing_ordering":"document_order","planning_assignments":[],"output_scopes":[]}"#;
    let loaded = Document::from_json(literal).unwrap();
    assert_eq!(loaded.version, lasercraft::model::DOCUMENT_VERSION);
    assert_eq!(loaded, Document::default());
    let mut unknown = serde_json::from_slice::<serde_json::Value>(literal).unwrap();
    unknown["unexpected"] = true.into();
    assert!(Document::from_json(&serde_json::to_vec(&unknown).unwrap()).is_err());
    let mut missing = serde_json::from_slice::<serde_json::Value>(literal).unwrap();
    missing.as_object_mut().unwrap().remove("groups");
    assert!(Document::from_json(&serde_json::to_vec(&missing).unwrap()).is_err());
}

#[test]
fn nested_singletons_preserve_order_and_exact_schema() {
    let mut doc = document(3);
    doc.groups = vec![
        node(1, vec![leaf(1)]),
        node(2, vec![group(1)]),
        node(3, vec![group(2), leaf(2), leaf(3)]),
    ];
    assert_eq!(load(&doc).unwrap(), doc);
    assert_eq!(doc.member_leaf_ids(group(3)).unwrap(), [1, 2, 3]);
    let mut value = serde_json::to_value(&doc).unwrap();
    value["groups"][0]["provenance"] = true.into();
    assert!(Document::from_json(&serde_json::to_vec(&value).unwrap()).is_err());
}

#[test]
fn rejects_empty_dangling_cyclic_duplicate_and_disordered_groups() {
    let mut doc = document(2);
    for groups in [
        vec![node(1, vec![])],
        vec![node(0, vec![leaf(1)])],
        vec![node(1, vec![leaf(99)])],
        vec![node(1, vec![group(99)])],
        vec![node(1, vec![group(1)])],
        vec![node(1, vec![group(2)]), node(2, vec![group(1)])],
        vec![node(1, vec![leaf(1), leaf(1)])],
        vec![node(1, vec![leaf(1)]), node(2, vec![leaf(1)])],
        vec![node(1, vec![leaf(1)]), node(1, vec![leaf(2)])],
        vec![node(1, vec![leaf(2), leaf(1)])],
    ] {
        doc.groups = groups;
        assert!(doc.validate().is_err(), "accepted {:?}", doc.groups);
        assert!(load(&doc).is_err());
    }
}

#[test]
fn unary_groups_retain_depth_count_and_membership_limits() {
    let mut doc = document(1);
    doc.groups = (1..=MAX_GROUP_DEPTH as u64)
        .map(|id| node(id, vec![if id == 1 { leaf(1) } else { group(id - 1) }]))
        .collect();
    assert!(load(&doc).is_ok());
    doc.groups.push(node(
        MAX_GROUP_DEPTH as u64 + 1,
        vec![group(MAX_GROUP_DEPTH as u64)],
    ));
    assert!(load(&doc).is_err());

    let mut doc = document(MAX_GROUPS as u64 + 1);
    doc.groups = (1..=MAX_GROUPS as u64)
        .map(|id| node(id, vec![leaf(id)]))
        .collect();
    assert!(load(&doc).is_ok());
    doc.groups.push(node(
        MAX_GROUPS as u64 + 1,
        vec![leaf(MAX_GROUPS as u64 + 1)],
    ));
    assert!(load(&doc).is_err());
    doc.groups = vec![node(1, vec![leaf(1); MAX_GROUP_MEMBERSHIPS + 1])];
    assert!(load(&doc).unwrap_err().to_string().contains("membership"));
}

#[test]
fn cleanup_preserves_existing_unary_groups_but_promotes_new_singletons() {
    let mut before = document(3);
    before.groups = vec![
        node(1, vec![leaf(1)]),
        node(2, vec![leaf(2), leaf(3)]),
        node(3, vec![group(1), group(2)]),
    ];
    let mut after = before.clone();
    after.shapes.retain(|shape| shape.id() != 3);
    after
        .processing_settings
        .retain(|entry| entry.shape_id != 3);
    after.groups[1].members.retain(|member| *member != leaf(3));
    cleanup_groups(&mut after, &before);
    assert_eq!(
        after.groups,
        [node(1, vec![leaf(1)]), node(3, vec![group(1), leaf(2)])]
    );
    after.validate().unwrap();
}

#[test]
fn cleanup_removes_empty_unary_ancestors_and_cascades_new_singletons() {
    let mut before = document(2);
    before.groups = vec![
        node(1, vec![leaf(1)]),
        node(2, vec![group(1)]),
        node(3, vec![group(2), leaf(2)]),
    ];
    let mut after = before.clone();
    after.groups[0].members.clear();
    cleanup_groups(&mut after, &before);
    assert!(after.groups.is_empty());
    assert_eq!(before.groups.len(), 3);

    let mut before = document(2);
    before.groups = vec![node(1, vec![leaf(1), leaf(2)])];
    let mut after = before.clone();
    after.groups[0].members.pop();
    cleanup_groups(&mut after, &before);
    assert!(after.groups.is_empty());
}
