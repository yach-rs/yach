//! Project Files page, composed from the shared browsing parts.

use std::path::{Path, PathBuf};

use gpui::{
    AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _, Subscription, Window, div,
};
use hades::project::{
    BlameSource, GetProjectVaultInput, ProjectError, RepositoryEntryKind, dispatch_get_project_vault,
};
use tokio::fs;

use crate::application::shell::services::{DomainServices, reader_inputs, repository_tree, vault_search};
use crate::components::caret_tree::{CaretTree, CaretTreeEvent, TreeRow, TreeRowKind, first_file};
use crate::components::file_reader::{FileReader, ReaderDocument};
use crate::components::layout;
use crate::components::library;
use crate::components::project_store::ProjectStore;
use crate::components::rail::rail_failure;
use crate::components::vault_search::{VaultMatch, VaultSearch, VaultSearchEvent};
use crate::labels::files_reading as labels;
use crate::settings::store::ReaderScope;
use crate::utils::vault_docs::vault_tree;

enum Load {
    Loading,
    Unavailable,
    Failed,
    Ready,
}

enum Selection {
    Vault {
        root: PathBuf,
        vault: PathBuf,
        path: String,
        display_path: String,
    },
    Repository {
        root: PathBuf,
        path: String,
    },
}

/// Retained Files page, with independent generation-guarded disk reads.
pub(crate) struct FilesView {
    project_id: String,
    domains: DomainServices,
    root: Option<PathBuf>,
    vault_relative: Option<PathBuf>,
    vault: Load,
    repository: Load,
    vault_rows: Vec<TreeRow>,
    repository_rows: Vec<TreeRow>,
    truncated: bool,
    selected: Option<Selection>,
    vault_generation: u64,
    repository_generation: u64,
    vault_tree: Entity<CaretTree>,
    repository_tree: Entity<CaretTree>,
    search: Entity<VaultSearch>,
    reader: Entity<FileReader>,
    _subscriptions: Vec<Subscription>,
}

impl FilesView {
    pub(crate) fn new(
        project_id: String,
        domains: DomainServices,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let root = ProjectStore::global(cx).and_then(|store| {
            store.read(cx).project(&project_id).and_then(|project| {
                project
                    .local_binding
                    .as_ref()
                    .and_then(|binding| binding.root.clone())
            })
        });
        let vault_tree = cx.new(|cx| CaretTree::new(Vec::new(), None, cx));
        let repository_tree = cx.new(|cx| CaretTree::new(Vec::new(), None, cx));
        let search = cx.new(|cx| VaultSearch::new(vault_search(domains.clone(), Some(project_id.clone())), window, cx));
        let reader = cx.new(|cx| FileReader::new(reader_inputs(domains.clone(), ReaderScope::Files), cx));
        let mut subscriptions = vec![
            cx.subscribe(&vault_tree, |view: &mut Self, _, event: &CaretTreeEvent, cx| {
                if let CaretTreeEvent::Select(path) = event {
                    view.open_vault(path.clone(), None, cx);
                }
            }),
            cx.subscribe(&repository_tree, |view: &mut Self, _, event: &CaretTreeEvent, cx| {
                if let CaretTreeEvent::Select(path) = event {
                    view.open_repository(path.clone(), cx);
                }
            }),
            cx.subscribe(&search, |view: &mut Self, _, event: &VaultSearchEvent, cx| {
                if let VaultSearchEvent::Chosen { path, matching } = event {
                    view.open_vault(path.clone(), Some(matching.clone()), cx);
                }
                cx.notify();
            }),
            cx.observe(&search, |_, _, cx| cx.notify()),
            cx.observe(&reader, |_, _, cx| cx.notify()),
        ];
        if let Some(watch) = ProjectStore::watch_project(&project_id, cx, |view: &mut Self, cx| {
            view.refresh_root(cx);
        }) {
            subscriptions.push(watch);
        }
        let mut view = Self {
            project_id,
            domains,
            root,
            vault_relative: None,
            vault: Load::Loading,
            repository: Load::Loading,
            vault_rows: Vec::new(),
            repository_rows: Vec::new(),
            truncated: false,
            selected: None,
            vault_generation: 0,
            repository_generation: 0,
            vault_tree,
            repository_tree,
            search,
            reader,
            _subscriptions: subscriptions,
        };
        view.refresh_vault(cx);
        view.refresh_repository(cx);
        view
    }

