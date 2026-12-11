use lasercraft::{
    model::{Point, Shape},
    session::{ShapeDrawKind, ShapeDrawToken},
};
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Tool {
    #[default]
    Select,
    Line,
    Rectangle,
    Circle,
    Polygon,
    Star,
    Measure,
    /// Studio's pen: click for sharp nodes, click-drag for curves.
    Vector,
    /// Click a vector between its crossings to remove that piece.
    Trim,
}

impl Tool {
    pub fn kind(self) -> Option<ShapeDrawKind> {
        match self {
            Self::Select | Self::Measure | Self::Vector | Self::Trim => None,
            Self::Line => Some(ShapeDrawKind::Line),
            Self::Rectangle => Some(ShapeDrawKind::Rectangle),
            Self::Circle => Some(ShapeDrawKind::Ellipse),
            Self::Polygon => Some(ShapeDrawKind::RegularPolygon),
            Self::Star => Some(ShapeDrawKind::Star),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShapeEscapeRoute {
    FinishDraw,
    KeepShapeMenu,
    SelectTool,
    Delegate,
}

/// The editor canvas has no Input key context, so its focused raw key event
/// must take the same route as the Input Escape action. Focused fields retain
/// their own Escape behavior.
pub fn canvas_escape_key(key: &str, plain: bool, canvas_focused: bool) -> bool {
    canvas_focused && plain && key.eq_ignore_ascii_case("escape")
}

/// Active pointer gestures own Escape. An idle shape tool may take it only
/// while the editor canvas itself has focus, allowing Text and numeric inputs
/// to run their existing Escape handlers.
pub fn shape_escape_route(
    drawing: bool,
    shape_menu_open: bool,
    tool: Tool,
    editor_canvas_focused: bool,
) -> ShapeEscapeRoute {
    if drawing {
        ShapeEscapeRoute::FinishDraw
    } else if shape_menu_open {
        ShapeEscapeRoute::KeepShapeMenu
    } else if tool != Tool::Select && editor_canvas_focused {
        ShapeEscapeRoute::SelectTool
    } else {
        ShapeEscapeRoute::Delegate
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    pub origin: (f32, f32),
    pub size: (f32, f32),
    pub scale: f32,
    pub generation: u64,
}

impl Layout {
    pub fn contains(self, position: (f32, f32)) -> bool {
        position.0.is_finite()
            && position.1.is_finite()
            && position.0 >= self.origin.0
            && position.1 >= self.origin.1
            && position.0 <= self.origin.0 + self.size.0
            && position.1 <= self.origin.1 + self.size.1
    }
}

pub type LayoutTracker = Arc<Mutex<Option<Layout>>>;

pub fn update_layout(tracker: &LayoutTracker, origin: (f32, f32), size: (f32, f32), scale: f32) {
    if let Ok(mut active) = tracker.lock() {
        let changed = active
            .as_ref()
            .is_none_or(|old| old.origin != origin || old.size != size || old.scale != scale);
        if changed {
            let generation = active
                .as_ref()
                .map_or(1, |old| old.generation.saturating_add(1));
            *active = Some(Layout {
                origin,
                size,
                scale,
                generation,
            });
        }
    }
}

pub fn current_layout(tracker: &LayoutTracker) -> Option<Layout> {
    tracker.lock().ok().and_then(|active| *active)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bounds {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LineGesture {
    pub start: Point,
    pub end_point: Point,
}

/// Line keeps its directed endpoint and exact zero axes. The five-pixel rule
/// belongs to pointer admission, not persisted model geometry.
pub fn gesture_line(
    layout: Layout,
    anchor: (f32, f32),
    release: (f32, f32),
    shift: bool,
) -> Result<Option<LineGesture>, &'static str> {
    if !layout.contains(anchor)
        || !layout.contains(release)
        || !layout.scale.is_finite()
        || layout.scale <= 0.0
    {
        return Err("Drawing pointer or layout changed");
    }
    let (mut dx, mut dy) = (release.0 - anchor.0, release.1 - anchor.1);
    if shift {
        if dx.abs() > dy.abs() {
            dy = 0.0;
        } else {
            dx = 0.0;
        }
    }
    if dx.abs() < 5.0 && dy.abs() < 5.0 {
        return Ok(None);
    }
    let scale = f64::from(layout.scale);
    let gesture = LineGesture {
        start: Point {
            x: f64::from(anchor.0 - layout.origin.0) / scale,
            y: f64::from(anchor.1 - layout.origin.1) / scale,
        },
        end_point: Point {
            x: f64::from(dx) / scale,
            y: f64::from(dy) / scale,
        },
    };
    if [
        gesture.start.x,
        gesture.start.y,
        gesture.end_point.x,
        gesture.end_point.y,
        gesture.start.x + gesture.end_point.x,
        gesture.start.y + gesture.end_point.y,
    ]
    .into_iter()
    .all(f64::is_finite)
    {
        Ok(Some(gesture))
    } else {
        Err("Drawing Line is invalid")
    }
}

/// Squared distance to the finite open segment, measured in screen pixels.
pub fn line_hit(start: (f32, f32), end: (f32, f32), at: (f32, f32), tolerance: f32) -> bool {
    if ![start.0, start.1, end.0, end.1, at.0, at.1, tolerance]
        .into_iter()
        .all(f32::is_finite)
        || tolerance < 0.0
    {
        return false;
    }
    let dx = end.0 - start.0;
    let dy = end.1 - start.1;
    let length_squared = dx * dx + dy * dy;
    let projection = if length_squared > 0.0 {
        ((at.0 - start.0) * dx + (at.1 - start.1) * dy) / length_squared
    } else {
        0.0
    }
    .clamp(0.0, 1.0);
    let distance_x = at.0 - (start.0 + projection * dx);
    let distance_y = at.1 - (start.1 + projection * dy);
    distance_x * distance_x + distance_y * distance_y <= tolerance * tolerance
}

/// `Some(None)` means a later non-Line's existing overlay owns the hit.
/// `Some(Some(id))` admits only a stroke-local Line hit.
pub fn topmost_line_hit(
    shapes: &[Shape],
    local: (f32, f32),
    pixels_per_mm: f32,
    tolerance: f32,
) -> Option<Option<u64>> {
    if !pixels_per_mm.is_finite() || pixels_per_mm <= 0.0 {
        return None;
    }
    shapes.iter().rev().find_map(|shape| match shape {
        Shape::Line { id, .. } => {
            let [start, end] = shape.world_line_endpoints().ok()?;
            let from = (
                start.x as f32 * pixels_per_mm,
                start.y as f32 * pixels_per_mm,
            );
            let to = (end.x as f32 * pixels_per_mm, end.y as f32 * pixels_per_mm);
            line_hit(from, to, local, tolerance).then_some(Some(*id))
        }
        Shape::Bitmap { .. }
        | Shape::Rectangle { .. }
        | Shape::RegularPolygon { .. }
        | Shape::Star { .. }
        | Shape::Ellipse { .. }
        | Shape::Path { .. }
        | Shape::CurvePath { .. }
        | Shape::Text { .. }
        | Shape::Outline { .. }
        | Shape::Code { .. } => {
            let (x, y, w, h) = shape.bounds();
            let (x, y, w, h) = (
                x as f32 * pixels_per_mm,
                y as f32 * pixels_per_mm,
                (w as f32 * pixels_per_mm).max(6.0),
                (h as f32 * pixels_per_mm).max(6.0),
            );
            (local.0 >= x && local.0 <= x + w && local.1 >= y && local.1 <= y + h).then_some(None)
        }
    })
}

/// The selected shape retains its handles in its own drawing tool. Handles are
/// presentation only; interactive resizing still requires Select mode.
/// The drawing tool that makes `shape`, if one does.
pub fn drawing_tool(shape: &Shape) -> Option<Tool> {
    match shape {
        Shape::Line { .. } => Some(Tool::Line),
        Shape::Rectangle { .. } => Some(Tool::Rectangle),
        Shape::Ellipse { .. } => Some(Tool::Circle),
        Shape::RegularPolygon { .. } => Some(Tool::Polygon),
        Shape::Star { .. } => Some(Tool::Star),
        Shape::Bitmap { .. }
        | Shape::Path { .. }
        | Shape::CurvePath { .. }
        | Shape::Text { .. }
        | Shape::Outline { .. }
        | Shape::Code { .. } => None,
    }
}

pub fn selection_handles_visible(
    tool: Tool,
    selected_shape_tool: Option<Tool>,
    highlighted: bool,
) -> bool {
    highlighted && (tool == Tool::Select || selected_shape_tool == Some(tool))
}

/// `None` means the source-observed CSS admission discarded this gesture.
pub fn gesture_bounds(
    layout: Layout,
    anchor: (f32, f32),
    release: (f32, f32),
    shift: bool,
) -> Result<Option<Bounds>, &'static str> {
    if !layout.contains(anchor)
        || !layout.contains(release)
        || !layout.scale.is_finite()
        || layout.scale <= 0.0
    {
        return Err("Drawing pointer or layout changed");
    }
    let x0 = anchor.0 - layout.origin.0;
    let y0 = anchor.1 - layout.origin.1;
    let x1 = release.0 - layout.origin.0;
    let mut y1 = release.1 - layout.origin.1;
    if shift {
        let dy = y1 - y0;
        let direction = if dy > 0.0 {
            1.0
        } else if dy < 0.0 {
            -1.0
        } else {
            0.0
        };
        y1 = y0 + direction * (x1 - x0).abs();
    }
    // Shapes may hang off the bed; the document refuses one that misses it.
    if y1 < -layout.size.1 || y1 > 2.0 * layout.size.1 {
        return Err("Drawing edge is too far from the canvas");
    }
    let left = x0.min(x1);
    let top = y0.min(y1);
    let width_css = (x1 - x0).abs();
    let height_css = (y1 - y0).abs();
    if width_css < 5.0 && height_css < 5.0 {
        return Ok(None);
    }
    let scale = f64::from(layout.scale);
    let bounds = Bounds {
        x: f64::from(left) / scale,
        y: f64::from(top) / scale,
        width: (f64::from(width_css) / scale).max(0.01),
        height: (f64::from(height_css) / scale).max(0.01),
    };
    if [bounds.x, bounds.y, bounds.width, bounds.height]
        .into_iter()
        .all(f64::is_finite)
    {
        Ok(Some(bounds))
    } else {
        Err("Drawing bounds are invalid")
    }
}

/// Polygon and Star use the rendered contour's CSS bounding box for pointer
/// admission. Their nominal rectangle can be larger than the actual outline.
/// The stored nominal bounds still come from the drag and retain flat axes.
pub fn gesture_primitive_bounds(
    layout: Layout,
    anchor: (f32, f32),
    release: (f32, f32),
    shift: bool,
    kind: Tool,
) -> Result<Option<Bounds>, &'static str> {
    if !matches!(kind, Tool::Polygon | Tool::Star) {
        return Err("Drawing tool is not Polygon or Star");
    }
    // The nominal-bounds helper admits both 5×4 and 6×4 CSS gestures. Only
    // the projected contour distinguishes their observed admission results.
    let Some(bounds) = gesture_bounds(layout, anchor, release, shift)? else {
        return Ok(None);
    };
    let projected = match kind {
        Tool::Polygon => lasercraft::primitives::polygon_vertices(bounds.width, bounds.height, 3),
        Tool::Star => lasercraft::primitives::star_vertices(bounds.width, bounds.height, 5, 0.382),
        _ => unreachable!("checked above"),
    }
    .map_err(|_| "Drawing Polygon or Star projection is invalid")?;
    let (_, _, width, height) = lasercraft::primitives::world_bounds(&projected)
        .map_err(|_| "Drawing Polygon or Star projection is invalid")?;
    let scale = f64::from(layout.scale);
    if width * scale < 5.0 && height * scale < 5.0 {
        Ok(None)
    } else {
        Ok(Some(bounds))
    }
}

#[derive(Clone, Debug)]
pub struct Dragging {
    pub token: ShapeDrawToken,
    pub kind: ShapeDrawKind,
    pub anchor: (f32, f32),
    pub current: (f32, f32),
    pub shift: bool,
    pub layout: Layout,
    pub document_id: String,
    pub revision: u64,
    pub selection_epoch: u64,
}

#[derive(Clone, Debug)]
pub struct Finishing {
    pub serial: u64,
    pub token: ShapeDrawToken,
    pub deferred_tool: Tool,
}

#[derive(Default)]
pub struct DrawingUi {
    pub tool: Tool,
    pub dragging: Option<Dragging>,
    pub finishing: Option<Finishing>,
    next_serial: u64,
}

impl DrawingUi {
    pub fn begin(&mut self, drag: Dragging) -> Result<(), &'static str> {
        if self.dragging.is_some()
            || self.finishing.is_some()
            || self.tool.kind() != Some(drag.kind)
        {
            return Err("Another drawing is active");
        }
        self.dragging = Some(drag);
        Ok(())
    }

    pub fn reserve_finish(&mut self, deferred_tool: Tool) -> Option<(u64, Dragging)> {
        if self.finishing.is_some() {
            return None;
        }
        let drag = self.dragging.take()?;
        self.next_serial = self.next_serial.saturating_add(1);
        let serial = self.next_serial;
        self.finishing = Some(Finishing {
            serial,
            token: drag.token.clone(),
            deferred_tool,
        });
        Some((serial, drag))
    }

    pub fn settled(&mut self, serial: u64) -> bool {
        let Some(finishing) = self
            .finishing
            .as_ref()
            .filter(|state| state.serial == serial)
        else {
            return false;
        };
        self.tool = finishing.deferred_tool;
        self.finishing = None;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout(scale: f32) -> Layout {
        Layout {
            origin: (100.0, 50.0),
            size: (300.0, 300.0),
            scale,
            generation: 1,
        }
    }

    #[test]
    fn css_admission_shift_release_reverse_and_zero_axis_use_actual_scale() {
        assert!(
            gesture_bounds(layout(2.0), (120.0, 70.0), (124.0, 74.0), false)
                .unwrap()
                .is_none()
        );
        let six_by_four = gesture_bounds(layout(2.0), (120.0, 70.0), (126.0, 74.0), false)
            .unwrap()
            .unwrap();
        assert_eq!((six_by_four.width, six_by_four.height), (3.0, 2.0));
        assert!(
            gesture_bounds(layout(4.0), (120.0, 70.0), (124.0, 74.0), false)
                .unwrap()
                .is_none()
        );
        assert!(
            gesture_bounds(layout(4.0), (120.0, 70.0), (126.0, 74.0), false)
                .unwrap()
                .is_some()
        );
        let reverse = gesture_bounds(layout(2.0), (150.0, 100.0), (120.0, 80.0), false)
            .unwrap()
            .unwrap();
        assert_eq!(
            (reverse.x, reverse.y, reverse.width, reverse.height),
            (10.0, 15.0, 15.0, 10.0)
        );
        let shifted = gesture_bounds(layout(2.0), (120.0, 70.0), (150.0, 80.0), true)
            .unwrap()
            .unwrap();
        assert_eq!((shifted.width, shifted.height), (15.0, 15.0));
        // A child overlay may cause an out-of-hover event while the pointer
        // remains inside the measured bed. Event name is not geometry.
        assert!(
            gesture_bounds(layout(2.0), (120.0, 70.0), (150.0, 80.0), false)
                .unwrap()
                .is_some()
        );
        assert!(gesture_bounds(layout(2.0), (120.0, 70.0), (401.0, 80.0), false).is_err());
        let horizontal = gesture_bounds(layout(2.0), (120.0, 70.0), (170.0, 70.0), false)
            .unwrap()
            .unwrap();
        assert_eq!(horizontal.height, 0.01);
        let horizontal_shift = gesture_bounds(layout(2.0), (120.0, 70.0), (170.0, 70.0), true)
            .unwrap()
            .unwrap();
        assert_eq!(horizontal_shift.height, 0.01);
        let vertical = gesture_bounds(layout(2.0), (120.0, 70.0), (120.0, 120.0), false)
            .unwrap()
            .unwrap();
        assert_eq!(vertical.width, 0.01);
        assert!(
            gesture_bounds(layout(2.0), (120.0, 70.0), (120.0, 120.0), true)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn line_keeps_signed_delta_release_shift_and_exact_flat_axes() {
        let reference = layout(2.0);
        let forward = gesture_line(reference, (120.0, 70.0), (146.0, 86.0), false)
            .unwrap()
            .unwrap();
        assert_eq!(forward.start, Point { x: 10.0, y: 10.0 });
        assert_eq!(forward.end_point, Point { x: 13.0, y: 8.0 });
        let reverse = gesture_line(reference, (146.0, 86.0), (120.0, 70.0), false)
            .unwrap()
            .unwrap();
        assert_eq!(reverse.end_point, Point { x: -13.0, y: -8.0 });
        let horizontal = gesture_line(reference, (120.0, 70.0), (146.0, 86.0), true)
            .unwrap()
            .unwrap();
        assert_eq!(horizontal.end_point, Point { x: 13.0, y: 0.0 });
        let tie = gesture_line(reference, (120.0, 70.0), (140.0, 90.0), true)
            .unwrap()
            .unwrap();
        assert_eq!(tie.end_point, Point { x: 0.0, y: 10.0 });
        let unsnapped_release = gesture_line(reference, (120.0, 70.0), (146.0, 86.0), false)
            .unwrap()
            .unwrap();
        assert_eq!(unsnapped_release.end_point, forward.end_point);
        let vertical = gesture_line(reference, (120.0, 70.0), (120.0, 90.0), false)
            .unwrap()
            .unwrap();
        assert_eq!(vertical.end_point, Point { x: 0.0, y: 10.0 });
    }

    #[test]
    fn line_threshold_is_in_layout_pixels_and_hit_is_segment_local() {
        for scale in [2.0, 4.0] {
            let l = layout(scale);
            assert!(
                gesture_line(l, (120.0, 70.0), (124.0, 74.0), false)
                    .unwrap()
                    .is_none()
            );
            assert!(
                gesture_line(l, (120.0, 70.0), (125.0, 74.0), false)
                    .unwrap()
                    .is_some()
            );
            assert!(
                gesture_line(l, (120.0, 70.0), (120.0, 70.0), false)
                    .unwrap()
                    .is_none()
            );
        }
        assert!(line_hit((0.0, 0.0), (20.0, 20.0), (10.0, 11.0), 5.0));
        assert!(!line_hit((0.0, 0.0), (20.0, 20.0), (2.0, 18.0), 5.0));
        assert!(line_hit((5.0, 0.0), (5.0, 20.0), (8.0, 10.0), 5.0));
        assert!(!line_hit((5.0, 0.0), (5.0, 20.0), (11.0, 10.0), 5.0));
        assert!(!line_hit((0.0, 0.0), (20.0, 20.0), (f32::NAN, 0.0), 5.0));
    }

    #[test]
    fn primitive_admission_uses_projected_bbox_not_nominal_drag() {
        for scale in [2.0, 4.0] {
            let l = layout(scale);
            for tool in [Tool::Polygon, Tool::Star] {
                for (dx, dy, admitted) in [
                    (4.0, 4.0, false),
                    (5.0, 4.0, false),
                    (6.0, 4.0, true),
                    (50.0, 0.0, true),
                    (0.0, 50.0, true),
                    (0.0, 0.0, false),
                ] {
                    let bounds = gesture_primitive_bounds(
                        l,
                        (120.0, 70.0),
                        (120.0 + dx, 70.0 + dy),
                        false,
                        tool,
                    )
                    .unwrap();
                    assert_eq!(bounds.is_some(), admitted, "{tool:?} {dx}×{dy} at {scale}");
                    if let Some(bounds) = bounds {
                        assert!(bounds.width >= 0.01 && bounds.height >= 0.01);
                    }
                }
                let shifted = gesture_primitive_bounds(l, (120.0, 70.0), (140.0, 80.0), true, tool)
                    .unwrap()
                    .unwrap();
                assert_eq!(shifted.width, shifted.height);
                let reverse =
                    gesture_primitive_bounds(l, (140.0, 80.0), (120.0, 70.0), false, tool)
                        .unwrap()
                        .unwrap();
                assert!(reverse.x >= 0.0 && reverse.y >= 0.0);
            }
        }
    }

    #[test]
    fn mixed_shape_hit_respects_document_order_and_open_stroke() {
        let line = Shape::Line {
            id: 1,
            start: Point { x: 10.0, y: 10.0 },
            end_point: Point { x: 20.0, y: 20.0 },
            transform: Default::default(),
        };
        let rectangle = Shape::Rectangle {
            reflection: Default::default(),
            corners: Default::default(),
            transform: Default::default(),
            id: 2,
            x: 18.0,
            y: 18.0,
            width: 4.0,
            height: 4.0,
        };
        assert_eq!(
            topmost_line_hit(std::slice::from_ref(&line), (15.0, 25.0), 1.0, 5.0),
            None
        );
        assert_eq!(
            topmost_line_hit(std::slice::from_ref(&line), (20.0, 20.0), 1.0, 5.0),
            Some(Some(1))
        );
        assert_eq!(
            topmost_line_hit(&[line.clone(), rectangle.clone()], (20.0, 20.0), 1.0, 5.0),
            Some(None)
        );
        assert_eq!(
            topmost_line_hit(&[rectangle, line], (20.0, 20.0), 1.0, 5.0),
            Some(Some(1))
        );
    }

    #[test]
    fn selected_line_handles_remain_visible_in_line_tool_without_enabling_other_shapes() {
        assert!(selection_handles_visible(
            Tool::Line,
            Some(Tool::Line),
            true
        ));
        assert!(!selection_handles_visible(
            Tool::Line,
            Some(Tool::Rectangle),
            true
        ));
        assert!(!selection_handles_visible(
            Tool::Line,
            Some(Tool::Line),
            false
        ));
        assert!(selection_handles_visible(Tool::Select, None, true));
        assert!(!selection_handles_visible(
            Tool::Rectangle,
            Some(Tool::Line),
            true
        ));
        assert!(selection_handles_visible(
            Tool::Polygon,
            Some(Tool::Polygon),
            true
        ));
        assert!(selection_handles_visible(
            Tool::Star,
            Some(Tool::Star),
            true
        ));
    }

    #[test]
    fn moving_layout_has_new_generation_without_zoom_change() {
        let tracker: LayoutTracker = Arc::new(Mutex::new(None));
        update_layout(&tracker, (100.0, 50.0), (300.0, 300.0), 2.0);
        let first = current_layout(&tracker).unwrap();
        update_layout(&tracker, (100.0, 50.0), (300.0, 300.0), 2.0);
        assert_eq!(current_layout(&tracker), Some(first));
        update_layout(&tracker, (101.0, 50.0), (300.0, 300.0), 2.0);
        assert_eq!(
            current_layout(&tracker).unwrap().generation,
            first.generation + 1
        );
        assert!(gesture_bounds(first, (120.0, 70.0), (150.0, 80.0), false).is_ok());
    }

    #[test]
    fn finish_reservation_is_single_owner_and_deferred_switch_is_stable() {
        let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        let (document, vector, metadata) = handle.editor_snapshot();
        assert!(document.shapes.is_empty());
        let token = handle
            .begin_shape_draw(
                ShapeDrawKind::Rectangle,
                &metadata.document_id,
                metadata.revision,
                vector.selection_epoch,
            )
            .unwrap();
        let mut ui = DrawingUi {
            tool: Tool::Rectangle,
            ..DrawingUi::default()
        };
        ui.begin(Dragging {
            token: token.clone(),
            kind: ShapeDrawKind::Rectangle,
            anchor: (120., 70.),
            current: (150., 90.),
            shift: false,
            layout: layout(2.),
            document_id: metadata.document_id,
            revision: metadata.revision,
            selection_epoch: vector.selection_epoch,
        })
        .unwrap();
        let (serial, drawn) = ui.reserve_finish(Tool::Circle).unwrap();
        assert_eq!(drawn.token, token);
        assert!(ui.reserve_finish(Tool::Select).is_none());
        assert!(!ui.settled(serial + 1));
        assert!(ui.settled(serial));
        assert_eq!(ui.tool, Tool::Circle);
        assert!(handle.cancel_shape_draw(token));
    }

    #[test]
    fn idle_shape_escape_delegates_to_focused_text_and_numeric_inputs() {
        for tool in [Tool::Line, Tool::Rectangle, Tool::Circle] {
            // Both text draft and numeric editor focus displace the exact
            // canvas focus handle. The root capture must leave Escape alone.
            for _focused_field in ["Text draft", "numeric field"] {
                assert_eq!(
                    shape_escape_route(false, false, tool, false),
                    ShapeEscapeRoute::Delegate
                );
            }
            assert_eq!(
                shape_escape_route(false, false, tool, true),
                ShapeEscapeRoute::SelectTool
            );
            assert_eq!(
                shape_escape_route(true, false, tool, false),
                ShapeEscapeRoute::FinishDraw
            );
        }
        assert_eq!(
            shape_escape_route(false, true, Tool::Circle, true),
            ShapeEscapeRoute::KeepShapeMenu
        );
    }

    #[test]
    fn focused_canvas_raw_escape_only_routes_plain_escape() {
        assert!(canvas_escape_key("Escape", true, true));
        assert!(canvas_escape_key("escape", true, true));
        assert!(!canvas_escape_key("Escape", false, true));
        assert!(!canvas_escape_key("Escape", true, false));
        assert!(!canvas_escape_key("R", true, true));
    }
}

#[cfg(test)]
mod retained_line_frame_hit_tests {
    use super::*;
    #[test]
    fn stroke_hit_uses_world_endpoints_instead_of_local_payload() {
        let line = Shape::Line {
            id: 7,
            start: lasercraft::model::Point { x: 10., y: 20. },
            end_point: lasercraft::model::Point { x: -4., y: 3. },
            transform: lasercraft::curves::CurveTransform {
                scale_x: -1.,
                scale_y: 2.,
                skew_x: 0.5,
                translate_x: 60.,
                translate_y: 30.,
                ..Default::default()
            },
        };
        assert_eq!(
            topmost_line_hit(std::slice::from_ref(&line), (60., 70.), 1., 0.5),
            Some(Some(7))
        );
        assert_eq!(topmost_line_hit(&[line], (10., 20.), 1., 0.5), None);
    }
}
