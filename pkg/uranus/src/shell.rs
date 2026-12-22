//! The phone's shell: holds the client for the selected host, redraws the screens when the
//! host's store or selection changes, and opens what the view stack names. Each screen binds
//! its own taps in its own file.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::future::Future;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use aves::auth::MachineIssuerId;
use corv::DiscussSessionId;
use hades::documents::DocumentId;
use hades::reviews::ReviewId;
use hades::tasks::TaskId;
use hades::ticket::{TicketId, TicketReadView, TicketState};
use hermes::{
    BusError, CallError, ChatSubject, HostSelection, Operations, PipeClient, Snapshot, Store, TerminalAppRun,
    TerminalSessionId,
};
use slint::{ComponentHandle, Weak};
use tokio::runtime::Handle;
use tokio::sync::broadcast::error::RecvError;

use crate::chat::{Detail, OpenChat};
use crate::chat_voice_bind::{VoiceInterrupt, interrupt_voice, refresh_voice};
use crate::common::{HostReason as Reason, HostStatus};
use crate::ticket::OpenTicket;
use crate::{ChatPickerKind, MobileApp, MobileView, store};
use crate::{chat, chat_pages, dashboard, file, me, project, ticket};
use crate::{
    project_files, project_sonya, project_terminal, workshop, workshop_builds, workshop_commands, workshop_machines,
    workshop_vaults,
};

thread_local! {
    pub(crate) static SCREENS: RefCell<Screens> = RefCell::new(Screens::default());
    static CLIENT: RefCell<Option<PipeClient>> = const { RefCell::new(None) };
    static WORKSHOP_ACCESS: RefCell<Option<(u64, i32, HostStatus)>> = const { RefCell::new(None) };
    /// The stage a Ticket tap opened a conversation for: ticket, session and stage.
    pub(crate) static PENDING_STAGE_CHAT: RefCell<Option<(TicketId, DiscussSessionId, u32)>> = const { RefCell::new(None) };
}

/// The most rows whose chat marks are followed at once.
const MAX_VISIBLE: usize = 64;

/// The rows on screen in one list: the Dashboard, or the project named by `list`.
#[derive(Default)]
struct Visible {
    list: Option<String>,
    tickets: BTreeSet<String>,
    sessions: BTreeSet<String>,
}

impl Visible {
    fn subjects(&self) -> Vec<ChatSubject> {
        let tickets = self.tickets.iter().cloned().map(TicketId);
        tickets
            .map(ChatSubject::Ticket)
            .chain(
                self.sessions
                    .iter()
                    .filter_map(|id| id.parse().ok())
                    .map(ChatSubject::Session),
            )
            .collect()
    }
}

/// The selected host's store, once its first proof succeeded.
pub(crate) fn host_store() -> Option<Store> {
    CLIENT.with(|client| client.borrow().as_ref()?.store())
}

/// Reads the open ticket.
pub(crate) fn open_ticket<R>(read: impl FnOnce(&OpenTicket) -> R) -> Option<R> {
    SCREENS.with(|screens| screens.borrow().ticket.open.as_ref().map(read))
}

/// Edits the open ticket and redraws.
pub(crate) fn with_ticket<R>(app: &MobileApp, edit: impl FnOnce(&mut OpenTicket) -> R) -> Option<R> {
    let result = SCREENS.with(|screens| screens.borrow_mut().ticket.open.as_mut().map(edit));
    reshow(app);
    result
}

/// An image the platform picker returned.
pub struct PickedImage {
    pub name: String,
    pub image: corv::DiscussImageAttachment,
    pub thumbnail: Option<slint::SharedPixelBuffer<slint::Rgba8Pixel>>,
}

/// The platform picker could not return an image.
pub struct PickFailed;

/// Identifies one voice operation and its callbacks.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct VoiceToken(pub u64);

/// The operation for which permission is requested.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum VoiceKind {
    Capture,
    Dictation,
}

/// The platform's current permission for a voice operation.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PermissionState {
    Granted,
    Denied,
    Undetermined,
}

/// The safety bound that stopped a voice operation.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LimitHit {
    Time,
    Bytes,
}

/// Why the platform declined a voice operation.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum VoiceRefusal {
    /// The operation was cancelled.
    Cancelled,
    /// The requested capability is unavailable on this device.
    Unavailable,
    /// The required permission was denied.
    PermissionDenied,
    /// The required permission has not yet been determined.
    PermissionUndetermined,
    /// The platform operation failed.
    Failed,
}

/// The result of finishing audio capture.
pub enum CaptureOutcome {
    Wav(Vec<u8>),
    Cancelled,
    Limit(LimitHit),
    Refused(VoiceRefusal),
}

/// The result of finishing dictation.
pub enum DictationOutcome {
    Text(String),
    Cancelled,
    Limit(LimitHit),
    Refused(VoiceRefusal),
}

/// The end of a device-local speech operation.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SpeechEnd {
    Finished,
    Cancelled,
    Refused,
    Failed,
}

/// An interruption or safety bound reported by the platform.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum VoiceEvent {
    LimitReached(VoiceToken, LimitHit),
    Backgrounded,
}

