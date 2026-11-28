use std::path::PathBuf;

use gpui::{AppContext as _, Context, Entity, EventEmitter, IntoElement, Render, Subscription, Window};
use hades::project::{
    ListWorkbooksInput, ProjectVaultSelection, SetDocumentWorkbooksInput, Workbook, dispatch_list_workbooks,
    dispatch_set_document_workbooks,
};
use hermes::Scope;
use kea::SearchMode;
use uuid::Uuid;

use crate::application::shell::services::DomainServices;
use crate::components::{DocsBrowser, DocsBrowserEvent, DocsLoad, WorkbookPicker};
use crate::utils::{load_vault_tree, read_vault_document, search_vault_docs};

pub(crate) enum ProjectDocsEvent {
    AskSonya(String),
}

pub(crate) struct ProjectDocs {
    project_id: String,
    domains: DomainServices,
    browser: Entity<DocsBrowser>,
    _subscription: Subscription,
    vault: ProjectVaultSelection,
    project_root: Option<PathBuf>,
    vault_root: Option<PathBuf>,
    remote: bool,
    initialized: bool,
    generation: u64,
    read_generation: u64,
    search_generation: u64,
    workbooks: Vec<Workbook>,
}

impl EventEmitter<ProjectDocsEvent> for ProjectDocs {}

impl ProjectDocs {
    pub(crate) fn new(
        project_id: String,
        domains: DomainServices,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let vault = ProjectVaultSelection::Project;
        let browser = cx.new(|cx| DocsBrowser::new(vault, window, cx).project_scoped());
        let subscription = cx.subscribe(&browser, |view, _, event, cx| match event {
            DocsBrowserEvent::VaultSelected(vault) => {
                view.vault = *vault;
                view.refresh(cx);
            }
            DocsBrowserEvent::OpenPath(path) => view.open(path.clone(), cx),
            DocsBrowserEvent::Search { query, mode } => view.search(query.clone(), *mode, cx),
            DocsBrowserEvent::SearchModeChanged => {
                view.search_generation = view.search_generation.wrapping_add(1);
            }
            DocsBrowserEvent::AskSonya(text) => cx.emit(ProjectDocsEvent::AskSonya(text.clone())),
            DocsBrowserEvent::Promote { .. } => {}
            DocsBrowserEvent::SetWorkbooks {
                vault,
                path,
                workbook_ids,
            } => view.set_workbooks(vault.clone(), path.clone(), workbook_ids.clone(), cx),
        });
        Self {
            project_id,
            domains,
            browser,
            _subscription: subscription,
            vault,
            project_root: None,
            vault_root: None,
            remote: false,
            initialized: false,
            generation: 0,
            read_generation: 0,
            search_generation: 0,
            workbooks: Vec::new(),
        }
    }

    /// Reloads this project's workbooks for the open document's "Add to workbooks" control.
    pub(crate) fn refresh_workbooks(&mut self, cx: &mut Context<Self>) {
        let store = self.domains.store.clone();
        let project_id = self.project_id.clone();
        let task = self.domains.runtime.spawn(async move {
            store
                .query(Scope::Project, &project_id, "offered", |requests| {
                    let project_id = Some(project_id.clone());
                    async move {
                        dispatch_list_workbooks(
                            &requests,
                            ListWorkbooksInput {
                                level: None,
                                project_id,
                            },
                        )
                        .await
                    }
                })
                .await
        });
        cx.spawn(async move |weak, cx| {
            if let Ok(Ok(output)) = task.await {
                let _ = weak.update(cx, |view, cx| {
                    view.workbooks = output.workbooks.clone();
                    view.offer_workbooks(cx);
                });
            }
        })
        .detach();
    }

    fn offer_workbooks(&mut self, cx: &mut Context<Self>) {
        let picker = WorkbookPicker {
            doc_vault: (self.vault == ProjectVaultSelection::Project).then(|| self.project_id.clone()),
            groups: vec![(None, self.workbooks.clone())],
        };
        self.browser
            .update(cx, |browser, cx| browser.set_workbooks(Some(picker), cx));
    }

