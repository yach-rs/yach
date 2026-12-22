//! Retained owner for application-level overlay presentation and lifecycle.

use std::rc::Rc;

use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, InteractiveElement as _, IntoElement, ParentElement as _,
    Pixels, Point, Render, Subscription, Task, WeakFocusHandle, Window, div, prelude::Styled as _,
};

use super::super::shell::services::DomainServices;
use super::super::shell::services::{SettingsSurfaceClose, UserInterfaceSurfaces};
use super::coordinator::{Overlay, OverlayCoordinator, TransitionPhase, transition_element};
use super::menubar::{MenuConfiguration, MenuEvent, MenubarOverlay, ShortcutResolver};
use super::palette::{CommandPaletteOverlay, PaletteEvent, Transition};
use crate::commands::CommandContext;
use crate::commands::RuntimeCommand;
use crate::commands::keyboard::EffectiveBindingProvider;
use crate::components::bill_art_path;
use crate::profile::{MyDay, MyDayEvent, MyselfPage};
use crate::settings::application_settings::ApplicationSettingsOverlay;
use crate::settings::keyboard_shortcuts::KeyboardShortcutsOverlay;
use crate::settings::store::AssistantReadingSettings;
use crate::settings::store::Workspace as BindingWorkspace;
use crate::ticket::task_flyover::{TaskFlyover, TaskFlyoverEvent};
use hades::tasks::TaskId;
use hades::ticket::{ProjectId, Ticket, TicketId};
use hades::user::{Bill, BillNumber};
use hermes::DiscussBridge;
use tokio::sync::watch;
use {crate::profile::celebration::Celebration, crate::profile::celebration::CelebrationEvent};
use {
    crate::project::flyover::ProjectFlyover, crate::project::flyover::ProjectFlyoverEvent,
    crate::ticket::TicketFlyover, crate::ticket::TicketFlyoverEvent, crate::ticket::TicketPageEvent,
};

/// Reveal zone: pointer within 2 px of the left edge, centered in the middle third.
const MY_DAY_REVEAL_EDGE_PX: f32 = 2.0;

#[derive(Clone)]
pub(crate) struct PluginLayerRequest {
    pub session: corv::DiscussSessionId,
    pub plugin_id: String,
    pub command_id: String,
    pub layer: hermes::ChoiceLayer,
    pub generation: u64,
    pub service: hermes::PluginService,
    pub runtime: tokio::runtime::Handle,
}

