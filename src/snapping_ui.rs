//! Snapping in the editor: the drag hooks that snap moves, resizes and new
//! shapes, the smart guides and ruler guides drawn on the bed, and the toggle.
//! The snap itself is `lasercraft::snapping`; settings and guides are
//! application preferences changed with `set_snapping` and `set_guides`.
use super::*;
use lasercraft::snapping::{Guide, Orientation, SNAP_PIXELS, SnapLine, Targets};

const SMART_GUIDE: u32 = 0xe0409b;
const RULER_GUIDE: u32 = 0x2f9bd8;

#[derive(Clone, Debug, Default)]
pub struct SnapAids {
    pub snapping: lasercraft::app_preferences::Snapping,
    pub guides: Vec<Guide>,
    /// Smart guides of the shape being drawn.
    pub drawing: Vec<SnapLine>,
    /// A guide being dragged out of a ruler, at the pointer.
    pub ruler_drag: Option<Guide>,
    /// The guide a right-click opened the guide menu on.
    pub menu: Option<Guide>,
}

impl Studio {
    /// What a drag snaps to, or `None` while snapping is off. Holding Ctrl
    /// during the drag turns it the other way.
    fn snap_targets(&self, moving: &[u64], ctrl: bool) -> Option<Targets> {
        let aids = &self.snap_aids;
        (aids.snapping.objects != ctrl).then(|| {
            Targets::new(
                &self.document,
                moving,
                &aids.guides,
                aids.snapping.grid.then_some(self.display_units.grid_mm()),
            )
        })
    }
    /// Snap the move or resize in progress after the pointer moved.
    pub(super) fn snap_gesture(&mut self) {
        let Some(drag) = self.canvas_gesture.as_ref() else {
            return;
        };
        let moving =
            lasercraft::controller::resolve_target_leaf_ids(&self.document, &drag.origin.targets)
                .unwrap_or_default();
        let targets = self.snap_targets(&moving, drag.ctrl);
        if let Some(drag) = self.canvas_gesture.as_mut() {
            drag.snap_to(targets.as_ref());
        }
    }
    /// Where a drawing pointer lands with snapping, in window pixels.
    pub(super) fn snap_pointer(&mut self, position: (f32, f32), ctrl: bool) -> (f32, f32) {
        self.snap_aids.drawing.clear();
        let (Some(layout), Some(targets)) = (
            current_layout(&self.drawing_layout),
            self.snap_targets(&[], ctrl),
        ) else {
            return position;
        };
        let scale = f64::from(layout.scale);
        let mm = |p: f32, origin: f32| f64::from(p - origin) / scale;
        let snap = targets.snap(
            &[mm(position.0, layout.origin.0)],
            &[mm(position.1, layout.origin.1)],
            SNAP_PIXELS / scale,
        );
        self.snap_aids.drawing = snap.lines;
        (
            position.0 + (snap.dx * scale) as f32,
            position.1 + (snap.dy * scale) as f32,
        )
    }

    pub(super) fn toggle_snapping(&mut self, cx: &mut Context<Self>) {
        let on = !self.snap_aids.snapping.objects;
        self.save_preference(
            "set_snapping",
            json!({"objects": on}),
            if on { "Snapping on" } else { "Snapping off" },
            cx,
        );
    }
    pub(super) fn toggle_grid_snapping(&mut self, cx: &mut Context<Self>) {
        let on = !self.snap_aids.snapping.grid;
        self.save_preference(
            "set_snapping",
            json!({"grid": on}),
            if on {
                "Snapping to the grid"
            } else {
                "Not snapping to the grid"
            },
            cx,
        );
    }
    fn set_guides(&mut self, guides: Vec<Guide>, saved: &'static str, cx: &mut Context<Self>) {
        self.save_preference("set_guides", json!({"guides": guides}), saved, cx);
    }
    /// Delete the guide the guide menu was opened on, or every guide.
    pub(super) fn delete_guides(&mut self, all: bool, cx: &mut Context<Self>) {
        let target = self.snap_aids.menu.take();
        let mut guides = self.snap_aids.guides.clone();
        guides.retain(|g| !all && Some(*g) != target);
        self.set_guides(
            guides,
            if all {
                "Guides deleted"
            } else {
                "Guide deleted"
            },
            cx,
        );
    }

