use gpui::{
    Context, Div, InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};

use crate::application::shell::services::DomainServices;
use crate::components::file_viewer::{OpenFile, task_file_list};
use crate::components::marks;
use crate::components::project_store::ProjectStore;
use crate::components::rail::{RailDetail, RailRow, rail_empty, rail_failure, rail_section, rail_switch};
use crate::components::task_order::{TaskOrder, ordered};
use crate::components::task_workbooks::{TaskWorkbookChoices, task_workbook_ids, workbook_labels};
use crate::labels::tasks as labels;
use hades::tasks::{
    ListStageTasksInput, StageTask, StageTasks, TaskFieldKind, TaskId, TaskProgress, dispatch_list_stage_tasks,
};
use hades::ticket::TicketId;
use hermes::Scope;

pub(super) struct TasksRail {
    ticket: TicketId,
    project: String,
    workbooks: TaskWorkbookChoices,
    stage: u32,
    name: String,
    domains: DomainServices,
    open_file: OpenFile,
    tasks: Option<StageTasks>,
    expanded: Option<TaskId>,
    order: TaskOrder,
    generation: u64,
    failed: bool,
    _watch: Option<Subscription>,
}

impl TasksRail {
    pub(super) fn new(
        ticket: TicketId,
        project: String,
        (stage, name): (u32, String),
        domains: DomainServices,
        open_file: OpenFile,
        cx: &mut Context<Self>,
    ) -> Self {
        // The store holds the phase's tasks and announces the ticket when they change.
        let watch = ProjectStore::watch_ticket(&ticket, cx, |rail: &mut Self, cx| rail.refresh(cx));
        let mut rail = Self {
            ticket,
            project,
            workbooks: TaskWorkbookChoices::default(),
            stage,
            name,
            domains,
            open_file,
            tasks: None,
            expanded: None,
            order: TaskOrder::default(),
            generation: 0,
            failed: false,
            _watch: watch,
        };
        rail.refresh(cx);
        rail
    }

    pub(super) fn open_task(&mut self, id: TaskId, cx: &mut Context<Self>) {
        self.expanded = Some(id);
        cx.notify();
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        let store = self.domains.store.clone();
        let stage_number = self.stage;
        let project_id = self.project.clone();
        let ticket_id = self.ticket.clone();
        let spawned = self.domains.runtime.spawn(async move {
            let stage_key = stage_number.to_string();
            let (tasks, workbooks) = tokio::join!(
                store.query(Scope::Ticket, &ticket_id.0, &stage_key, |requests| {
                    let ticket_id = ticket_id.clone();
                    async move {
                        dispatch_list_stage_tasks(
                            &requests,
                            ListStageTasksInput {
                                ticket_id,
                                stage_number,
                            },
                        )
                        .await
                    }
                }),
                TaskWorkbookChoices::load(&store, project_id, ticket_id.clone()),
            );
            tasks.map(|output| (output.tasks.clone(), workbooks))
        });
        cx.spawn(async move |weak, cx| {
            let result = spawned.await;
            let _ = weak.update(cx, |rail, cx| {
                if rail.generation != generation {
                    return;
                }
                match result {
                    Ok(Ok((tasks, workbooks))) => {
                        rail.tasks = Some(tasks);
                        rail.workbooks = workbooks;
                        rail.failed = false;
                    }
                    _ => rail.failed = true,
                }
                cx.notify();
            });
        })
        .detach();
    }
}

fn dependencies(stage: &StageTasks, id: TaskId) -> Vec<&StageTask> {
    stage
        .dependencies
        .iter()
        .filter(|edge| edge.task_id == id)
        .filter_map(|edge| stage.tasks.iter().find(|task| task.id == edge.depends_on))
        .collect()
}

impl TasksRail {
    /// The phase's tasks in the chosen order, each a row that opens the task.
    fn render_list(&self, stage: &StageTasks, cx: &mut Context<Self>) -> Div {
        let done = stage
            .tasks
            .iter()
            .filter(|task| task.progress == TaskProgress::Completed)
            .count();
        let orders = [TaskOrder::Dependencies, TaskOrder::Title];
        let current = orders
            .iter()
            .position(|order| *order == self.order)
            .unwrap_or(0);
        let weak = cx.weak_entity();
        let mut list = div()
            .flex()
            .flex_col()
            .child(div().pt_1().child(rail_switch(
                "tasks-order",
                &[labels::ORDER_DEPENDENCIES, labels::ORDER_TITLE],
                current,
                move |index, _, cx| {
                    let _ = weak.update(cx, |rail, cx| {
                        rail.order = orders[index.min(1)];
                        cx.notify();
                    });
                },
            )))
            .child(rail_section(
                labels::rail_subtitle(&self.name, &labels::completed_summary(done, stage.tasks.len())),
                cx,
            ));
        for task in ordered(stage, self.order) {
            let id = task.id;
            list = list.child(
                RailRow::new(id.0.to_string(), task.title.clone())
                    .mark(marks::task_mark_state(task.progress))
                    .meta(labels::progress_label(task.progress))
                    .opens()
                    .render(cx)
                    .on_click(cx.listener(move |rail, _, _, cx| rail.open_task(id, cx))),
            );
        }
        list
    }