/// Application effects requested by an overlay after its own interaction completes.
pub(crate) enum HostEvent {
    Chat(crate::chat::ChatPageEvent),
    ExecuteCommand(&'static str, CommandContext),
    SettingsPresented,
    Dismissed,
    OpenTicket(Ticket),
    OpenProjectFlyover(ProjectId),
    OpenProjectManage(ProjectId),
    OpenProjectRecords(ProjectId),
    OpenIdentityKeys,
    /// Archive a ticket from a list, staying on the current page.
    ArchiveTicket(hades::ticket::TicketId),
    OpenSession(corv::DiscussSessionId),
    OpenRecentChat(corv::DiscussSessionId, u64, u64),
    CelebrationPresented(BillNumber),
    CelebrationOpen(BillNumber),
    CelebrationSonya,
    CelebrationRetry,
}

/// Owns overlay identity, retained surfaces, subscriptions and transition completion.
pub(crate) struct OverlayManager {
    coordinator: OverlayCoordinator,
    surfaces: std::rc::Rc<dyn UserInterfaceSurfaces>,
    workspace: BindingWorkspace,
    context: CommandContext,
    settings: ApplicationSettingsOverlay,
    shortcuts: KeyboardShortcutsOverlay,
    palette: Option<Entity<CommandPaletteOverlay>>,
    menu: Option<Entity<MenubarOverlay>>,
    workshop_visible: bool,
    ticket_flyover: Option<Entity<TicketFlyover>>,
    task_flyover: Option<Entity<TaskFlyover>>,
    task_flyover_events: Option<Subscription>,
    selected_task: Option<(TicketId, u32, TaskId)>,
    project_flyover: Option<Entity<ProjectFlyover>>,
    project_flyover_events: Option<Subscription>,
    my_day: Option<Entity<MyDay>>,
    my_day_events: Option<Subscription>,
    /// The shell's retained Myself page, shown as a full-screen sheet.
    myself: Option<Entity<MyselfPage>>,
    refreshed_surface: Option<(Overlay, u64)>,
    selected_project: Option<ProjectId>,
    pending_project: Option<ProjectId>,
    celebration: Option<Entity<Celebration>>,
    celebration_events: Option<Subscription>,
    celebration_number: Option<BillNumber>,
    celebration_presented: bool,
    selected_ticket: Option<TicketId>,
    ticket_inputs: Option<(DomainServices, DiscussBridge, watch::Receiver<AssistantReadingSettings>)>,
    pending_ticket_event: Option<HostEvent>,
    palette_events: Option<Subscription>,
    menu_events: Option<Subscription>,
    ticket_flyover_events: Option<Subscription>,
    transition_generation: Option<u64>,
    transition_task: Option<Task<()>>,
    focus_generation: Option<(Overlay, u64)>,
    identity_clear_generation: Option<u64>,
    pending_command: Option<(&'static str, CommandContext)>,
    settings_presented: bool,
    dismissal_pending: bool,
    menu_allowed: bool,
    my_day_allowed: bool,
    runtime_commands: Vec<RuntimeCommand>,
    plugin_session: Option<corv::DiscussSessionId>,
    plugin_service: Option<hermes::plugins::PluginService>,
    plugin_runtime: Option<tokio::runtime::Handle>,
    pending_layers: Option<PluginLayerRequest>,
    pending_plugin_error: bool,
}

impl EventEmitter<HostEvent> for OverlayManager {}

impl OverlayManager {
    pub(crate) fn new(
        surfaces: std::rc::Rc<dyn UserInterfaceSurfaces>,
        workspace: BindingWorkspace,
        first_launch: bool,
        return_focus: WeakFocusHandle,
    ) -> Self {
        let mut coordinator = OverlayCoordinator::default();
        if first_launch {
            coordinator.open_initial(Overlay::ApplicationSettings, Some(return_focus));
        }
        Self {
            coordinator,
            surfaces,
            workspace,
            context: CommandContext::None,
            settings: ApplicationSettingsOverlay::default(),
            shortcuts: KeyboardShortcutsOverlay::default(),
            palette: None,
            menu: None,
            workshop_visible: false,
            ticket_flyover: None,
            task_flyover: None,
            task_flyover_events: None,
            selected_task: None,
            project_flyover: None,
            project_flyover_events: None,
            my_day: None,
            my_day_events: None,
            myself: None,
            refreshed_surface: None,
            selected_project: None,
            pending_project: None,
            celebration: None,
            celebration_events: None,
            celebration_number: None,
            celebration_presented: false,
            selected_ticket: None,
            ticket_inputs: None,
            pending_ticket_event: None,
            palette_events: None,
            menu_events: None,
            ticket_flyover_events: None,
            transition_generation: None,
            transition_task: None,
            focus_generation: None,
            identity_clear_generation: None,
            pending_command: None,
            settings_presented: false,
            dismissal_pending: false,
            menu_allowed: true,
            my_day_allowed: true,
            runtime_commands: Vec::new(),
            plugin_session: None,
            plugin_service: None,
            plugin_runtime: None,
            pending_layers: None,
            pending_plugin_error: false,
        }
    }

    pub(crate) fn current(&self) -> Option<Overlay> {
        self.coordinator.current()
    }

    pub(crate) fn has_overlay(&self) -> bool {
        self.coordinator.has_overlay()
    }

    pub(crate) fn show_celebration(&mut self, bill: Bill, turns_on_now: bool, window: &Window, cx: &mut Context<Self>) {
        if self.coordinator.has_overlay() {
            return;
        }
        let art = bill_art_path(bill.scene());
        let number = bill.number;
        let surface = cx.new(|cx| Celebration::new(number, bill.reason, art, turns_on_now, cx));
        self.celebration_events = Some(cx.subscribe(&surface, move |host, _, event, cx| {
            if matches!(event, CelebrationEvent::Retry) {
                host.pending_ticket_event = Some(HostEvent::CelebrationRetry);
                cx.notify();
                return;
            }
            match event {
                CelebrationEvent::OpenUnlockedView(_) | CelebrationEvent::ReturnToSonya
                    if number == BillNumber::Bill02Approval => {}
                CelebrationEvent::OpenUnlockedView(number) => {
                    host.pending_ticket_event = Some(HostEvent::CelebrationOpen(*number))
                }
                CelebrationEvent::ReturnToSonya => host.pending_ticket_event = Some(HostEvent::CelebrationSonya),
                CelebrationEvent::Dismiss => {}
                CelebrationEvent::Retry => unreachable!(),
            }
            host.request_dismiss();
            cx.notify();
        }));
        self.celebration = Some(surface);
        self.celebration_number = Some(number);
        self.celebration_presented = false;
        self.coordinator.open(Overlay::Celebration, window, cx);
        cx.notify();
    }

