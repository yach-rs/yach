//! Read-only, on-demand personal vault browsing for Workshop.

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use hermes::{HostBinding, PipeClient};
use kea::VaultKnowledgeTreeEntryKind;
use slint::{ComponentHandle, ModelRc, VecModel};

use crate::common::{HostReason, HostStatus, status_reason};
use crate::file::{self, FileSource};
use crate::file_sources::{FileSources, VaultView};
use crate::shell::{Interaction, reshow};
use crate::workshop::Workshop;
use crate::{MobileApp, WorkshopVaultRow, WorkshopVaultsActions, WorkshopVaultsModel};

thread_local! {
    static VAULTS: RefCell<WorkshopVaults> = RefCell::new(WorkshopVaults::default());
}

/// Retains the personal vault's tree and row model while its tab is open.
#[derive(Default)]
pub(crate) struct WorkshopVaults {
    binding: Option<HostBinding>,
    generation: u64,
    active: bool,
    sources: Option<FileSources>,
    status: HostStatus,
    expanded: HashSet<String>,
    rows: Rc<VecModel<WorkshopVaultRow>>,
}

fn access(client: &PipeClient) -> HostStatus {
    let held = client.store().and_then(|store| store.user_state());
    match &held {
        Some(Err(())) => HostStatus::Unavailable(HostReason::HostError),
        _ => Workshop::destination(
            held.as_ref()
                .and_then(|value| value.as_ref().ok())
                .map(AsRef::as_ref),
            true,
        ),
    }
}

impl WorkshopVaults {
    fn current(&self, client: &PipeClient, binding: &HostBinding, generation: u64) -> bool {
        self.active
            && self.generation == generation
            && self.binding.as_ref() == Some(binding)
            && client.proven_binding().as_ref() == Some(binding)
            && access(client) == HostStatus::Populated
    }

    /// Refill the retained model without replacing the model held by the view.
    pub(crate) fn model(&self) -> WorkshopVaultsModel {
        let content_status = if self.status == HostStatus::Populated {
            self.sources
                .as_ref()
                .map_or(HostStatus::Loading, |sources| {
                    if sources.query.trim().is_empty() {
                        sources.vault_status
                    } else {
                        sources.search_status
                    }
                })
        } else {
            self.status
        };
        let (status, reason) = status_reason(&self.status);
        let (content_status, content_reason) = status_reason(&content_status);
        let mut rows = Vec::new();
        if let Some(sources) = &self.sources {
            match sources.vault_view() {
                VaultView::Tree(entries) => {
                    for entry in entries {
                        if entry
                            .path
                            .match_indices('/')
                            .all(|(index, _)| self.expanded.contains(&entry.path[..index]))
                        {
                            rows.push(row(
                                &entry.path,
                                &entry.backend_id,
                                matches!(&entry.kind, VaultKnowledgeTreeEntryKind::Directory),
                                self.expanded.contains(&entry.path),
                            ));
                        }
                    }
                }
                VaultView::Hits(hits) => {
                    for hit in hits {
                        let mut item = row(&hit.path, &hit.path, false, false);
                        item.depth = 0;
                        item.title = hit.path.clone().into();
                        rows.push(item);
                    }
                }
            }
        }
        self.rows.set_vec(rows);
        WorkshopVaultsModel {
            status,
            reason,
            content_status,
            content_reason,
            query: self
                .sources
                .as_ref()
                .map_or_else(Default::default, |sources| sources.query.clone().into()),
            rows: ModelRc::from(self.rows.clone()),
        }
    }
}

fn row(path: &str, target: &str, directory: bool, expanded: bool) -> WorkshopVaultRow {
    WorkshopVaultRow {
        path: path.into(),
        target: target.into(),
        title: path.rsplit('/').next().unwrap_or(path).into(),
        depth: i32::try_from(path.matches('/').count()).unwrap_or(i32::MAX),
        directory,
        expanded,
    }
}

/// Read the current model, applying the host's latest access facts on every refresh.
pub(crate) fn model(interaction: &Interaction) -> WorkshopVaultsModel {
    VAULTS.with(|state| {
        let state = state.borrow();
        let access = interaction
            .client()
            .map_or(HostStatus::Unavailable(HostReason::TransportUnavailable), |client| {
                if state.binding.is_some() && state.binding != client.proven_binding() {
                    HostStatus::Unavailable(HostReason::StaleGeneration)
                } else {
                    access(&client)
                }
            });
        if access != HostStatus::Populated {
            let (status, reason) = status_reason(&access);
            WorkshopVaultsModel {
                status,
                reason,
                ..Default::default()
            }
        } else {
            state.model()
        }
    })
}

/// Invalidate outstanding answers when leaving the tab.
pub(crate) fn close() {
    VAULTS.with(|state| {
        let mut state = state.borrow_mut();
        state.active = false;
        state.generation = state.generation.wrapping_add(1);
    });
}

