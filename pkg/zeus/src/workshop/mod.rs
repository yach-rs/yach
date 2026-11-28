mod builds_room;
mod context;
mod data;
mod machine_identity;
mod machine_management;
mod manage;
mod refined_terrain;
mod review_schemas;
mod rooms;
mod stages_room;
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
use gpui_kit::component::{Disableable as _, Icon, Sizable as _};

use crate::application::shell::services::DomainServices;
use crate::chat::EmbeddedChatInputs;
use crate::components::layout;
use crate::components::library;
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
    /// A room's own tab: Stages, Tasks and Publication share the Phases tab.
    Researcher(WorkshopRoom),
    Tasks(TaskSegment),
    ReviewSchemas,
    /// Phases → Global workbooks or Ticket workbooks.
    Workbooks(WorkbookSegment),
    Team(TeamSegment),
    /// The researchers' conversations.
    Manage,
}

/// The two workbook lenses on the Phases tab: global workbooks and the schemas ticket workbooks follow.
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
    OpenWorkshop {
        destination: WorkshopDestination,
    },
    /// Opens a researcher in Chat while the Workshop itself is still locked.
    CallResearcher {
        room: WorkshopRoom,
    },
    SendSonyaMessage {
        text: String,
    },
    SendResearcherMessage {
        room: WorkshopRoom,
        text: String,
    },
    OpenIdentityKeys,
    OpenReceivedStories(hades::ticket::ProjectId),
    Chat(crate::chat::ChatPageEvent),
}

/// The Workshop's tabs in order: Team's and Phases' tabs take Work's hue; Manage holds the researchers' chats.
const TABS: [(&str, &str, TabIcon, WorkshopDestination); 15] = [
    (
        "workshop-teams",
        labels::TEAM_TEAMS,
        TabIcon::Changes,
        WorkshopDestination::Team(TeamSegment::Teams),
    ),
    (
        "workshop-agents",
        labels::TEAM_AGENTS,
        TabIcon::Changes,
        WorkshopDestination::Team(TeamSegment::Agents),
    ),
    (
        "workshop-skills",
        labels::TEAM_SKILLS,
        TabIcon::Changes,
        WorkshopDestination::Team(TeamSegment::Skills),
    ),
    (
        "workshop-responses",
        labels::TEAM_RESPONSES,
        TabIcon::Changes,
        WorkshopDestination::Team(TeamSegment::Responses),
    ),
    (
        "workshop-phases",
        labels::PHASES,
        TabIcon::Changes,
        WorkshopDestination::Researcher(WorkshopRoom::Stages),
    ),
    (
        "workshop-task-lists",
        labels::TASK_LISTS,
        TabIcon::Changes,
        WorkshopDestination::Tasks(TaskSegment::Lists),
    ),
    (
        "workshop-task-schemas",
        labels::TASK_SCHEMAS,
        TabIcon::Changes,
        WorkshopDestination::Tasks(TaskSegment::Schemas),
    ),
    (
        "workshop-review-schemas",
        labels::REVIEW_SCHEMAS,
        TabIcon::Changes,
        WorkshopDestination::ReviewSchemas,
    ),
    (
        "workshop-global-workbooks",
        labels::GLOBAL_WORKBOOKS,
        TabIcon::Changes,
        WorkshopDestination::Workbooks(WorkbookSegment::Global),
    ),
    (
        "workshop-ticket-workbooks",
        labels::TICKET_WORKBOOKS,
        TabIcon::Changes,
        WorkshopDestination::Workbooks(WorkbookSegment::Ticket),
    ),
    (
        "workshop-publication",
        labels::PUBLICATION,
        TabIcon::Changes,
        WorkshopDestination::Researcher(WorkshopRoom::Publication),
    ),
    (
        "workshop-context",
        labels::CONTEXT,
        TabIcon::Context,
        WorkshopDestination::Researcher(WorkshopRoom::Context),
    ),
    (
        "workshop-builds",
        crate::labels::builds::BUILDS,
        TabIcon::Machines,
        WorkshopDestination::Researcher(WorkshopRoom::Build),
    ),
    (
        "workshop-machines",
        labels::MACHINES,
        TabIcon::Machines,
        WorkshopDestination::Researcher(WorkshopRoom::Terrain),
    ),
    (
        "workshop-manage",
        labels::MANAGE,
        TabIcon::Manage,
        WorkshopDestination::Manage,
    ),
];

