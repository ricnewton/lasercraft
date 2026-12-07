//! The bridge between attached CLI/MCP sessions and the editor window: the
//! window publishes what it shows and its action list, and takes the actions
//! attached sessions ask it to run.
use super::{ActionError, Command, SessionHandle, SessionState};
use crate::keymap::Action;
use serde_json::{Value, json};

/// Most queued actions the window has not taken yet.
const MAX_PENDING: usize = 16;

pub(super) struct UiBridge {
    /// The window's latest `ui_state`, with its `actions` list.
    state: Option<Value>,
    pending: Vec<(u64, Action)>,
    next_request: u64,
    /// Bumped on each queued action; the window waits on it.
    requests: tokio::sync::watch::Sender<u64>,
}

impl Default for UiBridge {
    fn default() -> Self {
        Self {
            state: None,
            pending: Vec::new(),
            next_request: 1,
            requests: tokio::sync::watch::Sender::new(0),
        }
    }
}

impl SessionState {
    pub(super) fn ui_action(&mut self, command: Command) -> Result<Value, ActionError> {
        let no_window = || {
            ActionError::new(
                "no_editor_window",
                "No editor window is open in this session",
            )
        };
        match command {
            Command::UiState(_) => {
                let mut state = self.ui.state.clone().ok_or_else(no_window)?;
                if let Some(map) = state.as_object_mut() {
                    map.remove("actions");
                }
                Ok(state)
            }
            Command::ListActions(_) => {
                let state = self.ui.state.as_ref().ok_or_else(no_window)?;
                Ok(json!({"actions": state["actions"].clone()}))
            }
            Command::RunAction(args) => {
                if args.action.person_only() {
                    return Err(ActionError::new(
                        "person_only",
                        format!(
                            "{} leads to laser output, so a person starts it in the window",
                            args.action.label()
                        ),
                    ));
                }
                let state = self.ui.state.as_ref().ok_or_else(no_window)?;
                if let Some(reason) = state["actions"]
                    .as_array()
                    .and_then(|actions| actions.iter().find(|a| a["id"] == args.action.name()))
                    .and_then(|a| a["disabled"].as_str())
                {
                    return Err(ActionError::new("action_unavailable", reason.to_owned()));
                }
                if self.ui.pending.len() >= MAX_PENDING {
                    return Err(ActionError::new(
                        "busy",
                        "The editor window has not taken earlier actions yet",
                    ));
                }
                let request = self.ui.next_request;
                self.ui.next_request += 1;
                self.ui.pending.push((request, args.action));
                self.ui.requests.send_replace(request);
                Ok(json!({"queued": true, "request": request, "action": args.action}))
            }
            _ => unreachable!("not a UI command"),
        }
    }
}

impl SessionHandle {
    /// The editor window publishes what it shows and its actions. Never
    /// waits for the session lock: false when it is busy, so the window
    /// tries again shortly.
    pub fn publish_ui_state(&self, state: Value) -> bool {
        match self.state.try_lock() {
            Some(mut guard) => {
                guard.ui.state = Some(state);
                true
            }
            None => false,
        }
    }
    /// The window is gone: attached sessions get `no_editor_window`.
    pub fn clear_ui_state(&self) {
        let mut guard = self.state.lock();
        guard.ui.state = None;
        guard.ui.pending.clear();
    }
    pub fn has_ui_requests(&self) -> bool {
        self.state
            .try_lock()
            .is_some_and(|guard| !guard.ui.pending.is_empty())
    }
    /// Actions attached sessions queued for the window, oldest first.
    pub fn take_ui_requests(&self) -> Vec<(u64, Action)> {
        std::mem::take(&mut self.state.lock().ui.pending)
    }
    /// Changes when an attached session queues an action.
    pub fn subscribe_ui_requests(&self) -> tokio::sync::watch::Receiver<u64> {
        self.state.lock().ui.requests.subscribe()
    }
}
