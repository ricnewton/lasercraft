//! Native navigation within a design. The session owns sheets and all edits.
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]
use super::*;
use lasercraft::controller::SheetSummary;
gpui::actions!(sheet_tabs, [SheetNext, SheetPrevious]);
pub(super) fn key_bindings() -> [KeyBinding; 2] {
    [
        KeyBinding::new("tab", SheetNext, Some("SheetDialog")),
        KeyBinding::new("shift-tab", SheetPrevious, Some("SheetDialog")),
    ]
}

#[derive(Default)]
pub(super) struct SheetTabsUi {
    binding: Option<(String, u64)>,
    pub(super) tabs: Vec<SheetSummary>,
    scroll: ScrollHandle,
    revealed: Option<(String, u64, usize)>,
    tab_focus: std::collections::HashMap<(String, u64), FocusHandle>,
    restore_focus: Option<SheetFocusRequest>,
    pub(super) dialog: Option<SheetDialog>,
    dialog_focus: Option<FocusHandle>,
    controls: Vec<FocusHandle>,
    pub(super) input: Option<Entity<InputState>>,
    subscription: Option<Subscription>,
    overview: Vec<(SheetSummary, Geometry)>,
    overview_scroll: ScrollHandle,
    overview_loading: bool,
    menu_anchor: Point<Pixels>,
    dialog_generation: u64,
    pending: Option<PendingSheetControl>,
    /// The pending control's engine command, until its reply is applied.
    queued: Option<QueuedSheet>,
    pending_serial: u64,
    input_subscription: Option<Subscription>,
    activation_subscription: Option<Subscription>,
}

struct SheetFocusRequest {
    document_id: String,
    revision: u64,
    sheet_id: u64,
    generation: u64,
    dialog_generation: u64,
}
impl SheetFocusRequest {
    fn matches(&self, metadata: &SessionMetadata) -> bool {
        self.document_id == metadata.document_id
            && self.revision == metadata.revision
            && self.sheet_id == metadata.active_sheet_id
    }
}

pub(super) struct SheetDialog {
    origin: SessionMetadata,
    generation: u64,
    kind: DialogKind,
    error: Option<String>,
    can_restore: bool,
}

#[derive(Clone)]
enum DialogKind {
    Menu(u64),
    Rename { id: u64, value: String },
    Delete(u64),
    Overview,
}

#[derive(Clone)]
struct OverviewRequest {
    document_id: String,
    revision: u64,
    generation: u64,
}

#[derive(Clone, Copy)]
enum SheetControl {
    Switch(u64),
    Add,
    Rename(u64),
    Menu(u64),
    Overview,
    Navigate { from: u64, key: &'static str },
}

const SHEET_WAITING: &str = "Waiting to change sheet…";

#[derive(Debug)]
enum SheetFailure {
    /// The engine has not answered yet.
    Waiting,
    Refused(String),
}
impl SheetFailure {
    fn message(self) -> String {
        match self {
            Self::Waiting => SHEET_WAITING.into(),
            Self::Refused(message) => message,
        }
    }
}

fn sheet_reply(reply: LiveReply) -> Result<LiveReply, SheetFailure> {
    if reply.ok {
        Ok(reply)
    } else {
        Err(SheetFailure::Refused(
            reply.error.unwrap_or_else(|| "Sheet action failed".into()),
        ))
    }
}

type Guarded<T> = lasercraft::session::Queued<Result<T, lasercraft::automation::ActionError>>;

/// A sheet mutation or dialog read waiting on the engine.
enum QueuedSheet {
    Mutation(Guarded<LiveReply>),
    Open(Guarded<lasercraft::session::SheetNavigationSnapshot>),
}
impl QueuedSheet {
    fn cancel(&self) {
        match self {
            Self::Mutation(queued) => queued.cancel(),
            Self::Open(queued) => queued.cancel(),
        }
    }
}

#[derive(Clone)]
struct PendingSheetControl {
    serial: u64,
    origin: SessionMetadata,
    intent: SheetIntent,
    selection: Observed,
    generation: u64,
    dialog_generation: u64,
    tool: Tool,
}

enum SheetDispatch {
    Complete(SheetControlEffect),
    Deferred(u64),
    Refused,
}

#[derive(Clone)]
struct SheetIntent {
    operation: SheetOperation,
    owner: Option<u64>,
}
#[derive(Clone)]
enum SheetOperation {
    Mutation {
        action: &'static str,
        arguments: serde_json::Value,
    },
    Open(DialogKind),
    OverviewLoad,
}
struct NavigationSnapshot {
    metadata: SessionMetadata,
    pub(super) tabs: Vec<SheetSummary>,
    can_restore: bool,
}
enum SheetControlEffect {
    Complete,
    Open(Box<SheetOpenEffect>),
}
struct SheetOpenEffect {
    kind: DialogKind,
    snapshot: NavigationSnapshot,
    continuation: PendingSheetControl,
}
enum SheetRetry {
    Waiting,
    Complete(SheetControlEffect),
    Done,
}

impl SheetDialog {
    fn actions(&self, tabs: &[SheetSummary]) -> Vec<(&'static str, &'static str, bool)> {
        match self.kind {
            DialogKind::Rename { .. } => {
                vec![("Save name", "apply", true), ("Cancel", "close", true)]
            }
            DialogKind::Delete(_) => vec![
                ("Delete sheet", "confirm-delete", true),
                ("Cancel", "close", true),
            ],
            DialogKind::Overview => vec![("Done", "close", true)],
            DialogKind::Menu(id) => {
                let index = tabs.iter().position(|tab| tab.id == id);
                vec![
                    ("Rename", "rename", index.is_some()),
                    ("Duplicate", "duplicate", index.is_some()),
                    ("Move left", "left", index.is_some_and(|index| index > 0)),
                    (
                        "Move right",
                        "right",
                        index.is_some_and(|index| index + 1 < tabs.len()),
                    ),
                    ("Delete sheet", "delete", index.is_some() && tabs.len() > 1),
                    ("Restore deleted sheet", "restore", self.can_restore),
                    ("Cancel", "close", true),
                ]
            }
        }
    }
}

fn next_control(current: Option<usize>, reverse: bool, count: usize) -> usize {
    if count == 0 {
        return 0;
    }
    match current {
        Some(index) if reverse => (index + count - 1) % count,
        Some(index) => (index + 1) % count,
        None => 0,
    }
}

impl SheetTabsUi {
    fn stage_delete_confirmation(&mut self, dialog: SheetDialog, id: u64) -> usize {
        self.dialog = Some(SheetDialog {
            kind: DialogKind::Delete(id),
            ..dialog
        });
        1 // Cancel is the rendered confirmation's safe initial focus.
    }

    fn owns_dialog(&self, origin: &SessionMetadata, generation: u64) -> bool {
        self.dialog.as_ref().is_some_and(|dialog| {
            dialog.generation == generation
                && dialog.origin.document_id == origin.document_id
                && dialog.origin.revision == origin.revision
        })
    }

    fn finish_overview(
        &mut self,
        request: &OverviewRequest,
        result: Result<Vec<(SheetSummary, Geometry)>, String>,
    ) -> bool {
        let Some(dialog) = self.dialog.as_mut() else {
            return false;
        };
        if !matches!(dialog.kind, DialogKind::Overview)
            || dialog.generation != request.generation
            || dialog.origin.document_id != request.document_id
            || dialog.origin.revision != request.revision
        {
            return false;
        }
        match result {
            Ok(overview) => self.overview = overview,
            Err(error) => dialog.error = Some(error),
        }
        self.overview_loading = false;
        true
    }

    fn current(&self, metadata: &SessionMetadata) -> bool {
        self.binding.as_ref() == Some(&(metadata.document_id.clone(), metadata.revision))
    }
    fn renderable(&self, metadata: &SessionMetadata) -> bool {
        self.current(metadata)
            && self.tabs.iter().all(|tab| {
                self.tab_focus
                    .contains_key(&(metadata.document_id.clone(), tab.id))
            })
    }
    fn dialog_renderable(&self) -> bool {
        let Some(dialog) = self.dialog.as_ref() else {
            return false;
        };
        let required_controls = if matches!(dialog.kind, DialogKind::Overview) {
            self.overview.len().saturating_add(1)
        } else {
            dialog.actions(&self.tabs).len()
        };
        self.dialog_focus.is_some()
            && (!matches!(dialog.kind, DialogKind::Rename { .. }) || self.input.is_some())
            && self.controls.len() >= required_controls
    }
    fn observe(
        &mut self,
        (metadata, tabs): (SessionMetadata, Vec<SheetSummary>),
        current: &SessionMetadata,
    ) {
        if metadata.document_id == current.document_id && metadata.revision == current.revision {
            self.binding = Some((metadata.document_id, metadata.revision));
            self.tabs = tabs;
        } else {
            // The editor snapshot may still be old, but its cached tabs cannot
            // survive this change.
            self.binding = None;
            self.tabs.clear();
        }
    }

    pub(super) fn dismiss_stale(&mut self, metadata: &SessionMetadata) {
        if self.dialog.as_ref().is_some_and(|dialog| {
            dialog.origin.document_id != metadata.document_id
                || dialog.origin.revision != metadata.revision
        }) {
            self.dialog = None;
            self.input = None;
            self.subscription = None;
            self.overview.clear();
            // Do not focus a previous project's tab after an external switch.
            self.restore_focus = None;
        }
    }
}

impl Studio {
    pub(super) fn active_sheet_caption(&self) -> String {
        self.sheets
            .tabs
            .iter()
            .find(|tab| {
                self.sheets.current(&self.metadata) && tab.id == self.metadata.active_sheet_id
            })
            .map(|tab| tab.name.clone())
            .unwrap_or_else(|| "Sheet".into())
    }

    pub(super) fn refresh_sheet_tabs(&mut self, cx: &mut Context<Self>) {
        self.reconcile_pending_sheet_control();
        self.sheets.dismiss_stale(&self.metadata);
        self.sheets
            .observe(self.handle.sheet_tabs(), &self.metadata);
        if self.sheets.current(&self.metadata) {
            self.project_views.retain(|(project, sheet), _| {
                project != &self.metadata.document_id
                    || self.sheets.tabs.iter().any(|tab| tab.id == *sheet)
            });
            self.sheets.tab_focus.retain(|(project, sheet), _| {
                project != &self.metadata.document_id
                    || self.sheets.tabs.iter().any(|tab| tab.id == *sheet)
            });
        }
        for tab in &self.sheets.tabs {
            self.sheets
                .tab_focus
                .entry((self.metadata.document_id.clone(), tab.id))
                .or_insert_with(|| cx.focus_handle().tab_stop(true));
        }
        if let Some(index) = self
            .sheets
            .tabs
            .iter()
            .position(|tab| tab.id == self.metadata.active_sheet_id)
        {
            let key = (
                self.metadata.document_id.clone(),
                self.metadata.active_sheet_id,
                index,
            );
            if self.sheets.revealed.as_ref() != Some(&key) {
                self.sheets.scroll.scroll_to_item(index);
                self.sheets.revealed = Some(key);
            }
        }
        let tabs = self.handle.project_tabs();
        self.project_views
            .retain(|(id, _), _| tabs.iter().any(|tab| &tab.document_id == id));
        self.sheets
            .tab_focus
            .retain(|(id, _), _| tabs.iter().any(|tab| &tab.document_id == id));
    }

    fn sheet_blocker(&self) -> Option<&'static str> {
        self.file_action_blocker(FileAction::Save)
            .or_else(|| self.composition_blocker())
            .or_else(|| {
                (self.scene != Scene::Editor || self.canvas_gesture.is_some())
                    .then_some("Finish or cancel the current edit before changing sheets")
            })
    }

    /// Never retries with refreshed metadata. A busy or stale operation is a
    /// visible refusal, and a subsequent click is a new user intent.
    #[cfg(test)]
    fn sheet_action_at(
        &mut self,
        action: &str,
        arguments: serde_json::Value,
        origin: &SessionMetadata,
    ) -> Result<(), String> {
        self.attempt_sheet_action_at(action, arguments, origin)
            .map_err(SheetFailure::message)
    }

