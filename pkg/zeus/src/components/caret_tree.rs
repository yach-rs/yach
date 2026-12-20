//! Shared caret-based file tree.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use gpui::prelude::FluentBuilder as _;
use gpui::{
    Context, ElementId, EventEmitter, FocusHandle, InteractiveElement as _, IntoElement, KeyDownEvent,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, checkbox::Checkbox};
use kea::{VaultKnowledgeTreeEntry, VaultKnowledgeTreeEntryKind};

use super::Icon;

/// The source-neutral kind of an entry in either tree.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum TreeRowKind {
    File,
    Directory,
}

/// A display path and the path to send back to the source when a file is opened.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct TreeRow {
    pub(crate) path: String,
    pub(crate) target: String,
    pub(crate) kind: TreeRowKind,
}

impl TreeRow {
    /// Repository entries use the same relative path for display and selection.
    pub(crate) fn new(path: String, kind: TreeRowKind) -> Self {
        Self {
            target: path.clone(),
            path,
            kind,
        }
    }
}

impl From<VaultKnowledgeTreeEntry> for TreeRow {
    fn from(entry: VaultKnowledgeTreeEntry) -> Self {
        Self {
            path: entry.path,
            target: entry.backend_id,
            kind: match entry.kind {
                VaultKnowledgeTreeEntryKind::File => TreeRowKind::File,
                VaultKnowledgeTreeEntryKind::Directory => TreeRowKind::Directory,
            },
        }
    }
}

/// Compare paths in tree order, placing directories before files among siblings.
pub(crate) fn tree_order(a: &TreeRow, b: &TreeRow) -> Ordering {
    let mut left = a.path.split('/').peekable();
    let mut right = b.path.split('/').peekable();
    loop {
        match (left.next(), right.next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) => {
                let left_directory = left.peek().is_some() || a.kind == TreeRowKind::Directory;
                let right_directory = right.peek().is_some() || b.kind == TreeRowKind::Directory;
                let order = right_directory.cmp(&left_directory).then_with(|| x.cmp(y));
                if order != Ordering::Equal {
                    return order;
                }
            }
        }
    }
}

/// Returns the first file in display order, including folded folders.
pub(crate) fn first_file(rows: &[TreeRow]) -> Option<&str> {
    rows.iter()
        .filter(|row| row.kind == TreeRowKind::File)
        .min_by(|a, b| tree_order(a, b))
        .map(|row| row.target.as_str())
}

pub(crate) enum CaretTreeEvent {
    Select(String),
    Expanded(String),
    CheckedChange { path: String, checked: bool },
}

/// A retained, keyboard-navigable tree; checked paths identify source targets.
pub(crate) struct CaretTree {
    rows: Vec<TreeRow>,
    expanded: HashSet<String>,
    folder_notes: HashMap<String, &'static str>,
    checked: Option<HashSet<String>>,
    selected: Option<String>,
    cursor: Option<String>,
    focus: FocusHandle,
}

impl EventEmitter<CaretTreeEvent> for CaretTree {}

impl CaretTree {
    /// Pass checked paths to enable checkbox mode, or None for a selection-only tree.
    pub(crate) fn new(mut rows: Vec<TreeRow>, checked: Option<HashSet<String>>, cx: &mut Context<Self>) -> Self {
        rows.sort_by(tree_order);
        let mut tree = Self {
            rows,
            expanded: HashSet::new(),
            folder_notes: HashMap::new(),
            checked,
            selected: None,
            cursor: None,
            focus: cx.focus_handle().tab_stop(true),
        };
        tree.expand_checked();
        tree.cursor = tree.visible().first().map(|row| row.path.clone());
        tree
    }

    fn expand_checked(&mut self) {
        if let Some(checked) = &self.checked {
            for row in &self.rows {
                if row.kind == TreeRowKind::File && checked.contains(&row.target) {
                    for (index, _) in row.path.match_indices('/') {
                        self.expanded.insert(row.path[..index].to_owned());
                    }
                }
            }
        }
    }

