use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use corv::{
    DiscussBroadcast, DiscussMcpStatus, DiscussSessionId, DiscussStreamEvent, DiscussUtilityPayload,
    ElicitationRequestId, PermissionRequestId, ProviderRuntimeState,
};

use super::super::BridgeError;
use crate::application_ui::labels::{chat as chat_labels, discuss as labels};

const SESSION_LIMIT: usize = 64;
const HISTORY_LIMIT: usize = 256;
const REQUEST_LIMIT: usize = 64;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SessionPhase {
    Starting,
    Ready,
    Failed,
    Cancelled,
    Disposed,
    Stopped,
}

impl SessionPhase {
    fn terminal(self) -> bool {
        matches!(self, Self::Failed | Self::Cancelled | Self::Disposed | Self::Stopped)
    }
}

#[derive(Clone)]
pub struct SessionSnapshot {
    pub id: DiscussSessionId,
    pub phase: SessionPhase,
    pub events: VecDeque<Arc<DiscussStreamEvent>>,
    pub pending: Vec<Arc<DiscussStreamEvent>>,
    pub utilities: Vec<Arc<DiscussStreamEvent>>,
    pub is_inspector: bool,
    pub warning: Option<String>,
    pub mcp_status: Option<DiscussMcpStatus>,
    /// Absolute offset of the first retained event; grows as the bounded buffer evicts its front.
    pub truncated_events: u64,
    /// Absolute offset of the first event belonging to the current connection generation.
    pub epoch_start_offset: u64,
    pub command_error: Option<String>,
    /// Per-session stream epoch; advances when a terminal or failed-start session is reconnected.
    pub(crate) connection_generation: u64,
    /// Whether this connection received an explicit SessionReady broadcast.
    pub(crate) ready_broadcast: bool,
    /// Corv's own record of a prompt in flight; a provider's history replay never sets it.
    pub(crate) turn_active: bool,
    last_sequence: u64,
    created_sequence: u64,
}

impl SessionSnapshot {
    pub(crate) fn is_ready(&self) -> bool {
        self.phase == SessionPhase::Ready
    }

    pub(crate) fn connection_failed(&self) -> bool {
        self.phase.terminal() || self.command_error.is_some()
    }

    pub(crate) fn accepting_stream(&self) -> bool {
        self.phase == SessionPhase::Ready || (self.phase == SessionPhase::Starting && self.command_error.is_none())
    }

    pub(crate) fn phase_label(&self) -> &'static str {
        match self.phase {
            SessionPhase::Starting => chat_labels::SESSION_STARTING,
            SessionPhase::Ready => chat_labels::SESSION_READY,
            SessionPhase::Failed => chat_labels::SESSION_FAILED,
            SessionPhase::Cancelled => chat_labels::SESSION_CANCELLED,
            SessionPhase::Disposed => chat_labels::SESSION_DISPOSED,
            SessionPhase::Stopped => chat_labels::SESSION_STOPPED,
        }
    }

    fn update_utility(&mut self, event: &Arc<DiscussStreamEvent>) {
        let DiscussStreamEvent::UtilityUpdate { utility, .. } = event.as_ref() else {
            return;
        };
        self.utilities.retain(|old| {
            let DiscussStreamEvent::UtilityUpdate { utility: old, .. } = old.as_ref() else {
                return true;
            };
            match (&utility.payload, &old.payload) {
                (DiscussUtilityPayload::TodoSnapshot { .. }, DiscussUtilityPayload::TodoSnapshot { .. }) => false,
                (
                    DiscussUtilityPayload::Subagent { subagent },
                    DiscussUtilityPayload::Subagent { subagent: previous },
                ) => subagent.capture_id != previous.capture_id,
                _ => true,
            }
        });
        if self.utilities.len() == REQUEST_LIMIT {
            self.utilities.remove(0);
            self.warning = Some(labels::UTILITY_EVICTED.into());
        }
        self.utilities.push(Arc::clone(event));
    }
}

#[derive(Clone, Default)]
pub struct Snapshot {
    pub sessions: Vec<SessionSnapshot>,
    pub providers: Vec<ProviderRuntimeState>,
    pub issue: Option<String>,
}

#[derive(Default)]
pub(super) struct State {
    sessions: HashMap<DiscussSessionId, SessionSnapshot>,
    providers: HashMap<String, ProviderRuntimeState>,
    sequence: u64,
    issue: Option<String>,
}

impl State {
    pub(super) fn snapshot(&self) -> Snapshot {
        let mut sessions: Vec<_> = self.sessions.values().cloned().collect();
        sessions.sort_by_key(|session| session.created_sequence);
        Snapshot {
            sessions,
            providers: self.providers.values().cloned().collect(),
            issue: self.issue.clone(),
        }
    }

