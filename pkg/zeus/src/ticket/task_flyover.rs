//! A linked task over the Files review, independent of the underlying ticket page.

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, Context, EventEmitter, FocusHandle, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};
use gpui_kit::component::{
    ActiveTheme as _, IconName, Sizable as _, button::ButtonVariants as _, scroll::ScrollableElement as _,
};
use hades::tasks::{SetTaskPayloadInput, StageTasks, TaskId, dispatch_set_task_payload};
use hades::ticket::TicketId;
use hermes::shared;

use super::tasks;
use crate::application::shell::services::DomainServices;
use crate::application::theme::section_heading;
use crate::components::{
    Button, layout::flyover_width, project_store::ProjectStore, rail::rail_header, task_workbooks::TaskWorkbookChoices,
};
use crate::labels::files_review as labels;

pub(crate) enum TaskFlyoverEvent {
    DismissRequested,
}

/// One or more of a ticket's tasks, each named with its stage number.
pub(crate) struct TaskFlyover {
    ticket_id: TicketId,
    tasks: Vec<(u32, TaskId)>,
    domains: DomainServices,
    stages: BTreeMap<u32, StageTasks>,
    workbooks: TaskWorkbookChoices,
    generation: u64,
    docked: bool,
    focus: FocusHandle,
    _watch: Option<Subscription>,
}

impl EventEmitter<TaskFlyoverEvent> for TaskFlyover {}

impl TaskFlyover {
    pub(crate) fn new(
        ticket_id: TicketId,
        tasks: Vec<(u32, TaskId)>,
        domains: DomainServices,
        cx: &mut Context<Self>,
    ) -> Self {
        let watch = ProjectStore::watch_ticket(&ticket_id, cx, |this, cx| this.refresh(cx));
        let mut view = Self {
            ticket_id,
            tasks,
            domains,
            stages: BTreeMap::new(),
            workbooks: TaskWorkbookChoices::default(),
            generation: 0,
            docked: false,
            focus: cx.focus_handle(),
            _watch: watch,
        };
        view.refresh(cx);
        view
    }

    pub(crate) fn identity(&self) -> (&TicketId, &[(u32, TaskId)]) {
        (&self.ticket_id, &self.tasks)
    }

    pub(crate) fn focus(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.focus, cx);
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        let store = self.domains.store.clone();
        let ticket = self.ticket_id.clone();
        let numbers: BTreeSet<u32> = self.tasks.iter().map(|(stage, _)| *stage).collect();
        let job = self.domains.runtime.spawn(async move {
            let mut stages = BTreeMap::new();
            for stage in numbers {
                if let Ok(result) = shared::stage_tasks(&ticket, stage).ask(&store).await {
                    stages.insert(stage, result.tasks.clone());
                }
            }
            let choices = match store.ticket_detail(&ticket).await {
                Ok(detail) => TaskWorkbookChoices::load(&store, detail.view.ticket.project_id.0.clone(), ticket).await,
                Err(_) => TaskWorkbookChoices::default(),
            };
            (stages, choices)
        });
        cx.spawn(async move |weak, cx| {
            let Ok((stages, workbooks)) = job.await else { return };
            let _ = weak.update(cx, |this, cx| {
                if this.generation == generation {
                    this.stages = stages;
                    this.workbooks = workbooks;
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

impl Render for TaskFlyover {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let requests = self.domains.requests.clone();
        let runtime = self.domains.runtime.clone();
        let on_payload: tasks::OnSetPayload = Rc::new(move |task_id, payload, _, _| {
            let requests = requests.clone();
            runtime.spawn(async move {
                if let Err(error) = dispatch_set_task_payload(&requests, SetTaskPayloadInput { task_id, payload }).await
                {
                    tracing::warn!(%error, "task workbooks could not be saved");
                }
            });
        });
        let mut details = Vec::new();
        for (index, (stage_number, task_id)) in self.tasks.iter().enumerate() {
            let Some(stage) = self.stages.get(stage_number) else {
                continue;
            };
            let Some(task) = stage.tasks.iter().find(|task| task.id == *task_id) else {
                continue;
            };
            details.push(
                div()
                    .id(("task-flyover-task", index))
                    .when(index > 0, |detail| detail.border_t_1().border_color(cx.theme().border))
                    .child(tasks::detail(stage, task, &self.workbooks, on_payload.clone(), cx)),
            );
        }
        let close = Button::new("task-flyover-close")
            .icon(IconName::Close)
            .tooltip(labels::TASK_FLYOVER_CLOSE)
            .accessibility_label(labels::TASK_FLYOVER_CLOSE)
            .ghost()
            .small()
            .on_click(cx.listener(|_, _, _, cx| cx.emit(TaskFlyoverEvent::DismissRequested)));
        let header = rail_header(section_heading(labels::TASK_FLYOVER_TITLE), div().child(close))
            .pb_3()
            .border_b_1()
            .border_color(cx.theme().border);
        let panel = div()
            .flex()
            .flex_col()
            .h_full()
            .bg(cx.theme().background)
            .border_l_1()
            .border_color(cx.theme().border)
            .p(px(24.0))
            .track_focus(&self.focus)
            .id("task-flyover-panel")
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(header)
            .child(
                div()
                    .id("task-flyover-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .children(details),
            );
        if self.docked {
            div().size_full().child(panel).into_any_element()
        } else {
            div()
                .absolute()
                .size_full()
                .top_0()
                .left_0()
                .id("task-flyover-backdrop")
                .bg(cx.theme().background.opacity(0.38))
                .on_click(cx.listener(|_, _, _, cx| cx.emit(TaskFlyoverEvent::DismissRequested)))
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .right_0()
                        .w(px(flyover_width(window)))
                        .child(panel),
                )
                .into_any_element()
        }
    }
}
