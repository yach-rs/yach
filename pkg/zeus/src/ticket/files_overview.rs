//! Grouped report over the visible file tree and its shared review state.

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, Div, ElementId, InteractiveElement as _, KeyDownEvent, ParentElement as _, StatefulInteractiveElement as _,
    Styled as _, Window, div, px,
};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, IconName, Sizable as _};
use hades::ticket::{FileReviewAnchor, TicketFileReviewAggregate};

use super::files_model::{FileNode, FilesTree, FolderNode, TintState, state_weights};
use super::files_review::{
    FileKind, FileProgress, FilesBasis, basis, file_kind, file_progress, note_path,
};
use super::files_tree_map::{FileRow, TaskLinks, TaskScope, map_bar, render_file, task_count_cell};
use super::files_view::{FOLDER, state_label, state_mark};
use crate::application::theme::mono_text;
use crate::components::{Button, Icon, layout, marks::note_bubble};
use crate::labels::{chat::session_relative_time, files_review as labels, tickets_ui};

type Toggle = Rc<dyn Fn(String, &mut App)>;
type Open = Rc<dyn Fn(BTreeSet<String>, Option<FileReviewAnchor>, &mut App)>;
type Accept = Rc<dyn Fn(BTreeSet<String>, &mut Window, &mut App)>;
type Select = Rc<dyn Fn(BTreeSet<String>, &mut App)>;

pub(super) struct Actions {
    pub(super) toggle: Toggle,
    pub(super) open: Open,
    pub(super) accept: Accept,
    pub(super) select: Select,
    pub(super) links: Option<TaskLinks>,
}

pub(super) struct OverviewInput<'a> {
    pub(super) tree: &'a FilesTree,
    pub(super) review: &'a TicketFileReviewAggregate,
    pub(super) running: bool,
    pub(super) expanded: &'a BTreeSet<String>,
    pub(super) selected: &'a BTreeSet<String>,
    pub(super) disabled: bool,
    pub(super) actions: &'a Actions,
}
struct Group<'a> {
    key: String,
    title: String,
    members: Vec<&'a FileNode>,
    progress: FileProgress,
}

fn collect<'a>(folder: &'a FolderNode, files: &mut Vec<&'a FileNode>) {
    files.extend(&folder.file_nodes);
    for child in &folder.folders {
        collect(child, files);
    }
}

/// One line over the buckets: how many files hold each state, the totals, and landed review progress.
fn summary(groups: &[Group<'_>], review: &TicketFileReviewAggregate, landed: bool, cx: &App) -> Div {
    let mut seen = BTreeSet::new();
    let files: Vec<&FileNode> = groups
        .iter()
        .flat_map(|group| group.members.iter().copied())
        .filter(|file| seen.insert(file.path.as_str()))
        .collect();
    let tasks: BTreeSet<_> = files
        .iter()
        .flat_map(|file| file.entry.tasks.iter())
        .collect();
    let weights = state_weights(files.iter().copied());
    let mut row = div()
        .relative()
        .w_full()
        .h(px(48.0))
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap_4()
        .px_2()
        .border_1()
        .border_color(cx.theme().border);
    for (state, _) in weights {
        let count = files
            .iter()
            .filter(|file| file.weights.iter().any(|(held, weight)| *held == state && *weight > 0))
            .count() as u32;
        if count > 0 {
            row = row.child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(state_mark(state, cx))
                    .child(labels::state_count(count, state_label(state))),
            );
        }
    }
    row = row
        .child(div().flex_1())
        .child(tickets_ui::files_and_tasks(files.len() as u32, tasks.len() as u32));
    if landed {
        let progress = file_progress(review, &files.iter().map(|file| file.path.clone()).collect());
        row = row
            .child(labels::accepted(progress.total.saturating_sub(progress.remaining)))
            .child(note_bubble(Some(progress.notes), cx));
    }
    row.child(map_bar(&weights, cx))
}

fn kind_label(kind: FileKind) -> &'static str {
    match kind {
        FileKind::Rust => labels::KIND_RUST,
        FileKind::Sql => labels::KIND_SQL,
        FileKind::Markdown => labels::KIND_MARKDOWN,
        FileKind::Language(language) => language,
        FileKind::Other => labels::KIND_OTHER,
    }
}

