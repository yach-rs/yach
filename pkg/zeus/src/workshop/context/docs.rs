use gpui::{AppContext as _, Context, ParentElement as _, Styled as _, Window, div};
use gpui_kit::component::{Sizable as _, button::ButtonVariants as _};
use hades::project::{
    ProjectVaultSelection, PromoteVaultNoteInput, SetDocumentWorkbooksInput, dispatch_set_document_workbooks,
};
use kea::{GetVaultStatsInput, SearchMode, dispatch_get_vault_stats};
use uuid::Uuid;

use super::{WorkshopContext, WorkshopContextEvent, chips, note};
use crate::application::shell::services::{stored_global_workbooks, stored_project_workbooks};
use crate::components::layout::loading_line;
use crate::components::library;
use crate::components::project_store::ProjectStore;
use crate::components::{Button, DocsBrowser, DocsBrowserEvent, DocsLoad, WorkbookPicker};
use crate::labels::workshop as labels;
use crate::utils::{load_vault_tree, read_vault_document, search_vault_docs};

fn vault_card_key(id: Option<&str>) -> String {
    ["vault:", id.unwrap_or("personal")].concat()
}

/// One vault and its document count; `id` is `None` for the personal vault.
pub(super) struct ProjectFigures {
    id: Option<String>,
    name: String,
    documents: Option<usize>,
}

