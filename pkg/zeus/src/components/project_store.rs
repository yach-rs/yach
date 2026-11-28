//! The desktop's signals for Hermes's shared store, which every surface reads through its domain services: the
//! project list, one change signal per project, per ticket, for all tickets and for the chat sessions, and one
//! identity block per project (logo, name, path and branch) so project and ticket bars draw complete on their
//! first frame. A surface observes the unit it shows and is redrawn only when that unit changes.

use std::collections::HashMap;

use gpui::{App, AppContext as _, Context, Entity, Global, Subscription, Task};
use serde_json::{Value, json};
use tokio::sync::broadcast::error::RecvError;

use crate::application::shell::services::DomainServices;
use crate::components::masthead::Masthead;
use hades::app::discuss_context_operation;
use hades::project::Project;
use hades::ticket::{PublicationPin, TicketId};
use hades::user::WorkshopRoom;
use hades::workshop::{
    GetLinkedPublicationPinInput, LinkRow, LinkedStageSet, ListLinkedStageDefinitionsInput, ListWorkshopLinksInput,
    dispatch_get_linked_publication_pin, dispatch_list_linked_stage_definitions, dispatch_list_workshop_links,
};
use hermes::{GlobalUnit, ProjectList, Scope, SharedProjects, StoreChange, UserUnit};

/// Holds the project list and the identity blocks, and turns each store change into a notification of exactly
/// the units it concerns. Observing the store itself follows the project list only.
pub(crate) struct ProjectStore {
    domains: Option<DomainServices>,
    shared: Option<SharedProjects>,
    projects: Option<ProjectList>,
    identities: HashMap<String, Entity<Masthead>>,
    project_units: HashMap<String, Entity<StoreUnit>>,
    ticket_units: HashMap<TicketId, Entity<StoreUnit>>,
    tickets_unit: Entity<StoreUnit>,
    sessions_unit: Entity<StoreUnit>,
    user_units: HashMap<UserUnit, Entity<StoreUnit>>,
    global_units: HashMap<GlobalUnit, Entity<StoreUnit>>,
    _watch: Option<Task<()>>,
}

/// The change signal of one unit of the store; it carries no data. A surface observes the units it shows and
/// reads their current state from the store when notified.
pub(crate) struct StoreUnit;

struct InstalledProjectStore(Entity<ProjectStore>);

impl Global for InstalledProjectStore {}

impl ProjectStore {
    /// Creates the application's store and makes it reachable through [`ProjectStore::global`].
    pub(crate) fn install(domains: Option<DomainServices>, cx: &mut App) -> Entity<Self> {
        let store = cx.new(|cx| Self::new(domains, cx));
        cx.set_global(InstalledProjectStore(store.clone()));
        store
    }

    /// The installed store; absent only where no shell was built, such as isolated view tests.
    pub(crate) fn global(cx: &App) -> Option<Entity<Self>> {
        cx.try_global::<InstalledProjectStore>()
            .map(|installed| installed.0.clone())
    }

    fn new(domains: Option<DomainServices>, cx: &mut Context<Self>) -> Self {
        let shared = domains.as_ref().map(|domains| domains.store.clone());
        let watch = shared.as_ref().map(|shared| {
            let mut changes = shared.subscribe();
            cx.spawn(async move |weak, cx| {
                // A read may finish before this subscription exists, so everything is taken once first; a
                // lagging subscription takes everything again.
                let mut change = None;
                loop {
                    if weak
                        .update(cx, |store, cx| store.changed(change.take(), cx))
                        .is_err()
                    {
                        break;
                    }
                    change = match changes.recv().await {
                        Ok(change) => Some(change),
                        Err(RecvError::Lagged(_)) => None,
                        Err(RecvError::Closed) => break,
                    };
                }
            })
        });
        let projects = if shared.is_none() { Some(Err(())) } else { None };
        Self {
            domains,
            shared,
            projects,
            identities: HashMap::new(),
            project_units: HashMap::new(),
            ticket_units: HashMap::new(),
            tickets_unit: cx.new(|_| StoreUnit),
            sessions_unit: cx.new(|_| StoreUnit),
            user_units: HashMap::new(),
            global_units: HashMap::new(),
            _watch: watch,
        }
    }

