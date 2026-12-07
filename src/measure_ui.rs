//! The Measure tool (LightBurn's Measure, Studio's ruler readout): press-drag,
//! or click then click, from A to B shows distance, ΔX, ΔY and angle. Ends snap
//! to shape bounds corners and centres; Shift turns B in 15° steps. The line is
//! transient view state and never edits the document.
use super::*;
use lasercraft::measure;
use lasercraft::model::Point as BedPoint;

/// Snap radius and the drag that separates press-drag from click, click.
const SNAP_PX: f32 = 5.;
const CLICK_PX: f32 = 3.;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Measurement {
    pub from: BedPoint,
    pub to: BedPoint,
    /// B follows the pointer until a release after a drag or a second click.
    pub following: bool,
    press: (f32, f32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pointer {
    Down,
    Move,
    Up,
}

impl Measurement {
    pub fn label(&self, units: DisplayUnits) -> String {
        let m = measure::measure(self.from, self.to);
        format!(
            "{} {}  ΔX {}  ΔY {}  {:.1}°",
            units.format_length(m.distance),
            units.label(),
            units.format_length(m.dx),
            units.format_length(m.dy),
            m.angle_degrees
        )
    }
}

impl Studio {
    /// Feeds one left-button pointer event to the Measure tool; true when it took it.
    pub(super) fn measure_pointer(
        &mut self,
        phase: Pointer,
        position: (f32, f32),
        shift: bool,
    ) -> bool {
        let Some(layout) = current_layout(&self.drawing_layout) else {
            return false;
        };
        if self.drawing.tool != Tool::Measure
            || self.scene != Scene::Editor
            || (phase == Pointer::Down && !layout.contains(position))
        {
            return false;
        }
        let following = self.measurement.filter(|m| m.following);
        let raw = BedPoint {
            x: f64::from((position.0 - layout.origin.0) / layout.scale),
            y: f64::from((position.1 - layout.origin.1) / layout.scale),
        };
        let at = match following {
            Some(m) if shift => measure::constrain(m.from, raw, 15.),
            _ => measure::snap(
                raw,
                &measure::snap_candidates(&self.document),
                f64::from(SNAP_PX / layout.scale),
            )
            .unwrap_or(raw),
        };
        match (phase, following) {
            (Pointer::Down, None) => {
                self.measurement = Some(Measurement {
                    from: at,
                    to: at,
                    following: true,
                    press: position,
                });
            }
            (_, Some(mut m)) => {
                m.to = at;
                let dragged = (position.0 - m.press.0).hypot(position.1 - m.press.1) >= CLICK_PX;
                m.following = match phase {
                    Pointer::Down => false,
                    Pointer::Move => true,
                    Pointer::Up => !dragged,
                };
                self.measurement = Some(m);
            }
            (_, None) => return false,
        }
        if let Some(m) = self.measurement {
            self.message = Notice::info(m.label(self.display_units));
        }
        true
    }

    pub(super) fn measure_overlay(&self, viewport: Viewport) -> Option<Div> {
        let m = self
            .measurement
            .filter(|_| self.drawing.tool == Tool::Measure)?;
        let (from, to) = (
            (viewport.x(m.from.x), viewport.y(m.from.y)),
            (viewport.x(m.to.x), viewport.y(m.to.y)),
        );
        let paint = canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let (ox, oy) = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
                let length = (to.0 - from.0).hypot(to.1 - from.1).max(f32::EPSILON);
                // Ticks stand 6 px either side of each end, across the line.
                let (nx, ny) = (
                    -(to.1 - from.1) / length * 6.,
                    (to.0 - from.0) / length * 6.,
                );
                let mut path = PathBuilder::stroke(px(1.5));
                path.move_to(point(px(ox + from.0), px(oy + from.1)));
                path.line_to(point(px(ox + to.0), px(oy + to.1)));
                for (x, y) in [from, to] {
                    path.move_to(point(px(ox + x - nx), px(oy + y - ny)));
                    path.line_to(point(px(ox + x + nx), px(oy + y + ny)));
                }
                if let Ok(path) = path.build() {
                    window.paint_path(path, rgb(palette().warning));
                }
            },
        )
        .absolute()
        .inset_0();
        let label = div()
            .absolute()
            .left(px((from.0 + to.0) / 2. + 8.))
            .top(px((from.1 + to.1) / 2. + 8.))
            .px(px(5.))
            .py(px(2.))
            .rounded(px(3.))
            .bg(rgb(palette().panel))
            .border_1()
            .border_color(rgb(palette().warning))
            .text_size(px(11.))
            .text_color(rgb(palette().text))
            .whitespace_nowrap()
            .debug_selector(|| "measure-label".into())
            .child(m.label(self.display_units));
        Some(div().absolute().inset_0().child(paint).child(label))
    }
}

#[cfg(test)]
mod tests {
    use super::{BedPoint, DisplayUnits, Measurement};

    #[test]
    fn label_uses_display_units() {
        let m = Measurement {
            from: BedPoint { x: 10., y: 20. },
            to: BedPoint { x: 35.4, y: 20. },
            following: false,
            press: (0., 0.),
        };
        assert_eq!(m.label(DisplayUnits::Mm), "25.4 mm  ΔX 25.4  ΔY 0  0.0°");
        assert_eq!(m.label(DisplayUnits::In), "1 in  ΔX 1  ΔY 0  0.0°");
    }
}
