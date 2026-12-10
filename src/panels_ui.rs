//! The docking workspace: the activity bar at the foot of the left rail, the
//! left, right and bottom docks with their tabs and splits, and panels
//! floating over the canvas. The layout itself is `lasercraft::panels`
//! (GPUI-free); this module draws it and turns drags into layout edits.
//! Every change is saved as an application preference.
use super::*;
use lasercraft::panels::{Dock, PanelIcon, PanelLayout, REGISTRY, Target};
use std::{cell::Cell, rc::Rc};

const TAB_BAR_HEIGHT: f32 = 30.;
/// Grab area of a dock edge or a split divider.
const HANDLE: f32 = 6.;
/// Room a drop zone for an empty dock takes over the canvas while dragging.
const EMPTY_DOCK_ZONE: f32 = 56.;
/// Smallest canvas, across and down, the docks always leave.
pub(super) const MIN_CANVAS: f32 = 240.;

/// A panel being dragged by its tab or floating title bar. `grab` is where
/// the pointer holds it, from the dragged element's top left corner.
#[derive(Clone)]
pub(super) struct PanelDrag {
    pub panel: Panel,
    pub grab: Point<Pixels>,
}

impl Render for PanelDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .ml(-self.grab.x)
            .mt(-self.grab.y)
            .px(px(10.))
            .h(px(TAB_BAR_HEIGHT))
            .flex()
            .items_center()
            .bg(rgb(palette().raised))
            .border_1()
            .border_color(rgb(palette().accent))
            .rounded(px(4.))
            .text_size(px(12.))
            .text_color(rgb(palette().text))
            .child(self.panel.title())
    }
}

/// Dragging a dock's edge.
struct DockResize(Dock);
/// Dragging the divider between two groups of a dock.
struct SplitResize {
    dock: Dock,
    first: usize,
    second: usize,
    /// Where the pair starts and how long it is, as fractions of the dock.
    start: f32,
    length: f32,
}
/// Dragging a floating panel's bottom-right corner.
pub(super) struct FloatResize(Panel);

/// Where the canvas area is on screen, kept from the last paint so drops
/// can be placed relative to it.
#[derive(Clone, Default)]
pub(super) struct CenterBounds(Rc<Cell<Bounds<Pixels>>>);

fn panel_icon(icon: PanelIcon) -> Icon {
    match icon {
        PanelIcon::Layers => Icon::List,
        PanelIcon::History => Icon::Undo,
        PanelIcon::Settings => Icon::Settings,
    }
}

