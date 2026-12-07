use lasercraft::svg_import::{
    MAX_SVG_BYTES, SvgImportError, SvgRectangleCandidate, parse_svg_rectangle,
};

const MM: &[u8] = include_bytes!("../tests/fixtures/specs/draft/fixtures/UI-008/rectangle-mm.svg");
const PX: &[u8] = include_bytes!("../tests/fixtures/specs/draft/fixtures/UI-008/rectangle-px.svg");
const SCALED_MM: &[u8] =
    include_bytes!("../tests/fixtures/specs/draft/fixtures/UI-008/rectangle-scaled-mm.svg");

fn parsed(bytes: &[u8]) -> SvgRectangleCandidate {
    parse_svg_rectangle(bytes).unwrap()
}

fn near(actual: f64, expected: f64) {
    assert!((actual - expected).abs() <= 1e-9, "{actual} != {expected}");
}

#[test]
fn original_fixtures_have_observed_physical_dimensions() {
    let mm = parsed(MM);
    near(mm.width_mm, 40.0);
    near(mm.height_mm, 30.0);
    let px = parsed(PX);
    near(px.width_mm, 40.0 * 25.4 / 72.0);
    near(px.height_mm, 30.0 * 25.4 / 72.0);
    let scaled = parsed(SCALED_MM);
    near(scaled.width_mm, 80.0);
    near(scaled.height_mm, 40.0);
}

#[test]
fn arbitrary_matching_root_sizes_and_attribute_order_use_uniform_scale() {
    let input = br#"<?xml version="1.0"?>
      <!-- harmless comment -->
      <svg viewBox="-20, -10, 120, 60" height="240mm" xmlns="http://www.w3.org/2000/svg" width="480mm">
        <rect stroke-width="0" height="5" stroke="BLACK" width="15" y="-40" fill="none" x="300"></rect>
      </svg>"#;
    let result = parsed(input);
    near(result.width_mm, 60.0);
    near(result.height_mm, 20.0);
    let px = br##"<svg height="120px" width="240px" viewBox="0 0 120 60" xmlns="http://www.w3.org/2000/svg"><rect width="12" height="6" fill="none" stroke="#000"/></svg>"##;
    let result = parsed(px);
    near(result.width_mm, 24.0 * 25.4 / 72.0);
    near(result.height_mm, 12.0 * 25.4 / 72.0);
}

#[test]
fn unsupported_features_are_never_silently_dropped() {
    let root =
        r#"xmlns="http://www.w3.org/2000/svg" width="100mm" height="100mm" viewBox="0 0 100 100""#;
    let rectangle = r##"<rect x="1" y="2" width="10" height="20" fill="none" stroke="#000000"/>"##;
    for body in [
        format!("{rectangle}<circle cx=\"5\" cy=\"5\" r=\"1\"/>"),
        format!("<g>{rectangle}</g>"),
        format!("{rectangle}<rect width=\"1\" height=\"1\" fill=\"none\" stroke=\"black\"/>"),
        rectangle.replace("<rect ", "<rect transform=\"translate(1)\" "),
        rectangle.replace("<rect ", "<rect rx=\"1\" "),
        rectangle.replace("fill=\"none\"", "fill=\"red\""),
        rectangle.replace("stroke=\"#000000\"", "stroke=\"url(#paint)\""),
        rectangle.replace("<rect ", "<rect style=\"fill:none\" "),
    ] {
        let svg = format!("<svg {root}>{body}</svg>");
        assert_eq!(
            parse_svg_rectangle(svg.as_bytes()),
            Err(SvgImportError::Unsupported)
        );
    }
    for outside in [
        format!("<!DOCTYPE svg [<!ENTITY x 'bad'>]><svg {root}>{rectangle}</svg>"),
        format!("<svg {root}>{rectangle}<?run bad?></svg>"),
        format!("<svg {root}>{rectangle}<![CDATA[bad]]></svg>"),
    ] {
        assert_eq!(
            parse_svg_rectangle(outside.as_bytes()),
            Err(SvgImportError::Unsupported)
        );
    }
}

#[test]
fn root_units_convert_separately_and_aspect_ratios_fit_uniformly() {
    let base = r##"<svg xmlns="http://www.w3.org/2000/svg" width="100mm" height="100mm" viewBox="0 0 100 100"><rect width="40" height="30" fill="none" stroke="#000000"/></svg>"##;
    for (changed, width) in [
        (base.replace("width=\"100mm\"", "width=\"100cm\""), 40.0),
        (base.replace("width=\"100mm\"", "width=\"72\""), 10.16),
        (base.replace("height=\"100mm\"", "height=\"72px\""), 10.16),
        (
            base.replace("viewBox=\"0 0 100 100\"", "viewBox=\"0 0 100 50\""),
            40.0,
        ),
    ] {
        near(parsed(changed.as_bytes()).width_mm, width);
    }
    let foreign = base.replace(
        "xmlns=\"http://www.w3.org/2000/svg\"",
        "xmlns=\"urn:other\"",
    );
    assert_eq!(
        parse_svg_rectangle(foreign.as_bytes()),
        Err(SvgImportError::Unsupported)
    );
}

