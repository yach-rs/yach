//! The chat's Workbook rail: what this phase's agent reads (the ticket workbook, the global workbooks the phase
//! attaches and the project workbooks its tasks name), then the project's other workbooks, collapsed.

use std::collections::HashSet;

use gpui::{
    Context, EventEmitter, IntoElement, ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _,
    Subscription, Window, div, px,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, button::ButtonVariants as _};
use hades::documents::{
    GetWorkbookSchemaInput, StageWorkbook, TicketBundle, WorkbookEntry, dispatch_get_workbook_schema,
};
use hades::project::{Workbook, WorkbookFileRole, WorkbookLevel};
use hades::tasks::{ListStageTasksInput, dispatch_list_stage_tasks};
use hades::ticket::TicketId;
use hermes::{Scope, SharedProjects};
use uuid::Uuid;

use crate::application::shell::services::DomainServices;
use crate::application::theme::mono_text;
use crate::components::file_viewer::FileSource;
use crate::components::marks::MarkState;
use crate::components::project_store::ProjectStore;
use crate::components::rail::{RailRow, rail_empty, rail_failure, rail_section};
use crate::components::task_workbooks::{stored_bundle, stored_workbooks, task_workbook_ids};
use crate::components::{Button, Icon};
use crate::labels::workshop as labels;

/// What the rail has read: the ticket workbook's entries and the ticket's filed documents.
struct Loaded {
    entries: Vec<WorkbookEntry>,
    bundle: Option<TicketBundle>,
}

/// Asks the chat page to open Workshop → Phases, where a phase chooses its workbook, or to show a file.
pub(super) enum WorkbookRailEvent {
    OpenPhases,
    /// Shows a workbook file or a filed ticket document in the chat's file viewer.
    OpenFile(FileSource),
}
pub(super) struct WorkbookRail {
    ticket: TicketId,
    project: String,
    stage_number: u32,
    setup: Option<StageWorkbook>,
    /// The global workbooks the current phase attaches to its tasks.
    globals: Vec<Uuid>,
    domains: DomainServices,
    loaded: Option<Result<Loaded, ()>>,
    project_workbooks: Option<Result<Vec<Workbook>, ()>>,
    /// The workbook ids this phase's tasks name.
    named: Vec<String>,
    expanded: HashSet<Uuid>,
    generation: u64,
    _watch: [Option<Subscription>; 2],
}

impl EventEmitter<WorkbookRailEvent> for WorkbookRail {}

