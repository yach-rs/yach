mod builds_room;
mod context;
mod data;
mod machine_identity;
mod machine_management;
mod machine_name;
mod manage;
mod permissions;
mod refined_terrain;
mod review_schemas;
mod rooms;
mod stages_room;
mod tasks_lists;
mod tasks_room;
mod workbooks_room;

pub(crate) use refined_terrain::RefinedTerrain;
pub(crate) use rooms::TeamSegment;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AppContext as _, Context, Entity, EventEmitter, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Selectable as _, Sizable as _, button::ButtonVariants as _,
};

use crate::application::shell::services::DomainServices;
use crate::chat::EmbeddedChatInputs;
use crate::components::layout;
use crate::components::library::{self, DetailFooter};
use crate::components::project_picker::{ProjectChoice, ProjectPicker, ProjectToggled};
use crate::components::project_store::ProjectStore;
use hades::project::ProjectMachineKind;
use hades::user::WorkshopRoom;
use hermes::UserUnit;
use {
    crate::components::Button, crate::components::Destination, crate::components::nav_button,
    crate::labels::workshop as labels,
};
use {
    crate::components::frame::TabIcon, crate::components::frame::cycled, crate::components::frame::icon_segment,
    crate::components::frame::nav_group, crate::components::frame::tab_group, crate::components::frame::tab_segment,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum WorkshopDestination {
    /// A room's own tab: Stages and Tasks share the Phases tab.
    Researcher(WorkshopRoom),
    Tasks(TaskSegment),
    ReviewSchemas,
    Permissions,
    /// Context → Global workbooks or Ticket workbooks.
    Workbooks(WorkbookSegment),
    Team(TeamSegment),
    App,
    VaultSettings,
    MachineSettings,
    Providers,
}

impl WorkshopDestination {
    pub(crate) const DEFAULT: Self = Self::Team(TeamSegment::Teams);
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Lens {
    App,
    Work,
    Context,
    Machines,
}

const LENSES: [(Lens, &str, &str, TabIcon); 4] = [
    (Lens::App, "workshop-app", labels::APP, TabIcon::Manage),
    (Lens::Work, "workshop-work", labels::WORK, TabIcon::Changes),
    (
        Lens::Context,
        "workshop-context-lens",
        labels::CONTEXT,
        TabIcon::Context,
    ),
    (
        Lens::Machines,
        "workshop-machines-lens",
        labels::MACHINES,
        TabIcon::Machines,
    ),
];

impl WorkshopDestination {
    fn lens(self) -> Lens {
        match self {
            Self::App | Self::Team(_) | Self::Permissions | Self::Providers => Lens::App,
            Self::VaultSettings | Self::Workbooks(_) | Self::Researcher(WorkshopRoom::Context) => Lens::Context,
            Self::Researcher(WorkshopRoom::Terrain) | Self::MachineSettings => Lens::Machines,
            _ => Lens::Work,
        }
    }
}

impl Lens {
    fn agent(self) -> &'static str {
        match self {
            Self::App => labels::SONYA,
            Self::Work => labels::VERA,
            Self::Context => labels::CLARA,
            Self::Machines => labels::MIRA,
        }
    }

    fn researcher(self) -> WorkshopRoom {
        match self {
            Self::Context => WorkshopRoom::Context,
            Self::Machines => WorkshopRoom::Terrain,
            Self::App | Self::Work => WorkshopRoom::Stages,
        }
    }
}

/// Global workbooks and the schemas ticket workbooks follow.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum WorkbookSegment {
    #[default]
    Global,
    Ticket,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum TaskSegment {
    #[default]
    Lists,
    Schemas,
}

#[derive(Clone)]
pub(crate) enum WorkshopPageEvent {
    OpenDashboard,
    OpenWorkshop { destination: WorkshopDestination },
    SendSonyaMessage { text: String },
    SendResearcherMessage { room: WorkshopRoom, text: String },
    OpenIdentityKeys,
    OpenReceivedStories(hades::ticket::ProjectId),
    Chat(crate::chat::ChatPageEvent),
}

/// Content views in their keyboard order within each lens.
const TABS: [(&str, &str, TabIcon, WorkshopDestination); 15] = [
    (
        "workshop-phases",
        labels::PHASES,
        TabIcon::Changes,
        WorkshopDestination::Researcher(WorkshopRoom::Stages),
    ),
    (
        "workshop-teams",
        labels::TEAM_TEAMS,
        TabIcon::Manage,
        WorkshopDestination::Team(TeamSegment::Teams),
    ),
    (
        "workshop-agents",
        labels::TEAM_AGENTS,
        TabIcon::Manage,
        WorkshopDestination::Team(TeamSegment::Agents),
    ),
    (
        "workshop-skills",
        labels::TEAM_SKILLS,
        TabIcon::Manage,
        WorkshopDestination::Team(TeamSegment::Skills),
    ),
    (
        "workshop-task-lists",
        labels::TASKS,
        TabIcon::Changes,
        WorkshopDestination::Tasks(TaskSegment::Lists),
    ),
    (
        "workshop-review-schemas",
        labels::REVIEW_SCHEMAS,
        TabIcon::Changes,
        WorkshopDestination::ReviewSchemas,
    ),
    (
        "workshop-global-workbooks",
        labels::WORKBOOKS_SIDEBAR,
        TabIcon::Context,
        WorkshopDestination::Workbooks(WorkbookSegment::Global),
    ),
    (
        "workshop-responses",
        labels::TEAM_RESPONSES,
        TabIcon::Manage,
        WorkshopDestination::Team(TeamSegment::Responses),
    ),
    (
        "workshop-context",
        labels::CONTEXT_VAULTS,
        TabIcon::Context,
        WorkshopDestination::Researcher(WorkshopRoom::Context),
    ),
    (
        "workshop-permissions",
        labels::PERMISSIONS,
        TabIcon::Manage,
        WorkshopDestination::Permissions,
    ),
    (
        "workshop-providers",
        crate::labels::discuss_settings::PROVIDERS_TAB,
        TabIcon::Manage,
        WorkshopDestination::Providers,
    ),
    (
        "workshop-vault-settings",
        labels::VAULT_SETTINGS,
        TabIcon::Context,
        WorkshopDestination::VaultSettings,
    ),
    (
        "workshop-builds",
        crate::labels::builds::BUILDS,
        TabIcon::Changes,
        WorkshopDestination::Researcher(WorkshopRoom::Build),
    ),
    (
        "workshop-machines",
        labels::MACHINES,
        TabIcon::Machines,
        WorkshopDestination::Researcher(WorkshopRoom::Terrain),
    ),
    (
        "workshop-machine-settings",
        crate::labels::settings::TITLE,
        TabIcon::Machines,
        WorkshopDestination::MachineSettings,
    ),
];

pub(crate) struct WorkshopPage {
    selection: WorkshopDestination,
    visible: bool,
    unlocked_rooms: [bool; 4],
    data: data::WorkshopState,
    room_selected_item: Option<String>,
    terrain_projects: Vec<(String, String)>,
    terrain: Option<Entity<RefinedTerrain>>,
    machine_identity: Option<(Entity<machine_identity::MachineIdentity>, Subscription)>,
    machine_management: Option<(Entity<machine_management::MachinesView>, Subscription)>,
    active: bool,
    refined_project: Option<String>,
    context: Entity<context::WorkshopContext>,
    _context_events: Subscription,
    _project_watch: Option<Subscription>,
    _responses_watch: Option<Subscription>,
    _review_schema_watch: Option<Subscription>,
    _acp_registry: gpui::Task<()>,
    researcher_error: Option<String>,
    manage: manage::Manage,
    researcher_open: bool,
    sonya_open: bool,
    content_lens_scroll: gpui::ScrollHandle,
    researcher_full: bool,
    on_lens: bool,
    app_provider: Option<String>,
    vault_settings: Option<gpui::AnyView>,
    machine_settings: Option<gpui::AnyView>,
    providers: Option<gpui::AnyView>,
    machine_name: Option<gpui::AnyView>,
    stages: stages_room::StagesRoom,
    builds: builds_room::BuildsRoom,
    tasks: tasks_room::TasksRoom,
    review_schemas: Option<Entity<review_schemas::ReviewSchemas>>,
    permissions: Option<Entity<permissions::Permissions>>,
    workbooks: Entity<workbooks_room::WorkbooksRoom>,
    team: rooms::TeamState,
    library_searches: [Option<(Entity<InputState>, Subscription)>; TABS.len()],
    order: Entity<library::OrderState>,
    _order_watch: Subscription,
    /// The one Projects flyup, shared by whichever assignable library item is open.
    project_picker: Option<(Entity<ProjectPicker>, Subscription)>,
}

impl EventEmitter<WorkshopPageEvent> for WorkshopPage {}

impl WorkshopPage {
    pub(crate) fn new(
        selection: WorkshopDestination,
        visible: bool,
        unlocked_rooms: [bool; 4],
        domains: Option<DomainServices>,
        chat_inputs: Option<EmbeddedChatInputs>,
        cx: &mut Context<Self>,
    ) -> Self {
        let project_watch = ProjectStore::global(cx).map(|store| {
            cx.observe(&store, |page: &mut Self, _, cx| {
                page.refresh_refined_projects(cx);
                page.refresh_floor(cx);
            })
        });
        let order = library::OrderState::persisted(domains.as_ref(), cx);
        let context = cx.new(|cx| context::WorkshopContext::new(domains.clone(), order.clone(), cx));
        let order_watch = cx.observe(&order, |_, _, cx| cx.notify());
        if let Some(domains) = &domains {
            Self::load_library_settings(domains, cx);
        }
        let context_events = cx.subscribe(&context, |page, _, event, cx| match event {
            context::WorkshopContextEvent::AskResearcher(text) => cx.emit(WorkshopPageEvent::SendResearcherMessage {
                room: WorkshopRoom::Context,
                text: text.clone(),
            }),
            context::WorkshopContextEvent::VaultOpened(key) => page.record_library_opened(key.clone(), cx),
        });
        let workshop = cx.weak_entity();
        let mut page = Self {
            selection: permitted_selection(selection, visible, unlocked_rooms),
            visible,
            unlocked_rooms,
            terrain: domains
                .clone()
                .map(|domains| cx.new(|cx| RefinedTerrain::new(String::new(), domains, cx))),
            machine_identity: None,
            machine_management: None,
            active: false,
            data: data::WorkshopState::new(domains.clone(), cx),
            room_selected_item: None,
            terrain_projects: Vec::new(),
            refined_project: None,
            context,
            _context_events: context_events,
            _project_watch: project_watch,
            _acp_registry: crate::utils::bus_watch::follow_acp_registry(cx, |_, _| {}),
            _responses_watch: ProjectStore::watch_user(UserUnit::SavedResponses, cx, |page: &mut Self, cx| {
                page.refresh_team_responses(cx)
            }),
            _review_schema_watch: ProjectStore::watch_global(
                hermes::GlobalUnit::ReviewSchemas,
                cx,
                |page: &mut Self, cx| {
                    page.refresh_floor(cx);
                },
            ),
            manage: manage::Manage::new(domains.clone(), chat_inputs, cx),
            researcher_open: true,
            sonya_open: true,
            content_lens_scroll: gpui::ScrollHandle::default(),
            researcher_full: false,
            on_lens: false,
            app_provider: None,
            vault_settings: None,
            machine_settings: None,
            providers: None,
            machine_name: None,
            researcher_error: None,
            stages: stages_room::StagesRoom::default(),
            builds: builds_room::BuildsRoom::default(),
            tasks: Default::default(),
            review_schemas: None,
            permissions: None,
            workbooks: cx.new(|cx| {
                let mut room = workbooks_room::WorkbooksRoom::new(domains.clone(), order.clone(), workshop, cx);
                room.refresh(cx);
                room
            }),
            team: rooms::TeamState::default(),
            library_searches: Default::default(),
            order,
            _order_watch: order_watch,
            project_picker: None,
        };
        page.refresh_floor(cx);
        page.refresh_refined_projects(cx);
        if visible && matches!(page.selection, WorkshopDestination::App | WorkshopDestination::Team(_)) {
            page.refresh_team(cx);
        }
        page
    }

    fn refresh_refined_projects(&mut self, cx: &mut Context<Self>) {
        let Some(Ok(projects)) = ProjectStore::global(cx).and_then(|store| store.read(cx).projects().cloned()) else {
            return;
        };
        let vaults = projects
            .iter()
            .filter(|project| project.machine_kind == ProjectMachineKind::UserRepository)
            .map(|project| (project.id.clone(), project.name.clone()))
            .collect();
        self.terrain_projects = Vec::clone(&vaults);
        let projects = vaults;
        self.context
            .update(cx, |view, cx| view.refresh(projects, cx));
        cx.notify();
    }

    pub(crate) fn set_state(
        &mut self,
        selection: WorkshopDestination,
        visible: bool,
        unlocked_rooms: [bool; 4],
        cx: &mut Context<Self>,
    ) {
        let previous = self.selection;
        self.selection = permitted_selection(selection, visible, unlocked_rooms);
        if self.selection == WorkshopDestination::App && previous != self.selection {
            self.sonya_open = true;
            self.researcher_full = false;
        }
        if visible
            && matches!(self.selection, WorkshopDestination::App | WorkshopDestination::Team(_))
            && (!self.active
                || !self.visible
                || !matches!(previous, WorkshopDestination::App | WorkshopDestination::Team(_)))
        {
            self.refresh_team(cx);
        }
        self.room_selected_item = None;
        self.data.patch_confirmation = None;
        self.visible = visible;
        self.unlocked_rooms = unlocked_rooms;
        if let WorkshopDestination::Workbooks(segment) = self.selection {
            self.workbooks.update(cx, |view, cx| view.show(segment, cx));
        }
        cx.notify();
    }

    pub(crate) fn destination(&self) -> WorkshopDestination {
        self.selection
    }

    pub(crate) fn set_app_provider(&mut self, provider: Option<String>) {
        self.app_provider = provider;
    }

    pub(crate) fn update_access(&mut self, visible: bool, unlocked_rooms: [bool; 4], cx: &mut Context<Self>) {
        self.visible = visible;
        self.unlocked_rooms = unlocked_rooms;
        let selection = permitted_selection(self.selection, visible, unlocked_rooms);
        if selection != self.selection {
            self.selection = selection;
            self.room_selected_item = None;
            self.data.patch_confirmation = None;
        }
        cx.notify();
    }

    pub(crate) fn select_refined_project(&mut self, project_id: String, cx: &mut Context<Self>) {
        self.refined_project = Some(project_id);
        cx.notify();
    }

    pub(crate) fn hide(&mut self, cx: &mut Context<Self>) {
        self.active = false;
        self.data.dirty = false;
        if let Some(terrain) = &self.terrain {
            terrain.update(cx, |view, cx| view.set_visible(false, cx));
        }
    }

    fn is_refined_project_selected(&self, index: usize, id: &str) -> bool {
        self.refined_project
            .as_deref()
            .map_or(index == 0, |current| current == id)
    }

    pub(crate) fn set_researcher_error(&mut self, error: Option<String>, cx: &mut Context<Self>) {
        self.researcher_error = error;
        cx.notify();
    }

    /// The Workshop's tabs in order, each as the destination it opens; `None` when its room is locked.
    fn tab_destinations(&self) -> [Option<WorkshopDestination>; TABS.len()] {
        TABS.map(|(_, _, _, target)| match target {
            WorkshopDestination::Researcher(WorkshopRoom::Build | WorkshopRoom::Terrain) => Some(target),
            WorkshopDestination::Researcher(room) => self.unlocked_rooms[room_index(room)].then_some(target),
            _ => Some(target),
        })
    }

    /// Which tab a destination belongs to.
    fn tab_of(selection: WorkshopDestination) -> usize {
        let selection = match selection {
            WorkshopDestination::App => WorkshopDestination::Team(TeamSegment::Teams),
            other => Self::tab_destination(other),
        };
        TABS.iter()
            .position(|(_, _, _, target)| *target == selection)
            .unwrap_or_default()
    }

    fn tab_destination(selection: WorkshopDestination) -> WorkshopDestination {
        match selection {
            WorkshopDestination::Tasks(_) => WorkshopDestination::Tasks(TaskSegment::Lists),
            WorkshopDestination::Workbooks(_) => WorkshopDestination::Workbooks(WorkbookSegment::Global),
            other => other,
        }
    }

    /// Visits each top lens, then its available content views, before moving to the next lens.
    pub(crate) fn cycle_room(&mut self, step: isize, cx: &mut Context<Self>) {
        if !self.visible {
            return;
        }
        let open = LENSES
            .into_iter()
            .flat_map(|(lens, ..)| {
                let mut views = self.lens_destinations(lens);
                views
                    .next()
                    .into_iter()
                    .flat_map(move |first| {
                        [(first, true)]
                            .into_iter()
                            .chain((lens != Lens::App).then_some((first, false)))
                    })
                    .chain(views.map(|view| (view, false)))
            })
            .collect::<Vec<_>>();
        let current = (
            Self::tab_destination(self.selection),
            self.on_lens || self.selection == WorkshopDestination::App,
        );
        if let Some((next, on_lens)) = cycled(&open, Some(&current), step) {
            self.select(next, cx);
            self.on_lens = on_lens;
            if let Some(index) = TABS
                .iter()
                .filter(|(_, _, _, target)| target.lens() == next.lens())
                .position(|(_, _, _, target)| *target == next)
            {
                self.content_lens_scroll.scroll_to_item(index);
            }
        }
    }

    fn lens_destinations(&self, lens: Lens) -> impl Iterator<Item = WorkshopDestination> + use<> {
        (lens == Lens::App)
            .then_some(WorkshopDestination::App)
            .into_iter()
            .chain(
                self.tab_destinations()
                    .into_iter()
                    .flatten()
                    .filter(move |target| target.lens() == lens),
            )
    }

    pub(crate) fn select(&mut self, selection: WorkshopDestination, cx: &mut Context<Self>) {
        if permitted_selection(selection, self.visible, self.unlocked_rooms) != selection {
            return;
        }
        let previous = self.selection;
        self.selection = selection;
        self.on_lens = false;
        if selection == WorkshopDestination::App {
            self.sonya_open = true;
        }
        if previous.lens() != selection.lens() || selection == WorkshopDestination::App {
            self.researcher_full = false;
        }
        if matches!(selection, WorkshopDestination::App | WorkshopDestination::Team(_)) && previous != selection {
            self.team.clear_selection();
        }
        if self.visible
            && matches!(selection, WorkshopDestination::App | WorkshopDestination::Team(_))
            && !matches!(previous, WorkshopDestination::App | WorkshopDestination::Team(_))
        {
            self.refresh_team(cx);
        }
        if let WorkshopDestination::Workbooks(segment) = selection {
            self.workbooks.update(cx, |view, cx| view.show(segment, cx));
        }
        self.room_selected_item = None;
        self.data.patch_confirmation = None;
        cx.emit(WorkshopPageEvent::OpenWorkshop { destination: selection });
        cx.notify();
    }

    /// A Projects flyup toggle, applied at once by the open item's owner.
    fn project_toggled(&mut self, project: String, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        match self.selection {
            WorkshopDestination::Researcher(WorkshopRoom::Build) => self.toggle_build_project(project, on, cx),
            WorkshopDestination::Researcher(WorkshopRoom::Stages) => self.toggle_phase_project(project, on, cx),
            WorkshopDestination::Researcher(room @ (WorkshopRoom::Terrain | WorkshopRoom::Context)) => {
                self.toggle_room_project(room, project, on, cx)
            }
            WorkshopDestination::Tasks(TaskSegment::Schemas) => self.toggle_schema_project(project, window, cx),
            _ => {}
        }
    }

    /// Adds the Projects button, fed with this item's rows, as the footer's primary action.
    fn projects_footer(
        &self,
        footer: DetailFooter,
        choices: Vec<ProjectChoice>,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> DetailFooter {
        let Some((picker, _)) = &self.project_picker else {
            return footer;
        };
        picker.update(cx, |picker, cx| picker.set_choices(choices, busy, cx));
        footer.projects(picker, cx)
    }

    /// The Projects button alone, for an assignable item shown outside a library frame.
    fn projects_button(
        &self,
        choices: Vec<ProjectChoice>,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let (picker, _) = self.project_picker.as_ref()?;
        picker.update(cx, |picker, cx| picker.set_choices(choices, busy, cx));
        Some(ProjectPicker::trigger(picker, cx))
    }
}

/// The item's live link to a project, if any.
fn active_link<'a>(data: &'a data::WorkshopData, item: &str, project: &str) -> Option<&'a hades::workshop::LinkRow> {
    data.links
        .iter()
        .find(|link| !link.detached && link.work_item_id == item && link.project_id == project)
}

