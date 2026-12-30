use std::collections::{HashMap, VecDeque};
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::sync::Arc;

use corv::{
    AcpAgentMessagePayload, AcpDispatchPayload, ConfigOptionsOutput, DiscussBroadcast, DiscussMcpStatus,
    DiscussSessionId, DiscussSessionModes, DiscussStreamEvent, DiscussSubagentRecord, DiscussSubagentSurfaceState,
    DiscussUtilityPayload, ElicitationRequestId, PermissionRequestId, ProviderRuntimeState,
};

use super::super::BridgeError;
use hades::utils::session_enqueue::SessionEligibility;
use serde::{Deserialize, Serialize};

const SESSION_LIMIT: usize = 64;
const HISTORY_LIMIT: usize = 256;
const COMPLETED_TURN_LIMIT: usize = 10;
/// Marks a user turn the host queue dispatched, as opposed to one a provider replayed.
const ACCEPTED_TURN_META: &str = "yach.me/acceptedTurn";
const REQUEST_LIMIT: usize = 64;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SessionPhase {
    Starting,
    Ready,
    Failed,
    Cancelled,
    Disposed,
    Stopped,
}

/// A retained bridge warning, including provider-supplied warnings.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SessionIssue {
    UtilityEvicted,
    HistoryEvicted,
    UnansweredSessionCapacity,
    PendingCapacity,
    ProviderCapacity,
    StreamClosed,
    MissedBroadcasts(u64),
    FailureRelayUnavailable,
    ProviderWarning(String),
}

impl SessionPhase {
    pub(super) fn terminal(self) -> bool {
        matches!(self, Self::Failed | Self::Cancelled | Self::Disposed | Self::Stopped)
    }
}

/// Connection capabilities for one worker revision.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectionRecord {
    pub revision: u64,
    pub worker_ready: bool,
    pub audio_input: bool,
}

#[derive(Clone)]
pub struct SessionSnapshot {
    pub id: DiscussSessionId,
    pub phase: SessionPhase,
    pub events: VecDeque<Arc<DiscussStreamEvent>>,
    pub pending: Vec<Arc<DiscussStreamEvent>>,
    pub utilities: Vec<Arc<DiscussStreamEvent>>,
    pub is_inspector: bool,
    pub warning: Option<SessionIssue>,
    pub mcp_status: Option<DiscussMcpStatus>,
    /// Absolute offset of the first retained event; grows as the bounded buffer evicts its front.
    pub truncated_events: u64,
    /// Absolute offset of the first event belonging to the current connection generation.
    pub epoch_start_offset: u64,
    pub command_error: Option<String>,
    /// Per-session stream epoch; advances when a terminal or failed-start session is reconnected.
    pub connection_generation: u64,
    pub connection: Option<ConnectionRecord>,
    pub connection_resync: bool,
    /// Whether this connection received an explicit SessionReady broadcast.
    pub ready_broadcast: bool,
    /// Corv's own record of a prompt in flight; a provider's history replay never sets it.
    pub turn_active: bool,
    pub(crate) idle_revision: u64,
    last_sequence: u64,
    created_sequence: u64,
}

/// Cheap change marker for one session; equal revisions mean its snapshot did not change.
/// Events are shared and immutable, so a changed queue always ends in a different event.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SessionRevision {
    phase: SessionPhase,
    connection_generation: u64,
    connection: Option<ConnectionRecord>,
    connection_resync: bool,
    ready_broadcast: bool,
    turn_active: bool,
    epoch_start_offset: u64,
    event_end: u64,
    last_event: Option<*const DiscussStreamEvent>,
    pending: (usize, Option<*const DiscussStreamEvent>),
    utilities: (usize, Option<*const DiscussStreamEvent>),
    warning: Option<SessionIssue>,
    mcp_status: Option<DiscussMcpStatus>,
    command_error: Option<String>,
}

impl SessionRevision {
    /// Whether only the event history moved: a reader of [`SessionSnapshot::without_events`] sees no change.
    pub fn same_outside_events(&self, other: &Self) -> bool {
        self.phase == other.phase
            && self.connection_generation == other.connection_generation
            && self.connection == other.connection
            && self.connection_resync == other.connection_resync
            && self.ready_broadcast == other.ready_broadcast
            && self.turn_active == other.turn_active
            && self.epoch_start_offset == other.epoch_start_offset
            && self.pending == other.pending
            && self.utilities == other.utilities
            && self.warning == other.warning
            && self.mcp_status == other.mcp_status
            && self.command_error == other.command_error
    }
}

impl SessionSnapshot {
    pub fn revision(&self) -> SessionRevision {
        SessionRevision {
            phase: self.phase,
            connection_generation: self.connection_generation,
            connection: self.connection.clone(),
            connection_resync: self.connection_resync,
            ready_broadcast: self.ready_broadcast,
            turn_active: self.turn_active,
            epoch_start_offset: self.epoch_start_offset,
            event_end: self.truncated_events + self.events.len() as u64,
            last_event: self.events.back().map(Arc::as_ptr),
            pending: (self.pending.len(), self.pending.last().map(Arc::as_ptr)),
            utilities: (self.utilities.len(), self.utilities.last().map(Arc::as_ptr)),
            warning: self.warning.clone(),
            mcp_status: self.mcp_status,
            command_error: self.command_error.clone(),
        }
    }

