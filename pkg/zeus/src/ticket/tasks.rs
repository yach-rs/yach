use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, Canvas, Div, InteractiveElement as _, IntoElement as _, ParentElement as _, PathBuilder, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window, canvas, div, px,
};
use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Selectable as _, Sizable as _, scroll::ScrollableElement as _, tooltip::Tooltip,
};
use layout::core::base::Orientation;
use layout::core::format::{ClipHandle, RenderBackend};
use layout::core::geometry::{Point as LayoutPoint, Position};
use layout::core::style::StyleAttr;
use layout::std_shapes::shapes::{Arrow, Element, LineEndKind, ShapeKind};
use layout::topo::layout::VisualGraph;

use crate::application::theme;
use crate::components::Button;
use crate::components::marks;
use crate::components::marks::legend_entry;
use crate::components::task_workbooks::{TaskWorkbookChoices, task_workbook_ids, workbook_labels};
use crate::labels::status_bar as status_labels;
use crate::labels::tasks as labels;
use hades::project::WorkbookLevel;
use hades::project::canvas::CanvasSurface;
use hades::tasks::{StageTask, StageTasks, TaskFieldKind, TaskId, TaskKind, TaskProgress};
use serde_json::Value;

pub(crate) type OnSelectTask = Rc<dyn Fn(TaskId, &mut Window, &mut App)>;
pub(crate) type OnOpenTasks = Rc<dyn Fn(&mut Window, &mut App)>;
/// Replaces a task's field values; the task graph uses it to change which workbooks a task names.
pub(crate) type OnSetPayload = Rc<dyn Fn(TaskId, BTreeMap<String, Value>, &mut Window, &mut App)>;

pub(crate) struct TaskGraph {
    tasks: Option<StageTasks>,
    selected: Option<TaskId>,
    workbooks: TaskWorkbookChoices,
}

impl TaskGraph {
    pub(crate) fn new() -> Self {
        Self {
            tasks: None,
            selected: None,
            workbooks: TaskWorkbookChoices::default(),
        }
    }

    /// The project's workbooks, for task labels and the sidebar's workbook choice.
    pub(crate) fn set_workbooks(&mut self, workbooks: TaskWorkbookChoices) {
        self.workbooks = workbooks;
    }

    pub(crate) fn set(&mut self, tasks: Option<StageTasks>) {
        self.selected = tasks.as_ref().and_then(|stage| {
            self.selected
                .filter(|id| stage.tasks.iter().any(|task| task.id == *id))
                .or_else(|| stage.tasks.first().map(|task| task.id))
        });
        self.tasks = tasks;
    }

    pub(crate) fn select(&mut self, id: TaskId) {
        if self
            .tasks
            .as_ref()
            .is_some_and(|stage| stage.tasks.iter().any(|task| task.id == id))
        {
            self.selected = Some(id);
        }
    }

    pub(crate) fn render(
        &self,
        surface: CanvasSurface,
        on_select: OnSelectTask,
        on_open: OnOpenTasks,
        on_payload: OnSetPayload,
        cx: &App,
    ) -> Option<AnyElement> {
        let stage = self
            .tasks
            .as_ref()
            .filter(|stage| !stage.tasks.is_empty())?;
        let vertical = surface == CanvasSurface::Flyover;
        let done = stage
            .tasks
            .iter()
            .filter(|task| task.progress == TaskProgress::Completed)
            .count();
        let theme = cx.theme();
        let graph = graph(stage, self.selected, vertical, &self.workbooks, on_select, cx);
        let details = self
            .selected
            .and_then(|id| stage.tasks.iter().find(|task| task.id == id))
            .map(|task| detail(stage, task, vertical, &self.workbooks, on_payload, cx));
        // Side by side, the graph takes the room left and scrolls; the details keep a fixed, wrapping column.
        let mut body = div().w_full().flex().gap_4();
        if vertical {
            body = body.flex_col();
        }
        body = body.child(graph).children(details);
        if vertical {
            body = body.child(
                div()
                    .id("task-open-ticket")
                    .cursor_pointer()
                    .text_color(theme.colors.info)
                    .child(labels::OPEN_TASKS_ON_TICKET)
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
                        .child(theme::section_heading(labels::TASKS))
                        .child(
                            div()
                                .text_color(theme.muted_foreground)
                                .child(labels::completed_summary(done, stage.tasks.len())),
                        ),
                )
                .child(legend(cx))
                .child(body)
                .into_any_element(),
        )
    }
}

