//! On-demand project file browsing. The shell opens and closes this state with the pane.

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use hermes::{HostBinding, PipeClient};
use kea::VaultKnowledgeTreeEntryKind;
use slint::{ComponentHandle, ModelRc, VecModel};

use crate::common::{HostReason, HostStatus, status_reason};
use crate::file::{self, FileSource};
use crate::file_sources::{FileSources, RepositoryFolder, VaultView};
use crate::shell::{Interaction, reshow};
use crate::{MobileApp, MobileView, ProjectFileRow, ProjectFilesModel};

thread_local! {
    static FILES: RefCell<ProjectFiles> = RefCell::new(ProjectFiles::default());
}

/// Retains the source answers and the row models while this pane is open.
#[derive(Default)]
pub(crate) struct ProjectFiles {
    project: Option<String>,
    binding: Option<HostBinding>,
    generation: u64,
    sources: Option<FileSources>,
    status: HostStatus,
    vault_open: HashSet<String>,
    repository_open: HashSet<String>,
    vault_rows: Rc<VecModel<ProjectFileRow>>,
    repository_rows: Rc<VecModel<ProjectFileRow>>,
}

impl ProjectFiles {
    fn current(
        &self,
        app: &MobileApp,
        project: &str,
        generation: u64,
        client: &PipeClient,
        binding: &HostBinding,
    ) -> bool {
        self.project.as_deref() == Some(project)
            && self.generation == generation
            && self.binding.as_ref() == Some(binding)
            && client.proven_binding().as_ref() == Some(binding)
            && app.get_current_view() == MobileView::Project
            && app.get_current_project_id().as_str() == project
    }

    /// Rebuild the existing models, preserving the Slint model identities.
    pub(crate) fn model(&self) -> ProjectFilesModel {
        let (status, reason) = status_reason(&self.status);
        let Some(sources) = &self.sources else {
            return ProjectFilesModel {
                status,
                reason,
                ..Default::default()
            };
        };
        let vault_status = if sources.query.trim().is_empty() {
            sources.vault_status
        } else {
            sources.search_status
        };
        let (vault_status, vault_reason) = status_reason(&vault_status);
        let (repository_status, repository_reason) = status_reason(
            &sources
                .folders
                .get("")
                .map_or(HostStatus::Loading, |folder| folder.status),
        );
        let mut vault = Vec::new();
        match sources.vault_view() {
            VaultView::Tree(entries) => {
                for entry in entries {
                    if visible(&entry.path, &self.vault_open) {
                        let directory = matches!(&entry.kind, VaultKnowledgeTreeEntryKind::Directory);
                        vault.push(row(
                            &entry.path,
                            &entry.backend_id,
                            directory,
                            self.vault_open.contains(&entry.path),
                            false,
                        ));
                    }
                }
            }
            VaultView::Hits(hits) => {
                for hit in hits {
                    let mut item = row(&hit.path, &hit.path, false, false, false);
                    item.depth = 0;
                    item.title = hit.path.clone().into();
                    vault.push(item);
                }
            }
        }
        let mut repository = Vec::new();
        self.repository_folder(sources, "", &mut repository);
        self.vault_rows.set_vec(vault);
        self.repository_rows.set_vec(repository);
        ProjectFilesModel {
            status,
            reason,
            query: sources.query.clone().into(),
            vault_status,
            vault_reason,
            repository_status,
            repository_reason,
            repository_truncated: sources
                .folders
                .get("")
                .is_some_and(|folder| folder.truncated),
            vault: ModelRc::from(self.vault_rows.clone()),
            repository: ModelRc::from(self.repository_rows.clone()),
        }
    }

    fn repository_folder(&self, sources: &FileSources, path: &str, rows: &mut Vec<ProjectFileRow>) {
        let Some(folder) = sources.folders.get(path) else {
            return;
        };
        for entry in &folder.entries {
            let expanded = self.repository_open.contains(&entry.path);
            let mut item = row(&entry.path, &entry.path, entry.is_directory, expanded, true);
            if let Some(child) = sources.folders.get(&entry.path) {
                (item.status, item.reason) = status_reason(&child.status);
                item.truncated = child.truncated;
            }
            rows.push(item);
            if entry.is_directory && expanded {
                self.repository_folder(sources, &entry.path, rows);
            }
        }
    }
}

fn visible(path: &str, open: &HashSet<String>) -> bool {
    path.match_indices('/')
        .all(|(index, _)| open.contains(&path[..index]))
}

fn row(path: &str, target: &str, directory: bool, expanded: bool, repository: bool) -> ProjectFileRow {
    ProjectFileRow {
        path: path.into(),
        target: target.into(),
        title: path.rsplit('/').next().unwrap_or(path).into(),
        depth: i32::try_from(path.matches('/').count()).unwrap_or(i32::MAX),
        directory,
        expanded,
        repository,
        ..Default::default()
    }
}

/// Called by the shell's refresh when the project Files pane is displayed.
pub(crate) fn model() -> ProjectFilesModel {
    FILES.with(|state| state.borrow().model())
}

/// Mark the pane closed; in-flight replies can no longer update it.
pub(crate) fn close() {
    FILES.with(|state| {
        let mut state = state.borrow_mut();
        state.project = None;
        state.generation = state.generation.wrapping_add(1);
    });
}

