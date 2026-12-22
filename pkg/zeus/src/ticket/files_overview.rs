//! Grouped report over the visible file tree and its shared review state.

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, Div, ElementId, InteractiveElement as _, KeyDownEvent, ParentElement as _, StatefulInteractiveElement as _,
    Styled as _, Window, div, px,
};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, IconName, Sizable as _, button::ButtonVariants as _};
use hades::ticket::{FileReviewAnchor, TicketFileReviewAggregate, TicketFilesAggregate};

use super::files_model::{FileNode, FilesTree, FolderNode, TintState};
use super::files_review::{
    FileKind, FileProgress, FilesBasis, basis, file_kind, folder_progress, kind_progress, note_path,
};
use super::files_tree_map::{map_bar, render_file};
use super::files_view::{FOLDER, mark_state, state_mark};
use crate::application::theme::mono_text;
use crate::components::{Button, Icon, layout, marks::file_review_mark};
use crate::labels::{files_review as labels, tickets_ui};

type Toggle = Rc<dyn Fn(String, &mut App)>;
type Open = Rc<dyn Fn(BTreeSet<String>, Option<FileReviewAnchor>, &mut App)>;
type Accept = Rc<dyn Fn(BTreeSet<String>, &mut Window, &mut App)>;
type Select = Rc<dyn Fn(BTreeSet<String>, &mut App)>;

pub(super) struct Actions {
    pub(super) toggle: Toggle,
    pub(super) open: Open,
    pub(super) accept: Accept,
    pub(super) select: Select,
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

fn kind_label(kind: FileKind) -> &'static str {
    match kind {
        FileKind::Rust => labels::KIND_RUST,
        FileKind::Sql => labels::KIND_SQL,
        FileKind::Markdown => labels::KIND_MARKDOWN,
        FileKind::Other => labels::KIND_OTHER,
    }
}

