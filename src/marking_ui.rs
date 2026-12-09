//! Presentation state for shared, transient marking regions.
//! All authority (points, revisions, phase and areas) comes from SessionHandle.
use lasercraft::session::LiveReply;
use serde_json::Value;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Modal {
    #[default]
    Closed,
    Picker,
    Capture,
    ConfirmDiscard,
    Interrupted,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Area {
    pub id: String,
    pub shape: Shape,
    pub points: Vec<Point>,
    pub circle: Option<Circle>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Shape {
    #[default]
    Rectangle,
    Circle,
    Polygon,
    Line,
}

impl Shape {
    pub fn count(self) -> usize {
        match self {
            Self::Rectangle | Self::Line => 2,
            Self::Circle | Self::Polygon => 3,
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Rectangle => "rectangle",
            Self::Circle => "circle",
            Self::Polygon => "polygon",
            Self::Line => "line",
        }
    }

    pub fn guide(self) -> &'static str {
        match self {
            Self::Rectangle => "Mark two points on different horizontal lines to form a rectangle.",
            Self::Circle => {
                "Mark any three points not on the same line to generate a circular processing area."
            }
            Self::Polygon => {
                "Mark three points or more, and end the marking. The first and last points are connected to form a polygon."
            }
            Self::Line => "Mark at least two points to form a circle.",
        }
    }

    pub fn fixed_capture_rows(self) -> Option<usize> {
        match self {
            Self::Rectangle | Self::Line => Some(2),
            Self::Circle => Some(3),
            Self::Polygon => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Rectangle => "Rectangle",
            Self::Circle => "Circle",
            Self::Polygon => "Polygon",
            Self::Line => "Line",
        }
    }
}

fn failure_message(error: Option<&str>) -> &'static str {
    match error {
        Some("DeviceNotIdle") => {
            "The laser is busy, so nothing was sent. Wait until it is idle, then mark the area again."
        }
        Some("HomingInterrupted") => {
            "The laser needs homing before it can mark an area, so nothing was sent. Home it, then mark the area again."
        }
        Some("Timeout" | "CommandTimeout") => {
            "The device did not respond in time. Marking stopped before completion"
        }
        Some("Disconnected" | "Transport") => "The device connection was interrupted while marking",
        Some("InvalidFrame" | "WrongMessageType" | "OversizedMessage") => {
            "The device sent a marking message Lasercraft could not interpret"
        }
        Some("Cancelled") => "Marking was interrupted before completion",
        _ => "Marking stopped before completion. Open Details for the reported error",
    }
}

