use std::{collections::HashMap, sync::Arc};

use corv::DiscussSessionId;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AppContext as _, Context, Div, ElementId, Entity, EventEmitter, InteractiveElement as _, IntoElement,
    ParentElement as _, PathPromptOptions, Render, StatefulInteractiveElement as _, Styled as _, Subscription, Window,
    div, px,
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, IconName, button::ButtonVariants as _, tooltip::Tooltip,
};

use super::build_box::{BuildBox, BuildBoxEvent};
use super::ticket_rows::TicketRow;
use crate::components::frame::cycled;
use crate::components::marks::{MarkState, ticket_mark_state};
use crate::components::masthead::Masthead;
use crate::settings::store::{read_workshop_order, save_workshop_order};
use crate::ticket::just_do_it::SeededCompletion;
use crate::ticket::{ContinueIn, WorkLocation};
use hades::project::{CreateProjectInput, Project, ProjectMachineKind, dispatch_create_project};
use hades::ticket::ProjectId;
use hades::ticket::{TicketId, TicketState};
use {
    crate::application::shell::services::DomainServices, crate::components::Button,
    crate::components::layout::page_header, crate::components::project_store::ProjectStore,
    crate::labels::dashboard as labels,
};

pub(crate) type ProjectLoadResult = Result<Vec<Project>, ()>;

/// The machine-local ordered list that holds the dashboard's project tab order; a stable identity, not text.
const PROJECT_ORDER_KEY: &str = "dashboard-projects";

/// A project tab being dragged to a new place.
struct ProjectDrag {
    id: String,
    name: String,
}

impl Render for ProjectDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().child(self.name.clone())
    }
}

#[derive(Clone)]
pub(crate) enum DashboardEvent {
    OpenTicket(TicketId),
    OpenTicketPage(TicketId),
    /// Open the current stage's session in Chat.
    OpenSession(DiscussSessionId),
    ReopenTicket(TicketId),
    ArchiveTicket(TicketId),
    CancelTicket(TicketId),
    OpenProject(ProjectId),
    OpenCommandPalette,
    ProjectSelected(Option<ProjectId>),
    BuildOpenTicket {
        ticket: TicketId,
        launch_failed: bool,
    },
    ProviderSaveFailed,
    ChooseProvider {
        project: ProjectId,
        title: String,
        instruction: String,
        creation_key: String,
        completion: SeededCompletion,
    },
}

pub(crate) struct Dashboard {
    pub(crate) domains: Option<DomainServices>,
    pub(crate) tickets: Option<Vec<TicketRow>>,
    pub(crate) projects: Option<ProjectLoadResult>,
    /// The project collection shown.
    machine_kind: ProjectMachineKind,
    pub(super) landing_axis_width: f32,
    failed: bool,
    pub(crate) order: Vec<TicketId>,
    pub(crate) order_read_failed: bool,
    pub(crate) row_errors: HashMap<TicketId, &'static str>,
    /// Each row's Continue in control, for rows whose current phase has a work location.
    pub(crate) controls: HashMap<TicketId, Entity<ContinueIn>>,
    pub(crate) selected_project: Option<ProjectId>,
    /// Project IDs in the order the user dragged the tabs into.
    project_order: Vec<String>,
    /// The ticket row the keyboard selection is on.
    pub(super) selected_ticket: Option<TicketId>,
    masthead: Entity<Masthead>,
    build_box: Option<Entity<BuildBox>>,
    _build_box_events: Option<Subscription>,
    build_box_project: Option<(ProjectId, String)>,
    reset_build_box: bool,
    adding: bool,
    add_failed: Option<String>,
    _project_store: Option<Subscription>,
    _tickets_unit: Option<Subscription>,
    /// Follows the selected project's unit of the store: its masthead figures and ticket order.
    _project_unit: Option<Subscription>,
    unit_project: Option<ProjectId>,
}

impl EventEmitter<DashboardEvent> for Dashboard {}