/// Platform voice operations. Speech is device-local; voice payloads must never be logged.
///
/// Run capability and permission queries, permission requests, capture and dictation
/// starts and finishes, cancellation, and speech operations on a worker (such as
/// `spawn_blocking`), never the interface thread. These calls may block.
pub trait VoiceDevice: Send + Sync {
    /// Reports whether raw audio capture is available on this device.
    fn capture_available(&self) -> bool;
    /// Reports whether OS dictation is available on this device.
    fn dictation_available(&self) -> bool;
    /// Reports whether device-local speech is available.
    fn speech_available(&self) -> bool;
    /// Reads permission for the specified input kind without requesting it.
    fn permission(&self, kind: VoiceKind) -> PermissionState;
    /// Requests permission for this input kind and token; capture and dictation are distinct.
    /// Blocks; call on a worker (such as `spawn_blocking`), never the interface thread.
    fn request_permission(&self, token: VoiceToken, kind: VoiceKind) -> PermissionState;
    /// Starts raw capture associated with this token.
    fn start_capture(&self, token: VoiceToken) -> Result<(), VoiceRefusal>;
    /// Finishes the capture associated with this token.
    /// Blocks; call on a worker (such as `spawn_blocking`), never the interface thread.
    fn finish_capture(&self, token: VoiceToken) -> CaptureOutcome;
    /// Starts OS dictation associated with this token.
    fn start_dictation(&self, token: VoiceToken) -> Result<(), VoiceRefusal>;
    /// Finishes the dictation associated with this token.
    /// Blocks; call on a worker (such as `spawn_blocking`), never the interface thread.
    fn finish_dictation(&self, token: VoiceToken) -> DictationOutcome;
    /// Cancels the input operation associated with this token; discard stale results.
    fn cancel(&self, token: VoiceToken);
    /// Speaks locally and blocks; call on a worker, never the interface thread.
    fn speak(&self, token: VoiceToken, utterances: Vec<String>) -> SpeechEnd;
    /// Stops the current local speech operation.
    fn stop_speech(&self);
    /// Installs the callback for platform events, including token-associated limits.
    /// The callback may run on a platform thread; marshal interface updates to its event loop.
    fn bind_events(&self, events: Arc<dyn Fn(VoiceEvent) + Send + Sync>);
}

/// What only the platform shell can do for the views.
pub struct Platform {
    /// Re-proves the selected host without leaving the dashboard.
    pub reconnect_host: Rc<dyn Fn()>,
    /// Lists again the machines this phone may select as its host.
    pub refresh_facts: Rc<dyn Fn()>,
    /// Blocks on the platform image picker; `Ok(None)` is a cancelled pick.
    pub pick_image: Arc<dyn Fn() -> Result<Option<PickedImage>, PickFailed> + Send + Sync>,
    /// Device-local voice capabilities, when supplied by the platform.
    pub voice: Option<Arc<dyn VoiceDevice>>,
    /// Device notification settings, when supported by the platform.
    pub notifications: Option<NotificationControls>,
    /// Saves the phone's display and reading settings.
    pub save_mobile_preferences: Rc<dyn Fn(crate::MobilePreferences)>,
}

/// Reads and writes device notification settings from the Me view.
pub struct NotificationControls {
    pub read: NotificationPreference,
    pub write: NotificationPreference,
}

type NotificationPreference = Rc<dyn Fn(&str, bool) -> bool>;

/// Reads the open conversation.
pub(crate) fn chat<R>(read: impl FnOnce(&OpenChat) -> R) -> Option<R> {
    SCREENS.with(|screens| screens.borrow().chat.open.as_ref().map(read))
}

/// Edits the open conversation and redraws.
pub(crate) fn with_chat<R>(app: &MobileApp, edit: impl FnOnce(&mut OpenChat) -> R) -> Option<R> {
    let result = SCREENS.with(|screens| screens.borrow_mut().chat.open.as_mut().map(edit));
    reshow(app);
    result
}

pub(crate) fn reshow(app: &MobileApp) {
    SCREENS.with(|screens| screens.borrow_mut().reshow(app));
}

/// Where an action's outcome shows: on the conversation, or on its tabs.
pub(crate) fn outcome(open: &mut OpenChat, page: bool) -> &mut HostStatus {
    if page {
        &mut open.page_outcome
    } else {
        &mut open.outcome
    }
}

pub(crate) fn call_status(result: Result<(), CallError>) -> HostStatus {
    match result {
        Ok(()) => HostStatus::Populated,
        Err(CallError::OutcomeUnknown) => HostStatus::OutcomeUnknown,
        Err(CallError::Unsupported) => HostStatus::ErrorWithRetry(Reason::Unsupported),
        Err(CallError::SupportUnknown) => HostStatus::Unavailable(Reason::SupportUnknown),
        Err(CallError::NotAuthorized) => HostStatus::ErrorWithRetry(Reason::NotAuthorized),
        Err(CallError::StaleGeneration) => HostStatus::ErrorWithRetry(Reason::StaleGeneration),
        Err(CallError::TransportUnavailable | CallError::NotReady) => {
            HostStatus::ErrorWithRetry(Reason::TransportUnavailable)
        }
        Err(_) => HostStatus::ErrorWithRetry(Reason::HostError),
    }
}

pub(crate) fn bus_status(result: Result<(), BusError>) -> HostStatus {
    match result {
        Ok(()) => HostStatus::Populated,
        Err(BusError::Transport(_) | BusError::Wire(_)) => HostStatus::OutcomeUnknown,
        Err(BusError::Rejected(_)) => HostStatus::ErrorWithRetry(Reason::NotAuthorized),
        Err(BusError::TransportUnavailable) => HostStatus::ErrorWithRetry(Reason::TransportUnavailable),
        Err(_) => HostStatus::ErrorWithRetry(Reason::HostError),
    }
}