#[test]
fn malformed_nonfinite_duplicate_and_oversize_inputs_return_no_candidate() {
    let base = r##"<svg xmlns="http://www.w3.org/2000/svg" width="100mm" height="100mm" viewBox="0 0 100 100"><rect width="40" height="30" fill="none" stroke="#000000"/></svg>"##;
    for changed in [
        base.replace("width=\"40\"", "width=\"NaN\""),
        base.replace("height=\"30\"", "height=\"0\""),
        base.replace("viewBox=\"0 0 100 100\"", "viewBox=\"0 0 100 0\""),
        base.replace("viewBox=\"0 0 100 100\"", "viewBox=\"0,,0 100 100\""),
        base.replace("width=\"40\"", "width=\"40\" width=\"41\""),
        base.replace("</svg>", ""),
        format!("{base}<svg/>"),
    ] {
        assert_eq!(
            parse_svg_rectangle(changed.as_bytes()),
            Err(SvgImportError::Invalid)
        );
    }
    assert_eq!(
        parse_svg_rectangle(&[0xff, 0xfe]),
        Err(SvgImportError::Invalid)
    );
    assert_eq!(
        parse_svg_rectangle(&vec![b' '; MAX_SVG_BYTES + 1]),
        Err(SvgImportError::TooLarge)
    );
}

#[test]
fn arithmetic_edges_and_near_matching_aspect_are_bounded() {
    let root = |width: &str, height: &str, box_width: &str, box_height: &str, rect_width: &str| {
        format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="{width}mm" height="{height}mm" viewBox="0 0 {box_width} {box_height}"><rect width="{rect_width}" height="1" fill="none" stroke="#000"/></svg>"##
        )
    };
    // A viewBox whose aspect differs from the viewport scales uniformly to fit.
    for input in [
        root("100.00000005", "100", "100", "100", "10"),
        root("100.00001", "100", "100", "100", "10"),
        root("100", "100", "100", "99.99999", "10"),
        root("200", "100", "100", "100", "10"),
    ] {
        near(parsed(input.as_bytes()).width_mm, 10.0);
    }
    for input in [
        root("1e308", "1e308", "1e-308", "1e-308", "1"),
        root("2", "2", "1", "1", "1e308"),
        root("1e-308", "1e-308", "1e308", "1e308", "1"),
    ] {
        assert_eq!(
            parse_svg_rectangle(input.as_bytes()),
            Err(SvgImportError::Invalid)
        );
    }
}

#[test]
fn declaration_and_diagnostics_do_not_expose_source_text() {
    let valid = br##"<?xml version="1.0" encoding="UTF-8"?><svg xmlns="http://www.w3.org/2000/svg" width="100mm" height="100mm" viewBox="0 0 100 100"><rect width="10" height="10" fill="none" stroke="black"/></svg>"##;
    near(parsed(valid).width_mm, 10.0);
    let unsupported = std::str::from_utf8(valid)
        .unwrap()
        .replace("UTF-8", "ISO-8859-1");
    assert_eq!(
        parse_svg_rectangle(unsupported.as_bytes()),
        Err(SvgImportError::Unsupported)
    );
    let duplicate = std::str::from_utf8(valid).unwrap().replace(
        "encoding=\"UTF-8\"",
        "encoding=\"UTF-8\" encoding=\"UTF-8\"",
    );
    assert_eq!(
        parse_svg_rectangle(duplicate.as_bytes()),
        Err(SvgImportError::Invalid)
    );
    let declaration_after_comment =
        format!("<!-- leading -->{}", std::str::from_utf8(valid).unwrap());
    assert_eq!(
        parse_svg_rectangle(declaration_after_comment.as_bytes()),
        Err(SvgImportError::Invalid)
    );
    let canary = "svg-private-canary-88721";
    let bad = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="100mm" height="100mm" viewBox="0 0 100 100"><rect width="10" height="10" fill="none" stroke="{canary}"/></svg>"##
    );
    let error = parse_svg_rectangle(bad.as_bytes()).unwrap_err();
    assert_eq!(error, SvgImportError::Unsupported);
    assert!(!format!("{error:?} {error}").contains(canary));
}

#[test]
fn malformed_comments_and_disallowed_xml_characters_reject_entire_input() {
    let base = std::str::from_utf8(MM).unwrap();
    for input in [
        format!("<!-- invalid -- inside -->{base}"),
        format!("<!-- \u{0} -->{base}"),
        format!("{base}\u{1}"),
    ] {
        assert_eq!(
            parse_svg_rectangle(input.as_bytes()),
            Err(SvgImportError::Invalid)
        );
    }
}
