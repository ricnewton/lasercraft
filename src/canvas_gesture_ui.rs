//! Pointer drafts stay outside the document; mouse-up sends one guarded command.
use crate::{drawing_ui::Layout, selection_ui::Observed};
use lasercraft::{
    composition::TargetBounds,
    curves::CurveTransform,
    handles,
    model::Point,
    snapping,
    text::{TextBox, TextPath, TextSpec},
};
use serde_json::json;

/// What the pointer grabbed: the selection itself, a resize handle, the
/// rotate handle, a selected text's curve handle or the anchor of a text on a
/// path.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Grab {
    Move,
    Resize(handles::ResizeHandle),
    Rotate,
    Curve,
    Anchor,
}

/// The rotate handle sits this many pixels above the top-centre handle.
pub const ROTATE_HANDLE_OFFSET: f32 = 24.;
/// The curve handle sits this many pixels right of the selection's middle
/// right edge, as Studio's round handle does.
pub const CURVE_HANDLE_OFFSET: f32 = 24.;

/// The selected text a curve or anchor drag edits.
#[derive(Clone, Debug, PartialEq)]
pub struct TextGrab {
    pub id: u64,
    pub spec: TextSpec,
    pub transform: CurveTransform,
    /// The straight text's width on the bed, in mm.
    pub width: f64,
}

