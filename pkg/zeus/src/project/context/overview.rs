use gpui::{Context, EventEmitter, IntoElement, ParentElement as _, Render, Styled as _, Window, div};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, button::ButtonVariants as _};
use hades::documents::{BundlePinState, GetProjectBundleMatrixInput, dispatch_get_project_bundle_matrix};
use hades::project::{
    ListProjectGapsInput, ListProjectInstructionsInput, ListProjectPlanningInput, dispatch_list_project_gaps,
    dispatch_list_project_instructions, dispatch_list_project_planning,
};
use hades::ticket::ProjectId;
use kea::{GetVaultStatsInput, dispatch_get_vault_stats};

use super::Section;
use crate::application::shell::services::DomainServices;
use crate::components::Button;
use crate::labels::context as labels;

pub(crate) struct Overview {
    id: ProjectId,
    domains: DomainServices,
    figures: [Option<String>; 5],
    personal_documents: Option<String>,
    generation: u64,
}

impl EventEmitter<Section> for Overview {}

impl Overview {
    pub(crate) fn new(id: ProjectId, domains: DomainServices) -> Self {
        Self {
            id,
            domains,
            figures: Default::default(),
            personal_documents: None,
            generation: 0,
        }
    }

    pub(crate) fn refresh(&mut self, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        self.figures = Default::default();
        self.personal_documents = None;
        let requests = self.domains.requests.clone();
        let project_id = self.id.clone();
        let task = self.domains.runtime.spawn(async move {
            let id = project_id.0.clone();
            let (docs, personal, planning, bundles, gaps, instructions) = tokio::join!(
                dispatch_get_vault_stats(
                    &requests,
                    GetVaultStatsInput {
                        vault: Some(id.clone())
                    }
                ),
                dispatch_get_vault_stats(&requests, GetVaultStatsInput { vault: None }),
                dispatch_list_project_planning(&requests, ListProjectPlanningInput { project_id: id.clone() }),
                dispatch_get_project_bundle_matrix(&requests, GetProjectBundleMatrixInput { project_id }),
                dispatch_list_project_gaps(&requests, ListProjectGapsInput { project_id: id.clone() }),
                dispatch_list_project_instructions(
                    &requests,
                    ListProjectInstructionsInput {
                        project_id: id,
                        folder: None
                    }
                ),
            );
            let figures = [
                Some(
                    docs.map(|v| v.stats.document_count.to_string())
                        .unwrap_or_else(|_| labels::FIGURE_UNAVAILABLE.to_owned()),
                ),
                Some(
                    planning
                        .map(|v| {
                            labels::figure(
                                v.tree
                                    .stages
                                    .iter()
                                    .map(|stage| stage.prds.iter().filter(|prd| prd.has_prd).count())
                                    .sum(),
                            )
                        })
                        .unwrap_or_else(|_| labels::FIGURE_UNAVAILABLE.to_owned()),
                ),
                Some(
                    bundles
                        .map(|v| {
                            labels::figure(
                                v.rows
                                    .iter()
                                    .filter(|row| row.pin_state == BundlePinState::Pinned)
                                    .count(),
                            )
                        })
                        .unwrap_or_else(|_| labels::FIGURE_UNAVAILABLE.to_owned()),
                ),
                Some(
                    gaps.map(|v| labels::gap_figure(v.gaps.stale_references.len(), v.gaps.unreferenced_code.len()))
                        .unwrap_or_else(|_| labels::FIGURE_UNAVAILABLE.to_owned()),
                ),
                Some(
                    instructions
                        .map(|v| labels::total_estimate(v.inventory.estimated_tokens_total))
                        .unwrap_or_else(|_| labels::FIGURE_UNAVAILABLE.to_owned()),
                ),
            ];
            (
                figures,
                personal
                    .map(|v| v.stats.document_count.to_string())
                    .unwrap_or_else(|_| labels::FIGURE_UNAVAILABLE.to_owned()),
            )
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                if view.generation != generation {
                    return;
                }
                let (figures, personal) = result.unwrap_or_else(|_| {
                    (
                        std::array::from_fn(|_| Some(labels::FIGURE_UNAVAILABLE.to_owned())),
                        labels::FIGURE_UNAVAILABLE.to_owned(),
                    )
                });
                view.figures = figures;
                view.personal_documents = Some(personal);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

impl Render for Overview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut content = div().flex().flex_col();
        for (index, section) in [
            Section::Docs,
            Section::Planning,
            Section::Bundles,
            Section::Gaps,
            Section::Instructions,
        ]
        .into_iter()
        .enumerate()
        {
            let value = self.figures[index]
                .clone()
                .unwrap_or_else(|| labels::CONTEXT_LOADING.to_owned());
            content = content.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .py_2()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(
                        Button::new(section.id())
                            .label(section.label())
                            .ghost()
                            .small()
                            .on_click(cx.listener(move |_, _, _, cx| cx.emit(section))),
                    )
                    .child(value),
            );
            if section == Section::Docs {
                let personal = self
                    .personal_documents
                    .clone()
                    .unwrap_or_else(|| labels::CONTEXT_LOADING.to_owned());
                content = content.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .py_2()
                        .border_b_1()
                        .border_color(cx.theme().border)
                        .child(labels::PERSONAL_VAULT)
                        .child(personal),
                );
            }
        }
        content
    }
}
