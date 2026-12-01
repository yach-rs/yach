use gpui::{
    App, AppContext as _, Context, Div, Entity, EventEmitter, IntoElement, ParentElement as _, Render, SharedString,
    Styled as _, Subscription, Window, div,
};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, button::ButtonVariants as _};
use hades::project::BlameSource;

use crate::application::shell::services::{DomainServices, reader_inputs, vault_search};
use crate::components::caret_tree::{CaretTree, CaretTreeEvent, TreeRow, first_file};
use crate::components::file_reader::{FileReader, ReaderDocument};
use crate::components::vault_search::{VaultMatch, VaultSearch, VaultSearchEvent};
use crate::components::{Button, library};
use crate::labels::files_reading as files_labels;
use crate::labels::workshop as labels;
use crate::settings::store::ReaderScope;
use crate::utils::vault_docs::vault_tree;

enum Load {
    Loading,
    Failed,
    Ready(Vec<TreeRow>),
}

pub(super) struct WorkshopContext {
    domains: Option<DomainServices>,
    tree: Entity<CaretTree>,
    reader: Option<Entity<FileReader>>,
    search: Option<Entity<VaultSearch>>,
    rows: Load,
    selected: Option<String>,
    generation: u64,
    _tree_events: Subscription,
    _reader_watch: Option<Subscription>,
    _search_events: Option<Subscription>,
    _search_watch: Option<Subscription>,
}

pub(super) enum WorkshopContextEvent {
    OpenSettings,
}
impl EventEmitter<WorkshopContextEvent> for WorkshopContext {}

impl WorkshopContext {
    pub(super) fn new(domains: Option<DomainServices>, cx: &mut Context<Self>) -> Self {
        let tree = cx.new(|cx| CaretTree::new(Vec::new(), None, cx));
        let tree_events = cx.subscribe(&tree, |view: &mut Self, _, event: &CaretTreeEvent, cx| {
            if let CaretTreeEvent::Select(path) = event {
                view.open(path.clone(), None, cx);
            }
        });
        let reader = domains
            .clone()
            .map(|domains| cx.new(|cx| FileReader::new(reader_inputs(domains, ReaderScope::WorkshopVault), cx)));
        let reader_watch = reader
            .as_ref()
            .map(|reader| cx.observe(reader, |_, _, cx| cx.notify()));
        let mut view = Self {
            domains,
            tree,
            reader,
            search: None,
            rows: Load::Loading,
            selected: None,
            generation: 0,
            _tree_events: tree_events,
            _reader_watch: reader_watch,
            _search_events: None,
            _search_watch: None,
        };
        view.load(cx);
        view
    }

