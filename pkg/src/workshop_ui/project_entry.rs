use gpui::{Context, EventEmitter, IntoElement, ParentElement as _, Render, Styled as _, Task, Window, div};
use gpui_kit::component::{Disableable as _, button::ButtonVariants as _};

use crate::application_ui::{components::Button, labels::workshop as labels, shell::services::DomainServices, theme};
use crate::user::{UserState, WorkshopRoom};
use crate::utils::events::YachBroadcast;
use crate::workshop::{
    CopyWorkInput, GetLinkedPublicationPinInput, LinkMode, LinkRow, LinkWorkInput, ListLinkedStageDefinitionsInput,
    ListWorkshopLinksInput, ListWorkshopWorkInput, WorkItemRow, dispatch_get_linked_publication_pin,
    dispatch_list_linked_stage_definitions, dispatch_list_workshop_links, dispatch_list_workshop_work,
};

const ROOMS: [(WorkshopRoom, &str, &str); 5] = [
    (WorkshopRoom::Stages, "stages", labels::STAGES),
    (WorkshopRoom::Tasks, "tasks", labels::TASKS),
    (WorkshopRoom::Publication, "publication", labels::PUBLICATION),
    (WorkshopRoom::Context, "context", labels::CONTEXT),
    (WorkshopRoom::Terrain, "terrain", labels::TERRAIN),
];

pub(crate) enum ProjectEntryEvent {
    CallResearcher { room: WorkshopRoom },
}

type RoomLinks = Vec<(WorkshopRoom, Vec<LinkRow>)>;
type AppliedWork = (Result<usize, ()>, Result<Option<(String, i64)>, ()>);

pub(crate) struct ProjectEntry {
    project_id: String,
    project_name: String,
    domains: DomainServices,
    user: Option<UserState>,
    links: Option<Result<RoomLinks, ()>>,
    applied: Option<AppliedWork>,
    work: Option<Result<Vec<WorkItemRow>, ()>>,
    selected_room: Option<WorkshopRoom>,
    selected: Option<(String, i64)>,
    busy: bool,
    failed: bool,
    compact_empty: bool,
    expanded_empty: bool,
    generation: u64,
    _watch: Task<()>,
}

impl EventEmitter<ProjectEntryEvent> for ProjectEntry {}