impl Studio {
    /// One button per registered panel at the foot of the left rail, like
    /// VS Code's activity bar: a click shows the panel or, when it is in
    /// view already, closes it.
    pub(super) fn activity_bar(&self, cx: &mut Context<Self>) -> Div {
        let mut bar = div()
            .debug_selector(|| "activity-bar".into())
            .w_full()
            .flex()
            .flex_col()
            .items_center()
            .border_t_1()
            .border_color(rgb(palette().border));
        for spec in REGISTRY {
            let panel = spec.panel;
            let shown = self.panels.is_visible(panel);
            let hint = match panel {
                Panel::Objects => "Objects panel (Ctrl+B)",
                Panel::History => "History panel",
                Panel::Properties => "Properties panel (Ctrl+Alt+B)",
            };
            bar = bar.child(
                div()
                    .id(SharedString::from(format!("activity-{}", panel.id())))
                    .debug_selector(move || format!("activity-{}", panel.id()))
                    .relative()
                    .w(px(50.))
                    .h(px(42.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .focusable()
                    .tab_stop(true)
                    .focus_visible(|s| s.bg(rgb(palette().accent_soft)))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(palette().accent_soft)))
                    .when(shown, |button| {
                        button.child(
                            div()
                                .absolute()
                                .left_0()
                                .top(px(8.))
                                .w(px(2.))
                                .h(px(26.))
                                .bg(rgb(palette().accent)),
                        )
                    })
                    .child(icon(
                        panel_icon(spec.icon),
                        if shown {
                            palette().text
                        } else {
                            palette().text_muted
                        },
                    ))
                    .on_hover(cx.listener(move |this, on: &bool, _, cx| {
                        if *on {
                            this.hover_hint = Some(hint);
                        } else if this.hover_hint == Some(hint) {
                            this.hover_hint = None;
                        }
                        cx.notify();
                    }))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.toggle_panel(panel, window, cx);
                        cx.notify();
                    })),
            );
        }
        bar
    }

    /// Shows a panel, or closes it when it is in view already.
    pub(super) fn toggle_panel(
        &mut self,
        panel: Panel,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if panel == Panel::Objects && self.panels.is_visible(panel) {
            self.tree_close(window, cx);
        }
        let mut layout = self.panels.clone();
        layout.toggle(panel);
        self.set_panel_layout(layout, cx);
    }

    /// The panel's content, filling whatever slot holds it.
    pub(super) fn panel_body(&self, panel: Panel, cx: &mut Context<Self>) -> Div {
        match panel {
            Panel::Objects => self.objects_panel(cx),
            Panel::History => self.history_panel(cx),
            Panel::Properties => self.inspector(cx),
        }
    }

    /// A panel drag is under way.
    fn dragging_panel(&self, cx: &App) -> bool {
        self.drag_kind.get() == toolbars_ui::DragKind::Panel && cx.has_active_drag()
    }

    /// One dock, `extent` across, or nothing when it shows no panel.
    pub(super) fn dock_view(
        &self,
        dock: Dock,
        extent: f32,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let shown = self.panels.shown_groups(dock);
        if shown.is_empty() {
            return None;
        }
        let layout = self.panels.dock(dock);
        let side = dock.is_side();
        let total: f32 = shown.iter().map(|g| layout.groups[*g].weight).sum();
        let mut view = div()
            .id(SharedString::from(format!("dock-{}", dock.title())))
            .debug_selector(move || format!("dock-{}", dock.title().to_lowercase()))
            .relative()
            .flex()
            .flex_shrink_0()
            .bg(rgb(palette().panel))
            .border_color(rgb(palette().border))
            .map(|view| match dock {
                Dock::Left => view.flex_col().h_full().w(px(extent)).border_r_1(),
                Dock::Right => view.flex_col().h_full().w(px(extent)).border_l_1(),
                Dock::Bottom => view.flex_row().w_full().h(px(extent)).border_t_1(),
            })
            .on_drag_move(
                cx.listener(move |this, event: &DragMoveEvent<DockResize>, _, cx| {
                    if event.drag(cx).0 != dock {
                        return;
                    }
                    let (at, bounds) = (event.event.position, event.bounds);
                    let size = match dock {
                        Dock::Left => at.x - bounds.left(),
                        Dock::Right => bounds.right() - at.x,
                        Dock::Bottom => bounds.bottom() - at.y,
                    };
                    let mut next = this.panels.clone();
                    next.resize_dock(dock, f32::from(size));
                    this.set_panel_layout(next, cx);
                    cx.notify();
                }),
            )
            .on_drag_move(
                cx.listener(move |this, event: &DragMoveEvent<SplitResize>, _, cx| {
                    let split = event.drag(cx);
                    if split.dock != dock {
                        return;
                    }
                    let (at, bounds) = (event.event.position, event.bounds);
                    let along = if dock.is_side() {
                        (at.y - bounds.top()) / bounds.size.height
                    } else {
                        (at.x - bounds.left()) / bounds.size.width
                    };
                    let fraction = (along - split.start) / split.length;
                    let (first, second) = (split.first, split.second);
                    let mut next = this.panels.clone();
                    next.resize_split(dock, first, second, fraction);
                    this.set_panel_layout(next, cx);
                    cx.notify();
                }),
            );
        let mut start = 0.;
        for (slot, group) in shown.iter().copied().enumerate() {
            let weight = layout.groups[group].weight;
            view = view.child(self.group_view(dock, group, weight, cx));
            // The divider after this group, laid over the boundary.
            if let Some(&second) = shown.get(slot + 1) {
                let length = (weight + layout.groups[second].weight) / total;
                let at = start + weight / total;
                let split = (group, second, start, length);
                view = view.child(
                    div()
                        .id(SharedString::from(format!("split-{}-{slot}", dock.title())))
                        .debug_selector(move || {
                            format!("split-{}-{slot}", dock.title().to_lowercase())
                        })
                        .absolute()
                        .map(|handle| {
                            if side {
                                handle
                                    .left_0()
                                    .right_0()
                                    .top(relative(at))
                                    .mt(px(-HANDLE / 2.))
                                    .h(px(HANDLE))
                                    .cursor_row_resize()
                            } else {
                                handle
                                    .top_0()
                                    .bottom_0()
                                    .left(relative(at))
                                    .ml(px(-HANDLE / 2.))
                                    .w(px(HANDLE))
                                    .cursor_col_resize()
                            }
                        })
                        .on_drag(
                            SplitResize {
                                dock,
                                first: split.0,
                                second: split.1,
                                start: split.2,
                                length: split.3,
                            },
                            self.resize_drag_view(),
                        ),
                );
            }
            start += weight / total;
        }
        // The edge facing the canvas resizes the dock.
        Some(
            view.child(
                div()
                    .id(SharedString::from(format!("dock-edge-{}", dock.title())))
                    .debug_selector(move || format!("dock-edge-{}", dock.title().to_lowercase()))
                    .absolute()
                    .map(|edge| match dock {
                        Dock::Left => edge
                            .top_0()
                            .bottom_0()
                            .right(px(-HANDLE / 2.))
                            .w(px(HANDLE))
                            .cursor_col_resize(),
                        Dock::Right => edge
                            .top_0()
                            .bottom_0()
                            .left(px(-HANDLE / 2.))
                            .w(px(HANDLE))
                            .cursor_col_resize(),
                        Dock::Bottom => edge
                            .left_0()
                            .right_0()
                            .top(px(-HANDLE / 2.))
                            .h(px(HANDLE))
                            .cursor_row_resize(),
                    })
                    .on_drag(DockResize(dock), self.resize_drag_view()),
            ),
        )
    }

    /// The preview for a resize drag: nothing, the dock itself moves.
    fn resize_drag_view<T>(
        &self,
    ) -> impl Fn(&T, Point<Pixels>, &mut Window, &mut App) -> Entity<jog_ui::NoGhost> + 'static
    {
        let kind = self.drag_kind.clone();
        move |_, _, _, cx| {
            kind.set(toolbars_ui::DragKind::Other);
            cx.new(|_| jog_ui::NoGhost)
        }
    }

    /// A drag source that moves `panel`.
    fn panel_drag_view(
        &self,
    ) -> impl Fn(&PanelDrag, Point<Pixels>, &mut Window, &mut App) -> Entity<PanelDrag> + 'static
    {
        let (kind, held) = (self.drag_kind.clone(), self.panel_grab.clone());
        move |drag, offset, window, cx| {
            kind.set(toolbars_ui::DragKind::Panel);
            // GPUI measures `offset` where the drag began, a few pixels after
            // the press; hold the panel where it was pressed instead.
            let grab = held.get() - window.mouse_position() + offset;
            held.set(grab);
            let drag = PanelDrag {
                panel: drag.panel,
                grab,
            };
            cx.new(|_| drag)
        }
    }

    /// A group: its tab bar and the shown panel. While a panel is dragged,
    /// its body offers drop zones: the first and last thirds split the
    /// group, the middle adds a tab.
    fn group_view(&self, dock: Dock, group: usize, weight: f32, cx: &mut Context<Self>) -> Div {
        let tabs = self.panels.open_tabs(dock, group);
        let shown = self
            .panels
            .shown_tab(dock, group)
            .expect("a shown group has a shown tab");
        let mut bar = div()
            .id(SharedString::from(format!("tabs-{}-{group}", dock.title())))
            .h(px(TAB_BAR_HEIGHT))
            .flex_shrink_0()
            .flex()
            .items_center()
            .border_b_1()
            .border_color(rgb(palette().border))
            .text_size(px(12.))
            .drag_over::<PanelDrag>(|style, _, _, _| style.bg(rgb(palette().accent_soft)))
            .on_drop(cx.listener(move |this, drag: &PanelDrag, _, cx| {
                this.drop_panel(drag.panel, Target::Tab { dock, group }, cx);
            }));
        for panel in tabs.iter().copied() {
            let active = panel == shown;
            bar = bar.child(
                div()
                    .id(SharedString::from(format!("panel-tab-{}", panel.id())))
                    .debug_selector(move || format!("panel-tab-{}", panel.id()))
                    .h_full()
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .cursor_grab()
                    .when(active, |tab| {
                        tab.font_weight(FontWeight::SEMIBOLD)
                            .border_b_2()
                            .border_color(rgb(palette().accent))
                    })
                    .when(!active, |tab| {
                        tab.text_color(rgb(palette().text_muted))
                            .hover(|s| s.text_color(rgb(palette().text)))
                    })
                    .child(panel.title())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let mut next = this.panels.clone();
                        next.activate(panel);
                        this.set_panel_layout(next, cx);
                        cx.notify();
                    }))
                    .on_mouse_down(MouseButton::Left, {
                        let held = self.panel_grab.clone();
                        move |event: &MouseDownEvent, _, _| held.set(event.position)
                    })
                    .on_drag(
                        PanelDrag {
                            panel,
                            grab: Point::default(),
                        },
                        self.panel_drag_view(),
                    ),
            );
        }
        bar = bar
            .child(div().flex_1())
            .child(self.panel_title_buttons(shown, cx));
        let mut body = div()
            .relative()
            .text_size(px(11.))
            .flex_1()
            .min_h_0()
            .min_w_0()
            .overflow_hidden()
            .child(self.panel_body(shown, cx));
        if self.dragging_panel(cx) {
            let zone = |name: &str, target: Target, cx: &mut Context<Self>| {
                div()
                    .id(SharedString::from(format!(
                        "drop-{}-{group}-{name}",
                        dock.title()
                    )))
                    .debug_selector({
                        let id = format!("drop-{}-{group}-{name}", dock.title().to_lowercase());
                        move || id.clone()
                    })
                    .absolute()
                    .drag_over::<PanelDrag>(|style, _, _, _| {
                        style.bg(rgba(palette().accent << 8 | 0x40))
                    })
                    .on_drop(cx.listener(move |this, drag: &PanelDrag, _, cx| {
                        this.drop_panel(drag.panel, target, cx);
                    }))
            };
            let (before, middle, after) = (
                zone("before", Target::Split { dock, index: group }, cx),
                zone("tab", Target::Tab { dock, group }, cx),
                zone(
                    "after",
                    Target::Split {
                        dock,
                        index: group + 1,
                    },
                    cx,
                ),
            );
            body = if dock.is_side() {
                body.child(before.left_0().right_0().top_0().h(relative(0.3)))
                    .child(
                        middle
                            .left_0()
                            .right_0()
                            .top(relative(0.3))
                            .h(relative(0.4)),
                    )
                    .child(after.left_0().right_0().bottom_0().h(relative(0.3)))
            } else {
                body.child(before.top_0().bottom_0().left_0().w(relative(0.3)))
                    .child(
                        middle
                            .top_0()
                            .bottom_0()
                            .left(relative(0.3))
                            .w(relative(0.4)),
                    )
                    .child(after.top_0().bottom_0().right_0().w(relative(0.3)))
            };
        }
        div()
            .flex()
            .flex_col()
            .min_h_0()
            .min_w_0()
            .overflow_hidden()
            .map(|mut group_div| {
                let style = group_div.style();
                style.flex_grow = Some(weight);
                style.flex_shrink = Some(1.);
                style.flex_basis = Some(relative(0.).into());
                group_div
            })
            .when(group > 0, |g| match dock.is_side() {
                true => g.border_t_1().border_color(rgb(palette().border)),
                false => g.border_l_1().border_color(rgb(palette().border)),
            })
            .child(bar)
            .child(body)
    }

    /// The buttons at the right of a panel's title: open it in a window of
    /// its own, and close it.
    fn panel_title_buttons(&self, panel: Panel, cx: &mut Context<Self>) -> Div {
        let (window_hint, close_hint) = match panel {
            Panel::Objects => ("Open Objects in its own window", "Close Objects panel"),
            Panel::History => ("Open History in its own window", "Close History panel"),
            Panel::Properties => (
                "Open Properties in its own window",
                "Close Properties panel",
            ),
        };
        div()
            .flex()
            .flex_shrink_0()
            .mr(px(4.))
            .child(self.panel_title_button(
                format!("panel-window-{}", panel.id()),
                Icon::PopOut,
                window_hint,
                cx.listener(move |this, _, _, cx| {
                    this.drop_panel(
                        panel,
                        Target::Window {
                            width: None,
                            height: None,
                        },
                        cx,
                    );
                    cx.stop_propagation();
                }),
                cx,
            ))
            .child(self.panel_title_button(
                format!("panel-close-{}", panel.id()),
                Icon::Close,
                close_hint,
                cx.listener(move |this, _, window, cx| {
                    if this.panels.is_visible(panel) {
                        this.toggle_panel(panel, window, cx);
                    }
                    cx.stop_propagation();
                    cx.notify();
                }),
                cx,
            ))
    }

    fn panel_title_button(
        &self,
        id: String,
        kind: Icon,
        hint: &'static str,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let selector = id.clone();
        div()
            .id(SharedString::from(id))
            .debug_selector(move || selector.clone())
            .size(px(24.))
            .flex_shrink_0()
            .rounded(px(4.))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(|s| s.bg(rgb(palette().window)))
            .child(icon(kind, palette().text_muted))
            .on_hover(cx.listener(move |this, on: &bool, _, cx| {
                if *on {
                    this.hover_hint = Some(hint);
                } else if this.hover_hint == Some(hint) {
                    this.hover_hint = None;
                }
                cx.notify();
            }))
            .on_click(on_click)
    }

    /// Panels floating over the canvas, and, while a panel is dragged, the
    /// drop zones of the canvas area: an empty dock's edge docks it there,
    /// anywhere else floats it.
    pub(super) fn canvas_area_overlays(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let area = self.center_bounds.0.get().size;
        let mut out: Vec<AnyElement> = Vec::new();
        out.push(
            canvas(
                {
                    let cell = self.center_bounds.0.clone();
                    move |bounds, _, _| cell.set(bounds)
                },
                |_, _, _, _| {},
            )
            .absolute()
            .size_full()
            .into_any_element(),
        );
        for floating in self.panels.floating.iter().copied() {
            if floating.window || self.panels.hidden.contains(&floating.panel) {
                continue;
            }
            out.push(self.floating_panel(floating, area, cx).into_any_element());
        }
        if !self.dragging_panel(cx) {
            return out;
        }
        let mut zones = div()
            .id("canvas-drop")
            .debug_selector(|| "canvas-drop".into())
            .absolute()
            .inset_0()
            .on_drop(cx.listener(|this, drag: &PanelDrag, window, cx| {
                let origin = this.center_bounds.0.get().origin;
                let at = window.mouse_position() - origin - this.panel_grab.get();
                let target = Target::Float {
                    x: f32::from(at.x),
                    y: f32::from(at.y),
                    width: None,
                    height: None,
                };
                this.drop_panel(drag.panel, target, cx);
            }));
        for dock in Dock::ALL {
            if !self.panels.shown_groups(dock).is_empty() {
                continue;
            }
            let zone = div()
                .id(SharedString::from(format!("dock-drop-{}", dock.title())))
                .debug_selector(move || format!("dock-drop-{}", dock.title().to_lowercase()))
                .absolute()
                .bg(rgba(palette().accent << 8 | 0x18))
                .drag_over::<PanelDrag>(|style, _, _, _| {
                    style.bg(rgba(palette().accent << 8 | 0x50))
                })
                .on_drop(cx.listener(move |this, drag: &PanelDrag, _, cx| {
                    this.drop_panel(drag.panel, Target::Split { dock, index: 0 }, cx);
                }));
            zones = zones.child(match dock {
                Dock::Left => zone.left_0().top_0().bottom_0().w(px(EMPTY_DOCK_ZONE)),
                Dock::Right => zone.right_0().top_0().bottom_0().w(px(EMPTY_DOCK_ZONE)),
                Dock::Bottom => zone.left_0().right_0().bottom_0().h(px(EMPTY_DOCK_ZONE)),
            });
        }
        out.push(zones.into_any_element());
        out
    }

    fn floating_panel(
        &self,
        floating: lasercraft::panels::Floating,
        area: Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let panel = floating.panel;
        // Keep the whole card, or at least its title bar, inside the canvas
        // area whatever the window size.
        let x = floating
            .x
            .min(f32::from(area.width) - floating.width.min(f32::from(area.width)))
            .max(0.);
        let y = floating
            .y
            .min(f32::from(area.height) - floating.height.min(f32::from(area.height)))
            .max(0.);
        div()
            .id(SharedString::from(format!("float-{}", panel.id())))
            .debug_selector(move || format!("float-{}", panel.id()))
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(floating.width))
            .h(px(floating.height))
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
            .flex()
            .flex_col()
            .bg(rgb(palette().panel))
            .border_1()
            .border_color(rgb(palette().border_strong))
            .rounded(px(6.))
            .shadow_lg()
            .overflow_hidden()
            .child(
                div()
                    .id(SharedString::from(format!("panel-tab-{}", panel.id())))
                    .debug_selector(move || format!("panel-tab-{}", panel.id()))
                    .h(px(TAB_BAR_HEIGHT))
                    .flex_shrink_0()
                    .pl(px(10.))
                    .flex()
                    .items_center()
                    .border_b_1()
                    .border_color(rgb(palette().border))
                    .text_size(px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .cursor_grab()
                    .child(panel.title())
                    .child(div().flex_1())
                    .child(self.panel_title_buttons(panel, cx))
                    .on_mouse_down(MouseButton::Left, {
                        let held = self.panel_grab.clone();
                        move |event: &MouseDownEvent, _, _| held.set(event.position)
                    })
                    .on_drag(
                        PanelDrag {
                            panel,
                            grab: Point::default(),
                        },
                        self.panel_drag_view(),
                    ),
            )
            .child(
                div()
                    .relative()
                    .text_size(px(11.))
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .child(self.panel_body(panel, cx)),
            )
            .child(
                div()
                    .id(SharedString::from(format!("float-resize-{}", panel.id())))
                    .debug_selector(move || format!("float-resize-{}", panel.id()))
                    .absolute()
                    .right_0()
                    .bottom_0()
                    .size(px(12.))
                    .cursor(CursorStyle::ResizeUpLeftDownRight)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, _, _| {
                            this.float_resize_from =
                                Some((event.position, floating.width, floating.height));
                        }),
                    )
                    .on_drag(FloatResize(panel), self.resize_drag_view()),
            )
    }

    /// Resizes a floating panel while its corner is dragged; registered on
    /// the canvas area, which the panel's position is measured from.
    pub(super) fn float_resize_listener(
        &self,
        cx: &mut Context<Self>,
    ) -> impl Fn(&DragMoveEvent<FloatResize>, &mut Window, &mut App) + 'static {
        cx.listener(|this, event: &DragMoveEvent<FloatResize>, _, cx| {
            let panel = event.drag(cx).0;
            let (Some(f), Some((from, width, height))) = (
                this.panels
                    .floating
                    .iter()
                    .find(|f| f.panel == panel)
                    .copied(),
                this.float_resize_from,
            ) else {
                return;
            };
            let moved = event.event.position - from;
            let mut next = this.panels.clone();
            next.set_float_bounds(
                panel,
                f.x,
                f.y,
                width + f32::from(moved.x),
                height + f32::from(moved.y),
            );
            this.set_panel_layout(next, cx);
            cx.notify();
        })
    }

    fn drop_panel(&mut self, panel: Panel, target: Target, cx: &mut Context<Self>) {
        self.drag_kind.set(toolbars_ui::DragKind::Other);
        let mut next = self.panels.clone();
        match next.move_panel(panel, target) {
            Ok(()) => self.set_panel_layout(next, cx),
            Err(refusal) => self.message = Notice::info(refusal),
        }
        cx.notify();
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
        self.refresh_history_panel();
        self.sync_panel_windows(cx);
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

/// A panel in an operating-system window of its own. It draws the panel from
/// `Studio`, so it shows the same state and edits go through the same paths
/// as when the panel is docked.
pub(super) struct PanelWindow {
    studio: Entity<Studio>,
    panel: Panel,
    _subscriptions: [Subscription; 2],
}

impl PanelWindow {
    fn new(
        studio: Entity<Studio>,
        panel: Panel,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let studio_changed = cx.observe(&studio, |_, _, cx| cx.notify());
        // A resized window keeps its size across restarts.
        let resized = cx.observe_window_bounds(window, |this: &mut Self, window, cx| {
            let size = window.viewport_size();
            let panel = this.panel;
            this.studio.update(cx, |s, cx| {
                let Some(f) = s.panels.windowed().find(|f| f.panel == panel) else {
                    return;
                };
                let (width, height) = (f32::from(size.width), f32::from(size.height));
                if (f.width - width).abs() < 1. && (f.height - height).abs() < 1. {
                    return;
                }
                let mut next = s.panels.clone();
                next.set_float_bounds(panel, f.x, f.y, width, height);
                s.set_panel_layout(next, cx);
            });
        });
        Self {
            studio,
            panel,
            _subscriptions: [studio_changed, resized],
        }
    }
}

impl Render for PanelWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let panel = self.panel;
        let dark = self.studio.read(cx).appearance;
        theme::apply(theme::is_dark(dark, window.appearance()), cx);
        // The Objects tree's menu and rename box open where the tree is.
        let (body, overlays) = self.studio.update(cx, |s, cx| {
            let mut overlays: Vec<AnyElement> = Vec::new();
            if panel == Panel::Objects {
                if s.object_tree.input.is_some() {
                    overlays.push(s.object_rename_popover(cx).into_any_element());
                }
                if s.object_tree.menu.is_some() {
                    overlays.push(s.object_tree_menu(window, cx).into_any_element());
                }
            }
            (s.panel_body(panel, cx), overlays)
        });
        let studio = self.studio.downgrade();
        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .font_family(UI_FONT)
            .text_size(px(13.))
            .text_color(rgb(palette().text))
            .bg(rgb(palette().panel))
            .child(
                div()
                    .h(px(TAB_BAR_HEIGHT))
                    .flex_shrink_0()
                    .pl(px(10.))
                    .flex()
                    .items_center()
                    .border_b_1()
                    .border_color(rgb(palette().border))
                    .text_size(px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(panel.title())
                    .child(div().flex_1())
                    .child(
                        div()
                            .id(SharedString::from(format!("panel-dock-{}", panel.id())))
                            .debug_selector(move || format!("panel-dock-{}", panel.id()))
                            .px(px(8.))
                            .mr(px(4.))
                            .h(px(24.))
                            .flex()
                            .items_center()
                            .rounded(px(4.))
                            .cursor_pointer()
                            .font_weight(FontWeight::NORMAL)
                            .text_color(rgb(palette().text_muted))
                            .hover(|s| s.bg(rgb(palette().window)))
                            .child("Dock")
                            .on_click(move |_, _, cx| {
                                let _ = studio.update(cx, |s, cx| s.dock_back(panel, cx));
                            }),
                    ),
            )
            .child(
                div()
                    .relative()
                    .text_size(px(11.))
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .child(body),
            )
            .children(overlays)
    }
}

