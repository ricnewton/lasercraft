//! The text toolbar: typography, variables, copies, warp, curve and the font drawer.
use super::*;

impl Studio {
    pub(super) fn text_typography_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let active = self.text_creation.active;
        let selected_spec = (!active).then(|| self.selected_standalone_text()).flatten();
        let font = if active {
            self.text_creation
                .font_index
                .and_then(|index| self.text_creation.fonts.get(index))
        } else {
            selected_spec.and_then(|spec| {
                let fonts = self.text_font_inventory.as_ref()?;
                fonts.get(spec.font.find_in(fonts.iter())?)
            })
        };
        // A font the text names but that isn't installed is shown with a
        // badge, as in Studio, until another font is picked.
        let missing = if active {
            self.text_creation.missing_font()
        } else {
            selected_spec
                .filter(|_| font.is_none() && self.text_font_inventory.is_some())
                .map(|spec| &spec.font)
        };
        let font = font.or(missing);
        let family = font.map_or_else(
            || {
                if selected_spec.is_some() {
                    if self.text_font_inventory_error.is_none()
                        && (self.text_font_inventory_loading || self.text_font_inventory.is_none())
                    {
                        "Loading font…"
                    } else {
                        "Font unavailable"
                    }
                } else {
                    "Choose font"
                }
            },
            |font| font.family.as_str(),
        );
        let style = font.map_or(
            if selected_spec.is_some() {
                "Style pending"
            } else {
                "Choose style"
            },
            |font| font.style.as_str(),
        );
        let typography = div()
            .id("text-typography-fields")
            .max_w_full()
            .flex()
            .flex_wrap()
            .gap_y(px(4.))
            .items_center()
            .gap(px(6.))
            .text_size(px(11.))
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div().flex().items_center().child(
                    div()
                        .id("text-font-choose")
                        .debug_selector(|| "text-font-choose".into())
                        .w(px(96.))
                        .cursor_pointer()
                        .h(px(28.))
                        .px(px(5.))
                        .border_1()
                        .border_color(rgb(palette().border))
                        .rounded(px(4.))
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(compact_typography_label(family, 10))
                        .when(missing.is_some(), |field| {
                            field.border_color(rgb(palette().warning_border)).child(
                                div()
                                    .debug_selector(|| "text-font-missing".into())
                                    .text_color(rgb(palette().warning))
                                    .child("A?"),
                            )
                        })
                        .child("▾")
                        .on_click(cx.listener(|this, _, _, cx| {
                            if !this.text_creation.active {
                                this.start_selected_text_control(TextEntryControl::Font, cx);
                            } else if !this.text_creation.busy {
                                this.text_panel.toggle(TextDrawer::Fonts);
                            }
                            cx.stop_propagation();
                            cx.notify();
                        })),
                ),
            )
            .child(
                div()
                    .relative()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .child(
                        div()
                            .id("text-style-choose")
                            .w(px(64.))
                            .cursor_pointer()
                            .h(px(28.))
                            .px(px(5.))
                            .border_1()
                            .border_color(rgb(palette().border))
                            .rounded(px(4.))
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(compact_typography_label(style, 8))
                            .child("▾")
                            .on_click(cx.listener(|this, _, _, cx| {
                                if !this.text_creation.active {
                                    this.start_selected_text_control(TextEntryControl::Style, cx);
                                } else if !this.text_creation.busy {
                                    this.text_panel.toggle(TextDrawer::Styles);
                                }
                                cx.stop_propagation();
                                cx.notify();
                            })),
                    )
                    .when(self.text_panel.is_open(TextDrawer::Styles), |field| {
                        field.child(
                            deferred(
                                self.text_style_list(
                                    font.filter(|_| missing.is_none())
                                        .map(|font| font.family.as_str()),
                                    cx,
                                ),
                            )
                            .with_priority(3),
                        )
                    }),
            )
            .child(
                div()
                    .relative()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .child(
                                div()
                                    .w(px(60.))
                                    .when(active, |row| row.child(self.text_creation_input(1, cx)))
                                    .when(!active, |row| {
                                        row.child(
                                            div()
                                                .id("text-selected-size")
                                                .h(px(28.))
                                                .flex()
                                                .items_center()
                                                .border_1()
                                                .border_color(rgb(palette().border))
                                                .rounded(px(4.))
                                                .px(px(4.))
                                                .cursor_pointer()
                                                .child(
                                                    selected_spec
                                                        .map_or_else(String::new, |spec| {
                                                            spec.font_size_pt.to_string()
                                                        }),
                                                )
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.start_selected_text_control(
                                                        TextEntryControl::Size,
                                                        cx,
                                                    );
                                                    cx.stop_propagation();
                                                    cx.notify();
                                                })),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .id("text-size-presets-toggle")
                                    .w(px(20.))
                                    .h(px(28.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .border_1()
                                    .border_color(rgb(palette().border))
                                    .rounded(px(4.))
                                    .cursor_pointer()
                                    .child("▾")
                                    .on_hover(Studio::hint(
                                        "Choose a font size or type 1–1000 pt",
                                        cx,
                                    ))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if !this.text_creation.active {
                                            this.start_selected_text_control(
                                                TextEntryControl::SizePresets,
                                                cx,
                                            );
                                        } else if !this.text_creation.busy {
                                            this.text_panel.toggle(TextDrawer::Sizes);
                                        }
                                        cx.stop_propagation();
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .id("text-size-mm")
                            .debug_selector(|| "text-size-mm".into())
                            .text_color(rgb(palette().text_muted))
                            .child(format!(
                                "pt · {}",
                                text_creation_ui::size_mm_label(if active {
                                    self.text_creation.values[1].trim().parse().ok()
                                } else {
                                    selected_spec.map(|spec| spec.font_size_pt)
                                })
                            )),
                    )
                    .when(self.text_panel.is_open(TextDrawer::Sizes), |field| {
                        field.child(deferred(self.text_size_list(cx)).with_priority(3))
                    }),
            )
            .child(self.text_more_control(selected_spec, cx))
            .child(self.text_weld_control(selected_spec, cx))
            .child(self.text_warp_control(selected_spec, cx))
            .when(!active, |toolbar| {
                toolbar.children(self.text_copy_control(selected_spec, cx))
            })
            .when(
                !active && selected_spec.is_some_and(|spec| spec.path.is_some()),
                |toolbar| toolbar.child(self.text_flip_control(selected_spec, cx)),
            );
        div()
            .id("text-typography-toolbar")
            .max_w_full()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .text_size(px(11.))
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(typography)
            .child(
                div().flex().items_center().child(
                    div()
                        .w(px(140.))
                        .when(active, |field| field.child(self.text_creation_input(0, cx)))
                        .when(!active, |field| {
                            field.child(
                                div()
                                    .id("text-selected-content")
                                    .h(px(28.))
                                    .px(px(4.))
                                    .border_1()
                                    .border_color(rgb(palette().border))
                                    .rounded(px(4.))
                                    .flex()
                                    .items_center()
                                    .cursor_pointer()
                                    .overflow_hidden()
                                    .child(
                                        selected_spec
                                            .map_or_else(String::new, |spec| spec.text.clone()),
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.start_selected_text_control(
                                            TextEntryControl::Content,
                                            cx,
                                        );
                                        cx.stop_propagation();
                                        cx.notify();
                                    })),
                            )
                        }),
                ),
            )
            .when(active, |toolbar| {
                toolbar.child(
                    div()
                        .flex()
                        .flex_shrink_0()
                        .gap(px(6.))
                        .child(
                            div()
                                .id("text-create-accept")
                                .debug_selector(|| "text-create-accept".into())
                                .px(px(8.))
                                .py(px(3.))
                                .rounded(px(4.))
                                .bg(rgb(palette().accent))
                                .text_color(rgb(palette().on_accent))
                                .cursor_pointer()
                                .child("Done")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.commit_text_creation(cx);
                                    cx.notify();
                                })),
                        )
                        .child(
                            div()
                                .id("text-create-cancel")
                                .px(px(8.))
                                .py(px(3.))
                                .rounded(px(4.))
                                .border_1()
                                .border_color(rgb(palette().border))
                                .rounded(px(4.))
                                .cursor_pointer()
                                .child("Cancel")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if !this.text_creation.busy
                                        || this.text_creation.origin.is_none()
                                    {
                                        this.cancel_text_creation(Notice::info(
                                            "Text draft cancelled",
                                        ));
                                    }
                                    cx.notify();
                                })),
                        ),
                )
            })
    }
    pub(super) fn text_size_list(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut choices = div()
            .id("text-size-presets")
            .absolute()
            .top(px(32.))
            .right_0()
            .w(px(120.))
            .max_h(px(240.))
            .overflow_y_scroll()
            .bg(rgb(palette().panel))
            .border_1()
            .border_color(rgb(palette().border))
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        for size in [
            8, 10, 12, 14, 18, 24, 36, 48, 60, 72, 96, 120, 160, 240, 320, 500, 1000,
        ] {
            choices = choices.child(
                div()
                    .id(SharedString::from(format!("text-size-{size}")))
                    .px(px(8.))
                    .py(px(5.))
                    .cursor_pointer()
                    .hover(|style| style.bg(rgb(palette().accent_soft)))
                    .child(format!("{size} pt"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if this.text_creation.active && !this.text_creation.busy {
                            let value = size.to_string();
                            this.text_creation.replace(1, &value);
                            if let Some(inputs) = &this.text_inputs {
                                inputs[0]
                                    .update(cx, |state, cx| state.set_value(value, window, cx));
                            }
                            this.text_panel.close(TextDrawer::Sizes);
                        }
                        cx.stop_propagation();
                        cx.notify();
                    })),
            );
        }
        choices
    }
    /// Studio's "Weld": joins overlapping letters while the text stays text.
    /// On a selected text it applies at once; in a draft it shows in the preview.
    pub(super) fn text_weld_control(
        &self,
        selected_spec: Option<&TextSpec>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let welded = if self.text_creation.active {
            self.text_creation.weld
        } else {
            selected_spec.is_some_and(|spec| spec.weld)
        };
        let selected = selected_spec.cloned();
        div()
            .id("text-weld")
            .debug_selector(|| "text-weld".into())
            .h(px(28.))
            .px(px(6.))
            .flex()
            .items_center()
            .border_1()
            .border_color(rgb(palette().border))
            .cursor_pointer()
            .child(if welded { "Cancel welding" } else { "Weld" })
            .on_hover(Studio::hint("Join overlapping letters into one shape", cx))
            .on_click(cx.listener(move |this, _, _, cx| {
                if this.text_creation.active {
                    this.text_creation.set_weld(!welded);
                } else if let Some(spec) = &selected {
                    this.dispatch_selection(
                        "set_text",
                        json!({
                            "id": this.selected,
                            "spec": TextSpec { weld: !welded, ..spec.clone() },
                            "expected_selection_epoch": this.selection.observed.epoch,
                        }),
                        Transition::Composed,
                    );
                }
                cx.stop_propagation();
                cx.notify();
            }))
    }
    /// Studio's "Set variable": fields a text fills in per copy. Each button
    /// adds its field to the end of the content; the serial number's start,
    /// step and digits are typed below.
    pub(super) fn text_variable_section(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let insert = |name: String, label: String, field: String| {
            div()
                .id(SharedString::from(name.clone()))
                .debug_selector(move || name.clone())
                .px(px(6.))
                .py(px(3.))
                .border_1()
                .border_color(rgb(palette().border))
                .rounded(px(4.))
                .cursor_pointer()
                .child(label)
                .on_click(cx.listener(move |this, _, window, cx| {
                    if let Some(content) = this.text_creation.insert_field(&field)
                        && let Some(input) = &this.text_content_input
                    {
                        input.update(cx, |state, cx| state.set_value(content, window, cx));
                    }
                    cx.stop_propagation();
                    cx.notify();
                }))
        };
        let mut fields = div()
            .flex()
            .flex_wrap()
            .gap(px(4.))
            .child(insert(
                "text-var-serial".into(),
                "Serial".into(),
                "{serial}".into(),
            ))
            .child(insert(
                "text-var-date".into(),
                "Date".into(),
                "{date:%Y-%m-%d}".into(),
            ))
            .child(
                div()
                    .id("text-var-csv-import")
                    .debug_selector(|| "text-var-csv-import".into())
                    .px(px(6.))
                    .py(px(3.))
                    .border_1()
                    .border_color(rgb(palette().border))
                    .rounded(px(4.))
                    .cursor_pointer()
                    .child("Import CSV…")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.choose_text_csv(cx);
                        cx.stop_propagation();
                    })),
            );
        let variables = self.text_creation.variables.as_deref();
        for (index, column) in variables
            .and_then(|variables| variables.csv.as_ref())
            .map_or(&[][..], |csv| &csv.columns)
            .iter()
            .enumerate()
        {
            fields = fields.child(insert(
                format!("text-var-column-{index}"),
                column.clone(),
                format!("{{csv:{column}}}"),
            ));
        }
        let mut section = div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child("Variable")
            .child(fields);
        if variables.is_some() {
            section = section.children(self.text_copy_control(None, cx));
            for (label, field) in [
                ("Serial start", 6),
                ("Serial step", 7),
                ("Serial digits", 8),
            ] {
                section = section.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(label)
                        .child(div().w(px(70.)).child(self.text_creation_input(field, cx))),
                );
            }
        }
        section
    }
    pub(super) fn choose_text_csv(&mut self, cx: &mut Context<Self>) {
        let folder = file_dialog_ui::start_folder(self.metadata.path.as_deref());
        cx.spawn(async move |view, cx| {
            let chosen =
                file_dialog_ui::choose(file_dialog_ui::Chooser::ImportCsv, folder, None, cx).await;
            let _ = view.update(cx, |studio, cx| {
                match chosen {
                    Ok(Some(path)) => studio.load_text_csv(&path),
                    Ok(None) => {}
                    Err(error) => studio.text_creation.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }
    /// Gives the text draft a CSV file's rows for its CSV fields.
    pub(super) fn load_text_csv(&mut self, path: &std::path::Path) {
        let table = lasercraft::io::read_document(path)
            .map_err(|error| error.to_string())
            .and_then(|bytes| {
                String::from_utf8(bytes).map_err(|_| "The CSV file isn't UTF-8 text".to_string())
            })
            .and_then(|source| {
                lasercraft::text_variables::CsvTable::parse(&source)
                    .map_err(|error| error.to_string())
            });
        match table {
            Ok(table) => self.text_creation.set_csv(table),
            Err(error) => self.text_creation.error = Some(error),
        }
    }
    /// Which copy a variable text shows, with Prev and Next: in a draft (in
    /// More) they preview other copies; on a selected text (in the toolbar)
    /// they move every variable text in the document, as after a job.
    pub(super) fn text_copy_control(
        &self,
        selected_spec: Option<&TextSpec>,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        let active = self.text_creation.active;
        let index = if active {
            self.text_creation.variables.as_ref()?.index
        } else {
            selected_spec?.variables.as_ref()?.index
        };
        let step = |name: &'static str, label: &'static str, by: i64| {
            div()
                .id(name)
                .debug_selector(move || name.into())
                .h(px(28.))
                .px(px(6.))
                .flex()
                .items_center()
                .border_1()
                .border_color(rgb(palette().border))
                .cursor_pointer()
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.text_creation.active {
                        this.text_creation.step_copy(by);
                    } else {
                        this.dispatch_selection(
                            "advance_text_variables",
                            json!({ "by": by }),
                            Transition::Composed,
                        );
                    }
                    cx.stop_propagation();
                    cx.notify();
                }))
        };
        Some(
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .child(step("text-copy-prev", "‹", -1))
                .child(
                    div()
                        .id("text-copy-index")
                        .debug_selector(|| "text-copy-index".into())
                        .child(format!("Copy {}", u64::from(index) + 1)),
                )
                .child(step("text-copy-next", "Next ›", 1)),
        )
    }
    /// Lays a selected text on a path on the path's other side, running the
    /// other way (TextPath::flip). Its place along the path is dragged with
    /// the anchor handle on the canvas.
    pub(super) fn text_flip_control(
        &self,
        selected_spec: Option<&TextSpec>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let selected = selected_spec.cloned();
        div()
            .id("text-path-flip")
            .debug_selector(|| "text-path-flip".into())
            .h(px(28.))
            .px(px(6.))
            .flex()
            .items_center()
            .border_1()
            .border_color(rgb(palette().border))
            .cursor_pointer()
            .child("Flip side")
            .on_hover(Studio::hint(
                "Put the text on the other side of its path",
                cx,
            ))
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(spec) = &selected
                    && let Some(path) = &spec.path
                {
                    let path = lasercraft::text::TextPath {
                        flip: !path.flip,
                        ..(**path).clone()
                    };
                    this.dispatch_selection(
                        "set_text",
                        json!({
                            "id": this.selected,
                            "spec": TextSpec { path: Some(Box::new(path)), ..spec.clone() },
                            "expected_selection_epoch": this.selection.observed.epoch,
                        }),
                        Transition::Composed,
                    );
                }
                cx.stop_propagation();
                cx.notify();
            }))
    }
    /// The selected text's custom warp being edited: the outline it bends,
    /// the text's placement and the warp so far.
    pub(super) fn custom_warp_target(
        &self,
    ) -> Option<(
        &lasercraft::compound::CompoundOutline,
        lasercraft::curves::CurveTransform,
        Warp,
    )> {
        let (warp, _) = self.text_warp.as_ref()?;
        if warp.style != WarpStyle::Custom || self.text_creation.active {
            return None;
        }
        if self.selected_standalone_text()?.curve != 0. {
            return None;
        }
        self.document.shapes.iter().find_map(|shape| match shape {
            Shape::Text {
                id,
                layout,
                transform,
                ..
            } if *id == self.selected => Some((
                layout.warp_source.as_deref().unwrap_or(&layout.outline),
                *transform,
                *warp,
            )),
            _ => None,
        })
    }
    /// The custom warp's eight handles on the bed, in mm.
    pub(super) fn custom_warp_handles(&self) -> Option<[(f64, f64); 8]> {
        let (source, transform, warp) = self.custom_warp_target()?;
        let affine = transform.affine();
        let handles = warp.handles(source).ok()?;
        Some(handles.map(|p| {
            let p = affine * kurbo::Point::new(p.x, p.y);
            (p.x, p.y)
        }))
    }
    /// Moves the dragged custom warp handle to a window position, bending
    /// the preview with it.
    pub(super) fn drag_custom_warp(&mut self, position: (f32, f32)) {
        let Some((index, layout)) = self.text_warp_drag else {
            return;
        };
        let Some((source, transform, warp)) = self.custom_warp_target() else {
            return;
        };
        let at = transform.affine().inverse()
            * kurbo::Point::new(
                f64::from((position.0 - layout.origin.0) / layout.scale),
                f64::from((position.1 - layout.origin.1) / layout.scale),
            );
        let at = lasercraft::model::Point { x: at.x, y: at.y };
        let Ok(warp) = warp.with_handle_at(source, index, at) else {
            return;
        };
        let preview = warp
            .apply(source)
            .and_then(|outline| outline.world_layout_contours(transform))
            .ok();
        if let Some((current, _)) = &mut self.text_warp {
            *current = warp;
        }
        self.text_warp_preview = preview;
    }
    /// Studio's "Warp" popover. Preset Shape: a style, a direction and three
    /// percentages, −100 to 100 (typing beyond clamps). Custom (selected text
    /// only): eight envelope handles on the canvas. Confirm stores the warp on
    /// the still-editable text; Release Warp removes it.
    pub(super) fn text_warp_control(
        &self,
        selected_spec: Option<&TextSpec>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let current = if self.text_creation.active {
            self.text_creation.warp
        } else {
            selected_spec.and_then(|spec| spec.warp)
        };
        let selected = selected_spec.cloned();
        let apply = move |this: &mut Studio, warp: Option<Warp>| {
            this.text_warp = None;
            if this.text_creation.active {
                this.text_creation.set_warp(warp);
            } else if let Some(spec) = &selected {
                this.dispatch_selection(
                    "set_text",
                    json!({
                        "id": this.selected,
                        // A warp straightens a curved text, as in a draft.
                        "spec": TextSpec {
                            warp,
                            curve: if warp.is_some() { 0. } else { spec.curve },
                            ..spec.clone()
                        },
                        "expected_selection_epoch": this.selection.observed.epoch,
                    }),
                    Transition::Composed,
                );
            }
        };
        let button = |name: String, label: &'static str, chosen: bool| {
            div()
                .id(SharedString::from(name.clone()))
                .debug_selector(move || name)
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
        let toggle = div()
            .id("text-warp")
            .debug_selector(|| "text-warp".into())
            .h(px(28.))
            .px(px(6.))
            .flex()
            .items_center()
            .border_1()
            .border_color(rgb(palette().border))
            .cursor_pointer()
            .child("Warp")
            .on_hover(Studio::hint("Bend the text into a preset shape", cx))
            .on_click(cx.listener(move |this, _, window, cx| {
                if this.text_warp.take().is_none() {
                    let warp = current.unwrap_or_default();
                    let fields = [warp.value, warp.horizontal, warp.vertical].map(|value| {
                        cx.new(|cx| {
                            InputState::new(window, cx)
                                .validate(|value, _| accept_native_draft(value))
                                .default_value(value.to_string())
                        })
                    });
                    this.text_warp = Some((warp, fields));
                    this.text_warp_preview = None;
                }
                cx.stop_propagation();
                cx.notify();
            }));
        let Some((warp, fields)) = &self.text_warp else {
            return div().relative().child(toggle);
        };
        let mut styles = div().flex().flex_wrap().gap(px(4.));
        for (index, (style, label)) in WarpStyle::ALL.into_iter().enumerate() {
            let name = format!("text-warp-style-{index}");
            styles = styles.child(
                button(name, label, warp.style == style).on_click(cx.listener(
                    move |this, _, _, cx| {
                        if let Some((warp, _)) = &mut this.text_warp {
                            warp.style = style;
                        }
                        cx.stop_propagation();
                        cx.notify();
                    },
                )),
            );
        }
        let mut directions = div().flex().gap(px(4.));
        for (direction, label, name) in [
            (
                WarpDirection::Horizontal,
                "Horizontal",
                "text-warp-horizontal",
            ),
            (WarpDirection::Vertical, "Vertical", "text-warp-vertical"),
        ] {
            directions = directions.child(
                button(name.into(), label, warp.direction == direction).on_click(cx.listener(
                    move |this, _, _, cx| {
                        if let Some((warp, _)) = &mut this.text_warp {
                            warp.direction = direction;
                        }
                        cx.stop_propagation();
                        cx.notify();
                    },
                )),
            );
        }
        let custom = warp.style == WarpStyle::Custom;
        let mut tabs = div().flex().gap(px(4.)).child(
            button("text-warp-tab-preset".into(), "Preset Shape", !custom).on_click(cx.listener(
                |this, _, _, cx| {
                    if let Some((warp, _)) = &mut this.text_warp
                        && warp.style == WarpStyle::Custom
                    {
                        *warp = Warp::default();
                    }
                    cx.stop_propagation();
                    cx.notify();
                },
            )),
        );
        // The envelope's handles are on the selected straight text, not on a
        // draft: a warp straightens a curve, so a curved outline would mislead.
        if !self.text_creation.active && selected_spec.is_some_and(|spec| spec.curve == 0.) {
            tabs = tabs.child(
                button("text-warp-tab-custom".into(), "Custom", custom).on_click(cx.listener(
                    |this, _, _, cx| {
                        if let Some((warp, _)) = &mut this.text_warp
                            && warp.style != WarpStyle::Custom
                        {
                            *warp = Warp {
                                style: WarpStyle::Custom,
                                value: 0.,
                                ..Warp::default()
                            };
                            this.text_warp_preview = None;
                        }
                        cx.stop_propagation();
                        cx.notify();
                    },
                )),
            );
        }
        let mut panel = div()
            .id("text-warp-panel")
            .absolute()
            .top(px(32.))
            .right_0()
            .w(px(300.))
            .p(px(8.))
            .flex()
            .flex_col()
            .gap(px(6.))
            .bg(rgb(palette().panel))
            .border_1()
            .border_color(rgb(palette().border))
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(tabs);
        if custom {
            panel = panel.child("Drag the corner and edge handles on the canvas.");
        } else {
            panel = panel.child(div().child("Style").child(styles)).child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child("Direction")
                    .child(directions),
            );
        }
        for ((label, name), field) in [
            ("Warp value %", "text-warp-value"),
            ("Horizontal perspective %", "text-warp-h"),
            ("Vertical perspective %", "text-warp-v"),
        ]
        .into_iter()
        .zip(fields)
        .filter(|_| !custom)
        {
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
                            .w(px(70.))
                            .child(Input::new(field)),
                    ),
            );
        }
        let release_apply = apply.clone();
        let release = current.is_some().then(|| {
            button("text-warp-release".into(), "Release Warp", false).on_click(cx.listener(
                move |this, _, _, cx| {
                    release_apply(this, None);
                    cx.stop_propagation();
                    cx.notify();
                },
            ))
        });
        let panel = panel.child(
            div()
                .flex()
                .justify_end()
                .gap(px(4.))
                .children(release)
                .child(
                    button("text-warp-cancel".into(), "Cancel", false).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.text_warp = None;
                            cx.stop_propagation();
                            cx.notify();
                        },
                    )),
                )
                .child(
                    button("text-warp-confirm".into(), "Confirm", true).on_click(cx.listener(
                        move |this, _, _, cx| {
                            if let Some((warp, _)) = &this.text_warp
                                && warp.style == WarpStyle::Custom
                            {
                                apply(this, Some(warp.clamped()));
                            } else if let Some((warp, fields)) = &this.text_warp {
                                let [value, horizontal, vertical] =
                                    fields.each_ref().map(|field| {
                                        field.read(cx).value().trim().parse::<f64>().unwrap_or(0.)
                                    });
                                let warp = Warp {
                                    value,
                                    horizontal,
                                    vertical,
                                    ..*warp
                                }
                                .clamped();
                                apply(this, Some(warp));
                            }
                            cx.stop_propagation();
                            cx.notify();
                        },
                    )),
                ),
        );
        div()
            .relative()
            .child(toggle)
            .child(deferred(panel).with_priority(3))
    }
    /// Studio's curve, in the More panel: bends the draft along an arc in
    /// 15° steps (∪ bends the ends up), shown in the preview.
    pub(super) fn text_curve_control(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let step = |name: &'static str, label: &'static str, by: f64| {
            div()
                .id(name)
                .debug_selector(move || name.into())
                .px(px(6.))
                .py(px(3.))
                .border_1()
                .border_color(rgb(palette().border))
                .rounded(px(4.))
                .cursor_pointer()
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    let curve = (this.text_creation.curve + by).clamp(-360., 360.);
                    this.text_creation.set_curve(curve);
                    cx.stop_propagation();
                    cx.notify();
                }))
        };
        div()
            .flex()
            .items_center()
            .justify_between()
            .child("Curve")
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .child(step("text-curve-down", "∩", -15.))
                    .child(
                        div()
                            .w(px(40.))
                            .flex()
                            .justify_center()
                            .child(format!("{}°", self.text_creation.curve)),
                    )
                    .child(step("text-curve-up", "∪", 15.)),
            )
    }
    /// The text and the path or shape to attach it to, when exactly those
    /// two are selected and the text isn't on a path yet.
    pub(super) fn text_path_pair(&self) -> Option<(u64, u64)> {
        if self.text_creation.active
            || self.scene != Scene::Editor
            || self.composition_blocker().is_some()
        {
            return None;
        }
        let [
            SelectionTarget::Shape { id: a },
            SelectionTarget::Shape { id: b },
        ] = self.selection.observed.targets.as_slice()
        else {
            return None;
        };
        let shape = |id: &u64| self.document.shapes.iter().find(|s| s.id() == *id);
        match (shape(a)?, shape(b)?) {
            (text @ Shape::Text { spec, .. }, path) | (path, text @ Shape::Text { spec, .. })
                if spec.path.is_none()
                    && !matches!(path, Shape::Text { .. } | Shape::Bitmap { .. }) =>
            {
                Some((text.id(), path.id()))
            }
            _ => None,
        }
    }
    pub(super) fn text_detach_enabled(&self) -> bool {
        self.text_conversion_enabled()
            && self
                .selected_standalone_text()
                .is_some_and(|spec| spec.path.is_some())
    }
    /// Studio's "Attach text to path" and "Detach text from path".
    pub(super) fn attach_selected_text(&mut self, attach: bool) {
        let epoch = self.selection.observed.epoch;
        if attach {
            let Some((id, path_id)) = self.text_path_pair() else {
                self.message = Notice::info("Select one text and one path or shape first");
                return;
            };
            self.dispatch_selection(
                "attach_text_to_path",
                json!({"id": id, "path_id": path_id, "expected_selection_epoch": epoch}),
                Transition::Composed,
            );
        } else if self.text_detach_enabled() {
            self.dispatch_selection(
                "detach_text_from_path",
                json!({"id": self.selected, "expected_selection_epoch": epoch}),
                Transition::Composed,
            );
        } else {
            self.message = Notice::info("Select one text on a path first");
            return;
        }
        if self.message.is_empty() {
            self.message = if attach {
                Notice::done("Text attached to the path")
            } else {
                Notice::done("Text detached from its path")
            };
        }
    }
    /// Studio's "More": alignment, case, orientation, text layout, curve,
    /// letter spacing and leading.
    pub(super) fn text_more_control(
        &self,
        selected_spec: Option<&TextSpec>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        use lasercraft::text::{TextAlign, TextOrientation};
        let active = self.text_creation.active;
        let align = if active {
            Some(self.text_creation.align)
        } else {
            selected_spec.map(|spec| spec.align)
        };
        let toggle = div()
            .id("text-more-toggle")
            .debug_selector(|| "text-more-toggle".into())
            .h(px(28.))
            .px(px(6.))
            .flex()
            .items_center()
            .border_1()
            .border_color(rgb(palette().border))
            .cursor_pointer()
            .child("More ▾")
            .on_hover(Studio::hint(
                "Alignment, case, orientation, text layout, curve, letter spacing and leading",
                cx,
            ))
            .on_click(cx.listener(|this, _, _, cx| {
                if !this.text_creation.active {
                    this.start_selected_text_control(TextEntryControl::More, cx);
                } else if !this.text_creation.busy {
                    this.text_panel.toggle(TextDrawer::More);
                }
                cx.stop_propagation();
                cx.notify();
            }));
        let option = |name: &'static str, label: &'static str, chosen: bool| {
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
        let mut alignment = div().flex().gap(px(4.));
        for (choice, label, name) in [
            (TextAlign::Left, "Left", "text-align-left"),
            (TextAlign::Center, "Center", "text-align-center"),
            (TextAlign::Right, "Right", "text-align-right"),
        ] {
            alignment = alignment.child(option(name, label, align == Some(choice)).on_click(
                cx.listener(move |this, _, _, cx| {
                    this.text_creation.set_align(choice);
                    cx.stop_propagation();
                    cx.notify();
                }),
            ));
        }
        let uppercase = if active {
            Some(self.text_creation.uppercase)
        } else {
            selected_spec.map(|spec| spec.uppercase)
        };
        let mut case = div().flex().gap(px(4.));
        for (choice, label, name) in [
            (false, "Original", "text-case-original"),
            (true, "Uppercase", "text-case-upper"),
        ] {
            case = case.child(option(name, label, uppercase == Some(choice)).on_click(
                cx.listener(move |this, _, _, cx| {
                    this.text_creation.set_uppercase(choice);
                    cx.stop_propagation();
                    cx.notify();
                }),
            ));
        }
        // Studio's "Orientation": vertical lines run down, right to left.
        let orientation = active.then_some(self.text_creation.orientation);
        let mut orientations = div().flex().flex_wrap().gap(px(4.));
        for (choice, label, name) in [
            (
                TextOrientation::Horizontal,
                "Horizontal",
                "text-orientation-horizontal",
            ),
            (
                TextOrientation::VerticalMixed,
                "Vertical (Auto)",
                "text-orientation-mixed",
            ),
            (
                TextOrientation::VerticalSideways,
                "Vertical (Rotated)",
                "text-orientation-sideways",
            ),
            (
                TextOrientation::VerticalUpright,
                "Vertical (Upright)",
                "text-orientation-upright",
            ),
        ] {
            orientations =
                orientations.child(option(name, label, orientation == Some(choice)).on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.text_creation.set_orientation(choice);
                        cx.stop_propagation();
                        cx.notify();
                    }),
                ));
        }
        // Studio's "Text layout": a fixed width or box takes the size of the
        // text box as it is drawn now.
        let mode = |text_box: &TextBox| match text_box {
            TextBox::AutoWidth => 0,
            TextBox::AutoHeight { .. } => 1,
            TextBox::AutoFit { .. } => 2,
        };
        let current = active.then(|| mode(&self.text_creation.text_box));
        let drawn = self
            .text_preview_layout
            .as_ref()
            .and_then(|(layout, _)| layout.box_mm());
        let mut layout_modes = div().flex().gap(px(4.));
        for (choice, label, name) in [
            (
                Some(TextBox::AutoWidth),
                "Auto width",
                "text-box-auto-width",
            ),
            (
                drawn.map(|(width_mm, _)| TextBox::AutoHeight { width_mm }),
                "Auto height",
                "text-box-auto-height",
            ),
            (
                drawn.map(|(width_mm, height_mm)| TextBox::AutoFit {
                    width_mm,
                    height_mm,
                }),
                "Auto fit",
                "text-box-auto-fit",
            ),
        ] {
            let chosen = choice.is_some_and(|choice| current == Some(mode(&choice)));
            layout_modes = layout_modes.child(option(name, label, chosen).on_click(cx.listener(
                move |this, _, _, cx| {
                    if let Some(choice) = choice
                        && mode(&choice) != mode(&this.text_creation.text_box)
                    {
                        this.text_creation.set_text_box(choice);
                    }
                    cx.stop_propagation();
                    cx.notify();
                },
            )));
        }
        // Text on a path follows its path instead of curving, at auto width.
        let on_path = matches!(
            &self.text_creation.intent,
            text_creation_ui::TextIntent::Edit { original, .. } if original.path.is_some()
        );
        let row = |label: &'static str, field: AnyElement| {
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .child(label)
                .child(div().w(px(70.)).child(field))
        };
        div().relative().child(toggle).when(
            active && self.text_panel.is_open(TextDrawer::More),
            |control| {
                control.child(
                    deferred(
                        div()
                            .id("text-more-panel")
                            .absolute()
                            .top(px(32.))
                            .left_0()
                            .w(px(250.))
                            .p(px(8.))
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .bg(rgb(palette().panel))
                            .border_1()
                            .border_color(rgb(palette().border))
                            .occlude()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child("Alignment")
                                    .child(alignment),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child("Case")
                                    .child(case),
                            )
                            .when(!on_path, |panel| {
                                panel
                                    .child(div().child("Orientation").child(orientations))
                                    .child(div().child("Text layout").child(layout_modes))
                                    .child(self.text_curve_control(cx))
                            })
                            .child(self.text_variable_section(cx))
                            .child(row(
                                "Letter spacing",
                                self.text_creation_input(4, cx).into_any_element(),
                            ))
                            .child(row(
                                "Leading",
                                self.text_creation_input(5, cx).into_any_element(),
                            ))
                            .child(
                                div()
                                    .text_color(rgb(palette().text_muted))
                                    .child("Spacing and leading in tenths of an em, -20 to 100"),
                            ),
                    )
                    .with_priority(3),
                )
            },
        )
    }
    pub(super) fn text_style_list(
        &self,
        family: Option<&str>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mut choices = div()
            .id("text-style-list")
            .absolute()
            .top(px(32.))
            .left_0()
            .w(px(280.))
            .max_h(px(160.))
            .overflow_y_scroll()
            .bg(rgb(palette().panel))
            .border_1()
            .border_color(rgb(palette().border))
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        for (index, choice) in self.text_creation.fonts.iter().enumerate() {
            if Some(choice.family.as_str()) != family {
                continue;
            }
            choices = choices.child(
                div()
                    .id(SharedString::from(format!("text-style-{index}")))
                    .px(px(8.))
                    .py(px(5.))
                    .cursor_pointer()
                    .child(text_creation_ui::font_row_label(
                        &self.text_creation.fonts,
                        index,
                    ))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.text_creation.busy {
                            this.text_creation.font_index = Some(index);
                            this.text_creation.error = None;
                            this.text_panel.close(TextDrawer::Styles);
                        }
                        cx.stop_propagation();
                        cx.notify();
                    })),
            );
        }
        choices
    }
    pub(super) fn text_font_drawer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut list = div()
            .id("text-font-list")
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll();
        let fonts = &self.text_creation.fonts;
        let current = self
            .text_creation
            .font_index
            .and_then(|index| fonts.get(index));
        let used: Vec<String> = self
            .document
            .shapes
            .iter()
            .filter_map(|shape| match shape {
                Shape::Text { spec, .. } => Some(spec.font.family.clone()),
                _ => None,
            })
            .collect();
        let sections = text_creation_ui::drawer_sections(
            fonts,
            &self.text_panel.font_search,
            &self.favorite_fonts,
            &used,
        );
        let headed = sections.len() > 1;
        for (heading, rows) in sections {
            if headed {
                list = list.child(
                    div()
                        .px(px(12.))
                        .pt(px(8.))
                        .pb(px(2.))
                        .text_color(rgb(palette().text_muted))
                        .child(heading),
                );
            }
            for index in rows {
                let family = fonts[index].family.clone();
                let chosen = current.is_some_and(|font| font.family == family);
                let starred = self.favorite_fonts.contains(&family);
                list = list.child(
                    div()
                        .id(SharedString::from(format!("text-font-{index}")))
                        .debug_selector(move || format!("text-font-{index}"))
                        .px(px(12.))
                        .py(px(5.))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .when(chosen, |row| row.bg(rgb(palette().accent_soft)))
                        .child(if chosen { "✓" } else { " " })
                        .child(
                            div()
                                .flex_1()
                                .font_family(family.clone())
                                .text_size(px(15.))
                                .child(family.clone()),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!("text-font-star-{index}")))
                                .debug_selector(move || format!("text-font-star-{index}"))
                                .px(px(4.))
                                .text_color(rgb(if starred {
                                    0xe0a100
                                } else {
                                    palette().text_faint
                                }))
                                .child(if starred { "★" } else { "☆" })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.save_preference(
                                        "set_font_favorite",
                                        json!({"family":family,"favorite":!starred}),
                                        if starred {
                                            "Removed from favourite fonts"
                                        } else {
                                            "Added to favourite fonts"
                                        },
                                        cx,
                                    );
                                    cx.stop_propagation();
                                })),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !this.text_creation.busy {
                                // Keep the chosen style when its family is picked again.
                                let same = this
                                    .text_creation
                                    .font_index
                                    .and_then(|i| this.text_creation.fonts.get(i))
                                    .is_some_and(|font| {
                                        font.family == this.text_creation.fonts[index].family
                                    });
                                if !same {
                                    this.text_creation.font_index = Some(index);
                                }
                                this.text_creation.error = None;
                                this.text_panel.close(TextDrawer::Fonts);
                            }
                            cx.stop_propagation();
                            cx.notify();
                        })),
                );
            }
        }
        div()
            .absolute()
            .top(px(self.topbar_height()))
            .bottom(px(0.))
            .left(px(52.))
            .w(px(300.))
            .bg(rgb(palette().panel))
            .border_r_1()
            .border_color(rgb(palette().border))
            .flex()
            .flex_col()
            .id("text-font-drawer")
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .h(px(48.))
                    .px(px(12.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child("Fonts")
                    .child(
                        div()
                            .id("text-font-close")
                            .cursor_pointer()
                            .child("✕")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.text_panel.close(TextDrawer::Fonts);
                                cx.stop_propagation();
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .px(px(12.))
                    .text_color(rgb(palette().text_muted))
                    .child("Local Fonts"),
            )
            .child(
                div()
                    .id("text-font-search-row")
                    .debug_selector(|| "text-font-search-row".into())
                    .mx(px(12.))
                    .my(px(8.))
                    .px(px(8.))
                    .py(px(5.))
                    .border_1()
                    .border_color(rgb(palette().border))
                    .rounded(px(5.))
                    .child(Input::new(
                        self.text_font_search_input
                            .as_ref()
                            .expect("font search input"),
                    )),
            )
            .child(list)
    }
}
