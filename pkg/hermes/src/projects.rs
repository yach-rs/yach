//! The one store every interface reads projects, tickets and the user's own state from. It holds the project
//! list; per project its canvas context, masthead facts, landings and ticket order; one entry per ticket; and the
//! user's profile, avatar, sticky notes and saved responses. It is loaded once at
//! start and from then on fed by the bus broadcasts, each of which touches only the unit it names. Every change
//! is announced with the unit it concerns, so an interface redraws only what it shows.

use std::any::{Any, TypeId};
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use aves::bus::BusRpcContext;
use aves::flow::FlowBroadcast;
use corv::DiscussBroadcast;
use serde::Serialize;
use tokio::runtime::Handle;
use tokio::sync::Mutex as AsyncMutex;
use tokio::sync::broadcast::{self, error::RecvError};

use hades::documents::DocumentsBroadcast;
use hades::gate::GateBroadcast;
use hades::project::canvas::ProjectCanvasContext;
use hades::project::{
    CompareProjectUserCopyInput, GetProjectCanvasContextInput, GetProjectInput, ListExecutionRecordsInput,
    ListProjectTasksInput, ListProjectTicketOrderInput, ListProjectsInput, Project, ProjectBroadcast,
    ProjectChecksRead, ProjectError, ProjectExecutionRecord, ProjectRefComparison, ProjectTaskView,
    ReadProjectChecksInput, dispatch_compare_project_user_copy, dispatch_get_project,
    dispatch_get_project_canvas_context, dispatch_list_execution_records, dispatch_list_project_routines,
    dispatch_list_project_ticket_order, dispatch_list_projects, dispatch_read_project_checks,
};
use hades::reviews::ReviewBroadcast;
use hades::tasks::TaskBroadcast;
use hades::ticket::{
    EntryStatus, GetTicketDetailInput, ListTicketViewsInput, SequenceDefinition, TicketBroadcast, TicketDetail,
    TicketError, TicketId, TicketReadView, TicketState, TicketSudoService, dispatch_get_ticket_detail,
    dispatch_list_ticket_views,
};
use hades::user::UserBroadcast;
use hades::utils::events::YachBroadcast;
use hades::workshop::WorkshopBroadcast;

mod builds;
mod models;
pub use models::ModelCatalog;
mod recipients;
pub use recipients::{MessageRecipient, MessageRecipientAddress};
mod user;

use builds::LiveLogs;
pub use builds::{BuildLogs, BuildRunFeed, RunningBuilds};
use user::UserUnits;
pub use user::{Avatar, UserUnit};

const CHANGE_CAPACITY: usize = 256;

/// The query key a project's flow list is held under; a flow definition change makes it stale.
pub const FLOWS_KEY: &str = "flows";

/// The latest project read: the projects, or `Err` when the read failed.
pub type ProjectList = Result<Vec<Project>, ()>;

/// The latest read of one unit of a project, or `Err` when it failed and none succeeded before.
pub type Stored<T> = Result<Arc<T>, ()>;

/// A project's saved ticket order, top to bottom.
pub type TicketOrder = Vec<TicketId>;

/// The latest canvas context read for one project.
pub type CanvasContext = Stored<ProjectCanvasContext>;

/// A project's landing records; `None` when the listing was cut short or a peer could not be reached.
pub type Landings = Option<Vec<ProjectExecutionRecord>>;

/// The figures a project's masthead shows; each is `None` when its read failed.
#[derive(Clone, Serialize)]
pub struct ProjectFacts {
    pub checks: Option<ProjectChecksRead>,
    pub routines: Option<Vec<ProjectTaskView>>,
    pub comparison: Option<ProjectRefComparison>,
}

/// One ticket as the store holds it: its list view, and its detail once that has been read.
#[derive(Clone)]
pub struct StoredTicket {
    pub view: TicketReadView,
    pub detail: Option<Arc<TicketDetail>>,
}

