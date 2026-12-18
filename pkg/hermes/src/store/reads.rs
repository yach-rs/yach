//! Reading into the store: the first load, each unit's read with one in flight at a time,
//! and what an interface gets back when it asks.

use std::future::Future;
use std::sync::{Arc, Mutex};

use aves::bus::BusRpcContext;
use serde::Serialize;
use tokio::runtime::Handle;
use tokio::sync::broadcast::{self, error::RecvError};

use hades::project::canvas::ProjectCanvasContext;
use hades::project::{
    CompareProjectUserCopyInput, GetProjectCanvasContextInput, GetProjectInput, ListExecutionRecordsInput,
    ListProjectTasksInput, ListProjectTicketOrderInput, ListProjectsInput, Project, ProjectError, ReadLogoInput,
    ReadProjectChecksInput, dispatch_compare_project_user_copy, dispatch_get_project,
    dispatch_get_project_canvas_context, dispatch_list_execution_records, dispatch_list_project_routines,
    dispatch_list_project_ticket_order, dispatch_list_projects, dispatch_read_logo, dispatch_read_project_checks,
};
use hades::ticket::{
    GetTicketDetailInput, ListTicketViewsInput, TicketDetail, TicketError, TicketId, TicketSudoService,
    dispatch_get_ticket_detail, dispatch_list_ticket_views,
};
use hades::utils::events::YachBroadcast;

use super::builds::LiveLogs;
use super::host::{Reads, RemoteHost};
use super::recipients::Recipients;
use super::types::{
    CHANGE_CAPACITY, CanvasContext, Inner, Landings, ProjectFacts, ProjectList, Scope, Slots, State, Store,
    StoreChange, Stored, StoredTicket, TicketOrder, contexts, facts, landings, orders, project_logos,
};

async fn read_context(reads: Reads, project_id: String) -> Result<ProjectCanvasContext, ()> {
    let input = GetProjectCanvasContextInput { project_id };
    reads
        .project("getProjectCanvasContext", input, |requests, input| async move {
            dispatch_get_project_canvas_context(&requests, input).await
        })
        .await
        .map(|output| output.context)
        .map_err(|_| ())
}

async fn read_facts(reads: Reads, project_id: String) -> Result<ProjectFacts, ()> {
    let id = || project_id.clone();
    let (checks, routines, comparison) = tokio::join!(
        reads.project(
            "readProjectChecks",
            ReadProjectChecksInput { project_id: id() },
            |requests, input| async move { dispatch_read_project_checks(&requests, input).await }
        ),
        reads.project(
            "listProjectRoutines",
            ListProjectTasksInput { project_id: id() },
            |requests, input| async move { dispatch_list_project_routines(&requests, input).await }
        ),
        reads.project(
            "compareProjectUserCopy",
            CompareProjectUserCopyInput { project_id: id() },
            |requests, input| async move { dispatch_compare_project_user_copy(&requests, input).await }
        ),
    );
    Ok(ProjectFacts {
        checks: checks.ok().map(|output| output.checks),
        routines: routines.ok().map(|output| output.tasks),
        comparison: comparison.ok().map(|output| output.comparison),
    })
}

async fn read_project_logo(reads: Reads, project_id: String) -> Result<Option<Vec<u8>>, ()> {
    reads
        .project("readLogo", ReadLogoInput { project_id }, |requests, input| async move {
            dispatch_read_logo(&requests, input).await
        })
        .await
        .map(|output| output.png)
        .map_err(|_| ())
}

async fn read_landings(reads: Reads, project_id: String) -> Result<Landings, ()> {
    let input = ListExecutionRecordsInput { project_id };
    let output = reads
        .project("listExecutionRecords", input, |requests, input| async move {
            dispatch_list_execution_records(&requests, input).await
        })
        .await
        .map_err(|_| ())?;
    Ok((!output.truncated && output.unavailable_peers.is_empty()).then_some(output.records))
}

pub(super) async fn read_orders(reads: Reads, project_id: String) -> Result<TicketOrder, ()> {
    let input = ListProjectTicketOrderInput { project_id };
    reads
        .project("listProjectTicketOrder", input, |requests, input| async move {
            dispatch_list_project_ticket_order(&requests, input).await
        })
        .await
        .map(|output| output.ticket_ids)
        .map_err(|_| ())
}