/// Calls one published operation on the host and reports how it went.
pub(crate) async fn host_call<I: serde::Serialize>(
    client: &PipeClient,
    operations: Operations,
    operation: &str,
    input: I,
) -> HostStatus {
    let Some(host) = client.host() else {
        return HostStatus::ErrorWithRetry(Reason::TransportUnavailable);
    };
    bus_status(
        host.call::<_, serde_json::Value>(operations, operation, input)
            .await
            .map(|_| ()),
    )
}

pub(crate) fn ticket_operations() -> Operations {
    hades::ticket::ticket_operation_descriptors_with_root_error()
}

/// The host terminal retained independently of a pipe-client lifetime.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FollowedTerminal {
    pub(crate) host: MachineIssuerId,
    pub(crate) project_id: String,
    pub(crate) session: TerminalSessionId,
    pub(crate) app_run: TerminalAppRun,
    pub(crate) ended: bool,
}

/// The phone's interactivity: the host selection, and the client for the selected host once one is connected.
#[derive(Clone)]
pub struct Interaction {
    pub(crate) state: HostSelection,
    app_run: Arc<Mutex<Option<TerminalAppRun>>>,
    terminal: Arc<Mutex<Option<FollowedTerminal>>>,
    terminal_revision: Arc<AtomicU64>,
    client_revision: Arc<AtomicU64>,
    client: Arc<Mutex<Option<PipeClient>>>,
    hosts: Arc<Mutex<Vec<String>>>,
    visible: Arc<Mutex<Visible>>,
    /// Serializes mark subscriptions so the last report of what is on screen wins.
    marks_turn: Arc<tokio::sync::Mutex<()>>,
    pub(crate) runtime: Handle,
}

impl Interaction {
    pub fn new(runtime: Handle) -> Self {
        Self {
            state: HostSelection::default(),
            app_run: Arc::default(),
            terminal: Arc::default(),
            terminal_revision: Arc::default(),
            client_revision: Arc::default(),
            client: Arc::new(Mutex::new(None)),
            hosts: Arc::default(),
            visible: Arc::default(),
            marks_turn: Arc::default(),
            runtime,
        }
    }

    /// The state the views show and the client fills.
    pub fn state(&self) -> &HostSelection {
        &self.state
    }

    /// Supplies the application-run identity shared by all clients of this launch.
    pub fn set_app_run(&self, app_run: TerminalAppRun) {
        if let Ok(mut slot) = self.app_run.lock() {
            *slot = Some(app_run);
        }
    }

    pub(crate) fn app_run(&self) -> Option<TerminalAppRun> {
        self.app_run.lock().ok()?.clone()
    }

    /// Selects a host, retaining a terminal only when it belongs to that host.
    pub fn select_host(&self, host: hermes::SelectedHost) -> Option<u64> {
        let generation = self.state.select_host(host.clone())?;
        if let Ok(mut terminal) = self.terminal.lock()
            && terminal.as_ref().is_some_and(|held| held.host != host.id)
        {
            *terminal = None;
            self.terminal_revision.fetch_add(1, Ordering::SeqCst);
        }
        Some(generation)
    }

    /// Opens a notification target only in the matching host's connected workspace.
    pub fn open_host_notification(&self, app: &MobileApp, host: &str, target: &str) {
        let snapshot = self.state.snapshot();
        if snapshot.connection != hermes::ConnectionPhase::ConnectedProof
            || !snapshot
                .selected_host
                .is_some_and(|selected| selected.id.to_string() == host)
        {
            return;
        }
        if let Some(id) = target.strip_prefix("chat:") {
            if id.parse::<DiscussSessionId>().is_ok() {
                app.invoke_enter_workspace();
                app.invoke_navigate_chat("".into(), "".into(), id.into());
            }
        } else if let Some(id) = target.strip_prefix("ticket:") {
            let id = TicketId(id.to_owned());
            let weak = app.as_weak();
            let state = self.state.clone();
            let generation = snapshot.generation;
            self.run(move |client| async move {
                let Some(store) = client.store() else { return };
                let project = match store.ticket(&id) {
                    Some(ticket) => ticket.view.ticket.project_id.0,
                    None => match store.ticket_detail(&id).await {
                        Ok(detail) => detail.view.ticket.project_id.0.clone(),
                        Err(_) => return,
                    },
                };
                let _ = weak.upgrade_in_event_loop(move |app| {
                    let current = state.snapshot();
                    if current.generation == generation && current.connection == hermes::ConnectionPhase::ConnectedProof
                    {
                        app.invoke_enter_workspace();
                        app.invoke_navigate_ticket(project.into(), id.0.into());
                    }
                });
            });
        }
    }

    /// Replaces the client the views call; `None` while no backend is running.
    pub fn set_client(&self, client: Option<PipeClient>) {
        if let Ok(mut slot) = self.client.lock() {
            *slot = client;
            self.client_revision.fetch_add(1, Ordering::SeqCst);
        }
        self.state.touch();
    }

    /// Retains an opened session for this host and follows it after proof.
    pub(crate) fn follow_terminal(&self, project_id: String, session: TerminalSessionId, app_run: TerminalAppRun) {
        let Some(host) = self.state.snapshot().selected_host.map(|host| host.id) else {
            return;
        };
        if let Ok(mut terminal) = self.terminal.lock() {
            *terminal = Some(FollowedTerminal {
                host,
                project_id,
                session,
                app_run,
                ended: false,
            });
            self.terminal_revision.fetch_add(1, Ordering::SeqCst);
        }
        self.state.touch();
    }