/// What changed in the store; a receiver that lags re-reads everything it shows.
#[derive(Clone, Debug)]
pub enum StoreChange {
    /// The project list.
    Projects,
    /// One project's context, facts, landings or ticket order, or the need to ask for them again.
    Project(String),
    /// One ticket, with the project it belongs to when known.
    Ticket {
        ticket_id: TicketId,
        project_id: Option<String>,
    },
    /// The set of tickets was loaded again.
    Tickets,
    /// The chat sessions: their list, their Sonya associations or the archived ones.
    Sessions,
    /// One of the user's own units.
    User(UserUnit),
    /// One unit of what every project shares.
    Global(GlobalUnit),
    /// Held answers of every project and ticket may be stale.
    All,
}

/// What every project shares, held once rather than once per project. Each unit is marked stale only by the
/// broadcast that names it.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum GlobalUnit {
    /// The Workshop's work items, builds, trials, links, patches, suggestions and drafts.
    Workshop,
    /// The global workbooks.
    Workbooks,
    /// The workbook schema catalog and its templates.
    WorkbookCatalog,
    /// The reviewer quorum policies.
    Policies,
    /// The task schemas and task lists.
    TaskSchemas,
    /// Reusable review schemas.
    ReviewSchemas,
    /// Permission sets, references and per-project assignments.
    Permissions,
    /// This machine's status and its peers.
    Machine,
    /// Root custody, certified machines, the trust anchor, the Sonya key and the personal descriptor.
    Enclave,
    /// The personal chain's state and validators.
    PersonalChain,
    /// Sharing receipts, sharing notices and received-story notices.
    Sharing,
    /// Flow executions, active and finished, and where delegated ones run.
    Executions,
    /// Running builds and the sessions that requested them.
    RunningBuilds,
    /// Custom agents, skills, teams and what each provider has installed.
    DiscussCatalog,
    /// Display metadata from the last good models.dev catalog.
    Models,
}

impl GlobalUnit {
    const ALL: [Self; 15] = [
        Self::Workshop,
        Self::Workbooks,
        Self::WorkbookCatalog,
        Self::Policies,
        Self::TaskSchemas,
        Self::ReviewSchemas,
        Self::Permissions,
        Self::Machine,
        Self::Enclave,
        Self::PersonalChain,
        Self::Sharing,
        Self::Executions,
        Self::RunningBuilds,
        Self::DiscussCatalog,
        Self::Models,
    ];

    /// The owner id the unit's answers are held under.
    fn key(self) -> &'static str {
        match self {
            Self::Workshop => "workshop",
            Self::Workbooks => "workbooks",
            Self::WorkbookCatalog => "workbook-catalog",
            Self::Policies => "policies",
            Self::TaskSchemas => "task-schemas",
            Self::ReviewSchemas => "review-schemas",
            Self::Machine => "machine",
            Self::Enclave => "enclave",
            Self::PersonalChain => "personal-chain",
            Self::Sharing => "sharing",
            Self::Executions => "executions",
            Self::RunningBuilds => "running-builds",
            Self::DiscussCatalog => "discuss-catalog",
            Self::Models => "models",
            Self::Permissions => "permissions",
        }
    }

    fn of_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|unit| unit.key() == key)
    }
}

/// What a held query answer belongs to; a change to that owner makes the answer stale.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Scope {
    Project,
    Ticket,
    Sessions,
    Global,
}

/// Cloneable handle to the shared store.
#[derive(Clone)]
pub struct SharedProjects {
    inner: Arc<Inner>,
}

struct Inner {
    requests: BusRpcContext,
    runtime: Handle,
    state: Mutex<State>,
    changes: broadcast::Sender<StoreChange>,
    live: LiveLogs,
    recipients: recipients::Recipients,
}

