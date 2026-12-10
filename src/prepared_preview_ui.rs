use lasercraft::{
    playback::{JobProgress, LocalPlaybackView, PlaybackMode, PlaybackSnapshot},
    raster_scan::RasterScanPhase,
    upload_attempt::UploadCandidateSummary,
};
use std::sync::Arc;

/// Presentation-only camera. Source coordinates and playback state never change.
#[derive(Clone, Debug)]
pub struct PreviewCamera {
    pub percent: u16,
    binding: Option<String>,
    visibility: Option<PlaybackMode>,
}
impl Default for PreviewCamera {
    fn default() -> Self {
        Self {
            percent: 100,
            binding: None,
            visibility: None,
        }
    }
}
impl PreviewCamera {
    pub fn bind(&mut self, binding: Option<String>) -> bool {
        if self.binding == binding {
            return false;
        }
        self.binding = binding;
        self.visibility = None;
        self.percent = 100;
        true
    }
    pub fn observe_visibility(&mut self, mode: PlaybackMode, _trajectory_visible: bool) {
        // Preserve the user's zoom multiplier when toggling travel. The base
        // projection fits the selected domain; scene mode changes reset zoom.
        let visibility = Some(mode);
        if self.visibility != visibility {
            self.visibility = visibility;
            self.fit();
        }
    }
    pub fn zoom(&mut self, delta: i16) {
        self.percent = (self.percent as i16 + delta).clamp(25, 400) as u16;
    }
    pub fn fit(&mut self) {
        self.percent = 100;
    }
    pub fn project(&self, p: (f32, f32), width: f32, height: f32) -> (f32, f32) {
        let scale = self.percent as f32 / 100.;
        (
            (p.0 - width / 2.) * scale + width / 2.,
            (p.1 - height / 2.) * scale + height / 2.,
        )
    }
}

#[derive(Clone)]
pub struct PreviewBinding {
    pub document_id: String,
    pub revision: u64,
    pub context_generation: u64,
    pub candidate_id: String,
    pub preview_generation: String,
    pub gcode_sha256: String,
    pub view: LocalPlaybackView,
    pub geometry: Arc<PreparedGeometry>,
}

impl PreviewBinding {
    pub fn new(
        candidate: &UploadCandidateSummary,
        context_generation: u64,
        view: LocalPlaybackView,
    ) -> Option<Self> {
        if candidate.context != view.snapshot.context
            || candidate.gcode_sha256 != view.snapshot.gcode_sha256
            || candidate.gcode_sha256 != view.summary.gcode_sha256
        {
            return None;
        }
        let geometry = Arc::new(PreparedGeometry::new(&view, 580., 170.));
        Some(Self {
            document_id: candidate.document_id.clone(),
            revision: candidate.revision,
            context_generation,
            candidate_id: candidate.candidate_id.clone(),
            preview_generation: view.snapshot.generation.clone(),
            gcode_sha256: candidate.gcode_sha256.clone(),
            view,
            geometry,
        })
    }

    pub fn matches(
        &self,
        candidate: &UploadCandidateSummary,
        context_generation: u64,
        document_id: &str,
        revision: u64,
        snapshot: &PlaybackSnapshot,
    ) -> bool {
        self.document_id == document_id
            && self.revision == revision
            && self.context_generation == context_generation
            && self.candidate_id == candidate.candidate_id
            && self.preview_generation == snapshot.generation
            && self.gcode_sha256 == candidate.gcode_sha256
            && self.gcode_sha256 == snapshot.gcode_sha256
            && candidate.context == snapshot.context
    }
}

