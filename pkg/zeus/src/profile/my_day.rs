mod sticky_notes;

use std::{collections::HashMap, path::PathBuf};

use aves::flow::FlowExecutionId;
use corv::{DiscussSessionId, LoadSessionInput, SessionLaunchConfig, dispatch_load_session};
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Subscription, Task, VisualContext as _,
    Window, div, prelude::FluentBuilder as _, px,
};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, IconName, button::ButtonVariants as _};
use tokio::sync::broadcast;

use self::sticky_notes::StickyNotes;

use crate::utils::bus_watch::watch_bridge_with;
use hades::gate::StageRunBasis;
use hades::project::{
    EnsureMode, EnsureSonyaScopeSessionInput, SonyaScope, dispatch_ensure_sonya_scope_session, ensure_sonya_project,
    project_sonya_provider,
};
use hades::ticket::{ApproveStageInput, ProjectId, Ticket};
use hades::user::{
    DayBriefing, DayBriefingAction, DayBriefingMoved, DayBriefingWaiting, GetUserStateInput, UserBroadcast,
    dispatch_get_user_state,
};
use hades::utils::events::YachBroadcast;
use hermes::{DiscussBridge, SessionPhase, SessionSnapshot};
use {
    crate::application::shell::services::DomainServices, crate::application::theme, crate::components::Button,
    crate::components::Input, crate::components::InputEvent, crate::components::InputState,
    crate::components::project_store::ProjectStore, crate::labels::my_day as labels,
    crate::ticket::commands::gate_controls, crate::ticket::commands::stage_run,
};

pub(crate) enum MyDayEvent {
    DismissRequested,
    OpenTicket(Ticket),
    OpenProjectFlyover(ProjectId),
}

enum ReplyIssue {
    NoProvider,
    AttachFailed(String),
    SendFailed(String),
}

enum ReplyAttachFailure {
    NoProvider,
    Failed(String),
}

