use std::{collections::HashMap, rc::Rc, sync::Arc};

use corv::DiscussSessionId;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    Anchor, App, AppContext as _, Context, Div, ElementId, Entity, EventEmitter, FocusHandle, InteractiveElement as _,
    IntoElement, KeyBinding, KeyDownEvent, NoAction, ParentElement as _, PathPromptOptions, Render,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, IconName, Sizable as _, button::ButtonVariants as _, popover::Popover,
    tooltip::Tooltip,
};

use super::build_box::{BuildBox, BuildBoxEvent};
use super::ticket_rows::TicketRow;
use crate::components::frame::cycled;
use crate::components::marks::{MarkState, ticket_mark_state};
use crate::components::masthead::Masthead;
use crate::labels::project_view as project_labels;
use crate::labels::reports as reports_labels;
use crate::project::commands::open_project_archive_dialog;
use crate::reports::{Report, ReportsPage};
use crate::settings::store::{read_workshop_order, save_workshop_order};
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
const REPORT_MENU_KEYS: &str = "YachDashboardReportsMenu";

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
}

pub(crate) struct Dashboard {
    pub(crate) domains: Option<DomainServices>,
    pub(crate) tickets: Option<Vec<TicketRow>>,
    pub(crate) projects: Option<ProjectLoadResult>,
    /// The project collection shown.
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
    reports: Option<Entity<ReportsPage>>,
    report_selection: Option<usize>,
    reports_focus: FocusHandle,
    page_focus: FocusHandle,
    showing_report: bool,
    shown: bool,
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
    /// Lets the focused Reports menu handle these keys before dashboard navigation does.
    pub(crate) fn bind_report_menu_keys(cx: &mut App) {
        cx.bind_keys(
            ["up", "down", "enter", "escape"].map(|key| KeyBinding::new(key, NoAction, Some(REPORT_MENU_KEYS))),
        );
    }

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
            reports: None,
            report_selection: None,
            reports_focus: cx.focus_handle(),
            page_focus: cx.focus_handle(),
            showing_report: false,
            shown: false,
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

    pub(crate) fn selected_project(&self) -> Option<ProjectId> {
        self.selected_project.clone()
    }

    pub(crate) fn set_shown(&mut self, shown: bool, cx: &mut Context<Self>) {
        self.shown = shown;
        self.sync_report_visibility(cx);
    }

    fn sync_report_visibility(&self, cx: &mut Context<Self>) {
        if let Some(page) = &self.reports {
            page.update(cx, |page, cx| page.set_visible(self.shown && self.showing_report, cx));
        }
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
                let selected = !self.showing_report && self.selected_project.as_ref() == Some(&id);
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
        let mut row = div().w_full().h_full().flex().items_center().gap_2().child(
            div()
                .id("dashboard-project-tabs")
                .min_w_0()
                .h_full()
                .overflow_x_scroll()
                .child(projects_row),
        );
        if let Some(error) = &self.add_failed {
            row = row.child(error.clone());
        }
        let mut actions = div().flex_none().flex().items_center().gap_2().child(
            Button::new("selector-open-project")
                .outline()
                .small()
                .label(labels::OPEN_PROJECT)
                .disabled(self.selected_project.is_none())
                .on_click(cx.listener(|view, _, _, cx| {
                    if let Some(id) = view.selected_project() {
                        cx.emit(DashboardEvent::OpenProject(id));
                    }
                })),
        );
        if self.domains.is_some() {
            actions = actions
                .child(self.reports_menu(cx))
                .child(self.more_menu(cx));
        }
        row.child(div().flex_1()).child(actions)
    }

    fn more_menu(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let dashboard = cx.weak_entity();
        Popover::new("dashboard-more")
            .anchor(Anchor::TopRight)
            .trigger(
                Button::new("dashboard-more-trigger")
                    .outline()
                    .small()
                    .icon(IconName::Ellipsis)
                    .accessibility_label(labels::MORE_PROJECT_ACTIONS)
                    .tooltip(labels::MORE_PROJECT_ACTIONS),
            )
            .overlay_closable(true)
            .content(move |_, _, cx| {
                let menu = cx.weak_entity();
                let dashboard = dashboard.clone();
                div().min_w(px(160.0)).child(
                    crate::components::layout::menu_item(
                        "dashboard-archived-projects",
                        project_labels::ARCHIVED_PROJECTS,
                    )
                    .on_click(move |_, window, cx| {
                        let _ = menu.update(cx, |state, cx| state.dismiss(window, cx));
                        let _ = dashboard.update(cx, |view, cx| view.open_archived_projects(window, cx));
                    }),
                )
            })
    }

    fn open_archived_projects(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(domains) = self.domains.clone() else {
            return;
        };
        let page = cx.weak_entity();
        open_project_archive_dialog(
            None,
            domains,
            Some(Rc::new(move |project, _, cx| {
                let _ = page.update(cx, |_, cx| cx.emit(DashboardEvent::OpenProject(project)));
            })),
            window,
            cx,
        );
    }

