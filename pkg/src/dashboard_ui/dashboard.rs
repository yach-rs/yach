use std::{collections::HashMap, sync::Arc};

use corv::DiscussSessionId;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, AppContext as _, Context, Div, ElementId, Entity, EventEmitter, FocusHandle, InteractiveElement as _,
    IntoElement, ParentElement as _, PathPromptOptions, Render, StatefulInteractiveElement as _, Styled as _,
    Subscription, Task, Window, div, px,
};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, tooltip::Tooltip};

use super::build_box::{BuildBox, BuildBoxEvent};
use super::masthead::Masthead;
use super::ticket_rows::TicketRow;
use crate::application_ui::{
    components::Button, labels::dashboard as labels, shell::services::DomainServices, ticket_heading,
};
use crate::gate::{DecisionKind, GateEvaluation};
use crate::project::{
    CreateProjectInput, ListProjectsInput, Project, ProjectExecutionRecord, ProjectMachineKind,
    dispatch_create_project, dispatch_list_projects,
};
use crate::ticket::ProjectId;
use crate::ticket::{
    CurrentFactKind, EntryStatus, FinishedStage, GateReadView, ListTicketViewsInput, TicketId, TicketReadView,
    TicketState, dispatch_list_ticket_views,
};
use crate::ticket_ui::just_do_it::SeededCompletion;

pub(super) type ProjectLoadResult = Result<Vec<Project>, ()>;

/// Dashboard-local state and label key for solid marks.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum MarkState {
    Upcoming,
    Running,
    Waiting,
    ApprovalDue,
    DecisionDue,
    Failed,
    Landed,
    CancelledNeverStarted,
    Warning,
    Unavailable,
}

/// The five states represented in the status bar legend, in cell order.
pub(crate) const MARK_LEGEND_ORDER: [MarkState; 5] = [
    MarkState::Upcoming,
    MarkState::Running,
    MarkState::DecisionDue,
    MarkState::ApprovalDue,
    MarkState::Landed,
];

impl MarkState {
    /// Build a solid mark using the active Kit theme.
    pub(crate) fn mark(self, cx: &App) -> Div {
        let theme = cx.theme();
        div().bg(match self {
            Self::Upcoming => theme.magenta,
            Self::Running => theme.cyan,
            Self::Waiting | Self::CancelledNeverStarted | Self::Unavailable => theme.muted_foreground,
            Self::ApprovalDue => theme.primary,
            Self::DecisionDue => theme.yellow,
            Self::Failed => theme.danger,
            Self::Landed => theme.colors.success,
            Self::Warning => theme.colors.warning,
        })
    }

    /// Sort extra states alongside the nearest legend category without losing their own label keys.
    pub(crate) fn order_key(self) -> u8 {
        match self {
            Self::Upcoming => 0,
            Self::Running
            | Self::Waiting
            | Self::Failed
            | Self::CancelledNeverStarted
            | Self::Warning
            | Self::Unavailable => 1,
            Self::DecisionDue => 2,
            Self::ApprovalDue => 3,
            Self::Landed => 4,
        }
    }
}

/// Classify a gate independently of its flow, including recorded overrides and declines.
pub(super) fn gate_mark_state(gate: Option<&GateReadView>) -> MarkState {
    if gate
        .and_then(|gate| gate.history.last())
        .is_some_and(|decision| matches!(decision.kind, DecisionKind::Override | DecisionKind::Decline))
    {
        return MarkState::Landed;
    }
    match gate.and_then(|gate| gate.state) {
        Some(GateEvaluation::WaitingForWork) => MarkState::Waiting,
        Some(GateEvaluation::WaitingForApproval) => MarkState::ApprovalDue,
        Some(GateEvaluation::Blocked) => MarkState::DecisionDue,
        Some(GateEvaluation::Open) => MarkState::Landed,
        None => MarkState::Upcoming,
    }
}