    /// A copy with an empty event history, for reads that need the session's state but not its stream.
    pub fn without_events(&self) -> Self {
        Self {
            id: self.id,
            phase: self.phase,
            events: VecDeque::new(),
            pending: self.pending.clone(),
            utilities: self.utilities.clone(),
            is_inspector: self.is_inspector,
            warning: self.warning.clone(),
            mcp_status: self.mcp_status,
            truncated_events: self.truncated_events,
            epoch_start_offset: self.epoch_start_offset,
            command_error: self.command_error.clone(),
            connection_generation: self.connection_generation,
            connection: self.connection.clone(),
            connection_resync: self.connection_resync,
            ready_broadcast: self.ready_broadcast,
            turn_active: self.turn_active,
            last_sequence: self.last_sequence,
            idle_revision: self.idle_revision,
            created_sequence: self.created_sequence,
        }
    }

    pub fn is_ready(&self) -> bool {
        self.phase == SessionPhase::Ready
    }

    /// Whether this connection can accept direct audio now.
    pub fn direct_audio_available(&self) -> bool {
        !self.phase.terminal()
            && !self.connection_resync
            && self
                .connection
                .as_ref()
                .is_some_and(|record| record.worker_ready && record.audio_input)
    }

    pub fn connection_failed(&self) -> bool {
        self.phase.terminal() || self.command_error.is_some()
    }

    pub(crate) fn accepting_stream(&self) -> bool {
        self.phase == SessionPhase::Ready || (self.phase == SessionPhase::Starting && self.command_error.is_none())
    }

    /// The latest record of each subagent this session reported.
    pub fn subagents(&self) -> impl Iterator<Item = &DiscussSubagentRecord> {
        self.utilities
            .iter()
            .filter_map(|event| match event.as_ref() {
                DiscussStreamEvent::UtilityUpdate { utility, .. } => match &utility.payload {
                    DiscussUtilityPayload::Subagent { subagent } => Some(subagent),
                    _ => None,
                },
                _ => None,
            })
    }

    /// How many of the session's subagents are working now.
    pub fn live_subagents(&self) -> usize {
        self.subagents()
            .filter(|subagent| subagent.surface_state == DiscussSubagentSurfaceState::Live)
            .count()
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
                (DiscussUtilityPayload::BackgroundWork { .. }, DiscussUtilityPayload::BackgroundWork { .. }) => false,
                (
                    DiscussUtilityPayload::Subagent { subagent },
                    DiscussUtilityPayload::Subagent { subagent: previous },
                ) => subagent.capture_id != previous.capture_id,
                _ => true,
            }
        });
        if self.utilities.len() == REQUEST_LIMIT {
            let oldest = self
                .utilities
                .iter()
                .position(|event| {
                    !matches!(event.as_ref(), DiscussStreamEvent::UtilityUpdate { utility, .. }
                        if matches!(&utility.payload, DiscussUtilityPayload::BackgroundWork { .. }))
                })
                .unwrap_or(0);
            self.utilities.remove(oldest);
            self.warning = Some(SessionIssue::UtilityEvicted);
        }
        self.utilities.push(Arc::clone(event));
    }

    /// Evict whole old turns at provider stop markers; retain the original event offsets.
    fn trim_completed_turns(&mut self) {
        let Some((boundary, _)) = self
            .events
            .iter()
            .enumerate()
            .rev()
            .filter(|(_, event)| {
                matches!(
                    event.as_ref(),
                    DiscussStreamEvent::AgentMessage {
                        payload: AcpAgentMessagePayload::StopReason { .. },
                        ..
                    }
                )
            })
            .nth(COMPLETED_TURN_LIMIT)
        else {
            return;
        };
        let removed = boundary + 1;
        self.events.drain(..removed);
        self.truncated_events += removed as u64;
    }

    fn background_unavailable(&mut self) {
        for event in &mut self.utilities {
            if !matches!(event.as_ref(), DiscussStreamEvent::UtilityUpdate { utility, .. }
                if matches!(&utility.payload, DiscussUtilityPayload::BackgroundWork { .. }))
            {
                continue;
            }
            if let DiscussStreamEvent::UtilityUpdate { utility, .. } = Arc::make_mut(event)
                && let DiscussUtilityPayload::BackgroundWork { available, .. } = &mut utility.payload
            {
                *available = false;
            }
        }
    }
}

#[derive(Clone, Default)]
pub struct Snapshot {
    pub sessions: Vec<SessionSnapshot>,
    pub providers: Vec<ProviderRuntimeState>,
    pub issue: Option<SessionIssue>,
}

/// [`Snapshot`] borrowed from the bridge for one read, so no session's events are copied.
pub struct SnapshotRef<'a> {
    pub sessions: Vec<&'a SessionSnapshot>,
    pub providers: Vec<&'a ProviderRuntimeState>,
    pub issue: Option<&'a SessionIssue>,
}