#[derive(Clone)]
enum State {
    Loading,
    Failed,
    NoBriefing,
    Ready {
        briefing: DayBriefing,
        projects: HashMap<ProjectId, String>,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Briefing,
    StickyNotes,
}

#[derive(Clone, Eq, Hash, PartialEq)]
struct RowKey(usize, FlowExecutionId);

#[derive(Clone, Copy, Eq, PartialEq)]
enum RowState {
    Pending,
    Stale,
    Acted,
    Failed,
    Unavailable,
}

#[derive(Clone, Copy)]
enum ApprovalFailure {
    Stale,
    Failed,
}

/// Retained global My Day surface with a reply into Sonya's application conversation.
pub(crate) struct MyDay {
    domains: DomainServices,
    bridge: DiscussBridge,
    config_dir: PathBuf,
    state: State,
    tab: Tab,
    sticky_notes: StickyNotes,
    generation: u64,
    rows: HashMap<RowKey, RowState>,
    focus: FocusHandle,
    _watch: Task<()>,
    _project_subscription: Option<Subscription>,
    reply_input: Entity<InputState>,
    _reply_subscription: Subscription,
    reply_session: Option<DiscussSessionId>,
    reply_generation: u64,
    reply_issue: Option<ReplyIssue>,
    reply_read_only: bool,
    _reply_watch: Task<()>,
}

impl EventEmitter<MyDayEvent> for MyDay {}

impl MyDay {
    pub(crate) fn new(
        domains: DomainServices,
        bridge: DiscussBridge,
        config_dir: PathBuf,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut receiver = domains.subscribe();
        let watch = cx.spawn(async move |weak, cx| {
            loop {
                match receiver.recv().await {
                    Ok(YachBroadcast::User(UserBroadcast::StateChanged | UserBroadcast::UnlockChanged { .. })) => {
                        if weak.update(cx, |view, cx| view.refresh(cx)).is_err() {
                            break;
                        }
                    }
                    Ok(YachBroadcast::User(UserBroadcast::StickyNotesChanged)) => {
                        if weak
                            .update(cx, |view, cx| view.sticky_notes.request_refresh(cx))
                            .is_err()
                        {
                            break;
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        if weak
                            .update(cx, |view, cx| {
                                view.refresh(cx);
                                view.sticky_notes.request_refresh(cx);
                            })
                            .is_err()
                        {
                            break;
                        }
                    }
                    Ok(_) => {}
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        });
        let reply_input = cx.new(|cx| InputState::new(_window, cx).placeholder(labels::REPLY_PLACEHOLDER));
        let reply_subscription =
            cx.subscribe_in(&reply_input, _window, |view, _state, event, window, cx| match event {
                InputEvent::Change => {
                    if matches!(view.reply_issue.as_ref(), Some(ReplyIssue::SendFailed(_))) {
                        view.reply_issue = None;
                    }
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => view.send_reply(window, cx),
                _ => {}
            });
        let mut view = Self {
            sticky_notes: StickyNotes::new(domains.clone(), cx),
            domains,
            bridge: bridge.clone(),
            config_dir,
            state: State::Loading,
            tab: Tab::Briefing,
            generation: 0,
            rows: HashMap::new(),
            focus: cx.focus_handle(),
            _watch: watch,
            _project_subscription: ProjectStore::global(cx)
                .map(|store| cx.observe(&store, |view: &mut Self, _, cx| view.refresh(cx))),
            reply_input,
            _reply_subscription: reply_subscription,
            reply_session: None,
            reply_generation: 0,
            reply_issue: None,
            reply_read_only: false,
            _reply_watch: watch_bridge_with(&bridge, cx, |view, cx| view.bridge_changed(cx)),
        };
        view.refresh(cx);
        view
    }

    pub(crate) fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.reply_session.is_none()
            || self.bound_snapshot().is_none()
            || matches!(
                self.reply_issue.as_ref(),
                Some(ReplyIssue::NoProvider | ReplyIssue::AttachFailed(_))
            )
        {
            self.attach_reply(cx);
        }
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        self.state = State::Loading;
        let requests = self.domains.requests.clone();
        let projects = ProjectStore::global(cx).and_then(|store| store.read(cx).projects().cloned());
        let task = self.domains.runtime.spawn(async move {
            let state = dispatch_get_user_state(&requests, GetUserStateInput {}).await;
            (state, projects)
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                if view.generation != generation {
                    return;
                }
                match result {
                    Ok((Ok(user), Some(Ok(projects)))) => {
                        view.state = match user.state.day_briefing {
                            None => State::NoBriefing,
                            Some(briefing) => State::Ready {
                                briefing,
                                projects: projects
                                    .into_iter()
                                    .map(|p| (ProjectId(p.id), p.name))
                                    .collect(),
                            },
                        };
                    }
                    _ => view.state = State::Failed,
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn reopen(&mut self, cx: &mut Context<Self>) {
        self.refresh(cx);
        if self.tab == Tab::StickyNotes {
            self.sticky_notes.request_refresh(cx);
        }
    }

    fn select_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        if self.tab == tab {
            return;
        }
        self.tab = tab;
        self.sticky_notes
            .set_notes_selected(tab == Tab::StickyNotes, cx);
        cx.notify();
    }

    fn tabs(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let fill = cx.theme().secondary;
        let hover = fill.opacity(0.5);
        let border = cx.theme().border;
        let segment = |id, label, tab| {
            let selected = self.tab == tab;
            div()
                .id(id)
                .px_3()
                .py_2()
                .flex()
                .items_center()
                .when(selected, |segment| segment.bg(fill))
                .when(!selected, |segment| {
                    segment.cursor_pointer().hover(move |style| style.bg(hover))
                })
                .child(label)
                .on_click(cx.listener(move |view, _, _, cx| view.select_tab(tab, cx)))
        };
        div()
            .flex()
            .items_stretch()
            .child(
                segment("my-day-briefing-tab", labels::BRIEFING_TAB, Tab::Briefing)
                    .border_r_1()
                    .border_color(border),
            )
            .child(segment("my-day-notes-tab", labels::STICKY_NOTES_TAB, Tab::StickyNotes))
    }

    pub(crate) fn focus(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.focus, cx);
    }

    fn approve(&mut self, index: usize, row: DayBriefingWaiting, cx: &mut Context<Self>) {
        let key = RowKey(index, row.execution_id);
        self.rows.insert(key.clone(), RowState::Pending);
        cx.notify();
        let domains = self.domains.clone();
        let generation = self.generation;
        let task = domains.runtime.spawn(async move {
            // A fresh read: the approval must not rest on a held ticket.
            let detail = domains
                .store
                .fresh_ticket_detail(&row.ticket_id)
                .await
                .map_err(|_| ApprovalFailure::Stale)?;
            let ticket = &detail.view.ticket;
            let entry = ticket
                .entries
                .iter()
                .find(|entry| entry.stage_number == ticket.current_stage)
                .ok_or(ApprovalFailure::Stale)?;
            let run = stage_run(entry).ok_or(ApprovalFailure::Stale)?;
            if ticket.project_id != row.project_id
                || ticket.id != row.ticket_id
                || entry.stage_number != row.stage_number
                || (matches!(run, StageRunBasis::Execution { .. }) && entry.execution_id != Some(row.execution_id))
            {
                return Err(ApprovalFailure::Stale);
            }
            if !gate_controls(&detail).approve_enabled {
                return Err(ApprovalFailure::Stale);
            }
            domains
                .ticket
                .approve_stage(ApproveStageInput {
                    ticket_id: row.ticket_id,
                    stage_number: row.stage_number,
                    run,
                })
                .await
                .map_err(|_| ApprovalFailure::Failed)?;
            Ok::<(), ApprovalFailure>(())
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await.unwrap_or(Err(ApprovalFailure::Failed));
            let _ = weak.update(cx, |view, cx| {
                if view.generation != generation {
                    return;
                }
                view.rows.insert(
                    key,
                    match result {
                        Ok(()) => RowState::Acted,
                        Err(ApprovalFailure::Stale) => RowState::Stale,
                        Err(ApprovalFailure::Failed) => RowState::Failed,
                    },
                );
                cx.notify();
            });
        })
        .detach();
    }

    fn look_into(&mut self, index: usize, row: DayBriefingWaiting, cx: &mut Context<Self>) {
        let key = RowKey(index, row.execution_id);
        self.rows.insert(key.clone(), RowState::Pending);
        cx.notify();
        let domains = self.domains.clone();
        let expected_project = row.project_id;
        let expected_ticket = row.ticket_id;
        let lookup_ticket = expected_ticket.clone();
        let task = domains.runtime.spawn(async move {
            domains
                .store
                .ticket_detail(&lookup_ticket)
                .await
                .map(|detail| detail.view.ticket.clone())
                .map_err(|_| ())
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await.unwrap_or(Err(()));
            let _ = weak.update(cx, |view, cx| match result {
                Ok(ticket) if ticket.project_id == expected_project && ticket.id == expected_ticket => {
                    cx.emit(MyDayEvent::OpenTicket(ticket));
                    cx.emit(MyDayEvent::DismissRequested);
                }
                Ok(_) => {
                    view.rows.insert(key, RowState::Unavailable);
                    cx.notify();
                }
                Err(()) => {
                    view.rows.insert(key, RowState::Unavailable);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn render_reply_bar(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let session = self.bound_snapshot();
        let ready = session.as_ref().is_some_and(|session| session.is_ready());
        let busy = session.as_ref().is_some_and(|session| session.turn_active);
        let attach_issue = matches!(
            self.reply_issue.as_ref(),
            Some(ReplyIssue::NoProvider | ReplyIssue::AttachFailed(_))
        );
        let notice = if self.reply_read_only {
            Some(labels::HARNESS_READ_ONLY)
        } else if matches!(self.reply_issue.as_ref(), Some(ReplyIssue::NoProvider)) {
            Some(labels::NO_PROVIDER)
        } else if matches!(self.reply_issue.as_ref(), Some(ReplyIssue::AttachFailed(_))) {
            Some(labels::ATTACH_FAILED)
        } else if matches!(self.reply_issue.as_ref(), Some(ReplyIssue::SendFailed(_))) {
            Some(labels::SEND_FAILED)
        } else if session
            .as_ref()
            .is_some_and(|session| session.command_error.is_some() || session.phase == SessionPhase::Failed)
        {
            Some(labels::ATTACH_FAILED)
        } else if busy {
            Some(labels::TURN_RUNNING)
        } else if !ready {
            Some(labels::ATTACHING)
        } else {
            None
        };
        div()
            .border_t_1()
            .border_color(cx.theme().border)
            .pt_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        Input::new(&self.reply_input)
                            .focus_bordered(false)
                            .aria_label(labels::REPLY_PLACEHOLDER)
                            .disabled(!ready || self.reply_read_only || attach_issue)
                            .w_full(),
                    )
                    .child(
                        Button::new("my-day-send")
                            .icon(IconName::ArrowUp)
                            .accessibility_label(labels::SEND_ACCESSIBLE_NAME)
                            .primary()
                            .disabled(!ready || busy || self.reply_read_only || attach_issue)
                            .on_click(cx.listener(|view, _, window, cx| view.send_reply(window, cx))),
                    ),
            )
            .children(notice.map(|message| {
                div()
                    .text_size(px(12.0))
                    .text_color(cx.theme().muted_foreground)
                    .child(message)
            }))
            .children(
                self.reply_issue
                    .as_ref()
                    .and_then(|issue| match issue {
                        ReplyIssue::AttachFailed(error) | ReplyIssue::SendFailed(error) => Some(error),
                        ReplyIssue::NoProvider => None,
                    })
                    .map(|error| {
                        div()
                            .text_size(px(12.0))
                            .text_color(cx.theme().muted_foreground)
                            .child(error.clone())
                    }),
            )
            .children(
                session
                    .as_ref()
                    .and_then(|session| session.command_error.as_ref())
                    .map(|error| {
                        div()
                            .text_size(px(12.0))
                            .text_color(cx.theme().muted_foreground)
                            .child(error.clone())
                    }),
            )
            .children(attach_issue.then(|| {
                div().flex().items_start().child(
                    Button::new("my-day-reply-retry")
                        .label(labels::RETRY)
                        .ghost()
                        .on_click(cx.listener(|view, _, _, cx| {
                            view.reply_issue = None;
                            view.attach_reply(cx);
                        })),
                )
            }))
            .child(
                div()
                    .text_size(px(12.0))
                    .text_color(cx.theme().muted_foreground)
                    .child(labels::REPLY_CAPTION),
            )
    }

    fn bound_snapshot(&self) -> Option<SessionSnapshot> {
        let id = self.reply_session?;
        self.bridge
            .snapshot()
            .ok()?
            .sessions
            .into_iter()
            .find(|session| session.id == id && !session.is_inspector)
    }

    fn bridge_changed(&mut self, cx: &mut Context<Self>) {
        cx.notify();
    }

    fn attach_reply(&mut self, cx: &mut Context<Self>) {
        self.reply_generation = self.reply_generation.wrapping_add(1);
        let generation = self.reply_generation;
        let config_dir = self.config_dir.clone();
        let requests = self.domains.requests.clone();
        let bridge = self.bridge.clone();
        let user_bus = requests.clone();
        let task = self.domains.runtime.spawn(async move {
            let project = ensure_sonya_project(&config_dir)
                .await
                .map_err(|error| ReplyAttachFailure::Failed(error.to_string()))?;
            let provider = match project_sonya_provider(&config_dir, &project.id)
                .await
                .map_err(|error| ReplyAttachFailure::Failed(error.to_string()))?
            {
                Some(provider) => provider,
                None => dispatch_get_user_state(&user_bus, GetUserStateInput {})
                    .await
                    .map_err(|error| ReplyAttachFailure::Failed(error.to_string()))?
                    .state
                    .first_touch
                    .selected_provider
                    .ok_or(ReplyAttachFailure::NoProvider)?,
            };
            let id = dispatch_ensure_sonya_scope_session(
                &requests,
                EnsureSonyaScopeSessionInput {
                    scope: SonyaScope::Application,
                    mode: EnsureMode::Launch,
                    provider,
                    tooling: SessionLaunchConfig::default(),
                },
            )
            .await
            .map_err(|error| ReplyAttachFailure::Failed(error.to_string()))?
            .session_id;
            let loaded = dispatch_load_session(
                &requests,
                LoadSessionInput {
                    discuss_session_id: id,
                    page: None,
                },
            )
            .await
            .map_err(|error| ReplyAttachFailure::Failed(error.to_string()))?;
            if bridge.is_harness_driven(id).await {
                return Ok((id, true));
            }
            let (_, error) = bridge
                .reconnect_saved_session(&requests, id, &loaded.session)
                .await;
            if let Some(error) = error {
                return Err(ReplyAttachFailure::Failed(error.to_string()));
            }
            Ok((id, false))
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                if view.reply_generation != generation {
                    return;
                }
                match result {
                    Ok(Ok((id, read_only))) => {
                        view.reply_session = Some(id);
                        view.reply_read_only = read_only;
                        view.reply_issue = None;
                    }
                    Ok(Err(ReplyAttachFailure::NoProvider)) => view.reply_issue = Some(ReplyIssue::NoProvider),
                    Ok(Err(ReplyAttachFailure::Failed(error))) => {
                        view.reply_issue = Some(ReplyIssue::AttachFailed(error))
                    }
                    Err(error) => view.reply_issue = Some(ReplyIssue::AttachFailed(error.to_string())),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn send_reply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.reply_session else {
            return;
        };
        let Some(_) = self
            .bound_snapshot()
            .filter(|session| session.is_ready() && !session.turn_active)
        else {
            return;
        };
        if self.reply_read_only {
            return;
        }
        let text = self.reply_input.read(cx).value().trim().to_owned();
        if text.is_empty() {
            return;
        }
        self.reply_issue = None;
        cx.notify();
        let bridge = self.bridge.clone();
        let input = self.reply_input.clone();
        let mut async_window = window.to_async(cx);
        let task = self
            .domains
            .runtime
            .spawn(async move { bridge.send_user_turn(id, text).await });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            if matches!(&result, Ok(Ok(()))) {
                let _ = async_window
                    .update_window_entity(&input, |state, window, cx| state.set_value(String::new(), window, cx));
            }
            let _ = weak.update(cx, |view, cx| {
                match result {
                    Ok(Ok(())) => view.reply_issue = None,
                    Ok(Err(error)) => {
                        view.reply_issue = Some(ReplyIssue::SendFailed(error.to_string()));
                    }
                    Err(error) => {
                        view.reply_issue = Some(ReplyIssue::SendFailed(error.to_string()));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for MyDay {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.state.clone();
        let body = if self.tab == Tab::StickyNotes {
            self.sticky_notes.render(window, cx)
        } else {
            match state {
                State::Loading => div().child(labels::LOADING).into_any_element(),
                State::Failed => div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap_3()
                    .child(labels::BRIEFING_READ_FAILED)
                    .child(
                        Button::new("my-day-retry")
                            .label(labels::RETRY)
                            .ghost()
                            .on_click(cx.listener(|view, _, _, cx| view.refresh(cx))),
                    )
                    .into_any_element(),
                State::NoBriefing => div().child(labels::NO_BRIEFING).into_any_element(),
                State::Ready { briefing, projects } => self.ready_body(&briefing, &projects, cx).into_any_element(),
            }
        };
        div()
            .absolute()
            .size_full()
            .top_0()
            .left_0()
            .id("my-day-backdrop")
            .bg(cx.theme().background.opacity(0.38))
            .on_click(cx.listener(|_, _, _, cx| cx.emit(MyDayEvent::DismissRequested)))
            .child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left_0()
                    .w(px((window.bounds().size.width.as_f32() * 0.5)
                        .clamp(640.0, 850.0)
                        .min(window.bounds().size.width.as_f32() * 0.92)))
                    .flex()
                    .flex_col()
                    .bg(cx.theme().background)
                    .border_r_1()
                    .border_color(cx.theme().border)
                    .p_8()
                    .track_focus(&self.focus)
                    .id("my-day-panel")
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .pb_3()
                            .border_b_1()
                            .border_color(cx.theme().border)
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(theme::page_heading(labels::TITLE))
                                    .child(
                                        div()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(labels::today_date()),
                                    ),
                            )
                            .child(div().flex_1())
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(cx.theme().muted_foreground)
                                    .child(labels::SHORTCUT_HINT),
                            )
                            .child(
                                Button::new("my-day-close")
                                    .icon(IconName::Close)
                                    .accessibility_label(labels::CLOSE)
                                    .ghost()
                                    .on_click(cx.listener(|_, _, _, cx| cx.emit(MyDayEvent::DismissRequested))),
                            ),
                    )
                    .child(self.tabs(cx))
                    .child(
                        div()
                            .id("my-day-content")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .py_4()
                            .child(body),
                    )
                    .children((self.tab == Tab::Briefing).then(|| self.render_reply_bar(cx))),
            )
    }
}

impl MyDay {
    fn ready_body(
        &mut self,
        briefing: &DayBriefing,
        projects: &HashMap<ProjectId, String>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let mut body = div()
            .flex()
            .flex_col()
            .gap_6()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .size(px(32.0))
                            .rounded_full()
                            .bg(cx.theme().accent)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(labels::SONYA_AVATAR),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(labels::SONYA_NAME)
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(cx.theme().muted_foreground)
                                    .child(labels::saved_at_time(briefing.saved_at)),
                            ),
                    ),
            )
            .child(div().child(briefing.greeting.clone()));
        let waiting = if briefing.waiting.is_empty() {
            div()
                .child(briefing.waiting_note.clone())
                .into_any_element()
        } else {
            div()
                .flex()
                .flex_col()
                .children(
                    briefing
                        .waiting
                        .iter()
                        .enumerate()
                        .map(|(index, row)| self.waiting_row(index, row, cx)),
                )
                .into_any_element()
        };
        body = body.child(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(section_heading(labels::WAITING, cx))
                .child(waiting),
        );
        let moved = briefing
            .moved
            .iter()
            .enumerate()
            .map(|(index, item)| Self::moved_row(index, item, projects, cx))
            .collect::<Vec<_>>();
        body = body
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(section_heading(labels::MOVED, cx))
                    .children(moved),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(section_heading(labels::HANDLED, cx))
                    .child(briefing.handled.clone()),
            );
        body
    }

    fn waiting_row(&mut self, index: usize, row: &DayBriefingWaiting, cx: &mut Context<Self>) -> AnyElement {
        let key = RowKey(index, row.execution_id);
        let mut item = div()
            .flex()
            .items_center()
            .gap_3()
            .py_3()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(div().flex_1().child(row.summary.clone()));
        match self.rows.get(&key) {
            Some(RowState::Acted) => {
                item = item.child(
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .child(labels::ACTION_DONE),
                );
            }
            Some(RowState::Stale) => {
                item = item.child(
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .child(labels::STALE_ROW),
                );
            }
            Some(RowState::Failed) => {
                item = item.child(
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .child(labels::APPROVE_FAILED),
                );
            }
            Some(RowState::Unavailable) => {
                item = item.child(
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .child(labels::TICKET_UNAVAILABLE),
                );
            }
            Some(RowState::Pending) => {
                item = item.child(
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .child(labels::LOADING),
                );
            }
            None => match row.action {
                DayBriefingAction::Approve => {
                    let saved = row.clone();
                    item = item.child(
                        Button::new(("my-day-approve", index))
                            .label(labels::APPROVE)
                            .primary()
                            .on_click(cx.listener(move |view, _, _, cx| view.approve(index, saved.clone(), cx))),
                    );
                }
                DayBriefingAction::LookInto => {
                    let saved = row.clone();
                    item = item.child(
                        Button::new(("my-day-look", index))
                            .label(labels::LOOK_INTO_IT)
                            .outline()
                            .on_click(cx.listener(move |view, _, _, cx| view.look_into(index, saved.clone(), cx))),
                    );
                }
            },
        }
        item.into_any_element()
    }

    fn moved_row(
        index: usize,
        item: &DayBriefingMoved,
        projects: &HashMap<ProjectId, String>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let project = item.project_id.clone();
        match projects.get(&item.project_id) {
            Some(name) => div()
                .flex()
                .gap_2()
                .items_start()
                .py_2()
                .child(
                    div()
                        .id(("my-day-project", index))
                        .cursor_pointer()
                        .text_color(cx.theme().accent)
                        .child(theme::code_text(name.clone()))
                        .on_click(cx.listener(move |_view, _, _, cx| {
                            cx.emit(MyDayEvent::OpenProjectFlyover(project.clone()));
                            cx.emit(MyDayEvent::DismissRequested);
                        })),
                )
                .child(div().flex_1().child(item.summary.clone()))
                .into_any_element(),
            None => div()
                .flex()
                .gap_2()
                .items_start()
                .py_2()
                .child(
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .child(theme::code_text(item.project_id.0.clone())),
                )
                .child(
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .child(item.summary.clone()),
                )
                .child(
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .child(labels::PROJECT_UNAVAILABLE),
                )
                .into_any_element(),
        }
    }
}

fn section_heading(text: &'static str, cx: &mut Context<MyDay>) -> impl IntoElement + use<> {
    div()
        .pb_2()
        .border_b_1()
        .border_color(cx.theme().border)
        .child(theme::section_heading(text))
}
