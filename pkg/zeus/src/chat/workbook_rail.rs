//! The chat's Workbook rail: what this phase's agent reads (the ticket workbook, the global workbooks the phase
//! attaches and the project workbooks its tasks name), then the project's other workbooks, collapsed.

use std::collections::HashSet;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    Context, EventEmitter, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, button::ButtonVariants as _};
use hades::documents::{
    GetWorkbookSchemaInput, StageWorkbook, TicketBundle, WorkbookEntry, dispatch_get_workbook_schema,
};
use hades::project::{
    ResolveWorkbooksInput, Workbook, WorkbookFileRole, WorkbookLevel, dispatch_resolve_workbooks,
};
use hades::tasks::{ListStageTasksInput, dispatch_list_stage_tasks};
use hades::ticket::TicketId;
use hermes::{Scope, SharedProjects};
use uuid::Uuid;

use crate::application::shell::services::DomainServices;
use crate::application::theme::mono_text;
use crate::components::project_store::ProjectStore;
use crate::components::task_workbooks::{stored_bundle, stored_workbooks, task_workbook_ids};
use crate::components::{Button, Icon};
use crate::labels::tasks::rail_subtitle;
use crate::labels::workshop as labels;

/// What the rail has read: the ticket workbook's name and entries, and the ticket's filed documents.
struct Loaded {
    name: String,
    entries: Vec<WorkbookEntry>,
    bundle: Option<TicketBundle>,
}

/// Asks the chat page to open Workshop → Phases, where a phase chooses its workbook.
pub(super) enum WorkbookRailEvent {
    OpenPhases,
}

/// The file shown open under its workbook, and its text once read.
struct OpenFile {
    workbook: Uuid,
    path: String,
    text: Option<Result<String, ()>>,
}

pub(super) struct WorkbookRail {
    ticket: TicketId,
    project: String,
    stage: String,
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
    open_file: Option<OpenFile>,
    generation: u64,
    _watch: [Option<Subscription>; 2],
}

impl EventEmitter<WorkbookRailEvent> for WorkbookRail {}

