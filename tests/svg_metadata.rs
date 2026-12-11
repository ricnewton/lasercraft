use lasercraft::{
    Controller,
    svg_import::{SvgImportError, SvgUnitProfile, parse_svg_design, parse_svg_design_with_profile},
};

const EDITOR: &[u8] = include_bytes!("svg_ordinary_fixtures/editor-metadata.svg");
const SVG: &str = "http://www.w3.org/2000/svg";

fn wrap(body: &str) -> String {
    format!(
        r#"<svg xmlns="{SVG}" width="100mm" height="100mm" viewBox="0 0 100 100" fill="none" stroke="black">{body}</svg>"#
    )
}

#[test]
fn editor_fixture_preserves_stripped_geometry_in_both_profiles() {
    let stripped = wrap(
        r#"<g transform="translate(5 0)"><rect x="10" y="10" width="20" height="10"/><path d="M40 20 Q45 25 50 20 M60 20 L70 20"/></g>"#,
    );
    for profile in [SvgUnitProfile::Studio72, SvgUnitProfile::Svg96] {
        let mut editor = parse_svg_design_with_profile(EDITOR, profile).unwrap();
        // The Inkscape layer keeps its label as the group's name.
        assert_eq!(editor.groups[1].name.take().as_deref(), Some("Layer 1"));
        assert_eq!(
            Ok(editor),
            parse_svg_design_with_profile(stripped.as_bytes(), profile)
        );
    }
    let renamed = String::from_utf8(EDITOR.to_vec())
        .unwrap()
        .replace("svg:", "s:")
        .replace("xmlns:svg", "xmlns:s")
        .replace("inkscape:", "i:")
        .replace("xmlns:inkscape", "xmlns:i");
    assert_eq!(
        parse_svg_design(EDITOR),
        parse_svg_design(renamed.as_bytes())
    );
}