    fn session(&mut self, id: DiscussSessionId) -> Option<&mut SessionSnapshot> {
        if !self.sessions.contains_key(&id) && self.sessions.len() == SESSION_LIMIT {
            let oldest = self
                .sessions
                .values()
                .filter(|session| session.pending.is_empty())
                .min_by_key(|session| session.last_sequence)
                .map(|session| session.id);
            if let Some(oldest) = oldest {
                self.sessions.remove(&oldest);
                self.issue = Some(labels::HISTORY_EVICTED.into());
            } else {
                self.issue = Some(labels::UNANSWERED_SESSION_CAPACITY.into());
                return None;
            }
        }
        self.sequence += 1;
        Some(self.sessions.entry(id).or_insert_with(|| SessionSnapshot {
            id,
            phase: SessionPhase::Starting,
            events: VecDeque::new(),
            pending: Vec::new(),
            utilities: Vec::new(),
            is_inspector: false,
            warning: None,
            mcp_status: None,
            truncated_events: 0,
            epoch_start_offset: 0,
            command_error: None,
            connection_generation: 0,
            ready_broadcast: false,
            turn_active: false,
            last_sequence: self.sequence,
            created_sequence: self.sequence,
        }))
    }

    pub(super) fn stream(&mut self, event: DiscussStreamEvent) -> Option<DiscussSessionId> {
        let id = session_id(&event);
        let critical = matches!(
            event,
            DiscussStreamEvent::PermissionRequested { .. } | DiscussStreamEvent::ElicitationRequested { .. }
        );
        let sequence = self.sequence + 1;
        let Some(session) = self.session(id) else {
            return critical.then_some(id);
        };
        if session.phase.terminal() {
            return None;
        }
        session.last_sequence = sequence;
        let event = Arc::new(event);
        if critical {
            if session.pending.len() == REQUEST_LIMIT {
                session.warning = Some(labels::PENDING_CAPACITY.into());
                return Some(id);
            }
            session.pending.push(Arc::clone(&event));
        }
        match event.as_ref() {
            DiscussStreamEvent::SessionFailed { .. } => {
                session.phase = SessionPhase::Failed;
                session.pending.clear();
            }
            _ => session.phase = SessionPhase::Ready,
        }
        session.update_utility(&event);
        if session.events.len() == HISTORY_LIMIT {
            session.events.pop_front();
            session.truncated_events += 1;
        }
        session.events.push_back(event);
        None
    }

    pub(super) fn broadcast(&mut self, event: DiscussBroadcast) {
        match event {
            DiscussBroadcast::SessionReady { discuss_session_id } => {
                if let Some(session) = self.session(discuss_session_id)
                    && !session.phase.terminal()
                {
                    session.phase = SessionPhase::Ready;
                    session.ready_broadcast = true;
                }
            }
            DiscussBroadcast::SessionActivity {
                discuss_session_id,
                active,
            } => {
                if let Some(session) = self.session(discuss_session_id) {
                    session.turn_active = active;
                }
            }
            DiscussBroadcast::SessionWarning {
                discuss_session_id,
                warning,
                ..
            } => {
                if let Some(session) = self.session(discuss_session_id) {
                    session.warning = Some(warning);
                }
            }
            DiscussBroadcast::McpStatus {
                discuss_session_id,
                status,
                ..
            } => {
                if let Some(session) = self.session(discuss_session_id) {
                    session.mcp_status = Some(status);
                }
            }
            DiscussBroadcast::ProviderRuntimeChanged { state } => {
                if self.providers.contains_key(&state.provider_name) || self.providers.len() < SESSION_LIMIT {
                    self.providers.insert(state.provider_name.clone(), state);
                } else {
                    self.issue = Some(labels::PROVIDER_CAPACITY.into());
                }
            }
            DiscussBroadcast::ServerStopped => {
                for session in self.sessions.values_mut() {
                    if !session.phase.terminal() {
                        session.phase = SessionPhase::Stopped;
                    }
                    session.pending.clear();
                }
            }
            DiscussBroadcast::ServerStarted => {}
        }
    }

    pub(super) fn permission_answered(&mut self, id: DiscussSessionId, request: PermissionRequestId) {
        if let Some(session) = self.sessions.get_mut(&id) {
            session.pending.retain(|event| !matches!(event.as_ref(), DiscussStreamEvent::PermissionRequested { permission_request_id, .. } if *permission_request_id == request));
            session.command_error = None;
        }
    }

    pub(super) fn elicitation_answered(&mut self, id: DiscussSessionId, request: ElicitationRequestId) {
        if let Some(session) = self.sessions.get_mut(&id) {
            session.pending.retain(|event| !matches!(event.as_ref(), DiscussStreamEvent::ElicitationRequested { elicitation_request_id, .. } if *elicitation_request_id == request));
            session.command_error = None;
        }
    }

    pub(super) fn close(&mut self, id: DiscussSessionId, dispose: bool) {
        if let Some(session) = self.sessions.get_mut(&id) {
            session.phase = if dispose {
                SessionPhase::Disposed
            } else {
                SessionPhase::Cancelled
            };
            session.pending.clear();
            session.command_error = None;
            session.turn_active = false;
        }
    }

