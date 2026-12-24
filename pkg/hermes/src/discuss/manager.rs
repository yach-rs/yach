use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use aves::bus::BusRpcContext;
use aves::config::{GetConfigSectionInput, dispatch_get_config_section};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use tokio::sync::{Mutex as AsyncMutex, broadcast, broadcast::error::RecvError, mpsc, oneshot, watch};
use tokio::time::timeout;

use corv::{
    AcpAgentMessagePayload, AcpDispatchPayload, AnswerElicitationInput, AnswerPermissionInput, CancelElicitationInput,
    CancelSessionInput, CancelTurnInput, ConfigOptionsOutput, DiscussBroadcast, DiscussConfigOption,
    DiscussElicitationAnswer, DiscussError, DiscussImageAttachment, DiscussResourceLink, DiscussSessionId,
    DiscussSessionInfo, DiscussSessionModes, DiscussSettings, DiscussStreamEvent, DiscussStreamingService,
    DisposeInspectorInput, GetConfigOptionsInput, GetSessionConnectionInput, GetSessionModesInput, InspectorBinding,
    InstallTeamInput, ListProvidersInput, ListSessionsInput, NewSessionInput, ProviderRuntimeState,
    ReserveInspectorInput, SendUserTurnInput, SessionLaunchConfig, StartInspectorInput, dispatch_get_config_options,
    dispatch_get_session_modes, dispatch_install_team, dispatch_list_providers, dispatch_list_sessions,
    send_new_session,
};

use hades::project::{
    EnsureMode, EnsureSonyaScopeSessionInput, GetSonyaScopeForSessionInput, ListSonyaScopeSessionsInput, ProjectError,
    ProjectSudoService, ReplaceMissingResearcherSessionInput, dispatch_ensure_sonya_scope_session,
    dispatch_get_sonya_scope_for_session, dispatch_list_sonya_scope_sessions,
};
use hades::ticket::{
    GetInteractiveSessionRootInput, GetSessionDriverInput, ReadSessionTicketStateInput, RecordInteractiveFailureInput,
    SessionDriver, TicketState, TicketSudoService, dispatch_get_session_driver, dispatch_read_session_ticket_state,
};
use hades::utils::events::YachBroadcast;
use hades::utils::session_enqueue::{EnqueueOutcome, EnqueueRefusal, SessionEligibility, SessionEnqueue};

use super::super::BridgeError;
use super::queue::{
    PendingTurnQueue, QueueEvent, VOICE_MAX_BYTES, VOICE_MIME_TYPE, VoiceAdmissionRefusal, VoiceAttachment, Work,
};
use super::state::{
    ConnectionRecord, SessionIssue, SessionPhase, SessionRevision, SessionSnapshot, Snapshot, SnapshotRef, State,
    session_id,
};
use crate::plugins::{CaptureResult, PluginService};

/// Discuss's configuration section, also the default name of its shared agents workspace under the config dir.
const DISCUSS_SECTION: &str = "discuss";
/// Maximum concurrent session opens/reloads so provider databases do not hit lock timeouts on boot.
const SESSION_LOAD_SLOTS: usize = 2;
const SESSION_LOAD_RETRIES: u32 = 3;
/// Safety bound if a provider neither reports ready nor fails after accepting a session start.
const SESSION_LOAD_TIMEOUT: Duration = Duration::from_secs(45);

type CaptureQueue = Arc<AsyncMutex<VecDeque<(DiscussSessionId, uuid::Uuid, Arc<AsyncMutex<Option<CaptureResult>>>)>>>;
type DebateReconnects = Arc<Mutex<HashMap<DiscussSessionId, Option<oneshot::Sender<Result<(), DiscussError>>>>>>;

struct SessionLoadGate {
    slots: Arc<Mutex<LoadSlots>>,
    in_flight: Mutex<HashMap<DiscussSessionId, SessionLoad>>,
}

#[derive(Default)]
struct LoadSlots {
    active: usize,
    selected: Option<DiscussSessionId>,
    waiting: VecDeque<(Option<DiscussSessionId>, oneshot::Sender<LoadSlot>)>,
}

struct LoadSlot(Arc<Mutex<LoadSlots>>);

impl SessionLoadGate {
    /// Retries enter anonymously so a failing foreground chat still goes to the back.
    async fn acquire(&self, id: Option<DiscussSessionId>) -> Result<LoadSlot, DiscussError> {
        let rx = {
            let mut slots = self.slots.lock().map_err(|_| DiscussError::ShuttingDown)?;
            if slots.active < SESSION_LOAD_SLOTS {
                slots.active += 1;
                return Ok(LoadSlot(self.slots.clone()));
            }
            let (tx, rx) = oneshot::channel();
            slots.waiting.push_back((id, tx));
            rx
        };
        rx.await.map_err(|_| DiscussError::ShuttingDown)
    }
}

impl Drop for LoadSlot {
    fn drop(&mut self) {
        let next = {
            let Ok(mut slots) = self.0.lock() else { return };
            slots.waiting.retain(|(_, tx)| !tx.is_closed());
            let index = slots
                .selected
                .and_then(|id| slots.waiting.iter().position(|(key, _)| *key == Some(id)));
            let Some((_, tx)) = slots.waiting.remove(index.unwrap_or(0)) else {
                slots.active -= 1;
                return;
            };
            tx
        };
        // A cancelled receiver drops the transferred slot, so hand it off outside the lock.
        let _ = next.send(Self(self.0.clone()));
    }
}

enum LoadRequest {
    Chat(NewSessionInput),
    Sonya(EnsureSonyaScopeSessionInput),
}

struct SessionLoad {
    request: Arc<LoadRequest>,
    retries: u32,
    release: Option<oneshot::Sender<()>>,
}

// Corv preserves the ACP message but not the HTTP status behind OpenCode's -32603.
fn retryable_open(error: &DiscussError) -> bool {
    let DiscussError::ProtocolError { message } = error else {
        return false;
    };
    matches!(
        message.as_str(),
        "Internal error" | "Internal service failure" | "Internal error: Internal service failure"
    ) || message
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|word| matches!(word.as_bytes(), [b'5', b'0'..=b'9', b'0'..=b'9']))
}

fn validate_voice(attachment: &VoiceAttachment) -> Result<(), VoiceAdmissionRefusal> {
    if attachment.mime_type != VOICE_MIME_TYPE {
        return Err(VoiceAdmissionRefusal::UnsupportedType);
    }
    if attachment.data.len() > VOICE_MAX_BYTES.div_ceil(3) * 4 {
        return Err(VoiceAdmissionRefusal::Oversized);
    }
    let decoded = STANDARD
        .decode(&attachment.data)
        .map_err(|_| VoiceAdmissionRefusal::Malformed)?;
    if decoded.is_empty() {
        return Err(VoiceAdmissionRefusal::Malformed);
    }
    if decoded.len() > VOICE_MAX_BYTES {
        return Err(VoiceAdmissionRefusal::Oversized);
    }
    Ok(())
}

#[derive(Clone)]
pub struct DiscussBridge {
    state: Arc<Mutex<State>>,
    send_locks: Arc<Mutex<HashMap<DiscussSessionId, Arc<AsyncMutex<()>>>>>,
    load_gate: Arc<SessionLoadGate>,
    debate_reconnects: DebateReconnects,
    turn_queues: Arc<Mutex<HashMap<DiscussSessionId, Arc<Mutex<PendingTurnQueue>>>>>,
    queue_events: broadcast::Sender<(DiscussSessionId, QueueEvent)>,
    queue_wake: watch::Sender<()>,
    service: Option<Arc<dyn DiscussStreamingService>>,
    bus_requests: Option<BusRpcContext>,
    ticket_service: Option<Arc<dyn TicketSudoService>>,
    project_service: Option<Arc<dyn ProjectSudoService>>,
    plugins: Arc<OnceLock<PluginService>>,
    captures: CaptureQueue,
    #[cfg(test)]
    capture_calls: Arc<std::sync::atomic::AtomicUsize>,
    pub(super) changed: watch::Sender<u64>,
    recipient_eligibility_changed: watch::Sender<u64>,
    /// Requests and failures a person may need to hear about, for desktop notifications.
    notices: broadcast::Sender<Arc<DiscussStreamEvent>>,
}

impl DiscussBridge {
    /// Reconnect a debate participant without replacing its saved conversation on failure.
    pub async fn reconnect_debate_participant(&self, id: DiscussSessionId) -> Result<(), BridgeError> {
        let bus = self
            .bus_requests
            .as_ref()
            .ok_or(BridgeError::ServiceUnavailable)?;
        let sessions = dispatch_list_sessions(bus, ListSessionsInput {}).await?;
        let saved = sessions
            .sessions
            .iter()
            .find(|session| session.discuss_session_id == id)
            .ok_or(BridgeError::StateUnavailable)?;
        let (sender, receiver) = oneshot::channel();
        {
            let mut reconnects = self.debate_reconnects.lock()?;
            if reconnects.contains_key(&id) {
                return Err(BridgeError::StateUnavailable);
            }
            reconnects.insert(id, Some(sender));
        }
        let (generation, error) = self.reconnect_saved_session(bus, id, saved).await;
        if let Some(error) = error {
            self.debate_reconnects.lock()?.remove(&id);
            return Err(Arc::try_unwrap(error).unwrap_or(BridgeError::StateUnavailable));
        }
        if generation.is_none() {
            self.debate_reconnects.lock()?.remove(&id);
            return if self.session_live(id) {
                Ok(())
            } else {
                Err(BridgeError::StateUnavailable)
            };
        }
        match timeout(Duration::from_secs(15), receiver).await {
            Ok(Ok(result)) => result.map_err(BridgeError::from),
            _ => Err(BridgeError::ServiceUnavailable),
        }
    }

