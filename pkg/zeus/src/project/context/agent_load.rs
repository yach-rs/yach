//! Project instruction and workbook load.

use std::array::from_fn;
use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;

use gpui::{
    App, AppContext as _, Context, Div, ElementId, Entity, FocusHandle, InteractiveElement as _, IntoElement,
    KeyDownEvent, ParentElement as _, Render, ScrollHandle, StatefulInteractiveElement as _, Styled as _, Subscription,
    Window, div, relative, rems,
};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, IconName, Sizable as _, button::ButtonVariants as _};
use hades::project::{
    DeleteWorkbookInput, GetProjectVaultInput, InstructionInventory, ListProjectInstructionsInput, ProjectError,
    RepositoryEntryKind, SaveWorkbookInput, Workbook, WorkbookFileRef, WorkbookFileRole, WorkbookLocation,
    dispatch_delete_workbook, dispatch_get_project_vault, dispatch_list_project_instructions, dispatch_save_workbook,
};
use hermes::Scope;
use uuid::Uuid;

use super::editor::Draft;
use crate::application::shell::services::{DomainServices, repository_tree, stored_project_workbooks};
use crate::components::caret_tree::{CaretTree, CaretTreeEvent, TreeRow, TreeRowKind};
use crate::components::file_viewer::FileSource;
use crate::components::library::{self, IconTone, OrderState};
use crate::components::project_store::ProjectStore;
use crate::components::{Button, Icon, Input, InputEvent, InputState};
use crate::labels::agent_load as labels;
use crate::labels::files_reading;
use crate::labels::workshop as workshop_labels;
use crate::utils::vault_docs::vault_tree;

type OpenFile = Rc<dyn Fn(FileSource, &mut Window, &mut App)>;
type LoadFile = (
    String,
    usize,
    FileSource,
    Option<(Uuid, WorkbookFileRole)>,
    Vec<Uuid>,
    Option<WorkbookFileRef>,
);

struct SegmentTooltip {
    text: String,
    tones: Vec<IconTone>,
}

impl Render for SegmentTooltip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut content = div()
            .flex()
            .items_center()
            .gap_2()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().secondary)
            .text_color(cx.theme().secondary_foreground)
            .p_2()
            .child(self.text.clone());
        for tone in &self.tones {
            content = content.child(div().size(rems(0.75)).bg(tone.color(cx)));
        }
        content
    }
}

/// The Context tab's project-specific load; the host supplies the shared viewer action.
pub(crate) struct AgentLoad {
    project: String,
    root: Option<PathBuf>,
    domains: DomainServices,
    workbooks: Option<Result<Vec<Workbook>, ()>>,
    instructions: Option<Result<InstructionInventory, ()>>,
    selected: HashSet<Uuid>,
    order: Entity<OrderState>,
    draft: Option<Draft>,
    saving: bool,
    scroll: ScrollHandle,
    panel_scrolls: [ScrollHandle; 3],
    panel_focus: [Vec<FocusHandle>; 3],
    error: Option<String>,
    deleting: Option<Uuid>,
    hovered: Option<usize>,
    menu: Option<Uuid>,
    rename: Option<(Uuid, Entity<InputState>, Subscription)>,
    vault_tree: Option<Entity<CaretTree>>,
    repository_tree: Option<Entity<CaretTree>>,
    trees_failed: bool,
    tree_generation: u64,
    tree_subscriptions: Vec<Subscription>,
    generation: u64,
    open_file: OpenFile,
    _order_watch: Subscription,
    _project_watch: Option<Subscription>,
}

impl AgentLoad {
    pub(crate) fn new(
        project: String,
        root: Option<PathBuf>,
        domains: DomainServices,
        open_file: OpenFile,
        cx: &mut Context<Self>,
    ) -> Self {
        let order = OrderState::persisted(Some(&domains), cx);
        let order_watch = cx.observe(&order, |_, _, cx| cx.notify());
        let project_watch = ProjectStore::watch_project(&project, cx, |view: &mut Self, cx| view.refresh(cx));
        let mut view = Self {
            project,
            root,
            domains,
            workbooks: None,
            instructions: None,
            selected: HashSet::new(),
            order,
            draft: None,
            saving: false,
            scroll: ScrollHandle::new(),
            panel_scrolls: from_fn(|_| ScrollHandle::new()),
            panel_focus: from_fn(|_| Vec::new()),
            error: None,
            deleting: None,
            hovered: None,
            menu: None,
            rename: None,
            vault_tree: None,
            repository_tree: None,
            trees_failed: false,
            tree_generation: 0,
            tree_subscriptions: Vec::new(),
            generation: 0,
            open_file,
            _order_watch: order_watch,
            _project_watch: project_watch,
        };
        view.refresh(cx);
        view
    }

