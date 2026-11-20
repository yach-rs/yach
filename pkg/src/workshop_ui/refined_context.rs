use gpui::{Context, Div, ParentElement as _, Render, Styled as _, Task, Window, div};
use gpui_kit::component::button::ButtonVariants as _;
use std::collections::HashMap;

use crate::application_ui::{components::Button, labels::workshop as labels, shell::services::DomainServices, theme};
use crate::project::canvas::{ProjectCanvasContext, ProjectCanvasKnowledgeStatus};
use crate::project::{GetProjectCanvasContextInput, dispatch_get_project_canvas_context};
use crate::user::WorkshopRoom;
use crate::utils::events::YachBroadcast;
use crate::workshop::{
    AppliedTarget, ContextSkillFile, LinkMode, LinkRow, ListWorkshopLinksInput, ListWorkshopWorkInput, RoomPayload,
    TeamEntry, WorkItemRow, compose_context_skill_ids, dispatch_list_workshop_links, dispatch_list_workshop_work,
    read_context_skill, read_context_teams,
};

struct Data {
    context: Result<ProjectCanvasContext, ()>,
    links: Result<Vec<LinkRow>, ()>,
    items: Result<Vec<WorkItemRow>, ()>,
    teams: Result<Vec<TeamEntry>, ()>,
    skills: HashMap<String, Result<Vec<ContextSkillFile>, ()>>,
}

pub(crate) struct RefinedContext {
    data: Option<Result<Data, ()>>,
    project_id: String,
    selected_team: Option<String>,
    domains: DomainServices,
    generation: u64,
    _watch: Task<()>,
}

