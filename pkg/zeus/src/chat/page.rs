use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::PathBuf,
    sync::Arc,
};

use aves::bus::BusRpcContext;
use corv::{
    DiscussConfigOption, DiscussError, DiscussSessionId, DiscussSessionInfo, DiscussSessionModes, ProviderRuntimeState,
};
use gpui::{
    AnyElement, App, AsyncWindowContext, Context, Div, Entity, EventEmitter, IntoElement, KeyDownEvent,
    ParentElement as _, Render, StyleRefinement, Subscription, Task, Window, div, prelude::*, px, relative,
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _,
    input::{InputEvent, InputState},
    select::{SearchableVec, SelectState},
};
use tokio::runtime::Handle;

use hades::ticket::{ProjectId, TicketId};
use hermes::{BridgeError, DiscussBridge, SessionIssue, SessionRevision, SessionSnapshot};

use crate::settings::store::ReadingScope;
use {
    crate::application::theme::ticket_heading,
    crate::chat::EmbeddedAction,
    crate::chat::composer::{Composer, VoiceAvailability},
    crate::chat::reading::AssistantReadingView,
    crate::chat::transcript::HistoryLoad,
    crate::chat::transcript::TranscriptControls,
    crate::chat::transcript::TranscriptPane,
    crate::chat::view_model::ContextUsage,
    crate::chat::view_model::SessionProblem,
    crate::chat::view_model::TranscriptProjection,
    crate::chat::view_model::TurnIdentity,
    crate::commands::CommandContext,
    crate::components::Button,
    crate::components::file_viewer::ViewerHost,
    crate::components::layout::info_bar,
    crate::components::layout::page_header,
    crate::labels::chat as labels,
    crate::project::flyover::ProjectFlyover,
    crate::settings::store::AssistantReadingSettings,
    crate::ticket::TicketFlyover,
    crate::utils::draw_timing::{RenderSections, timed},
    crate::workshop::WorkshopDestination,
};

mod agent_menu;
mod approve_moment;
mod debate_room;
mod debate_sidebar;
pub(super) mod header;
mod input_area;
mod lifecycle;
mod model_menu;
mod new_chat;
mod response_save;
mod session_details;
mod tabs;

use super::page_surface::{SessionSurface, session_title};
use crate::components::model_menu::OptionChoice;
use agent_menu::AgentMenu;
use model_menu::ModelMenu;

/// The supplemental rails that can be opened from the stage bar or a Chat command.
#[derive(Clone, Copy)]
pub(super) enum Rail {
    Plugins,
    Workbooks,
    Tasks,
    Reviews,
    Builds,
}

/// Reading width below which supplemental content moves out to the page's free space.
const SIDEBAR_OUTSIDE_BELOW: f32 = 0.6;
/// The detached sidebar stops this far from the page's right edge.
const SIDEBAR_EDGE: f32 = 8.0;

enum ProviderLoad {
    Loading,
    Failed(Arc<DiscussError>),
    Ready(Vec<ProviderRuntimeState>),
}

enum SessionListLoad {
    Loading,
    Failed(Arc<DiscussError>),
    Ready(Vec<DiscussSessionInfo>),
}

pub(super) struct ComposerEntry {
    pub(super) view: Entity<Composer>,
    pub(super) _events: Subscription,
}

#[derive(Default)]
pub(super) struct ConfigOptionsLoad {
    loading: bool,
    pub(super) options: Option<Vec<DiscussConfigOption>>,
    error: Option<Arc<DiscussError>>,
}

/// One provider-advertised option bound to its retained Kit select.
pub(super) struct OptionSelect {
    pub(super) option_id: String,
    pub(super) name: String,
    pub(super) category: String,
    pub(super) current: String,
    pub(super) current_label: String,
    pub(super) choice_count: usize,
    pub(super) state: Entity<SelectState<SearchableVec<OptionChoice>>>,
    pub(super) _events: Subscription,
}

pub(super) struct RetainedOptions {
    pub(super) connection_generation: Option<u64>,
    pub(super) options: ConfigOptionsLoad,
    pub(super) agent_config_option_id: Option<String>,
    pub(super) option_selects: Vec<OptionSelect>,
    pub(super) options_generation: u64,
    pub(super) options_session_id: Option<DiscussSessionId>,
    pub(super) pending_session_agent: Option<(DiscussSessionId, Option<String>)>,
    pub(super) session_agent_settings_ready: bool,
    pub(super) action_error: Option<Arc<BridgeError>>,
    pub(super) provider_save_failed: bool,
}