impl Dashboard {
    pub(crate) fn with_domains(domains: Option<DomainServices>, cx: &mut Context<Self>) -> Self {
        let store = ProjectStore::global(cx);
        let masthead = cx.new(|_| Masthead::new(domains.clone()));
        let projects = store
            .as_ref()
            .and_then(|store| store.read(cx).projects().cloned());
        // The shared store owns the project list; the dashboard follows each new read.
        // Tickets come from the store too: any ticket change is taken from it without a read.
        let tickets_unit = ProjectStore::watch_tickets(cx, |view: &mut Self, cx| {
            view.sync_tickets(cx);
            cx.notify();
        });
        let project_store = store.map(|store| {
            cx.observe(&store, |view: &mut Self, store, cx| {
                view.projects = store.read(cx).projects().cloned();
                view.sync_selection(cx);
                cx.notify();
            })
        });
        let mut dashboard = Self {
            domains,
            tickets: None,
            projects,
            machine_kind: ProjectMachineKind::UserRepository,
            landing_axis_width: 0.0,
            failed: false,
            order: Vec::new(),
            order_read_failed: false,
            row_errors: HashMap::new(),
            controls: HashMap::new(),
            selected_project: None,
            project_order: Vec::new(),
            selected_ticket: None,
            masthead,
            build_box: None,
            _build_box_events: None,
            build_box_project: None,
            reset_build_box: false,
            adding: false,
            add_failed: None,
            _project_store: project_store,
            _tickets_unit: tickets_unit,
            _project_unit: None,
            unit_project: None,
        };
        dashboard.refresh(cx);
        dashboard.load_project_order(cx);
        dashboard
    }

    /// Selects the local project collection shown by both dashboard surfaces.
    pub(crate) fn set_machine_kind(&mut self, kind: ProjectMachineKind, cx: &mut Context<Self>) {
        if self.machine_kind != kind {
            self.machine_kind = kind;
            self.reset_build_box = true;
            if !matches!(self.projects, Some(Ok(_))) {
                self.selected_project = None;
                cx.emit(DashboardEvent::ProjectSelected(None));
                self.sync_masthead(cx);
                self.refresh_order(cx);
            }
            self.sync_selection(cx);
            cx.notify();
        }
    }

    fn shows(&self, kind: ProjectMachineKind) -> bool {
        self.machine_kind == kind
    }

    pub(super) fn is_agent_dashboard(&self) -> bool {
        self.shows(ProjectMachineKind::YachAgent)
    }

    pub(crate) fn selected_project(&self) -> Option<ProjectId> {
        self.selected_project.clone()
    }

    /// The selected project's masthead, with Open project at its right edge.
    fn masthead_slot(&self, cx: &mut Context<Self>) -> Div {
        let selected = self.selected_project.clone();
        div()
            .w_full()
            .flex()
            .items_start()
            .gap(px(24.0))
            .child(div().flex_1().min_w_0().child(self.masthead.clone()))
            .child(
                Button::new("selector-open-project")
                    .mt(px(8.0))
                    .label(if self.machine_kind == ProjectMachineKind::YachAgent {
                        labels::OPEN_AGENT
                    } else {
                        labels::OPEN_PROJECT
                    })
                    .outline()
                    .disabled(selected.is_none())
                    .on_click(cx.listener(move |_, _, _, cx| {
                        if let Some(id) = &selected {
                            cx.emit(DashboardEvent::OpenProject(id.clone()));
                        }
                    })),
            )
    }

    fn build_box_slot(&self) -> Div {
        div().children(self.build_box.clone())
    }

