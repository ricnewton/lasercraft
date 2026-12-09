//! The Move head panel: a small card floating over the canvas with a
//! direction pad, Home and the step size. Dragging its title bar moves it.
//! Jogging itself is the guarded head action beside Distance.
use super::*;

/// The drag that moves the panel; it carries nothing.
pub(super) struct JogDrag;

/// Nothing follows the pointer: the panel itself moves.
pub(super) struct NoGhost;
impl Render for NoGhost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// Distance from the canvas's bottom-right corner when first opened.
const JOG_RIGHT: f32 = 16.;
const JOG_BOTTOM: f32 = 64.;
const PAD: f32 = 132.;

impl Studio {
    /// Open or close Move head. It opens in its corner again, so a window
    /// resized smaller can never leave it out of reach.
    pub(super) fn toggle_jog_panel(&mut self) {
        self.jog_open = !self.jog_open;
        self.jog_offset = (0., 0.);
        self.jog_drag_from = None;
    }

    /// The control bar's Move head button: one click away instead of the
    /// Device menu, lit while the panel is open.
    pub(super) fn jog_button(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette();
        icon_button(
            Icon::MoveHead,
            if self.jog_open { p.accent } else { p.text },
        )
        .id("jog-button")
        .debug_selector(|| "jog-button".into())
        .when(self.jog_open, |button| button.bg(rgb(p.accent_soft)))
        .focusable()
        .tab_stop(true)
        .focus_visible(|style| style.bg(rgb(p.accent_soft)))
        .cursor_pointer()
        .on_hover(cx.listener(|this, on: &bool, _, cx| {
            this.hover_hint = (*on).then_some("Move head: jog the laser head and home it");
            cx.notify();
        }))
        .on_click(cx.listener(|this, _, _, cx| {
            this.toggle_jog_panel();
            cx.notify();
        }))
    }