#[derive(Clone, Debug)]
pub struct Gesture {
    pub origin: Observed,
    pub layout: Layout,
    pub start: (f32, f32),
    pub current: (f32, f32),
    pub bounds: TargetBounds,
    pub grab: Grab,
    /// Resize keeps the aspect ratio without Shift (ratio lock on, or text,
    /// whose size follows a uniform scale); Shift then frees it.
    pub keep_aspect: bool,
    /// The selection's angle before the drag, for Shift steps and the readout.
    pub rotation: f64,
    pub shift: bool,
    pub alt: bool,
    /// The text a `Curve` or `Anchor` grab edits.
    pub text: Option<TextGrab>,
    /// Ctrl held during the drag turns snapping the other way.
    pub ctrl: bool,
    /// The snap correction (mm) added to the pointer's delta, and the smart
    /// guides it lands on.
    pub snap: snapping::Snap,
}
impl Gesture {
    pub fn delta(&self) -> (f64, f64) {
        (
            f64::from((self.current.0 - self.start.0) / self.layout.scale) + self.snap.dx,
            f64::from((self.current.1 - self.start.1) / self.layout.scale) + self.snap.dy,
        )
    }
    /// Snap a move by the selection's edges and centre, a resize by the
    /// dragged handle; rotation and text handles never snap. `None` turns
    /// snapping off.
    pub fn snap_to(&mut self, targets: Option<&snapping::Targets>) {
        self.snap = snapping::Snap::default();
        let Some(targets) = targets else {
            return;
        };
        let tolerance = snapping::SNAP_PIXELS / f64::from(self.layout.scale);
        let b = self.preview();
        self.snap = match self.grab {
            Grab::Move => targets.snap_box(b, tolerance),
            Grab::Resize((hx, hy)) => {
                let edge =
                    |h: i8, at: f64, size: f64| (h != 0).then(|| at + size * f64::from(h + 1) / 2.);
                let xs: Vec<f64> = edge(hx, b.x, b.width).into_iter().collect();
                let ys: Vec<f64> = edge(hy, b.y, b.height).into_iter().collect();
                targets.snap(&xs, &ys, tolerance)
            }
            Grab::Rotate | Grab::Curve | Grab::Anchor => return,
        };
    }
    pub fn moved(&self) -> bool {
        (self.current.0 - self.start.0)
            .abs()
            .max((self.current.1 - self.start.1).abs())
            >= 3.
    }
    fn mm(&self, (x, y): (f32, f32)) -> (f64, f64) {
        (
            f64::from((x - self.layout.origin.0) / self.layout.scale),
            f64::from((y - self.layout.origin.1) / self.layout.scale),
        )
    }
    fn centre(&self) -> (f64, f64) {
        (
            self.bounds.x + self.bounds.width / 2.,
            self.bounds.y + self.bounds.height / 2.,
        )
    }
    fn mode(&self) -> handles::ResizeMode {
        handles::ResizeMode {
            proportional: self.keep_aspect != self.shift,
            from_centre: self.alt,
        }
    }
    /// Selection bounds after the drag; a rotation keeps the original box.
    pub fn preview(&self) -> TargetBounds {
        let (dx, dy) = self.delta();
        match self.grab {
            Grab::Move => TargetBounds {
                x: self.bounds.x + dx,
                y: self.bounds.y + dy,
                ..self.bounds
            },
            Grab::Resize(handle) => handles::resize(self.bounds, handle, (dx, dy), self.mode()),
            Grab::Rotate | Grab::Curve | Grab::Anchor => self.bounds,
        }
    }
    /// The text's spec after a curve or anchor drag. Raising the curve
    /// handle by the straight text's width adds a full circle (360°) of bend,
    /// lowering it bends the other way; an anchor drag puts the text's middle
    /// at the path point nearest the pointer.
    pub fn text_spec(&self) -> Option<TextSpec> {
        let text = self.text.as_ref()?;
        match self.grab {
            Grab::Curve => {
                let rise = -self.delta().1;
                let curve = (text.spec.curve + 360. * rise / text.width)
                    .round()
                    .clamp(-360., 360.);
                Some(TextSpec {
                    curve,
                    // Curved text has auto width.
                    text_box: if curve == 0. {
                        text.spec.text_box
                    } else {
                        TextBox::AutoWidth
                    },
                    ..text.spec.clone()
                })
            }
            Grab::Anchor => {
                let path = text.spec.path.as_ref()?;
                let (x, y) = self.mm(self.current);
                let p = text.transform.affine().inverse() * kurbo::Point::new(x, y);
                let anchor = path.anchor_nearest(Point { x: p.x, y: p.y }).ok()?;
                Some(TextSpec {
                    path: Some(Box::new(TextPath {
                        anchor,
                        ..(**path).clone()
                    })),
                    ..text.spec.clone()
                })
            }
            _ => None,
        }
    }
    /// Clockwise degrees a rotate drag turns the selection; 0 otherwise.
    pub fn turn(&self) -> f64 {
        match self.grab {
            Grab::Rotate => handles::rotate(
                self.centre(),
                self.mm(self.start),
                self.mm(self.current),
                self.rotation,
                self.shift,
            ),
            _ => 0.,
        }
    }
    /// The selection angle the transform fields show during the drag.
    pub fn angle(&self) -> Option<f64> {
        match self.grab {
            Grab::Rotate => Some(handles::normalize_degrees(self.rotation + self.turn())),
            _ => None,
        }
    }
    /// Where a document point lands in the preview.
    pub fn map(&self, (x, y): (f64, f64)) -> (f64, f64) {
        if let Grab::Rotate = self.grab {
            let (cx, cy) = self.centre();
            let (sin, cos) = self.turn().to_radians().sin_cos();
            return (
                cx + (x - cx) * cos - (y - cy) * sin,
                cy + (x - cx) * sin + (y - cy) * cos,
            );
        }
        let (b, p) = (self.bounds, self.preview());
        // A zero extent (a horizontal or vertical line) only translates.
        let along = |at: f64, from: f64, to: f64, old: f64, new: f64| {
            if old > 0. {
                to + (at - from) * new / old
            } else {
                to + at - from
            }
        };
        (
            along(x, b.x, p.x, b.width, p.width),
            along(y, b.y, p.y, b.height, p.height),
        )
    }
    /// The one guarded command that commits the drag, so a drag is one undo step.
    pub fn request(&self) -> (&'static str, serde_json::Value) {
        let (targets, epoch) = (&self.origin.targets, self.origin.epoch);
        match self.grab {
            Grab::Move => {
                let (dx, dy) = self.delta();
                (
                    "translate_targets",
                    json!({"targets":targets,"delta_x":dx,"delta_y":dy,"expected_selection_epoch":epoch}),
                )
            }
            Grab::Resize(handle) => {
                let resize = handles::drag(self.bounds, handle, self.delta(), self.mode());
                let mut args = json!({"targets":targets,"lock_aspect":resize.lock_aspect,
                    "anchor":resize.anchor,"expected_selection_epoch":epoch});
                for (key, size) in [("width", resize.width), ("height", resize.height)] {
                    if let Some(size) = size {
                        args[key] = json!(size);
                    }
                }
                ("resize_targets", args)
            }
            Grab::Rotate => (
                "rotate_targets",
                json!({"targets":targets,"degrees":self.turn(),"expected_selection_epoch":epoch}),
            ),
            Grab::Curve | Grab::Anchor => (
                "set_text",
                json!({"id":self.text.as_ref().map(|text| text.id),"spec":self.text_spec(),"expected_selection_epoch":epoch}),
            ),
        }
    }
}

/// Keep the original pointer-down while guarded selection waits for admission
/// or its authoritative snapshot. Never infer acceptance from matching targets.
#[derive(Clone, Debug)]
pub struct SelectionDrag {
    pub origin: Observed,
    pub target: lasercraft::composition::SelectionTarget,
    pub accepted: Option<Observed>,
    pub layout: Layout,
    pub start: (f32, f32),
    pub current: (f32, f32),
    pub released: bool,
}

