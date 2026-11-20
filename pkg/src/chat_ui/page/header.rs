//! The chat page header: status pill and session menu, context usage, reading settings and recent conversations.

use corv::{DiscussMcpStatus, DiscussSessionId, DiscussSessionInfo};
use gpui::{
    Anchor, AnyElement, App, Context, Div, IntoElement, ParentElement as _, Stateful, WeakEntity, Window, div,
    prelude::*, px, svg,
};
use std::collections::HashMap;

use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Selectable as _, Sizable as _, button::ButtonVariants as _, input::Input,
    popover::Popover, progress::ProgressCircle, tooltip::Tooltip,
};

use super::{
    ChatPage, ChatPageEvent, SessionListLoad,
    session_details::{ProblemRow, SessionDetails},
    session_title,
};
use crate::{
    application_ui::{
        components::{Button, YACH_MARK},
        labels::chat as labels,
        theme::ticket_heading,
    },
    chat_ui::view_model::ProblemKind,
    project::{SonyaScope, SonyaScopeSession},
    ticket::{Ticket, TicketReadView},
};

/// The project and ticket a saved session works on.
#[derive(Clone)]
pub(super) struct SessionLink {
    label: String,
    ticket: Ticket,
}

impl SessionLink {
    pub(super) fn ticket(&self) -> &Ticket {
        &self.ticket
    }
}

/// Maps stage and ticket Sonya sessions to their project and ticket.
pub(super) fn session_links(
    views: Vec<TicketReadView>,
    associations: &[SonyaScopeSession],
) -> HashMap<DiscussSessionId, SessionLink> {
    let mut links = HashMap::new();
    for view in views {
        let label = labels::session_link(&view.project_name, &view.ticket.title);
        for session in view
            .ticket
            .entries
            .iter()
            .filter_map(|entry| entry.session_id)
        {
            links.insert(
                session,
                SessionLink {
                    label: label.clone(),
                    ticket: view.ticket.clone(),
                },
            );
        }
        for association in associations {
            if matches!(&association.scope, SonyaScope::Ticket { ticket_id } if ticket_id == &view.ticket.id) {
                links.insert(
                    association.session_id,
                    SessionLink {
                        label: label.clone(),
                        ticket: view.ticket.clone(),
                    },
                );
            }
        }
    }
    links
}

// Lucide (ISC license): history.svg, which Kit's default icon set omits.
const LUCIDE_HISTORY_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M3 12a9 9 0 1 0 9-9 9.75 9.75 0 0 0-6.74 2.74L3 8"/><path d="M3 3v5h5"/><path d="M12 7v5l4 2"/></svg>"##;

// Lucide (ISC license): trash-2.svg, which Kit's default icon set omits.
const LUCIDE_TRASH_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M10 11v6"/><path d="M14 11v6"/><path d="M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6"/><path d="M3 6h18"/><path d="M8 6V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2"/></svg>"##;

/// Saved sessions, or why they are not listed: still loading (`None`) or a load error.
type SavedSessions = Result<Vec<DiscussSessionInfo>, Option<String>>;

/// The rows shared by the Recent conversations popover and the Resume column: each opens its
/// session, links to its ticket where it has one, and removes it after confirmation.
fn session_list(
    sessions: &SavedSessions,
    links: &HashMap<DiscussSessionId, SessionLink>,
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
        Ok(list) if list.is_empty() => return menu.child(labels::NO_SAVED_SESSIONS),
        Ok(list) => list,
    };
    let theme = cx.theme();
    let (accent, border, muted) = (theme.accent, theme.border, theme.muted_foreground);
    for session in list {
        let id = session.discuss_session_id;
        let saved = session.clone();
        let open = weak.clone();
        let remove = weak.clone();
        let mut text = div()
            .flex()
            .flex_col()
            .gap_1()
            .min_w_0()
            .child(div().truncate().child(session_title(session).to_owned()));
        if let Some(link) = links.get(&id).cloned() {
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
                            cx.emit(ChatPageEvent::OpenTicket(Box::new(link.ticket.clone())));
                        });
                    }),
            );
        }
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
                .child(text.flex_1())
                .child(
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
                        }),
                )
                .on_click(move |_, window, cx| {
                    let _ = open.update(cx, |this, cx| {
                        this.session_menu_open = false;
                        if this.session_id != Some(id) {
                            this.ensure_composer(id, window, cx);
                            this.select_session(saved.clone(), cx);
                        }
                        cx.notify();
                    });
                }),
        );
    }
    menu
}

/// What the header status reports for the bound session.
#[derive(Clone, Copy)]
enum HeaderStatus {
    Working,
    Idle,
    Connecting,
    Decision,
    Disconnected,
}

/// A left-aligned row in the ⋯ menu; the caller attaches its click handler.
fn menu_item(id: &'static str, label: &'static str, icon: Option<IconName>, cx: &App) -> Stateful<Div> {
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
        .children(icon.map(Icon::new))
        .child(label)
}

impl ChatPage {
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

    /// Saved sessions other than the open one; the open chat is already on screen.
    fn saved_sessions(&self) -> SavedSessions {
        match &self.sessions {
            SessionListLoad::Loading => Err(None),
            SessionListLoad::Failed(error) => Err(Some(error.to_string())),
            SessionListLoad::Ready(sessions) => Ok(sessions
                .iter()
                .filter(|session| Some(session.discuss_session_id) != self.session_id)
                .cloned()
                .collect()),
        }
    }

