use gpui::prelude::FluentBuilder as _;
use gpui::{
    AppContext as _, Context, InteractiveElement as _, IntoElement, KeyDownEvent, MouseMoveEvent, ParentElement as _,
    Render, Styled as _, Window, div, px,
};
use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _, button::ButtonVariants as _};

use super::view::{DomainStreamStatus, FirstTouchScreen, YachUserInterface};
use super::workspace::Workspace;
use crate::application::overlays::{
    coordinator::Overlay,
    manager::{HostEvent, PluginLayerRequest},
};
use crate::chat::ChatPageEvent;
use crate::commands::keyboard::workspace_key_context;
use crate::commands::{COMMANDS, CommandContext, dispatch_registered_command};
use crate::components::Button;
use crate::components::layout::PAGE_PADDING;
use crate::components::workbook_gallery::OpenGalleryImage;
use crate::dashboard::DashboardEvent;
use crate::labels::diagnostics as labels;
use crate::labels::just_do_it as just_do_it_labels;
use crate::onboarding::import_screen::{ImportComplete, ImportScreen};
use crate::onboarding::returning_screen::{ReturningEvent, ReturningScreen};
use crate::onboarding::welcome_screen::WelcomeScreen;
use crate::profile::MyselfEvent;
use crate::project::page::ProjectTab;
use crate::settings::store::Workspace as BindingWorkspace;
use crate::workshop::WorkshopDestination;
use hades::user::{BillNumber, WorkshopRoom};
use {crate::onboarding::passphrase_screen::PassphraseEvent, crate::onboarding::passphrase_screen::PassphraseScreen};

