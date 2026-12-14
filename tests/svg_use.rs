use lasercraft::svg_import::{SvgGeometry, SvgGroupMember, SvgImportError, parse_svg_design};
fn svg(body: &str) -> String {
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:l="http://www.w3.org/1999/xlink" width="100mm" height="100mm" viewBox="0 0 100 100" fill="none" stroke="black">{body}</svg>"#
    )
}
fn parse(body: &str) -> Result<lasercraft::svg_import::SvgDesignCandidate, SvgImportError> {
    parse_svg_design(svg(body).as_bytes())
}
fn rectangle(x: f64, y: f64, width: f64, height: f64) -> SvgGeometry {
    SvgGeometry::Rectangle {
        x_mm: x,
        y_mm: y,
        width_mm: width,
        height_mm: height,
    }
}
#[test]
fn forward_references_expand_in_order_with_fresh_groups() {
    let result = parse(r##"<use href="#part" x="10"/><rect x="50" width="2" height="3"/><use href="#part" x="20"/><defs><g id="part"><rect width="2" height="3"/><rect x="3" width="1" height="2"/></g></defs>"##).unwrap();
    assert_eq!(
        result.leaves,
        vec![
            rectangle(10., 0., 2., 3.),
            rectangle(13., 0., 1., 2.),
            rectangle(50., 0., 2., 3.),
            rectangle(20., 0., 2., 3.),
            rectangle(23., 0., 1., 2.)
        ]
    );
    assert_eq!(result.groups.len(), 3);
    assert_eq!(
        result.groups[0].members,
        vec![
            SvgGroupMember::Group { index: 1 },
            SvgGroupMember::Leaf { index: 2 },
            SvgGroupMember::Group { index: 2 }
        ]
    );
    assert_eq!(
        result.groups[1].members,
        vec![
            SvgGroupMember::Leaf { index: 0 },
            SvgGroupMember::Leaf { index: 1 }
        ]
    );
    assert_eq!(
        result.groups[2].members,
        vec![
            SvgGroupMember::Leaf { index: 3 },
            SvgGroupMember::Leaf { index: 4 }
        ]
    );
}
#[test]
fn transform_composition_and_root_conversion_happen_once() {
    let result = parse(r##"<defs><rect id="p" x="1" y="2" width="3" height="4" transform="translate(7 11)"/></defs><g transform="translate(20 30)"><use href="#p" x="5" y="6" transform="scale(2 3)"/></g>"##).unwrap();
    assert_eq!(result.leaves, vec![rectangle(46., 87., 6., 12.)]);
    let result = parse_svg_design(br##"<svg xmlns="http://www.w3.org/2000/svg" width="200mm" height="200mm" viewBox="10 20 100 100" fill="none" stroke="black"><defs><rect id="p" x="11" y="21" width="3" height="4"/></defs><use href="#p" x="5" y="6"/></svg>"##).unwrap();
    assert_eq!(result.leaves, vec![rectangle(12., 14., 6., 8.)]);
}
#[test]
fn visible_targets_render_normally_and_repeated_references_are_not_cycles() {
    let result = parse(
        r##"<rect id="p" width="2" height="3"/><use href="#p" x="10"/><use href="#p" x="20"/>"##,
    )
    .unwrap();
    assert_eq!(
        result.leaves,
        vec![
            rectangle(0., 0., 2., 3.),
            rectangle(10., 0., 2., 3.),
            rectangle(20., 0., 2., 3.)
        ]
    );
}
#[test]
fn namespaces_precedence_and_decode_uri_semantics() {
    for href in [
        r##"href="#café""##,
        r##"l:href="#caf%C3%A9""##,
        r##"href="" l:href="#café""##,
        r##"href="#café" l:href="#absent""##,
    ] {
        assert!(
            parse(&format!(
                r#"<defs><rect id="café" width="2" height="3"/></defs><use {href}/>"#
            ))
            .is_ok(),
            "{href}"
        );
    }
    assert!(
        parse(r##"<defs><rect id="a%2Fb" width="2" height="3"/></defs><use href="#a%2Fb"/>"##)
            .is_ok()
    );
    assert!(
        parse(r##"<defs><rect id="a%20b" width="2" height="3"/></defs><use href="#a%2520b"/>"##)
            .is_ok()
    );
    assert_eq!(
        parse(
            r##"<defs><rect id="p" width="2" height="3"/></defs><use xmlns:l="urn:wrong" l:href="#p"/>"##
        ),
        Err(SvgImportError::Empty)
    );
    for href in [
        "#bad%",
        "#bad%GG",
        "#bad%+A",
        "#%FF",
        "#%C0%AF",
        "#%ED%A0%80",
        "#absent",
        "#",
        "http://example.invalid/a.svg#p",
        "file:///a.svg#p",
        "data:text/plain,x",
        "p",
    ] {
        assert!(
            parse(&format!(r#"<use href="{href}"/>"#)).is_err(),
            "{href}"
        );
    }
}
#[test]
fn unused_definitions_are_not_geometry_and_are_not_validated() {
    for body in [
        r#"<defs><rect width="30" height="40"/></defs>"#,
        r#"<defs><rect width="oops" height="3"/></defs>"#,
        r#"<defs><script/></defs>"#,
        r#"<defs><symbol/></defs>"#,
        r#"<defs><rect width="2" height="3" style="filter:none"/></defs>"#,
        r##"<defs><use href="#missing"/></defs>"##,
    ] {
        let design = parse(&format!(r#"{body}<rect width="2" height="3"/>"#)).unwrap();
        assert_eq!(design.leaves, vec![rectangle(0., 0., 2., 3.)], "{body}");
        assert!(design.warnings.is_empty(), "{body}");
    }
}
#[test]
fn reference_cycles_refuse_but_odd_use_attributes_are_ignored() {
    for body in [
        r##"<use id="p" href="#p"/>"##,
        r##"<g id="p"><use href="#p"/></g>"##,
        r##"<defs><use id="p" href="#q"/><use id="q" href="#p"/></defs><use href="#p"/>"##,
        r##"<defs><use id="a" href="#b"/><use id="b" href="#a"/></defs><rect width="2" height="3"/>"##,
    ] {
        assert_eq!(parse(body).unwrap_err(), SvgImportError::Invalid, "{body}");
    }
    // Duplicate ids resolve to the first; extra attributes and children are ignored.
    for body in [
        r##"<rect id="p" width="2" height="3"/><rect id="p" width="2" height="3"/><use href="#p" x="5"/>"##,
        r##"<defs><rect id="p" width="2" height="3"/></defs><use href="#p" width="2"/>"##,
        r##"<defs><rect id="p" width="2" height="3"/></defs><use href="#p" xml:base="a"/>"##,
        r##"<defs><rect id="p" width="2" height="3"/></defs><use href="#p"><rect width="2" height="3"/></use>"##,
    ] {
        assert!(parse(body).is_ok(), "{body}");
    }
}
#[test]
fn expansion_limits_include_empty_reference_graphs_and_chains() {
    let mut body = String::from(r#"<defs><g id="g0"/>"#);
    // Each level doubles the visits: 2^21 passes the expansion budget.
    for i in 1..21 {
        body.push_str(&format!(
            r##"<g id="g{i}"><use href="#g{}"/><use href="#g{}"/></g>"##,
            i - 1,
            i - 1
        ));
    }
    body.push_str(r##"</defs><rect width="2" height="3"/><use href="#g20"/>"##);
    assert_eq!(parse(&body), Err(SvgImportError::TooLarge));
    let mut body = String::from(r#"<defs><rect id="g0" width="2" height="3"/>"#);
    for i in 1..34 {
        body.push_str(&format!(r##"<use id="g{i}" href="#g{}"/>"##, i - 1));
    }
    body.push_str(r##"</defs><use href="#g33"/>"##);
    assert_eq!(parse(&body), Err(SvgImportError::TooLarge));
    let body = format!(
        r##"<defs><rect id="p" width="2" height="3"/></defs>{}"##,
        r##"<use href="#p"/>"##.repeat(lasercraft::model::MAX_SHAPES + 1)
    );
    assert_eq!(parse(&body), Err(SvgImportError::TooLarge));
}

#[test]
fn target_explicit_paint_overrides_use_and_missing_paint_inherits() {
    assert!(parse(r##"<defs><rect id="p" width="2" height="3" stroke="black"/></defs><use href="#p" stroke="none"/>"##).is_ok());
    assert!(
        parse(
            r##"<defs><rect id="p" width="2" height="3"/></defs><use href="#p" stroke="none"/>"##
        )
        .is_err()
    );
}

#[test]
fn malformed_percent_escape_cannot_alias_a_valid_id() {
    assert!(
        parse(r##"<defs><rect id="a" width="2" height="3"/></defs><use href="#%+a"/>"##).is_err()
    );
}

#[test]
fn container_paint_and_width_values_do_not_change_outlines() {
    for attrs in [
        r#"stroke-width="not-a-number""#,
        r#"stroke-width="-1""#,
        r#"style="stroke-width:1e999""#,
        r#"stroke="url(private)""#,
        r#"fill="not-a-colour""#,
    ] {
        for container in [
            format!(r#"<g {attrs}><rect width="2" height="3"/></g>"#),
            format!(r##"<use href="#p" {attrs}/>"##),
        ] {
            let body = format!(r#"<defs><rect id="p" width="2" height="3"/></defs>{container}"#);
            assert_eq!(parse(&body).unwrap().leaves.len(), 1, "{container}");
        }
    }
}

#[test]
fn container_paint_validation_preserves_valid_descendant_overrides() {
    assert!(parse(r#"<g fill="red" stroke="none"><rect fill="none" stroke="black" width="2" height="3"/></g>"#).is_ok());
    assert!(parse(r##"<defs><rect id="p" fill="none" stroke="black" width="2" height="3"/></defs><use href="#p" fill="red" stroke="none" style="stroke-width:0"/>"##).is_ok());
    assert!(parse(r#"<defs><g fill="red" stroke="none" stroke-width="0"><rect fill="none" stroke="black" width="2" height="3"/></g></defs><rect width="2" height="3"/>"#).is_ok());
}
#[test]
fn symbol_viewbox_maps_to_the_use_viewport() {
    let symbol = |attrs: &str, use_attrs: &str| {
        parse(&format!(
            r##"<defs><symbol id="s" viewBox="0 0 10 10" {attrs}><rect width="10" height="10"/></symbol></defs><use href="#s" x="5" y="5" {use_attrs}/>"##
        ))
        .unwrap()
        .leaves
    };
    assert_eq!(
        symbol("", r#"width="20" height="20""#),
        vec![rectangle(5., 5., 20., 20.)]
    );
    // Without sizes the viewBox size is the viewport; the symbol's own sizes come next.
    assert_eq!(symbol("", ""), vec![rectangle(5., 5., 10., 10.)]);
    assert_eq!(
        symbol(r#"width="30" height="30""#, ""),
        vec![rectangle(5., 5., 30., 30.)]
    );
    // Default xMidYMid meet centres; slice fills; none stretches.
    assert_eq!(
        symbol("", r#"width="40" height="20""#),
        vec![rectangle(15., 5., 20., 20.)]
    );
    assert_eq!(
        symbol(
            r#"preserveAspectRatio="xMaxYMin meet""#,
            r#"width="40" height="20""#
        ),
        vec![rectangle(25., 5., 20., 20.)]
    );
    assert_eq!(
        symbol(
            r#"preserveAspectRatio="xMinYMid slice""#,
            r#"width="40" height="20""#
        ),
        vec![rectangle(5., -5., 40., 40.)]
    );
    assert_eq!(
        symbol(r#"preserveAspectRatio="none""#, r#"width="40" height="20""#),
        vec![rectangle(5., 5., 40., 20.)]
    );
}