impl Studio {
    /// Whether `panel` is in a window of its own.
    pub(super) fn panel_in_window(&self, panel: Panel) -> bool {
        self.panels.windowed().any(|f| f.panel == panel)
    }

    /// Puts a panel back in the dock it belongs to by default.
    pub(super) fn dock_back(&mut self, panel: Panel, cx: &mut Context<Self>) {
        let dock = panel.spec().default_dock;
        self.drop_panel(
            panel,
            Target::Split {
                dock,
                index: usize::MAX,
            },
            cx,
        );
    }

    /// Opens a window for each panel the layout puts in one and closes
    /// windows the layout no longer wants. Runs after every layout change.
    pub(super) fn sync_panel_windows(&mut self, cx: &mut Context<Self>) {
        let wanted: Vec<_> = self.panels.windowed().collect();
        let stale: Vec<Panel> = self
            .panel_windows
            .keys()
            .copied()
            .filter(|p| !wanted.iter().any(|f| f.panel == *p))
            .collect();
        for panel in stale {
            if let Some(Some(handle)) = self.panel_windows.remove(&panel) {
                cx.defer(move |cx| {
                    let _ = handle.update(cx, |_, window, _| window.remove_window());
                });
            }
        }
        let studio = cx.entity();
        for f in wanted {
            if self.panel_windows.contains_key(&f.panel) {
                continue;
            }
            // Opening a window draws it, and its first draw reads Studio, so
            // it opens once this update is over. None marks it as opening.
            self.panel_windows.insert(f.panel, None);
            let studio = studio.clone();
            cx.defer(move |cx| open_panel_window(studio, f, cx));
        }
    }

