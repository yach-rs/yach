use std::{collections::HashMap, rc::Rc, sync::Arc};

use gpui::{
    AnyView, App, AppContext as _, Context, Entity, FocusHandle, Global, Subscription, Task, WeakEntity,
    WeakFocusHandle, Window,
};

use super::super::overlays::{
    coordinator::Overlay,
    manager::{HostEvent, OverlayManager},
};
use super::super::theme::init as theme_init;
use super::last_view::UserInterfaceStatePersistence;
use super::services::{LiveSettingsSurfaceFactory, UserInterfaceInputs, UserInterfaceRuntime, UserInterfaceSurfaces};
use super::status_bar::StatusBar;
use super::workspace::Workspace;
use crate::chat::{ChatPage, ChatPageEvent, EmbeddedChatInputs};
use crate::commands::keyboard::{EffectiveBindingProvider, init as keyboard_init};
use crate::commands::{CommandContext, validate_registry};
use crate::components::fullscreen::FullscreenEvent;
use crate::components::project_store::ProjectStore;
use crate::components::workbook_gallery::{GalleryFullscreen, GallerySelection};
use crate::dashboard::{Dashboard, DashboardEvent};
use crate::onboarding::import_screen::ImportScreen;
use crate::onboarding::provider_screen::ProviderScreen;
use crate::onboarding::returning_screen::ReturningScreen;
use crate::onboarding::welcome_screen::WelcomeScreen;
use crate::profile::{MyselfEvent, MyselfPage};
use crate::terminal::TerminalPage;
use crate::ticket::received_page::ReceivedPage;
use crate::utils::bus_watch::BusUpdate;
use crate::workshop::WorkshopPage;
use aves::auth::MachineIssuerId;
use hades::ticket::{ProjectId, TicketId};
use hades::user::{Bill, BillNumber, MarkCelebrationShownInput, UserState};
use hades::utils::error::YachError;
use hermes::{DiscussBridge, StoreChange, UserUnit};
use tokio::sync::{broadcast::error::RecvError, watch};
use {crate::onboarding::passphrase_screen::PassphraseMode, crate::onboarding::passphrase_screen::PassphraseScreen};
use {crate::project::page::ProjectView, crate::ticket::TicketPage};
use {
    crate::settings::store::AssistantReadingSettings, crate::settings::store::LastView,
    crate::settings::store::ShellStateSettings, crate::settings::store::TerminalSettings,
    crate::settings::store::Workspace as BindingWorkspace, crate::settings::store::load_terminal_settings,
    crate::utils::desktop_action::OpenTarget,
};

/// Every shell this process opened, so an outside request can reach a live window.
#[derive(Default)]
struct OpenShells(Vec<WeakEntity<YachUserInterface>>);

impl Global for OpenShells {}

pub(super) struct OpenGallery {
    pub(super) view: Entity<GalleryFullscreen>,
    _events: Subscription,
    return_focus: Option<WeakFocusHandle>,
}

/// Shows `target` in the first live shell window; the caller has already brought a window up.
pub(crate) fn open_target(target: OpenTarget, cx: &mut App) {
    let shells = cx.default_global::<OpenShells>();
    shells.0.retain(|shell| shell.upgrade().is_some());
    if let Some(shell) = shells.0.first().and_then(WeakEntity::upgrade) {
        shell.update(cx, |shell, cx| shell.open_target(target, cx));
    }
}

pub(crate) struct YachUserInterface {
    pub(crate) runtime_services: UserInterfaceRuntime,
    pub(crate) overlays: Entity<OverlayManager>,
    pub(super) gallery: Option<OpenGallery>,
    pub(crate) workspace: Workspace,
    pub(crate) workspace_generation: u64,
    pub(crate) first_touch: FirstTouchScreen,
    pub(crate) launch_step: LaunchStep,
    pub(crate) provider_screen: Option<AnyView>,
    pub(crate) welcome_screen: Option<AnyView>,
    pub(crate) welcome_entity: Option<Entity<WelcomeScreen>>,
    pub(crate) polling_visibility: Option<(Option<Workspace>, bool)>,
    pub(crate) welcome_chat_events: Option<Subscription>,
    pub(crate) passphrase_screen: Option<AnyView>,
    pub(crate) passphrase_entity: Option<Entity<PassphraseScreen>>,
    pub(crate) passphrase_events: Option<Subscription>,
    pub(crate) passphrase_mode: Option<PassphraseMode>,
    pub(crate) provider_entity: Option<Entity<ProviderScreen>>,
    pub(crate) provider_events: Option<Subscription>,
    pub(crate) returning_screen: Option<Entity<ReturningScreen>>,
    pub(crate) returning_events: Option<Subscription>,
    pub(crate) import_screen: Option<Entity<ImportScreen>>,
    pub(crate) import_events: Option<Subscription>,
    pub(crate) new_user_chosen: bool,
    pub(crate) command_context: CommandContext,
    pub(crate) dashboard: Entity<Dashboard>,
    pub(crate) chat: Option<Entity<ChatPage>>,
    pub(crate) ticket_page: Option<Entity<TicketPage>>,
    pub(crate) received_page: Option<Entity<ReceivedPage>>,
    pub(crate) received_page_events: Option<Subscription>,
    pub(crate) received_page_active: bool,
    pub(crate) project_view: Option<Entity<ProjectView>>,
    /// Project pages left for another project, by project ID; a kept page reads nothing until shown again.
    pub(crate) kept_project_views: HashMap<String, (Entity<ProjectView>, Subscription)>,
    pub(crate) terminal: Option<Entity<TerminalPage>>,
    /// Retained status bar mounted in the finished-workspace frame.
    pub(crate) status_bar: Option<Entity<StatusBar>>,
    pub(crate) terminal_chrome: TerminalSettings,
    pub(crate) workshop: Option<Entity<WorkshopPage>>,
    pub(crate) myself: Option<Entity<MyselfPage>>,
    pub(crate) terminal_page_changes: Option<Subscription>,
    pub(crate) myself_events: Option<Subscription>,
    pub(crate) workshop_events: Option<Subscription>,
    pub(crate) machine_place: (Workspace, CommandContext),
    pub(crate) project_view_events: Option<Subscription>,
    pub(crate) ticket_page_events: Option<Subscription>,
    pub(crate) ticket_session_inputs: Option<(DiscussBridge, watch::Receiver<AssistantReadingSettings>)>,
    pub(crate) project_chat_inputs: Option<EmbeddedChatInputs>,
    pub(crate) workshop_chat_inputs: Option<EmbeddedChatInputs>,
    pub(crate) welcome_session: Option<corv::DiscussSessionId>,
    pub(crate) welcome_bound: Option<corv::DiscussSessionId>,
    pub(crate) welcome_provider: Option<String>,
    pub(crate) welcome_generation: u64,
    pub(crate) welcome_starting: bool,
    pub(crate) welcome_recording: bool,
    /// Welcome session whose provider connection is already durably recorded.
    pub(crate) welcome_connected: Option<corv::DiscussSessionId>,
    pub(crate) first_touch_read_generation: u64,
    pub(crate) first_touch_error: Option<String>,
    pub(crate) first_touch_checking: bool,
    pub(crate) first_touch_dirty: bool,
    pub(crate) pending_first_touch_project: Option<ProjectId>,
    pub(crate) workspace_focus_handle: FocusHandle,
    pub(crate) shell_state: ShellStateSettings,
    /// Saved project or ticket view to reopen once launch finishes.
    pub(crate) restore_view: Option<LastView>,
    pub(crate) domain_stream_status: DomainStreamStatus,
    pub(crate) gate_command_message: Option<&'static str>,
    gate_controls_generation: u64,
    pub(crate) just_do_it: crate::ticket::just_do_it::State,
    pub(crate) just_do_it_open: Option<TicketId>,

