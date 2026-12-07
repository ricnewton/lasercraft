//! The Trim tool (LightBurn's Trim, Studio's Scissors): hovering a vector
//! highlights the piece between its crossings that a click removes with
//! `trim_at`. The geometry is `lasercraft::trim`.
use super::*;
use lasercraft::model::Point as Mm;

/// How near the pointer must be to a vector, in screen pixels.
const TRIM_PIXELS: f32 = 5.;
const TRIM_HIGHLIGHT: u32 = 0xe5484d;

/// The piece a click would remove, as polylines in millimetres.
#[derive(Clone, Debug, PartialEq)]
pub struct TrimHover {
    pub target: u64,
    pub at: Mm,
    pub tolerance: f64,
    pub piece: Vec<Vec<(f64, f64)>>,
}

impl Studio {
    /// The vector piece under a window position, when the Trim tool is on.
    fn trim_under(&self, (x, y): (f32, f32)) -> Option<TrimHover> {
        let layout = current_layout(&self.drawing_layout)?;
        if self.drawing.tool != Tool::Trim || !layout.contains((x, y)) {
            return None;
        }
        let at = Mm {
            x: f64::from((x - layout.origin.0) / layout.scale),
            y: f64::from((y - layout.origin.1) / layout.scale),
        };
        let tolerance = f64::from(TRIM_PIXELS / layout.scale);
        let target = lasercraft::trim::trim_target(&self.document, at, tolerance)?;
        let trim = lasercraft::trim::trim_at(&self.document, target, at, tolerance)?;
        let mut piece: Vec<Vec<(f64, f64)>> = Vec::new();
        kurbo::flatten(trim.removed, 0.05, |el| match el {
            kurbo::PathEl::MoveTo(p) => piece.push(vec![(p.x, p.y)]),
            kurbo::PathEl::LineTo(p) => piece
                .last_mut()
                .into_iter()
                .for_each(|l| l.push((p.x, p.y))),
            _ => {}
        });
        Some(TrimHover {
            target,
            at,
            tolerance,
            piece,
        })
    }

    pub(super) fn hover_trim(&mut self, position: (f32, f32)) {
        self.trim_hover = self.trim_under(position);
    }

    /// Remove the piece under the pointer in one undo step.
    pub(super) fn trim_click(&mut self, position: (f32, f32)) {
        if let Some(reason) = self.composition_blocker() {
            self.message = Notice::info(reason);
            return;
        }
        let Some(hover) = self.trim_under(position) else {
            self.message =
                Notice::info("Click a vector between the places where it crosses others");
            return;
        };
        self.trim_hover = None;
        self.dispatch_selection(
            "trim_at",
            json!({
                "target": hover.target,
                "x": hover.at.x,
                "y": hover.at.y,
                "tolerance_mm": hover.tolerance,
            }),
            Transition::Composed,
        );
    }

    /// The hovered piece, drawn over the artwork.
    pub(super) fn trim_overlay(&self, viewport: Viewport) -> Option<impl IntoElement> {
        let piece = self
            .trim_hover
            .as_ref()
            .filter(|_| self.drawing.tool == Tool::Trim)?
            .piece
            .clone();
        Some(
            canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    let mut path = PathBuilder::stroke(px(3.));
                    for line in &piece {
                        for (i, &(x, y)) in line.iter().enumerate() {
                            let p = point(
                                bounds.origin.x + px(viewport.x(x)),
                                bounds.origin.y + px(viewport.y(y)),
                            );
                            if i == 0 {
                                path.move_to(p);
                            } else {
                                path.line_to(p);
                            }
                        }
                    }
                    if let Ok(path) = path.build() {
                        window.paint_path(path, rgb(TRIM_HIGHLIGHT));
                    }
                },
            )
            .absolute()
            .inset_0(),
        )
    }

    /// The left rail's Trim tool.
    pub(super) fn trim_tool_button(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let active = self.drawing.tool == Tool::Trim;
        div()
            .id("trim-tool")
            .debug_selector(|| "trim-tool".into())
            .w(px(50.))
            .h(px(42.))
            .flex()
            .items_center()
            .justify_center()
            .bg(rgb(if active {
                palette().accent_soft
            } else {
                palette().panel
            }))
            .cursor_pointer()
            .hover(|style| style.bg(rgb(palette().accent_soft)))
            .child(icon(Icon::Scissors, palette().text))
            .on_hover(cx.listener(|this, on: &bool, _, cx| {
                this.hover_hint =
                    (*on).then_some("Trim · click a line between crossings to remove that piece");
                cx.notify();
            }))
            .on_click(cx.listener(|this, _, window, cx| {
                let tool = if this.drawing.tool == Tool::Trim {
                    Tool::Select
                } else {
                    Tool::Trim
                };
                this.change_draw_tool(tool);
                this.trim_hover = None;
                if let Some(focus) = this.drawing_focus.as_ref() {
                    focus.focus(window, cx);
                }
                cx.notify();
            }))
    }
}