    fn reports_menu(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let dashboard = cx.weak_entity();
        let content = dashboard.clone();
        let selected = self.report_selection;
        let focus = self.reports_focus.clone();
        Popover::new("dashboard-reports")
            .anchor(Anchor::TopRight)
            .open(selected.is_some())
            .track_focus(&focus)
            .on_open_change(move |open, window, cx| {
                let _ = dashboard.update(cx, |view, cx| {
                    if *open {
                        view.open_reports_menu(window, cx);
                    } else {
                        view.close_reports_menu(cx);
                    }
                });
            })
            .trigger(
                Button::new("dashboard-reports-trigger")
                    .outline()
                    .small()
                    .label(reports_labels::MENU)
                    .icon(IconName::ChevronDown),
            )
            .overlay_closable(true)
            .content(move |_, _, cx| {
                let menu = cx.weak_entity();
                let keys = content.clone();
                let selection = cx.theme().selection;
                div()
                    .id("dashboard-report-list")
                    .track_focus(&focus)
                    .key_context(REPORT_MENU_KEYS)
                    .flex()
                    .flex_col()
                    .gap_1()
                    .min_w(px(160.0))
                    .capture_key_down(move |event: &KeyDownEvent, window, cx| {
                        if event.keystroke.modifiers.modified() {
                            return;
                        }
                        match event.keystroke.key.as_str() {
                            "up" | "down" => {
                                let _ = keys.update(cx, |view, cx| {
                                    view.report_selection = view.report_selection.map(|index| {
                                        if event.keystroke.key == "up" {
                                            index.saturating_sub(1)
                                        } else {
                                            (index + 1).min(Report::ALL.len() - 1)
                                        }
                                    });
                                    cx.notify();
                                });
                            }
                            "enter" | "escape" => {
                                let report = if event.keystroke.key == "enter" {
                                    keys.read_with(cx, |view, _| view.report_selection.map(|index| Report::ALL[index]))
                                        .ok()
                                        .flatten()
                                } else {
                                    None
                                };
                                let _ = menu.update(cx, |state, cx| state.dismiss(window, cx));
                                let _ = keys.update(cx, |view, cx| {
                                    if let Some(report) = report {
                                        view.show_report(report, window, cx);
                                    } else if window.focused(cx).is_none() || view.reports_focus.is_focused(window) {
                                        view.page_focus.focus(window, cx);
                                    }
                                });
                            }
                            _ => return,
                        }
                        window.prevent_default();
                        cx.stop_propagation();
                    })
                    .children(Report::ALL.into_iter().enumerate().map(|(index, report)| {
                        let menu = cx.weak_entity();
                        let dashboard = content.clone();
                        div()
                            .id(("dashboard-report", index))
                            .px_3()
                            .py_2()
                            .rounded(px(2.0))
                            .cursor_pointer()
                            .when(selected == Some(index), |row| row.bg(selection))
                            .hover(move |row| row.bg(selection))
                            .child(report.label())
                            .on_click(move |_, window, cx| {
                                let _ = menu.update(cx, |state, cx| state.dismiss(window, cx));
                                let _ = dashboard.update(cx, |view, cx| view.show_report(report, window, cx));
                            })
                    }))
            })
    }

    pub(crate) fn open_reports_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.domains.is_none() {
            return;
        }
        if self.report_selection.is_some() {
            self.reports_focus.focus(window, cx);
            return;
        }
        self.report_selection = Some(0);
        cx.on_next_frame(window, |view, window, cx| {
            if view.report_selection.is_some() {
                view.reports_focus.focus(window, cx);
            }
        });
        cx.notify();
    }

    fn close_reports_menu(&mut self, cx: &mut Context<Self>) {
        self.report_selection = None;
        cx.notify();
    }

    pub(crate) fn show_report(&mut self, report: Report, window: &mut Window, cx: &mut Context<Self>) {
        self.report_selection = None;
        if let Some(page) = &self.reports {
            page.update(cx, |page, cx| page.select(report, cx));
        } else if let Some(domains) = self.domains.clone() {
            self.reports = Some(cx.new(|cx| ReportsPage::new(domains, report, cx)));
        }
        self.showing_report = self.reports.is_some();
        self.sync_report_visibility(cx);
        if self.showing_report {
            // The popover may have restored focus to a control in the outgoing project body.
            self.page_focus.focus(window, cx);
        }
        cx.notify();
    }

    /// The shown collection's projects in the user's dragged order; projects never placed keep the list order after them.
    fn shown_projects(&self) -> Vec<&Project> {
        let Some(Ok(projects)) = &self.projects else {
            return Vec::new();
        };
        let mut shown: Vec<_> = projects
            .iter()
            .filter(|project| !project.archived && project.machine_kind == ProjectMachineKind::UserRepository)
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
        self.showing_report = false;
        self.sync_report_visibility(cx);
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
        let current = if self.showing_report {
            None
        } else {
            self.selected_project.as_ref()
        };
        let Some(next) = cycled(&ids, current, step) else {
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
            .find(|project| {
                project.id == id.0 && !project.archived && project.machine_kind == ProjectMachineKind::UserRepository
            })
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
        let selector = self.selector_row(cx);
        let page = div()
            .size_full()
            .track_focus(&self.page_focus)
            .flex()
            .flex_col()
            .child(page_header(selector, cx).mb(px(28.0)));
        if self.showing_report
            && let Some(report) = &self.reports
        {
            return page.child(div().flex_1().min_h_0().child(report.clone()));
        }
        self.sync_build_box(window, cx);
        self.sync_controls(window, cx);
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
            .child(div().w_full().min_w_0().child(self.masthead.clone()))
            .child(self.ticket_groups_slot(cx))
            .child(self.recently_landed_slot(cx));
        page.child(content).child(self.build_box_slot())
    }
}
