//! Retained owner for application-level overlay presentation and lifecycle.

use std::{path::PathBuf, rc::Rc};

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, InteractiveElement as _, IntoElement, ParentElement as _,
    Pixels, Point, Render, Subscription, Task, WeakFocusHandle, Window, div, prelude::Styled as _,
};

use super::super::adapters::keyboard::EffectiveBindingProvider;
use super::super::commands::CommandContext;
use super::super::shell::services::DomainServices;
use super::super::shell::services::{SettingsSurfaceClose, UserInterfaceSurfaces};
use super::application_settings::ApplicationSettingsOverlay;
use super::celebration::{Celebration, CelebrationEvent};
use super::command_palette::{CommandPaletteOverlay, PaletteEvent, Transition};
use super::coordinator::{Overlay, OverlayCoordinator, TransitionPhase, transition_element};
use super::keyboard_shortcuts::KeyboardShortcutsOverlay;
use super::topbar_menu::{MenuConfiguration, MenuEvent, ShortcutResolver, TopbarMenuOverlay};
use super::workspace_selector::{WorkspaceChoice, WorkspaceSelectorEvent, WorkspaceSelectorOverlay};
use crate::application_runtime::AssistantReadingSettings;
use crate::application_runtime::Workspace as BindingWorkspace;
use crate::application_ui::components::bill_art_path;
use crate::bridges::DiscussBridge;
use crate::profile_ui::{AllBills, AllBillsEvent, MyDay, MyDayEvent};
use crate::ticket::{ProjectId, Ticket, TicketId};
use crate::ticket_ui::{ProjectFlyover, ProjectFlyoverEvent, TicketFlyover, TicketFlyoverEvent, TicketPageEvent};
use crate::user::{Bill, BillNumber, WorkshopRoom};
use tokio::sync::watch;

/// Reveal zone: pointer within 2 px of the left edge, centered in the middle third.
const MY_DAY_REVEAL_EDGE_PX: f32 = 2.0;