    _bus_events: Task<()>,
    _gate_updates: Task<()>,
    _terminal_settings: Task<()>,
    _project_store_loaded: Subscription,
    _host_events: Subscription,
    _dashboard_events: Subscription,
    _chat_events: Option<Subscription>,
    _chat_changes: Option<Subscription>,
    _workshop_changes: Option<Subscription>,
    _project_changes: Option<(Entity<ProjectView>, Subscription)>,
    _discuss_events: Task<()>,

    pub(crate) initial_focus_scheduled: bool,
    pub(crate) pending_host_events: Vec<HostEvent>,
    pub(crate) pending_command_context: Option<CommandContext>,
    pub(crate) refocus_workspace: bool,
    pub(crate) pending_dashboard_events: Vec<DashboardEvent>,
    pub(crate) pending_chat_events: Vec<ChatPageEvent>,
    pub(crate) pending_myself_events: Vec<MyselfEvent>,
    pub(crate) pending_bills: Vec<Bill>,
    pub(crate) user_state: Option<UserState>,
    /// The user's profile picture, shown in the app row; the initial stands in when none is set.
    pub(crate) avatar: Option<Arc<gpui::Image>>,
    pub(crate) first_skill_bill: Option<BillNumber>,
    pub(crate) celebration_project: Option<ProjectId>,
    pub(crate) bill_acknowledging: Option<BillNumber>,
    pub(crate) hello_world_checking: bool,
    pub(crate) hello_world_dirty: bool,
    pub(crate) hello_world_settle: bool,
    pub(crate) hello_world_retry: bool,
}

/// Authoritative first-touch read state, independent of configuration.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum FirstTouchScreen {
    Checking,
    Failed,
    Provider,
    Returning,
    RestartRequired,
    ImportMapping { peer: MachineIssuerId },
    Passphrase,
    Welcome,
    Finished,
}

/// Startup step shown on the launch splash, in display order.
#[derive(Clone, Copy, Debug, Eq, PartialEq, PartialOrd, Ord)]
pub(crate) enum LaunchStep {
    /// The backend and its domains start before the shell exists.
    Services,
    Profile,
    Keys,
    Projects,
    Sonya,
    WelcomeChat,
}

impl LaunchStep {
    /// An ordinary launch: the splash stays until the project list has loaded.
    pub(crate) const LAUNCH: &[Self] = &[Self::Services, Self::Profile, Self::Keys, Self::Projects];
    /// A first-touch launch continues into Sonya and the welcome chat.
    pub(crate) const FIRST_TOUCH: &[Self] = &[
        Self::Services,
        Self::Profile,
        Self::Keys,
        Self::Sonya,
        Self::WelcomeChat,
    ];

    /// The steps the splash strip shows for the step being run.
    pub(crate) fn sequence(self) -> &'static [Self] {
        match self {
            Self::Sonya | Self::WelcomeChat => Self::FIRST_TOUCH,
            Self::Services | Self::Profile | Self::Keys | Self::Projects => Self::LAUNCH,
        }
    }
}

/// Whether domain notifications may have been missed.
#[derive(Clone, Copy, Debug)]
pub(crate) enum DomainStreamStatus {
    Current,
    Incomplete { missed: u64 },
    Closed,
}

