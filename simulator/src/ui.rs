//! Native, out-of-band operator window for the independent simulator.
use crate::trace::{RenderSegment, TRACE_SIZE, TraceRaster, trace_gray};
use gpui_kit::base::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const INK: u32 = 0x243746;
const MUTED: u32 = 0x657987;
const RED: u32 = 0xff3b45;
const MAX_LOGS: usize = 400;
/// Two caption lines, enough for the longest preview message.
const PREVIEW_CAPTION_HEIGHT: f32 = 28.;

fn coarse_idle_clock(state: &Value, manual_clock: bool) -> bool {
    !manual_clock
        && matches!(
            state["status"].as_str(),
            Some("IDLE" | "WORK_FINISHED" | "WORK_STOPED")
        )
        && state["marking"].is_null()
        && state["automatic_distance"].is_null()
}

/// Keep the runtime snapshot exact outside presentation. An idle realtime clock
/// is shown in whole seconds; movement, controls and active progress stay live.
fn display_snapshot(mut state: Value, manual_clock: bool) -> Value {
    if coarse_idle_clock(&state, manual_clock)
        && let Some(clock) = state["clock_ms"].as_f64().filter(|v| v.is_finite())
    {
        state["clock_ms"] = json!((clock / 1000.0).floor() * 1000.0);
    }
    state
}

fn information_refresh_due(last: Option<Instant>, now: Instant) -> bool {
    last.is_none_or(|last| now.saturating_duration_since(last) >= Duration::from_secs(1))
}

/// Between diagnostic batches only the already-idle realtime clock is held.
/// Machine changes and transitions into or out of active/manual states stay live.
fn polled_display_snapshot(
    state: Value,
    previous: Option<&Value>,
    manual_clock: bool,
    refresh_information: bool,
) -> Value {
    let mut shown = display_snapshot(state, manual_clock);
    if !refresh_information
        && coarse_idle_clock(&shown, manual_clock)
        && let Some(previous) =
            previous.filter(|previous| coarse_idle_clock(previous, manual_clock))
    {
        shown["clock_ms"] = previous["clock_ms"].clone();
    }
    shown
}

/// Job controls for one machine status. Both rows are always laid out, with
/// unavailable controls disabled, so the panel never moves while a job runs.
#[derive(Debug, PartialEq)]
struct JobControls {
    /// The silver front-panel button, which starts, stops or resumes like the
    /// device button: (action, hint).
    silver: (&'static str, &'static str),
    /// The pause or resume control beside Stop job.
    pause: &'static str,
}

fn job_controls(raw_status: &str) -> JobControls {
    let silver = match raw_status {
        "WORK_STARTED" => ("stop", "Stop motion on the simulated machine"),
        "WORK_PAUSED" => (
            "resume",
            "Simulate pressing the machine button to resume the paused job",
        ),
        _ => (
            "start",
            "Simulate pressing the machine Start button after sending a frame or job",
        ),
    };
    let pause = if raw_status == "WORK_PAUSED" {
        "resume"
    } else {
        "pause"
    };
    JobControls { silver, pause }
}

/// One fixed-height line above the controls. It always has text, so a job
/// starting or finishing does not push the controls down.
fn preview_caption(
    available: bool,
    frame: bool,
    progress_percent: f64,
    unavailable_reason: Option<&str>,
) -> String {
    if available {
        format!(
            "{} · {progress_percent:.0}%",
            if frame {
                "Zero-power frame outline"
            } else {
                "Modelled laser trace · power + speed shading"
            }
        )
    } else if let Some(reason) = unavailable_reason {
        if reason.ends_with(crate::toolpath::OUTSIDE_BED) {
            format!("Preview unavailable: {reason}. Start stops this job.")
        } else {
            format!("Preview unavailable: {reason}. Fallback 10 s lifecycle.")
        }
    } else {
        "No job preview".to_owned()
    }
}

struct ButtonHint(&'static str);
impl Render for ButtonHint {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(9.))
            .py(px(6.))
            .rounded(px(5.))
            .bg(rgb(INK))
            .text_color(rgb(0xffffff))
            .text_size(px(12.))
            .child(self.0)
    }
}

fn render_segments(playback: &Value) -> Arc<Vec<RenderSegment>> {
    let frame = playback["kind"] == "frame";
    Arc::new(
        playback["segments"]
            .as_array()
            .map(|segments| {
                segments
                    .iter()
                    .filter_map(|segment| {
                        if if frame {
                            segment["rapid"] != false
                        } else {
                            segment["laser"] != true
                        } {
                            return None;
                        }
                        Some((
                            (segment["from"][0].as_f64()?, segment["from"][1].as_f64()?),
                            (segment["to"][0].as_f64()?, segment["to"][1].as_f64()?),
                            segment["start_ms"].as_f64()?,
                            segment["end_ms"].as_f64()?,
                            trace_gray(segment["power"].as_f64()?, segment["speed_mm_s"].as_f64()?),
                            frame,
                        ))
                    })
                    .collect()
            })
            .unwrap_or_default(),
    )
}

#[derive(Clone)]
struct LogEntry {
    seq: u64,
    time: String,
    direction: String,
    channel: String,
    summary: String,
    detail: String,
}

/// UI request admission only; the independent operator retains command semantics.
#[derive(Default)]
struct OperatorRequests {
    generation: u64,
    busy: bool,
    stop_pending: Option<u64>,
    ordinary_pending: Option<u64>,
}
impl OperatorRequests {
    fn begin(&mut self, stop: bool) -> Option<u64> {
        if (stop && self.stop_pending.is_some()) || (!stop && self.busy) {
            return None;
        }
        self.generation = self.generation.wrapping_add(1);
        self.busy = true;
        if stop {
            self.stop_pending = Some(self.generation);
        } else {
            self.ordinary_pending = Some(self.generation);
        }
        Some(self.generation)
    }

    fn complete(&mut self, generation: u64) -> bool {
        // A matching Stop releases its admission token even if its UI reply is stale.
        if self.stop_pending == Some(generation) {
            self.stop_pending = None;
        }
        if self.ordinary_pending == Some(generation) {
            self.ordinary_pending = None;
        }
        self.busy = self.stop_pending.is_some() || self.ordinary_pending.is_some();
        self.generation == generation
    }
}

#[derive(Default)]
struct PreviewPublication {
    closed: bool,
    installed_id: Option<u64>,
    segments: Arc<Vec<RenderSegment>>,
}
impl PreviewPublication {
    fn revoke(&mut self) {
        self.closed = true;
    }
    fn complete(
        &mut self,
        id: u64,
        state: Option<&Value>,
        result: Result<Arc<Vec<RenderSegment>>, String>,
    ) -> (&'static str, bool, Option<String>) {
        let successful = result.is_ok();
        let current = !self.closed
            && state
                .is_some_and(|s| s["playback"]["available"] == true && s["playback"]["id"] == id);
        if !current {
            return ("refused", successful, None);
        }
        match result {
            Ok(segments) => {
                self.segments = segments;
                self.installed_id = Some(id);
                ("installed", true, None)
            }
            Err(error) => ("error", false, Some(error)),
        }
    }
}

type TraceOutput = (TraceRaster, Arc<RenderImage>);

struct OperatorUi {
    port: u16,
    output: PathBuf,
    shutdown: Arc<AtomicBool>,
    state: Option<Value>,
    preview_receipts: Option<Arc<crate::ui_preview_receipts::Receipts>>,
    preview_fetch: Option<u64>,
    preview_task: Option<Task<()>>,
    preview_output: Option<Arc<crate::preview_work::ClientOutput<Arc<Vec<RenderSegment>>>>>,
    ui_runtime: tokio::runtime::Handle,
    request_outputs: Vec<(u64, Arc<crate::preview_work::ClientOutput<Value>>)>,
    poll_output: Option<Arc<crate::preview_work::ClientOutput<crate::operator_work::Poll>>>,
    preview_publication: PreviewPublication,
    trace: Option<TraceRaster>,
    trace_output: Option<Arc<crate::preview_work::ClientOutput<TraceOutput>>>,
    trace_target: Option<(u64, f64)>,
    trace_rendered: Option<(u64, f64)>,
    trace_image: Option<Arc<RenderImage>>,
    connected: bool,
    requests: OperatorRequests,
    polling: bool,
    poll_timer_started: bool,
    led_epoch: Instant,
    last_polled_led: bool,
    manual_clock: bool,
    feedback: String,
    error: bool,
    connection_error: bool,
    fields: Option<[Entity<InputState>; 3]>,
    field_subscriptions: Vec<Subscription>,
    field_dirty: [bool; 3],
    field_disabled: [bool; 3],
    expected_field_values: [Option<String>; 3],
    bed_bounds: Arc<Mutex<Option<Bounds<Pixels>>>>,
    bed_focus: FocusHandle,
    root_focus: FocusHandle,
    dragging: bool,
    queued_move: Option<(f64, f64)>,
    last_move: Instant,
    logs: Vec<LogEntry>,
    log_cursor: u64,
    information_polled: Option<Instant>,
    log_dropped: u64,
    status_suppressed: u64,
    status_displayed: u64,
    view_dropped: u64,
    log_follow: bool,
    expanded_log: Option<u64>,
    log_list: ListState,
}

