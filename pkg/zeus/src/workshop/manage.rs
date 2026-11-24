//! The Workshop's Manage tab: one researcher's conversation at a time, its suggestions in the strip above it.

use corv::DiscussSessionId;
use gpui::{
    Context, Div, Entity, InteractiveElement as _, ParentElement as _, StatefulInteractiveElement as _, Styled as _,
    Subscription, Task, Window, div, px,
};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, button::ButtonVariants as _};

use crate::application::shell::services::DomainServices;
use crate::chat::EmbeddedChatInputs;
use crate::chat::{ChatPage, ChatPageEvent};
use crate::components::layout;
use hades::user::{Researcher, WorkshopRoom};
use hades::utils::events::YachBroadcast;
use hades::workshop::{
    ListWorkshopSuggestionsInput, OpenResearcherSessionInput, SuggestionKind, SuggestionRow, SuggestionState,
    dispatch_list_workshop_suggestions, dispatch_open_researcher_session,
};
use {crate::components::Button, crate::labels::workshop as labels};
use {
    crate::components::frame::TabIcon, crate::components::frame::icon_segment, crate::components::frame::tab_group,
    crate::components::frame::tab_segment,
};

use super::{WorkshopPage, WorkshopPageEvent, lock_icon, room_index};

/// The researchers Manage switches between, one per Workshop colour, in tab order.
const RESEARCHERS: [(Researcher, &str); 3] = [
    (Researcher::Phases, "workshop-manage-phases"),
    (Researcher::Context, "workshop-manage-context"),
    (Researcher::Machines, "workshop-manage-machines"),
];

/// The slot a room's researcher keeps its session, chat and error in: its home room's index.
fn researcher_index(room: WorkshopRoom) -> usize {
    room_index(room.researcher().home_room())
}

/// One researcher's bound conversation.
struct Bound {
    id: DiscussSessionId,
    chat: Entity<ChatPage>,
    _events: Subscription,
}

pub(super) struct Manage {
    domains: Option<DomainServices>,
    chat_inputs: Option<EmbeddedChatInputs>,
    /// The researcher shown; follows the last room the user was in.
    pub(super) room: WorkshopRoom,
    sessions: [Option<DiscussSessionId>; 5],
    chats: [Option<Bound>; 5],
    opening: [bool; 5],
    errors: [Option<String>; 5],
    suggestions: Option<Result<Vec<SuggestionRow>, ()>>,
    generation: u64,
    loading: bool,
    dirty: bool,
    /// The Unlock all request is on its way to Sonya.
    pub(super) unlocking: bool,
    _watch: Option<Task<()>>,
}

