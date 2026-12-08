//! Applications menu (left rail) and the box, hexagon box, joint fit test,
//! puzzle and tag dialogs. Each dialog edits a `Generator` and adds it with
//! the shared `generate` command; checks and geometry live in the engine.
use super::*;
use lasercraft::generators::{
    BoxParams, FitTestParams, Generator, HexagonParams, Lid, PuzzleParams, TagParams,
};
use serde_json::Value;

/// The lid choices: the lid, its switch's id and label.
const LIDS: [(Lid, &str, &str); 4] = [
    (Lid::Closed, "lid-closed", "Lid"),
    (Lid::Open, "lid-open", "Open top"),
    (Lid::Sliding, "lid-sliding", "Sliding lid"),
    (Lid::Hinged, "lid-hinged", "Hinged lid"),
];

/// The lid of a box or hexagon box.
fn lid_mut(generator: &mut Generator) -> Option<&mut Lid> {
    match generator {
        Generator::Box(p) => Some(&mut p.lid),
        Generator::Hexagon(p) => Some(&mut p.lid),
        _ => None,
    }
}

/// Typed fields per kind: the parameter's JSON name and its label.
fn fields(generator: &Generator) -> &'static [(&'static str, &'static str)] {
    match generator {
        Generator::Box(_) => &[
            ("width_mm", "Width (mm)"),
            ("depth_mm", "Depth (mm)"),
            ("height_mm", "Height (mm)"),
            ("thickness_mm", "Material thickness (mm)"),
            ("finger_mm", "Finger width (mm, blank: auto)"),
            ("kerf_mm", "Kerf (mm)"),
            ("width_dividers", "Dividers across the width"),
            ("depth_dividers", "Dividers across the depth"),
            ("sheet", "Sheet (when parts need several)"),
        ],
        Generator::Hexagon(_) => &[
            ("side_mm", "Side length (mm)"),
            ("height_mm", "Height (mm)"),
            ("thickness_mm", "Material thickness (mm)"),
            ("finger_mm", "Finger width (mm, blank: auto)"),
            ("kerf_mm", "Kerf (mm)"),
            ("sheet", "Sheet (when parts need several)"),
        ],
        Generator::FitTest(_) => &[
            ("thickness_mm", "Material thickness (mm)"),
            ("finger_mm", "Finger width (mm, blank: auto)"),
            ("kerf_from_mm", "First kerf (mm)"),
            ("kerf_step_mm", "Kerf step (mm)"),
            ("pairs", "Pairs"),
        ],
        Generator::Puzzle(_) => &[
            ("width_mm", "Width (mm)"),
            ("height_mm", "Height (mm)"),
            ("rows", "Rows"),
            ("columns", "Columns"),
            ("seed", "Seed"),
            ("tab_percent", "Tab size (%)"),
        ],
        Generator::Tag(_) => &[
            ("width_mm", "Width (mm)"),
            ("height_mm", "Height (mm)"),
            ("corner_radius_mm", "Corner radius (mm)"),
            ("hole_diameter_mm", "Hole diameter (mm, 0: none)"),
            ("hole_x_mm", "Hole from left (mm)"),
            ("hole_y_mm", "Hole from top (mm)"),
        ],
    }
}

pub(super) struct GeneratorDialog {
    /// The values as last read; the box's switches change it directly.
    pub generator: Generator,
    inputs: Vec<Entity<InputState>>,
    focus: FocusHandle,
    pub error: Option<String>,
    /// Create was sent and its reply hasn't arrived yet.
    pub pending: bool,
    /// How many sheets the parts need, as last created.
    sheets: usize,
}

