use std::path::PathBuf;

mod docs;
mod search;

use gpui::{
    App, AppContext as _, Context, Div, Entity, EventEmitter, IntoElement, ParentElement as _, Render, SharedString,
    Styled as _, Subscription, Window, div,
};
use gpui_kit::component::ActiveTheme as _;

use crate::application::shell::services::DomainServices;
use crate::components::{DocsBrowser, InputEvent, InputState};
use docs::ProjectFigures;
use hades::project::ProjectVaultSelection;
use kea::SearchMode;

struct VaultSearchResult {
    vault_label: String,
    hits: Option<Vec<String>>,
}

pub(super) struct WorkshopContext {
    domains: Option<DomainServices>,
    figures: Option<Vec<ProjectFigures>>,
    vault_count: Option<usize>,
    generation: u64,
    projects: Vec<(String, String)>,
    browser: Option<Entity<DocsBrowser>>,
    browser_subscription: Option<Subscription>,
    browser_project: Option<String>,
    promotion: Option<(ProjectVaultSelection, String)>,
    promotion_status: Option<bool>,
    browser_vault: ProjectVaultSelection,
    browser_root: Option<PathBuf>,
    vault_root: Option<PathBuf>,
    browser_generation: u64,
    browser_read_generation: u64,
    browser_search_generation: u64,
    search_input: Option<Entity<InputState>>,
    vault_filter: Option<(Entity<InputState>, Subscription)>,
    last_opened: std::collections::BTreeMap<String, i64>,
    search_mode: SearchMode,
    search_results: Option<Vec<VaultSearchResult>>,
    search_generation: u64,
    /// The Workshop's saved card order, which the vault cards follow.
    order: Entity<crate::components::library::OrderState>,
    _order_watch: Subscription,
}

pub(super) enum WorkshopContextEvent {
    AskResearcher(String),
    VaultOpened(String),
}
impl EventEmitter<WorkshopContextEvent> for WorkshopContext {}

impl WorkshopContext {
    pub(super) fn new(
        domains: Option<DomainServices>,
        order: Entity<crate::components::library::OrderState>,
        cx: &mut Context<Self>,
    ) -> Self {
        let order_watch = cx.observe(&order, |_, _, cx| cx.notify());
        Self {
            order,
            _order_watch: order_watch,
            domains,
            figures: None,
            vault_count: None,
            generation: 0,
            projects: Vec::new(),
            browser: None,
            browser_subscription: None,
            browser_project: None,
            promotion: None,
            promotion_status: None,
            browser_vault: ProjectVaultSelection::Personal,
            browser_root: None,
            vault_root: None,
            browser_generation: 0,
            browser_read_generation: 0,
            browser_search_generation: 0,
            search_input: None,
            vault_filter: None,
            last_opened: Default::default(),
            search_mode: SearchMode::FullText,
            search_results: None,
            search_generation: 0,
        }
    }

    pub(super) fn record_opened(&mut self, key: String, at: i64, cx: &mut Context<Self>) {
        let last = self.last_opened.entry(key).or_insert(at);
        *last = (*last).max(at);
        cx.notify();
    }
}

/// Quiet supporting text: notes, empty groups and waits.
pub(super) fn note(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}

/// The bordered body a group's rows sit in, as Team's library frame.
pub(super) fn panel(cx: &App) -> Div {
    div()
        .flex()
        .flex_col()
        .border_1()
        .border_color(cx.theme().border)
}

/// An empty panel's single line.
pub(super) fn empty_row(text: impl Into<SharedString>, cx: &App) -> Div {
    div().px_3().py_2().child(note(text, cx))
}

/// A wrapped row of compact controls; it never stretches its children.
pub(super) fn chips() -> Div {
    div().flex().flex_wrap().items_center().gap_1()
}

impl Render for WorkshopContext {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let browsing = self.browser.is_some();
        if !browsing && self.vault_filter.is_none() {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder(crate::labels::workshop::LIBRARY_SEARCH));
            let subscription = cx.subscribe(&input, |_, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            });
            self.vault_filter = Some((input, subscription));
        }
        div()
            .flex()
            .flex_col()
            .h_full()
            .min_h_0()
            .pb_2()
            .child(self.render_docs(cx))
    }
}
