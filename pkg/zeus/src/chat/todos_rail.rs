use gpui::prelude::FluentBuilder as _;
use gpui::{
    Context, InteractiveElement as _, IntoElement, ParentElement as _, Render, StatefulInteractiveElement as _,
    Styled as _, Task, Window, div,
};
use gpui_kit::component::{ActiveTheme as _, Selectable as _, Sizable as _, button::ButtonVariants as _};
use tokio::sync::broadcast::error::RecvError;

use crate::application::shell::services::DomainServices;
use crate::components::Button;
use crate::components::marks;
use crate::components::todo_order::{TodoOrder, ordered};
use crate::labels::todo as labels;
use hades::ticket::TicketId;
use hades::todo::{
    ListStageTodosInput, StageTodo, StageTodos, TodoBroadcast, TodoId, TodoProgress, dispatch_list_stage_todos,
};
use hades::utils::events::YachBroadcast;

pub(super) struct TodosRail {
    ticket: TicketId,
    stage: u32,
    name: String,
    domains: DomainServices,
    todos: Option<StageTodos>,
    expanded: Option<TodoId>,
    order: TodoOrder,
    generation: u64,
    failed: bool,
    _watch: Task<()>,
}

impl TodosRail {
    pub(super) fn new(
        ticket: TicketId,
        stage: u32,
        name: String,
        domains: DomainServices,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut events = domains.subscribe();
        let watched = ticket.clone();
        let watch = cx.spawn(async move |weak, cx| {
            loop {
                let refresh = match events.recv().await {
                    Ok(YachBroadcast::Todo(TodoBroadcast::TodosChanged { ticket_id })) => ticket_id == watched,
                    Err(RecvError::Lagged(_)) => true,
                    Err(RecvError::Closed) => break,
                    _ => false,
                };
                if refresh
                    && weak
                        .update(cx, |rail: &mut Self, cx| rail.refresh(cx))
                        .is_err()
                {
                    break;
                }
            }
        });
        let mut rail = Self {
            ticket,
            stage,
            name,
            domains,
            todos: None,
            expanded: None,
            order: TodoOrder::default(),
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
        let requests = self.domains.requests.clone();
        let input = ListStageTodosInput {
            ticket_id: self.ticket.clone(),
            stage_number: self.stage,
        };
        let task = self.domains.runtime.spawn(async move {
            dispatch_list_stage_todos(&requests, input)
                .await
                .map(|output| output.todos)
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |rail, cx| {
                if rail.generation != generation {
                    return;
                }
                match result {
                    Ok(Ok(todos)) => {
                        rail.todos = Some(todos);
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

fn dependencies(stage: &StageTodos, id: TodoId) -> Vec<&StageTodo> {
    stage
        .dependencies
        .iter()
        .filter(|edge| edge.todo_id == id)
        .filter_map(|edge| stage.todos.iter().find(|todo| todo.id == edge.depends_on))
        .collect()
}

impl Render for TodosRail {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let mut body = div().flex().flex_col();
        if self.failed {
            body = body.child(labels::STORAGE);
        }
        if let Some(stage) = &self.todos {
            let done = stage
                .todos
                .iter()
                .filter(|todo| todo.progress == TodoProgress::Completed)
                .count();
            let mut switcher = div().flex().items_center().gap_1();
            for (id, label, order) in [
                (
                    "todos-order-dependencies",
                    labels::ORDER_DEPENDENCIES,
                    TodoOrder::Dependencies,
                ),
                ("todos-order-title", labels::ORDER_TITLE, TodoOrder::Title),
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
                            &labels::completed_summary(done, stage.todos.len()),
                        )),
                )
                .child(switcher);
            for todo in ordered(stage, self.order) {
                let id = todo.id;
                let color = marks::todo_progress_color(todo.progress, cx);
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
                                .child(labels::progress_mark(todo.progress)),
                        )
                        .child(div().flex_1().child(todo.title.clone()))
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
                        .child(labels::progress_label(todo.progress)),
                );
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
                    for field in stage.fields_for(todo.kind) {
                        if let Some(value) = todo.payload.get(&field.name) {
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
        div()
            .id("chat-todos-scroll")
            .size_full()
            .min_h_0()
            .overflow_y_scroll()
            .child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    fn fixture() -> StageTodos {
        serde_json::from_value::<StageTodos>(serde_json::json!({
            "ticketId": "ticket",
            "stageNumber": 1,
            "plan": {
                "planId": "00000000-0000-0000-0000-00000000000a",
                "mode": "hybrid",
                "dynamicFields": [{"name": "Dynamic", "kind": "text", "required": false}],
                "affixedFields": [{"name": "Affixed", "kind": "text", "required": false}]
            },
            "todos": [
                {"id": "00000000-0000-0000-0000-000000000001", "kind": "dynamic", "title": "First", "payload": {}, "progress": "pending", "createdAt": 0, "updatedAt": 0},
                {"id": "00000000-0000-0000-0000-000000000002", "kind": "dynamic", "title": "Second", "payload": {}, "progress": "pending", "createdAt": 0, "updatedAt": 0}
            ],
            "dependencies": [{
                "todoId": "00000000-0000-0000-0000-000000000002",
                "dependsOn": "00000000-0000-0000-0000-000000000001"
            }]
        }))
        .expect("valid stage todos fixture")
    }

    #[test]
    fn fields_use_the_pinned_schema_for_each_kind() {
        let stage = fixture();
        assert_eq!(stage.fields_for(stage.todos[0].kind)[0].name, "Dynamic");
        assert_eq!(
            stage.fields_for(serde_json::from_value(serde_json::json!("affixed")).unwrap())[0].name,
            "Affixed"
        );
    }

    #[test]
    fn dependencies_resolve_the_target_title() {
        let stage = fixture();
        let found = dependencies(&stage, TodoId(Uuid::from_u128(2)));
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].title, "First");
        assert!(dependencies(&stage, TodoId(Uuid::from_u128(1))).is_empty());
    }
}
