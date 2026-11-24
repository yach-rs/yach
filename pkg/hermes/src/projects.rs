//! The one shared project list every interface reads: loaded once, re-read whenever a domain changes, and
//! announced with a change tick only when the list actually differs.

use std::sync::{Arc, Mutex, PoisonError};

use aves::bus::BusRpcContext;
use tokio::runtime::Handle;
use tokio::sync::watch;

use hades::project::{ListProjectsInput, Project, dispatch_list_projects};

/// The latest project read: the projects, or `Err` when the read failed.
pub type ProjectList = Result<Vec<Project>, ()>;

/// Cloneable handle to the shared project list.
#[derive(Clone)]
pub struct SharedProjects {
    inner: Arc<Inner>,
}

struct Inner {
    requests: BusRpcContext,
    runtime: Handle,
    state: Mutex<State>,
    changed: watch::Sender<u64>,
}

#[derive(Default)]
struct State {
    projects: Option<ProjectList>,
    generation: u64,
}

impl SharedProjects {
    /// Starts the store: one read now, then one each time `domains` ticks.
    pub fn start(requests: BusRpcContext, runtime: Handle, mut domains: watch::Receiver<u64>) -> Self {
        let (changed, _) = watch::channel(0);
        let store = Self {
            inner: Arc::new(Inner {
                requests,
                runtime: runtime.clone(),
                state: Mutex::new(State::default()),
                changed,
            }),
        };
        store.refresh();
        let watcher = store.clone();
        runtime.spawn(async move {
            while domains.changed().await.is_ok() {
                watcher.refresh();
            }
        });
        store
    }

    /// Re-reads the list; the previous list stays readable until the new one arrives, and an overtaken read
    /// is discarded.
    pub fn refresh(&self) {
        let generation = {
            let mut state = self
                .inner
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            state.generation = state.generation.wrapping_add(1);
            state.generation
        };
        let inner = Arc::clone(&self.inner);
        self.inner.runtime.spawn(async move {
            let result = dispatch_list_projects(&inner.requests, ListProjectsInput {})
                .await
                .map(|output| output.projects)
                .map_err(|_| ());
            let mut state = inner.state.lock().unwrap_or_else(PoisonError::into_inner);
            if state.generation != generation || state.projects.as_ref() == Some(&result) {
                return;
            }
            state.projects = Some(result);
            drop(state);
            inner
                .changed
                .send_modify(|tick| *tick = tick.wrapping_add(1));
        });
    }

    /// The latest list; `None` until the first read finishes.
    pub fn projects(&self) -> Option<ProjectList> {
        self.inner
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .projects
            .clone()
    }

    /// Ticks once each time the list changes; interfaces redraw from it.
    pub fn subscribe_changes(&self) -> watch::Receiver<u64> {
        self.inner.changed.subscribe()
    }
}
