//! Side panels on either side of the canvas: show, hide and swap them from
//! the View menu (Ctrl+B, Ctrl+Alt+B) or their own buttons; the layout is
//! saved as an application preference.
use super::*;
use lasercraft::panels::{PanelLayout, Side};

impl Studio {
    /// The panels on `side`, in order from the rail outwards.
    pub(super) fn side_panels(&self, side: Side, cx: &mut Context<Self>) -> Vec<Div> {
        self.panels
            .on(side)
            .map(|panel| {
                let home = panel.home() == side;
                let element = match panel {
                    Panel::Objects => self.objects_panel(cx),
                    Panel::Properties if self.panels.is_open(panel) => self.inspector(cx),
                    Panel::Properties => self.properties_strip(cx),
                };
                // Keep the divider on the side that faces the canvas.
                match (home, side) {
                    (true, _) => element,
                    (false, Side::Left) => element.border_l_0().border_r_1(),
                    (false, Side::Right) => element.border_r_0().border_l_1(),
                }
            })
            .collect()
    }

    fn properties_strip(&self, cx: &mut Context<Self>) -> Div {
        let toward_canvas = match self.panels.side(Panel::Properties) {
            Side::Right => "‹",
            Side::Left => "›",
        };
        div()
            .w(px(lasercraft::panels::COLLAPSED_WIDTH))
            .flex_shrink_0()
            .h_full()
            .bg(rgb(palette().panel))
            .border_l_1()
            .border_color(rgb(palette().border))
            .flex()
            .flex_col()
            .items_center()
            .pt(px(4.))
            .child(
                div()
                    .id("properties-open")
                    .debug_selector(|| "properties-open".into())
                    .w(px(32.))
                    .h(px(52.))
                    .rounded(px(4.))
                    .hover(|s| s.bg(rgb(palette().accent_soft)))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(3.))
                    .cursor_pointer()
                    .child(icon(Icon::Settings, palette().text))
                    .child(
                        div()
                            .text_size(px(14.))
                            .text_color(rgb(palette().text_muted))
                            .child(toward_canvas),
                    )
                    .on_hover(cx.listener(|this, on: &bool, _, cx| {
                        this.hover_hint = (*on).then_some("Show Properties panel");
                        cx.notify();
                    }))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.set_panel_open(Panel::Properties, true, cx);
                        cx.notify();
                    })),
            )
    }

    pub(super) fn set_panel_open(&mut self, panel: Panel, open: bool, cx: &mut Context<Self>) {
        let mut layout = self.panels.clone();
        layout.set_open(panel, open);
        self.set_panel_layout(layout, cx);
    }

    /// Applies `layout` now and saves it. A panel change resizes the canvas,
    /// so any gesture in progress is dropped.
    pub(super) fn set_panel_layout(&mut self, layout: PanelLayout, cx: &mut Context<Self>) {
        if layout == self.panels {
            return;
        }
        self.panels = layout;
        self.canvas_gesture = None;
        self.selection_drag = None;
        self.canvas_marquee = None;
        if self.panels_persist {
            self.panels_pending = true;
            self.flush_panel_layout(cx);
        }
    }

    /// Saves the latest layout once no other preference save is running;
    /// changes made meanwhile are coalesced into one save.
    pub(super) fn flush_panel_layout(&mut self, cx: &mut Context<Self>) {
        if !self.panels_pending || self.preference_busy {
            return;
        }
        self.panels_pending = false;
        self.save_preference(
            "set_panel_layout",
            json!({"layout": self.panels.clone()}),
            "",
            cx,
        );
    }
}