    #[cfg(test)]
    fn attempt_sheet_action_at(
        &mut self,
        action: &str,
        arguments: serde_json::Value,
        origin: &SessionMetadata,
    ) -> Result<(), SheetFailure> {
        if let Some(reason) = self.sheet_blocker() {
            return Err(SheetFailure::Refused(reason.into()));
        }
        let request = CommandRequest {
            command: cmd::Command::parse(action, arguments)
                .map_err(|error| SheetFailure::Refused(error.message))?,
            expected_document_id: Some(origin.document_id.clone()),
            expected_revision: Some(origin.revision),
            discard_document_id: None,
        };
        let reply = self
            .handle
            .submit(request)
            .wait()
            .ok_or(SheetFailure::Waiting)?;
        self.finish_sheet_action(reply)
    }

    /// Apply an accepted sheet mutation's reply to the editor.
    fn finish_sheet_action(&mut self, reply: LiveReply) -> Result<(), SheetFailure> {
        let reply = sheet_reply(reply)?;
        let activated = reply.session.document_id != self.metadata.document_id
            || reply.session.active_sheet_id != self.metadata.active_sheet_id;
        self.cancel_clipboard();
        self.cancel_process_intent();
        if activated {
            self.generation += 1;
        }
        self.refresh();
        // Snapshot refresh is nonblocking and may still show the old sheet.
        // Preserve the accepted reply identity until its tab can be focused.
        self.stage_sheet_focus(&reply.session);
        self.message.clear();
        Ok(())
    }

    #[cfg(test)]
    fn sheet_action(&mut self, action: &str, args: serde_json::Value) -> bool {
        match self.sheet_action_at(action, args, &self.metadata.clone()) {
            Ok(()) => true,
            Err(error) => {
                self.message = Notice::error(error);
                false
            }
        }
    }

    fn stage_sheet_focus(&mut self, metadata: &SessionMetadata) {
        self.sheets.restore_focus = Some(SheetFocusRequest {
            document_id: metadata.document_id.clone(),
            revision: metadata.revision,
            sheet_id: metadata.active_sheet_id,
            generation: self.generation,
            dialog_generation: self.sheets.dialog_generation,
        });
    }

    /// Run before building the strip. An accepted Add can precede both the
    /// editor snapshot and creation of its tab's stable focus handle.
    pub(super) fn prepare_sheet_focus(&mut self) {
        let Some(request) = self.sheets.restore_focus.as_ref() else {
            return;
        };
        if self.scene != Scene::Editor
            || self.sheet_blocker().is_some()
            || self.editor_menu.is_some()
            || self.device_connection.state.menu_open
            || request.generation != self.generation
            || request.dialog_generation != self.sheets.dialog_generation
        {
            self.sheets.restore_focus = None;
            return;
        }
        let live = self.handle.editor().metadata.clone();
        if !request.matches(&live) {
            self.sheets.restore_focus = None;
            return;
        }
        if !request.matches(&self.metadata) {
            self.refresh();
        }
    }

    fn sheet_focus_key(&self) -> Option<(String, u64)> {
        let request = self.sheets.restore_focus.as_ref()?;
        (request.matches(&self.metadata)
            && request.generation == self.generation
            && request.dialog_generation == self.sheets.dialog_generation
            && self.sheets.dialog.is_none()
            && self.scene == Scene::Editor
            && self.sheets.current(&self.metadata)
            && self
                .sheets
                .tabs
                .iter()
                .any(|tab| tab.id == request.sheet_id))
        .then(|| (request.document_id.clone(), request.sheet_id))
    }

