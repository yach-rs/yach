//! Ticket file tree presentation and keyboard navigation.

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
use hades::tasks::TaskId;
use hades::ticket::{TicketFileReviewAggregate, TicketFilesAggregate};

use super::files_diff::OpenTasks;
use super::files_model::{FileNode, FilesTree, FolderNode, RowRef, TintState, VisibleRow, opacity_step, parent_row};
use super::files_review::{FilesBasis, FilesSelectionAction, file_cues, folder_accepted, select, select_container};
use super::files_view::{FOLDER, is_new_mark, mark_state, state_label, state_mark};
use crate::application::theme::mono_text;
use crate::components::Icon;
use crate::labels::files_review as review_labels;
use crate::labels::tickets_ui as labels;

type ReviewAction = Rc<dyn Fn(&mut Window, &mut App)>;
pub(super) type OpenFile = Rc<dyn Fn(String, &mut App)>;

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
    pub(super) links: Option<&'a TaskLinks>,
    /// Opens a clicked file in Feedback.
    pub(super) open: Option<&'a OpenFile>,
}

/// What a row's task count opens: the tasks of the files that row covers.
#[derive(Clone)]
pub(super) struct TaskLinks {
    pub(super) files: Arc<TicketFilesAggregate>,
    pub(super) review: Arc<TicketFileReviewAggregate>,
    pub(super) open: OpenTasks,
}

/// The files a row covers.
pub(super) enum TaskScope {
    File(String),
    Folder(String),
    Paths(BTreeSet<String>),
}

impl TaskLinks {
    fn show(&self, scope: &TaskScope, window: &mut Window, cx: &mut App) {
        let covers = |path: &str| match scope {
            TaskScope::File(file) => path == file,
            TaskScope::Folder(folder) => path
                .strip_prefix(folder.as_str())
                .is_some_and(|rest| rest.starts_with('/')),
            TaskScope::Paths(paths) => paths.contains(path),
        };
        let mut tasks = Vec::new();
        for id in self
            .files
            .files
            .iter()
            .filter(|file| covers(&file.path))
            .flat_map(|file| &file.tasks)
        {
            let Some(title) = self
                .review
                .task_titles
                .iter()
                .find(|title| &title.task_id == id)
            else {
                continue;
            };
            let Ok(task) = id.parse().map(TaskId) else { continue };
            if !tasks.contains(&(title.stage_number, task)) {
                tasks.push((title.stage_number, task));
            }
        }
        if !tasks.is_empty() {
            (self.open)(tasks, window, cx);
        }
    }
}

/// The task-count column; with tasks and a way to open them, it opens those tasks in the flyover.
pub(super) fn task_count_cell(
    label: String,
    tasks: u32,
    links: Option<&TaskLinks>,
    scope: TaskScope,
    cx: &App,
) -> gpui::Stateful<Div> {
    let cell = div()
        .id("tasks")
        .w(px(172.0))
        .flex_shrink_0()
        .whitespace_nowrap()
        .child(label);
    match links {
        Some(links) if tasks > 0 => {
            let links = links.clone();
            let primary = cx.theme().primary;
            cell.cursor_pointer()
                .hover(move |style| style.text_color(primary))
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    links.show(&scope, window, cx);
                })
        }
        _ => cell,
    }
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

/// The review column shared by file and folder rows, wide enough for its longest line.
fn review_cell() -> Div {
    div()
        .w(px(160.0))
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap_2()
        .whitespace_nowrap()
}

fn review_column(cues: &ReviewCues, path: &str, cx: &App) -> Div {
    let mut column = review_cell();
    if let Some((accepted, notes)) = file_cues(&cues.review, FilesBasis::Landed, path) {
        column = column
            .child(crate::components::marks::file_review_mark(accepted, cx))
            .children((notes > 0).then(|| review_labels::note_count(notes)));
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
        .h(px(48.0))
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap_2()
        .pl(px(12.0 + indent as f32 * 16.0))
        .pr(px(8.0))
        .border_b_1()
        .border_color(cx.theme().border.opacity(0.4))
        .when(selected, |row| row.border_1().border_color(cx.theme().primary))
}

/// What a file row shows beyond the file itself.
pub(super) struct FileRow<'a> {
    pub(super) cues: Option<&'a ReviewCues>,
    pub(super) actions: Option<&'a ReviewActions>,
    pub(super) links: Option<&'a TaskLinks>,
}

