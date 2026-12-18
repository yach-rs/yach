//! The chat page header: status pill and session menu, context usage, reading settings and recent conversations.

use corv::{
    DiscussBackgroundWorkKind, DiscussBackgroundWorkStatus, DiscussMcpStatus, DiscussSessionId, DiscussSessionInfo,
    DiscussStreamEvent, DiscussSubagentSurfaceState, DiscussUtilityPayload,
};
use gpui::{
    Anchor, AnyElement, App, Context, Div, IntoElement, ParentElement as _, Stateful, WeakEntity, Window, div,
    prelude::*, px,
};
use std::{cmp::Reverse, collections::HashMap, sync::Arc};

use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Selectable as _, Sizable as _, button::ButtonVariants as _, input::Input,
    popover::Popover, tooltip::Tooltip,
};

use super::{
    ChatPage, ChatPageEvent, SessionListLoad,
    session_details::{ProblemRow, SessionDetails},
    session_title,
};
use hades::ticket::{StageLandingState, Ticket, TicketReadView};
use hermes::{SessionSnapshot, StoredTicket};
use {
    crate::application::theme::ticket_heading,
    crate::chat::view_model::ProblemKind,
    crate::components::Button,
    crate::labels::{chat as labels, debate as debate_labels},
};

/// The project and ticket a saved session works on.
#[derive(Clone)]
pub(in crate::chat) struct SessionLink {
    label: String,
    project_name: String,
    view: Arc<TicketReadView>,
    /// The ticket entry this session runs, or `None` for the ticket's own Sonya conversation.
    entry: Option<usize>,
    /// Whether this is the phase's own session rather than a merge-back recovery session.
    phase_session: bool,
}

impl SessionLink {
    pub(super) fn phase_read_only(&self, session: DiscussSessionId, ticket: Option<&StoredTicket>) -> bool {
        if !self.phase_session {
            return false;
        }
        let Some(ticket) = ticket else { return true };
        if ticket.view.ticket.current_interactive_session() != Some(session) {
            return true;
        }
        let stage_number = ticket.view.ticket.current_stage;
        ticket
            .detail
            .as_ref()
            .and_then(|detail| detail.stages.as_ref())
            .and_then(|stages| {
                stages
                    .iter()
                    .find(|facts| facts.stage_number == stage_number)
            })
            .is_some_and(|facts| matches!(&facts.landing, Some(StageLandingState::Landed { .. })))
    }

    pub(in crate::chat) fn ticket(&self) -> &Ticket {
        &self.view.ticket
    }

    pub(in crate::chat) fn project_name(&self) -> &str {
        &self.project_name
    }

    pub(in crate::chat) fn view(&self) -> &TicketReadView {
        &self.view
    }

    /// Where this session sits on the ticket's track: its own entry, else the ticket's current stage.
    pub(in crate::chat) fn here(&self) -> Option<usize> {
        self.here_in(&self.view)
    }

    /// Resolves the link's stage by number in the current ticket rather than reusing a snapshot index.
    pub(in crate::chat) fn here_in(&self, view: &TicketReadView) -> Option<usize> {
        let stage = match self.entry {
            Some(index) => self.view.ticket.entries.get(index)?.stage_number,
            None => view.ticket.current_stage,
        };
        view.ticket
            .entries
            .iter()
            .position(|entry| entry.stage_number == stage)
    }

    /// The entry index whose gate this session's Approve opens: its own stage, when that is the ticket's
    /// current stage, or the current stage for the ticket's Sonya conversation.
    pub(in crate::chat) fn approvable_entry(&self, view: &TicketReadView) -> Option<usize> {
        let index = self.here_in(view)?;
        (view.ticket.entries[index].stage_number == view.ticket.current_stage).then_some(index)
    }
}

/// Maps phase sessions to their project and ticket.
pub(super) fn session_links(tickets: Vec<StoredTicket>) -> HashMap<DiscussSessionId, SessionLink> {
    let mut links = HashMap::new();
    for ticket in tickets {
        let view = Arc::new(ticket.view);
        let label = labels::session_link(&view.project_name, &view.ticket.title);
        for (index, entry) in view.ticket.entries.iter().enumerate() {
            let recovery = ticket
                .detail
                .as_ref()
                .and_then(|detail| detail.stages.as_ref())
                .and_then(|stages| {
                    stages
                        .iter()
                        .find(|facts| facts.stage_number == entry.stage_number)
                });
            for session in [
                entry.session_id,
                recovery.and_then(|facts| facts.merge_back_session_id),
                recovery.and_then(|facts| facts.merge_back_automated_session_id),
            ]
            .into_iter()
            .flatten()
            {
                links.insert(
                    session,
                    SessionLink {
                        label: label.clone(),
                        project_name: view.project_name.clone(),
                        view: view.clone(),
                        entry: Some(index),
                        phase_session: entry.session_id == Some(session),
                    },
                );
            }
        }
    }
    links
}

