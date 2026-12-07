//! Panning the canvas: with Studio's Pan (hand) button on, a left drag moves
//! the view instead of selecting or drawing; a middle-button drag pans with
//! any tool, as in LightBurn. The view offset is GUI state only.
use super::*;

#[derive(Clone, Copy, Debug, Default)]
pub struct CanvasPan {
    /// The hand tool is on.
    pub tool: bool,
    /// The pointer position and view offset where the pan drag started.
    pub drag: Option<((f32, f32), (i32, i32))>,
}

impl Studio {
    /// Start a pan for a left press with the hand tool or any middle press.
    pub(super) fn begin_pan(&mut self, event: &MouseDownEvent) -> bool {
        let pans = match event.button {
            MouseButton::Left => self.canvas_pan.tool,
            MouseButton::Middle => true,
            _ => false,
        };
        if !pans || self.scene != Scene::Editor || self.process_tip_open.is_some() {
            return false;
        }
        let at = (f32::from(event.position.x), f32::from(event.position.y));
        self.canvas_pan.drag = Some((at, (self.pan_x, self.pan_y)));
        true
    }
    /// Follow the pointer; a move with no button held ends a pan whose
    /// release was missed.
    pub(super) fn drag_pan(&mut self, event: &MouseMoveEvent) -> bool {
        let Some((start, (x, y))) = self.canvas_pan.drag else {
            return false;
        };
        if event.pressed_button.is_none() {
            self.canvas_pan.drag = None;
            return false;
        }
        let offset = |from: f32, to: Pixels| (f32::from(to) - from).round() as i32;
        self.pan_x = x.saturating_add(offset(start.0, event.position.x));
        self.pan_y = y.saturating_add(offset(start.1, event.position.y));
        true
    }
    pub(super) fn toggle_pan_tool(&mut self) {
        self.canvas_pan.tool = !self.canvas_pan.tool;
        self.message = if self.canvas_pan.tool {
            Notice::progress("Pan: drag the canvas to move the view · Escape to stop")
        } else {
            Notice::done("Pan off")
        };
    }
}
