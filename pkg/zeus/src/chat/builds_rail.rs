//! The chat's Builds rail: the project's builds, each with its own Run, then this ticket's runs newest first.
//! A run opens as its own view with a status line and its logs.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, div, px,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _, button::ButtonVariants as _, spinner::Spinner,
};
use hades::ticket::{BuildRun, BuildRunState, ListBuildRunsInput, ReadBuildRunInput, RunBuildAsUserInput, TicketId};
use hades::workshop::{ListProjectBuildsInput, ProjectBuild, dispatch_list_project_builds};
use hermes::{BuildLogs, BuildRunFeed, Scope};
use uuid::Uuid;

use crate::application::shell::services::DomainServices;
use crate::application::theme::{ansi_log_text, mono_text, ticket_heading};
use crate::components::project_store::ProjectStore;
use crate::components::{Button, Icon};
use crate::labels::chat as labels;

/// Which of a run's two logs is shown.
#[derive(Clone, Copy, PartialEq, Eq)]
enum LogTab {
    Stdout,
    Stderr,
}

pub(super) struct BuildsRail {
    ticket: TicketId,
    project: String,
    domains: DomainServices,
    builds: Option<Vec<ProjectBuild>>,
    runs: Vec<BuildRun>,
    /// The run shown as its own view; none shows the list.
    selected_run: Option<Uuid>,
    detail: Option<BuildRun>,
    /// The log tab the user picked; none follows the run's state (stderr first on failure).
    log_tab: Option<LogTab>,
    load_failed: bool,
    detail_failed: bool,
    start_failed: Option<String>,
    busy: bool,
    generation: u64,
    logs: BuildLogs,
    log_updates: Option<Task<()>>,
    _watch: Option<Subscription>,
    _project_watch: Option<Subscription>,
}