/// Classify one entry, using the gate once its running flow has completed.
pub(crate) fn entry_mark_state(status: &EntryStatus, gate: Option<&GateReadView>) -> MarkState {
    match status {
        EntryStatus::Upcoming => MarkState::Upcoming,
        EntryStatus::Running if gate.is_some_and(|gate| gate.flow_failed) => MarkState::Failed,
        EntryStatus::Running
            if gate.is_some_and(|gate| {
                matches!(
                    gate.state,
                    Some(GateEvaluation::WaitingForApproval | GateEvaluation::Blocked)
                )
            }) =>
        {
            gate_mark_state(gate)
        }
        EntryStatus::Running if gate.is_some_and(|gate| gate.flow_completed) => match gate_mark_state(gate) {
            MarkState::Upcoming => MarkState::Waiting,
            state => state,
        },
        EntryStatus::Running => MarkState::Running,
        EntryStatus::Finished {
            outcome: FinishedStage::Completed,
        } if gate.is_some_and(|gate| gate.flow_failed) => MarkState::Failed,
        EntryStatus::Finished {
            outcome: FinishedStage::Completed | FinishedStage::OverrideSettled,
        } => MarkState::Landed,
        EntryStatus::Finished {
            outcome: FinishedStage::Declined | FinishedStage::Failed,
        }
        | EntryStatus::LaunchFailed => MarkState::Failed,
        EntryStatus::NeverStartedDeclined | EntryStatus::NeverStartedCancelled => MarkState::CancelledNeverStarted,
    }
}

/// Classify a ticket from its current fact and matching current-stage evidence.
pub(super) fn ticket_mark_state(view: &TicketReadView) -> MarkState {
    let current = view
        .ticket
        .entries
        .iter()
        .position(|entry| entry.stage_number == view.ticket.current_stage);
    let stage = current.map(|index| {
        entry_mark_state(
            &view.ticket.entries[index].status,
            view.gates.get(index).and_then(Option::as_ref),
        )
    });
    match view.current_fact.kind {
        CurrentFactKind::Failure => MarkState::Failed,
        CurrentFactKind::Closed => stage.unwrap_or(MarkState::Landed),
        CurrentFactKind::DecisionDue => stage.unwrap_or(MarkState::DecisionDue),
        CurrentFactKind::ActiveWork => MarkState::Running,
        CurrentFactKind::Waiting => match stage {
            Some(state @ (MarkState::Upcoming | MarkState::CancelledNeverStarted)) => state,
            _ => MarkState::Waiting,
        },
    }
}

pub(super) const DIAMOND_OUTLINE: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 9 9"><path d="M4.5 0.7 8.3 4.5 4.5 8.3 0.7 4.5Z" fill="none" stroke="currentColor"/></svg>"#;
pub(super) const DIAMOND_FILLED: &[u8] =
    br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 9 9"><path d="M4.5 0 9 4.5 4.5 9 0 4.5Z"/></svg>"#;

#[derive(Clone)]
pub(crate) enum DashboardEvent {
    OpenTicket(TicketId),
    OpenTicketPage(TicketId),
    /// Open the current stage's session in Chat.
    OpenSession(DiscussSessionId),
    OpenProject(ProjectId),
    OpenCommandPalette,
    OpenWorkshop,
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
    pub(super) domains: Option<DomainServices>,
    pub(super) tickets: Option<Vec<TicketRow>>,
    pub(super) projects: Option<ProjectLoadResult>,
    /// The project collection shown.
    machine_kind: ProjectMachineKind,
    failed: bool,
    generation: u64,
    pub(super) order: Vec<TicketId>,
    pub(super) order_generation: u64,
    pub(super) order_loading: bool,
    pub(super) order_dirty: bool,
    pub(super) order_writing: bool,
    pub(super) order_ready: bool,
    pub(super) order_read_failed: bool,
    pub(super) order_write_failed: Option<ProjectId>,
    pub(super) focus: HashMap<TicketId, FocusHandle>,
    pub(super) row_errors: HashMap<TicketId, &'static str>,
    pub(super) selected_project: Option<ProjectId>,
    masthead: Entity<Masthead>,
    build_box: Option<Entity<BuildBox>>,
    _build_box_events: Option<Subscription>,
    build_box_project: Option<(ProjectId, String)>,
    reset_build_box: bool,
    pub(super) landing_records: Option<(ProjectId, Result<Vec<ProjectExecutionRecord>, ()>)>,
    pub(super) landing_loading: bool,
    pub(super) landing_dirty: bool,
    pub(super) landing_generation: u64,
    adding: bool,
    add_failed: Option<String>,
    _watch: Option<Task<()>>,
}