    /// Restore an existing provider connection without changing its durable session identity.
    pub async fn reconnect_saved_session(
        &self,
        bus: &BusRpcContext,
        id: DiscussSessionId,
        saved: &DiscussSessionInfo,
    ) -> (Option<u64>, Option<Arc<BridgeError>>) {
        let lock = match self.send_lock(id) {
            Ok(lock) => lock,
            Err(error) => return (None, Some(Arc::new(error))),
        };
        let _guard = lock.lock().await;
        if let Err(error) = self.require_active_ticket_session(bus, id).await {
            return (None, Some(Arc::new(error)));
        }
        match self
            .ensure_sonya_session(bus, id, Some(saved.active_turn))
            .await
        {
            Ok(true) => return (None, None),
            Ok(false) => {}
            Err(error) => {
                let _ = self.record_command_failure(id, &error);
                return (None, Some(Arc::new(error)));
            }
        }
        if saved.acp_session_id.as_deref().is_none_or(str::is_empty) {
            return (None, None);
        }
        let snapshot = match self.snapshot() {
            Ok(snapshot) => snapshot,
            Err(error) => return (None, Some(Arc::new(error))),
        };
        if snapshot
            .sessions
            .iter()
            .any(|session| session.id == id && !session.is_inspector && session.accepting_stream())
        {
            return (None, None);
        }
        let should_reconnect = match self.prepare_reconnect(id) {
            Ok(should_reconnect) => should_reconnect,
            Err(error) => return (None, Some(Arc::new(error))),
        };
        if !should_reconnect {
            return (None, None);
        }
        let generation = self
            .snapshot()
            .ok()
            .and_then(|snapshot| {
                snapshot
                    .sessions
                    .into_iter()
                    .find(|session| session.id == id)
            })
            .map(|session| session.connection_generation);
        let session_cwd = match self.ticket_session_root(id).await {
            Ok(root) => root,
            Err(error) => return (generation, Some(Arc::new(error))),
        };
        let result = Self::dispatch_new_session_request(
            self,
            bus,
            NewSessionInput {
                requires_mcp_isolation: false,
                launch_config: None,
                discuss_session_id: id,
                agent_key: saved.agent_name.clone(),
                session_name: Some(saved.session_name.clone()),
                session_cwd,
                application_mcp_enabled: None,
                setup: None,
            },
        )
        .await;
        match result {
            Ok(()) => (generation, None),
            Err(error) => (generation, Some(Arc::new(error))),
        }
    }

    pub async fn dispatch_new_session_request(
        &self,
        bus: &BusRpcContext,
        input: NewSessionInput,
    ) -> Result<(), BridgeError> {
        let session_id = input.discuss_session_id;
        self.require_active_ticket_session(bus, session_id).await?;
        let result = self
            .start_session_limited(bus, input)
            .await
            .map_err(BridgeError::from);
        if let Err(error) = &result {
            let _ = self.record_command_failure(session_id, error);
        } else {
            let _ = self.session_opened(session_id);
        }
        result
    }

    /// Give the selected chat the next free slot without interrupting either current open.
    pub fn prioritize_session_load(&self, id: DiscussSessionId) {
        if let Ok(mut slots) = self.load_gate.slots.lock() {
            slots.selected = Some(id);
        }
    }

    fn session_already_loaded_or_loading(&self, id: DiscussSessionId) -> bool {
        if self
            .state
            .lock()
            .ok()
            .and_then(|state| {
                state
                    .session_ref(id)
                    .map(|s| s.phase == SessionPhase::Ready && s.command_error.is_none())
            })
            .unwrap_or(false)
        {
            return true;
        }
        self.load_gate
            .in_flight
            .lock()
            .is_ok_and(|in_flight| in_flight.contains_key(&id))
    }

    fn register_load_waiter(&self, id: DiscussSessionId, request: LoadRequest) -> Option<oneshot::Receiver<()>> {
        let mut in_flight = self.load_gate.in_flight.lock().ok()?;
        if in_flight.contains_key(&id) {
            return None;
        }
        let (tx, rx) = oneshot::channel();
        in_flight.insert(
            id,
            SessionLoad {
                request: Arc::new(request),
                retries: 0,
                release: Some(tx),
            },
        );
        Some(rx)
    }

    fn finish_session_load(&self, id: DiscussSessionId) {
        if let Ok(mut in_flight) = self.load_gate.in_flight.lock() {
            in_flight.remove(&id);
        }
    }

    fn finish_all_session_loads(&self) {
        if let Ok(mut in_flight) = self.load_gate.in_flight.lock() {
            in_flight.clear();
        }
    }

    fn hold_load_slot(&self, id: DiscussSessionId, permit: LoadSlot, rx: oneshot::Receiver<()>) {
        let gate = Arc::clone(&self.load_gate);
        tokio::spawn(async move {
            let _permit = permit;
            if timeout(SESSION_LOAD_TIMEOUT, rx).await.is_err()
                && let Ok(mut in_flight) = gate.in_flight.lock()
                && in_flight
                    .get(&id)
                    .and_then(|load| load.release.as_ref())
                    .is_some_and(oneshot::Sender::is_closed)
            {
                in_flight.remove(&id);
            }
        });
    }

    /// Release the hot slot before backing off, then join behind existing waiters.
    fn requeue_open(&self, event: &DiscussStreamEvent, jobs: &mut tokio::task::JoinSet<()>) -> bool {
        let DiscussStreamEvent::SessionFailed {
            discuss_session_id: id,
            error,
            ..
        } = event
        else {
            return false;
        };
        let id = *id;
        if !retryable_open(error) || self.bus_requests.is_none() {
            return false;
        }
        let (request, retry) = {
            let Ok(mut loads) = self.load_gate.in_flight.lock() else {
                return false;
            };
            let Some(load) = loads.get_mut(&id) else { return false };
            if load.retries >= SESSION_LOAD_RETRIES || load.release.take().is_none() {
                return false;
            }
            load.retries += 1;
            (load.request.clone(), load.retries)
        };
        let bridge = self.clone();
        let event = event.clone();
        tracing::warn!(%id, retry, "Requeuing failed session open");
        jobs.spawn(async move {
            tokio::time::sleep(Duration::from_secs(1 << (retry - 1))).await;
            let Ok(permit) = bridge.load_gate.acquire(None).await else {
                return;
            };
            let Some(bus) = &bridge.bus_requests else { return };
            let active = bridge.require_active_ticket_session(bus, id).await;
            let (tx, rx) = oneshot::channel();
            {
                let Ok(mut loads) = bridge.load_gate.in_flight.lock() else {
                    return;
                };
                let Some(load) = loads.get_mut(&id) else { return };
                if !Arc::ptr_eq(&load.request, &request) || load.retries != retry {
                    return;
                }
                load.release = Some(tx);
            }
            let result = match active {
                Err(error) => Err(error),
                Ok(()) => match request.as_ref() {
                    LoadRequest::Chat(input) => Self::send_open(bus, input.clone())
                        .await
                        .map_err(BridgeError::from),
                    LoadRequest::Sonya(input) => Self::launch_sonya(bus, id, input.clone()).await,
                },
            };
            if let Err(error) = result {
                tracing::warn!(%id, %error, "Could not dispatch queued session open");
                let Ok(mut loads) = bridge.load_gate.in_flight.lock() else {
                    return;
                };
                if !loads
                    .get(&id)
                    .is_some_and(|load| Arc::ptr_eq(&load.request, &request) && load.retries == retry)
                {
                    return;
                }
                loads.remove(&id);
            } else {
                bridge.hold_load_slot(id, permit, rx);
                bridge.seed_connection(id);
                return;
            }
            drop(permit);
            let DiscussStreamEvent::SessionFailed { error, .. } = &event else {
                return;
            };
            let failure = RecordInteractiveFailureInput {
                session_id: id,
                error: error.clone(),
            };
            let _ = bridge.notices.send(Arc::new(event.clone()));
            let _ = bridge.update(|state| {
                state.stream(event);
            });
            if !bridge.finish_debate_reconnect(id, Err(failure.error.clone())) {
                bridge.relay_session_failure(failure).await;
            }
        });
        true
    }

    async fn send_open(bus: &BusRpcContext, input: NewSessionInput) -> Result<(), DiscussError> {
        let jwt = bus.jwt().map_err(DiscussError::from)?;
        let sender = bus.bus_sender().map_err(DiscussError::from)?;
        send_new_session(jwt, &sender, input)
            .await
            .map_err(DiscussError::from)?;
        Ok(())
    }

    pub(crate) async fn start_session_limited(
        &self,
        bus: &BusRpcContext,
        input: NewSessionInput,
    ) -> Result<(), DiscussError> {
        let id = input.discuss_session_id;
        if self.session_already_loaded_or_loading(id) {
            return Ok(());
        }
        let permit = self.load_gate.acquire(Some(id)).await?;
        if self.session_already_loaded_or_loading(id) {
            return Ok(());
        }
        let Some(rx) = self.register_load_waiter(id, LoadRequest::Chat(input.clone())) else {
            return Ok(());
        };
        if let Err(error) = Self::send_open(bus, input).await {
            self.finish_session_load(id);
            drop(permit);
            return Err(error);
        }
        self.hold_load_slot(id, permit, rx);
        Ok(())
    }

