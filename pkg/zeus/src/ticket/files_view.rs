//! Ticket-wide file tree presentation and keyboard navigation.

use std::collections::BTreeSet;
use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, Context, Div, ElementId, FocusHandle, InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _,
    Render, ScrollStrategy, StatefulInteractiveElement as _, Styled as _, Subscription, UniformListScrollHandle,
    Window, div, px, relative, uniform_list,
};
use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _, tooltip::Tooltip};

use super::files_model::{
    FileNode, FilesTree, FolderNode, MapFrame, MapItem, MapKey, RowRef, TintState, VisibleRow, build_tree, layout_map,
    parent_row, visible_nodes,
};
use crate::application::shell::services::DomainServices;
use crate::application::theme::mono_text;
use crate::components::project_store::ProjectStore;
use crate::components::{Icon, marks::MarkState};
use crate::labels::tickets_ui as labels;
use crate::settings::store::{FilesViewMode, TicketFilesState, read_ticket_files_state, save_ticket_files_state};
use hades::ticket::{TicketFilesAggregate, TicketId};
use hermes::shared;

// Phosphor Icons, copyright (c) 2023 Phosphor Icons, MIT License.
const FOLDER: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256" fill="currentColor"><path d="M216,72H131.31L104,44.69A15.86,15.86,0,0,0,92.69,40H40A16,16,0,0,0,24,56V200.62A15.4,15.4,0,0,0,39.38,216H216.89A15.13,15.13,0,0,0,232,200.89V88A16,16,0,0,0,216,72ZM40,56H92.69l16,16H40ZM216,200H40V88H216Z"/></svg>"#;

enum Load {
    Loading,
    Failed,
    Ready(TicketFilesAggregate, FilesTree),
}

/// Retained ticket-wide file evidence and presentation state.
pub(crate) struct FilesView {
    ticket_id: TicketId,
    domains: DomainServices,
    load: Load,
    state: TicketFilesState,
    shown: bool,
    dirty: bool,
    reading: bool,
    generation: u64,
    read_generation: u64,
    tree_focus: Option<RowRef>,
    map_focus: Option<MapKey>,
    rows: Rc<Vec<VisibleRow>>,
    frames: Vec<MapFrame>,
    map_shown: usize,
    tree_scroll: UniformListScrollHandle,
    focus: FocusHandle,
    mode_focus: [FocusHandle; 2],
    saves: tokio::sync::mpsc::UnboundedSender<TicketFilesState>,
    _ticket_watch: Option<Subscription>,
    _files_watch: Option<Subscription>,
}

impl FilesView {
    pub(crate) fn new(ticket_id: TicketId, domains: DomainServices, cx: &mut Context<Self>) -> Self {
        let ticket_watch = ProjectStore::watch_ticket(&ticket_id, cx, |view: &mut Self, cx| view.changed(cx));
        let files_watch = ProjectStore::watch_ticket_files(&ticket_id, cx, |view: &mut Self, cx| view.changed(cx));
        let requests = domains.requests.clone();
        let id = ticket_id.0.clone();
        let (saves, mut pending) = tokio::sync::mpsc::unbounded_channel();
        let save_requests = requests.clone();
        let save_id = id.clone();
        domains.runtime.spawn(async move {
            while let Some(state) = pending.recv().await {
                if let Err(error) = save_ticket_files_state(&save_requests, &save_id, state).await {
                    tracing::warn!(%error, "ticket files state save failed");
                }
            }
        });
        let task = domains
            .runtime
            .spawn(async move { read_ticket_files_state(&requests, &id).await });
        cx.spawn(async move |weak, cx| {
            if let Ok(Ok(state)) = task.await {
                let _ = weak.update(cx, |view, cx| {
                    if view.generation == 0 {
                        view.state = state;
                        view.recompute();
                        cx.notify();
                    }
                });
            }
        })
        .detach();
        Self {
            ticket_id,
            domains,
            load: Load::Loading,
            state: TicketFilesState::default(),
            shown: false,
            dirty: true,
            reading: false,
            generation: 0,
            read_generation: 0,
            tree_focus: None,
            map_focus: None,
            rows: Rc::new(Vec::new()),
            frames: Vec::new(),
            map_shown: 24,
            tree_scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle().tab_stop(true),
            mode_focus: [cx.focus_handle().tab_stop(true), cx.focus_handle().tab_stop(true)],
            saves,
            _ticket_watch: ticket_watch,
            _files_watch: files_watch,
        }
    }

