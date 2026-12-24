use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, App, AvailableSpace, Bounds, Canvas, Div, InteractiveElement as _, IntoElement as _,
    ParentElement as _, PathBuilder, Stateful, StatefulInteractiveElement as _, Styled as _, Window, canvas, div, px,
};
use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Selectable as _, Sizable as _, button::ButtonVariants as _,
    scroll::ScrollableElement as _, tooltip::Tooltip,
};

use crate::application::theme;
use crate::components::Button;
use crate::components::diagram_layout::{self, NodeSize, Placement};
use crate::components::layout::section_header_meta;
use crate::components::markdown::markdown;
use crate::components::marks;
use crate::components::rail::{RailRow, rail_section};
use crate::components::task_workbooks::{TaskWorkbookChoices, task_workbook_ids};
use crate::labels::tasks as labels;
use crate::labels::tickets_ui as ticket_labels;
use hades::project::WorkbookLevel;
use hades::project::canvas::CanvasSurface;
use hades::tasks::{StageTask, StageTasks, TaskFieldKind, TaskId, TaskKind, TaskProgress};
use serde_json::Value;

pub(crate) type OnSelectTask = Rc<dyn Fn(TaskId, &mut Window, &mut App)>;
/// Returns the sidebar from a task's detail to its task list.
pub(crate) type OnBack = Rc<dyn Fn(&mut Window, &mut App)>;
/// Replaces a task's field values; the task graph uses it to change which workbooks a task names.
pub(crate) type OnSetPayload = Rc<dyn Fn(TaskId, BTreeMap<String, Value>, &mut Window, &mut App)>;

pub(crate) struct TaskGraph {
    tasks: Option<Arc<StageTasks>>,
    unmet: Arc<HashMap<TaskId, Vec<String>>>,
    selected: Option<TaskId>,
    workbooks: TaskWorkbookChoices,
    /// The sidebar shows the selected task's detail in place of its list.
    opened: bool,
    /// Identifies both pending and completed layouts across progress-only refreshes.
    layout: Option<Arc<PlacementKey>>,
    placed: Option<Arc<Placement>>,
}

/// What a layout depends on: the tasks in order and the dependencies between them.
pub(super) type PlacementKey = (Vec<TaskId>, Vec<(TaskId, TaskId)>);

pub(super) struct LayoutRequest {
    pub(super) key: Arc<PlacementKey>,
    stage: Arc<StageTasks>,
}

impl LayoutRequest {
    pub(super) fn compute(self) -> Placement {
        place(&self.stage, &connected(&self.stage), false)
    }
}

impl TaskGraph {
    pub(crate) fn new() -> Self {
        Self {
            tasks: None,
            unmet: Arc::default(),
            selected: None,
            workbooks: TaskWorkbookChoices::default(),
            opened: false,
            layout: None,
            placed: None,
        }
    }

    pub(super) fn request_layout(&mut self) -> Option<LayoutRequest> {
        let stage = self
            .tasks
            .as_ref()
            .filter(|stage| !stage.tasks.is_empty())?;
        let key: PlacementKey = (
            stage.tasks.iter().map(|task| task.id).collect(),
            stage
                .dependencies
                .iter()
                .map(|edge| (edge.depends_on, edge.task_id))
                .collect(),
        );
        if self.layout.as_deref() == Some(&key) {
            return None;
        }
        let key = Arc::new(key);
        self.layout = Some(key.clone());
        self.placed = None;
        Some(LayoutRequest {
            key,
            stage: Arc::clone(stage),
        })
    }

