use std::{rc::Rc, sync::Arc};

use gpui::{AnyView, App, AppContext as _, Context, Entity, FocusHandle, Subscription, Task, Window};

use super::super::adapters::keyboard::{EffectiveBindingProvider, init as keyboard_init};
use super::super::commands::{CommandContext, validate_registry};
use super::super::overlays::{
    coordinator::{Overlay, UserInterfaceStatePersistence},
    manager::{HostEvent, OverlayManager},
    workspace_selector::WorkspaceChoice,
};
use super::super::theme::init as theme_init;
use super::passphrase_screen::{PassphraseMode, PassphraseScreen};
use super::provider_screen::ProviderScreen;
use super::services::{
    EmbeddedChatInputs, LiveSettingsSurfaceFactory, UserInterfaceInputs, UserInterfaceRuntime, UserInterfaceSurfaces,
};
use super::status_bar::StatusBar;
use super::workspace::Workspace;
use crate::application_runtime::{
    AssistantReadingSettings, LastView, ShellStateSettings, TerminalSettings, Workspace as BindingWorkspace,
    load_terminal_settings,
};
use crate::bridges::{BusUpdate, DiscussBridge};
use crate::chat_ui::{ChatPage, ChatPageEvent};
use crate::dashboard_ui::{Dashboard, DashboardEvent};
use crate::profile_ui::{MyselfEvent, MyselfPage};
use crate::reports_ui::ReportsPage;
use crate::terminal_ui::TerminalPage;
use crate::ticket::{ProjectId, TicketId};
use crate::ticket_ui::{ProjectView, TicketPage};
use crate::user::{Bill, BillNumber, MarkCelebrationShownInput, UserState};
use crate::utils::error::YachError;
use crate::workshop_ui::WorkshopPage;
use tokio::sync::watch;

pub(crate) struct YachUserInterface {
    pub(super) runtime_services: UserInterfaceRuntime,
    pub(super) overlays: Entity<OverlayManager>,
    pub(super) workspace: Workspace,
    pub(super) workspace_generation: u64,
    pub(super) first_touch: FirstTouchScreen,
    pub(super) launch_step: LaunchStep,
    pub(super) provider_screen: Option<AnyView>,
    pub(super) welcome_screen: Option<AnyView>,
    pub(super) passphrase_screen: Option<AnyView>,
    pub(super) passphrase_entity: Option<Entity<PassphraseScreen>>,
    pub(super) passphrase_events: Option<Subscription>,
    pub(super) passphrase_mode: Option<PassphraseMode>,
    pub(super) provider_entity: Option<Entity<ProviderScreen>>,
    pub(super) provider_events: Option<Subscription>,
    pub(super) command_context: CommandContext,
    pub(super) dashboard: Entity<Dashboard>,
    pub(super) chat: Option<Entity<ChatPage>>,
    pub(super) ticket_page: Option<Entity<TicketPage>>,
    pub(super) project_view: Option<Entity<ProjectView>>,
    pub(super) terminal: Option<Entity<TerminalPage>>,
    /// Retained status bar mounted in the finished-workspace frame.
    pub(super) status_bar: Option<AnyView>,
    pub(super) terminal_chrome: TerminalSettings,
    pub(super) workshop: Option<Entity<WorkshopPage>>,
    pub(super) myself: Option<Entity<MyselfPage>>,
    pub(super) reports: Option<Entity<ReportsPage>>,
    pub(super) terminal_page_changes: Option<Subscription>,
    pub(super) reports_page_changes: Option<Subscription>,
    pub(super) myself_events: Option<Subscription>,
    pub(super) workshop_events: Option<Subscription>,
    pub(super) last_collection: WorkspaceChoice,
    pub(super) machine_place: (Workspace, CommandContext),
    pub(super) machine_project_view: Option<Entity<ProjectView>>,
    pub(super) machine_project_events: Option<Subscription>,
    pub(super) machine_ticket_page: Option<Entity<TicketPage>>,
    pub(super) machine_ticket_events: Option<Subscription>,
    pub(super) project_view_events: Option<Subscription>,
    pub(super) ticket_page_events: Option<Subscription>,
    pub(super) ticket_session_inputs: Option<(DiscussBridge, watch::Receiver<AssistantReadingSettings>)>,
    pub(super) project_chat_inputs: Option<EmbeddedChatInputs>,
    pub(super) welcome_session: Option<corv::DiscussSessionId>,
    pub(super) welcome_bound: Option<corv::DiscussSessionId>,
    pub(super) welcome_provider: Option<String>,
    pub(super) welcome_generation: u64,
    pub(super) welcome_starting: bool,
    pub(super) welcome_recording: bool,
    /// Welcome session whose provider connection is already durably recorded.
    pub(super) welcome_connected: Option<corv::DiscussSessionId>,
    pub(super) first_touch_read_generation: u64,
    pub(super) first_touch_error: Option<String>,
    pub(super) first_touch_checking: bool,
    pub(super) first_touch_dirty: bool,
    pub(super) pending_first_touch_project: Option<ProjectId>,
    pub(super) workspace_focus_handle: FocusHandle,
    pub(super) shell_state: ShellStateSettings,
    /// Saved project or ticket view to reopen once launch finishes.
    pub(super) restore_view: Option<LastView>,
    pub(super) domain_stream_status: DomainStreamStatus,
    pub(crate) gate_command_message: Option<&'static str>,
    gate_controls_generation: u64,
    pub(crate) just_do_it: crate::ticket_ui::just_do_it::State,
    pub(crate) just_do_it_open: Option<TicketId>,