#[derive(Default)]
struct State {
    running_builds: Option<Stored<RunningBuilds>>,
    models: Option<Arc<ModelCatalog>>,
    model_logos: HashMap<String, models::Logo>,
    projects: Option<ProjectList>,
    generation: u64,
    contexts: Slots<ProjectCanvasContext>,
    facts: Slots<ProjectFacts>,
    landings: Slots<Landings>,
    orders: Slots<TicketOrder>,
    queries: HashMap<QueryKey, Query>,
    tickets: HashMap<TicketId, TicketSlot>,
    /// Listing order of the tickets; a ticket created later is appended.
    ticket_order: Vec<TicketId>,
    /// `None` until the first ticket listing finishes; `Err` when it failed and none succeeded before.
    tickets_loaded: Option<Result<(), ()>>,
    tickets_generation: u64,
    user: UserUnits,
}

type Slots<T> = HashMap<String, Slot<T>>;

/// A query is identified by the type of its answer, its owner and any further detail of the question, so two
/// questions never share an answer and the held value always has the type asked for.
type QueryKey = (TypeId, Scope, String, String);

/// One held query answer, whether its owner changed since it was read, how many changes it has seen, and the
/// lock its readers take turns on.
#[derive(Default)]
struct Query {
    value: Option<Arc<dyn Any + Send + Sync>>,
    stale: bool,
    version: u64,
    reading: Arc<AsyncMutex<()>>,
}

impl Query {
    fn held<T: Send + Sync + 'static>(&self) -> Option<Arc<T>> {
        self.value.clone()?.downcast::<T>().ok()
    }

    /// The held answer, unless its owner changed since it was read.
    fn fresh<T: Send + Sync + 'static>(&self) -> Option<Arc<T>> {
        if self.stale { None } else { self.held() }
    }
}

/// One unit of one project: the last read and its encoding, whether a read is running, whether another was
/// asked for during it, and whether a change has arrived since the last ask.
struct Slot<T> {
    value: Option<Stored<T>>,
    encoded: Option<Vec<u8>>,
    reading: bool,
    dirty: bool,
    stale: bool,
}

impl<T> Default for Slot<T> {
    fn default() -> Self {
        Self {
            value: None,
            encoded: None,
            reading: false,
            dirty: false,
            stale: false,
        }
    }
}

impl<T: Serialize> Slot<T> {
    /// Stores one read and returns whether the held value changed. A failed re-read keeps the last good value,
    /// and an identical one keeps the value the interfaces already show.
    fn store(&mut self, result: Result<T, ()>) -> bool {
        match result {
            Ok(value) => {
                let encoded = serde_json::to_vec(&value).ok();
                if encoded.is_some() && encoded == self.encoded && matches!(self.value, Some(Ok(_))) {
                    return false;
                }
                self.value = Some(Ok(Arc::new(value)));
                self.encoded = encoded;
                true
            }
            Err(()) if matches!(self.value, Some(Ok(_))) => false,
            Err(()) => {
                self.value = Some(Err(()));
                self.encoded = None;
                true
            }
        }
    }
}

/// One ticket: the last read, whether a read is running, and whether a change arrived during it.
#[derive(Default)]
struct TicketSlot {
    ticket: Option<StoredTicket>,
    reading: bool,
    dirty: bool,
}

fn contexts(state: &mut State) -> &mut Slots<ProjectCanvasContext> {
    &mut state.contexts
}

fn facts(state: &mut State) -> &mut Slots<ProjectFacts> {
    &mut state.facts
}

fn landings(state: &mut State) -> &mut Slots<Landings> {
    &mut state.landings
}

fn orders(state: &mut State) -> &mut Slots<TicketOrder> {
    &mut state.orders
}

async fn read_context(requests: BusRpcContext, project_id: String) -> Result<ProjectCanvasContext, ()> {
    dispatch_get_project_canvas_context(&requests, GetProjectCanvasContextInput { project_id })
        .await
        .map(|output| output.context)
        .map_err(|_| ())
}