    pub(crate) fn set_shown(&mut self, shown: bool, cx: &mut Context<Self>) {
        self.shown = shown;
        if shown && self.dirty {
            self.refresh(cx);
        }
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        self.dirty = true;
        if self.shown && !self.reading {
            self.refresh(cx);
        }
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        if !self.shown || self.reading {
            self.dirty = true;
            return;
        }
        self.dirty = false;
        self.reading = true;
        self.read_generation = self.read_generation.wrapping_add(1);
        let generation = self.read_generation;
        let store = self.domains.store.clone();
        let id = self.ticket_id.clone();
        let service = self.domains.ticket.clone();
        let task = self
            .domains
            .runtime
            .spawn(async move { shared::ticket_files(&id, service).ask(&store).await });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                if view.read_generation != generation {
                    return;
                }
                view.reading = false;
                view.load = match result {
                    Ok(Ok(files)) => {
                        let tree = build_tree(&files);
                        Load::Ready((*files).clone(), tree)
                    }
                    _ => Load::Failed,
                };
                view.recompute();
                if view.shown && view.dirty {
                    view.refresh(cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn save(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        if self.saves.send(self.state.clone()).is_err() {
            tracing::warn!("ticket files state save worker stopped");
        }
    }

    fn select_mode(&mut self, mode: FilesViewMode, cx: &mut Context<Self>) {
        if self.state.mode != mode {
            self.state.mode = mode;
            self.recompute();
            self.save();
            cx.notify();
        }
    }

    fn toggle(&mut self, path: String, cx: &mut Context<Self>) {
        if !self.state.collapsed.remove(&path) {
            self.state.collapsed.insert(path);
        }
        self.recompute();
        self.save();
        cx.notify();
    }

    fn recompute(&mut self) {
        let Load::Ready(_, tree) = &self.load else {
            self.rows = Rc::new(Vec::new());
            self.frames.clear();
            return;
        };
        match self.state.mode {
            FilesViewMode::Tree => self.rows = Rc::new(visible_nodes(tree, &self.state.collapsed)),
            FilesViewMode::Map => self.frames = layout_map(tree, &self.state.collapsed),
        }
    }
}

impl Render for FilesView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use crate::components::{layout, library};
        let weak = cx.weak_entity();
        let group = library::segmented(
            "files-mode",
            [labels::FILES_TREE.into(), labels::FILES_MAP.into()],
            Some(if self.state.mode == FilesViewMode::Tree { 0 } else { 1 }),
            false,
            move |index, _, cx| {
                let _ = weak.update(cx, |view, cx| {
                    view.select_mode(
                        if *index == 0 {
                            FilesViewMode::Tree
                        } else {
                            FilesViewMode::Map
                        },
                        cx,
                    )
                });
            },
        );
        let mut focus_stops = div().flex();
        for (index, (label, mode)) in [
            (labels::FILES_TREE, FilesViewMode::Tree),
            (labels::FILES_MAP, FilesViewMode::Map),
        ]
        .into_iter()
        .enumerate()
        {
            focus_stops = focus_stops.child(
                div()
                    .id(("files-mode-focus", index))
                    .aria_label(label)
                    .w_0()
                    .h_0()
                    .track_focus(&self.mode_focus[index])
                    .on_key_down(cx.listener(move |view, event: &KeyDownEvent, _, cx| {
                        if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                            view.select_mode(mode, cx);
                            cx.stop_propagation();
                        }
                    })),
            );
        }
        let focused = self.mode_focus.iter().any(|focus| focus.is_focused(window));
        let toggle = div()
            .flex()
            .items_center()
            .when(focused, |element| element.border_1().border_color(cx.theme().primary))
            .child(focus_stops)
            .child(group);
        let header = layout::section_header_with(labels::FILES_HEADING, Some(toggle), cx);
        let mut legend = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_3()
            .text_color(cx.theme().muted_foreground);
        for (state, label) in [
            (TintState::Planned, labels::FILES_LEGEND_PLANNED),
            (TintState::InProgress, labels::FILES_LEGEND_IN_PROGRESS),
            (TintState::Completed, labels::FILES_LEGEND_COMPLETED),
        ] {
            legend = legend.child(crate::components::marks::legend_entry(state_mark(state, cx), label));
        }
        legend = legend.child(crate::components::marks::legend_entry(
            is_new_mark(cx),
            labels::FILES_LEGEND_NEW,
        ));
        let mut steps = div().flex().items_center().gap_1();
        for step in 1..=5 {
            steps = steps.child(
                div()
                    .size(px(12.0))
                    .bg(cx.theme().primary.opacity(0.08 * step as f32)),
            );
        }
        legend = legend.child(crate::components::marks::legend_entry(
            steps,
            labels::FILES_LEGEND_STEPS,
        ));
        let body = match &self.load {
            Load::Loading => layout::loading_line(labels::FILES_LOADING, cx).into_any_element(),
            Load::Failed => crate::components::rail::rail_failure(
                "files-retry",
                labels::FILES_LOAD_FAILED,
                cx.listener(|view, _, _, cx| view.changed(cx)),
                cx,
            )
            .into_any_element(),
            Load::Ready(files, tree) => {
                let mut body = div().flex().flex_col().gap_2();
                if tree.omitted {
                    body = body.child(
                        div()
                            .text_color(cx.theme().muted_foreground)
                            .child(labels::FILES_ENTRIES_OMITTED),
                    );
                }
                if !files.notes.is_empty() {
                    let detail = files
                        .notes
                        .iter()
                        .map(|note| labels::files_note(note.kind, note.stage_number, note.count))
                        .collect::<Vec<_>>()
                        .join("\n");
                    let tip = detail.clone();
                    body = body.child(
                        div()
                            .id("files-evidence-unavailable")
                            .aria_label(detail)
                            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                            .text_color(cx.theme().muted_foreground)
                            .child(labels::FILES_EVIDENCE_UNAVAILABLE),
                    );
                }
                if files.files.is_empty() {
                    if files.notes.is_empty() {
                        body = body.child(labels::FILES_EMPTY);
                    }
                } else {
                    let weak = cx.weak_entity();
                    let on_toggle = move |path, cx: &mut App| {
                        let _ = weak.update(cx, |view, cx| view.toggle(path, cx));
                    };
                    let content = match self.state.mode {
                        FilesViewMode::Tree => render_tree(
                            self.rows.clone(),
                            &self.state.collapsed,
                            self.tree_focus.as_ref(),
                            &self.tree_scroll,
                            on_toggle,
                            cx,
                        )
                        .into_any_element(),
                        FilesViewMode::Map => render_map(
                            &self.frames[..self.frames.len().min(self.map_shown)],
                            self.map_focus.as_ref(),
                            on_toggle,
                            cx,
                        )
                        .into_any_element(),
                    };
                    body = body.child(content);
                    if self.state.mode == FilesViewMode::Map && self.map_shown < self.frames.len() {
                        body = body.child(
                            div()
                                .id("files-map-more")
                                .focusable()
                                .cursor_pointer()
                                .text_color(cx.theme().muted_foreground)
                                .on_click(cx.listener(|view, _, _, cx| {
                                    view.map_shown += 24;
                                    cx.notify();
                                }))
                                .on_key_down(cx.listener(|view, event: &KeyDownEvent, _, cx| {
                                    if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                                        view.map_shown += 24;
                                        cx.stop_propagation();
                                        cx.notify();
                                    }
                                }))
                                .child(labels::FILES_SHOW_MORE),
                        );
                    }
                }
                body.into_any_element()
            }
        };
        let focused = self.focus.is_focused(window);
        div()
            .id("ticket-files")
            .flex()
            .flex_col()
            .gap_3()
            .child(header)
            .child(legend)
            .child(
                div()
                    .id("ticket-files-content")
                    .track_focus(&self.focus)
                    .when(focused, |body| body.border_1().border_color(cx.theme().primary))
                    .on_key_down(cx.listener(|view, event: &KeyDownEvent, _, cx| {
                        let Load::Ready(_, tree) = &view.load else { return };
                        let old = view.state.collapsed.clone();
                        let changed = match view.state.mode {
                            FilesViewMode::Tree => handle_tree_key(
                                tree,
                                &view.rows,
                                &mut view.state.collapsed,
                                &mut view.tree_focus,
                                &event.keystroke.key,
                            ),
                            FilesViewMode::Map => handle_map_key(
                                &view.frames,
                                &mut view.state.collapsed,
                                &mut view.map_focus,
                                &event.keystroke.key,
                            ),
                        };
                        if changed {
                            if old != view.state.collapsed {
                                view.recompute();
                                view.save();
                            }
                            if let Some(index) = view
                                .tree_focus
                                .as_ref()
                                .and_then(|key| view.rows.iter().position(|row| &row.key() == key))
                            {
                                view.tree_scroll
                                    .scroll_to_item(index, ScrollStrategy::Nearest);
                            }
                            if let Some(index) = view
                                .map_focus
                                .as_ref()
                                .and_then(|key| map_frame_index(&view.frames, key))
                            {
                                while index >= view.map_shown {
                                    view.map_shown += 24;
                                }
                            }
                            cx.stop_propagation();
                            cx.notify();
                        }
                    }))
                    .child(body),
            )
    }
}