#[derive(Default)]
pub(super) struct State {
    sessions: HashMap<DiscussSessionId, SessionSnapshot>,
    agent_admissions: HashMap<DiscussSessionId, Option<u64>>,
    providers: HashMap<String, ProviderRuntimeState>,
    /// Whether the installed providers were listed; until then the map holds only those announced since.
    providers_listed: bool,
    /// Each session's last-read config options and modes, for the connection they were read on. A session's
    /// own `config_option_update` or `current_mode_update` drops them, as does a new connection.
    held_options: HashMap<DiscussSessionId, (u64, Arc<ConfigOptionsOutput>)>,
    held_modes: HashMap<DiscussSessionId, (u64, Option<DiscussSessionModes>)>,
    sequence: u64,
    issue: Option<SessionIssue>,
}

impl State {
    pub(super) fn apply_connection_fact(&mut self, id: DiscussSessionId, record: ConnectionRecord) {
        if let Some(session) = self.sessions.get_mut(&id)
            && !(session.phase.terminal() && record.audio_input)
            && session
                .connection
                .as_ref()
                .is_none_or(|old| record.revision > old.revision || *old == record)
        {
            session.connection = Some(record);
        }
    }

    pub(super) fn apply_connection_seed(
        &mut self,
        id: DiscussSessionId,
        generation: u64,
        record: ConnectionRecord,
    ) -> bool {
        let Some(session) = self.sessions.get_mut(&id) else {
            return false;
        };
        if session.connection_generation != generation || session.phase.terminal() {
            return false;
        }
        if let Some(old) = &session.connection {
            if old.revision == record.revision && *old != record {
                return false;
            }
            if old.revision > record.revision {
                session.connection_resync = false;
                return true;
            }
        }
        session.connection = Some(record);
        session.connection_resync = false;
        true
    }

    pub(super) fn mark_connection_unknown(&mut self, id: DiscussSessionId) {
        if let Some(session) = self.sessions.get_mut(&id) {
            session.connection = None;
            session.connection_resync = true;
        }
    }
    pub(super) fn recipient_eligibility(&self, id: DiscussSessionId) -> Option<SessionEligibility> {
        let session = self.sessions.get(&id)?;
        Some(SessionEligibility {
            ready: self.session_ready(id),
            admitted: self.admits_turn(id, session.connection_generation),
            busy: session.turn_active,
        })
    }

    pub(super) fn recipient_eligibilities(&self) -> HashMap<DiscussSessionId, SessionEligibility> {
        self.sessions
            .keys()
            .filter_map(|&id| self.recipient_eligibility(id).map(|value| (id, value)))
            .collect()
    }

    /// Takes the installed providers as listed; broadcasts keep them current from then on.
    pub(super) fn providers_listed(&mut self, providers: Vec<ProviderRuntimeState>) {
        self.providers = providers
            .into_iter()
            .take(SESSION_LIMIT)
            .map(|state| (state.provider_name.clone(), state))
            .collect();
        self.providers_listed = true;
    }

    /// The session's held config options, when read on its current connection.
    pub(super) fn held_options(&self, id: DiscussSessionId) -> Option<Arc<ConfigOptionsOutput>> {
        let generation = self.sessions.get(&id)?.connection_generation;
        self.held_options
            .get(&id)
            .filter(|(held, _)| *held == generation)
            .map(|(_, options)| Arc::clone(options))
    }

    pub(super) fn hold_options(&mut self, id: DiscussSessionId, generation: u64, options: Arc<ConfigOptionsOutput>) {
        self.held_options.insert(id, (generation, options));
    }

    pub(super) fn drop_options(&mut self, id: DiscussSessionId) {
        self.held_options.remove(&id);
    }

    /// The session's held modes (none when it advertises none or the read failed), when read on its current
    /// connection.
    pub(super) fn held_modes(&self, id: DiscussSessionId) -> Option<Option<DiscussSessionModes>> {
        let generation = self.sessions.get(&id)?.connection_generation;
        self.held_modes
            .get(&id)
            .filter(|(held, _)| *held == generation)
            .map(|(_, modes)| modes.clone())
    }

    pub(super) fn hold_modes(&mut self, id: DiscussSessionId, generation: u64, modes: Option<DiscussSessionModes>) {
        self.held_modes.insert(id, (generation, modes));
    }

    /// The session's current connection generation, when the bridge tracks it.
    pub(super) fn connection_generation(&self, id: DiscussSessionId) -> Option<u64> {
        self.sessions
            .get(&id)
            .map(|session| session.connection_generation)
    }

    /// The installed providers by name; `None` until they were first listed.
    pub(super) fn installed_providers(&self) -> Option<Vec<ProviderRuntimeState>> {
        let mut providers: Vec<_> = self
            .providers_listed
            .then(|| self.providers.values().cloned().collect())?;
        providers.sort_by(|a: &ProviderRuntimeState, b| a.provider_name.cmp(&b.provider_name));
        Some(providers)
    }

    pub(super) fn set_agent_admission(&mut self, id: DiscussSessionId, generation: Option<u64>) {
        self.agent_admissions.insert(id, generation);
    }

    pub(super) fn hold_agent_admission(&mut self, id: DiscussSessionId) {
        let confirmed = self
            .agent_admissions
            .get(&id)
            .copied()
            .flatten()
            .is_some_and(|generation| self.admits_turn(id, generation));
        if !confirmed {
            self.set_agent_admission(id, None);
        }
    }

