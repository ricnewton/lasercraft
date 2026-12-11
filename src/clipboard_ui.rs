//! Native artwork clipboard boundary: immutable portable bytes, immediate admission,
//! and publication authority kept separate from the core's one-use Cut ticket.
use super::*;
use crate::clipboard_transport::{
    ClipboardPublication, MAX_VERIFIED_CLIPBOARD_BYTES, VerifiedClipboardError,
    VerifiedClipboardHandle,
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use lasercraft::clipboard::{ClipboardFragment, CutReceipt, PastePlacement};
use sha2::{Digest, Sha256};

pub const PREFIX: &str = "LASERCRAFT-ARTWORK/1\n";
/// Artwork larger than this stays in the app: the verified system
/// clipboard transport tops out just above its base64 form.
const MAX_ARTWORK_BYTES: usize = 36 * 1024 * 1024;
pub const TRANSPORT_LIMIT: usize = PREFIX.len() + 4 * MAX_ARTWORK_BYTES.div_ceil(3);
const _: () = assert!(TRANSPORT_LIMIT <= MAX_VERIFIED_CLIPBOARD_BYTES);
const DEADLINE: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Copy,
    Cut,
    Paste,
}

/// Paste of a decoded fragment; the session supplies the internal path.
fn paste(placement: PastePlacement, expected_guard: cmd::ClipboardGuard) -> cmd::Command {
    cmd::Command::PasteFragment(cmd::ClipboardPasteArgs {
        path: String::new(),
        placement,
        expected_guard,
    })
}

fn envelope(bytes: &[u8]) -> Result<(String, String), String> {
    if bytes.len() > MAX_ARTWORK_BYTES {
        return Err("Artwork is too large for the clipboard".into());
    }
    let mut text = String::with_capacity(PREFIX.len() + 4 * bytes.len().div_ceil(3));
    text.push_str(PREFIX);
    STANDARD.encode_string(bytes, &mut text);
    let digest = format!("{:x}", Sha256::digest(text.as_bytes()));
    Ok((text, digest))
}
fn decode_envelope(bytes: &[u8]) -> Result<Vec<u8>, String> {
    if bytes.len() > TRANSPORT_LIMIT {
        return Err("Clipboard artwork is too large".into());
    }
    let body = bytes
        .strip_prefix(PREFIX.as_bytes())
        .ok_or("Clipboard does not contain Lasercraft artwork")?;
    let decoded = STANDARD
        .decode(body)
        .map_err(|_| "Clipboard artwork is malformed")?;
    if decoded.len() > MAX_ARTWORK_BYTES {
        return Err("Clipboard artwork is too large".into());
    }
    Ok(decoded)
}

fn transport_error(error: &VerifiedClipboardError) -> &'static str {
    match error {
        VerifiedClipboardError::Busy => "clipboard is busy; try again",
        VerifiedClipboardError::Unavailable => "clipboard is unavailable",
        VerifiedClipboardError::MissingFocus | VerifiedClipboardError::MissingSerial => {
            "focus the editor and try again"
        }
        VerifiedClipboardError::Cancelled => "operation cancelled",
        VerifiedClipboardError::Replaced => "clipboard changed during transfer",
        VerifiedClipboardError::Deadline => "clipboard did not respond in time",
        VerifiedClipboardError::TooLarge => "clipboard artwork is too large",
        VerifiedClipboardError::InvalidText => "clipboard format is not supported",
        VerifiedClipboardError::Transfer(_) => "clipboard transfer failed",
    }
}

#[derive(Clone)]
struct Operation {
    serial: u64,
    origin: Observed,
    generation: u64,
    transform_generation: u64,
    tool: Tool,
    cut: Option<CutReceipt>,
}
#[derive(Default)]
pub struct ClipboardUi {
    pub backend: Option<VerifiedClipboardHandle>,
    serial: u64,
    active: Option<Operation>,
    task: Option<Task<()>>,
    /// The active operation's queued engine command, withdrawn on cancel.
    queued: Option<lasercraft::session::Canceller>,
    activation_subscription: Option<Subscription>,
    keystroke_subscription: Option<Subscription>,
    /// The focused text field when a menu opened, to send Edit commands to.
    pub menu_input: Option<FocusHandle>,
    pub pointer: Option<lasercraft::model::Point>,
}
impl Drop for ClipboardUi {
    fn drop(&mut self) {
        if let Some(queued) = &self.queued {
            queued.cancel();
        }
        if let Some(backend) = &self.backend {
            backend.cancel();
        }
    }
}