/// Retained chat surface and provider-direct session launcher.
pub(crate) struct ChatPage {
    pub(super) allowance: super::page_allowance::AllowanceState,
    pub(super) bridge: DiscussBridge,
    pub(super) runtime: Handle,
    pub(super) bus: BusRpcContext,
    providers: ProviderLoad,
    providers_generation: u64,
    provider_action_generation: u64,
    observed_provider_names: HashSet<String>,
    observed_ready_generations: HashMap<DiscussSessionId, u64>,
    /// Last projected revision per session, so a chunk re-syncs only the session it changed.
    session_revisions: HashMap<DiscussSessionId, SessionRevision>,
    /// Each session's flags as of the last bridge change, so rendering never copies the bridge.
    pub(super) session_facts: HashMap<DiscussSessionId, SessionFacts>,
    /// The bridge's provider runtime states and app-wide issue as of the last bridge change.
    runtime_providers: Vec<ProviderRuntimeState>,
    pub(super) bridge_issue: Option<SessionIssue>,
    pub(super) active_transcript_sessions: HashSet<DiscussSessionId>,
    sessions: SessionListLoad,
    tabs: tabs::TabState,
    /// Chats of archived tickets, left out of the conversations list.
    archived_sessions: HashSet<DiscussSessionId>,
    data_dir: PathBuf,
    builtin_sessions: Option<HashSet<DiscussSessionId>>,
    /// The user's own team leaders, offered in work-owned conversations' agent menu.
    team_leaders: Vec<OptionChoice>,
    /// An agent-owned conversation is moving to another provider.
    switching_provider: bool,
    session_menu_open: bool,
    session_search: Option<Entity<InputState>>,
    session_search_subscription: Option<Subscription>,
    pub(super) session_id: Option<DiscussSessionId>,
    requested_session: Option<DiscussSessionId>,
    requested_session_missing: bool,
    pub(super) embedded_session: Option<DiscussSessionId>,
    /// A name that always replaces the session's own, e.g. for the onboarding chat.
    embedded_read_only: bool,
    hosted_info_bar: bool,
    /// The host page's own actions in an embedded chat's info bar.
    embedded_actions: Vec<EmbeddedAction>,
    composer_window: Option<AsyncWindowContext>,
    pub(super) histories: HashMap<DiscussSessionId, HistoryLoad>,
    /// Where each chat's saved history continues before what is shown; absent once its start is shown.
    earlier_history: HashMap<DiscussSessionId, corv::DiscussTranscriptCursor>,
    pub(super) transcripts: HashMap<DiscussSessionId, TranscriptProjection>,
    pub(super) requested_ticket_links: HashSet<TicketId>,
    pub(super) transcript_controls: HashMap<DiscussSessionId, TranscriptControls>,
    /// Per-session transcript scroll position, kept so the view can follow new messages.
    /// Cached transcript views; redrawn when this page notifies, not when the composer does.
    transcript_panes: HashMap<DiscussSessionId, Entity<TranscriptPane>>,
    pub(super) reconnect_errors: HashMap<DiscussSessionId, Arc<BridgeError>>,
    created_sessions: HashSet<DiscussSessionId>,
    pending_new_defaults: HashMap<DiscussSessionId, lifecycle::PendingNewDefaults>,
    pub(super) pending_session_agent: Option<(DiscussSessionId, Option<String>)>,
    pub(super) session_agent_settings_ready: bool,
    pub(super) restored_session_agents: HashMap<DiscussSessionId, u64>,
    /// Sessions a harness is driving after Continue in; their input stays read-only until taken back.
    harness_driven: HashSet<DiscussSessionId>,
    take_back_failed: bool,
    /// The model menu drawn in every composer's footer, mirroring the bound session.
    pub(super) model_menu: Entity<ModelMenu>,
    pub(super) agent_menu: Entity<AgentMenu>,
    pub(super) agent_config_option_id: Option<String>,
    pub(super) composers: HashMap<DiscussSessionId, ComposerEntry>,
    pub(super) speaking: super::page_transcript_actions::SpeakingState,
    pub(super) speech_error: Option<&'static str>,
    selecting_provider: bool,
    session_before_new_session: Option<DiscussSessionId>,
    launch_error: Option<Arc<BridgeError>>,
    pub(super) provider_save_failed: bool,
    launching: bool,
    pub(super) rename_input: Option<Entity<InputState>>,
    pub(super) rename_input_session: Option<DiscussSessionId>,
    pub(super) rename_subscription: Option<Subscription>,
    pub(super) rename_draft: String,
    rename_open: bool,
    conversation_menu_open: bool,
    /// Line sent once if the bound session's saved history loads empty.
    opening_line: Option<&'static str>,
    /// Project and ticket of each saved session that is a ticket stage's session.
    pub(super) session_links: HashMap<DiscussSessionId, header::SessionLink>,
    /// Project ID and name of each Sonya project chat.
    pub(super) project_links: HashMap<DiscussSessionId, (ProjectId, String)>,
    /// Each provider's image folder, from Yach's chat-provider settings.
    pub(super) image_dirs: BTreeMap<String, PathBuf>,
    pub(super) option_selects: Vec<OptionSelect>,
    pub(super) mode_cache: HashMap<DiscussSessionId, (u64, Option<DiscussSessionModes>)>,
    mode_loading: HashMap<DiscussSessionId, u64>,
    pub(super) mode_select: Option<(DiscussSessionId, OptionSelect)>,
    rename_in_flight: bool,
    pub(super) action_error: Option<Arc<BridgeError>>,
    workspace_open_error: Option<String>,
    histories_generation: u64,
    pub(super) history_requests: HashMap<DiscussSessionId, u64>,
    sessions_generation: u64,
    pub(super) options_generation: u64,
    options_sequence: u64,
    pub(super) options_connection_generation: Option<u64>,
    pub(super) options_session_id: Option<DiscussSessionId>,
    pub(super) options: ConfigOptionsLoad,
    pub(super) retained_options: HashMap<DiscussSessionId, RetainedOptions>,
    pub(super) surface: SessionSurface,
    pub(super) plugin_rail: super::plugin_rail::PluginRail,
    pub(super) workshop_domains: Option<crate::application::shell::services::DomainServices>,
    response_save: Option<response_save::PendingResponseSave>,
    pub(super) response_form: Option<(TurnIdentity, Entity<response_save::ResponseSaveForm>)>,
    response_form_events: Option<Subscription>,
    _bridge_watch: Task<()>,
    _project_store: Option<Subscription>,
    /// Follows the project store's tickets, which name each phase's session and drive the phase overview.
    _tickets_unit: Option<Subscription>,
    /// Follows the store's chat sessions.
    _sessions_unit: Option<Subscription>,
    /// Follows the store's Discuss catalog, which supplies the agent picker's team leaders.
    _catalog_unit: Option<Subscription>,
    _running_builds_unit: Option<Subscription>,
    _acp_registry: Task<()>,
    /// The project details docked in the sidebar, opened from the about bar.
    pub(super) project_panel: Option<Entity<ProjectFlyover>>,
    pub(super) _project_panel_events: Option<Subscription>,
    /// The ticket docked in the sidebar, opened from the about bar.
    pub(super) ticket_panel: Option<Entity<TicketFlyover>>,
    /// Whether the last render showed the supplemental sidebar, which Escape closes.
    pub(super) sidebar_shown: bool,
    /// Whether the sidebar's panels fill the chat area in place of the conversation.
    pub(super) panel_full: bool,
    /// The track flow whose Tasks | Reviews menu is open, by entry index.
    pub(super) track_menu: Option<usize>,
    /// A workbook file, ticket document or linked file open in the viewer on the right.
    pub(super) viewer: ViewerHost,
    pub(super) _ticket_panel_events: Option<Subscription>,
    /// The ticket whose current stage the about bar is approving.
    pub(super) approving: Option<TicketId>,
    /// Why the about bar's last Approve for this ticket did not go through.
    pub(super) approve_error: Option<(TicketId, &'static str)>,
    /// The band's moment after a successful Approve.
    approve_moment: Option<approve_moment::ApproveMoment>,
}

/// Whether the shown session's connection to its provider is up.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SessionConnection {
    Ready,
    Starting,
    Lost,
}