    /// Runs `changed` whenever the project's tickets, ticket order, context or held answers change.
    pub(crate) fn watch_project<V: 'static>(
        project_id: &str,
        cx: &mut Context<V>,
        mut changed: impl FnMut(&mut V, &mut Context<V>) + 'static,
    ) -> Option<Subscription> {
        let store = Self::global(cx)?;
        let unit = store.update(cx, |store, cx| store.project_unit(project_id, cx));
        Some(cx.observe(&unit, move |view, _, cx| changed(view, cx)))
    }

    /// Runs `changed` whenever the ticket or one of its held answers changes.
    pub(crate) fn watch_ticket<V: 'static>(
        ticket_id: &TicketId,
        cx: &mut Context<V>,
        mut changed: impl FnMut(&mut V, &mut Context<V>) + 'static,
    ) -> Option<Subscription> {
        let store = Self::global(cx)?;
        let unit = store.update(cx, |store, cx| store.ticket_unit(ticket_id, cx));
        Some(cx.observe(&unit, move |view, _, cx| changed(view, cx)))
    }

    /// Runs `changed` whenever any ticket changes.
    pub(crate) fn watch_tickets<V: 'static>(
        cx: &mut Context<V>,
        mut changed: impl FnMut(&mut V, &mut Context<V>) + 'static,
    ) -> Option<Subscription> {
        let unit = Self::global(cx)?.read(cx).tickets_unit.clone();
        Some(cx.observe(&unit, move |view, _, cx| changed(view, cx)))
    }

    /// Runs `changed` whenever the chat sessions, their Sonya associations or the archived ones may have changed.
    pub(crate) fn watch_sessions<V: 'static>(
        cx: &mut Context<V>,
        mut changed: impl FnMut(&mut V, &mut Context<V>) + 'static,
    ) -> Option<Subscription> {
        let unit = Self::global(cx)?.read(cx).sessions_unit.clone();
        Some(cx.observe(&unit, move |view, _, cx| changed(view, cx)))
    }

    /// Runs `changed` whenever one of the user's units changes.
    pub(crate) fn watch_user<V: 'static>(
        unit: UserUnit,
        cx: &mut Context<V>,
        mut changed: impl FnMut(&mut V, &mut Context<V>) + 'static,
    ) -> Option<Subscription> {
        let store = Self::global(cx)?;
        let unit = store.update(cx, |store, cx| {
            store
                .user_units
                .entry(unit)
                .or_insert_with(|| cx.new(|_| StoreUnit))
                .clone()
        });
        Some(cx.observe(&unit, move |view, _, cx| changed(view, cx)))
    }

    /// Runs `changed` whenever one of the units every project shares changes.
    pub(crate) fn watch_global<V: 'static>(
        unit: GlobalUnit,
        cx: &mut Context<V>,
        mut changed: impl FnMut(&mut V, &mut Context<V>) + 'static,
    ) -> Option<Subscription> {
        let store = Self::global(cx)?;
        let unit = store.update(cx, |store, cx| {
            store
                .global_units
                .entry(unit)
                .or_insert_with(|| cx.new(|_| StoreUnit))
                .clone()
        });
        Some(cx.observe(&unit, move |view, _, cx| changed(view, cx)))
    }

    /// Asks Hermes to re-read the list; the current list stays readable until the new one arrives.
    pub(crate) fn refresh(&mut self, _: &mut Context<Self>) {
        if let Some(shared) = &self.shared {
            shared.refresh();
        }
    }

    /// Notifies exactly the units a store change concerns; `None` means every unit.
    fn changed(&mut self, change: Option<StoreChange>, cx: &mut Context<Self>) {
        match change {
            Some(StoreChange::Projects) => self.pull(cx),
            Some(StoreChange::Project(project_id)) => self.notify_project(&project_id, cx),
            Some(StoreChange::Ticket { ticket_id, project_id }) => {
                if let Some(unit) = self.ticket_units.get(&ticket_id) {
                    unit.update(cx, |_, cx| cx.notify());
                }
                if let Some(project_id) = project_id {
                    self.notify_project(&project_id, cx);
                }
                self.tickets_unit.update(cx, |_, cx| cx.notify());
            }
            Some(StoreChange::Tickets | StoreChange::All) => self.notify_tickets(cx),
            Some(StoreChange::Sessions) => self.sessions_unit.update(cx, |_, cx| cx.notify()),
            Some(StoreChange::User(unit)) => {
                if let Some(unit) = self.user_units.get(&unit) {
                    unit.update(cx, |_, cx| cx.notify());
                }
            }
            Some(StoreChange::Global(unit)) => {
                if let Some(unit) = self.global_units.get(&unit) {
                    unit.update(cx, |_, cx| cx.notify());
                }
            }
            None => {
                self.pull(cx);
                self.notify_tickets(cx);
                self.sessions_unit.update(cx, |_, cx| cx.notify());
                for unit in self.user_units.values().chain(self.global_units.values()) {
                    unit.update(cx, |_, cx| cx.notify());
                }
            }
        }
    }

    fn notify_project(&self, project_id: &str, cx: &mut Context<Self>) {
        if let Some(unit) = self.project_units.get(project_id) {
            unit.update(cx, |_, cx| cx.notify());
        }
        if let Some(identity) = self.identities.get(project_id) {
            identity.update(cx, |identity, cx| identity.store_changed(cx));
        }
    }

    fn notify_tickets(&self, cx: &mut Context<Self>) {
        for unit in self
            .project_units
            .values()
            .chain(self.ticket_units.values())
            .chain([&self.tickets_unit])
        {
            unit.update(cx, |_, cx| cx.notify());
        }
        for identity in self.identities.values() {
            identity.update(cx, |identity, cx| identity.store_changed(cx));
        }
    }

    fn pull(&mut self, cx: &mut Context<Self>) {
        let Some(shared) = &self.shared else {
            return;
        };
        let projects = shared.projects();
        if let (Some(Ok(list)), Some(domains)) = (&projects, self.domains.clone()) {
            self.sync_identities(list, &domains, cx);
        }
        self.projects = projects;
        cx.notify();
    }

    fn sync_identities(&mut self, projects: &[Project], domains: &DomainServices, cx: &mut Context<Self>) {
        self.identities
            .retain(|id, _| projects.iter().any(|project| project.id == *id));
        for project in projects {
            let identity = self
                .identities
                .entry(project.id.clone())
                .or_insert_with(|| cx.new(|_| Masthead::identity(domains.clone())))
                .clone();
            let project = project.clone();
            identity.update(cx, |identity, cx| identity.sync(project, cx));
        }
    }

    /// Whether the first read has finished, successfully or not.
    pub(crate) fn loaded(&self) -> bool {
        self.projects.is_some()
    }

    /// The latest project list; `None` until the first read finishes.
    pub(crate) fn projects(&self) -> Option<&ProjectList> {
        self.projects.as_ref()
    }

    /// One loaded project by identifier.
    pub(crate) fn project(&self, id: &str) -> Option<&Project> {
        self.projects
            .as_ref()?
            .as_ref()
            .ok()?
            .iter()
            .find(|project| project.id == id)
    }

    /// Notified when the project's tickets, ticket order or canvas context change.
    pub(crate) fn project_unit(&mut self, project_id: &str, cx: &mut Context<Self>) -> Entity<StoreUnit> {
        self.project_units
            .entry(project_id.to_owned())
            .or_insert_with(|| cx.new(|_| StoreUnit))
            .clone()
    }

    /// Notified when the ticket changes.
    pub(crate) fn ticket_unit(&mut self, ticket_id: &TicketId, cx: &mut Context<Self>) -> Entity<StoreUnit> {
        self.ticket_units
            .entry(ticket_id.clone())
            .or_insert_with(|| cx.new(|_| StoreUnit))
            .clone()
    }

    /// The shared identity block for a loaded project.
    pub(crate) fn identity(&self, id: &str) -> Option<Entity<Masthead>> {
        self.identities.get(id).cloned()
    }
}