    /// Returns the retained session only while its host remains selected.
    pub(crate) fn followed_terminal(&self) -> Option<FollowedTerminal> {
        let selected = self.state.snapshot().selected_host.map(|host| host.id);
        let mut terminal = self.terminal.lock().ok()?;
        if terminal
            .as_ref()
            .is_some_and(|held| selected.as_ref() != Some(&held.host))
        {
            *terminal = None;
        }
        terminal.clone()
    }

    /// Releases the local follow without closing the host's application-run terminals.
    pub(crate) fn release_terminal(&self) {
        if let Ok(mut terminal) = self.terminal.lock() {
            *terminal = None;
            self.terminal_revision.fetch_add(1, Ordering::SeqCst);
        }
        self.run(|client| async move { client.unfollow_terminal().await });
        self.state.touch();
    }

    async fn follow_retained_terminal(self) {
        let mut updates = self.state.subscribe();
        let mut followed = None;
        loop {
            let snapshot = updates.borrow_and_update().clone();
            let terminal = self.followed_terminal();
            if let (Some(terminal), Some(client)) = (terminal, self.client()) {
                if !terminal.ended
                    && snapshot.connection == hermes::ConnectionPhase::ConnectedProof
                    && client.proven_binding().is_some_and(|binding| {
                        binding.host == terminal.host && binding.generation == snapshot.generation
                    })
                {
                    let key = (
                        snapshot.generation,
                        self.client_revision.load(Ordering::SeqCst),
                        self.terminal_revision.load(Ordering::SeqCst),
                        terminal.session.clone(),
                        terminal.app_run.clone(),
                    );
                    if followed.as_ref() != Some(&key) {
                        let result = client.follow_terminal(terminal.session.clone()).await;
                        followed = Some(key);
                        if matches!(
                            result,
                            Err(CallError::NotAuthorized | CallError::Unsupported | CallError::Host)
                        ) {
                            self.end_terminal(&terminal);
                        }
                    }
                    if client
                        .terminal_live(&terminal.session)
                        .is_some_and(|live| live.ended || live.refused.is_some())
                    {
                        self.end_terminal(&terminal);
                    }
                }
            } else {
                followed = None;
            }
            if updates.changed().await.is_err() {
                break;
            }
        }
    }

    fn end_terminal(&self, expected: &FollowedTerminal) {
        if self
            .state
            .snapshot()
            .selected_host
            .is_some_and(|host| host.id == expected.host)
            && let Ok(mut terminal) = self.terminal.lock()
            && terminal.as_ref() == Some(expected)
            && let Some(terminal) = terminal.as_mut()
        {
            terminal.ended = true;
            self.state.touch();
        }
    }

    /// Replaces the machines the Me screen offers as hosts.
    pub fn set_hosts(&self, hosts: Vec<String>) {
        if let Ok(mut slot) = self.hosts.lock() {
            *slot = hosts;
        }
        self.state.touch();
    }

    /// Installs every view callback and keeps the views following the state.
    pub fn bind(&self, app: &MobileApp, platform: Platform) {
        SCREENS.with(|screens| screens.borrow_mut().interaction = Some(self.clone()));
        self.follow_state(app);
        let reconnect_host = platform.reconnect_host.clone();
        app.on_dashboard_refresh(move || reconnect_host());
        self.bind_me(
            app,
            platform.refresh_facts,
            platform.notifications,
            platform.save_mobile_preferences,
        );
        self.bind_navigation(app, platform.reconnect_host);
        self.bind_project(app);
        self.bind_ticket(app);
        self.bind_chat(app);
        self.bind_attachments(app, platform.pick_image);
        self.bind_voice(&app.as_weak(), platform.voice);
        self.bind_chat_pickers(app);
        self.bind_questions(app);
        self.bind_pages(app);
        project_terminal::bind(app, self.clone());
        workshop_commands::bind(self, app);
        workshop_builds::bind(app, self);
        workshop_machines::bind(app, self);
        workshop_vaults::bind(self, app);
        self.bind_mobile_surfaces(app);
    }

    pub(crate) fn client(&self) -> Option<PipeClient> {
        self.client.lock().ok()?.clone()
    }