impl RefinedContext {
    pub(crate) fn new(project_id: String, domains: DomainServices, cx: &mut Context<Self>) -> Self {
        let mut events = domains.subscribe();
        let watch = cx.spawn(async move |weak, cx| {
            loop {
                match events.recv().await {
                    Ok(
                        YachBroadcast::Workshop(_)
                        | YachBroadcast::Project(_)
                        | YachBroadcast::Ticket(_)
                        | YachBroadcast::Knowledge(_),
                    )
                    | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                        if weak
                            .update(cx, |view: &mut Self, cx| view.refresh(cx))
                            .is_err()
                        {
                            break;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    _ => {}
                }
            }
        });
        let mut view = Self {
            data: None,
            project_id,
            selected_team: None,
            domains,
            generation: 0,
            _watch: watch,
        };
        view.refresh(cx);
        view
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        let project_id = self.project_id.clone();
        let selected_team = self.selected_team.clone();
        self.data = None;
        let requests = self.domains.requests.clone();
        let task = self.domains.runtime.spawn(async move {
            let context = dispatch_get_project_canvas_context(
                &requests,
                GetProjectCanvasContextInput {
                    project_id: project_id.clone(),
                },
            )
            .await
            .map(|output| output.context)
            .map_err(|_| ());
            let links = dispatch_list_workshop_links(
                &requests,
                ListWorkshopLinksInput {
                    project_id: Some(project_id),
                    room: Some(WorkshopRoom::Context),
                },
            )
            .await
            .map(|output| output.links)
            .map_err(|_| ());
            let items = dispatch_list_workshop_work(
                &requests,
                ListWorkshopWorkInput {
                    room: Some(WorkshopRoom::Context),
                },
            )
            .await
            .map(|output| output.items)
            .map_err(|_| ());
            let teams = read_context_teams(&requests).await.map_err(|_| ());
            let mut ids = Vec::new();
            if let (Ok(teams), Some(selected)) = (&teams, &selected_team)
                && let Some(team) = teams.iter().find(|team| &team.leader_id == selected)
            {
                ids.extend(team.skill_ids.iter().flatten().cloned());
            }
            if let Ok(links) = &links {
                for link in links
                    .iter()
                    .filter(|link| !link.detached && link.last_applied_revision.is_some())
                {
                    if let Some(AppliedTarget::Context { skill_id }) = &link.target
                        && !ids.contains(skill_id)
                    {
                        ids.push(skill_id.clone());
                    }
                }
            }
            let mut skills = HashMap::new();
            for id in ids {
                skills.insert(id.clone(), read_context_skill(&requests, &id).await);
            }
            Data {
                context,
                links,
                items,
                teams,
                skills,
            }
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await.map_err(|_| ());
            let _ = weak.update(cx, |view, cx| {
                if view.generation == generation {
                    view.data = Some(result);
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

impl Render for RefinedContext {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
        let mut body = div()
            .flex()
            .flex_col()
            .gap_3()
            .min_w_0()
            .child(theme::section_heading(labels::REFINED_CONTEXT));
        let data = match &self.data {
            None => return body.child(labels::FLOOR_LOADING),
            Some(Err(())) => return body.child(labels::PROJECT_LOAD_FAILED),
            Some(Ok(data)) => data,
        };
        body = body
            .child(labels::CONTEXT_PREVIEW_SCOPE)
            .child(labels::CONTEXT_CHOOSE_TEAM);
        match &data.teams {
            Err(()) => body = body.child(labels::CONTEXT_TEAMS_UNAVAILABLE),
            Ok(teams) => {
                if teams.is_empty() {
                    body = body.child(labels::CONTEXT_NO_TEAMS);
                }
                let mut selector = div().flex().flex_wrap().gap_2();
                for team in teams {
                    let id = team.leader_id.clone();
                    let name = team.name.clone().unwrap_or_else(|| id.clone());
                    let selected = self.selected_team.as_ref() == Some(&id);
                    let button = Button::new(gpui::ElementId::Name(["context-team-", &id].concat().into()))
                        .label(name)
                        .outline()
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.selected_team = Some(id.clone());
                            view.refresh(cx);
                            cx.notify();
                        }));
                    selector = selector.child(if selected { button.primary() } else { button });
                }
                body = body.child(selector);
                if let Some(team) = self
                    .selected_team
                    .as_ref()
                    .and_then(|id| teams.iter().find(|team| &team.leader_id == id))
                {
                    body = body
                        .child(labels::CONTEXT_SELECTED_TEAM)
                        .child(team.leader_id.clone());
                    if let Some(leader) = team.members.as_ref().and_then(|members| {
                        members
                            .iter()
                            .find(|member| member.agent_id == team.leader_id)
                    }) {
                        body = body
                            .child(labels::CONTEXT_LEADER_BODY)
                            .child(leader.body.clone());
                    } else {
                        body = body.child(labels::CONTEXT_LEADER_UNAVAILABLE);
                    }
                    if let (Some(base), Ok(links)) = (&team.skill_ids, &data.links) {
                        if links.iter().any(|link| {
                            !link.detached
                                && link.last_applied_revision.is_some()
                                && !matches!(&link.target, Some(AppliedTarget::Context { .. }))
                        }) {
                            body = body.child(labels::CONTEXT_COMPOSITION_UNAVAILABLE);
                        }
                        let linked = links
                            .iter()
                            .filter(|link| !link.detached && link.last_applied_revision.is_some())
                            .filter_map(|link| match &link.target {
                                Some(AppliedTarget::Context { skill_id }) => Some(skill_id.clone()),
                                _ => None,
                            })
                            .collect::<Vec<_>>();
                        body = body.child(labels::CONTEXT_SKILL_ORDER);
                        for id in compose_context_skill_ids(base.clone(), &linked) {
                            body = body.child(id.clone());
                            match data.skills.get(&id) {
                                Some(Ok(files)) => {
                                    for file in files {
                                        body = body
                                            .child(file.relative_path.clone())
                                            .child(file.contents.clone());
                                    }
                                }
                                _ => body = body.child(labels::CONTEXT_SKILL_CONTENT_UNAVAILABLE),
                            }
                        }
                    } else {
                        body = body.child(labels::CONTEXT_COMPOSITION_UNAVAILABLE);
                    }
                } else if self.selected_team.is_some() {
                    body = body.child(labels::CONTEXT_SELECTED_UNAVAILABLE);
                }
            }
        }
        body = body.child(theme::ticket_heading(labels::REFINED_LINKED_CONTEXT));
        if let Ok(links) = &data.links {
            for link in links.iter().filter(|link| !link.detached) {
                body = body.child(match link.mode {
                    LinkMode::Linked => labels::ROOM_LINKED,
                    LinkMode::Copied => labels::ROOM_COPIED,
                });
                body = body.child(labels::project_link_status(
                    &link.work_item_id,
                    link.last_applied_revision,
                    link.current_revision,
                ));
                let revision = link.last_applied_revision;
                if revision.is_none() {
                    continue;
                }
                let payload = data
                    .items
                    .as_ref()
                    .ok()
                    .into_iter()
                    .flatten()
                    .find(|item| item.id == link.work_item_id)
                    .and_then(|item| {
                        item.revisions
                            .iter()
                            .find(|entry| Some(entry.revision) == revision)
                    })
                    .map(|entry| entry.payload.clone());
                if let Some(RoomPayload::Context(payload)) = payload {
                    body = body
                        .child(labels::CONTEXT_REVISION_PAYLOAD)
                        .child(context_payload(payload));
                } else {
                    body = body.child(labels::ROOM_PAYLOAD_UNAVAILABLE);
                }
            }
        } else {
            body = body.child(labels::CONTEXT_LINKS_UNAVAILABLE);
        }
        let Ok(context) = &data.context else {
            return body.child(labels::PROJECT_LOAD_FAILED);
        };
        body = body.child(theme::ticket_heading(labels::REFINED_PROJECT_SLOTS));
        for (name, value) in &context.fields {
            body = body.child(name.clone()).child(value.to_string());
        }
        body = body.child(theme::ticket_heading(labels::REFINED_PERSONAL_VAULT));
        match context.knowledge.status {
            ProjectCanvasKnowledgeStatus::Available => {
                for document in &context.knowledge.documents {
                    body = body.child(document.title.clone());
                }
                if context.knowledge.possibly_truncated {
                    body = body.child(labels::REFINED_TRUNCATED);
                }
            }
            ProjectCanvasKnowledgeStatus::Unavailable => body = body.child(labels::FLYOVER_UNAVAILABLE),
        }
        body
    }
}

fn context_payload(payload: crate::workshop::ContextPayload) -> Div {
    let mut body = div()
        .flex()
        .flex_col()
        .gap_1()
        .child(labels::ROOM_INSTRUCTIONS)
        .child(payload.instructions)
        .child(labels::REFINED_GUIDANCE);
    for guidance in payload.guidance {
        body = body.child(guidance);
    }
    body = body.child(labels::ROOM_KNOWLEDGE);
    for id in payload.knowledge_ids {
        body = body.child(id);
    }
    body
}