// Lucide (ISC license): trash-2.svg, which Kit's default icon set omits.
const LUCIDE_TRASH_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M10 11v6"/><path d="M14 11v6"/><path d="M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6"/><path d="M3 6h18"/><path d="M8 6V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2"/></svg>"##;

// Lucide (ISC license): messages-square.svg.
const LUCIDE_MESSAGES_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M16 10a2 2 0 0 1-2 2H6.828a2 2 0 0 0-1.414.586l-2.202 2.202A.71.71 0 0 1 2 14.286V4a2 2 0 0 1 2-2h10a2 2 0 0 1 2 2z"/><path d="M20 9a2 2 0 0 1 2 2v10.286a.71.71 0 0 1-1.212.502l-2.202-2.202A2 2 0 0 0 17.172 19H10a2 2 0 0 1-2-2v-1"/></svg>"##;

// Phosphor Icons, Copyright (c) 2023 Phosphor Icons, MIT License. Regular-weight menu glyphs.
const PENCIL_SIMPLE: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256" fill="none" stroke="currentColor" stroke-width="16" stroke-linecap="round" stroke-linejoin="round"><path d="M40 168v48h48L216 88a17 17 0 0 0 0-24l-24-24a17 17 0 0 0-24 0L40 168ZM144 64l48 48"/></svg>"##;
const ARROW_COUNTER_CLOCKWISE: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256" fill="none" stroke="currentColor" stroke-width="16" stroke-linecap="round" stroke-linejoin="round"><path d="M24 56v56h56M28 112a88 88 0 1 1 21 75"/></svg>"##;
const TRASH: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256" fill="none" stroke="currentColor" stroke-width="16" stroke-linecap="round" stroke-linejoin="round"><path d="M32 64h192M104 112v64M152 112v64M48 64l8 144a8 8 0 0 0 8 8h128a8 8 0 0 0 8-8l8-144M88 64V40a8 8 0 0 1 8-8h64a8 8 0 0 1 8 8v24"/></svg>"##;

/// Saved sessions, or why they are not listed: still loading (`None`) or a load error.
type SavedSessions = Result<Vec<DiscussSessionInfo>, Option<String>>;