    /// Runs one client call on the backend runtime; without a client the tap does nothing.
    pub(crate) fn run<Fut: Future + Send + 'static>(&self, call: impl FnOnce(PipeClient) -> Fut) {
        if let Some(client) = self.client() {
            let call = call(client);
            self.runtime.spawn(async move {
                let _ = call.await;
            });
        }
    }

    /// Follows the chat marks of exactly the rows on screen, in the order the taps happened.
    fn follow_marks(&self) {
        let (visible, turn) = (Arc::clone(&self.visible), Arc::clone(&self.marks_turn));
        self.run(|client| async move {
            let _turn = turn.lock().await;
            let subjects = visible
                .lock()
                .map(|rows| rows.subjects())
                .unwrap_or_default();
            client.follow_marks(subjects).await;
        });
    }

    /// Applies one row's visibility report on the Dashboard or a Project.
    fn row_visibility(&self, app: &MobileApp, ticket: &str, session: &str, visible: bool) {
        let list = match app.get_current_view() {
            MobileView::Dashboard => String::new(),
            MobileView::Project => app.get_current_project_id().to_string(),
            _ => return,
        };
        let changed = if let Ok(mut rows) = self.visible.lock() {
            let list_changed = rows.list.as_ref() != Some(&list);
            if list_changed {
                *rows = Visible {
                    list: Some(list),
                    ..Default::default()
                };
            }
            let room = rows.tickets.len() + rows.sessions.len() < MAX_VISIBLE;
            let subjects_changed = if !visible {
                rows.tickets.remove(ticket) | rows.sessions.remove(session)
            } else if room && !ticket.is_empty() {
                rows.tickets.insert(ticket.to_owned())
            } else if room && !session.is_empty() {
                rows.sessions.insert(session.to_owned())
            } else {
                false
            };
            list_changed || subjects_changed
        } else {
            false
        };
        if changed {
            self.follow_marks();
        }
    }

    /// Redraws the views whenever the selected host's store changes, and asks again for
    /// what the current view shows.
    async fn follow_store(self, app: Weak<MobileApp>) {
        let mut updates = self.state.subscribe();
        loop {
            let Some(store) = self.client().and_then(|client| client.store()) else {
                if updates.changed().await.is_err() {
                    return;
                }
                continue;
            };
            let mut changes = store.subscribe();
            loop {
                tokio::select! {
                    change = changes.recv() => match change {
                        Err(RecvError::Closed) => break,
                        _ => {
                            self.state.touch();
                            let this = self.clone();
                            let _ = app.upgrade_in_event_loop(move |app| {
                                if app.get_current_view() == MobileView::Workshop && app.get_current_chat_tab() == 5 {
                                    workshop_builds::refresh(&this, &app);
                                }
                                if app.get_current_view() == MobileView::Project {
                                    this.load_project_sets(&app, app.get_current_project_id().to_string());
                                }
                                this.refresh(&app);
                            });
                        }
                    },
                    changed = updates.changed() => {
                        if changed.is_err() {
                            return;
                        }
                        let current = self.client().and_then(|client| client.store());
                        if !current.is_some_and(|current| current.same(&store)) {
                            break;
                        }
                    }
                }
            }
        }
    }

    fn follow_state(&self, app: &MobileApp) {
        self.runtime.spawn(self.clone().follow_retained_terminal());
        let mut updates = self.state.subscribe();
        let weak = app.as_weak();
        let this = self.clone();
        self.runtime.spawn(async move {
            loop {
                let snapshot = updates.borrow_and_update().clone();
                let this = this.clone();
                let shown = weak.upgrade_in_event_loop(move |app| {
                    let client = this.client();
                    CLIENT.with(|held| *held.borrow_mut() = client.clone());
                    let hosts = this
                        .hosts
                        .lock()
                        .map(|hosts| hosts.clone())
                        .unwrap_or_default();
                    SCREENS.with(|screens| {
                        let mut screens = screens.borrow_mut();
                        screens.hosts = hosts;
                        screens.show(&app, snapshot.clone(), client.clone());
                    });
                    if app.get_current_view() == MobileView::Workshop {
                        workshop_commands::refresh(&app);
                        let pane = app.get_current_chat_tab();
                        if pane < 4 {
                            let state = client
                                .as_ref()
                                .and_then(PipeClient::store)
                                .and_then(|store| store.user_state())
                                .and_then(Result::ok);
                            let access = workshop::Workshop::destination(state.as_deref(), pane != 0);
                            let changed = WORKSHOP_ACCESS.with(|last| {
                                let mut last = last.borrow_mut();
                                let next = (snapshot.generation, pane, access);
                                if *last == Some(next) {
                                    false
                                } else {
                                    *last = Some(next);
                                    true
                                }
                            });
                            if changed {
                                this.workshop_pane_changed(&app, pane);
                            }
                        }
                    }
                    Self::advance_chat_approval(&app);
                });
                if shown.is_err() || updates.changed().await.is_err() {
                    break;
                }
            }
        });
        self.runtime.spawn(self.clone().follow_store(app.as_weak()));
        let weak = app.as_weak();
        let this = self.clone();
        app.on_row_visibility_changed(move |ticket, session, visible| {
            if let Some(app) = weak.upgrade() {
                this.row_visibility(&app, ticket.as_str(), session.as_str(), visible);
            }
        });
    }

    /// Shows what the view stack's current entry names. Opening a view and going Back to it
    /// are the same: the store and the bridge hold what it shows either way.
    fn open_current(&self, app: &MobileApp) {
        let view = app.get_current_view();
        let (project, ticket) = (app.get_current_project_id(), app.get_current_ticket_id());
        if !matches!(view, MobileView::Dashboard | MobileView::Project | MobileView::Me) {
            if let Ok(mut rows) = self.visible.lock() {
                *rows = Visible::default();
            }
            self.follow_marks();
        }
        match view {
            MobileView::Chat => {
                SCREENS.with(|screens| {
                    let open = &mut screens.borrow_mut().ticket.open;
                    if ticket.is_empty() {
                        *open = None;
                    } else if open
                        .as_ref()
                        .is_none_or(|open| open.ticket.0 != ticket.as_str())
                    {
                        *open = Some(OpenTicket::new(project.to_string(), TicketId(ticket.to_string())));
                    }
                });
                let session = app.get_current_chat_id();
                if session.is_empty() {
                    self.close_chat();
                } else {
                    self.open_chat(app, project.as_str(), ticket.as_str(), session.as_str());
                    if app.get_current_chat_tab() >= 0 {
                        return;
                    }
                }
            }
            MobileView::Dashboard => {
                project_sonya::close(self);
                project_files::close();
                project_terminal::close(self, app);
                self.close_workshop();
                workshop_commands::close(app);
                workshop_builds::close();
                workshop_vaults::close();
            }
            MobileView::Project => {
                SCREENS.with(|screens| screens.borrow_mut().project.open = Some(project.to_string()));
                self.load_project_sets(app, project.to_string());
                self.open_project_pane(app, app.get_current_chat_tab());
            }
            MobileView::Workshop => {
                let pane = app.get_current_chat_tab();
                if pane < 4 {
                    workshop_commands::close(app);
                    workshop_builds::close();
                    workshop_vaults::close();
                    self.open_workshop(app, pane);
                } else {
                    self.close_workshop();
                    match pane {
                        4 => workshop_commands::open(app),
                        5 => workshop_builds::open(self, app),
                        6 => workshop_vaults::open(self, app),
                        _ => {}
                    }
                }
            }
            MobileView::FileViewer => {
                let document = app
                    .get_current_file_id()
                    .parse()
                    .ok()
                    .filter(|_| !ticket.is_empty());
                SCREENS.with(|screens| {
                    if let Some(id) = document {
                        screens.borrow_mut().file.open = Some(file::FileSource::Filed {
                            ticket: TicketId(ticket.to_string()),
                            id,
                        });
                    }
                });
            }
            MobileView::Me => {}
        }
        self.refresh(app);
        reshow(app);
    }

    /// Asks the host for what the current view shows beyond what the store reads by itself.
    /// The store holds each answer, so asking again reads only what changed.
    pub(crate) fn refresh(&self, app: &MobileApp) {
        let view = app.get_current_view();
        if view == MobileView::Chat && app.get_current_chat_tab() >= 0 {
            return self.refresh_chat(app.get_current_chat_tab());
        }
        let (ticket, file) = SCREENS.with(|screens| {
            let screens = screens.borrow();
            let ticket = screens.ticket.open.as_ref();
            (
                ticket.map(|open| {
                    let setup = open.setup.then(|| open.project.clone());
                    (open.ticket.clone(), open.stage, open.detail.clone(), setup)
                }),
                screens.file.open.clone(),
            )
        });
        let weak = app.as_weak();
        let entry = app.get_stack_entry_id();
        let Some(client) = self.client() else { return };
        let state = self.state.clone();
        let generation = state.snapshot().generation;
        self.runtime.spawn(async move {
            let Some(store) = client.store() else { return };
            match (view, ticket, file) {
                (MobileView::Project, ..) => {
                    let _ = tokio::join!(store::scopes().ask(&store), store::sessions().ask(&store),);
                }
                (MobileView::Workshop, ..) => {
                    let _ = tokio::join!(store::scopes().ask(&store), store::sessions().ask(&store));
                    if let Some(binding) = client.proven_binding() {
                        let _ = workshop_machines::refresh(&client, &store, &binding).await;
                    }
                }
                (MobileView::Chat, Some((ticket, stage, drilled, setup)), _) => {
                    if let Some(project) = setup {
                        let _ = store::workspace_setup(&project).ask(&store).await;
                    }
                    let detail = store.ticket_detail(&ticket).await;
                    let (failed, id) = (detail.is_err(), ticket.clone());
                    let _ = weak.upgrade_in_event_loop(move |app| {
                        with_ticket(&app, |open| {
                            if open.ticket == id {
                                open.failed = failed;
                            }
                        });
                    });
                    if let Ok(detail) = detail {
                        let stage = stage.unwrap_or(detail.view.ticket.current_stage);
                        let session = detail
                            .view
                            .ticket
                            .entries
                            .iter()
                            .find(|entry| entry.stage_number == stage)
                            .and_then(|entry| entry.session_id);
                        let id = ticket.clone();
                        let current = detail.view.ticket.current_stage;
                        let _ = weak.upgrade_in_event_loop(move |app| {
                            if app.get_current_chat_tab() < 0
                                && open_ticket(|open| open.ticket == id && open.stage.unwrap_or(current) == stage)
                                    == Some(true)
                            {
                                app.invoke_attach_overview_chat(
                                    id.0.into(),
                                    session
                                        .map(|session| session.to_string())
                                        .unwrap_or_default()
                                        .into(),
                                );
                            }
                        });
                        let _ = tokio::join!(
                            store::stage_tasks(&ticket, stage).ask(&store),
                            store::reviews(&ticket).ask(&store),
                            store::bundle(&ticket).ask(&store),
                            store::build_runs(&ticket, Some(&client)).ask(&store),
                        );
                        match drilled {
                            Some(Detail::Task(id)) => {
                                let _ = tokio::join!(
                                    store::stage_task(&ticket, TaskId(id)).ask(&store),
                                    store::workbooks(&detail.view.ticket.project_id.0).ask(&store),
                                );
                            }
                            Some(Detail::Review(id)) => {
                                let _ = store::review(&ticket, ReviewId(id)).ask(&store).await;
                            }
                            _ => {}
                        }
                    }
                }
                (MobileView::FileViewer, _, Some(file::FileSource::Filed { ticket, id: document })) => {
                    if store::document(&ticket, DocumentId(document))
                        .ask(&store)
                        .await
                        .is_ok()
                        && let Some(version) = file::latest_version(&store, &ticket, document)
                    {
                        let _ = store::document_versions(&ticket, DocumentId(document), version, None)
                            .ask(&store)
                            .await;
                    }
                }
                (MobileView::FileViewer, _, Some(source)) => {
                    let answer = file::read(&client, &source).await;
                    let state = state.clone();
                    let _ = weak.upgrade_in_event_loop(move |app| {
                        if app.get_stack_entry_id() != entry || state.snapshot().generation != generation {
                            return;
                        }
                        SCREENS.with(|screens| {
                            let mut screens = screens.borrow_mut();
                            if screens.file.open.as_ref() == Some(&source) {
                                screens.file.fetched = Some(answer);
                            }
                        });
                        reshow(&app);
                    });
                }
                _ => return,
            }
            state.touch();
        });
    }

    fn bind_navigation(&self, app: &MobileApp, reconnect_host: Rc<dyn Fn()>) {
        let (this, weak) = (self.clone(), app.as_weak());
        let opened = move || {
            if let Some(app) = weak.upgrade() {
                this.open_current(&app);
            }
        };
        app.on_restore_view({
            let opened = opened.clone();
            move |_, _, _, _, _, _, _| opened()
        });
        app.on_open_dashboard(opened.clone());
        app.on_open_project({
            let opened = opened.clone();
            move |_| opened()
        });
        app.on_open_chat({
            let opened = opened.clone();
            move |_, _, _| opened()
        });
        app.on_open_file(move |_, _| opened());
        let (this, weak) = (self.clone(), app.as_weak());
        app.on_open_workshop(move |_| {
            if let Some(app) = weak.upgrade() {
                this.open_current(&app);
            }
        });
        let (this, weak) = (self.clone(), app.as_weak());
        let reread = move || {
            if let Some(store) = host_store() {
                store.refresh();
            }
            if let Some(app) = weak.upgrade() {
                this.refresh(&app);
            }
        };
        app.on_dashboard_retry(reread.clone());
        app.on_dashboard_retry_group({
            let reread = reread.clone();
            move |_| reread()
        });
        let (sonya, weak) = (self.clone(), app.as_weak());
        app.on_project_retry(move |section| {
            if section == crate::ProjectSection::Manage {
                if let Some(app) = weak.upgrade() {
                    crate::project_sonya::retry(&sonya, &app);
                }
            } else {
                reread();
            }
        });
        let (this, weak) = (self.clone(), app.as_weak());
        app.on_file_retry(move || {
            if let Some(app) = weak.upgrade() {
                this.refresh(&app);
            }
        });
        let this = self.clone();
        app.on_chat_retry_transcript(move || {
            let Some(session) = chat(|open| open.session) else {
                return;
            };
            if this.state.snapshot().connection != hermes::ConnectionPhase::ConnectedProof {
                reconnect_host();
                return;
            }
            this.run(|client| async move {
                if client.chat_live(session).refused.is_some() {
                    client.unfollow_chat().await;
                    client.follow_chat(session).await;
                } else if let Some(store) = client.store() {
                    store.invalidate(hermes::Scope::Transcript, &session.to_string());
                }
            });
        });
    }

    fn open_project_pane(&self, app: &MobileApp, pane: i32) {
        project_sonya::close(self);
        project_files::close();
        match pane {
            1 => project_sonya::open(self, app),
            2 => project_files::open(self, app),
            3 => project_terminal::activate(app),
            _ => self.close_chat(),
        }
    }

    fn bind_mobile_surfaces(&self, app: &MobileApp) {
        let (this, weak) = (self.clone(), app.as_weak());
        app.on_project_pane_changed(move |pane| {
            if let Some(app) = weak.upgrade() {
                this.open_project_pane(&app, pane);
            }
        });
        let (this, weak) = (self.clone(), app.as_weak());
        app.on_project_files_search(move |query| {
            if let Some(app) = weak.upgrade() {
                project_files::search(&this, &app, query.to_string());
            }
        });
        let (this, weak) = (self.clone(), app.as_weak());
        app.on_project_files_activate(move |path, target, directory, repository| {
            if let Some(app) = weak.upgrade() {
                project_files::activate(&this, &app, path.to_string(), target.to_string(), directory, repository);
            }
        });
        let (this, weak) = (self.clone(), app.as_weak());
        app.on_project_files_retry(move || {
            if let Some(app) = weak.upgrade() {
                project_files::open(&this, &app);
            }
        });
        let (this, weak) = (self.clone(), app.as_weak());
        app.on_project_files_retry_folder(move |path| {
            if let Some(app) = weak.upgrade() {
                project_files::retry_folder(&this, &app, path.to_string());
            }
        });
        let weak = app.as_weak();
        app.on_open_workshop_agent(move |agent| {
            let allowed = host_store()
                .and_then(|store| store.user_state())
                .and_then(Result::ok)
                .is_some_and(|state| {
                    workshop::Workshop::destination(Some(state.as_ref()), true) == HostStatus::Populated
                });
            if !allowed {
                return;
            }
            let pane = match agent.to_lowercase().as_str() {
                "sonya" => 0,
                "vera" => 1,
                "clara" => 2,
                "mira" => 3,
                _ => return,
            };
            if let Some(app) = weak.upgrade() {
                app.invoke_navigate_workshop(pane);
            }
        });
        let back = app.as_weak();
        let (this, pane_app) = (self.clone(), app.as_weak());
        let tab_app = app.as_weak();
        let (retry_this, retry_app) = (self.clone(), app.as_weak());
        workshop::bind(
            app,
            move || {
                if let Some(app) = back.upgrade() {
                    app.invoke_go_back();
                }
            },
            move |pane| {
                if let Some(app) = pane_app.upgrade() {
                    this.workshop_pane_changed(&app, pane);
                }
            },
            move |pane| {
                if let Some(app) = tab_app.upgrade() {
                    app.invoke_navigate_workshop_tab(pane);
                }
            },
            |_| {},
            |_| {},
            move |pane| {
                if let Some(app) = retry_app.upgrade() {
                    retry_this.retry_workshop(&app, pane);
                }
            },
        );
    }
}

