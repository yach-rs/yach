//! The chat's Builds rail: the project's builds, each with its own Run, then this ticket's runs newest first.
//! A run opens as its own view with a status line and its logs.

use std::collections::BTreeMap;
use std::sync::Arc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, div, px,
};
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::scroll::Scrollbar;
use gpui_kit::component::{Disableable as _, WindowExt as _};
use hades::project::{ListBuildTargetsInput, dispatch_list_build_targets};
use hades::ticket::{
    BuildChoice, BuildFailure, BuildRun, BuildRunState, CancelBuildRunInput, FallbackBuildAsUserInput,
    ListBuildRunsInput, ReadBuildRunInput, RemoteBuildPhase, RunBuildAsUserInput, TicketId,
};
use hades::workshop::{ProjectBuild, build_questions};
use hermes::{BuildLogs, BuildRunFeed, GlobalUnit, Scope, shared};
use uuid::Uuid;

use crate::application::shell::services::DomainServices;
use crate::application::theme::ansi_log_text;
use crate::components::Button;
use crate::components::build_target_chooser::BuildTargetChooser;
use crate::components::library::{BUILDS_LIST, OrderState};
use crate::components::machine_row::stored_machine_status;
use crate::components::marks::MarkState;
use crate::components::project_store::ProjectStore;
use crate::components::rail::{
    PanelFollow, RailDetail, RailRow, rail_code_box, rail_empty, rail_failure, rail_section, rail_switch,
    scroll_panel_follow,
};
use crate::labels::chat as labels;

/// Which of a run's two logs is shown.
#[derive(Clone, Copy, PartialEq, Eq)]
enum LogTab {
    Stdout,
    Stderr,
}

impl LogTab {
    fn bytes(self, logs: &BuildLogs) -> &[u8] {
        match self {
            Self::Stdout => &logs.stdout,
            Self::Stderr => &logs.stderr,
        }
    }
}

fn default_log_tab(state: BuildRunState) -> LogTab {
    if state == BuildRunState::Failed {
        LogTab::Stderr
    } else {
        LogTab::Stdout
    }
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
    cancelling: Option<Uuid>,
    cancel_failed: Option<Uuid>,
    busy: bool,
    generation: u64,
    logs: Arc<BuildLogs>,
    list_scroll: ScrollHandle,
    detail_scroll: ScrollHandle,
    follow: PanelFollow,
    log_updates: Option<Task<()>>,
    _watch: Option<Subscription>,
    _project_watch: Option<Subscription>,
    _machine_watch: Option<Subscription>,
    order: Entity<OrderState>,
    _order_watch: Subscription,
    target_machines: Vec<(String, String)>,
    targets_failed: bool,
    targets_generation: u64,
    target_chooser: Option<Entity<BuildTargetChooser>>,
}