    /// Recent conversations in the header: a popover listing saved sessions.
    pub(super) fn render_sessions(&self, cx: &mut Context<Self>) -> AnyElement {
        let weak = cx.weak_entity();
        let on_open = weak.clone();
        let sessions = self.saved_sessions();
        let links = self.session_links.clone();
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
                    .outline()
                    .icon(Icon::default().data(LUCIDE_HISTORY_SVG))
                    .tooltip(labels::SESSION_LIST)
                    .selected(self.session_menu_open),
            )
            .content(move |_, _, cx| {
                session_list(&sessions, &links, &weak, cx)
                    .w(px(360.0))
                    .into_any_element()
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
                    .child(session_list(&self.saved_sessions(), &self.session_links, &weak, cx)),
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

    /// The right-aligned header controls: status, tools warning, model, reading and the ⋯ menu.
    pub(super) fn render_session_controls(
        &mut self,
        id: DiscussSessionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.sync_option_selects(id, window, cx);
        let snapshot = self.bridge.snapshot().ok();
        let session = snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.sessions.iter().find(|session| session.id == id));
        let status = match session {
            None => HeaderStatus::Connecting,
            Some(session) if session.connection_failed() || self.reconnect_errors.contains_key(&id) => {
                HeaderStatus::Disconnected
            }
            Some(session) if !session.pending.is_empty() => HeaderStatus::Decision,
            Some(session) if !session.is_ready() => HeaderStatus::Connecting,
            Some(session) if session.turn_active => HeaderStatus::Working,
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
            connection: session.map_or(labels::STATUS_CONNECTING, |session| session.phase_label()),
            tools,
            agent: self
                .session_info(id)
                .map(|session| session.agent_name.clone()),
            session: id.to_string(),
        };
        let theme = cx.theme();
        let (cyan, yellow, muted) = (theme.cyan, theme.yellow, theme.muted_foreground);
        let (warning, danger) = (theme.warning, theme.danger);

        let dot = div().size(px(8.0)).rounded_full();
        let (dot, status_text) = match status {
            HeaderStatus::Working => (dot.bg(cyan), labels::STATUS_WORKING),
            HeaderStatus::Idle => (dot.border_1().border_color(muted), labels::STATUS_IDLE),
            HeaderStatus::Connecting => (dot.border_1().border_color(muted), labels::STATUS_CONNECTING),
            HeaderStatus::Decision => (dot.bg(yellow), labels::STATUS_DECISION),
            HeaderStatus::Disconnected => (
                dot.border_1().border_dashed().border_color(muted),
                labels::STATUS_DISCONNECTED,
            ),
        };
        // One status pill: state, a problems mark when there is one, and the session menu on click.
        let problem_mark = has_problems.then(|| {
            if has_error {
                Icon::new(IconName::CircleX).small().text_color(danger)
            } else {
                Icon::new(IconName::TriangleAlert)
                    .small()
                    .text_color(warning)
            }
        });
        let pill = Button::new("chat-status-pill")
            .outline()
            .tooltip(if has_error {
                labels::SESSION_ERRORS
            } else if has_problems {
                labels::SESSION_PROBLEMS
            } else {
                labels::SESSION_MENU
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_color(muted)
                    .child(dot)
                    .child(status_text)
                    .children(problem_mark)
                    .child(Icon::new(IconName::ChevronDown).small()),
            );
        self.sync_model_menu(matches!(status, HeaderStatus::Disconnected), cx);
        let mut row = div().flex().items_center().gap_3();
        // The Yach mark says whether Yach's tools reached the session: theme blue when they did, muted when not.
        let connected = matches!(tools, Some(DiscussMcpStatus::Acp | DiscussMcpStatus::Fallback));
        let mark_color = if connected { cx.theme().primary } else { muted };
        let mark_tip = if connected {
            labels::YACH_TOOLS_CONNECTED
        } else {
            labels::YACH_TOOLS_MISSING
        };
        row = row.child(
            div()
                .id("chat-yach-tools")
                .flex_none()
                .tooltip(move |window, cx| Tooltip::new(mark_tip).build(window, cx))
                .child(svg().data(YACH_MARK).size(px(16.0)).text_color(mark_color)),
        );
        if let Some(context) = self
            .transcripts
            .get(&id)
            .and_then(|transcript| transcript.context_usage())
        {
            row = row.child(
                div()
                    .id("chat-context-usage")
                    .tooltip(move |window, cx| {
                        Tooltip::new(labels::context_usage(context.used, context.size)).build(window, cx)
                    })
                    .child(
                        ProgressCircle::new("chat-context-ring")
                            .value(context.percent())
                            .color(cx.theme().primary)
                            .size(px(20.0))
                            .accessibility_label(labels::context_usage(context.used, context.size)),
                    ),
            );
        }
        row = row.child(self.render_conversation_menu(id, details, pill, cx));
        if matches!(status, HeaderStatus::Disconnected) {
            row = row.child(
                Button::new("chat-reconnect")
                    .outline()
                    .label(labels::RECONNECT)
                    .on_click(cx.listener(move |this, _, _, cx| this.reconnect(id, cx))),
            );
        }
        let reading_view = self.surface.reading_view.clone();
        let weak = cx.weak_entity();
        row = row.child(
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
                .content(move |_, _, _| reading_view.clone()),
        );
        row.into_any_element()
    }

    /// The status pill's menu: session details, then Remove conversation below a rule.
    fn render_conversation_menu(
        &mut self,
        id: DiscussSessionId,
        details: SessionDetails,
        trigger: Button,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let weak = cx.weak_entity();
        let on_open = weak.clone();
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
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .w(px(320.0))
                    .child(details.render(cx))
                    .child(div().h(px(1.0)).w_full().bg(border))
                    .child(
                        menu_item("chat-remove", labels::REMOVE_SESSION, None, cx)
                            .text_color(danger)
                            .on_click(move |_, window, cx| {
                                let _ = remove.update(cx, |this, cx| this.open_remove_confirmation(id, window, cx));
                            }),
                    )
                    .into_any_element()
            })
            .into_any_element()
    }
}