#[derive(Clone, Copy)]
pub struct Segment {
    pub from: (f32, f32),
    pub to: (f32, f32),
    pub source_from: (f64, f64),
    pub source_to: (f64, f64),
    pub travel: bool,
    pub start_distance: f64,
    pub end_distance: f64,
    pub identity: RunIdentity,
    pub clipped: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RunIdentity {
    pub object_id: Option<u64>,
    pub pass_index: Option<u8>,
    pub contour_index: Option<u32>,
    pub row_index: Option<u32>,
    pub raster_phase: Option<RasterScanPhase>,
    pub style_token: f64,
}

#[derive(Debug, PartialEq)]
pub struct StrokeRun {
    pub travel: bool,
    pub points: Vec<(f32, f32)>,
    pub closed: bool,
}

struct OpenStrokeRun {
    identity: RunIdentity,
    run: StrokeRun,
    first_source: (f64, f64),
    last_source: (f64, f64),
    clipped: bool,
}

#[derive(Clone, Copy)]
pub struct Projection {
    min_x: f64,
    min_y: f64,
    scale: f64,
    offset_x: f64,
    offset_y: f64,
}

impl Projection {
    fn fit(
        vertices: &[lasercraft::playback::PlaybackVertex],
        snapshot: &PlaybackSnapshot,
        width: f32,
        height: f32,
    ) -> Self {
        // Fit powered artwork unless the user asks to inspect positioning moves.
        // Playback progress never changes these bounds.
        let whole_motion = snapshot.mode == PlaybackMode::Path && snapshot.trajectory_visible;
        let mut bounds: Option<(f64, f64, f64, f64)> = None;
        let mut include = |p: &lasercraft::playback::PlaybackPosition| {
            bounds = Some(match bounds {
                Some((x0, y0, x1, y1)) => (x0.min(p.x), y0.min(p.y), x1.max(p.x), y1.max(p.y)),
                None => (p.x, p.y, p.x, p.y),
            });
        };
        if whole_motion {
            for vertex in vertices {
                include(&vertex.position);
            }
        } else {
            // Fit the complete powered domain, independently of play/seek progress.
            // Both endpoints belong to the destination vertex's motion classification.
            for pair in vertices
                .windows(2)
                .filter(|pair| !pair[1].travel && pair[1].style_token > 0.)
            {
                include(&pair[0].position);
                include(&pair[1].position);
            }
        }
        let (min_x, min_y, max_x, max_y) = bounds.unwrap_or(if whole_motion {
            // Independent usable fallback: empty Path centers the origin. The
            // native empty-box no-op / point-camera D=0 is not reproduced.
            (0., 0., 0., 0.)
        } else {
            (0., 0., 1., 1.)
        });
        let span_x = max_x - min_x;
        let span_y = max_y - min_y;
        let scale = if snapshot.mode == PlaybackMode::Artwork {
            // Studio's image is contained within 90% of its pane. We render
            // vectors directly, so fit their true extent within that cap;
            // a sub-mm design must not inherit an artificial 1 mm extent.
            let axis_scale = |span: f64, available: f32| {
                if span > 0.0 {
                    f64::from(available.max(1.)) * 0.9 / span
                } else {
                    f64::INFINITY
                }
            };
            let fitted = axis_scale(span_x, width).min(axis_scale(span_y, height));
            if fitted.is_finite() { fitted } else { 1.0 }
        } else {
            // Studio's planar top-view perspective fit uses paddingFactor=1.5:
            // the limiting axis occupies 2/3 of the viewport. This equivalent
            // planar projection preserves true sub-mm and one-zero-axis extents.
            let axis_scale = |span: f64, available: f32| {
                if span > 0.0 {
                    f64::from(available.max(1.)) / (1.5 * span)
                } else {
                    f64::INFINITY
                }
            };
            let fitted = axis_scale(span_x, width).min(axis_scale(span_y, height));
            // Independent finite point fallback; not native D=0 qualification.
            if fitted.is_finite() { fitted } else { 1.0 }
        };
        Self {
            min_x,
            min_y,
            scale,
            offset_x: (f64::from(width) - span_x * scale) / 2.,
            offset_y: (f64::from(height) - span_y * scale) / 2.,
        }
    }
    pub fn project(self, x: f64, y: f64) -> (f32, f32) {
        (
            (self.offset_x + (x - self.min_x) * self.scale) as f32,
            (self.offset_y + (y - self.min_y) * self.scale) as f32,
        )
    }
}

pub struct PreparedGeometry {
    pub segments: Vec<Segment>,
    pub projection: Projection,
}

impl PreparedGeometry {
    /// The viewer restores block offsets, so these points are normalized planar artwork XY.
    /// Each motion is retained separately; no contour gains a synthetic bridge.
    pub fn new(view: &LocalPlaybackView, width: f32, height: f32) -> Self {
        let vertices = &view.timeline.vertices;
        let projection = Projection::fit(vertices, &view.snapshot, width, height);
        let segments = vertices
            .windows(2)
            .map(|pair| Segment {
                from: projection.project(pair[0].position.x, pair[0].position.y),
                to: projection.project(pair[1].position.x, pair[1].position.y),
                source_from: (pair[0].position.x, pair[0].position.y),
                source_to: (pair[1].position.x, pair[1].position.y),
                travel: pair[1].travel,
                start_distance: pair[0].cumulative_distance,
                end_distance: pair[1].cumulative_distance,
                identity: RunIdentity {
                    object_id: pair[1].object_id,
                    pass_index: pair[1].pass_index,
                    contour_index: pair[1].contour_index,
                    row_index: pair[1].row_index,
                    raster_phase: pair[1].raster_phase,
                    style_token: pair[1].style_token,
                },
                clipped: false,
            })
            .collect();
        Self {
            segments,
            projection,
        }
    }
}

/// Beam state of the same destination motion used by the playback cursor.
pub fn preview_laser_on(view: &LocalPlaybackView) -> bool {
    view.snapshot
        .motion_index
        .and_then(|index| view.timeline.vertices.get(index))
        .is_some_and(|motion| !motion.travel && motion.style_token > 0.)
}

pub fn visible_segment(segment: Segment, snapshot: &PlaybackSnapshot) -> Option<Segment> {
    // The head follows both rapid positioning and laser-off linear scan moves.
    // Classify for display only: preserve the parser's G0/G1 metadata.
    let segment = Segment {
        travel: segment.travel || segment.identity.style_token <= 0.,
        ..segment
    };
    if segment.travel && (snapshot.mode == PlaybackMode::Artwork || !snapshot.trajectory_visible) {
        return None;
    }
    if snapshot.mode != PlaybackMode::Path || snapshot.full_path_visible {
        return Some(segment);
    }
    if segment.start_distance >= snapshot.distance_mm {
        return None;
    }
    if segment.end_distance <= snapshot.distance_mm {
        return Some(segment);
    }
    let span = segment.end_distance - segment.start_distance;
    if span <= 0. {
        return None;
    }
    let fraction = ((snapshot.distance_mm - segment.start_distance) / span) as f32;
    Some(Segment {
        to: (
            segment.from.0 + (segment.to.0 - segment.from.0) * fraction,
            segment.from.1 + (segment.to.1 - segment.from.1) * fraction,
        ),
        source_to: (
            segment.source_from.0 + (segment.source_to.0 - segment.source_from.0) * fraction as f64,
            segment.source_from.1 + (segment.source_to.1 - segment.source_from.1) * fraction as f64,
        ),
        end_distance: snapshot.distance_mm,
        clipped: true,
        ..segment
    })
}

/// The submitted artwork cut at a running job's modelled progress: its stroke
/// runs are the laser-on toolpath already processed, its position the head.
pub fn processed_snapshot(snapshot: &PlaybackSnapshot, progress: &JobProgress) -> PlaybackSnapshot {
    PlaybackSnapshot {
        mode: PlaybackMode::Path,
        full_path_visible: false,
        trajectory_visible: false,
        distance_mm: progress.done_path_length_mm,
        position: Some(progress.position),
        ..snapshot.clone()
    }
}

/// Keep the authoritative segment order. A hidden segment explicitly ends its run,
/// even if two subsequently visible endpoints project to the same screen pixel.
pub fn stroke_runs(segments: &[Segment], snapshot: &PlaybackSnapshot) -> Vec<StrokeRun> {
    let mut runs = Vec::new();
    let mut current: Option<OpenStrokeRun> = None;
    let flush = |current: &mut Option<OpenStrokeRun>, runs: &mut Vec<StrokeRun>| {
        if let Some(mut open) = current.take() {
            open.run.closed = !open.clipped && open.first_source == open.last_source;
            runs.push(open.run);
        }
    };
    for raw in segments {
        let Some(edge) = visible_segment(*raw, snapshot) else {
            flush(&mut current, &mut runs);
            continue;
        };
        if current.as_ref().is_some_and(|open| {
            open.identity != edge.identity
                || open.run.travel != edge.travel
                || open.last_source != edge.source_from
                || open.run.points.last() != Some(&edge.from)
        }) {
            flush(&mut current, &mut runs);
        }
        if let Some(open) = current.as_mut() {
            open.run.points.push(edge.to);
            open.last_source = edge.source_to;
            open.clipped |= edge.clipped;
        } else {
            current = Some(OpenStrokeRun {
                identity: edge.identity,
                run: StrokeRun {
                    travel: edge.travel,
                    points: vec![edge.from, edge.to],
                    closed: false,
                },
                first_source: edge.source_from,
                last_source: edge.source_to,
                clipped: edge.clipped,
            });
        }
    }
    flush(&mut current, &mut runs);
    runs
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{PathBuilder, point, px};
    use lasercraft::{
        job::{MaterialCategory, PlanarJobContext, PlanarSetupProfile},
        score::PlanarTranslation,
        session::CommandRequest,
    };
    use serde_json::json;

    #[test]
    fn preview_camera_preserves_endpoints_and_resets_only_for_new_binding() {
        let mut camera = PreviewCamera::default();
        assert!(camera.bind(Some("document:1:preview-a".into())));
        let vertices = [(8., 8.), (92., 8.), (92., 92.), (8., 92.), (8., 8.)];
        for point in vertices {
            assert_eq!(camera.project(point, 100., 100.), point);
        }
        camera.zoom(100);
        let projected = vertices.map(|point| camera.project(point, 100., 100.));
        assert_eq!(
            projected,
            [
                (-34., -34.),
                (134., -34.),
                (134., 134.),
                (-34., 134.),
                (-34., -34.)
            ]
        );
        // The view's overflow mask clips pixels; endpoints remain unmodified outside it.
        assert_eq!(vertices[0], vertices[4]);
        assert_eq!(projected[0], projected[4]);
        assert_eq!(camera.project((50., 50.), 100., 100.), (50., 50.));
        assert!(!camera.bind(Some("document:1:preview-a".into())));
        assert_eq!(camera.percent, 200);
        camera.fit();
        assert_eq!(camera.project((8., 92.), 100., 100.), (8., 92.));
        for _ in 0..30 {
            camera.zoom(-25);
        }
        assert_eq!(camera.percent, 25);
        for _ in 0..30 {
            camera.zoom(25);
        }
        assert_eq!(camera.percent, 400);
        assert!(camera.bind(Some("document:1:preview-b".into())));
        assert_eq!(camera.percent, 100);
    }
    fn identity(contour_index: u32) -> RunIdentity {
        RunIdentity {
            object_id: Some(1),
            pass_index: Some(0),
            contour_index: Some(contour_index),
            row_index: None,
            raster_phase: None,
            style_token: 10.,
        }
    }

    fn edge(from: (f32, f32), to: (f32, f32), contour_index: u32) -> Segment {
        Segment {
            from,
            to,
            source_from: (from.0 as f64, from.1 as f64),
            source_to: (to.0 as f64, to.1 as f64),
            travel: false,
            start_distance: 0.,
            end_distance: 1.,
            identity: identity(contour_index),
            clipped: false,
        }
    }

    fn snapshot() -> PlaybackSnapshot {
        playback_view().snapshot
    }
    fn playback_view() -> LocalPlaybackView {
        let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        handle.add_rectangle(10., 20., 30., 40.).unwrap();
        let metadata = handle.metadata();
        let context = PlanarJobContext {
            profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
            material_category: MaterialCategory::Wood,
            translation: PlanarTranslation::document_coordinates(),
            manual_distance_mm: Some(10.),
        };
        let reply = handle.request(CommandRequest {
            command: lasercraft::command::Command::parse(
                "begin_prepared_preview",
                json!({"context": context}),
            )
            .unwrap(),
            expected_document_id: Some(metadata.document_id),
            expected_revision: Some(metadata.revision),
            discard_document_id: None,
        });
        assert!(reply.ok);
        handle.prepared_preview_data().unwrap()
    }

    #[test]
    fn hidden_travel_fits_powered_domain_and_visible_travel_fits_full_motion() {
        use lasercraft::playback::{PlaybackPosition, PlaybackVertex};
        let vertex = |x, y, travel, power, distance| PlaybackVertex {
            position: PlaybackPosition { x, y, z: 0. },
            line_number: 0,
            travel,
            style_token: power,
            object_id: Some(1),
            pass_index: Some(0),
            contour_index: None,
            row_index: Some(0),
            raster_phase: None,
            cumulative_distance: distance,
        };
        let vertices = vec![
            vertex(0., 0., true, 0., 0.),
            vertex(10., 20., true, 0., 20.),
            vertex(20., 20., false, 40., 30.),
            vertex(20., 25., false, 40., 35.),
            vertex(1000., 1000., false, 0., 1000.),
        ];
        let original = vertices.clone();
        let mut state = snapshot();
        state.mode = PlaybackMode::Artwork;
        let fitted = Projection::fit(&vertices, &state, 116., 116.);
        let near = |a: (f32, f32), b: (f32, f32)| {
            assert!((a.0 - b.0).abs() < 0.0001 && (a.1 - b.1).abs() < 0.0001);
        };
        near(fitted.project(10., 20.), (5.8, 31.9));
        near(fitted.project(20., 25.), (110.2, 84.1));
        near(fitted.project(15., 20.), (58., 31.9)); // Same powered-edge projection.
        state.mode = PlaybackMode::Path;
        state.trajectory_visible = false;
        state.full_path_visible = false;
        state.distance_mm = 25.;
        let before = serde_json::to_value(&state).unwrap();
        let partial = Projection::fit(&vertices, &state, 116., 116.);
        // Hidden travel and zero-power work must not shrink or offset artwork.
        near(partial.project(10., 20.), (116. / 6., 116. / 3.));
        near(partial.project(20., 25.), (116. * 5. / 6., 116. * 2. / 3.));
        let cursor = partial.project(15., 20.);
        let from = partial.project(10., 20.);
        let to = partial.project(20., 20.);
        near(cursor, ((from.0 + to.0) / 2., from.1));
        assert_eq!(serde_json::to_value(&state).unwrap(), before);
        for visible in [true, false] {
            state.trajectory_visible = visible;
            let reference = Projection::fit(&vertices, &state, 116., 116.);
            if visible {
                near(reference.project(0., 0.), (116. / 6., 116. / 6.));
                near(
                    reference.project(1000., 1000.),
                    (116. * 5. / 6., 116. * 5. / 6.),
                );
            }
            for distance in [0., 25., 34., 1000.] {
                state.distance_mm = distance;
                let fitted = Projection::fit(&vertices, &state, 116., 116.);
                for vertex in &vertices {
                    assert_eq!(
                        fitted.project(vertex.position.x, vertex.position.y),
                        reference.project(vertex.position.x, vertex.position.y)
                    );
                }
                assert_eq!(fitted.project(15., 20.), reference.project(15., 20.));
            }
        }
        assert_eq!(vertices, original);
    }

    #[test]
    fn artwork_cap_preserves_aspect_and_centers_submillimetre_and_zero_axis_extents() {
        use lasercraft::playback::{PlaybackPosition, PlaybackVertex};
        let vertex = |x, y, travel| PlaybackVertex {
            position: PlaybackPosition { x, y, z: 0. },
            line_number: 0,
            travel,
            style_token: 40.,
            object_id: Some(1),
            pass_index: Some(0),
            contour_index: None,
            row_index: None,
            raster_phase: None,
            cumulative_distance: 0.,
        };
        let mut state = snapshot();
        state.mode = PlaybackMode::Artwork;
        for (to, expected_min, expected_max) in [
            ((20., 10.), (50., 110.), (950., 560.)),
            ((10., 20.), (349.25, 33.5), (650.75, 636.5)),
            ((0.4, 0.2), (50., 110.), (950., 560.)),
            ((0., 20.), (500., 33.5), (500., 636.5)),
            ((20., 0.), (50., 335.), (950., 335.)),
            ((0., 0.), (500., 335.), (500., 335.)),
        ] {
            let vertices = [vertex(0., 0., true), vertex(to.0, to.1, false)];
            let projection = Projection::fit(&vertices, &state, 1000., 670.);
            for (actual, expected) in [
                (projection.project(0., 0.), expected_min),
                (projection.project(to.0, to.1), expected_max),
            ] {
                assert!(
                    (actual.0 - expected.0).abs() < 0.001 && (actual.1 - expected.1).abs() < 0.001,
                    "extent={to:?} actual={actual:?} expected={expected:?}"
                );
            }
        }
    }

    #[test]
    fn path_padding_fits_wide_tall_submillimetre_and_zero_axis_extents() {
        use lasercraft::playback::{PlaybackPosition, PlaybackVertex};
        let vertex = |x, y| PlaybackVertex {
            position: PlaybackPosition { x, y, z: 0. },
            line_number: 0,
            travel: true,
            style_token: 0.,
            object_id: None,
            pass_index: None,
            contour_index: None,
            row_index: None,
            raster_phase: None,
            cumulative_distance: 0.,
        };
        let mut state = snapshot();
        state.mode = PlaybackMode::Path;
        state.trajectory_visible = true;
        // Hand-computed positive extents occupy exactly 2/3 on the limiting axis.
        // Offset origins ensure centering is based on bounds rather than origin.
        for (size, to, expected_min, expected_max) in [
            ((900., 600.), (20., 10.), (150., 150.), (750., 450.)),
            ((900., 600.), (10., 20.), (350., 100.), (550., 500.)),
            ((900., 600.), (0.4, 0.2), (150., 150.), (750., 450.)),
            ((900., 600.), (0., 20.), (450., 100.), (450., 500.)),
            ((900., 600.), (20., 0.), (150., 300.), (750., 300.)),
            ((600., 900.), (20., 10.), (100., 350.), (500., 550.)),
            ((1200., 600.), (20., 10.), (200., 100.), (1000., 500.)),
            ((900., 600.), (0., 0.), (450., 300.), (450., 300.)),
        ] {
            let vertices = [vertex(17., 29.), vertex(17. + to.0, 29. + to.1)];
            let p = Projection::fit(&vertices, &state, size.0, size.1);
            for (actual, expected) in [
                (p.project(17., 29.), expected_min),
                (p.project(17. + to.0, 29. + to.1), expected_max),
            ] {
                assert!(
                    (actual.0 - expected.0).abs() < 0.001 && (actual.1 - expected.1).abs() < 0.001,
                    "viewport={size:?} extent={to:?} actual={actual:?} expected={expected:?}"
                );
            }
        }
        // Empty and point views use our independent finite centered fallback.
        assert_eq!(
            Projection::fit(&[], &state, 900., 600.).project(0., 0.),
            (450., 300.)
        );
        assert_eq!(
            Projection::fit(&[vertex(17., 29.)], &state, 900., 600.).project(17., 29.),
            (450., 300.)
        );
    }

    #[test]
    fn path_projection_preserves_shared_view_and_segment_source_data() {
        let mut view = playback_view();
        view.snapshot.mode = PlaybackMode::Path;
        view.snapshot.trajectory_visible = true;
        let vertices = view.timeline.vertices.clone();
        let document = serde_json::to_value(&*view.source).unwrap();
        let snapshot = serde_json::to_value(&view.snapshot).unwrap();
        let shown = PreparedGeometry::new(&view, 900., 600.);
        assert_eq!(serde_json::to_value(&view.snapshot).unwrap(), snapshot);
        view.snapshot.trajectory_visible = false;
        let hidden_snapshot = serde_json::to_value(&view.snapshot).unwrap();
        let hidden = PreparedGeometry::new(&view, 900., 600.);
        assert_eq!(
            serde_json::to_value(&view.snapshot).unwrap(),
            hidden_snapshot
        );
        assert_eq!(view.timeline.vertices, vertices);
        assert_eq!(serde_json::to_value(&*view.source).unwrap(), document);
        assert_eq!(shown.segments.len(), hidden.segments.len());
        for ((shown, hidden), pair) in shown
            .segments
            .iter()
            .zip(&hidden.segments)
            .zip(vertices.windows(2))
        {
            assert_eq!(shown.source_from, hidden.source_from);
            assert_eq!(shown.source_to, hidden.source_to);
            assert_eq!(hidden.source_from, (pair[0].position.x, pair[0].position.y));
            assert_eq!(hidden.source_to, (pair[1].position.x, pair[1].position.y));
            assert_eq!(
                (hidden.start_distance, hidden.end_distance),
                (pair[0].cumulative_distance, pair[1].cumulative_distance)
            );
            assert_eq!(hidden.travel, pair[1].travel);
            assert_eq!(hidden.identity.style_token, pair[1].style_token);
        }
    }

    #[test]
    fn mode_change_restores_fit_but_trajectory_and_playback_preserve_zoom() {
        let mut camera = PreviewCamera::default();
        camera.observe_visibility(PlaybackMode::Artwork, true);
        camera.zoom(75);
        camera.observe_visibility(PlaybackMode::Artwork, true);
        assert_eq!(camera.percent, 175);
        camera.observe_visibility(PlaybackMode::Path, true);
        assert_eq!(camera.percent, 100);
        camera.zoom(75);
        let projected = camera.project((25., 40.), 116., 116.);
        camera.observe_visibility(PlaybackMode::Path, false);
        assert_eq!(camera.percent, 175);
        assert_eq!(camera.project((25., 40.), 116., 116.), projected);
        camera.observe_visibility(PlaybackMode::Path, true);
        assert_eq!(camera.percent, 175);
        camera.fit();
        assert_eq!(camera.percent, 100);
        camera.zoom(75);
        camera.observe_visibility(PlaybackMode::Artwork, false);
        assert_eq!(camera.percent, 100);
    }

    #[test]
    fn powered_and_travel_active_edges_stop_at_hand_computed_midpoints() {
        let mut state = snapshot();
        state.mode = PlaybackMode::Path;
        state.full_path_visible = false;
        state.trajectory_visible = true;
        state.distance_mm = 5.;
        let powered = Segment {
            from: (2., 4.),
            to: (12., 4.),
            source_from: (2., 4.),
            source_to: (12., 4.),
            travel: false,
            start_distance: 0.,
            end_distance: 10.,
            identity: identity(0),
            clipped: false,
        };
        let travel = Segment {
            from: (2., 4.),
            to: (2., 14.),
            source_from: (2., 4.),
            source_to: (2., 14.),
            travel: true,
            start_distance: 0.,
            end_distance: 10.,
            identity: identity(0),
            clipped: false,
        };
        assert_eq!(visible_segment(powered, &state).unwrap().to, (7., 4.));
        assert_eq!(visible_segment(travel, &state).unwrap().to, (2., 9.));
        state.trajectory_visible = false;
        assert!(visible_segment(travel, &state).is_none());
        state.mode = PlaybackMode::Artwork;
        assert_eq!(visible_segment(powered, &state).unwrap().to, (12., 4.));
        assert!(visible_segment(travel, &state).is_none());
    }

    #[test]
    fn laser_off_scan_moves_follow_travel_visibility_and_the_playback_cursor() {
        let mut state = snapshot();
        let mut off = edge((10., 0.), (20., 0.), 0);
        off.identity.style_token = 0.;
        off.start_distance = 10.;
        off.end_distance = 20.;
        let mut travel = off;
        travel.travel = true;
        let powered = edge((0., 0.), (10., 0.), 0);
        for mode in [PlaybackMode::Artwork, PlaybackMode::Path] {
            state.mode = mode;
            state.full_path_visible = true;
            for show_travel in [false, true] {
                state.trajectory_visible = show_travel;
                assert_eq!(
                    visible_segment(off, &state).is_some(),
                    mode == PlaybackMode::Path && show_travel
                );
                assert!(visible_segment(powered, &state).is_some());
                assert_eq!(
                    visible_segment(travel, &state).is_some(),
                    mode == PlaybackMode::Path && show_travel
                );
            }
        }
        state.mode = PlaybackMode::Path;
        state.full_path_visible = false;
        state.trajectory_visible = true;
        state.distance_mm = 15.;
        // Both G0 and G1 S0 stop exactly at the same interpolated head position.
        let shown = visible_segment(off, &state).unwrap();
        assert!(shown.travel);
        assert_eq!(shown.to, (15., 0.));
        assert_eq!(visible_segment(travel, &state).unwrap().to, (15., 0.));
        assert_eq!((off.start_distance, off.end_distance), (10., 20.));
        state.full_path_visible = true;
        let after = edge((20., 0.), (30., 0.), 0);
        let shown_runs = stroke_runs(&[powered, off, after], &state);
        assert_eq!(shown_runs.len(), 3);
        assert!(shown_runs[1].travel);
        assert_eq!(shown_runs[1].points, [(10., 0.), (20., 0.)]);
        state.trajectory_visible = false;
        let runs = stroke_runs(&[powered, off, after], &state);
        assert_eq!(runs.len(), 2);
        assert_eq!(runs[0].points, [(0., 0.), (10., 0.)]);
        assert_eq!(runs[1].points, [(20., 0.), (30., 0.)]);
    }

    #[test]
    fn mixed_job_head_matches_visible_route_during_rapid_overscan_and_burning() {
        let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        let send = |action: &str, arguments| {
            let metadata = handle.metadata();
            let reply = handle.request(CommandRequest {
                command: lasercraft::command::Command::parse(action, arguments).unwrap(),
                expected_document_id: Some(metadata.document_id),
                expected_revision: Some(metadata.revision),
                discard_document_id: None,
            });
            assert!(reply.ok, "{:?}", reply.error);
        };
        send(
            "open_project",
            json!({"path":concat!(env!("CARGO_MANIFEST_DIR"),"/tests/fixtures/objects-panel/mixed.lcraft")}),
        );
        send(
            "begin_prepared_preview",
            json!({"context":PlanarJobContext {
                profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
                material_category: MaterialCategory::Wood,
                translation: PlanarTranslation::document_coordinates(), manual_distance_mm: Some(23.),
            }}),
        );
        let control = |command| {
            let view = handle.prepared_preview_data().unwrap();
            send(
                "control_prepared_preview",
                json!({"expected_generation":view.snapshot.generation,"expected_control_revision":view.snapshot.control_revision,"command":command}),
            );
        };
        control(json!({"kind":"show_path"}));
        control(json!({"kind":"set_trajectory","visible":true}));
        for kind in ["rapid", "overscan", "burn"] {
            let view = handle.prepared_preview_data().unwrap();
            let (index, pair) = view
                .timeline
                .vertices
                .windows(2)
                .enumerate()
                .find(|(_, p)| {
                    p[1].cumulative_distance > p[0].cumulative_distance
                        && match kind {
                            "rapid" => p[1].travel,
                            "overscan" => !p[1].travel && p[1].style_token <= 0.,
                            _ => !p[1].travel && p[1].style_token > 0.,
                        }
                })
                .expect("fixture motion type");
            let distance = (pair[0].cumulative_distance + pair[1].cumulative_distance) / 2.;
            control(json!({"kind":"seek","distance_mm":distance}));
            let view = handle.prepared_preview_data().unwrap();
            let geometry = PreparedGeometry::new(&view, 900., 600.);
            let edge = visible_segment(geometry.segments[index], &view.snapshot)
                .expect("head route visible");
            let head = view.snapshot.position.unwrap();
            let projected = geometry.projection.project(head.x, head.y);
            assert!(
                (projected.0 - edge.to.0).abs() < 0.001 && (projected.1 - edge.to.1).abs() < 0.001,
                "{kind}"
            );
            assert_eq!(preview_laser_on(&view), kind == "burn");
            assert_eq!(edge.travel, kind != "burn");
        }
    }

    #[test]
    fn dense_closed_contour_survives_real_gpui_tessellation() {
        let state = snapshot();
        let points = (0..=1000)
            .map(|index| {
                let angle = (index % 1000) as f32 * std::f32::consts::TAU / 1000.;
                (20. + 5. * angle.cos(), 20. + 5. * angle.sin())
            })
            .collect::<Vec<_>>();
        let segments = points
            .windows(2)
            .map(|pair| edge(pair[0], pair[1], 3))
            .collect::<Vec<_>>();
        let mut old = PathBuilder::stroke(px(1.));
        for segment in &segments {
            old.move_to(point(px(segment.from.0), px(segment.from.1)));
            old.line_to(point(px(segment.to.0), px(segment.to.1)));
        }
        // PROTOTYPE (#135): gpui 0.3 paths have no vertices to inspect.
        let _ = old.build();
        let runs = stroke_runs(&segments, &state);
        assert_eq!(runs.len(), 1);
        assert!(runs[0].closed);
        let mut corrected = PathBuilder::stroke(px(1.));
        corrected.move_to(point(px(points[0].0), px(points[0].1)));
        for next in &runs[0].points[1..] {
            corrected.line_to(point(px(next.0), px(next.1)));
        }
        corrected.close();
        assert!(corrected.build().is_ok());
    }

    #[test]
    fn contour_identity_hidden_travel_and_partial_path_never_bridge() {
        let mut state = snapshot();
        let mut segments = vec![
            edge((0., 0.), (1., 0.), 3),
            edge((1., 0.), (0., 0.), 3),
            edge((0., 0.), (1., 0.), 4),
        ];
        assert_eq!(stroke_runs(&segments, &state).len(), 2);
        assert!(stroke_runs(&segments, &state)[0].closed);
        let mut hidden_travel = edge((1., 0.), (1., 1.), 4);
        hidden_travel.travel = true;
        segments.push(hidden_travel);
        segments.push(edge((1., 1.), (2., 1.), 4));
        assert_eq!(stroke_runs(&segments, &state).len(), 3);
        state.mode = PlaybackMode::Path;
        state.trajectory_visible = true;
        let ordered = stroke_runs(&segments, &state);
        assert_eq!(
            ordered.iter().map(|r| r.travel).collect::<Vec<_>>(),
            [false, false, true, false]
        );
        state.full_path_visible = false;
        state.distance_mm = 0.5;
        let clipped = stroke_runs(&[edge((0., 0.), (1., 0.), 3)], &state);
        assert_eq!(clipped.len(), 1);
        assert_eq!(clipped[0].points, [(0., 0.), (0.5, 0.)]);
        assert!(!clipped[0].closed);
    }

    #[test]
    fn projected_coincidence_cannot_join_or_close_distinct_source_points() {
        let state = snapshot();
        let first = edge((0., 0.), (1., 0.), 3);
        let mut second = edge((1., 0.), (2., 0.), 3);
        second.source_from = (1.000_001, 0.);
        assert_eq!(stroke_runs(&[first, second], &state).len(), 2);

        let mut projected_closed = edge((0., 0.), (0., 0.), 3);
        projected_closed.source_to = (0.000_001, 0.);
        let runs = stroke_runs(&[projected_closed], &state);
        assert_eq!(runs.len(), 1);
        assert!(!runs[0].closed);
    }
}
