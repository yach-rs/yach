use std::rc::Rc;

use corv::{DiscussSessionId, DiscussSubagentRecord};
use gpui::{
    AnyElement, App, Context, Div, Entity, IntoElement, ParentElement as _, SharedString, Window, div, prelude::*,
};
use hades::{
    tasks::TaskId,
    ticket::{ProjectId, SequenceDefinition, TicketId},
    user::WorkshopRoom,
};

use crate::application::shell::services::{attribution_loader, file_loader, reader_settings};
use crate::application::theme::section_heading;
use crate::chat::{
    builds_rail::BuildsRail,
    composer::Composer,
    page::{ChatPage, ChatPageEvent, Rail},
    page_surface::phase_scope,
    tasks_rail::TasksRail,
    tool_rail::{PanelClick, PanelNav, SubagentSide, SubagentSwitch, render_panel, render_tool_details},
    workbook_rail::{WorkbookRail, WorkbookRailEvent},
};
use crate::components::{
    file_viewer::{FileSource, HostsFileViewer, OpenAttributedTask, ViewerHost, ViewerInputs},
    project_store::ProjectStore,
    rail::{RailDetail, scroll_panel},
};
use crate::labels::{chat as labels, reviews as reviews_labels, workshop as workshop_labels};
use crate::project::flyover::{ProjectFlyover, ProjectFlyoverEvent};
use crate::settings::store::ReaderScope;
use crate::ticket::{TicketFlyover, TicketFlyoverEvent, TicketPageEvent, review::reviews_rail};
use crate::workshop::WorkshopDestination;

impl ChatPage {
    /// Opens a subagent's read-only session in the sidebar; the sidebar shows one item, so tool, project
    /// and ticket details close.
    pub(super) fn open_subagent(&mut self, session: DiscussSessionId, capture_id: &str, cx: &mut Context<Self>) {
        if let Some(controls) = self.transcript_controls.get_mut(&session) {
            controls.close_tool();
        }
        self.close_sidebar_panels();
        if let Some(entry) = self.composers.get(&session) {
            entry
                .view
                .update(cx, |composer, cx| composer.open_subagent(capture_id, cx));
        }
        cx.notify();
    }

    /// Shows the tool call that launched a subagent in place of the subagent's chat.
    fn show_subagent_tool(&mut self, session: DiscussSessionId, capture_id: &str, cx: &mut Context<Self>) {
        let record = self.composers.get(&session).and_then(|entry| {
            entry
                .view
                .read(cx)
                .subagent_records()
                .into_iter()
                .find(|record| record.capture_id == capture_id)
        });
        let identity = record
            .as_ref()
            .and_then(|record| self.transcripts.get(&session)?.tool_identity(record));
        if let Some(entry) = self.composers.get(&session) {
            entry
                .view
                .update(cx, |composer, cx| composer.navigation_away(cx));
        }
        if let Some(identity) = identity {
            self.transcript_controls
                .entry(session)
                .or_default()
                .select_tool(identity);
        }
        cx.notify();
    }

    /// Closes the tool or subagent panel.
    fn close_supplemental(&mut self, session: DiscussSessionId, cx: &mut Context<Self>) {
        if let Some(controls) = self.transcript_controls.get_mut(&session) {
            controls.close_tool();
        }
        if let Some(entry) = self.composers.get(&session) {
            entry
                .view
                .update(cx, |composer, cx| composer.navigation_away(cx));
        }
        cx.notify();
    }

    /// Clears the sidebar before a docked panel takes it: tool details, a subagent session and the
    /// other docked panel.
    fn clear_sidebar_for_panel(&mut self, cx: &mut Context<Self>) {
        if let Some(session) = self.session_id {
            if let Some(controls) = self.transcript_controls.get_mut(&session) {
                controls.close_tool();
            }
            if let Some(entry) = self.composers.get(&session) {
                entry
                    .view
                    .update(cx, |composer, cx| composer.navigation_away(cx));
            }
        }
        self.close_sidebar_panels();
    }