fn mark_state(state: TintState) -> MarkState {
    match state {
        TintState::Planned => MarkState::Upcoming,
        TintState::InProgress => MarkState::Running,
        TintState::Completed => MarkState::ApprovalDue,
    }
}

fn state_label(state: TintState) -> &'static str {
    match state {
        TintState::Planned => labels::FILES_STATE_PLANNED,
        TintState::InProgress => labels::FILES_STATE_IN_PROGRESS,
        TintState::Completed => labels::FILES_STATE_COMPLETED,
    }
}

pub(super) fn state_mark(state: TintState, cx: &App) -> gpui::Stateful<Div> {
    let label = state_label(state);
    let id = match state {
        TintState::Planned => "files-state-planned",
        TintState::InProgress => "files-state-in-progress",
        TintState::Completed => "files-state-completed",
    };
    let mark = if state == TintState::Completed {
        div()
            .text_color(mark_state(state).color(cx))
            .child(labels::GLYPH_PASSED)
    } else {
        mark_state(state).mark(cx).size(px(8.0)).rounded_full()
    };
    div()
        .id(ElementId::Name(id.into()))
        .aria_label(label)
        .tooltip(move |window, cx| Tooltip::new(label).build(window, cx))
        .flex()
        .items_center()
        .justify_center()
        .size(px(16.0))
        .child(mark)
}