impl WorkbookRail {
    #[expect(clippy::too_many_arguments, reason = "The rail is opened with the phase it describes")]
    pub(super) fn new(
        ticket: TicketId,
        project: String,
        stage: String,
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
            stage,
            stage_number,
            setup,
            globals,
            domains,
            loaded: None,
            project_workbooks: None,
            named: Vec::new(),
            expanded: HashSet::new(),
            open_file: None,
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
            let Ok((ticket, project, named)) = spawned.await else { return };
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
        Ok(Loaded {
            name: workbook.schema.name.clone(),
            entries,
            bundle,
        })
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

    /// Opens one file's text under its workbook, or closes it when it is already open.
    fn toggle_file(&mut self, workbook: Uuid, path: String, cx: &mut Context<Self>) {
        if self
            .open_file
            .as_ref()
            .is_some_and(|open| open.workbook == workbook && open.path == path)
        {
            self.open_file = None;
            cx.notify();
            return;
        }
        self.open_file = Some(OpenFile {
            workbook,
            path: path.clone(),
            text: None,
        });
        let store = self.domains.store.clone();
        let project_id = self.project.clone();
        let wanted = path.clone();
        let spawned = self.domains.runtime.spawn(async move {
            let key = ["workbook-text:", &workbook.to_string()].concat();
            let output = store
                .query(Scope::Project, &project_id, &key, |requests| {
                    let project_id = Some(project_id.clone());
                    async move {
                        dispatch_resolve_workbooks(
                            &requests,
                            ResolveWorkbooksInput {
                                project_id,
                                workbook_ids: vec![workbook.to_string()],
                            },
                        )
                        .await
                    }
                })
                .await
                .map_err(|_| ())?;
            output
                .resolved
                .docs
                .iter()
                .chain(output.resolved.exemplars.iter())
                .find(|text| text.file.path == wanted)
                .map(|text| text.text.clone())
                .ok_or(())
        });
        cx.spawn(async move |weak, cx| {
            let text = spawned.await.unwrap_or(Err(()));
            let _ = weak.update(cx, |rail, cx| {
                if let Some(open) = &mut rail.open_file
                    && open.workbook == workbook
                    && open.path == path
                {
                    open.text = Some(text);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// A small muted label leading one part of the rail.
    fn label(text: impl Into<gpui::SharedString>, cx: &Context<Self>) -> gpui::Div {
        div()
            .text_size(px(13.0))
            .text_color(cx.theme().muted_foreground)
            .child(text.into())
    }

    /// One section: a ruled label over its rows.
    fn section(title: &'static str, cx: &Context<Self>) -> gpui::Div {
        div()
            .flex()
            .flex_col()
            .gap_2()
            .pt_3()
            .border_t_1()
            .border_color(cx.theme().border)
            .child(Self::label(title, cx))
    }

    /// The ticket workbook: what this phase writes and reads, each entry with its filed documents.
    fn render_ticket_workbook(&self, cx: &mut Context<Self>) -> gpui::Div {
        let muted = cx.theme().muted_foreground;
        match (&self.setup, &self.loaded) {
            (None, _) => div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_1()
                .child(labels::WORKBOOK_RAIL_NONE)
                .child(
                    Button::new("workbook-rail-choose")
                        .link()
                        .small()
                        .label(labels::WORKBOOK_RAIL_CHOOSE)
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(WorkbookRailEvent::OpenPhases))),
                ),
            (Some(_), None) => div().text_color(muted).child(labels::WORKBOOK_RAIL_LOADING),
            (Some(_), Some(Err(()))) => div().text_color(muted).child(labels::WORKBOOK_RAIL_UNAVAILABLE),
            (Some(setup), Some(Ok(loaded))) => div()
                .flex()
                .flex_col()
                .gap_2()
                .child(div().child(rail_subtitle(&self.stage, &loaded.name)))
                .child(self.render_entries(labels::WORKBOOK_WRITES, &setup.write, loaded, cx))
                .child(self.render_entries(labels::WORKBOOK_READS, &setup.read, loaded, cx)),
        }
    }

    /// One heading and its entries, each with the documents filed under it or a quiet not-written line.
    fn render_entries(&self, title: &'static str, kinds: &[String], loaded: &Loaded, cx: &Context<Self>) -> gpui::Div {
        let theme = cx.theme();
        let mut group = div().flex().flex_col().gap_1().child(Self::label(title, cx));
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
                .py_2()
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

    /// One workbook, collapsed to its name, description and size; expanded it lists its docs and exemplars.
    fn render_workbook(&self, workbook: &Workbook, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let border = theme.border;
        let warning = theme.warning;
        let inset = theme.secondary;
        let id = workbook.id;
        let open = self.expanded.contains(&id);
        let header = div()
            .id(["workbook-rail-", &id.to_string()].concat())
            .cursor_pointer()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .on_click(cx.listener(move |rail, _, _, cx| rail.toggle_workbook(id, cx)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        Icon::new(if open { IconName::ChevronDown } else { IconName::ChevronRight })
                            .small()
                            .text_color(muted),
                    )
                    .child(div().flex_1().min_w_0().truncate().child(workbook.name.clone()))
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(12.0))
                            .text_color(muted)
                            .child(labels::workbook_tokens(workbook.estimated_tokens_total)),
                    ),
            )
            .when(!workbook.description.is_empty(), |header| {
                header.child(
                    div()
                        .pl(px(22.0))
                        .text_sm()
                        .text_color(muted)
                        .truncate()
                        .child(workbook.description.clone()),
                )
            });
        let mut row = div()
            .flex()
            .flex_col()
            .gap_2()
            .py_2()
            .border_t_1()
            .border_color(border)
            .child(header);
        if open {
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
                    .pl(px(22.0))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(Self::label(labels::workbook_file_group(title, files.len()), cx));
                for (index, file) in files.into_iter().enumerate() {
                    let path = file.file.path.clone();
                    let shown = self
                        .open_file
                        .as_ref()
                        .filter(|open| open.workbook == id && open.path == path);
                    let click_path = path.clone();
                    group = group.child(
                        div()
                            .id(["workbook-rail-file-", &id.to_string(), "-", title, &index.to_string()].concat())
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_size(px(12.0))
                            .on_click(cx.listener(move |rail, _, _, cx| {
                                rail.toggle_file(id, click_path.clone(), cx)
                            }))
                            .child(div().min_w_0().truncate().child(mono_text(path)))
                            .when(file.broken, |line| {
                                line.child(Icon::new(IconName::TriangleAlert).xsmall().text_color(warning))
                                    .child(div().text_color(warning).child(labels::WORKBOOK_RAIL_MISSING))
                            }),
                    );
                    if let Some(open) = shown {
                        let text = match &open.text {
                            None => div().text_color(muted).child(labels::WORKBOOK_RAIL_FILE_LOADING),
                            Some(Err(())) => div().text_color(muted).child(labels::WORKBOOK_RAIL_FILE_UNAVAILABLE),
                            Some(Ok(text)) => div().text_size(px(12.0)).child(mono_text(text.clone())),
                        };
                        group = group.child(
                            div()
                                .id(["workbook-rail-text-", &id.to_string()].concat())
                                .max_h(px(280.0))
                                .overflow_y_scroll()
                                .p_2()
                                .bg(inset)
                                .border_1()
                                .border_color(border)
                                .child(text),
                        );
                    }
                }
                row = row.child(group);
            }
        }
        row.into_any_element()
    }

    /// The workbooks the filter keeps, or one quiet line when there are none.
    fn render_workbooks(
        &self,
        none: Option<&'static str>,
        keep: impl Fn(&Workbook) -> bool,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Div> {
        let muted = cx.theme().muted_foreground;
        let workbooks: Vec<Workbook> = match &self.project_workbooks {
            None => return Some(div().text_color(muted).child(labels::WORKBOOK_RAIL_LOADING)),
            Some(Err(())) => return Some(div().text_color(muted).child(labels::WORKBOOK_RAIL_UNAVAILABLE)),
            Some(Ok(workbooks)) => workbooks.iter().filter(|workbook| keep(workbook)).cloned().collect(),
        };
        if workbooks.is_empty() {
            return none.map(|none| div().text_color(muted).child(none));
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
        let mut loaded = Self::section(labels::WORKBOOK_RAIL_LOADED, cx).child(self.render_ticket_workbook(cx));
        if let Some(globals) = self.render_workbooks(
            Some(labels::WORKBOOK_RAIL_GLOBALS_NONE),
            move |workbook| globals.contains(&workbook.id),
            cx,
        ) {
            loaded = loaded.child(globals);
        }
        if let Some(named) = self.render_workbooks(Some(labels::WORKBOOK_RAIL_TASKS_NONE), own_named, cx) {
            loaded = loaded.child(named);
        }
        let others = self
            .render_workbooks(None, own_other, cx)
            .map(|list| Self::section(labels::WORKBOOK_RAIL_ALSO, cx).child(list));
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(Self::label(labels::WORKBOOK_RAIL_SUBTITLE, cx))
            .child(loaded)
            .children(others)
    }
}