    /// Writes a team's files where the session works so its provider can offer the leader: the session's own
    /// root, or else Discuss's shared agents workspace. No installation is recorded.
    pub async fn install_team_for_session(
        &self,
        bus: &BusRpcContext,
        config_dir: &Path,
        id: DiscussSessionId,
        provider: &str,
        leader_id: &str,
        project_id: Option<String>,
    ) -> Result<(), BridgeError> {
        let root = match self.ticket_session_root(id).await? {
            Some(root) => root,
            None => {
                let section = dispatch_get_config_section(
                    bus,
                    GetConfigSectionInput {
                        section: DISCUSS_SECTION.into(),
                    },
                )
                .await
                .map_err(|_| BridgeError::ServiceUnavailable)?;
                let settings: DiscussSettings =
                    serde_json::from_value(section.value).map_err(|_| BridgeError::ServiceUnavailable)?;
                settings
                    .agents_workspace
                    .unwrap_or_else(|| config_dir.join(DISCUSS_SECTION))
            }
        };
        dispatch_install_team(
            bus,
            InstallTeamInput {
                leader_id: leader_id.to_owned(),
                provider_name: provider.to_owned(),
                member_overrides: Default::default(),
                theme_color: None,
                root: Some(root),
                project_id,
            },
        )
        .await?;
        Ok(())
    }

    /// Rejects provider mutations for sessions belonging to an inactive ticket.
    pub async fn require_active_ticket_session(
        &self,
        bus: &BusRpcContext,
        id: DiscussSessionId,
    ) -> Result<(), BridgeError> {
        let state = dispatch_read_session_ticket_state(bus, ReadSessionTicketStateInput { session_id: id })
            .await?
            .state;
        if state.is_some_and(|state| state != TicketState::Active) {
            return Err(ProjectError::TicketNotActive.into());
        }
        Ok(())
    }

    pub fn new(service: Option<Arc<dyn DiscussStreamingService>>, bus_requests: Option<BusRpcContext>) -> Self {
        let (changed, _) = watch::channel(0);
        let (notices, _) = broadcast::channel(64);
        Self {
            state: Arc::new(Mutex::new(State::default())),
            send_locks: Arc::new(Mutex::new(HashMap::new())),
            load_gate: Arc::new(SessionLoadGate {
                slots: Arc::default(),
                in_flight: Mutex::new(HashMap::new()),
            }),
            debate_reconnects: Arc::new(Mutex::new(HashMap::new())),
            turn_queues: Arc::new(Mutex::new(HashMap::new())),
            queue_events: broadcast::channel(128).0,
            queue_wake: watch::channel(()).0,
            changed,
            recipient_eligibility_changed: watch::channel(0).0,
            notices,
            service,
            bus_requests,
            ticket_service: None,
            project_service: None,
            plugins: Arc::new(OnceLock::new()),
            captures: Arc::new(AsyncMutex::new(VecDeque::new())),
            #[cfg(test)]
            capture_calls: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        }
    }

    /// Permission requests, questions and session failures as they arrive.
    pub fn subscribe_notices(&self) -> broadcast::Receiver<Arc<DiscussStreamEvent>> {
        self.notices.subscribe()
    }

    pub fn with_ticket_service(mut self, service: Arc<dyn TicketSudoService>) -> Self {
        self.ticket_service = Some(service);
        self
    }

    /// Attach the owner of the built-in researcher conversation associations.
    pub fn with_project_service(mut self, service: Arc<dyn ProjectSudoService>) -> Self {
        self.project_service = Some(service);
        self
    }

    /// Bind the shared desktop plugin service once, including for existing bridge clones.
    pub fn bind_plugins(&self, service: PluginService) {
        let _ = self.plugins.set(service);
    }

    /// The plugin service, if desktop startup has bound one.
    pub fn plugins(&self) -> Option<PluginService> {
        self.plugins.get().cloned()
    }

    /// Consult plugins before admitting a fresh interactive submission to the queue.
    pub async fn capture_submission(
        &self,
        session: DiscussSessionId,
        submission: Option<uuid::Uuid>,
        raw_text: &str,
        has_attachments: bool,
        fresh: bool,
    ) -> CaptureResult {
        #[cfg(test)]
        self.capture_calls
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if !fresh {
            return CaptureResult::NoMatch;
        }
        let Some(plugins) = self.plugins() else {
            return CaptureResult::NoMatch;
        };
        if let Some(submission) = submission {
            // Only identical submissions share a lock; unrelated chats never wait for a plugin.
            let entry = {
                let mut captures = self.captures.lock().await;
                if let Some((_, _, entry)) = captures
                    .iter()
                    .find(|(id, key, _)| *id == session && *key == submission)
                {
                    entry.clone()
                } else {
                    if captures.len() >= 256
                        && let Some(index) = captures
                            .iter()
                            .position(|(_, _, entry)| Arc::strong_count(entry) == 1)
                    {
                        captures.remove(index);
                    }
                    let entry = Arc::new(AsyncMutex::new(None));
                    captures.push_back((session, submission, entry.clone()));
                    entry
                }
            };
            let mut cached = entry.lock().await;
            if let Some(result) = cached.as_ref() {
                return result.clone();
            }
            let result = plugins.capture(session, raw_text, has_attachments).await;
            if !matches!(result, CaptureResult::NoMatch) {
                *cached = Some(result.clone());
            } else {
                self.captures
                    .lock()
                    .await
                    .retain(|(_, _, value)| !Arc::ptr_eq(value, &entry));
            }
            result
        } else {
            plugins.capture(session, raw_text, has_attachments).await
        }
    }

