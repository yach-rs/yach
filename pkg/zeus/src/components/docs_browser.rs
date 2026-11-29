use std::collections::HashSet;

use gpui::{
    Anchor, AppContext as _, Context, ElementId, Entity, EventEmitter, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, Styled as _, Subscription, Window, div, prelude::*, px, rems,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Selectable as _, Sizable as _, button::ButtonVariants as _, popover::Popover, tooltip::Tooltip,
};
use hades::project::{
    DocClassification, DocInspection, ProjectVaultSelection, Workbook, WorkbookFileRole, WorkbookLocation,
};
use kea::{SearchMode, VaultKnowledge, VaultKnowledgeTreeEntry, VaultKnowledgeTreeEntryKind};
use uuid::Uuid;

use super::library::{self, LibrarySwitch};
use super::{Button, Icon, Input, InputEvent, InputState, layout};
use crate::application::theme::mono_text;
use crate::labels::context as labels;

pub(crate) enum DocsLoad<T> {
    Loading,
    Unavailable,
    Failed,
    Ready(T),
}

pub(crate) enum DocsBrowserEvent {
    VaultSelected(ProjectVaultSelection),
    OpenPath(String),
    Search {
        query: String,
        mode: SearchMode,
    },
    SearchModeChanged,
    AskSonya(String),
    Promote {
        vault: ProjectVaultSelection,
        path: String,
    },
    /// The open document should belong to exactly these workbooks among the ones offered.
    SetWorkbooks {
        vault: Option<String>,
        path: String,
        workbook_ids: Vec<Uuid>,
    },
}

/// Workbooks the open document can be added to, grouped (by project where the caller offers several), and the
/// vault id the browser's current vault stands for (none for the personal vault).
pub(crate) struct WorkbookPicker {
    pub(crate) doc_vault: Option<String>,
    pub(crate) groups: Vec<(Option<String>, Vec<Workbook>)>,
}

impl WorkbookPicker {
    fn holds(&self, workbook: &Workbook, path: &str) -> bool {
        workbook.files.iter().any(|file| {
            file.file.role == WorkbookFileRole::Doc
                && file.file.location
                    == (WorkbookLocation::Vault {
                        vault: self.doc_vault.clone(),
                    })
                && file.file.path == path
        })
    }

    fn members(&self, path: &str) -> Vec<Uuid> {
        self.groups
            .iter()
            .flat_map(|(_, workbooks)| workbooks)
            .filter(|workbook| self.holds(workbook, path))
            .map(|workbook| workbook.id)
            .collect()
    }
}

pub(crate) struct DocsBrowser {
    vault: ProjectVaultSelection,
    tree: DocsLoad<Vec<VaultKnowledgeTreeEntry>>,
    document: Option<DocsLoad<VaultKnowledge>>,
    inspection: Option<DocsLoad<DocInspection>>,
    selected: Option<String>,
    search: Entity<InputState>,
    mode: SearchMode,
    results: Option<DocsLoad<Vec<VaultKnowledgeTreeEntry>>>,
    remote: bool,
    promote_label: Option<&'static str>,
    workbooks: Option<WorkbookPicker>,
    workbooks_open: bool,
    /// The host page's view switch, drawn under the search field.
    switch: Option<LibrarySwitch>,
    /// A project's Context shows only the project's vault; the Workshop offers both.
    project_scoped: bool,
    title: &'static str,
    /// The tree's folded folders, by path.
    collapsed: HashSet<String>,
    _search_events: Subscription,
}

impl EventEmitter<DocsBrowserEvent> for DocsBrowser {}

