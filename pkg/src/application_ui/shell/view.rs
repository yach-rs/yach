use std::{rc::Rc, sync::Arc};

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyView, App, AppContext as _, Context, Entity, FocusHandle, InteractiveElement as _, IntoElement, KeyDownEvent,
    MouseMoveEvent, ParentElement as _, Render, Styled as _, Subscription, Task, Window, div,
};

use super::super::adapters::keyboard::{EffectiveBindingProvider, init as keyboard_init, workspace_key_context};
use super::super::commands::{COMMANDS, CommandContext, dispatch_registered_command, validate_registry};
use super::super::overlays::{
    coordinator::{Overlay, UserInterfaceStatePersistence},
    manager::{HostEvent, OverlayManager},
    workspace_selector::WorkspaceChoice,
};
use super::super::theme::init as theme_init;
use super::passphrase_screen::{
    PassphraseEvent, PassphraseGate, PassphraseMode, PassphraseScreen, create_root_with, read_launch_gate,
    read_onboarding_gate, unlock_fido_with, unlock_root_with,
};
use super::provider_screen::{ProviderChoice, ProviderScreen, ProviderSelected, confirm_provider_choice};
use super::services::{
    EmbeddedChatInputs, LiveSettingsSurfaceFactory, UserInterfaceInputs, UserInterfaceRuntime, UserInterfaceSurfaces,
};
use super::workspace::Workspace;
use crate::application_runtime::{AssistantReadingSettings, ShellStateSettings, Workspace as BindingWorkspace};
use crate::application_ui::labels::diagnostics as labels;
use crate::application_ui::labels::first_touch as first_touch_labels;
use crate::bridges::{BusUpdate, DiscussBridge};
use crate::chat_ui::{ChatPage, ChatPageEvent};
use crate::dashboard_ui::{DashboardEvent, DeliveryDashboard};
use crate::ticket::{ProjectId, Ticket, TicketId};
use crate::ticket_ui::{ProjectTab, ProjectView, ProjectViewEvent, TicketPage, TicketPageEvent};
use crate::user::{Bill, BillNumber, MarkCelebrationShownInput};
use crate::utils::error::YachError;
use tokio::sync::watch;

pub(crate) struct YachUserInterface {
    pub(super) runtime_services: UserInterfaceRuntime,
    pub(super) overlays: Entity<OverlayManager>,
    pub(super) workspace: Workspace,
    pub(super) first_touch: FirstTouchScreen,
    pub(super) launch_step: LaunchStep,
    pub(super) provider_screen: Option<AnyView>,
    pub(super) welcome_screen: Option<AnyView>,
    pub(super) passphrase_screen: Option<AnyView>,
    passphrase_entity: Option<Entity<PassphraseScreen>>,
    passphrase_events: Option<Subscription>,
    passphrase_mode: Option<PassphraseMode>,
    provider_entity: Option<Entity<ProviderScreen>>,
    provider_events: Option<Subscription>,
    pub(super) command_context: CommandContext,
    pub(super) delivery: Entity<DeliveryDashboard>,
    pub(super) chat: Option<Entity<ChatPage>>,
    pub(super) ticket_page: Option<Entity<TicketPage>>,
    pub(super) project_view: Option<Entity<ProjectView>>,
    project_view_events: Option<Subscription>,
    ticket_page_events: Option<Subscription>,
    ticket_session_inputs: Option<(DiscussBridge, watch::Receiver<AssistantReadingSettings>)>,
    project_chat_inputs: Option<EmbeddedChatInputs>,
    welcome_session: Option<corv::DiscussSessionId>,
    welcome_bound: Option<corv::DiscussSessionId>,
    pub(super) welcome_provider: Option<String>,
    welcome_generation: u64,
    welcome_starting: bool,
    welcome_recording: bool,
    /// Welcome session whose provider connection is already durably recorded.
    welcome_connected: Option<corv::DiscussSessionId>,
    first_touch_read_generation: u64,
    pub(super) first_touch_error: Option<String>,
    first_touch_checking: bool,
    first_touch_dirty: bool,
    pending_first_touch_project: Option<ProjectId>,
    pub(super) workspace_focus_handle: FocusHandle,
    pub(super) shell_state: ShellStateSettings,
    pub(super) domain_stream_status: DomainStreamStatus,
    pub(crate) gate_command_message: Option<&'static str>,
    gate_controls_generation: u64,
    pub(crate) just_do_it: crate::ticket_ui::just_do_it::State,
    pub(crate) just_do_it_open: Option<TicketId>,

    _bus_events: Task<()>,
    _gate_updates: Task<()>,
    _host_events: Subscription,
    _dashboard_events: Subscription,
    _chat_events: Option<Subscription>,
    _discuss_events: Task<()>,

