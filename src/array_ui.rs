//! Grid and circular array dialogs (Arrange ▸ Grid array / Circular array):
//! Studio's fields and defaults, a live preview of the copies on the canvas,
//! and Confirm, which sends `array_targets` for the current selection.
use super::*;
use lasercraft::arrays::{
    ArrayLayout, CircularArray, GridArray, GridSpacing, array_copies, circular_step,
    default_circle_center,
};

pub(super) struct ArrayDialog {
    circular: bool,
    /// The unit the spacing and centre fields are in: the display unit when it opened.
    units: DisplayUnits,
    spacing: GridSpacing,
    rotate: bool,
    /// Grid: columns, X spacing, rows, Y spacing. Circular: centre X, centre Y,
    /// start, end, copies.
    pub fields: Vec<Entity<InputState>>,
    /// Each field's opening text and value: untouched, it keeps the exact value.
    defaults: Vec<(String, f64)>,
    _redraw: Vec<Subscription>,
}

/// Label, selector and whether the field is a length in the display unit.
const GRID_FIELDS: [(&str, &str, bool); 4] = [
    ("Columns (X)", "array-columns", false),
    ("X spacing", "array-x-spacing", true),
    ("Rows (Y)", "array-rows", false),
    ("Y spacing", "array-y-spacing", true),
];
const CIRCLE_FIELDS: [(&str, &str, bool); 5] = [
    ("Centre X", "array-center-x", true),
    ("Centre Y", "array-center-y", true),
    ("Start °", "array-start", false),
    ("End °", "array-end", false),
    ("Copies", "array-copies", false),
];

impl Studio {
    pub(super) fn array_enabled(&self) -> bool {
        self.composition_enabled(CompositionAction::Duplicate)
    }

    pub(super) fn open_array_dialog(
        &mut self,
        circular: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Ok(bounds) = lasercraft::controller::targets_bounds_in(
            &self.document,
            &self.selection.observed.targets,
        ) else {
            self.message = Notice::info("Select artwork to array");
            return;
        };
        let values: Vec<f64> = if circular {
            let circle = CircularArray::default();
            let center = default_circle_center(bounds);
            vec![
                center.x,
                center.y,
                circle.start_degrees,
                circle.end_degrees,
                f64::from(circle.copies),
            ]
        } else {
            let grid = GridArray::default();
            vec![
                f64::from(grid.columns),
                grid.x_spacing,
                f64::from(grid.rows),
                grid.y_spacing,
            ]
        };
        let units = self.display_units;
        let defaults: Vec<_> = values
            .into_iter()
            .zip(Self::array_fields(circular))
            .map(|(value, &(.., length))| {
                let text = if length { units } else { DisplayUnits::Mm }.format_length(value);
                (text, value)
            })
            .collect();
        let fields: Vec<_> = defaults
            .iter()
            .map(|(text, _)| {
                cx.new(|cx| {
                    InputState::new(window, cx)
                        .validate(|value, _| accept_native_draft(value))
                        .default_value(text.clone())
                })
            })
            .collect();
        // Redraw the canvas preview as the fields change.
        let redraw = fields
            .iter()
            .map(|field| cx.observe(field, |_, _, cx| cx.notify()))
            .collect();
        self.array_dialog = Some(ArrayDialog {
            circular,
            units,
            defaults,
            spacing: GridSpacing::BetweenEdges,
            rotate: true,
            fields,
            _redraw: redraw,
        });
    }

