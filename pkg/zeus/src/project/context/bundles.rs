use std::collections::BTreeSet;

use gpui::{
    Context, EventEmitter, InteractiveElement as _, IntoElement, ParentElement as _, Render, Styled as _, Window, div,
    prelude::*,
};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, button::ButtonVariants as _};
use hades::documents::{
    BundleMatrixRow, DocumentId, GetProjectBundleMatrixInput, ListBundleSchemaAttachmentsInput, ListBundleSchemasInput,
    dispatch_get_project_bundle_matrix, dispatch_list_bundle_schema_attachments, dispatch_list_bundle_schemas,
};
use hades::ticket::ProjectId;

use crate::application::shell::services::DomainServices;
use crate::components::Button;
use crate::labels::context as labels;

pub(crate) enum BundlesEvent {
    EditWorkshop,
}
impl EventEmitter<BundlesEvent> for Bundles {}

enum MatrixState {
    Ready(Vec<BundleMatrixRow>),
    Unavailable,
}

/// A read-only view of the slots pinned by each ticket.
pub(crate) struct Bundles {
    project_id: ProjectId,
    domains: DomainServices,
    rows: Option<MatrixState>,
    generation: u64,
    expanded: Option<DocumentId>,
    schema: Option<String>,
}

impl Bundles {
    pub(crate) fn new(project_id: ProjectId, domains: DomainServices) -> Self {
        Self {
            project_id,
            domains,
            rows: None,
            generation: 0,
            expanded: None,
            schema: None,
        }
    }

    pub(crate) fn refresh(&mut self, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        self.rows = None;
        let requests = self.domains.requests.clone();
        let project_id = self.project_id.clone();
        let task = self.domains.runtime.spawn(async move {
            let (rows, attachments, schemas) = tokio::join!(
                dispatch_get_project_bundle_matrix(
                    &requests,
                    GetProjectBundleMatrixInput {
                        project_id: project_id.clone()
                    }
                ),
                dispatch_list_bundle_schema_attachments(&requests, ListBundleSchemaAttachmentsInput {}),
                dispatch_list_bundle_schemas(&requests, ListBundleSchemasInput {}),
            );
            let schema = match (attachments, schemas) {
                (Ok(attachments), Ok(schemas)) => attachments
                    .attachments
                    .iter()
                    .find(|attachment| attachment.project_id == project_id)
                    .and_then(|attachment| {
                        schemas
                            .schemas
                            .iter()
                            .find(|schema| schema.id == attachment.schema_id)
                    })
                    .map(|schema| schema.name.clone()),
                _ => None,
            };
            (rows, schema)
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                if view.generation != generation {
                    return;
                }
                view.rows = Some(match result {
                    Ok((Ok(output), schema)) => {
                        view.schema = schema;
                        MatrixState::Ready(output.rows)
                    }
                    _ => MatrixState::Unavailable,
                });
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

impl Render for Bundles {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut content = div().flex().flex_col().gap_2().child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    self.schema
                        .clone()
                        .unwrap_or_else(|| labels::BUNDLE_SCHEMA_UNAVAILABLE.to_owned()),
                )
                .child(
                    Button::new("bundle-edit-workshop")
                        .label(labels::EDIT_WORKSHOP)
                        .outline()
                        .small()
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(BundlesEvent::EditWorkshop))),
                ),
        );
        match &self.rows {
            None => content = content.child(labels::CONTEXT_LOADING),
            Some(MatrixState::Unavailable) => content = content.child(labels::CONTEXT_FAILED),
            Some(MatrixState::Ready(rows)) => {
                let slots: BTreeSet<_> = rows
                    .iter()
                    .flat_map(|row| row.slots.iter().map(|slot| slot.slot.kind.clone()))
                    .collect();
                let mut header = div().flex().gap_3().child(labels::BUNDLE_TICKET);
                for slot in &slots {
                    header = header.child(slot.clone());
                }
                content = content.child(header.child(labels::BUNDLE_ESTIMATE));
                for row in rows {
                    let mut item = div()
                        .flex()
                        .flex_wrap()
                        .gap_3()
                        .border_b_1()
                        .border_color(cx.theme().border)
                        .child(row.title.clone());
                    for kind in &slots {
                        let mut cells = div().flex().flex_col().gap_1();
                        if let Some(slot) = row.slots.iter().find(|slot| &slot.slot.kind == kind) {
                            if slot.cells.is_empty() {
                                cells = cells.child(labels::BUNDLE_NOT_YET);
                            }
                            for cell in &slot.cells {
                                let id = cell.document_id;
                                let element_id =
                                    gpui::ElementId::Name(["bundle-cell-", &id.0.to_string()].concat().into());
                                cells = cells.child(
                                    Button::new(element_id)
                                        .label(labels::bundle_version(cell.current_version))
                                        .ghost()
                                        .small()
                                        .tooltip(labels::bundle_cell(
                                            cell.current_version,
                                            &cell.filer_agent,
                                            &cell.filer_provider,
                                            cell.updated_at,
                                            cell.size_estimate,
                                        ))
                                        .on_click(cx.listener(move |view, _, _, cx| {
                                            view.expanded = if view.expanded == Some(id) { None } else { Some(id) };
                                            cx.notify();
                                        })),
                                );
                                if self.expanded == Some(id) {
                                    cells = cells.child(labels::bundle_cell(
                                        cell.current_version,
                                        &cell.filer_agent,
                                        &cell.filer_provider,
                                        cell.updated_at,
                                        cell.size_estimate,
                                    ));
                                }
                            }
                        } else {
                            cells = cells.child(labels::BUNDLE_ABSENT);
                        }
                        item = item.child(cells);
                    }
                    content = content.child(item.child(labels::bundle_total(row.estimated_total)));
                }
            }
        }
        div()
            .id("bundle-matrix")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .child(content)
    }
}