    pub(crate) fn set_hello_world(
        &mut self,
        status: crate::profile::celebration::HelloWorldStatus,
        cx: &mut Context<Self>,
    ) {
        if self.celebration_number == Some(BillNumber::Bill01)
            && let Some(surface) = &self.celebration
        {
            surface.update(cx, |surface, cx| surface.set_hello_world(status, cx));
        }
    }

    pub(crate) fn showing_first_bill(&self) -> bool {
        self.coordinator.current() == Some(Overlay::Celebration) && self.celebration_number == Some(BillNumber::Bill01)
    }

    pub(crate) fn open(&mut self, overlay: Overlay, window: &Window, cx: &App) {
        if !self.inputs_available(overlay) {
            return;
        }
        self.coordinator.open(overlay, window, cx);
    }

    /// Hands over the shell-owned Myself page before its sheet opens.
    pub(crate) fn set_myself(&mut self, page: Entity<MyselfPage>) {
        self.myself = Some(page);
    }

    pub(crate) fn open_unfocused(&mut self, overlay: Overlay) {
        if !self.inputs_available(overlay) {
            return;
        }
        self.coordinator.open_unfocused(overlay);
    }

    pub(crate) fn toggle(&mut self, overlay: Overlay, window: &Window, cx: &App) {
        if self.coordinator.current() == Some(overlay) {
            self.request_dismiss();
        } else {
            if !self.inputs_available(overlay) {
                return;
            }
            self.coordinator.toggle(overlay, window, cx);
        }
    }

    fn inputs_available(&self, overlay: Overlay) -> bool {
        match overlay {
            Overlay::TopbarMenu => self.menu_allowed,
            Overlay::MyDay => self.my_day_allowed && self.ticket_inputs.is_some(),
            Overlay::Myself => self.myself.is_some(),
            _ => true,
        }
    }

    pub(crate) fn dismiss(&mut self) {
        self.request_dismiss();
    }

    pub(crate) fn set_ticket_inputs(
        &mut self,
        inputs: (DomainServices, DiscussBridge, watch::Receiver<AssistantReadingSettings>),
    ) {
        self.ticket_inputs = Some(inputs);
    }

    /// Opens a durable ticket in the retained application overlay owner.
    pub(crate) fn open_ticket_flyover(&mut self, ticket: TicketId, window: &Window, cx: &App) {
        self.selected_ticket = Some(ticket);
        self.coordinator.open(Overlay::TicketFlyover, window, cx);
    }

    pub(crate) fn open_task_flyover(
        &mut self,
        ticket: TicketId,
        stage_number: u32,
        task_id: TaskId,
        window: &Window,
        cx: &App,
    ) {
        self.selected_task = Some((ticket, stage_number, task_id));
        self.coordinator.open(Overlay::TaskFlyover, window, cx);
    }

    pub(crate) fn open_ticket_share(&mut self, ticket: &TicketId, cx: &mut Context<Self>) -> bool {
        if self.coordinator.current() != Some(Overlay::TicketFlyover) {
            return false;
        }
        let Some(flyover) = &self.ticket_flyover else {
            return false;
        };
        if flyover.read(cx).ticket_id() != ticket {
            return false;
        }
        flyover.update(cx, |flyover, cx| flyover.open_share_panel(ticket, cx));
        true
    }

    pub(crate) fn open_project_flyover(&mut self, project: ProjectId, window: &Window, cx: &App) {
        self.selected_project = Some(project);
        self.coordinator.open(Overlay::ProjectFlyover, window, cx);
    }

    pub(crate) fn set_workspace(&mut self, workspace: BindingWorkspace) {
        self.workspace = workspace;
    }