impl Render for YachUserInterface {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.first_touch == FirstTouchScreen::Returning
            && self.returning_screen.is_none()
            && let Some(domains) = self.runtime_services.domains.clone()
        {
            let screen = cx.new(|cx| ReturningScreen::new(domains, window, cx));
            let events = cx.subscribe(&screen, |shell, _, event: &ReturningEvent, cx| match event {
                ReturningEvent::New => {
                    shell.new_user_chosen = true;
                    shell.refresh_first_touch(cx);
                }
                ReturningEvent::Staged(_peer) => {
                    shell.first_touch_read_generation = shell.first_touch_read_generation.wrapping_add(1);
                    shell.first_touch = FirstTouchScreen::RestartRequired;
                    cx.notify();
                }
            });
            self.returning_screen = Some(screen);
            self.returning_events = Some(events);
        }
        if let FirstTouchScreen::ImportMapping { peer } = &self.first_touch
            && self.import_screen.is_none()
            && let Some(domains) = self.runtime_services.domains.clone()
        {
            let peer = peer.clone();
            let screen = cx.new(|cx| ImportScreen::new(domains, peer, window, cx));
            let events = cx.subscribe(&screen, |shell, _, _: &ImportComplete, cx| shell.finish_launch(cx));
            self.import_screen = Some(screen);
            self.import_events = Some(events);
        }
        if self.welcome_session.is_some()
            && self.welcome_session != self.welcome_bound
            && let (Some(id), Some(domains), Some(inputs)) = (
                self.welcome_session,
                self.runtime_services.domains.clone(),
                self.project_chat_inputs.clone(),
            )
        {
            if let Some(old) = self.welcome_entity.take() {
                cx.defer(move |cx| old.update(cx, |screen, cx| screen.set_shown(false, cx)));
            }
            let welcome = cx.new(|cx| WelcomeScreen::new(id, inputs.bridge, &domains, inputs.reading, window, cx));
            self.welcome_chat_events = Some(cx.subscribe(&welcome, |shell, _, event: &ChatPageEvent, cx| {
                shell.pending_chat_events.push(event.clone());
                cx.notify();
            }));
            self.welcome_screen = Some(welcome.clone().into());
            self.welcome_entity = Some(welcome);
            self.polling_visibility = None;
            self.welcome_bound = Some(id);
        }
        if let Some(mode) = self.passphrase_mode.take() {
            let domains = self.runtime_services.domains.clone();
            let screen = cx.new(|cx| PassphraseScreen::new(mode, domains, window, cx));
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
        crate::ticket::just_do_it::sync_dialog(self, window, cx);
        if let Some(ticket) = self.just_do_it_open.take() {
            self.overlays
                .update(cx, |host, cx| host.open_ticket_flyover(ticket, window, cx));
        }
        if std::mem::take(&mut self.refocus_workspace) && !self.overlays.read(cx).has_overlay() {
            window.focus(&self.workspace_focus_handle, cx);
            if self.workspace == Workspace::Chat
                && let Some(chat) = self.chat.clone()
            {
                chat.update(cx, |chat, cx| chat.focus_selected_composer(window, cx));
            }
        }
        if !self.initial_focus_scheduled && !self.overlays.read(cx).has_overlay() && window.focused(cx).is_none() {
            self.initial_focus_scheduled = true;
            window.focus(&self.workspace_focus_handle, cx);
        }
        if self.workspace == Workspace::Terminal
            && !self.overlays.read(cx).has_overlay()
            && (window.focused(cx).is_none() || self.workspace_focus_handle.is_focused(window))
            && let Some(page) = self.terminal.clone()
        {
            page.update(cx, |page, cx| page.focus(window, cx));
        }
        self.dispatch_pending_events(window, cx);
        let menu_allowed = self.overlay_allowed(Overlay::TopbarMenu);
        let my_day_allowed = self.overlay_allowed(Overlay::MyDay);
        self.overlays.update(cx, |host, cx| {
            host.set_terminal_flyovers(menu_allowed, my_day_allowed, cx)
        });
        self.save_chat_view(cx);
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
                        && self.project_view.as_ref().is_some_and(|view| {
                            bill_tab(bill.number).is_some_and(|tab| view.read(cx).current_tab() == tab)
                        }))
                })
                .cloned();
            if let Some(bill) = bill {
                let turns_on_now = self.first_skill_bill == Some(bill.number);
                self.celebration_project = project;
                self.overlays
                    .update(cx, |host, cx| host.show_celebration(bill, turns_on_now, window, cx));
            }
        }
        let scope = self.workspace.binding();
        let input_scope = if self.overlays.read(cx).has_overlay() {
            BindingWorkspace::Global
        } else {
            scope
        };

        let workspace_visible = match self.overlays.read(cx).current() {
            None | Some(Overlay::CommandPalette) => true,
            Some(
                Overlay::ApplicationSettings | Overlay::KeyboardShortcuts | Overlay::Myself | Overlay::Celebration,
            ) => false,
            Some(
                Overlay::TopbarMenu
                | Overlay::TicketFlyover
                | Overlay::ProjectFlyover
                | Overlay::TaskFlyover
                | Overlay::MyDay,
            ) => true,
        };

        let visible = workspace_visible && self.gallery.is_none();
        let workspace = (visible
            && (self.first_touch == FirstTouchScreen::Finished
                || (self.first_touch == FirstTouchScreen::Welcome && self.workspace == Workspace::Workshop)))
            .then_some(self.workspace);
        let welcome = visible
            && self.first_touch == FirstTouchScreen::Welcome
            && self.workspace != Workspace::Workshop
            && self.welcome_screen.is_some();
        if self.polling_visibility != Some((workspace, welcome)) {
            let weak = cx.entity().downgrade();
            cx.defer(move |cx| {
                let _ = weak.update(cx, |this, cx| this.sync_polling_visibility(visible, cx));
            });
        }

        let view = self.framed_workspace_view(window, cx);
        let root = div()
            .size_full()
            .relative()
            .key_context(workspace_key_context(BindingWorkspace::Global))
            .on_action(cx.listener(|this, action: &OpenGalleryImage, window, cx| {
                if let Some(selection) = action.0.clone() {
                    this.show_gallery(selection, window, cx);
                }
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if this.gallery.is_some() {
                    if event.keystroke.key == "escape" {
                        this.close_gallery(window, cx);
                    }
                    cx.stop_propagation();
                    return;
                }
                this.overlays
                    .update(cx, |host, cx| host.handle_key_down(event, window, cx));
            }))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, window, cx| {
                if this.gallery.is_some() {
                    return;
                }
                this.overlays
                    .update(cx, |host, cx| host.update_pointer(event.position, window, cx));
            }))
            .on_mouse_exit(cx.listener(|this, _, window, cx| {
                if this.gallery.is_some() {
                    return;
                }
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
            .when(self.first_touch == FirstTouchScreen::Finished, |root| {
                root.child(self.overlays.clone())
            })
            .when_some(self.gate_command_message, |root, message| {
                root.child(
                    div()
                        .absolute()
                        .bottom(px(PAGE_PADDING))
                        .left_4()
                        .flex()
                        .items_center()
                        .gap_2()
                        .p_2()
                        .occlude()
                        .bg(cx.theme().popover)
                        .border_1()
                        .border_color(cx.theme().border)
                        .child(message)
                        .child(
                            Button::new("dismiss-gate-command-message")
                                .ghost()
                                .small()
                                .icon(IconName::Close)
                                .accessibility_label(labels::DISMISS_COMMAND_ERROR)
                                .on_click(cx.listener(|shell, _, _, cx| {
                                    shell.gate_command_message = None;
                                    cx.notify();
                                })),
                        ),
                )
            })
            .children(self.gallery.as_ref().map(|gallery| {
                div()
                    .absolute()
                    .inset_0()
                    .occlude()
                    .bg(cx.theme().background)
                    .child(gallery.view.clone())
            }));

        if self.first_touch == FirstTouchScreen::Finished && self.gallery.is_none() {
            COMMANDS
                .iter()
                .fold(root, |root, command| command.install_handler(root, cx))
        } else {
            root
        }
    }
}

impl YachUserInterface {
    fn dispatch_pending_events(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let host_events = std::mem::take(&mut self.pending_host_events);
        let dashboard_events = std::mem::take(&mut self.pending_dashboard_events);
        let mut chat_events = std::mem::take(&mut self.pending_chat_events);
        for event in host_events {
            match event {
                HostEvent::Chat(event) => chat_events.push(event),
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
                HostEvent::OpenProjectRecords(id) => self.open_project_records(id, window, cx),
                // The identity key is a modal: it opens over whatever is showing, without the Myself sheet.
                HostEvent::OpenIdentityKeys => {
                    if let Some(page) = self.ensure_myself(window, cx) {
                        page.update(cx, |page, cx| page.open_identity_keys(window, cx));
                    }
                }
                HostEvent::OpenProjectManage(id) => {
                    self.open_project(id, window, cx);
                    if let Some(project) = &self.project_view {
                        project.update(cx, |project, cx| project.open_tab(ProjectTab::Manage, cx));
                    }
                }
                HostEvent::ArchiveTicket(id) => crate::ticket::commands::confirm_archive(self, id, None, window, cx),
                HostEvent::OpenSession(id) => {
                    self.open_session_in_chat(id, window, cx);
                }
                HostEvent::OpenRecentChat(id, generation, chat_generation) => {
                    if self.workspace == Workspace::Chat
                        && self.workspace_generation == generation
                        && self.chat.as_ref().is_some_and(|chat| {
                            let chat = chat.read(cx);
                            chat.current_session().is_none() && chat.workspace_open_generation() == chat_generation
                        })
                    {
                        self.open_session_in_chat(id, window, cx);
                    }
                }
                HostEvent::CelebrationPresented(_) => {}
                HostEvent::CelebrationRetry => self.refresh_hello_world(true, false, cx),
                HostEvent::CelebrationOpen(number) => {
                    let id = self.celebration_project.take();
                    if number == BillNumber::Bill01 {
                        self.open_workshop(WorkshopDestination::App, cx);
                    } else if let Some(room) = WorkshopRoom::of_bill(number) {
                        self.open_workshop(WorkshopDestination::Researcher(room), cx);
                    } else if let Some(id) = id {
                        self.open_project(id, window, cx);
                        if let Some(project) = &self.project_view
                            && let Some(tab) = bill_tab(number)
                        {
                            project.update(cx, |project, cx| project.open_tab(tab, cx));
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
                        self.open_workshop(crate::workshop::WorkshopDestination::App, cx);
                    }
                }
            }
        }
        for event in dashboard_events {
            match event {
                DashboardEvent::OpenProject(project) => self.open_project(project, window, cx),
                DashboardEvent::ProjectSelected(project) => {
                    if self.workspace == Workspace::Dashboard {
                        self.command_context = project
                            .map(CommandContext::Project)
                            .unwrap_or(CommandContext::None);
                        let context = self.command_context.clone();
                        self.overlays
                            .update(cx, |host, cx| host.set_command_context(context, cx));
                        // The status bar shows the selected project's path and branch.
                        cx.notify();
                    }
                }
                DashboardEvent::OpenTicketPage(ticket_id) => {
                    if let Some(domains) = self.runtime_services.domains.clone() {
                        let runtime = domains.runtime.clone();
                        let task = runtime.spawn(async move { domains.store.ticket_detail(&ticket_id).await });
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
                DashboardEvent::OpenTicket(ticket) => {
                    self.overlays
                        .update(cx, |host, cx| host.open_ticket_flyover(ticket, window, cx));
                    cx.notify();
                }
                DashboardEvent::BuildOpenTicket { ticket, launch_failed } => {
                    if launch_failed {
                        self.gate_command_message = Some(just_do_it_labels::LAUNCH_FAILED);
                    }
                    self.overlays
                        .update(cx, |host, cx| host.open_ticket_flyover(ticket, window, cx));
                    cx.notify();
                }
                DashboardEvent::OpenSession(id) => self.open_session_in_chat(id, window, cx),
                DashboardEvent::ReopenTicket(id) => crate::ticket::commands::reopen(self, id, cx),
                DashboardEvent::ArchiveTicket(id) => {
                    crate::ticket::commands::confirm_archive(self, id, None, window, cx)
                }
                DashboardEvent::CancelTicket(id) => crate::ticket::commands::confirm_cancel(self, id, window, cx),
                DashboardEvent::OpenCommandPalette => {
                    if self.workspace == Workspace::Dashboard {
                        self.command_context = self
                            .dashboard
                            .read(cx)
                            .selected_project()
                            .map(CommandContext::Project)
                            .unwrap_or(CommandContext::None);
                        let context = self.command_context.clone();
                        self.overlays
                            .update(cx, |host, cx| host.set_command_context(context, cx));
                    }
                    self.toggle_overlay(Overlay::CommandPalette, window, cx)
                }
            }
        }
        for event in chat_events {
            match event {
                ChatPageEvent::OpenDashboard => self.select_workspace(Workspace::Dashboard, cx),
                ChatPageEvent::OpenProject(id) => self.open_project(id, window, cx),
                ChatPageEvent::ExecuteCommand(command_id, context) => {
                    self.pending_command_context = Some(context);
                    if !dispatch_registered_command(command_id, window, cx) {
                        self.pending_command_context = None;
                    }
                }
                ChatPageEvent::NewTicket(id) => {
                    self.open_project(id, window, cx);
                    if let Some(project) = &self.project_view {
                        project.update(cx, |project, cx| project.open_new_ticket(window, cx));
                    }
                }
                ChatPageEvent::OpenDiscussSettings => self.open_overlay(Overlay::ApplicationSettings, window, cx),
                ChatPageEvent::TakeBack(id) => self.take_back_session(id, cx),
                ChatPageEvent::OpenTicket(ticket) => self.open_ticket(&ticket, window, cx),
                ChatPageEvent::OpenWorkshop(destination) => self.open_workshop(destination, cx),
                ChatPageEvent::OpenSession(id) => self.open_session_in_chat(id, window, cx),
                ChatPageEvent::OpenPluginLayers { session, outcome } => {
                    if let (Some(layer), Some(inputs), Some(domains)) = (
                        outcome.layer,
                        self.ticket_session_inputs.as_ref(),
                        self.runtime_services.domains.as_ref(),
                    ) && let Some(service) = inputs.0.plugins()
                    {
                        let request = PluginLayerRequest {
                            session,
                            plugin_id: outcome.plugin_id,
                            command_id: outcome.command_id,
                            layer,
                            generation: outcome.generation,
                            service,
                            runtime: domains.runtime.clone(),
                        };
                        self.overlays
                            .update(cx, |host, cx| host.open_plugin_layers(request, window, cx));
                    }
                }
            }
        }
        let myself_events = std::mem::take(&mut self.pending_myself_events);
        for event in myself_events {
            match event {
                MyselfEvent::Close => self.overlays.update(cx, |host, _| host.dismiss()),
                MyselfEvent::OpenMachines => {
                    self.overlays.update(cx, |host, _| host.dismiss());
                    self.open_workshop(WorkshopDestination::Researcher(WorkshopRoom::Terrain), cx);
                }
            }
        }
    }
}

fn bill_tab(number: BillNumber) -> Option<ProjectTab> {
    match number {
        BillNumber::Bill02r => Some(ProjectTab::Changes),
        BillNumber::Bill02s => Some(ProjectTab::Context),
        BillNumber::Bill02c => Some(ProjectTab::Manage),
        BillNumber::Bill01
        | BillNumber::Bill03Stages
        | BillNumber::Bill02Orientation
        | BillNumber::Bill02Approval
        | BillNumber::Bill03Build
        | BillNumber::Bill03Routines
        | BillNumber::Bill03Context
        | BillNumber::Bill03Terrain => None,
    }
}

#[cfg(test)]
mod bill_tests {
    use super::{BillNumber, bill_tab};

    #[test]
    fn new_bills_do_not_target_project_tabs() {
        for bill in [
            BillNumber::Bill01,
            BillNumber::Bill02Orientation,
            BillNumber::Bill02Approval,
            BillNumber::Bill03Stages,
            BillNumber::Bill03Routines,
            BillNumber::Bill03Build,
            BillNumber::Bill03Context,
            BillNumber::Bill03Terrain,
        ] {
            assert!(bill_tab(bill).is_none());
        }
    }
}
