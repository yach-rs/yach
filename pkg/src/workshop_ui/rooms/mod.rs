use aves::flow::{FlowExecutionStatus, FlowInvocationKind, GraphNode};
use gpui::prelude::FluentBuilder as _;
use gpui::{AppContext as _, Context, Div, ParentElement as _, Styled as _, Window, div, px, relative, rems};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _,
    button::ButtonVariants as _,
    input::{Input, InputState},
};

use crate::application_ui::{components::Button, labels::workshop as labels, theme};
use crate::gate::GatePolicySelection;
use crate::publishing::{CredentialFact, UnavailableReason};
use crate::user::WorkshopRoom;
use crate::workshop::{
    AcceptWorkshopTrialInput, AppliedTarget, ApproveProjectPatchInput, CheckWorkshopReadinessInput, ComparisonOutcome,
    CopyWorkInput, DismissProjectPatchInput, LinkMode, LinkWorkInput, MissingInput, ProjectPatchStatus, ReadinessCheck,
    RoomPayload, RunTrialInput, SwitchWorkInput, TerrainScope, TrialRow, TrialStatus, UnlinkWorkInput,
    dispatch_check_workshop_readiness, trial_supports_acceptance,
};

use super::{WorkshopPage, floor::FloorData};

fn comparison_label(outcome: ComparisonOutcome) -> &'static str {
    match outcome {
        ComparisonOutcome::Supports => labels::ROOM_COMPARISON_SUPPORTS,
        ComparisonOutcome::DoesNotSupport => labels::ROOM_COMPARISON_DOES_NOT_SUPPORT,
        ComparisonOutcome::Inconclusive => labels::FLYOVER_INCONCLUSIVE,
    }
}

#[derive(Clone)]
pub(super) struct LinkChoice {
    item: String,
    revision: i64,
    copy: bool,
    project: Option<String>,
}

pub(super) fn render(
    room: WorkshopRoom,
    page: &mut WorkshopPage,
    window: &mut Window,
    cx: &mut Context<WorkshopPage>,
) -> Div {
    let view = div().flex().flex_col().gap_4();
    let data = match page.floor.data.clone() {
        None => {
            let view = view.child(labels::FLOOR_LOADING);
            return if room == WorkshopRoom::Context {
                render_refined_context(view, page, cx)
            } else {
                view
            };
        }
        Some(Err(())) => {
            let view = view.child(labels::FLOOR_FAILED);
            return if room == WorkshopRoom::Context {
                render_refined_context(view, page, cx)
            } else {
                view
            };
        }
        Some(Ok(data)) => data,
    };
    let view = render_accepted(view, room, page, &data, window.bounds().size.width.as_f32() < 900.0, cx);
    let view = render_link_confirmation(view, page, &data, cx);
    let view = if room == WorkshopRoom::Context {
        view
    } else {
        render_patches(view, room, page, &data, cx)
    };
    let view = render_links(view, room, page, &data, cx);
    render_intents(view, room, page, &data, window, cx)
}

fn render_refined_context(view: Div, page: &WorkshopPage, cx: &mut Context<WorkshopPage>) -> Div {
    let mut selector = div().flex().flex_wrap().gap_2();
    let mut selected_context = None;
    for (index, (id, name, context, _)) in page.refined_projects.iter().enumerate() {
        let selected = page
            .refined_project
            .as_ref()
            .map_or(index == 0, |current| current == id);
        if selected {
            selected_context = Some(context.clone());
        }
        let project_id = id.clone();
        let button = Button::new(("refined-project", index))
            .label(name.clone())
            .outline()
            .on_click(cx.listener(move |page, _, _, cx| page.select_refined_project(project_id.clone(), cx)));
        selector = selector.child(if selected { button.primary() } else { button });
    }
    view.child(
        div()
            .flex()
            .flex_col()
            .gap_3()
            .pt_3()
            .child(selector)
            .children(selected_context),
    )
}