impl YachUserInterface {
    pub(super) fn sync_plugin_commands(&mut self, cx: &mut Context<Self>) {
        if self._workshop_changes.is_none()
            && let Some(workshop) = &self.workshop
        {
            self._workshop_changes = Some(cx.observe(workshop, |this, _, cx| this.sync_plugin_commands(cx)));
        }
        if self
            ._project_changes
            .as_ref()
            .map(|(page, _)| page.entity_id())
            != self.project_view.as_ref().map(|page| page.entity_id())
        {
            self._project_changes = self.project_view.as_ref().map(|page| {
                let changes = cx.observe(page, |this, _, cx| this.sync_plugin_commands(cx));
                (page.clone(), changes)
            });
        }
        let Some(domains) = self.runtime_services.domains.as_ref() else {
            return;
        };
        let runtime = domains.runtime.clone();
        let service = self
            .ticket_session_inputs
            .as_ref()
            .and_then(|inputs| inputs.0.plugins());
        let chat = match self.workspace {
            Workspace::Chat => self.chat.clone(),
            Workspace::Workshop => self
                .workshop
                .as_ref()
                .and_then(|page| page.read(cx).active_chat()),
            Workspace::Project => self
                .project_view
                .as_ref()
                .and_then(|page| page.read(cx).active_chat()),
            _ => None,
        };
        let (session, commands) = chat
            .as_ref()
            .map(|chat| chat.read(cx).plugin_runtime_commands())
            .unwrap_or_default();
        self.overlays.update(cx, |host, cx| {
            host.set_runtime_commands(session, commands, service, runtime, cx)
        });
    }
    /// Validates and initializes app-wide UI services before constructing the shell entity.
    pub(crate) fn new(
        inputs: UserInterfaceInputs,
        restore_last_view: bool,
        cx: &mut App,
    ) -> Result<Entity<Self>, YachError> {
        validate_registry()?;
        if !cx.has_global::<EffectiveBindingProvider>() {
            theme_init(cx, inputs.appearance.clone());
            keyboard_init(cx, inputs.keybinding_overrides.clone());
        }
        let UserInterfaceInputs {
            application,
            domains,
            discuss,
            shell_state,
            shell_state_writer,
            runtime,
            notifications,
            notification_routes,
            appearance,
            assistant_reading,
            workshop_reading,
            credential_owner,
            credential_supply,
            voice,
            ..
        } = inputs;
        voice.install(cx);
        // Every Markdown text follows the user's reading settings, wherever it renders.
        crate::application::theme::install_reading_settings(assistant_reading.clone(), cx);
        let mut boot_state = shell_state.borrow().clone();
        if !restore_last_view {
            boot_state.last_view = LastView::Dashboard;
        }
        // Installed before any view is built: a view created earlier would get no store watchers at all.
        if ProjectStore::global(cx).is_none() {
            ProjectStore::install(Some(domains.clone()), cx);
        }
        let chat = cx.new(|cx| {
            ChatPage::new(
                discuss.clone(),
                domains.runtime.clone(),
                domains.requests.clone(),
                assistant_reading.clone(),
                &domains,
                cx,
            )
        });
        let ticket_session_inputs = (discuss.clone(), assistant_reading.clone());
        let project_chat_inputs = EmbeddedChatInputs {
            bridge: discuss.clone(),
            reading: assistant_reading.clone(),
            reading_scope: Default::default(),
        };
        let workshop_chat_inputs = EmbeddedChatInputs {
            bridge: discuss.clone(),
            reading: workshop_reading,
            reading_scope: crate::settings::store::ReadingScope::Sidebar,
        };
        let surfaces = LiveSettingsSurfaceFactory {
            application: Arc::clone(&application),
            domains,
            discuss,
            runtime: runtime.clone(),
            notifications,
            notification_routes,
            appearance,
            credential_owner,
            credential_supply,
        };
        let surfaces: Box<dyn UserInterfaceSurfaces> = Box::new(surfaces);
        let shell = cx.new(|cx| {
            let mut shell = Self::with_services(boot_state, Arc::new(shell_state_writer), Some(chat), surfaces, cx);
            let shell_handle = cx.weak_entity();
            let status_bar = cx.new(|cx| {
                let mut bar = StatusBar::new(
                    shell.runtime_services.domains.clone(),
                    ticket_session_inputs.0.clone(),
                    cx,
                );
                bar.on_open_session(move |id, window, cx| {
                    let _ = shell_handle.update(cx, |shell, cx| shell.open_session_in_chat(id, window, cx));
                });
                bar
            });
            shell.status_bar = Some(status_bar);
            shell.ticket_session_inputs = Some(ticket_session_inputs);
            shell.project_chat_inputs = Some(project_chat_inputs);
            shell.workshop_chat_inputs = Some(workshop_chat_inputs);
            shell.refresh_first_touch(cx);
            if let (Some(domains), Some((bridge, reading))) = (
                shell.runtime_services.domains.clone(),
                shell.ticket_session_inputs.clone(),
            ) {
                shell
                    .overlays
                    .update(cx, |host, _| host.set_ticket_inputs((domains, bridge, reading)));
            }
            shell
        });
        let weak = shell.downgrade();
        cx.default_global::<OpenShells>().0.push(weak);
        Ok(shell)
    }

    /// Shows `target` in this window: a ticket's full page or a chat session.
    fn open_target(&mut self, target: OpenTarget, cx: &mut Context<Self>) {
        match target {
            OpenTarget::Session(id) => {
                self.pending_host_events.push(HostEvent::OpenSession(id));
                cx.notify();
            }
            OpenTarget::Ticket(ticket_id) => {
                let Some(domains) = self.runtime_services.domains.clone() else {
                    return;
                };
                let task = domains
                    .runtime
                    .clone()
                    .spawn(async move { domains.store.ticket_detail(&ticket_id).await });
                cx.spawn(async move |shell, cx| {
                    if let Ok(Ok(detail)) = task.await {
                        let _ = shell.update(cx, |shell, cx| {
                            shell
                                .pending_host_events
                                .push(HostEvent::OpenTicket(detail.view.ticket.clone()));
                            cx.notify();
                        });
                    }
                })
                .detach();
            }
        }
    }