    pub(super) fn restore_sheet_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(key) = self.sheet_focus_key() else {
            return;
        };
        // Keep the identity-bound request if this frame has not created the
        // new tab yet. Never fall back to the canvas or another sheet's handle.
        if let Some(focus) = self.sheets.tab_focus.get(&key).cloned() {
            self.sheets.restore_focus = None;
            focus.focus(window, cx);
        }
    }

    #[cfg(test)]
    fn choose_sheet(&mut self, id: u64) {
        self.sheet_action("switch_sheet", json!({"sheet_id":id}));
    }

    /// Resolve every target and argument at the original input boundary.
    fn sheet_intent(
        &self,
        origin: &SessionMetadata,
        control: SheetControl,
    ) -> Result<SheetIntent, SheetFailure> {
        let stale = || SheetFailure::Refused("Design changed; try the sheet action again".into());
        if origin.document_id != self.metadata.document_id
            || origin.revision != self.metadata.revision
        {
            return Err(stale());
        }
        let operation = match control {
            SheetControl::Switch(id) => SheetOperation::Mutation {
                action: "switch_sheet",
                arguments: json!({"sheet_id":id}),
            },
            SheetControl::Add => SheetOperation::Mutation {
                action: "add_sheet",
                arguments: json!({}),
            },
            SheetControl::Navigate { from, key } => {
                if !self.sheets.current(origin) {
                    return Err(stale());
                }
                let tabs = &self.sheets.tabs;
                let index = tabs
                    .iter()
                    .position(|tab| tab.id == from)
                    .ok_or_else(stale)?;
                let next = match key {
                    "left" => (index + tabs.len() - 1) % tabs.len(),
                    "right" => (index + 1) % tabs.len(),
                    "home" => 0,
                    _ => tabs.len() - 1,
                };
                SheetOperation::Mutation {
                    action: "switch_sheet",
                    arguments: json!({"sheet_id":tabs[next].id}),
                }
            }
            SheetControl::Rename(id) => {
                let value = self
                    .sheets
                    .tabs
                    .iter()
                    .find(|tab| tab.id == id)
                    .ok_or_else(stale)?
                    .name
                    .clone();
                SheetOperation::Open(DialogKind::Rename { id, value })
            }
            SheetControl::Menu(id) => SheetOperation::Open(DialogKind::Menu(id)),
            SheetControl::Overview => SheetOperation::Open(DialogKind::Overview),
        };
        Ok(SheetIntent {
            operation,
            owner: None,
        })
    }

    fn sheet_ticket(
        &mut self,
        origin: &SessionMetadata,
        intent: SheetIntent,
    ) -> Result<PendingSheetControl, SheetFailure> {
        let serial = self.sheets.pending_serial.checked_add(1).ok_or_else(|| {
            SheetFailure::Refused("Sheet action limit reached; reopen the design".into())
        })?;
        self.sheets.pending_serial = serial;
        Ok(PendingSheetControl {
            serial,
            origin: origin.clone(),
            intent,
            selection: self.selection.observed.clone(),
            generation: self.generation,
            dialog_generation: self.sheets.dialog_generation,
            tool: self.drawing.tool,
        })
    }

    fn pending_sheet_context_current(&self, ticket: &PendingSheetControl) -> bool {
        ticket.serial == self.sheets.pending_serial
            && ticket.origin.document_id == self.metadata.document_id
            && ticket.origin.revision == self.metadata.revision
            && ticket.origin.active_sheet_id == self.metadata.active_sheet_id
            && ticket.selection == self.selection.observed
            && ticket.generation == self.generation
            && ticket.dialog_generation == self.sheets.dialog_generation
            && ticket.tool == self.drawing.tool
            && self.scene == Scene::Editor
            && !self.workspace_close_requested
            && self.editor_menu.is_none()
            && !self.device_connection.state.menu_open
            && match ticket.intent.owner {
                Some(owner) => self.sheets.owns_dialog(&ticket.origin, owner),
                None => self.sheets.dialog.is_none(),
            }
    }

    /// Borrow only the originating dialog synchronously for native admission.
    /// It remains visible, with its draft intact, on contention or refusal.
    fn sheet_ticket_blocker(&mut self, ticket: &PendingSheetControl) -> Option<&'static str> {
        let dialog = if ticket.intent.owner.is_some() {
            self.sheets.dialog.take()
        } else {
            None
        };
        let reason = self.sheet_blocker();
        if dialog.is_some() {
            self.sheets.dialog = dialog;
        }
        reason
    }

    /// Submit the ticket's command once, then apply its reply when the engine
    /// has one; `Waiting` until then.
    fn attempt_sheet_intent(
        &mut self,
        ticket: &PendingSheetControl,
    ) -> Result<SheetControlEffect, SheetFailure> {
        if self.sheets.queued.is_none() {
            if !self.pending_sheet_context_current(ticket) {
                return Err(SheetFailure::Refused(
                    "Sheet action cancelled; design or editor changed".into(),
                ));
            }
            if let Some(reason) = self.sheet_ticket_blocker(ticket) {
                return Err(SheetFailure::Refused(reason.into()));
            }
            let origin = &ticket.origin;
            let epoch = ticket.selection.epoch;
            self.sheets.queued = Some(match &ticket.intent.operation {
                SheetOperation::Mutation { action, arguments } => {
                    let request = CommandRequest {
                        command: cmd::Command::parse(action, arguments.clone())
                            .map_err(|error| SheetFailure::Refused(error.message))?,
                        expected_document_id: Some(origin.document_id.clone()),
                        expected_revision: Some(origin.revision),
                        discard_document_id: None,
                    };
                    QueuedSheet::Mutation(self.handle.submit_sheet_activation(request, epoch))
                }
                SheetOperation::Open(_) => {
                    QueuedSheet::Open(self.handle.submit_sheet_navigation_snapshot(
                        &origin.document_id,
                        origin.revision,
                        epoch,
                    ))
                }
                SheetOperation::OverviewLoad => {
                    unreachable!("Overview reads run on the background executor")
                }
            });
        }
        self.take_sheet_reply(ticket)
            .unwrap_or(Err(SheetFailure::Waiting))
    }

    /// The ticket's reply once the engine answered. An accepted mutation
    /// applies here, even when the editor already shows its publication.
    fn take_sheet_reply(
        &mut self,
        ticket: &PendingSheetControl,
    ) -> Option<Result<SheetControlEffect, SheetFailure>> {
        let cancelled = || SheetFailure::Refused("Sheet action cancelled".into());
        let refused =
            |error: lasercraft::automation::ActionError| SheetFailure::Refused(error.message);
        Some(match self.sheets.queued.as_mut()? {
            QueuedSheet::Mutation(queued) => {
                let reply = queued.try_take()?;
                self.sheets.queued = None;
                let result = reply
                    .ok_or_else(cancelled)
                    .and_then(|reply| reply.map_err(refused))
                    .and_then(|reply| self.finish_sheet_action(reply));
                if result.is_ok() && ticket.intent.owner.is_some() {
                    self.sheets.dialog = None;
                    self.sheets.input = None;
                    self.sheets.subscription = None;
                    self.sheets.overview.clear();
                }
                result.map(|()| SheetControlEffect::Complete)
            }
            QueuedSheet::Open(queued) => {
                let reply = queued.try_take()?;
                self.sheets.queued = None;
                let SheetOperation::Open(kind) = &ticket.intent.operation else {
                    return Some(Err(cancelled()));
                };
                reply
                    .ok_or_else(cancelled)
                    .and_then(|reply| reply.map_err(refused))
                    .map(|(metadata, tabs, can_restore)| {
                        SheetControlEffect::Open(Box::new(SheetOpenEffect {
                            kind: kind.clone(),
                            snapshot: NavigationSnapshot {
                                metadata,
                                tabs,
                                can_restore,
                            },
                            continuation: ticket.clone(),
                        }))
                    })
            }
        })
    }

    fn sheet_intent_error(&mut self, ticket: &PendingSheetControl, message: String) {
        if let Some(owner) = ticket.intent.owner
            && self.sheets.owns_dialog(&ticket.origin, owner)
            && let Some(dialog) = self.sheets.dialog.as_mut()
        {
            dialog.error = Some(message.clone());
        }
        self.message = Notice::error(message);
    }

    fn begin_sheet_intent(
        &mut self,
        origin: &SessionMetadata,
        intent: SheetIntent,
    ) -> SheetDispatch {
        // Same-dispatch repetition cannot submit twice. Fresh native input
        // cancels first; any new activation is a separate intent.
        if self.sheets.pending.is_some() {
            return SheetDispatch::Refused;
        }
        let ticket = match self.sheet_ticket(origin, intent) {
            Ok(ticket) => ticket,
            Err(error) => {
                self.message = Notice::error(error.message());
                return SheetDispatch::Refused;
            }
        };
        let attempt = self.attempt_sheet_intent(&ticket);
        self.finish_sheet_intent_attempt(ticket, attempt)
    }

    fn finish_sheet_intent_attempt(
        &mut self,
        ticket: PendingSheetControl,
        attempt: Result<SheetControlEffect, SheetFailure>,
    ) -> SheetDispatch {
        match attempt {
            Ok(effect) => SheetDispatch::Complete(effect),
            Err(SheetFailure::Waiting) => {
                let serial = ticket.serial;
                if let Some(owner) = ticket.intent.owner
                    && self.sheets.owns_dialog(&ticket.origin, owner)
                    && let Some(dialog) = self.sheets.dialog.as_mut()
                {
                    dialog.error = None;
                }
                self.sheets.pending = Some(ticket);
                self.message = Notice::progress(SHEET_WAITING);
                SheetDispatch::Deferred(serial)
            }
            Err(error) => {
                self.sheet_intent_error(&ticket, error.message());
                SheetDispatch::Refused
            }
        }
    }

    fn begin_sheet_control(
        &mut self,
        origin: &SessionMetadata,
        control: SheetControl,
    ) -> SheetDispatch {
        if self.sheets.pending.is_some() {
            return SheetDispatch::Refused;
        }
        match self.sheet_intent(origin, control) {
            Ok(intent) => self.begin_sheet_intent(origin, intent),
            Err(error) => {
                self.message = Notice::error(error.message());
                SheetDispatch::Refused
            }
        }
    }

    #[cfg(test)]
    fn handle_rendered_sheet_control(
        &mut self,
        origin: &SessionMetadata,
        control: SheetControl,
    ) -> Option<SheetControlEffect> {
        match self.begin_sheet_control(origin, control) {
            SheetDispatch::Complete(effect) => Some(effect),
            _ => None,
        }
    }

    #[cfg(test)]
    fn finish_sheet_control_attempt(
        &mut self,
        origin: &SessionMetadata,
        control: SheetControl,
        attempt: Result<SheetControlEffect, SheetFailure>,
    ) -> SheetDispatch {
        let intent = self.sheet_intent(origin, control).unwrap();
        let ticket = self.sheet_ticket(origin, intent).unwrap();
        self.finish_sheet_intent_attempt(ticket, attempt)
    }

    /// Fresh input replaces the intent, drops its command unless the engine
    /// started it, and revokes unresolved accepted focus.
    pub(super) fn cancel_pending_sheet_control(&mut self) -> bool {
        let pending = self.sheets.pending.take().is_some();
        if let Some(queued) = self.sheets.queued.take() {
            queued.cancel();
        }
        let focus = self.sheets.restore_focus.take().is_some();
        if pending && self.sheets.overview_loading {
            self.sheets.overview_loading = false;
        }
        if pending && self.message == SHEET_WAITING {
            self.message = Notice::done("Sheet action cancelled");
        }
        pending || focus
    }

    /// An answered mutation applies even though its publication already
    /// changed the editor; otherwise a stale or blocked intent is cancelled.
    fn reconcile_pending_sheet_control(&mut self) {
        let Some(ticket) = self.sheets.pending.clone() else {
            return;
        };
        if matches!(self.sheets.queued, Some(QueuedSheet::Mutation(_)))
            && let Some(result) = self.take_sheet_reply(&ticket)
        {
            self.sheets.pending = None;
            if let Err(error) = result {
                self.sheet_intent_error(&ticket, error.message());
            }
            return;
        }
        if !self.pending_sheet_context_current(&ticket)
            || self.sheet_ticket_blocker(&ticket).is_some()
        {
            self.cancel_pending_sheet_control();
        }
    }

    fn retry_sheet_intent(&mut self, serial: u64) -> SheetRetry {
        if self
            .sheets
            .pending
            .as_ref()
            .is_none_or(|ticket| ticket.serial != serial)
        {
            return SheetRetry::Done;
        }
        if self.sheets.queued.is_none() {
            // The command was answered elsewhere or cancelled.
            self.sheets.pending = None;
            return SheetRetry::Done;
        }
        let Some(ticket) = self.sheets.pending.take() else {
            return SheetRetry::Done;
        };
        let attempt = self.attempt_sheet_intent(&ticket);
        match self.finish_sheet_intent_attempt(ticket, attempt) {
            SheetDispatch::Deferred(_) => SheetRetry::Waiting,
            SheetDispatch::Complete(effect) => SheetRetry::Complete(effect),
            SheetDispatch::Refused => SheetRetry::Done,
        }
    }

    /// Waits until the engine answered every command queued so far, then
    /// applies the pending control's reply.
    #[cfg(all(test, unix))]
    fn retry_sheet_control(&mut self, serial: u64) -> bool {
        crate::tests::drain_commands(self);
        matches!(self.retry_sheet_intent(serial), SheetRetry::Waiting)
    }

    pub(super) fn install_sheet_input_guard(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.sheets.input_subscription.is_none() {
            let view = cx.weak_entity();
            let owner = window.window_handle();
            self.sheets.input_subscription = Some(cx.intercept_keystrokes(move |_, window, cx| {
                if window.window_handle() == owner {
                    let _ = view.update(cx, |studio, cx| {
                        if studio.cancel_pending_sheet_control() {
                            cx.notify();
                        }
                    });
                }
            }));
        }
        if self.sheets.activation_subscription.is_none() {
            self.sheets.activation_subscription =
                Some(cx.observe_window_activation(window, |studio, window, cx| {
                    if !window.is_window_active() && studio.cancel_pending_sheet_control() {
                        cx.notify();
                    }
                }));
        }
    }

    fn dispatch_sheet_control(
        &mut self,
        origin: &SessionMetadata,
        control: SheetControl,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let dispatch = self.begin_sheet_control(origin, control);
        self.apply_sheet_dispatch(dispatch, window, cx);
    }

    fn apply_sheet_dispatch(
        &mut self,
        dispatch: SheetDispatch,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match dispatch {
            SheetDispatch::Complete(effect) => self.complete_sheet_effect(effect, window, cx),
            SheetDispatch::Deferred(serial) => self.schedule_sheet_intent(serial, window, cx),
            SheetDispatch::Refused => {}
        }
        cx.notify();
    }

    fn complete_sheet_effect(
        &mut self,
        effect: SheetControlEffect,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let SheetControlEffect::Open(open) = effect {
            self.install_sheet_dialog(open.kind, open.snapshot, open.continuation, window, cx);
        }
    }

    /// Applies the deferred control's reply when the engine publishes it.
    fn schedule_sheet_intent(&mut self, serial: u64, window: &mut Window, cx: &mut Context<Self>) {
        let mut commands = self.handle.subscribe_commands();
        commands.mark_changed();
        cx.spawn_in(window, async move |view, cx| {
            while commands.changed().await.is_ok() {
                let waiting = view
                    .update_in(cx, |studio, window, cx| {
                        let waiting = match studio.retry_sheet_intent(serial) {
                            SheetRetry::Waiting => true,
                            SheetRetry::Complete(effect) => {
                                studio.complete_sheet_effect(effect, window, cx);
                                false
                            }
                            SheetRetry::Done => false,
                        };
                        cx.notify();
                        waiting
                    })
                    .unwrap_or(false);
                if !waiting {
                    break;
                }
            }
        })
        .detach();
    }

    /// Reads every sheet's artwork in one queued engine turn and builds its
    /// geometry off the event loop.
    fn load_sheet_overview(&mut self, serial: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ticket) = self.sheets.pending.clone() else {
            return;
        };
        let queued = self.handle.submit_sheet_overview(
            &ticket.origin.document_id,
            ticket.origin.revision,
            ticket.selection.epoch,
        );
        cx.spawn_in(window, async move |view, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { overview_geometry(queued.wait()) })
                .await;
            let _ = view.update_in(cx, |studio, _, cx| {
                if studio
                    .sheets
                    .pending
                    .as_ref()
                    .is_some_and(|current| current.serial == serial)
                {
                    studio.finish_overview_read(&ticket, result);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn finish_overview_read(
        &mut self,
        ticket: &PendingSheetControl,
        result: Result<Vec<(SheetSummary, Geometry)>, SheetFailure>,
    ) {
        if !self.pending_sheet_context_current(ticket) {
            self.cancel_pending_sheet_control();
            return;
        }
        self.sheets.pending = None;
        match result {
            Err(error) => {
                self.sheets.overview_loading = false;
                self.sheet_intent_error(ticket, error.message());
            }
            Ok(overview) => {
                let Some(generation) = ticket.intent.owner else {
                    self.sheets.overview_loading = false;
                    self.message =
                        Notice::error("Sheet overview is unavailable; open Sheets again");
                    return;
                };
                let request = OverviewRequest {
                    document_id: ticket.origin.document_id.clone(),
                    revision: ticket.origin.revision,
                    generation,
                };
                self.sheets.finish_overview(&request, Ok(overview));
                if self.message == SHEET_WAITING {
                    self.message.clear();
                }
            }
        }
    }

    fn install_sheet_dialog(
        &mut self,
        kind: DialogKind,
        snapshot: NavigationSnapshot,
        mut continuation: PendingSheetControl,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.pending_sheet_context_current(&continuation) {
            return;
        }
        self.cancel_pending_sheet_control();
        self.sheets
            .observe((snapshot.metadata.clone(), snapshot.tabs), &self.metadata);
        let load_overview = matches!(kind, DialogKind::Overview);
        let rename_value = if let DialogKind::Rename { value, .. } = &kind {
            Some(value.clone())
        } else {
            None
        };
        self.cancel_clipboard();
        self.cancel_queued_selection();
        self.cancel_process_intent();
        let Some(generation) = self.sheets.dialog_generation.checked_add(1) else {
            self.message = Notice::warning("Sheet dialog limit reached; reopen the design");
            return;
        };
        self.sheets.dialog_generation = generation;
        self.sheets.dialog = Some(SheetDialog {
            origin: snapshot.metadata.clone(),
            generation,
            kind,
            error: None,
            can_restore: snapshot.can_restore,
        });
        self.sheets.dialog_focus = Some(cx.focus_handle());
        self.sheets.controls = (0..self.sheets.tabs.len() + 8)
            .map(|_| cx.focus_handle().tab_stop(true))
            .collect();
        if let Some(focus) = self.sheets.controls.first() {
            focus.focus(window, cx);
        }
        self.sheets.restore_focus = None;
        self.sheets.overview_loading = load_overview;
        if let Some(value) = rename_value {
            self.initialize_sheet_rename_input(value, &snapshot.metadata, window, cx);
        }
        if load_overview {
            self.sheets
                .overview_scroll
                .set_offset(point(px(0.), px(0.)));
            self.sheets.overview.clear();
            // Continue the same input and token through snapshot loading.
            continuation.intent = SheetIntent {
                operation: SheetOperation::OverviewLoad,
                owner: Some(generation),
            };
            continuation.dialog_generation = generation;
            let serial = continuation.serial;
            self.sheets.pending = Some(continuation);
            self.message = Notice::progress(SHEET_WAITING);
            self.load_sheet_overview(serial, window, cx);
        }
    }

    fn initialize_sheet_rename_input(
        &mut self,
        value: String,
        origin: &SessionMetadata,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Sheet name"));
        input.update(cx, |state, cx| {
            state.set_value(value, window, cx);
            state.select_all(window, cx);
        });
        let Some(generation) = self.sheets.dialog.as_ref().map(|dialog| dialog.generation) else {
            return;
        };
        let input_origin = origin.clone();
        self.sheets.subscription =
            Some(
                cx.subscribe_in(&input, window, move |this, input, event, window, cx| {
                    if !this.sheets.owns_dialog(&input_origin, generation) {
                        return;
                    }
                    match event {
                        InputEvent::Change => {
                            this.cancel_pending_sheet_control();
                            if let Some(SheetDialog {
                                kind: DialogKind::Rename { value, .. },
                                error,
                                ..
                            }) = this.sheets.dialog.as_mut()
                            {
                                *value = input.read(cx).value().to_string();
                                *error = None;
                            }
                        }
                        InputEvent::PressEnter { .. } => this.apply_sheet_rename(window, cx),
                        _ => {}
                    }
                    cx.notify();
                }),
            );
        input.read(cx).focus_handle(cx).focus(window, cx);
        self.sheets.input = Some(input);
        cx.defer_in(window, |this, window, cx| {
            if let Some(input) = &this.sheets.input {
                input.update(cx, |state, cx| state.select_all(window, cx));
            }
        });
    }

    fn begin_sheet_rename(&mut self) -> SheetDispatch {
        let Some(dialog) = self.sheets.dialog.as_ref() else {
            return SheetDispatch::Refused;
        };
        let DialogKind::Rename { id, value } = &dialog.kind else {
            return SheetDispatch::Refused;
        };
        let origin = dialog.origin.clone();
        let intent = SheetIntent {
            operation: SheetOperation::Mutation {
                action: "rename_sheet",
                arguments: json!({"sheet_id":id,"name":value}),
            },
            owner: Some(dialog.generation),
        };
        self.begin_sheet_intent(&origin, intent)
    }

    #[cfg(test)]
    fn submit_sheet_rename(&mut self) -> bool {
        matches!(self.begin_sheet_rename(), SheetDispatch::Complete(_))
    }

    fn apply_sheet_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dispatch = self.begin_sheet_rename();
        self.apply_sheet_dispatch(dispatch, window, cx);
    }

    pub(super) fn close_sheet_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cancel_pending_sheet_control();
        self.sheets.dialog = None;
        self.sheets.input = None;
        self.sheets.subscription = None;
        self.sheets.overview.clear();
        self.sheets.overview_loading = false;
        self.stage_sheet_focus(&self.metadata.clone());
        self.prepare_sheet_focus();
        self.restore_sheet_focus(window, cx);
        cx.notify();
    }

    fn begin_sheet_menu_action(&mut self, action: &'static str) -> SheetDispatch {
        let Some(dialog) = self.sheets.dialog.as_ref() else {
            return SheetDispatch::Refused;
        };
        let id = match dialog.kind {
            DialogKind::Menu(id) | DialogKind::Delete(id) => id,
            _ => self.metadata.active_sheet_id,
        };
        let index = self.sheets.tabs.iter().position(|tab| tab.id == id);
        let operation = match action {
            "rename" => {
                let Some(tab) = self.sheets.tabs.iter().find(|tab| tab.id == id) else {
                    return SheetDispatch::Refused;
                };
                SheetOperation::Open(DialogKind::Rename {
                    id,
                    value: tab.name.clone(),
                })
            }
            "duplicate" => SheetOperation::Mutation {
                action: "duplicate_sheet",
                arguments: json!({"sheet_id":id}),
            },
            "left" | "right" => {
                let Some(index) = index else {
                    return SheetDispatch::Refused;
                };
                let destination = if action == "left" {
                    index.saturating_sub(1)
                } else {
                    index + 1
                };
                SheetOperation::Mutation {
                    action: "move_sheet",
                    arguments: json!({"sheet_id":id,"destination_index":destination}),
                }
            }
            "delete" | "confirm-delete" => SheetOperation::Mutation {
                action: "delete_sheet",
                arguments: json!({"sheet_id":id,"confirm_populated":action=="confirm-delete"}),
            },
            "restore" => SheetOperation::Mutation {
                action: "recover_deleted_sheet",
                arguments: json!({}),
            },
            _ => return SheetDispatch::Refused,
        };
        let origin = dialog.origin.clone();
        let intent = SheetIntent {
            operation,
            owner: Some(dialog.generation),
        };
        self.begin_sheet_intent(&origin, intent)
    }

    fn sheet_menu_action(
        &mut self,
        action: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if action == "delete" {
            let Some(dialog) = self.sheets.dialog.as_ref() else {
                return;
            };
            let id = match dialog.kind {
                DialogKind::Menu(id) | DialogKind::Delete(id) => id,
                _ => return,
            };
            if self
                .sheets
                .tabs
                .iter()
                .any(|tab| tab.id == id && tab.shape_count > 0)
            {
                let Some(dialog) = self.sheets.dialog.take() else {
                    return;
                };
                let initial = self.sheets.stage_delete_confirmation(dialog, id);
                if let Some(focus) = self.sheets.controls.get(initial) {
                    focus.focus(window, cx);
                }
                cx.notify();
                return;
            }
        }
        let dispatch = self.begin_sheet_menu_action(action);
        self.apply_sheet_dispatch(dispatch, window, cx);
    }

    fn anchor_sheet_menu_to_tab(&mut self, id: u64) {
        let strip = self.sheets.scroll.bounds();
        let anchor = self
            .sheets
            .tabs
            .iter()
            .position(|tab| tab.id == id)
            .and_then(|index| self.sheets.scroll.bounds_for_item(index))
            .map(|bounds| bounds.bottom_left() + self.sheets.scroll.offset())
            .unwrap_or_else(|| strip.bottom_left());
        self.sheets.menu_anchor = point(
            anchor.x.max(strip.left()).min(strip.right()),
            strip.bottom(),
        );
    }

    fn sheet_scroll_button(&self, right: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let scroll = &self.sheets.scroll;
        let enabled = if right {
            scroll.offset().x > -scroll.max_offset().x + px(1.)
        } else {
            scroll.offset().x < -px(1.)
        };
        let hint = if right {
            "Scroll sheets right"
        } else {
            "Scroll sheets left"
        };
        let id = if right {
            "sheet-scroll-right"
        } else {
            "sheet-scroll-left"
        };
        div()
            .id(id)
            .debug_selector(|| id.into())
            .w(px(26.))
            .h(px(30.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(4.))
            .child(icon(
                if right {
                    Icon::ChevronRight
                } else {
                    Icon::ChevronLeft
                },
                if enabled {
                    palette().text_muted
                } else {
                    palette().text_faint
                },
            ))
            .when(enabled, |button| {
                button
                    .focusable()
                    .tab_stop(true)
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(palette().window)))
                    .focus_visible(|s| s.bg(rgb(palette().accent_soft)))
            })
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                if *hovered {
                    this.hover_hint = Some(hint);
                } else if this.hover_hint == Some(hint) {
                    this.hover_hint = None;
                }
                cx.notify();
            }))
            .on_click(cx.listener(move |this, _, _, cx| {
                // Re-read layout at activation; resizing or a wheel event can
                // change the available range after this control was rendered.
                let scroll = &this.sheets.scroll;
                let step = (scroll.bounds().size.width * 0.8).max(px(76.));
                let x = scroll.offset().x + if right { -step } else { step };
                scroll.set_offset(point(x.clamp(-scroll.max_offset().x, px(0.)), px(0.)));
                cx.notify();
            }))
    }

    pub(super) fn sheet_tabs(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        if !self.sheets.renderable(&self.metadata) {
            return div()
                .id("sheet-tabs")
                .h(px(38.))
                .flex_shrink_0()
                .min_w_0()
                .flex()
                .items_center()
                .px(px(8.))
                .bg(rgb(palette().window))
                .border_b_1()
                .border_color(rgb(palette().divider))
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(palette().text_muted))
                        .child("Updating sheets…"),
                );
        }
        div().id("sheet-tabs").h(px(38.)).flex_shrink_0().min_w_0().flex().items_center()
            .px(px(8.)).gap(px(5.)).bg(rgb(palette().panel)).border_b_1().border_color(rgb(palette().divider))
            .child(div().id("sheet-tabs-scroll").debug_selector(|| "sheet-tabs-scroll".into()).flex_1().min_w_0().h_full().flex().items_center()
                .overflow_x_scroll().track_scroll(&self.sheets.scroll)
                .on_scroll_wheel(cx.listener(|_, _, _, cx| cx.notify()))
                .children(self.sheets.tabs.iter().enumerate().map(|(index, tab)| {
                    let id = tab.id;
                    let key_origin = self.metadata.clone();
                    let menu_origin = key_origin.clone();
                    let click_origin = key_origin.clone();
                    let active = id == self.metadata.active_sheet_id;
                    let focus = self.sheets.tab_focus.get(&(self.metadata.document_id.clone(), id));
                    div().id(SharedString::from(format!("sheet-tab-{}-{id}", self.metadata.document_id)))
                        .debug_selector(|| format!("sheet-tab-{index}"))
                        .when_some(focus, |tab, focus| tab.track_focus(focus).tab_stop(true))
                        .h_full().min_w(px(76.)).max_w(px(176.)).flex_shrink_0()
                        .px(px(12.)).flex().items_center().gap(px(8.)).cursor_pointer()
                        .border_b_2().border_color(if active { rgb(palette().accent) } else { rgba(0) })
                        .text_color(rgb(if active { palette().text } else { palette().text_muted }))
                        .hover(|s| s.bg(rgb(palette().window)))
                        .focus_visible(|s| s.bg(rgb(palette().accent_soft)))
                        .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                            let control = match event.keystroke.key.as_str() {
                                "f2" => SheetControl::Rename(id),
                                "f10" if event.keystroke.modifiers.shift => SheetControl::Menu(id),
                                "left" => SheetControl::Navigate { from: id, key: "left" },
                                "right" => SheetControl::Navigate { from: id, key: "right" },
                                "home" => SheetControl::Navigate { from: id, key: "home" },
                                "end" => SheetControl::Navigate { from: id, key: "end" },
                                _ => return,
                            };
                            if matches!(control, SheetControl::Menu(_)) { this.anchor_sheet_menu_to_tab(id); }
                            this.dispatch_sheet_control(&key_origin, control, window, cx);
                            cx.stop_propagation(); cx.notify();
                        }))
                        .on_mouse_down(MouseButton::Right, cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                            this.sheets.menu_anchor = event.position;
                            this.dispatch_sheet_control(&menu_origin, SheetControl::Menu(id), window, cx); cx.stop_propagation();
                        }))
                        // GPUI synthesizes Enter/Space clicks. No parallel key route.
                        .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                            if matches!(event, ClickEvent::Mouse(click) if click.up.click_count == 2) {
                                this.dispatch_sheet_control(&click_origin, SheetControl::Rename(id), window, cx);
                            } else { this.dispatch_sheet_control(&click_origin, SheetControl::Switch(id), window, cx); }
                            cx.notify();
                        }))
                        .child(div().flex_1().min_w_0().truncate().text_size(px(12.)).child(tab.name.clone()))
                        .child(div().text_size(px(10.)).text_color(rgb(palette().text_muted)).child(tab.shape_count.to_string()))
                })))
            // Keep the arrows in a fixed footprint so overflow cannot oscillate
            // as the controls appear or disappear near the viewport boundary.
            .child(div().flex().items_center().flex_shrink_0()
                .child(self.sheet_scroll_button(false, cx))
                .child(self.sheet_scroll_button(true, cx)))
            .when(self.sheets.pending.is_some(), |bar| bar.child(div().text_size(px(11.)).text_color(rgb(palette().text_muted)).child("Waiting…")))
            .children([("sheet-overview", "Sheets", "View all sheets"), ("sheet-add", "+", "Add a blank sheet with copied settings"), ("sheet-menu", "···", "Sheet actions")].into_iter().map(|(id, caption, hint)| {
                let origin = self.metadata.clone();
                div().id(id).debug_selector(|| id.into()).h(px(32.)).min_w(px(32.)).px(px(9.)).text_size(px(12.)).flex_shrink_0().flex().items_center().justify_center().rounded(px(4.)).hover(|s| s.bg(rgb(palette().window)))
                    .focusable().tab_stop(true).focus_visible(|s| s.bg(rgb(palette().accent_soft))).cursor_pointer().child(caption)
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                    if *hovered { this.hover_hint = Some(hint); }
                    else if this.hover_hint == Some(hint) { this.hover_hint = None; }
                    cx.notify();
                }))
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        let control = match id {
                            "sheet-add" => SheetControl::Add,
                            "sheet-overview" => SheetControl::Overview,
                            _ => SheetControl::Menu(origin.active_sheet_id),
                        };
                        if matches!(control, SheetControl::Menu(_)) {
                            this.sheets.menu_anchor = match event {
                                ClickEvent::Mouse(click) => click.up.position,
                                _ => this.sheets.scroll.bounds().bottom_right(),
                            };
                        }
                        this.dispatch_sheet_control(&origin, control, window, cx);
                    }))
            }))
    }

    fn advance_sheet_dialog_focus(
        &self,
        reverse: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(dialog) = &self.sheets.dialog else {
            return;
        };
        let indices: Vec<usize> = if matches!(dialog.kind, DialogKind::Overview) {
            (0..=self.sheets.overview.len()).collect()
        } else {
            dialog
                .actions(&self.sheets.tabs)
                .iter()
                .enumerate()
                .filter_map(|(index, (_, action, enabled))| {
                    (*enabled
                        && (!matches!(dialog.kind, DialogKind::Menu(_)) || *action != "close"))
                        .then_some(index)
                })
                .collect()
        };
        let mut handles: Vec<FocusHandle> = self
            .sheets
            .input
            .iter()
            .map(|input| input.read(cx).focus_handle(cx))
            .collect();
        handles.extend(
            indices
                .into_iter()
                .filter_map(|i| self.sheets.controls.get(i).cloned()),
        );
        if handles.is_empty() {
            return;
        }
        let current = handles.iter().position(|focus| focus.is_focused(window));
        let next = next_control(current, reverse, handles.len());
        if matches!(dialog.kind, DialogKind::Overview) && next > 0 {
            // Overview controls are Done, followed by the ordered cards. Keep
            // the focused card fully visible without scrolling the footer.
            self.sheets.overview_scroll.scroll_to_item(next - 1);
        }
        if let Some(focus) = handles.get(next) {
            focus.focus(window, cx);
        }
        cx.notify();
    }

    fn unavailable_sheet_overlay(&self, cx: &mut Context<Self>) -> Div {
        div()
            .absolute()
            .inset_0()
            .occlude()
            .bg(rgba(0x11182755))
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .p(px(20.))
                    .rounded(px(8.))
                    .bg(rgb(palette().panel))
                    .text_color(rgb(palette().text))
                    .child("Sheet dialog unavailable. Close and open it again.")
                    .child(
                        div()
                            .id("unavailable-sheet-close")
                            .mt(px(12.))
                            .p(px(8.))
                            .focusable()
                            .tab_stop(true)
                            .cursor_pointer()
                            .child("Close")
                            .focus_visible(|s| s.bg(rgb(palette().accent_soft)))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.close_sheet_dialog(window, cx);
                                cx.notify();
                            })),
                    ),
            )
    }

    fn sheet_context_menu(
        &self,
        dialog: &SheetDialog,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let position = sheet_menu_position(self.sheets.menu_anchor, window.viewport_size());
        let mut panel = div()
            .id("sheet-context-menu")
            .debug_selector(|| "sheet-context-menu".into())
            .absolute()
            .left(position.x)
            .top(position.y)
            .w(px(224.))
            .p(px(5.))
            .max_h((window.viewport_size().height - position.y - px(8.)).max(px(1.)))
            .overflow_y_scroll()
            .bg(rgb(palette().panel))
            .border_1()
            .border_color(rgb(palette().divider))
            .rounded(px(7.))
            .shadow_lg()
            .text_size(px(12.))
            .text_color(rgb(palette().text))
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation());
        for (index, (label, action, enabled)) in
            dialog.actions(&self.sheets.tabs).into_iter().enumerate()
        {
            if action == "close" {
                continue;
            }
            if action == "delete" {
                panel = panel.child(
                    div()
                        .h(px(1.))
                        .my(px(4.))
                        .bg(rgb(palette().raised))
                        .flex_shrink_0(),
                );
            }
            let origin = dialog.origin.clone();
            let generation = dialog.generation;
            let focus = self.sheets.controls.get(index).cloned();
            let hover_focus = focus.clone();
            panel = panel.child(
                div()
                    .id(SharedString::from(format!("sheet-menu-{action}")))
                    .debug_selector(|| format!("sheet-menu-{action}"))
                    .h(px(30.))
                    .flex_shrink_0()
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .rounded(px(3.))
                    .text_color(rgb(if enabled {
                        palette().text
                    } else {
                        palette().text_faint
                    }))
                    .child(label)
                    .when(enabled, |row| {
                        row.cursor_pointer()
                            .when_some(focus.as_ref(), |row, focus| {
                                row.track_focus(focus).tab_stop(true)
                            })
                            .hover(|row| row.bg(rgb(palette().window)))
                            .in_focus(|row| row.bg(rgb(palette().accent_soft)))
                            .on_hover(cx.listener(move |_, hovered: &bool, window, cx| {
                                if *hovered && let Some(focus) = &hover_focus {
                                    focus.focus(window, cx);
                                }
                            }))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if this.sheets.owns_dialog(&origin, generation) {
                                    this.sheet_menu_action(action, window, cx);
                                    cx.notify();
                                }
                            }))
                    }),
            );
        }
        if let Some(error) = &dialog.error {
            panel = panel.child(
                div()
                    .p(px(8.))
                    .text_color(rgb(palette().danger))
                    .child(error.clone()),
            );
        }
        if self.sheets.pending.is_some() {
            panel = panel.child(
                div()
                    .p(px(8.))
                    .text_color(rgb(palette().text_muted))
                    .child("Waiting…"),
            );
        }
        div().absolute().inset_0().child(
            div()
                .id("sheet-menu-dismiss")
                .absolute()
                .inset_0()
                .occlude()
                .when_some(self.sheets.dialog_focus.as_ref(), |overlay, focus| {
                    overlay.track_focus(focus)
                })
                .key_context("SheetDialog")
                .on_action(cx.listener(|this, _: &SheetNext, window, cx| {
                    this.close_sheet_dialog(window, cx);
                    cx.stop_propagation();
                }))
                .on_action(cx.listener(|this, _: &SheetPrevious, window, cx| {
                    this.close_sheet_dialog(window, cx);
                    cx.stop_propagation();
                }))
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                    match event.keystroke.key.as_str() {
                        "escape" => this.close_sheet_dialog(window, cx),
                        "up" | "down" => {
                            this.advance_sheet_dialog_focus(event.keystroke.key == "up", window, cx)
                        }
                        _ => return,
                    }
                    cx.stop_propagation();
                    cx.notify();
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| {
                        this.close_sheet_dialog(window, cx);
                        cx.stop_propagation();
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|this, _, window, cx| {
                        this.close_sheet_dialog(window, cx);
                        cx.stop_propagation();
                    }),
                )
                .child(panel),
        )
    }

    pub(super) fn sheet_overlay(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let Some(dialog) = self.sheets.dialog.as_ref() else {
            return div();
        };
        if !self.sheets.dialog_renderable() {
            return self.unavailable_sheet_overlay(cx);
        }
        let Some(dialog_focus) = self.sheets.dialog_focus.as_ref() else {
            return self.unavailable_sheet_overlay(cx);
        };
        if matches!(dialog.kind, DialogKind::Menu(_)) {
            return self.sheet_context_menu(dialog, window, cx);
        }
        let (title, id) = match &dialog.kind {
            DialogKind::Menu(id) => ("Sheet actions", *id),
            DialogKind::Rename { id, .. } => ("Rename sheet", *id),
            DialogKind::Delete(id) => ("Delete sheet?", *id),
            DialogKind::Overview => ("Sheets", self.metadata.active_sheet_id),
        };
        let mut panel = div()
            .id("sheet-dialog")
            .w(px(500.))
            .max_h(px(480.))
            .when(matches!(dialog.kind, DialogKind::Overview), |panel| {
                panel.h(px(480.))
            })
            .overflow_hidden()
            .p(px(20.))
            .rounded(px(8.))
            .bg(rgb(palette().panel))
            .shadow_lg()
            .flex()
            .flex_col()
            .gap(px(12.))
            .track_focus(dialog_focus)
            .key_context("SheetDialog")
            .on_action(cx.listener(|this, _: &SheetNext, window, cx| {
                this.advance_sheet_dialog_focus(false, window, cx);
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|this, _: &SheetPrevious, window, cx| {
                this.advance_sheet_dialog_focus(true, window, cx);
                cx.stop_propagation();
            }))
            .capture_action::<InputEscape>(cx.listener(|this, _, window, cx| {
                this.close_sheet_dialog(window, cx);
                cx.stop_propagation();
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    this.close_sheet_dialog(window, cx);
                    cx.stop_propagation();
                }
            }))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex_shrink_0()
                    .text_size(px(16.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            );
        let buttons = dialog.actions(&self.sheets.tabs);
        match &dialog.kind {
            DialogKind::Rename { .. } => {
                let Some(input) = self.sheets.input.as_ref() else {
                    return self.unavailable_sheet_overlay(cx);
                };
                panel = panel.child(
                    div()
                        .id("sheet-name-input")
                        .flex_shrink_0()
                        .h(px(38.))
                        .px(px(8.))
                        .border_1()
                        .border_color(rgb(palette().border))
                        .track_focus(&input.read(cx).focus_handle(cx))
                        .in_focus(|style| style.border_color(rgb(palette().accent)))
                        .rounded(px(4.))
                        .flex()
                        .items_center()
                        .cursor(CursorStyle::IBeam)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, window, cx| {
                                if let Some(input) = &this.sheets.input {
                                    input.read(cx).focus_handle(cx).focus(window, cx);
                                }
                            }),
                        )
                        .child(div().flex_1().min_w_0().child(Input::new(input))),
                );
            }
            DialogKind::Menu(_) => {
                panel = panel.child(
                    self.sheets
                        .tabs
                        .iter()
                        .find(|tab| tab.id == id)
                        .map(|tab| tab.name.clone())
                        .unwrap_or_default(),
                );
            }
            DialogKind::Delete(_) => {
                panel = panel.child("This sheet contains artwork. Delete it from the design? You can restore it from Sheet actions.");
            }
            DialogKind::Overview => {
                if self.sheets.overview_loading {
                    panel = panel.child("Loading sheets…");
                }
                panel = panel.child(
                    div()
                        .id("sheet-overview-grid")
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .flex_wrap()
                        .content_start()
                        .gap(px(10.))
                        .overflow_y_scroll()
                        .track_scroll(&self.sheets.overview_scroll)
                        .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
                        .children(self.sheets.overview.iter().enumerate().map(
                            |(index, (tab, geometry))| {
                                let id = tab.id;
                                let origin = dialog.origin.clone();
                                let generation = dialog.generation;
                                div()
                                    .id(SharedString::from(format!("sheet-overview-{id}")))
                                    .w(px(138.))
                                    .h(px(132.))
                                    .flex_shrink_0()
                                    .p(px(8.))
                                    .border_1()
                                    .border_color(rgb(if id == self.metadata.active_sheet_id {
                                        palette().accent
                                    } else {
                                        palette().border
                                    }))
                                    .rounded(px(4.))
                                    .when_some(
                                        self.sheets.controls.get(index + 1),
                                        |card, focus| card.track_focus(focus).tab_stop(true),
                                    )
                                    .focus_visible(|s| {
                                        s.border_2().border_color(rgb(palette().accent))
                                    })
                                    .cursor_pointer()
                                    .child(thumbnail(geometry.clone()))
                                    .child(div().truncate().child(tab.name.clone()))
                                    .child(
                                        div()
                                            .text_size(px(11.))
                                            .text_color(rgb(palette().text_muted))
                                            .child(format!(
                                                "{} {}",
                                                tab.shape_count,
                                                if tab.shape_count == 1 {
                                                    "object"
                                                } else {
                                                    "objects"
                                                }
                                            )),
                                    )
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        if !this.sheets.owns_dialog(&origin, generation) {
                                            return;
                                        }
                                        let intent = SheetIntent {
                                            operation: SheetOperation::Mutation {
                                                action: "switch_sheet",
                                                arguments: json!({"sheet_id":id}),
                                            },
                                            owner: Some(generation),
                                        };
                                        let dispatch = this.begin_sheet_intent(&origin, intent);
                                        this.apply_sheet_dispatch(dispatch, window, cx);
                                        cx.notify();
                                    }))
                            },
                        )),
                );
            }
        }
        if self
            .sheets
            .pending
            .as_ref()
            .is_some_and(|ticket| ticket.intent.owner == Some(dialog.generation))
        {
            panel = panel.child(
                div()
                    .flex_shrink_0()
                    .text_color(rgb(palette().text_muted))
                    .child("Waiting…"),
            );
        }
        if let Some(error) = &dialog.error {
            panel = panel.child(
                div()
                    .flex_shrink_0()
                    .text_color(rgb(palette().danger))
                    .child(error.clone()),
            );
        }
        panel = panel.child(
            div()
                .id("sheet-dialog-footer")
                .flex_shrink_0()
                .flex()
                .flex_wrap()
                .gap(px(8.))
                .children(buttons.into_iter().enumerate().map(
                    |(index, (label, action, enabled))| {
                        let origin = dialog.origin.clone();
                        let generation = dialog.generation;
                        div()
                            .id(SharedString::from(format!("sheet-action-{action}")))
                            .h(px(34.))
                            .px(px(12.))
                            .border_1()
                            .border_color(rgb(palette().border))
                            .rounded(px(4.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_color(rgb(if enabled {
                                palette().text
                            } else {
                                palette().text_muted
                            }))
                            .child(label.to_owned())
                            .when(enabled, |el| {
                                el.when_some(self.sheets.controls.get(index), |button, focus| {
                                    button.track_focus(focus).tab_stop(true)
                                })
                                .focus_visible(|s| {
                                    s.bg(rgb(palette().accent_soft))
                                        .border_color(rgb(palette().accent))
                                })
                                .cursor_pointer()
                                .on_click(cx.listener(
                                    move |this, _, window, cx| {
                                        if !this.sheets.owns_dialog(&origin, generation) {
                                            return;
                                        }
                                        if action == "apply" {
                                            this.apply_sheet_rename(window, cx);
                                        } else if action == "close" {
                                            this.close_sheet_dialog(window, cx);
                                        } else {
                                            this.sheet_menu_action(action, window, cx);
                                        }
                                    },
                                ))
                            })
                    },
                )),
        );
        div()
            .absolute()
            .inset_0()
            .occlude()
            .bg(rgba(0x11182755))
            .flex()
            .items_center()
            .justify_center()
            .text_color(rgb(palette().text))
            .text_size(px(12.))
            .child(panel)
    }
}

