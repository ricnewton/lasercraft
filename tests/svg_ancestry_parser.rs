use lasercraft::{
    model::Point,
    svg_import::{
        SvgGeometry, SvgGroupCandidate, SvgGroupMember, SvgImportError, parse_svg_design,
    },
};

fn svg(body: &str) -> Vec<u8> {
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="100mm" height="100mm" viewBox="0 0 100 100" fill="none" stroke="black">{body}</svg>"#
    )
    .into_bytes()
}

fn group(members: Vec<SvgGroupMember>) -> SvgGroupCandidate {
    SvgGroupCandidate {
        members,
        name: None,
    }
}

fn leaf(index: usize) -> SvgGroupMember {
    SvgGroupMember::Leaf { index }
}

fn child(index: usize) -> SvgGroupMember {
    SvgGroupMember::Group { index }
}

#[test]
fn sibling_source_elements_receive_only_root_ancestry() {
    let design = parse_svg_design(&svg(
        r#"<rect width="3" height="4"/><line x1="10" y1="2" x2="12" y2="2"/>"#,
    ))
    .unwrap();
    assert_eq!(design.groups, vec![group(vec![leaf(0), leaf(1)])]);
    assert_eq!(design.leaves.len(), 2);
}

#[test]
fn nested_unary_groups_preserve_source_order_and_transforms() {
    let design = parse_svg_design(&svg(
        r#"<g transform="translate(10 20)"><g transform="scale(2)"><line x1="1" y1="2" x2="3" y2="4"/></g><rect x="2" y="3" width="4" height="5"/></g><line x1="50" y1="60" x2="70" y2="80"/>"#,
    ))
    .unwrap();
    assert_eq!(
        design.groups,
        vec![
            group(vec![child(1), leaf(2)]),
            group(vec![child(2), leaf(1)]),
            group(vec![leaf(0)]),
        ]
    );
    assert_eq!(
        design.leaves,
        vec![
            SvgGeometry::Path {
                points_mm: vec![Point { x: 12., y: 24. }, Point { x: 16., y: 28. }],
            },
            SvgGeometry::Rectangle {
                x_mm: 12.,
                y_mm: 23.,
                width_mm: 4.,
                height_mm: 5.,
            },
            SvgGeometry::Path {
                points_mm: vec![Point { x: 50., y: 60. }, Point { x: 70., y: 80. }],
            },
        ]
    );
}

#[test]
fn empty_subtrees_are_pruned_and_indexes_are_compacted() {
    let design = parse_svg_design(&svg(
        r#"<g/><g><g/><g><g/></g></g><g><g/><g><rect width="2" height="3"/></g><g/></g><g/><g><line x2="5"/></g>"#,
    ))
    .unwrap();
    assert_eq!(
        design.groups,
        vec![
            group(vec![child(1), child(3)]),
            group(vec![child(2)]),
            group(vec![leaf(0)]),
            group(vec![leaf(1)]),
        ]
    );
}

#[test]
fn one_source_element_has_no_ancestry_despite_nested_groups() {
    let design = parse_svg_design(&svg(
        r#"<g><g/><g><g><rect width="2" height="3"/></g></g></g>"#,
    ))
    .unwrap();
    assert!(design.groups.is_empty());
    assert_eq!(design.leaves.len(), 1);
}

#[test]
fn one_path_with_multiple_contours_is_one_compound_leaf_without_ancestry() {
    let design =
        parse_svg_design(&svg(r#"<g><g><path d="M1 2 L3 4 M10 20 L30 40"/></g></g>"#)).unwrap();
    assert!(design.groups.is_empty());
    let [SvgGeometry::Outline { outline }] = &design.leaves[..] else {
        panic!("one compound leaf: {:?}", design.leaves)
    };
    let starts: Vec<_> = outline
        .contours
        .iter()
        .map(|c| (c.start, c.closed))
        .collect();
    assert_eq!(
        starts,
        [
            (Point { x: 1., y: 2. }, false),
            (Point { x: 10., y: 20. }, false)
        ]
    );
}

#[test]
fn compound_path_stays_under_its_source_ancestors_with_another_element() {
    let design = parse_svg_design(&svg(
        r#"<g><g><path d="M1 2 L3 4 M10 20 L30 40"/></g></g><g><rect width="2" height="3"/></g>"#,
    ))
    .unwrap();
    assert_eq!(
        design.groups,
        vec![
            group(vec![child(1), child(3)]),
            group(vec![child(2)]),
            group(vec![leaf(0)]),
            group(vec![leaf(1)]),
        ]
    );
    assert_eq!(design.leaves.len(), 2);
}

#[test]
fn skipped_metadata_cannot_add_geometry_groups_or_change_source_count() {
    let input = svg(
        r#"<metadata><g><rect width="2" height="3"/><path d="M1 2 L3 4"/></g></metadata><g><title>Title</title><desc>Details</desc><g><line x2="5"/></g></g>"#,
    );
    let single = parse_svg_design(&input).unwrap();
    assert!(single.groups.is_empty());
    assert_eq!(single.leaves.len(), 1);
    let input = svg(
        r#"<metadata><g><rect width="2" height="3"/></g></metadata><g><title>Title</title><g><line x2="5"/></g></g><line x2="10"/>"#,
    );
    let multiple = parse_svg_design(&input).unwrap();
    assert_eq!(
        multiple.groups,
        vec![
            group(vec![child(1), leaf(1)]),
            group(vec![child(2)]),
            group(vec![leaf(0)]),
        ]
    );
}

#[test]
fn empty_group_storage_obeys_the_existing_xml_element_budget() {
    let leaves = r#"<rect width="2" height="3"/><line x2="5"/>"#;
    let body = format!("{}{leaves}", "<g/>".repeat((1 << 20) - 3));
    let design = parse_svg_design(&svg(&body)).unwrap();
    assert_eq!(design.groups, vec![group(vec![leaf(0), leaf(1)])]);
    let excessive = format!("<g/>{body}");
    assert_eq!(
        parse_svg_design(&svg(&excessive)),
        Err(SvgImportError::TooLarge)
    );
}

#[test]
fn ancestry_preserves_the_existing_group_depth_limit() {
    let leaves = r#"<rect width="2" height="3"/><line x2="5"/>"#;
    let body = format!("{}{leaves}{}", "<g>".repeat(32), "</g>".repeat(32));
    let design = parse_svg_design(&svg(&body)).unwrap();
    assert_eq!(design.groups.len(), 33);
    assert_eq!(design.groups[32], group(vec![leaf(0), leaf(1)]));
    for (index, candidate) in design.groups[..32].iter().enumerate() {
        assert_eq!(*candidate, group(vec![child(index + 1)]));
    }
    assert_eq!(
        parse_svg_design(&svg(&format!("<g>{body}</g>"))),
        Err(SvgImportError::TooLarge)
    );
}

#[test]
fn zero_geometry_siblings_do_not_change_surviving_source_count() {
    for empty in [
        r#"<circle r="0"/>"#,
        r#"<ellipse rx="0" ry="2"/>"#,
        r#"<rect width="0" height="2"/>"#,
    ] {
        let design = parse_svg_design(&svg(&format!(
            r#"<g><rect width="2" height="3"/></g>{empty}"#
        )))
        .unwrap();
        assert_eq!(design.leaves.len(), 1);
        assert!(design.groups.is_empty(), "empty sibling {empty}");
    }
}
