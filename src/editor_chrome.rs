//! Independent editor artwork and presentation geometry. No document mutations.
use crate::theme::palette;
use gpui_kit::*;

#[derive(Clone, Copy)]
pub enum Icon {
    Search,
    Filter,
    Help,
    Close,
    List,
    Check,
    Path,
    Play,
    Pause,
    Fit,
    ZoomIn,
    ZoomOut,
    ChevronRight,
    ChevronLeft,
    Lock,
    Unlock,
    Select,
    Save,
    Import,
    Text,
    Rectangle,
    Circle,
    Polygon,
    Star,
    Line,
    Scissors,
    Shapes,
    Grid,
    Qr,
    Undo,
    Redo,
    Pan,
    Plus,
    Minus,
    Arrange,
    Align,
    Reflect,
    Chevron,
    Settings,
    Gear,
    Measure,
    ArrowUp,
    ArrowDown,
    ArrowLeft,
    ArrowRight,
    Home,
    Grip,
    PopOut,
    MoveHead,
}

/// A consistent 20-unit line icon. Paths are independently authored here.
pub fn icon(kind: Icon, color: u32) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let lines: &[&[(f32, f32)]] = match kind {
                Icon::Gear => &[
                    &[
                        (8., 2.),
                        (12., 2.),
                        (12.5, 4.),
                        (14., 5.),
                        (16., 4.5),
                        (18., 8.),
                        (16.5, 9.5),
                        (16.5, 11.),
                        (18., 12.),
                        (16., 15.5),
                        (14., 15.),
                        (12.5, 16.),
                        (12., 18.),
                        (8., 18.),
                        (7.5, 16.),
                        (6., 15.),
                        (4., 15.5),
                        (2., 12.),
                        (3.5, 11.),
                        (3.5, 9.5),
                        (2., 8.),
                        (4., 4.5),
                        (6., 5.),
                        (7.5, 4.),
                        (8., 2.),
                    ],
                    &[
                        (10., 7.),
                        (12.1, 7.9),
                        (13., 10.),
                        (12.1, 12.1),
                        (10., 13.),
                        (7.9, 12.1),
                        (7., 10.),
                        (7.9, 7.9),
                        (10., 7.),
                    ],
                ],
                Icon::Search => &[
                    &[(12., 12.), (18., 18.)],
                    &[
                        (13., 8.),
                        (12., 4.),
                        (8., 2.),
                        (4., 4.),
                        (2., 8.),
                        (4., 12.),
                        (8., 14.),
                        (12., 12.),
                        (13., 8.),
                    ],
                ],
                Icon::Filter => &[&[
                    (2., 3.),
                    (18., 3.),
                    (12., 10.),
                    (12., 17.),
                    (8., 15.),
                    (8., 10.),
                    (2., 3.),
                ]],
                Icon::Help => &[
                    &[
                        (10., 1.),
                        (16., 4.),
                        (19., 10.),
                        (16., 16.),
                        (10., 19.),
                        (4., 16.),
                        (1., 10.),
                        (4., 4.),
                        (10., 1.),
                    ],
                    &[
                        (7., 7.),
                        (8., 5.),
                        (12., 5.),
                        (13., 7.),
                        (10., 10.),
                        (10., 12.),
                    ],
                    &[(10., 14.), (10., 15.)],
                ],
                Icon::Close => &[&[(5., 5.), (15., 15.)], &[(15., 5.), (5., 15.)]],
                Icon::ArrowUp => &[&[(5., 12.5), (10., 7.5), (15., 12.5)]],
                Icon::ArrowDown => &[&[(5., 7.5), (10., 12.5), (15., 7.5)]],
                Icon::ArrowLeft => &[&[(12.5, 5.), (7.5, 10.), (12.5, 15.)]],
                Icon::ArrowRight => &[&[(7.5, 5.), (12.5, 10.), (7.5, 15.)]],
                Icon::Home => &[
                    &[(3.5, 10.), (10., 4.), (16.5, 10.)],
                    &[(5.5, 8.5), (5.5, 16.), (14.5, 16.), (14.5, 8.5)],
                    &[(8.5, 16.), (8.5, 12.), (11.5, 12.), (11.5, 16.)],
                ],
                Icon::MoveHead => &[
                    &[(10., 3.), (10., 17.)],
                    &[(3., 10.), (17., 10.)],
                    &[(8., 5.), (10., 3.), (12., 5.)],
                    &[(8., 15.), (10., 17.), (12., 15.)],
                    &[(5., 8.), (3., 10.), (5., 12.)],
                    &[(15., 8.), (17., 10.), (15., 12.)],
                ],
                Icon::PopOut => &[
                    &[(11., 4.), (16., 4.), (16., 9.)],
                    &[(16., 4.), (9.5, 10.5)],
                    &[(8.5, 5.), (4., 5.), (4., 16.), (15., 16.), (15., 11.5)],
                ],
                Icon::Grip => &[
                    &[(7.5, 6.), (7.5, 7.)],
                    &[(12.5, 6.), (12.5, 7.)],
                    &[(7.5, 10.), (7.5, 11.)],
                    &[(12.5, 10.), (12.5, 11.)],
                    &[(7.5, 14.), (7.5, 15.)],
                    &[(12.5, 14.), (12.5, 15.)],
                ],
                Icon::List => &[
                    &[(3., 5.), (5., 5.)],
                    &[(8., 5.), (17., 5.)],
                    &[(3., 10.), (5., 10.)],
                    &[(8., 10.), (17., 10.)],
                    &[(3., 15.), (5., 15.)],
                    &[(8., 15.), (17., 15.)],
                ],
                Icon::Check => &[&[(4., 10.), (8., 14.), (17., 5.)]],
                Icon::Lock => &[
                    &[(5., 9.), (15., 9.), (15., 18.), (5., 18.), (5., 9.)],
                    &[
                        (7., 9.),
                        (7., 5.),
                        (9., 3.),
                        (11., 3.),
                        (13., 5.),
                        (13., 9.),
                    ],
                ],
                Icon::Unlock => &[
                    &[(5., 9.), (15., 9.), (15., 18.), (5., 18.), (5., 9.)],
                    &[(13., 9.), (13., 5.), (11., 3.), (9., 3.), (7., 5.)],
                ],
                Icon::Path => &[
                    &[(2., 6.), (8., 6.)],
                    &[(5., 3.), (5., 9.)],
                    &[(8., 11.), (11., 16.), (17., 5.)],
                ],
                Icon::Play => &[&[(5., 3.), (16., 10.), (5., 17.), (5., 3.)]],
                Icon::Pause => &[&[(6., 4.), (6., 16.)], &[(14., 4.), (14., 16.)]],
                Icon::Fit => &[
                    &[(3., 5.), (17., 5.), (17., 15.), (3., 15.), (3., 5.)],
                    &[(6., 8.), (6., 12.)],
                    &[(10., 7.), (10., 13.)],
                    &[(14., 8.), (14., 12.)],
                ],
                Icon::ChevronLeft => &[&[(12., 5.), (7., 10.), (12., 15.)]],
                Icon::ChevronRight => &[&[(7., 5.), (12., 10.), (7., 15.)]],
                Icon::ZoomIn | Icon::ZoomOut => &[
                    &[
                        (8., 3.),
                        (11.5, 4.5),
                        (13., 8.),
                        (11.5, 11.5),
                        (8., 13.),
                        (4.5, 11.5),
                        (3., 8.),
                        (4.5, 4.5),
                        (8., 3.),
                    ],
                    &[(12., 12.), (17., 17.)],
                    &[(5., 8.), (11., 8.)],
                    if matches!(kind, Icon::ZoomIn) {
                        &[(8., 5.), (8., 11.)]
                    } else {
                        &[]
                    },
                ],
                Icon::Select => &[&[
                    (4., 2.),
                    (4., 17.),
                    (8., 13.),
                    (11., 19.),
                    (14., 17.),
                    (11., 12.),
                    (17., 11.),
                    (4., 2.),
                ]],
                Icon::Save => &[
                    &[
                        (3., 3.),
                        (14., 3.),
                        (17., 6.),
                        (17., 17.),
                        (3., 17.),
                        (3., 3.),
                    ],
                    &[(6., 3.), (6., 8.), (13., 8.), (13., 3.)],
                    &[(6., 17.), (6., 12.), (14., 12.), (14., 17.)],
                ],
                Icon::Import => &[
                    &[(3., 11.), (3., 17.), (17., 17.), (17., 11.)],
                    &[(10., 14.), (10., 3.)],
                    &[(6., 7.), (10., 3.), (14., 7.)],
                ],
                Icon::Text => &[
                    &[(3., 5.), (3., 3.), (17., 3.), (17., 5.)],
                    &[(10., 3.), (10., 17.)],
                    &[(7., 17.), (13., 17.)],
                ],
                Icon::Rectangle => &[&[(3., 3.), (17., 3.), (17., 17.), (3., 17.), (3., 3.)]],
                Icon::Circle => &[&[
                    (10., 2.),
                    (15.7, 4.3),
                    (18., 10.),
                    (15.7, 15.7),
                    (10., 18.),
                    (4.3, 15.7),
                    (2., 10.),
                    (4.3, 4.3),
                    (10., 2.),
                ]],
                Icon::Polygon => &[&[(10., 2.), (18., 17.), (2., 17.), (10., 2.)]],
                Icon::Star => &[&[
                    (10., 2.),
                    (12.4, 7.2),
                    (18., 8.),
                    (14., 12.),
                    (15., 18.),
                    (10., 15.),
                    (5., 18.),
                    (6., 12.),
                    (2., 8.),
                    (7.6, 7.2),
                    (10., 2.),
                ]],
                Icon::Line => &[&[(3., 17.), (17., 3.)]],
                Icon::Measure => &[
                    &[(2., 14.), (14., 2.), (18., 6.), (6., 18.), (2., 14.)],
                    &[(5., 11.), (7., 13.)],
                    &[(8., 8.), (11., 11.)],
                    &[(11., 5.), (13., 7.)],
                ],
                Icon::Scissors => &[
                    &[(4., 3.), (14., 14.)],
                    &[(16., 3.), (6., 14.)],
                    &[
                        (6., 14.),
                        (3., 15.),
                        (3., 18.),
                        (6., 18.),
                        (7., 15.),
                        (6., 14.),
                    ],
                    &[
                        (14., 14.),
                        (17., 15.),
                        (17., 18.),
                        (14., 18.),
                        (13., 15.),
                        (14., 14.),
                    ],
                ],
                Icon::Shapes => &[
                    &[(3., 3.), (12., 3.), (12., 12.), (3., 12.), (3., 3.)],
                    &[(8., 12.), (8., 17.), (17., 17.), (17., 8.), (12., 8.)],
                ],
                Icon::Grid => &[
                    &[(3., 3.), (17., 3.), (17., 17.), (3., 17.), (3., 3.)],
                    &[(3., 10.), (17., 10.)],
                    &[(10., 3.), (10., 17.)],
                ],
                Icon::Qr => &[
                    &[(3., 3.), (8., 3.), (8., 8.), (3., 8.), (3., 3.)],
                    &[(12., 3.), (17., 3.), (17., 8.), (12., 8.), (12., 3.)],
                    &[(3., 12.), (8., 12.), (8., 17.), (3., 17.), (3., 12.)],
                    &[(12., 12.), (17., 12.), (17., 17.)],
                ],
                Icon::Undo => &[
                    &[(7., 4.), (3., 8.), (7., 12.)],
                    &[(3., 8.), (12., 8.), (16., 11.), (16., 16.)],
                ],
                Icon::Redo => &[
                    &[(13., 4.), (17., 8.), (13., 12.)],
                    &[(17., 8.), (8., 8.), (4., 11.), (4., 16.)],
                ],
                Icon::Pan => &[&[
                    (6., 10.),
                    (6., 5.),
                    (8., 5.),
                    (8., 9.),
                    (8., 3.),
                    (10., 3.),
                    (10., 9.),
                    (10., 4.),
                    (12., 4.),
                    (12., 9.),
                    (12., 6.),
                    (14., 6.),
                    (14., 13.),
                    (12., 17.),
                    (7., 17.),
                    (3., 12.),
                    (3., 10.),
                    (6., 12.),
                ]],
                Icon::Plus => &[&[(3., 10.), (17., 10.)], &[(10., 3.), (10., 17.)]],
                Icon::Minus => &[&[(3., 10.), (17., 10.)]],
                Icon::Arrange => &[
                    &[(3., 4.), (13., 4.), (13., 11.), (3., 11.), (3., 4.)],
                    &[(7., 11.), (7., 16.), (17., 16.), (17., 9.), (13., 9.)],
                ],
                Icon::Align => &[
                    &[(3., 2.), (3., 18.)],
                    &[(6., 5.), (17., 5.)],
                    &[(6., 10.), (13., 10.)],
                    &[(6., 15.), (17., 15.)],
                ],
                Icon::Reflect => &[
                    &[(10., 2.), (10., 18.)],
                    &[(7., 5.), (3., 10.), (7., 15.), (7., 5.)],
                    &[(13., 5.), (17., 10.), (13., 15.), (13., 5.)],
                ],
                Icon::Chevron => &[&[(6., 8.), (10., 12.), (14., 8.)]],
                Icon::Settings => &[
                    &[(3., 5.), (17., 5.)],
                    &[(3., 10.), (17., 10.)],
                    &[(3., 15.), (17., 15.)],
                    &[(7., 3.), (7., 7.)],
                    &[(13., 8.), (13., 12.)],
                    &[(8., 13.), (8., 17.)],
                ],
            };
            let mut path = PathBuilder::stroke(px(1.55));
            for line in lines {
                for (index, &(x, y)) in line.iter().enumerate() {
                    let position = point(bounds.origin.x + px(x), bounds.origin.y + px(y));
                    if index == 0 {
                        path.move_to(position);
                    } else {
                        path.line_to(position);
                    }
                }
            }
            if let Ok(path) = path.build() {
                window.paint_path(path, rgb(color));
            }
        },
    )
    .w(px(20.))
    .h(px(20.))
    .flex_shrink_0()
}