    pub(super) fn admits_turn(&self, id: DiscussSessionId, generation: u64) -> bool {
        self.sessions.get(&id).is_some_and(|session| {
            !session.is_inspector
                && session.is_ready()
                && !session.connection_failed()
                && session.connection_generation == generation
                && self
                    .agent_admissions
                    .get(&id)
                    .is_none_or(|admission| *admission == Some(generation))
        })
    }

    pub(super) fn admits_unversioned_turn(&self, id: DiscussSessionId) -> bool {
        self.agent_admissions
            .get(&id)
            .is_none_or(|admission| admission.is_some_and(|generation| self.admits_turn(id, generation)))
    }
    /// Order-independent digest of session presence, phase, turn activity, pending requests, working
    /// subagents, utilities and providers.
    /// It changes when a session starts, stops or changes activity, not on each streamed chunk.
    pub(super) fn activity(&self) -> u64 {
        let mut digest = 0u64;
        for session in self.sessions.values() {
            let mut hasher = DefaultHasher::new();
            (
                session.id,
                session.phase as u8,
                session.turn_active,
                session.is_inspector,
                session.utilities.len(),
                session.pending.len(),
                session.live_subagents(),
            )
                .hash(&mut hasher);
            digest = digest.wrapping_add(hasher.finish());
        }
        for name in self.providers.keys() {
            let mut hasher = DefaultHasher::new();
            name.hash(&mut hasher);
            digest = digest.wrapping_add(hasher.finish());
        }
        digest
    }

    pub(super) fn session_ready(&self, id: DiscussSessionId) -> bool {
        self.sessions
            .get(&id)
            .is_some_and(|session| session.is_ready() && session.command_error.is_none())
    }

    pub(super) fn snapshot(&self) -> Snapshot {
        let mut sessions: Vec<_> = self.sessions.values().cloned().collect();
        sessions.sort_by_key(|session| session.created_sequence);
        Snapshot {
            sessions,
            providers: self.providers.values().cloned().collect(),
            issue: self.issue.clone(),
        }
    }

    pub(super) fn session_snapshot(&self, id: DiscussSessionId) -> Option<SessionSnapshot> {
        self.sessions.get(&id).cloned()
    }

    pub(super) fn session_ref(&self, id: DiscussSessionId) -> Option<&SessionSnapshot> {
        self.sessions.get(&id)
    }