pub(crate) struct WorkshopPage {
    selection: WorkshopDestination,
    visible: bool,
    unlocked_rooms: [bool; 5],
    data: data::WorkshopState,
    room_selected_item: Option<String>,
    room_link: Option<rooms::LinkChoice>,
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
    stages: stages_room::StagesRoom,
    builds: builds_room::BuildsRoom,
    tasks: tasks_room::TasksRoom,
    review_schemas: Option<Entity<review_schemas::ReviewSchemas>>,
    workbooks: Entity<workbooks_room::WorkbooksRoom>,
    team: rooms::TeamState,
    library_searches: [Option<(Entity<InputState>, Subscription)>; TABS.len()],
    order: Entity<library::OrderState>,
    _order_events: Option<Subscription>,
    _order_watch: Subscription,
}

impl EventEmitter<WorkshopPageEvent> for WorkshopPage {}

impl WorkshopPage {
    pub(crate) fn new(
        selection: WorkshopDestination,
        visible: bool,
        unlocked_rooms: [bool; 5],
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
        let context = cx.new(|_| context::WorkshopContext::new(domains.clone()));
        let order = cx.new(|_| library::OrderState::default());
        let order_watch = cx.observe(&order, |_, _, cx| cx.notify());
        let order_events = domains
            .as_ref()
            .map(|domains| Self::persist_library_order(&order, domains, cx));
        let context_events = cx.subscribe(&context, |_, _, event, cx| match event {
            context::WorkshopContextEvent::AskResearcher(text) => cx.emit(WorkshopPageEvent::SendResearcherMessage {
                room: WorkshopRoom::Context,
                text: text.clone(),
            }),
        });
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
            room_link: None,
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
            researcher_error: None,
            stages: stages_room::StagesRoom::default(),
            builds: builds_room::BuildsRoom::default(),
            tasks: Default::default(),
            review_schemas: None,
            workbooks: cx.new(|cx| {
                let mut room = workbooks_room::WorkbooksRoom::new(domains.clone(), order.clone(), cx);
                room.refresh(cx);
                room
            }),
            team: rooms::TeamState::default(),
            library_searches: Default::default(),
            order,
            _order_events: order_events,
            _order_watch: order_watch,
        };
        page.refresh_floor(cx);
        page.refresh_refined_projects(cx);
        if matches!(page.selection, WorkshopDestination::Team(_)) {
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
        self.terrain_projects = projects
            .into_iter()
            .map(|project| (project.id, project.name))
            .collect();
        let projects = vaults;
        self.context
            .update(cx, |view, cx| view.refresh(projects, cx));
        cx.notify();
    }

    pub(crate) fn set_state(
        &mut self,
        selection: WorkshopDestination,
        visible: bool,
        unlocked_rooms: [bool; 5],
        cx: &mut Context<Self>,
    ) {
        let previous = self.selection;
        self.selection = permitted_selection(selection, visible, unlocked_rooms);
        if matches!(self.selection, WorkshopDestination::Team(_))
            && (!self.active || !self.visible || !matches!(previous, WorkshopDestination::Team(_)))
        {
            self.refresh_team(cx);
        }
        self.room_selected_item = None;
        self.room_link = None;
        self.data.patch_confirmation = None;
        if let WorkshopDestination::Researcher(room) = self.selection {
            self.manage.room = room;
        }
        self.visible = visible;
        self.unlocked_rooms = unlocked_rooms;
        if self.selection == WorkshopDestination::Manage {
            self.refresh_suggestions(cx);
        }
        if let WorkshopDestination::Workbooks(segment) = self.selection {
            self.workbooks.update(cx, |view, cx| view.show(segment, cx));
        }
        cx.notify();
    }

    pub(crate) fn destination(&self) -> WorkshopDestination {
        self.selection
    }

