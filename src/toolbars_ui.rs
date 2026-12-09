//! Where the toolbars sit. The tools and the selection toolbar each dock in
//! the strip along the top of the window, down the left or right edge, or
//! float over the top of the canvas; dragging a toolbar's grip moves it.
//! The left rail always keeps the activity bar at its foot.
use super::*;
use lasercraft::panels::{Toolbar, ToolbarPlace};
use std::{collections::HashMap, rc::Rc};

/// Width of a docked selection toolbar down the left or right edge.
pub(super) const SIDE_SELECTION_WIDTH: f32 = 236.;
/// Height of the top strip while it holds a toolbar on one row.
pub(super) const TOP_STRIP_HEIGHT: f32 = 44.;
/// Width of each drop band along an edge while a toolbar is dragged.
const EDGE_ZONE: f32 = 64.;

/// What the drag under way, if any, is moving.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum DragKind {
    #[default]
    Other,
    Panel,
    Toolbar,
}

/// A toolbar being dragged by its grip.
pub(super) struct ToolbarDrag(Toolbar);

impl Render for ToolbarDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(10.))
            .h(px(28.))
            .flex()
            .items_center()
            .bg(rgb(palette().raised))
            .border_1()
            .border_color(rgb(palette().accent))
            .rounded(px(4.))
            .text_size(px(12.))
            .text_color(rgb(palette().text))
            .child(self.0.title())
    }
}

/// Screen bounds of the rail buttons that open a menu, from the last paint,
/// so the menu opens beside its button wherever the tools sit.
#[derive(Clone, Default)]
pub(super) struct ToolBounds(Rc<std::cell::RefCell<HashMap<usize, Bounds<Pixels>>>>);

impl Studio {
    fn place(&self, toolbar: Toolbar) -> ToolbarPlace {
        self.panels.toolbars.get(toolbar)
    }

    /// The drag under way moves a toolbar.
    fn dragging_toolbar(&self, cx: &App) -> bool {
        self.drag_kind.get() == DragKind::Toolbar && cx.has_active_drag()
    }

