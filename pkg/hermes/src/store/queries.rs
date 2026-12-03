//! Answers to questions the store has no unit of its own for: held under their owner until
//! that owner changes.

use std::any::{Any, TypeId};
use std::collections::HashSet;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use aves::bus::BusRpcContext;
use hades::ticket::TicketId;
use serde::{Serialize, de::DeserializeOwned};

use super::host::{Operations, Reads};
use super::types::{GlobalUnit, Scope, State, Store, StoreChange};
use crate::errors::BusError;

type Reading<T, E> = Pin<Box<dyn Future<Output = Result<T, Option<E>>> + Send>>;

/// One question whose answer the store holds: where it is held and how it is read. Both
/// interfaces ask the same question through the same key, so its answer is held once.
pub struct Held<T, E> {
    scope: Scope,
    id: String,
    detail: String,
    read: Box<dyn FnOnce(Reads) -> Reading<T, E> + Send>,
}

impl<T: Send + Sync + 'static, E: 'static> Held<T, E> {
    /// A question that is one published operation: `local` is its typed dispatch on this
    /// machine, and a store that follows a host calls the same operation there.
    pub fn operation<I, Fut>(
        (scope, id, detail): (Scope, String, String),
        operations: fn() -> Operations,
        operation: &'static str,
        input: I,
        local: fn(BusRpcContext, I) -> Fut,
    ) -> Self
    where
        T: DeserializeOwned,
        I: Serialize + Send + 'static,
        Fut: Future<Output = Result<T, E>> + Send + 'static,
    {
        let read = move |reads: Reads| -> Reading<T, E> {
            Box::pin(async move { reads.read(operations, operation, input, local).await })
        };
        Self {
            scope,
            id,
            detail,
            read: Box::new(read),
        }
    }

    /// A question read some other way, such as over the pipe.
    pub fn read_by(
        (scope, id, detail): (Scope, String, String),
        read: impl Future<Output = Result<T, Option<E>>> + Send + 'static,
    ) -> Self {
        Self {
            scope,
            id,
            detail,
            read: Box::new(move |_| -> Reading<T, E> { Box::pin(read) }),
        }
    }

    /// The answer the store holds, stale or not, without reading.
    pub fn held(&self, store: &Store) -> Option<Arc<T>> {
        store.held(self.scope, &self.id, &self.detail)
    }

    /// Whether the last read failed with nothing held.
    pub fn failed(&self, store: &Store) -> bool {
        let key = (TypeId::of::<T>(), self.scope, self.id.clone(), self.detail.clone());
        store
            .state()
            .queries
            .get(&key)
            .is_some_and(|query| query.failed)
    }

    /// The held answer while its owner is unchanged, otherwise one read whose answer is then
    /// held. `Err(None)` is a failed read on the followed host.
    pub async fn ask(self, store: &Store) -> Result<Arc<T>, Option<E>> {
        let reads = store.inner.reads.clone();
        store
            .query(self.scope, &self.id, &self.detail, |_| (self.read)(reads))
            .await
    }
}

impl<T: DeserializeOwned + Send + Sync + 'static> Held<T, BusError> {
    /// A question only a store that follows a host asks: one published operation on that host.
    pub fn on_host<I: Serialize + Send + 'static>(
        (scope, id, detail): (Scope, String, String),
        operations: fn() -> Operations,
        operation: &'static str,
        input: I,
    ) -> Self {
        let read = move |reads: Reads| -> Reading<T, BusError> {
            Box::pin(async move {
                let host = reads.remote.ok_or(None)?;
                host.call(operations(), operation, input)
                    .await
                    .map_err(Some)
            })
        };
        Self {
            scope,
            id,
            detail,
            read: Box::new(read),
        }
    }
}

impl Store {
    /// Answers a question about a project, a ticket or the chat sessions that the store has no unit of its own
    /// for: the held answer while its owner is unchanged, otherwise one `read` whose answer is then held. Askers
    /// of the same question share that one read. A failed re-read answers with the last good value, and a
    /// failed first read with its own error. The owner's change announcement is the cue to ask again.
    pub async fn query<T, E, Fut>(
        &self,
        scope: Scope,
        id: &str,
        detail: &str,
        read: impl FnOnce(BusRpcContext) -> Fut,
    ) -> Result<Arc<T>, E>
    where
        T: Send + Sync + 'static,
        Fut: Future<Output = Result<T, E>>,
    {
        let key = (TypeId::of::<T>(), scope, id.to_owned(), detail.to_owned());
        let reading = {
            let mut state = self.state();
            let query = state.queries.entry(key.clone()).or_default();
            if let Some(held) = query.fresh::<T>() {
                return Ok(held);
            }
            Arc::clone(&query.reading)
        };
        // One asker reads at a time; the ones that waited find its answer held.
        let _reading = reading.lock().await;
        let (held, version) = {
            let mut state = self.state();
            let query = state.queries.entry(key.clone()).or_default();
            if let Some(held) = query.fresh::<T>() {
                return Ok(held);
            }
            (query.held::<T>(), query.version)
        };
        let result = read(self.inner.reads.requests.clone()).await;
        let mut state = self.state();
        let query = state.queries.entry(key).or_default();
        // A change that arrived during the read leaves the answer stale, so the next asker reads again.
        if query.version == version {
            query.stale = false;
        }
        match result {
            Ok(value) => {
                let value = Arc::new(value);
                let erased: Arc<dyn Any + Send + Sync> = value.clone();
                query.value = Some(erased);
                query.failed = false;
                Ok(value)
            }
            Err(error) => {
                query.failed = held.is_none();
                held.ok_or(error)
            }
        }
    }

