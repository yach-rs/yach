//! Ticket file tree and map presentation and keyboard navigation.

use std::collections::BTreeSet;
use std::rc::Rc;
use std::sync::Arc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, Div, ElementId, InteractiveElement as _, ParentElement as _, StatefulInteractiveElement as _, Styled as _,
    UniformListScrollHandle, Window, div, px, relative, uniform_list,
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, IconName, Sizable as _, button::ButtonVariants as _, tooltip::Tooltip,
};

use super::files_model::{
    FileNode, FilesTree, FolderNode, MapFrame, MapItem, MapKey, RowRef, TintState, VisibleRow, parent_row,
};
use super::files_review::{FilesBasis, FilesSelectionAction, file_cues, folder_accepted, select, select_container};
use super::files_view::{FOLDER, is_new_mark, mark_state, state_label, state_mark};
use crate::application::theme::mono_text;
use crate::components::Icon;
use crate::labels::files_review as review_labels;
use crate::labels::tickets_ui as labels;
use hades::ticket::{TicketFileReviewAggregate, TicketFilesAggregate};

type ReviewAction = Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(Clone)]
pub(super) struct ReviewCues {
    pub(super) review: Arc<TicketFileReviewAggregate>,
    pub(super) files: Arc<TicketFilesAggregate>,
}

#[derive(Clone)]
pub(super) struct ReviewActions {
    pub(super) count: usize,
    pub(super) disabled: bool,
    pub(super) accept: ReviewAction,
    pub(super) feedback: ReviewAction,
}

pub(super) struct TreeReview<'a> {
    pub(super) cues: Option<&'a ReviewCues>,
    pub(super) selected_paths: &'a BTreeSet<String>,
    pub(super) actions: Option<&'a ReviewActions>,
}

fn review_actions(actions: &ReviewActions) -> Div {
    let accept = actions.accept.clone();
    let feedback = actions.feedback.clone();
    div()
        .flex()
        .items_center()
        .flex_shrink_0()
        .gap_1()
        .child(
            crate::components::Button::new("files-accept-selection")
                .label(review_labels::accept_count(actions.count))
                .outline()
                .small()
                .disabled(actions.disabled)
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    accept(window, cx);
                }),
        )
        .child(
            crate::components::Button::new("files-selection-feedback")
                .label(review_labels::FEEDBACK)
                .ghost()
                .small()
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    feedback(window, cx);
                }),
        )
}

/// Selection is shared by both presentations; focus remains presentation-specific.
pub(super) struct Selection<'a> {
    pub(super) paths: &'a mut BTreeSet<String>,
    pub(super) anchor: &'a mut Option<String>,
    pub(super) ordered: &'a [String],
    pub(super) files: &'a TicketFilesAggregate,
}

pub(super) struct TreeKeyState<'a, 'b> {
    pub(super) focused: &'a mut Option<RowRef>,
    pub(super) selection: Option<&'a mut Selection<'b>>,
}

impl Selection<'_> {
    fn file(&mut self, path: &str, action: FilesSelectionAction) {
        if !self.ordered.iter().any(|item| item == path) {
            return;
        }
        select(self.paths, self.ordered, self.anchor.as_deref(), path, action);
        if action != FilesSelectionAction::Extend {
            *self.anchor = Some(path.to_owned());
        }
    }

    fn container(&mut self, path: &str) {
        let mut contained = BTreeSet::new();
        select_container(&mut contained, self.files, path);
        self.paths.extend(
            self.ordered
                .iter()
                .filter(|path| contained.contains(*path))
                .cloned(),
        );
    }

    fn all(&mut self) {
        select(
            self.paths,
            self.ordered,
            self.anchor.as_deref(),
            "",
            FilesSelectionAction::ToggleAll,
        );
    }
}

fn review_column(cues: &ReviewCues, path: &str, cx: &App) -> Div {
    let mut column = div()
        .w(px(100.0))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_end()
        .gap_2();
    if let Some((accepted, notes)) = file_cues(&cues.review, FilesBasis::Landed, path) {
        column = column
            .children((notes > 0).then(|| review_labels::note_count(notes)))
            .child(crate::components::marks::file_review_mark(accepted, cx));
    }
    column
}