/// Open or retry, capturing the proven host before any asynchronous work.
pub(crate) fn open(interaction: &Interaction, app: &MobileApp) {
    let client = interaction.client();
    let binding = client.as_ref().and_then(PipeClient::proven_binding);
    let allowed = client
        .as_ref()
        .map_or(HostStatus::Unavailable(HostReason::TransportUnavailable), access);
    let generation = VAULTS.with(|state| {
        let mut state = state.borrow_mut();
        state.generation = state.generation.wrapping_add(1);
        state.active = true;
        state.binding = binding.clone();
        state.sources = Some(FileSources::new(None));
        state.expanded.clear();
        state.status = if allowed != HostStatus::Populated {
            allowed
        } else if binding.is_some() {
            HostStatus::Loading
        } else {
            HostStatus::Unavailable(HostReason::TransportUnavailable)
        };
        state.generation
    });
    reshow(app);
    let (Some(client), Some(binding)) = (client, binding) else {
        return;
    };
    if allowed != HostStatus::Populated {
        return;
    }
    let weak = app.as_weak();
    interaction.runtime.spawn(async move {
        let support = client.discover_features().await;
        if client.proven_binding().as_ref() != Some(&binding) || access(&client) != HostStatus::Populated {
            return;
        }
        let mut sources = FileSources::new(None);
        let status = match support {
            Ok(features) if features.project => {
                sources.load(&client).await;
                HostStatus::Populated
            }
            Ok(_) => HostStatus::Unavailable(HostReason::Unsupported),
            Err(_) => HostStatus::Unavailable(HostReason::SupportUnknown),
        };
        let _ = weak.upgrade_in_event_loop(move |app| {
            VAULTS.with(|state| {
                let mut state = state.borrow_mut();
                if state.current(&client, &binding, generation) {
                    state.sources = Some(sources);
                    state.status = status;
                }
            });
            reshow(&app);
        });
    });
}

/// Search the personal vault; clearing the field restores the retained tree.
pub(crate) fn search(interaction: &Interaction, app: &MobileApp, query: String) {
    let Some(client) = interaction.client() else { return };
    let Some(binding) = client.proven_binding() else { return };
    let generation = VAULTS.with(|state| {
        let mut state = state.borrow_mut();
        if !state.current(&client, &binding, state.generation) || state.status != HostStatus::Populated {
            return None;
        }
        state.generation = state.generation.wrapping_add(1);
        let generation = state.generation;
        let sources = state.sources.as_mut()?;
        sources.query = query.clone();
        sources.hits.clear();
        sources.search_status = if query.trim().is_empty() {
            HostStatus::Idle
        } else {
            HostStatus::Loading
        };
        Some(generation)
    });
    reshow(app);
    let Some(generation) = generation else { return };
    if query.trim().is_empty() {
        return;
    }
    let weak = app.as_weak();
    interaction.runtime.spawn(async move {
        let mut result = FileSources::new(None);
        result.search(&client, query).await;
        let _ = weak.upgrade_in_event_loop(move |app| {
            VAULTS.with(|state| {
                let mut state = state.borrow_mut();
                if state.current(&client, &binding, generation)
                    && let Some(sources) = state
                        .sources
                        .as_mut()
                        .filter(|sources| sources.query == result.query)
                {
                    sources.hits = result.hits;
                    sources.search_status = result.search_status;
                }
            });
            reshow(&app);
        });
    });
}

/// Toggle a folder or open a document in the shared viewer.
pub(crate) fn activate(interaction: &Interaction, app: &MobileApp, path: String, target: String, directory: bool) {
    let Some(client) = interaction.client() else { return };
    let Some(binding) = client.proven_binding() else { return };
    let allowed = VAULTS.with(|state| {
        let mut state = state.borrow_mut();
        if !state.current(&client, &binding, state.generation) || state.status != HostStatus::Populated {
            return false;
        }
        if directory && !state.expanded.insert(path.clone()) {
            state.expanded.remove(&path);
        }
        true
    });
    if !allowed {
        return;
    }
    if directory {
        reshow(app);
    } else {
        file::open(
            app,
            FileSource::Vault {
                project_id: None,
                path: target,
            },
        );
    }
}

/// Bind every action declared by the Vaults view.
pub(crate) fn bind(interaction: &Interaction, app: &MobileApp) {
    let actions = app.global::<WorkshopVaultsActions>();
    let weak = app.as_weak();
    let interaction = interaction.clone();
    let search_interaction = interaction.clone();
    let search_app = weak.clone();
    actions.on_search(move |query| {
        if let Some(app) = search_app.upgrade() {
            search(&search_interaction, &app, query.to_string());
        }
    });
    let activate_interaction = interaction.clone();
    let activate_app = weak.clone();
    actions.on_activate(move |path, target, directory| {
        if let Some(app) = activate_app.upgrade() {
            activate(
                &activate_interaction,
                &app,
                path.to_string(),
                target.to_string(),
                directory,
            );
        }
    });
    actions.on_retry(move || {
        if let Some(app) = weak.upgrade() {
            open(&interaction, &app);
        }
    });
}