    #[cfg(test)]
    pub(super) fn capture_call_count(&self) -> usize {
        self.capture_calls
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    fn advertise_event(&self, event: &DiscussStreamEvent) {
        let Some(plugins) = self.plugins() else { return };
        let DiscussStreamEvent::AgentMessage {
            discuss_session_id,
            payload: AcpAgentMessagePayload::Dispatch { dispatch, .. },
            ..
        } = event
        else {
            return;
        };
        let (AcpDispatchPayload::Request { method, params } | AcpDispatchPayload::Notification { method, params }) =
            dispatch
        else {
            return;
        };
        if method != "session/update" {
            return;
        }
        let Some(update) = params.get("update") else { return };
        if update.get("sessionUpdate").and_then(|value| value.as_str()) != Some("available_commands_update") {
            return;
        }
        let Some(commands) = update
            .get("availableCommands")
            .and_then(|value| value.as_array())
        else {
            return;
        };
        let Some(names) = commands
            .iter()
            .map(|command| command.get("name")?.as_str().map(str::to_owned))
            .collect::<Option<Vec<_>>>()
        else {
            return;
        };
        plugins.advertise(*discuss_session_id, names);
    }

    pub(crate) async fn ticket_session_root(
        &self,
        id: DiscussSessionId,
    ) -> Result<Option<std::path::PathBuf>, BridgeError> {
        match &self.ticket_service {
            Some(service) => Ok(service
                .get_interactive_session_root(GetInteractiveSessionRootInput { session_id: id })
                .await?
                .execution_root),
            None => Err(BridgeError::ServiceUnavailable),
        }
    }

    /// Ensure an associated conversation is live at its current scope root.
    async fn ensure_sonya_session(
        &self,
        bus: &BusRpcContext,
        id: DiscussSessionId,
        opening_activity: Option<bool>,
    ) -> Result<bool, BridgeError> {
        let Some(scope) = dispatch_get_sonya_scope_for_session(bus, GetSonyaScopeForSessionInput { session_id: id })
            .await?
            .scope
        else {
            return Ok(false);
        };
        let previous_generation = self
            .state
            .lock()
            .ok()
            .and_then(|state| state.connection_generation(id));
        let generation = if let Some(active_turn) = opening_activity {
            let mut prepared = Ok(None);
            self.update(|state| prepared = state.prepare_sonya_reconnect(id, active_turn))?;
            prepared?
        } else {
            None
        };
        if generation.is_some()
            && generation != previous_generation
            && let Some(plugins) = self.plugins()
        {
            plugins.connection_changed(Some(id));
        }
        let provider = dispatch_list_sonya_scope_sessions(bus, ListSonyaScopeSessionsInput {})
            .await?
            .sessions
            .into_iter()
            .find(|session| session.session_id == id && session.scope == scope)
            .ok_or(ProjectError::NotFound)?
            .provider;
        let input = EnsureSonyaScopeSessionInput {
            scope,
            mode: EnsureMode::Launch,
            provider,
            tooling: SessionLaunchConfig::default(),
        };
        let slot = if !self.session_already_loaded_or_loading(id) {
            let permit = self.load_gate.acquire(Some(id)).await?;
            self.register_load_waiter(id, LoadRequest::Sonya(input.clone()))
                .map(|rx| (permit, rx))
        } else {
            None
        };
        if (slot.is_some() || !self.load_gate.in_flight.lock()?.contains_key(&id))
            && let Err(error) = Self::launch_sonya(bus, id, input).await
        {
            if slot.is_some() {
                self.finish_session_load(id);
            }
            return Err(error);
        }
        if let Some((permit, rx)) = slot {
            self.hold_load_slot(id, permit, rx);
        }
        if let Some(generation) = generation {
            self.update(|state| state.acknowledge_sonya_reconnect(id, generation))?;
        }
        self.seed_connection(id);
        Ok(true)
    }

    async fn launch_sonya(
        bus: &BusRpcContext,
        id: DiscussSessionId,
        input: EnsureSonyaScopeSessionInput,
    ) -> Result<(), BridgeError> {
        let ensured = dispatch_ensure_sonya_scope_session(bus, input).await?;
        if ensured.deferred {
            return Err(BridgeError::SonyaMovePending);
        }
        if ensured.session_id != id {
            return Err(ProjectError::NotFound.into());
        }
        Ok(())
    }

    #[cfg(test)]
    pub(super) async fn start_discuss_bridge(
        &self,
        stream: mpsc::Receiver<DiscussStreamEvent>,
        broadcasts: broadcast::Receiver<YachBroadcast>,
    ) {
        let (_shutdown_tx, shutdown) = watch::channel(false);
        self.start_discuss_bridge_until(stream, broadcasts, shutdown)
            .await;
    }

    pub async fn start_discuss_bridge_until(
        &self,
        mut stream: mpsc::Receiver<DiscussStreamEvent>,
        mut broadcasts: broadcast::Receiver<YachBroadcast>,
        mut shutdown: watch::Receiver<bool>,
    ) {
        let mut stream_open = true;
        let mut broadcasts_open = true;
        let mut queue_changes = self.queue_wake.subscribe();
        let mut queue_jobs = tokio::task::JoinSet::new();
        self.list_providers().await;
        self.pump_queues(&mut queue_jobs);
        while stream_open || broadcasts_open {
            tokio::select! {
                changed = shutdown.changed() => {
                    if changed.is_err() || *shutdown.borrow() { break; }
                },
                Ok(()) = queue_changes.changed() => self.pump_queues(&mut queue_jobs),
                Some(result) = queue_jobs.join_next(), if !queue_jobs.is_empty() => {
                    if let Err(error) = result { tracing::error!(%error, "Discuss queue job failed"); }
                },
                event = stream.recv(), if stream_open => match event {
                    Some(event) => {
                        if self.requeue_open(&event, &mut queue_jobs) { continue; }
                        self.advertise_event(&event);
                        let failure = match &event {
                            DiscussStreamEvent::SessionFailed { discuss_session_id, error, .. } => Some(RecordInteractiveFailureInput { session_id: *discuss_session_id, error: error.clone() }),
                            _ => None,
                        };
                        if matches!(event, DiscussStreamEvent::PermissionRequested { .. } | DiscussStreamEvent::ElicitationRequested { .. } | DiscussStreamEvent::SessionFailed { .. }) {
                            let _ = self.notices.send(Arc::new(event.clone()));
                        }
                        let (overflow, wake_queue, eligibility_changed, discovered) = match self.state.lock() {
                            Ok(mut state) => {
                                let id = session_id(&event);
                                let discovered = state.session_ref(id).is_none();
                                let eligibility = state.recipient_eligibility(id);
                                let ready = state.admits_turn(id, state.session_ref(id).map_or(0, |session| session.connection_generation));
                                let terminal = matches!(&event, DiscussStreamEvent::SessionFailed { .. } | DiscussStreamEvent::AgentMessage { payload: AcpAgentMessagePayload::StopReason { .. }, .. });
                                let overflow = state.stream(event);
                                let newly_ready = !ready && state.session_ref(id).is_some_and(|session| state.admits_turn(id, session.connection_generation));
                                (overflow, terminal || newly_ready, eligibility != state.recipient_eligibility(id), discovered.then_some(id))
                            }
                            Err(_) => { tracing::error!("Discuss view state is unavailable"); break; }
                        };
                        if let Some(id) = discovered { self.seed_connection(id); }
                        if eligibility_changed { self.notify_recipient_eligibility(); }
                        self.changed.send_modify(|generation| *generation = generation.wrapping_add(1));
                        if wake_queue { self.queue_wake.send_replace(()); }
                        if let Some(failure) = failure {
                            self.finish_session_load(failure.session_id);
                            if !self.finish_debate_reconnect(failure.session_id, Err(failure.error.clone())) {
                                self.relay_session_failure(failure).await;
                            }
                        }
                        if let Some(id) = overflow && self.cancel_session(id).await.is_err() {
                            tracing::error!("Could not cancel Discuss session after pending-request overflow");
                        }
                    }
                    None => {
                        stream_open = false;
                        self.finish_all_session_loads();
                        if self.update(|state| state.interrupted(SessionIssue::StreamClosed)).is_err() { break; }
                    }
                },
                event = broadcasts.recv(), if broadcasts_open => match event {
                    Ok(YachBroadcast::Discuss(event)) => {
                        let server_started = matches!(event, DiscussBroadcast::ServerStarted);
                        let ready = match &event {
                            DiscussBroadcast::SessionReady { discuss_session_id } => Some(*discuss_session_id),
                            _ => None,
                        };
                        let stopped = matches!(&event, DiscussBroadcast::ServerStopped);
                        let discovered = ready.filter(|id| self.state.lock().is_ok_and(|state| state.session_ref(*id).is_none()));
                        if self.update(|state| state.broadcast(event)).is_err() { break; }
                        if let Some(id) = discovered { self.seed_connection(id); }
                        if server_started && let Ok(snapshot) = self.snapshot() {
                            for session in snapshot.sessions {
                                if !session.phase.terminal() { self.seed_connection(session.id); }
                            }
                        }
                        if let Some(id) = ready {
                            self.finish_session_load(id);
                            self.finish_debate_reconnect(id, Ok(()));
                        }
                        if stopped { self.finish_all_session_loads(); }
                    }
                    Ok(_) => {},
                    Err(RecvError::Lagged(skipped)) => {
                        let mut sessions = Vec::new();
                        if self.update(|state| {
                            sessions = state.snapshot_ref().sessions.iter()
                                .filter(|session| !session.phase.terminal())
                                .map(|session| session.id).collect();
                            for &id in &sessions { state.mark_connection_unknown(id); }
                            state.interrupted(SessionIssue::MissedBroadcasts(skipped));
                        }).is_err() { break; }
                        for id in sessions { self.seed_connection(id); }
                        self.list_providers().await;
                    }
                    Err(RecvError::Closed) => {
                        broadcasts_open = false;
                    }
                }
            }
        }
        queue_jobs.shutdown().await;
        stream.close();
        while let Some(event) = stream.recv().await {
            self.advertise_event(&event);
            let failure = match &event {
                DiscussStreamEvent::SessionFailed {
                    discuss_session_id,
                    error,
                    ..
                } => Some(RecordInteractiveFailureInput {
                    session_id: *discuss_session_id,
                    error: error.clone(),
                }),
                _ => None,
            };
            let eligibility_changed = match self.state.lock() {
                Ok(mut state) => {
                    let id = session_id(&event);
                    let before = state.recipient_eligibility(id);
                    state.stream(event);
                    before != state.recipient_eligibility(id)
                }
                Err(_) => break,
            };
            if eligibility_changed {
                self.notify_recipient_eligibility();
            }
            self.notify_queue_change();
            if let Some(failure) = failure {
                self.finish_session_load(failure.session_id);
                if !self.finish_debate_reconnect(failure.session_id, Err(failure.error.clone())) {
                    self.relay_session_failure(failure).await;
                }
            }
        }
        self.finish_all_session_loads();
        let _ = self.update(|state| state.broadcast(DiscussBroadcast::ServerStopped));
    }

    fn finish_debate_reconnect(&self, id: DiscussSessionId, result: Result<(), DiscussError>) -> bool {
        let Ok(mut reconnects) = self.debate_reconnects.lock() else {
            return false;
        };
        let Some(sender) = reconnects.remove(&id) else {
            return false;
        };
        if let Some(sender) = sender {
            let _ = sender.send(result);
        }
        true
    }

    /// Lists the installed providers once, at start and after missed broadcasts; broadcasts keep them current.
    async fn list_providers(&self) {
        let Some(bus) = &self.bus_requests else { return };
        match dispatch_list_providers(bus, ListProvidersInput {}).await {
            Ok(output) => {
                let _ = self.update(|state| state.providers_listed(output.providers));
            }
            Err(error) => tracing::warn!(%error, "Installed providers could not be listed"),
        }
    }

    /// The installed providers by name; `None` until they were first listed.
    pub fn installed_providers(&self) -> Option<Vec<ProviderRuntimeState>> {
        self.state.lock().ok()?.installed_providers()
    }

    async fn relay_session_failure(&self, input: RecordInteractiveFailureInput) {
        if matches!(input.error, DiscussError::ProviderSessionNotFound)
            && let Some(service) = &self.project_service
            && let Err(error) = service
                .replace_missing_researcher_session(ReplaceMissingResearcherSessionInput {
                    session_id: input.session_id,
                })
                .await
        {
            tracing::warn!(%error, session_id = %input.session_id, "Could not reserve replacement researcher conversation");
        }
        let session_id = input.session_id;
        let result = match &self.ticket_service {
            Some(service) => service.record_interactive_failure(input).await.map(|_| ()),
            None => {
                return;
            }
        };
        if let Err(error) = result {
            tracing::warn!(%session_id, ?error, "Interactive session failure could not be delivered to Ticket");
            let _ = self.update(|state| state.failure_relay_unavailable(session_id));
        }
    }

    pub fn snapshot(&self) -> Result<Snapshot, BridgeError> {
        Ok(self.state.lock()?.snapshot())
    }

    pub fn session_snapshot(&self, id: DiscussSessionId) -> Result<Option<SessionSnapshot>, BridgeError> {
        Ok(self.state.lock()?.session_snapshot(id))
    }

    /// Tracks a loaded session before reading its current worker connection.
    pub fn session_opened(&self, id: DiscussSessionId) -> Result<(), BridgeError> {
        self.update(|state| {
            state.session(id);
        })?;
        self.seed_connection(id);
        Ok(())
    }

    fn seed_connection(&self, id: DiscussSessionId) {
        let Some(service) = self.service.clone() else { return };
        let generation = self.state.lock().ok().and_then(|state| {
            state
                .session_ref(id)
                .filter(|session| !session.phase.terminal())
                .map(|session| session.connection_generation)
        });
        let Some(generation) = generation else { return };
        let bridge = self.clone();
        tokio::spawn(async move {
            if let Ok(answer) = service
                .get_session_connection(GetSessionConnectionInput { discuss_session_id: id })
                .await
            {
                bridge.apply_connection_snapshot(
                    id,
                    generation,
                    ConnectionRecord {
                        revision: answer.revision,
                        worker_ready: answer.worker_ready,
                        audio_input: answer.audio_input,
                    },
                );
            }
        });
    }

    pub fn connection_record(&self, id: DiscussSessionId) -> Option<(u64, ConnectionRecord)> {
        let state = self.state.lock().ok()?;
        let session = state.session_ref(id)?;
        if session.connection_resync {
            return None;
        }
        Some((session.connection_generation, session.connection.clone()?))
    }

    pub fn apply_connection_snapshot(&self, id: DiscussSessionId, generation: u64, record: ConnectionRecord) -> bool {
        let mut applied = false;
        self.update(|state| applied = state.apply_connection_seed(id, generation, record))
            .is_ok()
            && applied
    }

    pub fn mark_connection_unknown(&self, id: DiscussSessionId) {
        let _ = self.update(|state| state.mark_connection_unknown(id));
    }

    /// Reads one retained session in place; for answers that do not need a copy of its events.
    pub fn read_session<R>(
        &self,
        id: DiscussSessionId,
        read: impl FnOnce(&SessionSnapshot) -> R,
    ) -> Result<Option<R>, BridgeError> {
        Ok(self.state.lock()?.session_ref(id).map(read))
    }

    /// Reads the whole retained state in place, without copying any session's events.
    pub fn read_snapshot<R>(&self, read: impl FnOnce(SnapshotRef<'_>) -> R) -> Result<R, BridgeError> {
        Ok(read(self.state.lock()?.snapshot_ref()))
    }

    /// One session's change marker, read without copying its events.
    pub fn session_revision(&self, id: DiscussSessionId) -> Result<Option<SessionRevision>, BridgeError> {
        Ok(self.state.lock()?.session_revision(id))
    }

    /// Digest of session and provider activity; unchanged while a turn only streams content.
    pub fn activity(&self) -> Result<u64, BridgeError> {
        Ok(self.state.lock()?.activity())
    }

    /// Whether the bridge already holds a ready connection for this session.
    fn session_live(&self, id: DiscussSessionId) -> bool {
        self.state.lock().is_ok_and(|state| state.session_ready(id))
    }

    /// Prepares a saved session's local connection state before worker attach.
    /// Returns whether the caller should reconnect; active sessions and disposed
    /// inspector identities are deliberately left untouched.
    pub fn prepare_reconnect(&self, id: DiscussSessionId) -> Result<bool, BridgeError> {
        let mut reconnect = Ok(false);
        self.update(|state| reconnect = state.prepare_reconnect(id))?;
        if matches!(reconnect, Ok(true))
            && let Some(plugins) = self.plugins()
        {
            plugins.connection_changed(Some(id));
        }
        reconnect
    }

    /// Retains a typed command failure so a starting session can be retried.
    pub(crate) fn record_command_failure(&self, id: DiscussSessionId, error: &BridgeError) -> Result<(), BridgeError> {
        self.update(|state| state.command_failed(id, error.to_string()))
    }

    /// Calls Corv's typed controls directly, including send, cancellation, and inspector operations.
    pub async fn call<T, F, Fut>(&self, id: DiscussSessionId, operation: F) -> Result<T, BridgeError>
    where
        F: FnOnce(Arc<dyn DiscussStreamingService>) -> Fut,
        Fut: Future<Output = Result<T, DiscussError>>,
    {
        let generation = self.read_session(id, |session| session.connection_generation)?;
        let result: Result<T, BridgeError> = async {
            let service = self
                .service
                .clone()
                .ok_or(BridgeError::ServiceUnavailable)?;
            Ok(timeout(Duration::from_secs(15), operation(service)).await??)
        }
        .await;
        if let Err(error) = &result {
            self.update(|state| {
                if state
                    .session_ref(id)
                    .map(|session| session.connection_generation)
                    == generation
                {
                    state.command_failed(id, error.to_string());
                }
            })?;
        }
        result
    }

    /// Whether a harness is driving this session after Continue in; an unreadable driver counts as not handed over.
    pub async fn is_harness_driven(&self, id: DiscussSessionId) -> bool {
        let Some(bus_requests) = &self.bus_requests else {
            return false;
        };
        dispatch_get_session_driver(bus_requests, GetSessionDriverInput { session_id: id })
            .await
            .is_ok_and(|output| output.driver == SessionDriver::Harness)
    }

    /// Sends one user turn through the existing Discuss streaming service.
    pub async fn send_user_turn(&self, id: DiscussSessionId, text: String) -> Result<(), BridgeError> {
        self.send_user_turn_with_images(id, text, Vec::new()).await
    }

    /// Sends one user turn with attached images through the existing Discuss streaming service.
    pub async fn send_user_turn_with_images(
        &self,
        id: DiscussSessionId,
        text: String,
        images: Vec<DiscussImageAttachment>,
    ) -> Result<(), BridgeError> {
        self.send_user_turn_inner(id, text, images, Vec::new(), Vec::new(), None)
            .await?
            .ok_or(BridgeError::StateUnavailable)
    }

    /// Send only if the same reconciled connection is still ready at dispatch.
    pub(super) async fn send_admitted_turn(
        &self,
        id: DiscussSessionId,
        text: String,
        images: Vec<DiscussImageAttachment>,
        resource_links: Vec<DiscussResourceLink>,
        audio: Vec<VoiceAttachment>,
        generation: u64,
    ) -> Result<Option<()>, BridgeError> {
        self.send_user_turn_inner(id, text, images, resource_links, audio, Some(generation))
            .await
    }

    fn send_lock(&self, id: DiscussSessionId) -> Result<Arc<AsyncMutex<()>>, BridgeError> {
        let mut locks = self.send_locks.lock()?;
        Ok(locks.entry(id).or_default().clone())
    }

    /// Updates the shared in-memory queue for this session.
    pub(super) fn with_turn_queue<R>(
        &self,
        id: DiscussSessionId,
        update: impl FnOnce(&mut PendingTurnQueue) -> R,
    ) -> R {
        let queue = self.turn_queue(id);
        let mut queue = queue
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        update(&mut queue)
    }

    pub fn read_turn_queue<R>(&self, id: DiscussSessionId, read: impl FnOnce(&PendingTurnQueue) -> R) -> R {
        let queue = self
            .turn_queues
            .lock()
            .ok()
            .and_then(|queues| queues.get(&id).cloned());
        match queue {
            Some(queue) => read(
                &queue
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner),
            ),
            None => read(&PendingTurnQueue::default()),
        }
    }

    pub fn subscribe_queue(&self) -> broadcast::Receiver<(DiscussSessionId, QueueEvent)> {
        self.queue_events.subscribe()
    }

    pub(super) fn publish_queue_event(&self, session: DiscussSessionId, event: QueueEvent) {
        let _ = self.queue_events.send((session, event));
        self.notify_queue_change();
    }

    fn notify_queue_change(&self) {
        self.changed
            .send_modify(|revision| *revision = revision.wrapping_add(1));
        self.queue_wake.send_replace(());
    }

    pub fn enqueue_turn(&self, id: DiscussSessionId, text: String, attachments: Vec<super::QueuedAttachment>) {
        self.with_turn_queue(id, |queue| queue.enqueue(text, attachments));
        self.publish_queue_event(id, QueueEvent::Changed);
    }

    /// Admit a single voice submission without exposing its payload to queue observers.
    pub async fn enqueue_voice(
        &self,
        id: DiscussSessionId,
        submission: Option<uuid::Uuid>,
        attachment: VoiceAttachment,
    ) -> Result<bool, VoiceAdmissionRefusal> {
        validate_voice(&attachment)?;
        let bus = self
            .bus_requests
            .as_ref()
            .ok_or(VoiceAdmissionRefusal::Unavailable)?;
        self.require_active_ticket_session(bus, id)
            .await
            .map_err(|_| VoiceAdmissionRefusal::Unavailable)?;
        match dispatch_get_session_driver(bus, GetSessionDriverInput { session_id: id }).await {
            Ok(output) if output.driver != SessionDriver::Harness => {}
            _ => return Err(VoiceAdmissionRefusal::Unavailable),
        }
        self.admit_voice(id, submission, attachment)
    }

    fn admit_voice(
        &self,
        id: DiscussSessionId,
        submission: Option<uuid::Uuid>,
        attachment: VoiceAttachment,
    ) -> Result<bool, VoiceAdmissionRefusal> {
        {
            let state = self
                .state
                .lock()
                .map_err(|_| VoiceAdmissionRefusal::Unavailable)?;
            let eligibility = state
                .recipient_eligibility(id)
                .ok_or(VoiceAdmissionRefusal::NotReady)?;
            if !eligibility.ready {
                return Err(VoiceAdmissionRefusal::NotReady);
            }
            if !eligibility.admitted {
                return Err(VoiceAdmissionRefusal::NotAdmitted);
            }
            if !state
                .session_ref(id)
                .is_some_and(SessionSnapshot::direct_audio_available)
            {
                return Err(VoiceAdmissionRefusal::Unavailable);
            }
        }
        self.with_turn_queue(id, |queue| {
            if submission.is_some_and(|key| queue.has_submission(key)) {
                return;
            }
            queue.enqueue_voice(attachment, submission);
            if let Some(key) = submission {
                queue.admit_submission(key);
            }
        });
        self.publish_queue_event(id, QueueEvent::Changed);
        Ok(true)
    }

    /// Queue a desktop draft with per-attachment image identities and its failed-batch provenance.
    /// `image_numbers` is parallel to `attachments`; resources and unnumbered images use `None`.
    pub fn enqueue_numbered_draft(
        &self,
        id: DiscussSessionId,
        text: String,
        attachments: Vec<super::QueuedAttachment>,
        image_numbers: Vec<Option<u64>>,
        removed_numbers: Vec<u64>,
        failed_ids: Option<&[u64]>,
    ) -> bool {
        let enqueued = self.with_turn_queue(id, |queue| {
            queue.resubmit(text, attachments, image_numbers, removed_numbers, failed_ids)
        });
        self.publish_queue_event(id, QueueEvent::Changed);
        enqueued
    }

    /// Add attachments to the retained batch instead of duplicating a restored draft.
    pub fn enqueue_draft(
        &self,
        id: DiscussSessionId,
        text: String,
        attachments: Vec<super::QueuedAttachment>,
        restored_count: Option<usize>,
    ) -> bool {
        self.enqueue_submission(id, None, text, attachments, restored_count)
    }

    /// Queues a draft a remote interface submitted. A submission the queue already admitted is
    /// reported as queued and not queued again, so a resend after a lost reply sends once.
    pub(crate) fn enqueue_submission(
        &self,
        id: DiscussSessionId,
        submission: Option<uuid::Uuid>,
        text: String,
        attachments: Vec<super::QueuedAttachment>,
        restored_count: Option<usize>,
    ) -> bool {
        let accepted = self.with_turn_queue(id, |queue| {
            if submission.is_some_and(|id| queue.has_submission(id)) {
                return true;
            }
            if let Some(count) = restored_count
                && queue.failed()
                && queue.matches_batch(&text, count)
            {
                queue.bind_restored_attachments(count, attachments);
                return false;
            }
            queue.enqueue(text, attachments);
            if let Some(submission) = submission {
                queue.admit_submission(submission);
            }
            true
        });
        self.publish_queue_event(id, QueueEvent::Changed);
        accepted
    }

    pub fn retry_queue(&self, id: DiscussSessionId) {
        self.with_turn_queue(id, PendingTurnQueue::retry);
        self.notify_queue_change();
    }

    pub fn edit_queued_turn(&self, session: DiscussSessionId, id: u64, text: String) -> bool {
        let edited = self.with_turn_queue(session, |queue| queue.edit(id, text));
        if edited {
            self.publish_queue_event(session, QueueEvent::Changed);
        }
        edited
    }

    pub fn delete_queued_turn(&self, session: DiscussSessionId, id: u64) -> bool {
        let deleted = self.with_turn_queue(session, |queue| queue.delete(id));
        if deleted {
            self.publish_queue_event(session, QueueEvent::Changed);
        }
        deleted
    }

    /// Cancel the current turn, optionally prioritizing a queued entry after it ends.
    pub fn steer_queue(&self, id: DiscussSessionId, entry: Option<u64>) {
        if let Ok(state) = self.state.lock()
            && let Some(session) = state.session_ref(id)
            && state.admits_turn(id, session.connection_generation)
        {
            self.with_turn_queue(id, |queue| queue.steer(entry, session));
            self.publish_queue_event(id, QueueEvent::Changed);
        }
    }

    fn pump_queues(&self, jobs: &mut tokio::task::JoinSet<()>) {
        let pending: Vec<_> = {
            let Ok(queues) = self.turn_queues.lock() else {
                return;
            };
            queues
                .iter()
                .filter(|(_, queue)| queue.lock().is_ok_and(|queue| queue.has_work()))
                .map(|(&id, queue)| (id, queue.clone()))
                .collect()
        };
        for (id, queue) in pending {
            let (work, changed) = {
                let Ok(state) = self.state.lock() else {
                    return;
                };
                let Some(session) = state.session_ref(id) else {
                    continue;
                };
                let Ok(mut queue) = queue.lock() else {
                    continue;
                };
                let before = (
                    queue.awaiting_turn(),
                    queue.failed(),
                    queue.cancel_failed(),
                    queue.dispatching(),
                );
                let work = queue.next_work(session, state.admits_turn(id, session.connection_generation));
                (
                    work,
                    before
                        != (
                            queue.awaiting_turn(),
                            queue.failed(),
                            queue.cancel_failed(),
                            queue.dispatching(),
                        ),
                )
            };
            if changed {
                self.notify_queue_change();
            }
            let Some(work) = work else {
                continue;
            };
            let bridge = self.clone();
            jobs.spawn(async move {
                match work {
                    Work::Send(send) => send.deliver(&bridge, id).await,
                    Work::Cancel { generation } => {
                        let result = bridge.cancel_queued_turn(id, generation).await;
                        bridge.with_turn_queue(id, |queue| queue.cancel_completed(generation, result));
                        bridge.notify_queue_change();
                    }
                }
            });
        }
    }

    async fn cancel_queued_turn(&self, id: DiscussSessionId, generation: u64) -> Result<(), BridgeError> {
        let lock = self.send_lock(id)?;
        let _guard = lock.lock().await;
        if !self.turn_admitted(id, Some(generation))? {
            return Err(BridgeError::StateUnavailable);
        }
        let still_current = self
            .read_session(id, |session| {
                self.with_turn_queue(id, |queue| queue.should_cancel(session, generation))
            })?
            .unwrap_or(false);
        if still_current {
            let service = self
                .service
                .as_ref()
                .ok_or(BridgeError::ServiceUnavailable)?;
            timeout(
                Duration::from_secs(15),
                service.cancel_turn(CancelTurnInput { discuss_session_id: id }),
            )
            .await??;
        }
        Ok(())
    }

    fn turn_queue(&self, id: DiscussSessionId) -> Arc<Mutex<PendingTurnQueue>> {
        let mut queues = self
            .turn_queues
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        queues.entry(id).or_default().clone()
    }

    pub fn set_agent_admission(&self, id: DiscussSessionId, generation: Option<u64>) -> Result<(), BridgeError> {
        self.update(|state| state.set_agent_admission(id, generation))
    }

    pub fn hold_agent_admission(&self, id: DiscussSessionId) -> Result<(), BridgeError> {
        self.update(|state| state.hold_agent_admission(id))
    }

    async fn send_user_turn_inner(
        &self,
        id: DiscussSessionId,
        text: String,
        images: Vec<DiscussImageAttachment>,
        resource_links: Vec<DiscussResourceLink>,
        audio: Vec<VoiceAttachment>,
        generation: Option<u64>,
    ) -> Result<Option<()>, BridgeError> {
        let lock = self.send_lock(id)?;
        let _guard = lock.lock().await;
        if !self.turn_admitted(id, generation)? {
            return Ok(None);
        }
        if let Some(bus_requests) = &self.bus_requests
            && dispatch_get_session_driver(bus_requests, GetSessionDriverInput { session_id: id })
                .await?
                .driver
                == SessionDriver::Harness
        {
            return Err(BridgeError::HarnessDrivenSession);
        }
        if self.service.is_none() {
            let error = BridgeError::ServiceUnavailable;
            self.record_command_failure(id, &error)?;
            return Err(error);
        }
        if let Some(bus) = &self.bus_requests {
            self.require_active_ticket_session(bus, id).await?;
        }
        // A live session was placed at its scope root when it was opened or its project was bound.
        if generation.is_none()
            && !self.session_live(id)
            && let Some(bus) = &self.bus_requests
            && let Err(error) = self.ensure_sonya_session(bus, id, None).await
        {
            if !self.turn_admitted(id, generation)? {
                return Ok(None);
            }
            self.record_command_failure(id, &error)?;
            return Err(error);
        }
        if let Some(bus) = &self.bus_requests {
            self.require_active_ticket_session(bus, id).await?;
        }
        if !self.turn_admitted(id, generation)? {
            return Ok(None);
        }
        let input = SendUserTurnInput {
            discuss_session_id: id,
            text,
            images,
            resource_links,
            audio: audio
                .into_iter()
                .map(|voice| corv::DiscussAudioAttachment {
                    mime_type: voice.mime_type,
                    data: voice.data,
                })
                .collect(),
        };
        if generation.is_some() {
            if self
                .read_session(id, |session| session.turn_active)?
                .unwrap_or(false)
            {
                return Ok(None);
            }
            let service = self
                .service
                .as_ref()
                .ok_or(BridgeError::ServiceUnavailable)?;
            if input.audio.is_empty() {
                // Dropping the reply cannot cancel a dispatched turn. Keep the batch claimed
                // until Corv answers rather than offering a duplicate retry on a slow send.
                service.send_user_turn(input).await?;
            } else {
                timeout(Duration::from_secs(15), service.send_user_turn(input)).await??;
            }
            Ok(Some(()))
        } else {
            self.call(
                id,
                |service| async move { service.send_user_turn(input).await.map(|_| ()) },
            )
            .await
            .map(Some)
        }
    }

    pub fn turn_admitted(&self, id: DiscussSessionId, generation: Option<u64>) -> Result<bool, BridgeError> {
        let state = self.state.lock()?;
        Ok(match generation {
            Some(generation) => state.admits_turn(id, generation),
            None => state.admits_unversioned_turn(id),
        })
    }

    /// Updates the state and notifies subscribers.
    pub(super) fn update(&self, operation: impl FnOnce(&mut State)) -> Result<(), BridgeError> {
        let eligibility_changed = {
            let mut state = self.state.lock()?;
            let before = state.recipient_eligibilities();
            operation(&mut state);
            before != state.recipient_eligibilities()
        };
        if eligibility_changed {
            self.notify_recipient_eligibility();
        }
        self.notify_queue_change();
        Ok(())
    }

    /// Feeds a bridge that follows a paired host with one session's events, at the host's own
    /// `(epoch, offset)`; `replace` starts the session over there.
    pub(crate) fn follow_events(
        &self,
        id: DiscussSessionId,
        replace: bool,
        start: (u64, u64),
        events: Vec<DiscussStreamEvent>,
    ) -> Result<(), BridgeError> {
        if replace && let Some(plugins) = self.plugins() {
            plugins.connection_changed(Some(id));
        }
        for event in &events {
            self.advertise_event(event);
        }
        self.update(|state| state.follow_events(id, replace, start, events))
    }

    /// Replaces one session's pending requests with those the followed host reports.
    pub(crate) fn follow_pending(
        &self,
        id: DiscussSessionId,
        pending: Vec<DiscussStreamEvent>,
    ) -> Result<(), BridgeError> {
        self.update(|state| state.follow_pending(id, pending))
    }

    /// Applies one of the followed host's Discuss broadcasts.
    pub(crate) fn follow_broadcast(&self, event: DiscussBroadcast) -> Result<(), BridgeError> {
        self.update(|state| state.broadcast(event))
    }

    fn notify_recipient_eligibility(&self) {
        self.recipient_eligibility_changed
            .send_modify(|revision| *revision = revision.wrapping_add(1));
    }

    /// Changes only when a session's recipient eligibility changes.
    pub fn subscribe_recipient_eligibility(&self) -> watch::Receiver<u64> {
        self.recipient_eligibility_changed.subscribe()
    }

    /// Ticks once for each retained bridge-state change; interfaces redraw from it.
    pub fn subscribe_changes(&self) -> watch::Receiver<u64> {
        self.changed.subscribe()
    }

    pub async fn answer_permission(&self, input: AnswerPermissionInput) -> Result<(), BridgeError> {
        let id = input.discuss_session_id;
        if let Some(bus) = &self.bus_requests {
            self.require_active_ticket_session(bus, id).await?;
        }
        let request = input.permission_request_id;
        let expired = self
            .call(id, |service| async move {
                match service.answer_permission(input).await {
                    Ok(_) => Ok(false),
                    Err(DiscussError::PermissionNotFound {
                        discuss_session_id,
                        permission_request_id,
                    }) if discuss_session_id == id && permission_request_id == request.to_string() => Ok(true),
                    Err(error) => Err(error),
                }
            })
            .await?;
        self.update(|state| state.permission_answered(id, request))?;
        if expired {
            self.reconnect_after_expired_permission(id).await;
        }
        Ok(())
    }

    /// Use the conversation-menu recovery: drop this worker and reattach the same saved session.
    async fn reconnect_after_expired_permission(&self, id: DiscussSessionId) {
        if let Err(error) = self.restart_conversation(id).await
            && !matches!(*error, BridgeError::HarnessDrivenSession)
        {
            let _ = self.record_command_failure(id, &error);
        }
    }

    /// Restarts the worker for a saved conversation without replacing its history or queue.
    pub(crate) async fn restart_conversation(&self, id: DiscussSessionId) -> Result<(), Arc<BridgeError>> {
        let bus = self
            .bus_requests
            .as_ref()
            .ok_or(BridgeError::ServiceUnavailable)?;
        self.require_active_ticket_session(bus, id).await?;
        if self.is_harness_driven(id).await {
            return Err(BridgeError::HarnessDrivenSession.into());
        }
        let sessions = dispatch_list_sessions(bus, ListSessionsInput {})
            .await
            .map_err(BridgeError::from)?;
        let saved = sessions
            .sessions
            .iter()
            .find(|session| session.discuss_session_id == id)
            .filter(|session| {
                session
                    .acp_session_id
                    .as_deref()
                    .is_some_and(|id| !id.is_empty())
            })
            .ok_or(BridgeError::StateUnavailable)?;
        if let Err(error) = self.reset_session(id).await {
            tracing::warn!(%id, %error, "Could not cancel the conversation worker; reconnecting anyway");
        }
        let (_, error) = self.reconnect_saved_session(bus, id, saved).await;
        error.map_or(Ok(()), Err)
    }

    pub async fn answer_elicitation(&self, input: AnswerElicitationInput) -> Result<(), BridgeError> {
        let id = input.discuss_session_id;
        if let Some(bus) = &self.bus_requests {
            self.require_active_ticket_session(bus, id).await?;
        }
        let request = input.elicitation_request_id;
        self.call(id, |service| async move { service.answer_elicitation(input).await })
            .await?;
        self.update(|state| state.elicitation_answered(id, request))
    }

    /// Maps typed cancellation to Corv's exported typed Cancel answer.
    pub async fn cancel_elicitation(&self, input: CancelElicitationInput) -> Result<(), BridgeError> {
        let id = input.discuss_session_id;
        let request = input.elicitation_request_id;
        self.call(id, |service| async move {
            service
                .answer_elicitation(AnswerElicitationInput {
                    discuss_session_id: id,
                    elicitation_request_id: request,
                    answer: DiscussElicitationAnswer::Cancel,
                })
                .await
        })
        .await?;
        self.update(|state| state.elicitation_answered(id, request))
    }

    pub async fn cancel_turn(&self, id: DiscussSessionId) -> Result<(), BridgeError> {
        self.call(id, |service| async move {
            service
                .cancel_turn(CancelTurnInput { discuss_session_id: id })
                .await
        })
        .await?;
        Ok(())
    }

    pub async fn cancel_session(&self, id: DiscussSessionId) -> Result<(), BridgeError> {
        if self
            .snapshot()?
            .sessions
            .iter()
            .any(|session| session.id == id && session.is_inspector)
        {
            return self.dispose_inspector(id).await;
        }
        self.call(id, |service| async move {
            service
                .cancel_session(CancelSessionInput { discuss_session_id: id })
                .await
        })
        .await?;
        self.finish_session_load(id);
        self.update(|state| state.close(id, false))
    }

    /// Drops Yach's attachment even when Corv cannot cancel the worker, so the session can
    /// always reconnect; the returned error only reports the failed Corv cancel.
    pub async fn reset_session(&self, id: DiscussSessionId) -> Result<(), BridgeError> {
        let cancelled = self
            .call(id, |service| async move {
                service
                    .cancel_session(CancelSessionInput { discuss_session_id: id })
                    .await
            })
            .await;
        self.finish_session_load(id);
        self.update(|state| state.close(id, false))?;
        cancelled.map(|_| ())
    }

    pub fn dismiss(&self, id: DiscussSessionId) -> Result<(), BridgeError> {
        self.update(|state| state.dismiss(id))
    }

    /// Reserves, admits, and starts a provider child viewer, returning its binding on success.
    pub async fn open_inspector(
        &self,
        parent: DiscussSessionId,
        child: String,
    ) -> Result<InspectorBinding, BridgeError> {
        if let Some(bus) = &self.bus_requests {
            self.require_active_ticket_session(bus, parent).await?;
        }
        let binding = self
            .call(parent, |service| async move {
                service
                    .reserve_inspector(ReserveInspectorInput {
                        parent_session_id: parent,
                        child_session_id: child,
                    })
                    .await
                    .map(|reserved| reserved.binding)
            })
            .await?;
        let viewer = binding.viewer_session_id;
        self.start_reserved_inspector(
            parent,
            viewer,
            binding,
            |viewer| async move {
                if let Some(bus) = &self.bus_requests {
                    self.require_active_ticket_session(bus, parent).await?;
                }
                self.call(viewer, move |service| async move {
                    service
                        .start_inspector(StartInspectorInput {
                            viewer_session_id: viewer,
                        })
                        .await
                        .map(|_| ())
                })
                .await
            },
            |viewer| self.dispose_inspector(viewer),
        )
        .await
    }

    /// A session's config options: held for its current connection until the provider reports a change, read
    /// once otherwise. `fresh` drops the held answer first, for a caller that has just set an option.
    pub async fn config_options(
        &self,
        id: DiscussSessionId,
        fresh: bool,
    ) -> Result<Arc<ConfigOptionsOutput>, DiscussError> {
        let generation = match self.state.lock() {
            Ok(mut state) => {
                if fresh {
                    state.drop_options(id);
                } else if let Some(held) = state.held_options(id) {
                    return Ok(held);
                }
                state.connection_generation(id)
            }
            Err(_) => None,
        };
        let bus = self
            .bus_requests
            .as_ref()
            .ok_or(DiscussError::ChannelSend)?;
        let output =
            Arc::new(dispatch_get_config_options(bus, GetConfigOptionsInput { discuss_session_id: id }).await?);
        if let (Some(generation), Ok(mut state)) = (generation, self.state.lock()) {
            state.hold_options(id, generation, Arc::clone(&output));
        }
        Ok(output)
    }

    /// A session's modes, held like its config options until the provider reports a mode change. A failed read
    /// is held as no modes, as the chat shows it.
    pub async fn session_modes(&self, id: DiscussSessionId) -> Option<DiscussSessionModes> {
        let generation = match self.state.lock() {
            Ok(state) => {
                if let Some(held) = state.held_modes(id) {
                    return held;
                }
                state.connection_generation(id)
            }
            Err(_) => None,
        };
        let bus = self.bus_requests.as_ref()?;
        let modes = match dispatch_get_session_modes(bus, GetSessionModesInput { discuss_session_id: id }).await {
            Ok(output) => output.modes,
            Err(error) => {
                tracing::warn!(%error, %id, "Could not load session modes");
                None
            }
        };
        if let (Some(generation), Ok(mut state)) = (generation, self.state.lock()) {
            state.hold_modes(id, generation, modes.clone());
        }
        modes
    }

    /// Whether the bridge holds the session's config options for its current connection.
    pub fn holds_options(&self, id: DiscussSessionId) -> bool {
        self.state
            .lock()
            .is_ok_and(|state| state.held_options(id).is_some())
    }

    /// The session's held modes for its current connection; `None` until they were read.
    pub fn held_modes(&self, id: DiscussSessionId) -> Option<Option<DiscussSessionModes>> {
        self.state.lock().ok()?.held_modes(id)
    }

    /// Reads an inspector viewer's config options: the subagent session's own model and effort.
    pub async fn inspector_config_options(
        &self,
        viewer: DiscussSessionId,
    ) -> Result<(Vec<DiscussConfigOption>, Option<String>), BridgeError> {
        let bus = self
            .bus_requests
            .as_ref()
            .ok_or(BridgeError::ServiceUnavailable)?;
        let output = dispatch_get_config_options(
            bus,
            GetConfigOptionsInput {
                discuss_session_id: viewer,
            },
        )
        .await?;
        Ok((output.options, output.agent_config_option_id))
    }

    /// Completes the reserved-viewer lifecycle with capacity and start-failure cleanup.
    pub(super) async fn start_reserved_inspector<Binding, Start, StartFuture, Dispose, DisposeFuture>(
        &self,
        parent: DiscussSessionId,
        viewer: DiscussSessionId,
        binding: Binding,
        start: Start,
        dispose: Dispose,
    ) -> Result<Binding, BridgeError>
    where
        Start: FnOnce(DiscussSessionId) -> StartFuture,
        StartFuture: Future<Output = Result<(), BridgeError>>,
        Dispose: FnOnce(DiscussSessionId) -> DisposeFuture,
        DisposeFuture: Future<Output = Result<(), BridgeError>>,
    {
        let mut admitted = false;
        if let Err(error) = self.update(|state| admitted = state.register_inspector(viewer)) {
            let _ = dispose(viewer).await;
            return Err(error);
        }
        if !admitted {
            let _ = dispose(viewer).await;
            return Err(BridgeError::SessionCapacity);
        }
        if let Err(error) = start(viewer).await {
            let _ = dispose(viewer).await;
            self.update(|state| state.command_failed(parent, error.to_string()))?;
            return Err(error);
        }
        Ok(binding)
    }

    /// Disposes an inspector viewer and closes its retained bridge state only after acknowledgement.
    pub async fn dispose_inspector(&self, id: DiscussSessionId) -> Result<(), BridgeError> {
        self.call(id, |service| async move {
            service
                .dispose_inspector(DisposeInspectorInput { viewer_session_id: id })
                .await
        })
        .await?;
        self.update(|state| state.close(id, true))
    }
}

#[cfg(test)]
mod debate_reconnect_tests {
    use corv::{DiscussError, DiscussSessionId};
    use tokio::sync::oneshot;