/// Collects `path: held -> fresh` for every leaf where two JSON values differ.
fn differences(path: String, held: &serde_json::Value, fresh: &serde_json::Value, changes: &mut Vec<String>) {
    use serde_json::Value;
    let child = |key: &str| {
        let mut child = path.clone();
        if !child.is_empty() {
            child.push('.');
        }
        child.push_str(key);
        child
    };
    match (held, fresh) {
        (Value::Object(held), Value::Object(fresh)) => {
            for (key, value) in held {
                differences(child(key), value, fresh.get(key).unwrap_or(&Value::Null), changes);
            }
            for (key, value) in fresh {
                if !held.contains_key(key) {
                    differences(child(key), &Value::Null, value, changes);
                }
            }
        }
        (Value::Array(held), Value::Array(fresh)) => {
            for index in 0..held.len().max(fresh.len()) {
                differences(
                    child(&index.to_string()),
                    held.get(index).unwrap_or(&Value::Null),
                    fresh.get(index).unwrap_or(&Value::Null),
                    changes,
                );
            }
        }
        _ if held != fresh => {
            let mut line = path;
            line.push_str(": ");
            line.push_str(&held.to_string());
            line.push_str(" -> ");
            line.push_str(&fresh.to_string());
            changes.push(line);
        }
        _ => {}
    }
}

/// Reads one ticket's detail from wherever the store reads.
async fn read_ticket_detail(reads: &Reads, ticket_id: &TicketId) -> Result<TicketDetail, TicketError> {
    let input = GetTicketDetailInput {
        ticket_id: ticket_id.clone(),
    };
    reads
        .ticket("getTicketDetail", input, |requests, input| async move {
            dispatch_get_ticket_detail(&requests, input).await
        })
        .await
        .map(|output| output.detail)
        .map_err(|error| error.unwrap_or(TicketError::RemoteExecutionUnavailable))
}

impl Store {
    /// Starts the store: one load now, then one scoped re-read for each broadcast in `events`.
    pub fn start(
        requests: BusRpcContext,
        runtime: Handle,
        events: broadcast::Receiver<YachBroadcast>,
        tickets: Option<Arc<dyn TicketSudoService>>,
    ) -> Self {
        let reads = Reads { requests, remote: None };
        Self::start_reading(reads, runtime, events, tickets)
    }

    /// Starts the same store over a paired host: projects and tickets are read from `host`,
    /// and `events` carries the host's broadcasts. The user it holds is the host's.
    pub fn follow(
        requests: BusRpcContext,
        runtime: Handle,
        host: RemoteHost,
        events: broadcast::Receiver<YachBroadcast>,
    ) -> Self {
        let remote = Some(host);
        Self::start_reading(Reads { requests, remote }, runtime, events, None)
    }

    /// The paired host this store reads from; `None` for this machine's own store.
    pub fn host(&self) -> Option<&RemoteHost> {
        self.inner.reads.remote.as_ref()
    }