/// One flyup row per project repository for a linkable Workshop item; `eligible` limits which unlinked projects
/// may be offered.
fn link_choices(
    data: &data::WorkshopData,
    item: &str,
    eligible: impl Fn(&hades::project::Project) -> bool,
) -> Vec<ProjectChoice> {
    data.projects
        .iter()
        .filter(|project| project.machine_kind == ProjectMachineKind::UserRepository)
        .filter_map(|project| {
            let link = active_link(data, item, &project.id);
            if link.is_none() && !eligible(project) {
                return None;
            }
            let detail = match link {
                Some(link) if link.pending_revision.is_some() => labels::PROJECT_APPLYING.to_owned(),
                Some(link) => link
                    .last_applied_revision
                    .map_or_else(|| labels::PROJECT_APPLYING.to_owned(), labels::project_applied),
                None => labels::PROJECT_NOT_APPLIED.to_owned(),
            };
            Some(ProjectChoice {
                id: project.id.clone(),
                name: project.name.clone().into(),
                on: link.is_some(),
                detail: detail.into(),
            })
        })
        .collect()
}

fn lock_icon() -> Icon {
    Icon::default().data(LOCK).with_size(px(16.0))
}

// Phosphor Icons "lock" (regular), Copyright (c) 2023 Phosphor Icons, MIT License; full notice in ticket/frame.rs.
const LOCK: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256" fill="currentColor"><path d="M208,80H176V56a48,48,0,0,0-96,0V80H48A16,16,0,0,0,32,96V208a16,16,0,0,0,16,16H208a16,16,0,0,0,16-16V96A16,16,0,0,0,208,80ZM96,56a32,32,0,0,1,64,0V80H96ZM208,208H48V96H208V208Zm-68-56a12,12,0,1,1-12-12A12,12,0,0,1,140,152Z"/></svg>"#;

