//! "Trace image": a small dialog for the selected image. Tracing runs on the
//! background executor; `trace_bitmap` then inserts the result under the
//! dialog's document, revision and selection guards.
use super::*;
use lasercraft::trace::{TraceMode, TraceOptions};

/// The dialog's choices for one image; the action rechecks the selection.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct TraceDialog {
    pub bitmap: u64,
    pub selection_epoch: u64,
    pub options: TraceOptions,
    /// The trace is running; the dialog's choices are fixed until it ends.
    pub tracing: bool,
}

impl Studio {
    pub(super) fn trace_enabled(&self) -> bool {
        self.active_bitmap().is_some() && self.composition_blocker().is_none()
    }
    pub(super) fn open_trace_dialog(&mut self) {
        if !self.trace_enabled() || self.trace_dialog.is_some_and(|d| d.tracing) {
            self.message = Notice::info("Select one image first");
            return;
        }
        self.trace_dialog = Some(TraceDialog {
            bitmap: self.selected,
            selection_epoch: self.selection.observed.epoch,
            options: TraceOptions::default(),
            tracing: false,
        });
    }
    fn confirm_trace(&mut self, cx: &mut Context<Self>) {
        let Some(dialog) = self.trace_dialog.as_mut().filter(|d| !d.tracing) else {
            return;
        };
        let asset = self.document.shapes.iter().find_map(|shape| match shape {
            Shape::Bitmap { id, asset, .. } if *id == dialog.bitmap => asset.asset().ok().cloned(),
            _ => None,
        });
        let Some(asset) = asset else {
            self.trace_dialog = None;
            self.message = Notice::info("Select one image first");
            return;
        };
        dialog.tracing = true;
        let running = *dialog;
        let origin = (self.metadata.document_id.clone(), self.metadata.revision);
        self.message = Notice::progress("Tracing image…");
        cx.spawn(async move |view, cx| {
            let traced = cx
                .background_executor()
                .spawn(async move { lasercraft::trace::trace(&asset, running.options) })
                .await;
            let _ = view.update(cx, |studio, cx| {
                studio.finish_trace(running, origin, traced);
                cx.notify();
            });
        })
        .detach();
    }
    fn finish_trace(
        &mut self,
        running: TraceDialog,
        (document_id, revision): (String, u64),
        traced: Result<lasercraft::compound::CompoundOutline, lasercraft::trace::TraceError>,
    ) {
        // Cancelled, or replaced by another dialog: drop the result.
        if self.trace_dialog != Some(running) {
            return;
        }
        self.trace_dialog = None;
        if self.metadata.document_id != document_id || self.metadata.revision != revision {
            self.message = Notice::warning("The design changed while tracing; nothing was added");
            return;
        }
        let outline = match traced {
            Ok(outline) => outline,
            Err(error) => {
                self.message = Notice::error(error.to_string());
                return;
            }
        };
        self.message.clear();
        self.dispatch_selection_command(
            cmd::Command::TraceBitmap(cmd::TraceBitmapArgs {
                id: running.bitmap,
                options: running.options,
                traced: Some(std::sync::Arc::new(outline)),
                expected_selection_epoch: Some(running.selection_epoch),
            }),
            Transition::Composed,
        );
        if self.message.is_empty() {
            self.message = Notice::done("Image traced; the new path is selected");
        }
    }
    pub(super) fn trace_overlay(&self, cx: &mut Context<Self>) -> Div {
        let Some(dialog) = self.trace_dialog else {
            return div();
        };
        let options = dialog.options;
        let edit = |change: fn(&mut TraceOptions)| {
            cx.listener(move |this: &mut Self, _: &ClickEvent, _, cx| {
                if let Some(dialog) = this.trace_dialog.as_mut().filter(|d| !d.tracing) {
                    change(&mut dialog.options);
                }
                cx.notify();
            })
        };
        let chip = |id: &'static str, label: &'static str, on: bool| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .px(px(12.))
                .py(px(6.))
                .rounded(px(5.))
                .border_1()
                .border_color(rgb(if on {
                    palette().success
                } else {
                    palette().border
                }))
                .bg(rgb(if on {
                    palette().success_soft
                } else {
                    palette().panel
                }))
                .cursor_pointer()
                .child(label)
        };
        let row = |label: &'static str| {
            div().flex().items_center().gap(px(8.)).child(
                div()
                    .w(px(110.))
                    .text_color(rgb(palette().text_muted))
                    .child(label),
            )
        };
        div()
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x11182766))
            .child(
                div()
                    .id("trace-dialog")
                    .w(px(400.))
                    .p(px(22.))
                    .flex()
                    .flex_col()
                    .gap(px(14.))
                    .bg(rgb(palette().panel))
                    .rounded(px(10.))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(div().text_size(px(17.)).child("Trace image"))
                    .child(div().text_size(px(12.)).text_color(rgb(palette().text_muted)).child(
                        "Adds a path over the image. The image stays; Undo removes the path.",
                    ))
                    .child(
                        row("Type")
                            .child(
                                chip(
                                    "trace-outline",
                                    "Outline",
                                    options.mode == TraceMode::Outline,
                                )
                                .on_click(edit(|o| o.mode = TraceMode::Outline)),
                            )
                            .child(
                                chip(
                                    "trace-centerline",
                                    "Centre line",
                                    options.mode == TraceMode::Centerline,
                                )
                                .on_click(edit(|o| o.mode = TraceMode::Centerline)),
                            ),
                    )
                    .child(
                        row("Threshold")
                            .child(
                                chip("trace-threshold-down", "−", false).on_click(edit(|o| {
                                    o.threshold = o.threshold.saturating_sub(16)
                                })),
                            )
                            .child(
                                div()
                                    .id("trace-threshold")
                                    .w(px(36.))
                                    .text_center()
                                    .child(options.threshold.to_string()),
                            )
                            .child(
                                chip("trace-threshold-up", "+", false).on_click(edit(|o| {
                                    o.threshold = o.threshold.saturating_add(16)
                                })),
                            ),
                    )
                    .child(
                        row("Trace").child(
                            chip("trace-invert", "Light areas", options.invert)
                                .on_click(edit(|o| o.invert = !o.invert)),
                        ),
                    )
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap(px(12.))
                            .child(chip("trace-cancel", "Cancel", false).on_click(cx.listener(
                                |this, _, _, cx| {
                                    this.trace_dialog = None;
                                    cx.notify();
                                },
                            )))
                            .child(
                                div()
                                    .id("trace-confirm")
                                    .debug_selector(|| "trace-confirm".into())
                                    .px(px(16.))
                                    .py(px(6.))
                                    .rounded(px(5.))
                                    .bg(rgb(palette().primary))
                                    .text_color(rgb(palette().on_accent))
                                    .cursor_pointer()
                                    .child(if dialog.tracing {
                                        "Tracing…"
                                    } else {
                                        "Trace"
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.confirm_trace(cx);
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
    }
}