impl OperatorUi {
    fn new(
        port: u16,
        output: PathBuf,
        shutdown: Arc<AtomicBool>,
        manual_clock: bool,
        ui_runtime: tokio::runtime::Handle,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            port,
            output,
            shutdown,
            state: None,
            preview_receipts: None,
            preview_fetch: None,
            preview_task: None,
            preview_output: None,
            ui_runtime,
            request_outputs: Vec::new(),
            poll_output: None,
            preview_publication: PreviewPublication::default(),
            trace: Some(TraceRaster::new()),
            trace_output: None,
            trace_target: None,
            trace_rendered: None,
            trace_image: None,
            connected: false,
            requests: OperatorRequests::default(),
            polling: false,
            poll_timer_started: false,
            led_epoch: Instant::now(),
            last_polled_led: true,
            manual_clock,
            feedback: "Connecting to the simulator…".into(),
            error: false,
            connection_error: false,
            fields: None,
            field_subscriptions: Vec::new(),
            field_dirty: [false; 3],
            field_disabled: [false; 3],
            expected_field_values: [None, None, None],
            bed_bounds: Arc::new(Mutex::new(None)),
            bed_focus: cx.focus_handle(),
            root_focus: cx.focus_handle(),
            dragging: false,
            queued_move: None,
            last_move: Instant::now() - Duration::from_secs(1),
            logs: Vec::new(),
            log_cursor: 0,
            information_polled: None,
            log_dropped: 0,
            status_suppressed: 0,
            status_displayed: 0,
            view_dropped: 0,
            log_follow: true,
            expanded_log: None,
            log_list: ListState::new(0, ListAlignment::Top, px(100.)),
        }
    }

    fn clear_trace_image(&mut self, window: &mut Window) {
        if let Some(image) = self.trace_image.take() {
            let _ = window.drop_image(image);
        }
    }

    fn install_state(&mut self, state: Value, window: &mut Window) {
        let state = display_snapshot(state, self.manual_clock);
        let playback = &state["playback"];
        if playback["available"] != true
            || playback["id"].as_u64() != self.preview_publication.installed_id
        {
            self.preview_publication.installed_id = None;
            self.preview_publication.segments = Arc::new(Vec::new());
            self.trace_target = None;
            self.trace_rendered = None;
            self.clear_trace_image(window);
        }
        if self.state.as_ref().map(|s| &s["playback"]["id"]) != Some(&state["playback"]["id"])
            && let Some(receipts) = &self.preview_receipts
        {
            receipts.record(json!({"phase":"state_observed","current_id":state["playback"]["id"],"available":state["playback"]["available"]}));
        }
        self.state = Some(state);
    }

    fn update_trace(
        &mut self,
        target: Option<(u64, f64)>,
        segments: Arc<Vec<RenderSegment>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.preview_publication.closed || self.shutdown.load(Ordering::Acquire) {
            return;
        }
        // Hide stale marks immediately on a replacement/rebase or a rewind, even
        // if a raster update for the previous position is still in flight.
        if target.is_none()
            || self.trace_target.is_some_and(|previous| {
                target.is_some_and(|next| next.0 != previous.0 || next.1 < previous.1)
            })
        {
            self.clear_trace_image(window);
            self.trace_rendered = None;
        }
        self.trace_target = target;
        if target == self.trace_rendered {
            return;
        }
        let Some((id, elapsed)) = target else {
            return;
        };
        let Some(mut trace) = self.trace.take() else {
            return;
        };
        let output = crate::preview_work::ClientOutput::new();
        let task = crate::preview_work::spawn_job(&self.ui_runtime, &output, move || {
            trace.update(id, &segments, elapsed);
            let frame = trace.frame(&segments);
            // tiny-skia stores premultiplied RGBA; GPUI's RenderImage expects
            // straight BGRA, matching the app's raster image conversion.
            let mut bytes = Vec::with_capacity(frame.data().len());
            for pixel in frame.pixels() {
                let pixel = pixel.demultiply();
                bytes.extend_from_slice(&[pixel.blue(), pixel.green(), pixel.red(), pixel.alpha()]);
            }
            let pixels = image::RgbaImage::from_raw(TRACE_SIZE, TRACE_SIZE, bytes)
                .expect("fixed trace dimensions");
            let image = Arc::new(RenderImage::new(vec![image::Frame::new(pixels)]));
            Ok((trace, image))
        });
        let weak_output = Arc::downgrade(&output);
        self.trace_output = Some(output);
        cx.spawn_in(window, async move |view, cx| {
            let result = crate::operator_work::receive(task, weak_output).await;
            let _ = view.update_in(cx, |this, window, cx| {
                this.trace_output = None;
                if this.preview_publication.closed {
                    return;
                }
                let Ok((trace, image)) = result else {
                    return;
                };
                this.trace = Some(trace);
                if this
                    .trace_target
                    .is_some_and(|current| current.0 == id && current.1 >= elapsed)
                {
                    if let Some(previous) = this.trace_image.replace(image) {
                        let _ = window.drop_image(previous);
                    }
                    this.trace_rendered = Some((id, elapsed));
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn position(&self) -> Option<(f64, f64)> {
        let p = self.state.as_ref()?.get("position_mm")?;
        Some((p.get("X")?.as_f64()?, p.get("Y")?.as_f64()?))
    }

    fn movement_allowed(&self) -> bool {
        self.connected
            && !self.requests.busy
            && !self.automatic_distance_active()
            && self.state.as_ref().is_some_and(|s| {
                matches!(
                    s["status"].as_str(),
                    Some("IDLE" | "WORK_FINISHED" | "WORK_STOPED")
                )
            })
    }

    fn automatic_distance_active(&self) -> bool {
        self.state.as_ref().is_some_and(|s| {
            s.get("automatic_distance")
                .is_some_and(|value| !value.is_null() && value != false)
        })
    }

    fn ensure_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.fields.is_some() {
            return;
        }
        let fields = std::array::from_fn(|index| {
            let name = ["X (mm)", "Y (mm)", "Distance (mm)"][index];
            cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(name)
                    .validate(|text, _| {
                        text.len() <= 24
                            && text
                                .chars()
                                .all(|c| c.is_ascii_digit() || matches!(c, '.' | '-'))
                    })
            })
        });
        for (index, field) in fields.iter().enumerate() {
            self.field_subscriptions.push(cx.subscribe_in(
                field,
                window,
                move |this: &mut Self, input, event, _, cx| {
                    if matches!(event, InputEvent::Change) {
                        let actual = input.read(cx).value().to_string();
                        if this.expected_field_values[index].as_deref() == Some(actual.as_str()) {
                            this.expected_field_values[index] = None;
                            return;
                        }
                        this.field_dirty[index] = true;
                        cx.notify();
                    }
                },
            ));
        }
        self.fields = Some(fields);
    }

    fn sync_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(fields) = &self.fields else {
            return;
        };
        let Some(state) = &self.state else {
            return;
        };
        let values = [
            state["position_mm"]["X"].as_f64(),
            state["position_mm"]["Y"].as_f64(),
            state["distance_mm"].as_f64(),
        ];
        for (index, value) in values.into_iter().enumerate() {
            if self.field_dirty[index] {
                continue;
            }
            if let Some(value) = value {
                let shown = format!("{value:.2}");
                if fields[index].read(cx).value().as_ref() != shown {
                    self.expected_field_values[index] = Some(shown.clone());
                    fields[index].update(cx, |input, cx| input.set_value(shown, window, cx));
                }
            }
        }
    }

    fn refuse_unavailable(&mut self, action: &str, movement: bool, cx: &mut Context<Self>) -> bool {
        let reason = if !self.connected {
            Some("simulator disconnected; reconnecting")
        } else if self.requests.busy {
            Some("another operator request is pending; Stop remains available")
        } else if movement && self.automatic_distance_active() {
            Some("automatic Distance owns head movement")
        } else if movement && !self.movement_allowed() {
            Some("head movement is unavailable while a job is prepared, running or paused")
        } else {
            None
        };
        if let Some(reason) = reason {
            if movement {
                self.dragging = false;
                self.queued_move = None;
            }
            self.feedback = format!("{action} refused: {reason}.");
            self.error = true;
            cx.notify();
            return true;
        }
        false
    }

    fn request(&mut self, command: Value, window: &mut Window, cx: &mut Context<Self>) {
        if self.preview_publication.closed || self.shutdown.load(Ordering::Acquire) {
            return;
        }
        let action = command["action"].as_str().unwrap_or("Operation").to_owned();
        let stop = action == "stop";
        if stop {
            self.dragging = false;
            self.queued_move = None;
            if !self.connected {
                self.refuse_unavailable("Stop", false, cx);
                return;
            }
        } else if self.refuse_unavailable(&action, action == "move", cx) {
            return;
        }
        let Some(generation) = self.requests.begin(stop) else {
            return; // Coalesce the same pending Stop without changing its generation or feedback.
        };
        self.feedback = "Waiting for simulator…".into();
        self.error = false;
        cx.notify();
        let port = self.port;
        let output = crate::preview_work::ClientOutput::new();
        let task = crate::operator_work::command(
            &self.ui_runtime,
            self.shutdown.clone(),
            port,
            command,
            &output,
        );
        let weak_output = Arc::downgrade(&output);
        self.request_outputs.push((generation, output));
        let receipts = self.preview_receipts.clone();
        cx.spawn_in(window, async move |view, cx| {
            let reply = crate::operator_work::receive(task, weak_output).await;
            let _ = view.update_in(cx, |this, window, cx| {
                this.request_outputs.retain(|(id, _)| *id != generation);
                if this.preview_publication.closed {
                    return;
                }
                if !this.requests.complete(generation) {
                    cx.notify(); // A stale reply can still retire real work and reopen controls.
                    return;
                }
                match reply {
                    Ok(value) if value["ok"] == true => {
                        if let Some(state) = value.get("state") {
                            this.install_state(state.clone(), window);
                            this.sync_fields(window, cx);
                        }
                        if !this.error {
                            this.feedback = format!("{action}: simulator updated.");
                        }
                        this.connection_error = false;
                    }
                    Ok(value) => {
                        this.dragging = false;
                        this.queued_move = None;
                        this.feedback = format!(
                            "{action} refused: {}",
                            value["error"]
                                .as_str()
                                .unwrap_or("Operation was not accepted")
                        );
                        this.error = true;
                        this.connection_error = false;
                    }
                    Err(error) => {
                        this.connected = false;
                        this.dragging = false;
                        this.queued_move = None;
                        this.feedback =
                            format!("Connection lost: {error}. Displayed position may be stale.");
                        this.error = true;
                        this.connection_error = true;
                    }
                }
                this.flush_move(window, cx);
                cx.notify();
            });
            if let Some(receipts) = receipts {
                receipts.flush();
            }
        })
        .detach();
    }

    fn revoke_preview(&mut self) -> Option<Arc<crate::ui_preview_receipts::Receipts>> {
        if self.preview_publication.closed {
            return None;
        }
        self.preview_publication.revoke();
        self.shutdown.store(true, Ordering::Release);
        for (_, output) in self.request_outputs.drain(..) {
            output.close();
        }
        if let Some(output) = self.poll_output.take() {
            output.close();
        }
        if let Some(output) = self.trace_output.take() {
            output.close();
        }
        let sink = self.preview_receipts.clone();
        if let Some(sink) = &sink {
            sink.record(json!({"phase":"close_revoked","captured_id":self.preview_fetch,"current_id":self.state.as_ref().map(|s|s["playback"]["id"].clone()),"installed_id":self.preview_publication.installed_id,"task_retained":self.preview_task.is_some()}));
        }
        // Release any geometry independently of a passive foreground future.
        if let Some(output) = self.preview_output.take() {
            output.close();
        }
        // Cancellation is scheduled after permanent revocation. It is not IO join.
        self.preview_task.take();
        sink
    }

    fn fetch_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.preview_publication.closed {
            return;
        }
        let Some(playback) = self.state.as_ref().map(|state| &state["playback"]) else {
            return;
        };
        let Some(id) = playback["id"].as_u64() else {
            return;
        };
        if playback["available"] != true
            || self.preview_publication.installed_id == Some(id)
            || self.preview_fetch.is_some()
        {
            return;
        }
        self.preview_fetch = Some(id);
        let port = self.port;
        let output = crate::preview_work::ClientOutput::new();
        let task = crate::preview_work::spawn(
            &self.ui_runtime,
            self.shutdown.clone(),
            port,
            id,
            &output,
            |reply| render_segments(&reply["playback"]),
        );
        let weak_output = Arc::downgrade(&output);
        self.preview_output = Some(output);
        let mut receipt = self.preview_receipts.as_ref().map(|r| r.task(id));
        self.preview_task = Some(cx.spawn_in(window, async move |view, cx| {
            if let Some(r)=&receipt {r.flush();}
            let result = match task.await {
                Ok(()) => weak_output.upgrade().ok_or_else(|| "Preview publication closed".to_owned()).and_then(|output| output.take()),
                Err(error) => Err(format!("Preview IO task failed: {error}")),
            };
            let outcome = view.update_in(cx, |this, _, cx| {
                this.preview_fetch = None;
                this.preview_output = None;
                let (phase,result_ok,error) = this.preview_publication.complete(id, this.state.as_ref(), result);
                if let Some(error) = error {
                    this.feedback = format!("Toolpath drawing unavailable: {error}");
                    this.error = true;
                }
                cx.notify();
                if this.preview_receipts.is_some(){json!({"phase":phase,"result_ok":result_ok,"current_id":this.state.as_ref().map(|s|s["playback"]["id"].clone()),"installed_id":this.preview_publication.installed_id,"segments":this.preview_publication.segments.len()})}else{Value::Null}
            });
            if let Some(r)=&mut receipt {r.finish(outcome.unwrap_or_else(|_|json!({"phase":"viewgone"})));}
        }));
    }

    fn led_lit(&self) -> bool {
        let waiting = self.state.as_ref().is_some_and(|state| {
            state["marking"]["state"] == "collecting" || state["status"] == "WORK_PREPARED"
        });
        self.connected && (!waiting || self.led_epoch.elapsed().as_millis() % 1000 < 500)
    }

    fn poll(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        crate::resource_diagnostics::service_ui(|| {
            let mut storage = crate::resource_diagnostics::Storage {
                rows: self.logs.len(),
                row_capacity: self.logs.capacity(),
                list_items: Some(self.log_list.item_count()),
                ..Default::default()
            };
            for row in &self.logs {
                for text in [
                    &row.time,
                    &row.direction,
                    &row.channel,
                    &row.summary,
                    &row.detail,
                ] {
                    storage.string(text);
                }
            }
            storage
        });
        if self.preview_publication.closed
            || self.shutdown.load(Ordering::Acquire)
            || self.polling
            || self.requests.busy
        {
            return;
        }
        self.polling = true;
        let port = self.port;
        let cursor = self.log_cursor;
        // One deadline batches diagnostic logs, counters and the idle clock.
        // Machine state and controls keep their 100ms polling; exact traffic
        // stays in the observer and active/manual clock changes remain immediate.
        let now = Instant::now();
        let read_logs = information_refresh_due(self.information_polled, now);
        if read_logs {
            self.information_polled = Some(now);
        }
        let generation = self.requests.generation;
        let output = crate::preview_work::ClientOutput::new();
        let task = crate::operator_work::poll(
            &self.ui_runtime,
            self.shutdown.clone(),
            port,
            cursor,
            read_logs,
            &output,
        );
        let weak_output = Arc::downgrade(&output);
        self.poll_output = Some(output);
        let receipts = self.preview_receipts.clone();
        cx.spawn_in(window, async move |view, cx| {
            let (state, logs) = crate::operator_work::receive(task, weak_output).await.unwrap_or_else(|error| (Err(error), None));
            let _ = view.update_in(cx, |this, window, cx| {
                this.poll_output = None;
                this.polling = false;
                if this.preview_publication.closed { return; }
                let before = (this.connected, this.error, this.connection_error,
                    this.feedback.clone(), this.log_cursor, this.log_dropped,
                    this.view_dropped);
                let mut state_changed = false;
                if generation == this.requests.generation && !this.requests.busy {
                match state {
                    Ok(value) if value["ok"] == true => {
                        let restored = !this.connected || this.connection_error;
                        this.connected = true;
                        if let Some(state) = value.get("state") {
                            let state = polled_display_snapshot(
                                state.clone(), this.state.as_ref(), this.manual_clock, read_logs,
                            );
                            state_changed = this.state.as_ref() != Some(&state);
                            if state_changed {
                                this.install_state(state, window);
                            }
                            this.sync_fields(window, cx);
                            this.fetch_preview(window, cx);
                        }
                        if restored {
                            this.feedback = "Connected to the local simulator.".into();
                            this.error = false;
                            this.connection_error = false;
                        }
                    }
                    Ok(value) => {
                        this.connected = false;
                        this.feedback = format!(
                            "Simulator query refused: {}",
                            value["error"].as_str().unwrap_or("unknown error")
                        );
                        this.error = true;
                        this.connection_error = true;
                    }
                    Err(error) => {
                        this.connected = false;
                        this.feedback = format!(
                            "Disconnected: {error}. Displayed position may be stale. Reconnecting…"
                        );
                        this.error = true;
                        this.connection_error = true;
                    }
                }
                }
                if let Some(Ok(value)) = logs {
                    this.receive_logs(&value);
                }
                this.flush_move(window, cx);
                let after = (this.connected, this.error, this.connection_error,
                    this.feedback.clone(), this.log_cursor, this.log_dropped,
                    this.view_dropped);
                // Routine telemetry stays exact in the operator API and wire log.
                // Refresh the counter on the same batch as logs and idle time;
                // independent deadlines would redraw the whole window again.
                let counter_changed = read_logs && this.status_displayed != this.status_suppressed;
                if counter_changed {
                    this.status_displayed = this.status_suppressed;
                }
                let led = this.led_lit();
                if state_changed || before != after || counter_changed || led != this.last_polled_led {
                    cx.notify();
                }
                this.last_polled_led = led;
            });
            if let Some(receipts)=receipts {receipts.flush();}
        })
        .detach();
    }

    fn render_log_entry(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(entry) = self.logs.get(index) else {
            return div().into_any_element();
        };
        let expanded = self.expanded_log == Some(entry.seq);
        let arrow = if entry.direction.contains("client →") {
            "←"
        } else {
            "→"
        };
        div()
            .id(SharedString::from(format!("log-{}", entry.seq)))
            .flex()
            .flex_col()
            .child(
                div()
                    .id(SharedString::from(format!("log-summary-{}", entry.seq)))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .h(px(22.))
                    .px(px(8.))
                    .font_family("monospace")
                    .text_size(px(12.))
                    .bg(rgb(if expanded { 0xedf2f5 } else { 0xffffff }))
                    .cursor_pointer()
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_color(rgb(MUTED))
                            .child(entry.time.trim_end_matches(" UTC").to_owned()),
                    )
                    .child(div().flex_shrink_0().text_color(rgb(MUTED)).child(arrow))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .truncate()
                            .child(entry.summary.clone()),
                    )
                    .on_click(cx.listener({
                        let seq = entry.seq;
                        move |this, _, _, cx| {
                            for (index, row) in this.logs.iter().enumerate() {
                                if row.seq == seq || Some(row.seq) == this.expanded_log {
                                    this.log_list.splice(index..index + 1, 1);
                                }
                            }
                            this.expanded_log = if this.expanded_log == Some(seq) {
                                None
                            } else {
                                Some(seq)
                            };
                            cx.notify();
                        }
                    })),
            )
            .when(expanded, |el| {
                let detail = serde_json::from_str::<Value>(&entry.detail)
                    .ok()
                    .and_then(|v| serde_json::to_string_pretty(&v).ok())
                    .unwrap_or_else(|| entry.detail.clone());
                el.child(
                    div()
                        .px(px(12.))
                        .py(px(6.))
                        .font_family("monospace")
                        .text_size(px(11.))
                        .text_color(rgb(MUTED))
                        .whitespace_normal()
                        .child(format!(
                            "{} · {}\n{}",
                            entry.direction, entry.channel, detail
                        )),
                )
            })
            .into_any_element()
    }

    fn receive_logs(&mut self, reply: &Value) {
        if reply["ok"] != true {
            return;
        }
        let previous_cursor = self.log_cursor;
        let previous_count = self.logs.len();
        self.status_suppressed = reply["status_suppressed"].as_u64().unwrap_or(0);
        if let Some(entries) = reply["entries"].as_array() {
            for entry in entries {
                let Some(seq) = entry["seq"].as_u64() else {
                    continue;
                };
                if seq <= self.log_cursor {
                    continue;
                }
                self.log_cursor = seq;
                let item = LogEntry {
                    seq,
                    time: display_time(&entry["time"]),
                    direction: display_value(&entry["direction"]),
                    channel: display_value(&entry["channel"]),
                    summary: display_value(&entry["summary"]),
                    detail: display_value(&entry["detail"]),
                };
                self.logs.push(item);
            }
        }
        self.log_cursor = self.log_cursor.max(reply["cursor"].as_u64().unwrap_or(0));
        self.log_dropped = self.log_dropped.max(reply["dropped"].as_u64().unwrap_or(0));
        if self.logs.len() != previous_count {
            self.log_list.splice(
                previous_count..previous_count,
                self.logs.len() - previous_count,
            );
        }
        if self.logs.len() > MAX_LOGS {
            let count = self.logs.len() - MAX_LOGS;
            self.logs.drain(..count);
            self.log_list.splice(0..count, 0);
            if !self
                .logs
                .iter()
                .any(|entry| Some(entry.seq) == self.expanded_log)
            {
                self.expanded_log = None;
            }
            self.view_dropped += count as u64;
        }
        if self.log_follow && self.log_cursor != previous_cursor {
            self.log_list.scroll_to_end();
        }
    }

    fn submit_move(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.refuse_unavailable("Move head", true, cx) {
            return;
        }
        let Some(fields) = &self.fields else {
            return;
        };
        let values = [0, 1].map(|i| fields[i].read(cx).value().trim().parse::<f64>());
        match (values[0].as_ref(), values[1].as_ref()) {
            (Ok(x), Ok(y))
                if x.is_finite()
                    && y.is_finite()
                    && (0.0..=300.0).contains(x)
                    && (0.0..=300.0).contains(y) =>
            {
                self.field_dirty[0] = false;
                self.field_dirty[1] = false;
                self.request(
                    json!({"action":"move","units":"mm","x":x,"y":y}),
                    window,
                    cx,
                );
            }
            _ => {
                self.feedback = "X and Y must each be between 0 and 300 mm.".into();
                self.error = true;
                cx.notify();
            }
        }
    }

    fn submit_distance(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.refuse_unavailable("Set Distance", false, cx) {
            return;
        }
        let Some(fields) = &self.fields else {
            return;
        };
        let raw = fields[2].read(cx).value();
        match raw.trim().parse::<f64>() {
            Ok(value) if value.is_finite() && (0.0..=33.0).contains(&value) => {
                self.field_dirty[2] = false;
                self.request(
                    json!({"action":"distance","units":"mm","value":value}),
                    window,
                    cx,
                );
            }
            _ => {
                self.feedback = "Material Distance must be between 0 and 33 mm.".into();
                self.error = true;
                cx.notify();
            }
        }
    }

    fn point_from_pointer(&self, pointer: Point<Pixels>) -> Option<(f64, f64)> {
        let bounds = *self.bed_bounds.lock().ok()?.as_ref()?;
        let width = f32::from(bounds.size.width);
        let height = f32::from(bounds.size.height);
        if width <= 0.0 || height <= 0.0 {
            return None;
        }
        let x = (f32::from(pointer.x - bounds.origin.x) / width * 300.0).clamp(0.0, 300.0);
        let y = (f32::from(pointer.y - bounds.origin.y) / height * 300.0).clamp(0.0, 300.0);
        Some((
            (x as f64 * 100.0).round() / 100.0,
            (y as f64 * 100.0).round() / 100.0,
        ))
    }

    fn queue_pointer(
        &mut self,
        pointer: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(point) = self.point_from_pointer(pointer) {
            self.queued_move = Some(point);
            self.flush_move(window, cx);
            cx.notify();
        }
    }

    fn flush_move(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.automatic_distance_active() {
            self.queued_move = None;
            self.dragging = false;
            return;
        }
        if !self.movement_allowed() || self.last_move.elapsed() < Duration::from_millis(100) {
            return;
        }
        if let Some((x, y)) = self.queued_move.take() {
            self.last_move = Instant::now();
            self.request(
                json!({"action":"move","units":"mm","x":x,"y":y}),
                window,
                cx,
            );
        }
    }

    fn button(
        &self,
        label: &'static str,
        action: &'static str,
        primary: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let status = self
            .state
            .as_ref()
            .and_then(|s| s["status"].as_str())
            .unwrap_or("");
        let allowed = match action {
            "start" => {
                status == "WORK_PREPARED"
                    || (status == "WORK_FINISHED"
                        && self.state.as_ref().is_some_and(|s| {
                            s["playback"]["kind"] == "frame"
                                && s["playback"]["available"] == true
                                && s["transfer_phase"] == "configured"
                        }))
            }
            "mark_point" | "vendor_mark_point" => self
                .state
                .as_ref()
                .is_some_and(|s| s["marking"]["state"] == "collecting"),
            "pause" | "advance" => status == "WORK_STARTED",
            "resume" => status == "WORK_PAUSED",
            "stop" => matches!(status, "WORK_PREPARED" | "WORK_STARTED" | "WORK_PAUSED"),
            _ => false,
        };
        let enabled = self.connected && (!self.requests.busy || action == "stop") && allowed;
        let round = primary || matches!(action, "mark_point" | "vendor_mark_point");
        let caption = match action {
            "start" => "Start",
            "pause" => "Pause job",
            "resume" if primary => "Resume",
            "resume" => "Resume job",
            "stop" if primary => "Stop",
            "stop" => "Stop job",
            "advance" => "+10 s",
            "mark_point" | "vendor_mark_point" => "+",
            _ => "?",
        };
        div()
            .id(SharedString::from(format!(
                "sim-{action}{}",
                if primary { "-button" } else { "" }
            )))
            .w(px(if round {
                48.
            } else if action == "advance" {
                62.
            } else {
                88.
            }))
            .h(px(if round { 48. } else { 36. }))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(if round { 24. } else { 6. }))
            // A pressed control keeps focus while it waits, so Tab goes on.
            .focusable()
            .when(enabled, |el| el.tab_stop(true))
            .focus_visible(|style| style.border_color(rgb(0x147b8a)).border_2())
            .bg(rgb(if !enabled {
                0xe3e8eb
            } else if primary {
                0xc9ced3
            } else {
                0xffffff
            }))
            .when(primary, |el| {
                el.bg(linear_gradient(
                    135.,
                    linear_color_stop(rgb(0xf8fafb), 0.),
                    linear_color_stop(rgb(0x9da8b1), 1.),
                ))
                .font_weight(FontWeight::SEMIBOLD)
            })
            .border_1()
            .border_color(rgb(if enabled { 0xb8c8d0 } else { 0xe3e8eb }))
            .text_size(px(
                if matches!(action, "mark_point" | "vendor_mark_point") {
                    28.
                } else if round && caption.len() > 5 {
                    // "Resume" fits inside the 48 px silver button.
                    10.
                } else {
                    12.
                },
            ))
            .text_color(rgb(if !enabled {
                MUTED
            } else if action == "stop" {
                0xba343b
            } else {
                INK
            }))
            .cursor(if enabled {
                CursorStyle::PointingHand
            } else {
                CursorStyle::OperationNotAllowed
            })
            .tooltip(move |_, cx| cx.new(|_| ButtonHint(label)).into())
            .child(caption)
            .on_click(cx.listener(move |this, _, window, cx| {
                if !enabled {
                    return;
                }
                let command = if action == "advance" {
                    json!({"action":action,"ms":10000})
                } else {
                    json!({"action":action})
                };
                this.request(command, window, cx);
            }))
    }

    fn field(&self, index: usize) -> Div {
        let field = &self.fields.as_ref().expect("fields initialized")[index];
        let disabled =
            !self.connected || self.requests.busy || (index < 2 && !self.movement_allowed());
        div()
            .w(px(70.))
            .h(px(30.))
            .px(px(5.))
            .border_1()
            .border_color(rgb(0xb8c8d0))
            .rounded(px(4.))
            .bg(rgb(if disabled { 0xe9eff2 } else { 0xffffff }))
            .child(Input::new(field))
    }

    fn update_field_disabled(&mut self, cx: &mut Context<Self>) {
        let Some(fields) = &self.fields else {
            return;
        };
        for (index, field) in fields.iter().enumerate() {
            let disabled =
                !self.connected || self.requests.busy || (index < 2 && !self.movement_allowed());
            if self.field_disabled[index] != disabled {
                self.field_disabled[index] = disabled;
                field.update(cx, |state, cx| state.set_disabled(disabled, cx));
            }
        }
    }
}