fn permitted_selection(
    selection: WorkshopDestination,
    visible: bool,
    unlocked_rooms: [bool; 4],
) -> WorkshopDestination {
    match selection {
        WorkshopDestination::App => selection,
        WorkshopDestination::MachineSettings => selection,
        WorkshopDestination::Researcher(WorkshopRoom::Terrain) => selection,
        WorkshopDestination::Researcher(room)
            if room != WorkshopRoom::Tasks
                && visible
                && (room == WorkshopRoom::Build || unlocked_rooms[room_index(room)]) =>
        {
            selection
        }
        WorkshopDestination::Team(_)
        | WorkshopDestination::Tasks(_)
        | WorkshopDestination::ReviewSchemas
        | WorkshopDestination::Permissions
        | WorkshopDestination::Providers
        | WorkshopDestination::Workbooks(_)
        | WorkshopDestination::VaultSettings
            if visible =>
        {
            selection
        }
        _ => WorkshopDestination::DEFAULT,
    }
}

impl Render for WorkshopPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut nav = tab_group(cx);
        let current = self.selection.lens();
        for (position, (lens, id, label, role)) in LENSES.into_iter().enumerate() {
            let target = self
                .lens_destinations(lens)
                .find(|target| permitted_selection(*target, self.visible, self.unlocked_rooms) == *target);
            let selected = lens == current;
            let first = position == 0;
            nav = nav.child(match target {
                Some(target) => tab_segment(id, label, role, true, selected, first, cx).on_click(cx.listener(
                    move |page, _, _, cx| {
                        page.select(target, cx);
                        page.on_lens = true;
                    },
                )),
                None => icon_segment(id, label, lock_icon(), role, false, selected, first, cx),
            });
        }
        let docked = (current == Lens::App && self.selection != WorkshopDestination::Providers)
            || (self.visible
                && matches!(
                    self.selection,
                    WorkshopDestination::Team(_)
                        | WorkshopDestination::Tasks(_)
                        | WorkshopDestination::ReviewSchemas
                        | WorkshopDestination::Permissions
                        | WorkshopDestination::Workbooks(_)
                        | WorkshopDestination::Researcher(WorkshopRoom::Stages)
                        | WorkshopDestination::Researcher(WorkshopRoom::Build)
                        | WorkshopDestination::Researcher(WorkshopRoom::Context)
                ));
        let body = self.selected_body(window, cx);
        let toolbar = self.toolbar(cx);
        let researcher = match current {
            Lens::App if self.sonya_open => {
                let body = self.render_app_chat(window, cx);
                Some(self.chat_panel(body, window, cx))
            }
            Lens::App => None,
            _ if self.visible && self.researcher_open => {
                self.manage.room = current.researcher();
                let body = self.render_manage(window, cx);
                Some(self.chat_panel(body, window, cx))
            }
            _ => None,
        };
        let info = self.lens_info_bar(window, cx);
        let show_content = researcher.is_none() || !self.researcher_full;
        let content = div()
            .id("workshop-body-scroll")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .when(
                current != Lens::App || self.selection == WorkshopDestination::Providers,
                |view| view.pt_3(),
            )
            .when(docked, |view| view.flex().flex_col().pb(px(layout::PAGE_PADDING)))
            .when(!docked, |view| view.overflow_y_scroll())
            .child(body);
        div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            // One bar, matching the project page: navigation left; tabs | actions right.
            .child(layout::page_header(
                div()
                    .w_full()
                    .h_full()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(nav_group([nav_button(
                        "workshop-dashboard",
                        Destination::Dashboard,
                        labels::DASHBOARD,
                    )
                    .on_click(
                        cx.listener(|_, _, _, cx| cx.emit(WorkshopPageEvent::OpenDashboard)),
                    )]))
                    .child(div().flex_1())
                    // Tabs scroll sideways, as Chat's tabs do, rather than pushing the actions off a narrow window.
                    .child(
                        div()
                            .id("workshop-rooms")
                            .h_full()
                            .min_w_0()
                            .overflow_x_scroll()
                            .child(nav),
                    )
                    .children(toolbar),
                cx,
            ))
            .child(info)
            .children(
                self.researcher_error
                    .clone()
                    .map(|error| div().child(error)),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .children(show_content.then_some(content))
                    .children(researcher),
            )
    }
}