pub(super) fn render_file(
    file: &FileNode,
    depth: usize,
    selected: bool,
    row: &FileRow<'_>,
    cx: &App,
) -> gpui::Stateful<Div> {
    let FileRow {
        cues,
        actions,
        links,
    } = *row;
    let states = states(file);
    let detail = labels::files_cell_detail(&file.path, &state_words(&states), file.task_count);
    base_row(["file-", &file.path].concat(), depth, selected, detail, cx)
        .children(tint_layers(&file.weights, cx))
        .when(
            cues.is_some_and(|cues| super::files_review::accepted(&cues.review, &file.path)),
            |row| row.text_color(cx.theme().muted_foreground),
        )
        .child(div().w(px(16.0)).flex_shrink_0())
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
                .when(file.is_new, |name| name.child(is_new_mark(cx)))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .child(mono_text(file.name.clone())),
                ),
        )
        .children(actions.map(review_actions))
        .child(div().w(px(48.0)).flex_shrink_0().child(marks(&states, cx)))
        .child(task_count_cell(
            labels::task_count(file.task_count),
            file.task_count,
            links,
            TaskScope::File(file.path.clone()),
            cx,
        ))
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
        .child(
            div()
                .id("toggle")
                .w(px(16.0))
                .flex_shrink_0()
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
                .truncate()
                .child(mono_text(folder.name.clone())),
        )
        .children(review.actions.map(review_actions))
        .child(
            div()
                .w(px(48.0))
                .flex_shrink_0()
                .child(marks(&folder.states, cx)),
        )
        .child(task_count_cell(
            labels::files_and_tasks(folder.files, folder.tasks),
            folder.tasks,
            review.links,
            TaskScope::Folder(folder.path.clone()),
            cx,
        ))
        .children(review.cues.map(|cues| {
            review_cell()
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
    let links = review.links.cloned();
    let open = review.open.cloned();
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
                            links: links.as_ref(),
                            open: None,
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
                        &FileRow {
                            cues: cues.as_ref(),
                            actions: if action_folder.is_none() && action_path.as_ref() == Some(&file.path) {
                                actions.as_ref()
                            } else {
                                None
                            },
                            links: links.as_ref(),
                        },
                        cx,
                    )
                    .when(cues.is_some() && selected_paths.contains(&file.path), |row| {
                        row.bg(cx.theme().list_active)
                    })
                    .when_some(open.clone(), |row, open| {
                        let path = file.path.clone();
                        row.cursor_pointer()
                            .on_click(move |_, _, cx| open(path.clone(), cx))
                    }),
                }
            })
            .collect::<Vec<_>>()
    })
    .track_scroll(scroll)
    .w_full()
    .flex_1()
    .min_h(px((count.min(12) as f32 * 48.0).max(48.0)))
    .border_1()
    .border_color(cx.theme().border);
    div()
        .flex_1()
        .min_h_0()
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

/// One translucent layer per state a row holds, stacked Planned, In progress, Completed; each layer's strength
/// follows that state's task weight, so the row's colour is the blend.
fn tint_layers(weights: &[(TintState, u32); 3], cx: &App) -> Vec<Div> {
    [TintState::Planned, TintState::InProgress, TintState::Completed]
        .into_iter()
        .filter_map(|state| {
            let weight = weights.iter().find(|(held, _)| *held == state)?.1;
            (weight > 0).then(|| {
                div().absolute().inset_0().bg(mark_state(state)
                    .color(cx)
                    .opacity(0.08 * f32::from(opacity_step(weight))))
            })
        })
        .collect()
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

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::super::files_model::build_tree;
    #[test]
    fn tree_selection_supports_space_range_all_and_folders() {
        use super::super::files_model::{RowRef, visible_nodes};
        use super::{Selection, TreeKeyState, handle_tree_key};
        use hades::ticket::{TicketFileEntry, TicketFilesAggregate};

        let entry = |path: &str| TicketFileEntry {
            attribute_groups: Vec::new(),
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
