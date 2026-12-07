//! QR codes and barcodes (Studio's Applications › Generator › Barcode): the
//! rail button places one in the middle of the canvas, and a small bar edits
//! the selected code's kind, data and inversion through `set_code`.
use super::*;
use lasercraft::code::{CodeKind, CodeSpec, EcLevel};

impl Studio {
    pub(super) fn selected_code(&self) -> Option<(u64, &CodeSpec)> {
        let [SelectionTarget::Shape { id }] = self.selection.observed.targets.as_slice() else {
            return None;
        };
        self.document.shapes.iter().find_map(|shape| match shape {
            Shape::Code { id: code, spec, .. } if code == id => Some((*id, spec)),
            _ => None,
        })
    }

    pub(super) fn add_code(&mut self) {
        if let Some(reason) = self.composition_blocker() {
            self.message = Notice::info(reason);
            return;
        }
        self.change_draw_tool(Tool::Select);
        let spec = CodeSpec {
            kind: CodeKind::Qr,
            data: "https://example.com".into(),
            ec_level: EcLevel::M,
            invert: false,
        };
        self.dispatch_selection(
            "add_code",
            json!({
                "spec": spec,
                "center": {"x": self.document.width_mm / 2., "y": self.document.height_mm / 2.},
                "width_mm": 30.0,
                "expected_selection_epoch": self.selection.observed.epoch,
            }),
            Transition::Composed,
        );
    }

    fn edit_code(&mut self, change: impl FnOnce(&mut CodeSpec)) {
        if let Some(reason) = self.composition_blocker() {
            self.message = Notice::info(reason);
            return;
        }
        let Some((id, spec)) = self.selected_code() else {
            return;
        };
        let mut spec = spec.clone();
        change(&mut spec);
        self.dispatch_selection(
            "set_code",
            json!({"id": id, "spec": spec, "expected_selection_epoch": self.selection.observed.epoch}),
            Transition::Composed,
        );
    }

    /// Keep the data field showing the selected code's data, unless the user
    /// is typing in it.
    pub(super) fn ensure_code_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = self
            .code_input
            .get_or_insert_with(|| {
                let input = cx.new(|cx| {
                    InputState::new(window, cx)
                        .validate(|text, _| text.chars().count() <= lasercraft::code::MAX_CODE_DATA)
                });
                self.code_subscriptions.push(cx.subscribe_in(
                    &input,
                    window,
                    |this: &mut Studio, input, event, _, cx| {
                        if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                            let data = input.read(cx).value().to_string();
                            if this.selected_code().is_some_and(|(_, s)| s.data != data) {
                                this.edit_code(|spec| spec.data = data);
                            }
                            cx.notify();
                        }
                    },
                ));
                input
            })
            .clone();
        let Some(data) = self.selected_code().map(|(_, spec)| spec.data.clone()) else {
            return;
        };
        if !input.read(cx).focus_handle(cx).is_focused(window)
            && input.read(cx).value().as_ref() != data
        {
            input.update(cx, |state, cx| state.set_value(data, window, cx));
        }
    }

    pub(super) fn code_bar(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let (_, spec) = self.selected_code()?;
        let input = self.code_input.clone()?;
        let chip = |id: String, label: &'static str, on: bool| {
            div()
                .id(SharedString::from(id.clone()))
                .debug_selector(move || id.clone())
                .px(px(6.))
                .py(px(3.))
                .rounded(px(4.))
                .cursor_pointer()
                .bg(rgb(if on {
                    palette().accent_soft
                } else {
                    palette().panel
                }))
                .text_color(rgb(if on { palette().accent } else { palette().text }))
                .hover(|style| style.bg(rgb(palette().accent_soft)))
                .child(label)
        };
        let mut bar = div()
            .id("code-bar")
            .h(px(30.))
            .flex()
            .items_center()
            .gap(px(4.));
        for (i, kind) in CodeKind::ALL.into_iter().enumerate() {
            bar = bar.child(
                chip(format!("code-kind-{i}"), kind.label(), spec.kind == kind).on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.edit_code(|spec| spec.kind = kind);
                        cx.notify();
                    }),
                ),
            );
        }
        Some(
            bar.child(
                div()
                    .id("code-data")
                    .debug_selector(|| "code-data".into())
                    .w(px(150.))
                    .h(px(25.))
                    .border_1()
                    .border_color(rgb(palette().border))
                    .rounded(px(4.))
                    .px(px(4.))
                    .cursor_text()
                    .child(Input::new(&input)),
            )
            .child(
                chip("code-invert".into(), "Invert", spec.invert).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.edit_code(|spec| spec.invert = !spec.invert);
                        cx.notify();
                    },
                )),
            ),
        )
    }
}
