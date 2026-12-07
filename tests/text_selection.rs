use lasercraft::{
    Controller,
    composition::SelectionTarget,
    controller::{MarqueeArea, marquee_targets},
    model::Point,
    text::{FontRegistry, TextPlacement, TextSpec},
};

#[test]
fn marquee_distinguishes_letter_ink_from_its_counter() {
    let fonts = FontRegistry::bundled();
    let spec = TextSpec::new("O", fonts.list()[0].clone(), 72.0);
    let mut controller = Controller::with_fonts(fonts);
    let id = controller
        .add_text(
            spec,
            TextPlacement::Centered {
                center_x_mm: 100.0,
                baseline_y_mm: 80.0,
            },
        )
        .unwrap();
    let document = controller.document();
    let (x, y, w, h) = document.shapes[0].bounds();
    let area = |cx: f64, cy: f64| MarqueeArea {
        min: Point {
            x: cx - 0.05,
            y: cy - 0.05,
        },
        max: Point {
            x: cx + 0.05,
            y: cy + 0.05,
        },
    };
    // The center of the reference O is a counter, not selectable filled ink.
    assert!(
        marquee_targets(document, area(x + w / 2.0, y + h / 2.0), true)
            .unwrap()
            .is_empty()
    );
    // A tiny marquee fully inside the left stem must hit even without crossing an edge.
    assert_eq!(
        marquee_targets(document, area(x + w * 0.05, y + h / 2.0), true).unwrap(),
        vec![SelectionTarget::Shape { id }]
    );
}
