mod floor;
mod flyovers;
mod project_entry;
mod refined_context;
mod refined_terrain;
mod rooms;

pub(crate) use project_entry::{ProjectEntry, ProjectEntryEvent};
pub(crate) use refined_context::RefinedContext;
pub(crate) use refined_terrain::RefinedTerrain;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AppContext as _, Context, Entity, EventEmitter, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    StatefulInteractiveElement as _, Styled as _, Task, Window, div, px,
};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, IconName, button::ButtonVariants as _};

use crate::application_ui::shell::services::DomainServices;
use crate::application_ui::{components::Button, labels::workshop as labels, theme};
use crate::user::WorkshopRoom;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum WorkshopSelection {
    Floor,
    Room(WorkshopRoom),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum WorkshopPageEvent {
    OpenDashboard,
    OpenAllBills,
    OpenWorkshop { room: Option<WorkshopRoom> },
    CallResearcher { room: WorkshopRoom },
    OpenProject { project_id: crate::ticket::ProjectId },
    SendSonyaMessage { text: String },
    SendResearcherMessage { room: WorkshopRoom, text: String },
    OpenMachinesSettings,
}

pub(crate) struct WorkshopPage {
    selection: WorkshopSelection,
    visible: bool,
    unlocked_rooms: [bool; 5],
    floor: floor::Floor,
    room_selected_item: Option<String>,
    room_link: Option<rooms::LinkChoice>,
    refined_projects: Vec<(String, String, Entity<RefinedContext>, Entity<RefinedTerrain>)>,
    refined_project: Option<String>,
    refined_generation: u64,
    _refined_watch: Option<Task<()>>,
    researcher_error: Option<String>,
    flyovers: flyovers::Flyovers,
}

impl EventEmitter<WorkshopPageEvent> for WorkshopPage {}

impl WorkshopPage {
    pub(crate) fn new(
        selection: Option<WorkshopRoom>,
        visible: bool,
        unlocked_rooms: [bool; 5],
        domains: Option<DomainServices>,
        cx: &mut Context<Self>,
    ) -> Self {
        let refined_watch = domains.as_ref().map(|domains| {
            let mut events = domains.subscribe();
            cx.spawn(async move |weak, cx| {
                loop {
                    match events.recv().await {
                        Ok(crate::utils::events::YachBroadcast::Project(_))
                        | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                            if weak
                                .update(cx, |page: &mut Self, cx| page.refresh_refined_projects(cx))
                                .is_err()
                            {
                                break;
                            }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                        _ => {}
                    }
                }
            })
        });
        let mut page = Self {
            selection: permitted_selection(selection, visible, unlocked_rooms),
            visible,
            unlocked_rooms,
            floor: floor::Floor::new(domains.clone(), cx),
            room_selected_item: None,
            room_link: None,
            refined_projects: Vec::new(),
            refined_project: None,
            refined_generation: 0,
            _refined_watch: refined_watch,
            flyovers: flyovers::Flyovers::new(domains.clone(), cx),
            researcher_error: None,
        };
        page.refresh_floor(cx);
        page.refresh_refined_projects(cx);
        page
    }

    fn refresh_refined_projects(&mut self, cx: &mut Context<Self>) {
        if let Some(domains) = self.floor.domains.clone() {
            self.refined_generation = self.refined_generation.wrapping_add(1);
            let generation = self.refined_generation;
            let requests = domains.requests.clone();
            let task = domains.runtime.spawn(async move {
                crate::project::dispatch_list_projects(&requests, crate::project::ListProjectsInput {}).await
            });
            cx.spawn(async move |weak, cx| {
                if let Ok(Ok(output)) = task.await {
                    let _ = weak.update(cx, |page, cx| {
                        if page.refined_generation != generation {
                            return;
                        }
                        let mut previous = std::mem::take(&mut page.refined_projects);
                        page.refined_projects = output
                            .projects
                            .into_iter()
                            .map(|project| {
                                if let Some(index) = previous.iter().position(|(id, _, _, _)| id == &project.id) {
                                    let (id, _, context, terrain) = previous.remove(index);
                                    return (id, project.name, context, terrain);
                                }
                                let context = cx.new(|cx| RefinedContext::new(project.id.clone(), domains.clone(), cx));
                                let terrain = cx.new(|cx| RefinedTerrain::new(project.id.clone(), domains.clone(), cx));
                                (project.id, project.name, context, terrain)
                            })
                            .collect();
                        cx.notify();
                    });
                }
            })
            .detach();
        }
    }

    pub(crate) fn set_state(
        &mut self,
        selection: Option<WorkshopRoom>,
        visible: bool,
        unlocked_rooms: [bool; 5],
        cx: &mut Context<Self>,
    ) {
        self.selection = permitted_selection(selection, visible, unlocked_rooms);
        self.room_selected_item = None;
        self.room_link = None;
        self.floor.patch_confirmation = None;
        self.flyovers.close();
        self.visible = visible;
        self.unlocked_rooms = unlocked_rooms;
        cx.notify();
    }

    pub(crate) fn update_access(&mut self, visible: bool, unlocked_rooms: [bool; 5], cx: &mut Context<Self>) {
        self.visible = visible;
        self.unlocked_rooms = unlocked_rooms;
        if matches!(self.selection, WorkshopSelection::Room(room) if !visible || !unlocked_rooms[room_index(room)]) {
            self.selection = WorkshopSelection::Floor;
            self.room_selected_item = None;
            self.room_link = None;
            self.floor.patch_confirmation = None;
            self.flyovers.close();
        }
        cx.notify();
    }

    pub(crate) fn select_refined_project(&mut self, project_id: String, cx: &mut Context<Self>) {
        self.refined_project = Some(project_id);
        cx.notify();
    }

    pub(crate) fn set_researcher_error(&mut self, error: Option<String>, cx: &mut Context<Self>) {
        self.researcher_error = error;
        cx.notify();
    }

    pub(crate) fn select(&mut self, selection: WorkshopSelection, cx: &mut Context<Self>) {
        if matches!(selection, WorkshopSelection::Room(room) if !self.visible || !self.unlocked_rooms[room_index(room)])
        {
            return;
        }
        self.selection = selection;
        self.room_selected_item = None;
        self.room_link = None;
        self.floor.patch_confirmation = None;
        self.flyovers.close();
        cx.emit(WorkshopPageEvent::OpenWorkshop {
            room: match selection {
                WorkshopSelection::Floor => None,
                WorkshopSelection::Room(room) => Some(room),
            },
        });
        cx.notify();
    }
}

fn permitted_selection(room: Option<WorkshopRoom>, visible: bool, unlocked_rooms: [bool; 5]) -> WorkshopSelection {
    match room {
        Some(room) if visible && unlocked_rooms[room_index(room)] => WorkshopSelection::Room(room),
        _ => WorkshopSelection::Floor,
    }
}

impl Render for WorkshopPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut nav = div().flex().flex_wrap().items_center().gap_5();
        for (selection, id, label, icon, index) in [
            (
                WorkshopSelection::Floor,
                "workshop-floor",
                labels::FLOOR,
                IconName::FileText,
                None,
            ),
            (
                WorkshopSelection::Room(WorkshopRoom::Stages),
                "workshop-stages",
                labels::STAGES,
                IconName::Network,
                Some(0),
            ),
            (
                WorkshopSelection::Room(WorkshopRoom::Tasks),
                "workshop-tasks",
                labels::TASKS,
                IconName::Cpu,
                Some(1),
            ),
            (
                WorkshopSelection::Room(WorkshopRoom::Publication),
                "workshop-publication",
                labels::PUBLICATION,
                IconName::ArrowUp,
                Some(2),
            ),
            (
                WorkshopSelection::Room(WorkshopRoom::Context),
                "workshop-context",
                labels::CONTEXT,
                IconName::BookOpen,
                Some(3),
            ),
            (
                WorkshopSelection::Room(WorkshopRoom::Terrain),
                "workshop-terrain",
                labels::TERRAIN,
                IconName::HardDrive,
                Some(4),
            ),
        ] {
            let selected = self.selection == selection;
            let enabled = index.is_none_or(|index| self.visible && self.unlocked_rooms[index]);
            let button = Button::new(id)
                .label(label)
                .icon(icon)
                .ghost()
                .disabled(!enabled)
                .on_click(cx.listener(move |page, _, _, cx| page.select(selection, cx)));
            nav = nav.child(
                div()
                    .px_2()
                    .pb_2()
                    .when(selected, |tab| tab.border_b_2().border_color(cx.theme().primary))
                    .child(button),
            );
        }
        let body = self.selected_body(window, cx);
        let toolbar = self.flyover_toolbar(cx);
        let flyover = self.render_flyover(window, cx);
        div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .gap(px(28.0))
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_3()
                    .pb_2()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(
                        Button::new("workshop-dashboard")
                            .label(labels::DASHBOARD)
                            .icon(IconName::ChevronLeft)
                            .link()
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(WorkshopPageEvent::OpenDashboard))),
                    )
                    .child(theme::page_heading(labels::TITLE))
                    .child(div().flex_1())
                    .child(toolbar),
            )
            .child(nav)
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
                    .overflow_y_scroll()
                    .child(body),
            )
            .children(flyover)
    }
}

impl WorkshopPage {
    fn selected_body(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let room = match self.selection {
            WorkshopSelection::Floor => None,
            WorkshopSelection::Room(room) => Some(room),
        };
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
                            cx.emit(WorkshopPageEvent::CallResearcher {
                                room: page.researcher_room(),
                            });
                        })),
                );
        }
        if let Some(room) = room {
            if !self.unlocked_rooms[room_index(room)] {
                return div().child(labels::ROOM_LOCKED);
            }
            return rooms::render(room, self, window, cx);
        }
        self.render_floor(window, cx)
    }

    fn researcher_room(&self) -> WorkshopRoom {
        match self.selection {
            WorkshopSelection::Floor => WorkshopRoom::Stages,
            WorkshopSelection::Room(room) => room,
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

fn researcher_offer(room: WorkshopRoom) -> &'static str {
    match room {
        WorkshopRoom::Stages => labels::RESEARCHER_STAGES,
        WorkshopRoom::Tasks => labels::RESEARCHER_TASKS,
        WorkshopRoom::Publication => labels::RESEARCHER_PUBLICATION,
        WorkshopRoom::Context => labels::RESEARCHER_CONTEXT,
        WorkshopRoom::Terrain => labels::RESEARCHER_TERRAIN,
    }
}