impl EventEmitter<DashboardEvent> for Dashboard {}

impl Dashboard {
    pub(crate) fn with_domains(domains: Option<DomainServices>, cx: &mut Context<Self>) -> Self {
        let watch = domains.as_ref().map(|domains| {
            let mut updates = domains.generation();
            cx.spawn(async move |weak, cx| {
                while updates.changed().await.is_ok() {
                    if weak
                        .update(cx, |view: &mut Self, cx| view.refresh(cx))
                        .is_err()
                    {
                        break;
                    }
                }
            })
        });
        let masthead = cx.new(|_| Masthead::new(domains.clone()));
        let mut dashboard = Self {
            domains,
            tickets: None,
            projects: None,
            machine_kind: ProjectMachineKind::UserRepository,
            failed: false,
            generation: 0,
            order: Vec::new(),
            order_generation: 0,
            order_loading: false,
            order_dirty: false,
            order_writing: false,
            order_ready: false,
            order_read_failed: false,
            order_write_failed: None,
            focus: HashMap::new(),
            row_errors: HashMap::new(),
            selected_project: None,
            masthead,
            build_box: None,
            _build_box_events: None,
            build_box_project: None,
            reset_build_box: false,
            landing_records: None,
            landing_loading: false,
            landing_dirty: false,
            landing_generation: 0,
            adding: false,
            add_failed: None,
            _watch: watch,
        };
        dashboard.refresh(cx);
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
                self.refresh_landings(cx);
                self.refresh_order(cx);
            }
            self.sync_selection(cx);
            cx.notify();
        }
    }

    fn shows(&self, kind: ProjectMachineKind) -> bool {
        self.machine_kind == kind
    }

    pub(crate) fn selected_project(&self) -> Option<ProjectId> {
        self.selected_project.clone()
    }

    fn masthead_slot(&self) -> Div {
        div().child(self.masthead.clone())
    }

    fn build_box_slot(&self) -> Div {
        div().children(self.build_box.clone())
    }

    fn selector_row(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut projects_row = div().flex().items_center().gap_2();
        if let Some(Ok(projects)) = &self.projects {
            for project in projects
                .iter()
                .filter(|project| self.shows(project.machine_kind))
            {
                let id = ProjectId(project.id.clone());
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
                let button = Button::new(ElementId::NamedChild(
                    Arc::new(project.id.clone().into()),
                    "selector-project".into(),
                ))
                .outline()
                .h(px(32.0))
                .rounded(px(2.0))
                .border_color(if selected {
                    cx.theme().primary
                } else {
                    cx.theme().border
                })
                .when(selected, |button| button.bg(cx.theme().popover))
                .toggled(selected)
                .accessibility_label(project.name.clone())
                .child(ticket_heading(project.name.clone()))
                .child(dots)
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.selected_project.as_ref() != Some(&id) {
                        this.selected_project = Some(id.clone());
                        this.reset_build_box = true;
                        cx.emit(DashboardEvent::ProjectSelected(Some(id.clone())));
                        this.sync_masthead(cx);
                        this.refresh_landings(cx);
                        this.refresh_order(cx);
                    }
                    cx.notify();
                }));
                projects_row = projects_row.child(button);
            }
        }
        if self.machine_kind == ProjectMachineKind::UserRepository {
            projects_row = projects_row.child(
                Button::new("selector-add-project")
                    .label(labels::SELECTOR_ADD_PROJECT)
                    .outline()
                    .h(px(32.0))
                    .disabled(self.adding)
                    .on_click(cx.listener(|this, _, _, cx| this.add_project(cx))),
            );
        }
        let selected = self.selected_project.clone();
        let mut row = div()
            .flex()
            .items_center()
            .gap_2()
            .child(projects_row)
            .child(div().flex_1())
            .child(
                Button::new("selector-open-project")
                    .label(if self.machine_kind == ProjectMachineKind::YachAgent {
                        labels::OPEN_AGENT
                    } else {
                        labels::OPEN_PROJECT
                    })
                    .outline()
                    .h(px(32.0))
                    .disabled(selected.is_none())
                    .on_click(cx.listener(move |_, _, _, cx| {
                        if let Some(id) = &selected {
                            cx.emit(DashboardEvent::OpenProject(id.clone()));
                        }
                    })),
            )
            .child(
                Button::new("selector-workshop")
                    .label(labels::WORKSHOP)
                    .outline()
                    .h(px(32.0))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(DashboardEvent::OpenWorkshop))),
            )
            .child(
                Button::new("delivery-command-palette")
                    .debug_selector(|| "delivery-command-palette".to_owned())
                    .label(labels::COMMANDS_SHORTCUT)
                    .outline()
                    .h(px(32.0))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(DashboardEvent::OpenCommandPalette))),
            );
        if let Some(error) = &self.add_failed {
            row = row.child(error.clone());
        }
        row
    }

    fn sync_selection(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.projects, Some(Ok(_))) {
            return;
        }
        let next = self
            .projects
            .as_ref()
            .and_then(|result| result.as_ref().ok())
            .and_then(|projects| {
                let selected = projects
                    .iter()
                    .filter(|project| self.shows(project.machine_kind));
                selected
                    .clone()
                    .find(|project| {
                        self.selected_project
                            .as_ref()
                            .is_some_and(|id| id.0 == project.id)
                    })
                    .or_else(|| selected.into_iter().next())
                    .map(|project| ProjectId(project.id.clone()))
            });
        if self.selected_project != next {
            self.selected_project = next.clone();
            self.reset_build_box = true;
            cx.emit(DashboardEvent::ProjectSelected(next));
            self.refresh_landings(cx);
            self.refresh_order(cx);
        }
        self.sync_masthead(cx);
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
                this.refresh(cx);
            });
        })
        .detach();
    }

    pub(super) fn refresh(&mut self, cx: &mut Context<Self>) {
        self.masthead
            .update(cx, |masthead, cx| masthead.refresh(cx));
        self.refresh_landings(cx);
        self.refresh_order(cx);
        let Some(domains) = &self.domains else {
            self.failed = true;
            return;
        };
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        let requests = domains.requests.clone();
        // Keep showing the last loaded rows while this refresh runs; only the first load shows Loading.
        let project_requests = requests.clone();
        let project_task = domains.runtime.spawn(async move {
            let projects = dispatch_list_projects(&project_requests, ListProjectsInput {})
                .await
                .map_err(|_| ())?
                .projects;
            Ok::<_, ()>(projects)
        });
        cx.spawn(async move |weak, cx| {
            let result = project_task.await;
            let _ = weak.update(cx, |view, cx| {
                if view.generation == generation {
                    view.projects = Some(result.unwrap_or(Err(())));
                    view.sync_selection(cx);
                    cx.notify();
                }
            });
        })
        .detach();
        let task = domains.runtime.spawn(async move {
            let tickets = dispatch_list_ticket_views(&requests, ListTicketViewsInput { project_id: None })
                .await
                .map_err(|_| ())?
                .tickets;
            Ok::<_, ()>(
                tickets
                    .into_iter()
                    .map(|view| TicketRow { view })
                    .collect::<Vec<_>>(),
            )
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                if view.generation != generation {
                    return;
                }
                match result {
                    Ok(Ok(tickets)) => {
                        view.focus
                            .retain(|id, _| tickets.iter().any(|ticket| &ticket.view.ticket.id == id));
                        view.row_errors
                            .retain(|id, _| tickets.iter().any(|ticket| &ticket.view.ticket.id == id));
                        for ticket in &tickets {
                            view.focus
                                .entry(ticket.view.ticket.id.clone())
                                .or_insert_with(|| cx.focus_handle());
                        }
                        view.tickets = Some(tickets);
                        view.refresh_order(cx);
                        view.failed = false;
                    }
                    _ => view.failed = true,
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for Dashboard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_build_box(window, cx);
        let content = div()
            .id("delivery-dashboard-content")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .child(self.selector_row(cx))
            .when(self.projects.as_ref().is_some_and(Result::is_err), |content| {
                content.child(labels::PROJECTS_FAILED)
            })
            .when(self.failed, |content| {
                content.child(crate::application_ui::labels::tickets_ui::LOAD_FAILED)
            })
            .child(self.masthead_slot())
            .child(self.ticket_groups_slot(cx))
            .child(self.recently_landed_slot(cx));
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(content)
            .when(self.machine_kind == ProjectMachineKind::UserRepository, |page| {
                page.child(self.build_box_slot())
            })
    }
}