    use super::DiscussBridge;

    #[tokio::test]
    async fn missing_debate_session_failure_is_consumed_instead_of_relayed() {
        let bridge = DiscussBridge::new(None, None);
        let id = DiscussSessionId::new();
        let (sender, receiver) = oneshot::channel();
        bridge
            .debate_reconnects
            .lock()
            .unwrap()
            .insert(id, Some(sender));

        assert!(bridge.finish_debate_reconnect(id, Err(DiscussError::ProviderSessionNotFound)));
        assert!(matches!(
            receiver.await.unwrap(),
            Err(DiscussError::ProviderSessionNotFound)
        ));
        assert!(!bridge.finish_debate_reconnect(id, Err(DiscussError::ProviderSessionNotFound)));
    }
}

#[cfg(test)]
mod voice_tests {
    use super::{
        ConnectionRecord, DiscussBridge, VOICE_MAX_BYTES, VoiceAdmissionRefusal, VoiceAttachment, validate_voice,
    };
    use crate::discuss::state::{SessionIssue, SessionPhase};
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use corv::{DiscussBroadcast, DiscussSessionId};
    use hades::utils::events::YachBroadcast;

    #[test]
    fn voice_requires_current_audio_capability_before_recording_submission() {
        let bridge = DiscussBridge::new(None, None);
        let id = DiscussSessionId::new();
        let submission = uuid::Uuid::new_v4();
        let voice = || VoiceAttachment {
            mime_type: "audio/wav".into(),
            data: "eA==".into(),
        };
        bridge
            .update(|state| {
                state.session(id).unwrap().phase = SessionPhase::Ready;
            })
            .unwrap();
        for (record, resync) in [
            (None, false),
            (Some((true, true)), true),
            (Some((false, true)), false),
            (Some((true, false)), false),
        ] {
            bridge
                .update(|state| {
                    let session = state.session(id).unwrap();
                    session.connection = record.map(|(worker_ready, audio_input)| ConnectionRecord {
                        revision: 1,
                        worker_ready,
                        audio_input,
                    });
                    session.connection_resync = resync;
                })
                .unwrap();
            assert_eq!(
                bridge.admit_voice(id, Some(submission), voice()),
                Err(VoiceAdmissionRefusal::Unavailable)
            );
            bridge.read_turn_queue(id, |queue| {
                assert!(queue.pending_rows().is_empty());
                assert!(queue.accepted_submissions().is_empty());
            });
        }
        bridge
            .update(|state| {
                let session = state.session(id).unwrap();
                session.connection = Some(ConnectionRecord {
                    revision: 2,
                    worker_ready: true,
                    audio_input: true,
                });
                session.connection_resync = false;
            })
            .unwrap();
        assert_eq!(bridge.admit_voice(id, Some(submission), voice()), Ok(true));
        assert_eq!(bridge.admit_voice(id, Some(submission), voice()), Ok(true));
        bridge.read_turn_queue(id, |queue| {
            assert_eq!(queue.pending_rows().len(), 1);
            assert!(queue.is_voice(queue.pending_rows()[0].0));
            assert_eq!(queue.accepted_submissions(), vec![submission]);
        });
    }