/// The rows shared by the Recent conversations popover and the Resume column: each opens its
/// session, links to its ticket where it has one, and removes it after confirmation.
fn session_list(
    page: &ChatPage,
    sessions: &SavedSessions,
    query: &str,
    has_rooms: bool,
    weak: &WeakEntity<ChatPage>,
    cx: &App,
) -> Div {
    let mut menu = div().flex().flex_col();
    let list = match sessions {
        Err(None) => return menu.child(labels::SESSIONS_LOADING),
        Err(Some(error)) => {
            let retry = weak.clone();
            return menu
                .child(labels::SESSION_LIST_FAILED)
                .child(error.clone())
                .child(
                    Button::new("chat-sessions-retry")
                        .label(labels::RETRY_SESSIONS)
                        .on_click(move |_, _, cx| {
                            let _ = retry.update(cx, |this, cx| this.load_sessions(cx));
                        }),
                );
        }
        Ok(list) if list.is_empty() => {
            return if has_rooms {
                menu
            } else {
                menu.child(labels::NO_SAVED_SESSIONS)
            };
        }
        Ok(list) => list,
    };
    let query = query.trim().to_lowercase();
    let mut list: Vec<_> = list
        .iter()
        .filter(|session| {
            let id = session.discuss_session_id;
            !page.archived_sessions.contains(&id)
                && (query.is_empty()
                    || session_title(session).to_lowercase().contains(&query)
                    || page
                        .session_links
                        .get(&id)
                        .is_some_and(|link| link.project_name.to_lowercase().contains(&query))
                    || page
                        .project_links
                        .get(&id)
                        .is_some_and(|(_, name)| name.to_lowercase().contains(&query)))
        })
        .collect();
    if list.is_empty() {
        return if has_rooms {
            menu
        } else {
            menu.child(labels::SESSION_NO_MATCHES)
        };
    }
    list.sort_by_key(|session| Reverse(session.last_interaction_at));
    let snapshot = page.bridge.snapshot().ok();
    let theme = cx.theme();
    let (accent, border, muted) = (theme.accent, theme.border, theme.muted_foreground);
    for session in list {
        let id = session.discuss_session_id;
        let open = weak.clone();
        let remove = weak.clone();
        let mut text = div()
            .flex()
            .flex_col()
            .gap_1()
            .min_w_0()
            .child(div().truncate().child(session_title(session).to_owned()));
        if let Some(link) = page.session_links.get(&id).cloned() {
            let jump = weak.clone();
            text = text.child(
                div()
                    .id(labels::session_link_id(id))
                    .text_size(px(12.0))
                    .text_color(muted)
                    .truncate()
                    .hover(|style| style.underline())
                    .child(link.label.clone())
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        let _ = jump.update(cx, |this, cx| {
                            this.session_menu_open = false;
                            cx.emit(ChatPageEvent::OpenTicket(Box::new(link.view.ticket.clone())));
                        });
                    }),
            );
        } else if let Some((_, name)) = page.project_links.get(&id) {
            text = text.child(
                div()
                    .text_size(px(12.0))
                    .text_color(muted)
                    .child(name.clone()),
            );
        }
        if let Some(at) = session.last_interaction_at {
            text = text.child(
                div()
                    .text_size(px(12.0))
                    .text_color(muted)
                    .child(labels::session_relative_time(at)),
            );
        }
        let live = snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.sessions.iter().find(|item| item.id == id));
        let status = live
            .and_then(|item| {
                if !item.pending.is_empty() {
                    Some((theme.yellow, labels::STATUS_DECISION))
                } else if item.turn_active {
                    Some((theme.cyan, labels::STATUS_WORKING))
                } else if item.live_subagents() > 0 {
                    Some((theme.magenta, labels::STATUS_SUBAGENTS))
                } else {
                    None
                }
            })
            .or_else(|| (live.is_none() && session.active_turn).then_some((theme.cyan, labels::STATUS_WORKING)));
        menu = menu.child(
            div()
                .id(labels::session_button_id(id))
                .flex()
                .items_center()
                .gap_2()
                .px_2()
                .py_2()
                .border_b_1()
                .border_color(border)
                .cursor_pointer()
                .hover(move |style| style.bg(accent))
                .children(status.map(|(color, label)| {
                    div()
                        .id(labels::session_status_id(id))
                        .size(px(8.0))
                        .rounded_full()
                        .bg(color)
                        .tooltip(move |window, cx| Tooltip::new(label).build(window, cx))
                }))
                .child(text.flex_1())
                .children(page.can_remove_session(id).then(|| {
                    Button::new(labels::session_remove_id(id))
                        .ghost()
                        .small()
                        .icon(Icon::default().data(LUCIDE_TRASH_SVG))
                        .tooltip(labels::REMOVE_SESSION)
                        .on_click(move |_, window, cx| {
                            cx.stop_propagation();
                            let _ = remove.update(cx, |this, cx| {
                                this.session_menu_open = false;
                                this.open_remove_confirmation(id, window, cx);
                            });
                        })
                }))
                .on_click(move |_, window, cx| {
                    let _ = open.update(cx, |this, cx| {
                        this.session_menu_open = false;
                        this.open_existing_session(id, window, cx);
                        cx.notify();
                    });
                }),
        );
    }
    menu
}

/// The pieces of the session's state shared by the embedded controls and the about bar.
struct SessionParts {
    dot: Div,
    text: String,
    mark: Option<Icon>,
    tooltip: String,
    details: SessionDetails,
    context: Option<AnyElement>,
}

/// What the header status reports for the bound session.
#[derive(Clone, Copy)]
enum HeaderStatus {
    Working,
    /// Only subagents are working; the primary agent's turn has ended.
    Subagents(usize),
    Idle,
    Connecting,
    Decision,
    Disconnected,
}