// Leave room for the six ordinary menu rows, divider and inline failure text.
fn sheet_menu_position(anchor: Point<Pixels>, viewport: Size<Pixels>) -> Point<Pixels> {
    point(
        anchor
            .x
            .max(px(8.))
            .min((viewport.width - px(232.)).max(px(8.))),
        anchor
            .y
            .max(px(8.))
            .min((viewport.height - px(260.)).max(px(8.))),
    )
}

fn thumbnail(geometry: Geometry) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let extents = geometry.outlines.iter().fold(
                None,
                |acc: Option<(f64, f64, f64, f64)>, outline| {
                    let (x, y, w, h) = outline.bounds;
                    Some(acc.map_or((x, y, x + w, y + h), |(l, t, r, b)| {
                        (l.min(x), t.min(y), r.max(x + w), b.max(y + h))
                    }))
                },
            );
            let Some((l, t, r, b)) = extents else {
                return;
            };
            let scale = ((f32::from(bounds.size.width) - 12.) / (r - l).max(1.) as f32)
                .min((f32::from(bounds.size.height) - 12.) / (b - t).max(1.) as f32);
            let origin = point(
                bounds.origin.x + (bounds.size.width - px((r - l) as f32 * scale)) / 2.,
                bounds.origin.y + (bounds.size.height - px((b - t) as f32 * scale)) / 2.,
            );
            for outline in &geometry.outlines {
                if let Some(image) = &outline.image {
                    let (x, y, w, h) = outline.bounds;
                    let image_bounds = Bounds::new(
                        point(
                            origin.x + px((x - l) as f32 * scale),
                            origin.y + px((y - t) as f32 * scale),
                        ),
                        size(px(w as f32 * scale), px(h as f32 * scale)),
                    );
                    let _ = window.paint_image(
                        bounds,
                        image_bounds,
                        Corners::default(),
                        image.clone(),
                        0,
                        false,
                    );
                } else {
                    let mut path = PathBuilder::stroke(px(1.));
                    for contour in &outline.contours {
                        for (index, p) in contour.iter().enumerate() {
                            let p = point(
                                origin.x + px((p.x - l) as f32 * scale),
                                origin.y + px((p.y - t) as f32 * scale),
                            );
                            if index == 0 {
                                path.move_to(p);
                            } else {
                                path.line_to(p);
                            }
                        }
                    }
                    if let Ok(path) = path.build() {
                        window.paint_path(path, rgb(palette().accent));
                    }
                }
            }
        },
    )
    .w_full()
    .h(px(76.))
}