    fn selector_row(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let mut projects_row = div()
            .h_full()
            .flex()
            .items_stretch()
            .border_l_1()
            .border_color(cx.theme().border);
        {
            for project in self.shown_projects() {
                let id = ProjectId(project.id.clone());
                let drop_target = project.id.clone();
                let drag = ProjectDrag {
                    id: project.id.clone(),
                    name: project.name.clone(),
                };
                let selected = self.selected_project.as_ref() == Some(&id);
                let mut dots = div().flex().items_center().gap(px(5.0));
                if let Some(tickets) = &self.tickets {
                    for row in tickets.iter().filter(|row| {
                        row.view.ticket.project_id == id
                            && matches!(
                                row.view.ticket.state,
                                TicketState::Active | TicketState::Cancelling { .. }
                            )
                    }) {
                        let state = ticket_mark_state(&row.view);
                        let state_label = match state {
                            MarkState::Upcoming => labels::STATE_UPCOMING,
                            MarkState::Running => labels::STATE_CURRENT,
                            MarkState::Waiting => labels::STATE_WAITING,
                            MarkState::Unavailable => labels::STATE_UNAVAILABLE,
                            MarkState::Warning => labels::STATE_WARNING,
                            MarkState::ApprovalDue => labels::STATE_APPROVAL,
                            MarkState::DecisionDue => labels::STATE_DECISION,
                            MarkState::Failed => labels::STATE_FAILED,
                            MarkState::Landed => labels::STATE_COMPLETED,
                            MarkState::CancelledNeverStarted => labels::STATE_CANCELLED,
                        };
                        let stage = row
                            .view
                            .ticket
                            .entries
                            .iter()
                            .find(|entry| entry.stage_number == row.view.ticket.current_stage)
                            .map(|entry| entry.definition.step_name(entry.stage_number))
                            .unwrap_or_default();
                        let name =
                            labels::mark_accessible_name(&project.name, &row.view.ticket.title, &stage, state_label);
                        let tip = name.clone();
                        dots = dots.child(
                            state
                                .mark(cx)
                                .id(ElementId::NamedChild(
                                    Arc::new(row.view.ticket.id.0.clone().into()),
                                    "selector-dot".into(),
                                ))
                                .focusable()
                                .tab_stop(true)
                                .aria_label(name)
                                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                                .size(px(8.0))
                                .rounded_full(),
                        );
                    }
                }
                // Chat-style project tab: full bar height, ruled, tonal fill when selected.
                let tab =
                    div()
                        .id(ElementId::NamedChild(
                            Arc::new(project.id.clone().into()),
                            "selector-project".into(),
                        ))
                        .h_full()
                        .px_4()
                        .flex()
                        .items_center()
                        .gap_2()
                        .border_r_1()
                        .border_color(cx.theme().border)
                        .when(selected, |tab| tab.bg(cx.theme().secondary))
                        .when(!selected, |tab| {
                            let hover = cx.theme().secondary.opacity(0.5);
                            tab.cursor_pointer().hover(move |style| style.bg(hover))
                        })
                        .aria_label(project.name.clone())
                        .child(project.name.clone())
                        .child(dots)
                        .on_drag(drag, |drag, _, _, cx| {
                            cx.new(|_| ProjectDrag {
                                id: drag.id.clone(),
                                name: drag.name.clone(),
                            })
                        })
                        .on_drop(cx.listener(move |this, drag: &ProjectDrag, _, cx| {
                            this.move_project(&drag.id, &drop_target, cx)
                        }))
                        .on_click(cx.listener(move |this, _, _, cx| this.choose_project(id.clone(), cx)));
                projects_row = projects_row.child(tab);
            }
        }
        if self.machine_kind == ProjectMachineKind::UserRepository {
            // A browser-style + tab adds a project.
            projects_row = projects_row.child(
                div().h_full().px_2().flex().items_center().child(
                    Button::new("selector-add-project")
                        .ghost()
                        .icon(IconName::Plus)
                        .tooltip(labels::SELECTOR_ADD_PROJECT)
                        .disabled(self.adding)
                        .on_click(cx.listener(|this, _, _, cx| this.add_project(cx))),
                ),
            );
        }
        let mut row = div()
            .w_full()
            .h_full()
            .flex()
            .items_center()
            .gap_2()
            .child(projects_row);
        if let Some(error) = &self.add_failed {
            row = row.child(error.clone());
        }
        row
    }

    /// The shown collection's projects in the user's dragged order; projects never placed keep the list order after them.
    fn shown_projects(&self) -> Vec<&Project> {
        let Some(Ok(projects)) = &self.projects else {
            return Vec::new();
        };
        let mut shown: Vec<_> = projects
            .iter()
            .filter(|project| self.shows(project.machine_kind))
            .collect();
        shown.sort_by_key(|project| {
            self.project_order
                .iter()
                .position(|id| *id == project.id)
                .unwrap_or(usize::MAX)
        });
        shown
    }

    /// Drops the dragged project tab before `target` and saves the order on this machine.
    fn move_project(&mut self, source: &str, target: &str, cx: &mut Context<Self>) {
        if source == target {
            return;
        }
        let mut ids: Vec<String> = self
            .shown_projects()
            .iter()
            .map(|project| project.id.clone())
            .collect();
        let Some(from) = ids.iter().position(|id| id == source) else {
            return;
        };
        let moved = ids.remove(from);
        let Some(to) = ids.iter().position(|id| id == target) else {
            return;
        };
        ids.insert(to, moved);
        let others: Vec<String> = self
            .project_order
            .iter()
            .filter(|id| !ids.contains(id))
            .cloned()
            .collect();
        ids.extend(others);
        self.project_order = ids.clone();
        if let Some(domains) = &self.domains {
            let requests = domains.requests.clone();
            domains.runtime.spawn(async move {
                if let Err(error) = save_workshop_order(&requests, PROJECT_ORDER_KEY, ids).await {
                    tracing::warn!(%error, "dashboard project order not saved");
                }
            });
        }
        cx.notify();
    }