async fn read_facts(requests: BusRpcContext, project_id: String) -> Result<ProjectFacts, ()> {
    let (checks, routines, comparison) = tokio::join!(
        dispatch_read_project_checks(
            &requests,
            ReadProjectChecksInput {
                project_id: project_id.clone()
            }
        ),
        dispatch_list_project_routines(
            &requests,
            ListProjectTasksInput {
                project_id: project_id.clone()
            }
        ),
        dispatch_compare_project_user_copy(&requests, CompareProjectUserCopyInput { project_id }),
    );
    Ok(ProjectFacts {
        checks: checks.ok().map(|output| output.checks),
        routines: routines.ok().map(|output| output.tasks),
        comparison: comparison.ok().map(|output| output.comparison),
    })
}

async fn read_landings(requests: BusRpcContext, project_id: String) -> Result<Landings, ()> {
    let output = dispatch_list_execution_records(&requests, ListExecutionRecordsInput { project_id })
        .await
        .map_err(|_| ())?;
    Ok((!output.truncated && output.unavailable_peers.is_empty()).then_some(output.records))
}

async fn read_orders(requests: BusRpcContext, project_id: String) -> Result<TicketOrder, ()> {
    dispatch_list_project_ticket_order(&requests, ListProjectTicketOrderInput { project_id })
        .await
        .map(|output| output.ticket_ids)
        .map_err(|_| ())
}

impl SharedProjects {
    /// Starts the store: one load now, then one scoped re-read for each broadcast in `events`.
    pub fn start(
        requests: BusRpcContext,
        runtime: Handle,
        mut events: broadcast::Receiver<YachBroadcast>,
        tickets: Option<Arc<dyn TicketSudoService>>,
    ) -> Self {
        let (changes, _) = broadcast::channel(CHANGE_CAPACITY);
        let store = Self {
            inner: Arc::new(Inner {
                requests,
                runtime: runtime.clone(),
                state: Mutex::new(State::default()),
                changes,
                live: LiveLogs::default(),
                recipients: recipients::Recipients::default(),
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
            let result = dispatch_list_projects(&store.inner.requests, ListProjectsInput {})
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
        let result = read(self.inner.requests.clone()).await;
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
                Ok(value)
            }
            Err(error) => held.ok_or(error),
        }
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
            Scope::Sessions => StoreChange::Sessions,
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
            None => dispatch_get_project(
                &self.inner.requests,
                GetProjectInput {
                    project_id: project_id.to_owned(),
                },
            )
            .await
            .map(|output| output.project),
        }
    }

    /// One ticket's detail: the held one, or read and then held when the store has none.
    pub async fn ticket_detail(&self, ticket_id: &TicketId) -> Result<Arc<TicketDetail>, TicketError> {
        let held = self
            .state()
            .tickets
            .get(ticket_id)
            .and_then(|slot| slot.ticket.as_ref()?.detail.clone());
        match held {
            Some(detail) => Ok(detail),
            None => self.fresh_ticket_detail(ticket_id).await,
        }
    }

