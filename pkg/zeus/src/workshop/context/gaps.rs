use std::collections::{BTreeMap, BTreeSet};

use gpui::{Context, EventEmitter, ParentElement as _, Render, Styled as _, Window, div};
use gpui_kit::component::{ActiveTheme as _, Selectable as _, Sizable as _, button::ButtonVariants as _};
use hades::project::{
    DismissGapInput, GapEvidence, ListProjectGapsInput, ProjectGap, ProjectGaps, dispatch_list_project_gaps,
};
use hades::user::WorkshopRoom;
use hades::workshop::{
    LinkRow, ListWorkshopLinksInput, ListWorkshopWorkInput, RoomPayload, WorkItemRow, dispatch_list_workshop_links,
    dispatch_list_workshop_work,
};

use crate::application::shell::services::DomainServices;
use crate::components::Button;
use crate::labels::workshop as labels;

pub(super) struct Ask(pub String);
enum Suggestions {
    Ready(Vec<String>),
    Unavailable,
}
struct ProjectGapResult {
    project_id: String,
    project_name: String,
    gaps: Option<ProjectGaps>,
}

pub(super) struct Gaps {
    domains: Option<DomainServices>,
    projects: Vec<(String, String)>,
    results: Option<Vec<ProjectGapResult>>,
    suggestions: Option<Suggestions>,
    project: Option<String>,
    kind: Option<bool>,
    generation: u64,
    error: bool,
}
impl EventEmitter<Ask> for Gaps {}

fn repeated_rules(work: &[WorkItemRow], links: &[LinkRow]) -> Vec<String> {
    let mut rules: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for link in links.iter().filter(|link| !link.detached) {
        let Some(revision) = link.last_applied_revision else {
            continue;
        };
        let Some(RoomPayload::Context(payload)) = work
            .iter()
            .find(|item| item.id == link.work_item_id)
            .and_then(|item| item.revisions.iter().find(|item| item.revision == revision))
            .map(|item| &item.payload)
        else {
            continue;
        };
        for rule in std::iter::once(&payload.instructions)
            .chain(payload.guidance.iter())
            .filter(|rule| !rule.trim().is_empty())
        {
            rules
                .entry(rule.clone())
                .or_default()
                .insert(link.project_id.clone());
        }
    }
    rules
        .into_iter()
        .filter_map(|(rule, projects)| (projects.len() >= 2).then_some(rule))
        .collect()
}

