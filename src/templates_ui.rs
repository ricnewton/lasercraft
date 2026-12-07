//! Small offline starter picker. Additions use the ordinary guarded SVG import.
use super::*;
gpui::actions!(templates, [TemplateNext, TemplatePrevious]);
pub(super) fn key_bindings() -> [KeyBinding; 2] {
    [
        KeyBinding::new("tab", TemplateNext, Some("Templates")),
        KeyBinding::new("shift-tab", TemplatePrevious, Some("Templates")),
    ]
}
impl Studio {
    fn advance_template_focus(&self, reverse: bool, window: &mut Window, cx: &mut Context<Self>) {
        let controls = &self.template_controls;
        let current = controls
            .iter()
            .position(|control| control.is_focused(window));
        let next = match current {
            Some(index) if reverse => (index + controls.len() - 1) % controls.len(),
            Some(index) => (index + 1) % controls.len(),
            None if reverse => controls.len() - 1,
            None => 0,
        };
        controls[next].focus(window, cx);
    }
    pub(super) fn open_templates(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.template_controls.is_empty() {
            self.template_controls = (0..=lasercraft::templates::TEMPLATES.len())
                .map(|_| cx.focus_handle())
                .collect();
        }
        self.templates_open = true;
        self.shape_menu_open = false;
        let focus = self
            .templates_focus
            .get_or_insert_with(|| cx.focus_handle());
        focus.focus(window, cx);
    }
    fn add_template(&mut self, index: usize, cx: &mut Context<Self>) {
        self.cancel_clipboard();
        self.cancel_process_intent();
        self.process_tip_open = None;
        // Close first so a refusal shows in the status bar, not behind the panel.
        self.templates_open = false;
        if let Some(reason) = self.file_action_blocker(FileAction::Import) {
            self.message = Notice::info(reason);
            return;
        }
        let template = &lasercraft::templates::TEMPLATES[index];
        let guard = self.guard();
        let request = CommandRequest {
            command: cmd::Command::ImportSvgDesign(cmd::SvgDesignArgs {
                svg: template.svg.into(),
                unit_profile: None,
            }),
            expected_document_id: Some(guard.document_id.clone()),
            expected_revision: Some(guard.revision),
            discard_document_id: None,
        };
        self.run_file_request(FileAction::Import, guard, request, cx);
    }
    pub(super) fn templates_overlay(
        &self,
        viewport: Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mut panel = div().w(px(580.)).max_h(viewport.height - px(48.)).p(px(20.))
            .bg(rgb(palette().panel)).rounded(px(10.)).flex().flex_col().gap(px(12.))
            .id("templates-panel").overflow_y_scroll().when_some(self.templates_focus.as_ref(), |panel, focus| panel.track_focus(focus))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(div().flex().justify_between().child("Templates")
                .child(div().id("templates-close").track_focus(&self.template_controls[0]).tab_stop(true).focus_visible(|s| s.bg(rgb(palette().accent_soft))).cursor_pointer().child("Close")
                    .on_click(cx.listener(|this, _, _, cx| { this.templates_open = false; cx.notify(); }))))
            .child(div().text_size(px(12.)).text_color(rgb(palette().text_muted)).child("Editable starters added to this canvas. Existing artwork stays; Undo removes the addition. All paths start as Score. Ungroup to set individual operations; choose material before Process. Fabrication and fit are unqualified."));
        for (index, template) in lasercraft::templates::TEMPLATES.iter().enumerate() {
            static PREVIEWS: std::sync::OnceLock<Vec<std::sync::Arc<Image>>> =
                std::sync::OnceLock::new();
            let preview = PREVIEWS.get_or_init(|| {
                lasercraft::templates::TEMPLATES
                    .iter()
                    .map(|t| {
                        std::sync::Arc::new(Image::from_bytes(ImageFormat::Png, t.preview.to_vec()))
                    })
                    .collect()
            })[index]
                .clone();
            // The whole card adds the template, like a Studio template tile.
            panel = panel.child(
                div()
                    .id(SharedString::from(format!("template-add-{}", template.id)))
                    .debug_selector(move || format!("template-add-{}", template.id))
                    .track_focus(&self.template_controls[index + 1])
                    .tab_stop(true)
                    .focus_visible(|s| s.border_color(rgb(0x1769aa)))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(0xf2f7fd)).border_color(rgb(0x8fb8e0)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.add_template(index, cx);
                        cx.notify();
                    }))
                    .flex()
                    .gap(px(14.))
                    .p(px(10.))
                    .border_1()
                    .border_color(rgb(palette().border))
                    .rounded(px(6.))
                    .child(
                        img(preview)
                            .w(px(118.))
                            .flex_shrink_0()
                            .h(px(85.))
                            .object_fit(ObjectFit::Contain),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .child(template.name)
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .whitespace_normal()
                                    .text_color(rgb(palette().text_muted))
                                    .child(template.description),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(rgb(0x1769aa))
                                    .child("Add to canvas"),
                            ),
                    ),
            );
        }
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
            .on_action(cx.listener(|this, _: &TemplateNext, window, cx| {
                this.advance_template_focus(false, window, cx);
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|this, _: &TemplatePrevious, window, cx| {
                this.advance_template_focus(true, window, cx);
                cx.stop_propagation();
            }))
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
                cx.stop_propagation();
                cx.notify();
            }))
            .child(panel)
    }
}