    /// Docks the project's details in the sidebar, closing whatever the sidebar showed.
    pub(super) fn open_project_panel(&mut self, project: ProjectId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(domains) = self.workshop_domains.clone() else {
            return;
        };
        let reuse = self
            .project_panel
            .as_ref()
            .filter(|panel| panel.read(cx).project_id() == &project)
            .cloned();
        let events = reuse.as_ref().and(self._project_panel_events.take());
        self.clear_sidebar_for_panel(cx);
        if let (Some(panel), Some(events)) = (reuse, events) {
            self.project_panel = Some(panel);
            self._project_panel_events = Some(events);
            cx.notify();
            return;
        }
        let panel = cx.new(|cx| {
            let mut panel = ProjectFlyover::new(project, domains, cx);
            panel.dock(cx);
            panel
        });
        self._project_panel_events = Some(cx.subscribe_in(&panel, window, |this, _, event, window, cx| {
            match event {
                ProjectFlyoverEvent::DismissRequested => this.close_sidebar_panels(),
                // A ticket opens in the same sidebar, as the chip beside the project's does.
                ProjectFlyoverEvent::OpenTicket(ticket) => this.open_ticket_panel(ticket.id.clone(), window, cx),
                ProjectFlyoverEvent::OpenProject(id) => cx.emit(ChatPageEvent::OpenProject(id.clone())),
                ProjectFlyoverEvent::NewTicket(id) => cx.emit(ChatPageEvent::NewTicket(id.clone())),
            }
            cx.notify();
        }));
        self.project_panel = Some(panel);
        cx.notify();
    }

    /// Docks the ticket in the sidebar, closing whatever the sidebar showed.
    pub(super) fn open_ticket_panel(&mut self, ticket: TicketId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(domains) = self.workshop_domains.clone() else {
            return;
        };
        let reuse = self
            .ticket_panel
            .as_ref()
            .filter(|panel| panel.read(cx).ticket_id() == &ticket)
            .cloned();
        let events = reuse.as_ref().and(self._ticket_panel_events.take());
        self.clear_sidebar_for_panel(cx);
        if let (Some(panel), Some(events)) = (reuse, events) {
            self.ticket_panel = Some(panel);
            self._ticket_panel_events = Some(events);
            cx.notify();
            return;
        }
        let bridge = self.bridge.clone();
        let reading = self.surface.reading_receiver.clone();
        let panel = cx.new(|cx| {
            let mut panel = TicketFlyover::new(ticket, domains, bridge, reading, window, cx);
            panel.dock(cx);
            panel
        });
        self._ticket_panel_events = Some(cx.subscribe_in(&panel, window, |this, _, event, window, cx| {
            match event {
                TicketFlyoverEvent::DismissRequested => this.close_sidebar_panels(),
                TicketFlyoverEvent::Page(TicketPageEvent::Chat(event)) => cx.emit(event.clone()),
                TicketFlyoverEvent::Page(TicketPageEvent::Dashboard) => cx.emit(ChatPageEvent::OpenDashboard),
                TicketFlyoverEvent::Page(TicketPageEvent::ExecuteCommand(id, context)) => {
                    cx.emit(ChatPageEvent::ExecuteCommand(id, context.clone()))
                }
                TicketFlyoverEvent::Page(TicketPageEvent::OpenSession(id)) => {
                    this.open_existing_session(*id, window, cx)
                }
                TicketFlyoverEvent::Page(TicketPageEvent::OpenProject(id)) => {
                    this.open_project_panel(id.clone(), window, cx)
                }
                TicketFlyoverEvent::Page(TicketPageEvent::NavigateProject(id)) => {
                    cx.emit(ChatPageEvent::OpenProject(id.clone()))
                }
                TicketFlyoverEvent::Page(TicketPageEvent::OpenFile(source)) => this.open_file(source.clone(), cx),
            }
            cx.notify();
        }));
        self.ticket_panel = Some(panel);
        cx.notify();
    }

    /// Escape: closes the file viewer, then full screen, then the supplemental sidebar; reports whether it did.
    pub(super) fn close_sidebar(&mut self, cx: &mut Context<Self>) -> bool {
        if self.viewer.close() {
            cx.notify();
            return true;
        }
        if self.panel_full {
            self.panel_full = false;
            cx.notify();
            return true;
        }
        if !self.sidebar_shown {
            return false;
        }
        self.clear_sidebar_for_panel(cx);
        if let Some(session) = self.session_id {
            self.plugin_rail.close(session);
        }
        self.sidebar_shown = false;
        cx.notify();
        true
    }