impl Manage {
    pub(super) fn new(
        domains: Option<DomainServices>,
        chat_inputs: Option<EmbeddedChatInputs>,
        cx: &mut Context<WorkshopPage>,
    ) -> Self {
        let watch = domains.as_ref().map(|domains| {
            let mut events = domains.subscribe();
            cx.spawn(async move |weak, cx| {
                loop {
                    match events.recv().await {
                        Ok(YachBroadcast::Workshop(_)) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                            if weak
                                .update(cx, |page, cx| page.refresh_suggestions(cx))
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
        Self {
            domains,
            chat_inputs,
            room: WorkshopRoom::Stages,
            sessions: Default::default(),
            chats: Default::default(),
            opening: [false; 5],
            errors: Default::default(),
            suggestions: None,
            generation: 0,
            loading: false,
            dirty: false,
            unlocking: false,
            _watch: watch,
        }
    }
}

fn researcher_label(researcher: Researcher) -> &'static str {
    match researcher {
        Researcher::Phases => labels::PHASES,
        Researcher::Context => labels::CONTEXT,
        Researcher::Machines => labels::MACHINES,
    }
}

fn researcher_role(researcher: Researcher) -> TabIcon {
    match researcher {
        Researcher::Phases => TabIcon::Changes,
        Researcher::Context => TabIcon::Context,
        Researcher::Machines => TabIcon::Machines,
    }
}

impl WorkshopPage {
    /// A researcher is open once any room it serves is unlocked.
    fn researcher_unlocked(&self, researcher: Researcher) -> bool {
        [
            WorkshopRoom::Stages,
            WorkshopRoom::Tasks,
            WorkshopRoom::Publication,
            WorkshopRoom::Context,
            WorkshopRoom::Terrain,
        ]
        .into_iter()
        .any(|room| room.researcher() == researcher && self.unlocked_rooms[room_index(room)])
    }

    /// Shows Manage on `room`'s researcher, opening its reserved session if it is not bound yet.
    pub(super) fn open_manage(&mut self, room: WorkshopRoom, cx: &mut Context<Self>) {
        self.manage.room = room;
        self.select(super::WorkshopDestination::Manage, cx);
        self.ensure_researcher(room, cx);
        self.refresh_suggestions(cx);
    }

    /// Opens the room's reserved researcher session once; the chat binds on the next render.
    /// A shown error stops further attempts until Retry clears it.
    pub(super) fn ensure_researcher(&mut self, room: WorkshopRoom, cx: &mut Context<Self>) {
        let researcher = room.researcher();
        let room = researcher.home_room();
        let index = room_index(room);
        if self.manage.sessions[index].is_some()
            || self.manage.opening[index]
            || self.manage.errors[index].is_some()
            || !self.researcher_unlocked(researcher)
        {
            return;
        }
        let Some(domains) = self.manage.domains.clone() else {
            self.manage.errors[index] = Some(labels::FLYOVER_SEND_UNAVAILABLE.to_owned());
            return;
        };
        self.manage.opening[index] = true;
        self.manage.errors[index] = None;
        let requests = domains.requests.clone();
        let task = domains.runtime.spawn(async move {
            let output = dispatch_open_researcher_session(&requests, OpenResearcherSessionInput { room })
                .await
                .map_err(|error| error.to_string())?;
            output
                .session
                .session_id
                .parse::<DiscussSessionId>()
                .map_err(|_| labels::DISPATCH.to_owned())
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await.unwrap_or_else(|error| Err(error.to_string()));
            let _ = weak.update(cx, |page, cx| {
                page.manage.opening[index] = false;
                match result {
                    Ok(id) => page.manage.sessions[index] = Some(id),
                    Err(error) => page.manage.errors[index] = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn refresh_suggestions(&mut self, cx: &mut Context<Self>) {
        if !self.active || self.selection != super::WorkshopDestination::Manage {
            return;
        }
        if self.manage.loading {
            self.manage.dirty = true;
            return;
        }
        let Some(domains) = self.manage.domains.clone() else {
            self.manage.suggestions = Some(Err(()));
            cx.notify();
            return;
        };
        self.manage.generation = self.manage.generation.wrapping_add(1);
        self.manage.loading = true;
        self.manage.dirty = false;
        let generation = self.manage.generation;
        let requests = domains.requests.clone();
        let task = domains.runtime.spawn(async move {
            dispatch_list_workshop_suggestions(&requests, ListWorkshopSuggestionsInput {})
                .await
                .map(|output| output.suggestions)
                .map_err(|_| ())
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await.unwrap_or(Err(()));
            let _ = weak.update(cx, |page, cx| {
                if page.manage.generation != generation {
                    return;
                }
                page.manage.loading = false;
                if page.manage.dirty {
                    page.refresh_suggestions(cx);
                } else {
                    page.manage.suggestions = Some(result);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Asks the app-level Sonya to unlock every room.
    pub(super) fn unlock_all_rooms(&mut self, cx: &mut Context<Self>) {
        if self.manage.unlocking {
            return;
        }
        self.manage.unlocking = true;
        cx.emit(WorkshopPageEvent::SendSonyaMessage {
            text: labels::UNLOCK_ALL_REQUEST.to_owned(),
        });
        cx.notify();
    }

    /// The shell's result for a message sent on the Workshop's behalf.
    pub(crate) fn workshop_send_finished(
        &mut self,
        room: Option<WorkshopRoom>,
        result: Result<(), String>,
        cx: &mut Context<Self>,
    ) {
        self.stages_send_finished(room, &result);
        match room {
            None => {
                self.manage.unlocking = false;
                if let Err(error) = result {
                    self.researcher_error = Some(error);
                }
            }
            Some(room) => {
                if let Err(error) = result {
                    self.manage.errors[researcher_index(room)] = Some(error);
                }
            }
        }
        cx.notify();
    }

    /// Binds the selected researcher's chat when its session is known and nothing, or another session, is bound.
    fn bind_researcher_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Entity<ChatPage>> {
        let index = researcher_index(self.manage.room);
        let id = self.manage.sessions[index]?;
        if let Some(bound) = &self.manage.chats[index]
            && bound.id == id
        {
            return Some(bound.chat.clone());
        }
        let (inputs, domains) = (self.manage.chat_inputs.clone()?, self.manage.domains.clone()?);
        let chat = inputs.bind(id, &domains, window, cx);
        let events = cx.subscribe(&chat, |_, _, event: &ChatPageEvent, cx| {
            cx.emit(WorkshopPageEvent::Chat(event.clone()));
        });
        self.manage.chats[index] = Some(Bound {
            id,
            chat: chat.clone(),
            _events: events,
        });
        Some(chat)
    }

    pub(super) fn render_manage(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let room = self.manage.room;
        let researcher = room.researcher();
        let index = researcher_index(room);
        self.ensure_researcher(room, cx);
        if self.manage.suggestions.is_none() && !self.manage.loading {
            self.refresh_suggestions(cx);
        }
        let mut researchers = tab_group(cx);
        for (position, (candidate, id)) in RESEARCHERS.into_iter().enumerate() {
            let enabled = self.researcher_unlocked(candidate);
            let label = researcher_label(candidate);
            let selected = candidate == researcher;
            let segment = if enabled {
                tab_segment(id, label, researcher_role(candidate), true, selected, position == 0, cx).on_click(
                    cx.listener(move |page, _, _, cx| {
                        if page.manage.room.researcher() != candidate {
                            page.open_manage(candidate.home_room(), cx);
                        }
                    }),
                )
            } else {
                icon_segment(
                    id,
                    label,
                    lock_icon(),
                    researcher_role(candidate),
                    false,
                    false,
                    position == 0,
                    cx,
                )
            };
            researchers = researchers.child(segment);
        }
        let strip = self.suggestion_strip(room, cx);
        let chat = self.bind_researcher_chat(window, cx);
        let body = if !self.researcher_unlocked(researcher) {
            div().child(labels::ROOM_LOCKED)
        } else if let Some(chat) = chat {
            div().flex_1().min_h_0().child(chat)
        } else if let Some(error) = self.manage.errors[index].clone() {
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(div().text_color(cx.theme().danger).child(error))
                .child(
                    Button::new("workshop-manage-retry")
                        .label(labels::MANAGE_RETRY)
                        .ghost()
                        .on_click(cx.listener(move |page, _, _, cx| {
                            page.manage.errors[index] = None;
                            page.ensure_researcher(room, cx);
                        })),
                )
        } else {
            div().child(layout::loading_line(labels::MANAGE_OPENING, cx))
        };
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(div().h(px(32.0)).flex().mb_3().child(researchers))
            .child(strip)
            .child(body)
    }

    /// The researcher's open suggestions, in the strip where project Manage keeps its project values.
    fn suggestion_strip(&self, room: WorkshopRoom, cx: &mut Context<Self>) -> Div {
        let strip = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .pb_3()
            .mb_3()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .text_size(px(12.0))
                    .text_color(cx.theme().muted_foreground)
                    .child(labels::FLYOVER_SUGGESTIONS),
            );
        let rows: Vec<SuggestionRow> = match &self.manage.suggestions {
            None => return strip.child(layout::loading_line(labels::FLYOVER_LOADING, cx)),
            Some(Err(())) => return strip.child(labels::FLYOVER_UNAVAILABLE),
            Some(Ok(rows)) => rows
                .iter()
                .filter(|row| row.room.researcher() == room.researcher() && row.state == SuggestionState::Open)
                .cloned()
                .collect(),
        };
        if rows.is_empty() {
            return strip.child(
                div()
                    .text_size(px(12.0))
                    .text_color(cx.theme().muted_foreground)
                    .child(labels::FLYOVER_NONE),
            );
        }
        let mut strip = strip;
        for (position, row) in rows.into_iter().enumerate() {
            let id = row.id.clone();
            let objective = row.objective.clone();
            let research = row.kind == SuggestionKind::Research;
            let suggestion_room = row.room;
            strip = strip.child(
                div()
                    .id(("workshop-manage-suggestion", position))
                    .flex()
                    .items_center()
                    .gap_2()
                    .pl_2()
                    .border_1()
                    .border_color(cx.theme().border)
                    .child(row.objective)
                    .child(
                        Button::new(("workshop-manage-suggestion-act", position))
                            .label(if research {
                                labels::FLYOVER_START
                            } else {
                                labels::FLYOVER_DISMISS
                            })
                            .ghost()
                            .small()
                            .disabled(self.data.busy)
                            .on_click(cx.listener(move |page, _, _, cx| {
                                if research {
                                    cx.emit(WorkshopPageEvent::SendResearcherMessage {
                                        room: suggestion_room,
                                        text: objective.clone(),
                                    });
                                }
                                page.dismiss_floor_suggestion(id.clone(), cx);
                            })),
                    ),
            );
        }
        if self.data.dismiss_failed {
            strip = strip.child(
                div()
                    .text_color(cx.theme().danger)
                    .child(labels::FLYOVER_DISMISS_FAILED),
            );
        }
        strip
    }
}
