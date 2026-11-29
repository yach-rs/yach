mod team;

pub(crate) use team::TeamSegment;

use aves::flow::{FlowExecutionStatus, FlowInvocationKind};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    Context, Div, InteractiveElement as _, IntoElement, ParentElement as _, Styled as _, Window, div, px, relative,
};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, button::ButtonVariants as _};

use hades::gate::GatePolicySelection;
use hades::user::WorkshopRoom;
use hades::workshop::{
    AcceptWorkshopTrialInput, AppliedTarget, ApproveProjectPatchInput, CheckWorkshopReadinessInput, ComparisonOutcome,
    DismissProjectPatchInput, LinkMode, LinkWorkInput, ProjectPatchStatus, RoomPayload, RunTrialInput, SwitchWorkInput,
    TerrainScope, TrialRow, TrialStatus, UnlinkWorkInput, dispatch_check_workshop_readiness, trial_supports_acceptance,
};
use {
    crate::application::theme, crate::components::Button, crate::components::library, crate::labels::workshop as labels,
};

use super::{WorkshopPage, data::WorkshopData};

pub(super) use team::TeamState;

pub(super) fn render_team(segment: TeamSegment, page: &WorkshopPage, cx: &mut Context<WorkshopPage>) -> Div {
    team::render(segment, page, cx)
}

fn comparison_label(outcome: ComparisonOutcome) -> &'static str {
    match outcome {
        ComparisonOutcome::Supports => labels::ROOM_COMPARISON_SUPPORTS,
        ComparisonOutcome::DoesNotSupport => labels::ROOM_COMPARISON_DOES_NOT_SUPPORT,
        ComparisonOutcome::Inconclusive => labels::FLYOVER_INCONCLUSIVE,
    }
}

pub(super) fn render(
    room: WorkshopRoom,
    page: &mut WorkshopPage,
    window: &mut Window,
    cx: &mut Context<WorkshopPage>,
) -> Div {
    let view = div().flex().flex_col().gap_4();
    let data = match page.data.data.clone() {
        None => {
            let view = view.child(labels::FLOOR_LOADING);
            return view;
        }
        Some(Err(())) => {
            return view.child(page.floor_failure(room, cx));
        }
        Some(Ok(data)) => data,
    };
    let view = render_accepted(view, room, page, &data, window.bounds().size.width.as_f32() < 900.0, cx);
    let view = render_patches(view, room, page, &data, &mut None, cx);
    let view = render_links(view, room, page, &data, &mut None, cx);
    render_trials(view, room, page, &data, &mut None, cx)
}
impl WorkshopPage {
    /// Links the room's open item to a project at its current revision, or removes the link.
    pub(in crate::workshop) fn toggle_room_project(
        &mut self,
        room: WorkshopRoom,
        project: String,
        on: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(data) = self.data.data.as_ref().and_then(|data| data.as_ref().ok()) else {
            return;
        };
        let items: Vec<_> = data.work.iter().filter(|item| item.room == room).collect();
        let Some(item) = self
            .room_selected_item
            .as_ref()
            .and_then(|id| items.iter().find(|item| &item.id == id).copied())
            .or_else(|| items.first().copied())
        else {
            return;
        };
        let link = super::active_link(data, &item.id, &project).map(|link| link.id.clone());
        match (on, link) {
            (false, Some(link)) => self.unlink_room_work(link, cx),
            (true, None) => {
                let (Ok(work_item_id), revision) = (uuid::Uuid::parse_str(&item.id), item.current_revision) else {
                    return;
                };
                let Some(domains) = self.data.domains.clone() else {
                    return;
                };
                let Some(service) = domains.workshop.clone() else {
                    self.data.failed = true;
                    cx.notify();
                    return;
                };
                self.data.busy = true;
                let task = domains.runtime.spawn(async move {
                    service
                        .link_work(LinkWorkInput {
                            work_item_id,
                            project_id: project,
                            revision,
                        })
                        .await
                        .map(|_| ())
                        .map_err(|_| ())
                });
                self.finish_room_action(task, cx);
            }
            _ => {}
        }
    }
}

/// Machines → Machines' rules block as one settings section: the map, the rules, then the selected rule.
pub(super) fn terrain_section(
    page: &mut WorkshopPage,
    window: &mut Window,
    cx: &mut Context<WorkshopPage>,
) -> gpui::AnyElement {
    let body = render(WorkshopRoom::Terrain, page, window, cx);
    crate::components::layout::settings_section(room_heading(WorkshopRoom::Terrain), None, body, cx)
}