/// The about bar's session links: the link-back icons, then the named detail buttons.
pub(super) struct SessionLinks {
    pub(super) back: [AnyElement; 2],
    pub(super) details: Vec<AnyElement>,
}

/// The shown conversation as the application status bar reports it.
#[derive(Clone, PartialEq)]
pub(crate) struct ShownSession {
    pub(crate) harness: String,
    pub(crate) id: DiscussSessionId,
    pub(crate) connection: SessionConnection,
    /// The connection's state in words, for the status bar's tooltip.
    pub(crate) phase: &'static str,
}

#[derive(Clone)]
pub(crate) enum ChatPageEvent {
    OpenPluginLayers {
        session: DiscussSessionId,
        outcome: hermes::plugins::CaptureOutcome,
    },
    /// Navigate to the dashboard workspace.
    OpenDashboard,
    /// Navigate to the associated project workspace.
    OpenProject(ProjectId),
    /// Run a registered command a docked project panel asked for.
    ExecuteCommand(&'static str, CommandContext),
    /// Open the project page on its Manage tab.
    /// Open the project page with its New ticket dialog.
    NewTicket(ProjectId),
    OpenDiscussSettings,
    /// Return a harness-driven session to Yach.
    TakeBack(DiscussSessionId),
    /// Open the ticket a saved session belongs to.
    OpenTicket(Box<hades::ticket::Ticket>),
    /// Open a Workshop room, such as Phases where a phase chooses its workbook.
    OpenWorkshop(WorkshopDestination),
    /// Open a ticket's interactive conversation in the Chat workspace.
    OpenSession(DiscussSessionId),
}

impl EventEmitter<ChatPageEvent> for ChatPage {}

impl ChatPage {
    fn providers_for_render(&self) -> Vec<ProviderRuntimeState> {
        let ProviderLoad::Ready(providers) = &self.providers else {
            return Vec::new();
        };
        providers
            .iter()
            .map(|configured| {
                self.runtime_providers
                    .iter()
                    .find(|runtime| runtime.provider_name == configured.provider_name)
                    .cloned()
                    .unwrap_or_else(|| configured.clone())
            })
            .collect()
    }

    /// The session shown, or the one still loading after a request to open it.
    pub(crate) fn current_session(&self) -> Option<DiscussSessionId> {
        if self.tabs.selected_debate.is_some() {
            None
        } else {
            self.session_id.or(self.requested_session)
        }
    }

    /// Focuses the selected input only when it is part of the displayed session.
    pub(crate) fn focus_selected_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.selected_debate.is_some()
            || self.surface.fullscreen.is_some()
            || self.selecting_provider
            || self.requested_session.is_some()
            || self.requested_session_missing
        {
            return;
        }
        let Some(id) = self.session_id else { return };
        if self.read_only(id) || !self.session_attached(id) {
            return;
        }
        // A tab not shown since launch has no input yet; make it now so it can take focus.
        let composer = self.ensure_composer(id, window, cx);
        composer.update(cx, |composer, cx| composer.focus_input(window, cx));
    }