fn container_selected(cues: &ReviewCues, selected: &BTreeSet<String>, path: &str) -> bool {
    let files: Vec<_> = super::files_review::contained_files(&cues.files, path)
        .into_iter()
        .filter(|path| cues.review.paths.iter().any(|delta| delta.path == *path))
        .collect();
    !files.is_empty() && files.iter().all(|path| selected.contains(path))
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

pub(super) fn render_file(
    file: &FileNode,
    depth: usize,
    selected: bool,
    cues: Option<&ReviewCues>,
    actions: Option<&ReviewActions>,
    cx: &App,
) -> gpui::Stateful<Div> {
    let states = states(file);
    let detail = labels::files_cell_detail(&file.path, &state_words(&states), file.task_count);
    base_row(["file-", &file.path].concat(), depth, selected, detail, cx)
        .when(!states.is_empty(), |row| {
            row.bg(mark_state(file.tint)
                .color(cx)
                .opacity(0.08 * f32::from(file.step)))
        })
        .when(
            cues.is_some_and(|cues| super::files_review::accepted(&cues.review, &file.path)),
            |row| row.text_color(cx.theme().muted_foreground),
        )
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
        .children(actions.map(review_actions))
        .child(div().w(px(72.0)).flex_shrink_0().child(marks(&states, cx)))
        .child(
            div()
                .w(px(120.0))
                .text_right()
                .child(labels::task_count(file.task_count)),
        )
        .children(cues.map(|cues| review_column(cues, &file.path, cx)))
}

pub(super) fn render_folder(
    folder: &FolderNode,
    depth: usize,
    collapsed: bool,
    selected: bool,
    review: &TreeReview<'_>,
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
        .children(review.actions.map(review_actions))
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
        .children(review.cues.map(|cues| {
            div()
                .w(px(100.0))
                .text_right()
                .child(review_labels::accepted(folder_accepted(
                    &cues.review,
                    &cues.files,
                    &folder.path,
                )))
        }))
        .child(map_bar(&folder.weights, cx))
}

pub(super) fn render_tree(
    rows: Rc<Vec<VisibleRow>>,
    collapsed: &BTreeSet<String>,
    focused: Option<&RowRef>,
    scroll: &UniformListScrollHandle,
    review: &TreeReview<'_>,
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
    let selected_paths = review.selected_paths.clone();
    let cues = review.cues.cloned();
    let actions = review.actions.cloned();
    let action_path = match &focused {
        Some(RowRef::File(path)) if selected_paths.is_empty() || selected_paths.contains(path) => Some(path.clone()),
        _ => rows.iter().find_map(|row| match row {
            VisibleRow::File(file, _) if selected_paths.contains(&file.path) => Some(file.path.clone()),
            _ => None,
        }),
    };
    let action_folder = match &focused {
        Some(RowRef::Folder(path)) if !selected_paths.is_empty() => Some(path.clone()),
        _ => None,
    };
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
                        &TreeReview {
                            cues: cues.as_ref(),
                            selected_paths: &selected_paths,
                            actions: if action_folder.as_ref() == Some(&folder.path) {
                                actions.as_ref()
                            } else {
                                None
                            },
                        },
                        on_toggle.clone(),
                        cx,
                    )
                    .when(
                        cues.as_ref()
                            .is_some_and(|cues| container_selected(cues, &selected_paths, &folder.path)),
                        |row| row.bg(cx.theme().list_active),
                    ),
                    VisibleRow::File(file, depth) => render_file(
                        file,
                        *depth,
                        selected,
                        cues.as_ref(),
                        if action_folder.is_none() && action_path.as_ref() == Some(&file.path) {
                            actions.as_ref()
                        } else {
                            None
                        },
                        cx,
                    )
                    .when(cues.is_some() && selected_paths.contains(&file.path), |row| {
                        row.bg(cx.theme().list_active)
                    }),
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
    state: TreeKeyState<'_, '_>,
    key: &str,
    shift: bool,
    secondary: bool,
) -> bool {
    let TreeKeyState { focused, mut selection } = state;
    if secondary && key == "a" {
        if let Some(selection) = selection {
            selection.all();
            return true;
        }
        return false;
    }
    if key == "space" {
        if let (Some(selection), Some(row)) = (selection, focused.as_ref()) {
            match row {
                RowRef::File(path) => selection.file(path, FilesSelectionAction::Toggle),
                RowRef::Folder(path) => selection.container(path),
            }
            return true;
        }
        return false;
    }
    if shift
        && let Some(Selection { anchor, .. }) = selection.as_deref_mut()
        && anchor.is_none()
        && let Some(RowRef::File(path)) = focused.as_ref()
    {
        **anchor = Some(path.clone());
    }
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
    if shift
        && matches!(key, "up" | "down" | "j" | "k" | "left" | "right")
        && let (Some(selection), Some(row)) = (selection, focused.as_ref())
    {
        match row {
            RowRef::File(path) => selection.file(path, FilesSelectionAction::Extend),
            RowRef::Folder(path) => selection.container(path),
        }
    }
    true
}