pub(super) fn revision_date(item: &hades::workshop::WorkItemRow) -> Option<i64> {
    item.revisions
        .iter()
        .find(|revision| revision.revision == item.current_revision)
        .map_or(item.created_at, |revision| revision.created_at)
        .checked_mul(1000)
}

fn render_accepted(
    view: Div,
    room: WorkshopRoom,
    page: &WorkshopPage,
    data: &WorkshopData,
    narrow: bool,
    cx: &mut Context<WorkshopPage>,
) -> Div {
    let items: Vec<_> = data.work.iter().filter(|item| item.room == room).collect();
    if items.is_empty() {
        let empty = div()
            .flex()
            .flex_col()
            .gap_2()
            .flex_1()
            .min_w_0()
            .when(room != WorkshopRoom::Terrain, |empty| {
                empty.child(theme::section_heading(room_heading(room)))
            })
            .child(labels::ROOM_NO_WORK);
        return if room == WorkshopRoom::Terrain {
            view.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(render_terrain_map(page, cx))
                    .child(empty),
            )
        } else {
            view.child(empty)
        };
    }
    let selected = page
        .room_selected_item
        .as_ref()
        .and_then(|id| items.iter().find(|item| &item.id == id).copied())
        .unwrap_or(items[0]);
    let mut rail = div()
        .flex()
        .flex_col()
        .gap_2()
        .min_w_0()
        .w_full()
        .when(room != WorkshopRoom::Terrain, |rail| {
            rail.child(theme::section_heading(room_heading(room)))
        });
    for item in &items {
        let title = item
            .revisions
            .iter()
            .find(|revision| revision.revision == item.current_revision)
            .map_or_else(
                || labels::ROOM_PAYLOAD_UNAVAILABLE.to_owned(),
                |revision| payload_name(&revision.payload, data),
            );
        let id = item.id.clone();
        let button = Button::new(gpui::ElementId::Name(["room-item-", &id].concat().into()))
            .label(title)
            .on_click(cx.listener(move |page, _, _, cx| {
                page.room_selected_item = Some(id.clone());
                cx.notify();
            }));
        let selected = item.id == selected.id;
        let row = div()
            .w_full()
            .border_1()
            .rounded(px(4.0))
            .border_color(cx.theme().border);
        let row = if selected { row.bg(cx.theme().list_active) } else { row };
        rail = rail.child(row.child(button.ghost().w_full()));
    }
    let mut card = div()
        .flex()
        .flex_col()
        .gap_3()
        .flex_1()
        .min_w_0()
        .child(labels::ROOM_ACCEPTED);
    if let Some(revision) = selected
        .revisions
        .iter()
        .find(|revision| revision.revision == selected.current_revision)
    {
        card = card.child(payload_summary(&revision.payload, data, cx));
        if let Some(trial_id) = &revision.trial_id {
            card = card.child(labels::ROOM_ORIGIN).child(trial_id.clone());
            if let Some(trial) = data.trials.iter().find(|trial| &trial.id == trial_id) {
                if let Some(evidence) = &trial.result {
                    card = card
                        .child(labels::ROOM_EVIDENCE)
                        .child(evidence.to_string());
                }
                if let Some(observed) = &trial.observed {
                    card = card
                        .child(labels::ROOM_OBSERVED)
                        .child(observed.to_string());
                }
                if let Some(comparison) = &trial.comparison_outcome {
                    card = card
                        .child(labels::ROOM_COMPARISON)
                        .child(comparison_label(*comparison));
                }
            }
        }
    } else {
        card = card.child(labels::ROOM_PAYLOAD_UNAVAILABLE);
    }
    let choices = super::link_choices(data, &selected.id, |_| true);
    let card = card.child(
        div()
            .flex()
            .justify_end()
            .children(page.projects_button(choices, page.data.busy, cx)),
    );
    let mut layout = div()
        .flex()
        .when(narrow, |layout| layout.flex_col())
        .gap_4();
    if room == WorkshopRoom::Terrain {
        let map = render_terrain_map(page, cx);
        layout = div().flex().flex_col().gap_4().child(map).child(
            div().flex().flex_col().gap_3().min_w_0().child(rail).child(
                div()
                    .border_1()
                    .rounded(px(4.0))
                    .border_color(cx.theme().border)
                    .p_3()
                    .child(card),
            ),
        );
        return view.child(layout);
    } else {
        layout = layout
            .child(
                div()
                    .min_w_0()
                    .when(!narrow, |column| {
                        column
                            .w(relative(0.26))
                            .pr_4()
                            .border_r_1()
                            .border_color(cx.theme().border)
                    })
                    .child(rail),
            )
            .child(
                div()
                    .min_w_0()
                    .when(!narrow, |column| column.w(relative(0.38)))
                    .child(card),
            );
        let heading = match room {
            WorkshopRoom::Stages => labels::ROOM_GATE_POLICY,
            WorkshopRoom::Tasks => labels::ROOM_TIMER,
            WorkshopRoom::Build => labels::ROOM_TIMER,
            WorkshopRoom::Terrain => labels::ROOM_YOUR_RULES,
            WorkshopRoom::Context => labels::ROOM_PROJECT_PROPOSALS,
        };
        let mut projects = div()
            .flex()
            .flex_col()
            .gap_2()
            .min_w_0()
            .border_1()
            .rounded(px(4.0))
            .border_color(cx.theme().border)
            .p_3()
            .child(theme::section_heading(heading));
        projects = projects.child(room_rule(cx));
        if let Some(revision) = selected
            .revisions
            .iter()
            .find(|revision| revision.revision == selected.current_revision)
        {
            match &revision.payload {
                RoomPayload::Stages(payload) => {
                    for stage in &payload.stages {
                        projects = match &stage.gate {
                            GatePolicySelection::UserOpen => projects.child(labels::ROOM_GATE_USER),
                            GatePolicySelection::Quorum { policy_id } => projects
                                .child(labels::ROOM_GATE_QUORUM)
                                .child(policy_id.clone()),
                        };
                        for id in &stage.permission_set_ids {
                            let name = hades::ticket::PlatformPermission::from_id(id)
                                .map(crate::labels::ticket::platform_permission)
                                .unwrap_or(id);
                            projects = projects.child(name.to_owned());
                        }
                    }
                    projects = projects
                        .child(room_rule(cx))
                        .child(theme::ticket_heading(labels::ROOM_MACHINE))
                        .child(room_rule(cx))
                        .child(labels::ROOM_STAGE_MACHINE_UNAVAILABLE);
                }
                RoomPayload::Tasks(payload) => {
                    projects = projects
                        .child(labels::ROOM_SCHEDULE)
                        .child(payload.schedule.clone())
                        .child(room_rule(cx))
                        .child(theme::ticket_heading(labels::ROOM_ADOPTION));
                }
                RoomPayload::Terrain(payload) => {
                    projects = projects
                        .child(payload.machine.to_string())
                        .child(match payload.scope {
                            TerrainScope::Stages => labels::ROOM_SCOPE_STAGES,
                            TerrainScope::Tasks => labels::ROOM_SCOPE_ROUTINES,
                            TerrainScope::StagesAndTasks => labels::ROOM_SCOPE_BOTH,
                        });
                }
                RoomPayload::Build(_) => {}
            }
        }
        for link in data
            .links
            .iter()
            .filter(|link| !link.detached && link.work_item_id == selected.id)
        {
            let name = data
                .projects
                .iter()
                .find(|project| project.id == link.project_id)
                .map_or(link.project_id.as_str(), |project| project.name.as_str());
            projects = projects.child(name.to_owned());
        }
        if room == WorkshopRoom::Tasks {
            projects = render_task_jobs(projects, data, &selected.id, cx);
        }
        layout = layout.child(
            div()
                .min_w_0()
                .when(!narrow, |column| {
                    column
                        .w(relative(0.36))
                        .pl_4()
                        .border_l_1()
                        .border_color(cx.theme().border)
                })
                .child(projects),
        );
    }
    view.child(layout)
}