    /// Replace entries without losing the user's existing folder state.
    pub(crate) fn set_rows(&mut self, mut rows: Vec<TreeRow>, cx: &mut Context<Self>) {
        rows.sort_by(tree_order);
        self.rows = rows;
        self.folder_notes
            .retain(|path, _| self.rows.iter().any(|row| &row.path == path));
        self.expand_checked();
        if !self
            .rows
            .iter()
            .any(|row| Some(&row.path) == self.cursor.as_ref())
        {
            self.cursor = self.visible().first().map(|row| row.path.clone());
        }
        cx.notify();
    }

    pub(crate) fn is_expanded(&self, path: &str) -> bool {
        self.expanded.contains(path)
    }

    pub(crate) fn set_folder_note(&mut self, path: String, note: Option<&'static str>, cx: &mut Context<Self>) {
        if let Some(note) = note {
            self.folder_notes.insert(path, note);
        } else {
            self.folder_notes.remove(&path);
        }
        cx.notify();
    }

    /// Synchronize the open file with the host.
    pub(crate) fn set_selected(&mut self, selected: Option<String>, cx: &mut Context<Self>) {
        self.selected = selected;
        cx.notify();
    }

    /// Replace checked targets after a host-side edit.
    pub(crate) fn set_checked(&mut self, checked: Option<HashSet<String>>, cx: &mut Context<Self>) {
        self.checked = checked;
        self.expand_checked();
        cx.notify();
    }

    fn visible(&self) -> Vec<&TreeRow> {
        self.rows
            .iter()
            .filter(|row| {
                row.path
                    .match_indices('/')
                    .all(|(index, _)| self.expanded.contains(&row.path[..index]))
            })
            .collect()
    }

    fn expand_folder(&mut self, path: String, cx: &mut Context<Self>) -> bool {
        if !self.expanded.insert(path.clone()) {
            return false;
        }
        cx.emit(CaretTreeEvent::Expanded(path));
        true
    }

    fn toggle_check(&mut self, target: String, cx: &mut Context<Self>) {
        let Some(checked) = &mut self.checked else { return };
        let value = if checked.remove(&target) {
            false
        } else {
            checked.insert(target.clone());
            true
        };
        cx.emit(CaretTreeEvent::CheckedChange {
            path: target,
            checked: value,
        });
        cx.notify();
    }

    fn activate(&mut self, path: &str, cx: &mut Context<Self>) {
        let Some(row) = self.rows.iter().find(|row| row.path == path).cloned() else {
            return;
        };
        self.cursor = Some(row.path.clone());
        match row.kind {
            TreeRowKind::Directory => {
                if !self.expanded.remove(&row.path) {
                    self.expand_folder(row.path, cx);
                }
            }
            TreeRowKind::File => {
                self.selected = Some(row.target.clone());
                cx.emit(CaretTreeEvent::Select(row.target));
            }
        }
        cx.notify();
    }