    pub(crate) fn update_access(&mut self, visible: bool, unlocked_rooms: [bool; 5], cx: &mut Context<Self>) {
        self.visible = visible;
        self.unlocked_rooms = unlocked_rooms;
        if permitted_selection(self.selection, visible, unlocked_rooms) != self.selection {
            self.selection = WorkshopDestination::Team(TeamSegment::default());
            self.room_selected_item = None;
            self.room_link = None;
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
        TABS.iter()
            .position(|(_, _, _, target)| *target == selection)
            .unwrap_or_default()
    }

    /// Moves `step` tabs along, skipping locked ones (Ctrl+Tab, Ctrl+Shift+Tab).
    pub(crate) fn cycle_room(&mut self, step: isize, cx: &mut Context<Self>) {
        if !self.visible {
            return;
        }
        let tabs = self.tab_destinations();
        let open = (0..tabs.len())
            .filter(|tab| tabs[*tab].is_some())
            .collect::<Vec<_>>();
        let current = Self::tab_of(self.selection);
        if let Some(next) = cycled(&open, Some(&current), step).and_then(|tab| tabs[tab]) {
            self.select(next, cx);
        }
    }

    pub(crate) fn select(&mut self, selection: WorkshopDestination, cx: &mut Context<Self>) {
        if permitted_selection(selection, self.visible, self.unlocked_rooms) != selection {
            return;
        }
        let previous = self.selection;
        self.selection = selection;
        if matches!(selection, WorkshopDestination::Team(_)) && previous != selection {
            self.team.clear_selection();
        }
        if matches!(selection, WorkshopDestination::Team(_)) && !matches!(previous, WorkshopDestination::Team(_)) {
            self.refresh_team(cx);
        }
        if let WorkshopDestination::Workbooks(segment) = selection {
            self.workbooks.update(cx, |view, cx| view.show(segment, cx));
        }
        if let WorkshopDestination::Researcher(room) = selection {
            self.manage.room = room;
        }
        self.room_selected_item = None;
        self.room_link = None;
        self.data.patch_confirmation = None;
        if selection == WorkshopDestination::Manage {
            self.refresh_suggestions(cx);
        }
        cx.emit(WorkshopPageEvent::OpenWorkshop { destination: selection });
        cx.notify();
    }
}

fn lock_icon() -> Icon {
    Icon::default().data(LOCK).with_size(px(16.0))
}

// Phosphor Icons "lock" (regular), Copyright (c) 2023 Phosphor Icons, MIT License; full notice in ticket/frame.rs.
const LOCK: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256" fill="currentColor"><path d="M208,80H176V56a48,48,0,0,0-96,0V80H48A16,16,0,0,0,32,96V208a16,16,0,0,0,16,16H208a16,16,0,0,0,16-16V96A16,16,0,0,0,208,80ZM96,56a32,32,0,0,1,64,0V80H96ZM208,208H48V96H208V208Zm-68-56a12,12,0,1,1-12-12A12,12,0,0,1,140,152Z"/></svg>"#;

fn permitted_selection(
    selection: WorkshopDestination,
    visible: bool,
    unlocked_rooms: [bool; 5],
) -> WorkshopDestination {
    match selection {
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
        | WorkshopDestination::Workbooks(_)
        | WorkshopDestination::Manage
            if visible =>
        {
            selection
        }
        _ => WorkshopDestination::Team(TeamSegment::default()),
    }
}

impl Render for WorkshopPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut nav = tab_group(cx);
        let destinations = self.tab_destinations();
        let current = Self::tab_of(self.selection);
        for (position, (id, label, role, _)) in TABS.into_iter().enumerate() {
            let target = destinations[position]
                .filter(|target| self.visible || *target == WorkshopDestination::Researcher(WorkshopRoom::Terrain));
            let selected = position == current;
            let first = position == 0;
            nav = nav.child(match target {
                Some(target) => tab_segment(id, label, role, true, selected, first, cx)
                    .on_click(cx.listener(move |page, _, _, cx| page.select(target, cx))),
                None => icon_segment(id, label, lock_icon(), role, false, selected, first, cx),
            });
        }
        let docked = self.visible
            && matches!(
                self.selection,
                WorkshopDestination::Manage
                    | WorkshopDestination::Team(_)
                    | WorkshopDestination::Tasks(_)
                    | WorkshopDestination::ReviewSchemas
                    | WorkshopDestination::Workbooks(_)
                    | WorkshopDestination::Researcher(WorkshopRoom::Stages)
                    | WorkshopDestination::Researcher(WorkshopRoom::Build)
                    | WorkshopDestination::Researcher(WorkshopRoom::Publication)
            );
        let body = self.selected_body(window, cx);
        let toolbar = self.toolbar(cx);
        div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .gap(px(28.0))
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
            .children(
                self.researcher_error
                    .clone()
                    .map(|error| div().child(error)),
            )
            .child(
                div()
                    .id("workshop-body-scroll")
                    .flex_1()
                    .min_h_0()
                    .when(docked, |view| view.flex().flex_col().pb(px(layout::PAGE_PADDING)))
                    .when(!docked, |view| view.overflow_y_scroll())
                    .child(body),
            )
    }
}