fn room_rule(cx: &Context<WorkshopPage>) -> Div {
    div().w_full().border_t_1().border_color(cx.theme().border)
}

fn render_task_jobs(mut panel: Div, data: &WorkshopData, item_id: &str, cx: &Context<WorkshopPage>) -> Div {
    let targets: Vec<_> = data
        .links
        .iter()
        .filter(|link| !link.detached && link.work_item_id == item_id)
        .filter_map(|link| match &link.target {
            Some(AppliedTarget::Tasks(target)) => Some(target.task_flow_id),
            _ => None,
        })
        .collect();
    if targets.is_empty() {
        panel = panel.child(labels::ROOM_ROUTINE_NOT_ADOPTED);
    }
    panel = panel
        .child(room_rule(cx))
        .child(theme::ticket_heading(labels::ROOM_LAST_JOBS))
        .child(room_rule(cx));
    let executions = match &data.terminal_executions {
        Ok(executions) => executions,
        Err(()) => return panel.child(labels::ROOM_JOBS_UNAVAILABLE),
    };
    let mut jobs: Vec<_> = executions
        .iter()
        .filter(|execution| {
            targets.contains(&execution.flow_id) && execution.invocation_kind == FlowInvocationKind::Schedule
        })
        .collect();
    jobs.sort_by_cached_key(|job| {
        std::cmp::Reverse(
            serde_json::to_value(&job.started_at)
                .ok()
                .and_then(|value| value.as_str().map(str::to_owned))
                .unwrap_or_default(),
        )
    });
    if jobs.is_empty() {
        return panel.child(labels::ROOM_NO_JOBS);
    }
    for job in jobs.into_iter().take(5) {
        let started = serde_json::to_value(&job.started_at)
            .ok()
            .and_then(|value| value.as_str().map(str::to_owned))
            .unwrap_or_default();
        let status = match &job.status {
            FlowExecutionStatus::Succeeded => labels::FLYOVER_SUCCEEDED,
            FlowExecutionStatus::Failed => labels::FLYOVER_FAILED,
            FlowExecutionStatus::Aborted => labels::ROOM_JOB_ABORTED,
            FlowExecutionStatus::Active | FlowExecutionStatus::Aborting => labels::FLYOVER_TRIAL_RUNNING,
        };
        panel = panel.child(div().flex().gap_2().child(started).child(status));
    }
    panel
}