fn groups<'a>(tree: &'a FilesTree, review: &TicketFileReviewAggregate) -> Vec<Group<'a>> {
    let mut files: Vec<&FileNode> = tree.root_files.iter().collect();
    for folder in &tree.folders {
        collect(folder, &mut files);
    }
    // One bucket per kind of file, so the list stays a report, not a tree.
    let mut kinds: BTreeMap<FileKind, Vec<&FileNode>> = BTreeMap::new();
    let mut attributes = BTreeMap::<&str, Vec<&FileNode>>::new();
    for file in files {
        kinds.entry(file_kind(&file.path)).or_default().push(file);
        for tag in &file.entry.attribute_groups {
            attributes.entry(tag).or_default().push(file);
        }
    }
    let mut groups: Vec<_> = kinds
        .into_iter()
        .map(|(kind, members)| Group {
            key: ["kind:", kind_label(kind)].concat(),
            title: labels::title_case(kind_label(kind)),
            progress: file_progress(review, &members.iter().map(|file| file.path.clone()).collect()),
            members,
        })
        .collect();
    groups.extend(attributes.into_iter().map(|(tag, members)| Group {
        key: ["attribute:", tag].concat(),
        title: labels::title_case(tag),
        progress: file_progress(review, &members.iter().map(|file| file.path.clone()).collect()),
        members,
    }));
    groups
}

fn group_row(
    group: &Group<'_>,
    review: &TicketFileReviewAggregate,
    landed: bool,
    expanded: bool,
    disabled: bool,
    actions: &Actions,
    cx: &App,
) -> gpui::Stateful<Div> {
    let paths: BTreeSet<_> = group.members.iter().map(|file| file.path.clone()).collect();
    let accepted = group.progress.total > 0 && group.progress.remaining == 0;
    let tasks: BTreeSet<_> = group
        .members
        .iter()
        .flat_map(|file| file.entry.tasks.iter())
        .collect();
    let states = [TintState::InProgress, TintState::Planned, TintState::Completed];
    let weights = state_weights(group.members.iter().copied());
    let click_toggle = actions.toggle.clone();
    let key = group.key.clone();
    let keyboard_toggle = actions.toggle.clone();
    let keyboard_key = key.clone();
    let keyboard_select = actions.select.clone();
    let keyboard_paths: BTreeSet<String> = paths
        .iter()
        .filter(|path| review.paths.iter().any(|delta| &delta.path == *path))
        .cloned()
        .collect();
    let mut row = div()
        .id(ElementId::Name(["overview-group-", &key].concat().into()))
        .focusable()
        .tab_stop(true)
        .relative()
        .w_full()
        .h(px(48.0))
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap_2()
        .px_2()
        .border_b_1()
        .border_color(cx.theme().border.opacity(0.4))
        .when(accepted && landed, |row| row.text_color(cx.theme().muted_foreground))
        .cursor_pointer()
        .on_click(move |_, _, cx| click_toggle(key.clone(), cx))
        .on_key_down(move |event: &KeyDownEvent, _, cx| {
            if event.keystroke.modifiers.modified() {
                return;
            }
            match event.keystroke.key.as_str() {
                "enter" => {
                    keyboard_toggle(keyboard_key.clone(), cx);
                    cx.stop_propagation();
                }
                "space" if landed => {
                    keyboard_select(keyboard_paths.clone(), cx);
                    cx.stop_propagation();
                }
                _ => {}
            }
        })
        .child(
            Icon::new(if expanded {
                IconName::ChevronDown
            } else {
                IconName::ChevronRight
            })
            .xsmall(),
        )
        .child(Icon::default().data(FOLDER).xsmall())
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .child(mono_text(group.title.clone())),
        );
    let mut marks = div().w(px(48.0)).flex_shrink_0().flex().items_center();
    for state in states {
        if group.members.iter().any(|file| match state {
            TintState::InProgress => file.entry.in_progress,
            TintState::Planned => file.entry.planned,
            TintState::Completed => file.entry.completed,
        }) {
            marks = marks.child(state_mark(state, cx));
        }
    }
    row = row.child(marks).child(task_count_cell(
        tickets_ui::files_and_tasks(group.members.len() as u32, tasks.len() as u32),
        tasks.len() as u32,
        actions.links.as_ref(),
        TaskScope::Paths(paths.clone()),
        cx,
    ));
    if landed && group.progress.total > 0 {
        let changed: BTreeSet<_> = paths
            .into_iter()
            .filter(|path| review.paths.iter().any(|delta| delta.path == *path))
            .collect();
        let accept_paths = changed.clone();
        let accept = actions.accept.clone();
        row = row
            .child(
                div()
                    .w(px(48.0))
                    .flex_shrink_0()
                    .children((group.progress.notes > 0).then(|| note_bubble(Some(group.progress.notes), cx))),
            )
            .child(
                Button::new(ElementId::Name(["overview-accept-", &group.key].concat().into()))
                    .label(labels::ACCEPT_ALL)
                    .outline()
                    .small()
                    .disabled(disabled || accepted || changed.is_empty())
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        accept(accept_paths.clone(), window, cx);
                    }),
            );
    }
    row.child(map_bar(&weights, cx))
}