    fn refresh_root(&mut self, cx: &mut Context<Self>) {
        let root = ProjectStore::global(cx).and_then(|store| {
            store
                .read(cx)
                .project(&self.project_id)
                .and_then(|project| {
                    project
                        .local_binding
                        .as_ref()
                        .and_then(|binding| binding.root.clone())
                })
        });
        if root == self.root {
            return;
        }
        self.root = root;
        self.refresh(cx);
    }

    /// Reload both trees when entering Files, even if the project root is unchanged.
    pub(crate) fn refresh(&mut self, cx: &mut Context<Self>) {
        if self
            .selected
            .as_ref()
            .is_some_and(|selection| match selection {
                Selection::Vault { root, .. } | Selection::Repository { root, .. } => Some(root) != self.root.as_ref(),
            })
        {
            self.selected = None;
        }
        self.vault_rows.clear();
        self.repository_rows.clear();
        self.truncated = false;
        self.vault_tree.update(cx, |tree, cx| {
            tree.set_rows(Vec::new(), cx);
            tree.set_selected(None, cx);
        });
        self.repository_tree.update(cx, |tree, cx| {
            tree.set_rows(Vec::new(), cx);
            tree.set_selected(None, cx);
        });
        self.refresh_vault(cx);
        self.refresh_repository(cx);
        self.select_first(cx);
    }