impl WorkshopPage {
    pub(crate) fn toggle_researcher_chat(&mut self, cx: &mut Context<Self>) {
        if self.selection.lens() == Lens::App {
            self.sonya_open = !self.sonya_open;
            self.researcher_full = false;
            cx.notify();
            return;
        }
        if !self.visible {
            return;
        }
        self.researcher_open = !self.researcher_open;
        self.researcher_full = false;
        self.refresh_suggestions(cx);
        cx.notify();
    }

    fn floor_failure(&self, room: WorkshopRoom, cx: &mut Context<Self>) -> gpui::Div {
        // Name the room that failed; the other rooms stay navigable.
        let message = match room {
            WorkshopRoom::Stages => labels::PHASES_ROOM_FAILED,
            WorkshopRoom::Tasks => labels::TASK_LOAD_FAILED,
            WorkshopRoom::Build => labels::BUILDS_ROOM_FAILED,
            WorkshopRoom::Context => labels::VAULTS_ROOM_FAILED,
            WorkshopRoom::Terrain => labels::MACHINES_ROOM_FAILED,
        };
        crate::components::rail::rail_failure(
            "workshop-floor-retry",
            message,
            cx.listener(|page, _, _, cx| page.refresh_floor_after_write(cx)),
            cx,
        )
    }