fn overview_geometry(
    read: Option<
        Result<lasercraft::session::SheetOverviewSnapshot, lasercraft::automation::ActionError>,
    >,
) -> Result<Vec<(SheetSummary, Geometry)>, SheetFailure> {
    let (_, documents) = read
        .ok_or_else(|| {
            SheetFailure::Refused("Sheet overview is unavailable; open Sheets again".into())
        })?
        .map_err(|error| SheetFailure::Refused(error.message))?;
    Ok(documents
        .into_iter()
        .map(|(tab, document)| (tab, Geometry::document(&document)))
        .collect())
}

#[cfg(test)]
mod tests {
    #[cfg_attr(not(unix), allow(unused_imports))]
    use super::{
        CommandRequest, DialogKind, LiveReply, OverviewRequest, Scene, SelectionTarget,
        SheetControl, SheetControlEffect, SheetDialog, SheetDispatch, SheetFailure, SheetIntent,
        SheetOperation, SheetRetry, SheetTabsUi, Studio, json, next_control, sheet_reply,
    };

    #[test]
    fn context_menu_anchor_stays_inside_small_or_resized_viewport() {
        use super::{point, px, sheet_menu_position, size};
        assert_eq!(
            sheet_menu_position(point(px(300.), px(110.)), size(px(1100.), px(740.))),
            point(px(300.), px(110.))
        );
        assert_eq!(
            sheet_menu_position(point(px(1390.), px(890.)), size(px(800.), px(560.))),
            point(px(568.), px(300.))
        );
        assert_eq!(
            sheet_menu_position(point(px(-100.), px(-100.)), size(px(800.), px(560.))),
            point(px(8.), px(8.))
        );
    }