    _bus_events: Task<()>,
    _gate_updates: Task<()>,
    _terminal_settings: Task<()>,
    _host_events: Subscription,
    _dashboard_events: Subscription,
    _chat_events: Option<Subscription>,
    _discuss_events: Task<()>,

    pub(super) initial_focus_scheduled: bool,
    pub(super) pending_host_events: Vec<HostEvent>,
    pub(super) pending_command_context: Option<CommandContext>,
    pub(super) refocus_workspace: bool,
    pub(super) pending_dashboard_events: Vec<DashboardEvent>,
    pub(super) pending_chat_events: Vec<ChatPageEvent>,
    pub(super) pending_myself_events: Vec<MyselfEvent>,
    pub(super) pending_bills: Vec<Bill>,
    pub(super) user_state: Option<UserState>,
    pub(super) first_skill_bill: Option<BillNumber>,
    pub(super) celebration_project: Option<ProjectId>,
    bill_read_generation: u64,
    pub(super) bill_acknowledging: Option<BillNumber>,
}

/// Requests for the project Sonya session.
pub(crate) enum SonyaRequest {
    ShowEverything(ProjectId),
}

/// Authoritative first-touch read state, independent of configuration.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum FirstTouchScreen {
    Checking,
    Failed,
    Provider,
    Passphrase,
    Welcome,
    Finished,
}

/// Startup step shown on the launch splash, in display order.
#[derive(Clone, Copy, Debug, Eq, PartialEq, PartialOrd, Ord)]
pub(crate) enum LaunchStep {
    Profile,
    Keys,
    Sonya,
    WelcomeChat,
}

impl LaunchStep {
    pub(super) const ALL: [Self; 4] = [Self::Profile, Self::Keys, Self::Sonya, Self::WelcomeChat];
}

/// Whether domain notifications may have been missed.
#[derive(Clone, Copy, Debug)]
pub(crate) enum DomainStreamStatus {
    Current,
    Incomplete { missed: u64 },
    Closed,
}