fn display_time(value: &Value) -> String {
    let millis = value
        .as_u64()
        .or_else(|| value.as_str()?.parse::<u64>().ok());
    match millis {
        Some(ms) => format!(
            "{:02}:{:02}:{:02}.{:03} UTC",
            (ms / 3_600_000) % 24,
            (ms / 60_000) % 60,
            (ms / 1_000) % 60,
            ms % 1_000
        ),
        None => display_value(value),
    }
}

fn display_value(value: &Value) -> String {
    let s = value
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| value.to_string());
    s.chars().take(2000).collect()
}

impl Render for OperatorUi {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.ensure_fields(window, cx);
        self.update_field_disabled(cx);
        // Tab needs a focused element to start from.
        if !self.root_focus.contains_focused(window, cx) {
            self.root_focus.focus(window, cx);
        }
        if !self.poll_timer_started {
            self.poll_timer_started = true;
            cx.spawn_in(window, async move |view, cx| {
                loop {
                    let result = view.update_in(cx, |this, window, cx| {
                        if this.shutdown.load(Ordering::Acquire) {
                            let sink = this.revoke_preview();
                            cx.quit();
                            sink
                        } else {
                            this.poll(window, cx);
                            this.flush_move(window, cx);
                            None
                        }
                    });
                    match result {
                        Ok(Some(sink)) => sink.flush(),
                        Ok(None) => {}
                        Err(_) => break,
                    }
                    cx.background_executor()
                        .timer(Duration::from_millis(100))
                        .await;
                }
            })
            .detach();
        }
        let viewport = window.viewport_size();
        let wide = f32::from(viewport.width) >= 900.0;
        let bed_column = (f32::from(viewport.width) * 0.46 - 28.0).clamp(254.0, 470.0);
        let bed_size = bed_column.min((f32::from(viewport.height) - 410.0).max(150.0));
        let playback = self.state.as_ref().and_then(|state| state.get("playback"));
        let elapsed_ms = playback
            .and_then(|p| p["elapsed_ms"].as_f64())
            .unwrap_or(0.0);
        let duration_ms = playback
            .and_then(|p| p["duration_ms"].as_f64())
            .unwrap_or(0.0);
        let preview_available = playback.is_some_and(|p| p["available"] == true);
        let frame_playback = playback.is_some_and(|p| p["kind"] == "frame");
        let preview_reason = playback
            .and_then(|p| p["reason"].as_str())
            .filter(|_| {
                self.state.as_ref().is_some_and(|state| {
                    matches!(
                        state["transfer_phase"].as_str(),
                        Some("complete" | "configured")
                    )
                })
            })
            .map(str::to_owned);
        let trace_target = if preview_available
            && playback.and_then(|p| p["id"].as_u64()) == self.preview_publication.installed_id
        {
            self.preview_publication
                .installed_id
                .map(|id| (id, elapsed_ms))
        } else {
            None
        };
        self.update_trace(
            trace_target,
            self.preview_publication.segments.clone(),
            window,
            cx,
        );
        let trace_image = self.trace_image.clone();
        let bed_focused = self.bed_focus.is_focused(window);
        let bed_bounds = self.bed_bounds.clone();
        let position = self.position();
        let displayed = position.unwrap_or((0.0, 0.0));
        let bed = div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .w(px(bed_column))
            .gap(px(8.))
            .child(
                div()
                    .text_size(px(if wide { 18. } else { 14. }))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("M1 Ultra · 300 × 300 mm"),
            )
            .child(
                div()
                    .id("sim-bed")
                    .w(px(bed_size))
                    .h(px(bed_size))
                    .flex_shrink_0()
                    .border_1()
                    .border_color(rgb(if bed_focused { 0x147b8a } else { 0xa9bdc8 }))
                    .bg(rgb(0xffffff))
                    .cursor(if self.dragging {
                        CursorStyle::ClosedHand
                    } else {
                        CursorStyle::Arrow
                    })
                    .track_focus(&self.bed_focus)
                    .tab_stop(true)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &MouseDownEvent, window, cx| {
                            this.bed_focus.focus(window, cx);
                            cx.notify();
                            if this.refuse_unavailable("Move head", true, cx) {
                                return;
                            }
                            let Some(bounds) = *this.bed_bounds.lock().unwrap() else {
                                return;
                            };
                            let Some((x, y)) = this.position() else {
                                return;
                            };
                            let mx = f32::from(event.position.x - bounds.origin.x);
                            let my = f32::from(event.position.y - bounds.origin.y);
                            let hx = x as f32 / 300.0 * f32::from(bounds.size.width);
                            let hy = y as f32 / 300.0 * f32::from(bounds.size.height);
                            if (mx - hx).abs() <= 15.0 && (my - hy).abs() <= 15.0 {
                                this.dragging = true;
                                this.bed_focus.focus(window, cx);
                                cx.stop_propagation();
                            }
                        }),
                    )
                    .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, window, cx| {
                        if !this.dragging {
                            return;
                        }
                        if !window.is_window_active()
                            || event.pressed_button != Some(MouseButton::Left)
                        {
                            this.dragging = false;
                        } else {
                            this.queue_pointer(event.position, window, cx);
                        }
                    }))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, event: &MouseUpEvent, window, cx| {
                            if this.dragging {
                                this.dragging = false;
                                this.queue_pointer(event.position, window, cx);
                            }
                        }),
                    )
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(|this, event: &MouseUpEvent, window, cx| {
                            if this.dragging {
                                this.dragging = false;
                                this.queue_pointer(event.position, window, cx);
                            }
                        }),
                    )
                    .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                        if !matches!(
                            event.keystroke.key.as_str(),
                            "left" | "right" | "up" | "down"
                        ) {
                            return;
                        }
                        if this.refuse_unavailable("Arrow movement", true, cx) {
                            return;
                        }
                        let delta = if event.keystroke.modifiers.shift {
                            10.0
                        } else {
                            1.0
                        };
                        let (dx, dy) = match event.keystroke.key.as_str() {
                            "left" => (-delta, 0.0),
                            "right" => (delta, 0.0),
                            "up" => (0.0, -delta),
                            "down" => (0.0, delta),
                            _ => return,
                        };
                        let Some((x, y)) = this.queued_move.or_else(|| this.position()) else {
                            return;
                        };
                        this.queued_move =
                            Some(((x + dx).clamp(0.0, 300.0), (y + dy).clamp(0.0, 300.0)));
                        this.flush_move(window, cx);
                        cx.stop_propagation();
                        cx.notify();
                    }))
                    .child(
                        canvas(
                            |_, _, _| {},
                            move |bounds, _, window, _| {
                                if let Ok(mut slot) = bed_bounds.lock() {
                                    *slot = Some(bounds);
                                }
                                let side =
                                    f32::from(bounds.size.width).min(f32::from(bounds.size.height));
                                let mut grid = PathBuilder::stroke(px(0.7));
                                for n in 1..6 {
                                    let d = side * n as f32 / 6.0;
                                    grid.move_to(point(bounds.origin.x + px(d), bounds.origin.y));
                                    grid.line_to(point(
                                        bounds.origin.x + px(d),
                                        bounds.origin.y + px(side),
                                    ));
                                    grid.move_to(point(bounds.origin.x, bounds.origin.y + px(d)));
                                    grid.line_to(point(
                                        bounds.origin.x + px(side),
                                        bounds.origin.y + px(d),
                                    ));
                                }
                                if let Ok(path) = grid.build() {
                                    window.paint_path(path, rgb(0xe0e8ed));
                                }
                                if let Some(image) = &trace_image {
                                    let _ = window.paint_image(
                                        bounds,
                                        bounds,
                                        Corners::default(),
                                        image.clone(),
                                        0,
                                        false,
                                    );
                                }
                                if position.is_some() {
                                    let x = bounds.origin.x + px(side * displayed.0 as f32 / 300.0);
                                    let y = bounds.origin.y + px(side * displayed.1 as f32 / 300.0);
                                    let mut marker = PathBuilder::stroke(px(1.5));
                                    marker.move_to(point(x - px(10.), y));
                                    marker.line_to(point(x + px(10.), y));
                                    marker.move_to(point(x, y - px(10.)));
                                    marker.line_to(point(x, y + px(10.)));
                                    if let Ok(path) = marker.build() {
                                        window.paint_path(path, rgb(RED));
                                    }
                                }
                            },
                        )
                        .w_full()
                        .h_full(),
                    ),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .whitespace_normal()
                    .text_color(rgb(MUTED))
                    .child(format!(
                        "Head: X {:.2} · Y {:.2} mm · drag + / arrow keys",
                        displayed.0, displayed.1
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.))
                    .child("X")
                    .child(self.field(0))
                    .child("Y")
                    .child(self.field(1))
                    .child(
                        div()
                            .id("sim-move")
                            .px(px(10.))
                            .py(px(7.))
                            .rounded(px(4.))
                            .bg(rgb(if self.movement_allowed() {
                                0x147b8a
                            } else {
                                0xe3e8eb
                            }))
                            .text_color(rgb(if self.movement_allowed() {
                                0xffffff
                            } else {
                                MUTED
                            }))
                            .cursor(if self.movement_allowed() {
                                CursorStyle::PointingHand
                            } else {
                                CursorStyle::OperationNotAllowed
                            })
                            .child("Move")
                            .on_click(
                                cx.listener(|this, _, window, cx| this.submit_move(window, cx)),
                            ),
                    ),
            );

        let state = self.state.as_ref();
        let raw_status = state.and_then(|s| s["status"].as_str()).unwrap_or("");
        let status = match raw_status {
            "IDLE" => "Ready",
            "WORK_PREPARED" => "Waiting for Start",
            "WORK_STARTED" => "Running",
            "WORK_PAUSED" => "Paused",
            "WORK_FINISHED" => "Completed",
            "WORK_STOPED" => "Stopped",
            _ => "Unavailable",
        };
        let JobControls {
            silver: (job_action, job_hint),
            pause: pause_action,
        } = job_controls(raw_status);
        let marking = state.is_some_and(|s| s["marking"]["state"] == "collecting");
        let point_action = if state.is_some_and(|s| s["marking"]["adapter"] == "vendor") {
            "vendor_mark_point"
        } else {
            "mark_point"
        };
        // LED colours and cadence are a labelled simulator model, not firmware evidence.
        let waiting = marking || raw_status == "WORK_PREPARED";
        let led_lit = self.led_lit();
        let led_colour = if !led_lit {
            0xc8d0d5
        } else if waiting {
            0x338bff
        } else {
            match state.and_then(|s| s["led"].as_str()) {
                Some("green") => 0x32b873,
                Some("blue") => 0x338bff,
                Some("amber") => 0xe6a62c,
                _ => 0xc8d0d5,
            }
        };
        let clock = state.and_then(|s| s["clock_ms"].as_f64()).unwrap_or(0.0) / 1000.0;
        let clock = if state.is_some_and(|s| coarse_idle_clock(s, self.manual_clock)) {
            format!("{clock:.0}")
        } else {
            format!("{clock:.1}")
        };
        let distance = state
            .and_then(|s| s["distance_mm"].as_f64())
            .map(|d| format!("{d:.2} mm"))
            .unwrap_or_else(|| "—".into());
        let interlock = match state.and_then(|s| s["interlock"].as_bool()) {
            Some(true) => "Closed",
            Some(false) => "Open / blocked",
            None => "Unknown",
        };
        let activity = if self.automatic_distance_active() {
            "Automatic Distance"
        } else if state.is_some_and(|s| !s["marking"].is_null() && s["marking"] != false) {
            "Marking"
        } else {
            state
                .and_then(|s| s["transfer_phase"].as_str())
                .unwrap_or("—")
        };
        let controls = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .w_full()
            .child(
                div()
                    .id("sim-preview-caption")
                    .h(px(PREVIEW_CAPTION_HEIGHT))
                    .flex_shrink_0()
                    .overflow_hidden()
                    .text_size(px(11.))
                    .line_height(px(14.))
                    .whitespace_normal()
                    .text_color(rgb(if !preview_available && preview_reason.is_some() {
                        0x986324
                    } else {
                        MUTED
                    }))
                    .child(preview_caption(
                        preview_available,
                        frame_playback,
                        if duration_ms > 0.0 {
                            (elapsed_ms / duration_ms * 100.0).clamp(0.0, 100.0)
                        } else {
                            0.0
                        },
                        preview_reason.as_deref(),
                    )),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Machine controls"),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .px(px(10.))
                    .py(px(6.))
                    .rounded(px(9.))
                    .bg(rgb(0xf2f4f5))
                    .child(div().id("sim-status-led").w(px(12.)).h(px(12.))
                        .rounded_full().bg(rgb(led_colour)).border_1().border_color(rgb(0xa9bdc8))
                        .tooltip(|_, cx| cx.new(|_| ButtonHint("Modelled LED: green ready, flashing blue waiting for input, amber execution; hardware timing unverified")).into()))
                    .child(self.button("Capture the current head position for Mark area (+)", point_action, false, cx))
                    .child(self.button(job_hint, job_action, true, cx))
                    .child(self.button(
                        "Fast-forward the running simulation by 10 seconds",
                        "advance",
                        false,
                        cx,
                    )),
            )
            .child(div().text_size(px(11.)).text_color(rgb(MUTED)).child(
                if marking { "Move the head, then press + to mark a point." }
                else { "Front panel · + Mark point · silver Start / Stop" }))
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(self.button("Pause or resume the simulation", pause_action, false, cx))
                    .child(self.button("Stop the job on the simulated machine", "stop", false, cx)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .child(div().text_size(px(12.)).child("Distance"))
                    .child(self.field(2))
                    .child("mm")
                    .child(
                        div()
                            .id("sim-distance-set")
                            .px(px(9.))
                            .py(px(6.))
                            .rounded(px(4.))
                            .bg(rgb(if self.connected && !self.requests.busy {
                                0xd1e2e9
                            } else {
                                0xe3e8eb
                            }))
                            .cursor(if self.connected && !self.requests.busy {
                                CursorStyle::PointingHand
                            } else {
                                CursorStyle::OperationNotAllowed
                            })
                            .child("Set")
                            .on_click(
                                cx.listener(|this, _, window, cx| this.submit_distance(window, cx)),
                            ),
                    ),
            )
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(rgb(MUTED))
                    .whitespace_normal()
                    .child(format!("{status} · {clock} s · Distance {distance}")),
            )
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(rgb(MUTED))
                    .whitespace_normal()
                    .child(format!("Interlock: {interlock} · {activity}")),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(if self.error { 0xba343b } else { INK }))
                    .whitespace_normal()
                    .child(if self.error {
                        self.feedback.clone()
                    } else {
                        match raw_status {
                            "WORK_PREPARED" if frame_playback => {
                                "Frame received. The pale outline is planned; press Start to move the head with the laser off."
                            }
                            "WORK_PREPARED" => {
                                "Job received. Press Start here to simulate the device button."
                            }
                            "WORK_STARTED" if frame_playback => {
                                "Framing in progress. The teal outline shows head travel with the laser off."
                            }
                            "WORK_STARTED" => "The simulated machine is running this job.",
                            "WORK_PAUSED" => "Motion is paused. Resume or stop it here.",
                            _ => "Send a job from Studio or Lasercraft to begin.",
                        }
                        .to_owned()
                    }),
            );

        let shown_count = self.logs.len();
        let view = cx.entity();
        let rows = list(self.log_list.clone(), move |index, _, cx| {
            view.update(cx, |this, cx| this.render_log_entry(index, cx))
        })
        .size_full();
        let logs = div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .flex_1()
            .min_w(px(0.))
            .h_full()
            .min_h(px(0.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(18.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Device log"),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(MUTED))
                            .child(format!(
                                "{} messages · {} status updates hidden{}",
                                self.logs.len(),
                                self.status_displayed,
                                if self.log_dropped + self.view_dropped > 0 { format!(" · {} older removed", self.log_dropped + self.view_dropped) } else { String::new() }
                            )),
                    )
                    .child(
                        div()
                            .id("sim-log-follow").px(px(8.)).py(px(5.)).rounded(px(4.)).bg(rgb(0xe5edf2))
                            .cursor_pointer()
                            .child(if self.log_follow {
                                "Follow: on"
                            } else {
                                "Follow: off"
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.log_follow = !this.log_follow;
                                if this.log_follow {
                                    this.log_list.scroll_to_end();
                                }
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .id("sim-log-clear").px(px(8.)).py(px(5.)).rounded(px(4.)).bg(rgb(0xe5edf2))
                            .cursor_pointer()
                            .child("Clear")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.logs.clear();
                                this.log_list.reset(0);
                                this.expanded_log = None;
                                this.view_dropped = 0;
                                this.log_dropped = 0;
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .id("sim-log-scroll")
                    .flex_1().min_h(px(0.)).w_full()
                    .border_1().border_color(rgb(0xd4e0e7)).bg(rgb(0xffffff)).py(px(4.))
                    .overflow_hidden()
                    .on_scroll_wheel(cx.listener(|this, _: &ScrollWheelEvent, _, cx| {
                        this.log_follow = false;
                        cx.notify();
                    }))
                    .when(shown_count > 0, |el| el.child(rows))
                    .when(shown_count == 0, |el| {
                        el.child(div().p(px(14.)).text_color(rgb(MUTED)).whitespace_normal()
                            .child("No messages in this view. Requests, replies and state changes appear here."))
                    }),
            );

        div()
            .id("sim-root")
            .track_focus(&self.root_focus)
            .size_full()
            .bg(rgb(0xf3f7f9))
            .text_color(rgb(INK))
            .text_size(px(13.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .p(px(16.))
            .overflow_hidden()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(22.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Lasercraft Simulator"),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(MUTED))
                            .child(if wide {
                                format!("Independent model · {}", self.output.display())
                            } else {
                                "Independent model".into()
                            }),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h(px(0.))
                    .gap(px(20.))
                    .child(
                        div()
                            .id("sim-bed-column")
                            .flex()
                            .flex_col()
                            .flex_shrink_0()
                            .min_h(px(0.))
                            .overflow_y_scroll()
                            .w(px(bed_column))
                            .gap(px(10.))
                            .child(bed)
                            .child(controls),
                    )
                    .child(logs),
            )
    }
}

pub fn run(
    operator_port: u16,
    output: PathBuf,
    shutdown: Arc<AtomicBool>,
    manual_clock: bool,
    ui_runtime: tokio::runtime::Handle,
) -> Result<(), String> {
    run_with_preview_receipts(
        operator_port,
        output,
        shutdown,
        manual_clock,
        false,
        ui_runtime,
    )
}
/// The most GPUI background workers the simulator window starts.
const SIMULATOR_WORKER_CEILING: usize = 4;

/// Runs `f` with this thread limited to at most `ceiling` of its CPUs, then
/// restores the thread's affinity. Threads `f` starts keep the limit.
#[cfg(target_os = "linux")]
fn with_cpu_ceiling<R>(ceiling: usize, f: impl FnOnce() -> R) -> R {
    use nix::sched::{CpuSet, sched_getaffinity, sched_setaffinity};
    use nix::unistd::Pid;
    let Ok(original) = sched_getaffinity(Pid::from_raw(0)) else {
        return f();
    };
    let mut limited = CpuSet::new();
    let mut kept = 0;
    for cpu in 0..CpuSet::count() {
        if kept == ceiling {
            break;
        }
        if original.is_set(cpu).unwrap_or(false) && limited.set(cpu).is_ok() {
            kept += 1;
        }
    }
    let limited_ok = kept > 0 && sched_setaffinity(Pid::from_raw(0), &limited).is_ok();
    let result = f();
    if limited_ok {
        let _ = sched_setaffinity(Pid::from_raw(0), &original);
    }
    result
}

#[cfg(not(target_os = "linux"))]
fn with_cpu_ceiling<R>(_ceiling: usize, f: impl FnOnce() -> R) -> R {
    f()
}

pub(crate) fn run_with_preview_receipts(
    operator_port: u16,
    output: PathBuf,
    shutdown: Arc<AtomicBool>,
    manual_clock: bool,
    enabled: bool,
    ui_runtime: tokio::runtime::Handle,
) -> Result<(), String> {
    let receipts = crate::ui_preview_receipts::Receipts::open(&output, enabled)?;
    // PROTOTYPE (#135): the official gpui crate has no worker ceiling. GPUI
    // sizes its pool from std::thread::available_parallelism, which on Linux
    // reads this thread's CPU affinity, so the platform is created while this
    // thread is limited to four CPUs. The workers inherit that mask; this
    // thread gets its full mask back afterwards.
    let platform = with_cpu_ceiling(SIMULATOR_WORKER_CEILING, || {
        gpui_kit::platform::current_platform(false)
    });
    let startup_error = Arc::new(Mutex::new(None::<String>));
    let error_slot = startup_error.clone();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        Application::with_platform(platform).run(move |cx| {
            gpui_kit::init(cx);
            let options = WindowOptions {
                show: true,
                app_id: Some("lasercraft-simulator".into()),
                window_min_size: Some(size(px(620.), px(520.))),
                window_bounds: Some(WindowBounds::Windowed(bounds(
                    point(px(100.), px(100.)),
                    size(px(1120.), px(780.)),
                ))),
                ..Default::default()
            };
            let stop = shutdown.clone();
            let open = gpui_kit::open_window(options, cx, move |window, cx| {
                window.set_window_title("Lasercraft Simulator");
                window.activate_window();
                cx.new(|cx| {
                    let mut view = OperatorUi::new(
                        operator_port,
                        output.clone(),
                        stop.clone(),
                        manual_clock,
                        ui_runtime.clone(),
                        cx,
                    );
                    view.preview_receipts = receipts.clone();
                    cx.on_app_quit(|view, _| {
                        let sink = view.revoke_preview();
                        async move {
                            if let Some(sink) = sink {
                                sink.flush();
                            }
                        }
                    })
                    .detach();
                    let close_stop = stop.clone();
                    let close_view = cx.weak_entity();
                    window.on_window_should_close(cx, move |_, app| {
                        let sink = close_view
                            .update(app, |view, _| view.revoke_preview())
                            .ok()
                            .flatten();
                        // Diagnostic file IO occurs outside the view update.
                        if let Some(sink) = sink {
                            sink.flush();
                        }
                        close_stop.store(true, Ordering::Release);
                        true
                    });
                    view
                })
            });
            // PROTOTYPE (#135): official gpui 0.3 opens windows asynchronously.
            cx.spawn(async move |cx| {
                if let Err(error) = open.await {
                    if let Ok(mut slot) = error_slot.lock() {
                        *slot = Some(format!("Could not open simulator window: {error}"));
                    }
                    shutdown.store(true, Ordering::Release);
                    cx.update(|cx| cx.quit());
                }
            })
            .detach();
        });
    }));
    result.map_err(|_| "GPUI simulator window exited unexpectedly".to_string())?;
    startup_error
        .lock()
        .map_err(|_| "Simulator window error lock poisoned".to_string())?
        .take()
        .map_or(Ok(()), Err)
}

#[cfg(test)]
mod tests {
    #[test]
    fn frame_conversion_shows_zero_power_outline_but_not_rapid_approach_or_return() {
        let playback = serde_json::json!({"kind":"frame","segments":[
            {"rapid":true,"laser":false,"from":[0,0],"to":[10,10],"start_ms":0,"end_ms":100,"power":0,"speed_mm_s":100},
            {"rapid":false,"laser":false,"from":[10,10],"to":[20,10],"start_ms":100,"end_ms":200,"power":0,"speed_mm_s":100},
            {"rapid":true,"laser":false,"from":[20,10],"to":[0,0],"start_ms":200,"end_ms":300,"power":0,"speed_mm_s":100}
        ]});
        let segments = super::render_segments(&playback);
        assert_eq!(segments.len(), 1);
        assert_eq!(segments[0].0, (10.0, 10.0));
        assert_eq!(segments[0].1, (20.0, 10.0));
        assert!(segments[0].5);
    }

    #[test]
    fn preview_conversion_keeps_laser_strokes_beyond_four_thousand() {
        let segment = serde_json::json!({"laser":true,"from":[0,0],"to":[1,1],
            "start_ms":0,"end_ms":1,"power":1,"speed_mm_s":20});
        let mut segments = vec![segment; 4_501];
        segments.push(serde_json::json!({"laser":false}));
        assert_eq!(
            super::render_segments(&serde_json::json!({"segments":segments})).len(),
            4_501
        );
    }
}

#[cfg(test)]
mod presentation_tests {
    use super::display_snapshot;
    use serde_json::json;
    #[test]
    fn idle_clock_waits_for_shared_information_deadline_at_second_boundary() {
        use super::{information_refresh_due, polled_display_snapshot};
        use std::time::{Duration, Instant};
        let began = Instant::now();
        assert!(information_refresh_due(None, began));
        let previous = display_snapshot(json!({"status":"IDLE", "clock_ms":1900.0}), false);
        let next = json!({"status":"IDLE", "clock_ms":2100.0});
        let early = information_refresh_due(Some(began), began + Duration::from_millis(200));
        assert!(!early);
        assert_eq!(
            polled_display_snapshot(next.clone(), Some(&previous), false, early),
            previous
        );
        assert!(!information_refresh_due(
            Some(began),
            began + Duration::from_millis(999)
        ));
        let due = information_refresh_due(Some(began), began + Duration::from_secs(1));
        assert!(due);
        assert_eq!(
            polled_display_snapshot(next, Some(&previous), false, due)["clock_ms"],
            json!(2000.0)
        );
    }

    #[test]
    fn pending_information_batch_never_delays_machine_or_active_transitions() {
        use super::polled_display_snapshot;
        let previous = json!({"status":"IDLE", "clock_ms":1000.0,
            "position_mm":{"X":10.0,"Y":20.0}, "interlock":true});
        for (key, value) in [
            ("position_mm", json!({"X":11.0,"Y":20.0})),
            ("interlock", json!(false)),
            ("led", json!("amber")),
        ] {
            let mut next = previous.clone();
            next["clock_ms"] = json!(2456.5);
            next[key] = value.clone();
            let shown = polled_display_snapshot(next, Some(&previous), false, false);
            assert_eq!(shown[key], value);
            assert_eq!(shown["clock_ms"], previous["clock_ms"]);
        }
        for (key, value) in [
            ("status", json!("WORK_STARTED")),
            ("status", json!("WORK_PREPARED")),
            ("status", json!("WORK_PAUSED")),
            ("marking", json!({"state":"collecting"})),
            ("automatic_distance", json!({"phase":"probing"})),
        ] {
            let mut active = previous.clone();
            active["clock_ms"] = json!(2456.5);
            active[key] = value;
            assert_eq!(
                polled_display_snapshot(active.clone(), Some(&previous), false, false),
                active
            );
            let idle = json!({"status":"IDLE", "clock_ms":3456.5});
            assert_eq!(
                polled_display_snapshot(idle.clone(), Some(&active), false, false),
                display_snapshot(idle, false)
            );
        }
    }

    #[test]
    fn manual_clock_and_initial_snapshot_do_not_wait_for_information_batch() {
        use super::polled_display_snapshot;
        let previous = json!({"status":"IDLE", "clock_ms":1000.0});
        let next = json!({"status":"IDLE", "clock_ms":2456.5});
        assert_eq!(
            polled_display_snapshot(next.clone(), Some(&previous), true, false),
            next
        );
        assert_eq!(
            polled_display_snapshot(next.clone(), None, false, false),
            display_snapshot(next, false)
        );
    }

    #[test]
    fn idle_realtime_clock_does_not_hide_machine_changes_or_manual_precision() {
        let state = json!({"status":"IDLE", "clock_ms":1423.5, "marking":null,
            "automatic_distance":null, "position_mm":{"X":10.0,"Y":20.0}, "interlock":true});
        assert_eq!(display_snapshot(state.clone(), true), state);
        let mut next = state.clone();
        next["clock_ms"] = json!(1999.9);
        assert_eq!(
            display_snapshot(state.clone(), false),
            display_snapshot(next.clone(), false)
        );
        next["clock_ms"] = json!(2000.0);
        assert_ne!(
            display_snapshot(state.clone(), false),
            display_snapshot(next, false)
        );
        for (key, changed) in [
            ("position_mm", json!({"X":10.1,"Y":20.0})),
            ("interlock", json!(false)),
        ] {
            let mut next = state.clone();
            next[key] = changed;
            assert_ne!(
                display_snapshot(state.clone(), false),
                display_snapshot(next, false)
            );
        }
        for status in ["WORK_STARTED", "WORK_PREPARED", "WORK_PAUSED"] {
            let mut active = state.clone();
            active["status"] = json!(status);
            assert_eq!(display_snapshot(active.clone(), false), active);
        }
        for key in ["marking", "automatic_distance"] {
            let mut active = state.clone();
            active[key] = json!({"state":"collecting"});
            assert_eq!(display_snapshot(active.clone(), false), active);
        }
    }

    #[test]
    fn job_controls_keep_their_place_and_the_device_button_resumes_a_pause() {
        use super::{JobControls, job_controls};
        for status in ["", "IDLE", "WORK_PREPARED", "WORK_FINISHED", "WORK_STOPED"] {
            assert_eq!(job_controls(status).silver.0, "start");
            assert_eq!(job_controls(status).pause, "pause");
        }
        assert_eq!(
            job_controls("WORK_STARTED"),
            JobControls {
                silver: ("stop", "Stop motion on the simulated machine"),
                pause: "pause",
            }
        );
        // The app tells the user to press the device button to resume, so the
        // silver button resumes a paused job; Stop job stays beside it.
        let paused = job_controls("WORK_PAUSED");
        assert_eq!(paused.silver.0, "resume");
        assert_eq!(paused.pause, "resume");
    }

    #[test]
    fn preview_caption_always_has_one_message() {
        use super::preview_caption;
        assert_eq!(preview_caption(false, false, 0.0, None), "No job preview");
        assert_eq!(
            preview_caption(true, false, 41.6, None),
            "Modelled laser trace · power + speed shading · 42%"
        );
        assert_eq!(
            preview_caption(true, true, 100.0, None),
            "Zero-power frame outline · 100%"
        );
        assert_eq!(
            preview_caption(false, false, 0.0, Some("too large")),
            "Preview unavailable: too large. Fallback 10 s lifecycle."
        );
    }
}

#[cfg(test)]
mod operator_admission_tests {
    use super::OperatorRequests;

    #[test]
    fn held_stop_coalesces_repeated_presses_without_generation_changes() {
        let mut requests = OperatorRequests::default();
        let stop = requests.begin(true).unwrap();
        for _ in 0..100 {
            assert_eq!(requests.begin(true), None);
        }
        assert_eq!(requests.generation, stop);
        assert_eq!(requests.stop_pending, Some(stop));
        assert!(requests.busy);
        assert!(requests.complete(stop));
        assert!(requests.begin(false).is_some());
    }

    #[test]
    fn first_stop_supersedes_ordinary_and_late_ordinary_cannot_clear_it() {
        let mut requests = OperatorRequests::default();
        let ordinary = requests.begin(false).unwrap();
        let stop = requests
            .begin(true)
            .expect("Stop remains available while ordinary work is busy");
        assert!(!requests.complete(ordinary));
        assert_eq!(requests.stop_pending, Some(stop));
        assert!(requests.busy);
        assert_eq!(requests.begin(false), None);
        assert!(requests.complete(stop));
        assert!(requests.begin(false).is_some());
    }

    #[test]
    fn matching_terminal_completion_releases_stop_for_retry() {
        // Result-agnostic admission seam: actual request() calls complete before
        // inspecting success/refusal/transport error. This is not a socket-error test.
        let mut requests = OperatorRequests::default();
        let first = requests.begin(true).unwrap();
        assert!(requests.complete(first));
        let second = requests.begin(true).unwrap();
        assert_ne!(first, second);
        assert!(!requests.complete(first));
        assert_eq!(requests.stop_pending, Some(second));
        assert!(requests.complete(second));
    }

    #[test]
    fn superseded_ordinary_remains_owned_until_exact_stale_completion() {
        let mut requests = OperatorRequests::default();
        let ordinary = requests.begin(false).unwrap();
        let stop = requests.begin(true).unwrap();
        assert!(requests.complete(stop));
        assert!(requests.busy, "the old ordinary job is still held");
        assert_eq!(requests.ordinary_pending, Some(ordinary));
        for _ in 0..100 {
            assert_eq!(requests.begin(false), None);
        }
        let retry_stop = requests.begin(true).expect("Stop remains available");
        assert!(!requests.complete(ordinary));
        assert_eq!(requests.ordinary_pending, None);
        assert!(requests.busy, "retry Stop still owns its slot");
        assert_eq!(requests.stop_pending, Some(retry_stop));
        assert!(requests.complete(retry_stop));
        assert!(!requests.busy);
        let next = requests.begin(false).unwrap();
        assert!(!requests.complete(ordinary));
        assert_eq!(requests.ordinary_pending, Some(next));
        assert!(requests.busy);
        assert!(requests.complete(next));
    }

    #[test]
    fn stale_matching_stop_completion_retires_only_its_token() {
        let mut requests = OperatorRequests::default();
        let stop = requests.begin(true).unwrap();
        // Defensive stale-publication boundary, not a claim of a native race.
        requests.generation += 1;
        requests.ordinary_pending = Some(requests.generation);
        assert!(!requests.complete(stop));
        assert_eq!(requests.stop_pending, None);
        assert!(requests.busy);
        assert!(requests.begin(true).is_some());
    }
}

#[cfg(test)]
mod preview_close_tests {
    use super::{PreviewPublication, RenderSegment};
    use serde_json::{Value, json};
    use std::sync::Arc;
    use std::{cell::RefCell, rc::Rc};
    fn current(id: u64) -> Value {
        json!({"playback":{"available":true,"id":id}})
    }
    fn literal() -> Arc<Vec<RenderSegment>> {
        Arc::new(vec![((10., 20.), (30., 40.), 0., 1., 17, false)])
    }
    // Actual asynchronous local scheduling and the SAME production installer
    // called by the GPUI completion callback. This is not a GPUI IO-join test.
    #[tokio::test(flavor = "current_thread")]
    async fn successful_late_completion_cannot_publish_after_close_revocation() {
        tokio::task::LocalSet::new()
            .run_until(async {
                let publication = Rc::new(RefCell::new(PreviewPublication::default()));
                let (release, result) = tokio::sync::oneshot::channel();
                let (entered, started) = tokio::sync::oneshot::channel();
                let task = tokio::task::spawn_local({
                    let publication = publication.clone();
                    async move {
                        entered.send(()).unwrap();
                        let successful_geometry = result.await.unwrap();
                        publication.borrow_mut().complete(
                            9,
                            Some(&current(9)),
                            Ok(successful_geometry),
                        )
                    }
                });
                started.await.unwrap();
                publication.borrow_mut().revoke();
                release.send(literal()).unwrap();
                let outcome = task.await.unwrap();
                assert_eq!(publication.borrow().installed_id, None);
                assert_eq!(outcome, ("refused", true, None));
                assert!(publication.borrow().segments.is_empty());
                tokio::task::yield_now().await;
                assert_eq!(
                    publication
                        .borrow_mut()
                        .complete(9, Some(&current(9)), Ok(literal())),
                    ("refused", true, None)
                );
            })
            .await;
    }
    #[test]
    fn actual_installer_preserves_completed_geometry_after_close_and_refuses_stale() {
        let mut p = PreviewPublication::default();
        assert_eq!(
            p.complete(6, Some(&current(6)), Ok(literal())),
            ("installed", true, None)
        );
        let original = p.segments.clone();
        assert_eq!(
            p.complete(5, Some(&current(6)), Ok(Arc::new(vec![]))),
            ("refused", true, None)
        );
        assert_eq!(p.installed_id, Some(6));
        assert_eq!(p.segments, original);
        p.revoke();
        p.revoke();
        assert_eq!(
            p.complete(6, Some(&current(6)), Ok(Arc::new(vec![]))),
            ("refused", true, None)
        );
        assert_eq!(
            p.complete(6, Some(&current(6)), Err("late error".into())),
            ("refused", false, None)
        );
        assert_eq!(p.installed_id, Some(6));
        assert_eq!(p.segments, original);
    }
}

#[cfg(test)]
#[path = "ui_keyboard_tests.rs"]
mod keyboard_tests;