impl GeneratorDialog {
    /// The generator as typed, or which field isn't a number.
    fn read(&self, cx: &App) -> Result<Generator, String> {
        let mut value = serde_json::to_value(&self.generator).map_err(|e| e.to_string())?;
        for ((key, label), input) in fields(&self.generator).iter().zip(&self.inputs) {
            let text = input.read(cx).value().trim().to_string();
            value[*key] = if text.is_empty() && *key == "finger_mm" {
                Value::Null
            } else if let Ok(whole) = text.parse::<u64>() {
                json!(whole)
            } else {
                json!(
                    text.parse::<f64>()
                        .map_err(|_| format!("Enter a number for {label}"))?
                )
            };
        }
        serde_json::from_value(value).map_err(|_| {
            "Enter whole numbers for rows, columns, seed, dividers, sheet and pairs (up to 30 rows \
             and columns, 255 dividers, sheets or pairs)"
                .into()
        })
    }
}

impl Studio {
    pub(super) fn open_generator(
        &mut self,
        generator: Generator,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(reason) = self.composition_blocker() {
            self.message = Notice::info(reason);
            return;
        }
        let value = serde_json::to_value(&generator).unwrap_or_default();
        let inputs = fields(&generator)
            .iter()
            .map(|(key, _)| {
                let text = match &value[*key] {
                    Value::Null => String::new(),
                    number => number.to_string(),
                };
                cx.new(|cx| {
                    let mut state = InputState::new(window, cx);
                    state.set_value(text, window, cx);
                    state
                })
            })
            .collect();
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        self.generator = Some(GeneratorDialog {
            generator,
            inputs,
            focus,
            error: None,
            pending: false,
            sheets: 1,
        });
    }

    fn create_generated(&mut self, cx: &mut Context<Self>) {
        let area = self.selected_marked_rectangle();
        let Some(dialog) = self.generator.as_mut().filter(|d| !d.pending) else {
            return;
        };
        let bed = (self.document.width_mm, self.document.height_mm);
        let generator = dialog.read(cx).and_then(|generator| {
            generator
                .parts_within(bed, area.map(|(_, _, w, h)| (w, h)))
                .map(|(_, sheets)| (generator, sheets))
                .map_err(|e| e.to_string())
        });
        let (generator, sheets) = match generator {
            Ok(created) => created,
            Err(error) => {
                dialog.error = Some(error);
                return;
            }
        };
        if self.queued_selection.is_some() || self.queued_history.is_some() {
            dialog.error = Some("Wait for the current edit to finish, then Create again".into());
            return;
        }
        dialog.generator = generator.clone();
        dialog.sheets = sheets;
        dialog.error = None;
        dialog.pending = true;
        let mut arguments = serde_json::to_value(&generator).unwrap_or_default();
        arguments["expected_selection_epoch"] = json!(self.selection.observed.epoch);
        if let Some((x, y, w, h)) = area {
            arguments["center"] = json!({"x": x + w / 2., "y": y + h / 2.});
            arguments["area_mm"] = json!([w, h]);
        }
        // The reply may arrive later; `finish_generator` closes the dialog.
        self.dispatch_selection("generate", arguments, Transition::Composed);
        let queued = self
            .queued_selection
            .as_ref()
            .is_some_and(|queued| queued.dialog_create());
        if !queued && let Some(dialog) = self.generator.as_mut().filter(|d| d.pending) {
            dialog.pending = false;
            dialog.error = Some(std::mem::take(&mut self.message).text);
        }
    }

    /// The selected rectangular marked area (left, top, width, height) mm:
    /// a generator is placed inside it.
    pub(super) fn selected_marked_rectangle(&self) -> Option<(f64, f64, f64, f64)> {
        let id = self.marking.selected_area.as_deref()?;
        let area = self.marking.areas.iter().find(|area| area.id == id)?;
        let points: &[crate::marking_ui::Point; 2] = match area.shape {
            crate::marking_ui::Shape::Rectangle => area.points.as_slice().try_into().ok()?,
            _ => return None,
        };
        Some(crate::marking_ui::rectangle_mm(points))
    }