/// Local selection rectangle; changing the document or view cancels it.
#[derive(Clone, Debug)]
pub struct Marquee {
    pub origin: Observed,
    pub layout: Layout,
    pub start: (f32, f32),
    pub current: (f32, f32),
    pub additive: bool,
    pub marked_area: Option<String>,
}
impl Marquee {
    pub fn moved(&self) -> bool {
        (self.current.0 - self.start.0)
            .abs()
            .max((self.current.1 - self.start.1).abs())
            >= 3.
    }
    pub fn bounds(&self) -> TargetBounds {
        TargetBounds {
            x: f64::from(
                (self.start.0.min(self.current.0) - self.layout.origin.0) / self.layout.scale,
            ),
            y: f64::from(
                (self.start.1.min(self.current.1) - self.layout.origin.1) / self.layout.scale,
            ),
            width: f64::from((self.current.0 - self.start.0).abs() / self.layout.scale),
            height: f64::from((self.current.1 - self.start.1).abs() / self.layout.scale),
        }
    }
}

/// The handle under `position` (window pixels), resize handles first.
pub fn handle_at(bounds: TargetBounds, layout: Layout, position: (f32, f32)) -> Option<Grab> {
    let near = |(x, y): (f32, f32)| (position.0 - x).abs() <= 4. && (position.1 - y).abs() <= 4.;
    resize_handles(bounds, layout.scale)
        .find(|&handle| near(handle_point(bounds, layout, handle)))
        .map(Grab::Resize)
        .or_else(|| {
            ((bounds.width > 0. || bounds.height > 0.) && near(rotate_handle_point(bounds, layout)))
                .then_some(Grab::Rotate)
        })
}
/// Window position of a resize handle.
pub fn handle_point(
    bounds: TargetBounds,
    layout: Layout,
    (hx, hy): handles::ResizeHandle,
) -> (f32, f32) {
    (
        layout.origin.0 + (bounds.x + bounds.width * f64::from(hx + 1) / 2.) as f32 * layout.scale,
        layout.origin.1 + (bounds.y + bounds.height * f64::from(hy + 1) / 2.) as f32 * layout.scale,
    )
}
/// Window position of the rotate handle: above the top-centre handle, or
/// below the bottom-centre one when the bed's top edge would clip it.
pub fn rotate_handle_point(bounds: TargetBounds, layout: Layout) -> (f32, f32) {
    let (x, y) = handle_point(bounds, layout, (0, -1));
    if y - ROTATE_HANDLE_OFFSET >= layout.origin.1 {
        return (x, y - ROTATE_HANDLE_OFFSET);
    }
    let (x, y) = handle_point(bounds, layout, (0, 1));
    (x, y + ROTATE_HANDLE_OFFSET)
}