/// One Discuss catalog query, held by the store until a catalog or provider change.
pub(crate) async fn stored_discuss_query(store: &SharedProjects, name: &'static str) -> Result<Value, ()> {
    let operation = discuss_context_operation(name).ok_or(())?;
    store
        .query_global(GlobalUnit::DiscussCatalog, name, |requests| async move {
            (operation.dispatch)(requests, json!({}))
                .await
                .map_err(|_| ())
        })
        .await
        .map(|value| value.as_ref().clone())
}

/// The project's linked phase sets, as the store holds them until a Workshop or project change.
pub(crate) async fn stored_linked_sets(store: &SharedProjects, project_id: &str) -> Result<Vec<LinkedStageSet>, ()> {
    store
        .query(Scope::Project, project_id, "linked-stages", |requests| {
            let project_id = project_id.to_owned();
            async move {
                dispatch_list_linked_stage_definitions(&requests, ListLinkedStageDefinitionsInput { project_id }).await
            }
        })
        .await
        .map(|output| output.sets.clone())
        .map_err(|_| ())
}

/// The project's linked publication, as the store holds it until a Workshop or project change.
pub(crate) async fn stored_publication_pin(
    store: &SharedProjects,
    project_id: &str,
) -> Result<Option<PublicationPin>, ()> {
    store
        .query(Scope::Project, project_id, "publication-pin", |requests| {
            let project_id = project_id.to_owned();
            async move { dispatch_get_linked_publication_pin(&requests, GetLinkedPublicationPinInput { project_id }).await }
        })
        .await
        .map(|output| output.pin.clone())
        .map_err(|_| ())
}

/// A Workshop room's stable name in store keys.
pub(crate) fn room_key(room: WorkshopRoom) -> &'static str {
    match room {
        WorkshopRoom::Stages => "stages",
        WorkshopRoom::Tasks => "tasks",
        WorkshopRoom::Build => "build",
        WorkshopRoom::Publication => "publication",
        WorkshopRoom::Context => "context",
        WorkshopRoom::Terrain => "terrain",
    }
}

/// The project's Workshop links for one room, as the store holds them until a Workshop or project change.
pub(crate) async fn stored_room_links(
    store: &SharedProjects,
    project_id: &str,
    room: WorkshopRoom,
) -> Result<Vec<LinkRow>, ()> {
    let key = ["links:", room_key(room)].concat();
    store
        .query(Scope::Project, project_id, &key, |requests| {
            let project_id = project_id.to_owned();
            async move {
                dispatch_list_workshop_links(
                    &requests,
                    ListWorkshopLinksInput {
                        project_id: Some(project_id),
                        room: Some(room),
                    },
                )
                .await
            }
        })
        .await
        .map(|output| output.links.clone())
        .map_err(|_| ())
}
