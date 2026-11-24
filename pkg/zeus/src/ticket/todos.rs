use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, Canvas, Div, InteractiveElement as _, IntoElement as _, ParentElement as _, PathBuilder, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window, canvas, div, px,
};
use layout::core::base::Orientation;
use layout::core::format::{ClipHandle, RenderBackend};
use layout::core::geometry::{Point as LayoutPoint, Position};
use layout::core::style::StyleAttr;
use layout::std_shapes::shapes::{Arrow, Element, LineEndKind, ShapeKind};
use layout::topo::layout::VisualGraph;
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
/// The clear space layout-rs keeps around each card, applied on every side.
const NODE_GAP: f32 = 20.0;

/// The connected todos as a laid-out DAG, then the todos with no dependencies either way.
fn graph(
    stage: &StageTodos,
    selected: Option<TodoId>,
    vertical: bool,
    on_select: OnSelectTodo,
    cx: &App,
) -> Stateful<Div> {
    let connected = connected(stage);
    let placement = place(stage, &connected, vertical);
    let mut drawing = div()
        .relative()
        .flex_shrink_0()
        .w(px(placement.width))
        .h(px(placement.height))
        .child(edge_paths(placement.edges).absolute().top_0().left_0().size_full());
    for (index, card) in placement.cards.iter().enumerate() {
        if let Some((x, y)) = card {
            drawing = drawing.child(div().absolute().left(px(*x)).top(px(*y)).child(node(
                &stage.todos[index],
                selected,
                on_select.clone(),
                cx,
            )));
        }
    }
    let isolated: Vec<_> = stage
        .todos
        .iter()
        .enumerate()
        .filter(|(index, _)| !connected[*index])
        .map(|(_, todo)| todo)
        .collect();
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

/// Cards placed and edges routed by layout-rs's layered DAG layout, in top-left-origin pixels.
struct Placement {
    cards: Vec<Option<(f32, f32)>>,
    edges: Vec<Vec<(LayoutPoint, LayoutPoint)>>,
    width: f32,
    height: f32,
}

/// Collects the routed edges layout-rs plays back; cards are drawn by GPUI, so the rest is ignored.
#[derive(Default)]
struct EdgeRecorder {
    edges: Vec<Vec<(LayoutPoint, LayoutPoint)>>,
}

impl RenderBackend for EdgeRecorder {
    fn draw_rect(&mut self, _: LayoutPoint, _: LayoutPoint, _: &StyleAttr, _: Option<String>, _: Option<ClipHandle>) {}
    fn draw_line(&mut self, _: LayoutPoint, _: LayoutPoint, _: &StyleAttr, _: Option<String>) {}
    fn draw_circle(&mut self, _: LayoutPoint, _: LayoutPoint, _: &StyleAttr, _: Option<String>) {}
    fn draw_text(&mut self, _: LayoutPoint, _: &str, _: &StyleAttr) {}
    fn draw_arrow(
        &mut self,
        path: &[(LayoutPoint, LayoutPoint)],
        _: bool,
        _: (bool, bool),
        _: &StyleAttr,
        _: Option<String>,
        _: &str,
    ) {
        if path.len() >= 2 {
            self.edges.push(path.to_vec());
        }
    }
    fn create_clip(&mut self, _: LayoutPoint, _: LayoutPoint, _: usize) -> ClipHandle {
        0
    }
}

/// Lays the connected todos out left to right (top to bottom in the flyover), edges from dependency to dependent.
fn place(stage: &StageTodos, connected: &[bool], vertical: bool) -> Placement {
    let orientation = if vertical {
        Orientation::TopToBottom
    } else {
        Orientation::LeftToRight
    };
    let mut graph = VisualGraph::new(orientation);
    let size = LayoutPoint::new(f64::from(NODE_WIDTH), f64::from(NODE_HEIGHT));
    let handles: Vec<_> = stage
        .todos
        .iter()
        .enumerate()
        .map(|(index, _)| {
            connected[index].then(|| {
                let mut element = Element::create(ShapeKind::new_box(""), StyleAttr::simple(), orientation, size);
                element.pos = Position::new(
                    LayoutPoint::zero(),
                    size,
                    LayoutPoint::zero(),
                    LayoutPoint::splat(f64::from(NODE_GAP)),
                );
                graph.add_node(element)
            })
        })
        .collect();
    let indices: HashMap<_, _> = stage
        .todos
        .iter()
        .enumerate()
        .map(|(index, todo)| (todo.id, index))
        .collect();
    for edge in &stage.dependencies {
        let from = indices.get(&edge.depends_on).and_then(|index| handles[*index]);
        let to = indices.get(&edge.todo_id).and_then(|index| handles[*index]);
        if let (Some(from), Some(to)) = (from, to) {
            let arrow = Arrow {
                end: LineEndKind::None,
                ..Arrow::default()
            };
            graph.add_edge(arrow, from, to);
        }
    }
    let mut recorder = EdgeRecorder::default();
    if graph.num_nodes() > 0 {
        graph.do_it(false, false, false, &mut recorder);
    }
    let boxes: Vec<_> = handles
        .iter()
        .map(|handle| handle.map(|handle| graph.pos(handle).bbox(false)))
        .collect();
    // Shift everything so the drawing starts at the origin.
    let points = boxes
        .iter()
        .flatten()
        .flat_map(|(top_left, bottom_right)| [*top_left, *bottom_right])
        .chain(recorder.edges.iter().flatten().flat_map(|(a, b)| [*a, *b]));
    let (mut min, mut max) = (LayoutPoint::splat(f64::MAX), LayoutPoint::splat(f64::MIN));
    for point in points {
        min = LayoutPoint::new(min.x.min(point.x), min.y.min(point.y));
        max = LayoutPoint::new(max.x.max(point.x), max.y.max(point.y));
    }
    if min.x > max.x {
        return Placement {
            cards: vec![None; stage.todos.len()],
            edges: Vec::new(),
            width: 0.0,
            height: 0.0,
        };
    }
    Placement {
        cards: boxes
            .iter()
            .map(|card| card.map(|(top_left, _)| ((top_left.x - min.x) as f32, (top_left.y - min.y) as f32)))
            .collect(),
        edges: recorder
            .edges
            .into_iter()
            .map(|path| path.into_iter().map(|(a, b)| (a.sub(min), b.sub(min))).collect())
            .collect(),
        width: (max.x - min.x) as f32,
        height: (max.y - min.y) as f32,
    }
}

/// Paints layout-rs's routed edges: the first pair is a start and its exit control, then each pair is an entry
/// control and an end, the following curve's first control mirroring the previous one (SVG `C`, then `S`).
fn edge_paths(edges: Vec<Vec<(LayoutPoint, LayoutPoint)>>) -> Canvas<()> {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, cx| {
            let at = |point: LayoutPoint| bounds.origin + gpui::point(px(point.x as f32), px(point.y as f32));
            let mut path = PathBuilder::stroke(px(1.0));
            for edge in &edges {
                path.move_to(at(edge[0].0));
                let mut control = edge[0].1;
                let mut end = edge[0].0;
                for (index, &(entry, next)) in edge.iter().enumerate().skip(1) {
                    let exit = if index == 1 { control } else { end.scale(2.0).sub(control) };
                    path.cubic_bezier_to(at(next), at(exit), at(entry));
                    control = entry;
                    end = next;
                }
            }
            if let Ok(path) = path.build() {
                window.paint_path(path, cx.theme().border);
            }
        },
    )
}