    #[tokio::test]
    async fn lag_invalidates_connections_until_current_generation_seed() {
        let bridge = DiscussBridge::new(None, None);
        let id = DiscussSessionId::new();
        let terminal = DiscussSessionId::new();
        let record = ConnectionRecord {
            revision: 1,
            worker_ready: true,
            audio_input: true,
        };
        bridge
            .update(|state| {
                state.session(id).unwrap().phase = SessionPhase::Ready;
                state.session(terminal).unwrap().phase = SessionPhase::Stopped;
                assert!(state.apply_connection_seed(id, 0, record.clone()));
            })
            .unwrap();
        let (sender, receiver) = tokio::sync::broadcast::channel(1);
        for _ in 0..3 {
            sender
                .send(YachBroadcast::Discuss(DiscussBroadcast::ServerStarted))
                .unwrap();
        }
        let (_stream_sender, stream) = tokio::sync::mpsc::channel(1);
        let (shutdown_sender, shutdown) = tokio::sync::watch::channel(false);
        let mut changes = bridge.subscribe_changes();
        let worker = tokio::spawn({
            let bridge = bridge.clone();
            async move {
                bridge
                    .start_discuss_bridge_until(stream, receiver, shutdown)
                    .await
            }
        });
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                if matches!(
                    bridge.snapshot().unwrap().issue,
                    Some(SessionIssue::MissedBroadcasts(_))
                ) {
                    break;
                }
                changes.changed().await.unwrap();
            }
        })
        .await
        .unwrap();
        assert!(bridge.connection_record(id).is_none());
        assert!(!bridge.apply_connection_snapshot(id, 1, record.clone()));
        assert!(bridge.connection_record(id).is_none());
        assert!(bridge.apply_connection_snapshot(id, 0, record.clone()));
        assert_eq!(bridge.connection_record(id), Some((0, record)));
        shutdown_sender.send(true).unwrap();
        worker.await.unwrap();
    }

    #[test]
    fn validates_voice_type_base64_and_decoded_size() {
        let voice = |mime: &str, data: String| VoiceAttachment {
            mime_type: mime.into(),
            data,
        };
        assert_eq!(validate_voice(&voice("audio/wav", "eA==".into())), Ok(()));
        assert_eq!(
            validate_voice(&voice("audio/ogg", "eA==".into())),
            Err(VoiceAdmissionRefusal::UnsupportedType)
        );
        assert_eq!(
            validate_voice(&voice("audio/wav", "".into())),
            Err(VoiceAdmissionRefusal::Malformed)
        );
        assert_eq!(
            validate_voice(&voice("audio/wav", "!!!!".into())),
            Err(VoiceAdmissionRefusal::Malformed)
        );
        assert_eq!(
            validate_voice(&voice("audio/wav", STANDARD.encode(vec![0; VOICE_MAX_BYTES]))),
            Ok(())
        );
        assert_eq!(
            validate_voice(&voice("audio/wav", STANDARD.encode(vec![0; VOICE_MAX_BYTES + 1]))),
            Err(VoiceAdmissionRefusal::Oversized)
        );
    }
}