    /// Reads one ticket's detail now, for a check that must not rest on a held value, and holds the answer.
    pub async fn fresh_ticket_detail(&self, ticket_id: &TicketId) -> Result<Arc<TicketDetail>, TicketError> {
        let detail = dispatch_get_ticket_detail(
            &self.inner.requests,
            GetTicketDetailInput {
                ticket_id: ticket_id.clone(),
            },
        )
        .await?
        .detail;
        let detail = Arc::new(detail);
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

    /// Re-reads one ticket; a ticket mid-read is re-read once after it finishes.
    pub fn refresh_ticket(&self, ticket_id: TicketId) {
        self.read_ticket(ticket_id, false);
    }

    /// `changed` is true when a broadcast named the ticket, which also makes what hangs off it stale.
    fn read_ticket(&self, ticket_id: TicketId, mut changed: bool) {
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
                let result = dispatch_get_ticket_detail(
                    &store.inner.requests,
                    GetTicketDetailInput {
                        ticket_id: ticket_id.clone(),
                    },
                )
                .await;
                let (again, project_id) = store.store_ticket(&ticket_id, result.map(|output| output.detail), changed);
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

    fn state(&self) -> MutexGuard<'_, State> {
        self.inner
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn announce(&self, change: StoreChange) {
        let _ = self.inner.changes.send(change);
    }

    /// Re-reads only the unit a broadcast names.
    fn apply(&self, event: YachBroadcast) {
        if !matches!(event, YachBroadcast::Ticket(TicketBroadcast::BuildRunChanged { .. }))
            && matches!(
                event,
                YachBroadcast::Project(_) | YachBroadcast::Ticket(_) | YachBroadcast::Discuss(_)
            )
        {
            Self::mark_queries(&mut self.state(), Scope::Sessions, None);
            self.announce(StoreChange::Sessions);
            self.refresh_recipients();
        }
        self.apply_user(&event);
        self.apply_machine(&event);
        let changed_run = match &event {
            YachBroadcast::Ticket(TicketBroadcast::BuildRunChanged { run_id, .. }) => Some(*run_id),
            _ => None,
        };
        self.apply_event(event);
        // The row is marked stale first, so followers who ask again read the run's current state.
        if let Some(run_id) = changed_run {
            self.inner.live.end(run_id);
        }
    }

    /// Marks the machine-wide units a broadcast concerns. Nothing is read until a view asks again.
    fn apply_machine(&self, event: &YachBroadcast) {
        match event {
            YachBroadcast::Machine(_) => self.invalidate_global(GlobalUnit::Machine),
            YachBroadcast::Enclave(_) => self.invalidate_global(GlobalUnit::Enclave),
            // The certified machines are read for the user's public id, which the profile carries.
            YachBroadcast::User(UserBroadcast::StateChanged) => {
                self.invalidate_global(GlobalUnit::Enclave);
                self.invalidate_global(GlobalUnit::PersonalChain);
            }
            YachBroadcast::Coordination(_) => {
                self.invalidate_global(GlobalUnit::PersonalChain);
                self.invalidate_global(GlobalUnit::Sharing);
            }
            YachBroadcast::Project(ProjectBroadcast::ProjectChanged { .. }) => {
                self.invalidate_global(GlobalUnit::Sharing);
            }
            YachBroadcast::Flow(
                FlowBroadcast::ExecutionStatusChanged { .. }
                | FlowBroadcast::Started { .. }
                | FlowBroadcast::Aborted { .. },
            ) => self.invalidate_global(GlobalUnit::Executions),
            YachBroadcast::Discuss(
                DiscussBroadcast::CatalogChanged
                | DiscussBroadcast::ProviderRuntimeChanged { .. }
                | DiscussBroadcast::ProviderRemoved { .. },
            ) => self.invalidate_global(GlobalUnit::DiscussCatalog),
            _ => {}
        }
    }

    /// Marks and re-reads the unit one broadcast names.
    fn apply_event(&self, event: YachBroadcast) {
        match event {
            YachBroadcast::Ticket(TicketBroadcast::BuildRunChanged {
                ticket_id: Some(ticket_id),
                ..
            }) => {
                let needs_refresh = self.state().tickets.get(&ticket_id).is_none_or(|slot| {
                    slot.ticket.as_ref().is_none_or(|stored| {
                        let ticket = &stored.view.ticket;
                        ticket.state != TicketState::Active
                            || !ticket.entries.iter().any(|entry| {
                                entry.stage_number == ticket.current_stage
                                    && entry.status == EntryStatus::Running
                                    && matches!(entry.definition, SequenceDefinition::Stage { .. })
                            })
                    })
                });
                self.invalidate_ticket_queries(ticket_id.clone());
                if needs_refresh {
                    self.refresh_ticket(ticket_id);
                }
            }
            YachBroadcast::Task(TaskBroadcast::TasksChanged { ticket_id })
            | YachBroadcast::Documents(DocumentsBroadcast::DocumentsChanged { ticket_id })
            | YachBroadcast::Reviews(ReviewBroadcast::ReviewsChanged { ticket_id }) => {
                self.invalidate_ticket_queries(ticket_id);
            }
            YachBroadcast::Workshop(
                WorkshopBroadcast::Trials | WorkshopBroadcast::Suggestions | WorkshopBroadcast::Drafts,
            ) => {
                self.invalidate_global(GlobalUnit::Workshop);
            }
            YachBroadcast::Gate(GateBroadcast::PoliciesChanged) => self.invalidate_global(GlobalUnit::Policies),
            YachBroadcast::Workshop(WorkshopBroadcast::Permissions) => self.invalidate_global(GlobalUnit::Permissions),
            YachBroadcast::Task(TaskBroadcast::SchemasChanged) => self.invalidate_global(GlobalUnit::TaskSchemas),
            YachBroadcast::Reviews(ReviewBroadcast::SchemasChanged) => {
                self.invalidate_global(GlobalUnit::ReviewSchemas)
            }
            YachBroadcast::Workshop(WorkshopBroadcast::Work | WorkshopBroadcast::Links) => {
                self.invalidate_global(GlobalUnit::Workshop);
                let projects = {
                    let mut state = self.state();
                    let projects = state
                        .queries
                        .keys()
                        .filter_map(|(_, scope, id, _)| (*scope == Scope::Project).then_some(id.clone()))
                        .collect::<HashSet<_>>();
                    Self::mark_queries(&mut state, Scope::Project, None);
                    projects
                };
                for project in projects {
                    self.announce(StoreChange::Project(project));
                }
            }
            // These name no project or ticket, so every held answer may be stale.
            YachBroadcast::Documents(DocumentsBroadcast::WorkbookCatalogChanged) | YachBroadcast::Coordination(_) => {
                self.mark_all_queries();
            }
            // Only the flow lists depend on the definitions, so nothing else is touched.
            YachBroadcast::Flow(FlowBroadcast::DefinitionChanged { .. }) => self.mark_key(FLOWS_KEY),
            YachBroadcast::Project(ProjectBroadcast::ProjectCreated { .. }) => self.refresh(),
            YachBroadcast::Project(
                ProjectBroadcast::ProjectChanged { project_id } | ProjectBroadcast::ProjectRenamed { project_id, .. },
            ) => {
                self.refresh();
                // An empty project names what every project shares, such as a global workbook.
                if project_id.is_empty() {
                    self.mark_all_queries();
                }
                self.mark_project_stale(&project_id);
                self.refresh_tickets_where(|ticket| ticket.view.ticket.project_id.0 == project_id);
            }
            YachBroadcast::Project(ProjectBroadcast::MachineTrustConfirmed) => {
                self.invalidate_global(GlobalUnit::Machine);
            }
            YachBroadcast::Project(ProjectBroadcast::MachineRemovalCompleted { .. }) => {
                self.invalidate_global(GlobalUnit::Machine);
                self.mark_projects_stale();
            }
            YachBroadcast::Project(ProjectBroadcast::GlobalCanvasChanged) => self.mark_projects_stale(),
            YachBroadcast::Ticket(
                TicketBroadcast::TicketCreated { ticket_id, .. } | TicketBroadcast::TicketChanged { ticket_id },
            ) => self.read_ticket(ticket_id, true),
            YachBroadcast::Project(ProjectBroadcast::TicketOrderChanged { project_id }) => {
                self.read(project_id, orders, read_orders);
            }
            YachBroadcast::Ticket(TicketBroadcast::SessionChanged { session_id }) => {
                self.refresh_tickets_where(|ticket| {
                    ticket
                        .view
                        .ticket
                        .entries
                        .iter()
                        .any(|entry| entry.session_id == Some(session_id))
                });
            }
            // A publication outcome may change any ticket and the publication facts the Workshop shows.
            YachBroadcast::Publishing(_) => {
                self.refresh_tickets_where(|_| true);
                self.invalidate_global(GlobalUnit::Workshop);
            }
            YachBroadcast::Gate(
                GateBroadcast::DecisionRecorded { ticket_id, .. }
                | GateBroadcast::VoteRecorded { ticket_id, .. }
                | GateBroadcast::EvaluationChanged { ticket_id, .. },
            ) => self.read_ticket(TicketId(ticket_id), true),
            _ => {}
        }
    }

    fn invalidate_ticket_queries(&self, ticket_id: TicketId) {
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

    /// Broadcasts were missed, so nothing held can be trusted: everything is read again.
    fn reload(&self) {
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
    fn load_tickets(&self) {
        let generation = {
            let mut state = self.state();
            state.tickets_generation = state.tickets_generation.wrapping_add(1);
            state.tickets_generation
        };
        let store = self.clone();
        self.inner.runtime.spawn(async move {
            let result = dispatch_list_ticket_views(&store.inner.requests, ListTicketViewsInput { project_id: None })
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

    fn refresh_tickets_where(&self, matches: impl Fn(&StoredTicket) -> bool) {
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
    fn store_ticket(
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
            Err(_) => {}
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

    /// Marks the held answers of one owner, or of every owner in `scope`, stale.
    fn mark_queries(state: &mut State, scope: Scope, id: Option<&str>) {
        for ((_, held_scope, held_id, _), query) in &mut state.queries {
            if *held_scope == scope && id.is_none_or(|id| id == held_id) {
                query.stale = true;
                query.version = query.version.wrapping_add(1);
            }
        }
    }

    /// Marks every held answer under one key stale, whatever its owner, and announces each owner once.
    fn mark_key(&self, key: &str) {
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

    fn mark_all_queries(&self) {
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

    /// Marks one project's context, facts and landings stale and announces it, so the interfaces showing the
    /// project ask for them again; nothing is read for a project nobody asks about.
    fn mark_project_stale(&self, project_id: &str) {
        if Self::mark_stale(&mut self.state(), project_id) {
            self.announce(StoreChange::Project(project_id.to_owned()));
        }
    }

    fn mark_projects_stale(&self) {
        let ids = {
            let mut state = self.state();
            let ids = state.contexts.keys().cloned().collect::<Vec<_>>();
            for id in &ids {
                Self::mark_stale(&mut state, id);
            }
            ids
        };
        for id in ids {
            self.announce(StoreChange::Project(id));
        }
    }

    /// Returns whether the store holds the project.
    fn mark_stale(state: &mut State, project_id: &str) -> bool {
        Self::mark_queries(state, Scope::Project, Some(project_id));
        if let Some(slot) = state.facts.get_mut(project_id) {
            slot.stale = true;
        }
        if let Some(slot) = state.landings.get_mut(project_id) {
            slot.stale = true;
        }
        match state.contexts.get_mut(project_id) {
            Some(slot) => {
                slot.stale = true;
                true
            }
            None => false,
        }
    }

    /// The held value of one unit; `None` until its first read finishes. An ask after a change starts the
    /// re-read while the last value stays readable.
    fn ask<T, Fut>(
        &self,
        project_id: &str,
        slots: fn(&mut State) -> &mut Slots<T>,
        read: fn(BusRpcContext, String) -> Fut,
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
    fn read<T, Fut>(
        &self,
        project_id: String,
        slots: fn(&mut State) -> &mut Slots<T>,
        read: fn(BusRpcContext, String) -> Fut,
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
                let result = read(store.inner.requests.clone(), project_id.clone()).await;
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