fn render_terrain_map(page: &WorkshopPage, cx: &mut Context<WorkshopPage>) -> Div {
    let mut map = div().flex().flex_col().gap_3().flex_1().min_w_0();
    let mut selector = div().flex().flex_wrap().gap_2();
    for (index, (id, name)) in page.terrain_projects.iter().enumerate() {
        let selected = page
            .refined_project
            .as_ref()
            .map_or(index == 0, |current| current == id);
        let project_id = id.clone();
        let button = Button::new(("refined-project", index))
            .label(name.clone())
            .outline()
            .on_click(cx.listener(move |page, _, _, cx| page.select_refined_project(project_id.clone(), cx)));
        selector = selector.child(if selected { button.primary() } else { button });
    }
    map = map.child(selector);
    let selected = page
        .terrain_projects
        .iter()
        .enumerate()
        .find(|(index, (id, _))| {
            page.refined_project
                .as_ref()
                .map_or(*index == 0, |current| current == id)
        });
    if let Some(terrain) = selected.and(page.terrain.as_ref()) {
        map = map.child(terrain.clone());
    } else {
        map = map.child(labels::ROOM_TERRAIN_PROJECT_UNAVAILABLE);
    }
    map
}

/// A room action button: in the card when the room is one column, or held for the strip above a library footer.
fn place(card: Div, held: &mut Option<Vec<gpui::AnyElement>>, action: impl IntoElement) -> Div {
    match held {
        Some(held) => {
            held.push(action.into_any_element());
            card
        }
        None => card.child(action),
    }
}