    /// Opens a link in the conversation's phase workspace, or its project folder for project conversations.
    pub(super) fn open_linked_file(&mut self, id: DiscussSessionId, path: String, cx: &mut Context<Self>) {
        if let Some(link) = self.session_links.get(&id) {
            let ticket = &link.view().ticket;
            if let Some(entry) = link.here().and_then(|index| ticket.entries.get(index)) {
                self.open_file(FileSource::phase(ticket.id.clone(), entry.stage_number, &path), cx);
            }
            return;
        }
        let root = self.project_links.get(&id).and_then(|(project, _)| {
            ProjectStore::global(cx)?
                .read(cx)
                .project(&project.0)?
                .local_binding
                .as_ref()?
                .root
                .clone()
        });
        if let Some(root) = root {
            self.open_file(FileSource::linked(root, &path), cx);
        }
    }

    /// Opens a file in the viewer, reusing the open viewer.
    fn open_file(&mut self, source: FileSource, cx: &mut Context<Self>) {
        let reading = self.surface.assistant_reading.clone();
        let Some(domains) = self.workshop_domains.clone() else {
            return;
        };
        let session = self.session_id.filter(|session| match &source {
            FileSource::Phase { ticket, .. } => self
                .session_links
                .get(session)
                .is_some_and(|link| &link.view().ticket.id == ticket),
            _ => false,
        });
        let open_task = session.map(|session| {
            let weak = cx.weak_entity();
            Rc::new(move |stage, task, cx: &mut App| {
                let _ = weak.update(cx, |page, cx| {
                    page.viewer.close();
                    page.open_linked_task(session, stage, task, cx);
                });
            }) as OpenAttributedTask
        });
        let attribution = open_task
            .as_ref()
            .map(|_| attribution_loader(domains.clone()));
        let inputs = ViewerInputs {
            load: file_loader(domains.clone()),
            attribution,
            open_task,
            settings: reader_settings(&domains, ReaderScope::SidebarViewer),
        };
        ViewerHost::open(self, source, reading, inputs, cx);
    }

    /// Lays the file viewer over the right of `root`, resizable from its left edge; the width is remembered.
    pub(super) fn with_file_viewer(&self, root: Div, window: &Window, cx: &mut Context<Self>) -> Div {
        ViewerHost::overlay(self, root, window, cx)
    }

    /// The header's full-screen toggle every sidebar panel carries, with whether the panels fill the chat now.
    fn full_toggle(&self, cx: &mut Context<Self>) -> Option<(bool, PanelClick)> {
        let toggle: PanelClick = Box::new(cx.listener(|page, _, _, cx| {
            page.panel_full = !page.panel_full;
            cx.notify();
        }));
        Some((self.panel_full, toggle))
    }

    pub(super) fn close_sidebar_panels(&mut self) {
        if let Some(id) = self.session_id {
            self.surface.builds.remove(&id);
            self.surface.tasks.remove(&id);
            self.surface.workbooks.remove(&id);
            self.surface.reviews.remove(&id);
            self.surface.tasks_stage.remove(&id);
            self.surface.reviews_stage.remove(&id);
        }
        self.project_panel = None;
        self._project_panel_events = None;
        self.ticket_panel = None;
        self._ticket_panel_events = None;
    }

