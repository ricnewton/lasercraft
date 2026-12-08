use lasercraft::{
    Controller,
    material_context::VectorOperation,
    session::LiveRequest,
    templates::{Category, Kind, TEMPLATES, Template, find},
};
use serde_json::json;

fn starters() -> impl Iterator<Item = &'static Template> {
    TEMPLATES
        .iter()
        .filter(|t| matches!(t.kind, Kind::Drawing { .. }))
}

/// Imports the design into an empty canvas and returns each path's operation
/// and the design's bounds (left, top, right, bottom).
fn import(svg: &str) -> (Vec<VectorOperation>, (f64, f64, f64, f64)) {
    let mut controller = Controller::default();
    controller
        .import_svg_design(svg.as_bytes())
        .unwrap_or_else(|e| panic!("{e}: {}", &svg[..svg.len().min(300)]));
    let document = controller.document();
    let operations = document
        .shapes
        .iter()
        .map(|shape| {
            document
                .processing_settings
                .iter()
                .find(|binding| binding.shape_id == shape.id())
                .expect("every path has an operation")
                .active_operation
        })
        .collect();
    let mut bounds = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for shape in &document.shapes {
        let (x, y, w, h) = shape.bounds();
        bounds.0 = bounds.0.min(x);
        bounds.1 = bounds.1.min(y);
        bounds.2 = bounds.2.max(x + w);
        bounds.3 = bounds.3.max(y + h);
    }
    (operations, bounds)
}

#[test]
fn every_starter_imports_ready_to_run_and_fits_the_bed() {
    for template in starters() {
        let svg = template.svg(&template.defaults()).unwrap();
        let (operations, (left, top, right, bottom)) = import(&svg);
        assert!(
            operations.contains(&VectorOperation::Cut),
            "{} cuts nothing",
            template.id
        );
        assert!(
            right - left <= 300. && bottom - top <= 300.,
            "{} is larger than the bed",
            template.id
        );
    }
    // Lines score and fills engrave.
    assert!(
        import(&find("placemat").unwrap().svg(&[280., 180., 18.]).unwrap())
            .0
            .contains(&VectorOperation::Score)
    );
    assert!(
        import(&find("clock-face").unwrap().svg(&[250., 8.]).unwrap())
            .0
            .contains(&VectorOperation::Fill)
    );
}

#[test]
fn starters_refuse_values_they_cannot_build() {
    for template in starters() {
        let defaults = template.defaults();
        for (index, param) in template.params().iter().enumerate() {
            // Each option's limits either build a design that fits or are refused.
            for value in [param.min, param.max] {
                let mut values = defaults.clone();
                values[index] = value;
                if let Ok(svg) = template.svg(&values) {
                    let (_, (left, top, right, bottom)) = import(&svg);
                    assert!(
                        right - left <= 300. && bottom - top <= 300.,
                        "{}",
                        template.id
                    );
                }
            }
            for value in [param.min - 1., param.max + 1.] {
                let mut values = defaults.clone();
                values[index] = value;
                assert!(
                    template.svg(&values).is_err(),
                    "{} {}",
                    template.id,
                    param.label
                );
            }
            if param.whole {
                let mut values = defaults.clone();
                values[index] = param.default + 0.5;
                assert!(template.svg(&values).is_err());
            }
        }
    }
    let refused = |id, values: &[f64]| find(id).unwrap().svg(values).unwrap_err();
    assert!(refused("coasters-square", &[50., 30., 1.]).contains("corner radius"));
    assert!(refused("coasters-round", &[140., 9.]).contains("bed"));
    assert!(refused("keychain-round", &[20., 10.]).contains("hole"));
    assert!(refused("drawer-divider", &[80., 50., 3., 10.]).contains("fewer slots"));
}

#[test]
fn the_browser_has_every_category_and_unique_ids() {
    for category in Category::ALL {
        assert!(
            TEMPLATES.iter().any(|t| t.category == category),
            "{category:?}"
        );
    }
    let mut ids: Vec<_> = TEMPLATES.iter().map(|t| t.id).collect();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), TEMPLATES.len());
    assert!(TEMPLATES.len() >= 40);
    // Generators are tiles too, and every tile has a picture.
    for template in TEMPLATES {
        assert!(
            template.preview().contains("data-operation"),
            "{}",
            template.id
        );
        if let Kind::Generator(make) = &template.kind {
            assert!(make().parts((300., 300.)).is_ok(), "{}", template.id);
        }
    }
}

#[test]
fn starters_are_additive_editable_and_undoable() {
    let tags = find("gift-tags").unwrap().svg(&[]).unwrap();
    for template in starters() {
        let mut controller = Controller::default();
        controller.import_svg_design(tags.as_bytes()).unwrap();
        let before = controller.document().clone();
        let svg = template.svg(&template.defaults()).unwrap();
        controller.import_svg_design(svg.as_bytes()).unwrap();
        assert!(
            controller.document().shapes.len() > before.shapes.len(),
            "{}",
            template.id
        );
        controller.undo();
        assert_eq!(controller.document().shapes, before.shapes);
    }
}

#[test]
fn starter_session_transaction_preserves_existing_and_rejects_stale_and_text_drafts() {
    let tags = find("gift-tags").unwrap().svg(&[]).unwrap();
    let placemat = find("placemat").unwrap();
    let placemat = placemat.svg(&placemat.defaults()).unwrap();
    let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
    let handle = handle_owner.client();
    assert!(
        handle
            .action("import_svg_design", json!({"svg":tags}), false)
            .ok
    );
    let before = handle.document();
    let meta = handle.metadata();
    let request = LiveRequest {
        action: "import_svg_design".into(),
        arguments: json!({"svg":placemat}),
        expected_document_id: Some(meta.document_id.clone()),
        expected_revision: Some(meta.revision),
        discard_document_id: None,
    };
    let state = handle.action("vector_state", json!({}), false);
    let epoch = state
        .result
        .as_ref()
        .and_then(|value| value.get("vector_state"))
        .and_then(|value| value.get("selection_epoch"))
        .and_then(|value| value.as_u64())
        .unwrap();
    handle
        .set_text_edit_pending(true, &meta.document_id, meta.revision, epoch)
        .unwrap();
    assert!(!handle.request(request.clone()).ok);
    assert_eq!(handle.document().shapes, before.shapes);
    handle
        .set_text_edit_pending(false, &meta.document_id, meta.revision, epoch)
        .unwrap();
    assert!(handle.request(request.clone()).ok);
    assert!(!handle.request(request).ok);
    assert!(handle.action("undo", json!({}), false).ok);
    assert_eq!(handle.document().shapes, before.shapes);
}
