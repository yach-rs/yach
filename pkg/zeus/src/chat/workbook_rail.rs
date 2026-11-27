//! The chat's Workbook rail: the ticket's workbook (what the current phase writes and reads, and what has been
//! filed), then every workbook the project defines for its tasks.

use gpui::{
    Context, InteractiveElement as _, IntoElement, ParentElement as _, Render, StatefulInteractiveElement as _,
    Styled as _, Subscription, Window, div,
};
use gpui_kit::component::ActiveTheme as _;
use hades::documents::{
    GetWorkbookSchemaInput, StageWorkbook, TicketBundle, WorkbookEntry, dispatch_get_workbook_schema,
};
use hades::project::{Workbook, WorkbookFileRole, WorkbookLevel};
use hades::ticket::TicketId;
use hermes::{Scope, SharedProjects};
use uuid::Uuid;

use crate::application::shell::services::DomainServices;
use crate::application::theme::{mono_text, section_heading};
use crate::components::project_store::ProjectStore;
use crate::components::task_workbooks::{stored_bundle, stored_workbooks};
use crate::labels::context as context_labels;
use crate::labels::tasks::rail_subtitle;
use crate::labels::workshop as labels;

/// What the rail has read: the ticket workbook's name and entries, and the ticket's filed documents.
struct Loaded {
    name: String,
    entries: Vec<WorkbookEntry>,
    bundle: Option<TicketBundle>,
}

pub(super) struct WorkbookRail {
    ticket: TicketId,
    project: String,
    stage: String,
    setup: Option<StageWorkbook>,
    /// The global workbooks the current phase attaches to its tasks.
    globals: Vec<Uuid>,
    domains: DomainServices,
    loaded: Option<Result<Loaded, ()>>,
    project_workbooks: Option<Result<Vec<Workbook>, ()>>,
    generation: u64,
    _watch: [Option<Subscription>; 2],
}