    /// Applies the generate command's reply: `None` when it was cancelled.
    pub(super) fn finish_generator(&mut self, ok: Option<bool>) {
        let Some(dialog) = self.generator.as_mut().filter(|d| d.pending) else {
            return;
        };
        dialog.pending = false;
        match ok {
            Some(true) => {
                let title = dialog.generator.title();
                let sheets = dialog.sheets;
                self.message = Notice::done(match &dialog.generator {
                    Generator::Box(p) if sheets > 1 && usize::from(p.sheet) < sheets => format!(
                        "{title} sheet {} of {sheets} added, set to Cut. For the next one, \
                         add a sheet and open Box again",
                        p.sheet
                    ),
                    Generator::FitTest(_) => format!(
                        "{title} added: pieces set to Cut, labels to Score. Cut it in scrap and \
                         use the kerf of the pair that fits snugly"
                    ),
                    _ => format!("{title} added, set to Cut; Undo removes it"),
                });
                // Box opens again with these values, on the next sheet.
                if let Generator::Box(p) = &dialog.generator {
                    let next = usize::from(p.sheet) < sheets;
                    self.last_box = Some(BoxParams {
                        sheet: if next { p.sheet + 1 } else { 1 },
                        ..p.clone()
                    });
                }
                self.generator = None;
            }
            Some(false) => dialog.error = Some(std::mem::take(&mut self.message).text),
            None => {}
        }
    }

