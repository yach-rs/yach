use std::path::PathBuf;

mod docs;
mod search;

use gpui::{
    AnyElement, App, Context, Div, Entity, EventEmitter, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div,
};
use gpui_kit::component::ActiveTheme as _;

use crate::application::shell::services::DomainServices;
use crate::application::theme::section_heading;
use crate::components::{DocsBrowser, InputState};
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
    search_mode: SearchMode,
    search_results: Option<Vec<VaultSearchResult>>,
    search_generation: u64,
}

pub(super) enum WorkshopContextEvent {
    AskResearcher(String),
}
impl EventEmitter<WorkshopContextEvent> for WorkshopContext {}

impl WorkshopContext {
    pub(super) fn new(domains: Option<DomainServices>) -> Self {
        Self {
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
            search_mode: SearchMode::Similarity,
            search_results: None,
            search_generation: 0,
        }
    }
}

/// A titled group in a Context view: the Workshop's Lora section heading, optional controls on its right.
pub(super) fn group(title: impl Into<SharedString>, trailing: Option<AnyElement>) -> Div {
    div()
        .flex()
        .items_end()
        .justify_between()
        .gap_3()
        .child(section_heading(title))
        .children(trailing)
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

/// One ruled row inside a panel.
pub(super) fn row(cx: &App) -> Div {
    div()
        .flex()
        .items_center()
        .gap_3()
        .px_3()
        .py_2()
        .border_b_1()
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
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let browsing = self.browser.is_some();
        let mut view = div().flex().flex_col().h_full().min_h_0();
        if !browsing {
            view = view.child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .mb_3()
                    .child(self.render_search_toggle(cx)),
            );
            if self.search_input.is_some() {
                view = view.child(self.render_search(cx));
            }
        }
        let body = self.render_docs(cx);
        if browsing {
            return view.child(body.flex().flex_col().flex_1().min_h_0().pb_2());
        }
        view.child(
            div()
                .id("workshop-context-body")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .pb_4()
                .child(body),
        )
    }
}