fn render_trials(
    view: Div,
    room: WorkshopRoom,
    page: &WorkshopPage,
    data: &WorkshopData,
    held: &mut Option<Vec<gpui::AnyElement>>,
    cx: &mut Context<WorkshopPage>,
) -> Div {
    let mut trials = div().flex().flex_col().gap_3();
    let mut count = 0;
    for trial in data.trials.iter().filter(|trial| trial.room == room) {
        count += 1;
        let mut card = div().flex().flex_col().gap_2();
        let status = match trial.status {
            TrialStatus::Pending => labels::FLYOVER_PENDING,
            TrialStatus::Running => labels::FLYOVER_TRIAL_RUNNING,
            TrialStatus::Succeeded => labels::FLYOVER_SUCCEEDED,
            TrialStatus::Failed => labels::FLYOVER_FAILED,
            TrialStatus::Inconclusive => labels::FLYOVER_INCONCLUSIVE,
            TrialStatus::Uncertain => labels::FLYOVER_UNCERTAIN,
        };
        card = card.child(trial.id.clone()).child(status);
        if let Some(value) = &trial.observed {
            card = card.child(labels::ROOM_OBSERVED).child(value.to_string());
        }
        if let Some(value) = &trial.projected {
            card = card.child(labels::ROOM_PROJECTED).child(value.to_string());
        }
        if let Some(value) = &trial.comparison_outcome {
            card = card
                .child(labels::ROOM_COMPARISON)
                .child(comparison_label(*value));
        }
        let selected = trial.clone();
        card = place(
            card,
            held,
            Button::new(gpui::ElementId::Name(trial.id.clone().into()))
                .label(labels::ROOM_CHECK_READINESS)
                .outline()
                .on_click(cx.listener(move |page, _, _, cx| page.check_room_readiness(selected.clone(), cx))),
        );
        card = render_readiness(card, page, trial);
        if trial.status == TrialStatus::Pending {
            let id = trial.id.clone();
            card = place(
                card,
                held,
                Button::new(gpui::ElementId::Name(["run-", &id].concat().into()))
                    .label(labels::ROOM_RUN)
                    .disabled(page.data.busy)
                    .on_click(cx.listener(move |page, _, _, cx| page.run_room_trial(id.clone(), cx))),
            );
        }
        if trial_supports_acceptance(trial) {
            let id = trial.id.clone();
            card = place(
                card,
                held,
                Button::new(gpui::ElementId::Name(["accept-", &id].concat().into()))
                    .label(labels::ROOM_ACCEPT_NEW)
                    .disabled(page.data.busy)
                    .on_click(cx.listener(move |page, _, _, cx| page.accept_room_trial(id.clone(), None, cx))),
            );
            for item in data.work.iter().filter(|item| item.room == room) {
                let trial_id = trial.id.clone();
                let item_id = item.id.clone();
                card = place(
                    card.child(labels::ROOM_ACCEPT_REVISION),
                    held,
                    Button::new(gpui::ElementId::Name(
                        ["revision-", &trial_id, "-", &item_id].concat().into(),
                    ))
                    .label(labels::floor_revision(&item.id, item.current_revision))
                    .disabled(page.data.busy)
                    .on_click(cx.listener(move |page, _, _, cx| {
                        page.accept_room_trial(trial_id.clone(), Some(item_id.clone()), cx)
                    })),
                );
            }
        }
        trials = trials.child(card);
    }
    if count == 0 {
        trials = trials.child(library::muted(labels::ROOM_NO_TRIALS, cx));
    }
    if page.data.failed {
        trials = trials.child(
            div()
                .text_color(cx.theme().danger)
                .child(labels::ROOM_ACTION_FAILED),
        );
    }
    view.child(library::section(labels::ROOM_TRIALS, None::<Div>, trials, cx))
}

fn render_readiness(mut card: Div, page: &WorkshopPage, trial: &TrialRow) -> Div {
    if let Some(result) = page.data.readiness.get(&trial.id) {
        match result {
            Err(()) => card = card.child(labels::ROOM_READINESS_FAILED),
            Ok(report) => {
                card = card.child(labels::ROOM_SATISFIED);
                for check in &report.satisfied {
                    card = card.child(labels::readiness_check(check));
                }
                card = card.child(labels::ROOM_MISSING);
                for missing in &report.missing {
                    card = card.child(labels::missing_input(missing));
                }
            }
        }
    }
    card
}