    pub(super) fn toggle_rail(&mut self, rail: Rail, cx: &mut Context<Self>) {
        let Some(session) = self.session_id else { return };
        let Some(link) = self.session_links.get(&session) else {
            return;
        };
        let detail = self.held_stage_ticket(link);
        let view = detail
            .as_ref()
            .map_or_else(|| link.view(), |detail| &detail.view);
        let ticket = view.ticket.id.clone();
        let project = view.ticket.project_id.0.clone();
        if let Rail::Builds = rail {
            if Self::builds_available(view) {
                if self.surface.builds.remove(&session).is_none()
                    && let Some(domains) = self.workshop_domains.clone()
                {
                    self.clear_sidebar_for_panel(cx);
                    let rail = cx.new(|cx| BuildsRail::new(ticket, project, domains, cx));
                    self.surface.builds.insert(session, rail);
                }
                cx.notify();
            }
            return;
        }
        let Some(entry) = link
            .here_in(view)
            .and_then(|index| view.ticket.entries.get(index))
        else {
            return;
        };
        let SequenceDefinition::Stage { stage } = &entry.definition else {
            return;
        };
        let number = entry.stage_number;
        match rail {
            Rail::Workbooks => {
                if self.surface.workbooks.remove(&session).is_none()
                    && let Some(domains) = self.workshop_domains.clone()
                {
                    let workbook = stage.workbook.as_deref().cloned();
                    let globals = stage.global_workbooks.clone();
                    self.clear_sidebar_for_panel(cx);
                    let rail = cx.new(|cx| WorkbookRail::new(ticket, project, number, workbook, globals, domains, cx));
                    cx.subscribe(&rail, |page, _, event, cx| match event {
                        WorkbookRailEvent::OpenPhases => cx.emit(ChatPageEvent::OpenWorkshop(
                            WorkshopDestination::Researcher(WorkshopRoom::Stages),
                        )),
                        WorkbookRailEvent::OpenFile(source) => page.open_file(source.clone(), cx),
                    })
                    .detach();
                    self.surface.workbooks.insert(session, rail);
                }
            }
            Rail::Tasks => {
                let own = self
                    .surface
                    .tasks_stage
                    .get(&session)
                    .is_some_and(|(_, other)| other.is_none());
                if own {
                    self.surface.tasks.remove(&session);
                    self.surface.tasks_stage.remove(&session);
                } else {
                    let name = stage.name.clone().unwrap_or_default();
                    self.show_tasks(session, ticket, project, (number, name), false, cx);
                }
            }
            Rail::Reviews => {
                let own = self
                    .surface
                    .reviews_stage
                    .get(&session)
                    .is_some_and(|(_, other)| other.is_none());
                if own {
                    self.surface.reviews.remove(&session);
                    self.surface.reviews_stage.remove(&session);
                } else {
                    self.show_reviews(session, ticket, number, None, cx);
                }
            }
            Rail::Builds => return,
        }
        cx.notify();
    }

    /// Shows one phase's tasks in the sidebar, closing whatever it showed. `phase` is its stage number and name;
    /// `foreign` marks a phase other than the conversation's own, which the panel header names.
    pub(super) fn show_tasks(
        &mut self,
        session: DiscussSessionId,
        ticket: TicketId,
        project: String,
        (stage, name): (u32, String),
        foreign: bool,
        cx: &mut Context<Self>,
    ) {
        self.clear_sidebar_for_panel(cx);
        let Some(domains) = self.workshop_domains.clone() else {
            return;
        };
        let label = foreign.then(|| name.clone());
        let weak = cx.weak_entity();
        let open_file = Rc::new(move |source, cx: &mut App| {
            let _ = weak.update(cx, |page, cx| page.open_file(source, cx));
        });
        let rail = cx.new(|cx| TasksRail::new(ticket, project, (stage, name), domains, open_file, cx));
        self.surface.tasks.insert(session, rail);
        self.surface.tasks_stage.insert(session, (stage, label));
        cx.notify();
    }

    /// Shows one phase's reviews in the sidebar, closing whatever it showed; `foreign` names a phase other than
    /// the conversation's own.
    pub(super) fn show_reviews(
        &mut self,
        session: DiscussSessionId,
        ticket: TicketId,
        stage: u32,
        foreign: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.clear_sidebar_for_panel(cx);
        let Some(domains) = self.workshop_domains.clone() else {
            return;
        };
        let weak = cx.weak_entity();
        let task_host = weak.clone();
        let bridge = self.bridge.clone();
        let file_ticket = ticket.clone();
        let rail = cx.new(|cx| {
            reviews_rail(ticket, stage, domains, bridge, cx)
                .with_open_location(move |path, cx| {
                    let source = FileSource::phase(file_ticket.clone(), stage, &path);
                    let _ = weak.update(cx, |page, cx| page.open_file(source, cx));
                })
                .with_open_task(move |stage, task, cx| {
                    let _ = task_host.update(cx, |page, cx| page.open_linked_task(session, stage, task, cx));
                })
        });
        self.surface.reviews.insert(session, rail);
        self.surface.reviews_stage.insert(session, (stage, foreign));
        cx.notify();
    }

