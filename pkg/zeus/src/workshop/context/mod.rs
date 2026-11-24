use std::path::PathBuf;

mod docs;
mod gaps;
mod overview;
mod research;
mod schemas;
mod search;
mod sets;
mod switch;

use gpui::{
    AppContext as _, Context, Entity, EventEmitter, IntoElement, ParentElement as _, Render, Styled as _, Subscription,
    Window, div,
};
use gpui_kit::component::{Selectable as _, Sizable as _};

use crate::application::shell::services::DomainServices;
use crate::components::{Button, DocsBrowser, InputState};
use hades::project::ProjectVaultSelection;
use kea::SearchMode;
use overview::ProjectFigures;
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
    research: Option<Entity<research::Research>>,
    gaps: Option<Entity<gaps::Gaps>>,
    section_subscription: Option<Subscription>,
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
            research: None,
            gaps: None,
            section_subscription: None,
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
        if section == Section::Research
            && let Some(view) = &self.research
        {
            view.update(cx, |view, cx| view.refresh(cx));
        } else if section == Section::Research {
            let domains = self.domains.clone();
            let view = cx.new(|cx| {
                let mut view = research::Research::new(domains);
                view.refresh(cx);
                view
            });
            self.research = Some(view);
        }
        if section == Section::Gaps && self.gaps.is_none() {
            let domains = self.domains.clone();
            let projects = self.projects.clone();
            let view = cx.new(|cx| {
                let mut view = gaps::Gaps::new(domains, projects);
                view.refresh(cx);
                view
            });
            self.gaps = Some(view);
        }
        self.section_subscription = match section {
            Section::Research => self.research.as_ref().map(|view| {
                cx.subscribe(view, |_, _, event: &research::Ask, cx| {
                    cx.emit(WorkshopContextEvent::AskResearcher(event.0.clone()))
                })
            }),
            Section::Gaps => self.gaps.as_ref().map(|view| {
                cx.subscribe(view, |_, _, event: &gaps::Ask, cx| {
                    cx.emit(WorkshopContextEvent::AskResearcher(event.0.clone()))
                })
            }),
            _ => None,
        };
        cx.notify();
    }

    pub(super) fn open_schemas(&mut self, project: String, cx: &mut Context<Self>) {
        self.select_section(Section::Schemas, cx);
        if let Some(schemas) = &self.schemas {
            schemas.update(cx, |view, cx| view.open_project(project, cx));
        }
    }
}

impl Render for WorkshopContext {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut switch = div().flex().gap_2();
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
        let mut view = div().flex().flex_col().child(
            div()
                .flex()
                .justify_between()
                .gap_3()
                .child(switch)
                .child(self.render_search(cx)),
        );
        view = view.child(self.render_search_results());
        view = view.child(match self.section {
            Section::Overview => self.render_overview(cx),
            Section::Docs => self.render_docs(cx),
            Section::Sets => div().children(self.sets.clone()),
            Section::Schemas => div().children(self.schemas.clone()),
            Section::Research => div().children(self.research.clone()),
            Section::Gaps => div().children(self.gaps.clone()),
        });
        view
    }
}