pub fn warning_label(warning: &str) -> &'static str {
    match warning {
        "point_outside_display_range" => {
            "The reported point is too large to display. Captured points are kept; mark again."
        }
        "point_outside_workspace" => {
            "Point outside the 300 × 300 mm workspace. Move the head inside the workspace and mark again."
        }
        "device.m1lite.not_enough_points" | "not_enough_points" => {
            "More points are needed. Captured points are kept; mark the remaining points."
        }
        "device.m1lite.same_line_points3" | "same_line_points3" => {
            "The three points cannot be on the same line."
        }
        "degenerate_circle" => "Choose three points that form a circle",
        "no_completed_region" => "Complete an area with End marking before choosing Done",
        _ => "Review the captured points before continuing",
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Circle {
    pub center: Point,
    pub radius_mm: f64,
    pub bounds_mm: (f64, f64, f64, f64),
}

pub fn rectangle_mm(points: &[Point; 2]) -> (f64, f64, f64, f64) {
    let x = points[0].x.min(points[1].x);
    let y = points[0].y.min(points[1].y);
    (
        x,
        y,
        (points[0].x - points[1].x).abs(),
        (points[0].y - points[1].y).abs(),
    )
}

#[derive(Clone, Debug, PartialEq)]
pub struct Draft {
    pub id: String,
    pub shape: Shape,
    pub phase: String,
    pub temporary: Vec<Point>,
    pub review: Option<Vec<Point>>,
    pub review_circle: Option<Circle>,
    pub review_shape: Shape,
    pub warning: Option<String>,
    pub regions: Vec<Area>,
    pub selected_region_id: Option<String>,
    pub can_start: Option<bool>,
    pub can_select_mode: bool,
    pub can_retire: bool,
    pub can_undo: Option<bool>,
    pub can_end: Option<bool>,
    pub can_done: Option<bool>,
    pub completed_operation: Option<CompletedOperation>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompletedOperation {
    pub id: u64,
    pub kind: String,
    pub outcome: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Wire {
    pub id: String,
    pub phase: String,
    pub error: Option<String>,
    pub adapter: Option<String>,
}

#[derive(Default)]
pub struct MarkingUi {
    pub modal: Modal,
    pub selected_shape: Shape,
    pub mode_menu_open: bool,
    pub help_open: bool,
    pub mode_menu_index: usize,
    pub flag_hovered: bool,
    pub flag_menu_open: bool,
    pub clear_confirmation: bool,
    pub clear_revision: Option<u64>,
    pub preview_requested: bool,
    pub done_waiting: bool,
    pub barrier_waiting: Option<&'static str>,
    pub boundary_operation_id: Option<u64>,
    routine_notice: Option<&'static str>,
    pub draft: Option<Draft>,
    pub areas: Vec<Area>,
    pub selected_area: Option<String>,
    pub wire: Option<Wire>,
    pub active_id: Option<String>,
    pub cancel_waiting_id: Option<String>,
    pub show_error_details: bool,
    pub marking_revision: u64,
    pub overlay_revision: u64,
    pub pending: Option<&'static str>,
    pub awaiting_refresh: bool,
    pub generation: u64,
    pub message: String,
    document_id: String,
    document_revision: u64,
}

fn point(value: &Value) -> Option<Point> {
    let point = Point {
        x: value.get("x_mm")?.as_f64()?,
        y: value.get("y_mm")?.as_f64()?,
    };
    (point.x.is_finite() && point.y.is_finite()).then_some(point)
}

fn parse_shape(value: &Value) -> Option<Shape> {
    match value.as_str()? {
        "rectangle" => Some(Shape::Rectangle),
        "circle" => Some(Shape::Circle),
        "polygon" => Some(Shape::Polygon),
        "line" => Some(Shape::Line),
        _ => None,
    }
}

fn points(value: &Value, shape: Shape) -> Option<Vec<Point>> {
    let values = value.as_array()?;
    let valid = if shape == Shape::Polygon {
        (4..=257).contains(&values.len())
    } else {
        values.len() == shape.count()
    };
    let points = valid.then(|| values.iter().map(point).collect::<Option<Vec<_>>>())??;
    (shape != Shape::Polygon || points.first() == points.last()).then_some(points)
}

fn circle(value: &Value) -> Option<Circle> {
    let center = point(value.get("center_mm")?)?;
    let radius_mm = value.get("radius_mm")?.as_f64()?;
    let bounds = value.get("bounds_mm")?;
    let bounds_mm = (
        bounds.get("x_mm")?.as_f64()?,
        bounds.get("y_mm")?.as_f64()?,
        bounds.get("width_mm")?.as_f64()?,
        bounds.get("height_mm")?.as_f64()?,
    );
    let near = |a: f64, b: f64| (a - b).abs() <= 1e-5;
    (radius_mm.is_finite()
        && radius_mm > 0.0
        && [bounds_mm.0, bounds_mm.1, bounds_mm.2, bounds_mm.3]
            .into_iter()
            .all(f64::is_finite)
        && bounds_mm.2 > 0.0
        && bounds_mm.3 > 0.0
        && near(bounds_mm.0 + radius_mm, center.x)
        && near(bounds_mm.1 + radius_mm, center.y)
        && near(bounds_mm.2, radius_mm * 2.0)
        && near(bounds_mm.3, radius_mm * 2.0))
    .then_some(Circle {
        center,
        radius_mm,
        bounds_mm,
    })
}

fn derived_circle(value: &Value, shape: Shape) -> Option<Option<Circle>> {
    match shape {
        Shape::Rectangle | Shape::Polygon | Shape::Line => value.is_null().then_some(None),
        Shape::Circle if value.is_null() => Some(None),
        Shape::Circle => circle(value).map(Some),
    }
}

fn area(value: &Value) -> Option<Area> {
    let shape = parse_shape(value.get("shape")?)?;
    let circle = if let Some(projection) = value.get("projection") {
        match (shape, projection.get("kind")?.as_str()?) {
            (Shape::Circle, "finite_circle") => Some(circle(projection.get("circle")?)?),
            (Shape::Circle, "non_finite_circle") => None,
            (Shape::Rectangle | Shape::Polygon | Shape::Line, "finite_path") => None,
            _ => return None,
        }
    } else {
        // Legacy overlays have a direct `circle` field and retain their old
        // strict finite-circle validation.
        let circle = derived_circle(value.get("circle").unwrap_or(&Value::Null), shape)?;
        if shape == Shape::Circle && circle.is_none() {
            return None;
        }
        circle
    };
    Some(Area {
        id: value.get("id")?.as_str()?.into(),
        shape,
        points: points(value.get("points")?, shape)?,
        circle,
    })
}

fn operation_id(value: &Value) -> Option<u64> {
    value.get("id")?.as_u64().filter(|id| *id != 0)
}

fn completed_operation(value: &Value) -> Option<CompletedOperation> {
    let kind = value.get("kind")?.as_str()?;
    let outcome = value.get("outcome")?.as_str()?;
    if !matches!(kind, "end" | "done") {
        return None;
    }
    if !matches!(
        outcome,
        "region_added" | "retained_warning" | "cleared_warning" | "done_blocked" | "confirmed"
    ) {
        return None;
    }
    Some(CompletedOperation {
        id: operation_id(value)?,
        kind: kind.to_owned(),
        outcome: outcome.to_owned(),
    })
}

/// Display tessellation only. Completed geometry is supplied by the shared controller.
pub fn display_points(area: &Area) -> Vec<Point> {
    match area.shape {
        Shape::Rectangle => {
            let Ok(points) = area.points.as_slice().try_into() else {
                return Vec::new();
            };
            let (x, y, w, h) = rectangle_mm(points);
            if w == 0.0 || h == 0.0 {
                return area.points.clone();
            }
            [(x, y), (x + w, y), (x + w, y + h), (x, y + h), (x, y)]
                .into_iter()
                .map(|(x, y)| Point { x, y })
                .collect()
        }
        Shape::Circle => area.circle.as_ref().map_or_else(Vec::new, |circle| {
            (0..=64)
                .map(|i| {
                    let theta = std::f64::consts::TAU * f64::from(i) / 64.;
                    Point {
                        x: circle.center.x + circle.radius_mm * theta.cos(),
                        y: circle.center.y + circle.radius_mm * theta.sin(),
                    }
                })
                .collect()
        }),
        Shape::Polygon | Shape::Line => area.points.clone(),
    }
}

/// Only an in-progress drawing. The controller remains the authority for End.
pub fn temporary_outline(shape: Shape, points: &[Point], can_end: bool) -> Vec<Point> {
    match shape {
        Shape::Rectangle if can_end && points.len() == 2 => {
            let Ok(corners) = points.try_into() else {
                return Vec::new();
            };
            let (x, y, w, h) = rectangle_mm(corners);
            if w == 0.0 || h == 0.0 {
                return points.to_vec();
            }
            [(x, y), (x + w, y), (x + w, y + h), (x, y + h), (x, y)]
                .into_iter()
                .map(|(x, y)| Point { x, y })
                .collect()
        }
        Shape::Circle if can_end && points.len() == 3 => {
            let (a, b, c) = (&points[0], &points[1], &points[2]);
            let d = 2.0 * (a.x * (b.y - c.y) + b.x * (c.y - a.y) + c.x * (a.y - b.y));
            if !d.is_finite() || d.abs() < 1e-9 {
                return Vec::new();
            }
            let a2 = a.x * a.x + a.y * a.y;
            let b2 = b.x * b.x + b.y * b.y;
            let c2 = c.x * c.x + c.y * c.y;
            let x = (a2 * (b.y - c.y) + b2 * (c.y - a.y) + c2 * (a.y - b.y)) / d;
            let y = (a2 * (c.x - b.x) + b2 * (a.x - c.x) + c2 * (b.x - a.x)) / d;
            let radius = (a.x - x).hypot(a.y - y);
            if !x.is_finite() || !y.is_finite() || !radius.is_finite() || radius <= 0.0 {
                return Vec::new();
            }
            (0..=64)
                .map(|i| {
                    let theta = std::f64::consts::TAU * f64::from(i) / 64.0;
                    Point {
                        x: x + radius * theta.cos(),
                        y: y + radius * theta.sin(),
                    }
                })
                .collect()
        }
        Shape::Polygon | Shape::Line if points.len() > 1 => points.to_vec(),
        _ => Vec::new(),
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct GuideDiagram {
    pub outline: Vec<Point>,
    pub dots: Vec<Point>,
    pub arrows: Vec<(Point, Point)>,
}

/// Independent 240×180 illustrations; these never contain captured coordinates.
pub fn guide_diagram(shape: Shape) -> GuideDiagram {
    let p = |x, y| Point { x, y };
    match shape {
        Shape::Rectangle => GuideDiagram {
            outline: vec![
                p(10., 15.),
                p(230., 15.),
                p(230., 173.),
                p(10., 173.),
                p(10., 15.),
            ],
            dots: vec![p(10., 15.), p(230., 173.)],
            arrows: vec![(p(22., 25.), p(218., 163.))],
        },
        Shape::Circle => {
            let outline = (0..=64)
                .map(|i| {
                    let a = std::f64::consts::TAU * f64::from(i) / 64.0;
                    p(120. + 90. * a.cos(), 90. + 90. * a.sin())
                })
                .collect();
            let dots = vec![p(56., 26.), p(205., 59.), p(151., 175.)];
            GuideDiagram {
                outline,
                arrows: vec![
                    (dots[0].clone(), dots[1].clone()),
                    (dots[1].clone(), dots[2].clone()),
                    (dots[2].clone(), dots[0].clone()),
                ],
                dots,
            }
        }
        Shape::Polygon => {
            let dots = vec![
                p(97., 14.),
                p(207., 53.),
                p(188., 157.),
                p(73., 173.),
                p(27., 70.),
            ];
            let mut outline = dots.clone();
            outline.push(dots[0].clone());
            let arrows = dots
                .windows(2)
                .map(|v| (v[0].clone(), v[1].clone()))
                .collect();
            GuideDiagram {
                outline,
                dots,
                arrows,
            }
        }
        Shape::Line => GuideDiagram {
            outline: vec![p(11., 11.), p(231., 171.)],
            dots: vec![p(11., 11.), p(231., 171.)],
            arrows: vec![(p(21., 37.), p(198., 164.))],
        },
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PreviewFit {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub scale: f32,
}

/// Studio's display-area fit reserves 160 horizontal and 144 vertical pixels.
pub fn preview_fit(
    area_width: f32,
    area_height: f32,
    bed_width: f32,
    bed_height: f32,
) -> Option<PreviewFit> {
    if ![area_width, area_height, bed_width, bed_height]
        .into_iter()
        .all(f32::is_finite)
        || area_width <= 160.0
        || area_height <= 144.0
        || bed_width <= 0.0
        || bed_height <= 0.0
    {
        return None;
    }
    let scale = ((area_width - 160.0) / bed_width).min((area_height - 144.0) / bed_height);
    let width = bed_width * scale;
    let height = bed_height * scale;
    Some(PreviewFit {
        x: (area_width - width) / 2.0,
        y: (area_height - height) / 2.0,
        width,
        height,
        scale,
    })
}

pub fn illustration(shape: Shape) -> Vec<Point> {
    match shape {
        Shape::Rectangle => [
            (55., 70.),
            (245., 70.),
            (245., 230.),
            (55., 230.),
            (55., 70.),
        ]
        .into_iter()
        .map(|(x, y)| Point { x, y })
        .collect(),
        Shape::Circle => (0..=64)
            .map(|i| {
                let theta = std::f64::consts::TAU * f64::from(i) / 64.;
                Point {
                    x: 150. + 95. * theta.cos(),
                    y: 150. + 95. * theta.sin(),
                }
            })
            .collect(),
        Shape::Polygon => [
            (55., 120.),
            (145., 50.),
            (245., 105.),
            (215., 235.),
            (80., 225.),
            (55., 120.),
        ]
        .into_iter()
        .map(|(x, y)| Point { x, y })
        .collect(),
        Shape::Line => vec![Point { x: 60., y: 220. }, Point { x: 240., y: 80. }],
    }
}

pub fn segment_hit(a: &Point, b: &Point, p: (f64, f64), tolerance: f64) -> bool {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let length = dx * dx + dy * dy;
    let t = if length > 0.0 {
        ((p.0 - a.x) * dx + (p.1 - a.y) * dy) / length
    } else {
        0.0
    }
    .clamp(0.0, 1.0);
    (p.0 - a.x - t * dx).hypot(p.1 - a.y - t * dy) <= tolerance
}

pub fn circle_ring_hit(center: (f32, f32), radius: f32, point: (f32, f32), tolerance: f32) -> bool {
    radius.is_finite()
        && radius > 0.0
        && tolerance.is_finite()
        && tolerance >= 0.0
        && ((point.0 - center.0).hypot(point.1 - center.1) - radius).abs() <= tolerance
}

impl MarkingUi {
    pub fn can_choose_mode_locally(&self) -> bool {
        self.barrier_waiting.is_none()
            && self.pending.is_none()
            && !self.awaiting_refresh
            && self.draft.as_ref().is_some_and(|draft| {
                matches!(draft.phase.as_str(), "guide" | "review") && draft.temporary.is_empty()
            })
    }

    pub fn can_select_mode(&self) -> bool {
        self.barrier_waiting.is_none()
            && self.pending.is_none()
            && !self.awaiting_refresh
            && self.draft.as_ref().is_some_and(|draft| {
                draft.phase == "collecting" && draft.temporary.is_empty() && draft.can_select_mode
            })
    }

    pub fn can_open_mode_menu(&self) -> bool {
        self.can_choose_mode_locally() || self.can_select_mode()
    }

    pub fn close_mode_menu(&mut self) {
        self.mode_menu_open = false;
    }

    pub fn close_help(&mut self) {
        self.help_open = false;
    }

    pub fn open_mode_menu(&mut self) -> bool {
        if !self.can_open_mode_menu() {
            return false;
        }
        let shape = self.draft.as_ref().map_or(self.selected_shape, |draft| {
            if draft.phase == "collecting" {
                draft.shape
            } else {
                self.selected_shape
            }
        });
        self.mode_menu_index = match shape {
            Shape::Rectangle => 0,
            Shape::Circle => 1,
            Shape::Polygon => 2,
            Shape::Line => 3,
        };
        self.mode_menu_open = true;
        true
    }

    pub fn area_at(&self, scale: f32, point_px: (f32, f32)) -> Option<String> {
        for area in self.areas.iter().rev() {
            match area.shape {
                Shape::Rectangle => {
                    let Ok(points) = area.points.as_slice().try_into() else {
                        continue;
                    };
                    let (x, y, w, h) = rectangle_mm(points);
                    let (x, y) = (x as f32 * scale, y as f32 * scale);
                    if point_px.0 >= x
                        && point_px.0 <= x + (w as f32 * scale).max(6.0)
                        && point_px.1 >= y
                        && point_px.1 <= y + (h as f32 * scale).max(6.0)
                    {
                        return Some(area.id.clone());
                    }
                }
                Shape::Polygon | Shape::Line => {
                    if scale > 0.0
                        && area.points.windows(2).any(|edge| {
                            segment_hit(
                                &edge[0],
                                &edge[1],
                                (f64::from(point_px.0 / scale), f64::from(point_px.1 / scale)),
                                5.0 / f64::from(scale),
                            )
                        })
                    {
                        return Some(area.id.clone());
                    }
                }
                Shape::Circle => {
                    let Some(circle) = area.circle.as_ref() else {
                        continue;
                    };
                    let radius = circle.radius_mm as f32 * scale;
                    let center = (
                        circle.center.x as f32 * scale,
                        circle.center.y as f32 * scale,
                    );
                    let tolerance = 5.0_f32.min(radius * 0.25);
                    if circle_ring_hit(center, radius, point_px, tolerance) {
                        return Some(area.id.clone());
                    }
                }
            }
        }
        None
    }
    fn action_label(name: &str) -> &'static str {
        match name {
            "Begin" | "marking_begin" | "mark_area_open" => "Starting marking",
            "marking_undo" | "mark_area_undo" => "Undoing last point",
            "marking_end" | "mark_area_end" => "Ending marking",
            "marking_done" | "mark_area_done" => "Confirming marked area",
            "marking_cancel" | "mark_area_cancel" => "Cancelling marking",
            "marking_preview" => "Previewing marked area",
            "marking_delete" => "Deleting marked area",
            _ => "Updating marking",
        }
    }

    pub fn observe_document(&mut self, id: &str, revision: u64) -> bool {
        if self.document_id == id && self.document_revision == revision {
            return false;
        }
        self.document_id = id.into();
        self.document_revision = revision;
        self.generation = self.generation.wrapping_add(1);
        self.modal = Modal::Closed;
        self.preview_requested = false;
        self.clear_revision = None;
        self.close_mode_menu();
        self.close_help();
        self.draft = None;
        self.done_waiting = false;
        self.barrier_waiting = None;
        self.boundary_operation_id = None;
        self.routine_notice = None;
        self.areas.clear();
        self.flag_menu_open = false;
        self.clear_confirmation = false;
        if self.message == "Marked areas confirmed" {
            self.message.clear();
        }
        self.selected_area = None;
        self.wire = None;
        self.active_id = None;
        self.cancel_waiting_id = None;
        self.show_error_details = false;
        self.pending = None;
        self.awaiting_refresh = false;
        true
    }

    pub fn open_picker(&mut self) {
        if self.pending.is_none() && !self.awaiting_refresh {
            self.generation = self.generation.wrapping_add(1);
            self.modal = Modal::Picker;
            self.preview_requested = false;
            self.close_mode_menu();
            self.close_help();
            self.active_id = None;
            self.done_waiting = false;
            self.show_error_details = false;
            self.message.clear();
        }
    }

    pub fn close_picker(&mut self) {
        if self.modal == Modal::Picker {
            self.generation = self.generation.wrapping_add(1);
            self.modal = Modal::Closed;
            self.close_mode_menu();
            self.close_help();
        }
    }

    pub fn dismiss_discard_confirmation(&mut self) {
        self.modal = if self
            .draft
            .as_ref()
            .is_some_and(|draft| draft.phase == "guide")
        {
            Modal::Picker
        } else {
            Modal::Capture
        };
        self.message.clear();
    }

    pub fn dismiss_after_done(&mut self) {
        self.routine_notice = None;
        self.generation = self.generation.wrapping_add(1);
        self.modal = Modal::Closed;
        self.preview_requested = false;
        self.clear_revision = None;
        self.close_mode_menu();
        self.close_help();
    }

    #[cfg(test)]
    pub fn dismiss_interruption(&mut self) {
        if self.modal == Modal::Interrupted && self.draft.is_none() {
            self.generation = self.generation.wrapping_add(1);
            self.modal = Modal::Closed;
        }
    }

    pub fn needs_local_discard_confirmation(&self) -> bool {
        self.draft.as_ref().is_some_and(|draft| {
            // Preview preloads committed regions into a guide draft. The
            // controller compares that draft with the committed set and asks
            // for confirmation if it changed; merely viewing it loses no work.
            draft.phase != "guide" && (!draft.temporary.is_empty() || draft.review.is_some())
        })
    }

    pub fn editor_feedback_visible(&self) -> bool {
        self.modal == Modal::Closed
            && !self.message.is_empty()
            && !matches!(
                self.message.as_str(),
                "Marked areas confirmed"
                    | "Marked area confirmed in this session"
                    | "Marking cancelled"
            )
    }

    pub fn begin_action(&mut self, name: &'static str) -> Option<u64> {
        if self.pending.is_some() || self.awaiting_refresh {
            return None;
        }
        self.close_mode_menu();
        self.close_help();
        self.generation = self.generation.wrapping_add(1);
        self.pending = Some(name);
        self.routine_notice = None;
        self.message = format!("{}…", Self::action_label(name));
        Some(self.generation)
    }

    pub fn accept_action(&mut self, generation: u64, reply: &LiveReply) -> bool {
        if generation != self.generation
            || reply.session.document_id != self.document_id
            || reply.session.revision != self.document_revision
        {
            return false;
        }
        let action = self.pending.take();
        if reply.ok {
            if matches!(action, Some("mark_area_start" | "mark_area_end")) {
                self.barrier_waiting = action;
            }
            if matches!(action, Some("mark_area_end" | "mark_area_done")) {
                let expected_kind = if action == Some("mark_area_end") {
                    "end"
                } else {
                    "done"
                };
                self.boundary_operation_id = reply
                    .result
                    .as_ref()
                    .and_then(|r| r.get("marking"))
                    .and_then(|store| store.get("draft"))
                    .and_then(|draft| draft.get("pending_operation"))
                    .filter(|op| op.get("kind").and_then(Value::as_str) == Some(expected_kind))
                    .and_then(operation_id);
            }
            if action == Some("mark_area_cancel")
                && reply
                    .result
                    .as_ref()
                    .and_then(|r| r.get("retired"))
                    .and_then(Value::as_bool)
                    == Some(true)
            {
                self.cancel_waiting_id = None;
                self.done_waiting = false;
                self.barrier_waiting = None;
                self.awaiting_refresh = true;
                self.modal = Modal::Closed;
                self.message="Failed draft discarded locally. Previous marked areas preserved; reconnect before starting again.".into();
                return true;
            }
            self.awaiting_refresh =
                !matches!(action, Some("marking_preview" | "mark_area_preview"));
            if action == Some("mark_area_done") {
                self.done_waiting = true;
            }
            if matches!(action, Some("Begin" | "mark_area_open")) {
                self.active_id = reply
                    .result
                    .as_ref()
                    .and_then(|result| result.get("marking"))
                    .and_then(|store| store.get("draft"))
                    .and_then(|draft| draft.get("id"))
                    .and_then(Value::as_str)
                    .map(str::to_owned);
            }
            if matches!(action, Some("marking_cancel" | "mark_area_cancel")) {
                self.cancel_waiting_id = self.draft.as_ref().map(|draft| draft.id.clone());
                self.message = "Cancelling marking; waiting for confirmation…".into();
                return true;
            }
            if action.is_some_and(|name| name.starts_with("mark_area_")) {
                self.routine_notice = action.filter(|name| {
                    matches!(
                        *name,
                        "mark_area_open" | "mark_area_start" | "mark_area_end" | "mark_area_done"
                    )
                });
                self.message = match self.routine_notice {
                    Some("mark_area_open" | "mark_area_start") => "Starting marking…".into(),
                    Some("mark_area_end") => "Ending marking…".into(),
                    Some("mark_area_done") => "Finishing marking…".into(),
                    _ => String::new(),
                };
            } else {
                self.message = format!(
                    "{} accepted",
                    Self::action_label(action.unwrap_or_default())
                );
            }
        } else {
            self.routine_notice = None;
            self.message = match reply.code.as_deref() {
                Some("marking_changed" | "stale_overlay_revision") => {
                    "Marked area changed; review the latest points and try again".into()
                }
                Some("marking_phase") => "Wait for marking to reach the next step".into(),
                Some("no_completed_region") => {
                    "Complete an area with End marking before choosing Done".into()
                }
                Some("discard_confirmation_required") => {
                    self.modal = Modal::ConfirmDiscard;
                    "Confirm that captured points should be discarded".into()
                }
                Some("not_enough_points" | "same_line_points3" | "degenerate_circle") => {
                    warning_label(reply.code.as_deref().unwrap_or_default()).into()
                }
                _ => reply
                    .error
                    .clone()
                    .unwrap_or_else(|| "Marking unavailable; try again".into()),
            };
        }
        true
    }

    #[cfg(test)]
    pub fn accept_local_discard(&mut self) {
        self.cancel_waiting_id = None;
        self.message = "Captured points discarded".into();
        self.dismiss_after_done();
    }

    pub fn accept_status(&mut self, generation: u64, reply: &LiveReply) -> bool {
        if generation != self.generation
            || reply.session.document_id != self.document_id
            || reply.session.revision != self.document_revision
        {
            return false;
        }
        if !reply.ok {
            self.routine_notice = None;
            self.message = reply
                .error
                .clone()
                .unwrap_or_else(|| "Could not check the marked area; try again".into());
            return true;
        }
        let Some(store) = reply.result.as_ref().and_then(|r| r.get("marking")) else {
            self.message = "Could not check the marked area; try again".into();
            return true;
        };
        let next_wire = reply
            .result
            .as_ref()
            .and_then(|r| r.get("wire"))
            .filter(|wire| !wire.is_null())
            .and_then(|wire| {
                Some(Wire {
                    id: wire.get("id")?.as_str()?.into(),
                    phase: wire.get("phase")?.as_str()?.into(),
                    error: wire.get("error").and_then(Value::as_str).map(str::to_owned),
                    adapter: wire
                        .get("adapter")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                })
            });
        let next_draft = store
            .get("draft")
            .filter(|v| !v.is_null())
            .and_then(|value| {
                let shape = parse_shape(value.get("shape")?)?;
                let temporary = value
                    .get("temporary")?
                    .as_array()?
                    .iter()
                    .map(point)
                    .collect::<Option<Vec<_>>>()?;
                if temporary.len()
                    > if shape == Shape::Polygon {
                        256
                    } else {
                        shape.count()
                    }
                {
                    return None;
                }
                let review_shape = match value.get("review_shape") {
                    None | Some(Value::Null) => shape,
                    Some(value) => parse_shape(value)?,
                };
                let review = match value.get("review_points") {
                    None | Some(Value::Null) => None,
                    Some(review) => Some(points(review, review_shape)?),
                };
                let review_circle = derived_circle(
                    value.get("review_circle").unwrap_or(&Value::Null),
                    review_shape,
                )?;
                let selected_region_id = value.get("selected_region_id").and_then(Value::as_str);
                let nonfinite_selected_circle = value
                    .get("regions")
                    .and_then(Value::as_array)
                    .is_some_and(|regions| {
                        regions.iter().any(|region| {
                            region.get("id").and_then(Value::as_str) == selected_region_id
                                && region.pointer("/projection/kind").and_then(Value::as_str)
                                    == Some("non_finite_circle")
                        })
                    });
                if review.is_some() != review_circle.is_some()
                    && review_shape == Shape::Circle
                    && !nonfinite_selected_circle
                {
                    return None;
                }
                Some(Draft {
                    id: value.get("id")?.as_str()?.into(),
                    shape,
                    phase: value.get("phase")?.as_str()?.into(),
                    temporary,
                    review,
                    review_circle,
                    review_shape,
                    regions: match value.get("regions") {
                        None => Vec::new(),
                        Some(value) => value
                            .as_array()?
                            .iter()
                            .map(area)
                            .collect::<Option<Vec<_>>>()?,
                    },
                    selected_region_id: selected_region_id.map(str::to_owned),
                    can_start: value.get("can_start").and_then(Value::as_bool),
                    can_select_mode: value
                        .get("can_select_mode")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                    can_retire: value
                        .get("can_retire")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                    can_undo: value.get("can_undo").and_then(Value::as_bool),
                    can_end: value.get("can_end").and_then(Value::as_bool),
                    can_done: value.get("can_done").and_then(Value::as_bool),
                    completed_operation: value
                        .get("last_completed_operation")
                        .filter(|op| !op.is_null())
                        .and_then(completed_operation),
                    warning: value
                        .get("warning")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                })
            });
        let next_areas = store
            .get("overlays")
            .and_then(Value::as_array)
            .and_then(|items| items.iter().map(area).collect::<Option<Vec<_>>>());
        let (Some(marking_revision), Some(overlay_revision), Some(areas)) = (
            store.get("marking_revision").and_then(Value::as_u64),
            store.get("overlay_revision").and_then(Value::as_u64),
            next_areas,
        ) else {
            self.message = "Invalid shared marking snapshot".into();
            return true;
        };
        if store.get("draft").is_some_and(|value| !value.is_null()) && next_draft.is_none() {
            self.message = "Invalid shared marking snapshot".into();
            return true;
        }
        let mut changed = self.draft != next_draft
            || self.areas != areas
            || self.wire != next_wire
            || self.marking_revision != marking_revision
            || self.overlay_revision != overlay_revision;
        let boundary_complete = self.boundary_operation_id.is_some_and(|id| {
            let expected_kind = if self.done_waiting { "done" } else { "end" };
            next_draft.as_ref().is_some_and(|draft| {
                draft
                    .completed_operation
                    .as_ref()
                    .is_some_and(|op| op.id == id && op.kind == expected_kind)
            })
        });
        if next_draft.as_ref().is_none_or(|d| {
            d.phase == "failed"
                || (self.barrier_waiting == Some("mark_area_start") && d.phase == "collecting")
                || (self.barrier_waiting == Some("mark_area_end") && boundary_complete)
        }) {
            self.barrier_waiting = None;
        }
        if boundary_complete || next_draft.as_ref().is_none_or(|d| d.phase == "failed") {
            self.boundary_operation_id = None;
        }
        self.draft = next_draft;
        if let Some(draft) = self.draft.as_ref()
            && draft.phase == "collecting"
        {
            self.selected_shape = draft.shape;
        }
        if self.mode_menu_open && !self.can_open_mode_menu() {
            self.close_mode_menu();
            changed = true;
        }
        if self.help_open && self.modal != Modal::Capture {
            self.close_help();
            changed = true;
        }
        self.areas = areas;
        if self.areas.is_empty() {
            self.flag_menu_open = false;
            self.clear_confirmation = false;
            if self.message == "Marked areas confirmed" {
                self.message.clear();
                changed = true;
            }
        }
        self.wire = next_wire;
        if let Some(draft) = self.draft.as_ref() {
            self.active_id = Some(draft.id.clone());
        }
        self.marking_revision = marking_revision;
        self.overlay_revision = overlay_revision;
        self.awaiting_refresh = false;
        let routine_complete = match self.routine_notice {
            Some("mark_area_open") => self.draft.as_ref().is_some_and(|d| d.phase == "guide"),
            Some("mark_area_start") => self.draft.as_ref().is_some_and(|d| d.phase == "collecting"),
            Some("mark_area_end") => boundary_complete,
            _ => false,
        };
        if routine_complete {
            self.routine_notice = None;
            self.message.clear();
        }
        if self.done_waiting
            && boundary_complete
            && let Some(completed) = self
                .draft
                .as_ref()
                .and_then(|d| d.completed_operation.as_ref())
            && completed.kind == "done"
            && completed.outcome == "done_blocked"
        {
            self.done_waiting = false;
            self.routine_notice = None;
            self.message = if self.draft.as_ref().is_some_and(|d| d.temporary.is_empty()) {
                warning_label("no_completed_region").into()
            } else {
                "A new point arrived; finish or undo it before Done".into()
            };
        }
        if self
            .selected_area
            .as_ref()
            .is_some_and(|id| !self.areas.iter().any(|area| &area.id == id))
        {
            self.selected_area = None;
        }
        if self.done_waiting
            && self.draft.is_none()
            && self.wire.as_ref().is_some_and(|wire| {
                self.active_id.as_deref() == Some(wire.id.as_str()) && wire.phase == "completed"
            })
        {
            self.done_waiting = false;
            self.message = if self.areas.is_empty() {
                String::new()
            } else {
                "Marked areas confirmed".into()
            };
            self.dismiss_after_done();
            return true;
        }
        // Attached CLI/MCP preparation uses the same live document. Surface an
        // admitted active capture so the owner can see and supply device points.
        if self.modal == Modal::Closed
            && self.pending.is_none()
            && let Some(draft) = self.draft.as_ref()
            && self.wire.as_ref().is_some_and(|wire| {
                wire.id == draft.id && wire.adapter.as_deref() == Some("m1_vendor")
            })
        {
            match draft.phase.as_str() {
                "starting" | "guide" => {
                    self.modal = Modal::Picker;
                    changed = true;
                }
                "collecting" => {
                    self.modal = Modal::Capture;
                    changed = true;
                }
                _ => {}
            }
        }
        if self.preview_requested
            && self.modal == Modal::Picker
            && self
                .draft
                .as_ref()
                .is_some_and(|draft| draft.phase == "guide")
        {
            self.preview_requested = false;
            self.modal = Modal::Capture;
            changed = true;
        }
        if self.modal == Modal::Picker
            && self
                .draft
                .as_ref()
                .is_some_and(|draft| !matches!(draft.phase.as_str(), "starting" | "guide"))
        {
            self.modal = Modal::Capture;
            return true;
        }
        // A chooser with no admitted attempt is not an interrupted session.
        // Old terminal wire state cannot turn a pre-admission refusal into one.
        if self.modal == Modal::Picker && self.active_id.is_none() && self.draft.is_none() {
            return changed;
        }
        if matches!(self.modal, Modal::Capture | Modal::Picker) && self.pending.is_none() {
            let matched_wire = self
                .wire
                .as_ref()
                .filter(|wire| self.active_id.as_deref() == Some(wire.id.as_str()));
            if matched_wire.is_some_and(|wire| wire.phase == "failed" || wire.error.is_some()) {
                self.modal = Modal::Interrupted;
                self.routine_notice = None;
                self.cancel_waiting_id = None;
                self.awaiting_refresh = false;
                self.message =
                    failure_message(matched_wire.and_then(|wire| wire.error.as_deref())).into();
                return true;
            }
            if self
                .draft
                .as_ref()
                .is_some_and(|draft| draft.phase == "failed_ended")
            {
                self.modal = Modal::Interrupted;
                self.message =
                    "Circle could not be completed. Discard these points and begin again".into();
                return true;
            }
            if let Some(waiting) = self.cancel_waiting_id.as_ref() {
                if matched_wire.is_some_and(|wire| wire.id == *waiting && wire.phase == "cancelled")
                    && self.draft.is_none()
                {
                    self.cancel_waiting_id = None;
                    self.awaiting_refresh = false;
                    self.message = "Marking cancelled".into();
                    self.dismiss_after_done();
                    return true;
                }
                if self.draft.is_none() {
                    self.cancel_waiting_id = None;
                    self.awaiting_refresh = false;
                    self.modal = Modal::Interrupted;
                    self.message =
                        "Marking connection ended before cancellation was confirmed".into();
                    return true;
                }
                self.awaiting_refresh = true;
                self.message = "Cancelling marking; waiting for confirmation…".into();
                return changed;
            }
            if self.draft.is_none() {
                if matched_wire.is_some_and(|wire| wire.phase == "review") && !self.areas.is_empty()
                {
                    self.message = "Marked area confirmed in this session".into();
                    self.dismiss_after_done();
                } else if matched_wire.is_some_and(|wire| wire.phase == "cancelled") {
                    self.message = "Marking cancelled".into();
                    self.dismiss_after_done();
                } else {
                    self.modal = Modal::Interrupted;
                    self.message =
                        "Marking ended when the connection changed; no area was confirmed".into();
                }
                return true;
            }
        }
        changed
    }

    #[cfg(test)]
    pub fn selected_area_record(&self) -> Option<&Area> {
        self.selected_area
            .as_ref()
            .and_then(|id| self.areas.iter().find(|area| &area.id == id))
    }

    pub fn can_start(&self) -> bool {
        self.barrier_waiting.is_none()
            && self.pending.is_none()
            && !self.awaiting_refresh
            && self
                .draft
                .as_ref()
                .is_some_and(|d| d.phase == "guide" && d.can_start == Some(true))
    }
    pub fn can_undo(&self) -> bool {
        self.barrier_waiting.is_none()
            && self.pending.is_none()
            && !self.awaiting_refresh
            && self.draft.as_ref().is_some_and(|d| {
                d.can_undo
                    .unwrap_or(d.phase == "collecting" && !d.temporary.is_empty())
            })
    }

    pub fn interruption_recovery(&self) -> &'static str {
        // With no draft left there is nothing to discard. A refusal before
        // marking started is already explained and needs no reconnection.
        if self.draft.is_none() {
            return "";
        }
        if self.has_captured_points() {
            "Captured points are retained. Discard the failed draft and reconnect from the device menu before starting again."
        } else {
            "No captured points are retained. Discard the failed draft and reconnect from the device menu before starting again."
        }
    }

    pub fn has_captured_points(&self) -> bool {
        self.draft.as_ref().is_some_and(|draft| {
            !draft.temporary.is_empty() || draft.review.is_some() || !draft.regions.is_empty()
        })
    }

    /// The machine refused Mark area because it has not homed, and nothing
    /// is left to discard, so the dialog can offer Home directly.
    pub fn offers_home(&self) -> bool {
        self.modal == Modal::Interrupted
            && self.draft.is_none()
            && self.pending.is_none()
            && self
                .wire
                .as_ref()
                .filter(|wire| self.active_id.as_deref() == Some(wire.id.as_str()))
                .and_then(|wire| wire.error.as_deref())
                == Some("HomingInterrupted")
    }

    pub fn failure_details(&self) -> String {
        let error = self
            .wire
            .as_ref()
            .filter(|wire| self.active_id.as_deref() == Some(wire.id.as_str()))
            .and_then(|wire| wire.error.as_deref());
        match error {
            Some(code)
                if code.len() <= 80
                    && code
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"_()-".contains(&b)) =>
            {
                format!("Reported error: {code}")
            }
            _ => "No specific error code was reported".into(),
        }
    }

    pub fn can_end(&self) -> bool {
        self.barrier_waiting.is_none()
            && self.pending.is_none()
            && !self.awaiting_refresh
            && self.draft.as_ref().is_some_and(|d| {
                d.phase == "collecting"
                    && d.temporary.len() >= d.shape.count()
                    && d.can_end.unwrap_or(true)
            })
    }

    pub fn can_done(&self) -> bool {
        self.barrier_waiting.is_none()
            && self.pending.is_none()
            && !self.awaiting_refresh
            && self.draft.as_ref().is_some_and(|d| {
                if d.phase == "collecting" {
                    // The shared controller admits both a completed region and
                    // valid current points. Done performs the sequenced finish.
                    d.can_done == Some(true)
                        && (d.temporary.len() >= d.shape.count()
                            || (d.temporary.is_empty()
                                && d.regions
                                    .iter()
                                    .any(|area| !display_points(area).is_empty())))
                } else {
                    d.phase == "review" && d.can_done.unwrap_or(d.review.is_some())
                }
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn done_uses_controller_readiness_with_current_points_and_pending_guards() {
        let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        let metadata = handle.metadata();
        let mut ui = MarkingUi::default();
        ui.observe_document(&metadata.document_id, metadata.revision);
        ui.modal = Modal::Capture;
        let mut draft = completed_vendor_draft();
        draft["regions"] = json!([]);
        draft["review_points"] = Value::Null;
        draft["review_shape"] = Value::Null;
        draft["selected_region_id"] = Value::Null;
        draft["temporary"] = json!([{"x_mm":10.,"y_mm":20.},{"x_mm":30.,"y_mm":40.}]);
        draft["can_done"] = json!(true);
        assert!(ui.accept_status(
            ui.generation,
            &snapshot(&handle, draft.clone(), json!([]), Value::Null, 1, 0)
        ));
        assert!(ui.can_done());
        ui.pending = Some("mark_area_done");
        assert!(!ui.can_done());
        ui.pending = None;
        draft["temporary"] = json!([{"x_mm":10.,"y_mm":20.}]);
        draft["can_done"] = json!(false);
        ui.accept_status(
            ui.generation,
            &snapshot(&handle, draft, json!([]), Value::Null, 2, 0),
        );
        assert!(!ui.can_done());
    }

    #[test]
    fn recoverable_point_warning_keeps_capture_and_real_failures_explain_cause() {
        let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        let metadata = handle.metadata();
        let mut ui = MarkingUi::default();
        ui.observe_document(&metadata.document_id, metadata.revision);
        ui.modal = Modal::Capture;
        let mut active = draft("mark-a", "collecting");
        active["warning"] = json!("point_outside_workspace");
        let status = snapshot(
            &handle,
            active,
            json!([]),
            json!({"id":"mark-a","phase":"collecting","error":null}),
            1,
            0,
        );
        ui.accept_status(ui.generation, &status);
        assert_eq!(ui.modal, Modal::Capture);
        assert_eq!(
            ui.draft.as_ref().unwrap().warning.as_deref(),
            Some("point_outside_workspace")
        );
        assert!(warning_label("point_outside_workspace").contains("mark again"));
        assert!(failure_message(Some("InvalidFrame")).contains("could not interpret"));
        assert!(failure_message(Some("Timeout")).contains("did not respond"));
        assert!(ui.interruption_recovery().starts_with("No captured points"));
        ui.wire.as_mut().unwrap().error = Some("InvalidFrame".into());
        assert_eq!(ui.failure_details(), "Reported error: InvalidFrame");
        ui.active_id = Some("another-attempt".into());
        assert_eq!(ui.failure_details(), "No specific error code was reported");
    }

    #[test]
    fn closed_flag_refusal_remains_visible_without_sidebar_box() {
        let mut ui = MarkingUi {
            message: "Marked areas changed".into(),
            ..Default::default()
        };
        assert!(ui.editor_feedback_visible());
        ui.modal = Modal::Capture;
        assert!(!ui.editor_feedback_visible());
        ui.modal = Modal::Closed;
        ui.message = "Marked areas confirmed".into();
        assert!(!ui.editor_feedback_visible());
        ui.message = "Marking cancelled".into();
        assert!(!ui.editor_feedback_visible());
    }
    use lasercraft::session::SessionHandle;
    use serde_json::json;

    fn snapshot(
        handle: &SessionHandle,
        draft: Value,
        areas: Value,
        wire: Value,
        marking_revision: u64,
        overlay_revision: u64,
    ) -> LiveReply {
        let mut reply = handle.action("marking_status", json!({}), false);
        reply.result = Some(json!({"marking":{"draft":draft,"overlays":areas,
            "marking_revision":marking_revision,"overlay_revision":overlay_revision},"wire":wire}));
        reply
    }

    fn draft(id: &str, phase: &str) -> Value {
        json!({"id":id,"shape":"rectangle","phase":phase,"temporary":[],"review_points":null,"warning":null})
    }

    #[test]
    fn preview_waits_for_guarded_guide_then_shows_retained_capture_view() {
        let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        let metadata = handle.metadata();
        let mut ui = MarkingUi::default();
        ui.observe_document(&metadata.document_id, metadata.revision);
        ui.open_picker();
        ui.preview_requested = true;
        let reply = snapshot(
            &handle,
            draft("preview", "starting"),
            json!([]),
            Value::Null,
            1,
            0,
        );
        ui.accept_status(ui.generation, &reply);
        assert_eq!(ui.modal, Modal::Picker);
        let reply = snapshot(
            &handle,
            draft("preview", "guide"),
            json!([]),
            Value::Null,
            2,
            0,
        );
        ui.accept_status(ui.generation, &reply);
        assert_eq!(ui.modal, Modal::Capture);
        assert!(!ui.preview_requested);
    }

    #[test]
    fn preview_cancel_defers_to_controller_without_treating_review_as_new_capture() {
        let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        let metadata = handle.metadata();
        let mut ui = MarkingUi::default();
        ui.observe_document(&metadata.document_id, metadata.revision);
        ui.open_picker();
        ui.preview_requested = true;
        let mut retained = draft("preview", "guide");
        retained["review_points"] = json!([
            {"x_mm":10.0,"y_mm":20.0}, {"x_mm":30.0,"y_mm":40.0}
        ]);
        let reply = snapshot(&handle, retained.clone(), json!([]), Value::Null, 2, 0);
        ui.accept_status(ui.generation, &reply);
        assert_eq!(ui.modal, Modal::Capture);
        assert!(ui.draft.as_ref().unwrap().review.is_some());
        assert!(!ui.needs_local_discard_confirmation());

        // Native close now dispatches guarded Cancel. A modified guide still
        // reaches the existing shared-controller confirmation recovery.
        let generation = ui.begin_action("mark_area_cancel").unwrap();
        let mut refused = reply;
        refused.ok = false;
        refused.code = Some("discard_confirmation_required".into());
        ui.accept_action(generation, &refused);
        assert_eq!(ui.modal, Modal::ConfirmDiscard);

        retained["phase"] = json!("collecting");
        let reply = snapshot(&handle, retained, json!([]), Value::Null, 3, 0);
        ui.accept_status(ui.generation, &reply);
        assert!(ui.needs_local_discard_confirmation());
    }

    #[test]
    fn empty_overlay_refresh_retires_confirmation_and_flag_menu() {
        let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        let metadata = handle.metadata();
        let mut ui = MarkingUi::default();
        ui.observe_document(&metadata.document_id, metadata.revision);
        ui.message = "Marked areas confirmed".into();
        ui.flag_menu_open = true;
        ui.clear_confirmation = true;
        let reply = snapshot(&handle, Value::Null, json!([]), Value::Null, 0, 1);
        assert!(ui.accept_status(ui.generation, &reply));
        assert!(ui.message.is_empty());
        assert!(!ui.flag_menu_open && !ui.clear_confirmation);
    }

    #[test]
    fn controller_discard_guard_offers_confirmation_and_returns_to_original_phase() {
        let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        let metadata = handle.metadata();
        for (phase, expected) in [("guide", Modal::Picker), ("collecting", Modal::Capture)] {
            let mut ui = MarkingUi::default();
            ui.observe_document(&metadata.document_id, metadata.revision);
            ui.open_picker();
            let reply = snapshot(&handle, draft("one", phase), json!([]), Value::Null, 1, 0);
            assert!(ui.accept_status(ui.generation, &reply));
            let before = ui.draft.clone();
            let generation = ui.begin_action("mark_area_cancel").unwrap();
            let mut refusal = reply;
            refusal.ok = false;
            refusal.code = Some("discard_confirmation_required".into());
            assert!(ui.accept_action(generation, &refusal));
            assert_eq!(ui.modal, Modal::ConfirmDiscard);
            ui.dismiss_discard_confirmation();
            assert_eq!(ui.modal, expected);
            assert_eq!(ui.draft, before);
        }
    }

    #[test]
    fn local_picker_does_not_change_shared_session_and_document_switch_fences_reply() {
        let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        let mut ui = MarkingUi::default();
        let before = handle.metadata();
        ui.observe_document(&before.document_id, before.revision);
        ui.open_picker();
        assert_eq!(ui.modal, Modal::Picker);
        let generation = ui.generation;
        let reply = handle.action("marking_status", json!({}), false);
        ui.observe_document("new-document", 0);
        assert!(!ui.accept_status(generation, &reply));
        assert_eq!(ui.modal, Modal::Closed);
    }

    #[test]
    fn status_selects_stable_area_and_external_delete_removes_selection() {
        let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        let metadata = handle.metadata();
        let mut ui = MarkingUi::default();
        ui.observe_document(&metadata.document_id, metadata.revision);
        let mut reply = handle.action("marking_status", json!({}), false);
        reply.result = Some(
            json!({"marking":{"draft":null,"marking_revision":3,"overlay_revision":5,
            "overlays":[{"id":"area-one","shape":"rectangle","points":[{"x_mm":1.0,"y_mm":2.0},{"x_mm":3.0,"y_mm":4.0}]}]}}),
        );
        assert!(ui.accept_status(ui.generation, &reply));
        ui.selected_area = Some("area-one".into());
        reply.result = Some(
            json!({"marking":{"draft":null,"marking_revision":3,"overlay_revision":6,"overlays":[]}}),
        );
        assert!(ui.accept_status(ui.generation, &reply));
        assert!(ui.selected_area.is_none());
    }

    #[test]
    fn rectangle_bounds_are_canonical_independent_of_point_order() {
        let points = [Point { x: 90.0, y: 70.0 }, Point { x: 20.0, y: 10.0 }];
        assert_eq!(rectangle_mm(&points), (20.0, 10.0, 70.0, 60.0));
    }

    #[test]
    fn pre_begin_and_pre_end_status_cannot_regress_acknowledged_modal_phase() {
        let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        let metadata = handle.metadata();
        let mut ui = MarkingUi::default();
        ui.observe_document(&metadata.document_id, metadata.revision);
        ui.open_picker();
        let old_generation = ui.generation;
        let empty = handle.action("marking_status", json!({}), false);
        let begin_generation = ui.begin_action("marking_begin").unwrap();
        ui.modal = Modal::Capture;
        assert!(ui.accept_action(begin_generation, &empty));
        assert!(ui.awaiting_refresh);
        assert!(!ui.accept_status(old_generation, &empty));
        assert_eq!(ui.modal, Modal::Capture);

        let mut collecting = empty.clone();
        collecting.result = Some(json!({"marking":{
            "marking_revision":4,"overlay_revision":0,"overlays":[],
            "draft":{"id":"mark-1","shape":"rectangle","phase":"collecting","temporary":[
                {"x_mm":10.0,"y_mm":20.0},{"x_mm":30.0,"y_mm":40.0}],
                "review_points":null,"warning":null}}}));
        assert!(ui.accept_status(ui.generation, &collecting));
        assert!(ui.can_end());
        let before_end = ui.generation;
        let end_generation = ui.begin_action("marking_end").unwrap();
        assert!(ui.accept_action(end_generation, &empty));
        assert!(!ui.can_end());
        assert!(!ui.accept_status(before_end, &collecting));
        assert!(ui.awaiting_refresh);
        let mut review = empty;
        review.result = Some(json!({"marking":{
            "marking_revision":6,"overlay_revision":0,"overlays":[],
            "draft":{"id":"mark-1","shape":"rectangle","phase":"review","temporary":[],
                "review_points":[{"x_mm":10.0,"y_mm":20.0},{"x_mm":30.0,"y_mm":40.0}],
                "warning":null}}}));
        assert!(ui.accept_status(ui.generation, &review));
        assert!(ui.can_done());
    }

    #[test]
    fn queued_cancel_waits_for_matching_wire_terminal_and_failure_stays_visible() {
        let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        let metadata = handle.metadata();
        let mut ui = MarkingUi::default();
        ui.observe_document(&metadata.document_id, metadata.revision);
        ui.modal = Modal::Capture;
        let collecting = snapshot(
            &handle,
            draft("mark-a", "collecting"),
            json!([]),
            json!({"id":"mark-a","phase":"collecting","error":null}),
            1,
            0,
        );
        assert!(ui.accept_status(ui.generation, &collecting));
        let generation = ui.begin_action("marking_cancel").unwrap();
        assert!(ui.accept_action(generation, &collecting));
        assert_eq!(ui.modal, Modal::Capture);
        assert_eq!(ui.cancel_waiting_id.as_deref(), Some("mark-a"));
        let cancelling = snapshot(
            &handle,
            draft("mark-a", "collecting"),
            json!([]),
            json!({"id":"mark-a","phase":"cancelling","error":null}),
            1,
            0,
        );
        assert!(ui.accept_status(ui.generation, &cancelling));
        assert_eq!(ui.modal, Modal::Capture);
        assert!(ui.awaiting_refresh);
        let cancelled = snapshot(
            &handle,
            Value::Null,
            json!([]),
            json!({"id":"mark-a","phase":"cancelled","error":null}),
            2,
            0,
        );
        assert!(ui.accept_status(ui.generation, &cancelled));
        assert_eq!(ui.modal, Modal::Closed);
        assert_eq!(ui.message, "Marking cancelled");

        ui.modal = Modal::Capture;
        let current = snapshot(
            &handle,
            draft("mark-b", "collecting"),
            json!([]),
            json!({"id":"mark-b","phase":"collecting","error":null}),
            3,
            0,
        );
        assert!(ui.accept_status(ui.generation, &current));
        let generation = ui.begin_action("marking_cancel").unwrap();
        assert!(ui.accept_action(generation, &current));
        let failed = snapshot(
            &handle,
            Value::Null,
            json!([]),
            json!({"id":"mark-b","phase":"failed","error":"CommandTimeout"}),
            4,
            0,
        );
        assert!(ui.accept_status(ui.generation, &failed));
        assert_eq!(ui.modal, Modal::Interrupted);
        assert_eq!(
            ui.wire.as_ref().unwrap().error.as_deref(),
            Some("CommandTimeout")
        );
        assert!(!ui.message.contains("accepted"));
        ui.dismiss_interruption();
        assert_eq!(ui.modal, Modal::Closed);
    }

    #[test]
    fn old_wire_failure_cannot_poison_new_draft_and_external_delete_never_retargets() {
        let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        let metadata = handle.metadata();
        let mut ui = MarkingUi::default();
        ui.observe_document(&metadata.document_id, metadata.revision);
        ui.modal = Modal::Capture;
        let areas = json!([
            {"id":"area-a","shape":"rectangle","points":[{"x_mm":1.0,"y_mm":1.0},{"x_mm":3.0,"y_mm":3.0}]},
            {"id":"area-b","shape":"rectangle","points":[{"x_mm":4.0,"y_mm":4.0},{"x_mm":6.0,"y_mm":6.0}]}
        ]);
        let current = snapshot(
            &handle,
            draft("mark-new", "collecting"),
            areas.clone(),
            json!({"id":"mark-old","phase":"failed","error":"OldTimeout"}),
            1,
            2,
        );
        assert!(ui.accept_status(ui.generation, &current));
        assert_eq!(ui.modal, Modal::Capture);
        ui.selected_area = Some("area-a".into());
        assert_eq!(ui.selected_area_record().unwrap().id, "area-a");
        let reordered = snapshot(
            &handle,
            draft("mark-new", "collecting"),
            json!([areas[1].clone(), areas[0].clone()]),
            Value::Null,
            1,
            2,
        );
        assert!(ui.accept_status(ui.generation, &reordered));
        assert_eq!(ui.selected_area_record().unwrap().id, "area-a");
        let deleted = snapshot(
            &handle,
            draft("mark-new", "collecting"),
            json!([areas[1].clone()]),
            Value::Null,
            1,
            3,
        );
        assert!(ui.accept_status(ui.generation, &deleted));
        assert!(ui.selected_area_record().is_none());
        ui.selected_area = Some("area-b".into());
        assert_eq!(ui.selected_area_record().unwrap().id, "area-b");
    }

    fn circle_value() -> Value {
        json!({"center_mm":{"x_mm":110.0,"y_mm":110.0},"radius_mm":10.0,
            "bounds_mm":{"x_mm":100.0,"y_mm":100.0,"width_mm":20.0,"height_mm":20.0}})
    }

    fn circle_draft(phase: &str, points: Value, review: Value, geometry: Value) -> Value {
        json!({"id":"circle-1","shape":"circle","phase":phase,"temporary":points,
            "review_points":review,"review_circle":geometry,"warning":null})
    }

    fn circle_points() -> Value {
        json!([{"x_mm":100.0,"y_mm":110.0},{"x_mm":110.0,"y_mm":100.0},
            {"x_mm":120.0,"y_mm":110.0}])
    }

    #[test]
    fn circle_snapshot_requires_exact_tagged_shape_and_trusted_geometry() {
        let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        let metadata = handle.metadata();
        let mut ui = MarkingUi::default();
        ui.observe_document(&metadata.document_id, metadata.revision);
        ui.modal = Modal::Capture;
        let valid = snapshot(
            &handle,
            circle_draft("collecting", circle_points(), Value::Null, Value::Null),
            json!([]),
            Value::Null,
            1,
            0,
        );
        assert!(ui.accept_status(ui.generation, &valid));
        assert_eq!(ui.draft.as_ref().unwrap().shape, Shape::Circle);
        assert!(ui.can_end());
        let previous = ui.draft.clone();
        for bad in [
            circle_draft(
                "collecting",
                json!([{"x_mm":1.0,"y_mm":1.0},{"x_mm":2.0,"y_mm":2.0},
                {"x_mm":3.0,"y_mm":3.0},{"x_mm":4.0,"y_mm":4.0}]),
                Value::Null,
                Value::Null,
            ),
            circle_draft("review", json!([]), circle_points(), Value::Null),
            json!({"id":"circle-1","shape":"unknown-shape","phase":"collecting",
                "temporary":circle_points(),"review_points":null}),
        ] {
            let invalid = snapshot(&handle, bad, json!([]), Value::Null, 2, 0);
            assert!(ui.accept_status(ui.generation, &invalid));
            assert_eq!(ui.message, "Invalid shared marking snapshot");
            assert_eq!(ui.draft, previous);
        }
        let reviewed = snapshot(
            &handle,
            circle_draft("review", json!([]), circle_points(), circle_value()),
            json!([]),
            Value::Null,
            3,
            0,
        );
        assert!(ui.accept_status(ui.generation, &reviewed));
        assert!(ui.can_done());
        let area = json!({"id":"area-circle-1","shape":"circle","points":circle_points(),
            "circle":circle_value()});
        let confirmed = snapshot(&handle, Value::Null, json!([area]), Value::Null, 4, 1);
        assert!(ui.accept_status(ui.generation, &confirmed));
        assert_eq!(ui.areas.len(), 1);
        assert_eq!(ui.areas[0].circle.as_ref().unwrap().radius_mm, 10.0);
        let bad_area = json!({"id":"area-circle-1","shape":"circle","points":circle_points(),
            "circle":{"center_mm":{"x_mm":110.0,"y_mm":110.0},"radius_mm":10.0,
            "bounds_mm":{"x_mm":0.0,"y_mm":0.0,"width_mm":20.0,"height_mm":20.0}}});
        let invalid = snapshot(&handle, Value::Null, json!([bad_area]), Value::Null, 4, 2);
        assert!(ui.accept_status(ui.generation, &invalid));
        assert_eq!(ui.areas.len(), 1);
        assert_eq!(ui.overlay_revision, 1);
    }

    #[test]
    fn circle_failed_ended_requires_discard_and_fresh_begin() {
        let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        let metadata = handle.metadata();
        let mut ui = MarkingUi::default();
        ui.observe_document(&metadata.document_id, metadata.revision);
        ui.modal = Modal::Capture;
        let failed = snapshot(
            &handle,
            circle_draft("failed_ended", circle_points(), Value::Null, Value::Null),
            json!([]),
            json!({"id":"circle-1","phase":"review","error":null}),
            5,
            0,
        );
        assert!(ui.accept_status(ui.generation, &failed));
        assert_eq!(ui.modal, Modal::Interrupted);
        assert!(!ui.can_done());
        assert!(!ui.can_end());
        assert!(ui.needs_local_discard_confirmation());
        ui.accept_local_discard();
        assert_eq!(ui.modal, Modal::Closed);
        let cleared = snapshot(&handle, Value::Null, json!([]), Value::Null, 6, 0);
        assert!(ui.accept_status(ui.generation, &cleared));
        ui.open_picker();
        assert_eq!(ui.modal, Modal::Picker);
        let new_circle = snapshot(
            &handle,
            circle_draft("collecting", circle_points(), Value::Null, Value::Null),
            json!([]),
            Value::Null,
            7,
            0,
        );
        assert!(ui.accept_status(ui.generation, &new_circle));
        assert_eq!(ui.modal, Modal::Capture);
        assert!(ui.can_end());
    }

    #[test]
    fn circle_fourth_replaces_third_undo_and_end_ack_stay_guarded() {
        let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        let metadata = handle.metadata();
        let mut ui = MarkingUi::default();
        ui.observe_document(&metadata.document_id, metadata.revision);
        ui.modal = Modal::Capture;
        let original = snapshot(
            &handle,
            circle_draft("collecting", circle_points(), Value::Null, Value::Null),
            json!([]),
            Value::Null,
            2,
            0,
        );
        assert!(ui.accept_status(ui.generation, &original));
        assert!(ui.can_end());
        let replacement = json!([{"x_mm":100.0,"y_mm":110.0},{"x_mm":110.0,"y_mm":100.0},
            {"x_mm":120.0,"y_mm":115.0}]);
        let fourth = snapshot(
            &handle,
            circle_draft("collecting", replacement, Value::Null, Value::Null),
            json!([]),
            Value::Null,
            3,
            0,
        );
        assert!(ui.accept_status(ui.generation, &fourth));
        assert_eq!(ui.draft.as_ref().unwrap().temporary.len(), 3);
        assert_eq!(ui.draft.as_ref().unwrap().temporary[2].y, 115.0);
        let undone = snapshot(
            &handle,
            circle_draft(
                "collecting",
                json!([{"x_mm":100.0,"y_mm":110.0},
                {"x_mm":110.0,"y_mm":100.0}]),
                Value::Null,
                Value::Null,
            ),
            json!([]),
            Value::Null,
            4,
            0,
        );
        assert!(ui.accept_status(ui.generation, &undone));
        assert!(!ui.can_end());
        let again = snapshot(
            &handle,
            circle_draft("collecting", circle_points(), Value::Null, Value::Null),
            json!([]),
            Value::Null,
            5,
            0,
        );
        assert!(ui.accept_status(ui.generation, &again));
        let old_generation = ui.generation;
        let end_generation = ui.begin_action("marking_end").unwrap();
        assert!(ui.accept_action(end_generation, &again));
        assert!(!ui.can_done());
        assert!(!ui.accept_status(old_generation, &again));
        assert!(ui.awaiting_refresh);
        let review = snapshot(
            &handle,
            circle_draft("review", json!([]), circle_points(), circle_value()),
            json!([]),
            json!({"id":"circle-1","phase":"review","error":null}),
            6,
            0,
        );
        assert!(ui.accept_status(ui.generation, &review));
        assert!(ui.can_done());
    }

    #[test]
    fn actual_circle_pointer_route_uses_annulus_at_both_scales_and_extreme_radii() {
        let mut ui = MarkingUi::default();
        ui.areas.push(Area {
            id: "circle".into(),
            shape: Shape::Circle,
            points: vec![],
            circle: Some(circle(&circle_value()).unwrap()),
        });
        for scale in [1.35_f32, 2.2_f32] {
            let center = (110.0 * scale, 110.0 * scale);
            let radius = 10.0 * scale;
            assert_eq!(
                ui.area_at(scale, (center.0 + radius, center.1)).as_deref(),
                Some("circle")
            );
            assert_eq!(
                ui.area_at(scale, (center.0, center.1 + radius)).as_deref(),
                Some("circle")
            );
            assert!(ui.area_at(scale, center).is_none());
            assert!(
                ui.area_at(scale, (center.0 - radius, center.1 - radius))
                    .is_none()
            );
        }
        ui.areas[0].circle.as_mut().unwrap().radius_mm = 1.0;
        assert!(ui.area_at(1.0, (110.0, 110.0)).is_none());
        assert_eq!(ui.area_at(1.0, (111.0, 110.0)).as_deref(), Some("circle"));
        ui.areas[0].circle.as_mut().unwrap().radius_mm = 10_000.0;
        assert_eq!(
            ui.area_at(1.0, (10_110.0, 110.0)).as_deref(),
            Some("circle")
        );
        assert!(ui.area_at(1.0, (110.0, 110.0)).is_none());
    }

    #[test]
    fn marking_hit_respects_stacking_and_circle_interior_falls_through() {
        let mut ui = MarkingUi::default();
        let circle = Area {
            id: "circle".into(),
            shape: Shape::Circle,
            points: vec![],
            circle: Some(circle(&circle_value()).unwrap()),
        };
        let rectangle = Area {
            id: "rectangle".into(),
            shape: Shape::Rectangle,
            points: vec![Point { x: 95.0, y: 95.0 }, Point { x: 125.0, y: 125.0 }],
            circle: None,
        };
        ui.areas = vec![circle.clone(), rectangle.clone()];
        assert_eq!(
            ui.area_at(1.0, (120.0, 110.0)).as_deref(),
            Some("rectangle")
        );
        ui.areas = vec![rectangle, circle];
        assert_eq!(ui.area_at(1.0, (120.0, 110.0)).as_deref(), Some("circle"));
        assert_eq!(
            ui.area_at(1.0, (110.0, 110.0)).as_deref(),
            Some("rectangle")
        );
    }

    fn vendor_draft(phase: &str) -> Value {
        json!({"id":"vendor-1","shape":"rectangle","phase":phase,"temporary":[],"review_points":null,"review_circle":null,"warning":null,
            "regions":[],"selected_region_id":null,"can_start":phase=="guide","can_select_mode":phase=="collecting",
            "can_undo":false,"can_end":false,"can_done":false})
    }

    #[test]
    fn incomplete_rectangle_cannot_end_or_confirm_empty_result() {
        let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        let metadata = handle.metadata();
        let mut ui = MarkingUi::default();
        ui.observe_document(&metadata.document_id, metadata.revision);
        ui.modal = Modal::Capture;
        let mut value = vendor_draft("collecting");
        value["can_done"] = json!(true); // Even an inconsistent capability is insufficient.
        ui.accept_status(
            ui.generation,
            &snapshot(&handle, value.clone(), json!([]), Value::Null, 1, 0),
        );
        assert!(!ui.can_done());
        value["temporary"] = json!([{"x_mm":232.4,"y_mm":64.2}]);
        value["can_end"] = json!(true);
        ui.accept_status(
            ui.generation,
            &snapshot(&handle, value.clone(), json!([]), Value::Null, 2, 0),
        );
        assert!(!ui.can_end());
        assert!(!ui.can_done());
        assert_eq!(ui.draft.as_ref().unwrap().temporary.len(), 1);
        value["temporary"]
            .as_array_mut()
            .unwrap()
            .push(json!({"x_mm":85.6,"y_mm":1.3}));
        ui.accept_status(
            ui.generation,
            &snapshot(&handle, value, json!([]), Value::Null, 3, 0),
        );
        assert!(ui.can_end());
        assert!(ui.can_done());
        ui.accept_status(
            ui.generation,
            &snapshot(
                &handle,
                completed_vendor_draft(),
                json!([]),
                Value::Null,
                4,
                0,
            ),
        );
        assert!(ui.can_done());
    }

    fn completed_vendor_draft() -> Value {
        let mut value = vendor_draft("collecting");
        value["can_done"] = json!(true);
        value["regions"] = json!([{"id":"region-1","shape":"rectangle",
            "points":[{"x_mm":10.,"y_mm":20.},{"x_mm":30.,"y_mm":40.}],
            "selected":true,"projection":{"kind":"finite_path"}}]);
        value
    }

    #[test]
    fn mode_menu_obeys_shared_zero_point_capability_and_status_shape() {
        let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        let metadata = handle.metadata();
        let mut ui = MarkingUi::default();
        ui.observe_document(&metadata.document_id, metadata.revision);
        ui.modal = Modal::Capture;
        let mut draft = vendor_draft("collecting");
        draft["can_select_mode"] = json!(true);
        let status = snapshot(&handle, draft.clone(), json!([]), Value::Null, 1, 0);
        assert!(ui.accept_status(ui.generation, &status));
        assert!(ui.can_select_mode());
        assert!(ui.open_mode_menu());
        assert_eq!(ui.mode_menu_index, 0);

        // No local optimistic shape update: an action reply waits for status.
        let generation = ui.begin_action("mark_area_select_mode").unwrap();
        assert!(!ui.mode_menu_open);
        assert!(ui.accept_action(generation, &status));
        assert_eq!(ui.draft.as_ref().unwrap().shape, Shape::Rectangle);
        draft["shape"] = json!("circle");
        let changed = snapshot(&handle, draft.clone(), json!([]), Value::Null, 2, 0);
        assert!(ui.accept_status(ui.generation, &changed));
        assert_eq!(ui.draft.as_ref().unwrap().shape, Shape::Circle);
        assert_eq!(ui.selected_shape, Shape::Circle);

        draft["temporary"] = json!([{"x_mm":1.0,"y_mm":2.0}]);
        draft["can_select_mode"] = json!(false);
        let first_point = snapshot(&handle, draft.clone(), json!([]), Value::Null, 3, 0);
        assert!(ui.open_mode_menu());
        assert!(ui.accept_status(ui.generation, &first_point));
        assert!(!ui.mode_menu_open && !ui.can_select_mode());
        assert_eq!(ui.draft.as_ref().unwrap().shape, Shape::Circle);

        draft["temporary"] = json!([]);
        draft["can_select_mode"] = json!(true);
        let undone = snapshot(&handle, draft, json!([]), Value::Null, 4, 0);
        assert!(ui.accept_status(ui.generation, &undone));
        assert!(ui.can_select_mode() && ui.open_mode_menu());
        assert_eq!(ui.mode_menu_index, 1);
        ui.observe_document("replacement", 0);
        assert!(!ui.mode_menu_open && ui.modal == Modal::Closed);
    }

    #[test]
    fn guide_and_review_mode_choice_is_local_only() {
        let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        let metadata = handle.metadata();
        let mut ui = MarkingUi::default();
        ui.observe_document(&metadata.document_id, metadata.revision);
        for phase in ["guide", "review"] {
            let status = snapshot(&handle, vendor_draft(phase), json!([]), Value::Null, 1, 0);
            ui.accept_status(ui.generation, &status);
            assert!(ui.can_choose_mode_locally());
            assert!(!ui.can_select_mode());
            assert!(ui.open_mode_menu());
            ui.close_mode_menu();
            assert_eq!(ui.marking_revision, 1);
        }
    }

    #[test]
    fn attached_vendor_capture_opens_native_view_without_starting_another_attempt() {
        let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        let metadata = handle.metadata();
        let mut ui = MarkingUi::default();
        ui.observe_document(&metadata.document_id, metadata.revision);
        for (revision, phase, modal) in [
            (1, "guide", Modal::Picker),
            (2, "collecting", Modal::Capture),
        ] {
            let reply = snapshot(
                &handle,
                vendor_draft(phase),
                json!([]),
                json!({"id":"vendor-1","phase":phase,"adapter":"m1_vendor"}),
                revision,
                0,
            );
            assert!(ui.accept_status(ui.generation, &reply));
            assert_eq!(ui.modal, modal);
            assert!(ui.pending.is_none());
            assert_eq!(ui.active_id.as_deref(), Some("vendor-1"));
        }
    }

    #[test]
    fn vendor_guide_stays_in_chooser_and_authority_disables_start() {
        let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        let mut ui = MarkingUi::default();
        let metadata = handle.metadata();
        ui.observe_document(&metadata.document_id, metadata.revision);
        ui.open_picker();
        let reply = snapshot(
            &handle,
            vendor_draft("guide"),
            json!([]),
            json!({"id":"vendor-1","phase":"guide","adapter":"m1_vendor"}),
            1,
            0,
        );
        ui.accept_status(ui.generation, &reply);
        assert_eq!(ui.modal, Modal::Picker);
        assert!(ui.can_start());
        assert!(!ui.can_end());
        let mut starting = vendor_draft("starting");
        starting["can_start"] = json!(false);
        ui.accept_status(
            ui.generation,
            &snapshot(&handle, starting, json!([]), Value::Null, 2, 0),
        );
        assert!(!ui.can_start());
        assert_eq!(ui.modal, Modal::Picker);
    }

    #[test]
    fn vendor_done_waits_for_matching_terminal_and_failed_exit_preserves_draft() {
        let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        let mut ui = MarkingUi::default();
        let metadata = handle.metadata();
        ui.observe_document(&metadata.document_id, metadata.revision);
        ui.modal = Modal::Capture;
        let collecting = snapshot(
            &handle,
            completed_vendor_draft(),
            json!([]),
            json!({"id":"vendor-1","phase":"collecting","adapter":"m1_vendor"}),
            1,
            0,
        );
        ui.accept_status(ui.generation, &collecting);
        assert!(ui.can_done());
        let mut accepted = collecting.clone();
        accepted.result.as_mut().unwrap()["marking"]["draft"]["pending_operation"] =
            json!({"id":7,"kind":"done"});
        let generation = ui.begin_action("mark_area_done").unwrap();
        ui.accept_action(generation, &accepted);
        assert_eq!(ui.modal, Modal::Capture);
        assert!(ui.done_waiting);
        assert_eq!(ui.boundary_operation_id, Some(7));
        ui.accept_status(
            ui.generation,
            &snapshot(
                &handle,
                vendor_draft("exiting"),
                json!([]),
                json!({"id":"vendor-1","phase":"exiting"}),
                2,
                0,
            ),
        );
        assert_eq!(ui.modal, Modal::Capture);
        assert!(!ui.can_done());
        ui.accept_status(
            ui.generation,
            &snapshot(
                &handle,
                vendor_draft("failed"),
                json!([]),
                json!({"id":"vendor-1","phase":"failed","error":"exit_timeout"}),
                3,
                0,
            ),
        );
        assert_eq!(ui.modal, Modal::Interrupted);
        assert!(ui.draft.is_some());
        // Only exact terminal confirmation can dismiss a pending Done.
        ui.modal = Modal::Capture;
        ui.accept_status(
            ui.generation,
            &snapshot(
                &handle,
                Value::Null,
                json!([]),
                json!({"id":"vendor-1","phase":"completed"}),
                4,
                1,
            ),
        );
        assert_eq!(ui.modal, Modal::Closed);
        assert!(!ui.done_waiting);
        assert!(ui.boundary_operation_id.is_none());
    }

    #[test]
    fn polygon_snapshot_requires_closure_and_line_hit_does_not_close() {
        let polygon = json!({"id":"p","shape":"polygon","points":[{"x_mm":10.,"y_mm":10.},{"x_mm":50.,"y_mm":10.},{"x_mm":50.,"y_mm":50.},{"x_mm":10.,"y_mm":10.}]});
        assert!(area(&polygon).is_some());
        let mut open = polygon.clone();
        open["points"].as_array_mut().unwrap().pop();
        assert!(area(&open).is_none());
        let line=area(&json!({"id":"l","shape":"line","points":[{"x_mm":10.,"y_mm":10.},{"x_mm":50.,"y_mm":50.}]})).unwrap();
        assert_eq!(display_points(&line).len(), 2);
        let ui = MarkingUi {
            areas: vec![line],
            ..Default::default()
        };
        assert_eq!(ui.area_at(2., (60., 60.)).as_deref(), Some("l"));
        assert!(ui.area_at(2., (60., 30.)).is_none());
    }
    #[test]
    fn vendor_start_stays_pending_through_pre_barrier_status() {
        let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        let mut ui = MarkingUi::default();
        let metadata = handle.metadata();
        ui.observe_document(&metadata.document_id, metadata.revision);
        ui.modal = Modal::Picker;
        let guide = snapshot(
            &handle,
            vendor_draft("guide"),
            json!([]),
            json!({"id":"vendor-1","phase":"guide"}),
            1,
            0,
        );
        ui.accept_status(ui.generation, &guide);
        let generation = ui.begin_action("mark_area_start").unwrap();
        ui.accept_action(generation, &guide);
        ui.accept_status(ui.generation, &guide);
        assert!(!ui.can_start());
        assert_eq!(ui.barrier_waiting, Some("mark_area_start"));
        ui.accept_status(
            ui.generation,
            &snapshot(
                &handle,
                vendor_draft("collecting"),
                json!([]),
                json!({"id":"vendor-1","phase":"collecting"}),
                2,
                0,
            ),
        );
        assert!(ui.barrier_waiting.is_none());
        assert_eq!(ui.draft.as_ref().unwrap().phase, "collecting");
    }

    #[test]
    fn explicit_failed_retirement_does_not_need_or_forge_cancelled_wire() {
        let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        let mut ui = MarkingUi::default();
        let metadata = handle.metadata();
        ui.observe_document(&metadata.document_id, metadata.revision);
        ui.modal = Modal::Interrupted;
        let failed = snapshot(
            &handle,
            vendor_draft("failed"),
            json!([]),
            json!({"id":"vendor-1","phase":"failed","error":"exit_timeout"}),
            1,
            0,
        );
        ui.accept_status(ui.generation, &failed);
        let generation = ui.begin_action("mark_area_cancel").unwrap();
        let mut retired = snapshot(
            &handle,
            Value::Null,
            json!([]),
            json!({"id":"vendor-1","phase":"failed","error":"exit_timeout"}),
            2,
            0,
        );
        retired.result.as_mut().unwrap()["retired"] = json!(true);
        ui.accept_action(generation, &retired);
        ui.accept_status(ui.generation, &retired);
        assert_eq!(ui.modal, Modal::Closed);
        assert_eq!(ui.wire.as_ref().unwrap().phase, "failed");
        assert!(ui.message.contains("discarded locally"));
    }
    #[test]
    fn homing_refusal_offers_home_and_no_reconnection() {
        let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        let mut ui = MarkingUi::default();
        let metadata = handle.metadata();
        ui.observe_document(&metadata.document_id, metadata.revision);
        ui.modal = Modal::Capture;
        ui.active_id = Some("vendor-1".into());
        // The session discarded the refused draft: nothing was sent or captured.
        let refused = snapshot(
            &handle,
            Value::Null,
            json!([]),
            json!({"id":"vendor-1","phase":"failed","error":"HomingInterrupted"}),
            2,
            0,
        );
        ui.accept_status(ui.generation, &refused);
        assert_eq!(ui.modal, Modal::Interrupted);
        assert!(ui.message.contains("Home it"), "{}", ui.message);
        assert!(ui.offers_home());
        assert_eq!(ui.interruption_recovery(), "");
        assert!(!ui.has_captured_points());
        // A busy refusal has nothing to home.
        ui.wire.as_mut().unwrap().error = Some("DeviceNotIdle".into());
        assert!(!ui.offers_home());
        // Nor does a refusal from another attempt.
        ui.wire.as_mut().unwrap().error = Some("HomingInterrupted".into());
        ui.active_id = Some("another-attempt".into());
        assert!(!ui.offers_home());
    }

    #[test]
    fn normal_success_notices_follow_authoritative_stage_and_preserve_errors() {
        let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        let metadata = handle.metadata();
        let mut ui = MarkingUi::default();
        ui.observe_document(&metadata.document_id, metadata.revision);
        ui.open_picker();
        let starting = snapshot(
            &handle,
            vendor_draft("starting"),
            json!([]),
            json!({"id":"vendor-1","phase":"starting","adapter":"m1_vendor"}),
            1,
            0,
        );
        let generation = ui.begin_action("mark_area_open").unwrap();
        ui.accept_action(generation, &starting);
        assert_eq!(ui.message, "Starting marking…");
        ui.accept_status(ui.generation, &starting);
        assert_eq!(ui.message, "Starting marking…");
        let guide = snapshot(
            &handle,
            vendor_draft("guide"),
            json!([]),
            json!({"id":"vendor-1","phase":"guide","adapter":"m1_vendor"}),
            2,
            0,
        );
        ui.accept_status(ui.generation, &guide);
        assert!(ui.message.is_empty());
        let generation = ui.begin_action("mark_area_start").unwrap();
        let mut refused = guide.clone();
        refused.ok = false;
        refused.code = Some("test_refusal".into());
        refused.error = Some("Device refused capture".into());
        ui.accept_action(generation, &refused);
        ui.accept_status(ui.generation, &guide);
        assert_eq!(ui.message, "Device refused capture");
        let generation = ui.begin_action("mark_area_select_region").unwrap();
        ui.accept_action(generation, &guide);
        assert!(ui.message.is_empty());
    }
    #[test]
    fn refused_second_open_keeps_picker_and_does_not_adopt_old_completed_wire() {
        let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        let metadata = handle.metadata();
        let mut ui = MarkingUi::default();
        ui.observe_document(&metadata.document_id, metadata.revision);
        ui.open_picker();
        let generation = ui.begin_action("mark_area_open").unwrap();
        let terminal = snapshot(
            &handle,
            Value::Null,
            json!([]),
            json!({"id":"previous","phase":"completed","adapter":"m1_vendor"}),
            3,
            1,
        );
        let mut refused = terminal.clone();
        refused.ok = false;
        refused.code = Some("device_busy".into());
        refused.error = Some("Device is busy".into());
        ui.accept_action(generation, &refused);
        ui.accept_status(ui.generation, &terminal);
        assert_eq!(ui.modal, Modal::Picker);
        assert_eq!(ui.message, "Device is busy");
        assert!(ui.active_id.is_none());
        assert!(ui.pending.is_none());
        assert!(!ui.awaiting_refresh);
        ui.close_picker();
        assert_eq!(ui.modal, Modal::Closed);
    }

    #[test]
    fn capture_guides_keep_static_order_and_fixed_rows_separate_from_polygon_growth() {
        assert_eq!(Shape::Rectangle.fixed_capture_rows(), Some(2));
        assert_eq!(Shape::Circle.fixed_capture_rows(), Some(3));
        assert_eq!(Shape::Line.fixed_capture_rows(), Some(2));
        assert_eq!(Shape::Polygon.fixed_capture_rows(), None);
        for (shape, dots) in [
            (Shape::Rectangle, 2),
            (Shape::Circle, 3),
            (Shape::Polygon, 5),
            (Shape::Line, 2),
        ] {
            let guide = guide_diagram(shape);
            assert_eq!(guide.dots.len(), dots);
            assert!(!guide.arrows.is_empty());
            assert!(
                guide
                    .outline
                    .iter()
                    .all(|p| (0.0..=240.0).contains(&p.x) && (0.0..=180.0).contains(&p.y))
            );
        }
        let polygon = guide_diagram(Shape::Polygon);
        assert_eq!(polygon.outline.first(), polygon.outline.last());
        assert_eq!(polygon.arrows.len(), 4);
        assert_eq!(polygon.arrows[0].0, polygon.dots[0]);
        assert_eq!(polygon.arrows[3].1, polygon.dots[4]);
        let circle = guide_diagram(Shape::Circle);
        assert_eq!(circle.arrows.len(), 3);
        assert_eq!(circle.arrows[2].1, circle.dots[0]);
        let line = guide_diagram(Shape::Line);
        assert!(line.dots[0].x < line.dots[1].x && line.dots[0].y < line.dots[1].y);
        assert!(Shape::Line.guide().contains("circle")); // Retained locale wording, not geometry.
    }

    #[test]
    fn source_reserve_fits_bed_without_controls_changing_projection() {
        // Right-column sizes at the matched viewport and two responsive widths.
        for width in [1129.0, 765.0, 1065.0] {
            let fit = preview_fit(width, 529.0, 300.0, 300.0).unwrap();
            assert!((fit.width - 385.0).abs() < 1e-4);
            assert!((fit.height - 385.0).abs() < 1e-4);
            assert!((fit.x - (width - 385.0) / 2.0).abs() < 1e-4);
            assert!((fit.y - 72.0).abs() < 1e-4);
        }
        let compact = preview_fit(765.0, 430.0, 300.0, 300.0).unwrap();
        assert!((compact.height - 286.0).abs() < 1e-4);
        let landscape = preview_fit(700.0, 529.0, 400.0, 200.0).unwrap();
        assert!((landscape.width - 540.0).abs() < 1e-4);
        assert!((landscape.height - 270.0).abs() < 1e-4);
        assert!(preview_fit(160.0, 529.0, 300.0, 300.0).is_none());
    }

    #[test]
    fn temporary_validity_controls_live_rectangle_and_circle_outlines() {
        let corners = [Point { x: 2.0, y: 5.0 }, Point { x: 8.0, y: 11.0 }];
        assert!(temporary_outline(Shape::Rectangle, &corners, false).is_empty());
        let rect = temporary_outline(Shape::Rectangle, &corners, true);
        assert_eq!(rect.len(), 5);
        assert_eq!(rect.first(), rect.last());
        let circle = [
            Point { x: 1.0, y: 0.0 },
            Point { x: 0.0, y: 1.0 },
            Point { x: -1.0, y: 0.0 },
        ];
        assert!(temporary_outline(Shape::Circle, &circle, false).is_empty());
        let ring = temporary_outline(Shape::Circle, &circle, true);
        assert_eq!(ring.len(), 65);
        assert!((ring[0].x - 1.0).abs() < 1e-9);
        assert!(
            temporary_outline(
                Shape::Circle,
                &[
                    Point { x: 0.0, y: 0.0 },
                    Point { x: 1.0, y: 0.0 },
                    Point { x: 2.0, y: 0.0 }
                ],
                true
            )
            .is_empty()
        );
    }

    #[test]
    fn guide_help_is_local_and_closes_before_shared_action() {
        let mut ui = MarkingUi {
            help_open: true,
            modal: Modal::Capture,
            ..Default::default()
        };
        let generation = ui.generation;
        assert_eq!(ui.begin_action("mark_area_undo"), Some(generation + 1));
        assert!(!ui.help_open);
        assert_eq!(ui.pending, Some("mark_area_undo"));
    }

    #[test]
    fn help_can_remain_open_during_capture_point_status() {
        let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        let metadata = handle.metadata();
        let mut ui = MarkingUi::default();
        ui.observe_document(&metadata.document_id, metadata.revision);
        ui.modal = Modal::Capture;
        ui.help_open = true;
        let mut collecting = vendor_draft("collecting");
        collecting["temporary"] = json!([{"x_mm":10.0,"y_mm":20.0}]);
        collecting["can_undo"] = json!(true);
        let reply = snapshot(&handle, collecting, json!([]), Value::Null, 1, 0);
        assert!(ui.accept_status(ui.generation, &reply));
        assert!(ui.help_open);
        assert_eq!(ui.draft.as_ref().unwrap().temporary.len(), 1);
    }

    #[test]
    fn vendor_end_waits_for_its_completed_operation_not_an_old_collecting_phase() {
        let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        let metadata = handle.metadata();
        let mut ui = MarkingUi::default();
        ui.observe_document(&metadata.document_id, metadata.revision);
        ui.modal = Modal::Capture;
        let mut collecting = vendor_draft("collecting");
        collecting["shape"] = json!("circle");
        collecting["temporary"] =
            json!([{"x_mm":10.,"y_mm":20.},{"x_mm":10.,"y_mm":30.},{"x_mm":10.,"y_mm":40.}]);
        collecting["can_end"] = json!(true);
        ui.accept_status(
            ui.generation,
            &snapshot(&handle, collecting.clone(), json!([]), Value::Null, 1, 0),
        );
        assert!(ui.can_end());

        let mut accepted = snapshot(&handle, collecting.clone(), json!([]), Value::Null, 2, 0);
        accepted.result.as_mut().unwrap()["marking"]["draft"]["phase"] = json!("ending");
        accepted.result.as_mut().unwrap()["marking"]["draft"]["pending_operation"] =
            json!({"id":9,"kind":"end"});
        let generation = ui.begin_action("mark_area_end").unwrap();
        assert!(ui.accept_action(generation, &accepted));
        assert_eq!(ui.boundary_operation_id, Some(9));
        ui.accept_status(
            ui.generation,
            &snapshot(&handle, collecting.clone(), json!([]), Value::Null, 1, 0),
        );
        assert_eq!(ui.barrier_waiting, Some("mark_area_end"));
        assert!(!ui.can_end());

        collecting["can_end"] = json!(false);
        collecting["warning"] = json!("device.m1lite.not_enough_points");
        collecting["last_completed_operation"] =
            json!({"id":8,"kind":"end", "last_sequence":1,"outcome":"retained_warning"});
        ui.accept_status(
            ui.generation,
            &snapshot(&handle, collecting.clone(), json!([]), Value::Null, 3, 0),
        );
        assert_eq!(ui.barrier_waiting, Some("mark_area_end"));
        collecting["last_completed_operation"]["id"] = json!(9);
        ui.accept_status(
            ui.generation,
            &snapshot(&handle, collecting, json!([]), Value::Null, 4, 0),
        );
        assert!(ui.barrier_waiting.is_none());
        assert!(ui.boundary_operation_id.is_none());
        assert_eq!(ui.modal, Modal::Capture);
        assert!(!ui.can_done());
        assert_eq!(ui.draft.as_ref().unwrap().temporary.len(), 3);
        assert_eq!(
            warning_label("device.m1lite.not_enough_points"),
            "More points are needed. Captured points are kept; mark the remaining points."
        );
    }

    #[test]
    fn vendor_projection_keeps_nonfinite_circle_descriptor_and_zero_rectangle_line() {
        let nonfinite = json!({"id":"diagonal","shape":"circle","points":[
            {"x_mm":10.0,"y_mm":10.0},{"x_mm":20.0,"y_mm":20.0},{"x_mm":30.0,"y_mm":30.0}],
            "projection":{"kind":"non_finite_circle"}});
        let retained = area(&nonfinite).unwrap();
        assert_eq!(retained.points.len(), 3);
        assert!(retained.circle.is_none());
        assert!(display_points(&retained).is_empty());
        let mut legacy = nonfinite.clone();
        legacy.as_object_mut().unwrap().remove("projection");
        assert!(area(&legacy).is_none());

        let zero_rect = json!({"id":"zero","shape":"rectangle","points":[
            {"x_mm":10.0,"y_mm":20.0},{"x_mm":10.0,"y_mm":40.0}],
            "projection":{"kind":"finite_path"}});
        let retained = area(&zero_rect).unwrap();
        assert_eq!(display_points(&retained), retained.points);
        assert_eq!(
            temporary_outline(Shape::Rectangle, &retained.points, true),
            retained.points
        );
        assert!(
            area(
                &json!({"id":"bad","shape":"circle","points":nonfinite["points"],
            "projection":{"kind":"finite_circle","circle":null}})
            )
            .is_none()
        );

        let handle_owner = lasercraft::session::SessionOwner::new().unwrap();

        let handle = handle_owner.client();
        let metadata = handle.metadata();
        let mut ui = MarkingUi::default();
        ui.observe_document(&metadata.document_id, metadata.revision);
        let mut draft = vendor_draft("collecting");
        draft["shape"] = json!("circle");
        draft["review_shape"] = json!("circle");
        draft["review_points"] = nonfinite["points"].clone();
        draft["selected_region_id"] = json!("diagonal");
        draft["regions"] = json!([nonfinite.clone()]);
        assert!(ui.accept_status(
            ui.generation,
            &snapshot(&handle, draft, json!([nonfinite]), Value::Null, 1, 1),
        ));
        assert_eq!(ui.draft.as_ref().unwrap().regions.len(), 1);
        assert!(ui.draft.as_ref().unwrap().review_circle.is_none());
        assert_eq!(ui.areas.len(), 1);
    }

    #[test]
    fn done_blocked_completion_resumes_capture_without_dismissing_or_restarting() {
        let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        let metadata = handle.metadata();
        let mut ui = MarkingUi::default();
        ui.observe_document(&metadata.document_id, metadata.revision);
        ui.modal = Modal::Capture;
        let collecting = completed_vendor_draft();
        ui.accept_status(
            ui.generation,
            &snapshot(&handle, collecting.clone(), json!([]), Value::Null, 1, 0),
        );
        assert!(ui.can_done());
        let mut accepted = snapshot(&handle, collecting.clone(), json!([]), Value::Null, 2, 0);
        accepted.result.as_mut().unwrap()["marking"]["draft"]["pending_operation"] =
            json!({"id":3,"kind":"done"});
        let generation = ui.begin_action("mark_area_done").unwrap();
        ui.accept_action(generation, &accepted);
        assert!(ui.done_waiting);

        let mut resumed = collecting;
        resumed["temporary"] = json!([{"x_mm":30.0,"y_mm":40.0}]);
        resumed["can_done"] = json!(false);
        resumed["can_end"] = json!(false);
        resumed["last_completed_operation"] =
            json!({"id":3,"kind":"done", "last_sequence":1,"outcome":"done_blocked"});
        ui.accept_status(
            ui.generation,
            &snapshot(&handle, resumed, json!([]), Value::Null, 3, 0),
        );
        assert_eq!(ui.modal, Modal::Capture);
        assert!(!ui.done_waiting);
        assert!(!ui.can_end());
        assert!(!ui.can_done());
        assert!(ui.message.contains("new point"));
    }
}