impl Studio {
    pub fn install_clipboard_window_guard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.clipboard.keystroke_subscription.is_none() {
            let view = cx.weak_entity();
            let owner = window.window_handle();
            self.clipboard.keystroke_subscription =
                Some(cx.intercept_keystrokes(move |_, window, cx| {
                    // GPUI invokes this before binding/action resolution, including
                    // consumed Tab/Shift+Tab. Raw key capture cannot cover those.
                    let own_window = window.window_handle() == owner;
                    let _ = view.update(cx, |studio, cx| {
                        if studio.clipboard_before_keystroke(own_window) {
                            cx.notify();
                        }
                    });
                }));
        }
        if self.clipboard.activation_subscription.is_none() {
            self.clipboard.activation_subscription =
                Some(cx.observe_window_activation(window, |studio, window, cx| {
                    // This observer runs in the platform active-status callback, before
                    // the next render. Returning focus cannot revive the old serial.
                    if !window.is_window_active() && studio.cancel_clipboard() {
                        cx.notify();
                    }
                }));
        }
    }
    fn clipboard_before_keystroke(&mut self, own_window: bool) -> bool {
        own_window && self.cancel_clipboard()
    }
    fn clipboard_window_current(
        &mut self,
        operation: &Operation,
        window: &Window,
        cx: &App,
        published: bool,
    ) -> bool {
        self.admit_clipboard_completion(
            operation,
            window.is_window_active(),
            self.editor_input_focused(window, cx),
            published,
        )
    }
    fn admit_clipboard_completion(
        &mut self,
        operation: &Operation,
        window_active: bool,
        input_focused: bool,
        published: bool,
    ) -> bool {
        if self.clipboard_current(operation) && window_active && !input_focused {
            return true;
        }
        self.clipboard_error(
            operation.serial,
            if published && operation.cut.is_some() {
                "Copied, not cut; editor focus or design changed"
            } else {
                "Clipboard operation cancelled; artwork retained"
            }
            .into(),
        );
        false
    }
    pub fn focused_editor_input(&self, window: &Window, cx: &App) -> Option<FocusHandle> {
        self.setup_inputs
            .iter()
            .flatten()
            .chain(self.processing_inputs.iter().flatten())
            .chain(self.primitive_inputs.iter().flatten())
            .chain(self.transform_inputs.iter().flatten())
            .chain(self.planning_inputs.iter().flatten())
            .chain(self.text_inputs.iter().flatten())
            .chain(self.text_font_search_input.iter())
            .chain(self.material_search_input.iter())
            .chain(self.rename_input.iter())
            .chain(self.sheets.input.iter())
            .chain(self.object_tree.input.iter())
            .map(|input| input.read(cx).focus_handle(cx))
            .chain(
                self.text_content_input
                    .iter()
                    .map(|input| input.read(cx).focus_handle(cx)),
            )
            .find(|focus| focus.is_focused(window))
    }
    pub fn clipboard_enabled(&self, command: Command) -> bool {
        self.clipboard.backend.is_some()
            && self.composition_blocker().is_none()
            && (command == Command::Paste || !self.selection.observed.targets.is_empty())
    }
    fn clipboard_current(&self, operation: &Operation) -> bool {
        self.clipboard
            .active
            .as_ref()
            .is_some_and(|active| active.serial == operation.serial)
            && operation.serial == self.clipboard.serial
            && operation.origin == self.selection.observed
            && operation.origin.document_id == self.metadata.document_id
            && operation.origin.revision == self.metadata.revision
            && operation.generation == self.generation
            && operation.transform_generation == self.transform_edit_generation
            && operation.tool == self.drawing.tool
            && self.composition_blocker().is_none()
    }
    fn retire_cut(&self, cut: &CutReceipt) {
        // Queued retirement of this exact ticket only; a newer Cut holds another
        // ticket, and local callback authority is already gone.
        let metadata = self.handle.editor().metadata.clone();
        let _ = self.handle.submit_clipboard(
            CommandRequest {
                command: cmd::Command::CancelCutFragment(cmd::ClipboardCancelArgs {
                    ticket: cut.ticket.clone(),
                }),
                expected_document_id: Some(metadata.document_id),
                expected_revision: Some(metadata.revision),
                discard_document_id: None,
            },
            None,
        );
    }
    pub fn cancel_clipboard(&mut self) -> bool {
        let Some(operation) = self.clipboard.active.take() else {
            return false;
        };
        self.clipboard.serial = self.clipboard.serial.wrapping_add(1);
        self.clipboard.task.take();
        if let Some(queued) = self.clipboard.queued.take() {
            queued.cancel();
        }
        if let Some(backend) = &self.clipboard.backend {
            backend.cancel();
        }
        if let Some(cut) = &operation.cut {
            self.retire_cut(cut);
        }
        self.message = Notice::done("Clipboard operation cancelled; artwork retained");
        true
    }
    pub fn reconcile_clipboard(&mut self) {
        if self
            .clipboard
            .active
            .as_ref()
            .is_some_and(|op| !self.clipboard_current(op))
        {
            self.cancel_clipboard();
        }
    }
    fn clipboard_request(&self, command: cmd::Command, origin: &Observed) -> CommandRequest {
        CommandRequest {
            command,
            expected_document_id: Some(origin.document_id.clone()),
            expected_revision: Some(origin.revision),
            discard_document_id: None,
        }
    }
    fn clipboard_error(&mut self, serial: u64, message: String) {
        if self
            .clipboard
            .active
            .as_ref()
            .is_none_or(|op| op.serial != serial)
        {
            return;
        }
        if let Some(operation) = self.clipboard.active.take()
            && let Some(cut) = operation.cut
        {
            self.retire_cut(&cut);
        }
        self.message = Notice::error(message);
    }
    pub fn clipboard_command(
        &mut self,
        command: Command,
        placement: PastePlacement,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A new explicit operation retires the old callback; none are queued.
        self.cancel_clipboard();
        self.clipboard.task.take();
        self.install_clipboard_window_guard(window, cx);
        if !window.is_window_active() || self.editor_input_focused(window, cx) {
            self.message = Notice::info("Focus the canvas before copying or pasting artwork");
            return;
        }
        if let Some(reason) = self.composition_blocker() {
            self.message = Notice::info(reason);
            return;
        }
        if self.clipboard.backend.is_none() {
            self.message = Notice::error("Clipboard is unavailable");
            return;
        }
        if !self.clipboard_enabled(command) {
            self.message = Notice::info("Select artwork to copy or cut");
            return;
        }
        let backend = self.clipboard.backend.as_ref().unwrap().clone();
        let origin = self.selection.observed.clone();
        self.clipboard.serial = self.clipboard.serial.wrapping_add(1);
        let mut operation = Operation {
            serial: self.clipboard.serial,
            origin: origin.clone(),
            generation: self.generation,
            transform_generation: self.transform_edit_generation,
            tool: self.drawing.tool,
            cut: None,
        };
        if command == Command::Paste {
            let context = self.handle.submit_clipboard_context();
            self.clipboard.active = Some(operation.clone());
            self.message = Notice::progress("Reading clipboard…");
            self.clipboard.task = Some(cx.spawn_in(window, async move |view, cx| {
                let context = match context.recv().await {
                    None => Err("Lasercraft stopped; artwork was not pasted".to_owned()),
                    Some(Err(error)) => Err(error.message),
                    Some(Ok(context))
                        if context.session.document_id != operation.origin.document_id
                            || context.session.revision != operation.origin.revision
                            || context.guard.selection_epoch != operation.origin.epoch =>
                    {
                        Err("Design or selection changed; try Paste again".to_owned())
                    }
                    Some(Ok(context)) => Ok(context),
                };
                let context = match context {
                    Ok(context) => context,
                    Err(error) => {
                        let _ = view.update(cx, |studio, cx| {
                            studio.clipboard_error(operation.serial, error);
                            cx.notify();
                        });
                        return;
                    }
                };
                let read = backend.read_current(TRANSPORT_LIMIT, DEADLINE);
                let result = match read.await {
                    Err(error) => Err(format!("Paste failed: {}", transport_error(&error))),
                    Ok(bytes) => {
                        cx.background_executor()
                            .spawn(async move {
                                let bytes = decode_envelope(&bytes)?;
                                ClipboardFragment::decode(&bytes, &context.fonts)
                                    .map_err(|e| e.to_string())
                            })
                            .await
                    }
                };
                let pasted = view
                    .update_in(cx, |studio, window, cx| {
                        if !studio.clipboard_window_current(&operation, window, cx, false) {
                            cx.notify();
                            return None;
                        }
                        match result {
                            Err(error) => {
                                studio.clipboard_error(operation.serial, error);
                                cx.notify();
                                None
                            }
                            Ok(fragment) => {
                                let pasted = studio.handle.submit_clipboard(
                                    studio.clipboard_request(
                                        paste(placement, context.guard),
                                        &operation.origin,
                                    ),
                                    Some(fragment),
                                );
                                studio.clipboard.queued = Some(pasted.canceller());
                                Some(pasted)
                            }
                        }
                    })
                    .ok()
                    .flatten();
                let Some(pasted) = pasted else {
                    return;
                };
                let reply = pasted.recv().await;
                let _ = view.update(cx, |studio, cx| {
                    studio.clipboard.active = None;
                    studio.clipboard.queued = None;
                    studio.finish_clipboard_reply(reply, false);
                    cx.notify();
                });
            }));
            return;
        }
        let capture = self.handle.submit_capture_clipboard(
            command == Command::Cut,
            (origin.document_id.clone(), origin.revision),
            origin.targets.clone(),
            origin.epoch,
        );
        self.clipboard.active = Some(operation.clone());
        self.message = if command == Command::Cut {
            Notice::progress("Copying before Cut…")
        } else {
            Notice::progress("Copying artwork…")
        };
        self.clipboard.task = Some(cx.spawn_in(window, async move |view, cx| {
            let capture = match capture.recv().await {
                None => Err("Lasercraft stopped; artwork was not copied or cut".to_owned()),
                Some(Err(error)) => Err(error.message),
                Some(Ok(capture)) => Ok(capture),
            };
            // Cancellation retires the Cut ticket the active operation holds.
            let capture = view
                .update(cx, |studio, cx| match capture {
                    Err(error) => {
                        studio.clipboard_error(operation.serial, error);
                        cx.notify();
                        None
                    }
                    Ok(capture) => {
                        operation.cut = capture.cut.clone();
                        match studio.clipboard.active.as_mut() {
                            Some(active) if active.serial == operation.serial => {
                                active.cut = capture.cut.clone();
                                Some(capture)
                            }
                            _ => {
                                if let Some(cut) = &capture.cut {
                                    studio.retire_cut(cut);
                                }
                                None
                            }
                        }
                    }
                })
                .ok()
                .flatten();
            let Some(capture) = capture else {
                return;
            };
            let encoded = cx
                .background_executor()
                .spawn(async move {
                    let bytes = capture.fragment.encode().map_err(|e| e.to_string())?;
                    envelope(&bytes)
                })
                .await;
            let publication = view
                .update_in(cx, |studio, window, cx| {
                    if !studio.clipboard_window_current(&operation, window, cx, false) {
                        cx.notify();
                        return None;
                    }
                    match encoded {
                        Err(error) => {
                            studio.clipboard_error(operation.serial, error);
                            cx.notify();
                            None
                        }
                        Ok((text, digest)) => {
                            let length = text.len();
                            // Reservation occurs now, on the same event loop as the origin check.
                            Some((backend.publish(text, DEADLINE), length, digest))
                        }
                    }
                })
                .ok()
                .flatten();
            let Some((publication, length, digest)) = publication else {
                return;
            };
            let result = publication.await;
            let _ = view.update_in(cx, |studio, window, cx| {
                if !studio.clipboard_window_current(&operation, window, cx, result.is_ok()) {
                    cx.notify();
                    return;
                }
                match result {
                    Err(error) => studio.clipboard_error(
                        operation.serial,
                        format!("Copy failed; artwork retained: {}", transport_error(&error)),
                    ),
                    Ok(publication) => studio.finish_clipboard_publication(
                        &operation,
                        &backend,
                        publication,
                        length,
                        &digest,
                        cx,
                    ),
                }
                cx.notify();
            });
        }));
    }
    fn finish_clipboard_publication(
        &mut self,
        operation: &Operation,
        backend: &VerifiedClipboardHandle,
        publication: ClipboardPublication,
        length: usize,
        digest: &str,
        cx: &mut Context<Self>,
    ) {
        if !self.clipboard_current(operation) {
            self.clipboard_error(
                operation.serial,
                "Copied, not cut; design or selection changed".into(),
            );
            return;
        }
        if publication.byte_length != length || publication.transport_sha256 != digest {
            self.clipboard_error(
                operation.serial,
                "Copy could not be verified; artwork retained".into(),
            );
            return;
        }
        let Some(cut) = &operation.cut else {
            self.clipboard.active = None;
            self.message = Notice::done("Artwork copied");
            return;
        };
        let request = self.clipboard_request(
            cmd::Command::CommitCutFragment(cmd::ClipboardCommitArgs {
                ticket: cut.ticket.clone(),
                digest: cut.digest.clone(),
            }),
            &operation.origin,
        );
        // No yield, task dispatch or background admission between the backend's
        // calling-loop authority check and the commit: an idle engine applies it
        // now; a busy one drops it, unless it had already started it.
        if !backend.is_current(&publication) {
            self.clipboard_error(
                operation.serial,
                "Copied, not cut; clipboard changed".into(),
            );
            return;
        }
        self.clipboard.active = None;
        let mut queued = self.handle.submit_clipboard(request, None);
        if let Some(reply) = queued.try_take() {
            self.finish_cut(cut, reply);
            return;
        }
        queued.cancel();
        let cut = cut.clone();
        cx.spawn(async move |view, cx| {
            let reply = queued.recv().await;
            let _ = view.update(cx, |studio, cx| {
                studio.finish_cut(&cut, reply);
                cx.notify();
            });
        })
        .detach();
    }
    fn finish_cut(&mut self, cut: &CutReceipt, reply: Option<LiveReply>) {
        if reply.as_ref().is_none_or(|reply| !reply.ok) {
            self.retire_cut(cut);
        }
        self.finish_clipboard_reply(reply, true);
    }
    fn finish_clipboard_reply(&mut self, reply: Option<LiveReply>, cut: bool) {
        self.message = match reply {
            None => Notice::warning(if cut {
                "Copied, not cut; Lasercraft is busy"
            } else {
                "Lasercraft is busy; artwork was not pasted"
            }),
            Some(reply) if !reply.ok => Notice::error(format!(
                "{}{}",
                if cut {
                    "Copied, not cut; "
                } else {
                    "Paste failed: "
                },
                reply.error.unwrap_or_else(|| "edit refused".into())
            )),
            Some(reply) => {
                let mismatch = reply
                    .result
                    .as_ref()
                    .and_then(|r| r.get("material_context_mismatch"))
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(false);
                Notice::done(if cut {
                    "Artwork cut"
                } else if mismatch {
                    "Artwork pasted; original settings retained from another material"
                } else {
                    "Artwork pasted"
                })
            }
        };
        self.refresh();
    }
    pub fn open_artwork_context(
        &mut self,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(reason) = self.composition_blocker() {
            self.message = Notice::info(reason);
            cx.notify();
            return;
        }
        let Some(layout) = current_layout(&self.drawing_layout) else {
            return;
        };
        let absolute = (f32::from(position.x), f32::from(position.y));
        if !layout.contains(absolute) {
            return;
        }
        let local = (absolute.0 - layout.origin.0, absolute.1 - layout.origin.1);
        // Use the same mixed-artwork hit geometry as ordinary canvas selection.
        let hit = self
            .document
            .shapes
            .iter()
            .rev()
            .find(|shape| {
                topmost_line_hit(std::slice::from_ref(*shape), local, layout.scale, 5.).is_some()
            })
            .map(Shape::id);
        if let Some(id) = hit {
            let selected = lasercraft::controller::resolve_target_leaf_ids(
                &self.document,
                &self.selection.observed.targets,
            )
            .is_ok_and(|ids| ids.contains(&id));
            if !selected {
                self.select_outline(id, false);
            }
            // A busy selection must not expose commands for the previous target.
            if !lasercraft::controller::resolve_target_leaf_ids(
                &self.document,
                &self.selection.observed.targets,
            )
            .is_ok_and(|ids| ids.contains(&id))
            {
                cx.notify();
                return;
            }
        }
        self.clipboard.pointer = Some(lasercraft::model::Point {
            x: f64::from(local.0 / layout.scale),
            y: f64::from(local.1 / layout.scale),
        });
        self.open_editor_menu(EditorMenu::ArtworkContext, position, window, cx);
    }
    pub fn clipboard_menu_command(
        &mut self,
        command: Command,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.editor_menu = None;
        if let Some(focus) = self.clipboard.menu_input.take() {
            self.cancel_clipboard();
            focus.focus(window, cx);
            match command {
                Command::Copy => focus.dispatch_action(&gpui_kit::base::input::Copy, window, cx),
                Command::Cut => focus.dispatch_action(&gpui_kit::base::input::Cut, window, cx),
                Command::Paste => focus.dispatch_action(&Paste, window, cx),
            }
        } else {
            let placement = self
                .clipboard
                .pointer
                .take()
                .map_or(PastePlacement::Ordinary, |position| {
                    PastePlacement::Pointer { position }
                });
            if let Some(focus) = &self.drawing_focus {
                focus.focus(window, cx);
            }
            self.clipboard_command(command, placement, window, cx);
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{Operation, PREFIX, TRANSPORT_LIMIT, decode_envelope, envelope, paste};
    use crate::cmd;
    use crate::notice_ui::Notice;
    use crate::{Scene, Studio, Tool};
    use lasercraft::clipboard::{ClipboardFragment, PastePlacement};
    use sha2::{Digest, Sha256};

    fn pending_cut(studio: &mut Studio) -> Operation {
        studio.select_outline(studio.document.shapes[0].id(), false);
        let origin = studio.selection.observed.clone();
        let captured = studio
            .handle
            .submit_capture_clipboard(
                true,
                (origin.document_id.clone(), origin.revision),
                origin.targets.clone(),
                origin.epoch,
            )
            .wait()
            .unwrap()
            .unwrap();
        studio.clipboard.serial += 1;
        let op = Operation {
            serial: studio.clipboard.serial,
            origin,
            generation: studio.generation,
            transform_generation: studio.transform_edit_generation,
            tool: studio.drawing.tool,
            cut: captured.cut,
        };
        studio.clipboard.active = Some(op.clone());
        op
    }
    #[test]
    fn portable_envelope_is_exact_strict_and_derived_from_container_limit() {
        assert_eq!(TRANSPORT_LIMIT, PREFIX.len() + 50_331_648);
        for bytes in [b"a".as_slice(), b"ab", b"abc", &[0, 255, 0, 128]] {
            let (encoded, digest) = envelope(bytes).unwrap();
            assert_eq!(decode_envelope(encoded.as_bytes()).unwrap(), bytes);
            assert_eq!(digest, format!("{:x}", Sha256::digest(encoded.as_bytes())));
        }
        for invalid in [
            "foreign text",
            "LASERCRAFT-ARTWORK/2\nYWJj",
            "LASERCRAFT-ARTWORK/1\nYWJj\n",
            "LASERCRAFT-ARTWORK/1\n!!!!",
        ] {
            assert!(decode_envelope(invalid.as_bytes()).is_err());
        }
        let oversized = vec![0; super::MAX_ARTWORK_BYTES + 1];
        assert!(envelope(&oversized).is_err());
        let oversized = vec![b'A'; TRANSPORT_LIMIT + 1];
        assert!(decode_envelope(&oversized).is_err());
    }
    #[test]
    fn cancellation_preserves_source_and_retires_exact_cut_ticket() {
        let mut studio = Studio::new_with_fixture(true);
        let op = pending_cut(&mut studio);
        let before = studio.handle.editor_snapshot();
        assert!(studio.clipboard_current(&op));
        assert!(studio.cancel_clipboard());
        assert_eq!(studio.handle.editor_snapshot(), before);
        assert!(!studio.clipboard_current(&op));
        let cut = op.cut.unwrap();
        let reply = studio
            .handle
            .submit_clipboard(
                studio.clipboard_request(
                    cmd::Command::CommitCutFragment(cmd::ClipboardCommitArgs {
                        ticket: cut.ticket.clone(),
                        digest: cut.digest.clone(),
                    }),
                    &op.origin,
                ),
                None,
            )
            .wait()
            .unwrap();
        assert!(!reply.ok);
        assert_eq!(studio.handle.editor_snapshot(), before);
    }
    #[test]
    fn obsolete_callback_cannot_retire_newer_cut_or_overwrite_feedback() {
        let mut studio = Studio::new_with_fixture(true);
        let first = pending_cut(&mut studio);
        studio.cancel_clipboard();
        let second = pending_cut(&mut studio);
        studio.message = Notice::warning("New operation");
        studio.clipboard_error(first.serial, "Old error".into());
        assert!(studio.clipboard_current(&second));
        assert_eq!(studio.message, "New operation");
        let cut = second.cut.as_ref().unwrap();
        let reply = studio
            .handle
            .submit_clipboard(
                studio.clipboard_request(
                    cmd::Command::CommitCutFragment(cmd::ClipboardCommitArgs {
                        ticket: cut.ticket.clone(),
                        digest: cut.digest.clone(),
                    }),
                    &second.origin,
                ),
                None,
            )
            .wait()
            .unwrap();
        assert!(reply.ok, "{:?}", reply.error);
    }
    #[test]
    fn gui_origin_rejects_scene_tool_draft_generation_and_selection_changes() {
        for change in 0..5 {
            let mut studio = Studio::new_with_fixture(true);
            let op = pending_cut(&mut studio);
            let before = studio.handle.document();
            match change {
                0 => studio.scene = Scene::Preview,
                1 => studio.drawing.tool = Tool::Rectangle,
                2 => studio.transform_edit_generation += 1,
                3 => studio.generation += 1,
                _ => studio.selection.observed.epoch += 1,
            }
            assert!(!studio.clipboard_current(&op));
            studio.reconcile_clipboard();
            assert!(studio.clipboard.active.is_none());
            assert_eq!(studio.handle.document(), before);
        }
    }
    #[test]
    fn publication_failure_and_busy_reply_leave_artwork_and_no_deferred_cut() {
        let mut studio = Studio::new_with_fixture(true);
        let op = pending_cut(&mut studio);
        let before = studio.handle.editor_snapshot();
        studio.clipboard_error(op.serial, "Copy failed; artwork retained: Deadline".into());
        assert_eq!(studio.handle.editor_snapshot(), before);
        assert!(studio.clipboard.active.is_none());
        studio.finish_clipboard_reply(None, true);
        assert_eq!(studio.message, "Copied, not cut; Lasercraft is busy");
        assert_eq!(studio.handle.editor_snapshot(), before);
    }
    #[test]
    fn portable_native_paste_reply_selects_fresh_roots_and_history_restores_selection() {
        let mut studio = Studio::new_with_fixture(true);
        studio.select_outline(studio.document.shapes[0].id(), false);
        let origin = studio.selection.observed.clone();
        let captured = studio
            .handle
            .submit_capture_clipboard(
                false,
                (origin.document_id.clone(), origin.revision),
                origin.targets.clone(),
                origin.epoch,
            )
            .wait()
            .unwrap()
            .unwrap();
        let original = studio.handle.editor_snapshot();
        let context = studio
            .handle
            .submit_clipboard_context()
            .wait()
            .unwrap()
            .unwrap();
        let (text, _) = envelope(&captured.fragment.encode().unwrap()).unwrap();
        let decoded =
            ClipboardFragment::decode(&decode_envelope(text.as_bytes()).unwrap(), &context.fonts)
                .unwrap();
        let reply = studio
            .handle
            .submit_clipboard(
                studio.clipboard_request(paste(PastePlacement::Ordinary, context.guard), &origin),
                Some(decoded),
            )
            .wait();
        studio.finish_clipboard_reply(reply, false);
        assert_eq!(studio.message, "Artwork pasted");
        assert_eq!(studio.document.shapes.len(), original.0.shapes.len() + 1);
        assert_ne!(studio.selection.observed.targets, origin.targets);
        let pasted = studio.document.clone();
        studio.undo();
        assert_eq!(studio.document, original.0);
        assert_eq!(studio.selection.observed.targets, origin.targets);
        studio.redo();
        assert_eq!(studio.document, pasted);
    }
    #[cfg(unix)]
    #[test]
    fn cancelling_the_operation_withdraws_a_paste_queued_behind_a_busy_editor() {
        let mut studio = Studio::new_with_fixture(true);
        studio.select_outline(studio.document.shapes[0].id(), false);
        let origin = studio.selection.observed.clone();
        let captured = studio
            .handle
            .submit_capture_clipboard(
                false,
                (origin.document_id.clone(), origin.revision),
                origin.targets.clone(),
                origin.epoch,
            )
            .wait()
            .unwrap()
            .unwrap();
        let context = studio
            .handle
            .submit_clipboard_context()
            .wait()
            .unwrap()
            .unwrap();
        let (text, _) = envelope(&captured.fragment.encode().unwrap()).unwrap();
        let decoded =
            ClipboardFragment::decode(&decode_envelope(text.as_bytes()).unwrap(), &context.fonts)
                .unwrap();
        let original = studio.handle.editor_snapshot();
        studio.clipboard.serial += 1;
        studio.clipboard.active = Some(Operation {
            serial: studio.clipboard.serial,
            origin: origin.clone(),
            generation: studio.generation,
            transform_generation: studio.transform_edit_generation,
            tool: studio.drawing.tool,
            cut: None,
        });
        let held = crate::tests::hold_selection_session(&studio);
        let pasted = studio.handle.submit_clipboard(
            studio.clipboard_request(paste(PastePlacement::Ordinary, context.guard), &origin),
            Some(decoded),
        );
        studio.clipboard.queued = Some(pasted.canceller());
        assert!(studio.cancel_clipboard());
        crate::tests::release_selection_session(held);
        assert!(pasted.wait().is_none(), "a withdrawn paste must not apply");
        assert_eq!(studio.handle.editor_snapshot().0, original.0);
    }
    #[test]
    fn completion_checks_live_focus_before_render_and_never_revives_after_return() {
        // Adapter regression: inject the actual callback's Window observations,
        // deliberately without render/reconcile; no native focus proof claimed.
        for (active, input) in [(false, false), (true, true)] {
            let mut studio = Studio::new_with_fixture(true);
            let op = pending_cut(&mut studio);
            let before = studio.handle.editor_snapshot();
            assert!(studio.clipboard_current(&op));
            assert!(!studio.admit_clipboard_completion(&op, active, input, true));
            assert_eq!(
                studio.message,
                "Copied, not cut; editor focus or design changed"
            );
            assert_eq!(studio.handle.editor_snapshot(), before);
            assert!(!studio.admit_clipboard_completion(&op, true, false, true));
            let cut = op.cut.as_ref().unwrap();
            let reply = studio
                .handle
                .submit_clipboard(
                    studio.clipboard_request(
                        cmd::Command::CommitCutFragment(cmd::ClipboardCommitArgs {
                            ticket: cut.ticket.clone(),
                            digest: cut.digest.clone(),
                        }),
                        &op.origin,
                    ),
                    None,
                )
                .wait()
                .unwrap();
            assert!(!reply.ok);
            assert_eq!(studio.handle.editor_snapshot(), before);
        }
        let mut studio = Studio::new_with_fixture(true);
        let op = pending_cut(&mut studio);
        // Platform activation/pointer/key capture invoke this before a frame;
        // a loss and return between two frames cannot recreate its authority.
        assert!(!studio.clipboard_before_keystroke(false));
        assert!(
            studio.clipboard_current(&op),
            "another window cannot cancel this operation"
        );
        assert!(studio.clipboard_before_keystroke(true));
        assert!(!studio.admit_clipboard_completion(&op, true, false, true));
    }
}