impl WorkshopContext {
    /// Takes the user's own projects (built-in agent projects are not vaults) and reloads the vault figures.
    pub(in crate::workshop) fn refresh(&mut self, projects: Vec<(String, String)>, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        self.vault_count = Some(projects.len() + 1);
        self.projects = projects.clone();
        self.search_generation = self.search_generation.wrapping_add(1);
        self.search_results = None;
        self.figures = None;
        let Some(domains) = self.domains.clone() else {
            cx.notify();
            return;
        };
        let requests = domains.requests.clone();
        let task = domains.runtime.spawn(async move {
            let mut vaults = vec![(None, labels::CONTEXT_PERSONAL.to_owned())];
            vaults.extend(projects.into_iter().map(|(id, name)| (Some(id), name)));
            let mut figures = Vec::with_capacity(vaults.len());
            for (id, name) in vaults {
                let documents = dispatch_get_vault_stats(&requests, GetVaultStatsInput { vault: id.clone() })
                    .await
                    .ok()
                    .and_then(|output| usize::try_from(output.stats.document_count).ok());
                figures.push(ProjectFigures { id, name, documents });
            }
            figures
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                if view.generation == generation {
                    view.figures = result.ok();
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// One row per vault with its document count; each row opens that vault.
    fn render_vaults(&self, cx: &mut Context<Self>) -> gpui::Div {
        let Some((search, _)) = &self.vault_filter else {
            return div();
        };
        let query = search.read(cx).value().trim().to_lowercase();
        let mut rows = div();
        let mut cards = library::Cards::new("workshop-vaults", &self.order);
        if self.figures.is_none() {
            rows = rows.child(
                div()
                    .px_3()
                    .child(loading_line(labels::CONTEXT_VAULTS_LOADING, cx)),
            );
        }
        let mut matches = 0;
        for (index, figure) in self.figures.iter().flatten().enumerate() {
            let documents = figure.documents.map_or_else(
                || labels::CONTEXT_DOCUMENTS_UNAVAILABLE.to_owned(),
                |count| labels::context_documents(&count.to_string()),
            );
            let kind = if figure.id.is_some() {
                labels::CONTEXT_PROJECT_VAULT
            } else {
                labels::CONTEXT_PERSONAL_KIND
            };
            let key = vault_card_key(figure.id.as_deref());
            if !figure.name.to_lowercase().contains(&query) && !kind.to_lowercase().contains(&query) {
                cards.hidden(key);
                continue;
            }
            matches += 1;
            let id = figure.id.clone();
            let card = library::workshop_card(
                ("workshop-context-vault", index),
                figure.name.clone(),
                kind,
                false,
                library::pill(documents, library::PillTone::Green, cx),
                (
                    library::CardIcon::Glyph(gpui_kit::component::IconName::BookOpen),
                    self.last_opened.get(&key).copied(),
                ),
                cx,
            );
            cards.push_leading(
                key,
                figure.name.clone(),
                card,
                cx.listener(move |view, _, window, cx| view.open_vault(id.clone(), window, cx)),
                // A vault is a folder on disk that Yach indexes; it is renamed or removed where it lives.
                library::CardMenu::new(library::ItemAction::NotOffered, library::ItemAction::NotOffered),
            );
        }
        let mut rows = cards.render(rows, cx);
        if self.figures.is_some() && matches == 0 {
            rows = rows.child(library::list_note(labels::LIBRARY_NO_MATCHES, cx));
        }
        let mut detail = library::panel().child(
            div()
                .flex()
                .justify_between()
                .items_center()
                .children(
                    self.vault_count
                        .map(|count| note(labels::context_vault_total(&count.to_string()), cx)),
                )
                .child(self.render_search_toggle(cx)),
        );
        if self.search_input.is_some() {
            detail = detail.child(self.render_search(cx));
        }
        // The vault list leads into each vault rather than choosing one here, so this pane has no item header.
        library::frame(
            library::sidebar("workshop-vaults", labels::CONTEXT_VAULTS, div(), search, rows, cx),
            library::empty_detail_with(detail),
            cx,
        )
    }
    pub(super) fn open_vault(&mut self, id: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        if self.domains.is_none() {
            return;
        }
        cx.emit(WorkshopContextEvent::VaultOpened(vault_card_key(id.as_deref())));
        let project = id
            .clone()
            .or_else(|| self.projects.first().map(|(id, _)| id.clone()))
            .unwrap_or_default();
        let vault = if id.is_some() {
            ProjectVaultSelection::Project
        } else {
            ProjectVaultSelection::Personal
        };
        let root = ProjectStore::global(cx).and_then(|store| {
            store.read(cx).project(&project).and_then(|project| {
                project
                    .local_binding
                    .as_ref()
                    .and_then(|binding| binding.root.clone())
            })
        });
        let browser = cx.new(|cx| {
            let mut browser = DocsBrowser::new(vault, window, cx);
            browser.enable_promote(labels::CONTEXT_PROMOTE);
            browser
        });
        self.browser_subscription = Some(cx.subscribe(&browser, |view, _, event, cx| match event {
            DocsBrowserEvent::AskSonya(text) => cx.emit(WorkshopContextEvent::AskResearcher(text.clone())),
            DocsBrowserEvent::VaultSelected(vault) => view.refresh_browser(*vault, cx),
            DocsBrowserEvent::OpenPath(path) => view.open_document(path.clone(), cx),
            DocsBrowserEvent::Search { query, mode } => view.search_browser(query.clone(), *mode, cx),
            DocsBrowserEvent::SearchModeChanged => {
                view.browser_search_generation = view.browser_search_generation.wrapping_add(1);
            }
            DocsBrowserEvent::Promote { vault, path } => {
                view.promotion = Some((*vault, path.clone()));
                view.promotion_status = None;
                cx.notify();
            }
            DocsBrowserEvent::SetWorkbooks {
                vault,
                path,
                workbook_ids,
            } => view.set_document_workbooks(vault.clone(), path.clone(), workbook_ids.clone(), cx),
        }));
        self.browser_project = Some(project);
        self.browser_root = root;
        self.browser = Some(browser);
        self.promotion = None;
        self.refresh_browser(vault, cx);
        cx.notify();
    }

    /// Offers global workbooks, then every project's grouped by project, to the open document's "Add to
    /// workbooks" control.
    fn offer_workbooks(&mut self, cx: &mut Context<Self>) {
        let (Some(domains), Some(browser)) = (self.domains.clone(), self.browser.clone()) else {
            return;
        };
        let doc_vault = (self.browser_vault == ProjectVaultSelection::Project)
            .then(|| self.browser_project.clone())
            .flatten();
        let projects = self.projects.clone();
        let store = domains.store.clone();
        // The global workbooks and each project's own, each held by the store under its owner.
        let task = domains.runtime.spawn(async move {
            let globals = stored_global_workbooks(&store).await?;
            let mut groups = vec![(Some(labels::CONTEXT_GLOBAL_WORKBOOKS.to_owned()), globals)];
            for (id, name) in projects {
                groups.push((Some(name), stored_project_workbooks(&store, &id).await?));
            }
            Ok::<_, ()>(groups)
        });
        cx.spawn(async move |_, cx| {
            let Ok(Ok(groups)) = task.await else { return };
            browser.update(cx, |browser, cx| {
                browser.set_workbooks(Some(WorkbookPicker { doc_vault, groups }), cx)
            });
        })
        .detach();
    }

    fn set_document_workbooks(
        &mut self,
        vault: Option<String>,
        path: String,
        workbook_ids: Vec<Uuid>,
        cx: &mut Context<Self>,
    ) {
        let Some(domains) = self.domains.clone() else { return };
        let requests = domains.requests.clone();
        let task = domains.runtime.spawn(async move {
            dispatch_set_document_workbooks(
                &requests,
                SetDocumentWorkbooksInput {
                    project_id: None,
                    vault,
                    path,
                    workbook_ids,
                },
            )
            .await
        });
        cx.spawn(async move |weak, cx| {
            let _ = task.await;
            let _ = weak.update(cx, |view, cx| view.offer_workbooks(cx));
        })
        .detach();
    }

    fn refresh_browser(&mut self, vault: ProjectVaultSelection, cx: &mut Context<Self>) {
        self.browser_generation = self.browser_generation.wrapping_add(1);
        self.browser_read_generation = self.browser_read_generation.wrapping_add(1);
        self.browser_search_generation = self.browser_search_generation.wrapping_add(1);
        self.browser_vault = vault;
        self.vault_root = None;
        self.promotion = None;
        let (Some(domains), Some(project), Some(browser)) =
            (self.domains.clone(), self.browser_project.clone(), self.browser.clone())
        else {
            return;
        };
        let remote = vault == ProjectVaultSelection::Project && self.browser_root.is_none();
        browser.update(cx, |browser, cx| {
            browser.set_remote(remote, cx);
            browser.set_tree(
                if remote {
                    DocsLoad::Unavailable
                } else {
                    DocsLoad::Loading
                },
                cx,
            );
        });
        if remote {
            return;
        }
        self.offer_workbooks(cx);
        let generation = self.browser_generation;
        let requests = domains.requests.clone();
        let task = domains
            .runtime
            .spawn(async move { load_vault_tree(&requests, project, vault).await });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                if view.browser_generation != generation {
                    return;
                }
                let load = match result {
                    Ok(Ok((entries, root))) => {
                        view.vault_root = root;
                        DocsLoad::Ready(entries)
                    }
                    Ok(Err(state)) => state,
                    _ => DocsLoad::Failed,
                };
                if let Some(browser) = &view.browser {
                    browser.update(cx, |browser, cx| browser.set_tree(load, cx));
                }
            });
        })
        .detach();
    }