    fn lens_info_bar(&self, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let lens = self.selection.lens();
        let show_chat_controls = if lens == Lens::App {
            self.sonya_open
        } else {
            self.visible && self.researcher_open
        };
        let identity = div()
            .flex()
            .items_center()
            .flex_none()
            .gap_2()
            .px_3()
            .h(px(24.0))
            .border_l_1()
            .border_r_1()
            .border_color(cx.theme().border)
            .child(
                gpui::svg()
                    .data(crate::components::YACH_MARK)
                    .size(px(14.0))
                    .text_color(cx.theme().muted_foreground),
            )
            .child(lens.agent());
        let destinations = self.tab_destinations();
        let views = TABS
            .into_iter()
            .enumerate()
            .filter(|(_, (_, _, _, target))| target.lens() == lens)
            .map(|(position, (id, label, _, target))| {
                Button::new(id)
                    .ghost()
                    .small()
                    .label(label)
                    .selected(!self.on_lens && Self::tab_destination(self.selection) == target)
                    .disabled(
                        (!self.visible && target != WorkshopDestination::MachineSettings)
                            || destinations[position].is_none(),
                    )
                    .on_click(cx.listener(move |page, _, _, cx| page.select(target, cx)))
            });
        let bar = div()
            .flex()
            .h_full()
            .items_center()
            .gap_3()
            .min_w_0()
            .flex_1()
            .child(identity)
            .child(
                div()
                    .id("workshop-content-lenses")
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap_2()
                    .overflow_x_scroll()
                    .track_scroll(&self.content_lens_scroll)
                    .children(views.map(|view| div().flex_none().child(view))),
            )
            .when(show_chat_controls, |bar| {
                bar.children(self.chat_controls(lens, window, cx))
            })
            .when(show_chat_controls, |bar| {
                let (icon, label) = if self.researcher_full {
                    (IconName::Minimize, crate::labels::chat::CLOSE_FULLSCREEN)
                } else {
                    (IconName::Maximize, crate::labels::chat::VIEW_FULL_SCREEN)
                };
                bar.child(
                    Button::new("workshop-chat-fullscreen")
                        .outline()
                        .icon(icon)
                        .tooltip(label)
                        .accessibility_label(label)
                        .on_click(cx.listener(|page, _, _, cx| {
                            page.researcher_full = !page.researcher_full;
                            cx.notify();
                        })),
                )
            })
            .when(show_chat_controls, |bar| {
                bar.children(self.chat_reading_toggle(lens, cx))
            })
            .when(lens == Lens::App || self.visible, |bar| {
                bar.child(
                    Button::new("workshop-researcher-chat")
                        .outline()
                        .label(labels::CHAT)
                        .selected(if lens == Lens::App {
                            self.sonya_open
                        } else {
                            self.researcher_open
                        })
                        .on_click(cx.listener(|page, _, _, cx| page.toggle_researcher_chat(cx))),
                )
            });
        layout::info_bar(bar, cx)
    }

