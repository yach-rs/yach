use gpui::{
    Context, Entity, EventEmitter, InteractiveElement as _, IntoElement, ParentElement as _, Render, Styled as _,
    Window, div, prelude::*, px, rems,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Selectable as _, Sizable as _, button::ButtonVariants as _, text::TextView,
};
use hades::project::{
    DocClassification, DocInspection, ProjectVaultSelection, Workbook, WorkbookFileRole, WorkbookLocation,
};
use kea::{SearchMode, VaultKnowledge, VaultKnowledgeTreeEntry, VaultKnowledgeTreeEntryKind};
use uuid::Uuid;

use super::{Button, Input, InputState};
use crate::application::theme::{mono_text, section_heading};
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
}

impl EventEmitter<DocsBrowserEvent> for DocsBrowser {}

impl DocsBrowser {
    pub(crate) fn new(vault: ProjectVaultSelection, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            vault,
            tree: DocsLoad::Loading,
            document: None,
            inspection: None,
            selected: None,
            search: cx.new(|cx| InputState::new(window, cx).placeholder(labels::SEARCH_HINT)),
            mode: SearchMode::Similarity,
            results: None,
            remote: false,
            promote_label: None,
            workbooks: None,
            workbooks_open: false,
        }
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

impl DocsBrowser {
    fn render_search(&self, cx: &mut Context<Self>) -> gpui::Div {
        let mut vaults = div().flex().gap_2();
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
        let mut modes = div().flex().flex_wrap().gap_1();
        for (id, label, mode) in [
            ("context-similarity", labels::SIMILARITY, SearchMode::Similarity),
            ("context-front-matter", labels::FRONT_MATTER, SearchMode::FrontMatter),
            ("context-full-text", labels::FULL_TEXT, SearchMode::FullText),
        ] {
            modes = modes.child(
                Button::new(id)
                    .label(label)
                    .ghost()
                    .xsmall()
                    .selected(self.mode == mode)
                    .on_click(cx.listener(move |view, _, _, cx| {
                        if view.mode != mode {
                            view.mode = mode;
                            view.results = None;
                            cx.emit(DocsBrowserEvent::SearchModeChanged);
                            cx.notify();
                        }
                    })),
            );
        }
        let scope = if self.vault == ProjectVaultSelection::Project {
            labels::SEARCH_PROJECT
        } else {
            labels::SEARCH_PERSONAL
        };
        let description = match self.mode {
            SearchMode::Similarity => labels::SIMILARITY_DESCRIPTION,
            SearchMode::FrontMatter => labels::FRONT_MATTER_DESCRIPTION,
            SearchMode::FullText => labels::FULL_TEXT_DESCRIPTION,
        };
        let hint = if self.mode == SearchMode::FrontMatter {
            [description, " · ", labels::FRONT_MATTER_HINT].concat()
        } else {
            description.to_owned()
        };
        div()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(vaults)
            .child(group_label(scope, cx))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().min_w_0().child(Input::new(&self.search)))
                    .child(
                        Button::new("context-search")
                            .label(labels::SEARCH)
                            .outline()
                            .small()
                            .on_click(cx.listener(|view, _, _, cx| view.search(cx))),
                    ),
            )
            .child(modes)
            .child(group_label(hint, cx))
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
                    if entry.kind == VaultKnowledgeTreeEntryKind::Directory {
                        tree = tree.child(
                            div()
                                .pt_2()
                                .pb_1()
                                .pl(px(indent(&entry.path, flat)))
                                .pr_3()
                                .truncate()
                                .child(group_label(entry_label(&entry.path, flat), cx)),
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

    fn render_reader(&self, cx: &mut Context<Self>) -> gpui::Div {
        let reader = div().flex().flex_col().gap_3();
        let muted = |text: &'static str| div().text_color(cx.theme().muted_foreground).child(text);
        match &self.document {
            None => reader.child(muted(labels::SELECT_DOCUMENT)),
            Some(DocsLoad::Loading) => reader.child(muted(labels::LOADING)),
            Some(DocsLoad::Unavailable) => reader.child(muted(labels::UNAVAILABLE)),
            Some(DocsLoad::Failed) => reader.child(muted(labels::READ_FAILED)),
            Some(DocsLoad::Ready(doc)) => {
                let path = doc.path.clone();
                let ask = Button::new("context-ask-sonya")
                    .label(labels::ASK_SONYA)
                    .outline()
                    .small()
                    .on_click(
                        cx.listener(move |_, _, _, cx| cx.emit(DocsBrowserEvent::AskSonya(labels::ask_update(&path)))),
                    );
                let mut actions = div().flex().gap_2().child(ask);
                if let Some(label) = self.promote_label {
                    let path = doc.backend_id.clone();
                    let vault = self.vault;
                    actions = actions.child(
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
                reader
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .justify_between()
                            .gap_3()
                            .child(div().min_w_0().child(section_heading(doc.title.clone())))
                            .child(actions.flex_none()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(doc.path.clone()),
                    )
                    .child(TextView::markdown("context-doc-reader", doc.content.clone()))
            }
        }
    }

    fn render_inspector(&self, cx: &mut Context<Self>) -> gpui::Div {
        let mut inspector = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(group_label(labels::INSPECTOR, cx));
        let muted = cx.theme().muted_foreground;
        if let Some(control) = self.render_workbooks(cx) {
            inspector = inspector.child(control);
        }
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
                for reference in &info.references {
                    inspector = inspector.child(
                        div()
                            .text_xs()
                            .truncate()
                            .child(mono_text(reference.path.to_string_lossy().into_owned())),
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
        let search = self.render_search(cx);
        let tree = self.render_tree(cx);
        let reader = self.render_reader(cx);
        let inspector = self.render_inspector(cx);
        div()
            .flex()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .border_1()
            .border_color(border)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .w(rems(19.0))
                    .flex_shrink_0()
                    .min_h_0()
                    .border_r_1()
                    .border_color(border)
                    .child(search)
                    .child(
                        div()
                            .id("context-tree")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .child(tree),
                    ),
            )
            .child(
                div()
                    .id("context-reader")
                    .flex_1()
                    .min_w_0()
                    .overflow_y_scroll()
                    .p_4()
                    .child(reader),
            )
            .child(
                div()
                    .id("context-inspector")
                    .w(rems(15.0))
                    .flex_shrink_0()
                    .min_w_0()
                    .overflow_y_scroll()
                    .border_l_1()
                    .border_color(border)
                    .p_3()
                    .child(inspector),
            )
    }
}