const NODE_WIDTH: f32 = 224.0;
/// Room for a two-line title over one status line.
const NODE_HEIGHT: f32 = 76.0;
const DETAIL_WIDTH: f32 = 480.0;
/// The clear space layout-rs keeps around each card, applied on every side.
const NODE_GAP: f32 = 12.0;
/// The clear space between layers, on each side of a card along the flow.
const LAYER_GAP: f32 = 36.0;

/// The connected tasks as a laid-out DAG, then the tasks with no dependencies either way.
fn graph(
    stage: &StageTasks,
    selected: Option<TaskId>,
    vertical: bool,
    workbooks: &TaskWorkbookChoices,
    on_select: OnSelectTask,
    cx: &App,
) -> AnyElement {
    let connected = connected(stage);
    let placement = place(stage, &connected, vertical);
    let mut drawing = div()
        .relative()
        .flex_shrink_0()
        .w(px(placement.width))
        .h(px(placement.height))
        .child(
            edge_paths(
                &placement,
                selected.and_then(|id| stage.tasks.iter().position(|task| task.id == id)),
                vertical,
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        );
    for (index, card) in placement.cards.iter().enumerate() {
        if let Some((x, y)) = card {
            drawing = drawing.child(div().absolute().left(px(*x)).top(px(*y)).child(node(
                stage,
                &stage.tasks[index],
                selected,
                workbooks,
                on_select.clone(),
                cx,
            )));
        }
    }
    let isolated: Vec<_> = stage
        .tasks
        .iter()
        .enumerate()
        .filter(|(index, _)| !connected[*index])
        .map(|(_, task)| task)
        .collect();
    let mut graph = div().flex().flex_col().gap_3().child(drawing);
    if !isolated.is_empty() {
        let mut group = div().flex().flex_wrap().gap_2();
        for task in isolated {
            group = group.child(node(stage, task, selected, workbooks, on_select.clone(), cx));
        }
        graph = graph
            .child(
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child(labels::NO_DEPENDENCIES),
            )
            .child(group);
    }
    // Room under the graph for Kit's horizontal scrollbar, so it never sits on the cards.
    div()
        .id("task-graph-scroll")
        .when(!vertical, |scroll| scroll.flex_1())
        .min_w_0()
        .pb(px(12.0))
        .child(graph)
        .overflow_x_scrollbar()
        .into_any_element()
}

/// What each card mark means, drawn as the cards draw it, in the status bar's words and order.
fn legend(cx: &App) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(12.0))
        .text_size(px(12.0))
        .text_color(cx.theme().muted_foreground)
        .child(legend_entry(
            progress_mark(TaskProgress::Pending, true, cx),
            status_labels::UPCOMING,
        ))
        .child(legend_entry(
            progress_mark(TaskProgress::Pending, false, cx),
            labels::BLOCKED,
        ))
        .child(legend_entry(
            progress_mark(TaskProgress::Claimed, false, cx),
            status_labels::CURRENT,
        ))
        .child(legend_entry(
            progress_mark(TaskProgress::Submitted, false, cx),
            status_labels::APPROVAL,
        ))
        .child(legend_entry(
            progress_mark(TaskProgress::Completed, false, cx),
            status_labels::COMPLETED,
        ))
}

/// Cards placed and edges routed by layout-rs's layered DAG layout, in top-left-origin pixels.
struct Placement {
    cards: Vec<Option<(f32, f32)>>,
    edges: Vec<PlacedEdge>,
    width: f32,
    height: f32,
}