    fn chat_panel(&self, body: gpui::Div, window: &Window, cx: &Context<Self>) -> gpui::Div {
        let expanded = self.researcher_full;
        div()
            .flex()
            .flex_col()
            .min_h_0()
            .flex_none()
            .when(expanded, |panel| panel.w_full())
            .when(!expanded, |panel| {
                panel
                    .w((window.viewport_size().width * 0.32).max(px(360.0)))
                    .border_l_1()
                    .border_color(cx.theme().border)
            })
            .child(body)
    }

    fn selected_body(&mut self, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        if self.project_picker.is_none() {
            let picker = cx.new(|cx| ProjectPicker::new("workshop-projects", window, cx));
            let subscription = cx.subscribe_in(&picker, window, |page, _, event: &ProjectToggled, window, cx| {
                page.project_toggled(event.project.clone(), event.on, window, cx)
            });
            self.project_picker = Some((picker, subscription));
        }

        if !self.active {
            self.active = true;
            self.refresh_floor(cx);
        }
        if let Some(terrain) = &self.terrain {
            let selected = self
                .terrain_projects
                .iter()
                .enumerate()
                .find(|(index, (id, _))| self.is_refined_project_selected(*index, id))
                .map(|(_, (id, _))| id.clone());
            let visible = self.visible
                && self.selection == WorkshopDestination::Researcher(WorkshopRoom::Terrain)
                && self.unlocked_rooms[room_index(WorkshopRoom::Terrain)]
                && selected.is_some();
            terrain.update(cx, |view, cx| {
                if let Some(id) = selected {
                    view.select_project(id, cx);
                }
                view.set_visible(visible, cx);
            });
        }
        if self.selection == WorkshopDestination::Researcher(WorkshopRoom::Terrain)
            && (!self.visible || !self.unlocked_rooms[room_index(WorkshopRoom::Terrain)])
        {
            let mut sections = self.machine_sections(cx);
            sections.push(
                div()
                    .p(px(24.0))
                    .child(labels::ROOM_LOCKED)
                    .into_any_element(),
            );
            return layout::settings_page(sections, cx);
        }
        if !self.visible
            && !matches!(
                self.selection,
                WorkshopDestination::App | WorkshopDestination::MachineSettings
            )
        {
            return div()
                .flex()
                .flex_col()
                .gap_3()
                .child(labels::WORKSHOP_LOCKED)
                .child(
                    Button::new("workshop-call-researcher")
                        .label(labels::WORKSHOP_RESEARCHER_OFFER)
                        .on_click(cx.listener(|page, _, _, cx| {
                            page.researcher_open = true;
                            cx.notify();
                        })),
                );
        }
        let destination = if self.selection == WorkshopDestination::App && self.visible {
            WorkshopDestination::Team(TeamSegment::Teams)
        } else {
            self.selection
        };
        if matches!(
            destination,
            WorkshopDestination::Team(_)
                | WorkshopDestination::Tasks(_)
                | WorkshopDestination::ReviewSchemas
                | WorkshopDestination::Permissions
                | WorkshopDestination::Researcher(WorkshopRoom::Stages | WorkshopRoom::Build)
        ) {
            self.prepare_library_search(window, cx);
        }
        match destination {
            WorkshopDestination::Team(segment) => {
                if segment == TeamSegment::Teams {
                    self.sync_team_model_selects(window, cx);
                }
                rooms::render_team(segment, self, cx)
            }
            WorkshopDestination::App => div(),
            WorkshopDestination::Providers => {
                if self.providers.is_none()
                    && let Some(domains) = &self.data.domains
                {
                    self.providers = Some(crate::settings::provider_preferences(cx, domains));
                }
                div().w_full().children(self.providers.clone())
            }
            WorkshopDestination::MachineSettings => {
                if self.machine_settings.is_none()
                    && let Some(domains) = &self.data.domains
                {
                    self.machine_settings = Some(crate::settings::ticket_preferences(cx, domains));
                }
                div().w_full().children(self.machine_settings.clone())
            }
            WorkshopDestination::VaultSettings => {
                if self.vault_settings.is_none()
                    && let Some(domains) = &self.data.domains
                {
                    self.vault_settings = Some(crate::settings::vault_preferences(cx, domains));
                }
                div().w_full().children(self.vault_settings.clone())
            }
            WorkshopDestination::Tasks(segment) => tasks_room::render_tasks_room(segment, self, cx),
            WorkshopDestination::Permissions => {
                if self.permissions.is_none()
                    && let (Some(domains), Some(search)) = (self.data.domains.clone(), self.library_search().cloned())
                {
                    let order = self.order.clone();
                    let providers = self
                        .manage
                        .chat_inputs()
                        .and_then(|inputs| inputs.bridge.installed_providers());
                    self.permissions =
                        Some(cx.new(|cx| permissions::Permissions::new(domains, search, order, providers, cx)));
                }
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .children(self.permissions.clone())
            }
            WorkshopDestination::ReviewSchemas => {
                if self.review_schemas.is_none()
                    && let (Some(domains), Some(search)) = (self.data.domains.clone(), self.library_search().cloned())
                {
                    let order = self.order.clone();
                    self.review_schemas =
                        Some(cx.new(|cx| review_schemas::ReviewSchemas::new(domains, search, order, cx)));
                }
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .children(self.review_schemas.clone())
            }
            WorkshopDestination::Workbooks(_) => div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .child(self.workbooks.clone()),
            WorkshopDestination::Researcher(room) => {
                let unlocked = room == WorkshopRoom::Build || self.unlocked_rooms[room_index(room)];
                if !unlocked {
                    div().child(labels::ROOM_LOCKED)
                } else if room == WorkshopRoom::Build {
                    builds_room::render(self, cx)
                } else if room == WorkshopRoom::Stages {
                    self.render_stages_room(window, cx)
                } else if room == WorkshopRoom::Context {
                    div()
                        .flex()
                        .flex_col()
                        .h_full()
                        .min_h_0()
                        .child(self.context.clone())
                } else if room == WorkshopRoom::Terrain {
                    if self.machine_identity.is_none()
                        && let Some(domains) = self.data.domains.clone()
                    {
                        let view = cx.new(|cx| machine_identity::MachineIdentity::new(domains, cx));
                        let events = cx.subscribe(&view, |_, _, event: &machine_identity::OpenReceivedStories, cx| {
                            cx.emit(WorkshopPageEvent::OpenReceivedStories(event.0.clone()));
                        });
                        self.machine_identity = Some((view, events));
                    }
                    let mut sections = self.machine_sections(cx);
                    sections.push(rooms::terrain_section(self, window, cx));
                    sections.extend(
                        self.machine_identity
                            .as_ref()
                            .map(|(view, _)| view.clone().into_any_element()),
                    );
                    layout::settings_page(sections, cx)
                } else {
                    rooms::render(room, self, window, cx)
                }
            }
        }
    }