pub(super) fn is_new_mark(cx: &App) -> gpui::Stateful<Div> {
    let label = labels::FILES_STATE_NEW;
    div()
        .id("files-new")
        .aria_label(label)
        .tooltip(move |window, cx| Tooltip::new(label).build(window, cx))
        .text_color(cx.theme().colors.success)
        .child("+")
}

fn states(file: &FileNode) -> Vec<TintState> {
    [
        (TintState::Planned, file.entry.planned),
        (TintState::InProgress, file.entry.in_progress),
        (TintState::Completed, file.entry.completed),
    ]
    .into_iter()
    .filter_map(|(state, present)| present.then_some(state))
    .collect()
}

fn state_words(states: &[TintState]) -> String {
    states
        .iter()
        .map(|state| state_label(*state))
        .collect::<Vec<_>>()
        .join(", ")
}

fn marks(states: &[TintState], cx: &App) -> Div {
    let mut column = div().flex().items_center();
    for state in states {
        column = column.child(state_mark(*state, cx));
    }
    column
}

fn base_row(id: String, indent: usize, selected: bool, detail: String, cx: &App) -> gpui::Stateful<Div> {
    let tip = detail.clone();
    div()
        .id(ElementId::Name(id.into()))
        .aria_label(detail)
        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
        .relative()
        .w_full()
        .h(px(32.0))
        .flex_shrink_0()
        .flex()
        .items_center()
        .pl(px(8.0 + indent as f32 * 16.0))
        .pr(px(8.0))
        .border_b_1()
        .border_color(cx.theme().border.opacity(0.4))
        .when(selected, |row| row.border_1().border_color(cx.theme().primary))
}

fn render_file(file: &FileNode, depth: usize, selected: bool, cx: &App) -> gpui::Stateful<Div> {
    let states = states(file);
    let detail = labels::files_cell_detail(&file.path, &state_words(&states), file.task_count);
    base_row(["file-", &file.path].concat(), depth, selected, detail, cx)
        .bg(mark_state(file.tint)
            .color(cx)
            .opacity(0.08 * f32::from(file.step)))
        .child(div().w(px(16.0)))
        .child(
            Icon::new(IconName::FileText)
                .xsmall()
                .text_color(cx.theme().muted_foreground),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap_1()
                .pl_2()
                .when(file.is_new, |name| name.child(is_new_mark(cx)))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .child(mono_text(file.name.clone())),
                ),
        )
        .child(div().w(px(72.0)).flex_shrink_0().child(marks(&states, cx)))
        .child(
            div()
                .w(px(120.0))
                .text_right()
                .child(labels::task_count(file.task_count)),
        )
}