    fn studio() -> Studio {
        Studio::new_with_handle(false, lasercraft::session::SessionOwner::new().unwrap())
    }
    fn select(studio: &mut Studio, id: u64) {
        assert!(
            studio
                .handle
                .action(
                    "select_targets",
                    json!({"targets":[{"kind":"shape","id":id}],"change":"replace"}),
                    false
                )
                .ok
        );
        studio.refresh();
    }
    fn rename(studio: &mut Studio, value: &str) {
        studio.sheets.dialog = Some(SheetDialog {
            origin: studio.metadata.clone(),
            generation: 0,
            kind: DialogKind::Rename {
                id: studio.metadata.active_sheet_id,
                value: value.into(),
            },
            error: None,
            can_restore: false,
        });
    }

    #[test]
    fn sheet_navigation_restores_view_selection_and_dismisses_old_hover() {
        let mut studio = studio();
        studio.handle.add_rectangle(1., 2., 3., 4.).unwrap();
        select(&mut studio, 1);
        let first = studio.metadata.active_sheet_id;
        let project = studio.metadata.document_id.clone();
        (studio.zoom, studio.pan_x, studio.pan_y) = (175, 23, -17);
        assert!(studio.sheet_action("add_sheet", json!({})));
        assert_eq!(studio.metadata.document_id, project);
        assert_eq!((studio.zoom, studio.pan_x, studio.pan_y), (100, 0, 0));
        assert!(studio.document.shapes.is_empty());
        let second = studio.metadata.active_sheet_id;
        studio.handle.add_rectangle(30., 40., 7., 8.).unwrap();
        studio.refresh();
        let second_shape = studio.document.shapes[0].id();
        select(&mut studio, second_shape);
        (studio.zoom, studio.pan_x, studio.pan_y) = (75, -10, 14);
        studio.hover_hint = Some("old sheet hover");
        let dirty = studio.metadata.dirty;
        studio.choose_sheet(first);
        assert_eq!((studio.zoom, studio.pan_x, studio.pan_y), (175, 23, -17));
        assert_eq!(
            studio.selection.observed.targets,
            vec![SelectionTarget::Shape { id: 1 }]
        );
        assert!(studio.hover_hint.is_none());
        assert_eq!(studio.metadata.dirty, dirty);
        studio.choose_sheet(second);
        assert_eq!((studio.zoom, studio.pan_x, studio.pan_y), (75, -10, 14));
        assert_eq!(
            studio.selection.observed.targets,
            vec![SelectionTarget::Shape { id: second_shape }]
        );
    }

    #[test]
    fn native_rename_retains_invalid_draft_and_corrects_without_retargeting() {
        let mut studio = studio();
        rename(&mut studio, "   ");
        assert!(!studio.submit_sheet_rename());
        let dialog = studio.sheets.dialog.as_ref().unwrap();
        assert!(dialog.error.is_some());
        assert!(matches!(&dialog.kind, DialogKind::Rename { value, .. } if value == "   "));
        if let DialogKind::Rename { value, .. } = &mut studio.sheets.dialog.as_mut().unwrap().kind {
            *value = "Body".into();
        }
        assert!(studio.submit_sheet_rename());
        assert_eq!(studio.handle.sheet_tabs().1[0].name, "Body");
        rename(&mut studio, "Late name");
        let origin = studio.metadata.clone();
        assert!(
            studio
                .sheet_action_at("add_sheet", json!({}), &origin)
                .is_err()
        ); // Own dialog blocks other changes.
        studio.sheets.dialog = None;
        assert!(studio.sheet_action("add_sheet", json!({})));
        let current = studio.metadata.active_sheet_id;
        studio.sheets.dialog = Some(SheetDialog {
            origin,
            generation: 0,
            kind: DialogKind::Rename {
                id: 1,
                value: "Late name".into(),
            },
            error: None,
            can_restore: false,
        });
        assert!(!studio.submit_sheet_rename());
        assert_eq!(studio.metadata.active_sheet_id, current);
        assert_eq!(studio.handle.sheet_tabs().1[0].name, "Body");
    }

    #[test]
    fn native_action_does_not_retarget_after_sheet_changes() {
        let mut studio = studio();
        let origin = studio.metadata.clone();
        assert!(studio.sheet_action("add_sheet", json!({})));
        let accepted = studio.handle.sheet_tabs();
        assert!(
            studio
                .sheet_action_at("add_sheet", json!({}), &origin)
                .is_err()
        );
        assert_eq!(studio.handle.sheet_tabs(), accepted);
    }

    #[test]
    fn native_sheet_actions_preserve_guards_and_deleted_artwork_recovery() {
        let mut studio = studio();
        assert!(!studio.sheet_action("delete_sheet", json!({"sheet_id":1})));
        studio.handle.add_rectangle(1., 2., 3., 4.).unwrap();
        studio.refresh();
        let artwork = studio.document.clone();
        assert!(studio.sheet_action("duplicate_sheet", json!({"sheet_id":1})));
        let copied = studio.metadata.active_sheet_id;
        assert!(studio.sheet_action(
            "move_sheet",
            json!({"sheet_id":copied,"destination_index":0})
        ));
        assert_eq!(studio.handle.sheet_tabs().1[0].id, copied);
        assert!(!studio.sheet_action("delete_sheet", json!({"sheet_id":copied})));
        assert!(studio.sheet_action(
            "delete_sheet",
            json!({"sheet_id":copied,"confirm_populated":true})
        ));
        assert_eq!(studio.handle.sheet_tabs().1.len(), 1);
        assert!(studio.sheet_action("recover_deleted_sheet", json!({})));
        assert_eq!(studio.document, artwork);
        for blocked in 0..3 {
            match blocked {
                0 => studio.file_dialog_open = true,
                1 => studio.scene = Scene::Process,
                _ => studio.text_creation.active = true,
            }
            let before = studio.handle.sheet_tabs();
            assert!(!studio.sheet_action("add_sheet", json!({})));
            assert_eq!(studio.handle.sheet_tabs(), before);
            studio.file_dialog_open = false;
            studio.scene = Scene::Editor;
            studio.text_creation.active = false;
        }
    }