    /// Whether both handles are the same store.
    pub fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner)
    }

    /// The broadcasts this store follows, from now on.
    pub fn subscribe_broadcasts(&self) -> broadcast::Receiver<YachBroadcast> {
        self.inner.events.resubscribe()
    }

    /// Reads everything again, for a follower whose host connection dropped and returned.
    pub fn resync(&self) {
        self.reload();
    }

    pub(super) fn start_reading(
        reads: Reads,
        runtime: Handle,
        mut events: broadcast::Receiver<YachBroadcast>,
        tickets: Option<Arc<dyn TicketSudoService>>,
    ) -> Self {
        let (changes, _) = broadcast::channel(CHANGE_CAPACITY);
        let store = Self {
            inner: Arc::new(Inner {
                reads,
                events: events.resubscribe(),
                runtime: runtime.clone(),
                state: Mutex::new(State::default()),
                changes,
                live: LiveLogs::default(),
                recipients: Recipients::default(),
            }),
        };
        store.refresh();
        store.load_tickets();
        store.load_user();
        if let Some(tickets) = tickets {
            runtime.spawn(
                store
                    .clone()
                    .follow_running_builds(tickets, events.resubscribe()),
            );
        }
        let feed = store.clone();
        runtime.spawn(async move {
            loop {
                match events.recv().await {
                    Ok(event) => feed.apply(event),
                    Err(RecvError::Lagged(_)) => feed.reload(),
                    Err(RecvError::Closed) => break,
                }
            }
        });
        store
    }

    /// Announces each change with the unit it concerns.
    pub fn subscribe(&self) -> broadcast::Receiver<StoreChange> {
        self.inner.changes.subscribe()
    }

    /// The latest list; `None` until the first read finishes.
    pub fn projects(&self) -> Option<ProjectList> {
        self.state().projects.clone()
    }

    /// Every ticket in listing order; `None` until the first listing finishes.
    pub fn tickets(&self) -> Option<Result<Vec<StoredTicket>, ()>> {
        let state = self.state();
        state.tickets_loaded.map(|loaded| {
            loaded.map(|()| {
                state
                    .ticket_order
                    .iter()
                    .filter_map(|id| state.tickets.get(id)?.ticket.clone())
                    .collect()
            })
        })
    }

    /// One project's tickets in listing order; `None` until the first listing finishes.
    pub fn project_tickets(&self, project_id: &str) -> Option<Result<Vec<StoredTicket>, ()>> {
        self.tickets().map(|tickets| {
            tickets.map(|tickets| {
                tickets
                    .into_iter()
                    .filter(|ticket| ticket.view.ticket.project_id.0 == project_id)
                    .collect()
            })
        })
    }

    /// One ticket; `None` while the store does not hold it.
    pub fn ticket(&self, ticket_id: &TicketId) -> Option<StoredTicket> {
        self.state().tickets.get(ticket_id)?.ticket.clone()
    }

    /// One project's canvas context; `None` until its first read finishes. An ask after a change starts the
    /// re-read while the last context stays readable, so a project nobody shows is never re-read.
    pub fn canvas_context(&self, project_id: &str) -> Option<CanvasContext> {
        self.ask(project_id, contexts, read_context)
    }

    /// One project's masthead facts, asked for like its canvas context.
    pub fn facts(&self, project_id: &str) -> Option<Stored<ProjectFacts>> {
        self.ask(project_id, facts, read_facts)
    }

    /// The project's saved PNG, fetched separately from the project list and held until it changes.
    pub fn project_logo(&self, project_id: &str) -> Option<Stored<Option<Vec<u8>>>> {
        self.ask(project_id, project_logos, read_project_logo)
    }

    /// One project's landing records, asked for like its canvas context.
    pub fn landings(&self, project_id: &str) -> Option<Stored<Landings>> {
        self.ask(project_id, landings, read_landings)
    }

    /// One project's saved top-to-bottom ticket order; it is re-read whenever the order changes.
    pub fn ticket_order(&self, project_id: &str) -> Option<Stored<TicketOrder>> {
        self.ask(project_id, orders, read_orders)
    }

    /// Reads the saved order again, as after a save that failed.
    pub fn reload_ticket_order(&self, project_id: &str) {
        self.read(project_id.to_owned(), orders, read_orders);
    }

    /// Holds an order the caller has just saved, so it shows before the store's own re-read confirms it.
    pub fn put_ticket_order(&self, project_id: &str, saved: TicketOrder) {
        let changed = self
            .state()
            .orders
            .entry(project_id.to_owned())
            .or_default()
            .store(Ok(saved));
        if changed {
            self.announce(StoreChange::Project(project_id.to_owned()));
        }
    }

    /// Re-reads the project list; the previous list stays readable until the new one arrives, and an overtaken
    /// read is discarded.
    pub fn refresh(&self) {
        let generation = {
            let mut state = self.state();
            state.generation = state.generation.wrapping_add(1);
            state.generation
        };
        let store = self.clone();
        self.inner.runtime.spawn(async move {
            let result = store
                .inner
                .reads
                .project("listProjects", ListProjectsInput {}, |requests, input| async move {
                    dispatch_list_projects(&requests, input).await
                })
                .await
                .map(|output| output.projects)
                .map_err(|_| ());
            // Every listed project's units are loaded once up front, so opening a project shows it at once.
            for project in result.iter().flatten() {
                let known = store.state().contexts.contains_key(&project.id);
                if !known {
                    store.read(project.id.clone(), contexts, read_context);
                    store.read(project.id.clone(), facts, read_facts);
                    store.read(project.id.clone(), landings, read_landings);
                    store.read(project.id.clone(), orders, read_orders);
                }
            }
            let mut state = store.state();
            if state.generation != generation || state.projects.as_ref() == Some(&result) {
                return;
            }
            state.projects = Some(result);
            drop(state);
            store.announce(StoreChange::Projects);
        });
    }

    /// One project's record: from the held list, or read when the list does not hold it.
    pub async fn project(&self, project_id: &str) -> Result<Project, ProjectError> {
        let held = match &self.state().projects {
            Some(Ok(projects)) => projects
                .iter()
                .find(|project| project.id == project_id)
                .cloned(),
            _ => None,
        };
        match held {
            Some(project) => Ok(project),
            None => {
                let input = GetProjectInput {
                    project_id: project_id.to_owned(),
                };
                self.inner
                    .reads
                    .project("getProject", input, |requests, input| async move {
                        dispatch_get_project(&requests, input).await
                    })
                    .await
                    .map(|output| output.project)
                    .map_err(|error| error.unwrap_or(ProjectError::RemoteUnavailable))
            }
        }
    }

    /// One ticket's detail: the held one, or read and then held when the store has none.
    pub async fn ticket_detail(&self, ticket_id: &TicketId) -> Result<Arc<TicketDetail>, TicketError> {
        match self.held_ticket_detail(ticket_id) {
            Some(detail) => Ok(detail),
            None => self.fresh_ticket_detail(ticket_id).await,
        }
    }

    /// Shares the current detail without cloning its view or dispatching a read.
    pub fn held_ticket_detail(&self, ticket_id: &TicketId) -> Option<Arc<TicketDetail>> {
        self.state()
            .tickets
            .get(ticket_id)
            .and_then(|slot| slot.ticket.as_ref()?.detail.clone())
    }

    /// Reads one ticket's detail now, for a check that must not rest on a held value, and holds the answer.
    pub async fn fresh_ticket_detail(&self, ticket_id: &TicketId) -> Result<Arc<TicketDetail>, TicketError> {
        let detail = Arc::new(read_ticket_detail(&self.inner.reads, ticket_id).await?);
        let project_id = detail.view.ticket.project_id.0.clone();
        {
            let mut state = self.state();
            state.tickets.entry(ticket_id.clone()).or_default().ticket = Some(StoredTicket {
                view: detail.view.clone(),
                detail: Some(Arc::clone(&detail)),
            });
            if !state.ticket_order.contains(ticket_id) {
                state.ticket_order.push(ticket_id.clone());
            }
        }
        self.announce(StoreChange::Ticket {
            ticket_id: ticket_id.clone(),
            project_id: Some(project_id.clone()),
        });
        self.announce(StoreChange::Project(project_id));
        self.refresh_recipients();
        Ok(detail)
    }

    /// Reads one ticket again because the user asked, and logs every field where the held copy differed.
    pub async fn reread_ticket(&self, ticket_id: &TicketId) -> Result<(), TicketError> {
        let held = self
            .ticket(ticket_id)
            .and_then(|ticket| serde_json::to_value(&ticket.view).ok());
        let detail = self.fresh_ticket_detail(ticket_id).await?;
        let mut changes = Vec::new();
        match (&held, serde_json::to_value(&detail.view)) {
            (Some(held), Ok(fresh)) => differences(String::new(), held, &fresh, &mut changes),
            (None, _) => changes.push(String::from("the store held no copy")),
            (_, Err(_)) => {}
        }
        tracing::debug!(
            ticket_id = %ticket_id.0,
            stale = !changes.is_empty(),
            ?changes,
            "User refreshed a ticket; fields where the held copy differed from the fresh read"
        );
        Ok(())
    }

    /// Re-reads one ticket; a ticket mid-read is re-read once after it finishes.
    pub fn refresh_ticket(&self, ticket_id: TicketId) {
        self.read_ticket(ticket_id, false);
    }

    /// `changed` is true when a broadcast named the ticket, which also makes what hangs off it stale.
    pub(super) fn read_ticket(&self, ticket_id: TicketId, mut changed: bool) {
        {
            let mut state = self.state();
            let slot = state.tickets.entry(ticket_id.clone()).or_default();
            if slot.reading {
                slot.dirty = true;
                return;
            }
            slot.reading = true;
        }
        let store = self.clone();
        self.inner.runtime.spawn(async move {
            loop {
                let result = read_ticket_detail(&store.inner.reads, &ticket_id).await;
                if let Ok(detail) = &result {
                    tracing::debug!(ticket_id = %ticket_id.0, stage = detail.view.ticket.current_stage, "Hermes read ticket state");
                }
                let (again, project_id) = store.store_ticket(&ticket_id, result, changed);
                store.refresh_recipients();
                // A further read is only ever asked for by a change.
                changed = true;
                store.announce(StoreChange::Ticket {
                    ticket_id: ticket_id.clone(),
                    project_id: project_id.clone(),
                });
                if let Some(project_id) = project_id {
                    store.announce(StoreChange::Project(project_id));
                }
                if !again {
                    break;
                }
            }
        });
    }

    /// Broadcasts were missed, so nothing held can be trusted: everything is read again.
    pub(super) fn reload(&self) {
        self.refresh();
        self.load_tickets();
        self.load_user();
        self.refresh_recipients();
        self.mark_projects_stale();
        self.mark_all_queries();
        let ids = self.state().orders.keys().cloned().collect::<Vec<_>>();
        for id in ids {
            self.read(id, orders, read_orders);
        }
    }

    /// Lists every ticket, then reads each one's detail; an overtaken listing is discarded.
    pub(super) fn load_tickets(&self) {
        let generation = {
            let mut state = self.state();
            state.tickets_generation = state.tickets_generation.wrapping_add(1);
            state.tickets_generation
        };
        let store = self.clone();
        self.inner.runtime.spawn(async move {
            let input = ListTicketViewsInput { project_id: None };
            let result = store
                .inner
                .reads
                .ticket("listTicketViews", input, |requests, input| async move {
                    dispatch_list_ticket_views(&requests, input).await
                })
                .await
                .map(|output| output.tickets);
            let ids = {
                let mut state = store.state();
                if state.tickets_generation != generation {
                    return;
                }
                match result {
                    Ok(views) => {
                        let ids = views
                            .iter()
                            .map(|view| view.ticket.id.clone())
                            .collect::<Vec<_>>();
                        state
                            .tickets
                            .retain(|id, slot| slot.reading || ids.contains(id));
                        for view in views {
                            let slot = state.tickets.entry(view.ticket.id.clone()).or_default();
                            match &mut slot.ticket {
                                Some(ticket) => ticket.view = view,
                                None => slot.ticket = Some(StoredTicket { view, detail: None }),
                            }
                        }
                        state.ticket_order = ids.clone();
                        state.tickets_loaded = Some(Ok(()));
                        ids
                    }
                    Err(_) => {
                        if state.tickets_loaded.is_none() {
                            state.tickets_loaded = Some(Err(()));
                        }
                        Vec::new()
                    }
                }
            };
            store.announce(StoreChange::Tickets);
            store.refresh_recipients();
            for id in ids {
                store.refresh_ticket(id);
            }
        });
    }

    pub(super) fn refresh_tickets_where(&self, matches: impl Fn(&StoredTicket) -> bool) {
        let ids = self
            .state()
            .tickets
            .iter()
            .filter(|(_, slot)| slot.ticket.as_ref().is_some_and(&matches))
            .map(|(id, _)| id.clone())
            .collect::<Vec<_>>();
        for id in ids {
            self.read_ticket(id, true);
        }
    }

    /// Stores one ticket read and, when a change asked for it, marks what hangs off the ticket stale; returns whether to read again and the
    /// ticket's project. A ticket that is gone or hidden leaves the store; any other failure keeps the last read.
    pub(super) fn store_ticket(
        &self,
        ticket_id: &TicketId,
        result: Result<TicketDetail, TicketError>,
        changed: bool,
    ) -> (bool, Option<String>) {
        let mut state = self.state();
        let slot = state.tickets.entry(ticket_id.clone()).or_default();
        let previous = slot
            .ticket
            .as_ref()
            .map(|ticket| ticket.view.ticket.project_id.0.clone());
        match result {
            Ok(detail) => {
                let detail = Arc::new(detail);
                slot.ticket = Some(StoredTicket {
                    view: detail.view.clone(),
                    detail: Some(detail),
                });
            }
            Err(TicketError::NotFound) => slot.ticket = None,
            Err(error) => {
                tracing::warn!(ticket_id = %ticket_id.0, %error, "Ticket read failed; the store keeps its last read");
            }
        }
        let project_id = slot
            .ticket
            .as_ref()
            .map(|ticket| ticket.view.ticket.project_id.0.clone())
            .or(previous);
        let again = std::mem::take(&mut slot.dirty);
        slot.reading = again;
        let held = slot.ticket.is_some();
        if held {
            if !state.ticket_order.contains(ticket_id) {
                state.ticket_order.push(ticket_id.clone());
            }
        } else if !again {
            state.tickets.remove(ticket_id);
            state.ticket_order.retain(|id| id != ticket_id);
        }
        if changed {
            Self::mark_queries(&mut state, Scope::Ticket, Some(&ticket_id.0));
            if let Some(id) = &project_id {
                Self::mark_stale(&mut state, id);
            }
        }
        (again, project_id)
    }

    /// The held value of one unit; `None` until its first read finishes. An ask after a change starts the
    /// re-read while the last value stays readable.
    pub(super) fn ask<T, Fut>(
        &self,
        project_id: &str,
        slots: fn(&mut State) -> &mut Slots<T>,
        read: fn(Reads, String) -> Fut,
    ) -> Option<Stored<T>>
    where
        T: Serialize + Send + Sync + 'static,
        Fut: Future<Output = Result<T, ()>> + Send + 'static,
    {
        let (value, stale) = {
            let mut state = self.state();
            match slots(&mut state).get_mut(project_id) {
                Some(slot) => (slot.value.clone(), std::mem::take(&mut slot.stale)),
                None => (None, true),
            }
        };
        if stale {
            self.read(project_id.to_owned(), slots, read);
        }
        value
    }

    /// Reads one unit, with one read in flight per unit; a unit mid-read is read once more after it finishes.
    pub(super) fn read<T, Fut>(
        &self,
        project_id: String,
        slots: fn(&mut State) -> &mut Slots<T>,
        read: fn(Reads, String) -> Fut,
    ) where
        T: Serialize + Send + Sync + 'static,
        Fut: Future<Output = Result<T, ()>> + Send + 'static,
    {
        {
            let mut state = self.state();
            let slot = slots(&mut state).entry(project_id.clone()).or_default();
            if slot.reading {
                slot.dirty = true;
                return;
            }
            slot.reading = true;
        }
        let store = self.clone();
        self.inner.runtime.spawn(async move {
            loop {
                let result = read(store.inner.reads.clone(), project_id.clone()).await;
                let (again, changed) = {
                    let mut state = store.state();
                    let slot = slots(&mut state).entry(project_id.clone()).or_default();
                    let changed = slot.store(result);
                    let again = std::mem::take(&mut slot.dirty);
                    slot.reading = again;
                    (again, changed)
                };
                if changed {
                    store.announce(StoreChange::Project(project_id.clone()));
                }
                if !again {
                    break;
                }
            }
        });
    }
}

/// A project's tickets in its saved order: the saved positions first, then every ticket not yet placed in
/// `listed` order. Saved IDs no longer listed drop out.
pub fn merge_ticket_order(saved: &[TicketId], listed: &[TicketId]) -> Vec<TicketId> {
    let mut merged = Vec::with_capacity(listed.len());
    for id in saved.iter().chain(listed) {
        if listed.contains(id) && !merged.contains(id) {
            merged.push(id.clone());
        }
    }
    merged
}
