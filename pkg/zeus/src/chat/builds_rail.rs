use gpui::{
    Context, InteractiveElement as _, IntoElement, ParentElement as _, Render, StatefulInteractiveElement as _,
    Styled as _, Subscription, Task, Window, div,
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _, button::ButtonVariants as _,
};
use hades::ticket::{BuildRun, BuildRunState, ListBuildRunsInput, ReadBuildRunInput, RunBuildAsUserInput, TicketId};
use hades::workshop::{ListProjectBuildsInput, ProjectBuild, dispatch_list_project_builds};
use hermes::{BuildLogs, BuildRunFeed, Scope};
use uuid::Uuid;

use crate::application::shell::services::DomainServices;
use crate::application::theme::mono_text;
use crate::components::Button;
use crate::components::project_store::ProjectStore;
use crate::labels::chat as labels;

pub(super) struct BuildsRail {
    ticket: TicketId,
    project: String,
    domains: DomainServices,
    builds: Option<Vec<ProjectBuild>>,
    runs: Vec<BuildRun>,
    selected_build: Option<Uuid>,
    selected_run: Option<Uuid>,
    detail: Option<BuildRun>,
    error: Option<String>,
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
            selected_build: None,
            selected_run: None,
            detail: None,
            error: None,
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
                        rail.builds = Some(builds.builds.clone());
                        rail.runs = runs.runs.clone();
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
                                rail.error = None;
                                rail.show_feed(feed, generation, cx);
                            }
                            Some(Err(error)) => {
                                rail.error = Some(error.to_string());
                            }
                            None => {
                                rail.detail = None;
                                rail.error = None;
                            }
                        }
                    }
                    _ => rail.error = Some(labels::BUILD_LOAD_FAILED.to_owned()),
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
        self.stop_logs();
        self.refresh(cx);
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

    fn run(&mut self, cx: &mut Context<Self>) {
        let Some(build_id) = self.selected_build else { return };
        if self.busy {
            return;
        }
        self.busy = true;
        self.generation = self.generation.wrapping_add(1);
        self.error = None;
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
                    Ok(Err(error)) => rail.error = Some(error.to_string()),
                    Err(error) => rail.error = Some(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

fn state(run: &BuildRun) -> String {
    match run.state {
        BuildRunState::Running => labels::BUILD_RUNNING.to_owned(),
        BuildRunState::Succeeded => labels::BUILD_SUCCEEDED.to_owned(),
        BuildRunState::Failed => labels::BUILD_FAILED.to_owned(),
    }
}

impl Render for BuildsRail {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut body = div().flex().flex_col().gap_2();
        if let Some(error) = &self.error {
            body = body.child(div().text_color(cx.theme().danger).child(error.clone()));
        }
        match &self.builds {
            None => body = body.child(labels::BUILD_LOADING),
            Some(builds) if builds.is_empty() => body = body.child(labels::BUILD_NONE),
            Some(builds) => {
                for build in builds {
                    let Ok(id) = Uuid::parse_str(&build.work_item_id) else {
                        continue;
                    };
                    body = body.child(
                        Button::new(id.to_string())
                            .outline()
                            .small()
                            .label(build.name.clone())
                            .selected(self.selected_build == Some(id))
                            .on_click(cx.listener(move |rail, _, _, cx| {
                                rail.selected_build = Some(id);
                                cx.notify();
                            })),
                    );
                }
            }
        }
        body = body.child(
            Button::new("chat-build-run")
                .small()
                .label(labels::BUILD_RUN)
                .disabled(self.busy || self.selected_build.is_none())
                .on_click(cx.listener(|rail, _, _, cx| rail.run(cx))),
        );
        body = body.child(labels::BUILD_RUNS);
        for run in &self.runs {
            let id = run.run_id;
            body = body.child(
                Button::new(id.to_string())
                    .ghost()
                    .small()
                    .label(run.build_name.clone())
                    .selected(self.selected_run == Some(id))
                    .child(state(run))
                    .on_click(cx.listener(move |rail, _, _, cx| {
                        rail.select_run(id, cx);
                        cx.notify();
                    })),
            );
        }
        if let Some(run) = &self.detail {
            body = body.child(run.build_name.clone()).child(state(run));
            if let Some(code) = run.exit_code {
                body = body.child(labels::build_exit(code));
            }
            if let Some(failure) = run.failure_category {
                body = body.child(labels::build_failure(failure));
            }
            if self.logs.unavailable {
                body = body.child(labels::BUILD_LOGS_UNAVAILABLE);
            }
            if self.logs.watch_failed {
                body = body.child(labels::BUILD_LOG_WATCH_FAILED);
            }
            body = body
                .child(labels::BUILD_STDOUT)
                .child(mono_text(String::from_utf8_lossy(&self.logs.stdout).into_owned()))
                .child(labels::BUILD_STDERR)
                .child(mono_text(String::from_utf8_lossy(&self.logs.stderr).into_owned()));
        }
        div()
            .id("chat-builds-scroll")
            .size_full()
            .min_h_0()
            .overflow_y_scroll()
            .child(body)
    }
}
