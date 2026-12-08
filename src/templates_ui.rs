//! The template browser: picture tiles in categories, with search and a
//! recently used row. A starter's options and Add sit beside the tiles; a
//! generator tile opens its own options. Additions use the ordinary guarded
//! SVG import.
use super::*;
use lasercraft::templates::{Category, Kind, TEMPLATES, Template};

pub(super) struct TemplateBrowser {
    pub(super) search: Entity<InputState>,
    _search_changed: Subscription,
    /// None shows every category.
    category: Option<Category>,
    selected: Option<&'static Template>,
    inputs: Vec<Entity<InputState>>,
    pub(super) error: Option<String>,
}

fn previews() -> &'static [std::sync::Arc<Image>] {
    static PREVIEWS: std::sync::OnceLock<Vec<std::sync::Arc<Image>>> = std::sync::OnceLock::new();
    PREVIEWS.get_or_init(|| {
        TEMPLATES
            .iter()
            .map(|t| std::sync::Arc::new(Image::from_bytes(ImageFormat::Svg, t.preview().into())))
            .collect()
    })
}

impl Studio {
    pub(super) fn open_templates(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.template_browser.is_none() {
            let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search templates"));
            let subscription = cx.subscribe_in(&search, window, |_, _, event, _, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            });
            self.template_browser = Some(TemplateBrowser {
                search,
                _search_changed: subscription,
                category: None,
                selected: None,
                inputs: Vec::new(),
                error: None,
            });
        }
        self.templates_open = true;
        self.shape_menu_open = false;
        let focus = self
            .templates_focus
            .get_or_insert_with(|| cx.focus_handle());
        focus.focus(window, cx);
    }

    /// Shows the template first in the recent row at once and saves it.
    fn used_template(&mut self, template: &'static Template, cx: &mut Context<Self>) {
        self.recent_templates.retain(|id| id != template.id);
        self.recent_templates.insert(0, template.id.to_owned());
        self.recent_templates
            .truncate(lasercraft::app_preferences::MAX_RECENT_TEMPLATES);
        // Remembering it is best effort: a session without saved preferences
        // keeps the row for this run only.
        let handle = self.handle.clone();
        let id = template.id;
        cx.background_executor()
            .spawn(async move { handle.action("use_template", json!({"id": id}), false) })
            .detach();
    }

    /// A starter shows its options; a generator closes the browser and
    /// opens its own.
    fn pick_template(
        &mut self,
        template: &'static Template,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match &template.kind {
            Kind::Drawing { .. } => {
                let inputs = template
                    .defaults()
                    .into_iter()
                    .map(|value| {
                        cx.new(|cx| {
                            let mut state = InputState::new(window, cx);
                            state.set_value(value.to_string(), window, cx);
                            state
                        })
                    })
                    .collect();
                if let Some(browser) = &mut self.template_browser {
                    browser.selected = Some(template);
                    browser.inputs = inputs;
                    browser.error = None;
                }
            }
            Kind::Generator(make) => {
                self.templates_open = false;
                self.used_template(template, cx);
                self.open_generator(make(), window, cx);
            }
            Kind::MaterialTest => {
                self.templates_open = false;
                self.used_template(template, cx);
                self.open_material_test(false, window, cx);
            }
        }
    }

    fn add_template(&mut self, cx: &mut Context<Self>) {
        let Some(browser) = &mut self.template_browser else {
            return;
        };
        let Some(template) = browser.selected else {
            return;
        };
        let svg = template
            .params()
            .iter()
            .zip(&browser.inputs)
            .map(|(param, input)| {
                (input.read(cx).value().trim().parse::<f64>())
                    .map_err(|_| format!("Enter a number for {}", param.label))
            })
            .collect::<Result<Vec<_>, _>>()
            .and_then(|values| template.svg(&values));
        let svg = match svg {
            Ok(svg) => svg,
            Err(error) => {
                browser.error = Some(error);
                return;
            }
        };
        self.cancel_clipboard();
        self.cancel_process_intent();
        self.process_tip_open = None;
        // Close first so a refusal shows in the status bar, not behind the panel.
        self.templates_open = false;
        if let Some(reason) = self.file_action_blocker(FileAction::Import) {
            self.message = Notice::info(reason);
            return;
        }
        self.used_template(template, cx);
        let guard = self.guard();
        let request = CommandRequest {
            command: cmd::Command::ImportSvgDesign(cmd::SvgDesignArgs {
                svg,
                unit_profile: None,
            }),
            expected_document_id: Some(guard.document_id.clone()),
            expected_revision: Some(guard.revision),
            discard_document_id: None,
        };
        self.run_file_request(FileAction::Import, guard, request, cx);
    }

    fn template_tile(
        &self,
        index: usize,
        id_prefix: &str,
        selected: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let template = &TEMPLATES[index];
        let id = format!("{id_prefix}{}", template.id);
        div()
            .id(SharedString::from(id.clone()))
            .debug_selector(move || id.clone())
            .w(px(112.))
            .p(px(6.))
            .flex()
            .flex_col()
            .gap(px(4.))
            .border_1()
            .border_color(rgb(if selected {
                palette().accent
            } else {
                palette().border
            }))
            .rounded(px(6.))
            .cursor_pointer()
            .hover(|s| s.bg(rgb(palette().accent_soft)))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.pick_template(&TEMPLATES[index], window, cx);
                cx.notify();
            }))
            .child(
                img(previews()[index].clone())
                    .w(px(98.))
                    .h(px(70.))
                    .bg(rgb(0xffffff))
                    .object_fit(ObjectFit::Contain),
            )
            .child(
                div()
                    .text_size(px(11.))
                    .whitespace_normal()
                    .child(template.name),
            )
    }

    /// The selected starter's description, options and Add.
    fn template_options(&self, browser: &TemplateBrowser, cx: &mut Context<Self>) -> Div {
        let muted = |text: &'static str| {
            div()
                .text_size(px(12.))
                .whitespace_normal()
                .text_color(rgb(palette().text_muted))
                .child(text)
        };
        let pane = div()
            .w(px(220.))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap(px(8.));
        let Some(template) = browser.selected else {
            return pane.child(muted(
                "Pick a template to see its options. Each path starts as Cut, Score or \
                 Engrave: pick a material, then Process. Existing artwork stays; Undo \
                 removes the addition.",
            ));
        };
        let mut pane = pane
            .child(div().text_size(px(14.)).child(template.name))
            .child(muted(template.description));
        for (index, (param, input)) in template.params().iter().zip(&browser.inputs).enumerate() {
            pane = pane.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .text_size(px(12.))
                    .child(
                        div()
                            .text_color(rgb(palette().text_muted))
                            .child(param.label),
                    )
                    .child(
                        div()
                            .debug_selector(move || format!("template-field-{index}"))
                            .h(px(28.))
                            .border_1()
                            .border_color(rgb(palette().border))
                            .px(px(4.))
                            .child(Input::new(input)),
                    ),
            );
        }
        pane.when_some(browser.error.clone(), |pane, error| {
            pane.child(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(palette().danger))
                    .child(error),
            )
        })
        .child(
            div()
                .id("template-add")
                .debug_selector(|| "template-add".into())
                .px(px(14.))
                .py(px(5.))
                .rounded(px(5.))
                .border_1()
                .border_color(rgb(palette().accent))
                .text_color(rgb(palette().accent))
                .cursor_pointer()
                .child("Add to canvas")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.add_template(cx);
                    cx.notify();
                })),
        )
    }

    pub(super) fn templates_overlay(
        &self,
        viewport: Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let browser = self.template_browser.as_ref();
        let query = browser
            .map(|b| b.search.read(cx).value().trim().to_lowercase())
            .unwrap_or_default();
        let category = browser.and_then(|b| b.category);
        let selected = browser.and_then(|b| b.selected).map(|t| t.id);
        let chip = |id: String, label: &'static str, on: bool| {
            div()
                .id(SharedString::from(id.clone()))
                .debug_selector(move || id.clone())
                .px(px(10.))
                .py(px(3.))
                .rounded(px(4.))
                .border_1()
                .border_color(rgb(if on {
                    palette().accent
                } else {
                    palette().border
                }))
                .text_size(px(12.))
                .cursor_pointer()
                .child(label)
        };
        let mut chips = div().flex().flex_wrap().gap(px(6.)).child(
            chip("template-category-all".into(), "All", category.is_none()).on_click(cx.listener(
                |this, _, _, cx| {
                    if let Some(b) = &mut this.template_browser {
                        b.category = None;
                    }
                    cx.notify();
                },
            )),
        );
        for c in Category::ALL {
            chips = chips.child(
                chip(
                    format!("template-category-{}", c.label().to_lowercase()),
                    c.label(),
                    category == Some(c),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(b) = &mut this.template_browser {
                        b.category = Some(c);
                    }
                    cx.notify();
                })),
            );
        }
        let shown = |t: &Template| {
            category.is_none_or(|c| t.category == c)
                && (query.is_empty()
                    || [t.name, t.description, t.category.label()]
                        .iter()
                        .any(|text| text.to_lowercase().contains(&query)))
        };
        let mut tiles = div().flex().flex_wrap().gap(px(8.));
        let mut any = false;
        for (index, template) in TEMPLATES.iter().enumerate() {
            if shown(template) {
                any = true;
                tiles = tiles.child(self.template_tile(
                    index,
                    "template-",
                    selected == Some(template.id),
                    cx,
                ));
            }
        }
        let mut list = div()
            .id("templates-list")
            .flex_1()
            .min_w_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(8.));
        if query.is_empty() && category.is_none() && !self.recent_templates.is_empty() {
            let mut recent = div().flex().gap(px(8.));
            for id in &self.recent_templates {
                if let Some(index) = TEMPLATES.iter().position(|t| t.id == *id) {
                    recent = recent.child(self.template_tile(index, "template-recent-", false, cx));
                }
            }
            list = list
                .child(div().text_size(px(12.)).child("Recently used"))
                .child(recent)
                .child(div().text_size(px(12.)).child("All templates"));
        }
        list = list.child(if any {
            tiles
        } else {
            div()
                .text_size(px(12.))
                .text_color(rgb(palette().text_muted))
                .child("No template matches")
        });
        let panel = div()
            .w(px(820.))
            .h(viewport.height - px(48.))
            .max_h(px(720.))
            .p(px(20.))
            .bg(rgb(palette().panel))
            .rounded(px(10.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .id("templates-panel")
            .when_some(self.templates_focus.as_ref(), |panel, focus| {
                panel.track_focus(focus)
            })
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div().flex().justify_between().child("Templates").child(
                    div()
                        .id("templates-close")
                        .debug_selector(|| "templates-close".into())
                        .cursor_pointer()
                        .child("Close")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.templates_open = false;
                            cx.notify();
                        })),
                ),
            )
            .when_some(browser, |panel, browser| {
                panel.child(
                    div()
                        .debug_selector(|| "template-search".into())
                        .h(px(28.))
                        .border_1()
                        .border_color(rgb(palette().border))
                        .px(px(4.))
                        .child(Input::new(&browser.search)),
                )
            })
            .child(chips)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .gap(px(16.))
                    .child(list)
                    .when_some(browser, |row, browser| {
                        row.child(self.template_options(browser, cx))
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
            .id("templates-backdrop")
            .key_context("Templates")
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.templates_open = false;
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    this.templates_open = false;
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .child(panel)
    }
}