impl BuildsRail {
    pub(super) fn new(ticket: TicketId, project: String, domains: DomainServices, cx: &mut Context<Self>) -> Self {
        let watch = ProjectStore::watch_ticket(&ticket, cx, |rail: &mut Self, cx| {
            rail.refresh(cx);
            rail.load_targets(cx);
        });
        let project_watch = ProjectStore::watch_project(&project, cx, |rail: &mut Self, cx| rail.refresh(cx));
        let machine_watch =
            ProjectStore::watch_global(GlobalUnit::Machine, cx, |rail: &mut Self, cx| rail.load_targets(cx));
        let order = OrderState::workshop(Some(&domains), cx);
        let order_watch = cx.observe(&order, |_, _, cx| cx.notify());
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
            cancelling: None,
            cancel_failed: None,
            busy: false,
            generation: 0,
            logs: Arc::default(),
            list_scroll: ScrollHandle::new(),
            detail_scroll: ScrollHandle::new(),
            follow: PanelFollow::default(),
            log_updates: None,
            _watch: watch,
            _project_watch: project_watch,
            _machine_watch: machine_watch,
            order,
            _order_watch: order_watch,
            target_machines: Vec::new(),
            targets_failed: false,
            targets_generation: 0,
            target_chooser: None,
        };
        rail.load_targets(cx);
        rail.refresh(cx);
        rail
    }

    fn load_targets(&mut self, cx: &mut Context<Self>) {
        self.targets_generation = self.targets_generation.wrapping_add(1);
        let generation = self.targets_generation;
        let domains = self.domains.clone();
        let ticket = self.ticket.clone();
        let task = self.domains.runtime.spawn(async move {
            let store = &domains.store;
            let detail = store.ticket_detail(&ticket).await.map_err(|_| ())?;
            let mut machines = store
                .query_global(GlobalUnit::Machine, "build-targets", |requests| async move {
                    dispatch_list_build_targets(&requests, ListBuildTargetsInput {}).await
                })
                .await
                .map_err(|_| ())?
                .machines
                .clone();
            let current = detail.view.ticket.current_stage;
            if let Some(source) = detail
                .view
                .placements
                .iter()
                .find(|placement| placement.stage_number == current)
                .and_then(|placement| placement.machine.as_ref())
            {
                let source = source.to_string();
                machines.retain(|machine| !machine.machine_id.eq_ignore_ascii_case(&source));
                let local = stored_machine_status(&domains)
                    .await?
                    .transport_identity
                    .to_string();
                machines.push(hades::project::BuildTargetMachine {
                    name: local.to_uppercase(),
                    machine_id: local,
                });
            }
            Ok::<_, ()>(
                machines
                    .into_iter()
                    .map(|machine| machine.machine_id)
                    .collect::<Vec<_>>(),
            )
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |rail, cx| {
                if rail.targets_generation != generation {
                    return;
                }
                match result.ok().and_then(Result::ok) {
                    Some(machines) => {
                        rail.target_machines = machines
                            .into_iter()
                            .map(|key| (key.clone(), rail.domains.machine_name(&key)))
                            .collect();
                        if let Some(chooser) = &rail.target_chooser {
                            chooser.update(cx, |chooser, cx| chooser.set_machines(rail.target_machines.clone(), cx));
                        }
                        rail.targets_failed = false;
                    }
                    _ => rail.targets_failed = true,
                }
                cx.notify();
            });
        })
        .detach();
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
            let (builds, runs) = tokio::join!(
                shared::builds(&project).ask(store),
                store.query(Scope::Ticket, &ticket.0, "build-runs", |_| {
                    let ticket_id = ticket.clone();
                    let service = domains.ticket.clone();
                    async move {
                        service
                            .list_build_runs(ListBuildRunsInput { ticket_id })
                            .await
                    }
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
        self.detail_scroll = ScrollHandle::new();
        self.detail = None;
        self.detail_failed = false;
        self.log_tab = None;
        self.follow.reset();
        self.follow.set_active(false);
        self.stop_logs();
        self.refresh(cx);
    }

    fn stop_logs(&mut self) {
        self.log_updates = None;
        self.logs = Arc::default();
    }

    fn show_feed(&mut self, feed: BuildRunFeed, generation: u64, cx: &mut Context<Self>) {
        self.log_updates = None;
        match feed {
            BuildRunFeed::Finished { run, logs } => {
                self.follow.set_active(run.state == BuildRunState::Running);
                self.follow.updated();
                self.detail = Some((*run).clone());
                self.logs = logs;
            }
            BuildRunFeed::Running { run, mut logs } => {
                self.follow.set_active(true);
                self.follow.updated();
                let run_id = run.run_id;
                self.detail = Some((*run).clone());
                self.logs = Arc::clone(&logs.borrow_and_update());
                self.log_updates = Some(cx.spawn(async move |weak, cx| {
                    while logs.changed().await.is_ok() {
                        let value = Arc::clone(&logs.borrow_and_update());
                        if weak
                            .update(cx, |rail, cx| {
                                if rail.generation == generation && rail.selected_run == Some(run_id) {
                                    let previous = std::mem::replace(&mut rail.logs, value);
                                    let tab = rail.log_tab.unwrap_or_else(|| default_log_tab(run.state));
                                    if previous.unavailable == rail.logs.unavailable
                                        && previous.output_incomplete == rail.logs.output_incomplete
                                        && previous.watch_failed == rail.logs.watch_failed
                                        && tab.bytes(&previous) == tab.bytes(&rail.logs)
                                    {
                                        return;
                                    }
                                    rail.follow.updated();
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

    fn prompt_run(&mut self, build_id: Uuid, choose_target: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(build) = self
            .builds
            .iter()
            .flatten()
            .find(|build| build.work_item_id == build_id.to_string())
        else {
            return;
        };
        let questions = build_questions(&build.steps);
        if self.busy || window.has_active_dialog(cx) {
            return;
        }
        if !choose_target && questions.is_empty() {
            self.run(build_id, BuildChoice::Default, BTreeMap::new(), cx);
            return;
        }
        let name = build.name.clone();
        let fields = questions
            .into_iter()
            .map(|label| (label, cx.new(|cx| InputState::new(window, cx))))
            .collect::<Vec<_>>();
        let chooser = choose_target.then(|| {
            let machines = self.target_machines.clone();
            let chooser = cx.new(|cx| BuildTargetChooser::new(machines, BuildChoice::Local, false, cx));
            self.target_chooser = Some(chooser.clone());
            self.load_targets(cx);
            chooser
        });
        let targets_failed = choose_target && self.targets_failed;
        let rail = cx.entity().downgrade();
        window.open_dialog(cx, move |dialog, _, _| {
            let form = div()
                .flex()
                .flex_col()
                .gap_2()
                .when(choose_target, |form| form.child(labels::BUILD_TARGET))
                .children(chooser.clone())
                .when(targets_failed, |form| form.child(labels::BUILD_TARGETS_FAILED))
                .children(fields.iter().map(|(label, input)| {
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(label.clone())
                        .child(Input::new(input))
                }));
            let fields = fields.clone();
            let rail = rail.clone();
            let chooser = chooser.clone();
            dialog.title(name.clone()).centered().child(form).child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("build-input-cancel")
                            .label(labels::CANCEL)
                            .outline()
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("build-input-submit")
                            .label(labels::REQUEST_SUBMIT)
                            .primary()
                            .on_click(move |_, window, cx| {
                                let answers = fields
                                    .iter()
                                    .map(|(label, input)| (label.clone(), input.read(cx).value().to_string()))
                                    .collect();
                                let target = chooser
                                    .as_ref()
                                    .map_or(BuildChoice::Default, |chooser| chooser.read(cx).selected().clone());
                                window.close_dialog(cx);
                                let _ = rail.update(cx, |rail, cx| rail.run(build_id, target, answers, cx));
                            }),
                    ),
            )
        });
    }

    /// Starts one build and opens its run.
    fn run(&mut self, build_id: Uuid, target: BuildChoice, answers: BTreeMap<String, String>, cx: &mut Context<Self>) {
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
                .run_build_as_user(RunBuildAsUserInput {
                    ticket_id,
                    build_id,
                    answers,
                    target: Some(target),
                })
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

    fn fallback(&mut self, run_id: Uuid, cx: &mut Context<Self>) {
        if self.busy
            || !self
                .detail
                .as_ref()
                .is_some_and(|run| run.run_id == run_id && self.can_fallback(run))
        {
            return;
        }
        self.busy = true;
        self.start_failed = None;
        let service = self.domains.ticket.clone();
        let task = self.domains.runtime.spawn(async move {
            service
                .fallback_build_as_user(FallbackBuildAsUserInput { run_id })
                .await
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |rail, cx| {
                rail.busy = false;
                match result {
                    Ok(Ok(output)) => {
                        rail.domains.store.invalidate(Scope::Ticket, &rail.ticket.0);
                        rail.select_run(output.run.run_id, cx);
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

    fn can_fallback(&self, run: &BuildRun) -> bool {
        run.state == BuildRunState::Failed
            && matches!(
                run.failure_category,
                Some(BuildFailure::TargetUnavailable | BuildFailure::TransferFailed | BuildFailure::PreparationFailed)
            )
            && !self.runs.iter().any(|other| {
                other.run_id != run.run_id
                    && other.build_work_item_id == run.build_work_item_id
                    && other.workspace_identity == run.workspace_identity
                    && (other.source_machine_id == run.source_machine_id
                        || other.source_machine_id.is_none()
                        || run.source_machine_id.is_none())
                    && (other.state == BuildRunState::Running
                        || other.failure_category == Some(BuildFailure::OutcomeUnknown))
            })
    }

    fn cancel(&mut self, run_id: Uuid, cx: &mut Context<Self>) {
        if self.cancelling == Some(run_id) {
            return;
        }
        self.cancelling = Some(run_id);
        self.cancel_failed = None;
        let service = self.domains.ticket.clone();
        let task = self.domains.runtime.spawn(async move {
            service
                .cancel_build_run(CancelBuildRunInput { run_id })
                .await
        });
        cx.spawn(async move |weak, cx| {
            if !matches!(task.await, Ok(Ok(_))) {
                let _ = weak.update(cx, |rail, cx| {
                    if rail.cancelling == Some(run_id) {
                        rail.cancelling = None;
                        rail.cancel_failed = Some(run_id);
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    /// A run's state as the shared classifier reads it.
    fn mark(state: BuildRunState) -> MarkState {
        match state {
            BuildRunState::Running => MarkState::Running,
            BuildRunState::Succeeded => MarkState::Landed,
            BuildRunState::Failed => MarkState::Failed,
        }
    }

    /// A run's facts: when it started, how long it took, its exit code and machine.
    fn facts(run: &BuildRun) -> String {
        let mut facts = vec![labels::build_started(run.started_at)];
        if let Some(finished) = run.finished_at {
            facts.push(labels::build_duration(finished - run.started_at));
        }
        if let Some(code) = run.exit_code.filter(|code| *code != 0) {
            facts.push(labels::build_exit(code));
        }
        facts.push(labels::build_machine(&run.machine_id));
        if let Some(source) = &run.source_machine_id {
            facts.push(labels::build_workspace_machine(source));
        }
        facts.join(labels::BUILD_SEPARATOR)
    }

    fn render_builds(&self, cx: &mut Context<Self>) -> gpui::Div {
        let mut list = div()
            .flex()
            .flex_col()
            .child(rail_section(labels::BUILDS, cx));
        match &self.builds {
            None => return list.child(rail_empty(labels::BUILD_LOADING, cx)),
            Some(builds) if builds.is_empty() => return list.child(rail_empty(labels::BUILD_NONE, cx)),
            Some(builds) => {
                let order = self.order.read(cx);
                let mut builds = builds.iter().collect::<Vec<_>>();
                order.sort(BUILDS_LIST, &mut builds, |build| &build.work_item_id);
                for build in builds {
                    let Ok(id) = Uuid::parse_str(&build.work_item_id) else {
                        continue;
                    };
                    let command = build
                        .steps
                        .first()
                        .map(|step| step.command.clone())
                        .unwrap_or_default();
                    let meta = [command, labels::build_steps(build.steps.len())].join(labels::BUILD_SEPARATOR);
                    let run = Button::new(["chat-build-run-", &build.work_item_id].concat())
                        .outline()
                        .label(labels::BUILD_RUN)
                        .disabled(self.busy)
                        .on_click(cx.listener(move |rail, _, window, cx| rail.prompt_run(id, false, window, cx)));
                    let run_on = Button::new(["chat-build-run-on-", &build.work_item_id].concat())
                        .outline()
                        .label(labels::BUILD_RUN_ON)
                        .disabled(self.busy)
                        .on_click(cx.listener(move |rail, _, window, cx| rail.prompt_run(id, true, window, cx)));
                    list = list.child(
                        RailRow::new(["chat-build-", &build.work_item_id].concat(), build.name.clone())
                            .mark_icon(order.build_icon(&build.work_item_id, cx))
                            .meta(meta)
                            .trailing(div().flex().gap_1().child(run).child(run_on))
                            .render(cx),
                    );
                }
            }
        }
        list
    }

    fn render_runs(&self, cx: &mut Context<Self>) -> gpui::Div {
        let mut list = div()
            .flex()
            .flex_col()
            .child(rail_section(labels::BUILD_RUNS, cx));
        if self.runs.is_empty() {
            return list.child(rail_empty(labels::BUILD_RUNS_NONE, cx));
        }
        for run in &self.runs {
            let id = run.run_id;
            list = list.child(
                RailRow::new(["chat-build-runs-", &id.to_string()].concat(), run.build_name.clone())
                    .mark(if run.remote_phase == Some(RemoteBuildPhase::Uncertain) {
                        MarkState::Waiting
                    } else {
                        Self::mark(run.state)
                    })
                    .spinning(
                        run.state == BuildRunState::Running && run.remote_phase != Some(RemoteBuildPhase::Uncertain),
                    )
                    .meta(Self::facts(run))
                    .opens()
                    .render(cx)
                    .on_click(cx.listener(move |rail, _, _, cx| rail.select_run(id, cx))),
            );
        }
        list
    }

    /// Run controls stay above the log viewport in both panel sizes.
    fn detail_controls(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.selected_run?;
        if self.load_failed || self.detail_failed {
            return None;
        }
        let run = self.detail.as_ref()?;
        let cancelling = self.cancelling == Some(run.run_id);
        let state = match run.state {
            BuildRunState::Running if cancelling => labels::BUILD_CANCELLING,
            BuildRunState::Running => match run.remote_phase.as_ref() {
                Some(RemoteBuildPhase::Staging) => labels::BUILD_STAGING,
                Some(RemoteBuildPhase::Executing) => labels::BUILD_EXECUTING,
                Some(RemoteBuildPhase::Uncertain) => labels::BUILD_UNCERTAIN,
                None => labels::BUILD_RUNNING,
            },
            BuildRunState::Succeeded => labels::BUILD_SUCCEEDED,
            BuildRunState::Failed if run.failure_category == Some(BuildFailure::Cancelled) => {
                labels::build_failure(BuildFailure::Cancelled)
            }
            BuildRunState::Failed => labels::BUILD_FAILED,
        };
        let mut status = vec![state.to_owned()];
        if let Some(failure) = run
            .failure_category
            .filter(|failure| *failure != BuildFailure::Cancelled)
        {
            status.push(labels::build_failure(failure).to_owned());
        }
        let tab = self.log_tab.unwrap_or_else(|| default_log_tab(run.state));
        let tabs = [LogTab::Stdout, LogTab::Stderr];
        let current = tabs.iter().position(|which| *which == tab).unwrap_or(0);
        let weak = cx.weak_entity();
        let switch = rail_switch(
            "chat-build-log-tab",
            &[labels::BUILD_STDOUT, labels::BUILD_STDERR],
            current,
            move |index, _, cx| {
                let _ = weak.update(cx, |rail, cx| {
                    rail.log_tab = Some(tabs[index.min(1)]);
                    rail.follow.reset();
                    cx.notify();
                });
            },
        );
        let running = run.state == BuildRunState::Running;
        let uncertain = run.remote_phase == Some(RemoteBuildPhase::Uncertain);
        let mut status_row = RailRow::new("chat-build-detail-status", status.join(labels::BUILD_SEPARATOR))
            .mark(if uncertain {
                MarkState::Waiting
            } else {
                Self::mark(run.state)
            })
            .spinning(running && !uncertain)
            .meta(Self::facts(run));
        if running {
            let run_id = run.run_id;
            status_row = status_row.trailing(
                Button::new("chat-build-cancel")
                    .outline()
                    .label(labels::BUILD_CANCEL)
                    .disabled(cancelling)
                    .on_click(cx.listener(move |rail, _, _, cx| rail.cancel(run_id, cx))),
            );
        } else if self.can_fallback(run) {
            let run_id = run.run_id;
            status_row = status_row.trailing(
                Button::new("chat-build-fallback")
                    .outline()
                    .label(labels::BUILD_FALLBACK)
                    .disabled(self.busy)
                    .on_click(cx.listener(move |rail, _, _, cx| rail.fallback(run_id, cx))),
            );
        }
        Some(
            div()
                .flex()
                .flex_col()
                .gap_3()
                .child(status_row.render(cx))
                .when(running && self.cancel_failed == Some(run.run_id), |view| {
                    view.child(rail_empty(labels::BUILD_CANCEL_FAILED, cx))
                })
                .child(switch)
                .into_any_element(),
        )
    }

    fn render_detail(&self, cx: &mut Context<Self>) -> gpui::Div {
        let view = div().flex().flex_col().gap_3();
        if self.detail_failed {
            return view.child(rail_failure(
                "chat-build-detail-retry",
                labels::BUILD_RUN_FAILED_READ,
                cx.listener(|rail, _, _, cx| rail.refresh(cx)),
                cx,
            ));
        }
        let Some(run) = &self.detail else {
            return view.child(rail_empty(labels::BUILD_LOADING, cx));
        };
        let bytes = self
            .log_tab
            .unwrap_or_else(|| default_log_tab(run.state))
            .bytes(&self.logs);
        let log = if bytes.is_empty() {
            rail_empty(labels::BUILD_LOG_EMPTY, cx).into_any_element()
        } else {
            rail_code_box(div().text_size(px(12.0)).child(ansi_log_text(bytes, cx)), cx).into_any_element()
        };
        view.when(self.logs.unavailable, |view| {
            view.child(rail_empty(labels::BUILD_LOGS_UNAVAILABLE, cx))
        })
        .when(self.logs.watch_failed, |view| {
            view.child(rail_empty(labels::BUILD_LOG_WATCH_FAILED, cx))
        })
        .when(self.logs.output_incomplete, |view| {
            view.child(rail_empty(labels::BUILD_OUTPUT_INCOMPLETE, cx))
        })
        .children(
            run.omissions
                .iter()
                .map(|omission| rail_empty(labels::build_omission(&omission.path, &omission.reason), cx)),
        )
        .child(log)
    }
}

impl RailDetail for BuildsRail {
    fn detail_title(&self) -> Option<SharedString> {
        self.selected_run?;
        Some(
            self.detail
                .as_ref()
                .map(|run| SharedString::from(run.build_name.clone()))
                .unwrap_or_else(|| SharedString::from(labels::BUILD_RUNS)),
        )
    }

    fn back(&mut self, cx: &mut Context<Self>) {
        self.selected_run = None;
        self.detail = None;
        self.detail_failed = false;
        self.log_tab = None;
        self.follow.set_active(false);
        self.stop_logs();
        cx.notify();
    }
}

impl BuildsRail {
    fn render_body(&self, cx: &mut Context<Self>) -> gpui::Div {
        let mut body = div().flex().flex_col().w_full().min_w_0().gap_3();
        if let Some(reason) = self.start_failed.clone() {
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .child(rail_failure(
                        "chat-build-start-retry",
                        labels::BUILD_START_FAILED,
                        cx.listener(|rail, _, _, cx| {
                            rail.start_failed = None;
                            rail.refresh(cx);
                        }),
                        cx,
                    ))
                    .child(rail_empty(reason, cx)),
            );
        }
        if self.load_failed {
            return body.child(rail_failure(
                "chat-build-load-retry",
                labels::BUILD_LOAD_FAILED,
                cx.listener(|rail, _, _, cx| rail.refresh(cx)),
                cx,
            ));
        }
        if self.selected_run.is_some() {
            return body.child(self.render_detail(cx));
        }
        body.child(self.render_builds(cx))
            .child(self.render_runs(cx))
    }
}

impl Render for BuildsRail {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = self.render_body(cx).into_any_element();
        let (scroll_id, handle, follow) = if self.selected_run.is_some() {
            ("build-run-scroll", &self.detail_scroll, Some(self.follow.clone()))
        } else {
            ("build-list-scroll", &self.list_scroll, None)
        };
        div()
            .flex()
            .flex_col()
            .flex_1()
            .w_full()
            .min_w_0()
            .min_h_0()
            .gap_3()
            .children(
                self.detail_controls(cx)
                    .map(|controls| div().flex_shrink_0().pr(Scrollbar::width()).child(controls)),
            )
            .child(scroll_panel_follow(scroll_id, body, Some(handle), follow, window, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::{BuildRunState, LogTab, default_log_tab};

    #[test]
    fn failed_runs_default_to_stderr_and_others_to_stdout() {
        assert!(matches!(default_log_tab(BuildRunState::Failed), LogTab::Stderr));
        assert!(matches!(default_log_tab(BuildRunState::Running), LogTab::Stdout));
        assert!(matches!(default_log_tab(BuildRunState::Succeeded), LogTab::Stdout));
    }
}