impl DocsBrowser {
    pub(crate) fn new(vault: ProjectVaultSelection, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(labels::SEARCH_HINT));
        // Enter runs the search; an emptied field returns to the tree.
        let search_events = cx.subscribe(&search, |view: &mut Self, _, event: &InputEvent, cx| match event {
            InputEvent::PressEnter { .. } => view.search(cx),
            InputEvent::Change if view.search.read(cx).value().is_empty() && view.results.is_some() => {
                view.results = None;
                cx.notify();
            }
            _ => {}
        });
        Self {
            vault,
            tree: DocsLoad::Loading,
            document: None,
            inspection: None,
            selected: None,
            search,
            mode: SearchMode::FullText,
            results: None,
            remote: false,
            promote_label: None,
            workbooks: None,
            workbooks_open: false,
            switch: None,
            project_scoped: false,
            title: labels::VAULTS,
            collapsed: HashSet::new(),
            _search_events: search_events,
        }
    }

    /// Shows only the project's own vault, titled Docs: a project's Context never reaches the personal vault.
    pub(crate) fn project_scoped(mut self) -> Self {
        self.project_scoped = true;
        self.title = labels::DOCS;
        self
    }

    /// The host page's view switch, drawn under the search field.
    pub(crate) fn set_switch(&mut self, switch: Option<LibrarySwitch>) {
        self.switch = switch;
    }

    /// Offers the workbooks the open document can be added to; none hides the control.
    pub(crate) fn set_workbooks(&mut self, picker: Option<WorkbookPicker>, cx: &mut Context<Self>) {
        self.workbooks = picker;
        cx.notify();
    }

    fn toggle_workbook(&mut self, id: Uuid, cx: &mut Context<Self>) {
        let (Some(picker), Some(path)) = (&self.workbooks, self.selected.clone()) else {
            return;
        };
        let mut workbook_ids = picker.members(&path);
        if let Some(position) = workbook_ids.iter().position(|member| *member == id) {
            workbook_ids.remove(position);
        } else {
            workbook_ids.push(id);
        }
        cx.emit(DocsBrowserEvent::SetWorkbooks {
            vault: picker.doc_vault.clone(),
            path,
            workbook_ids,
        });
    }

    /// The open document's "Add to workbooks" multiselect: a disclosure listing every offered workbook.
    fn render_workbooks(&self, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let picker = self.workbooks.as_ref()?;
        let path = self.selected.as_deref()?;
        let members = picker.members(path);
        let mut control = div().flex().flex_col().gap_1().pt_2().child(
            Button::new("docs-add-to-workbooks")
                .label(labels::add_to_workbooks_count(members.len()))
                .outline()
                .small()
                .selected(self.workbooks_open)
                .on_click(cx.listener(|view, _, _, cx| {
                    view.workbooks_open = !view.workbooks_open;
                    cx.notify();
                })),
        );
        if !self.workbooks_open {
            return Some(control);
        }
        let muted = cx.theme().muted_foreground;
        let mut list = div()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .border_1()
            .border_color(cx.theme().border);
        let mut index = 0_usize;
        for (group, workbooks) in &picker.groups {
            if workbooks.is_empty() {
                continue;
            }
            if let Some(group) = group {
                list = list.child(
                    div()
                        .pt_1()
                        .text_xs()
                        .text_color(muted)
                        .child(group.clone()),
                );
            }
            for workbook in workbooks {
                let id = workbook.id;
                let held = members.contains(&id);
                list = list.child(
                    Button::new(("docs-workbook", index))
                        .label(workbook.name.clone())
                        .ghost()
                        .small()
                        .selected(held)
                        .icon(if held { IconName::Check } else { IconName::Plus })
                        .on_click(cx.listener(move |view, _, _, cx| view.toggle_workbook(id, cx))),
                );
                index += 1;
            }
        }
        if index == 0 {
            list = list.child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(labels::ADD_TO_WORKBOOKS_NONE),
            );
        }
        control = control.child(list);
        Some(control)
    }

    pub(crate) fn set_tree(&mut self, tree: DocsLoad<Vec<VaultKnowledgeTreeEntry>>, cx: &mut Context<Self>) {
        self.tree = tree;
        cx.notify();
    }

    pub(crate) fn set_document(&mut self, document: DocsLoad<VaultKnowledge>, cx: &mut Context<Self>) {
        self.document = Some(document);
        cx.notify();
    }

    pub(crate) fn set_inspection(&mut self, inspection: DocsLoad<DocInspection>, cx: &mut Context<Self>) {
        self.inspection = Some(inspection);
        cx.notify();
    }

    pub(crate) fn set_results(&mut self, results: DocsLoad<Vec<VaultKnowledgeTreeEntry>>, cx: &mut Context<Self>) {
        self.results = Some(results);
        cx.notify();
    }

    pub(crate) fn set_remote(&mut self, remote: bool, cx: &mut Context<Self>) {
        self.remote = remote;
        cx.notify();
    }

    pub(crate) fn enable_promote(&mut self, label: &'static str) {
        self.promote_label = Some(label);
    }

    pub(crate) fn reset(&mut self, cx: &mut Context<Self>) {
        self.tree = DocsLoad::Loading;
        self.selected = None;
        self.document = None;
        self.inspection = None;
        self.results = None;
        cx.notify();
    }

    fn open(&mut self, path: String, cx: &mut Context<Self>) {
        self.selected = Some(path.clone());
        self.document = Some(DocsLoad::Loading);
        self.inspection = Some(DocsLoad::Loading);
        cx.emit(DocsBrowserEvent::OpenPath(path));
        cx.notify();
    }

    fn search(&mut self, cx: &mut Context<Self>) {
        let query = self.search.read(cx).value().to_string();
        self.results = Some(DocsLoad::Loading);
        cx.emit(DocsBrowserEvent::Search { query, mode: self.mode });
        cx.notify();
    }
}