fn render_patches(
    view: Div,
    room: WorkshopRoom,
    page: &WorkshopPage,
    data: &WorkshopData,
    held: &mut Option<Vec<gpui::AnyElement>>,
    cx: &mut Context<WorkshopPage>,
) -> Div {
    if room != WorkshopRoom::Context
        && matches!(&data.patches, Ok(patches) if !patches.iter().any(|patch| patch.room == room && (patch.status == ProjectPatchStatus::Proposed || page.data.patch_errors.contains_key(&patch.id))))
    {
        return view;
    }
    let heading = if room == WorkshopRoom::Context {
        labels::ROOM_PROJECT_PROPOSALS
    } else {
        labels::ROOM_PATCHES
    };
    let mut items = div().flex().flex_col().gap_3();
    match &data.patches {
        Err(()) => {
            items = items.child(
                div()
                    .text_color(cx.theme().danger)
                    .child(labels::ROOM_PATCHES_FAILED),
            )
        }
        Ok(patches) => {
            let mut count = 0;
            for patch in patches.iter().filter(|patch| {
                patch.room == room
                    && (patch.status == ProjectPatchStatus::Proposed || page.data.patch_errors.contains_key(&patch.id))
            }) {
                count += 1;
                let project = data
                    .projects
                    .iter()
                    .find(|project| project.id == patch.project_id)
                    .map_or(patch.project_id.as_str(), |project| project.name.as_str());
                let mut card = div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(project.to_owned())
                    .child(labels::ROOM_PATCH_RATIONALE)
                    .child(patch.rationale.clone())
                    .child(labels::ROOM_PATCH_DETAILS);
                match serde_json::to_string_pretty(&patch.patch) {
                    Ok(details) => card = card.child(details),
                    Err(_) => card = card.child(labels::ROOM_PAYLOAD_UNAVAILABLE),
                }
                if let Some(error) = page.data.patch_errors.get(&patch.id) {
                    card = card.child(error.clone());
                }
                if let Some(reason) = &patch.reason {
                    card = card.child(reason.clone());
                }
                if patch.status == ProjectPatchStatus::Proposed {
                    let id = patch.id;
                    let busy = page.data.patch_busy.is_some();
                    if page.data.patch_confirmation == Some(id) {
                        card = place(
                            card.child(labels::room_patch_confirmation(project)),
                            held,
                            Button::new(gpui::ElementId::Name(
                                ["patch-confirm-", &id.to_string()].concat().into(),
                            ))
                            .label(labels::ROOM_CONFIRM)
                            .outline()
                            .disabled(busy)
                            .on_click(cx.listener(move |page, _, _, cx| page.submit_project_patch(id, true, cx))),
                        );
                        card = place(
                            card,
                            held,
                            Button::new(gpui::ElementId::Name(
                                ["patch-cancel-", &id.to_string()].concat().into(),
                            ))
                            .label(labels::ROOM_CANCEL)
                            .disabled(busy)
                            .on_click(cx.listener(|page, _, _, cx| {
                                page.data.patch_confirmation = None;
                                cx.notify();
                            })),
                        );
                    } else {
                        card = place(
                            card,
                            held,
                            Button::new(gpui::ElementId::Name(
                                ["patch-approve-", &id.to_string()].concat().into(),
                            ))
                            .label(labels::ROOM_PATCH_APPROVE)
                            .disabled(busy)
                            .on_click(cx.listener(move |page, _, _, cx| {
                                page.data.patch_confirmation = Some(id);
                                cx.notify();
                            })),
                        );
                    }
                    card = place(
                        card,
                        held,
                        Button::new(gpui::ElementId::Name(
                            ["patch-dismiss-", &id.to_string()].concat().into(),
                        ))
                        .label(labels::ROOM_PATCH_DISMISS)
                        .disabled(busy)
                        .on_click(cx.listener(move |page, _, _, cx| page.submit_project_patch(id, false, cx))),
                    );
                }
                items = items.child(card);
            }
            if count == 0 && room == WorkshopRoom::Context {
                items = items.child(library::muted(labels::ROOM_NO_PROJECT_PROPOSALS, cx));
            }
        }
    }
    view.child(library::section(heading, None::<Div>, items, cx))
}

fn render_links(
    view: Div,
    room: WorkshopRoom,
    page: &WorkshopPage,
    data: &WorkshopData,
    held: &mut Option<Vec<gpui::AnyElement>>,
    cx: &mut Context<WorkshopPage>,
) -> Div {
    if !data.links.iter().any(|link| {
        !link.detached
            && data
                .work
                .iter()
                .any(|item| item.room == room && item.id == link.work_item_id)
    }) {
        return view;
    }
    let mut rows = div().flex().flex_col().gap_3();
    for link in data.links.iter().filter(|link| !link.detached) {
        let Some(linked_item) = data
            .work
            .iter()
            .find(|item| item.room == room && item.id == link.work_item_id)
        else {
            continue;
        };
        let project = data
            .projects
            .iter()
            .find(|project| project.id == link.project_id)
            .map_or(link.project_id.as_str(), |project| project.name.as_str());
        let pending = link.pending_revision.is_some();
        let mut row = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(project.to_owned())
            .child(match link.mode {
                LinkMode::Linked => labels::ROOM_LINKED,
                LinkMode::Copied => labels::ROOM_COPIED,
            })
            .child(labels::project_link_status(
                &link.work_item_id,
                link.last_applied_revision,
                linked_item.current_revision,
            ));
        if let Some(revision) = link.pending_revision {
            row = row
                .child(labels::room_pending_revision(revision))
                .child(labels::ROOM_PENDING);
            if let Some(reason) = &link.pending_reason {
                row = row.child(labels::apply_failure_reason(reason).to_owned());
            }
        }
        for item in data
            .work
            .iter()
            .filter(|item| item.room == room && link.mode == LinkMode::Linked)
        {
            let id = link.id.clone();
            let item_id = item.id.clone();
            let revision = item.current_revision;
            row = place(
                row.child(labels::ROOM_SWITCH),
                held,
                Button::new(gpui::ElementId::Name(["switch-", &id, "-", &item_id].concat().into()))
                    .label(labels::floor_revision(&item.id, revision))
                    .disabled(pending || page.data.busy)
                    .on_click(cx.listener(move |page, _, _, cx| {
                        page.switch_room_work(id.clone(), item_id.clone(), revision, cx)
                    })),
            );
        }
        rows = rows.child(row);
    }
    view.child(library::section(labels::ROOM_LINKS, None::<Div>, rows, cx))
}