fn render_folder(
    folder: &FolderNode,
    depth: usize,
    collapsed: bool,
    selected: bool,
    on_toggle: impl Fn(String, &mut App) + 'static,
    cx: &App,
) -> gpui::Stateful<Div> {
    let detail = labels::files_folder_detail(&folder.path, &state_words(&folder.states), folder.files, folder.tasks);
    let path = folder.path.clone();
    let action = if collapsed {
        labels::FILES_EXPAND
    } else {
        labels::FILES_COLLAPSE
    };
    base_row(["folder-", &folder.path].concat(), depth, selected, detail, cx)
        .bg(mark_state(folder.dominant).color(cx).opacity(0.09))
        .child(
            div()
                .id("toggle")
                .aria_label(action)
                .tooltip(move |window, cx| Tooltip::new(action).build(window, cx))
                .cursor_pointer()
                .on_click(move |_, _, cx| on_toggle(path.clone(), cx))
                .child(
                    Icon::new(if collapsed {
                        IconName::ChevronRight
                    } else {
                        IconName::ChevronDown
                    })
                    .xsmall(),
                ),
        )
        .child(
            Icon::default()
                .data(FOLDER)
                .xsmall()
                .text_color(cx.theme().muted_foreground),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .pl_2()
                .truncate()
                .child(mono_text(folder.name.clone())),
        )
        .child(
            div()
                .w(px(72.0))
                .flex_shrink_0()
                .child(marks(&folder.states, cx)),
        )
        .child(
            div()
                .w(px(120.0))
                .text_right()
                .child(labels::files_and_tasks(folder.files, folder.tasks)),
        )
        .child(map_bar(&folder.weights, cx))
}

pub(super) fn render_tree(
    rows: Rc<Vec<VisibleRow>>,
    collapsed: &BTreeSet<String>,
    focused: Option<&RowRef>,
    scroll: &UniformListScrollHandle,
    on_toggle: impl Fn(String, &mut App) + Clone + 'static,
    cx: &App,
) -> Div {
    let detail = focused
        .and_then(|key| rows.iter().find(|row| &row.key() == key))
        .map(|row| match row {
            VisibleRow::Folder(folder, _) => {
                labels::files_folder_detail(&folder.path, &state_words(&folder.states), folder.files, folder.tasks)
            }
            VisibleRow::File(file, _) => {
                labels::files_cell_detail(&file.path, &state_words(&states(file)), file.task_count)
            }
        });
    let count = rows.len();
    let collapsed = collapsed.clone();
    let focused = focused.cloned();
    let list = uniform_list("files-tree-list", count, move |range, _, cx| {
        range
            .map(|index| {
                let row = &rows[index];
                let selected = focused.as_ref() == Some(&row.key());
                match row {
                    VisibleRow::Folder(folder, depth) => render_folder(
                        folder,
                        *depth,
                        collapsed.contains(&folder.path),
                        selected,
                        on_toggle.clone(),
                        cx,
                    ),
                    VisibleRow::File(file, depth) => render_file(file, *depth, selected, cx),
                }
            })
            .collect::<Vec<_>>()
    })
    .track_scroll(scroll)
    .w_full()
    .h(px((count.min(12) as f32 * 32.0).max(32.0)))
    .border_1()
    .border_color(cx.theme().border);
    div()
        .flex()
        .flex_col()
        .child(list)
        .children(detail.map(|text| {
            div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(text)
        }))
}

/// Applies a tree key; returns whether it changed navigation or folder state.
pub(super) fn handle_tree_key(
    tree: &FilesTree,
    rows: &[VisibleRow],
    collapsed: &mut BTreeSet<String>,
    focused: &mut Option<RowRef>,
    key: &str,
) -> bool {
    let index = focused
        .as_ref()
        .and_then(|row| rows.iter().position(|item| &item.key() == row));
    match key {
        "down" | "j" if !rows.is_empty() => {
            *focused = rows
                .get(index.map_or(0, |i| (i + 1).min(rows.len() - 1)))
                .map(VisibleRow::key)
        }
        "up" | "k" if !rows.is_empty() => {
            *focused = rows
                .get(index.map_or(0, |i| i.saturating_sub(1)))
                .map(VisibleRow::key)
        }
        "right" => match focused.as_ref() {
            Some(RowRef::Folder(path)) if collapsed.remove(path) => {}
            _ => return false,
        },
        "left" => match focused.as_ref() {
            Some(RowRef::Folder(path)) if !collapsed.contains(path) => {
                collapsed.insert(path.clone());
            }
            Some(row) => match parent_row(tree, row) {
                Some(parent) => *focused = Some(parent),
                None => return false,
            },
            None => return false,
        },
        "enter" => match focused.as_ref() {
            Some(RowRef::Folder(path)) => {
                if !collapsed.remove(path) {
                    collapsed.insert(path.clone());
                }
            }
            _ => return false,
        },
        _ => return false,
    }
    true
}

fn map_bar(weights: &[(TintState, u32); 3], cx: &App) -> Div {
    let total: u32 = weights.iter().map(|(_, weight)| *weight).sum();
    let mut bar = div()
        .absolute()
        .bottom_0()
        .left_0()
        .w_full()
        .h(px(3.0))
        .flex();
    if total > 0 {
        for (state, weight) in weights {
            if *weight > 0 {
                bar = bar.child(
                    div()
                        .h_full()
                        .w(relative(*weight as f32 / total as f32))
                        .bg(mark_state(*state).color(cx)),
                );
            }
        }
    }
    bar
}