impl YachUserInterface {
    /// Validates and initializes app-wide UI services before constructing the shell entity.
    pub(crate) fn new(inputs: UserInterfaceInputs, cx: &mut App) -> Result<Entity<Self>, YachError> {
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
            appearance,
            assistant_reading,
            credential_owner,
            credential_supply,
            config_dir,
            ..
        } = inputs;
        let boot_state = shell_state.borrow().clone();
        let chat = cx.new(|cx| {
            let mut page = ChatPage::new(
                discuss.clone(),
                domains.runtime.clone(),
                domains.requests.clone(),
                assistant_reading.clone(),
                cx,
            );
            page.set_workshop_domains(domains.clone());
            page
        });
        let ticket_session_inputs = (discuss.clone(), assistant_reading.clone());
        let project_chat_inputs = EmbeddedChatInputs {
            bridge: discuss.clone(),
            reading: assistant_reading.clone(),
            config_dir: config_dir.clone(),
        };
        let surfaces = LiveSettingsSurfaceFactory {
            application: Arc::clone(&application),
            domains,
            discuss,
            runtime: runtime.clone(),
            notifications,
            appearance,
            credential_owner,
            credential_supply,
            config_dir,
        };
        let surfaces: Box<dyn UserInterfaceSurfaces> = Box::new(surfaces);
        Ok(cx.new(|cx| {
            let mut shell = Self::with_services(boot_state, Arc::new(shell_state_writer), Some(chat), surfaces, cx);
            let status_bar = cx.new(|cx| {
                StatusBar::new(
                    shell.runtime_services.domains.clone(),
                    ticket_session_inputs.0.clone(),
                    cx,
                )
            });
            shell.status_bar = Some(status_bar.into());
            shell.ticket_session_inputs = Some(ticket_session_inputs);
            shell.overlays.update(cx, |host, _| {
                host.set_ticket_config_dir(project_chat_inputs.config_dir.clone())
            });
            shell.project_chat_inputs = Some(project_chat_inputs);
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
        }))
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
        let mut gate_updates = domains.as_ref().map(|domains| domains.generation());
        let gate_update_task = cx.spawn(async move |shell, cx| {
            let Some(updates) = gate_updates.as_mut() else { return };
            while updates.changed().await.is_ok() {
                if shell
                    .update(cx, |shell, cx| {
                        shell.refresh_gate_controls(cx);
                        shell.refresh_bills(cx);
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
        if workspace == Workspace::Chat {
            host.update(cx, |host, cx| host.set_selector_choice(WorkspaceChoice::Chat, cx));
        }
        let host_events = cx.subscribe(&host, |this, _, event, cx| match event {
            HostEvent::SettingsPresented => {}
            HostEvent::Dismissed
            | HostEvent::ExecuteCommand(_, _)
            | HostEvent::OpenTicket(_)
            | HostEvent::OpenProjectFlyover(_)
            | HostEvent::OpenProjectManage(_)
            | HostEvent::OpenProjectTerrain(_)
            | HostEvent::OpenWorkshop(_)
            | HostEvent::OpenRecentChat(_, _, _)
            | HostEvent::OpenSession(_) => {
                this.pending_host_events.push(match event {
                    HostEvent::Dismissed => HostEvent::Dismissed,
                    HostEvent::ExecuteCommand(command, context) => HostEvent::ExecuteCommand(command, context.clone()),
                    HostEvent::OpenTicket(ticket) => HostEvent::OpenTicket(ticket.clone()),
                    HostEvent::OpenProjectFlyover(id) => HostEvent::OpenProjectFlyover(id.clone()),
                    HostEvent::OpenProjectManage(id) => HostEvent::OpenProjectManage(id.clone()),
                    HostEvent::OpenProjectTerrain(id) => HostEvent::OpenProjectTerrain(id.clone()),
                    HostEvent::OpenSession(id) => HostEvent::OpenSession(*id),
                    HostEvent::OpenRecentChat(id, generation, chat_generation) => {
                        HostEvent::OpenRecentChat(*id, *generation, *chat_generation)
                    }
                    HostEvent::OpenWorkshop(room) => HostEvent::OpenWorkshop(*room),
                    HostEvent::SettingsPresented => unreachable!(),
                    _ => unreachable!(),
                });
                cx.notify();
            }
            HostEvent::CelebrationPresented(number) => {
                this.acknowledge_bill(*number, cx);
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
            HostEvent::WorkspaceSelected(choice) => {
                this.pending_host_events
                    .push(HostEvent::WorkspaceSelected(*choice));
                cx.notify();
            }
        });
        let dashboard_events = cx.subscribe(&dashboard, |this, _, event, cx| {
            this.pending_dashboard_events.push(event.clone());
            cx.notify();
        });
        let chat_events = chat.as_ref().map(|chat| {
            cx.subscribe(chat, |this, _, event, cx| {
                this.pending_chat_events.push(match event {
                    ChatPageEvent::OpenProjectFlyover(id) => ChatPageEvent::OpenProjectFlyover(id.clone()),
                    ChatPageEvent::OpenTicketFlyover(id) => ChatPageEvent::OpenTicketFlyover(id.clone()),
                    ChatPageEvent::OpenDiscussSettings => ChatPageEvent::OpenDiscussSettings,
                    ChatPageEvent::TakeBack(id) => ChatPageEvent::TakeBack(*id),
                    ChatPageEvent::OpenTicket(ticket) => ChatPageEvent::OpenTicket(ticket.clone()),
                });
                cx.notify();
            })
        });
        Self {
            runtime_services: UserInterfaceRuntime {
                shell_state_writer,
                domains,
            },
            _discuss_events: events.discuss,
            _bus_events: events.bus,
            _gate_updates: gate_update_task,
            _terminal_settings: terminal_settings_task,
            _chat_events: chat_events,
            _dashboard_events: dashboard_events,
            dashboard,
            chat,
            ticket_page: None,
            project_view: None,
            terminal: None,
            status_bar: None,
            terminal_chrome: TerminalSettings::default(),
            workshop: None,
            myself: None,
            reports: None,
            terminal_page_changes: None,
            reports_page_changes: None,
            myself_events: None,
            workshop_events: None,
            last_collection: WorkspaceChoice::Machine,
            machine_place: (Workspace::Dashboard, CommandContext::None),
            machine_project_view: None,
            machine_project_events: None,
            machine_ticket_page: None,
            machine_ticket_events: None,
            project_view_events: None,
            ticket_page_events: None,
            ticket_session_inputs: None,
            project_chat_inputs: None,
            workspace,
            workspace_generation: 0,
            first_touch: FirstTouchScreen::Checking,
            launch_step: LaunchStep::Profile,
            provider_screen: None,
            welcome_screen: None,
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
            first_skill_bill: None,
            celebration_project: None,
            bill_read_generation: 0,
            bill_acknowledging: None,
            _host_events: host_events,
            workspace_focus_handle,
        }
    }

    pub(super) fn record_domain_event(&mut self, event: BusUpdate) {
        match event {
            BusUpdate::Lagged(count) => {
                if let Some(domains) = &self.runtime_services.domains {
                    domains.invalidate();
                }
                let missed = match self.domain_stream_status {
                    DomainStreamStatus::Incomplete { missed } => missed,
                    _ => 0,
                };
                self.domain_stream_status = DomainStreamStatus::Incomplete {
                    missed: missed.saturating_add(count),
                };
            }
            BusUpdate::Closed => {
                if let Some(domains) = &self.runtime_services.domains {
                    domains.invalidate();
                }
                self.domain_stream_status = DomainStreamStatus::Closed;
            }
            BusUpdate::Event(event) => {
                if matches!(
                    *event,
                    crate::utils::events::YachBroadcast::Project(_)
                        | crate::utils::events::YachBroadcast::Ticket(_)
                        | crate::utils::events::YachBroadcast::Gate(_)
                        | crate::utils::events::YachBroadcast::User(_)
                ) && let Some(domains) = &self.runtime_services.domains
                {
                    domains.invalidate();
                }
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
        let task = runtime.spawn(async move {
            crate::ticket::dispatch_get_ticket_detail(
                &domains.requests,
                crate::ticket::GetTicketDetailInput { ticket_id: read_id },
            )
            .await
        });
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
                    Ok(Ok(response)) if response.detail.view.ticket.project_id == project_id => {
                        *gate_controls = Some(crate::application_ui::commands::ticket::gate_controls(&response.detail));
                    }
                    _ => {
                        shell.gate_command_message = Some(crate::application_ui::labels::tickets_commands::LOAD_FAILED)
                    }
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

    pub(crate) fn open_machines_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.first_touch != FirstTouchScreen::Finished {
            return;
        }
        self.overlays
            .update(cx, |host, cx| host.show_machines_in_settings(cx));
        self.open_overlay(Overlay::ApplicationSettings, window, cx);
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

    /// Queues opening the project Terrain tab for the next render.
    pub(crate) fn open_project_terrain(&mut self, id: ProjectId, cx: &mut Context<Self>) {
        self.pending_host_events
            .push(HostEvent::OpenProjectTerrain(id));
        cx.notify();
    }

    /// Returns a harness-driven session to Yach, then reattaches the chat to it.
    pub(super) fn take_back_session(&mut self, id: corv::DiscussSessionId, cx: &mut Context<Self>) {
        let (Some(domains), Some(chat)) = (self.runtime_services.domains.clone(), self.chat.clone()) else {
            return;
        };
        let ticket = domains.ticket.clone();
        let task = domains.runtime.spawn(async move {
            ticket
                .take_back_session(crate::ticket::TakeBackSessionInput { session_id: id })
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

    pub(super) fn open_session_in_chat(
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

    pub(in crate::application_ui) fn take_pending_command_context(&mut self) -> Option<CommandContext> {
        self.pending_command_context.take()
    }

    pub(in crate::application_ui) fn binding_workspace(&self) -> BindingWorkspace {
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

    pub(super) fn refresh_bills(&mut self, cx: &mut Context<Self>) {
        let Some(domains) = self.runtime_services.domains.clone() else {
            return;
        };
        self.bill_read_generation = self.bill_read_generation.wrapping_add(1);
        let generation = self.bill_read_generation;
        let task = domains.runtime.spawn(async move {
            crate::user::dispatch_get_user_state(&domains.requests, crate::user::GetUserStateInput {}).await
        });
        cx.spawn(async move |shell, cx| {
            if let Ok(Ok(output)) = task.await {
                let _ = shell.update(cx, |shell, cx| {
                    if shell.bill_read_generation == generation {
                        // The persisted array is append-only; its index breaks timestamp ties.
                        shell.first_skill_bill = output
                            .state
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
                        shell.pending_bills = output
                            .state
                            .bills
                            .iter()
                            .filter(|bill| !bill.celebration_shown)
                            .cloned()
                            .collect();
                        shell.user_state = Some(output.state);
                        let visible = shell
                            .user_state
                            .as_ref()
                            .is_some_and(UserState::workshop_visible);
                        let unlocked = workshop_rooms(shell.user_state.as_ref());
                        shell
                            .overlays
                            .update(cx, |host, cx| host.set_workshop_visible(visible, cx));
                        if let Some(page) = shell.workshop.clone() {
                            page.update(cx, |page, cx| page.update_access(visible, unlocked, cx));
                        }
                        if let Some(page) = shell.ticket_page.clone() {
                            page.update(cx, |page, cx| page.set_workshop_visible(visible, cx));
                        }
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    fn acknowledge_bill(&mut self, number: BillNumber, cx: &mut Context<Self>) {
        let Some(domains) = self.runtime_services.domains.clone() else {
            return;
        };
        self.bill_acknowledging = Some(number);
        self.bill_read_generation = self.bill_read_generation.wrapping_add(1);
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

pub(super) fn workshop_rooms(state: Option<&UserState>) -> [bool; 5] {
    [
        crate::user::WorkshopRoom::Stages,
        crate::user::WorkshopRoom::Tasks,
        crate::user::WorkshopRoom::Publication,
        crate::user::WorkshopRoom::Context,
        crate::user::WorkshopRoom::Terrain,
    ]
    .map(|room| state.is_some_and(|state| state.room_unlocked(room)))
}

#[cfg(test)]
#[path = "view/tests.rs"]
mod test;