    pub(crate) fn set_terminal_flyovers(&mut self, menu: bool, my_day: bool, cx: &mut Context<Self>) {
        if self.menu_allowed == menu && self.my_day_allowed == my_day {
            return;
        }
        self.menu_allowed = menu;
        self.my_day_allowed = my_day;
        if self.coordinator.current().is_some_and(|overlay| {
            matches!(overlay, Overlay::TopbarMenu) && !menu || matches!(overlay, Overlay::MyDay) && !my_day
        }) {
            self.request_dismiss();
        }
        cx.notify();
    }

    pub(crate) fn set_command_context(&mut self, context: CommandContext, cx: &mut Context<Self>) {
        self.context = context;
        cx.notify();
    }

    pub(crate) fn set_runtime_commands(
        &mut self,
        session: Option<corv::DiscussSessionId>,
        commands: Vec<RuntimeCommand>,
        service: Option<hermes::plugins::PluginService>,
        runtime: tokio::runtime::Handle,
        cx: &mut Context<Self>,
    ) {
        if self.plugin_session != session {
            self.pending_layers = None;
            self.pending_plugin_error = false;
            if let Some(palette) = &self.palette {
                palette.update(cx, |palette, _| palette.clear_layers());
            }
        }
        self.plugin_session = session;
        self.runtime_commands = commands;
        self.plugin_service = service;
        self.plugin_runtime = Some(runtime);
        if let Some(palette) = &self.palette {
            palette.update(cx, |palette, cx| {
                palette.set_runtime_commands(self.runtime_commands.clone(), cx)
            });
        }
        cx.notify();
    }

    pub(crate) fn open_plugin_layers(
        &mut self,
        request: PluginLayerRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pending_layers = Some(request);
        self.coordinator.open(Overlay::CommandPalette, window, cx);
        cx.notify();
    }