impl WorkbookRail {
    pub(super) fn new(
        ticket: TicketId,
        project: String,
        stage: String,
        setup: Option<StageWorkbook>,
        globals: Vec<Uuid>,
        domains: DomainServices,
        cx: &mut Context<Self>,
    ) -> Self {
        // The store holds the ticket's documents and the workbooks, and announces the ticket or the project
        // when either changes; a change to the workbook catalog is announced to every ticket and project.
        let watch = [
            ProjectStore::watch_ticket(&ticket, cx, |rail: &mut Self, cx| rail.refresh(cx)),
            ProjectStore::watch_project(&project, cx, |rail: &mut Self, cx| rail.refresh(cx)),
        ];
        let mut rail = Self {
            ticket,
            project,
            stage,
            setup,
            globals,
            domains,
            loaded: None,
            project_workbooks: None,
            generation: 0,
            _watch: watch,
        };
        rail.refresh(cx);
        rail
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        let store = self.domains.store.clone();
        let ticket_id = self.ticket.clone();
        let project_id = self.project.clone();
        let setup = self.setup.clone();
        let spawned = self.domains.runtime.spawn(async move {
            let ticket = match setup {
                None => None,
                Some(setup) => Some(Self::load_ticket(&store, setup, ticket_id).await),
            };
            let project = stored_workbooks(&store, &project_id).await;
            (ticket, project)
        });
        cx.spawn(async move |weak, cx| {
            let Ok((ticket, project)) = spawned.await else { return };
            let _ = weak.update(cx, |rail, cx| {
                if rail.generation == generation {
                    rail.loaded = ticket;
                    rail.project_workbooks = Some(project);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The ticket workbook's schema is held by the store under the ticket; a catalog change makes it stale.
    async fn load_ticket(store: &SharedProjects, setup: StageWorkbook, ticket_id: TicketId) -> Result<Loaded, ()> {
        let schema_id = setup.schema_id;
        let workbook = store
            .query(
                Scope::Ticket,
                &ticket_id.0,
                &["workbook-schema:", &schema_id.0.to_string()].concat(),
                |requests| async move {
                    dispatch_get_workbook_schema(&requests, GetWorkbookSchemaInput { schema_id }).await
                },
            )
            .await
            .map_err(|_| ())?;
        let entries = workbook
            .revisions
            .iter()
            .find(|revision| revision.revision == workbook.schema.current_revision)
            .map(|revision| revision.entries.clone())
            .unwrap_or_default();
        let bundle = stored_bundle(store, &ticket_id).await;
        Ok(Loaded {
            name: workbook.schema.name.clone(),
            entries,
            bundle,
        })
    }

    /// One heading and its entries, each with the documents filed under it or a quiet not-written line.
    fn render_group(&self, title: &'static str, kinds: &[String], loaded: &Loaded, cx: &Context<Self>) -> gpui::Div {
        let theme = cx.theme();
        let mut group = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(section_heading(title));
        for kind in kinds {
            let description = loaded
                .entries
                .iter()
                .find(|entry| entry.kind == *kind)
                .map(|entry| entry.description.clone())
                .unwrap_or_default();
            let filed: Vec<String> = loaded
                .bundle
                .as_ref()
                .and_then(|bundle| bundle.slots.iter().find(|slot| slot.slot.kind == *kind))
                .map(|slot| slot.documents.iter().map(|doc| doc.title.clone()).collect())
                .unwrap_or_default();
            let mut row = div()
                .flex()
                .flex_col()
                .gap_1()
                .p_2()
                .border_t_1()
                .border_color(theme.border)
                .child(mono_text(kind.clone()))
                .child(
                    div()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child(description),
                );
            if filed.is_empty() {
                row = row.child(
                    div()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child(labels::WORKBOOK_NOT_WRITTEN),
                );
            } else {
                for title in filed {
                    row = row.child(div().text_sm().child(title));
                }
            }
            group = group.child(row);
        }
        group
    }

    /// A group of task workbooks under `title`: each one's name, description, size and files.
    fn render_workbooks(
        &self,
        title: &'static str,
        none: &'static str,
        keep: impl Fn(&Workbook) -> bool,
        cx: &Context<Self>,
    ) -> gpui::Div {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let mut group = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(section_heading(title));
        let workbooks: Vec<&Workbook> = match &self.project_workbooks {
            None => return group.child(div().text_color(muted).child(labels::WORKBOOK_RAIL_LOADING)),
            Some(Err(())) => {
                return group.child(
                    div()
                        .text_color(muted)
                        .child(labels::WORKBOOK_RAIL_UNAVAILABLE),
                );
            }
            Some(Ok(workbooks)) => workbooks.iter().filter(|workbook| keep(workbook)).collect(),
        };
        if workbooks.is_empty() {
            return group.child(div().text_color(muted).child(none));
        }
        for workbook in workbooks {
            let docs = workbook
                .files
                .iter()
                .filter(|file| file.file.role == WorkbookFileRole::Doc)
                .count();
            let mut row = div()
                .flex()
                .flex_col()
                .gap_1()
                .p_2()
                .border_t_1()
                .border_color(theme.border)
                .child(div().child(workbook.name.clone()))
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(context_labels::workbook_summary(
                            docs,
                            workbook.files.len() - docs,
                            workbook.byte_size_total,
                            workbook.estimated_tokens_total,
                        )),
                );
            if !workbook.description.is_empty() {
                row = row.child(
                    div()
                        .text_sm()
                        .text_color(muted)
                        .child(workbook.description.clone()),
                );
            }
            for file in &workbook.files {
                let line = div()
                    .text_xs()
                    .truncate()
                    .child(mono_text(file.file.path.clone()));
                row = row.child(if file.broken {
                    line.text_color(theme.danger)
                } else {
                    line
                });
            }
            group = group.child(row);
        }
        group
    }
}

impl Render for WorkbookRail {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let mut body = div().flex().flex_col().gap_3();
        match (&self.setup, &self.loaded) {
            (None, _) => body = body.child(div().text_color(muted).child(labels::WORKBOOK_RAIL_NONE)),
            (Some(_), None) => body = body.child(div().text_color(muted).child(labels::WORKBOOK_RAIL_LOADING)),
            (Some(_), Some(Err(()))) => {
                body = body.child(
                    div()
                        .text_color(muted)
                        .child(labels::WORKBOOK_RAIL_UNAVAILABLE),
                )
            }
            (Some(setup), Some(Ok(loaded))) => {
                body = body
                    .child(
                        div()
                            .text_color(muted)
                            .child(rail_subtitle(&self.stage, &loaded.name)),
                    )
                    .child(self.render_group(labels::WORKBOOK_WRITES, &setup.write, loaded, cx))
                    .child(self.render_group(labels::WORKBOOK_READS, &setup.read, loaded, cx));
            }
        }
        let globals = self.globals.clone();
        let project = self.project.clone();
        body = body
            .child(div().pt_2().child(self.render_workbooks(
                labels::WORKBOOK_RAIL_GLOBALS,
                labels::WORKBOOK_RAIL_GLOBALS_NONE,
                move |workbook| globals.contains(&workbook.id),
                cx,
            )))
            .child(div().pt_2().child(self.render_workbooks(
                labels::WORKBOOK_RAIL_PROJECT,
                labels::WORKBOOK_RAIL_PROJECT_NONE,
                move |workbook| {
                    workbook.level == WorkbookLevel::Project && workbook.project_id.as_deref() == Some(project.as_str())
                },
                cx,
            )));
        div()
            .id("chat-workbook-scroll")
            .size_full()
            .min_h_0()
            .overflow_y_scroll()
            .child(body)
    }
}