/// The name a tree row shows: the leaf under its folder heading, or the whole path in flat search results.
fn entry_label(path: &str, flat: bool) -> String {
    if flat {
        return path.to_owned();
    }
    path.rsplit('/').next().unwrap_or(path).to_owned()
}

/// Tree indent for an entry: one step per folder above it.
fn indent(path: &str, flat: bool) -> f32 {
    if flat {
        return 12.0;
    }
    path.matches('/').fold(12.0, |left, _| left + 12.0)
}

/// A small muted label naming a group inside a pane.
fn group_label(text: impl Into<gpui::SharedString>, cx: &gpui::App) -> gpui::Div {
    div()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}

fn mode_label(mode: SearchMode) -> &'static str {
    match mode {
        SearchMode::Similarity => labels::SIMILARITY,
        SearchMode::FrontMatter => labels::FRONT_MATTER,
        SearchMode::FullText => labels::FULL_TEXT,
    }
}

impl DocsBrowser {
    /// The Workshop's vault choice: Project or Personal, above the tree.
    fn render_vaults(&self, cx: &mut Context<Self>) -> gpui::Div {
        let mut vaults = div().flex().gap_2().px_3().pt_3();
        for (id, label, choice) in [
            (
                "context-project-vault",
                labels::PROJECT_VAULT,
                ProjectVaultSelection::Project,
            ),
            (
                "context-personal-vault",
                labels::PERSONAL_VAULT,
                ProjectVaultSelection::Personal,
            ),
        ] {
            vaults = vaults.child(
                Button::new(id)
                    .label(label)
                    .outline()
                    .small()
                    .selected(self.vault == choice)
                    .on_click(cx.listener(move |view, _, _, cx| {
                        if view.vault != choice {
                            view.vault = choice;
                            view.tree = DocsLoad::Loading;
                            view.document = None;
                            view.inspection = None;
                            view.selected = None;
                            view.results = None;
                            cx.emit(DocsBrowserEvent::VaultSelected(choice));
                            cx.notify();
                        }
                    })),
            );
        }
        vaults
    }

    /// The caret inside the search field: picks how the search matches, full text by default.
    fn render_mode_menu(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let page = cx.weak_entity();
        let current = self.mode;
        Popover::new("context-search-mode")
            .anchor(Anchor::TopRight)
            .trigger(
                Button::new("context-search-mode-trigger")
                    .ghost()
                    .xsmall()
                    .icon(IconName::ChevronDown)
                    .tooltip(mode_label(current))
                    .accessibility_label(labels::SEARCH_MODE),
            )
            .overlay_closable(true)
            .content(move |_, _, cx| {
                let popover = cx.entity().downgrade();
                let mut menu = div().flex().flex_col().gap(px(2.0)).min_w(px(180.0));
                for (index, mode) in [SearchMode::FullText, SearchMode::Similarity, SearchMode::FrontMatter]
                    .into_iter()
                    .enumerate()
                {
                    let (page, popover) = (page.clone(), popover.clone());
                    menu = menu.child(
                        layout::menu_item(("context-search-mode-item", index), mode_label(mode))
                            .when(mode == current, |item| item.icon(IconName::Check))
                            .on_click(move |_, window, cx| {
                                cx.stop_propagation();
                                let _ = popover.update(cx, |state, cx| state.dismiss(window, cx));
                                let _ = page.update(cx, |view, cx| {
                                    if view.mode != mode {
                                        view.mode = mode;
                                        view.results = None;
                                        cx.emit(DocsBrowserEvent::SearchModeChanged);
                                        if !view.search.read(cx).value().is_empty() {
                                            view.search(cx);
                                        }
                                        cx.notify();
                                    }
                                });
                            }),
                    );
                }
                menu
            })
    }

    fn tree_row(&self, path: String, label: String, left: f32, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let theme = cx.theme();
        let selected = self.selected.as_ref() == Some(&path);
        let hover = theme.secondary.opacity(0.5);
        let id = gpui::ElementId::Name(["context-doc-", &path].concat().into());
        div()
            .id(id)
            .w_full()
            .min_w_0()
            .py(px(3.0))
            .pl(px(left))
            .pr_3()
            .text_sm()
            .truncate()
            .cursor_pointer()
            .when(selected, |row| row.bg(theme.list_active))
            .when(!selected, |row| row.hover(move |style| style.bg(hover)))
            .child(label)
            .on_click(cx.listener(move |view, _, _, cx| view.open(path.clone(), cx)))
    }