    /// The handle a toolbar is dragged by.
    pub(super) fn toolbar_grip(
        &self,
        toolbar: Toolbar,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let kind = self.drag_kind.clone();
        let id = match toolbar {
            Toolbar::Tools => "grip-tools",
            Toolbar::Selection => "grip-selection",
        };
        let hint = match toolbar {
            Toolbar::Tools => "Drag to move the tools",
            Toolbar::Selection => "Drag to move the selection toolbar",
        };
        div()
            .id(id)
            .debug_selector(move || id.into())
            .flex_shrink_0()
            .size(px(24.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(4.))
            .cursor_grab()
            .hover(|s| s.bg(rgb(palette().accent_soft)))
            .child(icon(Icon::Grip, palette().text_muted))
            .on_hover(cx.listener(move |this, on: &bool, _, cx| {
                if *on {
                    this.hover_hint = Some(hint);
                } else if this.hover_hint == Some(hint) {
                    this.hover_hint = None;
                }
                cx.notify();
            }))
            .on_drag(ToolbarDrag(toolbar), move |drag, _, _, cx| {
                kind.set(DragKind::Toolbar);
                let toolbar = drag.0;
                cx.new(|_| ToolbarDrag(toolbar))
            })
    }

    /// The left rail: the tools when they sit there, then the activity bar.
    pub(super) fn left_rail(&self, cx: &mut Context<Self>) -> Div {
        div()
            .w(px(editor_chrome::TOOL_RAIL_WIDTH))
            .h_full()
            .flex()
            .flex_col()
            .items_center()
            .bg(rgb(palette().panel))
            .border_r_1()
            .border_color(rgb(palette().border))
            .when(self.place(Toolbar::Tools) == ToolbarPlace::Left, |rail| {
                rail.child(self.toolbar_grip(Toolbar::Tools, cx))
                    .child(self.tool_buttons(true, cx))
            })
            .child(div().flex_1())
            .child(self.activity_bar(cx))
    }

    /// The strip along the top of the window holding the toolbars docked
    /// there; nothing when none is. The selection toolbar keeps its place
    /// with a hint while nothing is selected, so the canvas holds still.
    pub(super) fn top_strip(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let tools = self.place(Toolbar::Tools) == ToolbarPlace::Top;
        let selection = self.place(Toolbar::Selection) == ToolbarPlace::Top;
        if !tools && !selection {
            return None;
        }
        let (measured, studio) = (self.top_strip_measured.clone(), cx.entity().downgrade());
        Some(
            div()
                .id("top-strip")
                .debug_selector(|| "top-strip".into())
                .relative()
                .min_h(px(TOP_STRIP_HEIGHT))
                .flex_shrink_0()
                .px(px(6.))
                .py(px(4.))
                .flex()
                .items_center()
                .gap(px(6.))
                .bg(rgb(palette().panel))
                .border_b_1()
                .border_color(rgb(palette().border))
                .text_size(px(11.))
                .text_color(rgb(palette().text))
                .occlude()
                // Narrow windows wrap the controls onto more rows; the canvas
                // below is sized from the height drawn last.
                .child(
                    canvas(
                        move |bounds, _, cx| {
                            let height = f32::from(bounds.size.height);
                            if measured.replace(height) != height {
                                // Too late to change this frame: draw again.
                                let studio = studio.clone();
                                cx.defer(move |cx| {
                                    _ = studio.update(cx, |_, cx| cx.notify());
                                });
                            }
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .size_full(),
                )
                .when(tools, |strip| {
                    strip
                        .child(self.toolbar_grip(Toolbar::Tools, cx))
                        .child(self.tool_buttons(false, cx))
                        .when(selection, |strip| {
                            strip.child(div().w(px(1.)).h(px(28.)).bg(rgb(palette().border)))
                        })
                })
                .when(selection, |strip| {
                    strip
                        .child(self.toolbar_grip(Toolbar::Selection, cx))
                        .child(
                            div()
                                .id("selection-toolbar")
                                .debug_selector(|| "selection-toolbar".into())
                                .flex_1()
                                .min_w_0()
                                .child(
                                    self.selection_toolbar_content(
                                        selection_toolbar_ui::Flow::Wrap,
                                        cx,
                                    )
                                    .unwrap_or_else(|| {
                                        div()
                                            .text_color(rgb(palette().text_muted))
                                            .child("Select something to edit it here")
                                    }),
                                ),
                        )
                }),
        )
    }

    /// A toolbar docked down the left or right edge of the canvas.
    pub(super) fn side_toolbars(&self, side: ToolbarPlace, cx: &mut Context<Self>) -> Vec<Div> {
        let mut out = Vec::new();
        let border = |strip: Div| match side {
            ToolbarPlace::Left => strip.border_r_1(),
            _ => strip.border_l_1(),
        };
        if self.place(Toolbar::Selection) == side {
            out.push(border(
                div()
                    .debug_selector(|| "selection-toolbar".into())
                    .w(px(SIDE_SELECTION_WIDTH))
                    .h_full()
                    .flex_shrink_0()
                    .p(px(6.))
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .bg(rgb(palette().panel))
                    .border_color(rgb(palette().border))
                    .text_size(px(11.))
                    .text_color(rgb(palette().text))
                    .occlude()
                    .child(self.toolbar_grip(Toolbar::Selection, cx))
                    .child(
                        self.selection_toolbar_content(selection_toolbar_ui::Flow::Column, cx)
                            .unwrap_or_else(|| {
                                div()
                                    .text_color(rgb(palette().text_muted))
                                    .child("Select something to edit it here")
                            }),
                    ),
            ));
        }
        // The tools on the left live in the rail.
        if side == ToolbarPlace::Right && self.place(Toolbar::Tools) == side {
            out.push(border(
                div()
                    .w(px(editor_chrome::TOOL_RAIL_WIDTH))
                    .h_full()
                    .flex_shrink_0()
                    .flex()
                    .flex_col()
                    .items_center()
                    .bg(rgb(palette().panel))
                    .border_color(rgb(palette().border))
                    .child(self.toolbar_grip(Toolbar::Tools, cx))
                    .child(self.tool_buttons(true, cx)),
            ));
        }
        out
    }

    /// Width the docked side toolbars take from the canvas, beyond the rail.
    pub(super) fn side_toolbar_width(&self) -> f32 {
        let mut width = 0.;
        if matches!(
            self.place(Toolbar::Selection),
            ToolbarPlace::Left | ToolbarPlace::Right
        ) {
            width += SIDE_SELECTION_WIDTH;
        }
        if self.place(Toolbar::Tools) == ToolbarPlace::Right {
            width += editor_chrome::TOOL_RAIL_WIDTH;
        }
        width
    }

    /// Height the top strip takes.
    pub(super) fn top_strip_height(&self) -> f32 {
        let toolbars = &self.panels.toolbars;
        if toolbars.at(ToolbarPlace::Top).next().is_some() {
            self.top_strip_measured.get().max(TOP_STRIP_HEIGHT)
        } else {
            0.
        }
    }

    /// The tools floating over the top left of the canvas.
    pub(super) fn floating_tools(&self, cx: &mut Context<Self>) -> Option<Div> {
        (self.place(Toolbar::Tools) == ToolbarPlace::Float).then(|| {
            div()
                .absolute()
                .top(px(SHEET_TABS_HEIGHT + CANVAS_RULER + 8.))
                .left(px(CANVAS_RULER_LEFT + 8.))
                .flex()
                .flex_col()
                .items_center()
                .py(px(4.))
                .bg(rgb(palette().panel))
                .rounded(px(8.))
                .border_1()
                .border_color(rgb(palette().border))
                .shadow_md()
                .occlude()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(self.toolbar_grip(Toolbar::Tools, cx))
                .child(self.tool_buttons(true, cx))
        })
    }

    /// While a toolbar is dragged: bands along the top, left and right edges
    /// dock it there, anywhere else floats it.
    pub(super) fn toolbar_drop_zones(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        if !self.dragging_toolbar(cx) {
            return None;
        }
        let zone = |name: &'static str, place: ToolbarPlace, cx: &mut Context<Self>| {
            div()
                .id(name)
                .debug_selector(move || name.into())
                .absolute()
                .bg(rgba(palette().accent << 8 | 0x18))
                .drag_over::<ToolbarDrag>(|style, _, _, _| {
                    style.bg(rgba(palette().accent << 8 | 0x50))
                })
                .on_drop(cx.listener(move |this, drag: &ToolbarDrag, _, cx| {
                    this.move_toolbar(drag.0, place, cx);
                }))
        };
        Some(
            div()
                .id("toolbar-drop")
                .debug_selector(|| "toolbar-drop-float".into())
                .absolute()
                .inset_0()
                .on_drop(cx.listener(|this, drag: &ToolbarDrag, _, cx| {
                    this.move_toolbar(drag.0, ToolbarPlace::Float, cx);
                }))
                .child(
                    zone("toolbar-drop-top", ToolbarPlace::Top, cx)
                        .top_0()
                        .left_0()
                        .right_0()
                        .h(px(EDGE_ZONE)),
                )
                .child(
                    zone("toolbar-drop-left", ToolbarPlace::Left, cx)
                        .top(px(EDGE_ZONE))
                        .bottom_0()
                        .left_0()
                        .w(px(EDGE_ZONE)),
                )
                .child(
                    zone("toolbar-drop-right", ToolbarPlace::Right, cx)
                        .top(px(EDGE_ZONE))
                        .bottom_0()
                        .right_0()
                        .w(px(EDGE_ZONE)),
                ),
        )
    }

    pub(super) fn move_toolbar(
        &mut self,
        toolbar: Toolbar,
        place: ToolbarPlace,
        cx: &mut Context<Self>,
    ) {
        self.drag_kind.set(DragKind::Other);
        let mut next = self.panels.clone();
        next.toolbars.set(toolbar, place);
        self.set_panel_layout(next, cx);
        cx.notify();
    }

    /// Records where a menu-opening tool button is drawn.
    pub(super) fn record_tool_bounds(&self, slot: usize) -> impl IntoElement {
        let bounds = self.tool_bounds.0.clone();
        canvas(
            move |b, _, _| {
                bounds.borrow_mut().insert(slot, b);
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full()
    }

    /// Puts a tool's menu `width` wide beside its button: to the right of a
    /// column of tools on the left or floating, to the left of tools on the
    /// right, below tools in the top strip.
    pub(super) fn place_tool_menu(&self, menu: Div, slot: usize, width: f32) -> Div {
        let Some(button) = self.tool_bounds.0.borrow().get(&slot).copied() else {
            return menu.left(px(53.)).top(px(self.topbar_height()));
        };
        match self.place(Toolbar::Tools) {
            ToolbarPlace::Top => menu.left(button.left()).top(button.bottom() + px(1.)),
            ToolbarPlace::Right => menu.left(button.left() - px(width + 1.)).top(button.top()),
            ToolbarPlace::Left | ToolbarPlace::Float => {
                menu.left(button.right() + px(1.)).top(button.top())
            }
        }
    }

    /// Where the fitted bed's top edge sits in the canvas: below the ruler,
    /// and below room for the selection toolbar while it floats there.
    pub(super) fn bed_top(&self) -> f32 {
        if self.place(Toolbar::Selection) == ToolbarPlace::Float {
            CANVAS_BED_TOP
        } else {
            CANVAS_RULER + 6.
        }
    }
}