    pub(super) fn jog_panel(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        if !self.jog_open {
            return None;
        }
        let p = palette();
        // Clicks during a jog queue up and are sent as one move after it.
        let jogging = self.jog_running();
        let enabled = jogging || self.automatic_distance_blocker().is_none();
        let (dx, dy) = self.jog_offset;
        // A real failure in red, else why the arrows are off in grey; nothing
        // while jogging. The line keeps its height so the pad never moves.
        let (note, colour) = match self.automatic_distance.failure_label() {
            Some(failure) if !jogging => (Some(failure), p.danger),
            _ if jogging => (None, p.text_muted),
            _ => (self.automatic_distance_blocker(), p.text_muted),
        };
        let title = div()
            .id("jog-panel-title")
            .debug_selector(|| "jog-panel-title".into())
            .h(px(30.))
            .pl(px(10.))
            .pr(px(4.))
            .flex()
            .items_center()
            .gap(px(6.))
            .cursor_move()
            .child(icon(Icon::Grip, p.text_faint))
            .child(
                div()
                    .flex_1()
                    .text_size(px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Move head"),
            )
            .child(
                div()
                    .id("jog-toggle")
                    .debug_selector(|| "jog-toggle".into())
                    .size(px(24.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(p.raised)))
                    .child(icon(Icon::Close, p.text_muted))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_jog_panel();
                        cx.notify();
                    })),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, _| {
                    this.jog_drag_from = Some(event.position);
                }),
            )
            .on_drag(JogDrag, |_, _, _, cx| cx.new(|_| NoGhost))
            .on_drag_move::<JogDrag>(cx.listener(
                |this, event: &DragMoveEvent<JogDrag>, window, cx| {
                    let at = event.event.position;
                    if let Some(from) = this.jog_drag_from.replace(at) {
                        let (dx, dy) = this.jog_offset;
                        // Moving right or down shrinks the distance to that
                        // edge; the window bounds how far up or left it goes.
                        let size = window.viewport_size();
                        this.jog_offset = (
                            (dx + f32::from(at.x - from.x))
                                .clamp(-(f32::from(size.width) - 260.).max(0.), JOG_RIGHT - 4.),
                            (dy + f32::from(at.y - from.y))
                                .clamp(-(f32::from(size.height) - 360.).max(0.), JOG_BOTTOM - 4.),
                        );
                        cx.notify();
                    }
                },
            ));
        Some(
            div()
                .id("jog-panel")
                .debug_selector(|| "jog-panel".into())
                .absolute()
                .right(px(JOG_RIGHT - dx))
                .bottom(px(JOG_BOTTOM - dy))
                .w(px(176.))
                .pb(px(10.))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(10.))
                .bg(rgb(p.panel))
                .border_1()
                .border_color(rgb(p.border))
                .rounded(px(12.))
                .shadow_lg()
                .occlude()
                .text_color(rgb(p.text))
                .child(div().w_full().child(title))
                .child(self.jog_pad(enabled, cx))
                .child(self.jog_steps(cx))
                .child(
                    div()
                        .id("jog-note")
                        .debug_selector(|| "jog-note".into())
                        .w_full()
                        .h(px(28.))
                        .px(px(10.))
                        .overflow_hidden()
                        .text_size(px(10.))
                        .text_color(rgb(colour))
                        .children(note),
                ),
        )
    }

    /// A round pad: arrows at the four edges, Home in the middle. Y grows
    /// towards the front of the bed, down on the canvas.
    fn jog_pad(&self, enabled: bool, cx: &mut Context<Self>) -> Div {
        let p = palette();
        // Home waits for a running jog; only the arrows queue.
        let home_enabled = self.automatic_distance_blocker().is_none();
        let button = |id: &'static str, kind: Icon, hint: &'static str, enabled: bool| {
            let ink = if enabled { p.text } else { p.text_faint };
            div()
                .id(id)
                .debug_selector(move || id.into())
                .absolute()
                .size(px(36.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .focusable()
                .tab_stop(enabled)
                .focus_visible(|s| s.border_1().border_color(rgb(p.accent)))
                .when(enabled, |el| {
                    el.cursor_pointer()
                        .hover(|s| s.bg(rgb(p.raised)).shadow_sm())
                })
                .child(icon(kind, ink))
                .on_hover(cx.listener(move |this, on: &bool, _, cx| {
                    this.hover_hint = (*on).then_some(hint);
                    cx.notify();
                }))
        };
        let mut pad = div()
            .relative()
            .size(px(PAD))
            .rounded_full()
            .bg(rgb(p.raised))
            .border_1()
            .border_color(rgb(p.border));
        let edge = (PAD - 36.) / 2.;
        for (id, kind, hint, dx, dy, left, top) in [
            (
                "jog-up",
                Icon::ArrowUp,
                "Move towards the back",
                0.0,
                -1.0,
                edge,
                4.,
            ),
            (
                "jog-down",
                Icon::ArrowDown,
                "Move towards the front",
                0.0,
                1.0,
                edge,
                PAD - 42.,
            ),
            (
                "jog-left",
                Icon::ArrowLeft,
                "Move left",
                -1.0,
                0.0,
                4.,
                edge,
            ),
            (
                "jog-right",
                Icon::ArrowRight,
                "Move right",
                1.0,
                0.0,
                PAD - 42.,
                edge,
            ),
        ] {
            pad = pad.child(
                button(id, kind, hint, enabled)
                    .left(px(left))
                    .top(px(top))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let step = this.jog_step_mm;
                        this.begin_head_action(HeadAction::Jog(dx * step, dy * step), cx);
                        cx.notify();
                    })),
            );
        }
        pad.child(
            button(
                "home-device",
                Icon::Home,
                "Home the laser head",
                home_enabled,
            )
            .left(px(edge))
            .top(px(edge))
            .bg(rgb(p.panel))
            .border_1()
            .border_color(rgb(p.border))
            .on_click(cx.listener(|this, _, _, cx| {
                this.begin_head_action(HeadAction::Home, cx);
                cx.notify();
            })),
        )
    }

    /// The step each arrow moves, as a segmented control.
    fn jog_steps(&self, cx: &mut Context<Self>) -> Div {
        let p = palette();
        let mut row = div()
            .flex()
            .p(px(2.))
            .gap(px(2.))
            .rounded(px(7.))
            .bg(rgb(p.raised))
            .text_size(px(11.));
        for (step, id, label) in JOG_STEPS {
            let active = self.jog_step_mm == step;
            row = row.child(
                div()
                    .id(id)
                    .debug_selector(move || id.into())
                    .w(px(48.))
                    .h(px(24.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(5.))
                    .cursor_pointer()
                    .text_color(rgb(if active { p.text } else { p.text_muted }))
                    .when(active, |el| el.bg(rgb(p.panel)).shadow_sm())
                    .when(!active, |el| el.hover(|s| s.text_color(rgb(p.text))))
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.jog_step_mm = step;
                        cx.notify();
                    })),
            );
        }
        row
    }
}