#[async_trait::async_trait]
impl SessionEnqueue for DiscussBridge {
    fn eligibility(&self, session: DiscussSessionId) -> SessionEligibility {
        self.state
            .lock()
            .ok()
            .and_then(|state| state.recipient_eligibility(session))
            .unwrap_or(SessionEligibility {
                ready: false,
                admitted: false,
                busy: false,
            })
    }

    async fn start_session(&self, bus: &BusRpcContext, input: NewSessionInput) -> Result<(), DiscussError> {
        self.start_session_limited(bus, input).await
    }

    async fn enqueue(&self, session: DiscussSessionId, text: String) -> EnqueueOutcome {
        let Some(bus) = &self.bus_requests else {
            return EnqueueOutcome::Refused(EnqueueRefusal::TicketInactive);
        };
        if self
            .require_active_ticket_session(bus, session)
            .await
            .is_err()
        {
            return EnqueueOutcome::Refused(EnqueueRefusal::TicketInactive);
        }
        match dispatch_get_session_driver(bus, GetSessionDriverInput { session_id: session }).await {
            Ok(output) if output.driver != SessionDriver::Harness => {}
            _ => return EnqueueOutcome::Refused(EnqueueRefusal::HarnessDriven),
        }
        {
            let Ok(state) = self.state.lock() else {
                return EnqueueOutcome::Refused(EnqueueRefusal::NotReady);
            };
            let Some(eligibility) = state.recipient_eligibility(session) else {
                return EnqueueOutcome::Refused(EnqueueRefusal::NotReady);
            };
            if !eligibility.ready {
                return EnqueueOutcome::Refused(EnqueueRefusal::NotReady);
            }
            if !eligibility.admitted {
                return EnqueueOutcome::Refused(EnqueueRefusal::NotAdmitted);
            }
            self.with_turn_queue(session, |queue| queue.enqueue(text, Vec::new()));
        }
        self.publish_queue_event(session, QueueEvent::Changed);
        EnqueueOutcome::Queued
    }
}