    /// Closes every panel window, as the main window closes.
    pub(super) fn close_panel_windows(&mut self, cx: &mut Context<Self>) {
        for handle in self.panel_windows.drain().filter_map(|(_, h)| h) {
            cx.defer(move |cx| {
                let _ = handle.update(cx, |_, window, _| window.remove_window());
            });
        }
    }
}

fn open_panel_window(studio: Entity<Studio>, f: lasercraft::panels::Floating, cx: &mut App) {
    let panel = f.panel;
    let options = WindowOptions {
        show: true,
        focus: true,
        app_id: Some("lasercraft".into()),
        window_min_size: Some(size(px(160.), px(120.))),
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(f.width), px(f.height)),
            cx,
        ))),
        ..Default::default()
    };
    let view = studio.clone();
    let opened = gpui_kit::open_window(options, cx, move |window, cx| {
        window.set_window_title(&format!("{} – Lasercraft", panel.title()));
        let weak = view.downgrade();
        // Closing the window docks the panel again.
        window.on_window_should_close(cx, move |_, cx| {
            let _ = weak.update(cx, |s, cx| {
                s.panel_windows.remove(&panel);
                s.dock_back(panel, cx);
                cx.notify();
            });
            true
        });
        cx.new(|cx| PanelWindow::new(view, panel, window, cx))
    });
    // PROTOTYPE (#135): official gpui 0.3 opens windows asynchronously.
    cx.spawn(async move |cx| {
        let opened = opened.await;
        cx.update(|cx| open_panel_window_done(studio, panel, opened, cx));
    })
    .detach();
}

fn open_panel_window_done(
    studio: Entity<Studio>,
    panel: lasercraft::panels::Panel,
    opened: anyhow::Result<(AnyWindowHandle, Entity<PanelWindow>)>,
    cx: &mut App,
) {
    studio.update(cx, |s, cx| match opened {
        // The layout may have moved the panel out while the window opened.
        Ok((handle, _)) if s.panel_windows.get(&panel) == Some(&None) => {
            s.panel_windows.insert(panel, Some(handle));
        }
        Ok((handle, _)) => {
            cx.defer(move |cx| {
                let _ = handle.update(cx, |_, window, _| window.remove_window());
            });
        }
        Err(error) => {
            s.panel_windows.remove(&panel);
            s.message = Notice::info(format!(
                "Couldn't open a window for {}: {error:#}",
                panel.title()
            ));
            cx.notify();
        }
    });
}
