//! Studio's pen (Shapes ▸ Vector, P) and node editor on the canvas. The pen
//! drafts a path node by node through the `vector_*` commands: a click adds a
//! sharp node, a click-drag a curve node, a click on the first node closes the
//! path, Enter or Escape finishes it. The node editor (toolbar Edit on a
//! vector) edits one shape with `edit_path`; the geometry lives in
//! `lasercraft::node_edit`.
use super::*;
use lasercraft::controller::ActiveVector;
use lasercraft::model::Point;
use lasercraft::node_edit::{
    self, HandleSide, Node, NodeAlign, NodeContour, NodeKind, NodeRef, PathEdit,
};

/// Pointer reach of nodes, handles and segments, in pixels.
const HIT_PX: f32 = 6.;
/// A press that moves less than this is a click, not a drag.
const DRAG_PX: f32 = 3.;
/// Simplify keeps the path within this distance (mm).
const SIMPLIFY_MM: f64 = 0.1;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum NodeTool {
    #[default]
    Select,
    Insert,
    Delete,
    Break,
    Scissors,
}

/// Studio's node tools: tool, label, key and tooltip.
pub(crate) const NODE_TOOLS: [(NodeTool, &str, &str, &str); 5] = [
    (
        NodeTool::Select,
        "Select",
        "V",
        "Click to select nodes or lines",
    ),
    (
        NodeTool::Insert,
        "Insert",
        "I",
        "Click on a line or curve to insert a new node",
    ),
    (
        NodeTool::Delete,
        "Delete",
        "D",
        "Click to delete an existing node",
    ),
    (
        NodeTool::Break,
        "Break",
        "B",
        "Click to break a shape at a node",
    ),
    (
        NodeTool::Scissors,
        "Scissors",
        "",
        "Click to remove unwanted path between two nodes",
    ),
];

/// Studio's node types: type, label and id.
pub(crate) const NODE_KINDS: [(NodeKind, &str, &str); 4] = [
    (NodeKind::Sharp, "Sharp corner", "node-type-sharp"),
    (
        NodeKind::Symmetric,
        "Perfect symmetry",
        "node-type-symmetric",
    ),
    (
        NodeKind::Asymmetric,
        "Total asymmetry",
        "node-type-asymmetric",
    ),
    (NodeKind::Smooth, "Angled symmetry", "node-type-smooth"),
];