    /// The answer [`Self::query`] last held for a question, stale or not, without reading. For an
    /// interface that draws synchronously and asks again when the owner's change is announced.
    pub fn held<T: Send + Sync + 'static>(&self, scope: Scope, id: &str, detail: &str) -> Option<Arc<T>> {
        let key = (TypeId::of::<T>(), scope, id.to_owned(), detail.to_owned());
        self.state().queries.get(&key)?.held()
    }

    /// Marks the held answers of one owner stale and announces it, for a caller that has just changed it.
    pub fn invalidate(&self, scope: Scope, id: &str) {
        Self::mark_queries(&mut self.state(), scope, Some(id));
        if scope == Scope::Sessions {
            self.refresh_recipients();
        }
        self.announce(match scope {
            Scope::Project => StoreChange::Project(id.to_owned()),
            Scope::Ticket => StoreChange::Ticket {
                ticket_id: TicketId(id.to_owned()),
                project_id: None,
            },
            Scope::Sessions | Scope::Transcript => StoreChange::Sessions,
            Scope::Global => match GlobalUnit::of_key(id) {
                Some(unit) => StoreChange::Global(unit),
                None => StoreChange::All,
            },
        });
    }

    /// One answer held under a global unit, read like [`Self::query`].
    pub async fn query_global<T, E, Fut>(
        &self,
        unit: GlobalUnit,
        detail: &str,
        read: impl FnOnce(BusRpcContext) -> Fut,
    ) -> Result<Arc<T>, E>
    where
        T: Send + Sync + 'static,
        Fut: Future<Output = Result<T, E>>,
    {
        self.query(Scope::Global, unit.key(), detail, read).await
    }

    /// Marks a global unit stale and announces it, for a caller that has just changed it.
    pub fn invalidate_global(&self, unit: GlobalUnit) {
        Self::mark_queries(&mut self.state(), Scope::Global, Some(unit.key()));
        self.announce(StoreChange::Global(unit));
    }

    pub(super) fn invalidate_ticket_queries(&self, ticket_id: TicketId) {
        let project_id = {
            let mut state = self.state();
            Self::mark_queries(&mut state, Scope::Ticket, Some(&ticket_id.0));
            state
                .tickets
                .get(&ticket_id)
                .and_then(|slot| Some(slot.ticket.as_ref()?.view.ticket.project_id.0.clone()))
        };
        self.announce(StoreChange::Ticket { ticket_id, project_id });
    }

    /// Marks the held answers of one owner, or of every owner in `scope`, stale.
    pub(super) fn mark_queries(state: &mut State, scope: Scope, id: Option<&str>) {
        for ((_, held_scope, held_id, _), query) in &mut state.queries {
            if *held_scope == scope && id.is_none_or(|id| id == held_id) {
                query.stale = true;
                query.version = query.version.wrapping_add(1);
            }
        }
    }

    /// Marks every held answer under one key stale, whatever its owner, and announces each owner once.
    pub(super) fn mark_key(&self, key: &str) {
        let owners = {
            let mut state = self.state();
            let mut owners = HashSet::new();
            for ((_, scope, id, held_key), query) in &mut state.queries {
                if held_key.as_str() == key && *scope == Scope::Project {
                    query.stale = true;
                    query.version = query.version.wrapping_add(1);
                    owners.insert(id.clone());
                }
            }
            owners
        };
        for project in owners {
            self.announce(StoreChange::Project(project));
        }
    }

    pub(super) fn mark_all_queries(&self) {
        {
            let mut state = self.state();
            Self::mark_queries(&mut state, Scope::Project, None);
            Self::mark_queries(&mut state, Scope::Ticket, None);
            Self::mark_queries(&mut state, Scope::Global, None);
        }
        self.announce(StoreChange::All);
        for unit in GlobalUnit::ALL {
            self.announce(StoreChange::Global(unit));
        }
    }
}