fn groups<'a>(tree: &'a FilesTree, review: &TicketFileReviewAggregate) -> (Vec<Group<'a>>, Vec<Group<'a>>) {
    let mut files: Vec<&FileNode> = tree.root_files.iter().collect();
    for folder in &tree.folders {
        collect(folder, &mut files);
    }
    let visible: BTreeSet<_> = files.iter().map(|file| file.path.clone()).collect();
    let progress = kind_progress(review, &visible);
    let mut kinds: BTreeMap<FileKind, Vec<&FileNode>> = BTreeMap::new();
    let mut folders: BTreeMap<String, Vec<&FileNode>> = BTreeMap::new();
    for file in files {
        kinds.entry(file_kind(&file.path)).or_default().push(file);
        let folder = file.path.rsplit_once('/').map_or("", |(folder, _)| folder);
        folders.entry(folder.to_owned()).or_default().push(file);
    }
    let kinds = kinds
        .into_iter()
        .map(|(kind, members)| Group {
            key: ["kind:", kind_label(kind)].concat(),
            title: kind_label(kind).to_owned(),
            progress: progress.get(&kind).copied().unwrap_or_default(),
            members,
        })
        .collect();
    // The progress helper sees exactly the same bounded tree as this presentation.
    let shown = TicketFilesAggregate {
        files: folders
            .values()
            .flatten()
            .map(|file| file.entry.clone())
            .collect(),
        notes: vec![],
    };
    let folders = folders
        .keys()
        .map(|folder| {
            let members = if folder.is_empty() {
                folders.get(folder).cloned().unwrap_or_default()
            } else {
                folders
                    .iter()
                    .filter(|(path, _)| {
                        *path == folder
                            || path
                                .strip_prefix(folder.as_str())
                                .is_some_and(|suffix| suffix.starts_with('/'))
                    })
                    .flat_map(|(_, members)| members.iter().copied())
                    .collect()
            };
            Group {
                key: ["folder:", folder.as_str()].concat(),
                title: if folder.is_empty() {
                    labels::ROOT_FOLDER.to_owned()
                } else {
                    folder.clone()
                },
                progress: folder_progress(review, &shown, folder),
                members,
            }
        })
        .collect();
    (kinds, folders)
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
    let weights = states.map(|state| {
        let ids: BTreeSet<_> = group
            .members
            .iter()
            .flat_map(|file| match state {
                TintState::InProgress => &file.entry.in_progress_tasks,
                TintState::Planned => &file.entry.planned_tasks,
                TintState::Completed => &file.entry.completed_tasks,
            })
            .collect();
        (state, ids.len() as u32)
    });
    let dominant = group
        .members
        .first()
        .map_or(TintState::Planned, |file| file.tint);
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
        .h(px(32.0))
        .flex()
        .items_center()
        .gap_2()
        .px_2()
        .border_b_1()
        .border_color(cx.theme().border.opacity(0.4))
        .bg(mark_state(dominant).color(cx).opacity(0.09))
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
    for state in states {
        if group.members.iter().any(|file| match state {
            TintState::InProgress => file.entry.in_progress,
            TintState::Planned => file.entry.planned,
            TintState::Completed => file.entry.completed,
        }) {
            row = row.child(state_mark(state, cx));
        }
    }
    row = row.child(tickets_ui::files_and_tasks(
        group.members.len() as u32,
        tasks.len() as u32,
    ));
    if landed && group.progress.total > 0 {
        let changed: BTreeSet<_> = paths
            .into_iter()
            .filter(|path| review.paths.iter().any(|delta| delta.path == *path))
            .collect();
        let accept_paths = changed.clone();
        let accept = actions.accept.clone();
        let open = actions.open.clone();
        row = row
            .child(labels::remaining(group.progress.remaining))
            .child(labels::note_count(group.progress.notes))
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
            )
            .child(
                Button::new(ElementId::Name(["overview-feedback-", &group.key].concat().into()))
                    .label(labels::FEEDBACK)
                    .ghost()
                    .small()
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        open(changed.clone(), None, cx);
                    }),
            )
            .child(file_review_mark(accepted, cx));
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
                    render_file(file, 1, selected.contains(&path), None, None, cx)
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
    let mut body = div().flex().flex_col().gap_1();
    if !notes.is_empty() {
        body = body.child(layout::section_header_meta(
            labels::NOTES,
            labels::note_count(notes.len()),
            cx,
        ));
    }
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
        body = body.child(
            div()
                .id(("overview-note", index))
                .focusable()
                .tab_stop(true)
                .flex()
                .items_center()
                .gap_3()
                .px_2()
                .py_1()
                .border_1()
                .border_color(cx.theme().border)
                .cursor_pointer()
                .on_click(move |_, _, cx| click(BTreeSet::from([path.clone()]), Some(anchor.clone()), cx))
                .on_key_down(move |event: &KeyDownEvent, _, cx| {
                    if event.keystroke.key == "enter" && !event.keystroke.modifiers.modified() {
                        keyboard(BTreeSet::from([key_path.clone()]), Some(key_anchor.clone()), cx);
                        cx.stop_propagation();
                    }
                })
                .child(mono_text(location))
                .child(note.body.clone()),
        );
    }
    body
}

/// Both group lists use the same tree, selection, and landed review basis.
pub(super) fn render_overview(input: &OverviewInput<'_>, cx: &App) -> Div {
    let OverviewInput {
        tree,
        review,
        running,
        actions,
        ..
    } = *input;
    let landed = basis(review, running) == FilesBasis::Landed;
    let (kinds, folders) = groups(tree, review);
    let visible: BTreeSet<_> = kinds
        .iter()
        .flat_map(|group| group.members.iter().map(|file| file.path.clone()))
        .collect();
    let mut body = div()
        .flex()
        .flex_col()
        .gap_3()
        .child(layout::section_header(labels::BY_KIND, cx))
        .child(group_section(&kinds, input, landed, cx))
        .child(layout::section_header(labels::BY_FOLDER, cx))
        .child(group_section(&folders, input, landed, cx));
    if landed {
        body = body.child(notes(review, &visible, &actions.open, cx));
    }
    body
}