    /// This machine, Admitted machines and Pair another machine, as settings sections.
    fn machine_sections(&mut self, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        if self.machine_name.is_none()
            && let Some(domains) = &self.data.domains
        {
            self.machine_name = Some(machine_name::view(cx, domains.clone()));
        }
        if self.machine_management.is_none()
            && let Some(domains) = &self.data.domains
            && let (Some(enclave), Some((auth, bus))) = (domains.enclave.clone(), domains.machine_pairing.clone())
        {
            let view = cx.new(|cx| {
                machine_management::MachinesView::new(
                    domains.clone(),
                    machine_management::MachineServices {
                        enclave,
                        auth,
                        bus,
                        project: domains.project.clone(),
                        peer_proof: domains.peer_proof.clone(),
                    },
                    domains.subscribe(),
                    cx,
                )
            });
            let events = cx.subscribe(&view, |_, _, _: &machine_management::OpenIdentityKeys, cx| {
                cx.emit(WorkshopPageEvent::OpenIdentityKeys);
            });
            self.machine_management = Some((view, events));
        }
        self.machine_name
            .clone()
            .map(gpui::AnyView::into_any_element)
            .into_iter()
            .chain(
                self.machine_management
                    .as_ref()
                    .map(|(view, _)| view.clone().into_any_element()),
            )
            .collect()
    }