    /// Opens a task in the stage linked to the originating conversation.
    fn open_linked_task(&mut self, session: DiscussSessionId, stage: u32, task: TaskId, cx: &mut Context<Self>) {
        let Some(link) = self.session_links.get(&session) else {
            return;
        };
        let view = link.view();
        let Some(entry) = view
            .ticket
            .entries
            .iter()
            .find(|entry| entry.stage_number == stage)
        else {
            return;
        };
        let SequenceDefinition::Stage { stage: definition } = &entry.definition else {
            return;
        };
        let foreign = link
            .here()
            .and_then(|index| view.ticket.entries.get(index))
            .is_none_or(|entry| entry.stage_number != stage);
        let ticket = view.ticket.id.clone();
        let project = view.ticket.project_id.0.clone();
        let name = definition.name.clone().unwrap_or_default();
        self.show_tasks(session, ticket, project, (stage, name), foreign, cx);
        if let Some(rail) = self.surface.tasks.get(&session) {
            rail.update(cx, |rail, cx| rail.open_task(task, cx));
        }
    }

    /// Compose the session’s supplemental panels without creating retained views.
    pub(super) fn render_supplemental_sidebar(
        &self,
        id: DiscussSessionId,
        composer_view: Option<&Entity<Composer>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        // Supplemental content (tool details, a subagent inspector, the save-response form, project details)
        // shares one sidebar.
        let mut sidebar: Vec<AnyElement> = Vec::new();
        if let Some(service) = self.bridge.plugins() {
            let projection = service.session(id);
            let spaces: Vec<_> = projection
                .spaces
                .iter()
                .filter(|space| self.plugin_rail.is_open(id, &space.plugin_id))
                .collect();
            if !spaces.is_empty() {
                let mut stack = div().flex().flex_col();
                let mut states = self.plugin_rail.spaces.borrow_mut();
                let state = states.entry(id).or_default();
                for space in spaces {
                    let actions = self.plugin_rail.actions.clone();
                    stack = stack.child(crate::chat::plugin_space::render_space(
                        space,
                        state,
                        move |plugin, action| {
                            let _ = actions.send((id, plugin.to_owned(), action.to_owned()));
                        },
                        cx,
                    ));
                    if self
                        .plugin_rail
                        .errors
                        .get(&id)
                        .is_some_and(|errors| errors.contains(&space.plugin_id))
                    {
                        use gpui_kit::component::ActiveTheme as _;
                        stack = stack.child(
                            div()
                                .text_color(cx.theme().danger)
                                .child(crate::labels::plugin_chat::INVOKE_FAILED),
                        );
                    }
                }
                sidebar.push(stack.into_any_element());
            }
        }
        if let Some(rail) = self.surface.builds.get(&id) {
            let weak = cx.weak_entity();
            let close: PanelClick = Box::new(move |_, _, cx| {
                let _ = weak.update(cx, |page, cx| {
                    page.surface.builds.remove(&id);
                    cx.notify();
                });
            });
            sidebar.push(render_panel(
                labels::BUILDS,
                PanelNav {
                    back: detail_back(rail, cx),
                    full: self.full_toggle(cx),
                    body_owns_scroll: true,
                    ..PanelNav::default()
                },
                None,
                None,
                close,
                rail.clone().into_any_element(),
                window,
                cx,
            ));
        }
        if let Some(rail) = self.surface.tasks.get(&id) {
            let weak = cx.weak_entity();
            let close: PanelClick = Box::new(move |_, _, cx| {
                let _ = weak.update(cx, |page, cx| {
                    page.surface.tasks.remove(&id);
                    page.surface.tasks_stage.remove(&id);
                    cx.notify();
                });
            });
            sidebar.push(render_panel(
                crate::labels::tasks::RAIL_TITLE,
                PanelNav {
                    back: detail_back(rail, cx),
                    full: self.full_toggle(cx),
                    scope: phase_scope(self.surface.tasks_stage.get(&id), cx),
                    ..PanelNav::default()
                },
                None,
                None,
                close,
                rail.clone().into_any_element(),
                window,
                cx,
            ));
        }
        if let Some(rail) = self.surface.workbooks.get(&id) {
            let weak = cx.weak_entity();
            let close: PanelClick = Box::new(move |_, _, cx| {
                let _ = weak.update(cx, |page, cx| {
                    page.surface.workbooks.remove(&id);
                    cx.notify();
                });
            });
            sidebar.push(render_panel(
                workshop_labels::WORKBOOK_RAIL_TITLE,
                PanelNav {
                    back: None,
                    full: self.full_toggle(cx),
                    ..PanelNav::default()
                },
                None,
                None,
                close,
                rail.clone().into_any_element(),
                window,
                cx,
            ));
        }
        if let Some(rail) = self.surface.reviews.get(&id) {
            let weak = cx.weak_entity();
            let close: PanelClick = Box::new(move |_, _, cx| {
                let _ = weak.update(cx, |page, cx| {
                    page.surface.reviews.remove(&id);
                    page.surface.reviews_stage.remove(&id);
                    cx.notify();
                });
            });
            sidebar.push(render_panel(
                reviews_labels::RAIL_TITLE,
                PanelNav {
                    back: detail_back(rail, cx),
                    full: self.full_toggle(cx),
                    scope: phase_scope(self.surface.reviews_stage.get(&id), cx),
                    ..PanelNav::default()
                },
                None,
                None,
                close,
                rail.clone().into_any_element(),
                window,
                cx,
            ));
        }
        let records = composer_view
            .map(|composer| composer.read(cx).subagent_records())
            .unwrap_or_default();
        let selected_tool = self.transcripts.get(&id).and_then(|transcript| {
            let identity = self.transcript_controls.get(&id)?.visible_selected_tool(
                transcript.items(),
                &self.surface.assistant_reading,
                &records,
            )?;
            transcript
                .tool_call(identity)
                .map(|tool| (tool, identity.clone()))
        });
        // A subagent is one panel: its launching tool call and its own chat, switched by Tool | Chat.
        let page = cx.weak_entity();
        let close: PanelClick = {
            let page = page.clone();
            Box::new(move |_, _, cx| {
                let _ = page.update(cx, |page, cx| page.close_supplemental(id, cx));
            })
        };
        let inspector = composer_view.and_then(|composer| composer.read(cx).inspector_view());
        if let Some((view, capture)) = inspector {
            let transcript = self.transcripts.get(&id);
            let record = records.iter().find(|record| record.capture_id == capture);
            let launcher = record
                .and_then(|record| transcript?.tool_identity(record))
                .and_then(|identity| transcript?.tool_call(&identity));
            let switch = record.filter(|_| launcher.is_some()).map(|record| {
                let page = page.clone();
                SubagentSwitch {
                    agent_name: record.agent_name.clone(),
                    description: subagent_description(record),
                    model: composer_view.and_then(|composer| composer.read(cx).subagent_model(&record.capture_id)),
                    current: SubagentSide::Chat,
                    on_switch: Box::new(move |_, _, cx| {
                        let _ = page.update(cx, |page, cx| page.show_subagent_tool(id, &capture, cx));
                    }),
                }
            });
            sidebar.push(render_panel(
                labels::TOOL_DETAILS,
                PanelNav {
                    back: None,
                    full: self.full_toggle(cx),
                    scope: None,
                    body_owns_scroll: false,
                    identity: None,
                },
                launcher,
                switch,
                close,
                view.into_any_element(),
                window,
                cx,
            ));
        } else if let Some((tool, identity)) = selected_tool {
            let launched = records
                .iter()
                .find(|record| record.child_session_id.is_some() && tool.launched(record));
            let switch = launched.map(|record| {
                let page = page.clone();
                let capture = record.capture_id.clone();
                SubagentSwitch {
                    agent_name: record.agent_name.clone(),
                    description: subagent_description(record),
                    model: composer_view.and_then(|composer| composer.read(cx).subagent_model(&record.capture_id)),
                    current: SubagentSide::Tool,
                    on_switch: Box::new(move |_, _, cx| {
                        let _ = page.update(cx, |page, cx| page.open_subagent(id, &capture, cx));
                    }),
                }
            });
            sidebar.push(render_panel(
                labels::TOOL_DETAILS,
                PanelNav {
                    back: None,
                    full: self.full_toggle(cx),
                    scope: None,
                    body_owns_scroll: false,
                    identity: None,
                },
                Some(tool),
                switch,
                close,
                render_tool_details(tool, &identity, cx),
                window,
                cx,
            ));
        }
        if let Some((_, form)) = &self.response_form {
            sidebar.push(scroll_panel(
                "chat-response-scroll",
                form.clone().into_any_element(),
                window,
                cx,
            ));
        }
        if self.embedded_session.is_none() {
            if let Some(panel) = &self.project_panel {
                // The project panel wears the shared rail header: its tile and name, full screen and close.
                let (project_id, name) = {
                    let panel = panel.read(cx);
                    (panel.project_id().clone(), panel.title())
                };
                let avatar = ProjectStore::global(cx)
                    .and_then(|store| store.read(cx).identity(&project_id.0))
                    .map(|identity| identity.read(cx).avatar(18.0, cx));
                let identity = div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .min_w_0()
                    .children(avatar)
                    .child(div().min_w_0().truncate().child(section_heading(name)))
                    .into_any_element();
                let page = cx.weak_entity();
                let close: PanelClick = Box::new(move |_, _, cx| {
                    let _ = page.update(cx, |page, cx| {
                        page.close_sidebar_panels();
                        cx.notify();
                    });
                });
                sidebar.push(render_panel(
                    labels::PROJECT_FLYOVER,
                    PanelNav {
                        back: None,
                        full: self.full_toggle(cx),
                        scope: None,
                        identity: Some(identity),
                        body_owns_scroll: false,
                    },
                    None,
                    None,
                    close,
                    panel.clone().into_any_element(),
                    window,
                    cx,
                ));
            }
            if let Some(panel) = &self.ticket_panel {
                // The ticket panel wears the same shared header: the ticket's title, full screen and close.
                let title = panel
                    .read(cx)
                    .ticket(cx)
                    .map(|ticket| ticket.title)
                    .unwrap_or_default();
                let identity = div()
                    .min_w_0()
                    .truncate()
                    .child(section_heading(title))
                    .into_any_element();
                let page = cx.weak_entity();
                let close: PanelClick = Box::new(move |_, _, cx| {
                    let _ = page.update(cx, |page, cx| {
                        page.close_sidebar_panels();
                        cx.notify();
                    });
                });
                sidebar.push(render_panel(
                    labels::TICKET_FLYOVER,
                    PanelNav {
                        back: None,
                        full: self.full_toggle(cx),
                        scope: None,
                        identity: Some(identity),
                        body_owns_scroll: false,
                    },
                    None,
                    None,
                    close,
                    panel.clone().into_any_element(),
                    window,
                    cx,
                ));
            }
        }
        sidebar
    }
}