impl Gaps {
    pub(super) fn new(domains: Option<DomainServices>, projects: Vec<(String, String)>) -> Self {
        Self {
            domains,
            projects,
            results: None,
            suggestions: None,
            project: None,
            kind: None,
            generation: 0,
            error: false,
        }
    }
    pub(super) fn set_projects(&mut self, projects: Vec<(String, String)>, cx: &mut Context<Self>) {
        self.projects = projects;
        self.refresh(cx);
    }
    pub(super) fn refresh(&mut self, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        let Some(domains) = self.domains.clone() else {
            self.error = true;
            cx.notify();
            return;
        };
        let requests = domains.requests.clone();
        let projects = self.projects.clone();
        self.results = None;
        let task = domains.runtime.spawn(async move {
            let mut results = Vec::new();
            for (id, name) in projects {
                let gaps = dispatch_list_project_gaps(&requests, ListProjectGapsInput { project_id: id.clone() })
                    .await
                    .ok()
                    .map(|output| output.gaps);
                results.push(ProjectGapResult {
                    project_id: id,
                    project_name: name,
                    gaps,
                });
            }
            let (work, links) = tokio::join!(
                dispatch_list_workshop_work(
                    &requests,
                    ListWorkshopWorkInput {
                        room: Some(WorkshopRoom::Context)
                    }
                ),
                dispatch_list_workshop_links(
                    &requests,
                    ListWorkshopLinksInput {
                        project_id: None,
                        room: Some(WorkshopRoom::Context)
                    }
                ),
            );
            let suggestions = match (work, links) {
                (Ok(work), Ok(links)) => Suggestions::Ready(repeated_rules(&work.items, &links.links)),
                _ => Suggestions::Unavailable,
            };
            (results, suggestions)
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                if view.generation != generation {
                    return;
                }
                match result {
                    Ok((results, suggestions)) => {
                        view.results = Some(results);
                        view.suggestions = Some(suggestions);
                    }
                    Err(_) => view.error = true,
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    fn dismiss(&mut self, project_id: String, gap: ProjectGap, cx: &mut Context<Self>) {
        let Some(domains) = self.domains.clone() else { return };
        let service = domains.project.clone();
        let task = domains.runtime.spawn(async move {
            service
                .dismiss_gap(DismissGapInput {
                    project_id,
                    kind: gap.kind,
                    target: gap.target,
                    fingerprint: gap.fingerprint,
                })
                .await
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                view.error = !matches!(result, Ok(Ok(_)));
                if !view.error {
                    view.refresh(cx);
                } else {
                    cx.notify();
                }
            });
        })
        .detach();
    }
    fn row(&self, project: &str, name: &str, gap: &ProjectGap, index: usize, cx: &mut Context<Self>) -> gpui::Div {
        let evidence = match &gap.evidence {
            GapEvidence::StaleReference {
                document,
                reference,
                document_change,
                reference_change,
            } => labels::stale_evidence(
                &document.to_string_lossy(),
                &reference.to_string_lossy(),
                document_change.timestamp,
                &document_change.commit_id,
                reference_change.timestamp,
                &reference_change.commit_id,
            ),
            GapEvidence::UnreferencedCode { path, .. } => path.to_string_lossy().into_owned(),
        };
        let objective = labels::context_gap_objective(name, &evidence);
        let id = project.to_owned();
        let gap = gap.clone();
        div()
            .flex()
            .flex_col()
            .gap_1()
            .py_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(name.to_owned())
            .child(evidence)
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        Button::new(("context-gap-ask", index))
                            .label(labels::RESEARCHER_CONTEXT)
                            .ghost()
                            .small()
                            .on_click(cx.listener(move |_, _, _, cx| cx.emit(Ask(objective.clone())))),
                    )
                    .child(
                        Button::new(("context-gap-dismiss", index))
                            .label(labels::FLYOVER_DISMISS)
                            .ghost()
                            .small()
                            .on_click(cx.listener(move |view, _, _, cx| view.dismiss(id.clone(), gap.clone(), cx))),
                    ),
            )
    }
}
impl Render for Gaps {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
        let mut body = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(labels::CONTEXT_PROMOTE_WORKS);
        match &self.suggestions {
            Some(Suggestions::Ready(rules)) => {
                for rule in rules {
                    body = body.child(
                        div()
                            .text_color(cx.theme().muted_foreground)
                            .child(labels::CONTEXT_RULE_SUGGESTION)
                            .child(rule.clone()),
                    );
                }
            }
            Some(Suggestions::Unavailable) => body = body.child(labels::CONTEXT_LINKS_UNAVAILABLE),
            None => {}
        }
        body = body.child(
            Button::new("gaps-all-projects")
                .label(labels::CONTEXT_ALL_PROJECTS)
                .outline()
                .small()
                .selected(self.project.is_none())
                .on_click(cx.listener(|view, _, _, cx| {
                    view.project = None;
                    cx.notify();
                })),
        );
        for (index, (id, name)) in self.projects.iter().enumerate() {
            let id = id.clone();
            body = body.child(
                Button::new(("gaps-project", index))
                    .label(name.clone())
                    .outline()
                    .small()
                    .selected(self.project.as_ref() == Some(&id))
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.project = Some(id.clone());
                        cx.notify();
                    })),
            );
        }
        for (index, (kind, label)) in [
            (None, labels::CONTEXT_ALL_KINDS),
            (Some(true), labels::STALE_REFERENCES),
            (Some(false), labels::UNREFERENCED_CODE),
        ]
        .into_iter()
        .enumerate()
        {
            body = body.child(
                Button::new(("gaps-kind", index))
                    .label(label)
                    .outline()
                    .small()
                    .selected(self.kind == kind)
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.kind = kind;
                        cx.notify();
                    })),
            );
        }
        if self.error {
            body = body.child(labels::ROOM_ACTION_FAILED).child(
                Button::new("context-gaps-retry")
                    .label(labels::MANAGE_RETRY)
                    .outline()
                    .small()
                    .on_click(cx.listener(|view, _, _, cx| {
                        view.error = false;
                        view.refresh(cx);
                    })),
            );
        }
        if let Some(results) = &self.results {
            let mut index = 0;
            for result in results.iter().filter(|result| {
                self.project
                    .as_ref()
                    .is_none_or(|selected| selected == &result.project_id)
            }) {
                match &result.gaps {
                    None => {
                        body = body
                            .child(result.project_name.clone())
                            .child(labels::CONTEXT_FIGURES_UNAVAILABLE)
                    }
                    Some(gaps) => {
                        body = body
                            .child(result.project_name.clone())
                            .child(labels::gap_counts(gaps.dismissed_count, gaps.missing_references));
                        if gaps.files_truncated {
                            body = body.child(labels::GAP_FILES_TRUNCATED);
                        }
                        if gaps.history_truncated {
                            body = body.child(labels::GAP_HISTORY_TRUNCATED);
                        }
                        if gaps.docs_truncated {
                            body = body.child(labels::GAP_DOCS_TRUNCATED);
                        }
                        for (stale, rows) in [(true, &gaps.stale_references), (false, &gaps.unreferenced_code)] {
                            if self.kind.is_some_and(|kind| kind != stale) {
                                continue;
                            }
                            for gap in rows {
                                body = body.child(self.row(&result.project_id, &result.project_name, gap, index, cx));
                                index += 1;
                            }
                        }
                    }
                }
            }
        } else if !self.error {
            body = body.child(labels::FLYOVER_LOADING);
        }
        body
    }
}