    fn array_fields(circular: bool) -> &'static [(&'static str, &'static str, bool)] {
        if circular {
            &CIRCLE_FIELDS
        } else {
            &GRID_FIELDS
        }
    }

    /// The layout the open dialog describes, if every field reads. Lengths
    /// are typed in the dialog's unit; counts and angles are plain numbers.
    fn array_layout(&self, cx: &App) -> Option<ArrayLayout> {
        let dialog = self.array_dialog.as_ref()?;
        let values = dialog
            .fields
            .iter()
            .zip(Self::array_fields(dialog.circular))
            .zip(&dialog.defaults)
            .map(|((field, &(.., length)), (shown, value))| {
                let text = field.read(cx).value();
                if text.trim() == shown.as_str() {
                    Some(*value)
                } else {
                    if length {
                        dialog.units
                    } else {
                        DisplayUnits::Mm
                    }
                    .parse_length(&text)
                }
            })
            .collect::<Option<Vec<_>>>()?;
        let count = |v: f64| (v.fract() == 0. && (1. ..=1e6).contains(&v)).then_some(v as u32);
        Some(if dialog.circular {
            ArrayLayout::Circular(CircularArray {
                center: Some(lasercraft::model::Point {
                    x: values[0],
                    y: values[1],
                }),
                start_degrees: values[2],
                end_degrees: values[3],
                copies: count(values[4])?,
                rotate_copies: dialog.rotate,
            })
        } else {
            ArrayLayout::Grid(GridArray {
                columns: count(values[0])?,
                x_spacing: values[1],
                rows: count(values[2])?,
                y_spacing: values[3],
                spacing: dialog.spacing,
            })
        })
    }

    /// The selected outlines placed where each copy will go, for the canvas.
    pub(super) fn array_preview(
        &self,
        outlines: &[geometry::Outline],
        cx: &App,
    ) -> Vec<geometry::Outline> {
        let targets = &self.selection.observed.targets;
        let (Some(layout), Ok(bounds)) = (
            self.array_layout(cx),
            lasercraft::controller::targets_bounds_in(&self.document, targets),
        ) else {
            return Vec::new();
        };
        let Ok(copies) = array_copies(&layout, bounds) else {
            return Vec::new();
        };
        let center = lasercraft::arrays::bounds_center(bounds);
        let highlighted = self.selection.highlighted(&self.document);
        let selected: Vec<_> = outlines
            .iter()
            .filter(|outline| highlighted.contains(&outline.id))
            .collect();
        let mut preview = Vec::new();
        for copy in copies {
            let (sin, cos) = copy.degrees.to_radians().sin_cos();
            let map = |(x, y): (f64, f64)| {
                let (rx, ry) = (x - center.x, y - center.y);
                (
                    center.x + rx * cos - ry * sin + copy.dx,
                    center.y + rx * sin + ry * cos + copy.dy,
                )
            };
            for outline in &selected {
                let mut placed = (*outline).clone();
                // Id 0 is never a shape, so copies draw unselected.
                placed.id = 0;
                placed.image = None;
                for point in placed.contours.iter_mut().flatten() {
                    (point.x, point.y) = map((point.x, point.y));
                }
                let (x, y, w, h) = outline.bounds;
                let corners = [(x, y), (x + w, y), (x, y + h), (x + w, y + h)].map(map);
                let (mut min, mut max) = (corners[0], corners[0]);
                for (cx, cy) in corners {
                    (min.0, min.1) = (min.0.min(cx), min.1.min(cy));
                    (max.0, max.1) = (max.0.max(cx), max.1.max(cy));
                }
                placed.bounds = (min.0, min.1, max.0 - min.0, max.1 - min.1);
                preview.push(placed);
            }
        }
        preview
    }

    fn confirm_array(&mut self, cx: &App) {
        let Some(layout) = self.array_layout(cx) else {
            self.message =
                Notice::info("Enter whole numbers of copies and numeric spacing and angles");
            return;
        };
        if let Some(reason) = self.composition_blocker() {
            self.message = Notice::info(reason);
            return;
        }
        if !self.array_enabled() {
            self.message = Notice::info("Select artwork to array");
            return;
        }
        self.array_dialog = None;
        self.dispatch_selection(
            "array_targets",
            json!({
                "targets": self.selection.observed.targets,
                "layout": layout,
                "expected_selection_epoch": self.selection.observed.epoch,
            }),
            Transition::Duplicated,
        );
    }

    pub(super) fn array_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let dialog = self.array_dialog.as_ref().expect("open array dialog");
        let button = |name: &'static str, label: String, chosen: bool| {
            div()
                .id(name)
                .debug_selector(move || name.into())
                .px(px(6.))
                .py(px(3.))
                .border_1()
                .border_color(rgb(palette().border))
                .rounded(px(4.))
                .cursor_pointer()
                .when(chosen, |button| {
                    button
                        .bg(rgb(palette().accent_soft))
                        .border_color(rgb(palette().accent))
                })
                .child(label)
        };
        let mut panel = div()
            .id("array-panel")
            .debug_selector(|| "array-panel".into())
            .absolute()
            .top(px(30.))
            .left(px(40.))
            .w(px(250.))
            .p(px(8.))
            .flex()
            .flex_col()
            .gap(px(6.))
            .bg(rgb(palette().panel))
            .border_1()
            .border_color(rgb(palette().border))
            .rounded(px(7.))
            .text_size(px(11.))
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(if dialog.circular {
                "Circular array"
            } else {
                "Grid array"
            });
        for (&(label, name, length), field) in Self::array_fields(dialog.circular)
            .iter()
            .zip(&dialog.fields)
        {
            let label = if length {
                format!("{label} ({})", dialog.units.label())
            } else {
                label.into()
            };
            panel = panel.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(label)
                    .child(
                        div()
                            .id(name)
                            .debug_selector(move || name.into())
                            .w(px(80.))
                            .child(Input::new(field)),
                    ),
            );
        }
        let layout = self.array_layout(cx);
        let options = if dialog.circular {
            let step = match layout {
                Some(ArrayLayout::Circular(c)) => {
                    format!(
                        "Step {:.1}°",
                        circular_step(c.start_degrees, c.end_degrees, c.copies)
                    )
                }
                _ => "Step –".into(),
            };
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(step)
                .child(
                    button("array-rotate", "Rotate copies".into(), dialog.rotate).on_click(
                        cx.listener(|this, _, _, cx| {
                            if let Some(dialog) = &mut this.array_dialog {
                                dialog.rotate = !dialog.rotate;
                            }
                            cx.notify();
                        }),
                    ),
                )
        } else {
            let mut row = div().flex().gap(px(4.));
            for (spacing, label, name) in [
                (
                    GridSpacing::BetweenEdges,
                    "Between edges",
                    "array-between-edges",
                ),
                (
                    GridSpacing::CenterToCenter,
                    "Centre to centre",
                    "array-center-to-center",
                ),
            ] {
                row = row.child(
                    button(name, label.into(), dialog.spacing == spacing).on_click(cx.listener(
                        move |this, _, _, cx| {
                            if let Some(dialog) = &mut this.array_dialog {
                                dialog.spacing = spacing;
                            }
                            cx.notify();
                        },
                    )),
                );
            }
            row
        };
        panel.child(options).child(
            div()
                .flex()
                .justify_end()
                .gap(px(4.))
                .child(
                    button("array-cancel", "Cancel".into(), false).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.array_dialog = None;
                            cx.notify();
                        },
                    )),
                )
                .child(
                    button("array-confirm", "Confirm".into(), layout.is_some()).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.confirm_array(cx);
                            cx.notify();
                        }),
                    ),
                ),
        )
    }
}