    pub(in crate::chat) fn toggle_voice_recording(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.selected_debate.is_some()
            || self.selecting_provider
            || self.requested_session.is_some()
            || self.requested_session_missing
            || self.surface.fullscreen.is_some()
            || self.panel_full
        {
            return;
        }
        let Some(id) = self.session_id else { return };
        if self.read_only(id) || self.is_disconnected(id) || !self.session_attached(id) {
            return;
        }
        if let Some(entry) = self.composers.get(&id) {
            entry
                .view
                .update(cx, |composer, cx| composer.toggle_voice(window, cx));
        }
    }

    fn session_attached(&self, id: DiscussSessionId) -> bool {
        self.created_sessions.contains(&id)
            || self
                .session_facts
                .get(&id)
                .is_some_and(|session| !session.is_inspector)
    }

    pub(crate) fn workspace_open_generation(&self) -> u64 {
        self.provider_action_generation
    }

    pub(crate) fn set_workspace_open_error(&mut self, error: Option<String>, cx: &mut Context<Self>) {
        self.workspace_open_error = error;
        cx.notify();
    }

    /// The shown conversation's harness, ID and connection, for the application status bar.
    pub(crate) fn shown_session(&self) -> Option<ShownSession> {
        if self.tabs.selected_debate.is_some() {
            return None;
        }
        let id = self.session_id.filter(|_| {
            !self.selecting_provider && self.requested_session.is_none() && !self.requested_session_missing
        })?;
        let harness = self.session_info(id)?.agent_name.clone();
        let snapshot = self
            .bridge
            .read_session(id, SessionSnapshot::without_events)
            .ok()
            .flatten();
        let (connection, phase) = match &snapshot {
            None => (SessionConnection::Starting, labels::STATUS_CONNECTING),
            Some(session) if session.connection_failed() => {
                (SessionConnection::Lost, labels::session_phase(session.phase))
            }
            Some(session) if session.is_ready() => (SessionConnection::Ready, labels::session_phase(session.phase)),
            Some(session) => (SessionConnection::Starting, labels::session_phase(session.phase)),
        };
        Some(ShownSession {
            harness,
            id,
            connection,
            phase,
        })
    }

    fn bridge_changed(&mut self, cx: &mut Context<Self>) {
        // Read the flags in place; only a session whose revision changed is copied, to project its events.
        let Ok((sessions, runtime_providers, issue)) = self.bridge.read_snapshot(|snapshot| {
            (
                snapshot
                    .sessions
                    .iter()
                    .map(|session| SessionFacts::of(session))
                    .collect::<Vec<_>>(),
                snapshot
                    .providers
                    .iter()
                    .map(|provider| (*provider).clone())
                    .collect::<Vec<_>>(),
                snapshot.issue.cloned(),
            )
        }) else {
            return;
        };
        let mut changed = self.bridge_issue != issue || self.runtime_providers != runtime_providers;
        self.bridge_issue = issue;
        self.runtime_providers = runtime_providers;
        for session in sessions
            .iter()
            .filter(|session| !session.is_inspector && session.ready_broadcast)
        {
            if self.observed_ready_generations.get(&session.id) != Some(&session.connection_generation) {
                self.observed_ready_generations
                    .insert(session.id, session.connection_generation);
                self.load_sessions(cx);
            }
        }
        let runtime_provider_names: HashSet<_> = self
            .runtime_providers
            .iter()
            .map(|provider| provider.provider_name.clone())
            .collect();
        let provider_names_changed = self.observed_provider_names != runtime_provider_names;
        changed |= provider_names_changed;
        self.observed_provider_names = runtime_provider_names.clone();
        // The bridge holds the installed providers; a change to them, or their first listing, is taken here.
        if (provider_names_changed || !matches!(self.providers, ProviderLoad::Ready(_))) && !self.selecting_provider {
            self.load_providers(cx);
        }
        if let Some(id) = self.session_id {
            let needs_restore = self.pending_session_agent.is_none()
                && !self.pending_new_defaults.contains_key(&id)
                && self
                    .restored_session_agents
                    .get(&id)
                    .copied()
                    .or(self.options_connection_generation)
                    .is_some_and(|generation| {
                        sessions
                            .iter()
                            .any(|session| session.id == id && session.connection_generation != generation)
                    });
            if needs_restore {
                self.retry_restore(id, cx);
            }
            self.load_options_if_ready(id, cx);
        }
        let deferred: Vec<_> = sessions
            .iter()
            .filter(|session| !session.is_inspector && session.usable)
            .filter_map(|session| {
                let id = session.id;
                let state = self.retained_options.get(&id)?;
                let previous = self
                    .restored_session_agents
                    .get(&id)
                    .copied()
                    .or(state.connection_generation);
                let generation_current = self.history_requests.contains_key(&id)
                    || previous.is_none_or(|generation| generation == session.connection_generation);
                (generation_current
                    && state.options_session_id == Some(id)
                    && !state.options.loading
                    && state.options.options.is_none()
                    && state.options.error.is_none()
                    && state.action_error.is_none()
                    && (state.pending_session_agent.is_none() || state.session_agent_settings_ready))
                    .then_some(id)
            })
            .collect();
        for id in deferred {
            self.with_session_state(id, cx, |page, cx| page.load_options_if_ready(id, cx));
        }
        let live: HashSet<_> = sessions.iter().map(|session| session.id).collect();
        let before = self.session_revisions.len();
        self.session_revisions.retain(|id, _| live.contains(id));
        self.session_facts = sessions
            .iter()
            .map(|session| (session.id, session.clone()))
            .collect();
        changed |= self.session_revisions.len() != before;
        for session in sessions.iter().filter(|session| !session.is_inspector) {
            let id = session.id;
            if session.usable && session.ready_broadcast {
                changed |= self.reconnect_errors.remove(&id).is_some();
            }
            let previous = self.session_revisions.get(&id);
            if previous == Some(&session.revision) {
                continue;
            }
            // A streamed chunk moves only the event history; the page redraws only for what it shows of that.
            let streamed = previous.is_some_and(|previous| previous.same_outside_events(&session.revision))
                && !self.page_draws_transcript(id, cx);
            self.session_revisions.insert(id, session.revision.clone());
            let header = self.transcript_header_facts(id);
            self.sync_transcript(id);
            if streamed && header == self.transcript_header_facts(id) {
                self.refresh_transcript(id, cx);
            } else {
                changed = true;
            }
            let commands = self.advertised_commands(id);
            if let Some(composer) = self.composers.get(&id) {
                composer
                    .view
                    .update(cx, |composer, cx| composer.update_advertised_commands(id, commands, cx));
            }
        }
        if changed {
            cx.notify();
        }
    }