    /// The retained state borrowed in place, sessions in creation order.
    pub(super) fn snapshot_ref(&self) -> SnapshotRef<'_> {
        let mut sessions: Vec<_> = self.sessions.values().collect();
        sessions.sort_by_key(|session| session.created_sequence);
        SnapshotRef {
            sessions,
            providers: self.providers.values().collect(),
            issue: self.issue.as_ref(),
        }
    }

    pub(super) fn session_revision(&self, id: DiscussSessionId) -> Option<SessionRevision> {
        self.sessions.get(&id).map(SessionSnapshot::revision)
    }

    pub(super) fn session(&mut self, id: DiscussSessionId) -> Option<&mut SessionSnapshot> {
        if !self.sessions.contains_key(&id) && self.sessions.len() == SESSION_LIMIT {
            let oldest = self
                .sessions
                .values()
                .filter(|session| session.pending.is_empty())
                .min_by_key(|session| session.last_sequence)
                .map(|session| session.id);
            if let Some(oldest) = oldest {
                self.sessions.remove(&oldest);
                self.issue = Some(SessionIssue::HistoryEvicted);
            } else {
                self.issue = Some(SessionIssue::UnansweredSessionCapacity);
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
            connection: None,
            connection_resync: true,
            ready_broadcast: false,
            turn_active: false,
            idle_revision: 0,
            last_sequence: self.sequence,
            created_sequence: self.sequence,
        }))
    }

    pub(super) fn stream(&mut self, event: DiscussStreamEvent) -> Option<DiscussSessionId> {
        let mut value = serde_json::to_value(&event).ok()?;
        let event = if redact_audio(&mut value) {
            serde_json::from_value(value).ok()?
        } else {
            event
        };
        let id = session_id(&event);
        match session_update_kind(&event) {
            Some("config_option_update") => {
                self.held_options.remove(&id);
            }
            Some("current_mode_update") => {
                self.held_modes.remove(&id);
            }
            _ => {}
        }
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
                session.warning = Some(SessionIssue::PendingCapacity);
                return Some(id);
            }
            session.pending.push(Arc::clone(&event));
        }
        match event.as_ref() {
            DiscussStreamEvent::SessionFailed { .. } => {
                session.phase = SessionPhase::Failed;
                session.turn_active = false;
                session.ready_broadcast = false;
                session.connection = None;
                session.pending.clear();
                session.background_unavailable();
            }
            DiscussStreamEvent::AgentMessage {
                payload: AcpAgentMessagePayload::StopReason { .. },
                ..
            } => {
                session.phase = SessionPhase::Ready;
                session
                    .pending
                    .retain(|event| !matches!(event.as_ref(), DiscussStreamEvent::ElicitationRequested { .. }));
            }
            _ => session.phase = SessionPhase::Ready,
        }
        session.update_utility(&event);
        let turn_finished = matches!(
            event.as_ref(),
            DiscussStreamEvent::AgentMessage {
                payload: AcpAgentMessagePayload::StopReason { .. },
                ..
            }
        );
        if session.events.len() == HISTORY_LIMIT {
            session.events.pop_front();
            session.truncated_events += 1;
        }
        session.events.push_back(event);
        if turn_finished {
            session.trim_completed_turns();
        }
        None
    }

    /// Records a user turn the provider accepted as ordinary retained events, so every interface
    /// reads it from the same ordered conversation. Images are named, never copied into the cache.
    /// Returns the offset of the turn's first event.
    pub(super) fn accepted_turn(
        &mut self,
        id: DiscussSessionId,
        generation: u64,
        text: &str,
        image_types: &[String],
        audio_types: &[String],
    ) -> Option<u64> {
        let session = self.sessions.get(&id)?;
        if session.connection_generation != generation || session.phase.terminal() {
            return None;
        }
        let offset = session.truncated_events + session.events.len() as u64;
        let acp_session_id = session
            .events
            .iter()
            .rev()
            .find_map(|event| match event.as_ref() {
                DiscussStreamEvent::AgentMessage { acp_session_id, .. } => Some(acp_session_id.clone()),
                _ => None,
            })
            .unwrap_or_else(|| "".into());
        let text = (!text.is_empty()).then(|| serde_json::json!({"type": "text", "text": text}));
        let images = image_types
            .iter()
            .map(|mime_type| serde_json::json!({"type": "image", "data": "", "mimeType": mime_type}));
        let audio = audio_types
            .iter()
            .map(|mime_type| serde_json::json!({"type": "audio", "data": "", "mimeType": mime_type}));
        let contents: Vec<_> = text.into_iter().chain(images).chain(audio).collect();
        if contents.is_empty() {
            return None;
        }
        for content in contents {
            let params = serde_json::json!({
                "sessionId": acp_session_id.to_string(),
                "update": {"sessionUpdate": "user_message_chunk", "content": content},
                "_meta": {ACCEPTED_TURN_META: true},
            });
            self.stream(DiscussStreamEvent::AgentMessage {
                discuss_session_id: id,
                acp_session_id: acp_session_id.clone(),
                turn_usage: None,
                turn_author: None,
                payload: AcpAgentMessagePayload::Dispatch {
                    session_id: acp_session_id.to_string(),
                    dispatch: AcpDispatchPayload::Notification {
                        method: "session/update".to_owned(),
                        params,
                    },
                },
            });
        }
        Some(offset)
    }

    pub(super) fn broadcast(&mut self, event: DiscussBroadcast) {
        match event {
            DiscussBroadcast::SessionConnection {
                discuss_session_id,
                revision,
                worker_ready,
                audio_input,
            } => {
                self.apply_connection_fact(
                    discuss_session_id,
                    ConnectionRecord {
                        revision,
                        worker_ready,
                        audio_input,
                    },
                );
            }
            DiscussBroadcast::SessionReady { discuss_session_id } => {
                if let Some(session) = self.session(discuss_session_id)
                    && !session.phase.terminal()
                {
                    if !session.ready_broadcast {
                        session.command_error = None;
                    }
                    session.phase = SessionPhase::Ready;
                    session.ready_broadcast = true;
                }
            }
            DiscussBroadcast::SessionActivity {
                discuss_session_id,
                active,
            } => {
                if let Some(session) = self.session(discuss_session_id)
                    && !session.phase.terminal()
                {
                    session.turn_active = active;
                    if !active {
                        session.idle_revision = session.idle_revision.wrapping_add(1);
                    }
                }
            }
            DiscussBroadcast::SessionWarning {
                discuss_session_id,
                warning,
                ..
            } => {
                if let Some(session) = self.session(discuss_session_id) {
                    session.warning = Some(SessionIssue::ProviderWarning(warning));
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
                    self.issue = Some(SessionIssue::ProviderCapacity);
                }
            }
            DiscussBroadcast::ProviderRemoved { provider_name } => {
                self.providers.remove(&provider_name);
            }
            DiscussBroadcast::ServerStopped => {
                for session in self.sessions.values_mut() {
                    session.turn_active = false;
                    session.ready_broadcast = false;
                    session.connection = None;
                    if !session.phase.terminal() {
                        session.phase = SessionPhase::Stopped;
                    }
                    session.pending.clear();
                    session.background_unavailable();
                }
            }
            DiscussBroadcast::ServerStarted | DiscussBroadcast::CatalogChanged => {}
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
            session.connection = None;
            session.command_error = None;
            session.turn_active = false;
            session.ready_broadcast = false;
            session.background_unavailable();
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
            session.connection = None;
            session.connection_resync = true;
            session.ready_broadcast = false;
            session.turn_active = false;
            session.command_error = None;
            if matches!(session.warning, Some(SessionIssue::ProviderWarning(_))) {
                session.warning = None;
            }
            session.background_unavailable();
            return Ok(true);
        }
        Ok(false)
    }

    /// Reserve a Sonya attachment and seed activity only for a newly reserved epoch.
    pub(super) fn prepare_sonya_reconnect(
        &mut self,
        id: DiscussSessionId,
        active_turn: bool,
    ) -> Result<Option<u64>, BridgeError> {
        let reserved = self.prepare_reconnect(id)?;
        let Some(session) = self.sessions.get_mut(&id) else {
            return Ok(None);
        };
        if reserved {
            session.turn_active = active_turn;
        } else if !session.is_inspector && matches!(session.phase, SessionPhase::Starting | SessionPhase::Ready) {
            // Invalidate reads issued before this ensure, including when it reuses a worker.
            session.connection_generation = session.connection_generation.wrapping_add(1);
            session.connection = None;
            session.connection_resync = true;
        }
        Ok(
            (!session.is_inspector && matches!(session.phase, SessionPhase::Starting | SessionPhase::Ready))
                .then_some(session.connection_generation),
        )
    }

    /// Acknowledge an ensured worker without inventing a SessionReady broadcast.
    pub(super) fn acknowledge_sonya_reconnect(&mut self, id: DiscussSessionId, generation: u64) {
        if let Some(session) = self.sessions.get_mut(&id)
            && !session.is_inspector
            && session.connection_generation == generation
            && matches!(session.phase, SessionPhase::Starting | SessionPhase::Ready)
        {
            session.phase = SessionPhase::Ready;
            session.command_error = None;
            session.connection = None;
            session.connection_resync = true;
        }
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

    /// Takes a followed host's events for one session at the host's own offsets; `replace` starts the session
    /// over at `epoch` and `start`. Pending requests are the host's to report, so replayed ones are not held.
    pub(super) fn follow_events(
        &mut self,
        id: DiscussSessionId,
        replace: bool,
        (epoch, start): (u64, u64),
        events: Vec<DiscussStreamEvent>,
    ) {
        let pending = self
            .sessions
            .get(&id)
            .map(|session| session.pending.clone())
            .unwrap_or_default();
        if replace {
            let connection = self.sessions.get(&id).map(|session| {
                (
                    session.connection.clone(),
                    session.connection_resync,
                    session.connection_generation,
                )
            });
            self.sessions.remove(&id);
            self.held_options.remove(&id);
            self.held_modes.remove(&id);
            if let Some(session) = self.session(id) {
                if let Some((record, resync, generation)) = connection.filter(|(_, _, generation)| *generation == epoch)
                {
                    session.connection = record;
                    session.connection_resync = resync;
                    session.connection_generation = generation;
                } else {
                    session.connection_generation = epoch;
                }
                session.truncated_events = start;
                session.epoch_start_offset = start;
            }
        }
        for event in events {
            if let Some(session) = self.sessions.get_mut(&id) {
                session.pending.clear();
            }
            self.stream(event);
        }
        if let Some(session) = self.sessions.get_mut(&id) {
            session.pending = pending;
        }
    }

    /// Replaces one session's pending requests with those a followed host reports.
    pub(super) fn follow_pending(&mut self, id: DiscussSessionId, pending: Vec<DiscussStreamEvent>) {
        if let Some(session) = self.session(id) {
            session.pending = pending.into_iter().map(Arc::new).collect();
        }
    }

    pub(super) fn failure_relay_unavailable(&mut self, id: DiscussSessionId) {
        if let Some(session) = self.sessions.get_mut(&id) {
            session.warning = Some(SessionIssue::FailureRelayUnavailable);
        }
    }

    pub(super) fn interrupted(&mut self, message: SessionIssue) {
        self.issue = Some(message);
        for session in self.sessions.values_mut() {
            session.background_unavailable();
        }
    }
}