    fn key_down(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        if event.keystroke.modifiers.modified() {
            return;
        }
        let key = event.keystroke.key.as_str();
        let visible: Vec<TreeRow> = self.visible().into_iter().cloned().collect();
        let index = self
            .cursor
            .as_ref()
            .and_then(|path| visible.iter().position(|row| &row.path == path));
        let current = index.and_then(|i| visible.get(i)).cloned();
        let next = match key {
            "down" => visible.get(index.map_or(0, |i| (i + 1).min(visible.len().saturating_sub(1)))),
            "up" => visible.get(index.map_or(0, |i| i.saturating_sub(1))),
            _ => None,
        }
        .map(|row| row.path.clone());
        match key {
            "up" | "down" => self.cursor = next,
            "enter" => {
                if let Some(row) = current {
                    self.activate(&row.path, cx);
                }
            }
            "space" => {
                if let Some(row) = current.filter(|row| row.kind == TreeRowKind::File) {
                    self.toggle_check(row.target, cx);
                }
            }
            "right" => {
                if let Some(row) = current.filter(|row| row.kind == TreeRowKind::Directory)
                    && !self.expand_folder(row.path.clone(), cx)
                {
                    let prefix = [row.path.as_str(), "/"].concat();
                    if let Some(child) = visible
                        .get(index.unwrap_or(0) + 1)
                        .filter(|child| child.path.starts_with(&prefix))
                    {
                        self.cursor = Some(child.path.clone());
                    }
                }
            }
            "left" => {
                if let Some(row) = current
                    && (row.kind != TreeRowKind::Directory || !self.expanded.remove(&row.path))
                {
                    self.cursor = row
                        .path
                        .rsplit_once('/')
                        .map(|(parent, _)| parent.to_owned());
                }
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{TreeRow, TreeRowKind, first_file, tree_order};

    #[test]
    fn tree_order_groups_children_and_places_directories_before_files() {
        use TreeRowKind::{Directory, File};
        let mut rows = vec![
            TreeRow::new("a.txt".into(), File),
            TreeRow::new("z/file.txt".into(), File),
            TreeRow::new("z".into(), Directory),
            TreeRow::new("z/nested/last.txt".into(), File),
            TreeRow::new("z/nested".into(), Directory),
            TreeRow::new("b".into(), Directory),
            TreeRow::new("b/file.txt".into(), File),
        ];
        assert_eq!(first_file(&rows), Some("b/file.txt"));
        rows.sort_by(tree_order);
        assert_eq!(
            rows.iter().map(|row| row.path.as_str()).collect::<Vec<_>>(),
            [
                "b",
                "b/file.txt",
                "z",
                "z/nested",
                "z/nested/last.txt",
                "z/file.txt",
                "a.txt",
            ]
        );
    }
}

impl Render for CaretTree {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let active = cx.theme().list_active;
        let hover = cx.theme().secondary.opacity(0.5);
        let muted = cx.theme().muted_foreground;
        let mut tree = div()
            .id("caret-tree")
            .track_focus(&self.focus)
            .flex()
            .flex_col()
            .on_key_down(cx.listener(|tree, event: &KeyDownEvent, _, cx| tree.key_down(event, cx)));
        for row in self.visible() {
            let path = row.path.clone();
            let target = row.target.clone();
            let is_directory = row.kind == TreeRowKind::Directory;
            let selected = !is_directory && self.selected.as_ref() == Some(&target);
            let cursor = self.focus.is_focused(window) && self.cursor.as_ref() == Some(&path);
            let expanded = self.expanded.contains(&path);
            let label = path.rsplit('/').next().unwrap_or(&path).to_owned();
            let indent = 8.0 + 12.0 * path.matches('/').count() as f32;
            let focus = self.focus.clone();
            let click_path = path.clone();
            let mut item = div()
                .id(ElementId::Name(["caret-tree-row-", &path].concat().into()))
                .flex()
                .items_center()
                .gap_1()
                .w_full()
                .min_w_0()
                .pl(px(indent))
                .pr_2()
                .py(px(3.0))
                .text_sm()
                .cursor_pointer()
                .when(selected || cursor, |item| item.bg(active))
                .when(!selected && !cursor, |item| item.hover(move |style| style.bg(hover)))
                .on_click(cx.listener(move |tree, _, window, cx| {
                    window.focus(&focus, cx);
                    tree.activate(&click_path, cx);
                }));
            if !is_directory && let Some(checked) = &self.checked {
                let owner = cx.weak_entity();
                let target = target.clone();
                let check_path = path.clone();
                item = item.child(
                    Checkbox::new(ElementId::Name(["caret-tree-check-", &path].concat().into()))
                        .checked(checked.contains(&target))
                        .tab_stop(false)
                        .accessibility_label(label.clone())
                        .on_change(move |_, _, cx| {
                            cx.stop_propagation();
                            let _ = owner.update(cx, |tree, cx| {
                                tree.cursor = Some(check_path.clone());
                                tree.toggle_check(target.clone(), cx);
                            });
                        }),
                );
            }
            let icon = if is_directory {
                if expanded {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                }
            } else {
                IconName::FileText
            };
            item = item
                .child(Icon::new(icon).xsmall().text_color(muted))
                .child(div().min_w_0().truncate().child(label));
            tree = tree.child(item);
            if expanded && let Some(note) = self.folder_notes.get(&path) {
                tree = tree.child(
                    div()
                        .pl(px(indent + 12.0))
                        .text_sm()
                        .text_color(muted)
                        .child(*note),
                );
            }
        }
        tree
    }
}