    #[test]
    fn tab_cache_never_crosses_project_or_revision() {
        let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        let (first, tabs) = handle.sheet_tabs();
        let mut ui = SheetTabsUi::default();
        ui.observe((first.clone(), tabs.clone()), &first);
        assert_eq!(ui.tabs, tabs);
        assert!(ui.current(&first));
        assert!(!ui.renderable(&first)); // Focus handles are created by a later UI refresh.
        let mut next = first.clone();
        next.revision += 1;
        ui.observe((first.clone(), tabs.clone()), &next);
        assert!(ui.tabs.is_empty());
        next.document_id = "replacement".into();
        next.revision = first.revision;
        ui.observe((first.clone(), tabs.clone()), &next);
        assert!(ui.tabs.is_empty());
        assert!(!ui.current(&first));
        ui.observe((next.clone(), tabs), &next);
        assert!(ui.current(&next));
    }

    #[test]
    fn missing_menu_target_disables_target_actions() {
        let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        let dialog = SheetDialog {
            origin: handle.metadata(),
            generation: 1,
            kind: DialogKind::Menu(42),
            error: None,
            can_restore: true,
        };
        let actions = dialog.actions(&[]);
        assert!(actions.iter().take(5).all(|(_, _, enabled)| !enabled));
        assert!(actions[5].2); // Recovery remains available.
        assert!(actions[6].2); // Closing remains available.
    }

    #[test]
    fn dialog_without_focus_or_rename_input_is_unavailable() {
        let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        let mut ui = SheetTabsUi {
            dialog: Some(SheetDialog {
                origin: handle.metadata(),
                generation: 1,
                kind: DialogKind::Rename {
                    id: 1,
                    value: "Sheet 1".into(),
                },
                error: None,
                can_restore: false,
            }),
            ..Default::default()
        };
        assert!(!ui.dialog_renderable());
        ui.dialog = None;
        assert!(!ui.dialog_renderable());
    }
    #[test]
    fn delete_confirmation_focus_starts_at_cancel_and_cycles_rendered_actions() {
        let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        let mut ui = SheetTabsUi::default();
        let focused = ui.stage_delete_confirmation(
            SheetDialog {
                origin: handle.metadata(),
                generation: 1,
                kind: DialogKind::Menu(1),
                error: None,
                can_restore: false,
            },
            1,
        );
        let actions = ui.dialog.as_ref().unwrap().actions(&[]);
        assert_eq!(actions[focused].1, "close"); // Enter initially cancels.
        let delete = next_control(Some(focused), true, actions.len());
        assert_eq!(actions[delete].1, "confirm-delete"); // Shift+Tab, then Enter.
        assert_eq!(next_control(Some(delete), false, actions.len()), focused);
        assert_eq!(next_control(Some(focused), false, actions.len()), delete);
    }

    #[test]
    fn delayed_overview_error_cannot_change_a_reopened_dialog() {
        let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        let origin = handle.metadata();
        let old = OverviewRequest {
            document_id: origin.document_id.clone(),
            revision: origin.revision,
            generation: 1,
        };
        let mut ui = SheetTabsUi {
            dialog: Some(SheetDialog {
                origin: origin.clone(),
                generation: 2,
                kind: DialogKind::Overview,
                error: None,
                can_restore: false,
            }),
            overview_loading: true,
            ..Default::default()
        };
        assert!(!ui.finish_overview(&old, Err("Old worker error".into())));
        assert!(ui.dialog.as_ref().unwrap().error.is_none());
        assert!(ui.overview_loading);
        assert!(!ui.finish_overview(&old, Ok(Vec::new())));
        let current = OverviewRequest {
            generation: 2,
            ..old.clone()
        };
        assert!(ui.finish_overview(&current, Ok(Vec::new())));
        assert!(!ui.overview_loading);
        ui.dialog.as_mut().unwrap().origin.document_id = "another design".into();
        assert!(!ui.finish_overview(&current, Err("Wrong design".into())));
        assert!(ui.dialog.as_ref().unwrap().error.is_none());
        ui.dialog.as_mut().unwrap().origin = origin;
        ui.dialog.as_mut().unwrap().origin.revision += 1;
        assert!(!ui.finish_overview(&current, Err("Wrong revision".into())));
    }

    #[test]
    fn rendered_listener_dispatch_rejects_old_identity_and_revision_for_every_control() {
        let mut studio = studio();
        let old = studio.metadata.clone();
        assert!(studio.project_action("new_project", json!({}), false));
        assert_eq!(studio.metadata.active_sheet_id, old.active_sheet_id); // IDs repeat across projects.
        let after_switch = studio.handle.sheet_tabs();
        for control in [
            SheetControl::Switch(1),
            SheetControl::Add,
            SheetControl::Rename(1),
            SheetControl::Menu(1),
            SheetControl::Overview,
            SheetControl::Navigate {
                from: 1,
                key: "right",
            },
        ] {
            assert!(
                studio
                    .handle_rendered_sheet_control(&old, control)
                    .is_none()
            );
            assert_eq!(studio.handle.sheet_tabs(), after_switch);
            assert!(studio.sheets.dialog.is_none());
        }
        let current = studio.metadata.clone();
        assert!(
            studio
                .handle_rendered_sheet_control(&current, SheetControl::Add)
                .is_some()
        );
        let after_add = studio.handle.sheet_tabs();
        assert!(
            studio
                .handle_rendered_sheet_control(&current, SheetControl::Add)
                .is_none()
        );
        assert_eq!(studio.handle.sheet_tabs(), after_add);
        rename(&mut studio, "Keep this draft");
        let current = studio.metadata.clone();
        assert!(
            studio
                .handle_rendered_sheet_control(&current, SheetControl::Rename(1))
                .is_none()
        );
        assert!(matches!(&studio.sheets.dialog.as_ref().unwrap().kind,
            DialogKind::Rename { value, .. } if value == "Keep this draft"));
    }
    #[cfg(unix)]
    type Held = (
        std::fs::File,
        std::thread::JoinHandle<LiveReply>,
        std::path::PathBuf,
    );
    #[cfg(unix)]
    /// Dispatches `control` while the session is held, so it waits queued.
    fn defer_held(studio: &mut Studio, control: SheetControl) -> (u64, Held) {
        let origin = studio.metadata.clone();
        let held = crate::tests::hold_selection_session(studio);
        let dispatch = studio.begin_sheet_control(&origin, control);
        (deferred_serial(dispatch), held)
    }
    #[cfg(unix)]
    fn defer(studio: &mut Studio, control: SheetControl) -> u64 {
        let (serial, held) = defer_held(studio, control);
        crate::tests::release_selection_session(held);
        serial
    }

    #[cfg(unix)]
    #[test]
    fn repeated_dispatch_keeps_one_queued_intent_and_executes_once() {
        let mut studio = studio();
        let (serial, held) = defer_held(&mut studio, SheetControl::Add);
        let origin = studio.metadata.clone();
        assert!(matches!(
            studio.begin_sheet_control(&origin, SheetControl::Add),
            SheetDispatch::Refused
        ));
        assert_eq!(studio.sheets.pending.as_ref().unwrap().serial, serial);
        crate::tests::release_selection_session(held);
        assert!(!studio.retry_sheet_control(serial));
        assert!(studio.sheets.pending.is_none());
        assert_eq!(studio.handle.sheet_tabs().1.len(), 2);
        assert!(!studio.retry_sheet_control(serial));
        assert_eq!(studio.handle.sheet_tabs().1.len(), 2);
    }

    #[cfg(unix)]
    #[test]
    fn deferred_switch_and_navigation_preserve_the_original_target() {
        let mut studio = studio();
        assert!(studio.sheet_action("add_sheet", json!({})));
        let second = studio.metadata.active_sheet_id;
        let serial = defer(&mut studio, SheetControl::Switch(1));
        assert!(!studio.retry_sheet_control(serial));
        assert_eq!(studio.metadata.active_sheet_id, 1);
        let snapshot = studio.handle.sheet_tabs();
        studio.sheets.observe(snapshot, &studio.metadata);
        let serial = defer(
            &mut studio,
            SheetControl::Navigate {
                from: 1,
                key: "right",
            },
        );
        assert!(!studio.retry_sheet_control(serial));
        assert_eq!(studio.metadata.active_sheet_id, second);
    }

    #[cfg(unix)]
    #[test]
    fn fresh_native_input_replaces_pending_intent_before_the_engine_runs_it() {
        let mut studio = studio();
        let (old, held) = defer_held(&mut studio, SheetControl::Add);
        // Main's pointer capture and pre-binding keystroke interceptor cancel
        // before the new input's activation can create a replacement intent.
        assert!(studio.cancel_pending_sheet_control());
        let origin = studio.metadata.clone();
        let next = deferred_serial(studio.begin_sheet_control(&origin, SheetControl::Add));
        crate::tests::release_selection_session(held);
        assert_ne!(old, next);
        assert!(!studio.retry_sheet_control(old));
        assert_eq!(studio.sheets.pending.as_ref().unwrap().serial, next);
        assert!(!studio.retry_sheet_control(next));
        assert_eq!(studio.handle.sheet_tabs().1.len(), 2);
        assert!(!studio.retry_sheet_control(old));
        assert!(!studio.retry_sheet_control(next));
        assert_eq!(studio.handle.sheet_tabs().1.len(), 2);
    }