fn map_detail(item: &MapItem) -> Option<String> {
    match item {
        MapItem::Segment {
            path,
            states,
            files,
            tasks,
            ..
        } => Some(labels::files_folder_detail(path, &state_words(states), *files, *tasks)),
        MapItem::Cell { path, node, .. } => Some(labels::files_cell_detail(
            path,
            &state_words(&states(node)),
            node.task_count,
        )),
        MapItem::Blank { .. } => None,
    }
}

fn map_item(
    item: &MapItem,
    focused: Option<&MapKey>,
    on_toggle: impl Fn(String, &mut App) + 'static,
    cx: &App,
) -> Option<gpui::Stateful<Div>> {
    let detail = map_detail(item)?;
    let tip = detail.clone();
    let (path, left, width) = match item {
        MapItem::Segment { path, left, width, .. } | MapItem::Cell { path, left, width, .. } => (path, *left, *width),
        MapItem::Blank { .. } => return None,
    };
    let key = match item {
        MapItem::Segment { .. } => MapKey::Segment(path.clone()),
        MapItem::Cell { .. } => MapKey::Cell(path.clone()),
        MapItem::Blank { .. } => return None,
    };
    let base = div()
        .id(ElementId::Name(
            [
                if matches!(key, MapKey::Segment(_)) {
                    "map-segment-"
                } else {
                    "map-cell-"
                },
                path,
            ]
            .concat()
            .into(),
        ))
        .aria_label(detail)
        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
        .absolute()
        .left(relative(left))
        .w(relative(width))
        .h_full()
        .min_w_0()
        .border_1()
        .border_color(if focused == Some(&key) {
            cx.theme().primary
        } else {
            cx.theme().border
        })
        .overflow_hidden();
    Some(match item {
        MapItem::Segment {
            name,
            collapsed,
            tasks,
            states,
            weights,
            ..
        } => {
            let path = path.clone();
            base.bg(cx.theme().muted)
                .cursor_pointer()
                .on_click(move |_, _, cx| on_toggle(path.clone(), cx))
                .child(
                    div()
                        .h_full()
                        .px_2()
                        .flex()
                        .items_center()
                        .gap_1()
                        .min_w_0()
                        .child(
                            Icon::new(if *collapsed {
                                IconName::ChevronRight
                            } else {
                                IconName::ChevronDown
                            })
                            .xsmall(),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child(mono_text(name.clone())),
                        )
                        .child(marks(states, cx))
                        .child(labels::task_count(*tasks)),
                )
                .child(map_bar(weights, cx))
        }
        MapItem::Cell { name, node, band, .. } => {
            let cell = base
                .bg(mark_state(node.tint)
                    .color(cx)
                    .opacity(0.08 * f32::from(node.step)))
                .child(
                    div()
                        .h_full()
                        .px_2()
                        .flex()
                        .flex_col()
                        .justify_between()
                        .min_w_0()
                        .child(div().flex().justify_end().child(marks(&states(node), cx)))
                        .child(
                            div()
                                .flex()
                                .min_w_0()
                                .items_center()
                                .gap_1()
                                .when(node.is_new, |name| name.child(is_new_mark(cx)))
                                .child(div().min_w_0().truncate().child(mono_text(name.clone()))),
                        )
                        .child(
                            div()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child(labels::task_count(node.task_count)),
                        ),
                );
            if let Some(state) = band {
                cell.child(
                    div()
                        .absolute()
                        .left_0()
                        .top_0()
                        .h_full()
                        .w(px(3.0))
                        .bg(mark_state(*state).color(cx)),
                )
            } else {
                cell
            }
        }
        MapItem::Blank { .. } => unreachable!(),
    })
}