fn redact_audio(value: &mut serde_json::Value) -> bool {
    match value {
        serde_json::Value::Object(object) => {
            let mut redacted = false;
            if object.get("type").and_then(serde_json::Value::as_str) == Some("audio") {
                object.insert("data".into(), serde_json::Value::String(String::new()));
                redacted = true;
            }
            for value in object.values_mut() {
                redacted |= redact_audio(value);
            }
            redacted
        }
        serde_json::Value::Array(values) => {
            let mut redacted = false;
            for value in values {
                redacted |= redact_audio(value);
            }
            redacted
        }
        _ => false,
    }
}

pub(super) fn session_id(event: &DiscussStreamEvent) -> DiscussSessionId {
    match event {
        DiscussStreamEvent::SessionFailed { discuss_session_id, .. }
        | DiscussStreamEvent::AgentMessage { discuss_session_id, .. }
        | DiscussStreamEvent::UtilityUpdate { discuss_session_id, .. }
        | DiscussStreamEvent::PermissionRequested { discuss_session_id, .. }
        | DiscussStreamEvent::ElicitationRequested { discuss_session_id, .. } => *discuss_session_id,
    }
}

/// Whether the event is a user turn the host queue recorded on acceptance. An interface that
/// already draws its own acknowledged copy of the turn skips these.
pub fn is_accepted_turn(event: &DiscussStreamEvent) -> bool {
    matches!(event, DiscussStreamEvent::AgentMessage {
        payload: AcpAgentMessagePayload::Dispatch {
            dispatch: AcpDispatchPayload::Notification { params, .. },
            ..
        },
        ..
    } if params.get("_meta").and_then(|meta| meta.get(ACCEPTED_TURN_META)).is_some())
}