impl WorkshopPage {
    fn selected_body(&mut self, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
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
            return self.machine_management(cx).child(labels::ROOM_LOCKED);
        }
        if !self.visible {
            return div()
                .flex()
                .flex_col()
                .gap_3()
                .child(labels::WORKSHOP_LOCKED)
                .child(
                    Button::new("workshop-call-researcher")
                        .label(labels::WORKSHOP_RESEARCHER_OFFER)
                        .on_click(cx.listener(|page, _, _, cx| {
                            let room = page.researcher_room().unwrap_or(WorkshopRoom::Stages);
                            cx.emit(WorkshopPageEvent::CallResearcher { room });
                        })),
                );
        }
        if matches!(
            self.selection,
            WorkshopDestination::Team(_)
                | WorkshopDestination::Tasks(_)
                | WorkshopDestination::ReviewSchemas
                | WorkshopDestination::Researcher(
                    WorkshopRoom::Stages | WorkshopRoom::Publication | WorkshopRoom::Build
                )
        ) {
            self.prepare_library_search(window, cx);
        }
        match self.selection {
            WorkshopDestination::Team(segment) => {
                if segment == TeamSegment::Teams {
                    self.sync_team_model_selects(window, cx);
                }
                rooms::render_team(segment, self, cx)
            }
            WorkshopDestination::Manage => self.render_manage(window, cx),
            WorkshopDestination::Tasks(segment) => tasks_room::render_tasks_room(segment, self, cx),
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
                    div()
                        .flex()
                        .flex_col()
                        .gap_6()
                        .child(self.machine_management(cx))
                        .child(rooms::render(room, self, window, cx))
                        .children(self.machine_identity.as_ref().map(|(view, _)| view.clone()))
                } else {
                    rooms::render(room, self, window, cx)
                }
            }
        }
    }

    fn machine_management(&mut self, cx: &mut Context<Self>) -> gpui::Div {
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
        div().children(
            self.machine_management
                .as_ref()
                .map(|(view, _)| view.clone()),
        )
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

    fn render_library_cards(&self, cards: library::Cards, rows: gpui::Div, cx: &gpui::App) -> gpui::Div {
        cards.render(rows, TABS[Self::tab_of(self.selection)].0, &self.order, cx)
    }

    /// Unlock all, shown while any room is locked; Sonya grants it from the app-level conversation.
    fn toolbar(&self, cx: &mut Context<Self>) -> Option<gpui::Div> {
        if !self.visible
            || [
                WorkshopRoom::Stages,
                WorkshopRoom::Publication,
                WorkshopRoom::Context,
                WorkshopRoom::Terrain,
            ]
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

    fn researcher_room(&self) -> Option<WorkshopRoom> {
        match self.selection {
            WorkshopDestination::Researcher(room) => Some(room),
            WorkshopDestination::Team(_)
            | WorkshopDestination::Tasks(_)
            | WorkshopDestination::ReviewSchemas
            | WorkshopDestination::Workbooks(_)
            | WorkshopDestination::Manage => None,
        }
    }
}

fn room_index(room: WorkshopRoom) -> usize {
    match room {
        WorkshopRoom::Stages => 0,
        WorkshopRoom::Tasks => 1,
        WorkshopRoom::Build => 1,
        WorkshopRoom::Publication => 2,
        WorkshopRoom::Context => 3,
        WorkshopRoom::Terrain => 4,
    }
}
