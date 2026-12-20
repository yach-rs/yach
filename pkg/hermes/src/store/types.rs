//! What the store holds and how it is keyed: the units of a project, the tickets, the held
//! query answers, and the change announcements.

use std::any::{Any, TypeId};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde::Serialize;
use tokio::runtime::Handle;
use tokio::sync::Mutex as AsyncMutex;
use tokio::sync::broadcast;

use hades::project::canvas::ProjectCanvasContext;
use hades::project::{Project, ProjectChecksRead, ProjectExecutionRecord, ProjectRefComparison, ProjectTaskView};
use hades::ticket::{TicketDetail, TicketId, TicketReadView};
use hades::utils::events::YachBroadcast;

use super::builds::{LiveLogs, RunningBuilds};
use super::host::Reads;
use super::models::{Logo, ModelCatalog};
use super::recipients::Recipients;
use super::user::{UserUnit, UserUnits};

pub(super) const CHANGE_CAPACITY: usize = 256;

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
    /// One ticket's ancillary queries changed, but its ticket view did not.
    TicketQueries {
        ticket_id: TicketId,
        project_id: Option<String>,
    },
    /// One ticket's file evidence changed.
    TicketFiles { ticket_id: TicketId },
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
    pub(super) const ALL: [Self; 15] = [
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
    pub(super) fn key(self) -> &'static str {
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

    pub(super) fn of_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|unit| unit.key() == key)
    }
}

/// What a held query answer belongs to; a change to that owner makes the answer stale.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Scope {
    Project,
    Ticket,
    Sessions,
    /// Saved transcript pages, invalidated by the conversation feed rather than catalog changes.
    Transcript,
    Global,
}

/// Cloneable handle to the shared store.
#[derive(Clone)]
pub struct Store {
    pub(super) inner: Arc<Inner>,
}

pub(super) struct Inner {
    pub(super) reads: Reads,
    /// Never received from; kept so others can subscribe to the broadcasts the store follows.
    pub(super) events: broadcast::Receiver<YachBroadcast>,
    pub(super) runtime: Handle,
    pub(super) state: Mutex<State>,
    pub(super) changes: broadcast::Sender<StoreChange>,
    pub(super) live: LiveLogs,
    pub(super) recipients: Recipients,
}

#[derive(Default)]
pub(super) struct State {
    pub(super) debates: super::debates::Debates,
    pub(super) running_builds: Option<Stored<RunningBuilds>>,
    pub(super) models: Option<Arc<ModelCatalog>>,
    pub(super) model_logos: HashMap<String, Logo>,
    pub(super) projects: Option<ProjectList>,
    pub(super) generation: u64,
    pub(super) contexts: Slots<ProjectCanvasContext>,
    pub(super) facts: Slots<ProjectFacts>,
    pub(super) project_logos: Slots<Option<Vec<u8>>>,
    pub(super) landings: Slots<Landings>,
    pub(super) orders: Slots<TicketOrder>,
    pub(super) queries: HashMap<QueryKey, Query>,
    pub(super) tickets: HashMap<TicketId, TicketSlot>,
    /// Listing order of the tickets; a ticket created later is appended.
    pub(super) ticket_order: Vec<TicketId>,
    /// `None` until the first ticket listing finishes; `Err` when it failed and none succeeded before.
    pub(super) tickets_loaded: Option<Result<(), ()>>,
    pub(super) tickets_generation: u64,
    pub(super) user: UserUnits,
}

pub(super) type Slots<T> = HashMap<String, Slot<T>>;

/// A query is identified by the type of its answer, its owner and any further detail of the question, so two
/// questions never share an answer and the held value always has the type asked for.
pub(super) type QueryKey = (TypeId, Scope, String, String);

/// One held query answer, whether its owner changed since it was read, how many changes it has seen, and the
/// lock its readers take turns on.
#[derive(Default)]
pub(super) struct Query {
    pub(super) value: Option<Arc<dyn Any + Send + Sync>>,
    /// The last read failed with nothing held.
    pub(super) failed: bool,
    pub(super) stale: bool,
    pub(super) version: u64,
    pub(super) reading: Arc<AsyncMutex<()>>,
}

impl Query {
    pub(super) fn held<T: Send + Sync + 'static>(&self) -> Option<Arc<T>> {
        self.value.clone()?.downcast::<T>().ok()
    }

    /// The held answer, unless its owner changed since it was read.
    pub(super) fn fresh<T: Send + Sync + 'static>(&self) -> Option<Arc<T>> {
        if self.stale { None } else { self.held() }
    }
}

/// One unit of one project: the last read and its encoding, whether a read is running, whether another was
/// asked for during it, and whether a change has arrived since the last ask.
pub(super) struct Slot<T> {
    pub(super) value: Option<Stored<T>>,
    pub(super) encoded: Option<Vec<u8>>,
    pub(super) reading: bool,
    pub(super) dirty: bool,
    pub(super) stale: bool,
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
    pub(super) fn store(&mut self, result: Result<T, ()>) -> bool {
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
pub(super) struct TicketSlot {
    pub(super) ticket: Option<StoredTicket>,
    pub(super) reading: bool,
    pub(super) dirty: bool,
}

pub(super) fn contexts(state: &mut State) -> &mut Slots<ProjectCanvasContext> {
    &mut state.contexts
}

pub(super) fn facts(state: &mut State) -> &mut Slots<ProjectFacts> {
    &mut state.facts
}

pub(super) fn project_logos(state: &mut State) -> &mut Slots<Option<Vec<u8>>> {
    &mut state.project_logos
}

pub(super) fn landings(state: &mut State) -> &mut Slots<Landings> {
    &mut state.landings
}

pub(super) fn orders(state: &mut State) -> &mut Slots<TicketOrder> {
    &mut state.orders
}

impl Store {
    pub(super) fn state(&self) -> MutexGuard<'_, State> {
        self.inner
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn announce(&self, change: StoreChange) {
        let _ = self.inner.changes.send(change);
    }
}