/// Application effects requested by an overlay after its own interaction completes.
pub(crate) enum HostEvent {
    ExecuteCommand(&'static str, CommandContext),
    SettingsPresented,
    Dismissed,
    OpenTicket(Ticket),
    OpenProjectFlyover(ProjectId),
    OpenProjectManage(ProjectId),
    OpenProjectTerrain(ProjectId),
    OpenSession(corv::DiscussSessionId),
    OpenRecentChat(corv::DiscussSessionId, u64, u64),
    OpenWorkshop(Option<WorkshopRoom>),
    CelebrationPresented(BillNumber),
    CelebrationOpen(BillNumber),
    CelebrationSonya,
    WorkspaceSelected(WorkspaceChoice),
}

/// Owns overlay identity, retained surfaces, subscriptions and transition completion.
pub(crate) struct OverlayManager {
    coordinator: OverlayCoordinator,
    surfaces: std::rc::Rc<dyn UserInterfaceSurfaces>,
    workspace: BindingWorkspace,
    context: CommandContext,
    settings: ApplicationSettingsOverlay,
    settings_machines_pending: bool,
    shortcuts: KeyboardShortcutsOverlay,
    palette: Option<Entity<CommandPaletteOverlay>>,
    menu: Option<Entity<TopbarMenuOverlay>>,
    selector: Option<Entity<WorkspaceSelectorOverlay>>,
    selector_events: Option<Subscription>,
    selector_choice: WorkspaceChoice,
    workshop_visible: bool,
    ticket_flyover: Option<Entity<TicketFlyover>>,
    project_flyover: Option<Entity<ProjectFlyover>>,
    project_flyover_events: Option<Subscription>,
    all_bills: Option<Entity<AllBills>>,
    all_bills_events: Option<Subscription>,
    my_day: Option<Entity<MyDay>>,
    my_day_events: Option<Subscription>,
    refreshed_surface: Option<(Overlay, u64)>,
    selected_project: Option<ProjectId>,
    pending_project: Option<ProjectId>,
    celebration: Option<Entity<Celebration>>,
    celebration_events: Option<Subscription>,
    celebration_number: Option<BillNumber>,
    celebration_presented: bool,
    selected_ticket: Option<TicketId>,
    ticket_inputs: Option<(DomainServices, DiscussBridge, watch::Receiver<AssistantReadingSettings>)>,
    ticket_config_dir: Option<PathBuf>,
    pending_ticket_event: Option<HostEvent>,
    palette_events: Option<Subscription>,
    menu_events: Option<Subscription>,
    ticket_flyover_events: Option<Subscription>,
    transition_generation: Option<u64>,
    transition_task: Option<Task<()>>,
    focus_generation: Option<(Overlay, u64)>,
    settings_clear_generation: Option<u64>,
    pending_command: Option<(&'static str, CommandContext)>,
    settings_presented: bool,
    dismissal_pending: bool,
    menu_revealed: bool,
    menu_allowed: bool,
    my_day_allowed: bool,
}

impl EventEmitter<HostEvent> for OverlayManager {}

impl OverlayManager {
    pub(crate) fn show_machines_in_settings(&mut self, cx: &mut Context<Self>) {
        self.settings_machines_pending = true;
        cx.notify();
    }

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
            settings_machines_pending: false,
            shortcuts: KeyboardShortcutsOverlay::default(),
            palette: None,
            menu: None,
            selector: None,
            selector_events: None,
            selector_choice: WorkspaceChoice::Machine,
            workshop_visible: false,
            ticket_flyover: None,
            project_flyover: None,
            project_flyover_events: None,
            all_bills: None,
            all_bills_events: None,
            my_day: None,
            my_day_events: None,
            refreshed_surface: None,
            selected_project: None,
            pending_project: None,
            celebration: None,
            celebration_events: None,
            celebration_number: None,
            celebration_presented: false,
            selected_ticket: None,
            ticket_inputs: None,
            ticket_config_dir: None,
            pending_ticket_event: None,
            palette_events: None,
            menu_events: None,
            ticket_flyover_events: None,
            transition_generation: None,
            transition_task: None,
            focus_generation: None,
            settings_clear_generation: None,
            pending_command: None,
            settings_presented: false,
            dismissal_pending: false,
            menu_revealed: false,
            menu_allowed: true,
            my_day_allowed: true,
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
        self.celebration_events = Some(cx.subscribe(&surface, |host, _, event, cx| {
            match event {
                CelebrationEvent::OpenUnlockedView(number) => {
                    host.pending_ticket_event = Some(HostEvent::CelebrationOpen(*number))
                }
                CelebrationEvent::ReturnToSonya => host.pending_ticket_event = Some(HostEvent::CelebrationSonya),
                CelebrationEvent::Dismiss => {}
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

    pub(crate) fn open(&mut self, overlay: Overlay, window: &Window, cx: &App) {
        if !self.inputs_available(overlay) {
            return;
        }
        self.prepare_surface(overlay);
        self.coordinator.open(overlay, window, cx);
    }

    pub(crate) fn open_all_bills(&mut self, window: &Window, cx: &App) {
        self.open(Overlay::AllBills, window, cx);
    }

    pub(crate) fn open_unfocused(&mut self, overlay: Overlay) {
        if !self.inputs_available(overlay) {
            return;
        }
        self.prepare_surface(overlay);
        self.coordinator.open_unfocused(overlay);
    }

    pub(crate) fn toggle(&mut self, overlay: Overlay, window: &Window, cx: &App) {
        if self.coordinator.current() == Some(overlay) {
            self.request_dismiss();
        } else {
            if !self.inputs_available(overlay) {
                return;
            }
            self.prepare_surface(overlay);
            self.coordinator.toggle(overlay, window, cx);
        }
    }

    fn inputs_available(&self, overlay: Overlay) -> bool {
        match overlay {
            Overlay::AllBills => self.ticket_inputs.is_some(),
            Overlay::TopbarMenu => self.menu_allowed,
            Overlay::MyDay => self.my_day_allowed && self.ticket_inputs.is_some() && self.ticket_config_dir.is_some(),
            _ => true,
        }
    }

    pub(crate) fn dismiss(&mut self) {
        self.request_dismiss();
    }

    pub(crate) fn set_ticket_config_dir(&mut self, config_dir: PathBuf) {
        self.ticket_config_dir = Some(config_dir);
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
        self.prepare_surface(Overlay::TicketFlyover);
        self.coordinator.open(Overlay::TicketFlyover, window, cx);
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
        self.prepare_surface(Overlay::ProjectFlyover);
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
        if !menu {
            self.menu_revealed = false;
        }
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

    fn prepare_surface(&mut self, overlay: Overlay) {
        self.menu_revealed = overlay == Overlay::TopbarMenu;
    }

    pub(crate) fn update_pointer(&mut self, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let allowed = self.coordinator.proximity_reveals_allowed();
        let height = window.viewport_size().height;
        if allowed
            && position.x <= gpui::px(MY_DAY_REVEAL_EDGE_PX)
            && position.y >= height / 3.0
            && position.y <= height * (2.0 / 3.0)
            && self.inputs_available(Overlay::MyDay)
        {
            self.open_unfocused(Overlay::MyDay);
        }
        let menu = self
            .menu
            .get_or_insert_with(|| cx.new(|cx| TopbarMenuOverlay::new(window, cx)))
            .clone();
        if self.menu_events.is_none() {
            self.menu_events = Some(cx.subscribe(&menu, |host, _, event, cx| {
                match event {
                    MenuEvent::RevealRequested => host.menu_revealed = true,
                    MenuEvent::OpenRequested => {
                        host.open_unfocused(Overlay::TopbarMenu);
                    }
                    MenuEvent::DismissRequested => {
                        host.menu_revealed = false;
                        if host.coordinator.current() == Some(Overlay::TopbarMenu) {
                            host.request_dismiss();
                        }
                    }
                    MenuEvent::Execute(command) => {
                        host.pending_command = Some((command.id(), host.context.clone()));
                        host.request_dismiss();
                    }
                }
                cx.notify();
            }));
        }
        menu.update(cx, |menu, cx| {
            menu.pointer_moved(position, window, cx, allowed && self.menu_allowed);
        });
        let selector = self.configure_selector(cx);
        let allowed = self.coordinator.proximity_reveals_allowed()
            || self.coordinator.current() == Some(Overlay::WorkspaceSelector);
        selector.update(cx, |selector, cx| {
            selector.update_pointer(position, window.viewport_size().width, allowed, cx)
        });
    }

    pub(crate) fn set_selector_choice(&mut self, choice: WorkspaceChoice, cx: &mut Context<Self>) {
        self.selector_choice = choice;
        if let Some(selector) = &self.selector {
            selector.update(cx, |selector, cx| selector.set_selected(choice, cx));
        }
    }

    pub(crate) fn set_workshop_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        self.workshop_visible = visible;
        if let Some(selector) = &self.selector {
            selector.update(cx, |selector, cx| selector.set_workshop_visible(visible, cx));
        }
    }

    fn configure_selector(&mut self, cx: &mut Context<Self>) -> Entity<WorkspaceSelectorOverlay> {
        let choice = self.selector_choice;
        let selector = self
            .selector
            .get_or_insert_with(|| cx.new(|cx| WorkspaceSelectorOverlay::new(choice, cx)))
            .clone();
        if self.selector_events.is_none() {
            self.selector_events = Some(cx.subscribe(&selector, |host, _, event, cx| {
                match event {
                    WorkspaceSelectorEvent::RevealRequested if !host.coordinator.has_overlay() => {
                        host.open_unfocused(Overlay::WorkspaceSelector);
                    }
                    WorkspaceSelectorEvent::DismissRequested
                        if host.coordinator.current() == Some(Overlay::WorkspaceSelector) =>
                    {
                        host.request_dismiss()
                    }
                    WorkspaceSelectorEvent::Selected(choice)
                        if host.coordinator.current() == Some(Overlay::WorkspaceSelector) =>
                    {
                        host.selector_choice = *choice;
                        host.pending_ticket_event = Some(HostEvent::WorkspaceSelected(*choice));
                        host.request_dismiss();
                    }
                    _ => {}
                }
                cx.notify();
            }));
        }
        let visible = self.coordinator.current() == Some(Overlay::WorkspaceSelector);
        selector.update(cx, |selector, cx| {
            selector.set_selected(self.selector_choice, cx);
            selector.set_workshop_visible(self.workshop_visible, cx);
            selector.set_visible(visible, cx);
        });
        selector
    }

    fn configure_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<TopbarMenuOverlay> {
        let menu = self
            .menu
            .get_or_insert_with(|| cx.new(|cx| TopbarMenuOverlay::new(window, cx)))
            .clone();
        if self.menu_events.is_none() {
            self.menu_events = Some(cx.subscribe(&menu, |host, _, event, cx| {
                match event {
                    MenuEvent::RevealRequested => host.menu_revealed = true,
                    MenuEvent::OpenRequested => host.open_unfocused(Overlay::TopbarMenu),
                    MenuEvent::DismissRequested => {
                        host.menu_revealed = false;
                        if host.coordinator.current() == Some(Overlay::TopbarMenu) {
                            host.request_dismiss();
                        }
                    }
                    MenuEvent::Execute(command) => {
                        host.pending_command = Some((command.id(), host.context.clone()));
                        host.request_dismiss();
                    }
                }
                cx.notify();
            }));
        }
        let bindings = EffectiveBindingProvider::global(cx).clone();
        let resolver_bindings = bindings.clone();
        let resolver: ShortcutResolver = Rc::new(move |id, workspace| {
            resolver_bindings
                .for_command(id, workspace)
                .and_then(|binding| binding.keystrokes.clone())
        });
        menu.update(cx, |menu, cx| {
            menu.configure(
                MenuConfiguration {
                    open: self.coordinator.current() == Some(Overlay::TopbarMenu),
                    revealed: self.menu_revealed,
                    workspace: self.workspace,
                    context: self.context.clone(),
                    shortcut_resolver: resolver,
                },
                window,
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
            Some(Overlay::ProjectFlyover) => {
                if let Some(surface) = &self.project_flyover {
                    surface.update(cx, |surface, cx| surface.focus(window, cx));
                }
            }
            Some(Overlay::AllBills) => {
                if let Some(surface) = &self.all_bills {
                    surface.update(cx, |surface, cx| surface.focus(window, cx));
                }
            }
            Some(Overlay::MyDay) => {
                if let Some(surface) = &self.my_day {
                    surface.update(cx, |surface, cx| surface.focus(window, cx));
                }
            }
            Some(Overlay::Celebration) => {
                if let Some(surface) = &self.celebration {
                    surface.update(cx, |surface, cx| surface.focus(window, cx));
                }
            }
            Some(Overlay::WorkspaceSelector) => {}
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
        self.menu_revealed = false;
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
        if matches!(overlay, Overlay::TopbarMenu | Overlay::WorkspaceSelector) {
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
                if self.settings_machines_pending {
                    self.settings_machines_pending = false;
                    surface.update(cx, |settings, cx| settings.show_machines(window, cx));
                }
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
                    } else {
                        palette.set_workspace(workspace, cx);
                        palette.set_context(context.clone(), cx);
                        if transition.phase.is_none() {
                            palette.clear_transition();
                        } else {
                            palette.set_transition(transition);
                        }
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
                        }
                        cx.notify();
                    }));
                }
                surface.into_any_element()
            }
            Overlay::TicketFlyover => {
                let ticket = self.selected_ticket.clone()?;
                let (domains, bridge, reading) = self.ticket_inputs.clone()?;
                let config_dir = self.ticket_config_dir.clone();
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
                        cx.new(|cx| TicketFlyover::new(ticket, domains, bridge, reading, config_dir, window, cx))
                    })
                    .clone();
                if self.ticket_flyover_events.is_none() {
                    self.ticket_flyover_events = Some(cx.subscribe(&surface, |host, surface, event, cx| {
                        match event {
                            TicketFlyoverEvent::DismissRequested => host.request_dismiss(),
                            TicketFlyoverEvent::OpenTicket(ticket) => {
                                host.pending_ticket_event = Some(HostEvent::OpenTicket(ticket.clone()));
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
                            TicketFlyoverEvent::Page(TicketPageEvent::OpenWorkshop { room }) => {
                                host.pending_ticket_event = Some(HostEvent::OpenWorkshop(*room));
                                host.request_dismiss();
                            }
                            TicketFlyoverEvent::Page(TicketPageEvent::Dashboard | TicketPageEvent::Commands) => {
                                host.request_dismiss()
                            }
                        }
                        cx.notify();
                    }));
                }
                surface.into_any_element()
            }
            Overlay::ProjectFlyover => {
                let project = self.selected_project.clone()?;
                let (domains, bridge, _) = self.ticket_inputs.clone()?;
                let config_dir = self.ticket_config_dir.clone();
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
                    .get_or_insert_with(|| {
                        cx.new(|cx| ProjectFlyover::new(project, domains, bridge, config_dir, window, cx))
                    })
                    .clone();
                if self.project_flyover_events.is_none() {
                    self.project_flyover_events = Some(cx.subscribe(&surface, |host, _, event, cx| {
                        match event {
                            ProjectFlyoverEvent::DismissRequested => host.request_dismiss(),
                            ProjectFlyoverEvent::ExecuteCommand(id, context) => {
                                host.pending_command = Some((*id, context.clone()));
                                host.request_dismiss();
                            }
                            ProjectFlyoverEvent::OpenManage(id) => {
                                host.pending_ticket_event = Some(HostEvent::OpenProjectManage(id.clone()));
                                host.request_dismiss();
                            }
                        }
                        cx.notify();
                    }));
                }
                surface.into_any_element()
            }
            Overlay::AllBills => {
                let (domains, _, _) = self.ticket_inputs.clone()?;
                let created = self.all_bills.is_none();
                let surface = self
                    .all_bills
                    .get_or_insert_with(|| cx.new(|cx| AllBills::new(domains, window, cx)))
                    .clone();
                if self.all_bills_events.is_none() {
                    self.all_bills_events = Some(cx.subscribe(&surface, |host, _, event, cx| {
                        if matches!(event, AllBillsEvent::DismissRequested) {
                            host.request_dismiss();
                        }
                        cx.notify();
                    }));
                }
                if created {
                    self.refreshed_surface = Some((overlay, self.coordinator.generation()));
                } else if self.refreshed_surface != Some((overlay, self.coordinator.generation())) {
                    surface.update(cx, |surface, cx| surface.refresh(cx));
                    self.refreshed_surface = Some((overlay, self.coordinator.generation()));
                }
                surface.into_any_element()
            }
            Overlay::MyDay => {
                let (domains, bridge, _) = self.ticket_inputs.clone()?;
                let config_dir = self.ticket_config_dir.clone()?;
                let created = self.my_day.is_none();
                let surface = self
                    .my_day
                    .get_or_insert_with(|| cx.new(|cx| MyDay::new(domains, bridge, config_dir, window, cx)))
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
                    surface.update(cx, |surface, cx| surface.refresh(cx));
                    self.refreshed_surface = Some((overlay, self.coordinator.generation()));
                }
                surface.into_any_element()
            }
            Overlay::Celebration => self.celebration.clone()?.into_any_element(),
            Overlay::TopbarMenu => unreachable!("the menu renders separately"),
            Overlay::WorkspaceSelector => unreachable!("the selector renders separately"),
        };
        Some((overlay, element))
    }
}

impl Render for OverlayManager {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.coordinator.current() == Some(Overlay::ApplicationSettings)
            && self.coordinator.phase() == Some(TransitionPhase::Exiting)
            && self.settings_clear_generation != Some(self.coordinator.generation())
        {
            let generation = self.coordinator.generation();
            self.settings_clear_generation = Some(generation);
            cx.on_next_frame(window, move |host, window, cx| {
                host.settings.clear_identity_inputs(window, cx);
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
        let menu = self.configure_menu(window, cx);
        let selector = self.configure_selector(cx);
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .on_key_down(cx.listener(Self::handle_key_down))
            .children(rendered)
            .when(self.menu_allowed, |element| element.child(menu))
            .child(selector)
    }
}