    /// Whether the page's own panels show transcript content: a selected tool's details or a subagent's launcher.
    fn page_draws_transcript(&self, id: DiscussSessionId, cx: &App) -> bool {
        self.transcript_controls
            .get(&id)
            .is_some_and(|controls| controls.selected_tool().is_some())
            || self
                .composers
                .get(&id)
                .is_some_and(|entry| entry.view.read(cx).inspector_view().is_some())
    }

    /// What the info bar reads from the transcript: context use, the provider's mode and the counted problems.
    fn transcript_header_facts(&self, id: DiscussSessionId) -> Option<TranscriptHeaderFacts> {
        let transcript = self.transcripts.get(&id)?;
        Some((
            transcript.context_usage(),
            transcript.current_mode().map(str::to_owned),
            transcript.problems().to_vec(),
        ))
    }

    /// Hands the shown transcript its new inputs without redrawing the page around it.
    fn refresh_transcript(&self, id: DiscussSessionId, cx: &mut Context<Self>) {
        if !self.transcript_is_displayed(id) {
            return;
        }
        if let Some(pane) = self.transcript_panes.get(&id) {
            let inputs = self.transcript_inputs(id, cx);
            pane.update(cx, |pane, cx| pane.refresh(inputs, cx));
        }
    }

    pub(super) fn session_info(&self, id: DiscussSessionId) -> Option<&DiscussSessionInfo> {
        let SessionListLoad::Ready(sessions) = &self.sessions else {
            return None;
        };
        sessions
            .iter()
            .find(|session| session.discuss_session_id == id)
    }