/// Hit exactly the visible eight-pixel square. Omit crowded midpoint handles
/// and zero-area selections, so short/open paths remain easy to move.
pub fn resize_handles(bounds: TargetBounds, scale: f32) -> impl Iterator<Item = (i8, i8)> {
    handles::RESIZE_HANDLES.into_iter().filter(move |(x, y)| {
        bounds.width > 0.
            && bounds.height > 0.
            && (*x != 0 || bounds.width * f64::from(scale) >= 32.)
            && (*y != 0 || bounds.height * f64::from(scale) >= 32.)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn gesture(grab: Grab, delta: (f32, f32), shift: bool) -> Gesture {
        Gesture {
            origin: Observed::default(),
            layout: Layout {
                origin: (0., 0.),
                size: (300., 300.),
                scale: 2.,
                generation: 1,
            },
            start: (100., 100.),
            current: (100. + delta.0, 100. + delta.1),
            bounds: TargetBounds {
                x: 30.,
                y: 40.,
                width: 20.,
                height: 10.,
            },
            grab,
            keep_aspect: false,
            rotation: 0.,
            shift,
            alt: false,
            text: None,
            ctrl: false,
            snap: Default::default(),
        }
    }
    #[test]
    fn moves_snap_by_edges_and_resizes_by_the_dragged_handle() {
        // At scale 2, 4 px is 2 mm. The bed's centre is at 150 mm.
        let document = lasercraft::model::Document {
            width_mm: 300.,
            height_mm: 300.,
            ..Default::default()
        };
        let targets = snapping::Targets::new(&document, &[], &[], None);
        // Moving right by 99 mm puts the right edge at 149: it snaps to 150.
        let mut drag = gesture(Grab::Move, (198., 0.), false);
        drag.snap_to(Some(&targets));
        assert_eq!(drag.preview().x, 130.);
        // The bottom-right handle 1 mm short of the bed centre snaps there,
        // the top-left handle by the same delta does not move to it.
        let mut drag = gesture(Grab::Resize((1, 1)), (198., 0.), false);
        drag.snap_to(Some(&targets));
        assert_eq!(drag.preview().width, 120.);
        drag.snap_to(None);
        assert_eq!(drag.preview().width, 119.);
    }
    #[test]
    fn moving_a_flat_line_previews_finite_points() {
        let mut drag = gesture(Grab::Move, (10., 4.), false);
        drag.bounds.height = 0.;
        assert_eq!(drag.map((35., 40.)), (40., 42.));
    }
    #[test]
    fn rotate_knob_moves_below_when_the_bed_top_would_clip_it() {
        let layout = gesture(Grab::Move, (0., 0.), false).layout;
        let at = |y: f64| {
            rotate_handle_point(
                TargetBounds {
                    x: 10.,
                    y,
                    width: 20.,
                    height: 10.,
                },
                layout,
            )
        };
        assert_eq!(at(40.), (40., 80. - ROTATE_HANDLE_OFFSET));
        assert_eq!(at(0.), (40., 20. + ROTATE_HANDLE_OFFSET));
    }
    #[test]
    fn raising_the_curve_handle_by_the_text_width_bends_a_full_circle() {
        let font = lasercraft::text::FontRegistry::bundled().list()[0].clone();
        let mut drag = gesture(Grab::Curve, (0., -10.), false);
        drag.text = Some(TextGrab {
            id: 3,
            spec: TextSpec {
                text_box: TextBox::AutoHeight { width_mm: 40. },
                ..TextSpec::new("Hi", font, 36.)
            },
            transform: CurveTransform::default(),
            width: 20.,
        });
        // 10 px at scale 2 is 5 mm, a quarter of the width: the ends rise 90°
        // and the text takes auto width; lowering it bends down.
        let up = drag.text_spec().unwrap();
        assert_eq!((up.curve, up.text_box), (90., TextBox::AutoWidth));
        drag.current.1 = 200.;
        assert_eq!(drag.text_spec().unwrap().curve, -360.);
        let (name, args) = drag.request();
        assert_eq!(name, "set_text");
        lasercraft::command::Command::parse(name, args).unwrap();
    }
    #[test]
    fn marquee_normalizes_reverse_drag_at_zoom_and_handles_do_not_crowd() {
        let g = gesture(Grab::Resize((1, 1)), (0., 0.), false);
        let m = Marquee {
            origin: g.origin,
            layout: g.layout,
            start: (100., 80.),
            current: (20., 40.),
            additive: false,
            marked_area: None,
        };
        let b = m.bounds();
        assert_eq!((b.x, b.y, b.width, b.height), (10., 20., 40., 20.));
        assert!(m.moved());
        let handles: Vec<_> = resize_handles(g.bounds, 1.).collect();
        assert_eq!(handles.len(), 4);
        assert_eq!(
            resize_handles(
                TargetBounds {
                    height: 0.,
                    ..g.bounds
                },
                1.
            )
            .count(),
            0
        );
    }
    #[test]
    fn shift_toggles_the_aspect_lock_and_alt_resizes_from_the_centre() {
        // 20 px at scale 2 is 10 mm: width +50 %, height unchanged.
        let free = gesture(Grab::Resize((1, 1)), (20., 0.), false);
        assert_eq!((free.preview().width, free.preview().height), (30., 10.));
        let shifted = gesture(Grab::Resize((1, 1)), (20., 0.), true);
        assert_eq!(
            (shifted.preview().width, shifted.preview().height),
            (30., 15.)
        );
        let locked = Gesture {
            keep_aspect: true,
            ..free.clone()
        };
        assert_eq!(locked.preview(), shifted.preview());
        let unlocked = Gesture {
            keep_aspect: true,
            ..shifted
        };
        assert_eq!(unlocked.preview(), free.preview());
        let centred = Gesture { alt: true, ..free };
        let b = centred.preview();
        assert_eq!((b.x, b.width), (20., 40.));
        assert_eq!(centred.map((50., 50.)), (60., 50.));
    }
    #[test]
    fn each_grab_commits_one_shared_command() {
        let move_ = gesture(Grab::Move, (20., 10.), false);
        let resize = gesture(Grab::Resize((-1, 0)), (-20., 0.), false);
        // The pointer starts right of the centre (40, 45) and ends below it.
        let mut rotate = gesture(Grab::Rotate, (0., 0.), false);
        rotate.start = (100., 90.);
        rotate.current = (80., 110.);
        assert!((rotate.turn() - 90.).abs() < 1e-9);
        assert!((rotate.angle().unwrap() - 90.).abs() < 1e-9);
        let (x, y) = rotate.map((50., 45.));
        assert!((x - 40.).abs() < 1e-9 && (y - 55.).abs() < 1e-9);
        assert_eq!(rotate.preview(), rotate.bounds);
        for (drag, action) in [
            (move_, "translate_targets"),
            (resize, "resize_targets"),
            (rotate, "rotate_targets"),
        ] {
            let (name, args) = drag.request();
            assert_eq!(name, action);
            lasercraft::command::Command::parse(name, args).unwrap();
        }
    }
}