    fn render_tree(&self, cx: &mut Context<Self>) -> gpui::Div {
        let mut tree = div().flex().flex_col().pb_3();
        if let DocsLoad::Ready(entries) = &self.tree
            && let Some(router) = entries
                .iter()
                .find(|entry| entry.kind == VaultKnowledgeTreeEntryKind::File && entry.path.ends_with("navigation.md"))
        {
            tree = tree.child(div().pt_2().child(self.tree_row(
                router.backend_id.clone(),
                labels::START_HERE.to_owned(),
                12.0,
                cx,
            )));
        }
        let flat = self.results.is_some();
        let note = |text: &'static str, cx: &Context<Self>| {
            div()
                .px_3()
                .py_2()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(text)
        };
        match self.results.as_ref().unwrap_or(&self.tree) {
            DocsLoad::Loading => tree = tree.child(note(labels::LOADING, cx)),
            DocsLoad::Unavailable => tree = tree.child(note(labels::UNAVAILABLE, cx)),
            DocsLoad::Failed => {
                tree = tree.child(note(
                    if flat {
                        labels::SEARCH_FAILED
                    } else {
                        labels::READ_FAILED
                    },
                    cx,
                ))
            }
            DocsLoad::Ready(entries) => {
                if !entries
                    .iter()
                    .any(|entry| entry.kind == VaultKnowledgeTreeEntryKind::File)
                {
                    tree = tree.child(note(if flat { labels::SEARCH_EMPTY } else { labels::EMPTY }, cx));
                }
                for entry in entries {
                    // A folded folder hides everything beneath it; search results are flat and never fold.
                    if !flat
                        && self
                            .collapsed
                            .iter()
                            .any(|folder| entry.path.starts_with(&[folder.as_str(), "/"].concat()))
                    {
                        continue;
                    }
                    if entry.kind == VaultKnowledgeTreeEntryKind::Directory {
                        let folded = self.collapsed.contains(&entry.path);
                        let folder = entry.path.clone();
                        let id = gpui::ElementId::Name(["context-dir-", &entry.path].concat().into());
                        let hover = cx.theme().secondary.opacity(0.5);
                        tree = tree.child(
                            div()
                                .id(id)
                                .pt_2()
                                .pb_1()
                                .pl(px(indent(&entry.path, flat) - 4.0))
                                .pr_3()
                                .flex()
                                .items_center()
                                .gap_1()
                                .min_w_0()
                                .when(!flat, |row| {
                                    row.cursor_pointer()
                                        .hover(move |style| style.bg(hover))
                                        .on_click(cx.listener(move |view, _, _, cx| {
                                            if !view.collapsed.remove(&folder) {
                                                view.collapsed.insert(folder.clone());
                                            }
                                            cx.notify();
                                        }))
                                        .child(
                                            Icon::new(if folded {
                                                IconName::ChevronRight
                                            } else {
                                                IconName::ChevronDown
                                            })
                                            .xsmall()
                                            .text_color(cx.theme().muted_foreground),
                                        )
                                })
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .child(group_label(entry_label(&entry.path, flat), cx)),
                                ),
                        );
                        continue;
                    }
                    let row = self.tree_row(
                        entry.backend_id.clone(),
                        entry_label(&entry.path, flat),
                        indent(&entry.path, flat),
                        cx,
                    );
                    tree = tree.child(row);
                }
            }
        }
        tree
    }

    /// The open document's own actions, held in the strip above the footer: add to workbooks, ask Sonya to
    /// update it, and promote it.
    fn document_actions(&self, mut footer: library::DetailFooter, cx: &mut Context<Self>) -> library::DetailFooter {
        let Some(DocsLoad::Ready(doc)) = &self.document else {
            return footer;
        };
        if let Some(control) = self.render_workbooks(cx) {
            footer = footer.custom(control);
        }
        let path = doc.path.clone();
        footer = footer.custom(
            Button::new("context-ask-sonya")
                .label(labels::ASK_SONYA)
                .outline()
                .small()
                .on_click(
                    cx.listener(move |_, _, _, cx| cx.emit(DocsBrowserEvent::AskSonya(labels::ask_update(&path)))),
                ),
        );
        if let Some(label) = self.promote_label {
            let path = doc.backend_id.clone();
            let vault = self.vault;
            footer = footer.custom(
                Button::new("context-promote")
                    .label(label)
                    .outline()
                    .small()
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(DocsBrowserEvent::Promote {
                            vault,
                            path: path.clone(),
                        })
                    })),
            );
        }
        footer
    }

    fn render_reader(&self, cx: &mut Context<Self>) -> gpui::Div {
        let reader = div().flex().flex_col().gap_3();
        let muted = |text: &'static str| div().text_color(cx.theme().muted_foreground).child(text);
        match &self.document {
            None => reader.child(muted(labels::SELECT_DOCUMENT)),
            Some(DocsLoad::Loading) => reader.child(muted(labels::LOADING)),
            Some(DocsLoad::Unavailable) => reader.child(muted(labels::UNAVAILABLE)),
            Some(DocsLoad::Failed) => reader.child(muted(labels::READ_FAILED)),
            Some(DocsLoad::Ready(doc)) => reader.child(crate::components::markdown::markdown(
                "context-doc-reader",
                doc.content.clone(),
            )),
        }
    }

    fn render_inspector(&self, cx: &mut Context<Self>) -> gpui::Div {
        let mut inspector = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(group_label(labels::INSPECTOR, cx));
        let muted = cx.theme().muted_foreground;
        match &self.inspection {
            None => {}
            Some(DocsLoad::Loading) => {
                inspector = inspector.child(div().text_sm().text_color(muted).child(labels::LOADING))
            }
            Some(DocsLoad::Unavailable | DocsLoad::Failed) => {
                inspector = inspector.child(
                    div()
                        .text_sm()
                        .text_color(muted)
                        .child(labels::INSPECT_FAILED),
                )
            }
            Some(DocsLoad::Ready(info)) => {
                inspector = inspector
                    .child(div().text_sm().child(match info.classification {
                        DocClassification::Inserted => labels::INSERTED,
                        DocClassification::Pullable => labels::PULLABLE,
                    }))
                    .child(div().pt_2().child(group_label(labels::REFERENCES, cx)));
                for (index, reference) in info.references.iter().enumerate() {
                    let path: SharedString = reference.path.to_string_lossy().into_owned().into();
                    inspector = inspector.child(
                        div()
                            .id(ElementId::NamedInteger("vault-reference".into(), index as u64))
                            .text_xs()
                            .truncate()
                            .child(mono_text(path.clone()))
                            .tooltip(move |window, cx| Tooltip::new(path.clone()).build(window, cx)),
                    );
                }
                if info.references_truncated {
                    inspector = inspector.child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(labels::REFERENCES_TRUNCATED),
                    );
                }
            }
        }
        inspector
    }
}