    /// The conversation and, when it is narrower than the sidebar threshold, the sidebar the page places beside it.
    fn render_session(
        &mut self,
        id: DiscussSessionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (AnyElement, Option<AnyElement>) {
        // Catch up an already-live session after this frame, not inside its paint path.
        let unseen = self
            .bridge
            .session_revision(id)
            .ok()
            .flatten()
            .is_some_and(|revision| self.session_revisions.get(&id) != Some(&revision));
        if unseen {
            let page = cx.weak_entity();
            cx.defer(move |cx| {
                let _ = page.update(cx, |page, cx| {
                    let unseen = page
                        .bridge
                        .session_revision(id)
                        .ok()
                        .flatten()
                        .is_some_and(|revision| page.session_revisions.get(&id) != Some(&revision));
                    if unseen {
                        page.bridge_changed(cx);
                    }
                });
            });
        }
        self.prepare_response_form(window, cx);
        let read_only = self.read_only(id);
        let requests = (!read_only).then(|| self.surface.render_requests(id, window, cx));
        let pane = self
            .transcript_panes
            .entry(id)
            .or_insert_with(|| {
                let page = cx.entity();
                cx.new(|cx| TranscriptPane::new(page, id, cx))
            })
            .clone();
        let history = pane.cached(StyleRefinement::default().flex_1().min_w_0().h_full());
        let disconnected = self.is_disconnected(id);
        let services = crate::chat::voice_service::VoiceServices::global(cx);
        let availability = || {
            voice_availability(
                self.bridge
                    .read_session(id, |session| session.direct_audio_available())
                    .ok()
                    .flatten(),
                !disconnected,
                services
                    .capture
                    .as_ref()
                    .is_some_and(|service| service.available()),
                services
                    .dictation
                    .as_ref()
                    .is_some_and(|service| service.available()),
            )
        };
        let voice = availability();
        if let Some(composer) = self.composers.get(&id) {
            composer.view.update(cx, |composer, cx| {
                composer.set_connection_available(!disconnected, cx);
                composer.set_voice_availability(voice, cx);
            });
        }
        let has_provider_session = self.session_info(id).is_some_and(|session| {
            session
                .acp_session_id
                .as_deref()
                .is_some_and(|id| !id.is_empty())
        });
        // The message input renders only once this window is attached to the session's worker.
        let attached = self.session_attached(id);
        let voice = availability();
        let composer_view = attached.then(|| {
            let composer = self.ensure_composer(id, window, cx);
            composer.update(cx, |composer, cx| {
                composer.set_read_only(read_only, cx);
                composer.set_connection_available(!disconnected, cx);
                composer.set_voice_availability(voice, cx);
            });
            composer
        });
        let mut body = div()
            .flex()
            .flex_row()
            .gap_3()
            .flex_1()
            .min_h_0()
            .child(timed("transcript", history));
        let sidebar = self.render_supplemental_sidebar(id, composer_view.as_ref(), window, cx);
        self.sidebar_shown = !sidebar.is_empty();
        // Full screen: the panels take the whole chat area, conversation and composer set aside until it closes.
        self.panel_full &= self.sidebar_shown;
        if self.panel_full {
            let full = div()
                .flex()
                .flex_col()
                .gap_3()
                .flex_1()
                .min_h_0()
                .w_full()
                .children(sidebar);
            return (full.into_any_element(), None);
        }
        // A wide conversation keeps the sidebar beside its transcript; a narrow one hands it to the page.
        let outside = self.sidebar_outside();
        let mut detached = None;
        if !sidebar.is_empty() {
            let column = div()
                .flex()
                .flex_col()
                .gap_3()
                .h_full()
                .min_h_0()
                .children(sidebar);
            if outside {
                detached = Some(timed("sidebar", column.size_full()));
            } else {
                body = body.child(timed("sidebar", column.flex_shrink_0().w(gpui::rems(20.0))));
            }
        }
        let mut content = div().flex().flex_col().gap_3().flex_1().min_h_0().w_full();
        // A read-only embedded session (onboarding) shows its title only with launch limitations
        // (chat/AGENTS.md); an interactive one wears Chat's info bar instead.
        if self.embedded_session.is_some() && read_only {
            let limitation_icon = self.render_launch_limitations(id, cx);
            if limitation_icon.is_some() {
                let title = self
                    .session_info(id)
                    .map(session_title)
                    .unwrap_or(labels::TITLE)
                    .to_owned();
                content = content.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(ticket_heading(title))
                        .children(limitation_icon),
                );
            }
        }
        // Questions and permission requests dock between the transcript and the message input.
        content = content
            .child(body)
            .children(requests.map(|requests| timed("requests", requests)));
        content = content.child(timed(
            "input area",
            self.render_input_area(id, composer_view, attached, has_provider_session, cx),
        ));
        (content.into_any_element(), detached)
    }
}

fn voice_availability(
    direct_capability: Option<bool>,
    connection: bool,
    capture: bool,
    dictation: bool,
) -> VoiceAvailability {
    VoiceAvailability {
        direct: direct_capability.unwrap_or(false) && connection && capture,
        dictation,
    }
}

type TranscriptHeaderFacts = (Option<ContextUsage>, Option<String>, Vec<SessionProblem>);

/// The flags of one bridge session that rendering reads, kept without its events.
#[derive(Clone)]
pub(super) struct SessionFacts {
    id: DiscussSessionId,
    is_inspector: bool,
    ready_broadcast: bool,
    connection_generation: u64,
    /// Ready and not failed.
    usable: bool,
    pub(super) connection_failed: bool,
    pub(super) warning: Option<SessionIssue>,
    pub(super) command_error: Option<String>,
    revision: SessionRevision,
    pub(super) has_pending: bool,
    pub(super) turn_active: bool,
    pub(super) live_subagents: usize,
    pub(super) mcp_status: Option<corv::DiscussMcpStatus>,
}

impl SessionFacts {
    fn of(session: &SessionSnapshot) -> Self {
        Self {
            id: session.id,
            is_inspector: session.is_inspector,
            ready_broadcast: session.ready_broadcast,
            connection_generation: session.connection_generation,
            usable: session.is_ready() && !session.connection_failed(),
            connection_failed: session.connection_failed(),
            warning: session.warning.clone(),
            command_error: session.command_error.clone(),
            revision: session.revision(),
            has_pending: !session.pending.is_empty(),
            turn_active: session.turn_active,
            live_subagents: session.live_subagents(),
            mcp_status: session.mcp_status,
        }
    }
}