    fn set_workbooks(&mut self, vault: Option<String>, path: String, workbook_ids: Vec<Uuid>, cx: &mut Context<Self>) {
        let requests = self.domains.requests.clone();
        let project_id = self.project_id.clone();
        let task = self.domains.runtime.spawn(async move {
            dispatch_set_document_workbooks(
                &requests,
                SetDocumentWorkbooksInput {
                    project_id: Some(project_id),
                    vault,
                    path,
                    workbook_ids,
                },
            )
            .await
        });
        cx.spawn(async move |weak, cx| {
            let _ = task.await;
            let _ = weak.update(cx, |view, cx| {
                // The document's workbooks just changed here, so the held list is asked for again.
                view.domains
                    .store
                    .invalidate(Scope::Project, &view.project_id);
                view.refresh_workbooks(cx);
            });
        })
        .detach();
    }

    pub(crate) fn set_project_root(&mut self, root: Option<PathBuf>, remote: bool, cx: &mut Context<Self>) {
        if self.initialized && self.project_root == root && self.remote == remote {
            return;
        }
        self.initialized = true;
        self.project_root = root;
        self.remote = remote;
        self.browser.update(cx, |browser, cx| {
            browser.reset(cx);
            browser.set_remote(remote, cx);
        });
        self.refresh(cx);
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        self.read_generation = self.read_generation.wrapping_add(1);
        self.search_generation = self.search_generation.wrapping_add(1);
        self.vault_root = None;
        if self.remote {
            return;
        }
        self.offer_workbooks(cx);
        self.browser
            .update(cx, |browser, cx| browser.set_tree(DocsLoad::Loading, cx));
        let generation = self.generation;
        let requests = self.domains.requests.clone();
        let id = self.project_id.clone();
        let vault = self.vault;
        let task = self
            .domains
            .runtime
            .spawn(async move { load_vault_tree(&requests, id, vault).await });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                if view.generation != generation {
                    return;
                }
                let state = match result {
                    Ok(Ok((entries, root))) => {
                        view.vault_root = root;
                        DocsLoad::Ready(entries)
                    }
                    Ok(Err(state)) => state,
                    Err(_) => DocsLoad::Failed,
                };
                view.browser
                    .update(cx, |browser, cx| browser.set_tree(state, cx));
            });
        })
        .detach();
    }

    fn open(&mut self, path: String, cx: &mut Context<Self>) {
        self.read_generation = self.read_generation.wrapping_add(1);
        let generation = self.read_generation;
        let requests = self.domains.requests.clone();
        let id = self.project_id.clone();
        let vault = self.vault;
        let vault_root = self.vault_root.clone();
        let project_root = self.project_root.clone();
        self.browser.update(cx, |browser, cx| {
            browser.set_document(DocsLoad::Loading, cx);
            browser.set_inspection(DocsLoad::Loading, cx);
        });
        let task = self
            .domains
            .runtime
            .spawn(async move { read_vault_document(&requests, id, vault, vault_root, project_root, path).await });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                if view.read_generation != generation {
                    return;
                }
                let (document, inspection) = match result {
                    Ok(states) => states,
                    Err(_) => (DocsLoad::Failed, DocsLoad::Failed),
                };
                view.browser.update(cx, |browser, cx| {
                    browser.set_document(document, cx);
                    browser.set_inspection(inspection, cx);
                });
            });
        })
        .detach();
    }

    fn search(&mut self, text: String, mode: SearchMode, cx: &mut Context<Self>) {
        self.search_generation = self.search_generation.wrapping_add(1);
        let generation = self.search_generation;
        let requests = self.domains.requests.clone();
        let project = self.project_id.clone();
        let vault = self.vault;
        self.browser
            .update(cx, |browser, cx| browser.set_results(DocsLoad::Loading, cx));
        let task = self
            .domains
            .runtime
            .spawn(async move { search_vault_docs(&requests, project, vault, text, mode).await });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                if view.search_generation != generation {
                    return;
                }
                let state = match result {
                    Ok(state) => state,
                    Err(_) => DocsLoad::Failed,
                };
                view.browser
                    .update(cx, |browser, cx| browser.set_results(state, cx));
            });
        })
        .detach();
    }
}

impl ProjectDocs {
    /// The Context tab's view switch, drawn under the documents' search field.
    pub(crate) fn set_switch(&mut self, switch: crate::components::library::LibrarySwitch, cx: &mut Context<Self>) {
        self.browser
            .update(cx, |browser, _| browser.set_switch(Some(switch)));
    }
}

impl Render for ProjectDocs {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.browser.clone()
    }
}
