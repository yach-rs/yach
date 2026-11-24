use std::{collections::HashMap, rc::Rc};

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, Div, InteractiveElement as _, IntoElement as _, ParentElement as _, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use gpui_kit::component::{ActiveTheme as _, tooltip::Tooltip};

use crate::application::theme;
use crate::components::marks;
use crate::labels::todo as labels;
use hades::project::canvas::CanvasSurface;
use hades::todo::{StageTodo, StageTodos, TodoId, TodoProgress};

pub(crate) type OnSelectTodo = Rc<dyn Fn(TodoId, &mut Window, &mut App)>;
pub(crate) type OnOpenTodos = Rc<dyn Fn(&mut Window, &mut App)>;

pub(crate) struct TodoGraph {
    todos: Option<StageTodos>,
    selected: Option<TodoId>,
}

impl TodoGraph {
    pub(crate) fn new() -> Self {
        Self {
            todos: None,
            selected: None,
        }
    }

    pub(crate) fn set(&mut self, todos: Option<StageTodos>) {
        self.selected = todos.as_ref().and_then(|stage| {
            self.selected
                .filter(|id| stage.todos.iter().any(|todo| todo.id == *id))
                .or_else(|| stage.todos.first().map(|todo| todo.id))
        });
        self.todos = todos;
    }

    pub(crate) fn select(&mut self, id: TodoId) {
        if self
            .todos
            .as_ref()
            .is_some_and(|stage| stage.todos.iter().any(|todo| todo.id == id))
        {
            self.selected = Some(id);
        }
    }

    pub(crate) fn render(
        &self,
        surface: CanvasSurface,
        on_select: OnSelectTodo,
        on_open: OnOpenTodos,
        cx: &App,
    ) -> Option<AnyElement> {
        let stage = self
            .todos
            .as_ref()
            .filter(|stage| !stage.todos.is_empty())?;
        let vertical = surface == CanvasSurface::Flyover;
        let done = stage
            .todos
            .iter()
            .filter(|todo| todo.progress == TodoProgress::Completed)
            .count();
        let theme = cx.theme();
        let graph = graph(stage, self.selected, vertical, on_select, cx);
        let details = self
            .selected
            .and_then(|id| stage.todos.iter().find(|todo| todo.id == id))
            .map(|todo| detail(stage, todo, vertical, cx));
        // Side by side, the graph takes the room left and scrolls; the details keep a fixed, wrapping column.
        let mut body = div().w_full().flex().gap_4();
        if vertical {
            body = body.flex_col();
        }
        body = body.child(graph).children(details);
        if vertical {
            body = body.child(
                div()
                    .id("todo-open-ticket")
                    .cursor_pointer()
                    .text_color(theme.colors.info)
                    .child(labels::OPEN_TODOS_ON_TICKET)
                    .on_click(move |_, window, cx| on_open(window, cx)),
            );
        }
        Some(
            div()
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(theme::section_heading(labels::TODOS))
                        .child(
                            div()
                                .text_color(theme.muted_foreground)
                                .child(labels::completed_summary(done, stage.todos.len())),
                        ),
                )
                .child(body)
                .into_any_element(),
        )
    }
}

const NODE_WIDTH: f32 = 200.0;
const NODE_HEIGHT: f32 = 56.0;
const DETAIL_WIDTH: f32 = 480.0;