    fn invoke_runtime(&mut self, command: RuntimeCommand, cx: &mut Context<Self>) {
        let (Some(session), Some(service), Some(runtime)) = (
            self.plugin_session,
            self.plugin_service.clone(),
            self.plugin_runtime.clone(),
        ) else {
            return;
        };
        let call_service = service.clone();
        let call = runtime.spawn(async move {
            call_service
                .invoke_command(session, &command.plugin_id, &command.command_id)
                .await
        });
        cx.spawn(async move |weak, cx| {
            let result = call.await;
            let _ = weak.update(cx, |host, cx| {
                if host.plugin_session != Some(session) {
                    return;
                }
                match result {
                    Ok(Ok(Some(outcome))) => {
                        if let Some(layer) = outcome.layer {
                            host.pending_layers = Some(PluginLayerRequest {
                                session,
                                plugin_id: outcome.plugin_id,
                                command_id: outcome.command_id,
                                layer,
                                generation: outcome.generation,
                                service,
                                runtime,
                            });
                        }
                    }
                    Ok(Ok(None)) => {}
                    _ => host.pending_plugin_error = true,
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn update_pointer(&mut self, position: Point<Pixels>, window: &mut Window, _: &mut Context<Self>) {
        let height = window.viewport_size().height;
        if self.coordinator.proximity_reveals_allowed()
            && position.x <= gpui::px(MY_DAY_REVEAL_EDGE_PX)
            && position.y >= height / 3.0
            && position.y <= height * (2.0 / 3.0)
            && self.inputs_available(Overlay::MyDay)
        {
            self.open_unfocused(Overlay::MyDay);
        }
    }

    pub(crate) fn set_workshop_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        self.workshop_visible = visible;
        cx.notify();
    }

    pub(crate) fn workshop_visible(&self) -> bool {
        self.workshop_visible
    }

    /// The application menu, configured for the current workspace; the app row renders it.
    pub(crate) fn menu(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<MenubarOverlay> {
        let menu = self
            .menu
            .get_or_insert_with(|| cx.new(|cx| MenubarOverlay::new(window, cx)))
            .clone();
        if self.menu_events.is_none() {
            self.menu_events = Some(cx.subscribe(&menu, |host, _, event, cx| {
                match event {
                    MenuEvent::OpenRequested => host.open_unfocused(Overlay::TopbarMenu),
                    MenuEvent::DismissRequested => {
                        if host.coordinator.current() == Some(Overlay::TopbarMenu) {
                            host.request_dismiss();
                        }
                    }
                    MenuEvent::Execute(command) => {
                        host.pending_command = Some((command.id(), host.context.clone()));
                        host.request_dismiss();
                    }
                    MenuEvent::ExecuteRuntime(command) => {
                        host.invoke_runtime(command.clone(), cx);
                        host.request_dismiss();
                    }
                }
                cx.notify();
            }));
        }
        let bindings = EffectiveBindingProvider::global(cx).clone();
        let resolver: ShortcutResolver = Rc::new(move |id, workspace| {
            bindings
                .for_command(id, workspace)
                .and_then(|binding| binding.keystrokes.clone())
        });
        menu.update(cx, |menu, cx| {
            menu.configure(
                MenuConfiguration {
                    open: self.coordinator.current() == Some(Overlay::TopbarMenu),
                    workspace: self.workspace,
                    context: self.context.clone(),
                    shortcut_resolver: resolver,
                    runtime: self.runtime_commands.clone(),
                },
                cx,
            );
        });
        menu
    }

    fn focus_current(&self, window: &mut Window, cx: &mut App) {
        match self.coordinator.current() {
            Some(Overlay::ApplicationSettings) => self.settings.focus(window, cx),
            Some(Overlay::KeyboardShortcuts) => self.shortcuts.focus(window, cx),
            Some(Overlay::CommandPalette) => {
                if let Some(surface) = &self.palette {
                    surface.update(cx, |surface, cx| surface.focus(window, cx));
                }
            }
            Some(Overlay::TopbarMenu) => {
                if let Some(surface) = &self.menu {
                    surface.update(cx, |surface, cx| surface.focus(window, cx));
                }
            }
            Some(Overlay::TicketFlyover) => {
                if let Some(surface) = &self.ticket_flyover {
                    surface.update(cx, |surface, cx| surface.focus(window, cx));
                }
            }
            Some(Overlay::TaskFlyover) => {
                if let Some(surface) = &self.task_flyover {
                    surface.update(cx, |surface, cx| surface.focus(window, cx));
                }
            }
            Some(Overlay::ProjectFlyover) => {
                if let Some(surface) = &self.project_flyover {
                    surface.update(cx, |surface, cx| surface.focus(window, cx));
                }
            }
            Some(Overlay::MyDay) => {
                if let Some(surface) = &self.my_day {
                    surface.update(cx, |surface, cx| surface.focus(window, cx));
                }
            }
            Some(Overlay::Myself) => {
                if let Some(surface) = &self.myself {
                    surface.update(cx, |surface, cx| surface.focus(window, cx));
                }
            }
            Some(Overlay::Celebration) => {
                if let Some(surface) = &self.celebration {
                    surface.update(cx, |surface, cx| surface.focus(window, cx));
                }
            }
            None => {}
        }
    }

    fn schedule_focus(&mut self, overlay: Overlay, window: &mut Window, cx: &mut Context<Self>) {
        let generation = self.coordinator.generation();
        if self.coordinator.phase() == Some(TransitionPhase::Exiting)
            || self.focus_generation == Some((overlay, generation))
        {
            return;
        }
        self.focus_generation = Some((overlay, generation));
        cx.on_next_frame(window, move |host, window, cx| {
            if host.coordinator.current() == Some(overlay) && host.coordinator.generation() == generation {
                host.focus_current(window, cx);
            }
        });
    }

    fn request_dismiss(&mut self) {
        self.dismissal_pending |= self.coordinator.has_overlay();
        self.coordinator.dismiss();
    }

    pub(crate) fn handle_key_down(&mut self, event: &gpui::KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key == "escape" && self.coordinator.has_overlay() {
            self.request_dismiss();
            cx.stop_propagation();
            cx.notify();
        }
    }

    fn active_surface(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<(Overlay, gpui::AnyElement)> {
        let overlay = self.coordinator.current()?;
        if overlay == Overlay::TopbarMenu {
            return None;
        }
        if overlay == Overlay::TicketFlyover && self.selected_ticket.is_none() {
            return None;
        }
        if !self.inputs_available(overlay) {
            return None;
        }
        let close = {
            let host = cx.weak_entity();
            Box::new(move |_window: &mut Window, app: &mut App| {
                let _ = host.update(app, |host, cx| {
                    host.request_dismiss();
                    cx.notify();
                });
            }) as SettingsSurfaceClose
        };
        let element = match overlay {
            Overlay::ApplicationSettings => {
                let factory = self.surfaces.clone();
                let surface = self.settings.surface(|| factory.settings(cx, close));
                div()
                    .size_full()
                    .debug_selector(|| "settings-sheet".to_owned())
                    .child(surface)
                    .into_any_element()
            }
            Overlay::KeyboardShortcuts => {
                let factory = self.surfaces.clone();
                let surface = self
                    .shortcuts
                    .surface(|| factory.shortcuts(close, window, cx));
                surface.into_any_element()
            }
            Overlay::CommandPalette => {
                let workspace = self.workspace;
                let context = self.context.clone();
                let surface = self
                    .palette
                    .get_or_insert_with(|| {
                        cx.new(|cx| CommandPaletteOverlay::new(workspace, context.clone(), window, cx))
                    })
                    .clone();
                let transition = Transition {
                    phase: self.coordinator.phase(),
                    generation: self.coordinator.generation(),
                    reduced_motion: cx.reduce_motion(),
                };
                let prepare_open = transition.phase == Some(TransitionPhase::Entering)
                    && self.focus_generation != Some((overlay, transition.generation));
                surface.update(cx, |palette, cx| {
                    if prepare_open {
                        palette.prepare_open(workspace, context.clone(), transition, window, cx);
                        palette.set_runtime_commands(self.runtime_commands.clone(), cx);
                    } else {
                        palette.set_workspace(workspace, cx);
                        palette.set_context(context.clone(), cx);
                        if transition.phase.is_none() {
                            palette.clear_transition();
                        } else {
                            palette.set_transition(transition);
                        }
                    }
                    if transition.phase == Some(TransitionPhase::Exiting) {
                        palette.clear_layers();
                    } else if let Some(request) = self.pending_layers.take() {
                        palette.prepare_layers(request, window, cx);
                    }
                    if transition.phase != Some(TransitionPhase::Exiting) && self.pending_plugin_error {
                        self.pending_plugin_error = false;
                        palette.show_invoke_error(cx);
                    }
                });
                if self.palette_events.is_none() {
                    self.palette_events = Some(cx.subscribe(&surface, |host, _, event, cx| {
                        match event {
                            PaletteEvent::Dismiss => host.request_dismiss(),
                            PaletteEvent::Execute(command) => {
                                host.pending_command = Some((command.id(), host.context.clone()));
                                host.request_dismiss();
                            }
                            PaletteEvent::ExecuteRuntime(command) => {
                                host.invoke_runtime(command.clone(), cx);
                                host.request_dismiss();
                            }
                        }
                        cx.notify();
                    }));
                }
                surface.into_any_element()
            }
            Overlay::TicketFlyover => {
                let ticket = self.selected_ticket.clone()?;
                let (domains, bridge, reading) = self.ticket_inputs.clone()?;
                if self
                    .ticket_flyover
                    .as_ref()
                    .is_some_and(|surface| surface.read(cx).ticket_id() != &ticket)
                {
                    self.ticket_flyover = None;
                    self.ticket_flyover_events = None;
                }
                let surface = self
                    .ticket_flyover
                    .get_or_insert_with(|| {
                        cx.new(|cx| TicketFlyover::new(ticket, domains, bridge, reading, window, cx))
                    })
                    .clone();
                if self.ticket_flyover_events.is_none() {
                    self.ticket_flyover_events = Some(cx.subscribe(&surface, |host, surface, event, cx| {
                        match event {
                            TicketFlyoverEvent::Page(TicketPageEvent::Chat(event)) => {
                                host.pending_ticket_event = Some(HostEvent::Chat(event.clone()));
                                host.request_dismiss();
                            }
                            TicketFlyoverEvent::DismissRequested => host.request_dismiss(),
                            // The overlay has no file viewer of its own: a document opens on the ticket's page.
                            TicketFlyoverEvent::Page(TicketPageEvent::OpenFile(_)) => {
                                if let Some(ticket) = surface.read(cx).ticket(cx) {
                                    host.pending_ticket_event = Some(HostEvent::OpenTicket(ticket));
                                }
                                host.request_dismiss();
                            }
                            TicketFlyoverEvent::Page(TicketPageEvent::ExecuteCommand(id, context)) => {
                                if let Some(ticket) = surface.read(cx).ticket(cx) {
                                    host.pending_ticket_event = Some(HostEvent::OpenTicket(ticket));
                                }
                                host.pending_command = Some((*id, context.clone()));
                                host.request_dismiss();
                            }
                            TicketFlyoverEvent::Page(TicketPageEvent::OpenSession(id)) => {
                                host.pending_ticket_event = Some(HostEvent::OpenSession(*id));
                                host.request_dismiss();
                            }
                            TicketFlyoverEvent::Page(TicketPageEvent::OpenProject(id)) => {
                                host.pending_project = Some(id.clone());
                            }
                            TicketFlyoverEvent::Page(
                                TicketPageEvent::Dashboard | TicketPageEvent::NavigateProject(_),
                            ) => host.request_dismiss(),
                        }
                        cx.notify();
                    }));
                }
                surface.into_any_element()
            }
            Overlay::TaskFlyover => {
                let (ticket, stage, task) = self.selected_task.clone()?;
                let (domains, _, _) = self.ticket_inputs.clone()?;
                if self
                    .task_flyover
                    .as_ref()
                    .is_some_and(|surface| surface.read(cx).identity() != (&ticket, stage, task))
                {
                    self.task_flyover = None;
                    self.task_flyover_events = None;
                }
                let surface = self
                    .task_flyover
                    .get_or_insert_with(|| cx.new(|cx| TaskFlyover::new(ticket, stage, task, domains, cx)))
                    .clone();
                if self.task_flyover_events.is_none() {
                    self.task_flyover_events = Some(cx.subscribe(&surface, |host, _, _: &TaskFlyoverEvent, cx| {
                        host.request_dismiss();
                        cx.notify();
                    }));
                }
                surface.into_any_element()
            }
            Overlay::ProjectFlyover => {
                let project = self.selected_project.clone()?;
                let (domains, _, _) = self.ticket_inputs.clone()?;
                if self
                    .project_flyover
                    .as_ref()
                    .is_some_and(|surface| surface.read(cx).project_id() != &project)
                {
                    self.project_flyover = None;
                    self.project_flyover_events = None;
                }
                let surface = self
                    .project_flyover
                    .get_or_insert_with(|| cx.new(|cx| ProjectFlyover::new(project, domains, cx)))
                    .clone();
                if self.project_flyover_events.is_none() {
                    self.project_flyover_events = Some(cx.subscribe(&surface, |host, _, event, cx| {
                        match event {
                            ProjectFlyoverEvent::DismissRequested => host.request_dismiss(),
                            ProjectFlyoverEvent::OpenTicket(ticket) => {
                                host.pending_ticket_event = Some(HostEvent::OpenTicket((**ticket).clone()));
                                host.request_dismiss();
                            }
                            ProjectFlyoverEvent::OpenProject(id) => {
                                host.pending_ticket_event =
                                    Some(HostEvent::Chat(crate::chat::ChatPageEvent::OpenProject(id.clone())));
                                host.request_dismiss();
                            }
                            ProjectFlyoverEvent::NewTicket(id) => {
                                host.pending_ticket_event =
                                    Some(HostEvent::Chat(crate::chat::ChatPageEvent::NewTicket(id.clone())));
                                host.request_dismiss();
                            }
                        }
                        cx.notify();
                    }));
                }
                surface.into_any_element()
            }
            Overlay::MyDay => {
                let (domains, _, _) = self.ticket_inputs.as_ref()?;
                let domains = domains.clone();
                let created = self.my_day.is_none();
                let surface = self
                    .my_day
                    .get_or_insert_with(|| cx.new(|cx| MyDay::new(domains, cx)))
                    .clone();
                if self.my_day_events.is_none() {
                    self.my_day_events = Some(cx.subscribe(&surface, |host, _, event, cx| {
                        match event {
                            MyDayEvent::DismissRequested => host.request_dismiss(),
                            MyDayEvent::OpenTicket(ticket) => {
                                host.pending_ticket_event = Some(HostEvent::OpenTicket(ticket.clone()));
                                host.request_dismiss();
                            }
                            MyDayEvent::OpenProjectFlyover(project) => {
                                host.pending_ticket_event = Some(HostEvent::OpenProjectFlyover(project.clone()));
                                host.request_dismiss();
                            }
                        }
                        cx.notify();
                    }));
                }
                if created {
                    self.refreshed_surface = Some((overlay, self.coordinator.generation()));
                } else if self.refreshed_surface != Some((overlay, self.coordinator.generation())) {
                    surface.update(cx, |surface, cx| surface.reopen(cx));
                    self.refreshed_surface = Some((overlay, self.coordinator.generation()));
                }
                surface.into_any_element()
            }
            Overlay::Myself => self.myself.clone()?.into_any_element(),
            Overlay::Celebration => self.celebration.clone()?.into_any_element(),
            Overlay::TopbarMenu => unreachable!("the menu renders in the app row"),
        };
        Some((overlay, element))
    }
}

impl Render for OverlayManager {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if (self.pending_layers.is_some() || self.pending_plugin_error)
            && self.coordinator.current() != Some(Overlay::CommandPalette)
            && self.coordinator.phase() != Some(TransitionPhase::Exiting)
        {
            self.coordinator.open(Overlay::CommandPalette, window, cx);
        }
        if self.coordinator.current() == Some(Overlay::Myself)
            && self.coordinator.phase() == Some(TransitionPhase::Exiting)
            && self.identity_clear_generation != Some(self.coordinator.generation())
        {
            let generation = self.coordinator.generation();
            self.identity_clear_generation = Some(generation);
            cx.on_next_frame(window, move |host, window, cx| {
                if let Some(page) = &host.myself {
                    page.update(cx, |page, cx| page.clear_identity_inputs(window, cx));
                }
            });
        }
        if let Some(project) = self.pending_project.take() {
            self.open_project_flyover(project, window, cx);
        }
        if !self.coordinator.transitioning() {
            self.transition_generation = None;
            self.transition_task = None;
        } else if self.transition_generation != Some(self.coordinator.generation()) {
            self.transition_task = None;
            let generation = self.coordinator.generation();
            self.transition_generation = Some(generation);
            if cx.reduce_motion() {
                self.coordinator.complete_transition();
                self.transition_generation = None;
            } else {
                self.transition_task = Some(cx.spawn(async move |host, cx| {
                    cx.background_executor()
                        .timer(super::coordinator::OVERLAY_TRANSITION_DURATION)
                        .await;
                    let _ = host.update(cx, |host, cx| {
                        if host.coordinator.generation() == generation {
                            host.transition_generation = None;
                            host.transition_task = None;
                            host.coordinator.complete_transition();
                        }
                        cx.notify();
                    });
                }));
            }
        }
        let active = self.active_surface(window, cx);
        if active.is_some() && self.coordinator.current() == Some(Overlay::Celebration) && !self.celebration_presented {
            self.celebration_presented = true;
            let number = self.celebration_number;
            cx.on_next_frame(window, move |host, _, cx| {
                if host.coordinator.current() == Some(Overlay::Celebration)
                    && host.celebration_number == number
                    && let Some(number) = number
                {
                    cx.emit(HostEvent::CelebrationPresented(number));
                }
            });
        }
        if let Some(overlay) = self.coordinator.current() {
            self.schedule_focus(overlay, window, cx);
        }
        let rendered = active.map(|(overlay, element)| {
            transition_element(
                element,
                overlay,
                self.coordinator.phase(),
                self.coordinator.generation(),
                window.bounds().size.width,
                window.bounds().size.height,
                cx.reduce_motion(),
            )
        });
        if rendered.is_some()
            && self.coordinator.current() == Some(Overlay::ApplicationSettings)
            && !self.settings_presented
        {
            self.settings_presented = true;
            cx.emit(HostEvent::SettingsPresented);
        }
        if !self.coordinator.has_overlay() {
            self.coordinator.restore_focus(window, cx);
            if self.dismissal_pending {
                self.dismissal_pending = false;
                cx.emit(HostEvent::Dismissed);
            }
            if let Some(event) = self.pending_ticket_event.take() {
                cx.emit(event);
            }
            if let Some((command, context)) = self.pending_command.take() {
                cx.emit(HostEvent::ExecuteCommand(command, context));
            }
        }
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .on_key_down(cx.listener(Self::handle_key_down))
            .children(rendered)
    }
}
