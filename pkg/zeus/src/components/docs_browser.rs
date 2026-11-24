use gpui::{
    Context, Entity, EventEmitter, InteractiveElement as _, IntoElement, ParentElement as _, Render, Styled as _,
    Window, div, prelude::*, px,
};
use gpui_kit::component::{
    ActiveTheme as _, Selectable as _, Sizable as _, button::ButtonVariants as _, text::TextView,
};
use hades::project::{DocClassification, DocInspection, ProjectVaultSelection};
use kea::{SearchMode, VaultKnowledge, VaultKnowledgeTreeEntry, VaultKnowledgeTreeEntryKind};

use super::{Button, Input, InputState};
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
    Search { query: String, mode: SearchMode },
    SearchModeChanged,
    AskSonya(String),
    Promote { vault: ProjectVaultSelection, path: String },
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
        }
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

impl Render for DocsBrowser {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.remote {
            return div().child(labels::REMOTE_UNAVAILABLE);
        }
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
        let mut modes = div().flex().gap_2();
        for (id, label, mode) in [
            ("context-similarity", labels::SIMILARITY, SearchMode::Similarity),
            ("context-front-matter", labels::FRONT_MATTER, SearchMode::FrontMatter),
            ("context-full-text", labels::FULL_TEXT, SearchMode::FullText),
        ] {
            modes = modes.child(
                Button::new(id)
                    .label(label)
                    .outline()
                    .small()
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
        let search = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(scope)
            .child(modes)
            .child(description)
            .children((self.mode == SearchMode::FrontMatter).then_some(labels::FRONT_MATTER_HINT))
            .child(
                div().flex().gap_2().child(Input::new(&self.search)).child(
                    Button::new("context-search")
                        .label(labels::SEARCH)
                        .outline()
                        .small()
                        .on_click(cx.listener(|view, _, _, cx| view.search(cx))),
                ),
            );
        let list = self.results.as_ref().unwrap_or(&self.tree);
        let mut tree = div().flex().flex_col().gap_1().child(vaults).child(search);
        if let DocsLoad::Ready(entries) = &self.tree
            && let Some(router) = entries
                .iter()
                .find(|entry| entry.kind == VaultKnowledgeTreeEntryKind::File && entry.path.ends_with("navigation.md"))
        {
            let path = router.backend_id.clone();
            tree = tree.child(
                Button::new("context-navigation")
                    .label(labels::START_HERE)
                    .ghost()
                    .small()
                    .on_click(cx.listener(move |view, _, _, cx| view.open(path.clone(), cx))),
            );
        }
        match list {
            DocsLoad::Loading => tree = tree.child(labels::LOADING),
            DocsLoad::Unavailable => tree = tree.child(labels::UNAVAILABLE),
            DocsLoad::Failed => {
                tree = tree.child(if self.results.is_some() {
                    labels::SEARCH_FAILED
                } else {
                    labels::READ_FAILED
                })
            }
            DocsLoad::Ready(entries) => {
                if !entries
                    .iter()
                    .any(|entry| entry.kind == VaultKnowledgeTreeEntryKind::File)
                {
                    tree = tree.child(if self.results.is_some() {
                        labels::SEARCH_EMPTY
                    } else {
                        labels::EMPTY
                    });
                }
                for entry in entries {
                    if entry.kind == VaultKnowledgeTreeEntryKind::Directory {
                        tree = tree.child(entry.path.clone());
                        continue;
                    }
                    let path = entry.backend_id.clone();
                    let id = gpui::ElementId::Name(["context-doc-", &path].concat().into());
                    tree = tree.child(
                        Button::new(id)
                            .label(entry.path.clone())
                            .ghost()
                            .small()
                            .selected(self.selected.as_ref() == Some(&path))
                            .on_click(cx.listener(move |view, _, _, cx| view.open(path.clone(), cx))),
                    );
                }
            }
        }
        let mut reader = div().flex().flex_col().gap_3();
        match &self.document {
            None => reader = reader.child(labels::SELECT_DOCUMENT),
            Some(DocsLoad::Loading) => reader = reader.child(labels::LOADING),
            Some(DocsLoad::Unavailable) => reader = reader.child(labels::UNAVAILABLE),
            Some(DocsLoad::Failed) => reader = reader.child(labels::READ_FAILED),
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
                reader = reader
                    .child(doc.title.clone())
                    .child(actions)
                    .child(TextView::markdown("context-doc-reader", doc.content.clone()));
            }
        }
        let mut inspector = div().flex().flex_col().gap_2().child(labels::INSPECTOR);
        match &self.inspection {
            None => {}
            Some(DocsLoad::Loading) => inspector = inspector.child(labels::LOADING),
            Some(DocsLoad::Unavailable | DocsLoad::Failed) => inspector = inspector.child(labels::INSPECT_FAILED),
            Some(DocsLoad::Ready(info)) => {
                inspector = inspector
                    .child(match info.classification {
                        DocClassification::Inserted => labels::INSERTED,
                        DocClassification::Pullable => labels::PULLABLE,
                    })
                    .child(labels::REFERENCES);
                for reference in &info.references {
                    inspector = inspector.child(reference.path.to_string_lossy().into_owned());
                }
                if info.references_truncated {
                    inspector = inspector.child(labels::REFERENCES_TRUNCATED);
                }
                inspector = inspector.child(labels::GAPS);
            }
        }
        let border = cx.theme().border;
        div()
            .flex()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .child(
                div()
                    .id("context-tree")
                    .w(px(240.0))
                    .min_w_0()
                    .overflow_y_scroll()
                    .border_r_1()
                    .border_color(border)
                    .child(tree),
            )
            .child(
                div()
                    .id("context-reader")
                    .flex_1()
                    .min_w_0()
                    .overflow_y_scroll()
                    .p_3()
                    .child(reader),
            )
            .child(
                div()
                    .id("context-inspector")
                    .w(px(220.0))
                    .min_w_0()
                    .overflow_y_scroll()
                    .border_l_1()
                    .border_color(border)
                    .p_3()
                    .child(inspector),
            )
    }
}