/// One dependency edge: the task it leaves, the task it enters, and the points it passes between them.
struct PlacedEdge {
    from: usize,
    to: usize,
    via: Vec<(f32, f32)>,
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

/// Lays the connected tasks out left to right (top to bottom in the flyover), edges from dependency to dependent.
fn place(stage: &StageTasks, connected: &[bool], vertical: bool) -> Placement {
    let orientation = if vertical {
        Orientation::TopToBottom
    } else {
        Orientation::LeftToRight
    };
    let mut graph = VisualGraph::new(orientation);
    let size = LayoutPoint::new(f64::from(NODE_WIDTH), f64::from(NODE_HEIGHT));
    let handles: Vec<_> = stage
        .tasks
        .iter()
        .enumerate()
        .map(|(index, _)| {
            connected[index].then(|| {
                let mut element = Element::create(ShapeKind::new_box(""), StyleAttr::simple(), orientation, size);
                // Wide gaps along the flow leave room for the curves; siblings within a layer sit close.
                let halo = if vertical {
                    LayoutPoint::new(f64::from(NODE_GAP), f64::from(LAYER_GAP))
                } else {
                    LayoutPoint::new(f64::from(LAYER_GAP), f64::from(NODE_GAP))
                };
                element.pos = Position::new(LayoutPoint::zero(), size, LayoutPoint::zero(), halo);
                graph.add_node(element)
            })
        })
        .collect();
    let indices: HashMap<_, _> = stage
        .tasks
        .iter()
        .enumerate()
        .map(|(index, task)| (task.id, index))
        .collect();
    for edge in &stage.dependencies {
        let from = indices
            .get(&edge.depends_on)
            .and_then(|index| handles[*index]);
        let to = indices.get(&edge.task_id).and_then(|index| handles[*index]);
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
            cards: vec![None; stage.tasks.len()],
            edges: Vec::new(),
            width: 0.0,
            height: 0.0,
        };
    }
    let shift = |point: LayoutPoint| ((point.x - min.x) as f32, (point.y - min.y) as f32);
    // Each recorded curve is matched back to its two cards by its ends; only its middle points are kept, as
    // the ends are redrawn at the cards' ports.
    let nearest = |point: LayoutPoint| {
        boxes
            .iter()
            .enumerate()
            .filter_map(|(index, card)| {
                card.map(|(top_left, bottom_right)| {
                    let dx = (top_left.x - point.x)
                        .max(point.x - bottom_right.x)
                        .max(0.0);
                    let dy = (top_left.y - point.y)
                        .max(point.y - bottom_right.y)
                        .max(0.0);
                    (index, dx * dx + dy * dy)
                })
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(index, _)| index)
    };
    let depends: HashSet<_> = stage
        .dependencies
        .iter()
        .filter_map(|edge| Some((*indices.get(&edge.depends_on)?, *indices.get(&edge.task_id)?)))
        .collect();
    let edges = recorder
        .edges
        .into_iter()
        .filter_map(|path| {
            let anchors: Vec<_> = std::iter::once(path[0].0)
                .chain(path.iter().skip(1).map(|pair| pair.1))
                .collect();
            let (mut from, mut to) = (nearest(*anchors.first()?)?, nearest(*anchors.last()?)?);
            let mut via: Vec<_> = anchors[1..anchors.len() - 1]
                .iter()
                .map(|point| shift(*point))
                .collect();
            // A cycle's edge may come back reversed; keep the dependency's direction.
            if !depends.contains(&(from, to)) && depends.contains(&(to, from)) {
                (from, to) = (to, from);
                via.reverse();
            }
            (from != to).then_some(PlacedEdge { from, to, via })
        })
        .collect();
    Placement {
        cards: boxes
            .iter()
            .map(|card| card.map(|(top_left, _)| shift(top_left)))
            .collect(),
        edges,
        width: (max.x - min.x) as f32,
        height: (max.y - min.y) as f32,
    }
}

/// Draws each edge from the dependency's outgoing side to the dependent's incoming side through its routed middle
/// points, every segment leaving and arriving along the flow. Edges touching the selected task draw on top in the
/// selection colour.
fn edge_paths(placement: &Placement, selected: Option<usize>, vertical: bool) -> Canvas<()> {
    let ports = |index: usize, outgoing: bool| {
        let (x, y) = placement.cards[index].unwrap_or_default();
        match (vertical, outgoing) {
            (false, true) => (x + NODE_WIDTH, y + NODE_HEIGHT / 2.0),
            (false, false) => (x, y + NODE_HEIGHT / 2.0),
            (true, true) => (x + NODE_WIDTH / 2.0, y + NODE_HEIGHT),
            (true, false) => (x + NODE_WIDTH / 2.0, y),
        }
    };
    let routes: Vec<(bool, Vec<(f32, f32)>)> = placement
        .edges
        .iter()
        .map(|edge| {
            let points = std::iter::once(ports(edge.from, true))
                .chain(edge.via.iter().copied())
                .chain(std::iter::once(ports(edge.to, false)))
                .collect();
            (
                selected.is_some_and(|index| index == edge.from || index == edge.to),
                points,
            )
        })
        .collect();
    canvas(
        |_, _, _| {},
        move |bounds, _, window, cx| {
            let at = |(x, y): (f32, f32)| bounds.origin + gpui::point(px(x), px(y));
            for (highlighted, width, color) in [(false, 1.0, cx.theme().border), (true, 1.5, cx.theme().blue)] {
                let mut path = PathBuilder::stroke(px(width));
                for (_, points) in routes.iter().filter(|(touches, _)| *touches == highlighted) {
                    path.move_to(at(points[0]));
                    for pair in points.windows(2) {
                        let ((ax, ay), (bx, by)) = (pair[0], pair[1]);
                        let (a, b) = if vertical {
                            let bend = (by - ay) / 2.0;
                            ((ax, ay + bend), (bx, by - bend))
                        } else {
                            let bend = (bx - ax) / 2.0;
                            ((ax + bend, ay), (bx - bend, by))
                        };
                        path.cubic_bezier_to(at(pair[1]), at(a), at(b));
                    }
                }
                if let Ok(path) = path.build() {
                    window.paint_path(path, color);
                }
            }
        },
    )
}

/// Which tasks take part in at least one dependency between known tasks.
fn connected(stage: &StageTasks) -> Vec<bool> {
    let known: HashSet<_> = stage.tasks.iter().map(|task| task.id).collect();
    let mut linked = HashSet::new();
    for edge in &stage.dependencies {
        if known.contains(&edge.depends_on) && known.contains(&edge.task_id) {
            linked.insert(edge.depends_on);
            linked.insert(edge.task_id);
        }
    }
    stage
        .tasks
        .iter()
        .map(|task| linked.contains(&task.id))
        .collect()
}

/// One task card: its state mark, number and title up to two lines, then a quiet line naming what a blocked task
/// waits on and who owns it, when there is either. Finished tasks recede.
fn node(
    stage: &StageTasks,
    task: &StageTask,
    selected: Option<TaskId>,
    workbooks: &TaskWorkbookChoices,
    on_select: OnSelectTask,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let id = task.id;
    let is_selected = selected == Some(id);
    let done = task.progress == TaskProgress::Completed;
    let (number, title) = split_number(&task.title);
    let unmet: Vec<String> = stage
        .dependencies
        .iter()
        .filter(|edge| edge.task_id == id)
        .filter_map(|edge| stage.tasks.iter().find(|other| other.id == edge.depends_on))
        .filter(|other| other.progress != TaskProgress::Completed)
        .map(|other| {
            let (number, title) = split_number(&other.title);
            number.unwrap_or(title).to_owned()
        })
        .collect();
    let ready = task.progress == TaskProgress::Pending && unmet.is_empty();
    // The mark and its colour carry the state; words appear only for what they can't show: what a blocked
    // task waits on, and who owns it.
    let waits = (task.progress == TaskProgress::Pending && !ready).then(|| labels::waits_on(&unmet));
    let owner = task
        .payload
        .get("owner")
        .and_then(serde_json::Value::as_str)
        .filter(|owner| !owner.is_empty());
    let status = match (waits, owner) {
        (Some(waits), Some(owner)) => Some(labels::with_owner(&waits, owner)),
        (Some(waits), None) => Some(waits),
        (None, Some(owner)) => Some(owner.to_owned()),
        (None, None) => None,
    };
    let full_title = task.title.clone();
    div()
        .id(id.0.to_string())
        .cursor_pointer()
        .w(px(NODE_WIDTH))
        .h(px(NODE_HEIGHT))
        .overflow_hidden()
        .px(px(10.0))
        .py(px(8.0))
        .flex()
        .flex_col()
        .justify_between()
        .border_1()
        .border_color(if is_selected { theme.blue } else { theme.border })
        .rounded(px(4.0))
        // Opaque, so an edge passing behind a card never shows through it.
        .bg(if is_selected { theme.secondary } else { theme.background })
        .hover({
            let hover = theme.muted_foreground;
            move |card| card.border_color(hover)
        })
        .tooltip(move |window, cx| Tooltip::new(full_title.clone()).build(window, cx))
        .child(
            div()
                .flex()
                .items_start()
                .gap(px(8.0))
                .child(
                    div()
                        .flex_none()
                        .mt(px(4.0))
                        .child(progress_mark(task.progress, ready, cx)),
                )
                .children(number.map(|number| {
                    div()
                        .flex_none()
                        .text_size(px(12.0))
                        .line_height(px(18.0))
                        .text_color(theme.muted_foreground)
                        .child(theme::mono_text(number.to_owned()))
                }))
                .child(
                    div()
                        .min_w_0()
                        .text_size(px(13.0))
                        .line_height(px(18.0))
                        .line_clamp(2)
                        .text_color(if done { theme.muted_foreground } else { theme.foreground })
                        .child(title.to_owned()),
                ),
        )
        .children(status.map(|status| {
            div()
                .pl(px(18.0))
                .text_size(px(12.0))
                .truncate()
                .text_color(theme.muted_foreground)
                .child(status)
        }))
        .children(
            workbook_labels(&task_workbook_ids(stage, task), workbooks, cx).map(|marks| {
                div()
                    .pl(px(18.0))
                    .overflow_hidden()
                    .h(px(18.0))
                    .child(marks)
            }),
        )
        .on_click(move |_, window, cx| on_select(id, window, cx))
}

/// Splits a leading task number such as `01` off its title, so the number can sit in the code face.
fn split_number(title: &str) -> (Option<&str>, &str) {
    match title.split_once(' ') {
        Some((number, rest)) if !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit()) => {
            (Some(number), rest)
        }
        _ => (None, title),
    }
}