pub(super) fn map_bar(weights: &[(TintState, u32); 3], cx: &App) -> Div {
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

pub(super) fn map_item(
    item: &MapItem,
    focused: Option<&MapKey>,
    cues: Option<&ReviewCues>,
    selected_paths: &BTreeSet<String>,
    actions: Option<&ReviewActions>,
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
            let accepted_count =
                cues.map(|cues| review_labels::accepted(folder_accepted(&cues.review, &cues.files, path)));
            let path = path.clone();
            base.bg(cx.theme().muted)
                .when(
                    cues.is_some_and(|cues| container_selected(cues, selected_paths, path.as_str())),
                    |segment| segment.bg(cx.theme().list_active),
                )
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
                        .child(labels::task_count(*tasks))
                        .children(accepted_count),
                )
                .child(map_bar(weights, cx))
        }
        MapItem::Cell { name, node, band, .. } => {
            let cell = base
                .when(!states(node).is_empty(), |cell| {
                    cell.bg(mark_state(node.tint)
                        .color(cx)
                        .opacity(0.08 * f32::from(node.step)))
                })
                .when(cues.is_some() && selected_paths.contains(path), |cell| {
                    cell.bg(cx.theme().list_active)
                })
                .when(
                    cues.is_some_and(|cues| super::files_review::accepted(&cues.review, path)),
                    |cell| cell.text_color(cx.theme().muted_foreground),
                )
                .child(
                    div()
                        .h_full()
                        .px_2()
                        .flex()
                        .flex_col()
                        .justify_between()
                        .min_w_0()
                        .child(
                            div()
                                .flex()
                                .justify_end()
                                .child(marks(&states(node), cx))
                                .children(cues.map(|cues| review_column(cues, path, cx))),
                        )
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
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .text_sm()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(labels::task_count(node.task_count)),
                                )
                                .children(
                                    (focused == Some(&key))
                                        .then(|| actions.map(review_actions))
                                        .flatten(),
                                ),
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
    cues: Option<ReviewCues>,
    selected_paths: &BTreeSet<String>,
    actions: Option<ReviewActions>,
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
            panel =
                panel.child(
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
                        .when(
                            cues.as_ref()
                                .is_some_and(|cues| container_selected(cues, selected_paths, &frame.path)),
                            |header| header.bg(cx.theme().list_active),
                        )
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
                        .child(labels::files_and_tasks(frame.files, frame.tasks))
                        .children(cues.as_ref().map(|cues| {
                            review_labels::accepted(folder_accepted(&cues.review, &cues.files, &frame.path))
                        })),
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
                if let Some(element) = map_item(
                    item,
                    focused,
                    cues.as_ref(),
                    selected_paths,
                    actions.as_ref(),
                    on_toggle.clone(),
                    cx,
                ) {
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

pub(super) fn map_frame_index(frames: &[MapFrame], key: &MapKey) -> Option<usize> {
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
    shift: bool,
    secondary: bool,
    mut selection: Option<&mut Selection<'_>>,
) -> bool {
    if secondary && key == "a" {
        if let Some(selection) = selection {
            selection.all();
            return true;
        }
        return false;
    }
    if key == "space" {
        if let (Some(selection), Some(key)) = (selection, focused.as_ref()) {
            match key {
                MapKey::Cell(path) => selection.file(path, FilesSelectionAction::Toggle),
                MapKey::Frame(path) | MapKey::Segment(path) => selection.container(path),
            }
            return true;
        }
        return false;
    }
    if shift
        && let Some(Selection { anchor, .. }) = selection.as_deref_mut()
        && anchor.is_none()
        && let Some(MapKey::Cell(path)) = focused.as_ref()
    {
        **anchor = Some(path.clone());
    }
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
        if shift && let Some(selection) = selection {
            match &target.key {
                MapKey::Cell(path) => selection.file(path, FilesSelectionAction::Extend),
                MapKey::Frame(path) | MapKey::Segment(path) => selection.container(path),
            }
        }
        true
    } else {
        false
    }
}

#[cfg(test)]
mod map_tests {
    use std::collections::BTreeSet;

    use super::super::files_model::{build_tree, layout_map};
    use super::{MapFrame, MapItem, MapKey, TintState};

    fn handle_map_key(
        frames: &[MapFrame],
        collapsed: &mut BTreeSet<String>,
        focus: &mut Option<MapKey>,
        key: &str,
    ) -> bool {
        super::handle_map_key(frames, collapsed, focus, key, false, false, None)
    }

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
        let tree = build_tree(&TicketFilesAggregate {
            files: vec![entry("same"), entry("same/child")],
            notes: vec![],
        });
        let frames = layout_map(&tree, &BTreeSet::new());
        let mut collapsed = BTreeSet::new();
        let mut focus = Some(MapKey::Cell("same".into()));
        assert!(!handle_map_key(&frames, &mut collapsed, &mut focus, "enter"));
        focus = Some(MapKey::Frame("same".into()));
        assert!(handle_map_key(&frames, &mut collapsed, &mut focus, "enter"));
        assert!(collapsed.contains("same"));
    }

    #[test]
    fn tree_selection_supports_space_range_all_and_folders() {
        use super::super::files_model::{RowRef, visible_nodes};
        use super::{Selection, TreeKeyState, handle_tree_key};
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
        let files = TicketFilesAggregate {
            files: vec![entry("d/a"), entry("d/b")],
            notes: vec![],
        };
        let tree = build_tree(&files);
        let rows = visible_nodes(&tree, &BTreeSet::new());
        let ordered = vec!["d/a".to_owned(), "d/b".to_owned()];
        let mut paths = BTreeSet::new();
        let mut anchor = None;
        let mut collapsed = BTreeSet::new();
        let mut focus = Some(RowRef::File("d/a".into()));
        let mut selection = Selection {
            paths: &mut paths,
            anchor: &mut anchor,
            ordered: &ordered,
            files: &files,
        };
        assert!(handle_tree_key(
            &tree,
            &rows,
            &mut collapsed,
            TreeKeyState {
                focused: &mut focus,
                selection: Some(&mut selection),
            },
            "space",
            false,
            false
        ));
        assert!(handle_tree_key(
            &tree,
            &rows,
            &mut collapsed,
            TreeKeyState {
                focused: &mut focus,
                selection: Some(&mut selection),
            },
            "down",
            true,
            false
        ));
        assert_eq!(selection.paths.len(), 2);
        assert!(handle_tree_key(
            &tree,
            &rows,
            &mut collapsed,
            TreeKeyState {
                focused: &mut focus,
                selection: Some(&mut selection),
            },
            "a",
            false,
            true
        ));
        assert!(selection.paths.is_empty());
        focus = Some(RowRef::Folder("d".into()));
        assert!(handle_tree_key(
            &tree,
            &rows,
            &mut collapsed,
            TreeKeyState {
                focused: &mut focus,
                selection: Some(&mut selection),
            },
            "space",
            false,
            false
        ));
        assert_eq!(selection.paths.len(), 2);
    }
}
