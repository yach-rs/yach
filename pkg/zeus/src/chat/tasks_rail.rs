use gpui::prelude::FluentBuilder as _;
use gpui::{
    Context, InteractiveElement as _, IntoElement, ParentElement as _, Render, StatefulInteractiveElement as _,
    Styled as _, Subscription, Window, div,
};
use gpui_kit::component::{ActiveTheme as _, Selectable as _, Sizable as _, button::ButtonVariants as _};

use crate::application::shell::services::DomainServices;
use crate::components::Button;
use crate::components::marks;
use crate::components::project_store::ProjectStore;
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
        stage: u32,
        name: String,
        domains: DomainServices,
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

impl Render for TasksRail {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let mut body = div().flex().flex_col();
        if self.failed {
            body = body.child(labels::STORAGE);
        }
        if self.tasks.as_ref().is_some_and(|stage| stage.tasks.is_empty()) {
            body = body.child(div().text_color(theme.muted_foreground).child(labels::RAIL_EMPTY));
        } else if let Some(stage) = &self.tasks {
            let done = stage
                .tasks
                .iter()
                .filter(|task| task.progress == TaskProgress::Completed)
                .count();
            let mut switcher = div().flex().items_center().gap_1();
            for (id, label, order) in [
                (
                    "tasks-order-dependencies",
                    labels::ORDER_DEPENDENCIES,
                    TaskOrder::Dependencies,
                ),
                ("tasks-order-title", labels::ORDER_TITLE, TaskOrder::Title),
            ] {
                switcher = switcher.child(
                    Button::new(id)
                        .ghost()
                        .xsmall()
                        .label(label)
                        .selected(self.order == order)
                        .on_click(cx.listener(move |rail, _, _, cx| {
                            rail.order = order;
                            cx.notify();
                        })),
                );
            }
            body = body
                .child(
                    div()
                        .text_color(theme.muted_foreground)
                        .child(labels::rail_subtitle(
                            &self.name,
                            &labels::completed_summary(done, stage.tasks.len()),
                        )),
                )
                .child(switcher);
            for task in ordered(stage, self.order) {
                let id = task.id;
                let color = marks::task_progress_color(task.progress, cx);
                let open = self.expanded == Some(id);
                let mut row = div()
                    .flex()
                    .flex_col()
                    .p_2()
                    .border_t_1()
                    .border_color(theme.border)
                    .when(open, |row| row.bg(theme.secondary));
                row = row.child(
                    div()
                        .id(id.0.to_string())
                        .cursor_pointer()
                        .flex()
                        .gap_2()
                        .child(
                            div()
                                .text_color(color)
                                .child(labels::progress_mark(task.progress)),
                        )
                        .child(div().flex_1().child(task.title.clone()))
                        .child(if open {
                            labels::EXPANDED_MARK
                        } else {
                            labels::COLLAPSED_MARK
                        })
                        .on_click(cx.listener(move |rail, _, _, cx| {
                            rail.expanded = if rail.expanded == Some(id) { None } else { Some(id) };
                            cx.notify();
                        })),
                );
                row = row.child(
                    div()
                        .pl_4()
                        .text_color(color)
                        .child(labels::progress_label(task.progress)),
                );
                if let Some(marks) = workbook_labels(&task_workbook_ids(stage, task), &self.workbooks, cx) {
                    row = row.child(div().pl_4().pt_1().child(marks));
                }
                if open {
                    let mut details = div()
                        .ml_4()
                        .mt_2()
                        .pt_2()
                        .border_t_1()
                        .border_color(theme.border)
                        .flex()
                        .flex_col()
                        .gap_1();
                    for field in stage
                        .fields_for(task.kind)
                        .iter()
                        .filter(|field| field.kind != TaskFieldKind::Workbooks)
                    {
                        if let Some(value) = task.payload.get(&field.name) {
                            details = details
                                .child(
                                    div()
                                        .text_color(theme.muted_foreground)
                                        .child(field.name.clone()),
                                )
                                .child(labels::payload_text(value));
                        }
                    }
                    let deps = dependencies(stage, id);
                    if !deps.is_empty() {
                        details = details.child(
                            div()
                                .text_color(theme.muted_foreground)
                                .child(labels::DEPENDS_ON),
                        );
                        for dep in deps {
                            details = details.child(
                                div()
                                    .flex()
                                    .gap_1()
                                    .child(dep.title.clone())
                                    .child(labels::DEPENDENCY_SEPARATOR)
                                    .child(labels::progress_label(dep.progress)),
                            );
                        }
                    }
                    row = row.child(details);
                }
                body = body.child(row);
            }
        }
        body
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
