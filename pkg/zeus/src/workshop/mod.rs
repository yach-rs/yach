mod context;
mod data;
mod manage;
mod project_entry;
mod refined_terrain;
mod rooms;
mod stages_room;
mod tasks_room;
mod workbooks_room;

pub(crate) use project_entry::{ProjectEntry, ProjectEntryEvent};
pub(crate) use refined_terrain::RefinedTerrain;
pub(crate) use rooms::TeamSegment;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AppContext as _, Context, Entity, EventEmitter, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};
use gpui_kit::component::{Disableable as _, Icon, Sizable as _, button::ButtonVariants as _};

use crate::application::shell::services::DomainServices;
use crate::chat::EmbeddedChatInputs;
use crate::components::layout;
use crate::components::project_store::ProjectStore;
use hades::project::ProjectMachineKind;
use hades::user::WorkshopRoom;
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
    OpenMachinesSettings,
    Chat(crate::chat::ChatPageEvent),
}

/// The Workshop's tabs in order: Team's and Phases' tabs take Work's hue; Manage holds the researchers' chats.
const TABS: [(&str, &str, TabIcon, WorkshopDestination); 13] = [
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

/// The row above a tab's list holding only its actions, on the right; kept at button height when empty so every
/// tab's list starts at the same place.
pub(super) fn action_row(actions: Option<gpui::Div>) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .justify_end()
        .gap_2()
        .min_h_8()
        .children(actions.map(|actions| actions.flex().items_center().gap_2()))
}

fn is_phase_room(room: WorkshopRoom) -> bool {
    matches!(room, WorkshopRoom::Stages | WorkshopRoom::Publication)
}

pub(crate) struct WorkshopPage {
    selection: WorkshopDestination,
    visible: bool,
    unlocked_rooms: [bool; 5],
    data: data::WorkshopState,
    room_selected_item: Option<String>,
    room_link: Option<rooms::LinkChoice>,
    terrain_projects: Vec<(String, String)>,
    terrain: Option<Entity<RefinedTerrain>>,
    active: bool,
    refined_project: Option<String>,
    context: Entity<context::WorkshopContext>,
    _context_events: Subscription,
    _project_watch: Option<Subscription>,
    researcher_error: Option<String>,
    manage: manage::Manage,
    stages: stages_room::StagesRoom,
    tasks: tasks_room::TasksRoom,
    workbooks: Entity<workbooks_room::WorkbooksRoom>,
    team: rooms::TeamState,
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
            active: false,
            data: data::WorkshopState::new(domains.clone(), cx),
            room_selected_item: None,
            room_link: None,
            terrain_projects: Vec::new(),
            refined_project: None,
            context,
            _context_events: context_events,
            _project_watch: project_watch,
            manage: manage::Manage::new(domains.clone(), chat_inputs, cx),
            researcher_error: None,
            stages: stages_room::StagesRoom::default(),
            tasks: Default::default(),
            workbooks: cx.new(|cx| {
                let mut room = workbooks_room::WorkbooksRoom::new(domains.clone(), cx);
                room.refresh(cx);
                room
            }),
            team: rooms::TeamState::default(),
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
    fn tab_destinations(&self) -> [Option<WorkshopDestination>; 13] {
        TABS.map(|(_, _, _, target)| match target {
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
        WorkshopDestination::Researcher(room)
            if room != WorkshopRoom::Tasks && visible && unlocked_rooms[room_index(room)] =>
        {
            selection
        }
        WorkshopDestination::Team(_)
        | WorkshopDestination::Tasks(_)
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
            let target = destinations[position].filter(|_| self.visible);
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
                    | WorkshopDestination::Tasks(_)
                    | WorkshopDestination::Workbooks(_)
                    | WorkshopDestination::Researcher(WorkshopRoom::Stages)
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
        match self.selection {
            WorkshopDestination::Team(segment) => rooms::render_team(segment, self, cx),
            WorkshopDestination::Manage => self.render_manage(window, cx),
            WorkshopDestination::Tasks(segment) => {
                let body = tasks_room::render_tasks_room(segment, self, cx);
                let actions = tasks_room::tasks_actions(segment, self, cx);
                self.phase_page(Some(actions), body, cx)
            }
            WorkshopDestination::Workbooks(segment) => {
                let actions = self.workbook_actions(segment, cx);
                let body = div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(self.workbooks.clone());
                self.phase_page(Some(actions), body, cx)
            }
            WorkshopDestination::Researcher(room) => {
                let unlocked = self.unlocked_rooms[room_index(room)];
                let body = if !unlocked {
                    div().child(labels::ROOM_LOCKED)
                } else if room == WorkshopRoom::Stages {
                    self.render_stages_room(window, cx)
                } else if room == WorkshopRoom::Context {
                    div()
                        .flex()
                        .flex_col()
                        .h_full()
                        .min_h_0()
                        .child(self.context.clone())
                } else {
                    rooms::render(room, self, window, cx)
                };
                if !is_phase_room(room) {
                    return body;
                }
                let actions = (unlocked && room == WorkshopRoom::Stages)
                    .then(|| self.stages_actions(cx))
                    .flatten();
                self.phase_page(actions, body, cx)
            }
        }
    }

    /// A Phases tab: its action row, then its body.
    fn phase_page(&self, actions: Option<gpui::Div>, body: gpui::Div, _: &mut Context<Self>) -> gpui::Div {
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_3()
            .child(action_row(actions))
            .child(body)
    }

    /// The workbook lenses' actions: New workbook for global workbooks; templates and New schema for ticket ones.
    fn workbook_actions(&self, segment: WorkbookSegment, cx: &mut Context<Self>) -> gpui::Div {
        let room = self.workbooks.clone();
        let mut actions = div().flex().items_center().gap_2();
        match segment {
            WorkbookSegment::Global => {
                actions = actions.child(
                    Button::new("workbook-global-new")
                        .label(labels::WORKBOOK_GLOBAL_NEW)
                        .outline()
                        .on_click(move |_, window, cx| room.update(cx, |room, cx| room.new_global(window, cx))),
                );
            }
            WorkbookSegment::Ticket => {
                for (index, template) in self.workbooks.read(cx).templates().iter().enumerate() {
                    let name = template.name.clone();
                    let room = room.clone();
                    actions = actions.child(
                        Button::new(("workbook-template", index))
                            .label(labels::workbook_from_template(&template.name))
                            .ghost()
                            .on_click(move |_, window, cx| {
                                room.update(cx, |room, cx| room.start_from_template(&name, window, cx))
                            }),
                    );
                }
                actions = actions.child(
                    Button::new("workbook-schema-new")
                        .label(labels::WORKBOOK_SCHEMA_NEW)
                        .outline()
                        .on_click(move |_, window, cx| room.update(cx, |room, cx| room.new_schema(window, cx))),
                );
            }
        }
        actions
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
            | WorkshopDestination::Workbooks(_)
            | WorkshopDestination::Manage => None,
        }
    }
}

fn room_index(room: WorkshopRoom) -> usize {
    match room {
        WorkshopRoom::Stages => 0,
        WorkshopRoom::Tasks => 1,
        WorkshopRoom::Publication => 2,
        WorkshopRoom::Context => 3,
        WorkshopRoom::Terrain => 4,
    }
}
