use std::{rc::Rc, sync::Arc};

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, InteractiveElement as _, IntoElement, KeyDownEvent,
    MouseMoveEvent, ParentElement as _, Render, Styled as _, Subscription, Task, Window, div,
};

use super::super::adapters::keyboard::{EffectiveBindingProvider, init as keyboard_init, workspace_key_context};
use super::super::commands::{COMMANDS, CommandContext, dispatch_registered_command, validate_registry};
use super::super::overlays::{
    coordinator::{Overlay, UserInterfaceStatePersistence},
    manager::{HostEvent, OverlayManager},
};
use super::super::theme::init as theme_init;
use super::services::{LiveSettingsSurfaceFactory, UserInterfaceInputs, UserInterfaceRuntime, UserInterfaceSurfaces};
use super::workspace::Workspace;
use crate::application_runtime::{AssistantReadingSettings, ShellStateSettings, Workspace as BindingWorkspace};
use crate::application_ui::labels::diagnostics as labels;
use crate::bridges::{BusUpdate, DiscussBridge};
use crate::chat_ui::{ChatPage, ChatPageEvent};
use crate::dashboard_ui::{DashboardEvent, DeliveryDashboard};
use crate::ticket::{ProjectId, Ticket, TicketId};
use crate::tickets_ui::{ProjectView, ProjectViewEvent, TicketPage, TicketPageEvent};
use crate::utils::error::YachError;
use tokio::sync::watch;

