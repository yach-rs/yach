use gpui::{Context, ParentElement as _, Styled as _, div};
use gpui_kit::component::ActiveTheme as _;
use hades::project::{ListProjectGapsInput, dispatch_list_project_gaps};
use kea::{GetVaultStatsInput, dispatch_get_vault_stats};

use super::WorkshopContext;
use crate::labels::workshop as labels;

pub(super) struct ProjectFigures {
    pub(super) id: Option<String>,
    pub(super) name: String,
    pub(super) documents: Option<usize>,
    pub(super) gaps: Option<usize>,
}

impl WorkshopContext {
    pub(in crate::workshop) fn refresh(&mut self, projects: Vec<(String, String)>, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        self.vault_count = Some(projects.len() + 1);
        self.projects = projects.clone();
        if let Some(sets) = &self.sets {
            sets.update(cx, |view, cx| view.set_projects(projects.clone(), cx));
        }
        if let Some(schemas) = &self.schemas {
            schemas.update(cx, |view, cx| view.set_projects(projects.clone(), cx));
        }
        if let Some(gaps) = &self.gaps {
            gaps.update(cx, |view, cx| view.set_projects(projects.clone(), cx));
        }
        self.search_generation = self.search_generation.wrapping_add(1);
        self.search_results = None;
        self.figures = None;
        let Some(domains) = self.domains.clone() else {
            cx.notify();
            return;
        };
        let requests = domains.requests.clone();
        let task = domains.runtime.spawn(async move {
            let personal = dispatch_get_vault_stats(&requests, GetVaultStatsInput { vault: None }).await;
            let mut figures = vec![ProjectFigures {
                id: None,
                name: labels::CONTEXT_PERSONAL.to_owned(),
                documents: personal
                    .ok()
                    .and_then(|output| usize::try_from(output.stats.document_count).ok()),
                gaps: Some(0),
            }];
            for (id, name) in projects {
                let (docs, gaps) = tokio::join!(
                    dispatch_get_vault_stats(
                        &requests,
                        GetVaultStatsInput {
                            vault: Some(id.clone())
                        }
                    ),
                    dispatch_list_project_gaps(&requests, ListProjectGapsInput { project_id: id.clone() }),
                );
                figures.push(ProjectFigures {
                    id: Some(id),
                    name,
                    documents: docs
                        .ok()
                        .and_then(|output| usize::try_from(output.stats.document_count).ok()),
                    gaps: gaps
                        .ok()
                        .map(|output| output.gaps.stale_references.len() + output.gaps.unreferenced_code.len()),
                });
            }
            figures
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                if view.generation == generation {
                    view.figures = result.ok();
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn render_overview(&self, cx: &Context<Self>) -> gpui::Div {
        let count = self.vault_count.map_or_else(
            || labels::CONTEXT_FIGURES_UNAVAILABLE.to_owned(),
            |count| count.to_string(),
        );
        let mut view = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(labels::context_vault_count(&count));
        let Some(figures) = &self.figures else {
            return view.child(labels::CONTEXT_FIGURES_UNAVAILABLE);
        };
        for figure in figures {
            let documents = figure.documents.map_or_else(
                || labels::CONTEXT_FIGURES_UNAVAILABLE.to_owned(),
                |count| count.to_string(),
            );
            view = view.child(
                div()
                    .flex()
                    .justify_between()
                    .py_2()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(figure.name.clone())
                    .child(labels::context_document_count(&documents)),
            );
        }
        let gaps = figures
            .iter()
            .try_fold(0usize, |total, figure| figure.gaps.map(|count| total + count));
        view.child(labels::context_gap_count(&gaps.map_or_else(
            || labels::CONTEXT_FIGURES_UNAVAILABLE.to_owned(),
            |count| count.to_string(),
        )))
    }
}
