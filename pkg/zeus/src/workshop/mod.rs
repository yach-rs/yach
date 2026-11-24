mod data;
mod manage;
mod project_entry;
mod refined_context;
mod refined_terrain;
mod rooms;
mod stages_room;
mod todos_room;

pub(crate) use project_entry::{ProjectEntry, ProjectEntryEvent};
pub(crate) use refined_context::RefinedContext;
pub(crate) use refined_terrain::RefinedTerrain;
pub(crate) use rooms::TeamSegment;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AppContext as _, Context, Entity, EventEmitter, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};
use gpui_kit::component::{Disableable as _, Icon, Selectable as _, Sizable as _};

use crate::application::shell::services::DomainServices;
use crate::chat::EmbeddedChatInputs;
use crate::components::layout;
use crate::components::project_store::ProjectStore;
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
    Todos(TodoSegment),
    Team(TeamSegment),
    /// The researchers' conversations.
    Manage,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum TodoSegment {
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

/// The rooms the Phases tab switches between.
const PHASE_ROOMS: [(WorkshopRoom, &str, &str); 3] = [
    (WorkshopRoom::Stages, "workshop-phases-sets", labels::PHASE_SETS),
    (WorkshopRoom::Tasks, "workshop-phases-tasks", labels::TASKS),
    (
        WorkshopRoom::Publication,
        "workshop-phases-publication",
        labels::PUBLICATION,
    ),
];

fn is_phase_room(room: WorkshopRoom) -> bool {
    matches!(
        room,
        WorkshopRoom::Stages | WorkshopRoom::Tasks | WorkshopRoom::Publication
    )
}

pub(crate) struct WorkshopPage {
    selection: WorkshopDestination,
    visible: bool,
    unlocked_rooms: [bool; 5],
    data: data::WorkshopState,
    room_selected_item: Option<String>,
    room_link: Option<rooms::LinkChoice>,
    refined_projects: Vec<(String, String, Entity<RefinedContext>)>,
    terrain: Option<Entity<RefinedTerrain>>,
    active: bool,
    refined_project: Option<String>,
    shown_context: Option<Entity<RefinedContext>>,
    _project_watch: Option<Subscription>,
    researcher_error: Option<String>,
    manage: manage::Manage,
    stages: stages_room::StagesRoom,
    todos: todos_room::TodosRoom,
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
            refined_projects: Vec::new(),
            refined_project: None,
            shown_context: None,
            _project_watch: project_watch,
            manage: manage::Manage::new(domains.clone(), chat_inputs, cx),
            researcher_error: None,
            stages: stages_room::StagesRoom::default(),
            todos: Default::default(),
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
        let Some(domains) = self.data.domains.clone() else {
            return;
        };
        let Some(Ok(projects)) = ProjectStore::global(cx).and_then(|store| store.read(cx).projects().cloned()) else {
            return;
        };
        let mut previous = std::mem::take(&mut self.refined_projects);
        self.refined_projects = projects
            .into_iter()
            .map(|project| {
                if let Some(index) = previous.iter().position(|(id, _, _)| id == &project.id) {
                    let (id, _, context) = previous.remove(index);
                    return (id, project.name, context);
                }
                let context = cx.new(|_| RefinedContext::new(project.id.clone(), domains.clone()));
                (project.id, project.name, context)
            })
            .collect();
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

    pub(crate) fn hide_refined_context(&mut self, cx: &mut Context<Self>) {
        if let Some(context) = self.shown_context.take() {
            context.update(cx, |view, cx| view.set_visible(false, cx));
        }
    }

    pub(crate) fn hide(&mut self, cx: &mut Context<Self>) {
        self.active = false;
        self.data.dirty = false;
        self.hide_refined_context(cx);
        if let Some(terrain) = &self.terrain {
            terrain.update(cx, |view, cx| view.set_visible(false, cx));
        }
    }

    fn is_refined_project_selected(&self, index: usize, id: &str) -> bool {
        self.refined_project
            .as_deref()
            .map_or(index == 0, |current| current == id)
    }

    fn sync_refined_context(&mut self, cx: &mut Context<Self>) {
        let selected = if self.visible
            && self.unlocked_rooms[room_index(WorkshopRoom::Context)]
            && self.selection == WorkshopDestination::Researcher(WorkshopRoom::Context)
        {
            self.refined_projects
                .iter()
                .enumerate()
                .find(|(index, (id, _, _))| self.is_refined_project_selected(*index, id))
                .map(|(_, (_, _, context))| context.clone())
        } else {
            None
        };
        if self.shown_context == selected {
            return;
        }
        self.hide_refined_context(cx);
        if let Some(context) = &selected {
            context.update(cx, |view, cx| view.set_visible(true, cx));
        }
        self.shown_context = selected;
    }

    pub(crate) fn set_researcher_error(&mut self, error: Option<String>, cx: &mut Context<Self>) {
        self.researcher_error = error;
        cx.notify();
    }

    /// The room the Phases tab opens: the current or last phase room if open, else the first open one.
    fn phases_destination(&self) -> Option<WorkshopDestination> {
        if let WorkshopDestination::Todos(_) = self.selection {
            return Some(self.selection);
        }
        let preferred = match self.selection {
            WorkshopDestination::Researcher(room) if is_phase_room(room) => Some(room),
            _ => is_phase_room(self.manage.room).then_some(self.manage.room),
        };
        preferred
            .into_iter()
            .chain(PHASE_ROOMS.iter().map(|(room, _, _)| *room))
            .find(|room| self.unlocked_rooms[room_index(*room)])
            .map(WorkshopDestination::Researcher)
            .or(Some(WorkshopDestination::Todos(TodoSegment::Lists)))
    }

    /// The Workshop's tabs in order, each as the destination it opens; `None` when locked.
    fn tab_destinations(&self) -> [Option<WorkshopDestination>; 5] {
        let room =
            |room: WorkshopRoom| self.unlocked_rooms[room_index(room)].then_some(WorkshopDestination::Researcher(room));
        [
            Some(WorkshopDestination::Team(TeamSegment::default())),
            self.phases_destination(),
            room(WorkshopRoom::Context),
            room(WorkshopRoom::Terrain),
            Some(WorkshopDestination::Manage),
        ]
    }

    /// Which tab a destination belongs to.
    fn tab_of(selection: WorkshopDestination) -> usize {
        match selection {
            WorkshopDestination::Team(_) => 0,
            WorkshopDestination::Researcher(room) if is_phase_room(room) => 1,
            WorkshopDestination::Todos(_) => 1,
            WorkshopDestination::Researcher(WorkshopRoom::Context) => 2,
            WorkshopDestination::Researcher(_) => 3,
            WorkshopDestination::Manage => 4,
        }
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
        if matches!(selection, WorkshopDestination::Team(_)) && !matches!(previous, WorkshopDestination::Team(_)) {
            self.refresh_team(cx);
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
        WorkshopDestination::Researcher(room) if visible && unlocked_rooms[room_index(room)] => selection,
        WorkshopDestination::Team(_) | WorkshopDestination::Todos(_) | WorkshopDestination::Manage if visible => {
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
        // Team and Phases staff and shape the work, so both take Work's hue; Manage holds the researchers' chats.
        for (position, (id, label, role)) in [
            ("workshop-team", labels::TEAM, TabIcon::Changes),
            ("workshop-phases", labels::PHASES, TabIcon::Changes),
            ("workshop-context", labels::CONTEXT, TabIcon::Context),
            ("workshop-machines", labels::MACHINES, TabIcon::Machines),
            ("workshop-manage", labels::MANAGE, TabIcon::Manage),
        ]
        .into_iter()
        .enumerate()
        {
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
                    | WorkshopDestination::Todos(_)
                    | WorkshopDestination::Researcher(WorkshopRoom::Stages)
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
        self.sync_refined_context(cx);
        if let Some(terrain) = &self.terrain {
            let selected = self
                .refined_projects
                .iter()
                .enumerate()
                .find(|(index, (id, _, _))| self.is_refined_project_selected(*index, id))
                .map(|(_, (id, _, _))| id.clone());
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
            WorkshopDestination::Todos(segment) => div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .child(self.phase_segments(None, cx))
                .child(todos_room::render_todos_room(segment, self, cx)),
            WorkshopDestination::Researcher(room) => {
                let body = if !self.unlocked_rooms[room_index(room)] {
                    div().child(labels::ROOM_LOCKED)
                } else if room == WorkshopRoom::Stages {
                    self.render_stages_room(window, cx)
                } else {
                    rooms::render(room, self, window, cx)
                };
                if !is_phase_room(room) {
                    return body;
                }
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(self.phase_segments(Some(room), cx))
                    .child(body)
            }
        }
    }

    /// Phase sets, Tasks and Publication: the three parts of the Phases tab, each locked by its own Bill.
    fn phase_segments(&self, current: Option<WorkshopRoom>, cx: &mut Context<Self>) -> gpui::Div {
        let mut segments = div().flex().items_center().gap_2().mb_3();
        for (room, id, label) in PHASE_ROOMS {
            let enabled = self.unlocked_rooms[room_index(room)];
            let button = Button::new(id)
                .label(label)
                .outline()
                .small()
                .selected(Some(room) == current)
                .disabled(!enabled);
            let button = if enabled {
                button
                    .on_click(cx.listener(move |page, _, _, cx| page.select(WorkshopDestination::Researcher(room), cx)))
            } else {
                button.icon(lock_icon())
            };
            segments = segments.child(button);
            if room == WorkshopRoom::Stages {
                segments = segments.child(
                    Button::new("workshop-phases-todos")
                        .label(labels::TODOS)
                        .outline()
                        .small()
                        .selected(matches!(self.selection, WorkshopDestination::Todos(_)))
                        .on_click(cx.listener(|page, _, _, cx| {
                            page.select(WorkshopDestination::Todos(TodoSegment::Lists), cx)
                        })),
                );
            }
        }
        segments
    }

    /// Unlock all, shown while any room is locked; Sonya grants it from the app-level conversation.
    fn toolbar(&self, cx: &mut Context<Self>) -> Option<gpui::Div> {
        if !self.visible || self.unlocked_rooms.iter().all(|unlocked| *unlocked) {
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
            WorkshopDestination::Team(_) | WorkshopDestination::Todos(_) | WorkshopDestination::Manage => None,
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