    initial_focus_scheduled: bool,
    pending_host_events: Vec<HostEvent>,
    pending_command_context: Option<CommandContext>,
    pending_dashboard_events: Vec<DashboardEvent>,
    pending_chat_events: Vec<ChatPageEvent>,
    pending_bills: Vec<Bill>,
    first_skill_bill: Option<BillNumber>,
    celebration_project: Option<ProjectId>,
    bill_read_generation: u64,
    bill_acknowledging: Option<BillNumber>,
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
            ChatPage::new(
                discuss.clone(),
                domains.runtime.clone(),
                domains.requests.clone(),
                assistant_reading.clone(),
                cx,
            )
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
        let delivery = cx.new(|cx| DeliveryDashboard::with_domains(domains.clone(), cx));
        let workspace = match boot_state.last_workspace {
            BindingWorkspace::Chat => Workspace::Chat,
            BindingWorkspace::Project => Workspace::Project,
            BindingWorkspace::Ticket => Workspace::Ticket,
            BindingWorkspace::Global | BindingWorkspace::Dashboard => Workspace::Dashboard,
        };
        let binding_workspace = match workspace {
            Workspace::Dashboard => BindingWorkspace::Dashboard,
            Workspace::Chat => BindingWorkspace::Chat,
            Workspace::Project => BindingWorkspace::Project,
            Workspace::Ticket => BindingWorkspace::Ticket,
            Workspace::Welcome => BindingWorkspace::Global,
        };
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
            | HostEvent::OpenSession(_) => {
                this.pending_host_events.push(match event {
                    HostEvent::Dismissed => HostEvent::Dismissed,
                    HostEvent::ExecuteCommand(command, context) => HostEvent::ExecuteCommand(command, context.clone()),
                    HostEvent::OpenTicket(ticket) => HostEvent::OpenTicket(ticket.clone()),
                    HostEvent::OpenProjectFlyover(id) => HostEvent::OpenProjectFlyover(id.clone()),
                    HostEvent::OpenProjectManage(id) => HostEvent::OpenProjectManage(id.clone()),
                    HostEvent::OpenSession(id) => HostEvent::OpenSession(*id),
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
        let dashboard_events = cx.subscribe(&delivery, |this, _, event, cx| {
            this.pending_dashboard_events.push(event.clone());
            cx.notify();
        });
        let chat_events = chat.as_ref().map(|chat| {
            cx.subscribe(chat, |this, _, event, cx| {
                this.pending_chat_events.push(match event {
                    ChatPageEvent::BackToDashboard => ChatPageEvent::BackToDashboard,
                    ChatPageEvent::OpenDiscussSettings => ChatPageEvent::OpenDiscussSettings,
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
            _chat_events: chat_events,
            _dashboard_events: dashboard_events,
            delivery,
            chat,
            ticket_page: None,
            project_view: None,
            project_view_events: None,
            ticket_page_events: None,
            ticket_session_inputs: None,
            project_chat_inputs: None,
            workspace,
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
            domain_stream_status: DomainStreamStatus::Current,
            gate_command_message: None,
            gate_controls_generation: 0,
            just_do_it: Default::default(),
            just_do_it_open: None,
            initial_focus_scheduled: false,
            pending_host_events: Vec::new(),
            pending_command_context: None,
            pending_dashboard_events: Vec::new(),
            pending_chat_events: Vec::new(),
            pending_bills: Vec::new(),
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
        if self.first_touch != FirstTouchScreen::Finished {
            return;
        }
        self.overlays
            .update(cx, |host, cx| host.open(overlay, window, cx));
        cx.notify();
    }

    pub(crate) fn current_overlay(&self, cx: &App) -> Option<Overlay> {
        self.overlays.read(cx).current()
    }

    pub(crate) fn toggle_overlay(&mut self, overlay: Overlay, window: &mut Window, cx: &mut Context<Self>) {
        if self.first_touch != FirstTouchScreen::Finished {
            return;
        }
        self.overlays
            .update(cx, |host, cx| host.toggle(overlay, window, cx));
        cx.notify();
    }

    pub(crate) fn dismiss_overlay(&mut self, cx: &mut Context<Self>) {
        self.overlays.update(cx, |host, cx| {
            host.dismiss();
            cx.notify();
        });
    }

    pub(crate) fn select_workspace(&mut self, workspace: Workspace, cx: &mut Context<Self>) {
        if self.first_touch != FirstTouchScreen::Finished && workspace != Workspace::Welcome {
            return;
        }
        let changed = self.workspace != workspace;
        if changed {
            self.workspace = workspace;
            if !matches!(workspace, Workspace::Project | Workspace::Ticket)
                || matches!(
                    (workspace, &self.command_context),
                    (Workspace::Project, CommandContext::Ticket { .. })
                )
            {
                self.command_context = CommandContext::None;
            }
        }
        let binding_workspace = match workspace {
            Workspace::Dashboard => BindingWorkspace::Dashboard,
            Workspace::Chat => BindingWorkspace::Chat,
            Workspace::Project => BindingWorkspace::Project,
            Workspace::Ticket => BindingWorkspace::Ticket,
            Workspace::Welcome => BindingWorkspace::Global,
        };
        let command_context = self.command_context.clone();
        self.overlays.update(cx, |host, cx| {
            host.set_workspace(binding_workspace);
            host.set_command_context(command_context, cx);
        });
        if changed && workspace != Workspace::Welcome {
            self.shell_state.last_workspace = binding_workspace;
            self.runtime_services
                .shell_state_writer
                .save(self.shell_state.clone());
        }
        cx.notify();
    }

    pub(crate) fn select_project_collection(&mut self, choice: WorkspaceChoice, cx: &mut Context<Self>) {
        let kind = match choice {
            WorkspaceChoice::Machine => crate::project::ProjectMachineKind::UserRepository,
            WorkspaceChoice::Agents => crate::project::ProjectMachineKind::YachAgent,
        };
        self.delivery
            .update(cx, |dashboard, cx| dashboard.set_machine_kind(kind, cx));
        self.overlays
            .update(cx, |host, cx| host.set_selector_choice(choice, cx));
        self.select_workspace(Workspace::Dashboard, cx);
    }

    /// Opens a Project workspace with its durable identity as command context.
    pub(crate) fn request_sonya(&mut self, request: SonyaRequest, window: &mut Window, cx: &mut Context<Self>) {
        let SonyaRequest::ShowEverything(project_id) = request;
        if !self
            .project_view
            .as_ref()
            .is_some_and(|view| view.read(cx).project_id() == &project_id)
        {
            self.open_project(project_id, window, cx);
        }
        if let Some(view) = &self.project_view {
            view.update(cx, |view, cx| {
                view.ask_sonya(
                    crate::application_ui::labels::project_view::SHOW_EVERYTHING_REQUEST.to_owned(),
                    cx,
                )
            });
        }
    }

    pub(crate) fn edit_project_caches(&mut self, project_id: ProjectId, window: &mut Window, cx: &mut Context<Self>) {
        if self.first_touch != FirstTouchScreen::Finished {
            return;
        }
        self.dismiss_overlay(cx);
        self.open_project(project_id.clone(), window, cx);
        if let Some(view) = &self.project_view
            && view.read(cx).project_id() == &project_id
        {
            view.update(cx, |view, cx| view.edit_caches(window, cx));
        }
    }

    pub(crate) fn open_project_records(&mut self, project_id: ProjectId, window: &mut Window, cx: &mut Context<Self>) {
        if self.first_touch != FirstTouchScreen::Finished {
            return;
        }
        self.dismiss_overlay(cx);
        self.open_project(project_id.clone(), window, cx);
        if let Some(view) = &self.project_view
            && view.read(cx).project_id() == &project_id
        {
            view.update(cx, |view, cx| view.open_records(cx));
        }
    }

    pub(crate) fn open_project(&mut self, project_id: ProjectId, window: &mut Window, cx: &mut Context<Self>) {
        let reuse = self
            .project_view
            .as_ref()
            .is_some_and(|view| view.read(cx).project_id() == &project_id);
        if !reuse && let Some(domains) = self.runtime_services.domains.clone() {
            let inputs = self.project_chat_inputs.clone();
            let view = cx.new(|cx| ProjectView::new(project_id.clone(), domains, inputs, None, window, cx));
            let events = cx.subscribe(&view, |shell, _, event, cx| {
                match event {
                    ProjectViewEvent::Dashboard => shell.select_workspace(Workspace::Dashboard, cx),
                    ProjectViewEvent::Commands => shell
                        .pending_dashboard_events
                        .push(DashboardEvent::OpenCommandPalette),
                    ProjectViewEvent::OpenTicket(id) => shell
                        .pending_dashboard_events
                        .push(DashboardEvent::OpenTicket(id.clone())),
                    ProjectViewEvent::ExecuteCommand(id, context) => shell
                        .pending_host_events
                        .push(HostEvent::ExecuteCommand(id, context.clone())),
                    ProjectViewEvent::ShowEverything(project_id) => {
                        shell.pending_host_events.push(HostEvent::ExecuteCommand(
                            crate::application_ui::commands::SHOW_EVERYTHING_ID,
                            CommandContext::Project(project_id.clone()),
                        ))
                    }
                }
                cx.notify();
            });
            self.project_view = Some(view);
            self.project_view_events = Some(events);
        }
        self.command_context = CommandContext::Project(project_id);
        self.select_workspace(Workspace::Project, cx);
    }

    /// Opens a Ticket workspace using identities from its durable Ticket record.
    pub(crate) fn open_ticket(&mut self, ticket: &Ticket, window: &mut Window, cx: &mut Context<Self>) {
        if let (Some(domains), Some((bridge, reading))) = (
            self.runtime_services.domains.clone(),
            self.ticket_session_inputs.clone(),
        ) {
            let config_dir = self
                .project_chat_inputs
                .as_ref()
                .map(|inputs| inputs.config_dir.clone());
            let page =
                cx.new(|cx| TicketPage::new(ticket.id.clone(), domains, bridge, reading, config_dir, window, cx));
            let subscription = cx.subscribe(&page, move |shell, _, event, cx| match event {
                TicketPageEvent::Dashboard => shell.select_workspace(Workspace::Dashboard, cx),
                TicketPageEvent::Commands => {
                    shell
                        .pending_dashboard_events
                        .push(DashboardEvent::OpenCommandPalette);
                    cx.notify();
                }
                TicketPageEvent::ExecuteCommand(id, context) => {
                    shell
                        .pending_host_events
                        .push(HostEvent::ExecuteCommand(id, context.clone()));
                    cx.notify();
                }
                TicketPageEvent::OpenSession(id) => {
                    shell.open_review_session(*id, cx);
                }
                TicketPageEvent::OpenProject(id) => {
                    shell
                        .pending_host_events
                        .push(HostEvent::OpenProjectFlyover(id.clone()));
                    cx.notify();
                }
            });
            self.ticket_page = Some(page);
            self.ticket_page_events = Some(subscription);
        }
        self.command_context = CommandContext::Ticket {
            ticket_id: ticket.id.clone(),
            project_id: ticket.project_id.clone(),
            gate_controls: None,
        };
        self.select_workspace(Workspace::Ticket, cx);
        self.refresh_gate_controls(cx);
    }

    pub(crate) fn command_context(&self) -> CommandContext {
        self.command_context.clone()
    }

    pub(crate) fn open_review_session(&mut self, id: corv::DiscussSessionId, cx: &mut Context<Self>) {
        if let Some(chat) = self.chat.clone() {
            chat.update(cx, |chat, cx| chat.open_existing_session(id, cx));
            self.select_workspace(Workspace::Chat, cx);
        }
    }

    pub(crate) fn focus_ticket_review(&mut self, cx: &mut Context<Self>) {
        if let Some(page) = &self.ticket_page {
            page.update(cx, |page, cx| page.focus_review(cx));
        }
    }

    pub(in crate::application_ui) fn take_pending_command_context(&mut self) -> Option<CommandContext> {
        self.pending_command_context.take()
    }

    pub(in crate::application_ui) fn binding_workspace(&self) -> BindingWorkspace {
        match self.workspace {
            Workspace::Dashboard => BindingWorkspace::Dashboard,
            Workspace::Chat => BindingWorkspace::Chat,
            Workspace::Project => BindingWorkspace::Project,
            Workspace::Ticket => BindingWorkspace::Ticket,
            Workspace::Welcome => BindingWorkspace::Global,
        }
    }

    pub(crate) fn back_to_project(&mut self, project_id: ProjectId, window: &mut Window, cx: &mut Context<Self>) {
        self.open_project(project_id, window, cx);
    }

    pub(crate) fn open_project_flyover(&mut self, project_id: ProjectId, window: &mut Window, cx: &mut Context<Self>) {
        self.overlays
            .update(cx, |host, cx| host.open_project_flyover(project_id, window, cx));
        cx.notify();
    }

    /// Shared implementation for the registered command and dashboard navigator entry.
    pub(crate) fn start_new_session(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.select_workspace(Workspace::Chat, cx);
        if let Some(chat) = &self.chat {
            chat.update(cx, |chat, cx| chat.start_new_session_action(window, cx));
        }
    }

    /// Re-read progress after provider connection or welcome completion.
    pub(crate) fn refresh_first_touch(&mut self, cx: &mut Context<Self>) {
        let Some(domains) = self.runtime_services.domains.clone() else {
            self.first_touch = FirstTouchScreen::Failed;
            cx.notify();
            return;
        };
        self.first_touch_read_generation = self.first_touch_read_generation.wrapping_add(1);
        self.launch_step = LaunchStep::Profile;
        let generation = self.first_touch_read_generation;
        let runtime = domains.runtime.clone();
        let task = runtime.spawn(async move {
            crate::user::dispatch_get_user_state(&domains.requests, crate::user::GetUserStateInput {}).await
        });
        cx.spawn(async move |shell, cx| {
            let result = task.await;
            let _ = shell.update(cx, |shell, cx| {
                if shell.first_touch_read_generation != generation {
                    return;
                }
                match result {
                    Ok(Ok(output)) if output.state.first_touch.finished => {
                        shell.launch_step = LaunchStep::Keys;
                        shell.welcome_generation = shell.welcome_generation.wrapping_add(1);
                        shell.gate_launch(cx);
                        return;
                    }
                    Ok(Ok(output)) => {
                        let state = output.state;
                        shell.launch_step = LaunchStep::Keys;
                        shell.welcome_connected = state
                            .first_touch
                            .welcome_session_id
                            .filter(|_| state.first_touch.provider_connected);
                        let established = state.first_touch.existing_profile_observed
                            || state.first_touch.provider_connected
                            || state.first_touch.welcome_session_id.is_some()
                            || state.first_touch.project_id.is_some()
                            || state.identity_collected
                            || state.display_name.is_some()
                            || state.avatar_letter.is_some()
                            || !state.bills.is_empty()
                            || !state.unlocked_views.is_empty()
                            || !state.visited_views.is_empty();
                        match state.first_touch.selected_provider {
                            Some(provider) => shell.gate_onboarding(provider, established, cx),
                            None => {
                                shell.welcome_generation = shell.welcome_generation.wrapping_add(1);
                                shell.welcome_provider = None;
                                shell.welcome_session = None;
                                shell.welcome_starting = false;
                                shell.install_provider_screen(None, cx);
                                shell.first_touch = FirstTouchScreen::Provider;
                            }
                        }
                    }
                    _ => shell.first_touch = FirstTouchScreen::Failed,
                }
                if shell.first_touch == FirstTouchScreen::Welcome {
                    shell.workspace = Workspace::Welcome;
                    shell.check_first_touch_completion(cx);
                } else if shell.first_touch == FirstTouchScreen::Finished && shell.workspace == Workspace::Welcome {
                    shell.workspace = Workspace::Dashboard;
                }
                if shell.first_touch == FirstTouchScreen::Finished {
                    shell.refresh_bills(cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Asks the onboarding password question before the welcome session can start.
    fn gate_onboarding(&mut self, provider: String, established: bool, cx: &mut Context<Self>) {
        if self.welcome_provider.as_deref() == Some(provider.as_str())
            && (self.welcome_starting || self.welcome_session.is_some())
        {
            return;
        }
        let Some(domains) = self.runtime_services.domains.clone() else {
            self.first_touch = FirstTouchScreen::Failed;
            cx.notify();
            return;
        };
        let generation = self.first_touch_read_generation;
        let runtime = domains.runtime.clone();
        let task = runtime.spawn(async move { read_onboarding_gate(&domains, established).await });
        cx.spawn(async move |shell, cx| {
            let gate = task.await.unwrap_or(PassphraseGate::Unavailable);
            let _ = shell.update(cx, |shell, cx| {
                if shell.first_touch_read_generation == generation {
                    shell.apply_onboarding_gate(gate, provider, cx);
                }
            });
        })
        .detach();
    }

    /// Finished users are asked for a password only when a locked root must be unlocked at launch.
    fn gate_launch(&mut self, cx: &mut Context<Self>) {
        let Some(domains) = self.runtime_services.domains.clone() else {
            self.first_touch = FirstTouchScreen::Failed;
            cx.notify();
            return;
        };
        let generation = self.first_touch_read_generation;
        let runtime = domains.runtime.clone();
        let task = runtime.spawn(async move { read_launch_gate(&domains).await });
        cx.spawn(async move |shell, cx| {
            let gate = task.await.unwrap_or(PassphraseGate::Unavailable);
            let _ = shell.update(cx, |shell, cx| {
                if shell.first_touch_read_generation != generation {
                    return;
                }
                match gate {
                    PassphraseGate::Ask(mode) => shell.show_passphrase(mode, cx),
                    PassphraseGate::Proceed => shell.finish_launch(cx),
                    PassphraseGate::Unavailable => {
                        shell.first_touch_error = Some(first_touch_labels::PASSPHRASE_STATUS_UNAVAILABLE.to_owned());
                        shell.first_touch = FirstTouchScreen::Failed;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn apply_onboarding_gate(&mut self, gate: PassphraseGate, provider: String, cx: &mut Context<Self>) {
        match gate {
            PassphraseGate::Proceed => {
                self.clear_passphrase();
                self.start_welcome(provider, cx);
            }
            PassphraseGate::Ask(mode) => self.show_passphrase(mode, cx),
            PassphraseGate::Unavailable => {
                self.first_touch_error = Some(first_touch_labels::PASSPHRASE_STATUS_UNAVAILABLE.to_owned());
                self.first_touch = FirstTouchScreen::Failed;
            }
        }
        cx.notify();
    }

    /// Shows the password screen once; a re-read that asks the same question keeps typed input.
    fn show_passphrase(&mut self, mode: PassphraseMode, cx: &mut Context<Self>) {
        if self.first_touch == FirstTouchScreen::Passphrase && self.passphrase_entity.is_some() {
            return;
        }
        self.passphrase_mode = Some(mode);
        self.first_touch = FirstTouchScreen::Passphrase;
        cx.notify();
    }

    fn clear_passphrase(&mut self) {
        self.passphrase_mode = None;
        self.passphrase_screen = None;
        self.passphrase_entity = None;
        self.passphrase_events = None;
    }

    fn finish_launch(&mut self, cx: &mut Context<Self>) {
        self.clear_passphrase();
        self.first_touch = FirstTouchScreen::Finished;
        if self.workspace == Workspace::Welcome {
            self.workspace = Workspace::Dashboard;
        }
        self.refresh_bills(cx);
    }

    /// Runs the root operation on the Tokio runtime; success re-reads authoritative state before continuing.
    fn handle_passphrase(&mut self, event: PassphraseEvent, cx: &mut Context<Self>) {
        let Some(domains) = self.runtime_services.domains.clone() else {
            return;
        };
        let runtime = domains.runtime.clone();
        let task = runtime.spawn(async move {
            match event {
                PassphraseEvent::Create(passphrase) => create_root_with(&domains, passphrase).await,
                PassphraseEvent::Unlock(passphrase) => unlock_root_with(&domains, passphrase).await,
                PassphraseEvent::UnlockFido(id, pin) => unlock_fido_with(&domains, id, pin).await,
            }
        });
        cx.spawn(async move |shell, cx| {
            let result = task.await;
            let _ = shell.update(cx, |shell, cx| match result {
                Ok(Ok(())) => {
                    shell.clear_passphrase();
                    shell.refresh_first_touch(cx);
                }
                Ok(Err(error)) => shell.fail_passphrase(error.to_string(), cx),
                Err(_) => shell.fail_passphrase(first_touch_labels::PASSPHRASE_FAILED.to_owned(), cx),
            });
        })
        .detach();
    }

    fn fail_passphrase(&mut self, message: String, cx: &mut Context<Self>) {
        if let Some(screen) = self.passphrase_entity.clone() {
            screen.update(cx, |screen, cx| screen.fail(message, cx));
        }
    }

    fn start_welcome(&mut self, provider: String, cx: &mut Context<Self>) {
        if self.welcome_provider.as_deref() == Some(provider.as_str())
            && (self.welcome_starting || self.welcome_session.is_some())
        {
            return;
        }
        let (Some(domains), Some(inputs)) = (self.runtime_services.domains.clone(), self.project_chat_inputs.clone())
        else {
            self.first_touch = FirstTouchScreen::Failed;
            return;
        };
        self.welcome_generation = self.welcome_generation.wrapping_add(1);
        self.first_touch_error = None;
        let generation = self.welcome_generation;
        self.welcome_provider = Some(provider.clone());
        self.welcome_session = None;
        self.welcome_screen = None;
        self.welcome_bound = None;
        self.welcome_starting = true;
        self.welcome_recording = false;
        self.first_touch = FirstTouchScreen::Checking;
        self.launch_step = LaunchStep::Sonya;
        let task = domains.runtime.spawn(async move {
            crate::project::bootstrap_nudges(&inputs.config_dir, &domains.requests, &provider).await?;
            let id = crate::project::ensure_welcome_session(
                &inputs.config_dir,
                &domains.requests,
                &provider,
                &corv::SessionLaunchConfig::default(),
            )
            .await?;
            crate::user::dispatch_record_welcome_session(
                &domains.requests,
                crate::user::RecordWelcomeSessionInput {
                    provider: provider.clone(),
                    welcome_session_id: id,
                },
            )
            .await?;
            Ok::<_, YachError>((provider, id))
        });
        cx.spawn(async move |shell, cx| {
            let result = task.await;
            let _ = shell.update(cx, |shell, cx| {
                if shell.welcome_generation != generation {
                    return;
                }
                shell.welcome_starting = false;
                match result {
                    Ok(Ok((provider, id))) if shell.welcome_provider.as_deref() == Some(provider.as_str()) => {
                        shell.welcome_session = Some(id);
                        shell.launch_step = LaunchStep::WelcomeChat;
                        shell.welcome_bridge_changed(cx);
                    }
                    Ok(Err(error)) => {
                        shell.first_touch_error = Some(error.to_string());
                        shell.welcome_provider = None;
                        shell.first_touch = FirstTouchScreen::Failed;
                    }
                    _ => {
                        shell.welcome_provider = None;
                        shell.first_touch = FirstTouchScreen::Failed;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn welcome_bridge_changed(&mut self, cx: &mut Context<Self>) {
        let (Some(id), Some(provider), Some(inputs), Some(domains)) = (
            self.welcome_session,
            self.welcome_provider.clone(),
            self.project_chat_inputs.clone(),
            self.runtime_services.domains.clone(),
        ) else {
            return;
        };
        if matches!(self.first_touch, FirstTouchScreen::Finished | FirstTouchScreen::Welcome) || self.welcome_recording
        {
            return;
        }
        // Corv broadcasts SessionReady only for a new session; a welcome session restored at
        // launch never repeats it, so a connection already recorded for this session stands.
        if self.welcome_connected == Some(id) {
            self.first_touch = FirstTouchScreen::Welcome;
            self.workspace = Workspace::Welcome;
            self.check_first_touch_completion(cx);
            cx.notify();
            return;
        }
        let Ok(snapshot) = inputs.bridge.snapshot() else {
            self.first_touch = FirstTouchScreen::Failed;
            cx.notify();
            return;
        };
        let Some(session) = snapshot.sessions.iter().find(|session| session.id == id) else {
            return;
        };
        if session.connection_failed() {
            self.first_touch_error = session.command_error.clone();
            self.welcome_provider = None;
            self.welcome_session = None;
            self.first_touch = FirstTouchScreen::Failed;
            cx.notify();
            return;
        }
        if !session.is_ready() || !session.ready_broadcast {
            return;
        }
        let generation = self.welcome_generation;
        self.welcome_recording = true;
        let task = domains.runtime.spawn(async move {
            crate::user::dispatch_record_provider_connected(
                &domains.requests,
                crate::user::RecordProviderConnectedInput {
                    provider,
                    welcome_session_id: id,
                },
            )
            .await
        });
        cx.spawn(async move |shell, cx| {
            let result = task.await;
            let _ = shell.update(cx, |shell, cx| {
                if shell.welcome_generation != generation || shell.welcome_session != Some(id) {
                    return;
                }
                shell.welcome_recording = false;
                if matches!(result, Ok(Ok(_))) {
                    shell.first_touch = FirstTouchScreen::Welcome;
                    shell.workspace = Workspace::Welcome;
                    shell.check_first_touch_completion(cx);
                } else {
                    shell.welcome_provider = None;
                    shell.welcome_session = None;
                    shell.first_touch = FirstTouchScreen::Failed;
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn retry_first_touch(&mut self, cx: &mut Context<Self>) {
        self.welcome_generation = self.welcome_generation.wrapping_add(1);
        self.first_touch_read_generation = self.first_touch_read_generation.wrapping_add(1);
        self.welcome_starting = false;
        self.welcome_recording = false;
        self.welcome_provider = None;
        self.welcome_session = None;
        self.welcome_bound = None;
        self.welcome_screen = None;
        self.first_touch = FirstTouchScreen::Checking;
        self.refresh_first_touch(cx);
        cx.notify();
    }

    /// Leave a failed connection for provider setup; pending attempts are invalidated by generation.
    pub(super) fn return_to_provider_setup(&mut self, cx: &mut Context<Self>) {
        if self.runtime_services.domains.is_none() {
            return;
        }
        self.welcome_generation = self.welcome_generation.wrapping_add(1);
        self.first_touch_read_generation = self.first_touch_read_generation.wrapping_add(1);
        self.welcome_starting = false;
        self.welcome_recording = false;
        self.welcome_provider = None;
        self.welcome_session = None;
        self.welcome_bound = None;
        self.welcome_screen = None;
        self.welcome_connected = None;
        self.first_touch_error = None;
        self.install_provider_screen(None, cx);
        self.first_touch = FirstTouchScreen::Provider;
        cx.notify();
    }

    fn check_first_touch_completion(&mut self, cx: &mut Context<Self>) {
        if self.first_touch_checking {
            self.first_touch_dirty = true;
            return;
        }
        let (Some(domains), Some(inputs)) = (self.runtime_services.domains.clone(), self.project_chat_inputs.clone())
        else {
            return;
        };
        self.first_touch_checking = true;
        let runtime = domains.runtime.clone();
        let task = runtime.spawn(async move { super::welcome_screen::complete_first_touch(&domains, &inputs).await });
        cx.spawn(async move |shell, cx| {
            let result = task.await;
            let _ = shell.update(cx, |shell, cx| {
                shell.first_touch_checking = false;
                match result {
                    Ok(Ok(Some(project))) => {
                        shell.first_touch_error = None;
                        shell.pending_first_touch_project = Some(project);
                        shell.first_touch = FirstTouchScreen::Finished;
                    }
                    Ok(Ok(None)) => {
                        shell.first_touch_error = None;
                        if std::mem::take(&mut shell.first_touch_dirty)
                            && shell.first_touch == FirstTouchScreen::Welcome
                        {
                            shell.check_first_touch_completion(cx);
                        }
                    }
                    Ok(Err(error)) => {
                        shell.first_touch_error = Some(error.to_string());
                        shell.first_touch = FirstTouchScreen::Failed;
                    }
                    Err(_) => {
                        shell.first_touch_error = None;
                        shell.first_touch = FirstTouchScreen::Failed;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn refresh_bills(&mut self, cx: &mut Context<Self>) {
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
                            .filter(|(_, bill)| bill.number != BillNumber::Bill01)
                            .min_by_key(|(index, bill)| (bill.earned_at, *index))
                            .map(|(_, bill)| bill.number);
                        shell.pending_bills = output
                            .state
                            .bills
                            .into_iter()
                            .filter(|bill| !bill.celebration_shown)
                            .collect();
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

    fn install_provider_screen(&mut self, selected: Option<String>, cx: &mut Context<Self>) {
        if let Some(screen) = &self.provider_entity {
            screen.update(cx, |screen, cx| screen.set_selected_provider(selected, cx));
            return;
        }
        let Some(domains) = self.runtime_services.domains.clone() else {
            return;
        };
        let screen = cx.new(|cx| ProviderScreen::new(domains.runtime.clone(), domains.requests.clone(), selected, cx));
        let events = cx.subscribe(&screen, |shell, screen, event: &ProviderSelected, cx| {
            let Some(domains) = shell.runtime_services.domains.clone() else {
                return;
            };
            let selection_generation = shell.first_touch_read_generation;
            let choice = event.clone();
            screen.update(cx, |screen, cx| screen.set_saving(cx));
            let task = domains
                .runtime
                .spawn(async move { confirm_provider_choice(&domains.requests, choice).await });
            let screen = screen.clone();
            cx.spawn(async move |shell, cx| {
                let ProviderChoice { confirmed, failures } = task.await.unwrap_or(ProviderChoice {
                    confirmed: None,
                    failures: Vec::new(),
                });
                screen.update(cx, |screen, cx| {
                    if let Some(key) = confirmed.as_ref() {
                        screen.set_selected_provider(Some(key.clone()), cx);
                    }
                    screen.finish_choice(confirmed.is_some(), failures, cx);
                });
                if confirmed.is_some() {
                    let _ = shell.update(cx, |shell, cx| {
                        if shell.first_touch_read_generation != selection_generation {
                            return;
                        }
                        shell.first_touch = FirstTouchScreen::Checking;
                        shell.refresh_first_touch(cx);
                        cx.notify();
                    });
                }
            })
            .detach();
        });
        self.set_first_touch_surfaces(screen.clone().into(), self.welcome_screen.clone(), cx);
        self.provider_entity = Some(screen);
        self.provider_events = Some(events);
    }

    /// Install retained first-touch surfaces; their owners refresh progress after durable writes.
    pub(crate) fn set_first_touch_surfaces(
        &mut self,
        provider: AnyView,
        welcome: Option<AnyView>,
        cx: &mut Context<Self>,
    ) {
        self.provider_screen = Some(provider);
        self.welcome_screen = welcome;
        cx.notify();
    }
}

impl Render for YachUserInterface {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.welcome_session.is_some()
            && self.welcome_session != self.welcome_bound
            && let (Some(id), Some(domains), Some(inputs)) = (
                self.welcome_session,
                self.runtime_services.domains.clone(),
                self.project_chat_inputs.clone(),
            )
        {
            let welcome = cx.new(|cx| {
                super::welcome_screen::WelcomeScreen::new(id, inputs.bridge, &domains, inputs.reading, window, cx)
            });
            self.welcome_screen = Some(welcome.into());
            self.welcome_bound = Some(id);
        }
        if let Some(mode) = self.passphrase_mode.take() {
            let screen = cx.new(|cx| PassphraseScreen::new(mode, window, cx));
            let events = cx.subscribe(&screen, |shell, _, event: &PassphraseEvent, cx| {
                shell.handle_passphrase(event.clone(), cx)
            });
            self.passphrase_screen = Some(screen.clone().into());
            self.passphrase_entity = Some(screen);
            self.passphrase_events = Some(events);
        }
        if let Some(project_id) = self.pending_first_touch_project.take() {
            self.open_project(project_id, window, cx);
            if let Some(project) = &self.project_view {
                project.update(cx, |project, cx| project.open_tab(ProjectTab::Manage, cx));
            }
        }
        crate::ticket_ui::just_do_it::sync_dialog(self, window, cx);
        if let Some(ticket) = self.just_do_it_open.take() {
            self.overlays
                .update(cx, |host, cx| host.open_ticket_flyover(ticket, window, cx));
        }
        if !self.initial_focus_scheduled && !self.overlays.read(cx).has_overlay() && window.focused(cx).is_none() {
            self.initial_focus_scheduled = true;
            window.focus(&self.workspace_focus_handle, cx);
        }
        let host_events = std::mem::take(&mut self.pending_host_events);
        let dashboard_events = std::mem::take(&mut self.pending_dashboard_events);
        let chat_events = std::mem::take(&mut self.pending_chat_events);
        for event in host_events {
            match event {
                HostEvent::Dismissed => {
                    if window.focused(cx).is_none() {
                        window.focus(&self.workspace_focus_handle, cx);
                    }
                }
                HostEvent::ExecuteCommand(command_id, context) => {
                    self.pending_command_context = Some(context.clone());
                    if !dispatch_registered_command(command_id, window, cx) {
                        self.pending_command_context = None;
                    }
                }
                HostEvent::SettingsPresented => {}
                HostEvent::OpenTicket(ticket) => self.open_ticket(&ticket, window, cx),
                HostEvent::OpenProjectFlyover(id) => self.open_project_flyover(id, window, cx),
                HostEvent::OpenProjectManage(id) => {
                    self.open_project(id, window, cx);
                    if let Some(project) = &self.project_view {
                        project.update(cx, |project, cx| project.open_tab(ProjectTab::Manage, cx));
                    }
                }
                HostEvent::OpenSession(id) => {
                    self.open_review_session(id, cx);
                }
                HostEvent::CelebrationPresented(_) => {}
                HostEvent::WorkspaceSelected(choice) => self.select_project_collection(choice, cx),
                HostEvent::CelebrationOpen(number) => {
                    let id = self.celebration_project.take();
                    if let Some(id) = id {
                        self.open_project(id, window, cx);
                        if let Some(project) = &self.project_view {
                            project.update(cx, |project, cx| project.open_tab(bill_tab(number), cx));
                        }
                    }
                }
                HostEvent::CelebrationSonya => {
                    let id = self.celebration_project.take();
                    if let Some(id) = id {
                        self.open_project(id, window, cx);
                        if let Some(project) = &self.project_view {
                            project.update(cx, |project, cx| project.open_tab(ProjectTab::Manage, cx));
                        }
                    } else {
                        self.select_workspace(Workspace::Chat, cx);
                    }
                }
            }
        }
        for event in dashboard_events {
            match event {
                DashboardEvent::OpenProject(project) => self.open_project(project, window, cx),
                DashboardEvent::MoveHere(project) => {
                    self.pending_command_context = Some(CommandContext::Project(project));
                    if !dispatch_registered_command("yach.project.move-here", window, cx) {
                        self.pending_command_context = None;
                    }
                }
                DashboardEvent::OpenTicket(ticket) => {
                    self.overlays
                        .update(cx, |host, cx| host.open_ticket_flyover(ticket, window, cx));
                    cx.notify();
                }
                DashboardEvent::StartNewSessionRequested => {
                    dispatch_registered_command(crate::application_ui::commands::just_do_it::ID, window, cx);
                }
                DashboardEvent::OpenCommandPalette => self.toggle_overlay(Overlay::CommandPalette, window, cx),
            }
        }
        for event in chat_events {
            match event {
                ChatPageEvent::BackToDashboard => self.select_workspace(Workspace::Dashboard, cx),
                ChatPageEvent::OpenDiscussSettings => self.open_overlay(Overlay::ApplicationSettings, window, cx),
            }
        }
        if self.first_touch == FirstTouchScreen::Finished
            && self.bill_acknowledging.is_none()
            && !self.overlays.read(cx).has_overlay()
        {
            let project = self.command_context.project_id().cloned().or_else(|| {
                self.project_view
                    .as_ref()
                    .map(|view| view.read(cx).project_id().clone())
            });
            let bill = self
                .pending_bills
                .iter()
                .find(|bill| {
                    !(self.workspace == Workspace::Project
                        && self
                            .project_view
                            .as_ref()
                            .is_some_and(|view| view.read(cx).current_tab() == bill_tab(bill.number)))
                })
                .cloned();
            if let (Some(bill), Some(project)) = (bill, project) {
                let turns_on_now = self.first_skill_bill == Some(bill.number);
                self.celebration_project = Some(project);
                self.overlays
                    .update(cx, |host, cx| host.show_celebration(bill, turns_on_now, window, cx));
            }
        }
        let scope = match self.workspace {
            Workspace::Dashboard => BindingWorkspace::Dashboard,
            Workspace::Chat => BindingWorkspace::Chat,
            Workspace::Project => BindingWorkspace::Project,
            Workspace::Ticket => BindingWorkspace::Ticket,
            Workspace::Welcome => BindingWorkspace::Global,
        };
        let input_scope = if self.overlays.read(cx).has_overlay() {
            BindingWorkspace::Global
        } else {
            scope
        };

        let workspace_visible = match self.overlays.read(cx).current() {
            None | Some(Overlay::CommandPalette) => true,
            Some(Overlay::ApplicationSettings | Overlay::KeyboardShortcuts | Overlay::Celebration) => false,
            Some(
                Overlay::TopbarMenu | Overlay::TicketFlyover | Overlay::ProjectFlyover | Overlay::WorkspaceSelector,
            ) => true,
        };

        let view = self.workspace_view(cx);
        let root = div()
            .size_full()
            .key_context(workspace_key_context(BindingWorkspace::Global))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                this.overlays
                    .update(cx, |host, cx| host.handle_key_down(event, window, cx));
            }))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, window, cx| {
                this.overlays
                    .update(cx, |host, cx| host.update_pointer(event.position, window, cx));
            }))
            .on_mouse_exit(cx.listener(|this, _, window, cx| {
                this.overlays.update(cx, |host, cx| {
                    host.update_pointer(gpui::point(gpui::px(-1.0), gpui::px(-1.0)), window, cx)
                });
            }))
            .child(
                div()
                    .size_full()
                    .key_context(workspace_key_context(input_scope))
                    .track_focus(&self.workspace_focus_handle)
                    .when(workspace_visible, |this| this.child(view)),
            )
            .when(
                !matches!(self.domain_stream_status, DomainStreamStatus::Current),
                |root| {
                    let message = match self.domain_stream_status {
                        DomainStreamStatus::Incomplete { .. } => labels::DOMAIN_UPDATES_INCOMPLETE,
                        DomainStreamStatus::Closed => labels::DOMAIN_UPDATES_CLOSED,
                        DomainStreamStatus::Current => unreachable!(),
                    };
                    root.child(div().absolute().top_0().right_0().child(message))
                },
            )
            .when_some(self.gate_command_message, |root, message| {
                root.child(div().absolute().top_0().left_0().child(message))
            })
            .when(self.first_touch == FirstTouchScreen::Finished, |root| {
                root.child(self.overlays.clone())
            });

        if self.first_touch == FirstTouchScreen::Finished {
            COMMANDS
                .iter()
                .fold(root, |root, command| command.install_handler(root, cx))
        } else {
            root
        }
    }
}

fn bill_tab(number: BillNumber) -> ProjectTab {
    match number {
        BillNumber::Bill01 => ProjectTab::Flows,
        BillNumber::Bill02s => ProjectTab::Context,
        BillNumber::Bill02r => ProjectTab::River,
        BillNumber::Bill02c => ProjectTab::Terrain,
    }
}

#[cfg(test)]
mod test {
    use std::{future, sync::Arc};

    use gpui::{
        App, AppContext as _, Context, Entity, IntoElement, Modifiers, Point, Render, Styled as _, TestAppContext,
        VisualContext as _, Window, div,
    };

    use crate::{
        application_runtime::{
            AppearanceSettings, KeybindingOverridesSettings, ShellStateSettings, Workspace as BindingWorkspace,
        },
        config_ui::{ApplicationSettings, KeyboardShortcuts},
    };

    use super::super::super::overlays::coordinator::{OVERLAY_TRANSITION_DURATION, UserInterfaceStatePersistence};
    use super::super::services::{SettingsSurfaceClose, UserInterfaceEventTasks, UserInterfaceSurfaces};
    use super::*;
    use crate::project::{ProjectDomain, ProjectRequest, ProjectRequestPayload, ProjectResponse};
    use crate::ticket::{TicketDomain, TicketRequest, TicketRequestPayload, TicketResponse};
    use crate::user::{UserDomain, UserRequest, UserRequestPayload, UserResponse, UserState};
    use aves::{auth::Jwt, bus::BusRpcContext, utils::test_support::MockBus};

    fn completed_user() -> UserState {
        let mut state = UserState::default();
        state.first_touch.finished = true;
        state
    }

    fn test_domains() -> (tokio::runtime::Runtime, super::super::services::DomainServices) {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("test runtime should start");
        let (sender, mut bus) = MockBus::new(16);
        let requests = BusRpcContext::authenticated(sender, Jwt::from_opaque("test-jwt".to_owned()));
        let domains = super::super::services::DomainServices::for_test(requests, runtime.handle().clone());
        runtime.spawn(async move {
            while let Some(envelope) = bus.recv_request().await {
                if envelope.test_target() == std::any::TypeId::of::<UserDomain>() {
                    let request = envelope
                        .test_downcast::<UserRequest>()
                        .unwrap_or_else(|_| panic!("expected user request"));
                    assert!(matches!(request.payload, UserRequestPayload::GetUserState));
                    let _ = request.reply_to.send(Ok(UserResponse::UserStateRead {
                        state: completed_user(),
                    }));
                } else if envelope.test_target() == std::any::TypeId::of::<ProjectDomain>() {
                    let request = envelope
                        .test_downcast::<ProjectRequest>()
                        .unwrap_or_else(|_| panic!("expected project request"));
                    assert!(matches!(request.payload, ProjectRequestPayload::ListProjects));
                    let _ = request
                        .reply_to
                        .send(Ok(ProjectResponse::ProjectsListed { projects: vec![] }));
                } else if envelope.test_target() == std::any::TypeId::of::<TicketDomain>() {
                    let request = envelope
                        .test_downcast::<TicketRequest>()
                        .unwrap_or_else(|_| panic!("expected ticket request"));
                    assert!(matches!(
                        request.payload,
                        TicketRequestPayload::ListTicketViews { project_id: None }
                    ));
                    let _ = request
                        .reply_to
                        .send(Ok(TicketResponse::TicketViewsListed { tickets: vec![] }));
                } else {
                    panic!("unexpected domain request");
                }
            }
        });
        (runtime, domains)
    }

    async fn load_completed_profile(shell: &Entity<YachUserInterface>, cx: &mut gpui::VisualTestContext) {
        let observer_context = cx.cx.clone();
        let mut changed = shell.next_notification(std::time::Duration::ZERO, &observer_context);
        cx.update_window_entity(shell, |shell, _, cx| shell.refresh_first_touch(cx));
        loop {
            changed.await;
            let state = cx.update_window_entity(shell, |shell, _, _| {
                assert!(shell.first_touch != FirstTouchScreen::Failed, "profile launch failed");
                shell.first_touch == FirstTouchScreen::Finished
            });
            if state {
                break;
            }
            changed = shell.next_notification(std::time::Duration::ZERO, &observer_context);
        }
    }

    struct EmptyView;

    impl Render for EmptyView {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full()
        }
    }

    struct TestPersistence;

    impl UserInterfaceStatePersistence for TestPersistence {
        fn save(&self, _: ShellStateSettings) {}
    }

    struct TestSurfaces;

    impl UserInterfaceSurfaces for TestSurfaces {
        fn watch_events(&self, cx: &mut Context<YachUserInterface>) -> UserInterfaceEventTasks {
            UserInterfaceEventTasks {
                discuss: cx.spawn(async move |_, _| future::pending::<()>().await),
                bus: cx.spawn(async move |_, _| future::pending::<()>().await),
            }
        }

        fn settings(&self, cx: &mut App, close: SettingsSurfaceClose) -> Entity<ApplicationSettings> {
            let areas = std::array::from_fn(|_| cx.new(|_| EmptyView).into());
            cx.new(|cx| ApplicationSettings::new(cx, close, areas))
        }

        fn shortcuts(&self, _: SettingsSurfaceClose, _: &mut Window, _: &mut App) -> Entity<KeyboardShortcuts> {
            unreachable!("the settings regression test does not open keyboard shortcuts")
        }
    }

    struct TicketTestSurfaces(super::super::services::DomainServices);

    impl UserInterfaceSurfaces for TicketTestSurfaces {
        fn domains(&self) -> Option<super::super::services::DomainServices> {
            Some(self.0.clone())
        }

        fn watch_events(&self, cx: &mut Context<YachUserInterface>) -> UserInterfaceEventTasks {
            TestSurfaces.watch_events(cx)
        }

        fn settings(&self, cx: &mut App, close: SettingsSurfaceClose) -> Entity<ApplicationSettings> {
            TestSurfaces.settings(cx, close)
        }

        fn shortcuts(
            &self,
            close: SettingsSurfaceClose,
            window: &mut Window,
            cx: &mut App,
        ) -> Entity<KeyboardShortcuts> {
            TestSurfaces.shortcuts(close, window, cx)
        }
    }

    fn test_ticket_detail() -> crate::ticket::TicketDetail {
        serde_json::from_value(serde_json::json!({
            "view": {
                "ticket": {
                    "id": "ticket-test-tool-scope",
                    "projectId": "project-test",
                    "title": "Tool scope",
                    "state": "active",
                    "currentStage": 1,
                    "entries": [{
                        "stageNumber": 1,
                        "definition": {"stage": {"stage": {
                            "child": {"interactive": {"config": {"provider": "test"}}},
                            "gate": "userOpen",
                            "permissionSetIds": []
                        }}},
                        "status": "upcoming",
                        "childFlowId": null,
                        "executionId": null,
                        "sessionId": null
                    }]
                },
                "projectName": "Test project",
                "gates": [null],
                "currentFact": {"kind": "waiting", "text": "Waiting for work"},
                "record": {"level": "git_only", "reason": null, "shape": null, "files": [], "commits": [], "scripts": null}
            },
            "stages": null,
            "commits": [],
            "current_fields": null,
            "current_scripts": null
        }))
        .expect("test ticket projection should be valid")
    }

    #[gpui::test]
    async fn real_shell_opens_renders_dismisses_and_reopens_settings(app: &mut TestAppContext) {
        let (_runtime, domains) = test_domains();
        app.executor().allow_parking();
        app.update(|cx| {
            let (_, appearance) = tokio::sync::watch::channel(AppearanceSettings::default());
            let (_, keybindings) = tokio::sync::watch::channel(KeybindingOverridesSettings::default());
            validate_registry().expect("default command registry should be valid");
            theme_init(cx, appearance);
            keyboard_init(cx, keybindings);
        });
        let (shell, cx) = app.add_window_view(|_, cx| {
            YachUserInterface::with_services(
                ShellStateSettings {
                    first_launch_complete: true,
                    last_workspace: BindingWorkspace::Dashboard,
                },
                Arc::new(TestPersistence),
                None,
                Box::new(TicketTestSurfaces(domains)),
                cx,
            )
        });
        load_completed_profile(&shell, cx).await;
        let window_size = cx.update(|window, _| window.bounds().size);
        cx.update(|window, app| window.draw(app).clear(app));
        assert_eq!(cx.debug_bounds("settings-sheet"), None);
        cx.update_window_entity(&shell, |view, window, app| {
            assert!(view.workspace_focus_handle.contains_focused(window, app));
        });

        let window = cx.windows()[0];
        cx.dispatch_keystroke(
            window,
            gpui::Keystroke::parse("ctrl-,").expect("valid settings shortcut"),
        );
        cx.run_until_parked();
        cx.update(|window, app| window.draw(app).clear(app));
        assert!(cx.debug_bounds("settings-sheet").is_some());
        cx.executor().advance_clock(OVERLAY_TRANSITION_DURATION);
        cx.run_until_parked();
        assert_settings_bounds(cx, &shell, window_size);

        let window = cx.windows()[0];
        cx.dispatch_keystroke(window, gpui::Keystroke::parse("escape").expect("valid dismissal key"));
        cx.run_until_parked();
        cx.update(|window, app| window.draw(app).clear(app));
        cx.executor().advance_clock(OVERLAY_TRANSITION_DURATION);
        cx.run_until_parked();
        cx.update(|window, app| window.draw(app).clear(app));
        assert_eq!(cx.debug_bounds("settings-sheet"), None);
        cx.update_window_entity(&shell, |view, window, app| {
            assert!(view.workspace_focus_handle.contains_focused(window, app));
        });

        let window = cx.windows()[0];
        cx.dispatch_keystroke(
            window,
            gpui::Keystroke::parse("ctrl-,").expect("valid settings shortcut"),
        );
        cx.update(|window, app| window.draw(app).clear(app));
        cx.executor().advance_clock(OVERLAY_TRANSITION_DURATION);
        cx.run_until_parked();
        cx.update(|window, app| window.draw(app).clear(app));
        assert_settings_bounds(cx, &shell, window_size);

        let window = cx.windows()[0];
        cx.dispatch_keystroke(
            window,
            gpui::Keystroke::parse("ctrl-,").expect("valid settings shortcut"),
        );
        cx.update(|window, app| window.draw(app).clear(app));
        cx.executor().advance_clock(OVERLAY_TRANSITION_DURATION);
        cx.run_until_parked();
        cx.update(|window, app| window.draw(app).clear(app));
        assert_eq!(cx.debug_bounds("settings-sheet"), None);

        let window = cx.windows()[0];
        cx.dispatch_keystroke(
            window,
            gpui::Keystroke::parse("ctrl-,").expect("valid settings shortcut"),
        );
        cx.update(|window, app| window.draw(app).clear(app));
        cx.executor().advance_clock(OVERLAY_TRANSITION_DURATION);
        cx.run_until_parked();
        cx.update(|window, app| window.draw(app).clear(app));
        assert_settings_bounds(cx, &shell, window_size);

        let window = cx.windows()[0];
        cx.dispatch_keystroke(window, gpui::Keystroke::parse("escape").expect("valid dismissal key"));
        cx.run_until_parked();
        cx.update(|window, app| window.draw(app).clear(app));
        cx.executor().advance_clock(OVERLAY_TRANSITION_DURATION);
        cx.run_until_parked();
        cx.update(|window, app| window.draw(app).clear(app));
        assert_eq!(cx.debug_bounds("settings-sheet"), None);
    }

    #[gpui::test]
    async fn real_shell_toggles_bird_menu_shortcut_and_escape_closes_it(app: &mut TestAppContext) {
        let (_runtime, domains) = test_domains();
        app.executor().allow_parking();
        app.update(|cx| {
            let (_, appearance) = tokio::sync::watch::channel(AppearanceSettings::default());
            let (_, keybindings) = tokio::sync::watch::channel(KeybindingOverridesSettings::default());
            validate_registry().expect("default command registry should be valid");
            theme_init(cx, appearance);
            keyboard_init(cx, keybindings);
        });
        let (shell, cx) = app.add_window_view(|_, cx| {
            YachUserInterface::with_services(
                ShellStateSettings {
                    first_launch_complete: true,
                    last_workspace: BindingWorkspace::Dashboard,
                },
                Arc::new(TestPersistence),
                None,
                Box::new(TicketTestSurfaces(domains)),
                cx,
            )
        });
        load_completed_profile(&shell, cx).await;
        cx.update(|window, app| window.draw(app).clear(app));

        let window = cx.windows()[0];
        cx.dispatch_keystroke(
            window,
            gpui::Keystroke::parse("ctrl-m").expect("valid bird menu shortcut"),
        );
        cx.run_until_parked();
        cx.update(|window, app| window.draw(app).clear(app));
        assert!(cx.debug_bounds("yach-menu-panel").is_some());

        let window = cx.windows()[0];
        cx.dispatch_keystroke(
            window,
            gpui::Keystroke::parse("ctrl-m").expect("valid bird menu shortcut"),
        );
        cx.run_until_parked();
        cx.update(|window, app| window.draw(app).clear(app));
        assert_eq!(cx.debug_bounds("yach-menu-panel"), None);

        let window = cx.windows()[0];
        cx.dispatch_keystroke(
            window,
            gpui::Keystroke::parse("ctrl-m").expect("valid bird menu shortcut"),
        );
        cx.update(|window, app| window.draw(app).clear(app));
        assert!(cx.debug_bounds("yach-menu-panel").is_some());
        let window = cx.windows()[0];
        cx.dispatch_keystroke(window, gpui::Keystroke::parse("escape").expect("valid dismissal key"));
        cx.run_until_parked();
        cx.update(|window, app| window.draw(app).clear(app));
        assert_eq!(cx.debug_bounds("yach-menu-panel"), None);
    }

    #[gpui::test]
    async fn dashboard_ticket_event_uses_retained_overlay_and_returns_to_delivery(app: &mut TestAppContext) {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("test runtime should start");
        let (sender, mut bus) = MockBus::new(8);
        let requests = BusRpcContext::authenticated(sender, Jwt::from_opaque("test-jwt".to_owned()));
        let domains = super::super::services::DomainServices::for_test(requests, runtime.handle().clone());
        let detail = test_ticket_detail();
        let (start_reply, wait_for_observer) = tokio::sync::oneshot::channel();
        runtime.spawn(async move {
            wait_for_observer
                .await
                .expect("dashboard observer should be installed");
            while let Some(envelope) = bus.recv_request().await {
                if envelope.test_target() == std::any::TypeId::of::<UserDomain>() {
                    let request = envelope
                        .test_downcast::<UserRequest>()
                        .unwrap_or_else(|_| panic!("expected user request"));
                    assert!(matches!(request.payload, UserRequestPayload::GetUserState));
                    let _ = request.reply_to.send(Ok(UserResponse::UserStateRead {
                        state: completed_user(),
                    }));
                    continue;
                }
                if envelope.test_target() == std::any::TypeId::of::<ProjectDomain>() {
                    let request = envelope
                        .test_downcast::<ProjectRequest>()
                        .unwrap_or_else(|_| panic!("expected project request"));
                    let response = match request.payload {
                        ProjectRequestPayload::ListProjects => ProjectResponse::ProjectsListed {
                            projects: vec![crate::project::Project {
                                id: "project-test".to_owned(),
                                name: "Test project".to_owned(),
                                local_binding: None,
                                created_at: 0,
                                machine_kind: crate::project::ProjectMachineKind::UserRepository,
                            }],
                        },
                        ProjectRequestPayload::ListProjectTasks { project_id } => {
                            assert_eq!(project_id, "project-test");
                            ProjectResponse::ProjectTasksListed { tasks: vec![] }
                        }
                        _ => panic!("unexpected project request"),
                    };
                    let _ = request.reply_to.send(Ok(response));
                    continue;
                }
                assert_eq!(envelope.test_target(), std::any::TypeId::of::<TicketDomain>());
                let request = envelope
                    .test_downcast::<TicketRequest>()
                    .unwrap_or_else(|_| panic!("expected ticket request"));
                let response = match request.payload {
                    TicketRequestPayload::ListTicketViews { project_id: None } => TicketResponse::TicketViewsListed {
                        tickets: vec![detail.view.clone()],
                    },
                    TicketRequestPayload::GetTicketDetail { ticket_id } => {
                        assert_eq!(ticket_id, detail.view.ticket.id);
                        TicketResponse::TicketDetailFound { detail: detail.clone() }
                    }
                    _ => panic!("unexpected ticket request"),
                };
                request
                    .reply_to
                    .send(Ok(response))
                    .expect("ticket request should be waiting");
            }
        });
        app.executor().allow_parking();
        let (shell, cx) = create_test_shell_with_domains(app, domains);
        let dashboard = cx.update_window_entity(&shell, |view, _, _| view.delivery.clone());
        let observer_context = cx.cx.clone();
        let mut loaded = dashboard.next_notification(std::time::Duration::ZERO, &observer_context);
        start_reply.send(()).expect("mock bus should be running");
        load_completed_profile(&shell, cx).await;
        loop {
            loaded.await;
            cx.update(|window, app| window.draw(app).clear(app));
            if cx.debug_bounds("ticket-test-tool-scope").is_some() {
                break;
            }
            loaded = dashboard.next_notification(std::time::Duration::ZERO, &observer_context);
        }

        assert!(cx.debug_bounds("ticket-test-tool-scope").is_some());
        click_debug_control(cx, "ticket-test-tool-scope");
        cx.run_until_parked();
        cx.update(|window, app| window.draw(app).clear(app));
        cx.executor().advance_clock(OVERLAY_TRANSITION_DURATION);
        cx.run_until_parked();
        cx.update(|window, app| window.draw(app).clear(app));

        assert!(cx.debug_bounds("ticket-flyover-panel").is_some());
        assert!(cx.debug_bounds("yach-retained-workspace").is_some());
        cx.update_window_entity(&shell, |view, _, app| {
            assert_eq!(view.current_overlay(app), Some(Overlay::TicketFlyover));
            assert!(matches!(&view.workspace, Workspace::Dashboard));
        });
        cx.update(|window, app| {
            assert!(window.simulate_next_frame(app) > 0);
        });
        cx.run_until_parked();

        let window = cx.windows()[0];
        cx.dispatch_keystroke(window, gpui::Keystroke::parse("escape").expect("valid dismissal key"));
        cx.run_until_parked();
        cx.update(|window, app| window.draw(app).clear(app));
        cx.executor().advance_clock(OVERLAY_TRANSITION_DURATION);
        cx.run_until_parked();
        cx.update(|window, app| window.draw(app).clear(app));

        assert_eq!(cx.debug_bounds("ticket-flyover-panel"), None);
        cx.update_window_entity(&shell, |view, window, app| {
            assert_eq!(view.current_overlay(app), None);
            assert!(matches!(&view.workspace, Workspace::Dashboard));
            assert!(view.workspace_focus_handle.contains_focused(window, app));
        });
    }

    #[gpui::test]
    async fn dashboard_commands_affordance_opens_the_existing_palette_overlay(app: &mut TestAppContext) {
        let (_runtime, domains) = test_domains();
        app.executor().allow_parking();
        let (shell, cx) = create_test_shell(app, true, domains);
        load_completed_profile(&shell, cx).await;
        cx.update(|window, app| window.draw(app).clear(app));

        click_debug_control(cx, "delivery-command-palette");
        cx.run_until_parked();
        cx.update(|window, app| window.draw(app).clear(app));
        cx.executor().advance_clock(OVERLAY_TRANSITION_DURATION);
        cx.run_until_parked();
        cx.update(|window, app| window.draw(app).clear(app));

        assert!(cx.debug_bounds("yach-command-palette-content").is_some());
        cx.update_window_entity(&shell, |view, _, app| {
            assert_eq!(view.current_overlay(app), Some(Overlay::CommandPalette));
            assert!(matches!(&view.workspace, Workspace::Dashboard));
        });
    }

    #[gpui::test]
    async fn navigator_start_session_uses_just_do_it_without_domain_services(app: &mut TestAppContext) {
        let (_runtime, domains) = test_domains();
        app.executor().allow_parking();
        let (shell, cx) = create_test_shell(app, true, domains);
        load_completed_profile(&shell, cx).await;
        cx.update_window_entity(&shell, |view, _, _| view.runtime_services.domains = None);
        cx.update(|window, app| window.draw(app).clear(app));

        click_debug_control(cx, "delivery-project-navigator-trigger");
        cx.run_until_parked();
        cx.update(|window, app| window.draw(app).clear(app));
        assert!(
            cx.debug_bounds("delivery-project-navigator-panel")
                .is_some()
        );

        let dashboard = cx.update_window_entity(&shell, |view, _, _| view.delivery.clone());
        let mut observer_context = cx.cx.clone();
        let event = dashboard.next_event::<DashboardEvent>(&mut observer_context);
        click_navigator_start_session(cx);
        assert!(matches!(event.await, DashboardEvent::StartNewSessionRequested));
        cx.run_until_parked();
        cx.update(|window, app| window.draw(app).clear(app));

        cx.update_window_entity(&shell, |view, _, app| {
            assert!(view.pending_dashboard_events.is_empty());
            assert!(view.runtime_services.domains.is_none());
            assert!(matches!(&view.workspace, Workspace::Dashboard));
            assert!(view.chat.is_none());
            assert!(view.just_do_it_open.is_none());
            assert_eq!(view.current_overlay(app), None);
            assert_eq!(view.shell_state.last_workspace, BindingWorkspace::Dashboard);
        });
    }

    #[gpui::test]
    async fn settings_escape_restores_workspace_shortcuts(app: &mut TestAppContext) {
        let (_runtime, domains) = test_domains();
        app.executor().allow_parking();
        let (shell, cx) = create_test_shell(app, true, domains);
        load_completed_profile(&shell, cx).await;
        cx.update(|window, app| window.draw(app).clear(app));
        let window = cx.windows()[0];
        cx.dispatch_keystroke(
            window,
            gpui::Keystroke::parse("ctrl-,").expect("valid settings shortcut"),
        );
        cx.run_until_parked();
        cx.update(|window, app| window.draw(app).clear(app));
        assert!(cx.debug_bounds("settings-sheet").is_some());

        // Test executors do not deliver on_next_frame callbacks during run_until_parked.
        cx.update(|window, app| {
            assert!(
                window.simulate_next_frame(app) > 0,
                "the rendered Settings frame should schedule focus"
            );
        });
        cx.run_until_parked();
        cx.update_window_entity(&shell, |view, window, app| {
            assert!(
                window.focused(app).is_some(),
                "Settings should own window focus before Escape"
            );
            assert!(
                !view.workspace_focus_handle.contains_focused(window, app),
                "the workspace should not retain focus while Settings is open"
            );
        });

        let window = cx.windows()[0];
        let escape_handled = cx
            .update_window(window, |_, window, app| {
                window.dispatch_keystroke(gpui::Keystroke::parse("escape").expect("valid dismissal key"), app)
            })
            .expect("the test window should remain available");
        assert!(
            escape_handled,
            "the focused Settings surface should stop Escape propagation"
        );
        cx.run_until_parked();
        cx.update(|window, app| window.draw(app).clear(app));
        cx.executor().advance_clock(OVERLAY_TRANSITION_DURATION);
        cx.run_until_parked();
        cx.update_window_entity(&shell, |view, _, app| {
            assert_eq!(
                view.current_overlay(app),
                None,
                "the Settings exit timer should complete and unmount the overlay"
            );
        });
        cx.update(|window, app| window.draw(app).clear(app));
        assert_eq!(cx.debug_bounds("settings-sheet"), None);
        cx.update_window_entity(&shell, |view, window, app| {
            assert!(view.workspace_focus_handle.contains_focused(window, app));
        });

        let window = cx.windows()[0];
        cx.dispatch_keystroke(
            window,
            gpui::Keystroke::parse("ctrl-shift-p").expect("valid command-palette shortcut"),
        );
        cx.run_until_parked();
        cx.update(|window, app| window.draw(app).clear(app));
        assert!(cx.debug_bounds("yach-command-palette-content").is_some());
    }

    fn click_debug_control(cx: &mut gpui::VisualTestContext, selector: &'static str) {
        let bounds = cx
            .debug_bounds(selector)
            .expect("the dashboard control should be mounted");
        let center = Point::new(
            bounds.origin.x + bounds.size.width / 2.0,
            bounds.origin.y + bounds.size.height / 2.0,
        );
        cx.simulate_click(center, Modifiers::none());
    }

    fn click_navigator_start_session(cx: &mut gpui::VisualTestContext) {
        let panel = cx
            .debug_bounds("delivery-project-navigator-panel")
            .expect("the project navigator should be open");
        // The button follows a 32px header after 16px panel padding and a 12px gap.
        let point = Point::new(panel.origin.x + panel.size.width / 2.0, panel.origin.y + gpui::px(76.0));
        cx.simulate_click(point, Modifiers::none());
    }

    fn create_test_shell(
        app: &mut TestAppContext,
        first_launch_complete: bool,
        domains: super::super::services::DomainServices,
    ) -> (Entity<YachUserInterface>, &mut gpui::VisualTestContext) {
        app.update(|cx| {
            let (_, appearance) = tokio::sync::watch::channel(AppearanceSettings::default());
            let (_, keybindings) = tokio::sync::watch::channel(KeybindingOverridesSettings::default());
            validate_registry().expect("default command registry should be valid");
            theme_init(cx, appearance);
            keyboard_init(cx, keybindings);
        });
        let mut shell = None;
        let (_, cx) = app.add_window_view(|window, cx| {
            let view = cx.new(|cx| {
                YachUserInterface::with_services(
                    ShellStateSettings {
                        first_launch_complete,
                        last_workspace: BindingWorkspace::Dashboard,
                    },
                    Arc::new(TestPersistence),
                    None,
                    Box::new(TicketTestSurfaces(domains)),
                    cx,
                )
            });
            shell = Some(view.clone());
            gpui_kit::base::Root::new(view, window, cx)
        });
        (shell.expect("the test shell should be constructed"), cx)
    }

    fn create_test_shell_with_domains(
        app: &mut TestAppContext,
        domains: super::super::services::DomainServices,
    ) -> (Entity<YachUserInterface>, &mut gpui::VisualTestContext) {
        app.update(|cx| {
            let (_, appearance) = tokio::sync::watch::channel(AppearanceSettings::default());
            let (_, keybindings) = tokio::sync::watch::channel(KeybindingOverridesSettings::default());
            validate_registry().expect("default command registry should be valid");
            theme_init(cx, appearance);
            keyboard_init(cx, keybindings);
        });
        app.add_window_view(|_, cx| {
            let mut shell = YachUserInterface::with_services(
                ShellStateSettings {
                    first_launch_complete: true,
                    last_workspace: BindingWorkspace::Dashboard,
                },
                Arc::new(TestPersistence),
                None,
                Box::new(TicketTestSurfaces(domains.clone())),
                cx,
            );
            let (_, reading) = tokio::sync::watch::channel(AssistantReadingSettings::default());
            let bridge = DiscussBridge::new(None, None);
            shell.ticket_session_inputs = Some((bridge.clone(), reading.clone()));
            shell
                .overlays
                .update(cx, |host, _| host.set_ticket_inputs((domains, bridge, reading)));
            shell
        })
    }

    fn assert_settings_bounds(
        cx: &mut gpui::VisualTestContext,
        shell: &Entity<YachUserInterface>,
        window_size: gpui::Size<gpui::Pixels>,
    ) {
        cx.update(|window, app| window.draw(app).clear(app));
        let bounds = cx
            .debug_bounds("settings-sheet")
            .expect("the real settings sheet should be rendered");
        assert_eq!(bounds.size, window_size);
        assert_eq!(bounds.origin, gpui::Point::default());
        cx.update_window_entity(shell, |view, _, app| {
            assert_eq!(view.overlays.read(app).current(), Some(Overlay::ApplicationSettings));
        });
    }
}
