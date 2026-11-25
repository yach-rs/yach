use std::path::PathBuf;

mod docs;
mod schemas;
mod search;
mod sets;
mod switch;

use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, EventEmitter, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div,
};
use gpui_kit::component::{ActiveTheme as _, Selectable as _, Sizable as _, button::ButtonVariants as _};

use crate::application::shell::services::DomainServices;
use crate::application::theme::section_heading;
use crate::components::{Button, DocsBrowser, InputState};
use crate::labels::workshop as labels;
use docs::ProjectFigures;
use hades::project::ProjectVaultSelection;
use kea::SearchMode;
use switch::Section;

struct VaultSearchResult {
    vault_label: String,
    hits: Option<Vec<String>>,
}

pub(super) struct WorkshopContext {
    section: Section,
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
    sets: Option<Entity<sets::Sets>>,
    schemas: Option<Entity<schemas::Schemas>>,
}

pub(super) enum WorkshopContextEvent {
    AskResearcher(String),
}
impl EventEmitter<WorkshopContextEvent> for WorkshopContext {}

impl WorkshopContext {
    pub(super) fn new(domains: Option<DomainServices>) -> Self {
        Self {
            section: Section::default(),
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
            sets: None,
            schemas: None,
        }
    }

    fn select_section(&mut self, section: Section, cx: &mut Context<Self>) {
        self.section = section;
        if section == Section::Sets
            && let Some(view) = &self.sets
        {
            view.update(cx, |view, cx| view.refresh(cx));
        } else if section == Section::Sets {
            let domains = self.domains.clone();
            let projects = self.projects.clone();
            self.sets = Some(cx.new(|cx| {
                let mut view = sets::Sets::new(domains, projects);
                view.refresh(cx);
                view
            }));
        }
        if section == Section::Schemas && self.schemas.is_none() {
            let domains = self.domains.clone();
            let projects = self.projects.clone();
            self.schemas = Some(cx.new(|cx| {
                let mut view = schemas::Schemas::new(domains, projects);
                view.refresh(cx);
                view
            }));
        }
        cx.notify();
    }

    pub(super) fn open_schemas(&mut self, project: String, cx: &mut Context<Self>) {
        self.select_section(Section::Schemas, cx);
        if let Some(schemas) = &self.schemas {
            schemas.update(cx, |view, cx| view.open_project(project, cx));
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

/// The lifecycle segments Sets and Schemas share with Phases: live, drafts, archived.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ListSegment {
    Live,
    Drafts,
    Archived,
}

/// A lifecycle segment button with its count, filled when chosen, as Phases draws them.
pub(super) fn segment_button(prefix: &'static str, segment: ListSegment, count: usize, chosen: bool) -> Button {
    let (index, label) = match segment {
        ListSegment::Live => (0_usize, labels::CONTEXT_LIVE),
        ListSegment::Drafts => (1, labels::STAGES_DRAFTS),
        ListSegment::Archived => (2, labels::STAGES_ARCHIVED),
    };
    let button = Button::new((prefix, index))
        .label(labels::team_count(label, count))
        .outline();
    if chosen { button.primary() } else { button }
}

/// A rail's rows, or one quiet line when the chosen segment is empty.
pub(super) fn rail_list(rows: Vec<AnyElement>, cx: &App) -> Div {
    let mut list = div().flex().flex_col();
    if rows.is_empty() {
        list = list.child(div().px_3().py_2().child(note(labels::CONTEXT_NONE, cx)));
    }
    list.children(rows)
}

/// A wrapped row of compact controls; it never stretches its children.
pub(super) fn chips() -> Div {
    div().flex().flex_wrap().items_center().gap_1()
}

impl Render for WorkshopContext {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut switch = div().flex().items_center().gap_2();
        for section in Section::ALL {
            switch = switch.child(
                Button::new(section.id())
                    .label(section.label())
                    .outline()
                    .small()
                    .selected(self.section == section)
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.select_section(section, cx);
                    })),
            );
        }
        let browsing = self.section == Section::Docs && self.browser.is_some();
        let mut bar = div()
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .mb_3()
            .child(switch);
        if !browsing {
            bar = bar.child(self.render_search_toggle(cx));
        }
        let mut view = div().flex().flex_col().h_full().min_h_0().child(bar);
        if !browsing && self.search_input.is_some() {
            view = view.child(self.render_search(cx));
        }
        let body = match self.section {
            Section::Docs => self.render_docs(cx),
            Section::Sets => div().children(self.sets.clone()),
            Section::Schemas => div().children(self.schemas.clone()),
        };
        if browsing || matches!(self.section, Section::Sets | Section::Schemas) {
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