impl WorkbookRail {
    pub(super) fn new(
        ticket: TicketId,
        project: String,
        stage_number: u32,
        setup: Option<StageWorkbook>,
        globals: Vec<Uuid>,
        domains: DomainServices,
        cx: &mut Context<Self>,
    ) -> Self {
        // The store holds the ticket's documents, its tasks and the workbooks, and announces the ticket or the
        // project when either changes; a change to the workbook catalog is announced to every ticket and project.
        let watch = [
            ProjectStore::watch_ticket(&ticket, cx, |rail: &mut Self, cx| rail.refresh(cx)),
            ProjectStore::watch_project(&project, cx, |rail: &mut Self, cx| rail.refresh(cx)),
        ];
        let mut rail = Self {
            ticket,
            project,
            stage_number,
            setup,
            globals,
            domains,
            loaded: None,
            project_workbooks: None,
            named: Vec::new(),
            expanded: HashSet::new(),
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
        let stage_number = self.stage_number;
        let spawned = self.domains.runtime.spawn(async move {
            let ticket = match setup {
                None => None,
                Some(setup) => Some(Self::load_ticket(&store, setup, ticket_id.clone()).await),
            };
            let (project, named) = tokio::join!(
                stored_workbooks(&store, &project_id),
                Self::named_workbooks(&store, &ticket_id, stage_number)
            );
            (ticket, project, named)
        });
        cx.spawn(async move |weak, cx| {
            let Ok((ticket, project, named)) = spawned.await else {
                return;
            };
            let _ = weak.update(cx, |rail, cx| {
                if rail.generation == generation {
                    rail.loaded = ticket;
                    rail.project_workbooks = Some(project);
                    rail.named = named;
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
        Ok(Loaded { entries, bundle })
    }

    /// The workbook ids this phase's tasks name, from the tasks the store holds under the ticket; none on failure.
    async fn named_workbooks(store: &SharedProjects, ticket_id: &TicketId, stage_number: u32) -> Vec<String> {
        let Ok(output) = store
            .query(Scope::Ticket, &ticket_id.0, &stage_number.to_string(), |requests| {
                let ticket_id = ticket_id.clone();
                async move {
                    dispatch_list_stage_tasks(
                        &requests,
                        ListStageTasksInput {
                            ticket_id,
                            stage_number,
                        },
                    )
                    .await
                }
            })
            .await
        else {
            return Vec::new();
        };
        let stage = &output.tasks;
        let mut ids: Vec<String> = Vec::new();
        for task in &stage.tasks {
            for id in task_workbook_ids(stage, task) {
                if !ids.contains(&id) {
                    ids.push(id);
                }
            }
        }
        ids
    }

    fn toggle_workbook(&mut self, id: Uuid, cx: &mut Context<Self>) {
        if !self.expanded.remove(&id) {
            self.expanded.insert(id);
        }
        cx.notify();
    }
    /// The ticket workbook: what this phase writes and reads, each entry marked written or not yet.
    fn render_ticket_workbook(&self, cx: &mut Context<Self>) -> gpui::Div {
        match (&self.setup, &self.loaded) {
            (None, _) => div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_1()
                .child(rail_empty(labels::WORKBOOK_RAIL_NONE, cx))
                .child(
                    Button::new("workbook-rail-choose")
                        .link()
                        .small()
                        .label(labels::WORKBOOK_RAIL_CHOOSE)
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(WorkbookRailEvent::OpenPhases))),
                ),
            (Some(_), None) => rail_empty(labels::WORKBOOK_RAIL_LOADING, cx),
            (Some(_), Some(Err(()))) => rail_failure(
                "workbook-rail-retry",
                labels::WORKBOOK_RAIL_UNAVAILABLE,
                cx.listener(|rail, _, _, cx| rail.refresh(cx)),
                cx,
            ),
            (Some(setup), Some(Ok(loaded))) => div()
                .flex()
                .flex_col()
                .child(self.render_entries(labels::WORKBOOK_WRITES, &setup.write, loaded, cx))
                .child(self.render_entries(labels::WORKBOOK_READS, &setup.read, loaded, cx)),
        }
    }

    /// One group of entries, each marked written or not yet, with its filed documents opening in the file viewer.
    fn render_entries(&self, title: &'static str, kinds: &[String], loaded: &Loaded, cx: &Context<Self>) -> gpui::Div {
        if kinds.is_empty() {
            return div();
        }
        let mut group = div().flex().flex_col().child(rail_section(title, cx));
        for (index, kind) in kinds.iter().enumerate() {
            if kind == hades::documents::GALLERY_ACCESS {
                if let Some(bundle) = loaded.bundle.as_ref().filter(|bundle| bundle.has_gallery)
                    && let Some(service) = self.domains.documents.clone()
                {
                    group = group.child(
                        crate::components::workbook_gallery::GalleryReader::new(service, self.domains.runtime.clone())
                            .list(&self.ticket, &bundle.gallery, cx),
                    );
                }
                continue;
            }
            let description = loaded
                .entries
                .iter()
                .find(|entry| entry.kind == *kind)
                .map(|entry| entry.description.clone())
                .unwrap_or_default();
            let filed = loaded
                .bundle
                .as_ref()
                .and_then(|bundle| bundle.slots.iter().find(|slot| slot.slot.kind == *kind))
                .map(|slot| slot.documents.as_slice())
                .unwrap_or_default();
            let row = RailRow::new(
                ["workbook-entry-", title, "-", &index.to_string()].concat(),
                mono_text(kind.clone()),
            )
            .meta(description);
            group = group.child(
                if filed.is_empty() {
                    row.mark(MarkState::Waiting).trailing(
                        div()
                            .text_size(px(12.0))
                            .text_color(cx.theme().muted_foreground)
                            .child(labels::WORKBOOK_NOT_WRITTEN),
                    )
                } else {
                    row.mark(MarkState::Landed)
                }
                .render(cx),
            );
            for document in filed {
                let source = FileSource::Document {
                    ticket: self.ticket.clone(),
                    document: document.document_id,
                    version: document.current_version,
                    title: document.title.clone(),
                };
                group = group.child(
                    RailRow::new(
                        ["workbook-document-", &document.document_id.0.to_string()].concat(),
                        document.title.clone(),
                    )
                    .opens()
                    .render(cx)
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(WorkbookRailEvent::OpenFile(source.clone())))),
                );
            }
        }
        group
    }

    /// One workbook row; open, it lists its docs and exemplars, each opening in the file viewer.
    fn render_workbook(&self, workbook: &Workbook, cx: &mut Context<Self>) -> gpui::AnyElement {
        let muted = cx.theme().muted_foreground;
        let id = workbook.id;
        let open = self.expanded.contains(&id);
        let mut row = div().flex().flex_col().child(
            RailRow::new(["workbook-rail-", &id.to_string()].concat(), workbook.name.clone())
                .meta(workbook.description.clone())
                .trailing(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .text_size(px(12.0))
                        .text_color(muted)
                        .child(labels::workbook_tokens(workbook.estimated_tokens_total))
                        .child(
                            Icon::new(if open {
                                IconName::ChevronDown
                            } else {
                                IconName::ChevronRight
                            })
                            .small()
                            .text_color(muted),
                        ),
                )
                .render(cx)
                .cursor_pointer()
                .on_click(cx.listener(move |rail, _, _, cx| rail.toggle_workbook(id, cx))),
        );
        if !open {
            return row.into_any_element();
        }
        for (role, title) in [
            (WorkbookFileRole::Doc, labels::WORKBOOK_RAIL_DOCS),
            (WorkbookFileRole::Exemplar, labels::WORKBOOK_RAIL_EXEMPLARS),
        ] {
            let files: Vec<_> = workbook
                .files
                .iter()
                .filter(|file| file.file.role == role)
                .collect();
            if files.is_empty() {
                continue;
            }
            let mut group = div()
                .pl_4()
                .flex()
                .flex_col()
                .child(rail_section(labels::workbook_file_group(title, files.len()), cx));
            for (index, file) in files.into_iter().enumerate() {
                let source = FileSource::Workbook {
                    project: self.project.clone(),
                    workbook: id,
                    path: file.file.path.clone(),
                };
                let mut file_row = RailRow::new(
                    ["workbook-rail-file-", &id.to_string(), "-", title, &index.to_string()].concat(),
                    mono_text(file.file.path.clone()),
                )
                .opens();
                if file.broken {
                    file_row = file_row
                        .mark(MarkState::Warning)
                        .meta(labels::WORKBOOK_RAIL_MISSING);
                }
                group =
                    group.child(file_row.render(cx).on_click(
                        cx.listener(move |_, _, _, cx| cx.emit(WorkbookRailEvent::OpenFile(source.clone()))),
                    ));
            }
            row = row.child(group);
        }
        row.into_any_element()
    }

    /// The project's workbooks the filter keeps; none while they load, fail or when the filter keeps none.
    fn render_workbooks(&self, keep: impl Fn(&Workbook) -> bool, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let Some(Ok(workbooks)) = &self.project_workbooks else {
            return None;
        };
        let workbooks: Vec<Workbook> = workbooks
            .iter()
            .filter(|workbook| keep(workbook))
            .cloned()
            .collect();
        if workbooks.is_empty() {
            return None;
        }
        let mut list = div().flex().flex_col();
        for workbook in &workbooks {
            list = list.child(self.render_workbook(workbook, cx));
        }
        Some(list)
    }
}

impl Render for WorkbookRail {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let globals = self.globals.clone();
        let project = self.project.clone();
        let named = self.named.clone();
        let own = move |workbook: &Workbook| {
            workbook.level == WorkbookLevel::Project && workbook.project_id.as_deref() == Some(project.as_str())
        };
        let own_named = {
            let own = own.clone();
            let named = named.clone();
            move |workbook: &Workbook| own(workbook) && named.contains(&workbook.id.to_string())
        };
        let own_other = move |workbook: &Workbook| own(workbook) && !named.contains(&workbook.id.to_string());
        let mut loaded = div()
            .flex()
            .flex_col()
            .child(rail_section(labels::WORKBOOK_RAIL_LOADED, cx))
            .child(self.render_ticket_workbook(cx));
        if let Some(globals) = self.render_workbooks(move |workbook| globals.contains(&workbook.id), cx) {
            loaded = loaded
                .child(rail_section(labels::WORKBOOK_RAIL_GLOBALS, cx))
                .child(globals);
        }
        if let Some(named) = self.render_workbooks(own_named, cx) {
            loaded = loaded
                .child(rail_section(labels::WORKBOOK_RAIL_NAMED, cx))
                .child(named);
        }
        let others = match &self.project_workbooks {
            None => Some(rail_empty(labels::WORKBOOK_RAIL_LOADING, cx)),
            Some(Err(())) => Some(rail_failure(
                "workbook-rail-list-retry",
                labels::WORKBOOK_RAIL_UNAVAILABLE,
                cx.listener(|rail, _, _, cx| rail.refresh(cx)),
                cx,
            )),
            Some(Ok(_)) => self.render_workbooks(own_other, cx).map(|list| {
                div()
                    .flex()
                    .flex_col()
                    .child(rail_section(labels::WORKBOOK_RAIL_ALSO, cx))
                    .child(list)
            }),
        };
        div().flex().flex_col().child(loaded).children(others)
    }
}