/// Studio's node alignment: alignment, label, shortcut after Ctrl+Shift+, and hint.
pub(crate) const NODE_ALIGN: [(NodeAlign, &str, &str, &str); 6] = [
    (NodeAlign::Left, "Left", "L", "Align left · Ctrl+Shift+L"),
    (
        NodeAlign::HorizontalCenter,
        "Center",
        "E",
        "Horizontal align center · Ctrl+Shift+E",
    ),
    (NodeAlign::Right, "Right", "R", "Align right · Ctrl+Shift+R"),
    (
        NodeAlign::Top,
        "Top",
        "Alt+T",
        "Align top · Ctrl+Shift+Alt+T",
    ),
    (
        NodeAlign::VerticalCenter,
        "Middle",
        "M",
        "Vertical align center · Ctrl+Shift+M",
    ),
    (
        NodeAlign::Bottom,
        "Bottom",
        "B",
        "Align bottom · Ctrl+Shift+B",
    ),
];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Grab {
    Nodes,
    Handle(NodeRef, HandleSide),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct NodeDrag {
    grab: Grab,
    from: (f32, f32),
    to: (f32, f32),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct NodeEditUi {
    pub id: u64,
    pub tool: NodeTool,
    pub selected: Vec<NodeRef>,
    drag: Option<NodeDrag>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct PenUi {
    /// The engine's pen draft as of the last refresh.
    pub draft: Option<ActiveVector>,
    /// A pen press: where the node goes and where the pointer is (window px).
    press: Option<((f32, f32), (f32, f32))>,
    pub edit: Option<NodeEditUi>,
}

fn to_px(layout: drawing_ui::Layout, p: Point) -> (f32, f32) {
    (
        layout.origin.0 + p.x as f32 * layout.scale,
        layout.origin.1 + p.y as f32 * layout.scale,
    )
}
fn to_mm(layout: drawing_ui::Layout, p: (f32, f32)) -> Point {
    Point {
        x: f64::from((p.0 - layout.origin.0) / layout.scale),
        y: f64::from((p.1 - layout.origin.1) / layout.scale),
    }
}
/// A hover listener that shows `text` as the hover hint.
fn hint(
    text: &'static str,
    cx: &mut Context<Studio>,
) -> impl Fn(&bool, &mut Window, &mut App) + 'static {
    cx.listener(move |this, on: &bool, _, cx| {
        this.hover_hint = (*on).then_some(text);
        cx.notify();
    })
}
fn near(a: (f32, f32), b: (f32, f32), reach: f32) -> bool {
    (a.0 - b.0).hypot(a.1 - b.1) <= reach
}

/// The pen node a press makes: `handle` is where a drag ended.
fn pen_node(point: Point, handle: Option<Point>) -> Node {
    Node {
        point,
        handle_in: handle.map(|h| Point {
            x: 2. * point.x - h.x,
            y: 2. * point.y - h.y,
        }),
        handle_out: handle,
    }
}

impl NodeEditUi {
    /// The handles shown: both of each selected node.
    fn handles(&self, contours: &[NodeContour]) -> Vec<(NodeRef, HandleSide, Point, Point)> {
        let mut out = Vec::new();
        for r in &self.selected {
            let Some(n) = contours.get(r.contour).and_then(|c| c.nodes.get(r.node)) else {
                continue;
            };
            for (side, h) in [
                (HandleSide::In, n.handle_in),
                (HandleSide::Out, n.handle_out),
            ] {
                if let Some(h) = h {
                    out.push((*r, side, n.point, h));
                }
            }
        }
        out
    }
    /// The edit the drag in progress makes, in mm.
    fn drag_edit(&self, layout: drawing_ui::Layout) -> Option<PathEdit> {
        let drag = self.drag?;
        if !near(drag.from, drag.to, DRAG_PX) {
            let (a, b) = (to_mm(layout, drag.from), to_mm(layout, drag.to));
            return Some(match drag.grab {
                Grab::Nodes => PathEdit::MoveNodes {
                    nodes: self.selected.clone(),
                    dx: b.x - a.x,
                    dy: b.y - a.y,
                },
                Grab::Handle(node, side) => PathEdit::MoveHandle {
                    node,
                    side,
                    x: b.x,
                    y: b.y,
                    independent: false,
                },
            });
        }
        None
    }
}

impl Studio {
    /// The nodes of the shape being node-edited, with a drag in progress applied.
    pub(crate) fn node_contours(&self) -> Option<Vec<NodeContour>> {
        let edit = self.pen.edit.as_ref()?;
        let shape = self.document.shapes.iter().find(|s| s.id() == edit.id)?;
        let mut contours = node_edit::editable(shape).ok()?;
        if let Some(layout) = current_layout(&self.drawing_layout)
            && let Some(change) = edit.drag_edit(layout)
        {
            let _ = node_edit::apply(&mut contours, &change);
        }
        Some(contours)
    }

    /// The one selected vector shape that the node editor can open.
    pub(crate) fn node_editable(&self) -> Option<u64> {
        if self.scene != Scene::Editor || self.composition_blocker().is_some() {
            return None;
        }
        let ids = lasercraft::controller::resolve_target_leaf_ids(
            &self.document,
            &self.selection.observed.targets,
        )
        .ok()?;
        let [id] = ids.as_slice() else { return None };
        let shape = self.document.shapes.iter().find(|s| s.id() == *id)?;
        node_edit::editable(shape).ok().map(|_| *id)
    }

    pub(crate) fn begin_node_edit(&mut self) {
        let Some(id) = self.node_editable() else {
            self.message = Notice::info("Select one vector shape to edit its nodes");
            return;
        };
        self.change_draw_tool(Tool::Select);
        self.offset_dialog = None;
        self.pen.edit = Some(NodeEditUi {
            id,
            ..Default::default()
        });
        self.message = Notice::progress("Editing nodes · Done or Escape to finish");
    }

    /// Studio's Done: every edit is already applied, one undo step each.
    pub(crate) fn finish_node_edit(&mut self) {
        if self.pen.edit.take().is_some() {
            self.message.clear();
        }
    }

    /// Queue one pen or node command; `then` runs once it applies, otherwise
    /// the reason shows. An idle engine applies it at once; while an edit
    /// waits, the next one would carry a stale revision, so none is queued.
    fn pen_command(
        &mut self,
        action: &str,
        arguments: serde_json::Value,
        then: impl FnOnce(&mut Studio) + 'static,
    ) {
        if !self.queued_edits.is_empty() {
            self.message = Notice::progress("Waiting for the editor…");
            return;
        }
        let command = match cmd::Command::parse(action, arguments) {
            Ok(command) => command,
            Err(error) => {
                self.message = Notice::error(error.message);
                return;
            }
        };
        let request = CommandRequest {
            command,
            expected_document_id: Some(self.metadata.document_id.clone()),
            expected_revision: Some(self.metadata.revision),
            discard_document_id: None,
        };
        self.submit_edit(request, |studio, reply| {
            studio.refresh();
            if reply.ok {
                studio.message.clear();
                then(studio);
            } else {
                studio.message =
                    Notice::error(reply.error.unwrap_or_else(|| "Edit refused".into()));
            }
        });
    }

    /// Apply one node edit to the shape being edited, then `then`.
    fn node_edit(&mut self, edit: PathEdit, then: impl FnOnce(&mut Studio) + 'static) {
        let Some(id) = self.pen.edit.as_ref().map(|e| e.id) else {
            return;
        };
        self.pen_command("edit_path", json!({"id": id, "edit": edit}), then);
    }

    pub(crate) fn node_command(&mut self, edit: PathEdit) {
        self.node_edit(edit, |_| {});
    }

    fn set_node_selection(&mut self, selected: Vec<NodeRef>) {
        if let Some(edit) = self.pen.edit.as_mut() {
            edit.selected = selected;
        }
    }

    /// Edits that renumber nodes clear the node selection.
    pub(crate) fn node_command_clearing(&mut self, edit: PathEdit) {
        self.node_edit(edit, |studio| studio.set_node_selection(Vec::new()));
    }

    pub(crate) fn node_selected(&self) -> Vec<NodeRef> {
        self.pen
            .edit
            .as_ref()
            .map(|e| e.selected.clone())
            .unwrap_or_default()
    }

    /// Join two selected end nodes, or close the open contour of the selection.
    pub(crate) fn join_selected_nodes(&mut self) {
        let selected = self.node_selected();
        let Some(contours) = self.node_contours() else {
            return;
        };
        let edit = match selected.as_slice() {
            [a, b] => PathEdit::JoinNodes { a: *a, b: *b },
            [a, ..] if contours.get(a.contour).is_some_and(|c| !c.closed) => PathEdit::JoinNodes {
                a: NodeRef {
                    contour: a.contour,
                    node: 0,
                },
                b: NodeRef {
                    contour: a.contour,
                    node: contours[a.contour].nodes.len() - 1,
                },
            },
            _ => {
                self.message = Notice::info(
                    "Select two end nodes to join, or a node of an open path to close it",
                );
                return;
            }
        };
        self.node_command_clearing(edit);
    }

    /// Finish the pen draft: an open path from two nodes, otherwise nothing.
    pub(crate) fn pen_finish(&mut self) {
        self.pen.press = None;
        match self.pen.draft.as_ref().map(|d| d.nodes.len()) {
            Some(n) if n >= 2 => self.pen_command("vector_finish", json!({}), |studio| {
                studio.message = Notice::done("Path created");
            }),
            Some(_) => self.pen_command("vector_discard", json!({}), |_| {}),
            None => {}
        }
    }

    /// A pointer press on the bed while the pen or node editor owns it.
    pub(crate) fn pen_mouse_down(
        &mut self,
        position: (f32, f32),
        layout: drawing_ui::Layout,
        shift: bool,
        ctrl: bool,
    ) -> bool {
        if self.drawing.tool == Tool::Vector {
            if self.pen.draft.is_none() {
                self.pen_command("vector_begin", json!({}), |_| {});
                // Refused, or waiting for the editor: this press places nothing.
                if self.pen.draft.is_none() {
                    return true;
                }
            }
            let mut at = self.snap_pointer(position, ctrl);
            if let Some(first) = self.pen.draft.as_ref().and_then(|d| d.nodes.first())
                && self.pen.draft.as_ref().is_some_and(|d| d.nodes.len() >= 2)
                && near(to_px(layout, first.point), position, HIT_PX)
            {
                at = to_px(layout, first.point);
            }
            self.pen.press = Some((at, at));
            return true;
        }
        let Some(edit) = self.pen.edit.clone() else {
            return false;
        };
        let Some(contours) = self.node_contours() else {
            self.pen.edit = None;
            return false;
        };
        let node = contours.iter().enumerate().find_map(|(ci, c)| {
            c.nodes
                .iter()
                .position(|n| near(to_px(layout, n.point), position, HIT_PX))
                .map(|node| NodeRef { contour: ci, node })
        });
        let segment = node_edit::nearest_segment(&contours, to_mm(layout, position))
            .filter(|s| (s.3 as f32) * layout.scale <= HIT_PX);
        match edit.tool {
            NodeTool::Select => {
                if let Some((r, side, ..)) = edit
                    .handles(&contours)
                    .into_iter()
                    .find(|h| near(to_px(layout, h.3), position, HIT_PX))
                {
                    self.start_node_drag(Grab::Handle(r, side), position);
                } else if let Some(r) = node {
                    let mut selected = edit.selected.clone();
                    if shift {
                        if let Some(i) = selected.iter().position(|s| *s == r) {
                            selected.remove(i);
                        } else {
                            selected.push(r);
                        }
                    } else if !selected.contains(&r) {
                        selected = vec![r];
                    }
                    self.set_node_selection(selected);
                    self.start_node_drag(Grab::Nodes, position);
                } else if !shift {
                    self.set_node_selection(Vec::new());
                }
            }
            NodeTool::Insert => {
                if let Some((contour, segment, t, _)) = segment {
                    let insert = PathEdit::InsertNode {
                        contour,
                        segment,
                        t: t.clamp(1e-3, 1. - 1e-3),
                    };
                    self.node_edit(insert, move |studio| {
                        studio.set_node_selection(vec![NodeRef {
                            contour,
                            node: segment + 1,
                        }]);
                    });
                }
            }
            NodeTool::Delete => {
                if let Some(r) = node {
                    self.node_command_clearing(PathEdit::DeleteNodes { nodes: vec![r] });
                }
            }
            NodeTool::Break => {
                if let Some(r) = node {
                    self.node_command_clearing(PathEdit::BreakNode { node: r });
                }
            }
            NodeTool::Scissors => {
                if let Some((contour, segment, ..)) = segment {
                    self.node_command_clearing(PathEdit::DeleteSegment { contour, segment });
                }
            }
        }
        true
    }

    fn start_node_drag(&mut self, grab: Grab, at: (f32, f32)) {
        if let Some(edit) = self.pen.edit.as_mut() {
            edit.drag = Some(NodeDrag {
                grab,
                from: at,
                to: at,
            });
        }
    }

    /// Pointer motion with the button held; true when the pen or node editor took it.
    pub(crate) fn pen_mouse_move(&mut self, position: (f32, f32)) -> bool {
        if let Some((_, to)) = self.pen.press.as_mut() {
            *to = position;
            return true;
        }
        if let Some(drag) = self.pen.edit.as_mut().and_then(|e| e.drag.as_mut()) {
            drag.to = position;
            return true;
        }
        false
    }

    /// Pointer release: place the pen node or apply the node drag.
    pub(crate) fn pen_mouse_up(&mut self, position: (f32, f32)) -> bool {
        let Some(layout) = current_layout(&self.drawing_layout) else {
            return false;
        };
        if let Some((at, _)) = self.pen.press.take() {
            let handle = (!near(at, position, DRAG_PX)).then(|| to_mm(layout, position));
            let point = to_mm(layout, at);
            self.pen_command(
                "vector_add_point",
                json!({"point": point, "handle": handle}),
                |studio| {
                    if studio.pen.draft.is_none() {
                        studio.message = Notice::done("Path created");
                    }
                },
            );
            return true;
        }
        let Some(edit) = self.pen.edit.as_mut() else {
            return false;
        };
        let Some(mut drag) = edit.drag.take() else {
            return false;
        };
        drag.to = position;
        edit.drag = Some(drag);
        let change = edit.drag_edit(layout);
        edit.drag = None;
        if let Some(change) = change {
            self.node_command(change);
        }
        true
    }

    /// Keys of the pen and node editor while the canvas has focus.
    pub(crate) fn pen_key(&mut self, event: &KeyDownEvent) -> bool {
        let m = event.keystroke.modifiers;
        let key = event.keystroke.key.to_ascii_lowercase();
        if self.pen.draft.is_some() && matches!(key.as_str(), "enter" | "escape") {
            self.pen_finish();
            return true;
        }
        let Some(edit) = self.pen.edit.as_ref() else {
            return false;
        };
        let selected = edit.selected.clone();
        if m.control && m.shift && !m.platform {
            let Some(&(align, ..)) = NODE_ALIGN.iter().find(|a| {
                let want_alt = a.2.starts_with("Alt+");
                want_alt == m.alt && a.2.trim_start_matches("Alt+").eq_ignore_ascii_case(&key)
            }) else {
                return false;
            };
            self.node_command(PathEdit::AlignNodes {
                nodes: selected,
                align,
            });
            return true;
        }
        if m.control && !m.shift && !m.alt && key == "l" {
            self.node_command_clearing(PathEdit::Simplify {
                tolerance_mm: SIMPLIFY_MM,
            });
            return true;
        }
        if m.control || m.alt || m.platform {
            return false;
        }
        match key.as_str() {
            "enter" | "escape" => self.finish_node_edit(),
            "delete" | "backspace" if !selected.is_empty() => {
                self.node_command_clearing(PathEdit::DeleteNodes { nodes: selected });
            }
            _ => {
                let Some(&(tool, ..)) = NODE_TOOLS
                    .iter()
                    .find(|t| !t.2.is_empty() && t.2.eq_ignore_ascii_case(&key))
                else {
                    return false;
                };
                if let Some(edit) = self.pen.edit.as_mut() {
                    edit.tool = tool;
                }
            }
        }
        true
    }

    /// The pen draft and the edited path's nodes and handles over the bed.
    pub(crate) fn pen_overlay(&self) -> Option<impl IntoElement + use<>> {
        let layout = current_layout(&self.drawing_layout)?;
        let mut paths: Vec<NodeContour> = Vec::new();
        // (point, filled)
        let mut nodes: Vec<(Point, bool)> = Vec::new();
        let mut handles: Vec<(Point, Point)> = Vec::new();
        if let Some(draft) = &self.pen.draft {
            let mut contour = NodeContour {
                nodes: draft.nodes.clone(),
                closed: false,
            };
            if let Some((at, to)) = self.pen.press {
                let handle = (!near(at, to, DRAG_PX)).then(|| to_mm(layout, to));
                let node = pen_node(to_mm(layout, at), handle);
                if let (Some(h_in), Some(h_out)) = (node.handle_in, node.handle_out) {
                    handles.push((node.point, h_in));
                    handles.push((node.point, h_out));
                }
                contour.nodes.push(node);
            }
            nodes.extend(
                draft
                    .nodes
                    .iter()
                    .enumerate()
                    .map(|(i, n)| (n.point, draft.active_node == Some(i))),
            );
            paths.push(contour);
        }
        if let Some(edit) = &self.pen.edit
            && let Some(contours) = self.node_contours()
        {
            handles.extend(edit.handles(&contours).into_iter().map(|h| (h.2, h.3)));
            for (ci, c) in contours.iter().enumerate() {
                for (ni, n) in c.nodes.iter().enumerate() {
                    let r = NodeRef {
                        contour: ci,
                        node: ni,
                    };
                    nodes.push((n.point, edit.selected.contains(&r)));
                }
            }
            paths.extend(contours);
        }
        if paths.is_empty() {
            return None;
        }
        let path = node_edit::to_path(&paths);
        Some(
            canvas(
                |_, _, _| {},
                move |_, _, window, _| {
                    let at = |p: Point| {
                        let (x, y) = to_px(layout, p);
                        point(px(x), px(y))
                    };
                    let mut stroke = PathBuilder::stroke(px(1.5));
                    kurbo::flatten(&path, 0.05, |el| match el {
                        kurbo::PathEl::MoveTo(p) => stroke.move_to(at(Point { x: p.x, y: p.y })),
                        kurbo::PathEl::LineTo(p) => stroke.line_to(at(Point { x: p.x, y: p.y })),
                        kurbo::PathEl::ClosePath => stroke.close(),
                        _ => {}
                    });
                    if let Ok(stroke) = stroke.build() {
                        window.paint_path(stroke, rgb(palette().accent));
                    }
                    let mut lines = PathBuilder::stroke(px(1.));
                    for (node, handle) in &handles {
                        lines.move_to(at(*node));
                        lines.line_to(at(*handle));
                    }
                    if let Ok(lines) = lines.build() {
                        window.paint_path(lines, rgb(palette().text_muted));
                    }
                    let dot = |centre: Point, radius: f32, fill: bool| {
                        let (x, y) = to_px(layout, centre);
                        let mut b = if fill {
                            PathBuilder::fill()
                        } else {
                            PathBuilder::stroke(px(1.5))
                        };
                        for i in 0..=12 {
                            let a = std::f32::consts::TAU * i as f32 / 12.;
                            let p = point(px(x + radius * a.cos()), px(y + radius * a.sin()));
                            if i == 0 { b.move_to(p) } else { b.line_to(p) }
                        }
                        b.close();
                        b.build().ok()
                    };
                    for (_, handle) in &handles {
                        if let Some(p) = dot(*handle, 3., true) {
                            window.paint_path(p, rgb(palette().accent));
                        }
                    }
                    // Selected nodes are filled, the others hollow.
                    for (node, filled) in &nodes {
                        if let Some(p) = dot(*node, 4., true) {
                            window.paint_path(
                                p,
                                rgb(if *filled {
                                    palette().accent
                                } else {
                                    palette().panel
                                }),
                            );
                        }
                        if let Some(p) = dot(*node, 4., false) {
                            window.paint_path(p, rgb(palette().accent));
                        }
                    }
                },
            )
            .absolute()
            .size_full(),
        )
    }

    /// The selection toolbar's Edit button: node editing for one vector shape.
    pub(crate) fn node_edit_button(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let enabled = self.node_editable().is_some();
        let color = if enabled {
            palette().text
        } else {
            palette().text_muted
        };
        div()
            .id("object-Edit")
            .debug_selector(|| "object-Edit".into())
            .px(px(8.))
            .h(px(28.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap(px(4.))
            .rounded(px(4.))
            .text_size(px(10.))
            .text_color(rgb(color))
            .child(icon(Icon::Path, color))
            .child("Edit")
            .on_hover(hint("Edit the nodes of the path", cx))
            .when(enabled, |el| {
                el.cursor_pointer()
                    .hover(|el| el.bg(rgb(palette().window)))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.begin_node_edit();
                        if let Some(focus) = this.drawing_focus.as_ref() {
                            focus.focus(window, cx);
                        }
                        cx.notify();
                    }))
            })
    }

    /// Studio's node editing toolbar, in place of the selection toolbar.
    pub(crate) fn node_toolbar(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let edit = self.pen.edit.as_ref()?;
        let contours = self.node_contours()?;
        let first = edit
            .selected
            .first()
            .and_then(|r| contours.get(r.contour)?.nodes.get(r.node));
        let button = |id: SharedString, label: SharedString, on: bool, enabled: bool| {
            div()
                .id(id.clone())
                .debug_selector(move || id.to_string())
                .px(px(7.))
                .h(px(26.))
                .flex_shrink_0()
                .flex()
                .items_center()
                .rounded(px(4.))
                .text_size(px(10.))
                .text_color(rgb(if enabled {
                    palette().text
                } else {
                    palette().text_muted
                }))
                .when(on, |el| el.bg(rgb(palette().accent_soft)))
                .when(enabled, |el| {
                    el.cursor_pointer().hover(|el| el.bg(rgb(palette().window)))
                })
                .child(label)
        };
        let some = !edit.selected.is_empty();
        let mut bar = div()
            .id("node-toolbar")
            .debug_selector(|| "node-toolbar".into())
            .max_w_full()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(2.))
            .text_size(px(11.))
            .text_color(rgb(palette().text))
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .id("node-position")
                    .debug_selector(|| "node-position".into())
                    .w(px(120.))
                    .flex_shrink_0()
                    .child(match first {
                        Some(n) => format!(
                            "X {}  Y {}",
                            self.display_units.format_length(n.point.x),
                            self.display_units.format_length(n.point.y)
                        ),
                        None => "X —  Y —".into(),
                    }),
            )
            .child(separator());
        for (kind, label, id) in NODE_KINDS {
            let on = first.is_some_and(|n| n.kind() == kind);
            bar = bar.child(button(id.into(), label.into(), on, some).when(some, |el| {
                el.on_click(cx.listener(move |this, _, _, cx| {
                    let nodes = this.node_selected();
                    this.node_command(PathEdit::SetNodeType { nodes, kind });
                    cx.notify();
                }))
            }));
        }
        bar = bar.child(separator());
        let several = edit.selected.len() >= 2;
        for (align, label, _, tip) in NODE_ALIGN {
            bar = bar.child(
                button(
                    format!("node-align-{label}").to_lowercase().into(),
                    label.into(),
                    false,
                    several,
                )
                .on_hover(hint(tip, cx))
                .when(several, |el| {
                    el.on_click(cx.listener(move |this, _, _, cx| {
                        let nodes = this.node_selected();
                        this.node_command(PathEdit::AlignNodes { nodes, align });
                        cx.notify();
                    }))
                }),
            );
        }
        bar = bar.child(separator());
        for (tool, label, key, tip) in NODE_TOOLS {
            let label = if key.is_empty() {
                label.to_string()
            } else {
                format!("{label} {key}")
            };
            bar = bar.child(
                button(
                    format!("node-tool-{}", label.split(' ').next().unwrap_or_default())
                        .to_lowercase()
                        .into(),
                    label.into(),
                    edit.tool == tool,
                    true,
                )
                .on_hover(hint(tip, cx))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(edit) = this.pen.edit.as_mut() {
                        edit.tool = tool;
                    }
                    cx.notify();
                })),
            );
        }
        bar = bar
            .child(
                button("node-simplify".into(), "Simplify".into(), false, true)
                    .on_hover(hint("Simplify the vector with less nodes · Ctrl+L", cx))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.node_command_clearing(PathEdit::Simplify {
                            tolerance_mm: SIMPLIFY_MM,
                        });
                        cx.notify();
                    })),
            )
            .child(
                button("node-join".into(), "Join".into(), false, some)
                    .on_hover(hint("Join two end nodes, or close the path of a node", cx))
                    .when(some, |el| {
                        el.on_click(cx.listener(|this, _, _, cx| {
                            this.join_selected_nodes();
                            cx.notify();
                        }))
                    }),
            )
            .child(separator())
            .child(
                button("node-done".into(), "Done".into(), false, true).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.finish_node_edit();
                        cx.notify();
                    },
                )),
            );
        Some(bar)
    }
}