impl Render for DocsBrowser {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let border = cx.theme().border;
        if self.remote {
            return div()
                .flex_1()
                .p_3()
                .border_1()
                .border_color(border)
                .text_color(cx.theme().muted_foreground)
                .child(labels::REMOTE_UNAVAILABLE);
        }
        // The standard library sidebar: title, the search field with its mode caret, the page's switch, then
        // the tree. Only the Workshop, which reads both vaults, offers the vault choice above the tree.
        let mut rows = div().flex().flex_col();
        if !self.project_scoped {
            rows = rows.child(self.render_vaults(cx));
        }
        let rows = rows.child(self.render_tree(cx));
        let search = Input::new(&self.search).suffix(self.render_mode_menu(cx));
        let sidebar = library::sidebar_with(
            "context-tree",
            self.title,
            div(),
            search,
            self.switch.as_ref(),
            rows,
            cx,
        );
        let reader = self.render_reader(cx);
        let body = div()
            .flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(
                div()
                    .id("context-reader")
                    .flex_1()
                    .min_w_0()
                    .overflow_y_scroll()
                    .p_4()
                    .child(reader),
            )
            .when(self.inspection.is_some(), |body| {
                body.child(
                    div()
                        .id("context-inspector")
                        .w(rems(15.0))
                        .flex_shrink_0()
                        .min_w_0()
                        .overflow_y_scroll()
                        .border_l_1()
                        .border_color(border)
                        .p_3()
                        .child(self.render_inspector(cx)),
                )
            });
        let footer = self.document_actions(library::DetailFooter::disabled(), cx);
        // The tree's rows carry no ⋮, so the open document's header has none either.
        let detail = match &self.document {
            Some(DocsLoad::Ready(doc)) => library::detail_fill(
                library::DetailHeader::new(
                    library::CardIcon::Glyph(gpui_kit::component::IconName::File),
                    doc.title.clone(),
                    doc.path.clone(),
                ),
                body,
                footer,
                cx,
            ),
            _ => library::empty_detail_with(body),
        };
        library::frame(sidebar, detail, cx)
    }
}