impl Render for ChatPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sidebar_shown = false;
        let mut sections = RenderSections::start("ChatPage");
        if let Some(fullscreen) = self.surface.fullscreen_for_render(window, cx) {
            return div()
                .size_full()
                .track_focus(&self.surface.page_focus)
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                    if event.keystroke.key == "escape" {
                        this.surface.close_fullscreen(cx);
                        cx.stop_propagation();
                    }
                }))
                .child(fullscreen);
        }
        let dismiss_sidebar = cx.listener(|this, event: &KeyDownEvent, _, cx| {
            if event.keystroke.key == "escape" && !event.keystroke.modifiers.modified() && this.close_sidebar(cx) {
                cx.stop_propagation();
            }
        });
        if let Some(id) = self.embedded_session {
            let mut view = div().size_full().min_h_0().flex().flex_col();
            let mut sidebar = None;
            let mut bar = None;
            if self.session_id == Some(id) {
                // A focused chat (Manage) wears Chat's own info bar across the page.
                if !self.hosted_info_bar {
                    bar = Some(timed("info bar", info_bar(self.render_info_bar(id, window, cx), cx)));
                    sections.mark("info bar");
                }
                let (session, detached) = self.render_session(id, window, cx);
                sections.mark("session");
                view = view.child(session);
                sidebar = detached;
            } else {
                view = match &self.sessions {
                    SessionListLoad::Loading => view.child(labels::SESSIONS_LOADING),
                    SessionListLoad::Failed(error) => view
                        .child(labels::SESSION_LIST_FAILED)
                        .child(error.to_string()),
                    SessionListLoad::Ready(_) => view.child(labels::HISTORY_ONLY_SESSION),
                };
                if let Some(error) = &self.action_error {
                    view = view
                        .child(labels::SESSION_ACTION_FAILED)
                        .child(error.to_string());
                }
            }
            if let Some(error) = self.speech_error {
                view = view.child(error);
            }
            let column = self.reading_column(view.pb(px(crate::components::layout::PAGE_PADDING)), sidebar);
            let page = div()
                .size_full()
                .min_h_0()
                .flex()
                .flex_col()
                .children(bar)
                .child(div().flex_1().min_h_0().child(column));
            return self
                .with_file_viewer(page, window, cx)
                .track_focus(&self.surface.page_focus)
                .on_key_down(dismiss_sidebar);
        }
        let providers_for_render = self.providers_for_render();
        let shown_session = self.session_id.filter(|_| {
            self.tabs.selected_debate.is_none()
                && !self.selecting_provider
                && self.requested_session.is_none()
                && !self.requested_session_missing
        });
        let title = shown_session
            .and_then(|id| self.session_info(id))
            .map_or(labels::TITLE, session_title)
            .to_owned();
        let title_element = self.render_title(shown_session, title, window, cx);
        sections.mark("title");
        // With no chat open the Resume column lists the saved sessions, so there is no about bar.
        let info_bar = if let Some(room_id) = self.tabs.selected_debate {
            let bar = self.render_debate_view_bar(room_id, window, cx);
            Some(timed("info bar", info_bar(bar, cx)))
        } else {
            shown_session.map(|id| timed("info bar", info_bar(self.render_info_bar(id, window, cx), cx)))
        };
        sections.mark("info bar");
        let reading = shown_session.map(|_| self.render_reading_toggle(cx));
        // The tab bar: the conversation tabs (right-click or the session menu renames in place), then reading.
        let renaming = self.rename_open && shown_session.is_some();
        let tabs = (!renaming).then(|| timed("tabs", self.render_tabs(cx)));
        sections.mark("tabs");
        let title_element = renaming.then_some(title_element);
        let theme = cx.theme();
        let header = div()
            .w_full()
            .h_full()
            .min_w_0()
            .flex()
            .items_center()
            .gap_3()
            .children(title_element)
            .child(div().flex_1().h_full().min_w_0().children(tabs))
            .children(reading);
        let (background, foreground) = (theme.background, theme.foreground);
        let mut page = div()
            .size_full()
            .track_focus(&self.surface.page_focus)
            .on_key_down(dismiss_sidebar)
            .flex()
            .flex_col()
            .gap_4()
            .bg(background)
            .text_color(foreground);
        let header = div()
            .flex_none()
            .flex()
            .flex_col()
            .mb(px(12.0))
            .child(page_header(header, cx))
            .children(info_bar);
        let mut sidebar = None;
        let mut expanded_panel = false;
        for provider in &providers_for_render {
            if let Some(failure) = &provider.last_failure {
                page = page.child(labels::provider_runtime_failure(
                    &provider.provider_name,
                    &failure.message,
                ));
            }
        }
        if let Some(error) = &self.action_error {
            page = page
                .child(labels::SESSION_ACTION_FAILED)
                .child(error.to_string());
        }
        if let Some(error) = &self.workspace_open_error {
            page = page
                .child(labels::SESSION_ACTION_FAILED)
                .child(error.clone());
        }
        if let Some(error) = self.speech_error {
            page = page.child(error);
        }
        if self.provider_save_failed {
            page = page.child(crate::labels::just_do_it::PROVIDER_SAVE_FAILED);
        }

        if let Some(room_id) = self.tabs.selected_debate {
            page = page.child(self.render_debate_room(room_id, window, cx));
        } else if self.requested_session_missing {
            page = page.child(crate::labels::tickets_ui::SESSION_NOT_FOUND);
        } else if self.requested_session.is_some() {
            page = page.child(labels::SESSIONS_LOADING);
        } else if let Some(id) = self.session_id.filter(|_| !self.selecting_provider) {
            if let Some(band) = self.moment_band(id, window, cx) {
                page = page.child(band);
            } else {
                let (session, detached) = self.render_session(id, window, cx);
                sections.mark("session");
                page = page.child(session);
                sidebar = detached;
                expanded_panel = self.panel_full;
            }
        } else {
            page = match &self.providers {
                ProviderLoad::Loading => page.child(labels::PROVIDERS_LOADING),
                ProviderLoad::Failed(error) => page.child(error.to_string()).child(
                    Button::new("chat-providers-retry")
                        .label(labels::RETRY_PROVIDERS)
                        .on_click(cx.listener(|this, _, _, cx| this.load_providers(cx))),
                ),
                ProviderLoad::Ready(_) if providers_for_render.is_empty() => page
                    .child(labels::PROVIDER_REQUIRED)
                    .child(
                        Button::new("chat-start-session-refresh")
                            .label(labels::NEW_SESSION)
                            .disabled(self.launching)
                            .on_click(cx.listener(|this, _, window, cx| this.start_new_session_action(window, cx))),
                    )
                    .child(
                        Button::new("chat-open-discuss-settings")
                            .label(labels::SETTINGS_DISCUSS)
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(ChatPageEvent::OpenDiscussSettings))),
                    ),
                ProviderLoad::Ready(_) if providers_for_render.len() == 1 => page.child(
                    Button::new("chat-start-session")
                        .label(labels::NEW_SESSION)
                        .disabled(self.launching)
                        .on_click(cx.listener(|this, _, window, cx| this.start_new_session_action(window, cx))),
                ),
                ProviderLoad::Ready(_) => {
                    let start = self.render_provider_choices(&providers_for_render, cx);
                    let resume = self.render_resume_column(cx);
                    page.child(
                        div()
                            .flex()
                            .items_start()
                            .gap(px(48.0))
                            .child(div().flex_1().min_w_0().child(start))
                            .child(resume),
                    )
                }
            };
        }
        if self.selecting_provider && self.session_before_new_session.is_some() {
            page = page.child(
                Button::new("chat-return-to-session")
                    .label(labels::RETURN_TO_CHAT)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.return_to_chat(cx);
                    })),
            );
        }
        if self.launching {
            page = page.child(labels::SESSION_STARTING);
        }
        if let Some(error) = &self.launch_error {
            page = page.child(error.to_string());
        }
        let page = page.pb(px(crate::components::layout::PAGE_PADDING));
        let content = if expanded_panel {
            page.px(px(crate::components::layout::PAGE_PADDING))
        } else {
            self.reading_column(page, sidebar)
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(background)
            .child(header)
            .child(self.with_file_viewer(div().flex_1().min_h_0().child(content), window, cx))
    }
}