/// Render the model's fractional extents without reflowing children across parents.
pub(super) fn render_map(
    frames: &[MapFrame],
    focused: Option<&MapKey>,
    on_toggle: impl Fn(String, &mut App) + Clone + 'static,
    cx: &App,
) -> Div {
    let mut output = div().w_full().flex().flex_wrap().gap_2();
    let mut focused_detail = None;
    for frame in frames {
        let mut panel = div()
            .flex_1()
            .min_w(px(280.0))
            .flex()
            .flex_col()
            .border_1()
            .border_color(cx.theme().border);
        if let Some(name) = &frame.name {
            let detail =
                labels::files_folder_detail(&frame.path, &state_words(&frame.states), frame.files, frame.tasks);
            if focused == Some(&MapKey::Frame(frame.path.clone())) {
                focused_detail = Some(detail.clone());
            }
            let tip = detail.clone();
            let path = frame.path.clone();
            let toggle = on_toggle.clone();
            panel = panel.child(
                div()
                    .id(ElementId::Name(["map-frame-", &frame.path].concat().into()))
                    .aria_label(detail)
                    .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    .h(px(40.0))
                    .px_2()
                    .flex()
                    .items_center()
                    .gap_1()
                    .cursor_pointer()
                    .when(focused == Some(&MapKey::Frame(frame.path.clone())), |header| {
                        header.border_1().border_color(cx.theme().primary)
                    })
                    .on_click(move |_, _, cx| toggle(path.clone(), cx))
                    .child(
                        Icon::new(if frame.collapsed {
                            IconName::ChevronRight
                        } else {
                            IconName::ChevronDown
                        })
                        .xsmall(),
                    )
                    .child(div().min_w_0().truncate().child(mono_text(name.clone())))
                    .child(marks(&frame.states, cx))
                    .child(div().flex_1())
                    .child(labels::files_and_tasks(frame.files, frame.tasks)),
            );
        }
        for row in &frame.rows {
            let mut line = div().relative().w_full().h(px(64.0));
            for item in row {
                if let MapItem::Blank { left, width } = item {
                    line = line.child(
                        div()
                            .absolute()
                            .left(relative(*left))
                            .w(relative(*width))
                            .h_full(),
                    );
                    continue;
                }
                if let Some(detail) = map_detail(item) {
                    let key = match item {
                        MapItem::Segment { path, .. } => MapKey::Segment(path.clone()),
                        MapItem::Cell { path, .. } => MapKey::Cell(path.clone()),
                        MapItem::Blank { .. } => unreachable!(),
                    };
                    if focused == Some(&key) {
                        focused_detail = Some(detail);
                    }
                }
                if let Some(element) = map_item(item, focused, on_toggle.clone(), cx) {
                    line = line.child(element);
                }
            }
            panel = panel.child(line);
        }
        output = output.child(panel);
    }
    div()
        .flex()
        .flex_col()
        .child(output)
        .children(focused_detail.map(|text| {
            div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(text)
        }))
}

struct MapPosition {
    key: MapKey,
    frame: usize,
    row: usize,
    center: f32,
}

fn map_frame_index(frames: &[MapFrame], key: &MapKey) -> Option<usize> {
    frames.iter().position(|frame| {
        (frame.name.is_some() && key == &MapKey::Frame(frame.path.clone()))
            || frame.rows.iter().flatten().any(|item| match item {
                MapItem::Segment { path, .. } => key == &MapKey::Segment(path.clone()),
                MapItem::Cell { path, .. } => key == &MapKey::Cell(path.clone()),
                MapItem::Blank { .. } => false,
            })
    })
}

/// Move within a row or to the nearest item in an adjacent row; Enter toggles folders.
pub(super) fn handle_map_key(
    frames: &[MapFrame],
    collapsed: &mut BTreeSet<String>,
    focused: &mut Option<MapKey>,
    key: &str,
) -> bool {
    let mut positions = Vec::new();
    for (frame_index, frame) in frames.iter().enumerate() {
        if frame.name.is_some() {
            positions.push(MapPosition {
                key: MapKey::Frame(frame.path.clone()),
                frame: frame_index,
                row: 0,
                center: 0.5,
            });
        }
        for (row_index, row) in frame.rows.iter().enumerate() {
            for item in row {
                let (key, left, width) = match item {
                    MapItem::Segment { path, left, width, .. } => (MapKey::Segment(path.clone()), left, width),
                    MapItem::Cell { path, left, width, .. } => (MapKey::Cell(path.clone()), left, width),
                    MapItem::Blank { .. } => continue,
                };
                positions.push(MapPosition {
                    key,
                    frame: frame_index,
                    row: row_index + 1,
                    center: left + width / 2.0,
                });
            }
        }
    }
    let Some(current) = focused
        .as_ref()
        .and_then(|key| positions.iter().find(|position| &position.key == key))
    else {
        if matches!(key, "up" | "down" | "left" | "right")
            && let Some(first) = positions.first()
        {
            *focused = Some(first.key.clone());
            return true;
        }
        return false;
    };
    if key == "enter"
        && let MapKey::Frame(path) | MapKey::Segment(path) = &current.key
    {
        if !collapsed.remove(path) {
            collapsed.insert(path.clone());
        }
        return true;
    }
    let target = match key {
        "left" | "right" => positions
            .iter()
            .filter(|p| {
                p.frame == current.frame
                    && p.row == current.row
                    && if key == "left" {
                        p.center < current.center
                    } else {
                        p.center > current.center
                    }
            })
            .min_by(|a, b| {
                (a.center - current.center)
                    .abs()
                    .total_cmp(&(b.center - current.center).abs())
            })
            .or_else(|| {
                let frame = if key == "left" {
                    current.frame.checked_sub(1)
                } else {
                    current.frame.checked_add(1)
                }?;
                positions
                    .iter()
                    .filter(|p| p.frame == frame)
                    .min_by(|a, b| {
                        a.row
                            .abs_diff(current.row)
                            .cmp(&b.row.abs_diff(current.row))
                            .then_with(|| {
                                (a.center - current.center)
                                    .abs()
                                    .total_cmp(&(b.center - current.center).abs())
                            })
                    })
            }),
        "up" | "down" => positions
            .iter()
            .filter(|p| {
                p.frame == current.frame
                    && if key == "up" {
                        p.row < current.row
                    } else {
                        p.row > current.row
                    }
            })
            .min_by(|a, b| {
                a.row
                    .abs_diff(current.row)
                    .cmp(&b.row.abs_diff(current.row))
                    .then_with(|| {
                        (a.center - current.center)
                            .abs()
                            .total_cmp(&(b.center - current.center).abs())
                    })
            }),
        _ => return false,
    };
    if let Some(target) = target {
        *focused = Some(target.key.clone());
        true
    } else {
        false
    }
}