/// Whether a ticket is still being worked and belongs in a list of live tickets.
pub(crate) fn live(view: &TicketReadView) -> bool {
    matches!(view.ticket.state, TicketState::Active | TicketState::Cancelling { .. })
}

/// Every screen's retained rows, and what they last showed.
#[derive(Default)]
pub(crate) struct Screens {
    shown: Option<(Snapshot, Option<PipeClient>)>,
    voice_context: Option<(uuid::Uuid, u64, bool, Option<u64>)>,
    dashboard: dashboard::Dashboard,
    pub(crate) project: project::Project,
    pub(crate) ticket: ticket::Ticket,
    pub(crate) chat: chat::Chat,
    pub(super) chat_pages: chat_pages::ChatPages,
    pub(crate) file: file::File,
    pub(crate) me: me::Me,
    interaction: Option<Interaction>,
    workshop: workshop::Workshop,
    workshop_machines: workshop_machines::WorkshopMachines,
    /// The machines this phone may select as its host, as the platform shell last listed them.
    pub(crate) hosts: Vec<String>,
}

impl Screens {
    /// Shows a snapshot in the views; runs on the Slint thread. `client` reaches the
    /// selected host's store and Discuss bridge once its first proof succeeded.
    pub(crate) fn show(&mut self, app: &MobileApp, snapshot: Snapshot, client: Option<PipeClient>) {
        let connected = snapshot.connection == hermes::ConnectionPhase::ConnectedProof;
        let next = self.chat.open.as_ref().map(|open| {
            let session_generation = client
                .as_ref()
                .and_then(PipeClient::bridge)
                .and_then(|bridge| bridge.session_snapshot(open.session).ok().flatten())
                .map(|session| session.connection_generation);
            (open.instance, snapshot.generation, connected, session_generation)
        });
        let interruption = match (self.voice_context, next) {
            (Some(_), None) => Some(VoiceInterrupt::ConversationClosed),
            (Some((old, _, _, _)), Some((new, _, _, _))) if old != new => Some(VoiceInterrupt::ConversationChanged),
            (Some((_, generation, was_connected, old_session)), Some((_, current, is_connected, new_session)))
                if generation != current
                    || (was_connected && !is_connected)
                    || old_session
                        .zip(new_session)
                        .is_some_and(|(old, new)| old != new) =>
            {
                Some(VoiceInterrupt::HostChanged)
            }
            _ => None,
        };
        self.voice_context = next;
        let store = client.as_ref().and_then(PipeClient::store);
        let held = store.as_ref();
        let marks = client.as_ref().map(PipeClient::marks).unwrap_or_default();
        self.dashboard.show(app, &snapshot, held, &marks);
        let mut project_model = match &self.project.open {
            Some(project) => self
                .project
                .model(app, project, held, &marks, connected, &snapshot),
            None => Default::default(),
        };
        project_model.sonya = project_sonya::model();
        project_model.files = project_files::model();
        app.set_project_model(project_model);
        app.set_workshop_model(self.workshop.model(held));
        if let Some(interaction) = &self.interaction {
            app.set_workshop_vaults_model(workshop_vaults::model(interaction));
        }
        let (machine_status, machine_rows) = self.workshop_machines.model(
            app,
            held,
            client
                .as_ref()
                .and_then(PipeClient::proven_binding)
                .as_ref(),
        );
        let (machine_status, machine_reason) = crate::common::status_reason(&machine_status);
        app.set_workshop_machine_status(machine_status);
        app.set_workshop_machine_reason(machine_reason);
        app.set_workshop_machine_rows(machine_rows);
        app.set_ticket_model(self.ticket.model(app, held, connected));
        app.set_me_model(self.me.model(app, &snapshot, held, &self.hosts));
        self.chat
            .show(app, &snapshot, &self.me.preferences, held, client.as_ref());
        self.chat_pages.show(
            app,
            self.chat.open.as_ref(),
            self.ticket.open.as_ref(),
            held,
            client.as_ref(),
            connected,
        );
        app.set_file_model(match self.file.open.clone() {
            Some(file::FileSource::Filed { ticket, id: document }) => {
                let shown = file::filed(held, &ticket, document);
                self.file.model(&shown, &self.me.preferences.reading)
            }
            Some(_) => {
                if let Some(shown) = self.file.fetched.clone() {
                    self.file.model(&shown, &self.me.preferences.reading)
                } else {
                    crate::FileViewerModel {
                        status: crate::LoadStatus::Loading,
                        ..Default::default()
                    }
                }
            }
            None => {
                self.file.clear();
                Default::default()
            }
        });
        self.shown = Some((snapshot, client));
        // Voice publication reads SCREENS, so run it after this mutable screen borrow ends.
        if interruption.is_some() || next.is_some() {
            let _ = app.as_weak().upgrade_in_event_loop(move |app| {
                if let Some(reason) = interruption {
                    interrupt_voice(&app, reason);
                }
                if next.is_some() {
                    refresh_voice(&app);
                }
            });
        }
    }

    /// Opens a picker on the Chat screen and shows its choices.
    pub(crate) fn set_picker_kind(&mut self, app: &MobileApp, kind: ChatPickerKind) {
        self.chat.picker_kind = kind;
        self.chat.picker_search.clear();
        self.reshow(app);
    }

    /// Filters the open picker's already-loaded choices.
    pub(crate) fn set_picker_search(&mut self, app: &MobileApp, search: &str) {
        self.chat.picker_search = search.to_lowercase();
        self.reshow(app);
    }

    /// Draws again after the open conversation's own state changed.
    pub(crate) fn reshow(&mut self, app: &MobileApp) {
        if let Some((snapshot, client)) = self.shown.clone() {
            self.show(app, snapshot, client);
        }
    }
}
