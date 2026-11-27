//! A task's workbooks: the ids its Workbooks fields name, drawn as small labels by workbook name.

use gpui::{App, Div, ParentElement as _, Styled as _, div};
use gpui_kit::component::ActiveTheme as _;
use hades::documents::{GetTicketBundleInput, TicketBundle, dispatch_get_ticket_bundle};
use hades::project::{ListWorkbooksInput, Workbook, WorkbookLevel, dispatch_list_workbooks};
use hades::tasks::{StageTask, StageTasks, TaskFieldKind};
use hades::ticket::TicketId;
use hermes::{GlobalUnit, Scope, SharedProjects};
use serde_json::Value;
use uuid::Uuid;

use crate::labels::tasks as labels;

/// The workbooks a ticket's tasks may name: global workbooks, the project's own, and the ticket's workbook.
#[derive(Clone, Default)]
pub(crate) struct TaskWorkbookChoices {
    pub(crate) workbooks: Vec<Workbook>,
    pub(crate) ticket_workbook: Option<Uuid>,
}

impl TaskWorkbookChoices {
    /// Takes the global and project workbooks and the ticket workbook's id from the store; a failed read
    /// leaves that part empty.
    pub(crate) async fn load(store: &SharedProjects, project_id: String, ticket_id: TicketId) -> Self {
        let workbooks = stored_workbooks(store, &project_id)
            .await
            .map(|workbooks| {
                workbooks
                    .into_iter()
                    .filter(|workbook| {
                        workbook.level == WorkbookLevel::Global || workbook.project_id.as_deref() == Some(&project_id)
                    })
                    .collect()
            })
            .unwrap_or_default();
        let ticket_workbook = stored_bundle(store, &ticket_id)
            .await
            .and_then(|bundle| bundle.workbook_id);
        Self {
            workbooks,
            ticket_workbook,
        }
    }

    /// The name an id resolves to here, or none when nothing here has that id.
    pub(crate) fn name(&self, id: &str) -> Option<String> {
        if self
            .ticket_workbook
            .is_some_and(|ticket| ticket.to_string() == id)
        {
            return Some(labels::TICKET_WORKBOOK.to_owned());
        }
        self.workbooks
            .iter()
            .find(|workbook| workbook.id.to_string() == id)
            .map(|workbook| workbook.name.clone())
    }
}

/// Every workbook, global and per project, as the store holds it for the project asking.
pub(crate) async fn stored_workbooks(store: &SharedProjects, project_id: &str) -> Result<Vec<Workbook>, ()> {
    store
        .query(Scope::Project, project_id, "", |requests| async move {
            dispatch_list_workbooks(
                &requests,
                ListWorkbooksInput {
                    level: None,
                    project_id: None,
                },
            )
            .await
        })
        .await
        .map(|output| output.workbooks.clone())
        .map_err(|_| ())
}

/// One project's own workbooks, held by the store until that project changes.
pub(crate) async fn stored_project_workbooks(store: &SharedProjects, project_id: &str) -> Result<Vec<Workbook>, ()> {
    store
        .query(Scope::Project, project_id, "own", |requests| {
            let project_id = Some(project_id.to_owned());
            async move {
                dispatch_list_workbooks(
                    &requests,
                    ListWorkbooksInput {
                        level: Some(WorkbookLevel::Project),
                        project_id,
                    },
                )
                .await
            }
        })
        .await
        .map(|output| output.workbooks.clone())
        .map_err(|_| ())
}

/// The global workbooks, held once by the store until a change to what every project shares.
pub(crate) async fn stored_global_workbooks(store: &SharedProjects) -> Result<Vec<Workbook>, ()> {
    store
        .query_global(GlobalUnit::Workbooks, "", |requests| async move {
            dispatch_list_workbooks(
                &requests,
                ListWorkbooksInput {
                    level: Some(WorkbookLevel::Global),
                    project_id: None,
                },
            )
            .await
        })
        .await
        .map(|output| output.workbooks.clone())
        .map_err(|_| ())
}

/// A ticket's filed documents, as the store holds them; none when the read failed.
pub(crate) async fn stored_bundle(store: &SharedProjects, ticket_id: &TicketId) -> Option<TicketBundle> {
    store
        .query(Scope::Ticket, &ticket_id.0, "", |requests| {
            let ticket_id = ticket_id.clone();
            async move { dispatch_get_ticket_bundle(&requests, GetTicketBundleInput { ticket_id }).await }
        })
        .await
        .ok()
        .map(|output| output.bundle.clone())
}

/// The workbook ids a task's Workbooks fields name, first occurrence first.
pub(crate) fn task_workbook_ids(stage: &StageTasks, task: &StageTask) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    for field in stage
        .fields_for(task.kind)
        .iter()
        .filter(|field| field.kind == TaskFieldKind::Workbooks)
    {
        if let Some(Value::Array(values)) = task.payload.get(&field.name) {
            for value in values.iter().filter_map(Value::as_str) {
                if !ids.iter().any(|id| id == value) {
                    ids.push(value.to_owned());
                }
            }
        }
    }
    ids
}

/// One small bordered label per workbook the choices know; ids they do not know are left out.
pub(crate) fn workbook_labels(ids: &[String], choices: &TaskWorkbookChoices, cx: &App) -> Option<Div> {
    let names: Vec<String> = ids.iter().filter_map(|id| choices.name(id)).collect();
    if names.is_empty() {
        return None;
    }
    let mut labels = div().flex().flex_wrap().gap_1();
    for name in names {
        labels = labels.child(
            div()
                .px_1()
                .text_xs()
                .border_1()
                .border_color(cx.theme().border)
                .text_color(cx.theme().muted_foreground)
                .child(name),
        );
    }
    Some(labels)
}