/// The ACP `sessionUpdate` kind a provider notification carries, such as `config_option_update`.
fn session_update_kind(event: &DiscussStreamEvent) -> Option<&str> {
    let DiscussStreamEvent::AgentMessage {
        payload:
            AcpAgentMessagePayload::Dispatch {
                dispatch: AcpDispatchPayload::Notification { method, params },
                ..
            },
        ..
    } = event
    else {
        return None;
    };
    if method != "session/update" {
        return None;
    }
    params.get("update")?.get("sessionUpdate")?.as_str()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(revision: u64, worker_ready: bool, audio_input: bool) -> ConnectionRecord {
        ConnectionRecord {
            revision,
            worker_ready,
            audio_input,
        }
    }

    #[test]
    fn connection_revisions_and_guarded_seeds() {
        let mut state = State::default();
        let id = DiscussSessionId::new();
        state.session(id).unwrap().phase = SessionPhase::Ready;
        state.apply_connection_fact(id, record(2, true, true));
        assert!(!state.sessions[&id].direct_audio_available());
        assert!(!state.apply_connection_seed(id, 1, record(3, true, true)));
        assert!(!state.apply_connection_seed(id, 0, record(2, false, false)));
        assert!(state.sessions[&id].connection_resync);
        assert!(state.apply_connection_seed(id, 0, record(1, false, false)));
        assert!(state.sessions[&id].direct_audio_available());
        state.apply_connection_fact(id, record(2, true, true));
        state.apply_connection_fact(id, record(2, false, false));
        state.apply_connection_fact(id, record(1, false, false));
        assert_eq!(state.sessions[&id].connection, Some(record(2, true, true)));
        state.apply_connection_fact(id, record(3, true, false));
        assert_eq!(state.sessions[&id].connection, Some(record(3, true, false)));
        state.close(id, false);
        state.apply_connection_fact(id, record(4, true, true));
        assert_eq!(state.sessions[&id].connection, None);
        state.apply_connection_fact(id, record(4, false, false));
        assert_eq!(state.sessions[&id].connection, Some(record(4, false, false)));
        assert!(!state.apply_connection_seed(id, 0, record(5, false, false)));
        assert!(state.prepare_reconnect(id).unwrap());
        assert_eq!(state.sessions[&id].connection, None);
        assert!(state.sessions[&id].connection_resync);
        assert!(!state.sessions[&id].direct_audio_available());
        assert!(!state.apply_connection_seed(id, 0, record(5, true, true)));
        assert!(state.apply_connection_seed(id, 1, record(5, true, true)));
        state.mark_connection_unknown(id);
        assert!(state.sessions[&id].connection_resync);
        assert_eq!(state.sessions[&id].connection, None);
    }

    #[test]
    fn connection_clears_and_replacement_preserves_it() {
        let mut state = State::default();
        let id = DiscussSessionId::new();
        state.session(id).unwrap().phase = SessionPhase::Ready;
        assert!(state.apply_connection_seed(id, 0, record(1, true, true)));
        state.follow_events(id, true, (0, 0), vec![]);
        assert_eq!(state.sessions[&id].connection, Some(record(1, true, true)));
        assert!(!state.sessions[&id].connection_resync);
        assert_eq!(state.sessions[&id].connection_generation, 0);
        state.follow_events(id, true, (7, 0), vec![]);
        assert_eq!(state.sessions[&id].connection_generation, 7);
        assert_eq!(state.sessions[&id].connection, None);
        assert!(state.sessions[&id].connection_resync);
        state.follow_events(id, true, (0, 0), vec![]);
        state.acknowledge_sonya_reconnect(id, 0);
        assert!(state.sessions[&id].connection_resync);
        assert!(state.apply_connection_seed(id, 0, record(2, true, true)));
        state.broadcast(DiscussBroadcast::ServerStopped);
        assert_eq!(state.sessions[&id].connection, None);
    }

    #[test]
    fn failure_clears_connection_and_late_activity_cannot_revive_it() {
        let mut state = State::default();
        let id = DiscussSessionId::new();
        state.broadcast(DiscussBroadcast::SessionReady { discuss_session_id: id });
        state.session(id).unwrap().turn_active = true;
        assert!(state.apply_connection_seed(id, 0, record(1, true, true)));
        state.stream(DiscussStreamEvent::SessionFailed {
            discuss_session_id: id,
            error: corv::DiscussError::ProviderSessionNotFound,
            terminal_auth_methods: vec![],
        });
        assert_eq!(state.sessions[&id].phase, SessionPhase::Failed);
        assert_eq!(state.sessions[&id].connection, None);
        assert!(!state.sessions[&id].ready_broadcast);
        assert!(!state.sessions[&id].turn_active);
        state.broadcast(DiscussBroadcast::SessionActivity {
            discuss_session_id: id,
            active: true,
        });
        assert!(!state.sessions[&id].turn_active);
    }

    #[test]
    fn audio_is_redacted_and_audio_only_turn_is_retained() {
        let mut state = State::default();
        let id = DiscussSessionId::new();
        state.session(id).unwrap().phase = SessionPhase::Ready;
        state.stream(DiscussStreamEvent::AgentMessage {
            discuss_session_id: id, acp_session_id: "".into(), turn_usage: None, turn_author: None,
            payload: AcpAgentMessagePayload::Dispatch { session_id: String::new(), dispatch: AcpDispatchPayload::Notification {
                method: "session/update".into(), params: serde_json::json!({"update":{"content":{"type":"audio","mimeType":"audio/wav","data":"secret"}}}),
            }},
        });
        assert_eq!(state.accepted_turn(id, 0, "", &[], &["audio/wav".into()]), Some(1));
        for event in &state.sessions[&id].events {
            let DiscussStreamEvent::AgentMessage {
                payload:
                    AcpAgentMessagePayload::Dispatch {
                        dispatch: AcpDispatchPayload::Notification { params, .. },
                        ..
                    },
                ..
            } = event.as_ref()
            else {
                panic!("expected notification")
            };
            assert_eq!(params["update"]["content"]["data"], "");
            assert_eq!(params["update"]["content"]["mimeType"], "audio/wav");
        }
    }

    #[test]
    fn retained_history_evicts_the_oldest_completed_turn_at_its_boundary() {
        let mut state = State::default();
        let id = DiscussSessionId::new();
        for _ in 0..11 {
            state.session(id).unwrap().phase = SessionPhase::Ready;
            assert!(state.accepted_turn(id, 0, "hello", &[], &[]).is_some());
            state.stream(DiscussStreamEvent::AgentMessage {
                discuss_session_id: id,
                acp_session_id: "".into(),
                turn_usage: None,
                turn_author: None,
                payload: AcpAgentMessagePayload::StopReason {
                    session_id: String::new(),
                    stop_reason: serde_json::from_value(serde_json::json!("end_turn")).unwrap(),
                },
            });
        }
        let retained = state.session_ref(id).unwrap();
        assert_eq!(retained.truncated_events, 2);
        assert_eq!(retained.events.len(), 20);
        assert!(is_accepted_turn(&retained.events[0]));
        assert!(!is_accepted_turn(&retained.events[1]));
    }

    #[test]
    fn accepted_turn_is_recorded_once_in_order_without_image_bytes() {
        let mut state = State::default();
        let id = DiscussSessionId::new();
        state.session(id).unwrap().phase = SessionPhase::Ready;
        assert_eq!(
            state.accepted_turn(id, 0, "look", &["image/png".to_owned()], &[]),
            Some(0)
        );
        assert_eq!(state.accepted_turn(id, 1, "stale connection", &[], &[]), None);
        let retained = state.session_ref(id).unwrap();
        assert_eq!(retained.events.len(), 2);
        let DiscussStreamEvent::AgentMessage {
            payload:
                AcpAgentMessagePayload::Dispatch {
                    dispatch: AcpDispatchPayload::Notification { params, .. },
                    ..
                },
            ..
        } = retained.events[1].as_ref()
        else {
            panic!("expected a notification")
        };
        assert_eq!(params["update"]["content"]["mimeType"], "image/png");
        assert_eq!(params["update"]["content"]["data"], "");
    }

    #[test]
    fn admission_refuses_held_and_reconnected_sessions() {
        let mut state = State::default();
        let id = DiscussSessionId::new();
        state.session(id).unwrap().phase = SessionPhase::Ready;
        state.set_agent_admission(id, None);
        assert!(!state.admits_turn(id, 0));
        assert!(!state.admits_unversioned_turn(id));
        state.set_agent_admission(id, Some(0));
        assert!(state.admits_turn(id, 0));
        state.sessions.get_mut(&id).unwrap().phase = SessionPhase::Failed;
        assert!(state.prepare_reconnect(id).unwrap());
        state.sessions.get_mut(&id).unwrap().phase = SessionPhase::Ready;
        assert!(!state.admits_turn(id, 0));
        assert!(!state.admits_turn(id, 1));
        assert!(!state.admits_unversioned_turn(id));
    }

    #[test]
    fn hold_preserves_only_confirmed_ready_generation() {
        let mut state = State::default();
        let id = DiscussSessionId::new();
        state.session(id).unwrap().phase = SessionPhase::Ready;
        state.hold_agent_admission(id);
        assert!(!state.admits_turn(id, 0));
        state.set_agent_admission(id, Some(0));
        state.hold_agent_admission(id);
        assert!(state.admits_turn(id, 0));
        state.sessions.get_mut(&id).unwrap().phase = SessionPhase::Failed;
        assert!(state.prepare_reconnect(id).unwrap());
        state.sessions.get_mut(&id).unwrap().phase = SessionPhase::Ready;
        state.hold_agent_admission(id);
        assert!(!state.admits_turn(id, 1));
        assert_eq!(state.agent_admissions.get(&id), Some(&None));
    }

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
    fn ensuring_an_already_ready_sonya_clears_the_previous_attachment_error() {
        let mut state = State::default();
        let id = DiscussSessionId::new();
        state.broadcast(DiscussBroadcast::SessionReady { discuss_session_id: id });
        state.command_failed(id, "previous attachment failed".into());
        assert!(state.sessions[&id].connection_failed());

        let generation = state.prepare_sonya_reconnect(id, false).unwrap().unwrap();
        assert!(state.sessions[&id].connection_failed());
        state.acknowledge_sonya_reconnect(id, generation);

        let session = &state.sessions[&id];
        assert!(session.is_ready());
        assert!(!session.connection_failed());
        assert_eq!(session.connection_generation, 1);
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
            turn_usage: None,
            turn_author: None,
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