    /// One task: its state, workbooks, fields and the tasks it depends on.
    fn render_task(&self, stage: &StageTasks, task: &StageTask, cx: &mut Context<Self>) -> Div {
        let mut view = div().flex().flex_col().child(
            RailRow::new("task-detail-status", labels::progress_label(task.progress))
                .mark(marks::task_mark_state(task.progress))
                .render(cx),
        );
        if let Some(replacement) = task.superseded_by {
            let name = stage
                .tasks
                .iter()
                .find(|task| task.id == replacement)
                .map_or_else(|| replacement.0.to_string(), |task| task.title.clone());
            view = view
                .child(rail_section(labels::SUPERSEDED_BY, cx))
                .child(name);
        }
        if let Some(marks) = workbook_labels(&task_workbook_ids(stage, task), &self.workbooks, cx) {
            view = view.child(div().py_2().child(marks));
        }
        for (index, field) in stage
            .fields_for(task.kind)
            .iter()
            .filter(|field| field.kind != TaskFieldKind::Workbooks)
            .enumerate()
        {
            if let Some(value) = task.payload.get(&field.name) {
                let content = if field.kind == TaskFieldKind::FileList {
                    task_file_list(value, &self.ticket, self.stage, &self.open_file).into_any_element()
                } else {
                    div()
                        .text_size(px(13.0))
                        .child(labels::payload_text(value))
                        .into_any_element()
                };
                view = view.child(
                    div()
                        .id(("task-field", index))
                        .child(rail_section(field.name.clone(), cx))
                        .child(content),
                );
            }
        }
        let deps = dependencies(stage, task.id);
        if !deps.is_empty() {
            view = view.child(rail_section(labels::DEPENDS_ON, cx));
            for dep in deps {
                let id = dep.id;
                view = view.child(
                    RailRow::new(["task-dependency-", &id.0.to_string()].concat(), dep.title.clone())
                        .mark(marks::task_mark_state(dep.progress))
                        .meta(labels::progress_label(dep.progress))
                        .opens()
                        .render(cx)
                        .on_click(cx.listener(move |rail, _, _, cx| rail.open_task(id, cx))),
                );
            }
        }
        view
    }
}

impl RailDetail for TasksRail {
    fn detail_title(&self) -> Option<SharedString> {
        let id = self.expanded?;
        let task = self
            .tasks
            .as_ref()?
            .tasks
            .iter()
            .find(|task| task.id == id)?;
        Some(task.title.clone().into())
    }

    fn back(&mut self, cx: &mut Context<Self>) {
        self.expanded = None;
        cx.notify();
    }
}

impl Render for TasksRail {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut body = div().flex().flex_col();
        if self.failed {
            body = body.child(rail_failure(
                "tasks-retry",
                labels::STORAGE,
                cx.listener(|rail, _, _, cx| rail.refresh(cx)),
                cx,
            ));
        }
        let Some(stage) = self.tasks.clone() else {
            return body;
        };
        if stage.tasks.is_empty() {
            return body.child(rail_empty(labels::RAIL_EMPTY, cx));
        }
        match self
            .expanded
            .and_then(|id| stage.tasks.iter().find(|task| task.id == id))
        {
            Some(task) => body.child(self.render_task(&stage, task, cx)),
            None => body.child(self.render_list(&stage, cx)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    fn fixture() -> StageTasks {
        serde_json::from_value::<StageTasks>(serde_json::json!({
            "ticketId": "ticket",
            "stageNumber": 1,
            "plan": {
                "planId": "00000000-0000-0000-0000-00000000000a",
                "mode": "hybrid",
                "dynamicFields": [{"name": "Dynamic", "kind": "text", "required": false}],
                "affixedFields": [{"name": "Affixed", "kind": "text", "required": false}]
            },
            "tasks": [
                {"id": "00000000-0000-0000-0000-000000000001", "kind": "dynamic", "title": "First", "payload": {}, "progress": "pending", "createdAt": 0, "updatedAt": 0},
                {"id": "00000000-0000-0000-0000-000000000002", "kind": "dynamic", "title": "Second", "payload": {}, "progress": "pending", "createdAt": 0, "updatedAt": 0}
            ],
            "dependencies": [{
                "taskId": "00000000-0000-0000-0000-000000000002",
                "dependsOn": "00000000-0000-0000-0000-000000000001"
            }]
        }))
        .expect("valid stage tasks fixture")
    }

    #[test]
    fn fields_use_the_pinned_schema_for_each_kind() {
        let stage = fixture();
        assert_eq!(stage.fields_for(stage.tasks[0].kind)[0].name, "Dynamic");
        assert_eq!(
            stage.fields_for(serde_json::from_value(serde_json::json!("affixed")).unwrap())[0].name,
            "Affixed"
        );
    }

    #[test]
    fn dependencies_resolve_the_target_title() {
        let stage = fixture();
        let found = dependencies(&stage, TaskId(Uuid::from_u128(2)));
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].title, "First");
        assert!(dependencies(&stage, TaskId(Uuid::from_u128(1))).is_empty());
    }
}