fn group_section(groups: &[Group<'_>], input: &OverviewInput<'_>, landed: bool, cx: &App) -> Div {
    let OverviewInput {
        review,
        expanded,
        selected,
        disabled,
        actions,
        ..
    } = *input;
    let mut rows = div()
        .flex()
        .flex_col()
        .border_1()
        .border_color(cx.theme().border);
    for group in groups {
        let is_open = expanded.contains(&group.key);
        rows = rows.child(group_row(group, review, landed, is_open, disabled, actions, cx));
        if is_open {
            for file in &group.members {
                let path = file.path.clone();
                let click = actions.open.clone();
                let key_open = actions.open.clone();
                let key_select = actions.select.clone();
                let key_path = path.clone();
                let selectable = landed && review.paths.iter().any(|delta| delta.path == path);
                rows = rows.child(
                    render_file(
                        file,
                        1,
                        selected.contains(&path),
                        &FileRow {
                            cues: None,
                            actions: None,
                            links: actions.links.as_ref(),
                        },
                        cx,
                    )
                        .focusable()
                        .tab_stop(true)
                        .cursor_pointer()
                        .on_click(move |_, _, cx| click(BTreeSet::from([path.clone()]), None, cx))
                        .on_key_down(move |event: &KeyDownEvent, _, cx| {
                            if event.keystroke.modifiers.modified() {
                                return;
                            }
                            match event.keystroke.key.as_str() {
                                "enter" => {
                                    key_open(BTreeSet::from([key_path.clone()]), None, cx);
                                    cx.stop_propagation();
                                }
                                "space" if selectable => {
                                    key_select(BTreeSet::from([key_path.clone()]), cx);
                                    cx.stop_propagation();
                                }
                                _ => {}
                            }
                        }),
                );
            }
        }
    }
    rows
}

fn notes(review: &TicketFileReviewAggregate, visible: &BTreeSet<String>, open: &Open, cx: &App) -> Div {
    let notes: Vec<_> = review
        .notes_projection
        .iter()
        .filter(|note| visible.contains(note_path(note)))
        .collect();
    let mut body = div().flex().flex_col().gap_3();
    if notes.is_empty() {
        return body;
    }
    body = body.child(layout::section_header(labels::notes_heading(notes.len()), cx));
    let mut list = div()
        .flex()
        .flex_col()
        .border_1()
        .border_color(cx.theme().border);
    let last = notes.len() - 1;
    for (index, note) in notes.into_iter().enumerate() {
        let path = note_path(note).to_owned();
        let anchor = note.anchor.clone();
        let location = match &anchor {
            FileReviewAnchor::Line { line, .. } => [path.as_str(), ":", &line.to_string()].concat(),
            FileReviewAnchor::File(_) => path.clone(),
        };
        let click = open.clone();
        let keyboard = open.clone();
        let key_path = path.clone();
        let key_anchor = anchor.clone();
        list = list.child(
            div()
                .id(("overview-note", index))
                .focusable()
                .tab_stop(true)
                .h(px(32.0))
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap_3()
                .px_2()
                .when(index < last, |row| {
                    row.border_b_1()
                        .border_color(cx.theme().border.opacity(0.4))
                })
                .cursor_pointer()
                .on_click(move |_, _, cx| click(BTreeSet::from([path.clone()]), Some(anchor.clone()), cx))
                .on_key_down(move |event: &KeyDownEvent, _, cx| {
                    if event.keystroke.key == "enter" && !event.keystroke.modifiers.modified() {
                        keyboard(BTreeSet::from([key_path.clone()]), Some(key_anchor.clone()), cx);
                        cx.stop_propagation();
                    }
                })
                .child(note_bubble(None, cx))
                .child(
                    div()
                        .w(px(360.0))
                        .flex_shrink_0()
                        .truncate()
                        .child(mono_text(location)),
                )
                .child(div().flex_1().min_w_0().truncate().child(note.body.clone()))
                .child(
                    div()
                        .flex_shrink_0()
                        .text_color(cx.theme().muted_foreground)
                        .child(session_relative_time(note.at_ms)),
                ),
        );
    }
    body.child(list)
}

/// The groups use the same tree, selection, and landed review basis as the other views.
pub(super) fn render_overview(input: &OverviewInput<'_>, cx: &App) -> Div {
    let OverviewInput {
        tree,
        review,
        running,
        actions,
        ..
    } = *input;
    let landed = basis(review, running) == FilesBasis::Landed;
    let kinds = groups(tree, review);
    let visible: BTreeSet<_> = kinds
        .iter()
        .flat_map(|group| group.members.iter().map(|file| file.path.clone()))
        .collect();
    let mut body = div()
        .flex()
        .flex_col()
        .gap_3()
        .child(summary(&kinds, review, landed, cx))
        .child(group_section(&kinds, input, landed, cx));
    if landed {
        body = body.child(notes(review, &visible, &actions.open, cx));
    }
    body
}
