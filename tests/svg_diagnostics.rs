use lasercraft::{
    Controller,
    svg_import::{SvgImportError as K, parse_svg_design},
};

const ROOT: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="100mm" height="100mm" viewBox="0 0 100 100" fill="none" stroke="black">"#;
fn doc(body: &str) -> String {
    format!("{ROOT}{body}</svg>")
}
const KEEP: &str = r#"<rect width="2" height="2"/>"#;

#[test]
fn skipped_content_is_reported_as_fixed_plain_notes() {
    let input = doc(&format!(
        "{KEEP}<text>private text</text><text>more</text><filter/><defs><filter/></defs>\
         <rect width=\"2\" height=\"2\" filter=\"url(secret)\"/><path style=\"opacity: .5\" d=\"M0 0 L1 1\"/>"
    ));
    let design = parse_svg_design(input.as_bytes()).unwrap();
    assert_eq!(design.leaves.len(), 3);
    assert_eq!(
        design.warnings.messages(),
        vec![
            "Filter effects such as blur or shadow were ignored",
            "Text was skipped; convert text to paths before importing (2)",
        ]
    );
}

#[test]
fn notes_never_echo_private_svg_content() {
    let samples = [
        doc(&format!(
            "{KEEP}<unknown-private-7 id=\"id-private-7\" href=\"https://private.invalid/a\"/>"
        )),
        doc(&format!(
            "{KEEP}<path style=\"private-prop-7: /private/file-7\" d=\"M0 0 L1 1\"/>"
        )),
        doc(&format!(
            "{KEEP}<path private-attr-7=\"id-private-7\" d=\"private\"/>"
        )),
        doc(&format!("{KEEP}<text>private-text-7</text>")),
        doc(&format!("{KEEP}<use href=\"#private-7\"/>")),
    ];
    for input in samples {
        let design = parse_svg_design(input.as_bytes()).unwrap();
        let output = format!("{:?}", design.warnings.messages());
        assert!(!output.contains("private"), "{output}");
    }
    let malformed = b"<svg xmlns=\"http://www.w3.org/2000/svg\">\x01";
    assert_eq!(parse_svg_design(malformed), Err(K::Invalid));
    assert_eq!(
        parse_svg_design(&vec![b' '; lasercraft::svg_import::MAX_SVG_BYTES + 1]),
        Err(K::TooLarge)
    );
}

#[test]
fn structural_failures_still_refuse_the_file() {
    // A malformed group transform, foreign root and entity references refuse the file;
    // a malformed leaf only skips that shape.
    assert_eq!(
        parse_svg_design(
            doc("<g transform=\"bad(\"><rect width=\"2\" height=\"2\"/></g>").as_bytes()
        ),
        Err(K::Invalid)
    );
    assert_eq!(
        parse_svg_design(b"<x:svg xmlns:x=\"urn:private\"><x:rect/></x:svg>"),
        Err(K::Unsupported)
    );
    let skipped =
        parse_svg_design(doc(&format!("{KEEP}<circle transform=\"bad(\"/>")).as_bytes()).unwrap();
    assert_eq!(
        skipped.warnings.messages(),
        vec!["Some damaged or unreadable shapes were skipped"]
    );
    let metadata = doc("<metadata><circle/></metadata><rect width=\"2\" height=\"2\"/>");
    assert!(
        parse_svg_design(metadata.as_bytes())
            .unwrap()
            .warnings
            .is_empty()
    );
}

#[test]
fn failed_import_preserves_document_selection_and_history() {
    let mut c = Controller::default();
    c.import_svg_design(doc(KEEP).as_bytes()).unwrap();
    let before = c.json().unwrap();
    let selection = c.vector_state();
    let failed = doc("<text>only text</text>");
    let error = c.import_svg_design(failed.as_bytes()).unwrap_err();
    assert_eq!(
        error.to_string(),
        "The file has no shapes that can be imported"
    );
    assert_eq!(c.json().unwrap(), before);
    assert_eq!(c.vector_state(), selection);
    assert!(c.undo());
    assert_eq!(c.document().shapes.len(), 0);
}

#[test]
fn import_result_carries_warnings() {
    let mut c = Controller::default();
    let result = c
        .import_svg_design(doc(&format!("{KEEP}<image href=\"a.png\"/>")).as_bytes())
        .unwrap();
    assert_eq!(
        result.warnings,
        vec!["Images were skipped; import them with Import image"]
    );
    let json = serde_json::to_value(&result).unwrap();
    assert_eq!(json["warnings"][0], result.warnings[0]);
    let clean = c.import_svg_design(doc(KEEP).as_bytes()).unwrap();
    assert!(
        serde_json::to_value(&clean)
            .unwrap()
            .get("warnings")
            .is_none()
    );
}