/// A left-aligned row in the ⋯ menu; the caller attaches its click handler.
fn menu_item(id: &'static str, label: &'static str, icon: &'static [u8], cx: &App) -> Stateful<Div> {
    let hover = cx.theme().accent;
    div()
        .id(id)
        .flex()
        .items_center()
        .gap_2()
        .w_full()
        .min_h(px(32.0))
        .px_2()
        .rounded(px(2.0))
        .cursor_pointer()
        .hover(move |style| style.bg(hover))
        .text_color(cx.theme().muted_foreground)
        .child(
            div()
                .w(px(16.0))
                .flex_none()
                .child(Icon::default().data(icon).with_size(px(16.0))),
        )
        .child(label)
}

impl ChatPage {
    pub(in crate::chat) fn follow_reading(
        mut receiver: tokio::sync::watch::Receiver<super::AssistantReadingSettings>,
        cx: &mut Context<Self>,
    ) -> gpui::Task<()> {
        cx.spawn(async move |weak, app| {
            while receiver.changed().await.is_ok() {
                let settings = receiver.borrow_and_update().clone();
                if weak
                    .update(app, |page, cx| page.apply_reading(settings, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
    }

    fn apply_reading(&mut self, settings: super::AssistantReadingSettings, cx: &mut Context<Self>) {
        self.surface.assistant_reading = settings.clone();
        for composer in self.composers.values() {
            composer
                .view
                .update(cx, |view, cx| view.update_settings(settings.clone(), cx));
        }
        cx.notify();
    }

    /// The page title; clicking a session's title edits its name in place (Enter saves, Escape cancels).
    pub(super) fn render_title(
        &mut self,
        session: Option<DiscussSessionId>,
        title: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(id) = session else {
            return ticket_heading(title).into_any_element();
        };
        if self.rename_open {
            let input = self.rename_input(id, window, cx);
            input.update(cx, |state, cx| state.focus(window, cx));
            return div()
                .w(px(360.0))
                .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                    if event.keystroke.key == "escape" {
                        this.rename_open = false;
                        cx.stop_propagation();
                        cx.notify();
                    }
                }))
                .child(
                    Input::new(&input)
                        .focus_bordered(false)
                        .aria_label(labels::RENAME_SESSION),
                )
                .into_any_element();
        }
        div()
            .id("chat-session-title")
            .cursor_pointer()
            .tooltip(|window, cx| Tooltip::new(labels::RENAME_SESSION).build(window, cx))
            .child(ticket_heading(title))
            .on_click(cx.listener(|this, _, _, cx| {
                this.rename_open = true;
                this.rename_input_session = None;
                cx.notify();
            }))
            .into_any_element()
    }

    /// The existing filtered list is the sole source for conversations.
    fn saved_sessions(&self) -> SavedSessions {
        match &self.sessions {
            SessionListLoad::Loading => Err(None),
            SessionListLoad::Failed(error) => Err(Some(error.to_string())),
            SessionListLoad::Ready(sessions) => Ok(sessions
                .iter()
                .filter(|session| !self.archived_sessions.contains(&session.discuss_session_id))
                .cloned()
                .collect()),
        }
    }

    /// Recent conversations in the header: a popover listing saved sessions.
    pub(super) fn render_sessions(&self, cx: &mut Context<Self>) -> AnyElement {
        let weak = cx.weak_entity();
        let on_open = weak.clone();
        Popover::new("chat-session-list")
            .anchor(Anchor::TopRight)
            .open(self.session_menu_open)
            .on_open_change(move |open, _, cx| {
                let open = *open;
                let _ = on_open.update(cx, |this, cx| {
                    this.session_menu_open = open;
                    cx.notify();
                });
            })
            .trigger(
                Button::new("chat-session-menu")
                    .ghost()
                    .small()
                    .icon(Icon::default().data(LUCIDE_MESSAGES_SVG))
                    .accessibility_label(labels::ALL_CONVERSATIONS)
                    .tooltip(labels::SESSION_LIST)
                    .selected(self.session_menu_open),
            )
            .content(move |_, window, cx| {
                weak.update(cx, |this, cx| {
                    let input = if let Some(input) = &this.session_search {
                        input.clone()
                    } else {
                        let input = cx.new(|cx| super::InputState::new(window, cx).placeholder(labels::SESSION_SEARCH));
                        this.session_search_subscription =
                            Some(cx.subscribe(&input, |_, _, event: &super::InputEvent, cx| {
                                if matches!(event, super::InputEvent::Change) {
                                    cx.notify();
                                }
                            }));
                        this.session_search = Some(input.clone());
                        input
                    };
                    let query = input.read(cx).value().to_string();
                    let search = query.trim().to_lowercase();
                    let rooms: Vec<_> = this
                        .debate_rooms_for_listing()
                        .into_iter()
                        .filter(|room| search.is_empty() || room.question.to_lowercase().contains(&search))
                        .collect();
                    let has_rooms = !rooms.is_empty();
                    let mut results = session_list(this, &this.saved_sessions(), &query, has_rooms, &weak, cx);
                    let accent = cx.theme().accent;
                    for (index, room) in rooms.into_iter().enumerate() {
                        let id = room.id;
                        let open = weak.clone();
                        results = results.child(
                            div()
                                .id(("chat-debate-room", index))
                                .flex()
                                .items_center()
                                .px_2()
                                .py_2()
                                .border_b_1()
                                .border_color(cx.theme().border)
                                .cursor_pointer()
                                .hover(move |style| style.bg(accent))
                                .child(div().min_w_0().truncate().child(room.question))
                                .on_click(move |_, window, cx| {
                                    let _ = open.update(cx, |this, cx| {
                                        this.session_menu_open = false;
                                        this.open_debate_room(id, window, cx);
                                        cx.notify();
                                    });
                                }),
                        );
                    }
                    div()
                        .w(px(360.0))
                        .flex()
                        .flex_col()
                        .child(Input::new(&input).aria_label(labels::SESSION_SEARCH))
                        .child(
                            div()
                                .id("chat-session-results")
                                .max_h(px(480.0))
                                .overflow_y_scroll()
                                .child(results),
                        )
                        .into_any_element()
                })
                .unwrap_or_else(|_| div().into_any_element())
            })
            .into_any_element()
    }

    /// Resume a conversation: the empty Chat page's second column, every saved session enumerated.
    pub(super) fn render_resume_column(&self, cx: &mut Context<Self>) -> AnyElement {
        let weak = cx.weak_entity();
        let muted = cx.theme().muted_foreground;
        div()
            .flex_1()
            .min_w_0()
            .max_w(px(560.0))
            .flex()
            .flex_col()
            .gap_2()
            .child(ticket_heading(labels::RESUME_TITLE))
            .child(div().text_color(muted).child(labels::RESUME_HINT))
            .child(
                div()
                    .pt_2()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(session_list(self, &self.saved_sessions(), "", false, &weak, cx)),
            )
            .into_any_element()
    }

    pub(super) fn render_launch_limitations(&self, id: DiscussSessionId, cx: &mut Context<Self>) -> Option<Button> {
        let session = self.session_info(id)?;
        if session.launch_limitations.is_empty() {
            return None;
        }
        Some(
            Button::new("chat-launch-limitations")
                .ghost()
                .icon(Icon::new(IconName::TriangleAlert).text_color(cx.theme().warning))
                .accessibility_label(labels::LAUNCH_LIMITATIONS_ACCESSIBLE)
                .tooltip(labels::launch_limitations(&session.launch_limitations)),
        )
    }

    /// The about bar under the chat tabs: project and ticket link-backs, a rule, buttons that dock the
    /// project's and ticket's details in the sidebar; at the right, the session's state, context,
    /// reconnect and ⋯.
    pub(super) fn render_info_bar(&mut self, id: DiscussSessionId, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let parts = self.session_parts(id, window, cx);
        let links = self.render_link_buttons(id, cx);
        let border = cx.theme().border;
        div()
            .w_full()
            .h_full()
            .min_w_0()
            .flex()
            .items_center()
            .gap_3()
            // Spaced exactly like the tab bar's Dashboard and All chats, so both rules form one line.
            .child(
                div()
                    .h_full()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_1()
                    .children(links.back)
                    .child(div().flex_none().ml_1().w(px(1.0)).h_full().bg(border)),
            )
            .children(links.details)
            // An embedded chat's host actions read like the rail buttons (Manage's Workspace setup).
            .children(self.embedded_actions.iter().map(|action| {
                let on_click = action.on_click.clone();
                Button::new(action.id)
                    .ghost()
                    .small()
                    .label(action.label)
                    .on_click(move |_, window, cx| on_click(window, cx))
            }))
            .child(div().flex_1().min_w_0())
            .child(self.session_controls(id, parts, cx))
    }

    pub(crate) fn use_hosted_info_bar(&mut self) {
        self.hosted_info_bar = true;
    }

    pub(crate) fn set_hosted_reading(
        &mut self,
        receiver: tokio::sync::watch::Receiver<super::AssistantReadingSettings>,
        scope: super::ReadingScope,
        cx: &mut Context<Self>,
    ) {
        if self.surface.reading_scope == scope {
            return;
        }
        let view = if let Some((cached_scope, view)) = self.surface.alternate_reading_view.take()
            && cached_scope == scope
        {
            view
        } else {
            let runtime = self.runtime.clone();
            let bus = self.bus.clone();
            let watch = receiver.clone();
            cx.new(|cx| super::AssistantReadingView::new(runtime, bus, watch, scope, cx))
        };
        let previous = std::mem::replace(&mut self.surface.reading_view, view);
        self.surface.alternate_reading_view = Some((self.surface.reading_scope, previous));
        self.surface.reading_open = false;
        self.surface.reading_scope = scope;
        self.surface.reading_receiver = receiver.clone();
        self.apply_reading(receiver.borrow().clone(), cx);
        self.surface._assistant_reading_watch = Self::follow_reading(receiver, cx);
    }

    /// Reuses Chat's controls when a host already supplies the bar or rail header.
    pub(crate) fn hosted_session_controls(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Div> {
        let id = self.embedded_session?;
        if self.session_id != Some(id) {
            return None;
        }
        let parts = self.session_parts(id, window, cx);
        let links = self.render_link_buttons(id, cx);
        Some(
            div()
                .flex()
                .items_center()
                .gap_3()
                .children(links.details)
                .child(self.session_controls(id, parts, cx)),
        )
    }

    pub(crate) fn hosted_reading_toggle(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        (self.embedded_session.is_some() && self.session_id == self.embedded_session)
            .then(|| self.render_reading_toggle(cx))
    }

    fn session_controls(&mut self, id: DiscussSessionId, parts: SessionParts, cx: &mut Context<Self>) -> Div {
        let limitations = self.render_launch_limitations(id, cx);
        let menu_trigger = Button::new("chat-session-more")
            .outline()
            .icon(IconName::Ellipsis)
            .accessibility_label(labels::SESSION_MENU)
            .tooltip(labels::SESSION_MENU);
        let status = div()
            .id("chat-info-status")
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .tooltip({
                let tip = parts.tooltip.clone();
                move |window, cx| Tooltip::new(tip.clone()).build(window, cx)
            })
            .child(parts.dot)
            .child(parts.text)
            .children(parts.mark);
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_3()
            .children(limitations)
            .child(status)
            .children(parts.context)
            .child(self.render_conversation_menu(id, parts.details, menu_trigger, false, cx))
            .when(self.embedded_session.is_some() && !self.hosted_info_bar, |bar| {
                bar.child(self.render_reading_toggle(cx))
            })
    }

    /// The reading-settings toggle and its popover.
    pub(super) fn render_reading_toggle(&self, cx: &mut Context<Self>) -> AnyElement {
        let reading_view = self.surface.reading_view.clone();
        let weak = cx.weak_entity();
        Popover::new("chat-reading-menu")
            .anchor(Anchor::TopRight)
            .open(self.surface.reading_open)
            .on_open_change(move |open, _, cx| {
                let open = *open;
                let _ = weak.update(cx, |this, cx| {
                    this.surface.reading_open = open;
                    cx.notify();
                });
            })
            .trigger(
                Button::new("chat-reading-toggle")
                    .outline()
                    .icon(IconName::BookOpen)
                    .tooltip(labels::READING_SETTINGS)
                    .selected(self.surface.reading_open),
            )
            .content(move |_, _, _| reading_view.clone())
            .into_any_element()
    }

    /// The shown session's state, facts, problems, context use and reconnect action.
    fn session_parts(&mut self, id: DiscussSessionId, window: &mut Window, cx: &mut Context<Self>) -> SessionParts {
        self.sync_option_selects(id, window, cx);
        self.sync_mode_select(id, window, cx);
        let snapshot = self
            .bridge
            .read_session(id, SessionSnapshot::without_events)
            .ok()
            .flatten();
        let session = snapshot.as_ref();
        let background = session.and_then(|session| {
            session
                .utilities
                .iter()
                .find_map(|event| match event.as_ref() {
                    DiscussStreamEvent::UtilityUpdate { utility, .. } => match &utility.payload {
                        DiscussUtilityPayload::BackgroundWork { work, available } => Some((work, *available)),
                        _ => None,
                    },
                    _ => None,
                })
        });
        // Other background work (shell, image, code mode) is listed in the tooltip but never sets the state.
        let running = background
            .filter(|(_, available)| *available)
            .map_or(0, |(work, _)| {
                work.iter()
                    .filter(|item| {
                        item.status == DiscussBackgroundWorkStatus::Running
                            && item.kind != DiscussBackgroundWorkKind::Subagent
                    })
                    .count()
            });
        let live_subagents = session.map_or(0, |session| session.live_subagents());
        let unknown_subagents: Vec<String> = session.map_or_else(Vec::new, |session| {
            session
                .subagents()
                .filter(|subagent| subagent.surface_state == DiscussSubagentSurfaceState::Loading)
                .map(|subagent| labels::subagent_status_unknown(&subagent.agent_name))
                .collect()
        });
        let status = match session {
            None => HeaderStatus::Connecting,
            Some(session) if session.connection_failed() || self.reconnect_errors.contains_key(&id) => {
                HeaderStatus::Disconnected
            }
            Some(session) if !session.pending.is_empty() => HeaderStatus::Decision,
            Some(session) if !session.is_ready() => HeaderStatus::Connecting,
            Some(session) if session.turn_active => HeaderStatus::Working,
            Some(_) if live_subagents > 0 => HeaderStatus::Subagents(live_subagents),
            Some(_) => HeaderStatus::Idle,
        };
        let tools = session.and_then(|session| session.mcp_status);
        let errors = self.session_issues(id);
        let has_error = !errors.is_empty();
        let mut problems: Vec<ProblemRow> = errors
            .into_iter()
            .map(|text| ProblemRow {
                error: true,
                text,
                method: None,
                seen: None,
            })
            .collect();
        if tools == Some(DiscussMcpStatus::Broken) {
            problems.push(ProblemRow {
                error: false,
                text: labels::TOOLS_BROKEN_NOTE.to_owned(),
                method: None,
                seen: None,
            });
        }
        for problem in self
            .transcripts
            .get(&id)
            .map_or(&[][..], |transcript| transcript.problems())
        {
            problems.push(ProblemRow {
                error: false,
                text: match problem.kind {
                    ProblemKind::UnreadUpdate => labels::PROBLEM_UNREAD_UPDATE,
                    ProblemKind::Unparsed => labels::PROBLEM_UNPARSED,
                }
                .to_owned(),
                method: Some(problem.method.clone()),
                seen: Some(labels::problem_seen(problem.count, problem.last_at_ms)),
            });
        }
        let has_problems = !problems.is_empty();
        let details = SessionDetails {
            problems,
            connection: session.map_or(labels::STATUS_CONNECTING, |session| {
                labels::session_phase(session.phase)
            }),
            tools,
            agent: self
                .session_info(id)
                .map(|session| session.agent_name.clone()),
            session: id.to_string(),
        };
        let theme = cx.theme();
        let (cyan, yellow, muted, magenta) = (theme.cyan, theme.yellow, theme.muted_foreground, theme.magenta);
        let (warning, danger) = (theme.warning, theme.danger);

        let dot = div().size(px(8.0)).rounded_full();
        let (dot, status_text) = match status {
            HeaderStatus::Working => (dot.bg(cyan), labels::STATUS_WORKING.to_owned()),
            HeaderStatus::Subagents(count) => (dot.bg(magenta), labels::subagents_working(count)),
            HeaderStatus::Idle => (dot.border_1().border_color(muted), labels::STATUS_IDLE.to_owned()),
            HeaderStatus::Connecting => (dot.border_1().border_color(muted), labels::STATUS_CONNECTING.to_owned()),
            HeaderStatus::Decision => (dot.bg(yellow), labels::STATUS_DECISION.to_owned()),
            HeaderStatus::Disconnected => (
                dot.border_1().border_dashed().border_color(muted),
                labels::STATUS_DISCONNECTED.to_owned(),
            ),
        };
        let mut status_tooltip = if has_error {
            labels::SESSION_ERRORS.to_owned()
        } else if has_problems {
            labels::SESSION_PROBLEMS.to_owned()
        } else {
            labels::SESSION_MENU.to_owned()
        };
        for unknown in &unknown_subagents {
            status_tooltip.push('\n');
            status_tooltip.push_str(unknown);
        }
        if let Some((work, _)) = background
            && running > 0
        {
            status_tooltip.push('\n');
            status_tooltip.push_str(&labels::background_work_running(running));
            for item in work.iter().filter(|item| {
                item.status == DiscussBackgroundWorkStatus::Running && item.kind != DiscussBackgroundWorkKind::Subagent
            }) {
                if let Some(description) = &item.description {
                    status_tooltip.push('\n');
                    status_tooltip.push_str(description);
                }
            }
        }
        // A problems mark beside the state when there is one.
        let mark = has_problems.then(|| {
            if has_error {
                Icon::new(IconName::CircleX).small().text_color(danger)
            } else {
                Icon::new(IconName::TriangleAlert)
                    .small()
                    .text_color(warning)
            }
        });
        self.sync_model_menu(matches!(status, HeaderStatus::Disconnected), cx);
        self.sync_agent_menu(matches!(status, HeaderStatus::Disconnected), cx);
        let context_usage = self
            .transcripts
            .get(&id)
            .and_then(|transcript| transcript.context_usage());
        let now_ms = chrono::Utc::now().timestamp_millis();
        let windows = self.indicator_windows(id, now_ms);
        let context = crate::chat::indicator::render_indicator(context_usage, &windows, cx);
        SessionParts {
            dot,
            text: status_text,
            mark,
            tooltip: status_tooltip,
            details,
            context,
        }
    }

    /// The session menu: facts (when the trigger does not already show them) or problems, then rename and
    /// removal.
    fn render_conversation_menu(
        &mut self,
        id: DiscussSessionId,
        details: SessionDetails,
        trigger: Button,
        with_facts: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let weak = cx.weak_entity();
        let on_open = weak.clone();
        let removable = self.can_remove_session(id);
        // A hosted bar has no rename field, so it offers no rename.
        let renamable = !self.hosted_info_bar;
        Popover::new("chat-conversation-menu")
            .anchor(Anchor::TopRight)
            .open(self.conversation_menu_open)
            .on_open_change(move |open, _, cx| {
                let open = *open;
                let _ = on_open.update(cx, |this, cx| {
                    this.conversation_menu_open = open;
                    cx.notify();
                });
            })
            .trigger(trigger.selected(self.conversation_menu_open))
            .content(move |_, _, cx| {
                let theme = cx.theme();
                let (danger, border) = (theme.danger, theme.border);
                let remove = weak.clone();
                let rename = weak.clone();
                let reset = weak.clone();
                let loop_in = weak.clone();
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .w(px(320.0))
                    .child(
                        menu_item(
                            "chat-loop-in",
                            debate_labels::LOOP_IN,
                            crate::components::library::TEAM_GLYPH,
                            cx,
                        )
                        .on_click(move |_, window, cx| {
                            let _ = loop_in.update(cx, |this, cx| {
                                this.conversation_menu_open = false;
                                this.open_loop_in(id, window, cx);
                                cx.notify();
                            });
                        }),
                    )
                    .child(div().h(px(1.0)).w_full().bg(border))
                    .when(with_facts, |menu| {
                        menu.child(details.render(cx))
                            .child(div().h(px(1.0)).w_full().bg(border))
                    })
                    .when(!with_facts && details.has_problems(), |menu| {
                        menu.child(details.render_problems(cx))
                    })
                    .children(renamable.then(|| {
                        menu_item("chat-rename", labels::RENAME_SESSION, PENCIL_SIMPLE, cx).on_click(move |_, _, cx| {
                            let _ = rename.update(cx, |this, cx| {
                                this.conversation_menu_open = false;
                                this.rename_open = true;
                                this.rename_input_session = None;
                                cx.notify();
                            });
                        })
                    }))
                    .child(
                        menu_item("chat-reset", labels::RESET_SESSION, ARROW_COUNTER_CLOCKWISE, cx).on_click(
                            move |_, _, cx| {
                                let _ = reset.update(cx, |this, cx| this.reset_session(id, cx));
                            },
                        ),
                    )
                    .children(removable.then(|| {
                        menu_item("chat-remove", labels::REMOVE_SESSION, TRASH, cx)
                            .text_color(danger)
                            .on_click(move |_, window, cx| {
                                let _ = remove.update(cx, |this, cx| this.open_remove_confirmation(id, window, cx));
                            })
                    }))
                    .into_any_element()
            })
            .into_any_element()
    }
}
