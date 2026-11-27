use gpui::{AppContext as _, Context, Window};

use super::app_row::WorkspaceChoice;
use super::services::DomainServices;
use super::view::{FirstTouchScreen, SonyaRequest, YachUserInterface, workshop_rooms};
use super::workspace::Workspace;
use crate::application::overlays::{coordinator::Overlay, manager::HostEvent};
use crate::chat::EmbeddedChatInputs;
use crate::commands::CommandContext;
use crate::dashboard::DashboardEvent;
use crate::profile::{MyselfEvent, MyselfPage};
use crate::reports::{ReportsPage, ReportsPageEvent};
use crate::terminal::TerminalPage;
use crate::workshop::{TeamSegment, WorkbookSegment, WorkshopDestination, WorkshopPage, WorkshopPageEvent};
use hades::project::{EnsureMode, EnsureSonyaScopeSessionInput, SonyaScope, dispatch_ensure_sonya_scope_session};
use hades::ticket::{ProjectId, Ticket};
use hades::user::{UserState, WorkshopRoom};
use hermes::Scope;
use {
    crate::project::page::ProjectView, crate::project::page::ProjectViewEvent, crate::ticket::TicketPage,
    crate::ticket::TicketPageEvent,
};

async fn deliver_workshop_message(
    domains: &DomainServices,
    inputs: &EmbeddedChatInputs,
    id: corv::DiscussSessionId,
    text: Option<String>,
) -> Result<Option<corv::DiscussSessionId>, String> {
    let Some(text) = text else {
        return Ok(Some(id));
    };
    let loaded = corv::dispatch_load_session(
        &domains.requests,
        corv::LoadSessionInput {
            discuss_session_id: id,
            page: None,
        },
    )
    .await
    .map_err(|error| error.to_string())?;
    if inputs.bridge.is_harness_driven(id).await {
        return Err(crate::labels::workshop::FLYOVER_HARNESS_OWNED.to_owned());
    }
    let (_, error) = inputs
        .bridge
        .reconnect_saved_session(&domains.requests, id, &loaded.session)
        .await;
    if let Some(error) = error {
        return Err(error.to_string());
    }
    inputs
        .bridge
        .send_user_turn(id, text)
        .await
        .map_err(|error| error.to_string())?;
    Ok(None)
}