    /// Reads the saved project tab order once.
    fn load_project_order(&mut self, cx: &mut Context<Self>) {
        let Some(domains) = &self.domains else {
            return;
        };
        let requests = domains.requests.clone();
        let task = domains
            .runtime
            .spawn(async move { read_workshop_order(&requests).await });
        cx.spawn(async move |weak, cx| {
            if let Ok(Ok(mut settings)) = task.await {
                let order = settings.tabs.remove(PROJECT_ORDER_KEY).unwrap_or_default();
                let _ = weak.update(cx, |this, cx| {
                    this.project_order = order;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn sync_selection(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.projects, Some(Ok(_))) {
            return;
        }
        let shown = self.shown_projects();
        let next = shown
            .iter()
            .find(|project| {
                self.selected_project
                    .as_ref()
                    .is_some_and(|id| id.0 == project.id)
            })
            .or_else(|| shown.first())
            .map(|project| ProjectId(project.id.clone()));
        if self.selected_project != next {
            self.selected_project = next.clone();
            self.reset_build_box = true;
            cx.emit(DashboardEvent::ProjectSelected(next));
            self.refresh_order(cx);
        }
        self.sync_masthead(cx);
    }

    fn choose_project(&mut self, id: ProjectId, cx: &mut Context<Self>) {
        if self.selected_project.as_ref() != Some(&id) {
            self.selected_project = Some(id.clone());
            self.reset_build_box = true;
            cx.emit(DashboardEvent::ProjectSelected(Some(id)));
            self.sync_masthead(cx);
            self.refresh_order(cx);
        }
        cx.notify();
    }

    /// Moves the selection `step` project tabs along, wrapping at either end (Ctrl+Tab, Ctrl+Shift+Tab).
    pub(crate) fn cycle_project(&mut self, step: isize, cx: &mut Context<Self>) {
        let ids = self
            .shown_projects()
            .iter()
            .map(|project| ProjectId(project.id.clone()))
            .collect::<Vec<_>>();
        let Some(next) = cycled(&ids, self.selected_project.as_ref(), step) else {
            return;
        };
        self.choose_project(next, cx);
    }

    fn selected_project_record(&self) -> Option<Project> {
        let id = self.selected_project.as_ref()?;
        self.projects
            .as_ref()?
            .as_ref()
            .ok()?
            .iter()
            .find(|project| project.id == id.0 && self.shows(project.machine_kind))
            .cloned()
    }

    fn sync_masthead(&mut self, cx: &mut Context<Self>) {
        if self.unit_project != self.selected_project {
            self.unit_project = self.selected_project.clone();
            self._project_unit = self
                .selected_project
                .clone()
                .zip(ProjectStore::global(cx))
                .map(|(id, store)| {
                    let unit = store.update(cx, |store, cx| store.project_unit(&id.0, cx));
                    cx.observe(&unit, |view: &mut Self, _, cx| {
                        view.masthead
                            .update(cx, |masthead, cx| masthead.store_changed(cx));
                        view.refresh_order(cx);
                        cx.notify();
                    })
                });
        }
        let project = self.selected_project_record();
        self.masthead
            .update(cx, |masthead, cx| masthead.set_project(project, cx));
    }

    fn sync_build_box(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.build_box.is_none() {
            let build_box = cx.new(|cx| BuildBox::new(self.domains.clone(), window, cx));
            self._build_box_events = Some(cx.subscribe(&build_box, |_, _, event: &BuildBoxEvent, cx| {
                let event = match event {
                    BuildBoxEvent::OpenTicket { ticket, launch_failed } => DashboardEvent::BuildOpenTicket {
                        ticket: ticket.clone(),
                        launch_failed: *launch_failed,
                    },
                    BuildBoxEvent::ProviderSaveFailed => DashboardEvent::ProviderSaveFailed,
                    BuildBoxEvent::ChooseProvider {
                        project,
                        title,
                        instruction,
                        creation_key,
                        completion,
                    } => DashboardEvent::ChooseProvider {
                        project: project.clone(),
                        title: title.clone(),
                        instruction: instruction.clone(),
                        creation_key: creation_key.clone(),
                        completion: completion.clone(),
                    },
                };
                cx.emit(event);
            }));
            self.build_box = Some(build_box);
        }
        let project = self
            .selected_project_record()
            .map(|project| (ProjectId(project.id), project.name))
            .or_else(|| {
                self.build_box_project
                    .clone()
                    .filter(|(id, _)| self.selected_project.as_ref() == Some(id))
            });
        if self.reset_build_box || self.build_box_project != project {
            if let Some(build_box) = &self.build_box {
                build_box.update(cx, |build_box, cx| {
                    if self.reset_build_box {
                        build_box.set_project(None, window, cx);
                    }
                    build_box.set_project(project.clone(), window, cx);
                });
            }
            self.build_box_project = project;
            self.reset_build_box = false;
        }
    }

    /// Asks for a project folder, adds it as a project, then reloads the list.
    fn add_project(&mut self, cx: &mut Context<Self>) {
        let Some(domains) = self.domains.clone() else {
            return;
        };
        self.adding = true;
        self.add_failed = None;
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(labels::ADD_PROJECT_PROMPT.into()),
        });
        cx.spawn(async move |weak, cx| {
            let path = match receiver.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                _ => None,
            };
            let failure = match path.and_then(|path| path.to_str().map(str::to_owned)) {
                None => None,
                Some(root_path) => {
                    let requests = domains.requests.clone();
                    let created = domains
                        .runtime
                        .spawn(
                            async move { dispatch_create_project(&requests, CreateProjectInput { root_path }).await },
                        )
                        .await;
                    match created {
                        Ok(Ok(_)) => None,
                        Ok(Err(error)) => Some(error.to_string()),
                        Err(_) => Some(labels::ADD_PROJECT_FAILED.to_owned()),
                    }
                }
            };
            let _ = weak.update(cx, |this, cx| {
                this.adding = false;
                this.add_failed = failure;
                if let Some(store) = ProjectStore::global(cx) {
                    store.update(cx, |store, cx| store.refresh(cx));
                }
                this.refresh(cx);
            });
        })
        .detach();
    }

    /// Shows what the store holds: the masthead figures, the ticket order and the tickets.
    pub(crate) fn refresh(&mut self, cx: &mut Context<Self>) {
        self.masthead
            .update(cx, |masthead, cx| masthead.refresh(cx));
        self.sync_tickets(cx);
    }

    /// Takes the tickets from the store, which already holds them.
    fn sync_tickets(&mut self, cx: &mut Context<Self>) {
        let Some(domains) = &self.domains else {
            self.failed = true;
            return;
        };
        match domains.store.tickets() {
            Some(Ok(tickets)) => {
                let rows = tickets
                    .into_iter()
                    .map(|ticket| TicketRow {
                        location: ticket.detail.as_deref().and_then(|detail| {
                            WorkLocation::from_detail(ticket.view.ticket.project_id.0.clone(), detail)
                        }),
                        view: ticket.view,
                    })
                    .collect();
                self.apply_tickets(rows, cx);
            }
            Some(Err(())) => self.failed = true,
            None => self.refresh_order(cx),
        }
    }

    fn apply_tickets(&mut self, tickets: Vec<TicketRow>, cx: &mut Context<Self>) {
        self.row_errors
            .retain(|id, _| tickets.iter().any(|ticket| &ticket.view.ticket.id == id));
        self.controls
            .retain(|id, _| tickets.iter().any(|ticket| &ticket.view.ticket.id == id));
        self.tickets = Some(tickets);
        self.refresh_order(cx);
        self.failed = false;
    }
}

impl Render for Dashboard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_build_box(window, cx);
        self.sync_controls(window, cx);
        let compact_empty = !self.failed && self.compact_empty_agent_groups();
        let content = div()
            .id("delivery-dashboard-content")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .when(self.projects.as_ref().is_some_and(Result::is_err), |content| {
                content.child(labels::PROJECTS_FAILED)
            })
            .when(self.failed, |content| {
                content.child(crate::labels::tickets_ui::LOAD_FAILED)
            })
            .child(self.masthead_slot(cx))
            .child(self.ticket_groups_slot(compact_empty, cx))
            .child(self.recently_landed_slot(compact_empty, cx));
        let selector = self.selector_row(cx);
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(page_header(selector, cx).mb(px(28.0)))
            .child(content)
            .when(self.machine_kind == ProjectMachineKind::UserRepository, |page| {
                page.child(self.build_box_slot())
            })
    }
}