fn render_accepted(
    view: Div,
    room: WorkshopRoom,
    page: &WorkshopPage,
    data: &FloorData,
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
            .child(theme::section_heading(room_heading(room)))
            .child(labels::ROOM_NO_WORK);
        return if room == WorkshopRoom::Context {
            let proposals = render_patches(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .flex_1()
                    .min_w_0()
                    .when(!narrow, |panel| {
                        panel.pl_4().border_l_1().border_color(cx.theme().border)
                    }),
                room,
                page,
                data,
                cx,
            );
            view.child(
                div()
                    .flex()
                    .when(narrow, |layout| layout.flex_col())
                    .gap_4()
                    .child(render_refined_context(empty, page, cx))
                    .child(proposals),
            )
        } else if room == WorkshopRoom::Terrain {
            view.child(
                div()
                    .flex()
                    .when(narrow, |layout| layout.flex_col())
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
        .child(theme::section_heading(room_heading(room)));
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
    let mut actions = div().flex().flex_wrap().gap_2();
    for copy in [false, true] {
        let choice = LinkChoice {
            item: selected.id.clone(),
            revision: selected.current_revision,
            copy,
            project: None,
        };
        let id = [if copy { "copy-" } else { "link-" }, &selected.id].concat();
        actions = actions.child(
            Button::new(gpui::ElementId::Name(id.into()))
                .label(if copy { labels::ROOM_COPY } else { labels::ROOM_LINK })
                .on_click(cx.listener(move |page, _, _, cx| {
                    page.room_link = Some(choice.clone());
                    cx.notify();
                })),
        );
    }
    let card = card.child(actions);
    let mut layout = div()
        .flex()
        .when(narrow, |layout| layout.flex_col())
        .gap_4();
    if room == WorkshopRoom::Context {
        let proposals = render_patches(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .flex_1()
                .min_w_0()
                .when(!narrow, |panel| {
                    panel.pl_4().border_l_1().border_color(cx.theme().border)
                }),
            room,
            page,
            data,
            cx,
        );
        layout = layout
            .child(render_refined_context(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .flex_1()
                    .min_w_0()
                    .child(rail)
                    .child(
                        div()
                            .border_1()
                            .rounded(px(4.0))
                            .border_color(cx.theme().border)
                            .p_3()
                            .child(card),
                    ),
                page,
                cx,
            ))
            .child(proposals);
        return view.child(layout);
    } else if room == WorkshopRoom::Terrain {
        let map = render_terrain_map(page, cx);
        layout = layout.child(map).child(
            div()
                .flex()
                .flex_col()
                .gap_3()
                .flex_1()
                .min_w_0()
                .when(!narrow, |panel| {
                    panel.pl_4().border_l_1().border_color(cx.theme().border)
                })
                .child(rail)
                .child(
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
            WorkshopRoom::Publication => labels::ROOM_PUSHER_PERMISSIONS,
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
                    projects = match &payload.gate {
                        GatePolicySelection::UserOpen => projects.child(labels::ROOM_GATE_USER),
                        GatePolicySelection::Quorum { policy_id } => projects
                            .child(labels::ROOM_GATE_QUORUM)
                            .child(policy_id.clone()),
                    };
                    for id in &payload.permission_set_ids {
                        projects = projects.child(id.clone());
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
                            TerrainScope::Tasks => labels::ROOM_SCOPE_TASKS,
                            TerrainScope::StagesAndTasks => labels::ROOM_SCOPE_BOTH,
                        });
                }
                RoomPayload::Publication(_) => projects = render_publication_facts(projects, data, &selected.id),
                _ => {}
            }
        }
        for link in data
            .links
            .iter()
            .filter(|link| room != WorkshopRoom::Publication && !link.detached && link.work_item_id == selected.id)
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

fn render_publication_facts(mut view: Div, data: &FloorData, item_id: &str) -> Div {
    let links: Vec<_> = data
        .links
        .iter()
        .filter(|link| !link.detached && link.work_item_id == item_id)
        .collect();
    if links.is_empty() {
        return view.child(labels::ROOM_PUBLICATION_NOT_LINKED);
    }
    for link in links {
        let project = data
            .projects
            .iter()
            .find(|project| project.id == link.project_id)
            .map_or(link.project_id.as_str(), |project| project.name.as_str());
        view = view.child(project.to_owned());
        let Some(AppliedTarget::Publication { profile_id }) = &link.target else {
            view = view.child(labels::ROOM_PUBLICATION_NOT_APPLIED);
            continue;
        };
        let Some(Ok(facts)) = data.publication_facts.get(&link.project_id) else {
            view = view.child(labels::ROOM_PERMISSIONS_UNAVAILABLE);
            continue;
        };
        let Some((name, fact)) = facts
            .iter()
            .find(|(_, fact)| fact.profile_id == *profile_id)
        else {
            view = view.child(labels::ROOM_PERMISSIONS_UNAVAILABLE);
            continue;
        };
        view = view.child(name.clone()).child(fact.provider.clone());
        view = match &fact.credential {
            CredentialFact::NotRequired => view.child(labels::REFINED_CREDENTIAL_NOT_REQUIRED),
            CredentialFact::Missing => view.child(labels::REFINED_CREDENTIAL_MISSING),
            CredentialFact::Present {
                granted,
                origin_matches,
            } => view
                .child(labels::REFINED_CREDENTIAL_PRESENT)
                .child(if *granted {
                    labels::ROOM_PUBLICATION_GRANTED
                } else {
                    labels::ROOM_PUBLICATION_NOT_GRANTED
                })
                .child(if *origin_matches {
                    labels::ROOM_PUBLICATION_ORIGIN_MATCH
                } else {
                    labels::ROOM_PUBLICATION_ORIGIN_MISMATCH
                }),
        };
        if matches!(&fact.unavailable, Some(UnavailableReason::SharingNotEnabled)) {
            view = view.child(labels::ROOM_PUBLICATION_SHARING_UNAVAILABLE);
        }
        view = view.child(labels::ROOM_PUBLICATION_CONFIGURATION_ONLY);
    }
    view
}

fn room_rule(cx: &Context<WorkshopPage>) -> Div {
    div().w_full().border_t_1().border_color(cx.theme().border)
}

fn render_task_jobs(mut panel: Div, data: &FloorData, item_id: &str, cx: &Context<WorkshopPage>) -> Div {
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
        panel = panel.child(labels::ROOM_TASK_NOT_ADOPTED);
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
    for (index, (id, name, _, _)) in page.refined_projects.iter().enumerate() {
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
    map = map.child(selector).child(
        Button::new("refined-pair-machine")
            .label(labels::REFINED_OPEN_MACHINES)
            .ghost()
            .on_click(cx.listener(|_, _, _, cx| cx.emit(super::WorkshopPageEvent::OpenMachinesSettings))),
    );
    let selected = page
        .refined_projects
        .iter()
        .enumerate()
        .find(|(index, (id, _, _, _))| {
            page.refined_project
                .as_ref()
                .map_or(*index == 0, |current| current == id)
        });
    if let Some((_, (_, _, _, terrain))) = selected {
        map = map.child(terrain.clone());
    } else {
        map = map.child(labels::ROOM_TERRAIN_PROJECT_UNAVAILABLE);
    }
    map
}

fn render_link_confirmation(
    mut view: Div,
    page: &WorkshopPage,
    data: &FloorData,
    cx: &mut Context<WorkshopPage>,
) -> Div {
    if let Some(choice) = &page.room_link {
        let mut selection = div().flex().flex_col().gap_2();
        if let Some(id) = &choice.project {
            if let Some(project) = data.projects.iter().find(|project| &project.id == id) {
                selection = selection
                    .child(labels::room_confirm_link(
                        &project.name,
                        &choice.item,
                        choice.revision,
                        choice.copy,
                    ))
                    .child(
                        Button::new("room-link-confirm")
                            .label(labels::ROOM_CONFIRM)
                            .primary()
                            .disabled(page.floor.busy)
                            .on_click(cx.listener(|page, _, _, cx| page.confirm_room_link(cx))),
                    );
            }
        } else {
            selection = selection.child(labels::ROOM_SELECT_PROJECT);
            for project in &data.projects {
                let id = project.id.clone();
                selection = selection.child(
                    Button::new(gpui::ElementId::Name(["choose-project-", &id].concat().into()))
                        .label(project.name.clone())
                        .on_click(cx.listener(move |page, _, _, cx| {
                            if let Some(choice) = &mut page.room_link {
                                choice.project = Some(id.clone());
                            }
                            cx.notify();
                        })),
                );
            }
        }
        view = view.child(
            selection.child(
                Button::new("room-link-cancel")
                    .label(labels::ROOM_CANCEL)
                    .on_click(cx.listener(|page, _, _, cx| {
                        page.room_link = None;
                        cx.notify();
                    })),
            ),
        );
    }
    view
}

fn render_intents(
    mut view: Div,
    room: WorkshopRoom,
    page: &mut WorkshopPage,
    data: &FloorData,
    window: &mut Window,
    cx: &mut Context<WorkshopPage>,
) -> Div {
    view = view.child(theme::ticket_heading(labels::ROOM_INTENTS));
    let input = page
        .floor
        .input
        .get_or_insert_with(|| cx.new(|cx| InputState::new(window, cx)))
        .clone();
    view = view.child(
        div()
            .flex()
            .items_center()
            .gap_2()
            .w_full()
            .max_w(rems(42.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(Input::new(&input).aria_label(labels::FLOOR_OBJECTIVE)),
            )
            .child(
                Button::new("room-start")
                    .label(labels::FLOOR_START_INTENT)
                    .primary()
                    .disabled(page.floor.busy)
                    .on_click(cx.listener(move |page, _, _, cx| {
                        page.floor.room = room;
                        page.start_floor_intent(None, cx);
                    })),
            ),
    );
    if page.floor.failed {
        view = view.child(labels::ROOM_ACTION_FAILED);
    }
    render_trials(view, room, page, data, cx)
}

fn render_trials(
    mut view: Div,
    room: WorkshopRoom,
    page: &WorkshopPage,
    data: &FloorData,
    cx: &mut Context<WorkshopPage>,
) -> Div {
    let mut count = 0;
    for intent in data.intents.iter().filter(|intent| intent.room == room) {
        count += 1;
        let mut card = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(intent.objective.clone());
        for trial in data
            .trials
            .iter()
            .filter(|trial| trial.intent_id == intent.id)
        {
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
            if trial
                .result
                .as_ref()
                .and_then(|result| result.get("intentionally_no_publish"))
                .and_then(serde_json::Value::as_bool)
                == Some(true)
            {
                card = card.child(labels::ROOM_NO_PUBLISH);
            }
            if trial
                .result
                .as_ref()
                .and_then(|result| result.get("baseline_missing"))
                .is_some_and(|value| !value.is_null())
            {
                card = card.child(labels::READINESS_BASELINE_UNAVAILABLE);
            }
            let selected = trial.clone();
            card = card.child(
                Button::new(gpui::ElementId::Name(trial.id.clone().into()))
                    .label(labels::ROOM_CHECK_READINESS)
                    .outline()
                    .on_click(cx.listener(move |page, _, _, cx| page.check_room_readiness(selected.clone(), cx))),
            );
            card = render_readiness(card, page, trial);
            if trial.status == TrialStatus::Pending {
                let id = trial.id.clone();
                card = card.child(
                    Button::new(gpui::ElementId::Name(["run-", &id].concat().into()))
                        .label(labels::ROOM_RUN)
                        .disabled(page.floor.busy)
                        .on_click(cx.listener(move |page, _, _, cx| page.run_room_trial(id.clone(), cx))),
                );
            }
            if trial_supports_acceptance(trial) {
                let id = trial.id.clone();
                card = card.child(
                    Button::new(gpui::ElementId::Name(["accept-", &id].concat().into()))
                        .label(labels::ROOM_ACCEPT_NEW)
                        .disabled(page.floor.busy)
                        .on_click(cx.listener(move |page, _, _, cx| page.accept_room_trial(id.clone(), None, cx))),
                );
                for item in data.work.iter().filter(|item| item.room == room) {
                    let trial_id = trial.id.clone();
                    let item_id = item.id.clone();
                    card = card.child(labels::ROOM_ACCEPT_REVISION).child(
                        Button::new(gpui::ElementId::Name(
                            ["revision-", &trial_id, "-", &item_id].concat().into(),
                        ))
                        .label(labels::floor_revision(&item.id, item.current_revision))
                        .disabled(page.floor.busy)
                        .on_click(cx.listener(move |page, _, _, cx| {
                            page.accept_room_trial(trial_id.clone(), Some(item_id.clone()), cx)
                        })),
                    );
                }
            }
        }
        view = view.child(card);
    }
    if count == 0 {
        view = view.child(labels::ROOM_NO_INTENTS);
    }
    view
}

fn render_readiness(mut card: Div, page: &WorkshopPage, trial: &TrialRow) -> Div {
    if let Some(result) = page.floor.readiness.get(&trial.id) {
        match result {
            Err(()) => card = card.child(labels::ROOM_READINESS_FAILED),
            Ok(report) => {
                card = card.child(labels::ROOM_SATISFIED);
                for check in &report.satisfied {
                    card = card.child(check.label());
                    if let ReadinessCheck::Knowledge { id } = check {
                        card = card.child(id.clone());
                    }
                }
                card = card.child(labels::ROOM_MISSING);
                for missing in &report.missing {
                    card = card.child(missing.label());
                    match missing {
                        MissingInput::Knowledge { id } => card = card.child(id.clone()),
                        MissingInput::PublicationSettings { detail: Some(detail) } => card = card.child(detail.clone()),
                        _ => {}
                    }
                }
            }
        }
    }
    card
}

fn render_patches(
    mut view: Div,
    room: WorkshopRoom,
    page: &WorkshopPage,
    data: &FloorData,
    cx: &mut Context<WorkshopPage>,
) -> Div {
    if room != WorkshopRoom::Context
        && matches!(&data.patches, Ok(patches) if !patches.iter().any(|patch| patch.room == room && (patch.status == ProjectPatchStatus::Proposed || page.floor.patch_errors.contains_key(&patch.id))))
    {
        return view;
    }
    view = view.child(theme::section_heading(if room == WorkshopRoom::Context {
        labels::ROOM_PROJECT_PROPOSALS
    } else {
        labels::ROOM_PATCHES
    }));
    match &data.patches {
        Err(()) => view = view.child(labels::ROOM_PATCHES_FAILED),
        Ok(patches) => {
            let mut count = 0;
            for patch in patches.iter().filter(|patch| {
                patch.room == room
                    && (patch.status == ProjectPatchStatus::Proposed || page.floor.patch_errors.contains_key(&patch.id))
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
                if let Some(error) = page.floor.patch_errors.get(&patch.id) {
                    card = card.child(error.clone());
                }
                if let Some(reason) = &patch.reason {
                    card = card.child(reason.clone());
                }
                if patch.status == ProjectPatchStatus::Proposed {
                    let id = patch.id;
                    let busy = page.floor.patch_busy.is_some();
                    if page.floor.patch_confirmation == Some(id) {
                        card = card
                            .child(labels::room_patch_confirmation(project))
                            .child(
                                Button::new(gpui::ElementId::Name(
                                    ["patch-confirm-", &id.to_string()].concat().into(),
                                ))
                                .label(labels::ROOM_CONFIRM)
                                .primary()
                                .disabled(busy)
                                .on_click(cx.listener(move |page, _, _, cx| page.submit_project_patch(id, true, cx))),
                            )
                            .child(
                                Button::new(gpui::ElementId::Name(
                                    ["patch-cancel-", &id.to_string()].concat().into(),
                                ))
                                .label(labels::ROOM_CANCEL)
                                .disabled(busy)
                                .on_click(cx.listener(|page, _, _, cx| {
                                    page.floor.patch_confirmation = None;
                                    cx.notify();
                                })),
                            );
                    } else {
                        card = card.child(
                            Button::new(gpui::ElementId::Name(
                                ["patch-approve-", &id.to_string()].concat().into(),
                            ))
                            .label(labels::ROOM_PATCH_APPROVE)
                            .disabled(busy)
                            .on_click(cx.listener(move |page, _, _, cx| {
                                page.floor.patch_confirmation = Some(id);
                                cx.notify();
                            })),
                        );
                    }
                    card = card.child(
                        Button::new(gpui::ElementId::Name(
                            ["patch-dismiss-", &id.to_string()].concat().into(),
                        ))
                        .label(labels::ROOM_PATCH_DISMISS)
                        .disabled(busy)
                        .on_click(cx.listener(move |page, _, _, cx| page.submit_project_patch(id, false, cx))),
                    );
                }
                view = view.child(card);
            }
            if count == 0 && room == WorkshopRoom::Context {
                view = view.child(labels::ROOM_NO_PROJECT_PROPOSALS);
            }
        }
    }
    view
}

fn render_links(
    mut view: Div,
    room: WorkshopRoom,
    page: &WorkshopPage,
    data: &FloorData,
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
    view = view.child(theme::section_heading(labels::ROOM_LINKS));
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
                row = row.child(reason.clone());
            }
        }
        let id = link.id.clone();
        row = row.child(
            Button::new(gpui::ElementId::Name(["unlink-", &id].concat().into()))
                .label(labels::ROOM_UNLINK)
                .disabled(pending || page.floor.busy)
                .on_click(cx.listener(move |page, _, _, cx| page.unlink_room_work(id.clone(), cx))),
        );
        for item in data
            .work
            .iter()
            .filter(|item| item.room == room && link.mode == LinkMode::Linked)
        {
            let id = link.id.clone();
            let item_id = item.id.clone();
            let revision = item.current_revision;
            row = row.child(labels::ROOM_SWITCH).child(
                Button::new(gpui::ElementId::Name(["switch-", &id, "-", &item_id].concat().into()))
                    .label(labels::floor_revision(&item.id, revision))
                    .disabled(pending || page.floor.busy)
                    .on_click(cx.listener(move |page, _, _, cx| {
                        page.switch_room_work(id.clone(), item_id.clone(), revision, cx)
                    })),
            );
        }
        view = view.child(row);
    }
    view
}

impl WorkshopPage {
    fn submit_project_patch(&mut self, patch_id: uuid::Uuid, approve: bool, cx: &mut Context<Self>) {
        let Some(domains) = self.floor.domains.clone() else {
            return;
        };
        let Some(service) = domains.workshop.clone() else {
            self.floor
                .patch_errors
                .insert(patch_id, labels::ROOM_PATCH_FAILED.to_owned());
            cx.notify();
            return;
        };
        self.floor.patch_busy = Some(patch_id);
        self.floor.patch_errors.remove(&patch_id);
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
                page.floor.patch_busy = None;
                page.floor.patch_confirmation = None;
                if let Err(error) = result {
                    page.floor.patch_errors.insert(patch_id, error);
                }
                page.refresh_floor(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn confirm_room_link(&mut self, cx: &mut Context<Self>) {
        let Some(choice) = self.room_link.clone() else { return };
        let (Ok(work_item_id), Some(project_id)) = (uuid::Uuid::parse_str(&choice.item), choice.project) else {
            return;
        };
        let Some(domains) = self.floor.domains.clone() else {
            return;
        };
        let Some(service) = domains.workshop.clone() else {
            self.floor.failed = true;
            cx.notify();
            return;
        };
        self.floor.busy = true;
        let task = domains.runtime.spawn(async move {
            if choice.copy {
                service
                    .copy_work(CopyWorkInput {
                        work_item_id,
                        project_id,
                        revision: choice.revision,
                    })
                    .await
                    .map(|_| ())
                    .map_err(|_| ())
            } else {
                service
                    .link_work(LinkWorkInput {
                        work_item_id,
                        project_id,
                        revision: choice.revision,
                    })
                    .await
                    .map(|_| ())
                    .map_err(|_| ())
            }
        });
        self.finish_room_action(task, cx);
    }

    fn unlink_room_work(&mut self, id: String, cx: &mut Context<Self>) {
        let Ok(link_id) = uuid::Uuid::parse_str(&id) else {
            return;
        };
        let Some(domains) = self.floor.domains.clone() else {
            return;
        };
        let Some(service) = domains.workshop.clone() else {
            self.floor.failed = true;
            cx.notify();
            return;
        };
        self.floor.busy = true;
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
        let Some(domains) = self.floor.domains.clone() else {
            return;
        };
        let Some(service) = domains.workshop.clone() else {
            self.floor.failed = true;
            cx.notify();
            return;
        };
        self.floor.busy = true;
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

    fn run_room_trial(&mut self, id: String, cx: &mut Context<Self>) {
        let Ok(trial_id) = uuid::Uuid::parse_str(&id) else {
            return;
        };
        let Some(domains) = self.floor.domains.clone() else {
            return;
        };
        let Some(service) = domains.workshop.clone() else {
            self.floor.failed = true;
            cx.notify();
            return;
        };
        self.floor.busy = true;
        let task = domains.runtime.spawn(async move {
            service
                .run_trial(RunTrialInput { trial_id })
                .await
                .map(|_| ())
                .map_err(|_| ())
        });
        self.finish_room_action(task, cx);
    }

    fn accept_room_trial(&mut self, id: String, item: Option<String>, cx: &mut Context<Self>) {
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
        let Some(domains) = self.floor.domains.clone() else {
            return;
        };
        let Some(service) = domains.workshop.clone() else {
            self.floor.failed = true;
            cx.notify();
            return;
        };
        self.floor.busy = true;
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
                page.floor.busy = false;
                page.floor.failed = !ok;
                if ok {
                    page.room_link = None;
                    page.refresh_floor(cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn check_room_readiness(&mut self, trial: TrialRow, cx: &mut Context<Self>) {
        let Some(domains) = self.floor.domains.clone() else {
            return;
        };
        let payload = trial.payload;
        let trial_id = trial.id;
        let requests = domains.requests.clone();
        let task = domains.runtime.spawn(async move {
            dispatch_check_workshop_readiness(
                &requests,
                CheckWorkshopReadinessInput {
                    intent_id: trial.intent_id,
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
                page.floor.readiness.insert(trial_id, result);
                cx.notify();
            });
        })
        .detach();
    }
}

fn room_heading(room: WorkshopRoom) -> &'static str {
    match room {
        WorkshopRoom::Stages => labels::ROOM_YOUR_STAGES,
        WorkshopRoom::Tasks => labels::ROOM_YOUR_TASKS,
        WorkshopRoom::Publication => labels::ROOM_YOUR_PUBLICATIONS,
        WorkshopRoom::Context => labels::ROOM_YOUR_CONTEXT,
        WorkshopRoom::Terrain => labels::ROOM_YOUR_RULES,
    }
}

fn machine_name(machine: &aves::auth::MachineIssuerId, data: &FloorData) -> String {
    let key = machine.to_string();
    match &data.machine_status {
        Ok(status) if status.transport_identity == *machine => status.inventory.local.name.clone(),
        Ok(status) if status.peers.admitted_remote_machines.contains(&key) => labels::ROOM_TERRAIN_ADMITTED.to_owned(),
        Ok(_) => labels::ROOM_TERRAIN_MISSING.to_owned(),
        Err(()) => labels::ROOM_TERRAIN_MACHINE_UNKNOWN.to_owned(),
    }
}

fn payload_name(value: &RoomPayload, data: &FloorData) -> String {
    match value {
        RoomPayload::Stages(payload) => payload
            .name
            .clone()
            .unwrap_or_else(|| labels::ROOM_STAGE_UNNAMED.to_owned()),
        RoomPayload::Tasks(payload) => payload.name.clone(),
        RoomPayload::Publication(payload) => payload.destination.clone(),
        RoomPayload::Context(payload) => payload
            .instructions
            .lines()
            .next()
            .filter(|line| !line.is_empty())
            .unwrap_or(labels::ROOM_YOUR_CONTEXT)
            .to_owned(),
        RoomPayload::Terrain(payload) => machine_name(&payload.machine, data),
    }
}

fn graph_view(node: &GraphNode, cx: &mut Context<WorkshopPage>) -> Div {
    let mut view = div().flex().flex_col().gap_2();
    match node {
        GraphNode::Leaf { node } => view.child(
            div()
                .border_1()
                .border_color(cx.theme().border)
                .p_2()
                .child(node.label().to_owned())
                .child(div().child(node.node_kind.as_str().to_owned())),
        ),
        GraphNode::AlwaysSucceed { child } => view
            .child(labels::ROOM_FLOW_ALWAYS)
            .child(graph_view(child, cx)),
        GraphNode::Sequence { children }
        | GraphNode::Selector { children }
        | GraphNode::Fallback { children }
        | GraphNode::Parallel { children, .. } => {
            let heading = match node {
                GraphNode::Sequence { .. } => labels::ROOM_FLOW_SEQUENCE,
                GraphNode::Selector { .. } => labels::ROOM_FLOW_SELECTOR,
                GraphNode::Fallback { .. } => labels::ROOM_FLOW_FALLBACK,
                GraphNode::Parallel { .. } => labels::ROOM_FLOW_PARALLEL,
                _ => unreachable!(),
            };
            view = view.child(heading);
            for (index, child) in children.iter().enumerate() {
                if index > 0 && matches!(node, GraphNode::Sequence { .. }) {
                    view = view.child(
                        div()
                            .ml_4()
                            .h_4()
                            .border_l_1()
                            .border_color(cx.theme().border),
                    );
                }
                view = view.child(graph_view(child, cx));
            }
            view
        }
    }
}

fn payload_summary(value: &RoomPayload, data: &FloorData, cx: &mut Context<WorkshopPage>) -> Div {
    let summary = div().flex().flex_col().gap_2();
    match value {
        RoomPayload::Stages(payload) => summary
            .child(theme::section_heading(payload_name(value, data)))
            .child(graph_view(&payload.child.graph.root, cx))
            .child(
                div()
                    .flex()
                    .justify_center()
                    .child(div().h_4().border_l_1().border_color(cx.theme().border)),
            )
            .child(
                div().flex().justify_center().child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .rounded_full()
                        .border_1()
                        .border_color(cx.theme().border)
                        .px_3()
                        .py_2()
                        .child(
                            Icon::default()
                                .path("icons/diamond.svg")
                                .with_size(px(16.0))
                                .text_color(cx.theme().primary),
                        )
                        .child(match &payload.gate {
                            GatePolicySelection::UserOpen => labels::ROOM_GATE_USER,
                            GatePolicySelection::Quorum { .. } => labels::ROOM_GATE_QUORUM,
                        }),
                ),
            ),
        RoomPayload::Tasks(payload) => summary
            .child(theme::section_heading(payload.name.clone()))
            .child(graph_view(&payload.definition.graph.root, cx)),
        RoomPayload::Publication(payload) => {
            let mut path = summary
                .child(theme::section_heading(payload.destination.clone()))
                .child(
                    div()
                        .border_1()
                        .border_color(cx.theme().border)
                        .p_3()
                        .child(labels::ROOM_PROVIDER)
                        .child(div().child(payload.provider.clone())),
                )
                .child(
                    div()
                        .ml_4()
                        .h_4()
                        .border_l_1()
                        .border_color(cx.theme().border),
                );
            if let Some(action) = payload
                .settings
                .get("action")
                .and_then(serde_json::Value::as_str)
            {
                path = path
                    .child(
                        div()
                            .border_1()
                            .border_color(cx.theme().border)
                            .p_3()
                            .child(labels::ROOM_PUBLICATION_ACTION)
                            .child(div().child(action.to_owned())),
                    )
                    .child(
                        div()
                            .ml_4()
                            .h_4()
                            .border_l_1()
                            .border_color(cx.theme().border),
                    );
            }
            path.child(
                div()
                    .border_1()
                    .border_color(cx.theme().border)
                    .p_3()
                    .child(labels::ROOM_DESTINATION)
                    .child(div().child(payload.destination.clone())),
            )
        }
        RoomPayload::Context(payload) => {
            let mut context = summary
                .child(labels::ROOM_INSTRUCTIONS)
                .child(payload.instructions.clone())
                .child(labels::REFINED_GUIDANCE);
            for guidance in &payload.guidance {
                context = context.child(guidance.clone());
            }
            context = context.child(labels::ROOM_KNOWLEDGE);
            for id in &payload.knowledge_ids {
                context = context.child(id.clone());
            }
            context
        }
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
                        TerrainScope::Tasks => labels::ROOM_SCOPE_TASKS,
                        TerrainScope::StagesAndTasks => labels::ROOM_SCOPE_BOTH,
                    }),
            )
            .child(labels::ROOM_TERRAIN_UNAVAILABLE),
    }
}