pub fn icon_button(kind: Icon, color: u32) -> Div {
    div()
        .w(px(32.))
        .h(px(32.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(5.))
        .child(icon(kind, color))
}

pub fn separator() -> Div {
    div()
        .w(px(1.))
        .h(px(32.))
        .mx(px(7.))
        .bg(rgb(palette().raised))
        .flex_shrink_0()
}

/// Visible major ticks in document units, projected using the artwork camera.
pub fn ruler_ticks(scale: f32, origin: f32, length: f32, units_per_mm: f32) -> Vec<(f32, f32)> {
    if !scale.is_finite() || scale <= 0. || !origin.is_finite() || length <= 0. {
        return vec![];
    }
    let pixels_per_unit = scale / units_per_mm;
    let mut step = 1.;
    for candidate in [
        0.1, 0.2, 0.5, 1., 2., 5., 10., 20., 50., 100., 200., 500., 1000.,
    ] {
        step = candidate;
        if candidate * pixels_per_unit >= 55. {
            break;
        }
    }
    let start = ((-origin / pixels_per_unit) / step).floor() as i32;
    let count = (length / (step * pixels_per_unit)).ceil() as i32 + 2;
    (start..start + count.min(256))
        .filter_map(|i| {
            let value = i as f32 * step;
            let position = origin + value * pixels_per_unit;
            (position >= 0. && position <= length).then_some((position, value))
        })
        .collect()
}

pub fn ruler_label(value: f32) -> String {
    let value = if value.abs() < 0.0001 { 0. } else { value };
    format!("{value:.2}")
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_string()
}

/// Arrow keys never pull an existing typed value into the slider's bounded domain.
/// Home and End explicitly request an endpoint and remain available outside it.
pub fn slider_key_value(field: usize, current: f64, key: &str) -> Option<f32> {
    if field > 1 || !current.is_finite() {
        return None;
    }
    let (min, max) = if field == 0 { (0., 100.) } else { (1., 300.) };
    let value = match key {
        "home" => min,
        "end" => max,
        "left" | "down" if (min..=max).contains(&current) => (current - 1.).max(min),
        "right" | "up" if (min..=max).contains(&current) => (current + 1.).min(max),
        _ => return None,
    };
    Some(value as f32)
}

/// Clear space below the pointer, so the cursor never covers the tooltip it opened.
const TOOLTIP_BELOW_POINTER: f32 = 20.;
/// Clear space above the pointer when the tooltip opens upwards.
const TOOLTIP_ABOVE_POINTER: f32 = 8.;
const TOOLTIP_WINDOW_MARGIN: f32 = 4.;
/// The left tool rail's width; its tooltips open to the right of it.
pub const TOOL_RAIL_WIDTH: f32 = 52.;

/// Places a hover tooltip beside the pointer that entered its control. It opens
/// away from the nearest window edges so it stays next to the control: below
/// and to the right in the top-left of the window, above and to the left in
/// the bottom-right, and so on. Tool rail hints open beside the rail instead,
/// level with the pointer, so they never cover the Objects panel rows.
pub fn hover_tooltip_anchor(
    pointer: Point<Pixels>,
    viewport: Size<Pixels>,
) -> (Anchor, Point<Pixels>) {
    if pointer.x < px(TOOL_RAIL_WIDTH) {
        return (
            Anchor::TopLeft,
            point(px(TOOL_RAIL_WIDTH + 6.), pointer.y - px(12.)),
        );
    }
    let leftwards = pointer.x > viewport.width / 2.;
    let upwards = pointer.y > viewport.height / 2.;
    let anchor = match (upwards, leftwards) {
        (false, false) => Anchor::TopLeft,
        (false, true) => Anchor::TopRight,
        (true, false) => Anchor::BottomLeft,
        (true, true) => Anchor::BottomRight,
    };
    let y = if upwards {
        pointer.y - px(TOOLTIP_ABOVE_POINTER)
    } else {
        pointer.y + px(TOOLTIP_BELOW_POINTER)
    };
    (anchor, point(pointer.x, y))
}

/// The one tooltip used for every control hint, shown beside the pointer
/// position where the hint started and painted above all other layers.
pub fn hover_tooltip(
    hint: &'static str,
    pointer: Point<Pixels>,
    viewport: Size<Pixels>,
) -> impl IntoElement {
    let (anchor, position) = hover_tooltip_anchor(pointer, viewport);
    deferred(
        anchored()
            .anchor(anchor)
            .position(position)
            .snap_to_window_with_margin(px(TOOLTIP_WINDOW_MARGIN))
            .child(
                div()
                    .max_w(px(320.))
                    .p(px(6.))
                    .rounded(px(3.))
                    .bg(rgb(0x111827))
                    .text_color(rgb(0xffffff))
                    .text_size(px(11.))
                    .child(hint),
            ),
    )
    .with_priority(4)
}

#[cfg(test)]
mod tests {
    use super::{ruler_label, ruler_ticks};
    #[test]
    fn rulers_follow_world_projection_and_pan_in_both_units() {
        for units in [1., 1. / 25.4] {
            for origin in [-210., 70., 141.] {
                for (screen, value) in ruler_ticks(2.5, origin, 900., units) {
                    assert!((screen - (origin + value / units * 2.5)).abs() < 0.001);
                    assert!((0. ..=900.).contains(&screen));
                }
            }
        }
        assert!(ruler_ticks(0., 0., 100., 1.).is_empty());
        assert_eq!(ruler_label(0.5), "0.5");
        assert_eq!(ruler_label(100.), "100");
        assert_eq!(ruler_label(-0.0), "0");
    }
}

#[cfg(test)]
mod slider_keyboard_tests {
    use super::slider_key_value;
    #[test]
    fn arrows_preserve_values_outside_the_slider_domain() {
        for key in ["left", "right", "up", "down"] {
            assert_eq!(slider_key_value(1, 500., key), None);
            assert_eq!(slider_key_value(1, 0.5, key), None);
        }
        assert_eq!(slider_key_value(1, 500., "home"), Some(1.));
        assert_eq!(slider_key_value(1, 500., "end"), Some(300.));
        assert_eq!(slider_key_value(1, 299., "right"), Some(300.));
        assert_eq!(slider_key_value(0, 0., "left"), Some(0.));
        assert_eq!(slider_key_value(1, f64::NAN, "home"), None);
    }
}

#[cfg(test)]
mod hover_tooltip_tests {
    use super::hover_tooltip_anchor;
    use gpui_kit::{Anchor, point, px, size};
    #[test]
    fn tooltips_open_beside_the_pointer_away_from_window_edges() {
        let window = size(px(1600.), px(1000.));
        // Settings gear, top right: below the pointer, extending left.
        assert_eq!(
            hover_tooltip_anchor(point(px(1573.), px(43.)), window),
            (Anchor::TopRight, point(px(1573.), px(63.)))
        );
        // Tool rail: beside the rail, level with the pointer.
        assert_eq!(
            hover_tooltip_anchor(point(px(26.), px(131.)), window),
            (Anchor::TopLeft, point(px(58.), px(119.)))
        );
        // Canvas status bar, bottom left: above the pointer, extending right.
        assert_eq!(
            hover_tooltip_anchor(point(px(300.), px(967.)), window),
            (Anchor::BottomLeft, point(px(300.), px(959.)))
        );
        // Process button, bottom right: above the pointer, extending left.
        assert_eq!(
            hover_tooltip_anchor(point(px(1455.), px(965.)), window),
            (Anchor::BottomRight, point(px(1455.), px(957.)))
        );
    }
}
