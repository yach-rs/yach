//! The one shared project list every interface reads: loaded once, re-read whenever a domain changes, and
//! announced with a change tick only when the list actually differs. Alongside it, each opened project's canvas
//! context, loaded on first use and re-read on domain changes with one read in flight per project.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use aves::bus::BusRpcContext;
use tokio::runtime::Handle;
use tokio::sync::watch;

use hades::project::canvas::ProjectCanvasContext;
use hades::project::{
    GetProjectCanvasContextInput, ListProjectsInput, Project, dispatch_get_project_canvas_context,
    dispatch_list_projects,
};

/// The latest project read: the projects, or `Err` when the read failed.
pub type ProjectList = Result<Vec<Project>, ()>;

/// The latest canvas context read for one project, or `Err` when it failed and none was read before.
pub type CanvasContext = Result<Arc<ProjectCanvasContext>, ()>;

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
    contexts: Mutex<HashMap<String, ContextSlot>>,
    contexts_changed: watch::Sender<u64>,
}

#[derive(Default)]
struct State {
    projects: Option<ProjectList>,
    generation: u64,
}

/// One project's context: the last read, whether a read is running, and whether a change arrived during it.
#[derive(Default)]
struct ContextSlot {
    value: Option<CanvasContext>,
    reading: bool,
    dirty: bool,
}

impl SharedProjects {
    /// Starts the store: one read now, then one each time `domains` ticks.
    pub fn start(requests: BusRpcContext, runtime: Handle, mut domains: watch::Receiver<u64>) -> Self {
        let (changed, _) = watch::channel(0);
        let (contexts_changed, _) = watch::channel(0);
        let store = Self {
            inner: Arc::new(Inner {
                requests,
                runtime: runtime.clone(),
                state: Mutex::new(State::default()),
                changed,
                contexts: Mutex::new(HashMap::new()),
                contexts_changed,
            }),
        };
        store.refresh();
        let watcher = store.clone();
        runtime.spawn(async move {
            while domains.changed().await.is_ok() {
                watcher.refresh();
                watcher.refresh_contexts();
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

    /// One project's canvas context; `None` until its first read finishes. The first ask starts that read, and
    /// from then on the context follows domain changes.
    pub fn canvas_context(&self, project_id: &str) -> Option<CanvasContext> {
        let mut contexts = self
            .inner
            .contexts
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(slot) = contexts.get(project_id) {
            return slot.value.clone();
        }
        contexts.insert(project_id.to_owned(), ContextSlot::default());
        drop(contexts);
        self.read_context(project_id.to_owned());
        None
    }

    /// Ticks once each time any project's canvas context changes.
    pub fn subscribe_context_changes(&self) -> watch::Receiver<u64> {
        self.inner.contexts_changed.subscribe()
    }

    /// Re-reads every context already asked for; a context mid-read is re-read once after it finishes.
    fn refresh_contexts(&self) {
        let ids: Vec<String> = self
            .inner
            .contexts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .keys()
            .cloned()
            .collect();
        for id in ids {
            self.read_context(id);
        }
    }

    fn read_context(&self, project_id: String) {
        {
            let mut contexts = self
                .inner
                .contexts
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let slot = contexts.entry(project_id.clone()).or_default();
            if slot.reading {
                slot.dirty = true;
                return;
            }
            slot.reading = true;
        }
        let inner = Arc::clone(&self.inner);
        self.inner.runtime.spawn(async move {
            loop {
                let result = dispatch_get_project_canvas_context(
                    &inner.requests,
                    GetProjectCanvasContextInput {
                        project_id: project_id.clone(),
                    },
                )
                .await
                .map(|output| Arc::new(output.context));
                let again = {
                    let mut contexts = inner
                        .contexts
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner);
                    let slot = contexts.entry(project_id.clone()).or_default();
                    // A failed re-read keeps the last good context on screen.
                    match result {
                        Ok(context) => slot.value = Some(Ok(context)),
                        Err(_) if matches!(slot.value, Some(Ok(_))) => {}
                        Err(_) => slot.value = Some(Err(())),
                    }
                    let again = std::mem::take(&mut slot.dirty);
                    slot.reading = again;
                    again
                };
                inner
                    .contexts_changed
                    .send_modify(|tick| *tick = tick.wrapping_add(1));
                if !again {
                    break;
                }
            }
        });
    }
}