    pub(in crate::workshop) fn refresh(&mut self, cx: &mut Context<Self>) {
        self.load(cx);
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        let Some(domains) = self.domains.clone() else {
            self.rows = Load::Failed;
            return;
        };
        let requests = domains.requests.clone();
        let task = domains
            .runtime
            .spawn(async move { vault_tree(&requests, None).await });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                if view.generation != generation {
                    return;
                }
                match result {
                    Ok(Ok(entries)) => {
                        let rows: Vec<TreeRow> = entries.into_iter().map(TreeRow::from).collect();
                        let selected = view
                            .selected
                            .as_ref()
                            .filter(|id| rows.iter().any(|row| &row.target == *id))
                            .cloned()
                            .or_else(|| first_file(&rows).map(str::to_owned));
                        view.tree
                            .update(cx, |tree, cx| tree.set_rows(rows.clone(), cx));
                        let empty = first_file(&rows).is_none();
                        view.rows = Load::Ready(rows);
                        if let Some(search) = &view.search {
                            search.update(cx, |search, cx| search.set_disabled(empty, cx));
                        }
                        if let Some(path) = selected {
                            view.open(path, None, cx);
                        } else {
                            view.selected = None;
                        }
                    }
                    _ => view.rows = Load::Failed,
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn open(&mut self, path: String, matching: Option<VaultMatch>, cx: &mut Context<Self>) {
        let blame_path = match &self.rows {
            Load::Ready(rows) => rows
                .iter()
                .find(|row| row.target == path)
                .map(|row| row.path.clone()),
            _ => None,
        };
        let Some(blame_path) = blame_path else { return };
        self.selected = Some(path.clone());
        self.tree
            .update(cx, |tree, cx| tree.set_selected(Some(path.clone()), cx));
        if let Some(reader) = &self.reader {
            reader.update(cx, |reader, cx| {
                reader.open(
                    ReaderDocument::Vault {
                        vault: None,
                        path,
                        blame_source: BlameSource::Personal,
                        blame_path,
                    },
                    matching,
                    cx,
                )
            });
        }
        cx.notify();
    }

    fn prepare_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(domains) = self.domains.clone() else { return };
        if self.search.is_some() {
            return;
        }
        let search = cx.new(|cx| VaultSearch::new(vault_search(domains, None), window, cx));
        let events = cx.subscribe(
            &search,
            |view: &mut Self, _, event: &VaultSearchEvent, cx| match event {
                VaultSearchEvent::Chosen { path, matching } => view.open(path.clone(), Some(matching.clone()), cx),
                VaultSearchEvent::Cleared => {
                    if let Some(path) = view.selected.clone() {
                        view.open(path, None, cx);
                    }
                }
            },
        );
        let watch = cx.observe(&search, |_, _, cx| cx.notify());
        let disabled = !matches!(&self.rows, Load::Ready(rows) if first_file(rows).is_some());
        search.update(cx, |search, cx| search.set_disabled(disabled, cx));
        self.search = Some(search);
        self._search_events = Some(events);
        self._search_watch = Some(watch);
    }
}

pub(super) fn note(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}
pub(super) fn empty_row(text: impl Into<SharedString>, cx: &App) -> Div {
    div().px_3().py_2().child(note(text, cx))
}

impl Render for WorkshopContext {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.prepare_search(window, cx);
        let Some(search) = self.search.clone() else {
            return note(files_labels::VAULT_UNAVAILABLE, cx);
        };
        let input = search.update(cx, |search, cx| search.render_input(cx));
        let active = search.read(cx).is_active();
        let rows = if active {
            search.update(cx, |search, cx| search.render_results(cx))
        } else {
            match &self.rows {
                Load::Loading => library::list_note(files_labels::VAULT_LOADING, cx),
                Load::Failed => div()
                    .child(library::list_note(files_labels::VAULT_FAILED, cx))
                    .child(
                        Button::new("workshop-vault-retry")
                            .ghost()
                            .small()
                            .label(files_labels::RETRY)
                            .on_click(cx.listener(|view, _, _, cx| view.load(cx))),
                    ),
                Load::Ready(rows) if first_file(rows).is_none() => library::list_note(labels::VAULT_EMPTY, cx),
                Load::Ready(_) => div().child(self.tree.clone()),
            }
        };
        let sidebar = library::sidebar_with("workshop-vault", labels::CONTEXT_VAULTS, div(), input, None, rows, cx);
        let detail = if matches!(&self.rows, Load::Failed) {
            library::empty_detail(files_labels::VAULT_FAILED, cx)
        } else if let Some(reader) = &self.reader
            && self.selected.is_some()
        {
            FileReader::detail(reader, cx)
        } else if matches!(&self.rows, Load::Ready(rows) if first_file(rows).is_none()) {
            let (before, after) = labels::VAULT_EMPTY_DETAIL
                .split_once(labels::VAULT_SETTINGS)
                .unwrap_or((labels::VAULT_EMPTY_DETAIL, ""));
            library::empty_detail_with(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .child(note(before.to_owned(), cx))
                    .child(
                        Button::new("workshop-vault-settings")
                            .ghost()
                            .small()
                            .label(labels::VAULT_SETTINGS)
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(WorkshopContextEvent::OpenSettings))),
                    )
                    .child(note(after.to_owned(), cx)),
            )
        } else {
            library::empty_detail(files_labels::VAULT_LOADING, cx)
        };
        library::frame(sidebar, detail, cx)
    }
}
