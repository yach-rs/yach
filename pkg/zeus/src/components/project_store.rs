//! The desktop's view of Hermes's shared project list, plus one identity block per project (logo, name, path
//! and branch) so project and ticket bars draw complete on their first frame.

use std::collections::HashMap;

use gpui::{App, AppContext as _, Context, Entity, Global, Task};

use crate::application::shell::services::DomainServices;
use crate::components::masthead::Masthead;
use hades::project::Project;
use hermes::{CanvasContext, ProjectList, SharedProjects};

/// Every surface reads projects and their identity blocks from here instead of listing them itself.
pub(crate) struct ProjectStore {
    domains: Option<DomainServices>,
    shared: Option<SharedProjects>,
    projects: Option<ProjectList>,
    identities: HashMap<String, Entity<Masthead>>,
    _watch: Option<Task<()>>,
    _context_watch: Option<Task<()>>,
}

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
        let shared = domains.as_ref().map(|domains| {
            SharedProjects::start(domains.requests.clone(), domains.runtime.clone(), domains.generation())
        });
        let watch = shared.as_ref().map(|shared| {
            let mut changes = shared.subscribe_changes();
            // The first read may finish before this subscription exists; pull once regardless.
            changes.mark_changed();
            cx.spawn(async move |weak, cx| {
                while changes.changed().await.is_ok() {
                    if weak.update(cx, |store, cx| store.pull(cx)).is_err() {
                        break;
                    }
                }
            })
        });
        // Canvas contexts live in Hermes; a change only tells observers to read them again.
        let context_watch = shared.as_ref().map(|shared| {
            let mut changes = shared.subscribe_context_changes();
            cx.spawn(async move |weak, cx| {
                while changes.changed().await.is_ok() {
                    if weak.update(cx, |_, cx| cx.notify()).is_err() {
                        break;
                    }
                }
            })
        });
        let projects = if shared.is_none() { Some(Err(())) } else { None };
        Self {
            domains,
            shared,
            projects,
            identities: HashMap::new(),
            _watch: watch,
            _context_watch: context_watch,
        }
    }

    /// Asks Hermes to re-read the list; the current list stays readable until the new one arrives.
    pub(crate) fn refresh(&mut self, _: &mut Context<Self>) {
        if let Some(shared) = &self.shared {
            shared.refresh();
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

    /// A project's shared canvas context; `None` until its first read finishes. Asking starts that read, and the
    /// store notifies its observers whenever a context changes.
    pub(crate) fn canvas_context(&self, id: &str) -> Option<CanvasContext> {
        self.shared.as_ref()?.canvas_context(id)
    }

    /// The shared identity block for a loaded project.
    pub(crate) fn identity(&self, id: &str) -> Option<Entity<Masthead>> {
        self.identities.get(id).cloned()
    }
}