    pub(super) fn finish_layout(&mut self, key: &Arc<PlacementKey>, placement: Option<Placement>) -> bool {
        if !self
            .layout
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, key))
        {
            return false;
        }
        if placement.is_none() {
            self.layout = None;
        }
        self.placed = placement.map(Arc::new);
        true
    }

    /// The project's workbooks for the sidebar's workbook choice.
    pub(crate) fn set_workbooks(&mut self, workbooks: TaskWorkbookChoices) {
        self.workbooks = workbooks;
    }

    pub(crate) fn set(&mut self, tasks: Option<StageTasks>) {
        self.unmet = Arc::new(tasks.as_ref().map_or_else(HashMap::new, unmet_dependencies));
        self.selected = tasks.as_ref().and_then(|stage| {
            self.selected
                .filter(|id| stage.tasks.iter().any(|task| task.id == *id))
                .or_else(|| stage.tasks.first().map(|task| task.id))
        });
        if tasks.is_none() {
            self.opened = false;
        }
        if tasks.as_ref().is_none_or(|stage| stage.tasks.is_empty()) {
            self.layout = None;
            self.placed = None;
        }
        self.tasks = tasks.map(Arc::new);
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

    /// Shows the selected task's detail in the sidebar, or returns to the list.
    pub(crate) fn open(&mut self, opened: bool) {
        self.opened = opened;
    }

    /// Select a known task reference even if its stage is still loading.
    pub(super) fn open_linked(&mut self, id: TaskId) {
        self.selected = Some(id);
        self.opened = true;
    }

    /// The stage's tasks under one section heading. The page draws the dependency graph with the selected task's
    /// detail under it; the sidebar lists the tasks as rows indented by dependency, a row opening its detail.
    pub(crate) fn render(
        &self,
        surface: CanvasSurface,
        on_select: OnSelectTask,
        on_back: OnBack,
        on_payload: OnSetPayload,
        cx: &App,
    ) -> Option<AnyElement> {
        let stage = self
            .tasks
            .as_ref()
            .filter(|stage| !stage.tasks.is_empty())?;
        let done = stage
            .tasks
            .iter()
            .filter(|task| task.progress == TaskProgress::Completed)
            .count();
        let summary = labels::completed_summary(done, stage.tasks.len());
        let selected = self
            .selected
            .and_then(|id| stage.tasks.iter().find(|task| task.id == id));
        if surface == CanvasSurface::Flyover {
            let mut section = div()
                .flex()
                .flex_col()
                .child(rail_section(labels::tasks_heading(&summary), cx));
            section = match selected.filter(|_| self.opened) {
                Some(task) => section
                    .child(
                        Button::new("task-detail-back")
                            .ghost()
                            .small()
                            .label(ticket_labels::BACK_TO_TASKS)
                            .on_click(move |_, window, cx| on_back(window, cx)),
                    )
                    .child(detail(stage, task, &self.workbooks, on_payload, cx)),
                None => section.child(rows(stage, on_select, cx)),
            };
            return Some(section.into_any_element());
        }
        let graph = self
            .placed
            .as_ref()
            .map(|placement| graph(stage, placement, self.selected, &self.unmet, on_select, cx));
        Some(
            div()
                .flex()
                .flex_col()
                .gap_3()
                .child(section_header_meta(labels::TASKS, summary, cx))
                .children(graph)
                .children(selected.map(|task| {
                    detail(stage, task, &self.workbooks, on_payload, cx)
                        .border_1()
                        .rounded(px(4.0))
                }))
                .into_any_element(),
        )
    }
}

/// The sidebar's task list: one rail row per task, indented by how many dependencies stand before it.
fn rows(stage: &StageTasks, on_select: OnSelectTask, cx: &App) -> Div {
    let mut depth: HashMap<TaskId, usize> = HashMap::new();
    // Repeated passes settle each task's depth one dependency at a time; a cycle simply stops deepening.
    for _ in 0..stage.tasks.len() {
        for task in &stage.tasks {
            let deepest = stage
                .dependencies
                .iter()
                .filter(|edge| edge.task_id == task.id && edge.depends_on != task.id)
                .filter_map(|edge| depth.get(&edge.depends_on).map(|depth| depth + 1))
                .max()
                .unwrap_or(0);
            depth.insert(task.id, deepest.min(stage.tasks.len()));
        }
    }
    let mut ordered: Vec<_> = stage.tasks.iter().enumerate().collect();
    ordered.sort_by_key(|(index, task)| (depth.get(&task.id).copied().unwrap_or(0), *index));
    let mut list = div().flex().flex_col();
    for (_, task) in ordered {
        let id = task.id;
        let indent = depth.get(&id).copied().unwrap_or(0).min(6) as f32 * 16.0;
        let owner = task
            .payload
            .get("owner")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let on_select = on_select.clone();
        list = list.child(
            div().pl(px(indent)).child(
                RailRow::new(id.0.to_string(), task.title.clone())
                    .task_progress(task.progress, cx)
                    .meta(owner)
                    .opens()
                    .render(cx)
                    .on_click(move |_, window, cx| on_select(id, window, cx)),
            ),
        );
    }
    list
}

