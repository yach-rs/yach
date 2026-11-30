mod sticky_notes;

use std::collections::HashMap;

use aves::flow::FlowExecutionId;
use gpui::{
    AnyElement, App, Context, ElementId, EventEmitter, FocusHandle, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_kit::component::{ActiveTheme as _, IconName, button::ButtonVariants as _};

use self::sticky_notes::StickyNotes;

use hades::gate::StageRunBasis;
use hades::ticket::{ApproveStageInput, ProjectId, Ticket};
use hades::user::{DayBriefing, DayBriefingAction, DayBriefingMoved, DayBriefingWaiting};
use hermes::UserUnit;
use {
    crate::application::shell::services::DomainServices, crate::application::theme, crate::components::Button,
    crate::components::markdown::markdown, crate::components::project_store::ProjectStore,
    crate::labels::my_day as labels, crate::ticket::commands::gate_controls, crate::ticket::commands::stage_run,
};

pub(crate) enum MyDayEvent {
    DismissRequested,
    OpenTicket(Ticket),
    OpenProjectFlyover(ProjectId),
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

/// Retained My Day briefing and sticky notes.
pub(crate) struct MyDay {
    domains: DomainServices,
    state: State,
    tab: Tab,
    sticky_notes: StickyNotes,
    generation: u64,
    rows: HashMap<RowKey, RowState>,
    focus: FocusHandle,
    _user_watches: [Option<Subscription>; 2],
    _project_subscription: Option<Subscription>,
}

impl EventEmitter<MyDayEvent> for MyDay {}

impl MyDay {
    pub(crate) fn new(domains: DomainServices, cx: &mut Context<Self>) -> Self {
        let user_watches = [
            ProjectStore::watch_user(UserUnit::State, cx, |view: &mut Self, cx| view.refresh(cx)),
            ProjectStore::watch_user(UserUnit::StickyNotes, cx, |view: &mut Self, cx| {
                view.sticky_notes.sync(cx)
            }),
        ];
        let mut view = Self {
            sticky_notes: StickyNotes::new(domains.clone(), cx),
            domains,
            state: State::Loading,
            tab: Tab::Briefing,
            generation: 0,
            rows: HashMap::new(),
            focus: cx.focus_handle(),
            _user_watches: user_watches,
            _project_subscription: ProjectStore::global(cx)
                .map(|store| cx.observe(&store, |view: &mut Self, _, cx| view.refresh(cx))),
        };
        view.refresh(cx);
        view
    }

    pub(crate) fn refresh(&mut self, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        let projects = ProjectStore::global(cx).and_then(|store| store.read(cx).projects().cloned());
        self.state = match (self.domains.store.user_state(), projects) {
            (None, _) | (_, None) => State::Loading,
            (Some(Ok(user)), Some(Ok(projects))) => match user.day_briefing.clone() {
                None => State::NoBriefing,
                Some(briefing) => State::Ready {
                    briefing,
                    projects: projects
                        .into_iter()
                        .map(|p| (ProjectId(p.id), p.name))
                        .collect(),
                },
            },
            _ => State::Failed,
        };
        cx.notify();
    }

    pub(crate) fn reopen(&mut self, cx: &mut Context<Self>) {
        self.refresh(cx);
        self.sticky_notes.sync(cx);
    }

    fn select_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        if self.tab == tab {
            return;
        }
        self.tab = tab;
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
                    destination_override: None,
                    prepared_message_edit: None,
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
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_color(cx.theme().danger)
                            .child(labels::BRIEFING_READ_FAILED),
                    )
                    .child(
                        Button::new("my-day-retry")
                            .label(labels::RETRY)
                            .outline()
                            .on_click(cx.listener(|view, _, _, cx| view.refresh(cx))),
                    )
                    .into_any_element(),
                State::NoBriefing => div()
                    .text_color(cx.theme().muted_foreground)
                    .child(labels::NO_BRIEFING)
                    .into_any_element(),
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
                    ),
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
            // Sonya writes the briefing in Markdown; it reads as Chat reads her.
            .child(markdown("my-day-greeting", briefing.greeting.clone()));
        let waiting = if briefing.waiting.is_empty() {
            markdown("my-day-waiting-note", briefing.waiting_note.clone())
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
                    .child(markdown("my-day-handled", briefing.handled.clone())),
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
            .child(div().flex_1().child(markdown(
                ElementId::NamedInteger("my-day-waiting".into(), index as u64),
                row.summary.clone(),
            )));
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
                .child(div().flex_1().child(markdown(
                    ElementId::NamedInteger("my-day-moved".into(), index as u64),
                    item.summary.clone(),
                )))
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