#[cfg(test)]
mod map_tests {
    use std::collections::BTreeSet;

    use super::{MapFrame, MapItem, MapKey, TintState, handle_map_key};

    fn frame(path: &str) -> MapFrame {
        let weights = [
            (TintState::Planned, 1),
            (TintState::InProgress, 0),
            (TintState::Completed, 0),
        ];
        let segment = |name: &str, left| MapItem::Segment {
            path: name.to_owned(),
            name: name.to_owned(),
            left,
            width: 0.5,
            collapsed: false,
            files: 1,
            tasks: 1,
            states: vec![TintState::Planned],
            weights,
        };
        MapFrame {
            name: Some(path.to_owned()),
            path: path.to_owned(),
            collapsed: false,
            files: 2,
            tasks: 2,
            states: vec![TintState::Planned],
            rows: vec![vec![segment("a", 0.0), segment("b", 0.5)]],
        }
    }

    #[test]
    fn map_keys_navigate_toggle_and_leave_unused_keys_unhandled() {
        let frames = [frame("root"), frame("other")];
        let mut collapsed = BTreeSet::new();
        let mut focus = None;
        assert!(handle_map_key(&frames, &mut collapsed, &mut focus, "down"));
        assert_eq!(focus, Some(MapKey::Frame("root".into())));
        assert!(handle_map_key(&frames, &mut collapsed, &mut focus, "down"));
        assert_eq!(focus, Some(MapKey::Segment("a".into())));
        assert!(handle_map_key(&frames, &mut collapsed, &mut focus, "right"));
        assert_eq!(focus, Some(MapKey::Segment("b".into())));
        assert!(handle_map_key(&frames, &mut collapsed, &mut focus, "enter"));
        assert!(collapsed.contains("b"));
        assert!(!handle_map_key(&frames, &mut collapsed, &mut focus, "escape"));
        assert!(handle_map_key(&frames, &mut collapsed, &mut focus, "up"));
        assert!(handle_map_key(&frames, &mut collapsed, &mut focus, "right"));
        assert_eq!(focus, Some(MapKey::Frame("other".into())));
    }

    #[test]
    fn map_focus_separates_same_path_folder_and_file() {
        use hades::ticket::{TicketFileEntry, TicketFilesAggregate};
        let entry = |path: &str| TicketFileEntry {
            path: path.into(),
            tasks: vec![],
            planned_tasks: vec![],
            in_progress_tasks: vec![],
            completed_tasks: vec![],
            planned: true,
            in_progress: false,
            completed: false,
            earlier_state: None,
            is_new: false,
        };
        let tree = super::build_tree(&TicketFilesAggregate {
            files: vec![entry("same"), entry("same/child")],
            notes: vec![],
        });
        let frames = super::layout_map(&tree, &BTreeSet::new());
        let mut collapsed = BTreeSet::new();
        let mut focus = Some(MapKey::Cell("same".into()));
        assert!(!handle_map_key(&frames, &mut collapsed, &mut focus, "enter"));
        focus = Some(MapKey::Frame("same".into()));
        assert!(handle_map_key(&frames, &mut collapsed, &mut focus, "enter"));
        assert!(collapsed.contains("same"));
    }
}