/// The questions both interfaces ask, each with the one key its answer is held under.
pub mod shared {
    use corv::{DiscussError, ListSessionsInput, SessionListOutput, dispatch_list_sessions};
    use hades::documents::{
        DocumentId, DocumentsError, GetTicketBundleInput, GetTicketDocumentInput, GetWorkbookSchemaInput,
        ReadTicketDocumentVersionsInput, TicketBundleRetrievedOutput, TicketDocumentRetrievedOutput,
        TicketDocumentVersionsReadOutput, WorkbookSchemaId, WorkbookSchemaRetrievedOutput, dispatch_get_ticket_bundle,
        dispatch_get_ticket_document, dispatch_get_workbook_schema, dispatch_read_ticket_document_versions,
        documents_operation_descriptors_with_root_error,
    };
    use hades::project::{
        ListSonyaScopeSessionsInput, ListWorkbooksInput, ListWorkspaceSetupInput, ProjectError,
        SonyaScopeSessionsListedOutput, WorkbooksListedOutput, WorkspaceSetupListedOutput,
        dispatch_list_sonya_scope_sessions, dispatch_list_workbooks, dispatch_list_workspace_setup,
        project_operation_descriptors_with_root_error,
    };
    use hades::reviews::{
        ListReviewsInput, ReadReviewInput, ReviewError, ReviewId, ReviewReadOutput, ReviewsListedOutput,
        dispatch_list_reviews, dispatch_read_review, review_operation_descriptors_with_root_error,
    };
    use hades::tasks::{
        GetStageTaskInput, ListStageTasksInput, StageTaskReadOutput, StageTasksListedOutput, TaskError, TaskId,
        dispatch_get_stage_task, dispatch_list_stage_tasks, task_operation_descriptors_with_root_error,
    };
    use hades::ticket::TicketId;
    use hades::workshop::{
        ListProjectBuildsInput, ProjectBuildsListedOutput, WorkshopError, dispatch_list_project_builds,
        workshop_operation_descriptors_with_root_error,
    };

    use super::{Held, Scope};

    fn ticket(ticket: &TicketId, detail: String) -> (Scope, String, String) {
        (Scope::Ticket, ticket.0.clone(), detail)
    }

    /// Every conversation.
    pub fn sessions() -> Held<SessionListOutput, DiscussError> {
        Held::operation(
            (Scope::Sessions, String::new(), String::new()),
            corv::discuss_operation_descriptors_with_root_error,
            "listSessions",
            ListSessionsInput {},
            |requests, input| async move { dispatch_list_sessions(&requests, input).await },
        )
    }

    /// Which Sonya conversation belongs to which project or ticket.
    pub fn scopes() -> Held<SonyaScopeSessionsListedOutput, ProjectError> {
        Held::operation(
            (Scope::Sessions, String::new(), String::new()),
            project_operation_descriptors_with_root_error,
            "listSonyaScopeSessions",
            ListSonyaScopeSessionsInput {},
            |requests, input| async move { dispatch_list_sonya_scope_sessions(&requests, input).await },
        )
    }

    /// One stage's tasks.
    pub fn stage_tasks(ticket_id: &TicketId, stage_number: u32) -> Held<StageTasksListedOutput, TaskError> {
        let input = ListStageTasksInput {
            ticket_id: ticket_id.clone(),
            stage_number,
        };
        Held::operation(
            ticket(ticket_id, stage_number.to_string()),
            task_operation_descriptors_with_root_error,
            "listStageTasks",
            input,
            |requests, input| async move { dispatch_list_stage_tasks(&requests, input).await },
        )
    }

    /// One task with its payload.
    pub fn stage_task(ticket_id: &TicketId, task_id: TaskId) -> Held<StageTaskReadOutput, TaskError> {
        Held::operation(
            ticket(ticket_id, ["task:", &task_id.0.to_string()].concat()),
            task_operation_descriptors_with_root_error,
            "getStageTask",
            GetStageTaskInput { task_id },
            |requests, input| async move { dispatch_get_stage_task(&requests, input).await },
        )
    }

    /// A ticket's reviews.
    pub fn reviews(ticket_id: &TicketId) -> Held<ReviewsListedOutput, ReviewError> {
        let input = ListReviewsInput {
            ticket_id: ticket_id.clone(),
        };
        Held::operation(
            ticket(ticket_id, "reviews:list".to_owned()),
            review_operation_descriptors_with_root_error,
            "listReviews",
            input,
            |requests, input| async move { dispatch_list_reviews(&requests, input).await },
        )
    }