impl BuildsRail {
    pub(super) fn new(ticket: TicketId, project: String, domains: DomainServices, cx: &mut Context<Self>) -> Self {
        let watch = ProjectStore::watch_ticket(&ticket, cx, |rail: &mut Self, cx| rail.refresh(cx));
        let project_watch = ProjectStore::watch_project(&project, cx, |rail: &mut Self, cx| rail.refresh(cx));
        let mut rail = Self {
            ticket,
            project,
            domains,
            builds: None,
            runs: Vec::new(),
            selected_run: None,
            detail: None,
            log_tab: None,
            load_failed: false,
            detail_failed: false,
            start_failed: None,
            busy: false,
            generation: 0,
            logs: BuildLogs::default(),
            log_updates: None,
            _watch: watch,
            _project_watch: project_watch,
        };
        rail.refresh(cx);
        rail
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        let domains = self.domains.clone();
        let ticket = self.ticket.clone();
        let project = self.project.clone();
        let selected = self.selected_run;
        let task = self.domains.runtime.spawn(async move {
            let store = &domains.store;
            let (builds, runs) =
                tokio::join!(
                store.query(Scope::Project, &project, "project-builds", |requests| {
                    let project_id = project.clone();
                    async move { dispatch_list_project_builds(&requests, ListProjectBuildsInput { project_id }).await }
                }),
                store.query(Scope::Ticket, &ticket.0, "build-runs", |_| {
                    let ticket_id = ticket.clone();
                    let service = domains.ticket.clone();
                    async move { service.list_build_runs(ListBuildRunsInput { ticket_id }).await }
                }),
            );
            let detail = match selected {
                Some(run_id) => Some(
                    store
                        .build_run(&ticket, run_id, || {
                            let service = domains.ticket.clone();
                            async move { service.read_build_run(ReadBuildRunInput { run_id }).await }
                        })
                        .await,
                ),
                None => None,
            };
            (builds, runs, detail)
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |rail, cx| {
                if rail.generation != generation {
                    return;
                }
                match result {
                    Ok((Ok(builds), Ok(runs), detail)) => {
                        rail.load_failed = false;
                        rail.builds = Some(builds.builds.clone());
                        let mut runs = runs.runs.clone();
                        runs.sort_by_key(|run| std::cmp::Reverse(run.started_at));
                        rail.runs = runs;
                        match detail {
                            Some(Ok(feed)) => {
                                let run_id = match &feed {
                                    BuildRunFeed::Finished { run, .. } | BuildRunFeed::Running { run, .. } => {
                                        run.run_id
                                    }
                                };
                                if rail.selected_run != Some(run_id) {
                                    return;
                                }
                                rail.detail_failed = false;
                                rail.show_feed(feed, generation, cx);
                            }
                            Some(Err(_)) => rail.detail_failed = true,
                            None => {
                                rail.detail = None;
                                rail.detail_failed = false;
                            }
                        }
                    }
                    _ => rail.load_failed = true,
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn select_run(&mut self, id: Uuid, cx: &mut Context<Self>) {
        if self.selected_run == Some(id) {
            return;
        }
        self.selected_run = Some(id);
        self.detail = None;
        self.detail_failed = false;
        self.log_tab = None;
        self.stop_logs();
        self.refresh(cx);
    }

    /// Leaves a run's view for the list.
    fn back(&mut self, cx: &mut Context<Self>) {
        self.selected_run = None;
        self.detail = None;
        self.detail_failed = false;
        self.log_tab = None;
        self.stop_logs();
        cx.notify();
    }

    fn stop_logs(&mut self) {
        self.log_updates = None;
        self.logs = BuildLogs::default();
    }

    fn show_feed(&mut self, feed: BuildRunFeed, generation: u64, cx: &mut Context<Self>) {
        self.log_updates = None;
        match feed {
            BuildRunFeed::Finished { run, logs } => {
                self.detail = Some((*run).clone());
                self.logs = (*logs).clone();
            }
            BuildRunFeed::Running { run, mut logs } => {
                let run_id = run.run_id;
                self.detail = Some((*run).clone());
                self.logs = (*logs.borrow_and_update()).as_ref().clone();
                self.log_updates = Some(cx.spawn(async move |weak, cx| {
                    while logs.changed().await.is_ok() {
                        let value = logs.borrow_and_update().as_ref().clone();
                        if weak
                            .update(cx, |rail, cx| {
                                if rail.generation == generation && rail.selected_run == Some(run_id) {
                                    rail.logs = value;
                                    cx.notify();
                                }
                            })
                            .is_err()
                        {
                            return;
                        }
                    }
                    let _ = weak.update(cx, |rail, cx| {
                        if rail.generation == generation && rail.selected_run == Some(run_id) {
                            rail.refresh(cx);
                        }
                    });
                }));
            }
        }
    }

    /// Starts one build and opens its run.
    fn run(&mut self, build_id: Uuid, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.generation = self.generation.wrapping_add(1);
        self.start_failed = None;
        let ticket_id = self.ticket.clone();
        let service = self.domains.ticket.clone();
        let task = self.domains.runtime.spawn(async move {
            service
                .run_build_as_user(RunBuildAsUserInput { ticket_id, build_id })
                .await
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |rail, cx| {
                rail.busy = false;
                match result {
                    Ok(Ok(output)) => {
                        rail.domains.store.invalidate(Scope::Ticket, &rail.ticket.0);
                        if rail.selected_run == Some(output.run.run_id) {
                            rail.refresh(cx);
                        } else {
                            rail.select_run(output.run.run_id, cx);
                        }
                    }
                    Ok(Err(error)) => rail.start_failed = Some(error.to_string()),
                    Err(error) => rail.start_failed = Some(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// A small muted label leading one part of the rail.
    fn label(text: &'static str, cx: &Context<Self>) -> gpui::Div {
        div()
            .text_size(px(13.0))
            .text_color(cx.theme().muted_foreground)
            .child(text)
    }

    /// A failure line naming what failed, with Retry beside it.
    fn failure(id: &'static str, message: &'static str, cx: &mut Context<Self>) -> gpui::Div {
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(div().text_color(cx.theme().danger).child(message))
            .child(
                Button::new(id)
                    .outline()
                    .xsmall()
                    .label(labels::BUILD_RETRY)
                    .on_click(cx.listener(|rail, _, _, cx| rail.refresh(cx))),
            )
    }

    /// The shared state mark: the Active spinner, the Passed check or the Failed cross.
    fn mark(state: BuildRunState, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        match state {
            BuildRunState::Running => div()
                .size(px(14.0))
                .flex_none()
                .child(Spinner::new().color(theme.cyan))
                .into_any_element(),
            BuildRunState::Succeeded => Icon::new(IconName::Check)
                .small()
                .text_color(theme.success)
                .into_any_element(),
            BuildRunState::Failed => Icon::new(IconName::CircleX)
                .small()
                .text_color(theme.danger)
                .into_any_element(),
        }
    }

    /// A run's facts after its name: when it started, how long it took, its exit code and machine.
    fn facts(run: &BuildRun) -> String {
        let mut facts = vec![labels::build_started(run.started_at)];
        if let Some(finished) = run.finished_at {
            facts.push(labels::build_duration(finished - run.started_at));
        }
        if let Some(code) = run.exit_code.filter(|code| *code != 0) {
            facts.push(labels::build_exit(code));
        }
        facts.push(labels::build_machine(&run.machine_id));
        facts.join(labels::BUILD_SEPARATOR)
    }

    fn render_builds(&self, cx: &mut Context<Self>) -> gpui::Div {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let border = theme.border;
        let mut list = div().flex().flex_col().gap_1().child(Self::label(labels::BUILDS, cx));
        match &self.builds {
            None => return list.child(div().text_color(muted).child(labels::BUILD_LOADING)),
            Some(builds) if builds.is_empty() => return list.child(div().text_color(muted).child(labels::BUILD_NONE)),
            Some(builds) => {
                for build in builds {
                    let Ok(id) = Uuid::parse_str(&build.work_item_id) else {
                        continue;
                    };
                    let command = build
                        .steps
                        .first()
                        .map(|step| step.command.clone())
                        .unwrap_or_default();
                    list = list.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .py_2()
                            .border_b_1()
                            .border_color(border)
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w_0()
                                    .gap(px(2.0))
                                    .child(div().truncate().child(build.name.clone()))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .min_w_0()
                                            .text_size(px(12.0))
                                            .text_color(muted)
                                            .child(div().min_w_0().truncate().child(mono_text(command)))
                                            .child(labels::BUILD_SEPARATOR)
                                            .child(div().flex_none().child(labels::build_steps(build.steps.len()))),
                                    ),
                            )
                            .child(
                                Button::new(["chat-build-run-", &build.work_item_id].concat())
                                    .outline()
                                    .small()
                                    .label(labels::BUILD_RUN)
                                    .disabled(self.busy)
                                    .on_click(cx.listener(move |rail, _, _, cx| rail.run(id, cx))),
                            ),
                    );
                }
            }
        }
        list
    }

    fn render_runs(&self, cx: &mut Context<Self>) -> gpui::Div {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let border = theme.border;
        let hover = theme.secondary;
        let mut list = div().flex().flex_col().child(Self::label(labels::BUILD_RUNS, cx));
        if self.runs.is_empty() {
            return list.child(div().pt_1().text_color(muted).child(labels::BUILD_RUNS_NONE));
        }
        for run in &self.runs {
            let id = run.run_id;
            list = list.child(
                div()
                    .id(["chat-build-runs-", &id.to_string()].concat())
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap_2()
                    .py_2()
                    .border_b_1()
                    .border_color(border)
                    .hover(move |row| row.bg(hover))
                    .on_click(cx.listener(move |rail, _, _, cx| rail.select_run(id, cx)))
                    .child(Self::mark(run.state, cx))
                    .child(div().flex_none().child(run.build_name.clone()))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.0))
                            .text_color(muted)
                            .child(Self::facts(run)),
                    ),
            );
        }
        list
    }

    fn render_detail(&self, cx: &mut Context<Self>) -> gpui::Div {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let border = theme.border;
        let inset = theme.secondary;
        let back = Button::new("chat-build-back")
            .link()
            .small()
            .label(labels::BUILD_BACK)
            .on_click(cx.listener(|rail, _, _, cx| rail.back(cx)));
        let mut view = div().flex().flex_col().gap_3().child(div().child(back));
        if self.detail_failed {
            return view.child(Self::failure("chat-build-detail-retry", labels::BUILD_RUN_FAILED_READ, cx));
        }
        let Some(run) = &self.detail else {
            return view.child(div().text_color(muted).child(labels::BUILD_LOADING));
        };
        let state = match run.state {
            BuildRunState::Running => labels::BUILD_RUNNING,
            BuildRunState::Succeeded => labels::BUILD_SUCCEEDED,
            BuildRunState::Failed => labels::BUILD_FAILED,
        };
        let mut status = vec![state.to_owned()];
        if let Some(failure) = run.failure_category {
            status.push(labels::build_failure(failure).to_owned());
        }
        status.push(Self::facts(run));
        view = view.child(ticket_heading(run.build_name.clone())).child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(Self::mark(run.state, cx))
                .child(
                    div()
                        .text_size(px(13.0))
                        .text_color(muted)
                        .child(status.join(labels::BUILD_SEPARATOR)),
                ),
        );
        let tab = self.log_tab.unwrap_or(if run.state == BuildRunState::Failed {
            LogTab::Stderr
        } else {
            LogTab::Stdout
        });
        let mut tabs = div().flex().items_center().gap_1();
        for (index, (label, which)) in [
            (labels::BUILD_STDERR, LogTab::Stderr),
            (labels::BUILD_STDOUT, LogTab::Stdout),
        ]
        .into_iter()
        .enumerate()
        {
            tabs = tabs.child(
                Button::new(("chat-build-log-tab", index))
                    .ghost()
                    .xsmall()
                    .label(label)
                    .selected(tab == which)
                    .on_click(cx.listener(move |rail, _, _, cx| {
                        rail.log_tab = Some(which);
                        cx.notify();
                    })),
            );
        }
        let bytes = match tab {
            LogTab::Stdout => &self.logs.stdout,
            LogTab::Stderr => &self.logs.stderr,
        };
        let log = if bytes.is_empty() {
            div().text_color(muted).child(labels::BUILD_LOG_EMPTY).into_any_element()
        } else {
            ansi_log_text(bytes, cx).into_any_element()
        };
        view = view
            .child(tabs)
            .when(self.logs.unavailable, |view| {
                view.child(div().text_color(muted).child(labels::BUILD_LOGS_UNAVAILABLE))
            })
            .when(self.logs.watch_failed, |view| {
                view.child(div().text_color(muted).child(labels::BUILD_LOG_WATCH_FAILED))
            })
            .child(
                div()
                    .id("chat-build-log")
                    .max_h(px(420.0))
                    .overflow_y_scroll()
                    .p_2()
                    .bg(inset)
                    .border_1()
                    .border_color(border)
                    .text_size(px(12.0))
                    .child(log),
            );
        let build_id = run.build_work_item_id;
        if run.state != BuildRunState::Running {
            view = view.child(
                div().child(
                    Button::new("chat-build-run-again")
                        .outline()
                        .small()
                        .label(labels::BUILD_RUN_AGAIN)
                        .disabled(self.busy)
                        .on_click(cx.listener(move |rail, _, _, cx| rail.run(build_id, cx))),
                ),
            );
        }
        view
    }
}

impl Render for BuildsRail {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut body = div().flex().flex_col().gap_4();
        if let Some(reason) = self.start_failed.clone() {
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_color(cx.theme().danger).child(labels::BUILD_START_FAILED))
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(cx.theme().muted_foreground)
                            .child(reason),
                    ),
            );
        }
        if self.load_failed {
            return body.child(Self::failure("chat-build-load-retry", labels::BUILD_LOAD_FAILED, cx));
        }
        if self.selected_run.is_some() {
            return body.child(self.render_detail(cx));
        }
        body.child(self.render_builds(cx)).child(self.render_runs(cx))
    }
}