impl WorkshopPage {
    fn submit_project_patch(&mut self, patch_id: uuid::Uuid, approve: bool, cx: &mut Context<Self>) {
        let Some(domains) = self.data.domains.clone() else {
            return;
        };
        let Some(service) = domains.workshop.clone() else {
            self.data
                .patch_errors
                .insert(patch_id, labels::ROOM_PATCH_FAILED.to_owned());
            cx.notify();
            return;
        };
        self.data.patch_busy = Some(patch_id);
        self.data.patch_errors.remove(&patch_id);
        let task = domains.runtime.spawn(async move {
            if approve {
                service
                    .approve_project_patch(ApproveProjectPatchInput { patch_id })
                    .await
                    .map(|_| ())
                    .map_err(|error| error.to_string())
            } else {
                service
                    .dismiss_project_patch(DismissProjectPatchInput { patch_id })
                    .await
                    .map(|_| ())
                    .map_err(|error| error.to_string())
            }
        });
        cx.spawn(async move |weak, cx| {
            let result = task
                .await
                .unwrap_or_else(|_| Err(labels::ROOM_PATCH_FAILED.to_owned()));
            let _ = weak.update(cx, |page, cx| {
                page.data.patch_busy = None;
                page.data.patch_confirmation = None;
                if let Err(error) = result {
                    page.data.patch_errors.insert(patch_id, error);
                }
                page.refresh_floor_after_write(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn unlink_room_work(&mut self, id: String, cx: &mut Context<Self>) {
        let Ok(link_id) = uuid::Uuid::parse_str(&id) else {
            return;
        };
        let Some(domains) = self.data.domains.clone() else {
            return;
        };
        let Some(service) = domains.workshop.clone() else {
            self.data.failed = true;
            cx.notify();
            return;
        };
        self.data.busy = true;
        let task = domains.runtime.spawn(async move {
            service
                .unlink_work(UnlinkWorkInput { link_id })
                .await
                .map(|_| ())
                .map_err(|_| ())
        });
        self.finish_room_action(task, cx);
    }

    fn switch_room_work(&mut self, id: String, item: String, revision: i64, cx: &mut Context<Self>) {
        let (Ok(link_id), Ok(work_item_id)) = (uuid::Uuid::parse_str(&id), uuid::Uuid::parse_str(&item)) else {
            return;
        };
        let Some(domains) = self.data.domains.clone() else {
            return;
        };
        let Some(service) = domains.workshop.clone() else {
            self.data.failed = true;
            cx.notify();
            return;
        };
        self.data.busy = true;
        let task = domains.runtime.spawn(async move {
            service
                .switch_work(SwitchWorkInput {
                    link_id,
                    work_item_id,
                    revision,
                })
                .await
                .map(|_| ())
                .map_err(|_| ())
        });
        self.finish_room_action(task, cx);
    }

    pub(super) fn run_room_trial(&mut self, id: String, cx: &mut Context<Self>) {
        let Ok(trial_id) = uuid::Uuid::parse_str(&id) else {
            return;
        };
        let Some(domains) = self.data.domains.clone() else {
            return;
        };
        let Some(service) = domains.workshop.clone() else {
            self.data.failed = true;
            cx.notify();
            return;
        };
        self.data.busy = true;
        let task = domains.runtime.spawn(async move {
            service
                .run_trial(RunTrialInput { trial_id })
                .await
                .map(|_| ())
                .map_err(|_| ())
        });
        self.finish_room_action(task, cx);
    }

    pub(super) fn accept_room_trial(&mut self, id: String, item: Option<String>, cx: &mut Context<Self>) {
        let Ok(trial_id) = uuid::Uuid::parse_str(&id) else {
            return;
        };
        let work_item_id = match item {
            Some(id) => match uuid::Uuid::parse_str(&id) {
                Ok(id) => Some(id),
                Err(_) => return,
            },
            None => None,
        };
        let Some(domains) = self.data.domains.clone() else {
            return;
        };
        let Some(service) = domains.workshop.clone() else {
            self.data.failed = true;
            cx.notify();
            return;
        };
        self.data.busy = true;
        let task = domains.runtime.spawn(async move {
            service
                .accept_workshop_trial(AcceptWorkshopTrialInput { trial_id, work_item_id })
                .await
                .map(|_| ())
                .map_err(|_| ())
        });
        self.finish_room_action(task, cx);
    }

    fn finish_room_action(&mut self, task: tokio::task::JoinHandle<Result<(), ()>>, cx: &mut Context<Self>) {
        cx.spawn(async move |weak, cx| {
            let ok = matches!(task.await, Ok(Ok(())));
            let _ = weak.update(cx, |page, cx| {
                page.data.busy = false;
                page.data.failed = !ok;
                if ok {
                    page.refresh_floor_after_write(cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn check_room_readiness(&mut self, trial: TrialRow, cx: &mut Context<Self>) {
        let Some(domains) = self.data.domains.clone() else {
            return;
        };
        let payload = trial.payload;
        let trial_id = trial.id;
        let requests = domains.requests.clone();
        let task = domains.runtime.spawn(async move {
            dispatch_check_workshop_readiness(
                &requests,
                CheckWorkshopReadinessInput {
                    payload,
                    source: trial.source,
                    baseline: trial.baseline,
                },
            )
            .await
            .map(|output| output.report)
            .map_err(|_| ())
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await.unwrap_or(Err(()));
            let _ = weak.update(cx, |page, cx| {
                page.data.readiness.insert(trial_id, result);
                cx.notify();
            });
        })
        .detach();
    }
}

fn room_heading(room: WorkshopRoom) -> &'static str {
    match room {
        WorkshopRoom::Stages => labels::ROOM_YOUR_STAGES,
        WorkshopRoom::Tasks => labels::ROOM_YOUR_ROUTINES,
        WorkshopRoom::Build => labels::ROOM_YOUR_ROUTINES,
        WorkshopRoom::Context => labels::ROOM_YOUR_CONTEXT,
        WorkshopRoom::Terrain => labels::ROOM_YOUR_RULES,
    }
}

fn machine_name(machine: &aves::auth::MachineIssuerId, data: &WorkshopData) -> String {
    let key = machine.to_string();
    match &data.machine_status {
        Ok(status) if status.transport_identity == *machine => status.inventory.local.name.clone(),
        Ok(status) if status.peers.admitted_remote_machines.contains(&key) => labels::ROOM_TERRAIN_ADMITTED.to_owned(),
        Ok(_) => labels::ROOM_TERRAIN_MISSING.to_owned(),
        Err(()) => labels::ROOM_TERRAIN_MACHINE_UNKNOWN.to_owned(),
    }
}

fn payload_name(value: &RoomPayload, data: &WorkshopData) -> String {
    match value {
        RoomPayload::Stages(payload) => payload.name.clone(),
        RoomPayload::Tasks(payload) => payload.name.clone(),
        RoomPayload::Build(payload) => payload.name.clone(),
        RoomPayload::Terrain(payload) => machine_name(&payload.machine, data),
    }
}

fn payload_summary(value: &RoomPayload, data: &WorkshopData, cx: &mut Context<WorkshopPage>) -> Div {
    let summary = div().flex().flex_col().gap_2();
    match value {
        // Each phase on the shared stage line, its flow ending in its gate.
        RoomPayload::Stages(payload) => {
            let mut summary = summary.child(theme::section_heading(payload_name(value, data)));
            for (index, stage) in payload.stages.iter().enumerate() {
                summary = summary.child(
                    div()
                        .id(("payload-stage", index))
                        .child(super::stages_room::stage_diagram(
                            &stage.child.graph.root,
                            &stage.gate,
                            cx,
                        )),
                );
            }
            summary
        }
        RoomPayload::Tasks(payload) => summary
            .child(theme::section_heading(payload.name.clone()))
            .child(super::stages_room::stage_graph(&payload.definition.graph.root, cx)),
        RoomPayload::Build(payload) => summary.child(theme::section_heading(payload.name.clone())),
        RoomPayload::Terrain(payload) => summary
            .child(theme::ticket_heading(labels::ROOM_MACHINE))
            .child(
                div()
                    .border_1()
                    .border_color(cx.theme().border)
                    .p_3()
                    .child(machine_name(&payload.machine, data))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(payload.machine.to_string()),
                    )
                    .child(match payload.scope {
                        TerrainScope::Stages => labels::ROOM_SCOPE_STAGES,
                        TerrainScope::Tasks => labels::ROOM_SCOPE_ROUTINES,
                        TerrainScope::StagesAndTasks => labels::ROOM_SCOPE_BOTH,
                    }),
            )
            .child(labels::ROOM_TERRAIN_UNAVAILABLE),
    }
}
