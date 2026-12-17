//! The Workshop's retained conversations and researcher suggestion strip.

use corv::DiscussSessionId;
use gpui::{
    Context, Div, Entity, InteractiveElement as _, ParentElement as _, Styled as _, Subscription, Window, div, px,
};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, button::ButtonVariants as _};

use super::{Lens, WorkshopPage, WorkshopPageEvent, room_index};
use crate::application::shell::services::DomainServices;
use crate::chat::EmbeddedChatInputs;
use crate::chat::{ChatPage, ChatPageEvent};
use crate::components::layout;
use crate::components::project_store::ProjectStore;
use hades::project::{EnsureMode, EnsureSonyaScopeSessionInput, SonyaScope, dispatch_ensure_sonya_scope_session};
use hades::user::WorkshopRoom;
use hades::workshop::{
    ListWorkshopSuggestionsInput, OpenResearcherSessionInput, SuggestionKind, SuggestionRow, SuggestionState,
    dispatch_list_workshop_suggestions, dispatch_open_researcher_session,
};
use hermes::GlobalUnit;
use {crate::components::Button, crate::labels::workshop as labels};

// No researcher uses the Tasks slot: Tasks belongs to the Work researcher.
const APP_CHAT: usize = 1;

/// The slot a room's researcher keeps its session, chat and error in: its home room's index.
fn researcher_index(room: WorkshopRoom) -> usize {
    room_index(room.researcher().home_room())
}

/// One researcher's bound conversation.
struct Bound {
    id: DiscussSessionId,
    chat: Entity<ChatPage>,
    shown: bool,
    _events: Subscription,
    _controls: Subscription,
}

pub(super) struct Manage {
    domains: Option<DomainServices>,
    chat_inputs: Option<EmbeddedChatInputs>,
    full_chat_inputs: Option<EmbeddedChatInputs>,
    /// The researcher shown in the open rail.
    pub(super) room: WorkshopRoom,
    sessions: [Option<DiscussSessionId>; 5],
    chats: [Option<Bound>; 5],
    opening: [bool; 5],
    errors: [Option<String>; 5],
    suggestions: Option<Result<Vec<SuggestionRow>, ()>>,
    generation: u64,
    loading: bool,
    dirty: bool,
    _watch: Option<Subscription>,
}

impl Manage {
    /// The chat inputs the researchers' conversations use, including the Discuss bridge.
    pub(super) fn chat_inputs(&self) -> Option<&EmbeddedChatInputs> {
        self.chat_inputs.as_ref()
    }

    pub(super) fn new(
        domains: Option<DomainServices>,
        chat_inputs: Option<EmbeddedChatInputs>,
        cx: &mut Context<WorkshopPage>,
    ) -> Self {
        let watch = ProjectStore::watch_global(GlobalUnit::Workshop, cx, |page: &mut WorkshopPage, cx| {
            page.refresh_suggestions(cx)
        });
        Self {
            domains,
            chat_inputs,
            full_chat_inputs: None,
            room: WorkshopRoom::Stages,
            sessions: Default::default(),
            chats: Default::default(),
            opening: [false; 5],
            errors: Default::default(),
            suggestions: None,
            generation: 0,
            loading: false,
            dirty: false,
            _watch: watch,
        }
    }
}

impl WorkshopPage {
    /// The conversation currently visible in the Workshop workspace.
    pub(crate) fn active_chat(&self) -> Option<Entity<ChatPage>> {
        let lens = self.selection.lens();
        let index = if lens == Lens::App {
            (self.shown && self.sonya_open).then_some(APP_CHAT)
        } else {
            (self.shown && self.visible && self.researcher_open).then_some(researcher_index(lens.researcher()))
        }?;
        self.manage.chats[index]
            .as_ref()
            .map(|bound| bound.chat.clone())
    }

    pub(crate) fn set_shown(&mut self, shown: bool, cx: &mut Context<Self>) {
        self.shown = shown;
        self.reconcile_chat_visibility(cx);
    }

    pub(super) fn reconcile_chat_visibility(&mut self, cx: &mut Context<Self>) {
        let lens = self.selection.lens();
        let selected = if lens == Lens::App {
            (self.shown && self.sonya_open).then_some(APP_CHAT)
        } else {
            (self.shown && self.visible && self.researcher_open).then_some(researcher_index(lens.researcher()))
        };
        for (index, bound) in self.manage.chats.iter_mut().enumerate() {
            if let Some(bound) = bound {
                let shown = selected == Some(index);
                if bound.shown != shown {
                    bound.shown = shown;
                    bound
                        .chat
                        .update(cx, |chat, cx| chat.set_workspace_shown(shown, cx));
                }
            }
        }
    }

    pub(crate) fn set_full_chat_inputs(&mut self, inputs: Option<EmbeddedChatInputs>) {
        self.manage.full_chat_inputs = inputs;
    }