    /// Start dragging a guide out of the top (horizontal) or left (vertical) ruler.
    pub(super) fn begin_ruler_drag(&mut self, orientation: Orientation, position: (f32, f32)) {
        self.snap_aids.ruler_drag = Some(Guide {
            orientation,
            position: f64::NAN,
        });
        self.move_ruler_drag(position);
    }
    pub(super) fn move_ruler_drag(&mut self, (x, y): (f32, f32)) {
        let (Some(layout), Some(guide)) = (
            current_layout(&self.drawing_layout),
            self.snap_aids.ruler_drag.as_mut(),
        ) else {
            return;
        };
        guide.position = f64::from(match guide.orientation {
            Orientation::Horizontal => (y - layout.origin.1) / layout.scale,
            Orientation::Vertical => (x - layout.origin.0) / layout.scale,
        });
    }
    /// Drop the dragged guide: on the bed it becomes a guide, elsewhere
    /// (back on the ruler) it is dropped.
    pub(super) fn finish_ruler_drag(&mut self, position: (f32, f32), cx: &mut Context<Self>) {
        self.move_ruler_drag(position);
        let Some(guide) = self.snap_aids.ruler_drag.take() else {
            return;
        };
        let extent = match guide.orientation {
            Orientation::Horizontal => self.document.height_mm,
            Orientation::Vertical => self.document.width_mm,
        };
        if (0. ..=extent).contains(&guide.position)
            && self.snap_aids.guides.len() < lasercraft::snapping::MAX_GUIDES
        {
            let mut guides = self.snap_aids.guides.clone();
            guides.push(guide);
            self.set_guides(guides, "Guide added", cx);
        }
    }
    /// The guide within 3 pixels of a window position on the bed.
    pub(super) fn guide_at(&self, (x, y): (f32, f32)) -> Option<Guide> {
        let layout = current_layout(&self.drawing_layout)?;
        self.snap_aids.guides.iter().copied().find(|g| {
            let (at, origin) = match g.orientation {
                Orientation::Horizontal => (y, layout.origin.1),
                Orientation::Vertical => (x, layout.origin.0),
            };
            (origin + g.position as f32 * layout.scale - at).abs() <= 3.
        })
    }

    /// Ruler guides, the guide being dragged out and the smart guides of the
    /// drag or drawing in progress, in bed pixels.
    pub(super) fn snap_overlay(&self, viewport: Viewport) -> Vec<Div> {
        let line = |orientation: Orientation, at: f64, span: Option<(f64, f64)>, color: u32| {
            let at = viewport.x(at);
            let (from, length) = span.map_or((0., 100_000.), |(a, b)| {
                (viewport.x(a), viewport.x(b) - viewport.x(a))
            });
            let el = div().absolute().bg(rgb(color));
            match orientation {
                Orientation::Horizontal => el.top(px(at)).left(px(from)).w(px(length)).h(px(1.)),
                Orientation::Vertical => el.left(px(at)).top(px(from)).h(px(length)).w(px(1.)),
            }
        };
        let smart = if let Some(drag) = self.canvas_gesture.as_ref().filter(|d| d.moved()) {
            drag.snap.lines.as_slice()
        } else if self.drawing.dragging.is_some() {
            self.snap_aids.drawing.as_slice()
        } else {
            &[]
        };
        self.snap_aids
            .guides
            .iter()
            .chain(&self.snap_aids.ruler_drag)
            .filter(|g| g.position.is_finite())
            .map(|g| line(g.orientation, g.position, None, RULER_GUIDE))
            .chain(
                smart
                    .iter()
                    .map(|l| line(l.orientation, l.position, Some((l.from, l.to)), SMART_GUIDE)),
            )
            .collect()
    }

    /// The Snap tick box beside the canvas readout.
    pub(super) fn snap_toggle(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let on = self.snap_aids.snapping.objects;
        div()
            .id("snap-toggle")
            .debug_selector(|| "snap-toggle".into())
            .h(px(32.))
            .px(px(5.))
            .flex()
            .items_center()
            .gap(px(4.))
            .text_size(px(11.))
            .text_color(rgb(palette().text))
            .cursor_pointer()
            .child(
                div()
                    .size(px(12.))
                    .rounded(px(2.))
                    .border_1()
                    .border_color(rgb(if on {
                        palette().accent
                    } else {
                        palette().text_muted
                    }))
                    .when(on, |b| b.bg(rgb(palette().accent))),
            )
            .child("Snap")
            .on_hover(cx.listener(|this, on: &bool, _, cx| {
                this.hover_hint =
                    (*on).then_some("Snap to objects and guides · Ctrl+R · hold Ctrl to override");
                cx.notify();
            }))
            .on_click(cx.listener(|this, _, _, cx| {
                this.toggle_snapping(cx);
                cx.notify();
            }))
    }
}