const NODE_WIDTH: f32 = 224.0;
/// Room for a two-line title over one status line.
const NODE_HEIGHT: f32 = 76.0;
/// The label column of a task's field rows.
const FIELD_LABEL_WIDTH: f32 = 120.0;
/// The clear space layout-rs keeps around each card, applied on every side.
const NODE_GAP: f32 = 12.0;
/// The clear space between layers, on each side of a card along the flow.
const LAYER_GAP: f32 = 36.0;

/// The connected tasks as a laid-out DAG, then the tasks with no dependencies either way.
fn graph(
    stage: &Arc<StageTasks>,
    placement: &Arc<Placement>,
    selected: Option<TaskId>,
    unmet: &Arc<HashMap<TaskId, Vec<String>>>,
    on_select: OnSelectTask,
    cx: &App,
) -> AnyElement {
    // The drawing always reaches past its furthest card, so a scrolling graph never clips a card's edge.
    let (width, height) = placement
        .cards
        .iter()
        .flatten()
        .fold((placement.width, placement.height), |(width, height), (x, y)| {
            (width.max(x + NODE_WIDTH + 1.0), height.max(y + NODE_HEIGHT + 1.0))
        });
    let drawing = div()
        .relative()
        .flex_shrink_0()
        .w(px(width))
        .h(px(height))
        .child(
            edge_paths(
                Arc::clone(placement),
                selected.and_then(|id| stage.tasks.iter().position(|task| task.id == id)),
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        )
        .child(
            visible_cards(
                stage.clone(),
                placement.clone(),
                selected,
                unmet.clone(),
                on_select.clone(),
            )
            .size_full(),
        );
    let isolated: Vec<_> = stage
        .tasks
        .iter()
        .enumerate()
        .filter(|(index, _)| placement.cards[*index].is_none())
        .map(|(_, task)| task)
        .collect();
    let mut graph = div().flex().flex_col().gap_3().child(drawing);
    if !isolated.is_empty() {
        let mut group = div().flex().flex_wrap().gap_2();
        for task in isolated {
            group = group.child(node(
                task,
                selected,
                unmet.get(&task.id).map_or(&[], Vec::as_slice),
                on_select.clone(),
                cx,
            ));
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
        .flex_1()
        .min_w_0()
        .pb(px(12.0))
        .child(graph)
        // Both axes, so a vertical wheel over the graph is not taken for a horizontal scroll and the page still
        // scrolls; the graph never overflows vertically.
        .overflow_scrollbar()
        .into_any_element()
}

/// The layout already gives every card a fixed rectangle. Shape only the titles in the scroll viewport.
fn visible_cards(
    stage: Arc<StageTasks>,
    placement: Arc<Placement>,
    selected: Option<TaskId>,
    unmet: Arc<HashMap<TaskId, Vec<String>>>,
    on_select: OnSelectTask,
) -> Canvas<Vec<AnyElement>> {
    canvas(
        move |bounds, window, cx| {
            let viewport = window.content_mask().bounds;
            let size = gpui::size(px(NODE_WIDTH), px(NODE_HEIGHT));
            let mut visible = Vec::new();
            for (task, card) in stage.tasks.iter().zip(&placement.cards) {
                let Some((x, y)) = *card else { continue };
                let origin = bounds.origin + gpui::point(px(x), px(y));
                if !viewport.intersects(&Bounds::new(origin, size)) {
                    continue;
                }
                let waits = unmet.get(&task.id).map(Vec::as_slice).unwrap_or_default();
                let mut card = node(task, selected, waits, on_select.clone(), cx).into_any_element();
                card.prepaint_as_root(origin, size.map(AvailableSpace::Definite), window, cx);
                visible.push(card);
            }
            visible
        },
        |_, cards, window, cx| {
            for mut card in cards {
                card.paint(window, cx);
            }
        },
    )
}

/// Lays connected tasks out in dependency order, leaving isolated tasks outside the graph.
fn place(stage: &StageTasks, connected: &[bool], vertical: bool) -> Placement {
    let (halo_x, halo_y) = if vertical {
        (NODE_GAP, LAYER_GAP)
    } else {
        (LAYER_GAP, NODE_GAP)
    };
    let indices: HashMap<_, _> = stage
        .tasks
        .iter()
        .enumerate()
        .map(|(index, task)| (task.id, index))
        .collect();
    let included: Vec<_> = (0..stage.tasks.len())
        .filter(|&index| connected[index])
        .collect();
    let mut compact = vec![None; stage.tasks.len()];
    for (index, &original) in included.iter().enumerate() {
        compact[original] = Some(index);
    }
    let sizes = vec![
        NodeSize {
            width: NODE_WIDTH,
            height: NODE_HEIGHT,
            halo_x,
            halo_y,
        };
        included.len()
    ];
    let edges: Vec<_> = stage
        .dependencies
        .iter()
        .filter_map(|edge| {
            let from = compact[*indices.get(&edge.depends_on)?]?;
            let to = compact[*indices.get(&edge.task_id)?]?;
            Some((from, to))
        })
        .collect();
    let mut placement = diagram_layout::place(&sizes, &edges, vertical);
    let mut cards = vec![None; stage.tasks.len()];
    for (index, &original) in included.iter().enumerate() {
        cards[original] = placement.cards[index];
    }
    for edge in &mut placement.edges {
        edge.from = included[edge.from];
        edge.to = included[edge.to];
    }
    placement.cards = cards;
    placement
}

/// Draws each edge from the dependency's outgoing side to the dependent's incoming side through its routed middle
/// points, every segment leaving and arriving along the flow. Edges touching the selected task draw on top in the
/// selection colour.
fn edge_paths(placement: Arc<Placement>, selected: Option<usize>) -> Canvas<()> {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, cx| {
            let viewport = window.content_mask().bounds;
            if !bounds.intersects(&viewport) {
                return;
            }
            let at = |(x, y): (f32, f32)| bounds.origin + gpui::point(px(x), px(y));
            for (highlighted, width, color) in [(false, 1.0, cx.theme().border), (true, 1.5, cx.theme().blue)] {
                let mut path = PathBuilder::stroke(px(width));
                for edge in &placement.edges {
                    if selected.is_some_and(|i| i == edge.from || i == edge.to) != highlighted {
                        continue;
                    }
                    let (x, y) = placement.cards[edge.from].unwrap_or_default();
                    let mut start = (x + NODE_WIDTH, y + NODE_HEIGHT / 2.0);
                    let (x, y) = placement.cards[edge.to].unwrap_or_default();
                    let end = (x, y + NODE_HEIGHT / 2.0);
                    let mut drawing = false;
                    for (bx, by) in edge.via.iter().copied().chain([end]) {
                        let (ax, ay) = start;
                        start = (bx, by);
                        // Both control points lie inside the endpoint rectangle. Include the stroke margin.
                        let segment = Bounds::new(
                            at((ax.min(bx) - width, ay.min(by) - width)),
                            gpui::size(px((bx - ax).abs() + 2.0 * width), px((by - ay).abs() + 2.0 * width)),
                        );
                        if !viewport.intersects(&segment) {
                            drawing = false;
                            continue;
                        }
                        if !drawing {
                            path.move_to(at((ax, ay)));
                            drawing = true;
                        }
                        let mid = (ax + bx) / 2.0;
                        path.cubic_bezier_to(at(start), at((mid, ay)), at((mid, by)));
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

/// Resolve blocked tasks in dependency order once per snapshot, not once per card on every redraw.
fn unmet_dependencies(stage: &StageTasks) -> HashMap<TaskId, Vec<String>> {
    let incomplete: HashMap<_, _> = stage
        .tasks
        .iter()
        .filter(|task| task.progress != TaskProgress::Completed)
        .map(|task| (task.id, split_number(&task.title)))
        .collect();
    let mut unmet: HashMap<_, Vec<_>> = HashMap::new();
    for edge in &stage.dependencies {
        if let Some(&(number, title)) = incomplete.get(&edge.depends_on) {
            unmet
                .entry(edge.task_id)
                .or_default()
                .push(number.unwrap_or(title).to_owned());
        }
    }
    unmet
}

/// One task card: its state mark, number and title up to two lines, then a quiet line naming what a blocked task
/// waits on and who owns it, when there is either. Finished tasks recede.
fn node(
    task: &StageTask,
    selected: Option<TaskId>,
    unmet: &[String],
    on_select: OnSelectTask,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let id = task.id;
    let is_selected = selected == Some(id);
    let done = task.progress == TaskProgress::Completed;
    let (number, title) = split_number(&task.title);
    let ready = task.progress == TaskProgress::Pending && unmet.is_empty();
    // The mark and its colour carry the state; words appear only for what they can't show: what a blocked
    // task waits on, and who owns it.
    let waits = (task.progress == TaskProgress::Pending && !ready).then(|| labels::waits_on(unmet));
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
        TaskProgress::Cancelled => Icon::new(IconName::Close)
            .with_size(px(12.0))
            .text_color(color)
            .into_any_element(),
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
                    .child(labels::field_label(&field.name)),
            )
            .child(choices),
    )
}

/// The selected task: its title and progress, then each field as a labelled row read as words, then its
/// Workbooks choice.
pub(super) fn detail(
    stage: &StageTasks,
    task: &StageTask,
    workbooks: &TaskWorkbookChoices,
    on_payload: OnSetPayload,
    cx: &App,
) -> Div {
    let theme = cx.theme();
    // Under the section's heading: the task's name in interface text with its state beside it, then the fields.
    let mut detail = div()
        .flex()
        .flex_col()
        .gap_2()
        .p_3()
        .min_w_0()
        .border_color(theme.border)
        .child(
            div()
                .flex()
                .items_baseline()
                .gap_3()
                .child(
                    div()
                        .text_size(px(15.0))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .child(task.title.clone()),
                )
                .child(
                    progress_text(task.progress, cx)
                        .text_size(px(12.0))
                        .child(labels::progress_label(task.progress)),
                ),
        )
        .child(div().w_full().h(px(1.0)).bg(theme.border));
    for (index, field) in stage
        .fields_for(task.kind)
        .iter()
        .filter(|field| field.kind != TaskFieldKind::Workbooks)
        .enumerate()
    {
        let value = task
            .payload
            .get(&field.name)
            .map(labels::payload_text)
            .filter(|value| !value.trim().is_empty());
        if let Some(value) = value {
            detail = detail.child(
                div()
                    .flex()
                    .items_start()
                    .gap_3()
                    .child(
                        div()
                            .flex_none()
                            .w(px(FIELD_LABEL_WIDTH))
                            .pt(px(2.0))
                            .text_size(px(13.0))
                            .text_color(theme.muted_foreground)
                            .child(labels::field_label(&field.name)),
                    )
                    // Agents write task fields in Markdown; they read as Chat reads it.
                    .child(div().flex_1().min_w_0().child(markdown(
                        gpui::ElementId::NamedInteger("task-field".into(), index as u64),
                        value,
                    ))),
            );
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
    fn refresh_reuses_pending_and_finished_layouts_and_discards_stale_results() {
        let mut graph = TaskGraph::new();
        graph.set(Some(stage()));
        let first = graph.request_layout().unwrap();
        let old_key = first.key.clone();
        graph.set(Some(stage()));
        assert!(graph.request_layout().is_none());
        let mut changed = stage();
        changed.dependencies.pop();
        graph.set(Some(changed.clone()));
        let next = graph.request_layout().unwrap();
        let key = next.key.clone();
        assert!(graph.finish_layout(&key, Some(next.compute())));
        assert!(!graph.finish_layout(&old_key, Some(first.compute())));
        graph.set(Some(changed));
        assert!(graph.request_layout().is_none());
        assert_eq!(graph.placed.unwrap().edges.len(), 1);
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