/// Lay nodes out on a fixed grid so connector endpoints follow the cards.
fn graph(
    stage: &StageTodos,
    selected: Option<TodoId>,
    vertical: bool,
    on_select: OnSelectTodo,
    cx: &App,
) -> Stateful<Div> {
    let (depths, connected) = layering(stage);
    let mut counts = vec![0usize; stage.todos.len() + 1];
    let mut positions = vec![None; stage.todos.len()];
    let mut isolated = Vec::new();
    let mut width = 0.0f32;
    let mut height = 0.0f32;
    for (index, todo) in stage.todos.iter().enumerate() {
        if !connected[index] {
            isolated.push(todo);
            continue;
        }
        let depth = depths[index];
        let slot = counts[depth];
        counts[depth] += 1;
        let (x, y) = if vertical {
            (slot as f32 * 212.0, depth as f32 * 88.0)
        } else {
            (depth as f32 * 248.0, slot as f32 * 72.0)
        };
        positions[index] = Some((x, y));
        width = width.max(x + NODE_WIDTH);
        height = height.max(y + NODE_HEIGHT);
    }
    let indices: HashMap<_, _> = stage
        .todos
        .iter()
        .enumerate()
        .map(|(index, todo)| (todo.id, index))
        .collect();
    let mut drawing = div().relative().flex_shrink_0().w(px(width)).h(px(height));
    for edge in &stage.dependencies {
        let Some(&(from_x, from_y)) = indices
            .get(&edge.depends_on)
            .and_then(|index| positions[*index].as_ref())
        else {
            continue;
        };
        let Some(&(to_x, to_y)) = indices
            .get(&edge.todo_id)
            .and_then(|index| positions[*index].as_ref())
        else {
            continue;
        };
        let (start_x, start_y, end_x, end_y) = if vertical {
            (
                from_x + NODE_WIDTH / 2.0,
                from_y + NODE_HEIGHT,
                to_x + NODE_WIDTH / 2.0,
                to_y,
            )
        } else {
            (
                from_x + NODE_WIDTH,
                from_y + NODE_HEIGHT / 2.0,
                to_x,
                to_y + NODE_HEIGHT / 2.0,
            )
        };
        if vertical {
            let middle = (start_y + end_y) / 2.0;
            drawing = drawing
                .child(rule(start_x, start_y, start_x, middle, cx))
                .child(rule(start_x, middle, end_x, middle, cx))
                .child(rule(end_x, middle, end_x, end_y, cx));
        } else {
            let middle = (start_x + end_x) / 2.0;
            drawing = drawing
                .child(rule(start_x, start_y, middle, start_y, cx))
                .child(rule(middle, start_y, middle, end_y, cx))
                .child(rule(middle, end_y, end_x, end_y, cx));
        }
    }
    for (index, position) in positions.iter().enumerate() {
        if let Some((x, y)) = position {
            drawing = drawing.child(div().absolute().left(px(*x)).top(px(*y)).child(node(
                &stage.todos[index],
                selected,
                on_select.clone(),
                cx,
            )));
        }
    }
    let mut graph = div().flex().flex_col().gap_3().child(drawing);
    if !isolated.is_empty() {
        let mut group = div().flex().flex_wrap().gap_2();
        for todo in isolated {
            group = group.child(node(todo, selected, on_select.clone(), cx));
        }
        graph = graph
            .child(
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child(labels::NO_DEPENDENCIES),
            )
            .child(group);
    }
    div()
        .id("todo-graph-scroll")
        .when(!vertical, |scroll| scroll.flex_1())
        .min_w_0()
        .overflow_x_scroll()
        .child(graph)
}

/// A one-pixel orthogonal connector segment, as in the stage strip.
fn rule(x1: f32, y1: f32, x2: f32, y2: f32, cx: &App) -> Div {
    div()
        .absolute()
        .left(px(x1.min(x2)))
        .top(px(y1.min(y2)))
        .w(px((x2 - x1).abs().max(1.0)))
        .h(px((y2 - y1).abs().max(1.0)))
        .bg(cx.theme().border)
}

fn layering(stage: &StageTodos) -> (Vec<usize>, Vec<bool>) {
    let indices: HashMap<_, _> = stage
        .todos
        .iter()
        .enumerate()
        .map(|(index, todo)| (todo.id, index))
        .collect();
    let edges: Vec<_> = stage
        .dependencies
        .iter()
        .filter_map(|edge| Some((*indices.get(&edge.depends_on)?, *indices.get(&edge.todo_id)?)))
        .collect();
    let mut depths = vec![0usize; stage.todos.len()];
    let mut connected = vec![false; stage.todos.len()];
    for &(from, to) in &edges {
        connected[from] = true;
        connected[to] = true;
    }
    for _ in 0..stage.todos.len() {
        let previous = depths.clone();
        for &(from, to) in &edges {
            depths[to] = depths[to].max((previous[from] + 1).min(stage.todos.len()));
        }
        if previous == depths {
            break;
        }
    }
    (depths, connected)
}