/// The card's state mark in the shared stage colours, drawn rather than typed: an upcoming ring (dashed while it
/// waits on others), a current ring with a centre, an approval dot, and a completed check.
fn progress_mark(progress: TaskProgress, ready: bool, cx: &App) -> AnyElement {
    let color = marks::task_progress_color(progress, cx);
    let ring = || {
        div()
            .size(px(10.0))
            .rounded_full()
            .border_1()
            .border_color(color)
    };
    match progress {
        TaskProgress::Completed => Icon::new(IconName::CircleCheck)
            .with_size(px(12.0))
            .text_color(color)
            .into_any_element(),
        TaskProgress::Pending if ready => ring().into_any_element(),
        TaskProgress::Pending => ring().border_dashed().into_any_element(),
        TaskProgress::Claimed => ring()
            .flex()
            .items_center()
            .justify_center()
            .child(div().size(px(4.0)).rounded_full().bg(color))
            .into_any_element(),
        TaskProgress::Submitted | TaskProgress::Approved => div()
            .size(px(10.0))
            .rounded_full()
            .bg(color)
            .into_any_element(),
    }
}

fn progress_text(progress: TaskProgress, cx: &App) -> Div {
    div().text_color(marks::task_progress_color(progress, cx))
}

/// The selected task's Workbooks choice, saved straight to the task: the ticket workbook, global and project
/// workbooks for a dynamic task; global workbooks only for a list task.
fn workbook_choice(
    stage: &StageTasks,
    task: &StageTask,
    workbooks: &TaskWorkbookChoices,
    on_payload: OnSetPayload,
    cx: &App,
) -> Option<Div> {
    let field = stage
        .fields_for(task.kind)
        .iter()
        .find(|field| field.kind == TaskFieldKind::Workbooks)?;
    let current = task_workbook_ids(stage, task);
    let mut options: Vec<(String, String)> = Vec::new();
    if task.kind == TaskKind::Dynamic
        && let Some(ticket) = workbooks.ticket_workbook
    {
        options.push((ticket.to_string(), labels::TICKET_WORKBOOK.to_owned()));
    }
    options.extend(
        workbooks
            .workbooks
            .iter()
            .filter(|workbook| task.kind == TaskKind::Dynamic || workbook.level == WorkbookLevel::Global)
            .map(|workbook| (workbook.id.to_string(), workbook.name.clone())),
    );
    let mut choices = div().flex().flex_wrap().gap_1();
    for (index, (id, name)) in options.iter().enumerate() {
        let id = id.clone();
        let held = current.contains(&id);
        let mut next: Vec<String> = current
            .iter()
            .filter(|other| **other != id)
            .cloned()
            .collect();
        if !held {
            next.push(id);
        }
        let mut payload = task.payload.clone();
        payload.insert(
            field.name.clone(),
            Value::Array(next.into_iter().map(Value::String).collect()),
        );
        let task_id = task.id;
        let on_payload = on_payload.clone();
        choices = choices.child(
            Button::new(("task-workbook", index))
                .label(name.clone())
                .outline()
                .xsmall()
                .selected(held)
                .on_click(move |_, window, cx| on_payload(task_id, payload.clone(), window, cx)),
        );
    }
    if options.is_empty() {
        choices = choices.child(
            div()
                .text_color(cx.theme().muted_foreground)
                .child(labels::NO_PROJECT_WORKBOOKS),
        );
    }
    Some(
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child(field.name.clone()),
            )
            .child(choices),
    )
}