impl ProjectEntry {
    pub(crate) fn new(project_id: String, domains: DomainServices, cx: &mut Context<Self>) -> Self {
        let mut events = domains.subscribe();
        let watch = cx.spawn(async move |weak, cx| {
            loop {
                match events.recv().await {
                    Ok(YachBroadcast::Workshop(_)) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                        if weak.update(cx, |view, cx| view.refresh(cx)).is_err() {
                            break;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    _ => {}
                }
            }
        });
        let mut view = Self {
            project_id,
            project_name: String::new(),
            domains,
            user: None,
            links: None,
            applied: None,
            work: None,
            selected_room: None,
            selected: None,
            busy: false,
            failed: false,
            compact_empty: false,
            expanded_empty: false,
            generation: 0,
            _watch: watch,
        };
        view.refresh(cx);
        view
    }

    pub(crate) fn set_context(&mut self, name: String, user: Option<UserState>, cx: &mut Context<Self>) {
        if self.project_name == name && self.user == user {
            return;
        }
        self.project_name = name;
        self.user = user;
        cx.notify();
    }

    pub(crate) fn set_compact_empty(&mut self, compact: bool, cx: &mut Context<Self>) {
        if self.compact_empty != compact {
            self.compact_empty = compact;
            cx.notify();
        }
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        let requests = self.domains.requests.clone();
        let project_id = self.project_id.clone();
        let task = self.domains.runtime.spawn(async move {
            let stages = dispatch_list_linked_stage_definitions(
                &requests,
                ListLinkedStageDefinitionsInput {
                    project_id: project_id.clone(),
                },
            )
            .await
            .map(|output| output.definitions.len())
            .map_err(|_| ());
            let publication = dispatch_get_linked_publication_pin(
                &requests,
                GetLinkedPublicationPinInput {
                    project_id: project_id.clone(),
                },
            )
            .await
            .map(|output| {
                output
                    .pin
                    .map(|pin| (pin.work_item_id.to_string(), pin.revision))
            })
            .map_err(|_| ());
            let mut result = Vec::new();
            for (room, _, _) in ROOMS {
                let links = match dispatch_list_workshop_links(
                    &requests,
                    ListWorkshopLinksInput {
                        project_id: Some(project_id.clone()),
                        room: Some(room),
                    },
                )
                .await
                {
                    Ok(output) => output.links,
                    Err(_) => return (Err(()), (stages, publication)),
                };
                result.push((room, links));
            }
            (Ok(result), (stages, publication))
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                if view.generation == generation {
                    match result {
                        Ok((links, applied)) => {
                            view.links = Some(links);
                            view.applied = Some(applied);
                        }
                        Err(_) => {
                            view.links = Some(Err(()));
                            view.applied = Some((Err(()), Err(())));
                        }
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn choose_room(&mut self, room: WorkshopRoom, cx: &mut Context<Self>) {
        self.selected_room = Some(room);
        self.selected = None;
        self.work = None;
        self.failed = false;
        if !self
            .user
            .as_ref()
            .is_some_and(|user| user.workshop_visible() && user.room_unlocked(room))
        {
            cx.notify();
            return;
        }
        let requests = self.domains.requests.clone();
        let task = self.domains.runtime.spawn(async move {
            dispatch_list_workshop_work(&requests, ListWorkshopWorkInput { room: Some(room) })
                .await
                .map(|output| output.items)
                .map_err(|_| ())
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await.unwrap_or(Err(()));
            let _ = weak.update(cx, |view, cx| {
                if view.selected_room == Some(room) {
                    view.work = Some(result);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn submit(&mut self, copy: bool, cx: &mut Context<Self>) {
        let Some((id, revision)) = self.selected.clone() else {
            return;
        };
        let Ok(work_item_id) = id.parse() else {
            self.failed = true;
            cx.notify();
            return;
        };
        let Some(service) = self.domains.workshop.clone() else {
            self.failed = true;
            cx.notify();
            return;
        };
        let project_id = self.project_id.clone();
        self.busy = true;
        self.failed = false;
        let task = self.domains.runtime.spawn(async move {
            if copy {
                service
                    .copy_work(CopyWorkInput {
                        work_item_id,
                        project_id,
                        revision,
                    })
                    .await
                    .map(|_| ())
            } else {
                service
                    .link_work(LinkWorkInput {
                        work_item_id,
                        project_id,
                        revision,
                    })
                    .await
                    .map(|_| ())
            }
        });
        cx.spawn(async move |weak, cx| {
            let ok = matches!(task.await, Ok(Ok(())));
            let _ = weak.update(cx, |view, cx| {
                view.busy = false;
                view.failed = !ok;
                if ok {
                    view.selected = None;
                    view.selected_room = None;
                    view.refresh(cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

impl Render for ProjectEntry {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let empty = matches!(&self.links, Some(Ok(rooms)) if rooms.iter().all(|(_, links)| links.iter().all(|link| link.detached)))
            && matches!(&self.applied, Some((Ok(0), Ok(None))));
        if self.compact_empty && empty && !self.expanded_empty && self.selected_room.is_none() {
            return div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_3()
                .child(theme::ticket_heading(labels::PROJECT_ENTRIES))
                .child(labels::PROJECT_NO_LINKS)
                .child(
                    Button::new("project-workshop-expand")
                        .label(labels::PROJECT_ADD)
                        .ghost()
                        .on_click(cx.listener(|view, _, _, cx| {
                            view.expanded_empty = true;
                            cx.notify();
                        })),
                );
        }
        let mut body = div()
            .flex()
            .flex_col()
            .gap_3()
            .child(theme::ticket_heading(labels::PROJECT_ENTRIES));
        for (index, (room, _, label)) in ROOMS.into_iter().enumerate() {
            let mut section = div().flex().flex_col().gap_2().child(label);
            match &self.links {
                None => section = section.child(labels::FLOOR_LOADING),
                Some(Err(())) => section = section.child(labels::PROJECT_LOAD_FAILED),
                Some(Ok(rooms)) => {
                    if let Some((_, links)) = rooms.iter().find(|(value, _)| *value == room) {
                        if links.iter().all(|link| link.detached) {
                            section = section.child(labels::PROJECT_NO_LINKS);
                        }
                        for link in links.iter().filter(|link| !link.detached) {
                            section = section.child(match link.mode {
                                LinkMode::Linked => labels::ROOM_LINKED,
                                LinkMode::Copied => labels::ROOM_COPIED,
                            });
                            section = section.child(labels::project_link_status(
                                &link.work_item_id,
                                link.last_applied_revision,
                                link.current_revision,
                            ));
                            if let Some(reason) = &link.pending_reason {
                                section = section.child(reason.clone());
                            }
                        }
                    }
                }
            }
            if let Some((stages, publication)) = &self.applied {
                match room {
                    WorkshopRoom::Stages => match stages {
                        Ok(count) => section = section.child(labels::project_stage_count(*count)),
                        Err(()) => section = section.child(labels::PROJECT_APPLIED_UNAVAILABLE),
                    },
                    WorkshopRoom::Publication => match publication {
                        Ok(Some((item, revision))) => {
                            section = section.child(labels::project_publication_pin(item, *revision))
                        }
                        Err(()) => section = section.child(labels::PROJECT_APPLIED_UNAVAILABLE),
                        Ok(None) => {}
                    },
                    _ => {}
                }
            }
            section = section.child(
                Button::new(("project-workshop-add", index))
                    .label(labels::PROJECT_ADD)
                    .outline()
                    .disabled(self.busy || self.project_name.is_empty())
                    .on_click(cx.listener(move |view, _, _, cx| view.choose_room(room, cx))),
            );
            if self.selected_room == Some(room) {
                let visible = self.user.as_ref().is_some_and(UserState::workshop_visible);
                let unlocked = self
                    .user
                    .as_ref()
                    .is_some_and(|user| user.room_unlocked(room));
                if !visible || !unlocked {
                    section = section.child(if visible {
                        labels::ROOM_LOCKED
                    } else {
                        labels::WORKSHOP_LOCKED
                    });
                    let offer = match room {
                        WorkshopRoom::Stages => labels::RESEARCHER_STAGES,
                        WorkshopRoom::Tasks => labels::RESEARCHER_TASKS,
                        WorkshopRoom::Publication => labels::RESEARCHER_PUBLICATION,
                        WorkshopRoom::Context => labels::RESEARCHER_CONTEXT,
                        WorkshopRoom::Terrain => labels::RESEARCHER_TERRAIN,
                    };
                    section = section.child(
                        Button::new(("project-workshop-researcher", index))
                            .label(offer)
                            .on_click(
                                cx.listener(move |_, _, _, cx| cx.emit(ProjectEntryEvent::CallResearcher { room })),
                            ),
                    );
                } else if let Some((item, revision)) = &self.selected {
                    section = section
                        .child(labels::project_confirmation(&self.project_name, item, *revision))
                        .child(
                            Button::new(("project-workshop-link", index))
                                .label(labels::PROJECT_LINK)
                                .disabled(self.busy)
                                .on_click(cx.listener(|view, _, _, cx| view.submit(false, cx))),
                        )
                        .child(
                            Button::new(("project-workshop-copy", index))
                                .label(labels::PROJECT_COPY)
                                .disabled(self.busy)
                                .on_click(cx.listener(|view, _, _, cx| view.submit(true, cx))),
                        );
                } else {
                    section = section.child(labels::PROJECT_SELECT_REVISION);
                    match &self.work {
                        None => section = section.child(labels::FLOOR_LOADING),
                        Some(Err(())) => section = section.child(labels::PROJECT_LOAD_FAILED),
                        Some(Ok(items)) => {
                            if items.is_empty() {
                                section = section.child(labels::PROJECT_NO_WORK);
                            }
                            for (item_index, item) in items.iter().enumerate() {
                                let item_id = item.id.clone();
                                let revision = item.current_revision;
                                section = section.child(
                                    Button::new(("project-workshop-item", item_index))
                                        .label(labels::floor_revision(&item.id, revision))
                                        .outline()
                                        .on_click(cx.listener(move |view, _, _, cx| {
                                            view.selected = Some((item_id.clone(), revision));
                                            cx.notify();
                                        })),
                                );
                            }
                        }
                    }
                }
                section = section.child(
                    Button::new(("project-workshop-cancel", index))
                        .label(labels::PROJECT_CANCEL)
                        .ghost()
                        .disabled(self.busy)
                        .on_click(cx.listener(|view, _, _, cx| {
                            view.selected_room = None;
                            view.selected = None;
                            cx.notify();
                        })),
                );
                if self.failed {
                    section = section.child(labels::PROJECT_WRITE_FAILED);
                }
            }
            body = body.child(section);
        }
        body
    }
}