fn node(todo: &StageTodo, selected: Option<TodoId>, on_select: OnSelectTodo, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    let id = todo.id;
    let title = todo.title.clone();
    div()
        .id(id.0.to_string())
        .cursor_pointer()
        .w(px(NODE_WIDTH))
        .h(px(NODE_HEIGHT))
        .overflow_hidden()
        .p_2()
        .tooltip(move |window, cx| Tooltip::new(title.clone()).build(window, cx))
        .border_1()
        .border_color(if selected == Some(id) { theme.blue } else { theme.border })
        .rounded(px(4.0))
        .when(selected == Some(id), |card| card.bg(theme.secondary))
        .child(
            div()
                .flex()
                .min_w_0()
                .gap_1()
                .child(
                    progress_text(todo.progress, cx)
                        .flex_none()
                        .child(labels::progress_mark(todo.progress)),
                )
                .child(div().min_w_0().truncate().child(todo.title.clone())),
        )
        .child(
            progress_text(todo.progress, cx)
                .pl_4()
                .child(labels::progress_label(todo.progress)),
        )
        .on_click(move |_, window, cx| on_select(id, window, cx))
}

fn progress_text(progress: TodoProgress, cx: &App) -> Div {
    div().text_color(marks::todo_progress_color(progress, cx))
}

fn detail(stage: &StageTodos, todo: &StageTodo, vertical: bool, cx: &App) -> Div {
    let theme = cx.theme();
    let mut detail = div()
        .flex()
        .flex_col()
        .gap_2()
        .p_3()
        .min_w_0()
        .border_color(theme.border)
        .when(vertical, |pane| pane.border_t_1())
        .when(!vertical, |pane| pane.flex_none().w(px(DETAIL_WIDTH)).border_l_1())
        .child(theme::section_heading(todo.title.clone()))
        .child(progress_text(todo.progress, cx).child(labels::progress_label(todo.progress)))
        .child(div().w_full().h(px(1.0)).bg(theme.border));
    for field in stage.fields_for(todo.kind) {
        if let Some(value) = todo.payload.get(&field.name) {
            detail = detail
                .child(
                    div()
                        .text_color(theme.muted_foreground)
                        .child(field.name.clone()),
                )
                .child(labels::payload_text(value));
        }
    }
    detail
}

#[cfg(test)]
mod tests {
    use uuid::Uuid;

    use super::*;
    use hades::ticket::TicketId;

    fn id(number: u128) -> TodoId {
        TodoId(Uuid::from_u128(number))
    }

    fn stage() -> StageTodos {
        StageTodos {
            ticket_id: TicketId("ticket".into()),
            stage_number: 1,
            plan: None,
            todos: (1..=4)
                .map(|number| {
                    serde_json::from_value(serde_json::json!({
                        "id": id(number),
                        "kind": "dynamic",
                        "title": "todo",
                        "payload": {},
                        "progress": "pending",
                        "createdAt": 0,
                        "updatedAt": 0
                    }))
                    .unwrap()
                })
                .collect(),
            dependencies: vec![
                serde_json::from_value(serde_json::json!({"todoId": id(2), "dependsOn": id(1)})).unwrap(),
                serde_json::from_value(serde_json::json!({"todoId": id(3), "dependsOn": id(2)})).unwrap(),
            ],
        }
    }

    #[test]
    fn assigns_depth_and_identifies_unconnected_todos() {
        let (depths, connected) = layering(&stage());
        assert_eq!(depths, [0, 1, 2, 0]);
        assert_eq!(connected, [true, true, true, false]);
    }

    #[test]
    fn caps_cycles() {
        let mut input = stage();
        input
            .dependencies
            .push(serde_json::from_value(serde_json::json!({"todoId": id(1), "dependsOn": id(3)})).unwrap());
        assert!(
            layering(&input)
                .0
                .iter()
                .all(|depth| *depth <= input.todos.len())
        );
    }

    #[test]
    fn retains_or_replaces_selection_on_refresh() {
        let mut graph = TodoGraph::new();
        graph.set(Some(stage()));
        assert_eq!(graph.selected, Some(id(1)));
        graph.select(id(2));
        graph.set(Some(stage()));
        assert_eq!(graph.selected, Some(id(2)));
        let mut changed = stage();
        changed.todos.remove(1);
        graph.set(Some(changed));
        assert_eq!(graph.selected, Some(id(1)));
        graph.set(None);
        assert_eq!(graph.selected, None);
    }
}