impl ChatPage {
    /// The reading width setting narrows the whole chat, header and composer included, centred in the workspace.
    fn reading_column(&self, page: Div, sidebar: Option<AnyElement>) -> Div {
        let width = self.surface.assistant_reading.content_width;
        // The detached sidebar fills the space right of the centred conversation, up to the page's 8px edge.
        let sidebar = sidebar.map(|sidebar| {
            div()
                .absolute()
                .top_0()
                .bottom(px(crate::components::layout::PAGE_PADDING))
                .left(relative((1.0 + width) / 2.0))
                .right(px(SIDEBAR_EDGE))
                .pl_3()
                .child(sidebar)
        });
        div()
            .relative()
            .size_full()
            .flex()
            .justify_center()
            .child(page.max_w(relative(width)))
            .children(sidebar)
    }

    /// Below this reading width the sidebar leaves the conversation column for the page's free space.
    fn sidebar_outside(&self) -> bool {
        self.surface.assistant_reading.content_width < SIDEBAR_OUTSIDE_BELOW
    }
}

#[cfg(test)]
fn dismiss_local_after_provider_ack<T, E>(
    provider_removal: &Result<T, E>,
    dismiss: impl FnOnce() -> Result<(), BridgeError>,
) -> Option<Result<(), BridgeError>> {
    provider_removal.as_ref().ok().map(|_| dismiss())
}

#[cfg(test)]
mod tests {
    use super::{dismiss_local_after_provider_ack, voice_availability};
    use hermes::BridgeError;

    #[test]
    fn voice_availability_requires_current_capability_connection_and_capture() {
        let check = |capability, connection, capture| voice_availability(capability, connection, capture, true);
        // Hermes owns the resync, record and worker checks represented by this capability.
        for capability in [None, Some(false)] {
            assert!(!check(capability, true, true).direct);
        }
        assert!(!check(Some(true), false, true).direct);
        assert!(!check(Some(true), true, false).direct);
        let available = check(Some(true), true, true);
        assert!(available.direct);
        assert!(available.dictation);
        assert!(!voice_availability(Some(true), true, true, false).dictation);
    }

    #[test]
    fn provider_removal_failure_does_not_dismiss_local_bridge_state() {
        let provider_removal: Result<(), ()> = Err(());
        let mut dismiss_called = false;

        let result = dismiss_local_after_provider_ack(&provider_removal, || {
            dismiss_called = true;
            Ok(())
        });

        assert!(result.is_none());
        assert!(!dismiss_called);
    }

    #[test]
    fn local_dismiss_failure_is_preserved_after_provider_ack() {
        let provider_removal: Result<(), ()> = Ok(());

        let result = dismiss_local_after_provider_ack(&provider_removal, || Err(BridgeError::StateUnavailable));

        assert!(matches!(result, Some(Err(BridgeError::StateUnavailable))));
    }
}