pub(crate) struct YachUserInterface {
    pub(super) runtime_services: UserInterfaceRuntime,
    pub(super) overlays: Entity<OverlayManager>,
    pub(super) workspace: Workspace,
    pub(super) command_context: CommandContext,
    pub(super) delivery: Entity<DeliveryDashboard>,
    pub(super) chat: Option<Entity<ChatPage>>,
    pub(super) ticket_page: Option<Entity<TicketPage>>,
    pub(super) project_view: Option<Entity<ProjectView>>,
    project_view_events: Option<Subscription>,
    ticket_page_events: Option<Subscription>,
    ticket_session_inputs: Option<(DiscussBridge, watch::Receiver<AssistantReadingSettings>)>,
    pub(super) workspace_focus_handle: FocusHandle,
    pub(super) shell_state: ShellStateSettings,
    pub(super) onboarding_commit_attempted: bool,
    pub(super) domain_stream_status: DomainStreamStatus,
    pub(crate) gate_command_message: Option<&'static str>,
    gate_controls_generation: u64,
    pub(crate) just_do_it: crate::tickets_ui::just_do_it::State,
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
                    .update(cx, |shell, cx| shell.refresh_gate_controls(cx))
                    .is_err()
                {
                    break;
                }
            }
        });
        let surfaces: Rc<dyn UserInterfaceSurfaces> = Rc::from(surfaces);
        let delivery = cx.new(|cx| DeliveryDashboard::with_domains(domains.clone(), cx));
        let workspace = if boot_state.first_launch_complete {
            match boot_state.last_workspace {
                BindingWorkspace::Chat => Workspace::Chat,
                BindingWorkspace::Project => Workspace::Project,
                BindingWorkspace::Ticket => Workspace::Ticket,
                BindingWorkspace::Global | BindingWorkspace::Dashboard => Workspace::Dashboard,
            }
        } else {
            Workspace::Dashboard
        };
        let binding_workspace = match workspace {
            Workspace::Dashboard => BindingWorkspace::Dashboard,
            Workspace::Chat => BindingWorkspace::Chat,
            Workspace::Project => BindingWorkspace::Project,
            Workspace::Ticket => BindingWorkspace::Ticket,
        };
        let workspace_focus_handle = cx.focus_handle();
        let host = cx.new(|_| {
            OverlayManager::new(
                surfaces.clone(),
                binding_workspace,
                !boot_state.first_launch_complete,
                workspace_focus_handle.downgrade(),
            )
        });
        let host_events = cx.subscribe(&host, |this, _, event, cx| match event {
            HostEvent::SettingsPresented => this.complete_onboarding_after_presentation(cx),
            HostEvent::Dismissed
            | HostEvent::ExecuteCommand(_, _)
            | HostEvent::OpenTicket(_)
            | HostEvent::OpenSession(_) => {
                this.pending_host_events.push(match event {
                    HostEvent::Dismissed => HostEvent::Dismissed,
                    HostEvent::ExecuteCommand(command, context) => HostEvent::ExecuteCommand(command, context.clone()),
                    HostEvent::OpenTicket(ticket) => HostEvent::OpenTicket(ticket.clone()),
                    HostEvent::OpenSession(id) => HostEvent::OpenSession(*id),
                    HostEvent::SettingsPresented => unreachable!(),
                });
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
            workspace,
            command_context: CommandContext::None,
            overlays: host,
            shell_state: boot_state,
            onboarding_commit_attempted: false,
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
                    event,
                    crate::utils::events::YachBroadcast::Project(_)
                        | crate::utils::events::YachBroadcast::Ticket(_)
                        | crate::utils::events::YachBroadcast::Gate(_)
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
        self.overlays
            .update(cx, |host, cx| host.open(overlay, window, cx));
        cx.notify();
    }

    pub(crate) fn current_overlay(&self, cx: &App) -> Option<Overlay> {
        self.overlays.read(cx).current()
    }

    pub(crate) fn toggle_overlay(&mut self, overlay: Overlay, window: &mut Window, cx: &mut Context<Self>) {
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
        };
        let command_context = self.command_context.clone();
        self.overlays.update(cx, |host, cx| {
            host.set_workspace(binding_workspace);
            host.set_command_context(command_context, cx);
        });
        if changed {
            self.shell_state.last_workspace = binding_workspace;
            self.runtime_services
                .shell_state_writer
                .save(self.shell_state.clone());
        }
        cx.notify();
    }

    /// Opens a Project workspace with its durable identity as command context.
    pub(crate) fn open_project(&mut self, project_id: ProjectId, window: &mut Window, cx: &mut Context<Self>) {
        let reuse = self
            .project_view
            .as_ref()
            .is_some_and(|view| view.read(cx).project_id() == &project_id);
        if !reuse && let Some(domains) = self.runtime_services.domains.clone() {
            let view = cx.new(|cx| ProjectView::new(project_id.clone(), domains, window, cx));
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
            let page = cx.new(|cx| TicketPage::new(ticket.id.clone(), domains, bridge, reading, window, cx));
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
                    if let Some(chat) = shell.chat.clone() {
                        chat.update(cx, |chat, cx| chat.open_existing_session(*id, cx));
                        shell.select_workspace(Workspace::Chat, cx);
                    }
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

    pub(in crate::application_ui) fn take_pending_command_context(&mut self) -> Option<CommandContext> {
        self.pending_command_context.take()
    }

    pub(in crate::application_ui) fn binding_workspace(&self) -> BindingWorkspace {
        match self.workspace {
            Workspace::Dashboard => BindingWorkspace::Dashboard,
            Workspace::Chat => BindingWorkspace::Chat,
            Workspace::Project => BindingWorkspace::Project,
            Workspace::Ticket => BindingWorkspace::Ticket,
        }
    }

    pub(crate) fn back_to_project(&mut self, project_id: ProjectId, window: &mut Window, cx: &mut Context<Self>) {
        self.open_project(project_id, window, cx);
    }

    /// Shared implementation for the registered command and dashboard navigator entry.
    pub(crate) fn start_new_session(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.select_workspace(Workspace::Chat, cx);
        if let Some(chat) = &self.chat {
            chat.update(cx, |chat, cx| chat.start_new_session_action(window, cx));
        }
    }

    pub(super) fn complete_onboarding_after_presentation(&mut self, cx: &mut Context<Self>) {
        if self.shell_state.first_launch_complete || self.onboarding_commit_attempted {
            return;
        }
        self.onboarding_commit_attempted = true;
        let mut updated = self.shell_state.clone();
        updated.first_launch_complete = true;
        let writer = self.runtime_services.shell_state_writer.clone();
        let followup_writer = writer.clone();
        cx.spawn(async move |this, cx| {
            let persisted = writer.save_onboarding(updated).await;
            let _ = this.update(cx, |this, cx| {
                if persisted {
                    this.shell_state.first_launch_complete = true;
                    followup_writer.save(this.shell_state.clone());
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for YachUserInterface {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::tickets_ui::just_do_it::sync_dialog(self, window, cx);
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
                HostEvent::OpenSession(id) => {
                    if let Some(chat) = self.chat.clone() {
                        chat.update(cx, |chat, cx| chat.open_existing_session(id, cx));
                        self.select_workspace(Workspace::Chat, cx);
                    }
                }
            }
        }
        for event in dashboard_events {
            match event {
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
        let scope = match self.workspace {
            Workspace::Dashboard => BindingWorkspace::Dashboard,
            Workspace::Chat => BindingWorkspace::Chat,
            Workspace::Project => BindingWorkspace::Project,
            Workspace::Ticket => BindingWorkspace::Ticket,
        };
        let input_scope = if self.overlays.read(cx).has_overlay() {
            BindingWorkspace::Global
        } else {
            scope
        };

        let workspace_visible = match self.overlays.read(cx).current() {
            None | Some(Overlay::CommandPalette) => true,
            Some(Overlay::ApplicationSettings | Overlay::KeyboardShortcuts) => false,
            Some(Overlay::TopbarMenu | Overlay::TicketFlyover) => true,
        };

        let view = self.workspace_view();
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
            .child(self.overlays.clone());

        COMMANDS
            .iter()
            .fold(root, |root, command| command.install_handler(root, cx))
    }
}

#[cfg(test)]
mod test {
    use std::{future, future::Future, pin::Pin, sync::Arc};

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

    struct EmptyView;

    impl Render for EmptyView {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full()
        }
    }

    struct TestPersistence;

    impl UserInterfaceStatePersistence for TestPersistence {
        fn save(&self, _: ShellStateSettings) {}

        fn save_onboarding(&self, _: ShellStateSettings) -> Pin<Box<dyn Future<Output = bool> + Send + '_>> {
            Box::pin(async { true })
        }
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
                            "gate": "flowCompletesWithApproval",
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
    async fn real_shell_opens_renders_dismisses_and_reopens_settings() {
        let mut app = TestAppContext::single();
        app.update(|cx| {
            let (_, appearance) = tokio::sync::watch::channel(AppearanceSettings::default());
            let (_, keybindings) = tokio::sync::watch::channel(KeybindingOverridesSettings::default());
            validate_registry().expect("default command registry should be valid");
            theme_init(cx, appearance);
            keyboard_init(cx, keybindings);
        });
        let (shell, mut cx) = app.add_window_view(|_, cx| {
            YachUserInterface::with_services(
                ShellStateSettings {
                    first_launch_complete: true,
                    last_workspace: BindingWorkspace::Dashboard,
                },
                Arc::new(TestPersistence),
                None,
                Box::new(TestSurfaces),
                cx,
            )
        });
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
        assert_settings_bounds(&mut cx, &shell, window_size);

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
        assert_settings_bounds(&mut cx, &shell, window_size);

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
        assert_settings_bounds(&mut cx, &shell, window_size);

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
    async fn real_shell_toggles_bird_menu_shortcut_and_escape_closes_it() {
        let mut app = TestAppContext::single();
        app.update(|cx| {
            let (_, appearance) = tokio::sync::watch::channel(AppearanceSettings::default());
            let (_, keybindings) = tokio::sync::watch::channel(KeybindingOverridesSettings::default());
            validate_registry().expect("default command registry should be valid");
            theme_init(cx, appearance);
            keyboard_init(cx, keybindings);
        });
        let (_, cx) = app.add_window_view(|_, cx| {
            YachUserInterface::with_services(
                ShellStateSettings {
                    first_launch_complete: true,
                    last_workspace: BindingWorkspace::Dashboard,
                },
                Arc::new(TestPersistence),
                None,
                Box::new(TestSurfaces),
                cx,
            )
        });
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
        use crate::ticket::{TicketDomain, TicketRequest, TicketRequestPayload, TicketResponse};
        use aves::{auth::Jwt, bus::BusRpcContext, utils::test_support::MockBus};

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
    async fn dashboard_commands_affordance_opens_the_existing_palette_overlay() {
        let mut app = TestAppContext::single();
        let (shell, cx) = create_test_shell(&mut app, true);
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
    async fn navigator_start_session_uses_just_do_it_without_domain_services() {
        let mut app = TestAppContext::single();
        let (shell, cx) = create_test_shell(&mut app, true);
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
    async fn first_launch_settings_escape_restores_workspace_shortcuts() {
        let mut app = TestAppContext::single();
        let (shell, cx) = create_test_shell(&mut app, false);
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

    fn create_test_shell<'a>(
        app: &'a mut TestAppContext,
        first_launch_complete: bool,
    ) -> (Entity<YachUserInterface>, &'a mut gpui::VisualTestContext) {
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
                    Box::new(TestSurfaces),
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