    #[cfg(unix)]
    #[test]
    fn selection_queued_ahead_refuses_deferred_activation_without_revision_change() {
        let mut studio = studio();
        studio.handle.add_rectangle(1., 2., 3., 4.).unwrap();
        studio.refresh();
        let revision = studio.metadata.revision;
        let held = crate::tests::hold_selection_session(&studio);
        // Keep the cached native observation unchanged: the activation
        // compares the live epoch under its mutation lock.
        let selected = crate::tests::submit_ahead(
            &studio,
            "select_targets",
            json!({"targets":[{"kind":"shape","id":1}],"change":"replace"}),
        );
        let origin = studio.metadata.clone();
        let serial = deferred_serial(studio.begin_sheet_control(&origin, SheetControl::Add));
        crate::tests::release_selection_session(held);
        assert!(selected.wait().unwrap().ok);
        assert_eq!(studio.handle.metadata().revision, revision);
        assert!(!studio.retry_sheet_control(serial));
        assert!(studio.sheets.pending.is_none());
        assert_eq!(studio.handle.sheet_tabs().1.len(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn deferred_origin_is_rejected_after_switch_back_even_if_native_cache_is_old() {
        let mut studio = studio();
        let origin = studio.metadata.clone();
        let held = crate::tests::hold_selection_session(&studio);
        let ahead: Vec<_> = [
            ("add_sheet", json!({})),
            ("switch_sheet", json!({"sheet_id":1})),
        ]
        .into_iter()
        .zip(origin.revision..)
        .map(|((action, args), revision)| {
            studio.handle.submit(CommandRequest {
                command: lasercraft::command::Command::parse(action, args).unwrap(),
                expected_document_id: Some(origin.document_id.clone()),
                expected_revision: Some(revision),
                discard_document_id: None,
            })
        })
        .collect();
        let serial = deferred_serial(studio.begin_sheet_control(&origin, SheetControl::Add));
        crate::tests::release_selection_session(held);
        for reply in ahead {
            let reply = reply.wait().unwrap();
            assert!(reply.ok, "{reply:?}");
        }
        assert_eq!(studio.handle.metadata().document_id, origin.document_id);
        assert_eq!(
            studio.handle.metadata().active_sheet_id,
            origin.active_sheet_id
        );
        assert!(studio.handle.metadata().revision > origin.revision);
        assert!(!studio.retry_sheet_control(serial));
        assert_eq!(studio.handle.sheet_tabs().1.len(), 2);
    }

    #[cfg(unix)]
    #[test]
    fn pending_activation_cancels_on_editor_changes_before_execution() {
        for change in 0..3 {
            let mut studio = studio();
            let (serial, held) = defer_held(&mut studio, SheetControl::Add);
            match change {
                0 => studio.generation += 1,
                1 => studio.sheets.dialog_generation += 1,
                _ => studio.templates_open = true,
            }
            studio.reconcile_pending_sheet_control();
            crate::tests::release_selection_session(held);
            assert!(!studio.retry_sheet_control(serial));
            assert!(studio.sheets.pending.is_none());
            assert_eq!(studio.handle.sheet_tabs().1.len(), 1);
        }
    }

    #[test]
    fn controller_device_busy_reply_is_terminal_and_never_queued_as_mutex_contention() {
        let mut studio = studio();
        let origin = studio.metadata.clone();
        let refusal = sheet_reply(LiveReply {
            ok: false,
            result: None,
            code: Some("project_busy".into()),
            error: Some(
                "Finish device processing or resolve its unknown outcome before changing sheets"
                    .into(),
            ),
            session: origin.clone(),
        })
        .unwrap_err();
        assert!(matches!(refusal, SheetFailure::Refused(_)));
        let dispatch =
            studio.finish_sheet_control_attempt(&origin, SheetControl::Add, Err(refusal));
        assert!(matches!(dispatch, SheetDispatch::Refused));
        assert!(studio.sheets.pending.is_none());
        assert_eq!(studio.sheets.pending_serial, 1);
        assert_eq!(studio.handle.sheet_tabs().1.len(), 1);
    }
    #[test]
    fn accepted_add_and_switch_focus_their_new_tab() {
        let mut studio = studio();
        let old = studio.metadata.clone();
        assert!(studio.sheet_action("add_sheet", json!({})));
        let accepted = studio.handle.metadata();
        assert_ne!(accepted.active_sheet_id, old.active_sheet_id);
        let request = studio.sheets.restore_focus.as_ref().unwrap();
        assert!(request.matches(&accepted));
        assert!(!request.matches(&old));
        let key = (accepted.document_id.clone(), accepted.active_sheet_id);
        assert!(!studio.sheets.tab_focus.contains_key(&key));
        studio.prepare_sheet_focus();
        assert_eq!(studio.metadata, accepted);
        sync_tabs(&mut studio);
        assert_eq!(studio.sheet_focus_key(), Some(key.clone()));
        // Resolution must retain the exact target until the render creates its
        // handle, rather than consuming it or choosing the canvas/old sheet.
        assert!(!studio.sheets.tab_focus.contains_key(&key));
        assert!(studio.sheets.restore_focus.is_some());
        assert!(studio.sheet_action("switch_sheet", json!({"sheet_id":1})));
        assert_eq!(studio.sheets.restore_focus.as_ref().unwrap().sheet_id, 1);
        studio.prepare_sheet_focus();
        sync_tabs(&mut studio);
        assert_eq!(
            studio.sheet_focus_key(),
            Some((studio.metadata.document_id.clone(), 1))
        );
    }

    #[test]
    fn fresh_input_or_superseded_context_drops_unresolved_accepted_focus() {
        for change in 0..3 {
            let mut studio = studio();
            assert!(studio.sheet_action("add_sheet", json!({})));
            assert!(studio.sheets.restore_focus.is_some());
            match change {
                0 => {
                    // The actual native input admission boundary clears both
                    // deferred mutations and unresolved accepted focus.
                    assert!(studio.cancel_pending_sheet_control());
                }
                1 => {
                    studio.handle.add_rectangle(1., 2., 3., 4.).unwrap();
                }
                _ => studio.templates_open = true,
            }
            studio.prepare_sheet_focus();
            assert!(studio.sheets.restore_focus.is_none());
            assert!(studio.sheet_focus_key().is_none());
        }
    }
    fn sync_tabs(studio: &mut Studio) {
        let snapshot = studio.handle.sheet_tabs();
        studio.sheets.observe(snapshot, &studio.metadata);
    }
    #[cfg(unix)]
    fn owned_dialog(studio: &mut Studio, kind: DialogKind) {
        studio.cancel_pending_sheet_control();
        sync_tabs(studio);
        studio.sheets.dialog = Some(SheetDialog {
            origin: studio.metadata.clone(),
            generation: studio.sheets.dialog_generation,
            kind,
            error: None,
            can_restore: true,
        });
    }
    #[cfg(unix)]
    fn deferred_serial(dispatch: SheetDispatch) -> u64 {
        let SheetDispatch::Deferred(serial) = dispatch else {
            panic!("Expected contention");
        };
        serial
    }

    #[cfg(unix)]
    #[test]
    fn corrected_rename_waits_with_draft_intact_then_commits_exactly_once() {
        let mut studio = studio();
        rename(&mut studio, "   ");
        assert!(matches!(
            studio.begin_sheet_rename(),
            SheetDispatch::Refused
        ));
        assert!(studio.sheets.dialog.as_ref().unwrap().error.is_some());
        if let DialogKind::Rename { value, .. } = &mut studio.sheets.dialog.as_mut().unwrap().kind {
            *value = "Body".into();
        }
        let held = crate::tests::hold_selection_session(&studio);
        let serial = deferred_serial(studio.begin_sheet_rename());
        assert!(
            matches!(&studio.sheets.dialog.as_ref().unwrap().kind, DialogKind::Rename { value, .. } if value == "Body")
        );
        assert!(studio.sheets.dialog.as_ref().unwrap().error.is_none());
        crate::tests::release_selection_session(held);
        assert!(!studio.retry_sheet_control(serial));
        assert!(studio.sheets.dialog.is_none());
        assert_eq!(studio.handle.sheet_tabs().1[0].name, "Body");
        let accepted = studio.handle.metadata();
        assert!(!studio.retry_sheet_control(serial));
        assert_eq!(studio.handle.metadata(), accepted);
    }

    #[cfg(unix)]
    #[test]
    fn edited_or_cancelled_queued_rename_never_applies_its_frozen_old_text() {
        for edit in [true, false] {
            let mut studio = studio();
            rename(&mut studio, "Old draft");
            let held = crate::tests::hold_selection_session(&studio);
            let serial = deferred_serial(studio.begin_sheet_rename());
            studio.cancel_pending_sheet_control();
            crate::tests::release_selection_session(held);
            if edit {
                if let DialogKind::Rename { value, .. } =
                    &mut studio.sheets.dialog.as_mut().unwrap().kind
                {
                    *value = "Replacement draft".into();
                }
            } else {
                studio.sheets.dialog = None;
            }
            assert!(!studio.retry_sheet_control(serial));
            assert_eq!(studio.handle.sheet_tabs().1[0].name, "Sheet 1");
            if edit {
                assert!(
                    matches!(&studio.sheets.dialog.as_ref().unwrap().kind, DialogKind::Rename { value, .. } if value == "Replacement draft")
                );
                assert!(matches!(
                    studio.begin_sheet_rename(),
                    SheetDispatch::Complete(_)
                ));
                assert_eq!(studio.handle.sheet_tabs().1[0].name, "Replacement draft");
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn queued_dialog_duplicate_executes_once_and_move_keeps_original_index() {
        let mut studio = studio();
        studio.handle.add_rectangle(1., 2., 3., 4.).unwrap();
        studio.refresh();
        owned_dialog(&mut studio, DialogKind::Menu(1));
        let held = crate::tests::hold_selection_session(&studio);
        let serial = deferred_serial(studio.begin_sheet_menu_action("duplicate"));
        assert!(studio.sheets.dialog.is_some());
        crate::tests::release_selection_session(held);
        assert!(!studio.retry_sheet_control(serial));
        assert!(studio.sheets.dialog.is_none());
        assert_eq!(studio.handle.sheet_tabs().1.len(), 2);
        assert!(!studio.retry_sheet_control(serial));
        assert_eq!(studio.handle.sheet_tabs().1.len(), 2);
        assert!(studio.sheet_action("add_sheet", json!({})));
        let id = studio.metadata.active_sheet_id;
        owned_dialog(&mut studio, DialogKind::Menu(id));
        let held = crate::tests::hold_selection_session(&studio);
        let serial = deferred_serial(studio.begin_sheet_menu_action("left"));
        crate::tests::release_selection_session(held);
        // Repainting a different local ordering must not recompute the request.
        studio.sheets.tabs.reverse();
        assert!(!studio.retry_sheet_control(serial));
        assert_eq!(studio.handle.sheet_tabs().1[1].id, id);
    }

    #[cfg(unix)]
    #[test]
    fn queued_confirmed_delete_cancelled_by_escape_never_removes_artwork() {
        let mut studio = studio();
        assert!(studio.sheet_action("add_sheet", json!({})));
        studio.handle.add_rectangle(1., 2., 3., 4.).unwrap();
        studio.refresh();
        let id = studio.metadata.active_sheet_id;
        owned_dialog(&mut studio, DialogKind::Delete(id));
        let before = studio.handle.editor_snapshot();
        let held = crate::tests::hold_selection_session(&studio);
        let serial = deferred_serial(studio.begin_sheet_menu_action("confirm-delete"));
        studio.cancel_pending_sheet_control();
        studio.sheets.dialog = None;
        crate::tests::release_selection_session(held);
        assert!(!studio.retry_sheet_control(serial));
        assert_eq!(studio.handle.editor_snapshot(), before);
        assert_eq!(studio.handle.sheet_tabs().1.len(), 2);
    }

    #[cfg(unix)]
    #[test]
    fn changed_dialog_generation_and_stale_opening_read_cannot_apply_late() {
        let mut studio = studio();
        rename(&mut studio, "Old draft");
        let held = crate::tests::hold_selection_session(&studio);
        let serial = deferred_serial(studio.begin_sheet_rename());
        studio.sheets.dialog_generation += 1;
        owned_dialog(&mut studio, DialogKind::Menu(1));
        crate::tests::release_selection_session(held);
        assert!(!studio.retry_sheet_control(serial));
        assert!(matches!(
            studio.sheets.dialog.as_ref().unwrap().kind,
            DialogKind::Menu(1)
        ));
        assert!(studio.sheets.dialog.as_ref().unwrap().error.is_none());
        assert_eq!(studio.handle.sheet_tabs().1[0].name, "Sheet 1");
        studio.sheets.dialog = None;
        let origin = studio.metadata.clone();
        let held = crate::tests::hold_selection_session(&studio);
        let added = crate::tests::submit_ahead(&studio, "add_sheet", json!({}));
        let serial = deferred_serial(studio.begin_sheet_control(&origin, SheetControl::Menu(1)));
        crate::tests::release_selection_session(held);
        assert!(added.wait().unwrap().ok);
        crate::tests::drain_commands(&mut studio);
        assert!(matches!(
            studio.retry_sheet_intent(serial),
            SheetRetry::Done
        ));
        assert!(studio.sheets.dialog.is_none());
    }

    #[cfg(unix)]
    #[test]
    fn opening_read_and_overview_load_share_one_token() {
        let mut studio = studio();
        sync_tabs(&mut studio);
        let origin = studio.metadata.clone();
        let held = crate::tests::hold_selection_session(&studio);
        let serial = deferred_serial(studio.begin_sheet_control(&origin, SheetControl::Overview));
        crate::tests::release_selection_session(held);
        crate::tests::drain_commands(&mut studio);
        let SheetRetry::Complete(SheetControlEffect::Open(open)) =
            studio.retry_sheet_intent(serial)
        else {
            panic!("Expected original overview snapshot");
        };
        assert_eq!(open.continuation.serial, serial);
        let mut ticket = open.continuation;
        studio.sheets.dialog_generation += 1;
        let generation = studio.sheets.dialog_generation;
        owned_dialog(&mut studio, DialogKind::Overview);
        ticket.dialog_generation = generation;
        ticket.intent = SheetIntent {
            operation: SheetOperation::OverviewLoad,
            owner: Some(generation),
        };
        studio.sheets.pending = Some(ticket.clone());
        studio.sheets.overview_loading = true;
        let held = crate::tests::hold_selection_session(&studio);
        let mut read = studio.handle.submit_sheet_overview(
            &origin.document_id,
            origin.revision,
            ticket.selection.epoch,
        );
        assert!(read.try_take().is_none());
        crate::tests::release_selection_session(held);
        studio.finish_overview_read(&ticket, super::overview_geometry(read.wait()));
        assert!(studio.sheets.pending.is_none());
        assert!(!studio.sheets.overview_loading);
        assert_eq!(studio.sheets.overview.len(), 1);
    }
}