    fn prepare_library_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let slot = &mut self.library_searches[Self::tab_of(self.selection)];
        if slot.is_none() {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder(labels::LIBRARY_SEARCH));
            let subscription = cx.subscribe(&input, |_, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            });
            *slot = Some((input, subscription));
        }
    }

    fn library_search(&self) -> Option<&Entity<InputState>> {
        self.library_searches[Self::tab_of(self.selection)]
            .as_ref()
            .map(|(input, _)| input)
    }

    /// The cards of the open lens's list, saved under its own key.
    fn library_cards(&self) -> library::Cards {
        let key = match self.selection {
            WorkshopDestination::Tasks(TaskSegment::Schemas) => "workshop-task-schemas",
            _ => TABS[Self::tab_of(self.selection)].0,
        };
        library::Cards::new(key, &self.order)
    }

    /// Unlock all, shown while any room is locked; Sonya grants it from the app-level conversation.
    fn toolbar(&self, cx: &mut Context<Self>) -> Option<gpui::Div> {
        if !self.visible
            || [WorkshopRoom::Stages, WorkshopRoom::Context, WorkshopRoom::Terrain]
                .into_iter()
                .all(|room| self.unlocked_rooms[room_index(room)])
        {
            return None;
        }
        Some(
            div().flex_none().child(
                Button::new("workshop-unlock-all")
                    .label(labels::UNLOCK_ALL)
                    .outline()
                    .small()
                    .disabled(self.manage.unlocking)
                    .on_click(cx.listener(|page, _, _, cx| page.unlock_all_rooms(cx))),
            ),
        )
    }
}

fn room_index(room: WorkshopRoom) -> usize {
    match room {
        WorkshopRoom::Stages => 0,
        WorkshopRoom::Tasks => 1,
        WorkshopRoom::Build => 1,
        WorkshopRoom::Context => 2,
        WorkshopRoom::Terrain => 3,
    }
}