/// Which todos take part in at least one dependency between known todos.
fn connected(stage: &StageTodos) -> Vec<bool> {
    let known: HashSet<_> = stage.todos.iter().map(|todo| todo.id).collect();
    let mut linked = HashSet::new();
    for edge in &stage.dependencies {
        if known.contains(&edge.depends_on) && known.contains(&edge.todo_id) {
            linked.insert(edge.depends_on);
            linked.insert(edge.todo_id);
        }
    }
    stage.todos.iter().map(|todo| linked.contains(&todo.id)).collect()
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
    fn identifies_unconnected_todos() {
        assert_eq!(connected(&stage()), [true, true, true, false]);
    }

    #[test]
    fn places_chain_in_order_and_routes_each_edge() {
        let input = stage();
        let placement = place(&input, &connected(&input), false);
        let x: Vec<_> = placement.cards.iter().map(|card| card.map(|(x, _)| x)).collect();
        assert!(x[0].unwrap() < x[1].unwrap() && x[1].unwrap() < x[2].unwrap());
        assert!(x[3].is_none());
        assert_eq!(placement.edges.len(), 2);
    }

    #[test]
    fn lays_out_cycles() {
        let mut input = stage();
        input
            .dependencies
            .push(serde_json::from_value(serde_json::json!({"todoId": id(1), "dependsOn": id(3)})).unwrap());
        let placement = place(&input, &connected(&input), true);
        assert!(placement.cards[..3].iter().all(Option::is_some));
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