    pub(crate) fn set_project_root(&mut self, root: Option<PathBuf>, cx: &mut Context<Self>) {
        if self.root != root {
            self.root = root;
            self.refresh(cx);
        }
    }

    pub(crate) fn refresh(&mut self, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        let store = self.domains.store.clone();
        let requests = self.domains.requests.clone();
        let project = self.project.clone();
        let task = self.domains.runtime.spawn(async move {
            let books = stored_project_workbooks(&store, &project)
                .await
                .map_err(|_| ());
            let instructions = dispatch_list_project_instructions(
                &requests,
                ListProjectInstructionsInput {
                    project_id: project,
                    folder: None,
                },
            )
            .await
            .map(|output| output.inventory)
            .map_err(|_| ());
            (books, instructions)
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                if view.generation != generation {
                    return;
                }
                match result {
                    Ok((books, instructions)) => {
                        view.workbooks = Some(books);
                        view.instructions = Some(instructions);
                    }
                    Err(_) => {
                        view.workbooks = Some(Err(()));
                        view.instructions = Some(Err(()));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        let Some(draft) = &self.draft else { return };
        let new = draft.id.is_none();
        let draft_name = draft.name.clone();
        let submitted_name = draft.name.read(cx).value().to_string();
        let submitted_description = draft.description.read(cx).value().to_string();
        let submitted_files = draft.files.clone();
        let input = SaveWorkbookInput {
            project_id: Some(self.project.clone()),
            workbook_id: draft.id,
            name: submitted_name.clone(),
            description: submitted_description.clone(),
            files: submitted_files.clone(),
        };
        let hue = draft.hue;
        self.saving = true;
        self.error = None;
        cx.notify();
        let requests = self.domains.requests.clone();
        let task = self
            .domains
            .runtime
            .spawn(async move { dispatch_save_workbook(&requests, input).await });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                view.saving = false;
                let same_draft = view
                    .draft
                    .as_ref()
                    .is_some_and(|draft| draft.name == draft_name);
                match result {
                    Ok(Ok(output)) => {
                        if new {
                            view.order.update(cx, |order, cx| {
                                order.set_tone(
                                    ["project-workbooks/", &output.workbook.id.to_string()].concat(),
                                    hue,
                                    cx,
                                )
                            });
                        }
                        if same_draft {
                            let unchanged = view.draft.as_ref().is_some_and(|draft| {
                                draft.name.read(cx).value() == submitted_name.as_str()
                                    && draft.description.read(cx).value() == submitted_description.as_str()
                                    && draft.files == submitted_files
                            });
                            if unchanged {
                                view.draft = None;
                            } else if let Some(draft) = &mut view.draft {
                                draft.id = Some(output.workbook.id);
                            }
                            view.error = None;
                        }
                        view.domains.store.invalidate(Scope::Project, &view.project);
                        view.refresh(cx);
                    }
                    Ok(Err(error)) if same_draft => view.error = Some(error.to_string()),
                    Err(_) if same_draft => view.error = Some(labels::SAVE_FAILED.to_owned()),
                    _ => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn edit(&mut self, workbook: Option<Workbook>, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        let used = self
            .workbooks
            .as_ref()
            .and_then(|books| books.as_ref().ok())
            .into_iter()
            .flatten()
            .map(|book| {
                self.order
                    .read(cx)
                    .tone(&["project-workbooks/", &book.id.to_string()].concat())
            })
            .collect::<Vec<_>>();
        let hue = workbook
            .as_ref()
            .map(|book| {
                self.order
                    .read(cx)
                    .tone(&["project-workbooks/", &book.id.to_string()].concat())
            })
            .unwrap_or_else(|| IconTone::next_workbook_hue(&used));
        self.draft = Some(Draft::new(workbook.as_ref(), hue, window, cx));
        self.load_trees(cx);
    }

    fn load_trees(&mut self, cx: &mut Context<Self>) {
        self.tree_generation = self.tree_generation.wrapping_add(1);
        let generation = self.tree_generation;
        self.vault_tree = None;
        self.repository_tree = None;
        self.tree_subscriptions.clear();
        self.trees_failed = false;
        let requests = self.domains.requests.clone();
        let project = self.project.clone();
        let root = self.root.clone();
        let task = self.domains.runtime.spawn(async move {
            let vault = vault_tree(&requests, Some(project.clone()))
                .await
                .map_err(|_| ());
            let repo = async {
                let root = root.ok_or(())?;
                let vault =
                    match dispatch_get_project_vault(&requests, GetProjectVaultInput { project_id: project }).await {
                        Ok(vault) => Some(vault.root),
                        Err(ProjectError::AgentProjectHasNoVault) => None,
                        Err(_) => return Err(()),
                    };
                repository_tree(root, vault)
                    .await
                    .map(|(entries, _)| entries)
            }
            .await;
            (vault, repo)
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                if view.tree_generation != generation {
                    return;
                }
                let Some(draft) = &view.draft else { return };
                let checked_docs: HashSet<String> = draft
                    .files
                    .iter()
                    .filter(|file| file.role == WorkbookFileRole::Doc)
                    .map(|file| file.path.clone())
                    .collect();
                let checked_repo: HashSet<String> = draft
                    .files
                    .iter()
                    .filter(|file| file.role == WorkbookFileRole::Exemplar)
                    .map(|file| file.path.clone())
                    .collect();
                if let Ok((vault, repo)) = result {
                    match vault {
                        Ok(rows) => {
                            let tree = cx.new(|cx| {
                                CaretTree::new(rows.into_iter().map(TreeRow::from).collect(), Some(checked_docs), cx)
                            });
                            view.tree_subscriptions.push(cx.subscribe(
                                &tree,
                                |view: &mut Self, _, event: &CaretTreeEvent, cx| {
                                    if let CaretTreeEvent::CheckedChange { path, checked } = event {
                                        view.check_file(path, *checked, WorkbookFileRole::Doc, cx);
                                    }
                                },
                            ));
                            view.vault_tree = Some(tree);
                        }
                        Err(()) => view.trees_failed = true,
                    }
                    match repo {
                        Ok(rows) => {
                            let rows = rows
                                .into_iter()
                                .map(|row| {
                                    TreeRow::new(
                                        row.path,
                                        match row.kind {
                                            RepositoryEntryKind::File => TreeRowKind::File,
                                            RepositoryEntryKind::Directory => TreeRowKind::Directory,
                                        },
                                    )
                                })
                                .collect();
                            let tree = cx.new(|cx| CaretTree::new(rows, Some(checked_repo), cx));
                            view.tree_subscriptions.push(cx.subscribe(
                                &tree,
                                |view: &mut Self, _, event: &CaretTreeEvent, cx| {
                                    if let CaretTreeEvent::CheckedChange { path, checked } = event {
                                        view.check_file(path, *checked, WorkbookFileRole::Exemplar, cx);
                                    }
                                },
                            ));
                            view.repository_tree = Some(tree);
                        }
                        Err(()) => view.trees_failed = true,
                    }
                } else {
                    view.trees_failed = true;
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn check_file(&mut self, path: &str, checked: bool, role: WorkbookFileRole, cx: &mut Context<Self>) {
        if let Some(draft) = &mut self.draft {
            let location = match role {
                WorkbookFileRole::Doc => WorkbookLocation::Vault {
                    vault: Some(self.project.clone()),
                },
                WorkbookFileRole::Exemplar => WorkbookLocation::Project {
                    project_id: self.project.clone(),
                },
            };
            let file = WorkbookFileRef {
                role,
                location,
                path: path.to_owned(),
            };
            if checked {
                if !draft.files.contains(&file) {
                    draft.files.push(file);
                }
            } else {
                draft.files.retain(|existing| existing != &file);
            }
        }
        cx.notify();
    }

    fn delete(&mut self, id: Uuid, cx: &mut Context<Self>) {
        let requests = self.domains.requests.clone();
        let task = self
            .domains
            .runtime
            .spawn(async move { dispatch_delete_workbook(&requests, DeleteWorkbookInput { workbook_id: id }).await });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                match result {
                    Ok(Ok(_)) => {
                        view.deleting = None;
                        view.selected.remove(&id);
                        view.domains.store.invalidate(Scope::Project, &view.project);
                        view.refresh(cx);
                    }
                    Ok(Err(error)) => view.error = Some(error.to_string()),
                    Err(_) => view.error = Some(labels::FAILED.to_owned()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn rename(&mut self, book: &Workbook, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| {
            let mut state = InputState::new(window, cx);
            state.set_value(book.name.clone(), window, cx);
            state
        });
        let id = book.id;
        let watch = cx.subscribe(&input, move |view: &mut Self, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                view.save_rename(id, cx);
            }
            cx.notify();
        });
        library::focus_name(&input, window, cx);
        self.rename = Some((id, input, watch));
        self.menu = None;
        cx.notify();
    }

    fn save_rename(&mut self, id: Uuid, cx: &mut Context<Self>) {
        let Some((_, input, _)) = &self.rename else { return };
        let Some(book) = self
            .workbooks
            .as_ref()
            .and_then(|books| books.as_ref().ok())
            .and_then(|books| books.iter().find(|book| book.id == id))
        else {
            return;
        };
        let input = SaveWorkbookInput {
            project_id: Some(self.project.clone()),
            workbook_id: Some(id),
            name: input.read(cx).value().to_string(),
            description: book.description.clone(),
            files: book.files.iter().map(|file| file.file.clone()).collect(),
        };
        let requests = self.domains.requests.clone();
        let task = self
            .domains
            .runtime
            .spawn(async move { dispatch_save_workbook(&requests, input).await });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                match result {
                    Ok(Ok(_)) => {
                        view.rename = None;
                        view.error = None;
                        view.domains.store.invalidate(Scope::Project, &view.project);
                        view.refresh(cx);
                    }
                    Ok(Err(error)) => view.error = Some(error.to_string()),
                    Err(_) => view.error = Some(labels::SAVE_FAILED.to_owned()),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl AgentLoad {
    fn chips(&self, books: &[Workbook], cx: &mut Context<Self>) -> Div {
        let mut chips = div().flex().flex_wrap().gap_2();
        for book in books {
            let id = book.id;
            let color = self
                .order
                .read(cx)
                .tone(&["project-workbooks/", &id.to_string()].concat())
                .color(cx);
            let on = self.selected.contains(&id);
            let chip = Button::new(ElementId::Name(["agent-load-chip-", &id.to_string()].concat().into()))
                .label(book.name.clone())
                .outline()
                .small()
                .text_color(if on { cx.theme().background } else { color })
                .bg(if on { color } else { cx.theme().background })
                .border_color(color)
                .disabled(self.draft.is_some())
                .on_key_down(cx.listener(move |view, event: &KeyDownEvent, _, cx| {
                    if event.keystroke.key == "menu"
                        || (event.keystroke.key == "f10" && event.keystroke.modifiers.shift)
                    {
                        view.menu = Some(id);
                        cx.stop_propagation();
                        cx.notify();
                    }
                }))
                .on_click(cx.listener(move |view, _, _, cx| {
                    if !view.selected.remove(&id) {
                        view.selected.insert(id);
                    }
                    cx.notify();
                }));
            let chip = if on { chip.icon(IconName::Check) } else { chip };
            let edit = book.clone();
            let edit_view = cx.weak_entity();
            let rename = book.clone();
            let rename_view = cx.weak_entity();
            let delete_view = cx.weak_entity();
            let key = library::IconKey {
                tab: "project-workbooks",
                id: id.to_string(),
                order: self.order.clone(),
            };
            let menu_view = cx.weak_entity();
            let actions = library::CardMenu::new(
                library::ItemAction::offered(move |window, cx| {
                    let _ = rename_view.update(cx, |view, cx| view.rename(&rename, window, cx));
                }),
                library::ItemAction::offered(move |_, cx| {
                    let _ = delete_view.update(cx, |view, cx| {
                        view.deleting = Some(id);
                        cx.notify();
                    });
                }),
            )
            .more(vec![library::MenuEntry::new(labels::EDIT, move |window, cx| {
                let _ = edit_view.update(cx, |view, cx| view.edit(Some(edit.clone()), window, cx));
            })]);
            let menu = library::item_menu(library::ItemActions::with_tones(actions, key))
                .open(self.menu == Some(id))
                .on_open_change(move |open, _, cx| {
                    let _ = menu_view.update(cx, |view, cx| {
                        view.menu = if *open { Some(id) } else { None };
                        cx.notify();
                    });
                });
            let mut row = div().flex().items_center();
            if let Some((renaming, input, _)) = &self.rename
                && *renaming == id
            {
                row = row.child(
                    div()
                        .id(("agent-load-rename-input", id.as_u128() as usize))
                        .on_key_down(cx.listener(|view, event: &KeyDownEvent, _, cx| {
                            if event.keystroke.key == "escape" {
                                view.rename = None;
                                cx.stop_propagation();
                                cx.notify();
                            }
                        }))
                        .child(Input::new(input)),
                );
            } else {
                row = row.child(chip);
            }
            chips = chips.child(
                row.children(self.draft.is_none().then_some(menu)).children(
                    (self.draft.as_ref().and_then(|draft| draft.id) == Some(id))
                        .then(|| div().size(rems(0.4)).rounded_full().bg(color)),
                ),
            );
        }
        if let Some(draft) = &self.draft
            && draft.id.is_none()
        {
            let color = draft.hue.color(cx);
            let name = draft.name.read(cx).value().to_string();
            chips = chips.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .bg(color)
                    .text_color(cx.theme().background)
                    .px_3()
                    .py_2()
                    .child(if name.is_empty() { labels::NEW.to_owned() } else { name })
                    .child(
                        div()
                            .size(rems(0.4))
                            .rounded_full()
                            .bg(cx.theme().background),
                    ),
            );
        }
        chips = chips.child(
            Button::new("agent-load-new")
                .label(labels::NEW)
                .outline()
                .small()
                .disabled(self.draft.is_some())
                .on_click(cx.listener(|view, _, window, cx| view.edit(None, window, cx))),
        );
        chips
    }

    fn notices(&self, mut page: Div, books: &[Workbook], cx: &mut Context<Self>) -> Div {
        if self.workbooks.is_none() || self.instructions.is_none() {
            page = page.child(labels::LOADING);
        }
        if matches!(&self.workbooks, Some(Err(()))) || matches!(&self.instructions, Some(Err(()))) {
            page = page.child(
                div().flex().gap_2().child(labels::FAILED).child(
                    Button::new("agent-load-retry")
                        .label(labels::RETRY)
                        .ghost()
                        .on_click(cx.listener(|view, _, _, cx| view.refresh(cx))),
                ),
            );
        }
        if let (Some((id, _, _)), Some(error)) = (&self.rename, &self.error) {
            let id = *id;
            page = page.child(
                div().flex().gap_2().child(error.clone()).child(
                    Button::new("agent-load-rename-retry")
                        .label(labels::RETRY)
                        .ghost()
                        .on_click(cx.listener(move |view, _, _, cx| view.save_rename(id, cx))),
                ),
            );
        }
        if let Some(id) = self.deleting
            && let Some(book) = books.iter().find(|book| book.id == id)
        {
            page = page.child(
                div()
                    .flex()
                    .gap_2()
                    .child(labels::delete_confirmation(&book.name))
                    .child(
                        Button::new("agent-load-confirm-delete")
                            .label(labels::DELETE)
                            .danger()
                            .on_click(cx.listener(move |view, _, _, cx| view.delete(id, cx))),
                    )
                    .child(
                        Button::new("agent-load-cancel-delete")
                            .label(labels::CANCEL)
                            .outline()
                            .on_click(cx.listener(|view, _, _, cx| {
                                view.deleting = None;
                                cx.notify();
                            })),
                    ),
            );
        }
        page
    }

    fn editor(&self, draft: &Draft, cx: &mut Context<Self>) -> Div {
        let mut form = div()
            .flex()
            .flex_col()
            .gap_3()
            .child(Input::new(&draft.name))
            .child(Input::new(&draft.description));
        for (title, role) in [
            (labels::DOCS, WorkbookFileRole::Doc),
            (labels::EXEMPLARS, WorkbookFileRole::Exemplar),
        ] {
            form = form.child(
                div()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(title),
            );
            for (index, file) in draft
                .files
                .iter()
                .enumerate()
                .filter(|(_, file)| file.role == role)
            {
                let file = file.clone();
                form = form.child(
                    div()
                        .flex()
                        .justify_between()
                        .child(file.path.clone())
                        .child(
                            library::remove_button(("agent-load-remove", index)).on_click(cx.listener(
                                move |view, _, _, cx| {
                                    if let Some(draft) = &mut view.draft {
                                        draft.files.retain(|other| other != &file);
                                    }
                                    let tree = match file.role {
                                        WorkbookFileRole::Doc => &view.vault_tree,
                                        WorkbookFileRole::Exemplar => &view.repository_tree,
                                    };
                                    if let (Some(tree), Some(draft)) = (tree, &view.draft) {
                                        let checked = draft
                                            .files
                                            .iter()
                                            .filter(|other| other.role == file.role)
                                            .map(|other| other.path.clone())
                                            .collect();
                                        tree.update(cx, |tree, cx| tree.set_checked(Some(checked), cx));
                                    }
                                    cx.notify();
                                },
                            )),
                        ),
                );
            }
        }
        let mut browser = div()
            .flex()
            .flex_col()
            .gap_3()
            .child(labels::ADD)
            .child(workshop_labels::CONTEXT_VAULTS)
            .children(self.vault_tree.clone())
            .child(files_reading::REPOSITORY)
            .children(self.repository_tree.clone());
        if self.trees_failed {
            browser = browser.child(
                div().flex().gap_2().child(labels::FAILED).child(
                    Button::new("agent-load-trees-retry")
                        .label(labels::RETRY)
                        .ghost()
                        .on_click(cx.listener(|view, _, _, cx| view.load_trees(cx))),
                ),
            );
        } else if self.vault_tree.is_none() || self.repository_tree.is_none() {
            browser = browser.child(labels::LOADING);
        }
        let footer = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .border_t_1()
            .border_color(cx.theme().border)
            .py_2()
            .child(
                div()
                    .flex_1()
                    .text_color(cx.theme().danger)
                    .children(self.error.clone()),
            )
            .child(
                Button::new("agent-load-cancel")
                    .label(labels::CANCEL)
                    .outline()
                    .disabled(self.saving)
                    .on_click(cx.listener(|view, _, _, cx| {
                        if view.saving {
                            return;
                        }
                        view.draft = None;
                        view.error = None;
                        cx.notify();
                    })),
            )
            .child(
                Button::new("agent-load-save")
                    .label(if self.error.is_some() {
                        labels::RETRY
                    } else {
                        labels::SAVE
                    })
                    .primary()
                    .disabled(self.saving)
                    .on_click(cx.listener(|view, _, _, cx| view.save(cx))),
            );
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(
                div()
                    .id("agent-load-editor-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(
                        div()
                            .flex()
                            .items_stretch()
                            .child(div().flex_1().min_w_0().p_3().child(form))
                            .child(
                                div()
                                    .w(relative(0.36))
                                    .min_w_0()
                                    .border_l_1()
                                    .border_color(cx.theme().border)
                                    .p_3()
                                    .child(browser),
                            ),
                    ),
            )
            .child(footer)
    }

    fn files(&self, books: &[Workbook]) -> Vec<LoadFile> {
        let mut files = Vec::new();
        if let Some(Ok(inventory)) = &self.instructions
            && let Some(root) = &self.root
        {
            for entry in &inventory.applicable_files {
                let path = entry.path.to_string_lossy().into_owned();
                files.push((
                    path.clone(),
                    entry.estimated_tokens,
                    FileSource::linked(root.clone(), &path),
                    None,
                    Vec::<Uuid>::new(),
                    None::<WorkbookFileRef>,
                ));
            }
        }
        for book in books.iter().filter(|book| self.selected.contains(&book.id)) {
            for file in &book.files {
                if let Some(existing) = files
                    .iter_mut()
                    .find(|(_, _, _, _, _, identity)| identity.as_ref() == Some(&file.file))
                {
                    existing.4.push(book.id);
                } else {
                    files.push((
                        file.file.path.clone(),
                        file.estimated_tokens,
                        FileSource::Workbook {
                            project: self.project.clone(),
                            workbook: book.id,
                            path: file.file.path.clone(),
                        },
                        Some((book.id, file.file.role)),
                        vec![book.id],
                        Some(file.file.clone()),
                    ));
                }
            }
        }
        files
    }

    fn bar(&self, files: &[LoadFile], books: &[Workbook], total: usize, cx: &mut Context<Self>) -> Div {
        let mut bar = div().flex().w_full();
        for (index, (path, tokens, source, book, contributors, _)) in files.iter().enumerate() {
            let color = book
                .map(|(id, role)| {
                    let tone = self
                        .order
                        .read(cx)
                        .tone(&["project-workbooks/", &id.to_string()].concat());
                    if role == WorkbookFileRole::Exemplar {
                        tone.exemplar_color(cx)
                    } else {
                        tone.color(cx)
                    }
                })
                .unwrap_or(cx.theme().yellow);
            let open = self.open_file.clone();
            let source = source.clone();
            let key_open = open.clone();
            let key_source = source.clone();
            let tip = [
                path.as_str(),
                labels::SEPARATOR,
                &workshop_labels::workbook_tokens(*tokens),
            ]
            .concat();
            let names = contributors
                .iter()
                .filter_map(|id| books.iter().find(|book| book.id == *id))
                .map(|book| book.name.as_str())
                .collect::<Vec<_>>()
                .join(labels::LIST_SEPARATOR);
            let tip = if names.is_empty() {
                tip
            } else {
                [tip, names].join(labels::SEPARATOR)
            };
            let tones = contributors
                .iter()
                .map(|id| {
                    self.order
                        .read(cx)
                        .tone(&["project-workbooks/", &id.to_string()].concat())
                })
                .collect::<Vec<_>>();
            let dimmed = self.hovered.is_some_and(|hovered| hovered != index);
            let label = if total > 0 && *tokens as f32 / total as f32 >= 0.06 {
                path.clone()
            } else {
                String::new()
            };
            bar = bar.child(
                div()
                    .id(("agent-load-segment", index))
                    .focusable()
                    .w(relative(if total == 0 { 0.0 } else { *tokens as f32 / total as f32 }))
                    .bg(if dimmed { color.opacity(0.4) } else { color })
                    .border_1()
                    .border_color(if self.hovered == Some(index) {
                        cx.theme().foreground
                    } else {
                        color
                    })
                    .p_2()
                    .overflow_hidden()
                    .child(label)
                    .tooltip(move |_, cx| {
                        cx.new(|_| SegmentTooltip {
                            text: tip.clone(),
                            tones: tones.clone(),
                        })
                        .into()
                    })
                    .on_hover(cx.listener(move |view, hovered: &bool, _, cx| {
                        view.hovered = hovered.then_some(index);
                        cx.notify();
                    }))
                    .on_key_down(move |event: &KeyDownEvent, window, cx| {
                        if event.keystroke.key == "enter" {
                            key_open(key_source.clone(), window, cx);
                            cx.stop_propagation();
                        }
                    })
                    .on_click(move |_, window, cx| open(source.clone(), window, cx)),
            );
        }
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .justify_end()
                    .child(workshop_labels::workbook_tokens(total)),
            )
            .child(bar)
    }

    fn panels(&mut self, files: &[LoadFile], cx: &mut Context<Self>) -> Div {
        let mut panels = div()
            .flex()
            .items_stretch()
            .gap_3()
            .w_full()
            .flex_1()
            .min_h_0();
        for (panel_index, (title, role)) in [
            (labels::ALWAYS_READ, None),
            (labels::DOCS, Some(WorkbookFileRole::Doc)),
            (labels::EXEMPLARS, Some(WorkbookFileRole::Exemplar)),
        ]
        .into_iter()
        .enumerate()
        {
            let subtotal = files
                .iter()
                .filter(|(_, _, _, book, _, _)| book.map(|(_, kind)| kind) == role)
                .map(|(_, tokens, _, _, _, _)| tokens)
                .sum::<usize>();
            let count = files
                .iter()
                .filter(|(_, _, _, book, _, _)| book.map(|(_, kind)| kind) == role)
                .count();
            self.panel_focus[panel_index].resize_with(count, || cx.focus_handle());
            let focus = self.panel_focus[panel_index].clone();
            let handle = self.panel_scrolls[panel_index].clone();
            let mut rows = div()
                .id(("agent-load-panel-scroll", panel_index))
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .overflow_y_scroll()
                .track_scroll(&handle);
            for (row_index, (index, (path, tokens, source, book, contributors, _))) in files
                .iter()
                .enumerate()
                .filter(|(_, (_, _, _, book, _, _))| book.map(|(_, kind)| kind) == role)
                .enumerate()
            {
                let open = self.open_file.clone();
                let source = source.clone();
                let count = if contributors.len() > 1 {
                    labels::in_workbooks(contributors.len())
                } else {
                    String::new()
                };
                let label = labels::file_summary(path, &count, &workshop_labels::workbook_tokens(*tokens));
                let color = book
                    .map(|(id, role)| {
                        let tone = self
                            .order
                            .read(cx)
                            .tone(&["project-workbooks/", &id.to_string()].concat());
                        if role == WorkbookFileRole::Exemplar {
                            tone.exemplar_color(cx)
                        } else {
                            tone.color(cx)
                        }
                    })
                    .unwrap_or(cx.theme().yellow);
                let row_scroll = handle.clone();
                let row_focus = focus.clone();
                let key_open = open.clone();
                let key_source = source.clone();
                rows = rows.child(
                    div()
                        .id(("agent-load-row-container", index))
                        .track_focus(&focus[row_index])
                        .focusable()
                        .on_key_down(move |event: &KeyDownEvent, window, cx| {
                            let target = match event.keystroke.key.as_str() {
                                "up" => row_index.checked_sub(1),
                                "down" => row_index
                                    .checked_add(1)
                                    .filter(|index| *index < row_focus.len()),
                                "enter" => {
                                    key_open(key_source.clone(), window, cx);
                                    cx.stop_propagation();
                                    return;
                                }
                                _ => return,
                            };
                            if let Some(target) = target {
                                row_scroll.scroll_to_item(target);
                                window.focus(&row_focus[target], cx);
                                cx.stop_propagation();
                            }
                        })
                        .flex()
                        .items_center()
                        .gap_2()
                        .border_b_1()
                        .border_color(cx.theme().border)
                        .bg(if self.hovered == Some(index) {
                            cx.theme().secondary
                        } else {
                            cx.theme().background
                        })
                        .child(div().size(rems(0.6)).bg(color))
                        .child(
                            div().flex_1().min_w_0().child(
                                Button::new(("agent-load-row", index))
                                    .ghost()
                                    .label(path.clone())
                                    .accessibility_label(label)
                                    .on_click(move |_, window, cx| open(source.clone(), window, cx)),
                            ),
                        )
                        .child(count)
                        .child(workshop_labels::workbook_tokens(*tokens))
                        .child(Icon::new(IconName::ChevronRight)),
                );
            }
            panels = panels.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .border_1()
                    .border_color(cx.theme().border)
                    .p_2()
                    .child(
                        div()
                            .border_b_1()
                            .border_color(cx.theme().border)
                            .child([title, labels::SEPARATOR, &workshop_labels::workbook_tokens(subtotal)].concat()),
                    )
                    .child(rows),
            );
        }
        panels
    }
}

impl Render for AgentLoad {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let books = self
            .workbooks
            .as_ref()
            .and_then(|books| books.as_ref().ok())
            .cloned()
            .unwrap_or_default();
        let chips = self.chips(&books, cx);
        let page = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap_3()
            .child(labels::TITLE)
            .child(labels::INTRO)
            .child(chips);
        let page = self.notices(page, &books, cx);
        if let Some(draft) = &self.draft {
            return page.child(self.editor(draft, cx));
        }
        let files = self.files(&books);
        let total = files.iter().map(|(_, tokens, _, _, _, _)| tokens).sum();
        let empty = self.selected.is_empty();
        let panels = self.panels(&files, cx);
        page.child(
            div()
                .id("agent-load-scroll")
                .flex()
                .flex_col()
                .gap_3()
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&self.scroll)
                .child(self.bar(&files, &books, total, cx))
                .children(empty.then(|| div().child(labels::NO_WORKBOOKS_ON)))
                .child(panels),
        )
    }
}