impl HostsFileViewer for ChatPage {
    fn viewer_host(&mut self) -> &mut ViewerHost {
        &mut self.viewer
    }

    fn viewer_host_ref(&self) -> &ViewerHost {
        &self.viewer
    }

    fn saved_viewer_width(&self) -> f32 {
        self.surface.assistant_reading.file_viewer_width
    }

    fn save_viewer_width(&mut self, width: f32, cx: &mut Context<Self>) {
        self.surface
            .reading_view
            .update(cx, |view, cx| view.set_file_viewer_width(width, cx));
    }
}

/// The back arrow for a rail showing one of its items: the item's title, and a click that returns the rail to its list.
fn detail_back<R: RailDetail + 'static>(rail: &Entity<R>, cx: &App) -> Option<(SharedString, PanelClick)> {
    let title = rail.read(cx).detail_title()?;
    let rail = rail.downgrade();
    let back: PanelClick = Box::new(move |_, _, cx| {
        let _ = rail.update(cx, |rail, cx| rail.back(cx));
    });
    Some((title, back))
}

/// What the subagent was asked to do, as the provider reported it.
fn subagent_description(record: &DiscussSubagentRecord) -> Option<String> {
    record
        .description
        .clone()
        .or_else(|| record.fallback_capability.clone())
}