    fn open_document(&mut self, path: String, cx: &mut Context<Self>) {
        self.browser_read_generation = self.browser_read_generation.wrapping_add(1);
        let generation = self.browser_read_generation;
        let (Some(domains), Some(project), Some(browser)) =
            (self.domains.clone(), self.browser_project.clone(), self.browser.clone())
        else {
            return;
        };
        let vault = self.browser_vault;
        let vault_root = self.vault_root.clone();
        let project_root = self.browser_root.clone();
        browser.update(cx, |browser, cx| {
            browser.set_document(DocsLoad::Loading, cx);
            browser.set_inspection(DocsLoad::Loading, cx);
        });
        let requests = domains.requests.clone();
        let task = domains
            .runtime
            .spawn(async move { read_vault_document(&requests, project, vault, vault_root, project_root, path).await });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                if view.browser_read_generation != generation {
                    return;
                }
                let (document, inspection) = match result {
                    Ok(states) => states,
                    Err(_) => (DocsLoad::Failed, DocsLoad::Failed),
                };
                if let Some(browser) = &view.browser {
                    browser.update(cx, |browser, cx| {
                        browser.set_document(document, cx);
                        browser.set_inspection(inspection, cx);
                    });
                }
            });
        })
        .detach();
    }

    fn search_browser(&mut self, text: String, mode: SearchMode, cx: &mut Context<Self>) {
        self.browser_search_generation = self.browser_search_generation.wrapping_add(1);
        let generation = self.browser_search_generation;
        let (Some(domains), Some(project), Some(browser)) =
            (self.domains.clone(), self.browser_project.clone(), self.browser.clone())
        else {
            return;
        };
        browser.update(cx, |browser, cx| browser.set_results(DocsLoad::Loading, cx));
        let vault = self.browser_vault;
        let requests = domains.requests.clone();
        let task = domains
            .runtime
            .spawn(async move { search_vault_docs(&requests, project, vault, text, mode).await });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                if view.browser_search_generation != generation {
                    return;
                }
                let load = match result {
                    Ok(state) => state,
                    Err(_) => DocsLoad::Failed,
                };
                if let Some(browser) = &view.browser {
                    browser.update(cx, |browser, cx| browser.set_results(load, cx));
                }
            });
        })
        .detach();
    }

    fn promote(&mut self, project_id: String, target: ProjectVaultSelection, cx: &mut Context<Self>) {
        let (Some(domains), Some((source, path))) = (self.domains.clone(), self.promotion.clone()) else {
            return;
        };
        let service = domains.project.clone();
        let task = domains.runtime.spawn(async move {
            service
                .promote_vault_note(PromoteVaultNoteInput {
                    project_id,
                    source,
                    path,
                    target,
                })
                .await
        });
        self.promotion = None;
        cx.spawn(async move |weak, cx| {
            let ok = matches!(task.await, Ok(Ok(_)));
            let _ = weak.update(cx, |view, cx| {
                view.promotion_status = Some(ok);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn render_docs(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        let Some(browser) = self.browser.clone() else {
            return self.render_vaults(cx);
        };
        let mut bar = div().flex().items_center().gap_3().mb_2().child(
            Button::new("workshop-context-vaults")
                .label(labels::CONTEXT_BACK_TO_VAULTS)
                .ghost()
                .small()
                .on_click(cx.listener(|view, _, _, cx| {
                    view.browser = None;
                    view.browser_subscription = None;
                    view.browser_generation = view.browser_generation.wrapping_add(1);
                    view.browser_read_generation = view.browser_read_generation.wrapping_add(1);
                    view.browser_search_generation = view.browser_search_generation.wrapping_add(1);
                    view.promotion = None;
                    cx.notify();
                })),
        );
        let vault_name = match (&self.browser_vault, &self.browser_project) {
            (ProjectVaultSelection::Personal, _) => Some(labels::CONTEXT_PERSONAL.to_owned()),
            (ProjectVaultSelection::Project, Some(id)) => self
                .projects
                .iter()
                .find(|(project, _)| project == id)
                .map(|(_, name)| name.clone()),
            (ProjectVaultSelection::Project, None) => None,
        };
        bar = bar.children(vault_name.map(|name| note(name, cx)));
        let mut promote = chips().ml_auto();
        if let Some((source, _)) = &self.promotion {
            promote = promote.child(note(labels::CONTEXT_PROMOTE_TO, cx));
            match source {
                ProjectVaultSelection::Project => {
                    if let Some(id) = &self.browser_project {
                        let id = id.clone();
                        promote = promote.child(
                            Button::new("promote-personal")
                                .label(labels::CONTEXT_PERSONAL)
                                .outline()
                                .small()
                                .on_click(cx.listener(move |view, _, _, cx| {
                                    view.promote(id.clone(), ProjectVaultSelection::Personal, cx)
                                })),
                        );
                    }
                }
                ProjectVaultSelection::Personal => {
                    if let Some((id, name)) = self
                        .projects
                        .iter()
                        .find(|(id, _)| Some(id) == self.browser_project.as_ref())
                    {
                        let id = id.clone();
                        promote = promote.child(
                            Button::new("promote-selected-project")
                                .label(name.clone())
                                .outline()
                                .small()
                                .on_click(cx.listener(move |view, _, _, cx| {
                                    view.promote(id.clone(), ProjectVaultSelection::Project, cx)
                                })),
                        );
                    }
                }
            }
        }
        if let Some(ok) = self.promotion_status {
            promote = promote.child(note(
                if ok {
                    labels::CONTEXT_PROMOTION_DONE
                } else {
                    labels::CONTEXT_PROMOTION_FAILED
                },
                cx,
            ));
        }
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(bar.child(promote))
            .child(div().flex().flex_1().min_h_0().child(browser))
    }
}