    pub(super) fn prepare_reconnect(&mut self, id: DiscussSessionId) -> Result<bool, BridgeError> {
        let was_known = self.sessions.contains_key(&id);
        let Some(session) = self.session(id) else {
            return Err(BridgeError::SessionCapacity);
        };
        if session.is_inspector {
            return Ok(false);
        }
        if !was_known {
            session.phase = SessionPhase::Starting;
            return Ok(true);
        }
        if session.phase.terminal() || (session.phase == SessionPhase::Starting && session.command_error.is_some()) {
            session.epoch_start_offset = session
                .truncated_events
                .saturating_add(session.events.len() as u64);
            session.phase = SessionPhase::Starting;
            session.connection_generation = session.connection_generation.wrapping_add(1);
            session.ready_broadcast = false;
            session.turn_active = false;
            session.command_error = None;
            return Ok(true);
        }
        Ok(false)
    }

    pub(super) fn dismiss(&mut self, id: DiscussSessionId) {
        if self
            .sessions
            .get(&id)
            .is_some_and(|session| session.phase.terminal())
        {
            self.close(id, true);
        }
    }

    pub(super) fn register_inspector(&mut self, id: DiscussSessionId) -> bool {
        if let Some(session) = self.session(id) {
            session.is_inspector = true;
            return true;
        }
        false
    }

    pub(super) fn command_failed(&mut self, id: DiscussSessionId, message: String) {
        if let Some(session) = self.sessions.get_mut(&id) {
            session.command_error = Some(message);
        }
    }

    pub(super) fn interrupted(&mut self, message: String) {
        self.issue = Some(message);
    }
}

fn session_id(event: &DiscussStreamEvent) -> DiscussSessionId {
    match event {
        DiscussStreamEvent::SessionFailed { discuss_session_id, .. }
        | DiscussStreamEvent::AgentMessage { discuss_session_id, .. }
        | DiscussStreamEvent::UtilityUpdate { discuss_session_id, .. }
        | DiscussStreamEvent::PermissionRequested { discuss_session_id, .. }
        | DiscussStreamEvent::ElicitationRequested { discuss_session_id, .. } => *discuss_session_id,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reconnect_prepares_terminal_session_without_losing_retained_state() {
        let mut state = State::default();
        let id = DiscussSessionId::new();
        let request = PermissionRequestId::new();
        let event = DiscussStreamEvent::PermissionRequested {
            discuss_session_id: id,
            acp_session_id: "provider-session".into(),
            permission_request_id: request,
            payload: Box::new(
                serde_json::from_value(serde_json::json!({
                    "sessionId": "provider-session",
                    "toolCall": { "toolCallId": "read" },
                    "options": [{ "optionId": "allow", "name": "Allow", "kind": "allow_once" }]
                }))
                .unwrap(),
            ),
        };
        state.stream(event);
        let session = state.sessions.get_mut(&id).unwrap();
        session.phase = SessionPhase::Failed;
        let event_count = session.events.len();
        let epoch_end = session.truncated_events.saturating_add(event_count as u64);
        let pending_count = session.pending.len();

        assert!(state.prepare_reconnect(id).unwrap());
        let session = &state.sessions[&id];
        assert_eq!(session.phase, SessionPhase::Starting);
        assert_eq!(session.connection_generation, 1);
        assert_eq!(session.epoch_start_offset, epoch_end);
        assert_eq!(session.events.len(), event_count);
        assert_eq!(session.pending.len(), pending_count);
        assert!(!state.prepare_reconnect(id).unwrap());
    }

    #[test]
    fn reconnect_does_not_revive_disposed_inspector_identity() {
        let mut state = State::default();
        let id = DiscussSessionId::new();
        assert!(state.register_inspector(id));
        state.close(id, true);

        assert!(!state.prepare_reconnect(id).unwrap());
        assert_eq!(state.sessions[&id].phase, SessionPhase::Disposed);
        assert_eq!(state.sessions[&id].connection_generation, 0);
    }

    #[test]
    fn replayed_history_without_a_prompt_is_not_an_active_turn() {
        let mut state = State::default();
        let id = DiscussSessionId::new();
        state.stream(DiscussStreamEvent::AgentMessage {
            discuss_session_id: id,
            acp_session_id: "provider-session".into(),
            payload: corv::AcpAgentMessagePayload::Dispatch {
                session_id: "provider-session".to_owned(),
                dispatch: corv::AcpDispatchPayload::Notification {
                    method: "session/update".to_owned(),
                    params: serde_json::json!({
                        "sessionId": "provider-session",
                        "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Hello!"}}
                    }),
                },
            },
        });
        assert!(!state.sessions[&id].turn_active);

        state.broadcast(DiscussBroadcast::SessionActivity {
            discuss_session_id: id,
            active: true,
        });
        assert!(state.sessions[&id].turn_active);
        state.broadcast(DiscussBroadcast::SessionActivity {
            discuss_session_id: id,
            active: false,
        });
        assert!(!state.sessions[&id].turn_active);
    }
}