fn detail(
    stage: &StageTasks,
    task: &StageTask,
    vertical: bool,
    workbooks: &TaskWorkbookChoices,
    on_payload: OnSetPayload,
    cx: &App,
) -> Div {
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
        .child(theme::section_heading(task.title.clone()))
        .child(progress_text(task.progress, cx).child(labels::progress_label(task.progress)))
        .child(div().w_full().h(px(1.0)).bg(theme.border));
    for field in stage
        .fields_for(task.kind)
        .iter()
        .filter(|field| field.kind != TaskFieldKind::Workbooks)
    {
        if let Some(value) = task.payload.get(&field.name) {
            detail = detail
                .child(
                    div()
                        .text_color(theme.muted_foreground)
                        .child(field.name.clone()),
                )
                .child(labels::payload_text(value));
        }
    }
    detail.children(workbook_choice(stage, task, workbooks, on_payload, cx))
}

#[cfg(test)]
mod tests {
    use uuid::Uuid;

    use super::*;
    use hades::ticket::TicketId;

    fn id(number: u128) -> TaskId {
        TaskId(Uuid::from_u128(number))
    }

    fn stage() -> StageTasks {
        StageTasks {
            ticket_id: TicketId("ticket".into()),
            stage_number: 1,
            plan: None,
            tasks: (1..=4)
                .map(|number| {
                    serde_json::from_value(serde_json::json!({
                        "id": id(number),
                        "kind": "dynamic",
                        "title": "task",
                        "payload": {},
                        "progress": "pending",
                        "createdAt": 0,
                        "updatedAt": 0
                    }))
                    .unwrap()
                })
                .collect(),
            dependencies: vec![
                serde_json::from_value(serde_json::json!({"taskId": id(2), "dependsOn": id(1)})).unwrap(),
                serde_json::from_value(serde_json::json!({"taskId": id(3), "dependsOn": id(2)})).unwrap(),
            ],
        }
    }