    fn refresh_vault(&mut self, cx: &mut Context<Self>) {
        self.vault_generation = self.vault_generation.wrapping_add(1);
        let generation = self.vault_generation;
        self.vault = Load::Loading;
        self.search
            .update(cx, |search, cx| search.set_disabled(true, cx));
        let Some(root) = self.root.clone() else {
            self.vault = Load::Unavailable;
            cx.notify();
            return;
        };
        let requests = self.domains.requests.clone();
        let project = self.project_id.clone();
        let task = self.domains.runtime.spawn(async move {
            let root = fs::canonicalize(root).await.map_err(|_| false)?;
            let vault = dispatch_get_project_vault(
                &requests,
                GetProjectVaultInput {
                    project_id: project.clone(),
                },
            )
            .await
            .map_err(|error| matches!(error, ProjectError::AgentProjectHasNoVault))?;
            let relative = vault
                .root
                .strip_prefix(root)
                .map_err(|_| false)?
                .to_path_buf();
            if !vault.exists {
                return Err(true);
            }
            let rows = vault_tree(&requests, Some(project))
                .await
                .map_err(|_| false)?;
            Ok::<_, bool>((relative, rows))
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                if view.vault_generation != generation {
                    return;
                }
                match result {
                    Ok(Ok((relative, rows))) => {
                        view.vault_relative = Some(relative);
                        view.vault_rows = rows.into_iter().map(TreeRow::from).collect();
                        view.vault_tree
                            .update(cx, |tree, cx| tree.set_rows(view.vault_rows.clone(), cx));
                        view.vault = Load::Ready;
                        let empty = first_file(&view.vault_rows).is_none();
                        view.search
                            .update(cx, |search, cx| search.set_disabled(empty, cx));
                    }
                    Ok(Err(true)) => {
                        view.vault_relative = None;
                        view.vault_rows.clear();
                        view.vault = Load::Unavailable;
                    }
                    _ => {
                        view.vault_relative = None;
                        view.vault_rows.clear();
                        view.vault = Load::Failed;
                    }
                }
                view.select_first(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn refresh_repository(&mut self, cx: &mut Context<Self>) {
        self.repository_generation = self.repository_generation.wrapping_add(1);
        let generation = self.repository_generation;
        self.repository = Load::Loading;
        let Some(root) = self.root.clone() else {
            self.repository = Load::Unavailable;
            cx.notify();
            return;
        };
        let requests = self.domains.requests.clone();
        let project_id = self.project_id.clone();
        let task = self.domains.runtime.spawn(async move {
            let vault = match dispatch_get_project_vault(&requests, GetProjectVaultInput { project_id }).await {
                Ok(vault) => Some(vault.root),
                Err(ProjectError::AgentProjectHasNoVault) => None,
                Err(_) => return Err(()),
            };
            repository_tree(root, vault).await
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                if view.repository_generation != generation {
                    return;
                }
                match result {
                    Ok(Ok((entries, truncated))) => {
                        view.truncated = truncated;
                        view.repository_rows = entries
                            .into_iter()
                            .map(|entry| {
                                TreeRow::new(
                                    entry.path,
                                    match entry.kind {
                                        RepositoryEntryKind::File => TreeRowKind::File,
                                        RepositoryEntryKind::Directory => TreeRowKind::Directory,
                                    },
                                )
                            })
                            .collect();
                        view.repository_tree
                            .update(cx, |tree, cx| tree.set_rows(view.repository_rows.clone(), cx));
                        view.repository = Load::Ready;
                    }
                    _ => {
                        view.repository_rows.clear();
                        view.repository = Load::Failed;
                    }
                }
                view.select_first(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn select_first(&mut self, cx: &mut Context<Self>) {
        if matches!(self.vault, Load::Loading) || matches!(self.repository, Load::Loading) {
            return;
        }
        let valid = match &self.selected {
            Some(Selection::Vault {
                root,
                vault,
                path,
                display_path,
            }) => {
                self.root.as_ref() == Some(root)
                    && matches!(self.vault, Load::Ready)
                    && self.vault_relative.as_ref() == Some(vault)
                    && self.vault_rows.iter().any(|row| {
                        matches!(row.kind, TreeRowKind::File) && row.target == *path && row.path == *display_path
                    })
            }
            Some(Selection::Repository { root, path }) => {
                self.root.as_ref() == Some(root)
                    && matches!(self.repository, Load::Ready)
                    && self
                        .repository_rows
                        .iter()
                        .any(|row| matches!(row.kind, TreeRowKind::File) && row.target == *path)
            }
            None => false,
        };
        if valid {
            match &self.selected {
                Some(Selection::Vault { path, .. }) => self
                    .vault_tree
                    .update(cx, |tree, cx| tree.set_selected(Some(path.clone()), cx)),
                Some(Selection::Repository { path, .. }) => self
                    .repository_tree
                    .update(cx, |tree, cx| tree.set_selected(Some(path.clone()), cx)),
                None => {}
            }
            return;
        }
        self.selected = None;
        self.vault_tree
            .update(cx, |tree, cx| tree.set_selected(None, cx));
        self.repository_tree
            .update(cx, |tree, cx| tree.set_selected(None, cx));
        if let Some(path) = first_file(&self.vault_rows).map(str::to_owned) {
            self.open_vault(path, None, cx);
        } else if let Some(path) = first_file(&self.repository_rows).map(str::to_owned) {
            self.open_repository(path, cx);
        }
    }

    fn open_vault(&mut self, path: String, matching: Option<VaultMatch>, cx: &mut Context<Self>) {
        if !matches!(self.vault, Load::Ready) {
            return;
        }
        let Some(relative) = &self.vault_relative else { return };
        let display_path = self
            .vault_rows
            .iter()
            .find(|row| row.target == path)
            .map_or(path.as_str(), |row| row.path.as_str());
        let display_path = display_path.to_owned();
        let blame_path = relative.join(&display_path).to_string_lossy().into_owned();
        let Some(root) = self.root.clone() else { return };
        let selection = Selection::Vault {
            root: root.clone(),
            vault: relative.clone(),
            path: path.clone(),
            display_path,
        };
        let source = BlameSource::Project { root };
        self.reader.update(cx, |reader, cx| {
            reader.open(
                ReaderDocument::Vault {
                    vault: Some(self.project_id.clone()),
                    path: path.clone(),
                    blame_source: source,
                    blame_path,
                },
                matching,
                cx,
            )
        });
        self.vault_tree
            .update(cx, |tree, cx| tree.set_selected(Some(path), cx));
        self.repository_tree
            .update(cx, |tree, cx| tree.set_selected(None, cx));
        self.selected = Some(selection);
        cx.notify();
    }

    fn open_repository(&mut self, path: String, cx: &mut Context<Self>) {
        if !matches!(self.repository, Load::Ready) {
            return;
        }
        let Some(root) = self.root.clone() else { return };
        let selection = Selection::Repository {
            root: root.clone(),
            path: path.clone(),
        };
        let source = BlameSource::Project { root: root.clone() };
        self.reader.update(cx, |reader, cx| {
            reader.open(
                ReaderDocument::Repository {
                    root,
                    path: path.clone(),
                    blame_source: source,
                },
                None,
                cx,
            )
        });
        self.repository_tree
            .update(cx, |tree, cx| tree.set_selected(Some(path), cx));
        self.vault_tree
            .update(cx, |tree, cx| tree.set_selected(None, cx));
        self.selected = Some(selection);
        cx.notify();
    }
}

impl Render for FilesView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let root = self
            .vault_relative
            .as_deref()
            .unwrap_or_else(|| Path::new("docs"));
        let heading = labels::vault_root(&root.to_string_lossy());
        let search = self.search.update(cx, |search, cx| search.render_input(cx));
        let active = self.search.read(cx).is_active();
        let mut body = div()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .child(layout::section_header(heading, cx))
            .child(search);
        if active {
            let results = self
                .search
                .update(cx, |search, cx| search.render_results(cx));
            body = body.child(results);
        } else {
            body = match self.vault {
                Load::Loading => body.child(library::list_note(labels::VAULT_LOADING, cx)),
                Load::Unavailable => body.child(rail_failure(
                    "vault-unavailable",
                    labels::VAULT_UNAVAILABLE,
                    cx.listener(|view, _, _, cx| view.refresh_vault(cx)),
                    cx,
                )),
                Load::Failed => body.child(rail_failure(
                    "vault-failed",
                    labels::VAULT_FAILED,
                    cx.listener(|view, _, _, cx| view.refresh_vault(cx)),
                    cx,
                )),
                Load::Ready => body.child(self.vault_tree.clone()),
            };
            body = body.child(layout::section_header(labels::REPOSITORY, cx));
            body = match self.repository {
                Load::Loading => body.child(library::list_note(labels::REPOSITORY_LOADING, cx)),
                Load::Unavailable => body.child(rail_failure(
                    "repository-unavailable",
                    labels::REPOSITORY_UNAVAILABLE,
                    cx.listener(|view, _, _, cx| view.refresh_repository(cx)),
                    cx,
                )),
                Load::Failed => body.child(rail_failure(
                    "repository-failed",
                    labels::REPOSITORY_FAILED,
                    cx.listener(|view, _, _, cx| view.refresh_repository(cx)),
                    cx,
                )),
                Load::Ready => body.child(self.repository_tree.clone()),
            };
            if self.truncated {
                body = body.child(library::list_note(labels::TRUNCATED, cx));
            }
        }
        library::frame(
            library::sidebar_titled("project-files", labels::FILES, body, cx),
            if self.selected.is_some() {
                FileReader::detail(&self.reader, cx)
            } else {
                library::empty_detail(labels::FILE_UNAVAILABLE, cx)
            },
            cx,
        )
    }
}