    /// Opens the room's reserved researcher session once; the chat binds on the next render.
    /// A shown error stops further attempts until Retry clears it.
    pub(super) fn ensure_researcher(&mut self, room: WorkshopRoom, cx: &mut Context<Self>) {
        let researcher = room.researcher();
        let room = researcher.home_room();
        let index = room_index(room);
        if self.manage.sessions[index].is_some() || self.manage.opening[index] || self.manage.errors[index].is_some() {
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
        if !self.active || !self.researcher_open || self.selection.lens() == Lens::App {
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
        let store = domains.store.clone();
        let task = domains.runtime.spawn(async move {
            store
                .query_global(GlobalUnit::Workshop, "suggestions", |requests| async move {
                    dispatch_list_workshop_suggestions(&requests, ListWorkshopSuggestionsInput {}).await
                })
                .await
                .map(|output| output.suggestions.clone())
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
    fn bind_researcher_chat(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<ChatPage>> {
        let id = self.manage.sessions[index]?;
        let inputs = if self.researcher_full {
            self.manage.full_chat_inputs.as_ref()
        } else {
            self.manage.chat_inputs.as_ref()
        }?;
        if let Some(bound) = &self.manage.chats[index]
            && bound.id == id
        {
            let chat = bound.chat.clone();
            let (reading, scope) = (inputs.reading.clone(), inputs.reading_scope);
            chat.update(cx, |chat, cx| chat.set_hosted_reading(reading, scope, cx));
            return Some(chat);
        }
        let domains = self.manage.domains.clone()?;
        let chat = inputs.bind(id, &domains, window, cx);
        chat.update(cx, |chat, _| chat.use_hosted_info_bar());
        let controls = cx.observe(&chat, |_, _, cx| cx.notify());
        let events = cx.subscribe(&chat, |_, _, event: &ChatPageEvent, cx| {
            cx.emit(WorkshopPageEvent::Chat(event.clone()));
        });
        let previous = self.manage.chats[index].replace(Bound {
            id,
            chat: chat.clone(),
            shown: false,
            _events: events,
            _controls: controls,
        });
        let weak = cx.weak_entity();
        cx.defer(move |cx| {
            if let Some(previous) = previous {
                previous
                    .chat
                    .update(cx, |chat, cx| chat.set_workspace_shown(false, cx));
            }
            let _ = weak.update(cx, |page, cx| {
                page.reconcile_chat_visibility(cx);
                cx.notify();
            });
        });
        Some(chat)
    }

    pub(super) fn chat_controls(&self, lens: Lens, window: &mut Window, cx: &mut Context<Self>) -> Option<Div> {
        let index = if lens == Lens::App {
            APP_CHAT
        } else {
            researcher_index(lens.researcher())
        };
        self.manage.chats[index]
            .as_ref()?
            .chat
            .update(cx, |chat, cx| chat.hosted_session_controls(window, cx))
    }

    pub(super) fn chat_reading_toggle(&self, lens: Lens, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let index = if lens == Lens::App {
            APP_CHAT
        } else {
            researcher_index(lens.researcher())
        };
        self.manage.chats[index]
            .as_ref()?
            .chat
            .update(cx, |chat, cx| chat.hosted_reading_toggle(cx))
    }

    pub(super) fn render_manage(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let room = self.manage.room;
        let index = researcher_index(room);
        self.ensure_researcher(room, cx);
        if self.manage.suggestions.is_none() && !self.manage.loading {
            self.refresh_suggestions(cx);
        }
        let strip = self.suggestion_strip(room, cx);
        let chat = self.bind_researcher_chat(index, window, cx);
        let body = if let Some(chat) = chat {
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
            .child(strip)
            .child(body)
    }

    pub(super) fn render_app_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        if self.manage.domains.is_none() || self.manage.chat_inputs.is_none() {
            return div().child(labels::FLYOVER_SEND_UNAVAILABLE);
        }
        if let Some(chat) = self.bind_researcher_chat(APP_CHAT, window, cx) {
            return div().flex().flex_col().flex_1().min_h_0().child(chat);
        }
        if let Some(error) = self.manage.errors[APP_CHAT].clone() {
            return div().child(error).child(
                Button::new("workshop-app-chat-retry")
                    .ghost()
                    .label(labels::MANAGE_RETRY)
                    .on_click(cx.listener(|page, _, _, cx| {
                        page.manage.errors[APP_CHAT] = None;
                        cx.notify();
                    })),
            );
        }
        if !self.manage.opening[APP_CHAT]
            && self.manage.sessions[APP_CHAT].is_none()
            && let Some(domains) = self.manage.domains.clone()
        {
            self.manage.opening[APP_CHAT] = true;
            let provider = self.app_provider.clone();
            let task = domains.runtime.clone().spawn(async move {
                let project = hades::project::ensure_sonya_project(&domains.roots)
                    .await
                    .map_err(|error| error.to_string())?;
                let provider = hades::project::project_sonya_provider(domains.roots.data_dir(), &project.id)
                    .await
                    .map_err(|error| error.to_string())?
                    .or(provider)
                    .ok_or_else(|| labels::FLYOVER_SEND_UNAVAILABLE.to_owned())?;
                dispatch_ensure_sonya_scope_session(
                    &domains.requests,
                    EnsureSonyaScopeSessionInput {
                        scope: SonyaScope::Application,
                        mode: EnsureMode::Launch,
                        provider,
                        tooling: Default::default(),
                    },
                )
                .await
                .map(|output| output.session_id)
                .map_err(|error| error.to_string())
            });
            cx.spawn(async move |weak, cx| {
                let result = task.await.unwrap_or_else(|error| Err(error.to_string()));
                let _ = weak.update(cx, |page, cx| {
                    page.manage.opening[APP_CHAT] = false;
                    match result {
                        Ok(id) => page.manage.sessions[APP_CHAT] = Some(id),
                        Err(error) => page.manage.errors[APP_CHAT] = Some(error),
                    }
                    cx.notify();
                });
            })
            .detach();
        }
        div().child(layout::loading_line(labels::APP_CHAT_OPENING, cx))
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
            return div();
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