    /// One review with its findings.
    pub fn review(ticket_id: &TicketId, review_id: ReviewId) -> Held<ReviewReadOutput, ReviewError> {
        Held::operation(
            ticket(ticket_id, ["reviews:detail:", &review_id.0.to_string()].concat()),
            review_operation_descriptors_with_root_error,
            "readReview",
            ReadReviewInput { review_id },
            |requests, input| async move { dispatch_read_review(&requests, input).await },
        )
    }

    /// A ticket's filed documents by slot.
    pub fn bundle(ticket_id: &TicketId) -> Held<TicketBundleRetrievedOutput, DocumentsError> {
        let input = GetTicketBundleInput {
            ticket_id: ticket_id.clone(),
        };
        Held::operation(
            ticket(ticket_id, String::new()),
            documents_operation_descriptors_with_root_error,
            "getTicketBundle",
            input,
            |requests, input| async move { dispatch_get_ticket_bundle(&requests, input).await },
        )
    }

    /// One filed document's record: its versions and content type.
    pub fn document(
        ticket_id: &TicketId,
        document_id: DocumentId,
    ) -> Held<TicketDocumentRetrievedOutput, DocumentsError> {
        let key = ticket(ticket_id, document_id.0.to_string());
        let input = GetTicketDocumentInput {
            ticket_id: ticket_id.clone(),
            document_id,
        };
        Held::operation(
            key,
            documents_operation_descriptors_with_root_error,
            "getTicketDocument",
            input,
            |requests, input| async move { dispatch_get_ticket_document(&requests, input).await },
        )
    }

    /// One version of a filed document, with the version it is compared with if any.
    pub fn document_versions(
        ticket_id: &TicketId,
        document_id: DocumentId,
        version: i64,
        compare_with: Option<i64>,
    ) -> Held<TicketDocumentVersionsReadOutput, DocumentsError> {
        // One held answer per pair of versions read from the document.
        let mut key = document_id.0.to_string();
        for part in [Some(version), compare_with] {
            key.push('/');
            if let Some(part) = part {
                key.push_str(&part.to_string());
            }
        }
        let input = ReadTicketDocumentVersionsInput {
            ticket_id: ticket_id.clone(),
            document_id,
            version,
            compare_with,
        };
        Held::operation(
            ticket(ticket_id, key),
            documents_operation_descriptors_with_root_error,
            "readTicketDocumentVersions",
            input,
            |requests, input| async move { dispatch_read_ticket_document_versions(&requests, input).await },
        )
    }

    /// One workbook schema, held with the ticket whose stage uses it.
    pub fn workbook_schema(
        ticket_id: &TicketId,
        schema_id: WorkbookSchemaId,
    ) -> Held<WorkbookSchemaRetrievedOutput, DocumentsError> {
        let id = serde_json::to_string(&schema_id).unwrap_or_default();
        Held::operation(
            ticket(ticket_id, ["schema:", &id].concat()),
            documents_operation_descriptors_with_root_error,
            "getWorkbookSchema",
            GetWorkbookSchemaInput { schema_id },
            |requests, input| async move { dispatch_get_workbook_schema(&requests, input).await },
        )
    }

    /// Every workbook, global and per project, held for the project asking.
    pub fn workbooks(project_id: &str) -> Held<WorkbooksListedOutput, ProjectError> {
        let input = ListWorkbooksInput {
            level: None,
            project_id: None,
        };
        Held::operation(
            (Scope::Project, project_id.to_owned(), String::new()),
            project_operation_descriptors_with_root_error,
            "listWorkbooks",
            input,
            |requests, input| async move { dispatch_list_workbooks(&requests, input).await },
        )
    }

    /// A project's build definitions.
    pub fn builds(project_id: &str) -> Held<ProjectBuildsListedOutput, WorkshopError> {
        let input = ListProjectBuildsInput {
            project_id: project_id.to_owned(),
        };
        Held::operation(
            (Scope::Project, project_id.to_owned(), "project-builds".to_owned()),
            workshop_operation_descriptors_with_root_error,
            "listProjectBuilds",
            input,
            |requests, input| async move { dispatch_list_project_builds(&requests, input).await },
        )
    }

    /// A project's workspace setup commands and whether each is approved.
    pub fn workspace_setup(project_id: &str) -> Held<WorkspaceSetupListedOutput, ProjectError> {
        let input = ListWorkspaceSetupInput {
            project_id: project_id.to_owned(),
        };
        Held::operation(
            (Scope::Project, project_id.to_owned(), "setup".to_owned()),
            project_operation_descriptors_with_root_error,
            "listWorkspaceSetup",
            input,
            |requests, input| async move { dispatch_list_workspace_setup(&requests, input).await },
        )
    }
}