#[test]
fn namespace_scopes_and_foreign_data_do_not_hide_visible_shapes() {
    let baseline = wrap(r#"<rect width="10" height="10"/>"#);
    let scoped = wrap(&format!(
        r#"<g xmlns="" xmlns:s="{SVG}"><s:rect width="10" height="10"/></g>"#
    ));
    // Content inside a foreign-namespace element is editor data and is skipped.
    assert_eq!(
        parse_svg_design(scoped.as_bytes()),
        Err(SvgImportError::Empty)
    );
    let restored = wrap(
        r#"<ink:namedview xmlns:ink="http://www.inkscape.org/namespaces/inkscape" xmlns=""><rect/></ink:namedview><rect width="10" height="10"/>"#,
    );
    assert_eq!(
        parse_svg_design(restored.as_bytes()),
        parse_svg_design(baseline.as_bytes())
    );
    let scoped_group = wrap(&format!(
        r#"<g xmlns:s="{SVG}"><s:rect width="10" height="10"/></g>"#
    ));
    assert_eq!(
        parse_svg_design(scoped_group.as_bytes()),
        parse_svg_design(baseline.as_bytes())
    );
    let foreign = wrap(
        r#"<rect width="10" height="10"/><f:rect xmlns:f="urn:foreign" width="20" height="20"/>"#,
    );
    // Foreign-namespace elements are editor data and are skipped silently.
    assert_eq!(
        parse_svg_design(foreign.as_bytes()),
        parse_svg_design(baseline.as_bytes())
    );
    let rebound_editor_name = wrap(&format!(r#"<ink:namedview xmlns:ink="{SVG}"/>"#));
    assert_eq!(
        parse_svg_design(rebound_editor_name.as_bytes()),
        Err(SvgImportError::Empty)
    );
    let rebound = wrap(&format!(r#"<ink:circle xmlns:ink="{SVG}" r="10"/>"#));
    assert_eq!(
        parse_svg_design(rebound.as_bytes()),
        parse_svg_design(wrap(r#"<circle r="10"/>"#).as_bytes())
    );
    let foreign_circle = wrap(r#"<ink:circle xmlns:ink="urn:foreign" r="10"/>"#);
    assert_eq!(
        parse_svg_design(foreign_circle.as_bytes()),
        Err(SvgImportError::Empty)
    );
    let unknown = wrap(r#"<rect width="10" height="10" z:label="x"/>"#);
    assert_eq!(
        parse_svg_design(unknown.as_bytes()),
        Err(SvgImportError::Invalid)
    );
    let foreign_attr = wrap(r#"<rect width="10" height="10" x:label="x" xmlns:x="urn:other"/>"#);
    assert_eq!(
        parse_svg_design(foreign_attr.as_bytes()),
        parse_svg_design(baseline.as_bytes())
    );
}

#[test]
fn skipped_xml_is_bounded_and_checked() {
    let base = r#"<rect width="10" height="10"/>"#;
    let cases = [
        (
            format!(r#"<metadata><a xmlns="urn:rdf"><b></a></metadata>{base}"#),
            SvgImportError::Invalid,
        ),
        (
            format!(r#"<metadata><x:thing/></metadata>{base}"#),
            SvgImportError::Invalid,
        ),
        (
            format!(r#"<metadata><1bad/></metadata>{base}"#),
            SvgImportError::Invalid,
        ),
        (
            format!(r#"<metadata><a x="<"/></metadata>{base}"#),
            SvgImportError::Invalid,
        ),
        (
            format!(r#"<metadata>bad ]]></metadata>{base}"#),
            SvgImportError::Invalid,
        ),
        (
            format!(r#"<metadata><a 1bad="x"/></metadata>{base}"#),
            SvgImportError::Invalid,
        ),
        (
            format!(r#"<metadata>&unknown;</metadata>{base}"#),
            SvgImportError::Unsupported,
        ),
        (
            format!(r#"<metadata>&#x1;</metadata>{base}"#),
            SvgImportError::Invalid,
        ),
        (
            format!(r#"<metadata>&#x110000;</metadata>{base}"#),
            SvgImportError::Invalid,
        ),
    ];
    // Definitions and attributes without cut geometry are ignored.
    for body in [
        r#"<rect width="10" height="10"/><filter id="f"/>"#,
        r#"<rect width="10" height="10" xml:base="https://example.com/"/>"#,
        r#"<rect width="10" height="10" bogus="yes"/>"#,
    ] {
        assert_eq!(
            parse_svg_design(wrap(body).as_bytes())
                .unwrap()
                .leaves
                .len(),
            1,
            "{body}"
        );
    }
    for (body, expected) in cases {
        assert_eq!(
            parse_svg_design(wrap(&body).as_bytes()),
            Err(expected),
            "{body}"
        );
    }
    assert_eq!(
        parse_svg_design(
            wrap(&format!(
                r#"<defs><rect width="5" height="5"/></defs>{base}"#
            ))
            .as_bytes()
        ),
        parse_svg_design(wrap(base).as_bytes())
    );
    let accepted = wrap(&format!(
        "<desc>&amp; &lt; &gt; &apos; &quot; &#65; &#x41;</desc><defs id=\"empty\"></defs>{base}"
    ));
    assert!(parse_svg_design(accepted.as_bytes()).is_ok());
    let unicode = wrap(&format!(
        r#"<metadata xmlns:é="urn:editor"><é:élément é:étiquette="Ω">文字</é:élément></metadata>{base}"#
    ));
    assert!(parse_svg_design(unicode.as_bytes()).is_ok());
    let deep = format!("{}{}{}", "<x>".repeat(64), "</x>".repeat(64), base);
    assert_eq!(
        parse_svg_design(wrap(&format!("<metadata>{deep}</metadata>")).as_bytes()),
        Err(SvgImportError::TooLarge)
    );
    let many = format!("<metadata>{}</metadata>{base}", "<x/>".repeat(1 << 20));
    assert_eq!(
        parse_svg_design(wrap(&many).as_bytes()),
        Err(SvgImportError::TooLarge)
    );
}

#[test]
fn late_rejection_preserves_controller_state_and_next_id() {
    let mut controller = Controller::new();
    let baseline = wrap(r#"<rect width="10" height="10"/>"#);
    let first = controller.import_svg_design(baseline.as_bytes()).unwrap();
    let before = (
        controller.json().unwrap(),
        controller.vector_state(),
        controller.can_undo(),
        controller.can_redo(),
    );
    let invalid =
        wrap(r#"<rect width="10" height="10"/><metadata><x/></metadata><g transform="late("/>"#);
    assert!(controller.import_svg_design(invalid.as_bytes()).is_err());
    assert_eq!(
        before,
        (
            controller.json().unwrap(),
            controller.vector_state(),
            controller.can_undo(),
            controller.can_redo()
        )
    );
    let next = controller.import_svg_design(baseline.as_bytes()).unwrap();
    assert_eq!(first.shape_ids[0] + 1, next.shape_ids[0]);
}