/// Open or retry the pane, discovering support before either source is read.
pub(crate) fn open(interaction: &Interaction, app: &MobileApp) {
    let project = app.get_current_project_id().to_string();
    let client = interaction.client();
    let binding = client.as_ref().and_then(PipeClient::proven_binding);
    let generation = FILES.with(|state| {
        let mut state = state.borrow_mut();
        state.generation = state.generation.wrapping_add(1);
        state.project = Some(project.clone());
        state.binding = binding.clone();
        state.sources = Some(FileSources::new(Some(project.clone())));
        state.vault_open.clear();
        state.repository_open.clear();
        state.status = if binding.is_some() {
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
    let weak = app.as_weak();
    interaction.runtime.spawn(async move {
        let support = client.discover_features().await;
        if client.proven_binding().as_ref() != Some(&binding) {
            return;
        }
        let mut sources = FileSources::new(Some(project.clone()));
        let status = match support {
            Ok(features) if features.project => {
                sources.load(&client).await;
                HostStatus::Populated
            }
            Ok(_) => HostStatus::Unavailable(HostReason::Unsupported),
            Err(_) => HostStatus::Unavailable(HostReason::SupportUnknown),
        };
        let _ = weak.upgrade_in_event_loop(move |app| {
            FILES.with(|state| {
                let mut state = state.borrow_mut();
                if state.current(&app, &project, generation, &client, &binding) {
                    state.sources = Some(sources);
                    state.status = status;
                }
            });
            reshow(&app);
        });
    });
}

/// Search is vault-only. Clearing the field restores the retained vault tree.
pub(crate) fn search(interaction: &Interaction, app: &MobileApp, query: String) {
    let Some(client) = interaction.client() else { return };
    let Some(binding) = client.proven_binding() else { return };
    let captured = FILES.with(|state| {
        let mut state = state.borrow_mut();
        if state.binding.as_ref() != Some(&binding) || state.status != HostStatus::Populated {
            return None;
        }
        let generation = state.generation;
        let project = state.project.clone()?;
        let sources = state.sources.as_mut()?;
        sources.query = query.clone();
        sources.hits.clear();
        sources.search_status = if query.trim().is_empty() {
            HostStatus::Idle
        } else {
            HostStatus::Loading
        };
        Some((project, generation))
    });
    reshow(app);
    let Some((project, generation)) = captured else { return };
    if query.trim().is_empty() {
        return;
    }
    let weak = app.as_weak();
    interaction.runtime.spawn(async move {
        let mut result = FileSources::new(Some(project.clone()));
        result.search(&client, query).await;
        let _ = weak.upgrade_in_event_loop(move |app| {
            FILES.with(|state| {
                let mut state = state.borrow_mut();
                if state.current(&app, &project, generation, &client, &binding)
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

/// Open a document, or toggle a caret and load an unopened repository folder.
pub(crate) fn activate(
    interaction: &Interaction,
    app: &MobileApp,
    path: String,
    target: String,
    directory: bool,
    repository: bool,
) {
    let project = app.get_current_project_id().to_string();
    let Some(client) = interaction.client() else { return };
    let allowed = FILES.with(|state| {
        let state = state.borrow();
        state.project.as_deref() == Some(&project)
            && state.status == HostStatus::Populated
            && state.binding.is_some()
            && state.binding == client.proven_binding()
    });
    if !allowed {
        return;
    }
    if !directory {
        let source = if repository {
            FileSource::Repository {
                project_id: project,
                path: target,
            }
        } else {
            FileSource::Vault {
                project_id: Some(project),
                path: target,
            }
        };
        file::open(app, source);
        return;
    }
    let load = FILES.with(|state| {
        let mut state = state.borrow_mut();
        let open = if repository {
            &mut state.repository_open
        } else {
            &mut state.vault_open
        };
        if !open.insert(path.clone()) {
            open.remove(&path);
            return false;
        }
        repository
            && state
                .sources
                .as_ref()
                .is_some_and(|sources| !sources.folders.contains_key(&path))
    });
    reshow(app);
    if load {
        retry_folder(interaction, app, path);
    }
}

/// Load exactly the selected repository directory.
pub(crate) fn retry_folder(interaction: &Interaction, app: &MobileApp, path: String) {
    let Some(client) = interaction.client() else { return };
    let Some(binding) = client.proven_binding() else { return };
    let captured = FILES.with(|state| {
        let mut state = state.borrow_mut();
        if state.binding.as_ref() != Some(&binding) || state.status != HostStatus::Populated {
            return None;
        }
        if let Some(sources) = state.sources.as_mut() {
            sources.folders.insert(
                path.clone(),
                RepositoryFolder {
                    entries: Vec::new(),
                    truncated: false,
                    status: HostStatus::Loading,
                },
            );
        }
        Some((state.project.clone()?, state.generation))
    });
    let Some((project, generation)) = captured else { return };
    reshow(app);
    let weak = app.as_weak();
    interaction.runtime.spawn(async move {
        let mut result = FileSources::new(Some(project.clone()));
        result.folder(&client, &path).await;
        let _ = weak.upgrade_in_event_loop(move |app| {
            FILES.with(|state| {
                let mut state = state.borrow_mut();
                if state.current(&app, &project, generation, &client, &binding)
                    && let (Some(sources), Some(folder)) = (state.sources.as_mut(), result.folders.remove(&path))
                {
                    sources.folders.insert(path, folder);
                }
            });
            reshow(&app);
        });
    });
}