    /// The Applications menu under the rail's Applications button.
    pub(super) fn applications_menu(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut menu = self
            .place_tool_menu(div().absolute(), 9, 158.)
            .w(px(158.))
            .bg(rgb(palette().panel))
            .border_1()
            .border_color(rgb(palette().border))
            .rounded(px(5.))
            .flex()
            .flex_col()
            .id("applications-menu")
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        for (id, label, generator) in [
            ("applications-material-test", "Material test", None),
            ("applications-nesting", "Smart nesting", None),
            (
                "applications-box",
                "Box",
                Some(Generator::Box(self.last_box.clone().unwrap_or_default())),
            ),
            (
                "applications-hexagon",
                "Hexagon box",
                Some(Generator::Hexagon(HexagonParams::default())),
            ),
            (
                "applications-fit-test",
                "Joint fit test",
                Some(Generator::FitTest(FitTestParams::default())),
            ),
            (
                "applications-puzzle",
                "Puzzle",
                Some(Generator::Puzzle(PuzzleParams::default())),
            ),
            (
                "applications-tag",
                "Tag",
                Some(Generator::Tag(TagParams::default())),
            ),
        ] {
            menu = menu.child(
                div()
                    .id(id)
                    .debug_selector(|| id.into())
                    .h(px(34.))
                    .px(px(12.))
                    .flex()
                    .items_center()
                    .text_size(px(12.))
                    .cursor_pointer()
                    .hover(|style| style.bg(rgb(palette().accent_soft)))
                    .child(label)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.applications_open = false;
                        match generator.clone() {
                            Some(generator) => this.open_generator(generator, window, cx),
                            None if id == "applications-nesting" => this.open_nesting(window, cx),
                            None => this.open_material_test(false, window, cx),
                        }
                        cx.stop_propagation();
                        cx.notify();
                    })),
            );
        }
        div()
            .absolute()
            .inset_0()
            .id("applications-backdrop")
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.applications_open = false;
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .child(menu)
    }

    /// A switch on the box dialog, `generator-{key}`, and what a click does
    /// to the generator.
    fn generator_switch(
        &self,
        key: &'static str,
        label: &'static str,
        on: bool,
        change: impl Fn(&mut Generator) + 'static,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let id = format!("generator-{key}");
        div()
            .id(SharedString::from(id.clone()))
            .debug_selector(move || id.clone())
            .px(px(10.))
            .py(px(3.))
            .rounded(px(4.))
            .border_1()
            .border_color(rgb(if on {
                palette().success
            } else {
                palette().border
            }))
            .cursor_pointer()
            .child(label)
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(dialog) = this.generator.as_mut() {
                    change(&mut dialog.generator);
                }
                cx.notify();
            }))
    }

    pub(super) fn generator_overlay(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let dialog = self.generator.as_ref().unwrap();
        let close = |this: &mut Self, cx: &mut Context<Self>| {
            this.generator = None;
            cx.stop_propagation();
            cx.notify();
        };
        let button = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .px(px(14.))
                .py(px(5.))
                .rounded(px(5.))
                .border_1()
                .border_color(rgb(palette().border))
                .cursor_pointer()
                .child(label)
        };
        let mut grid = div().flex().flex_wrap().gap(px(8.));
        for (index, ((_, label), input)) in fields(&dialog.generator)
            .iter()
            .zip(&dialog.inputs)
            .enumerate()
        {
            grid = grid.child(
                div()
                    .w(px(180.))
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(div().text_color(rgb(palette().text_muted)).child(*label))
                    .child(
                        div()
                            .debug_selector(move || format!("generator-field-{index}"))
                            .h(px(28.))
                            .border_1()
                            .border_color(rgb(palette().border))
                            .px(px(4.))
                            .child(Input::new(input)),
                    ),
            );
        }
        let panel = div()
            .w(px(420.))
            .p(px(18.))
            .bg(rgb(palette().panel))
            .rounded(px(10.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .text_size(px(12.))
            .id("generator-panel")
            .track_focus(&dialog.focus)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(div().text_size(px(14.)).child(dialog.generator.title()))
            .child(grid)
            .when_some(
                lid_mut(&mut dialog.generator.clone()).copied(),
                |panel, current| {
                    let mut row = div().flex().flex_wrap().gap(px(6.));
                    if let Generator::Box(p) = &dialog.generator {
                        let inner = |g: &mut Generator| {
                            if let Generator::Box(p) = g {
                                p.inner = !p.inner;
                            }
                        };
                        row = row.child(self.generator_switch(
                            "inner",
                            "Inside dimensions",
                            p.inner,
                            inner,
                            cx,
                        ));
                    }
                    // A hexagon box has a lid or an open top.
                    let choices = match &dialog.generator {
                        Generator::Box(_) => &LIDS[..],
                        _ => &LIDS[..2],
                    };
                    for &(lid, key, label) in choices {
                        let choose = move |g: &mut Generator| {
                            if let Some(choice) = lid_mut(g) {
                                *choice = lid;
                            }
                        };
                        row = row.child(self.generator_switch(
                            key,
                            label,
                            current == lid,
                            choose,
                            cx,
                        ));
                    }
                    panel.child(row)
                },
            )
            .when_some(self.selected_marked_rectangle(), |panel, (_, _, w, h)| {
                panel.child(
                    div()
                        .debug_selector(|| "generator-marked-area".into())
                        .text_color(rgb(palette().text_muted))
                        .child(format!(
                            "Fits inside the selected {w:.0} × {h:.0} mm marked area"
                        )),
                )
            })
            .when_some(dialog.error.clone(), |panel, error| {
                panel.child(div().text_color(rgb(palette().danger)).child(error))
            })
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(
                        button("generator-cancel", "Cancel")
                            .on_click(cx.listener(move |this, _, _, cx| close(this, cx))),
                    )
                    .child(if dialog.pending {
                        button("generator-create", "Creating…").opacity(0.5)
                    } else {
                        button("generator-create", "Create").on_click(cx.listener(
                            |this, _, _, cx| {
                                this.create_generated(cx);
                                cx.notify();
                            },
                        ))
                    }),
            );
        div()
            .absolute()
            .inset_0()
            .bg(rgba(0x11182755))
            .flex()
            .items_center()
            .justify_center()
            .occlude()
            .id("generator-backdrop")
            .capture_action::<InputEscape>(cx.listener(move |this, _, _, cx| close(this, cx)))
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    close(this, cx);
                }
            }))
            .child(panel)
    }
}