    fn with_services(
        boot_state: ShellStateSettings,
        shell_state_writer: Arc<dyn UserInterfaceStatePersistence>,
        chat: Option<Entity<ChatPage>>,
        surfaces: Box<dyn UserInterfaceSurfaces>,
        cx: &mut Context<Self>,
    ) -> Self {
        let events = surfaces.watch_events(cx);
        let domains = surfaces.domains();
        let terminal_domains = domains.clone();
        let terminal_settings_task = cx.spawn(async move |shell, cx| {
            let Some(domains) = terminal_domains else { return };
            let mut changes = domains.terminal_settings.clone();
            let requests = domains.requests.clone();
            let initial = domains
                .runtime
                .spawn(async move { load_terminal_settings(&requests).await });
            let loaded = initial.await.ok().and_then(Result::ok);
            let current = changes.borrow_and_update().clone().or(loaded);
            if let Some(current) = current
                && shell
                    .update(cx, |shell, cx| {
                        shell.terminal_chrome = current;
                        cx.notify();
                    })
                    .is_err()
            {
                return;
            }
            while changes.changed().await.is_ok() {
                let settings = changes.borrow_and_update().clone();
                if let Some(settings) = settings
                    && shell
                        .update(cx, |shell, cx| {
                            shell.terminal_chrome = settings;
                            cx.notify();
                        })
                        .is_err()
                {
                    break;
                }
            }
        });
        let mut gate_updates = domains.as_ref().map(|domains| domains.store.subscribe());
        let gate_update_task = cx.spawn(async move |shell, cx| {
            let Some(changes) = gate_updates.as_mut() else {
                return;
            };
            loop {
                // The user's own state drives the Bills; a ticket change drives the gate commands.
                let (ticket, user, session) = match changes.recv().await {
                    Ok(StoreChange::Ticket { .. } | StoreChange::Tickets) => (true, false, false),
                    Ok(StoreChange::All) => (true, true, true),
                    Ok(StoreChange::Sessions) => (false, false, true),
                    Ok(StoreChange::User(UserUnit::State | UserUnit::Avatar)) => (false, true, false),
                    Err(RecvError::Lagged(_)) => (true, true, true),
                    Ok(_) => continue,
                    Err(RecvError::Closed) => break,
                };
                if shell
                    .update(cx, |shell, cx| {
                        if ticket {
                            shell.refresh_gate_controls(cx);
                        }
                        if user {
                            shell.refresh_bills(cx);
                        }
                        if ticket || session {
                            shell.refresh_hello_world(false, session, cx);
                        }
                        // A failure stays on screen with its message until the user retries or changes provider.
                        if !matches!(shell.first_touch, FirstTouchScreen::Finished | FirstTouchScreen::Failed) {
                            shell.refresh_first_touch(cx);
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        let surfaces: Rc<dyn UserInterfaceSurfaces> = Rc::from(surfaces);
        let project_store = ProjectStore::global(cx).unwrap_or_else(|| ProjectStore::install(domains.clone(), cx));
        // A launch waiting on its first project read finishes once the store has loaded.
        let project_store_loaded = cx.observe(&project_store, |shell, store, cx| {
            if shell.launch_step == LaunchStep::Projects && store.read(cx).loaded() {
                shell.finish_launch(cx);
            }
        });
        let dashboard = cx.new(|cx| Dashboard::with_domains(domains.clone(), cx));
        // Project and ticket views reopen after launch; until then the Dashboard shows.
        let restore_chat = match boot_state.last_view {
            LastView::Chat(session) => session,
            _ => None,
        };
        let (workspace, restore_view) = match &boot_state.last_view {
            LastView::Chat(_) => (Workspace::Chat, None),
            LastView::Dashboard => (Workspace::Dashboard, None),
            view @ (LastView::Project(_) | LastView::Ticket(_) | LastView::Terminal | LastView::Workshop) => {
                (Workspace::Dashboard, Some(view.clone()))
            }
        };
        let binding_workspace = workspace.binding();
        let workspace_focus_handle = cx.focus_handle();
        let host = cx.new(|_| {
            OverlayManager::new(
                surfaces.clone(),
                binding_workspace,
                false,
                workspace_focus_handle.downgrade(),
            )
        });
        let host_events = cx.subscribe(&host, |this, _, event, cx| match event {
            HostEvent::SettingsPresented => {}
            HostEvent::Dismissed
            | HostEvent::ExecuteCommand(_, _)
            | HostEvent::OpenTicket(_)
            | HostEvent::OpenProjectFlyover(_)
            | HostEvent::OpenProjectManage(_)
            | HostEvent::OpenProjectRecords(_)
            | HostEvent::OpenIdentityKeys
            | HostEvent::ArchiveTicket(_)
            | HostEvent::OpenRecentChat(_, _, _)
            | HostEvent::OpenSession(_) => {
                this.pending_host_events.push(match event {
                    HostEvent::Dismissed => HostEvent::Dismissed,
                    HostEvent::ExecuteCommand(command, context) => HostEvent::ExecuteCommand(command, context.clone()),
                    HostEvent::OpenTicket(ticket) => HostEvent::OpenTicket(ticket.clone()),
                    HostEvent::OpenProjectFlyover(id) => HostEvent::OpenProjectFlyover(id.clone()),
                    HostEvent::OpenProjectManage(id) => HostEvent::OpenProjectManage(id.clone()),
                    HostEvent::OpenProjectRecords(id) => HostEvent::OpenProjectRecords(id.clone()),
                    HostEvent::OpenIdentityKeys => HostEvent::OpenIdentityKeys,
                    HostEvent::ArchiveTicket(id) => HostEvent::ArchiveTicket(id.clone()),
                    HostEvent::OpenSession(id) => HostEvent::OpenSession(*id),
                    HostEvent::OpenRecentChat(id, generation, chat_generation) => {
                        HostEvent::OpenRecentChat(*id, *generation, *chat_generation)
                    }
                    HostEvent::SettingsPresented => unreachable!(),
                    _ => unreachable!(),
                });
                cx.notify();
            }
            HostEvent::Chat(event) => {
                this.pending_chat_events.push(event.clone());
                cx.notify();
            }
            HostEvent::CelebrationPresented(number) => {
                this.acknowledge_bill(*number, cx);
                if *number == BillNumber::Bill01 {
                    this.refresh_hello_world(true, false, cx);
                }
            }
            HostEvent::CelebrationOpen(number) => {
                this.pending_host_events
                    .push(HostEvent::CelebrationOpen(*number));
                cx.notify();
            }
            HostEvent::CelebrationSonya => {
                this.pending_host_events.push(HostEvent::CelebrationSonya);
                cx.notify();
            }
            HostEvent::CelebrationRetry => {
                this.refresh_hello_world(true, false, cx);
            }
        });
        let dashboard_events = cx.subscribe(&dashboard, |this, _, event, cx| {
            this.pending_dashboard_events.push(event.clone());
            cx.notify();
        });
        let chat_events = chat.as_ref().map(|chat| {
            cx.subscribe(chat, |this, _, event, cx| {
                this.pending_chat_events.push(match event {
                    ChatPageEvent::OpenDashboard => ChatPageEvent::OpenDashboard,
                    ChatPageEvent::OpenProject(id) => ChatPageEvent::OpenProject(id.clone()),
                    ChatPageEvent::ExecuteCommand(command, context) => {
                        ChatPageEvent::ExecuteCommand(command, context.clone())
                    }
                    ChatPageEvent::NewTicket(id) => ChatPageEvent::NewTicket(id.clone()),
                    ChatPageEvent::OpenDiscussSettings => ChatPageEvent::OpenDiscussSettings,
                    ChatPageEvent::TakeBack(id) => ChatPageEvent::TakeBack(*id),
                    ChatPageEvent::OpenTicket(ticket) => ChatPageEvent::OpenTicket(ticket.clone()),
                    ChatPageEvent::OpenWorkshop(destination) => ChatPageEvent::OpenWorkshop(*destination),
                    ChatPageEvent::OpenSession(id) => ChatPageEvent::OpenSession(*id),
                    ChatPageEvent::OpenPluginLayers { session, outcome } => ChatPageEvent::OpenPluginLayers {
                        session: *session,
                        outcome: outcome.clone(),
                    },
                });
                cx.notify();
            })
        });
        let chat_changes = chat
            .as_ref()
            .map(|chat| cx.observe(chat, |this, _, cx| this.sync_plugin_commands(cx)));
        Self {
            runtime_services: UserInterfaceRuntime {
                shell_state_writer,
                domains,
            },
            _discuss_events: events.discuss,
            _bus_events: events.bus,
            _gate_updates: gate_update_task,
            _terminal_settings: terminal_settings_task,
            _project_store_loaded: project_store_loaded,
            _chat_events: chat_events,
            _chat_changes: chat_changes,
            _workshop_changes: None,
            _project_changes: None,
            _dashboard_events: dashboard_events,
            dashboard,
            chat,
            ticket_page: None,
            received_page: None,
            received_page_events: None,
            received_page_active: false,
            project_view: None,
            kept_project_views: HashMap::new(),
            terminal: None,
            status_bar: None,
            terminal_chrome: TerminalSettings::default(),
            workshop: None,
            myself: None,
            terminal_page_changes: None,
            myself_events: None,
            workshop_events: None,
            machine_place: (Workspace::Dashboard, CommandContext::None),
            project_view_events: None,
            ticket_page_events: None,
            ticket_session_inputs: None,
            project_chat_inputs: None,
            workshop_chat_inputs: None,
            workspace,
            workspace_generation: 0,
            first_touch: FirstTouchScreen::Checking,
            launch_step: LaunchStep::Profile,
            provider_screen: None,
            returning_screen: None,
            returning_events: None,
            import_screen: None,
            import_events: None,
            new_user_chosen: false,
            welcome_screen: None,
            welcome_entity: None,
            polling_visibility: None,
            welcome_chat_events: None,
            passphrase_screen: None,
            passphrase_entity: None,
            passphrase_events: None,
            passphrase_mode: None,
            welcome_session: None,
            welcome_bound: None,
            welcome_provider: None,
            welcome_generation: 0,
            welcome_starting: false,
            welcome_recording: false,
            welcome_connected: None,
            first_touch_read_generation: 0,
            first_touch_error: None,
            first_touch_checking: false,
            first_touch_dirty: false,
            pending_first_touch_project: None,
            provider_entity: None,
            provider_events: None,
            command_context: CommandContext::None,
            overlays: host,
            gallery: None,
            shell_state: boot_state,
            restore_view,
            domain_stream_status: DomainStreamStatus::Current,
            gate_command_message: None,
            gate_controls_generation: 0,
            just_do_it: Default::default(),
            just_do_it_open: None,
            initial_focus_scheduled: false,
            // A saved chat reopens its conversation on the first render, which has the window its input needs.
            pending_host_events: restore_chat
                .into_iter()
                .map(HostEvent::OpenSession)
                .collect(),
            pending_command_context: None,
            refocus_workspace: false,
            pending_dashboard_events: Vec::new(),
            pending_chat_events: Vec::new(),
            pending_myself_events: Vec::new(),
            pending_bills: Vec::new(),
            user_state: None,
            avatar: None,
            first_skill_bill: None,
            celebration_project: None,
            hello_world_checking: false,
            hello_world_dirty: false,
            hello_world_settle: false,
            hello_world_retry: false,
            bill_acknowledging: None,
            _host_events: host_events,
            workspace_focus_handle,
        }
    }

    pub(super) fn show_gallery(&mut self, selection: GallerySelection, window: &mut Window, cx: &mut Context<Self>) {
        if self.gallery.is_some() {
            return;
        }
        let view = cx.new(|cx| GalleryFullscreen::new(selection, cx));
        let return_focus = window.focused(cx).map(|focus| focus.downgrade());
        let events = cx.subscribe_in(&view, window, |shell, _, _: &FullscreenEvent, window, cx| {
            shell.close_gallery(window, cx);
        });
        self.gallery = Some(OpenGallery {
            view,
            _events: events,
            return_focus,
        });
        cx.notify();
    }

    pub(super) fn close_gallery(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(gallery) = self.gallery.take() else { return };
        let focus = gallery.return_focus.and_then(|focus| focus.upgrade());
        window.focus(focus.as_ref().unwrap_or(&self.workspace_focus_handle), cx);
        cx.notify();
    }

    pub(crate) fn record_domain_event(&mut self, event: BusUpdate, cx: &mut Context<Self>) {
        match event {
            // The store follows the broadcasts itself and reloads after a lag; this only reports the stream.
            BusUpdate::Lagged(count) => {
                let missed = match self.domain_stream_status {
                    DomainStreamStatus::Incomplete { missed } => missed,
                    _ => 0,
                };
                self.domain_stream_status = DomainStreamStatus::Incomplete {
                    missed: missed.saturating_add(count),
                };
                cx.notify();
            }
            BusUpdate::Closed => {
                self.domain_stream_status = DomainStreamStatus::Closed;
                cx.notify();
            }
        }
    }

    /// Invalidate immediately, then publish only the newest authoritative response.
    pub(crate) fn refresh_gate_controls(&mut self, cx: &mut Context<Self>) {
        self.gate_controls_generation = self.gate_controls_generation.wrapping_add(1);
        let generation = self.gate_controls_generation;
        let CommandContext::Ticket {
            ticket_id,
            project_id,
            gate_controls,
        } = &mut self.command_context
        else {
            return;
        };
        *gate_controls = None;
        let ticket_id = ticket_id.clone();
        let project_id = project_id.clone();
        let context = self.command_context.clone();
        self.overlays
            .update(cx, |host, cx| host.set_command_context(context, cx));
        let Some(domains) = self.runtime_services.domains.clone() else {
            cx.notify();
            return;
        };
        let read_id = ticket_id.clone();
        let runtime = domains.runtime.clone();
        let task = runtime.spawn(async move { domains.store.ticket_detail(&read_id).await });
        cx.spawn(async move |shell, cx| {
            let result = task.await;
            let _ = shell.update(cx, |shell, cx| {
                if shell.gate_controls_generation != generation {
                    return;
                }
                let CommandContext::Ticket {
                    ticket_id: current,
                    project_id: project,
                    gate_controls,
                } = &mut shell.command_context
                else {
                    return;
                };
                if *current != ticket_id || *project != project_id {
                    return;
                }
                match result {
                    Ok(Ok(detail)) if detail.view.ticket.project_id == project_id => {
                        *gate_controls = Some(crate::ticket::commands::gate_controls(&detail));
                    }
                    _ => shell.gate_command_message = Some(crate::labels::tickets_commands::LOAD_FAILED),
                }
                let context = shell.command_context.clone();
                shell
                    .overlays
                    .update(cx, |host, cx| host.set_command_context(context, cx));
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn domain_services(&self) -> Option<&super::services::DomainServices> {
        self.runtime_services.domains.as_ref()
    }

    pub(crate) fn open_overlay(&mut self, overlay: Overlay, window: &mut Window, cx: &mut Context<Self>) {
        if self.first_touch != FirstTouchScreen::Finished || !self.overlay_allowed(overlay) {
            return;
        }
        self.overlays
            .update(cx, |host, cx| host.open(overlay, window, cx));
        cx.notify();
    }

    pub(crate) fn open_machines_settings(&mut self, cx: &mut Context<Self>) {
        if self.first_touch != FirstTouchScreen::Finished {
            return;
        }
        self.open_workshop(
            crate::workshop::WorkshopDestination::Researcher(hades::user::WorkshopRoom::Terrain),
            cx,
        );
    }

    pub(crate) fn current_overlay(&self, cx: &App) -> Option<Overlay> {
        self.overlays.read(cx).current()
    }

    pub(crate) fn toggle_overlay(&mut self, overlay: Overlay, window: &mut Window, cx: &mut Context<Self>) {
        if self.first_touch != FirstTouchScreen::Finished || !self.overlay_allowed(overlay) {
            return;
        }
        self.overlays
            .update(cx, |host, cx| host.toggle(overlay, window, cx));
        cx.notify();
    }

    pub(crate) fn overlay_allowed(&self, overlay: Overlay) -> bool {
        self.workspace != Workspace::Terminal
            || match overlay {
                Overlay::TopbarMenu => self.terminal_chrome.allow_menu_flyover,
                Overlay::MyDay => self.terminal_chrome.allow_my_day_flyover,
                _ => true,
            }
    }

    pub(crate) fn dismiss_overlay(&mut self, cx: &mut Context<Self>) {
        self.overlays.update(cx, |host, cx| {
            host.dismiss();
            cx.notify();
        });
    }

    pub(crate) fn command_context(&self) -> CommandContext {
        self.command_context.clone()
    }

    /// Queues opening a stage's session in Chat; the next render opens it with the window its composer needs.
    pub(crate) fn open_review_session(&mut self, id: corv::DiscussSessionId, cx: &mut Context<Self>) {
        self.pending_host_events.push(HostEvent::OpenSession(id));
        cx.notify();
    }

    /// Queues the existing project Manage navigation for the next render.
    pub(crate) fn open_project_manage(&mut self, id: ProjectId, cx: &mut Context<Self>) {
        self.pending_host_events
            .push(HostEvent::OpenProjectManage(id));
        cx.notify();
    }

    /// Returns a harness-driven session to Yach, then reattaches the chat to it.
    pub(crate) fn take_back_session(&mut self, id: corv::DiscussSessionId, cx: &mut Context<Self>) {
        let (Some(domains), Some(chat)) = (self.runtime_services.domains.clone(), self.chat.clone()) else {
            return;
        };
        let ticket = domains.ticket.clone();
        let task = domains.runtime.spawn(async move {
            ticket
                .take_back_session(hades::ticket::TakeBackSessionInput { session_id: id })
                .await
        });
        cx.spawn(async move |_, cx| {
            let taken_back = matches!(task.await, Ok(Ok(_)));
            chat.update(cx, |chat, cx| {
                if taken_back {
                    chat.taken_back(id, cx);
                } else {
                    chat.take_back_failed(cx);
                }
            });
        })
        .detach();
    }

    pub(crate) fn open_session_in_chat(
        &mut self,
        id: corv::DiscussSessionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(chat) = self.chat.clone() {
            chat.update(cx, |chat, cx| chat.open_existing_session(id, window, cx));
            self.select_workspace(Workspace::Chat, cx);
        }
    }

    pub(crate) fn focus_ticket_review(&mut self, cx: &mut Context<Self>) {
        if let Some(page) = &self.ticket_page {
            page.update(cx, |page, cx| page.focus_review(cx));
        }
    }

    /// Opens the retained Share panel for the active Ticket workspace.
    pub(crate) fn open_ticket_share(&mut self, ticket_id: &TicketId, cx: &mut Context<Self>) {
        if self
            .overlays
            .update(cx, |overlays, cx| overlays.open_ticket_share(ticket_id, cx))
        {
            return;
        }
        if let Some(page) = &self.ticket_page {
            page.update(cx, |page, cx| page.open_share_panel(ticket_id, cx));
        }
    }

    pub(crate) fn take_pending_command_context(&mut self) -> Option<CommandContext> {
        self.pending_command_context.take()
    }

    pub(crate) fn binding_workspace(&self) -> BindingWorkspace {
        self.workspace.binding()
    }

    pub(crate) fn back_to_project(&mut self, project_id: ProjectId, window: &mut Window, cx: &mut Context<Self>) {
        self.open_project(project_id, window, cx);
    }

    pub(crate) fn open_project_flyover(&mut self, project_id: ProjectId, window: &mut Window, cx: &mut Context<Self>) {
        self.overlays
            .update(cx, |host, cx| host.open_project_flyover(project_id, window, cx));
        cx.notify();
    }

    /// Shared implementation for the registered command.
    pub(crate) fn start_new_session(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.select_workspace(Workspace::Chat, cx);
        if let Some(chat) = &self.chat {
            chat.update(cx, |chat, cx| chat.start_new_session_action(window, cx));
        }
    }

    pub(crate) fn refresh_hello_world(&mut self, retry: bool, settle: bool, cx: &mut Context<Self>) {
        use crate::profile::celebration::HelloWorldStatus;
        if !self.overlays.read(cx).showing_first_bill() {
            return;
        }
        if self.hello_world_checking {
            self.hello_world_dirty = true;
            self.hello_world_settle |= settle;
            self.hello_world_retry |= retry;
            return;
        }
        let (Some(domains), Some(inputs)) = (self.runtime_services.domains.clone(), self.project_chat_inputs.clone())
        else {
            self.overlays
                .update(cx, |host, cx| host.set_hello_world(HelloWorldStatus::Failed, cx));
            return;
        };
        self.hello_world_checking = true;
        self.overlays
            .update(cx, |host, cx| host.set_hello_world(HelloWorldStatus::Preparing, cx));
        let runtime = domains.runtime.clone();
        let task = runtime.spawn(async move {
            use super::handoff::{HandoffRetry, handoff_present, retry_handoff, settle_cue};
            use hades::project::{PrepareHelloWorldInput, dispatch_prepare_hello_world};
            use hades::ticket::{EntryStatus, HELLO_WORLD_CREATION_KEY, hello_world_ready};
            use hades::user::{GetUserStateInput, HelloWorldCueState, ReadHelloWorldCueInput, dispatch_get_user_state};
            let Ok(state) = dispatch_get_user_state(&domains.requests, GetUserStateInput {}).await else {
                return HelloWorldStatus::Failed;
            };
            let (Some(project), Some(session)) = (
                state.state.first_touch.project_id,
                state.state.first_touch.welcome_session_id,
            ) else {
                return HelloWorldStatus::Failed;
            };
            let prepared = if retry {
                match dispatch_prepare_hello_world(&domains.requests, PrepareHelloWorldInput {}).await {
                    Ok(output) => Some(output.ticket_id),
                    Err(_) => return HelloWorldStatus::Failed,
                }
            } else {
                None
            };
            let tickets = match domains.store.project_tickets(&project.0) {
                Some(Ok(tickets)) => tickets,
                None if prepared.is_some() => Vec::new(),
                None => return HelloWorldStatus::Preparing,
                Some(Err(())) => return HelloWorldStatus::Failed,
            };
            let ticket = tickets
                .into_iter()
                .map(|item| item.view.ticket)
                .find(|ticket| {
                    ticket.project_id == project && ticket.creation_key.as_deref() == Some(HELLO_WORLD_CREATION_KEY)
                });
            if !retry
                && ticket.as_ref().is_some_and(|ticket| {
                    ticket.entries.iter().any(|entry| {
                        entry.stage_number == ticket.current_stage
                            && (entry.launch_failure.is_some() || entry.status == EntryStatus::LaunchFailed)
                    })
                })
            {
                return HelloWorldStatus::Failed;
            }
            let id = prepared.or_else(|| ticket.as_ref().map(|ticket| ticket.id.clone()));
            let Some(id) = id else { return HelloWorldStatus::Failed };
            if settle {
                settle_cue(&domains.requests, domains.user.as_ref(), session, &id).await;
            }
            let present = if retry {
                match retry_handoff(&domains, &inputs, session, &id).await {
                    HandoffRetry::Present => true,
                    HandoffRetry::Pending => false,
                    HandoffRetry::Failed => return HelloWorldStatus::Failed,
                }
            } else {
                handoff_present(&domains.requests, session, &id).await
            };
            if present
                && ticket
                    .as_ref()
                    .is_some_and(|ticket| ticket.id == id && hello_world_ready(ticket))
            {
                HelloWorldStatus::Ready
            } else if !present
                && domains
                    .user
                    .read_hello_world_cue(ReadHelloWorldCueInput {})
                    .await
                    .is_ok_and(|output| output.cue == HelloWorldCueState::SettledFailure)
            {
                HelloWorldStatus::Failed
            } else {
                HelloWorldStatus::Preparing
            }
        });
        cx.spawn(async move |shell, cx| {
            let status = task.await.unwrap_or(HelloWorldStatus::Failed);
            let _ = shell.update(cx, |shell, cx| {
                shell.hello_world_checking = false;
                if std::mem::take(&mut shell.hello_world_dirty) {
                    let retry = std::mem::take(&mut shell.hello_world_retry);
                    let settle = std::mem::take(&mut shell.hello_world_settle);
                    shell.refresh_hello_world(retry, settle, cx);
                } else {
                    shell
                        .overlays
                        .update(cx, |host, cx| host.set_hello_world(status, cx));
                }
            });
        })
        .detach();
    }

    pub(crate) fn refresh_bills(&mut self, cx: &mut Context<Self>) {
        let Some(domains) = self.runtime_services.domains.clone() else {
            return;
        };
        if let Some(Ok(avatar)) = domains.store.avatar() {
            self.avatar = avatar
                .as_ref()
                .clone()
                .map(|bytes| Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Png, bytes)));
        }
        // A Bill being acknowledged stays hidden until the store holds its acknowledgement.
        let Some(Ok(state)) = domains.store.user_state() else {
            cx.notify();
            return;
        };
        // The persisted array is append-only; its index breaks timestamp ties.
        self.first_skill_bill = state
            .bills
            .iter()
            .enumerate()
            .filter(|(_, bill)| {
                matches!(
                    bill.number,
                    BillNumber::Bill02s | BillNumber::Bill02r | BillNumber::Bill02c
                )
            })
            .min_by_key(|(index, bill)| (bill.earned_at, *index))
            .map(|(_, bill)| bill.number);
        self.pending_bills = state
            .bills
            .iter()
            .filter(|bill| !bill.celebration_shown && self.bill_acknowledging != Some(bill.number))
            .cloned()
            .collect();
        self.user_state = Some(state.as_ref().clone());
        let visible = self
            .user_state
            .as_ref()
            .is_some_and(UserState::workshop_visible);
        let unlocked = self
            .user_state
            .as_ref()
            .is_some_and(UserState::tabs_unlocked);
        self.overlays
            .update(cx, |host, cx| host.set_workshop_visible(visible, cx));
        if let Some(page) = self.workshop.clone() {
            page.update(cx, |page, cx| page.update_access(visible, unlocked, cx));
        }
        cx.notify();
    }

    fn acknowledge_bill(&mut self, number: BillNumber, cx: &mut Context<Self>) {
        let Some(domains) = self.runtime_services.domains.clone() else {
            return;
        };
        self.bill_acknowledging = Some(number);
        let service = domains.user.clone();
        let task = domains.runtime.spawn(async move {
            service
                .mark_celebration_shown(MarkCelebrationShownInput { bill: number })
                .await
        });
        cx.spawn(async move |shell, cx| match task.await {
            Ok(Ok(_)) => {
                let _ = shell.update(cx, |shell, cx| {
                    shell.bill_acknowledging = None;
                    shell.pending_bills.retain(|bill| bill.number != number);
                    cx.notify();
                });
            }
            error => {
                tracing::error!(?error, "Celebration acknowledgement failed");
                let _ = shell.update(cx, |shell, cx| {
                    shell.bill_acknowledging = None;
                    shell.refresh_bills(cx);
                });
            }
        })
        .detach();
    }
}

#[cfg(test)]
#[path = "view/tests.rs"]
mod test;