    #[test]
    fn identifies_unconnected_tasks() {
        assert_eq!(connected(&stage()), [true, true, true, false]);
    }

    #[test]
    fn places_chain_in_order_and_routes_each_edge() {
        let input = stage();
        let placement = place(&input, &connected(&input), false);
        let x: Vec<_> = placement
            .cards
            .iter()
            .map(|card| card.map(|(x, _)| x))
            .collect();
        assert!(x[0].unwrap() < x[1].unwrap() && x[1].unwrap() < x[2].unwrap());
        assert!(x[3].is_none());
        assert_eq!(placement.edges.len(), 2);
    }

    #[test]
    fn lays_out_cycles() {
        let mut input = stage();
        input
            .dependencies
            .push(serde_json::from_value(serde_json::json!({"taskId": id(1), "dependsOn": id(3)})).unwrap());
        let placement = place(&input, &connected(&input), true);
        assert!(placement.cards[..3].iter().all(Option::is_some));
    }

    #[test]
    fn retains_or_replaces_selection_on_refresh() {
        let mut graph = TaskGraph::new();
        graph.set(Some(stage()));
        assert_eq!(graph.selected, Some(id(1)));
        graph.select(id(2));
        graph.set(Some(stage()));
        assert_eq!(graph.selected, Some(id(2)));
        let mut changed = stage();
        changed.tasks.remove(1);
        graph.set(Some(changed));
        assert_eq!(graph.selected, Some(id(1)));
        graph.set(None);
        assert_eq!(graph.selected, None);
    }
}