impl YachUserInterface {
    pub(crate) fn next_chat_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cycle_page_tab(1, window, cx);
    }

    pub(crate) fn previous_chat_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cycle_page_tab(-1, window, cx);
    }

    /// Up/Down and J/K: moves the ticket selection on the dashboard or the project page.
    pub(crate) fn move_ticket_selection(&mut self, step: isize, cx: &mut Context<Self>) {
        if self.overlays.read(cx).has_overlay() {
            return;
        }
        match self.workspace {
            Workspace::Dashboard => self
                .dashboard
                .update(cx, |dashboard, cx| dashboard.move_ticket_selection(step, cx)),
            Workspace::Project => {
                if let Some(view) = &self.project_view {
                    view.update(cx, |view, cx| view.move_ticket_selection(step, cx));
                }
            }
            _ => {}
        }
    }

    /// Enter opens the selected ticket's page; Shift+Enter its flyover.
    pub(crate) fn open_selected_ticket(&mut self, flyover: bool, cx: &mut Context<Self>) {
        if self.overlays.read(cx).has_overlay() {
            return;
        }
        match self.workspace {
            Workspace::Dashboard => self
                .dashboard
                .update(cx, |dashboard, cx| dashboard.open_selected_ticket(flyover, cx)),
            Workspace::Project => {
                if let Some(view) = &self.project_view {
                    view.update(cx, |view, cx| view.open_selected_ticket(flyover, cx));
                }
            }
            _ => {}
        }
    }

    /// Opens the project of the dashboard's selected project tab.
    pub(crate) fn open_selected_project(&mut self, cx: &mut Context<Self>) {
        if self.workspace == Workspace::Dashboard {
            self.dashboard
                .update(cx, |dashboard, cx| dashboard.open_selected_project(cx));
        }
    }

    /// Closes the Chat page's shown tab, then focuses the tab shown in its place.
    pub(crate) fn close_chat_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.workspace == Workspace::Chat
            && !self.overlays.read(cx).has_overlay()
            && let Some(chat) = &self.chat
        {
            chat.update(cx, |chat, cx| {
                chat.close_current_tab(cx);
                cx.on_next_frame(window, |chat, window, cx| chat.focus_selected_composer(window, cx));
            });
        }
    }

    /// Switches the shown work conversation to its next agent.
    pub(crate) fn cycle_chat_agent(&mut self, step: isize, cx: &mut Context<Self>) {
        if self.workspace == Workspace::Chat
            && let Some(chat) = &self.chat
        {
            chat.update(cx, |chat, cx| chat.cycle_agent(step, cx));
        }
    }

    /// Ctrl+Tab and Ctrl+Shift+Tab: moves along the current page's own tabs; pages without tabs ignore them.
    fn cycle_page_tab(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        if self.overlays.read(cx).has_overlay() {
            return;
        }
        match self.workspace {
            Workspace::Chat => {
                window.focus(&self.workspace_focus_handle, cx);
                if let Some(chat) = &self.chat {
                    chat.update(cx, |chat, cx| {
                        if step < 0 {
                            chat.previous_tab(cx);
                        } else {
                            chat.next_tab(cx);
                        }
                        chat.focus_selected_composer(window, cx);
                        // The new tab's input is drawn on the next frame; focus it again once it is.
                        cx.on_next_frame(window, |chat, window, cx| chat.focus_selected_composer(window, cx));
                    });
                }
            }
            Workspace::Dashboard => self
                .dashboard
                .update(cx, |dashboard, cx| dashboard.cycle_project(step, cx)),
            Workspace::Project => {
                if let Some(view) = &self.project_view {
                    view.update(cx, |view, cx| view.cycle_tab(step, cx));
                }
            }
            Workspace::Ticket => {
                if let Some(page) = &self.ticket_page {
                    page.update(cx, |page, cx| page.cycle_tab(step, cx));
                }
            }
            Workspace::Workshop => {
                if let Some(page) = &self.workshop {
                    page.update(cx, |page, cx| page.cycle_room(step, cx));
                }
            }
            Workspace::Reports => {
                if let Some(page) = &self.reports {
                    page.update(cx, |page, cx| page.cycle_tab(step, cx));
                }
            }
            Workspace::Welcome | Workspace::Terminal => {}
        }
    }

    fn record_machine_page(&mut self) {
        if self.last_collection == WorkspaceChoice::Machine
            && matches!(self.workspace, Workspace::Project | Workspace::Ticket)
        {
            self.machine_place = (self.workspace, self.command_context.clone());
        }
    }

    pub(crate) fn select_workspace(&mut self, workspace: Workspace, cx: &mut Context<Self>) {
        let workspace = if self.first_touch == FirstTouchScreen::Welcome && workspace == Workspace::Dashboard {
            Workspace::Welcome
        } else {
            workspace
        };
        if self.first_touch != FirstTouchScreen::Finished
            && workspace != Workspace::Welcome
            && !(self.first_touch == FirstTouchScreen::Welcome && workspace == Workspace::Workshop)
        {
            return;
        }
        if !matches!(workspace, Workspace::Project | Workspace::Ticket) {
            self.record_machine_page();
        }
        self.workspace_generation = self.workspace_generation.wrapping_add(1);
        let changed = self.workspace != workspace;
        let restore_collection = (changed && self.workspace == Workspace::Terminal && workspace != Workspace::Terminal)
            .then_some(self.last_collection);
        if changed {
            if self.workspace == Workspace::Workshop
                && let Some(page) = &self.workshop
            {
                page.update(cx, |page, cx| page.hide(cx));
            }
            self.workspace = workspace;
            // Focus left on the previous page's input would send every command to the window root, past the shell's handlers.
            self.refocus_workspace = true;
            if !matches!(workspace, Workspace::Project | Workspace::Ticket)
                || matches!(
                    (workspace, &self.command_context),
                    (Workspace::Project, CommandContext::Ticket { .. })
                )
            {
                self.command_context = CommandContext::None;
            }
        }
        if workspace == Workspace::Dashboard {
            self.command_context = self
                .dashboard
                .read(cx)
                .selected_project()
                .map(CommandContext::Project)
                .unwrap_or(CommandContext::None);
        }
        if self.last_collection == WorkspaceChoice::Machine
            && matches!(workspace, Workspace::Dashboard | Workspace::Project | Workspace::Ticket)
        {
            self.machine_place = (workspace, self.command_context.clone());
        }
        let binding_workspace = workspace.binding();
        let command_context = self.command_context.clone();
        self.overlays.update(cx, |host, cx| {
            host.set_workspace(binding_workspace);
            host.set_command_context(command_context, cx);
            if let Some(choice) = restore_collection {
                host.set_selector_choice(choice, cx);
            }
            if workspace == Workspace::Chat {
                host.set_selector_choice(WorkspaceChoice::Chat, cx);
            }
        });
        let chat_session = self
            .chat
            .as_ref()
            .and_then(|chat| chat.read(cx).current_session());
        if let Some(view) = Self::last_view_for(workspace, &self.command_context, chat_session) {
            self.save_last_view(view);
        }
        cx.notify();
    }

    pub(crate) fn select_project_collection(&mut self, choice: WorkspaceChoice, cx: &mut Context<Self>) {
        if self.first_touch != FirstTouchScreen::Finished {
            return;
        }
        let kind = match choice {
            WorkspaceChoice::Machine => hades::project::ProjectMachineKind::UserRepository,
            WorkspaceChoice::Agents => hades::project::ProjectMachineKind::YachAgent,
            // These choices use their own entry points.
            WorkspaceChoice::Chat | WorkspaceChoice::Terminal | WorkspaceChoice::Reports => {
                return;
            }
            WorkspaceChoice::Workshop => {
                self.select_workshop(cx);
                return;
            }
        };
        self.record_machine_page();
        if choice != self.last_collection {
            if self.last_collection == WorkspaceChoice::Machine {
                self.machine_project_view = self.project_view.take();
                self.machine_project_events = self.project_view_events.take();
                self.machine_ticket_page = self.ticket_page.take();
                self.machine_ticket_events = self.ticket_page_events.take();
            } else {
                self.project_view = self.machine_project_view.take();
                self.project_view_events = self.machine_project_events.take();
                self.ticket_page = self.machine_ticket_page.take();
                self.ticket_page_events = self.machine_ticket_events.take();
            }
        }
        self.last_collection = choice;
        self.dashboard
            .update(cx, |dashboard, cx| dashboard.set_machine_kind(kind, cx));
        self.overlays
            .update(cx, |host, cx| host.set_selector_choice(choice, cx));
        if choice == WorkspaceChoice::Machine {
            let (workspace, mut context) = self.machine_place.clone();
            if let CommandContext::Ticket { gate_controls, .. } = &mut context {
                *gate_controls = None;
            }
            self.command_context = context;
            self.select_workspace(workspace, cx);
            if workspace == Workspace::Ticket {
                self.refresh_gate_controls(cx);
            }
        } else {
            self.select_workspace(Workspace::Dashboard, cx);
        }
    }

    /// Opens the retained conversation, or resolves a saved chat before falling back to Sonya.
    pub(crate) fn select_chat(&mut self, cx: &mut Context<Self>) {
        if self.first_touch != FirstTouchScreen::Finished || self.chat.is_none() {
            return;
        }
        let retained = self
            .chat
            .as_ref()
            .and_then(|chat| chat.read(cx).current_session());
        if let Some(chat) = &self.chat {
            chat.update(cx, |chat, cx| chat.set_workspace_open_error(None, cx));
        }
        self.select_workspace(Workspace::Chat, cx);
        if retained.is_some() {
            return;
        }
        let (Some(domains), Some(_)) = (self.runtime_services.domains.clone(), self.project_chat_inputs.as_ref())
        else {
            return;
        };
        let generation = self.workspace_generation;
        let chat_generation = self
            .chat
            .as_ref()
            .map(|chat| chat.read(cx).workspace_open_generation())
            .unwrap_or_default();
        let provider = self
            .user_state
            .as_ref()
            .and_then(|state| state.first_touch.selected_provider.clone());
        let runtime = domains.runtime.clone();
        let task = runtime.spawn(async move {
            let sessions = domains
                .store
                .query(Scope::Sessions, "", "", |requests| async move {
                    corv::dispatch_list_sessions(&requests, corv::ListSessionsInput {}).await
                })
                .await
                .map_err(|error| error.to_string())?;
            // Never reopen a chat that belongs to an archived ticket.
            let archived = domains
                .store
                .query(Scope::Sessions, "", "", |requests| async move {
                    hades::ticket::dispatch_list_archived_ticket_sessions(
                        &requests,
                        hades::ticket::ListArchivedTicketSessionsInput {},
                    )
                    .await
                })
                .await
                .map(|output| output.session_ids.clone())
                .unwrap_or_default();
            if let Some(session) = sessions
                .sessions
                .iter()
                .find(|session| !session.is_task_session && !archived.contains(&session.discuss_session_id))
            {
                return Ok(session.discuss_session_id);
            }
            let provider = provider.ok_or_else(|| crate::labels::switcher::CHAT_PROVIDER_UNAVAILABLE.to_owned())?;
            dispatch_ensure_sonya_scope_session(
                &domains.requests,
                EnsureSonyaScopeSessionInput {
                    scope: SonyaScope::Application,
                    mode: EnsureMode::Launch,
                    provider,
                    tooling: corv::SessionLaunchConfig::default(),
                },
            )
            .await
            .map(|output| output.session_id)
            .map_err(|error| error.to_string())
        });
        cx.spawn(async move |shell, cx| {
            let result = task.await.unwrap_or_else(|error| Err(error.to_string()));
            let _ = shell.update(cx, |shell, cx| {
                if shell.workspace != Workspace::Chat
                    || shell.workspace_generation != generation
                    || shell.chat.as_ref().is_none_or(|chat| {
                        let chat = chat.read(cx);
                        chat.current_session().is_some() || chat.workspace_open_generation() != chat_generation
                    })
                {
                    return;
                }
                match result {
                    Ok(id) => {
                        shell
                            .pending_host_events
                            .push(HostEvent::OpenRecentChat(id, generation, chat_generation))
                    }
                    Err(error) => {
                        if let Some(chat) = &shell.chat {
                            chat.update(cx, |chat, cx| chat.set_workspace_open_error(Some(error), cx));
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Selects the Terminal workspace, creating its page on first use.
    pub(crate) fn select_terminal(&mut self, cx: &mut Context<Self>) {
        if self.first_touch != FirstTouchScreen::Finished {
            return;
        }
        let Some(domains) = self.runtime_services.domains.clone() else {
            return;
        };
        if self.terminal.is_none() {
            let page = cx.new(|cx| TerminalPage::new(domains, cx));
            self.terminal_page_changes = Some(cx.observe(&page, |_, _, cx| cx.notify()));
            self.terminal = Some(page);
        }
        let Some(page) = self.terminal.clone() else { return };
        page.update(cx, |page, cx| page.show(cx));
        self.overlays
            .update(cx, |host, cx| host.set_selector_choice(WorkspaceChoice::Terminal, cx));
        self.select_workspace(Workspace::Terminal, cx);
    }

    /// Selects the retained Reports page, creating it on first use.
    pub(crate) fn select_reports(&mut self, cx: &mut Context<Self>) {
        if self.first_touch != FirstTouchScreen::Finished {
            return;
        }
        let Some(domains) = self.runtime_services.domains.clone() else {
            return;
        };
        if self.reports.is_none() {
            let page = cx.new(|cx| ReportsPage::new(domains, cx));
            self.reports_page_changes = Some(cx.observe(&page, |_, _, cx| cx.notify()));
            self.reports_events = Some(cx.subscribe(&page, |shell, _, event, cx| match event {
                ReportsPageEvent::OpenDashboard => shell.select_project_collection(WorkspaceChoice::Machine, cx),
            }));
            self.reports = Some(page);
        }
        self.select_workspace(Workspace::Reports, cx);
        self.overlays
            .update(cx, |host, cx| host.set_selector_choice(WorkspaceChoice::Reports, cx));
    }

    pub(crate) fn select_workshop(&mut self, cx: &mut Context<Self>) {
        let destination = self
            .workshop
            .as_ref()
            .map_or(WorkshopDestination::Team(TeamSegment::default()), |page| {
                page.read(cx).destination()
            });
        self.open_workshop(destination, cx);
    }

    pub(crate) fn open_workshop(&mut self, destination: WorkshopDestination, cx: &mut Context<Self>) {
        let visible = self
            .user_state
            .as_ref()
            .is_some_and(UserState::workshop_visible);
        let unlocked = workshop_rooms(self.user_state.as_ref());
        if self.workshop.is_none() {
            let domains = self.runtime_services.domains.clone();
            let chat_inputs = self.project_chat_inputs.clone();
            let page = cx.new(|cx| WorkshopPage::new(destination, visible, unlocked, domains, chat_inputs, cx));
            let events = cx.subscribe(&page, |shell, _, event, cx| match event {
                WorkshopPageEvent::OpenDashboard => shell.select_project_collection(WorkspaceChoice::Machine, cx),
                WorkshopPageEvent::OpenWorkshop { destination } => shell.open_workshop(*destination, cx),
                WorkshopPageEvent::CallResearcher { room } => shell.call_workshop_researcher(*room, cx),
                WorkshopPageEvent::SendSonyaMessage { text } => shell.workshop_sonya(Some(text.clone()), cx),
                WorkshopPageEvent::SendResearcherMessage { room, text } => {
                    shell.workshop_researcher(*room, Some(text.clone()), cx)
                }
                WorkshopPageEvent::Chat(event) => {
                    shell.pending_chat_events.push(event.clone());
                    cx.notify();
                }
                WorkshopPageEvent::OpenMachinesSettings => {
                    shell.pending_host_events.push(HostEvent::ExecuteCommand(
                        "yach.open-machines-settings",
                        CommandContext::None,
                    ));
                    cx.notify();
                }
            });
            self.workshop = Some(page);
            self.workshop_events = Some(events);
        } else if let Some(page) = &self.workshop {
            page.update(cx, |page, cx| page.set_state(destination, visible, unlocked, cx));
        }
        self.overlays
            .update(cx, |host, cx| host.set_selector_choice(WorkspaceChoice::Workshop, cx));
        self.select_workspace(Workspace::Workshop, cx);
    }

    fn workshop_sonya(&mut self, text: Option<String>, cx: &mut Context<Self>) {
        let (Some(domains), Some(inputs)) = (self.runtime_services.domains.clone(), self.project_chat_inputs.clone())
        else {
            self.finish_workshop_message(
                None,
                text.is_some(),
                Err(crate::labels::workshop::FLYOVER_SEND_UNAVAILABLE.to_owned()),
                cx,
            );
            return;
        };
        let sending = text.is_some();
        let provider = self
            .user_state
            .as_ref()
            .and_then(|state| state.first_touch.selected_provider.clone());
        let requests = domains.requests.clone();
        let send_domains = domains.clone();
        let roots = domains.roots.clone();
        let task = domains.runtime.spawn(async move {
            let project = hades::project::ensure_sonya_project(&roots)
                .await
                .map_err(|error| error.to_string())?;
            let provider = hades::project::project_sonya_provider(roots.data_dir(), &project.id)
                .await
                .map_err(|error| error.to_string())?
                .or(provider)
                .ok_or_else(|| crate::labels::workshop::FLYOVER_SEND_UNAVAILABLE.to_owned())?;
            let id = hades::project::dispatch_ensure_sonya_scope_session(
                &requests,
                hades::project::EnsureSonyaScopeSessionInput {
                    scope: hades::project::SonyaScope::Application,
                    mode: hades::project::EnsureMode::Launch,
                    provider,
                    tooling: corv::SessionLaunchConfig::default(),
                },
            )
            .await
            .map_err(|error| error.to_string())?
            .session_id;
            deliver_workshop_message(&send_domains, &inputs, id, text).await
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await.unwrap_or_else(|error| Err(error.to_string()));
            let _ = weak.update(cx, |shell, cx| {
                shell.finish_workshop_message(None, sending, result, cx);
            });
        })
        .detach();
    }

    /// Open the room's reserved researcher session in Chat.
    fn call_workshop_researcher(&mut self, room: WorkshopRoom, cx: &mut Context<Self>) {
        self.workshop_researcher(room, None, cx);
    }

    fn workshop_researcher(&mut self, room: WorkshopRoom, text: Option<String>, cx: &mut Context<Self>) {
        let (Some(domains), Some(inputs)) = (self.runtime_services.domains.clone(), self.project_chat_inputs.clone())
        else {
            self.finish_workshop_message(
                Some(room),
                text.is_some(),
                Err(crate::labels::workshop::FLYOVER_SEND_UNAVAILABLE.to_owned()),
                cx,
            );
            return;
        };
        let sending = text.is_some();
        if let Some(page) = &self.workshop {
            page.update(cx, |page, cx| page.set_researcher_error(None, cx));
        }
        let requests = domains.requests.clone();
        let send_domains = domains.clone();
        let task = domains.runtime.spawn(async move {
            let output = hades::workshop::dispatch_open_researcher_session(
                &requests,
                hades::workshop::OpenResearcherSessionInput { room },
            )
            .await
            .map_err(|error| error.to_string())?;
            let id = output
                .session
                .session_id
                .parse()
                .map_err(|_| crate::labels::workshop::DISPATCH.to_owned())?;
            deliver_workshop_message(&send_domains, &inputs, id, text).await
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await.unwrap_or_else(|error| Err(error.to_string()));
            let _ = weak.update(cx, |shell, cx| {
                shell.finish_workshop_message(Some(room), sending, result, cx);
            });
        })
        .detach();
    }

    fn finish_workshop_message(
        &mut self,
        room: Option<WorkshopRoom>,
        sending: bool,
        result: Result<Option<corv::DiscussSessionId>, String>,
        cx: &mut Context<Self>,
    ) {
        if sending {
            if let Some(page) = &self.workshop {
                page.update(cx, |page, cx| page.workshop_send_finished(room, result.map(|_| ()), cx));
            }
        } else {
            match result {
                Ok(Some(id)) => self.open_review_session(id, cx),
                Ok(None) => {}
                Err(error) => {
                    if let Some(page) = &self.workshop {
                        page.update(cx, |page, cx| page.set_researcher_error(Some(error), cx));
                    }
                }
            }
        }
    }

    /// Opens the retained Myself sheet over the current workspace, creating it lazily and refreshing on every opening.
    pub(crate) fn select_myself(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.first_touch != FirstTouchScreen::Finished {
            return;
        }
        let Some(domains) = self.runtime_services.domains.clone() else {
            return;
        };
        if self.myself.is_none() {
            let page = cx.new(|cx| MyselfPage::new(domains, window, cx));
            let events = cx.subscribe(&page, |shell, _, event, cx| {
                shell.pending_myself_events.push(match event {
                    MyselfEvent::Close => MyselfEvent::Close,
                    MyselfEvent::AllBills => MyselfEvent::AllBills,
                    MyselfEvent::Settings => MyselfEvent::Settings,
                    MyselfEvent::OpenReceivedStories(id) => MyselfEvent::OpenReceivedStories(id.clone()),
                });
                cx.notify();
            });
            self.myself = Some(page);
            self.myself_events = Some(events);
        }
        let Some(page) = self.myself.clone() else {
            return;
        };
        if self.overlays.read(cx).current() != Some(Overlay::Myself) {
            page.update(cx, |page, cx| {
                page.refresh(cx);
                page.refresh_sharing_notices(cx);
            });
        }
        self.overlays.update(cx, |host, _| host.set_myself(page));
        self.toggle_overlay(Overlay::Myself, window, cx);
    }

    /// Opens a Project workspace with its durable identity as command context.
    pub(crate) fn request_sonya(&mut self, request: SonyaRequest, window: &mut Window, cx: &mut Context<Self>) {
        let SonyaRequest::ShowEverything(project_id) = request;
        if !self
            .project_view
            .as_ref()
            .is_some_and(|view| view.read(cx).project_id() == &project_id)
        {
            self.open_project(project_id.clone(), window, cx);
        }
        if let Some(view) = &self.project_view
            && view.read(cx).project_id() == &project_id
        {
            view.update(cx, |view, cx| {
                view.ask_sonya(crate::labels::project_view::SHOW_EVERYTHING_REQUEST.to_owned(), cx)
            });
        }
    }

    pub(crate) fn edit_workspace_setup(&mut self, project_id: ProjectId, window: &mut Window, cx: &mut Context<Self>) {
        if self.first_touch != FirstTouchScreen::Finished {
            return;
        }
        self.dismiss_overlay(cx);
        self.open_project(project_id.clone(), window, cx);
        if let Some(view) = &self.project_view
            && view.read(cx).project_id() == &project_id
        {
            view.update(cx, |view, cx| view.edit_setup(window, cx));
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

    /// Re-reads the conversations list so chats of a just-archived ticket drop out.
    pub(crate) fn refresh_chat_sessions(&mut self, cx: &mut Context<Self>) {
        if let Some(chat) = &self.chat {
            chat.update(cx, |chat, cx| chat.refresh_sessions(cx));
        }
    }

    /// Opens the project's full page on the next frame, for callers that hold no window.
    pub(crate) fn request_project_page(&mut self, project_id: ProjectId, cx: &mut Context<Self>) {
        self.pending_dashboard_events
            .push(DashboardEvent::OpenProject(project_id));
        cx.notify();
    }

    pub(crate) fn open_project(&mut self, project_id: ProjectId, window: &mut Window, cx: &mut Context<Self>) {
        let reuse = self
            .project_view
            .as_ref()
            .is_some_and(|view| view.read(cx).project_id() == &project_id);
        // A page left for another project is kept, so coming back shows it at once instead of loading again.
        if !reuse && let (Some(view), Some(events)) = (self.project_view.take(), self.project_view_events.take()) {
            let key = view.read(cx).project_id().0.clone();
            view.update(cx, |view, cx| view.set_shown(false, cx));
            self.kept_project_views.insert(key, (view, events));
        }
        let kept = if reuse {
            None
        } else {
            self.kept_project_views.remove(&project_id.0)
        };
        let reuse = reuse || kept.is_some();
        if let Some((view, events)) = kept {
            view.update(cx, |view, cx| view.set_shown(true, cx));
            self.project_view = Some(view);
            self.project_view_events = Some(events);
        }
        if !reuse && let Some(domains) = self.runtime_services.domains.clone() {
            let inputs = self.project_chat_inputs.clone();
            let view = cx.new(|cx| ProjectView::new(project_id.clone(), domains, inputs, None, window, cx));
            let workshop_project = project_id.0.clone();
            let events = cx.subscribe(&view, move |shell, _, event, cx| {
                match event {
                    ProjectViewEvent::Chat(event) => shell.pending_chat_events.push(event.clone()),
                    ProjectViewEvent::OpenSession(id) => shell.pending_host_events.push(HostEvent::OpenSession(*id)),
                    ProjectViewEvent::Dashboard => shell.select_workspace(Workspace::Dashboard, cx),
                    ProjectViewEvent::OpenTicket(id) => shell
                        .pending_dashboard_events
                        .push(DashboardEvent::OpenTicket(id.clone())),
                    ProjectViewEvent::OpenTicketPage(id) => shell
                        .pending_dashboard_events
                        .push(DashboardEvent::OpenTicketPage(id.clone())),
                    ProjectViewEvent::ExecuteCommand(id, context) => shell
                        .pending_host_events
                        .push(HostEvent::ExecuteCommand(id, context.clone())),
                    ProjectViewEvent::ArchiveTicket(id) => shell
                        .pending_host_events
                        .push(HostEvent::ArchiveTicket(id.clone())),
                    ProjectViewEvent::ReopenTicket(id) => crate::ticket::commands::reopen(shell, id.clone(), cx),
                    ProjectViewEvent::ShowEverything(project_id) => {
                        shell.pending_host_events.push(HostEvent::ExecuteCommand(
                            crate::project::commands::SHOW_EVERYTHING_ID,
                            CommandContext::Project(project_id.clone()),
                        ))
                    }
                    ProjectViewEvent::OpenWorkshop { room, schemas } => {
                        let destination = if *schemas {
                            WorkshopDestination::Workbooks(WorkbookSegment::Ticket)
                        } else {
                            room.map_or(
                                WorkshopDestination::Team(TeamSegment::default()),
                                WorkshopDestination::Researcher,
                            )
                        };
                        shell.open_workshop(destination, cx);
                        if let Some(page) = &shell.workshop {
                            page.update(cx, |page, cx| page.select_refined_project(workshop_project.clone(), cx));
                        }
                    }
                    ProjectViewEvent::CallWorkshopResearcher { room } => shell.call_workshop_researcher(*room, cx),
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
                TicketPageEvent::Chat(event) => {
                    shell.pending_chat_events.push(event.clone());
                    cx.notify();
                }
                // A ticket page kept while another page shows (its ticket archived meanwhile) never navigates away.
                TicketPageEvent::Dashboard if shell.workspace == Workspace::Ticket => {
                    shell.select_workspace(Workspace::Dashboard, cx)
                }
                TicketPageEvent::Dashboard => {}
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
                TicketPageEvent::NavigateProject(id) => {
                    shell
                        .pending_dashboard_events
                        .push(DashboardEvent::OpenProject(id.clone()));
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
}
