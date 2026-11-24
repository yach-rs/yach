use gpui::{AppContext as _, Context, ParentElement as _, Styled as _, Window, div};
use gpui_kit::component::{Sizable as _, button::ButtonVariants as _};
use hades::project::{ProjectVaultSelection, PromoteVaultNoteInput};
use kea::SearchMode;

use super::{WorkshopContext, WorkshopContextEvent};
use crate::components::project_store::ProjectStore;
use crate::components::{Button, DocsBrowser, DocsBrowserEvent, DocsLoad};
use crate::labels::workshop as labels;
use crate::utils::{load_vault_tree, read_vault_document, search_vault_docs};

impl WorkshopContext {
    fn open_vault(&mut self, id: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        if self.domains.is_none() {
            return;
        }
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
        }));
        self.browser_project = Some(project);
        self.browser_root = root;
        self.browser = Some(browser);
        self.promotion = None;
        self.refresh_browser(vault, cx);
        cx.notify();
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

    pub(super) fn render_docs(&self, cx: &mut Context<Self>) -> gpui::Div {
        let mut body = div().flex().flex_col().gap_3();
        if let Some(browser) = &self.browser {
            body = body.child(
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
            if let Some((source, _)) = &self.promotion {
                match source {
                    ProjectVaultSelection::Project => {
                        if let Some(id) = &self.browser_project {
                            let id = id.clone();
                            body = body.child(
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
                            body = body.child(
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
                body = body.child(if ok {
                    labels::CONTEXT_PROMOTION_DONE
                } else {
                    labels::CONTEXT_PROMOTION_FAILED
                });
            }
            return body.child(browser.clone());
        }
        if let Some(figures) = &self.figures {
            for (index, figure) in figures.iter().enumerate() {
                let id = figure.id.clone();
                let documents = figure.documents.map_or_else(
                    || labels::CONTEXT_FIGURES_UNAVAILABLE.to_owned(),
                    |value| value.to_string(),
                );
                let gaps = figure.gaps.map_or_else(
                    || labels::CONTEXT_FIGURES_UNAVAILABLE.to_owned(),
                    |value| value.to_string(),
                );
                let row = div()
                    .flex()
                    .gap_2()
                    .items_center()
                    .child(
                        Button::new(("workshop-project-vault", index))
                            .label(figure.name.clone())
                            .outline()
                            .small()
                            .on_click(cx.listener(move |view, _, window, cx| view.open_vault(id.clone(), window, cx))),
                    )
                    .child(labels::context_document_count(&documents));
                body = body.child(if figure.id.is_some() {
                    row.child(labels::context_gap_count(&gaps))
                } else {
                    row
                });
            }
        } else {
            body = body
                .child(
                    Button::new("workshop-personal-vault")
                        .label(labels::CONTEXT_PERSONAL)
                        .outline()
                        .small()
                        .on_click(cx.listener(|view, _, window, cx| view.open_vault(None, window, cx))),
                )
                .child(labels::CONTEXT_FIGURES_UNAVAILABLE);
        }
        body
    }
}
