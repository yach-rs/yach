//! Pure tree and navigation model for ticket files.

use std::collections::{BTreeMap, BTreeSet};

use hades::ticket::{TicketFileEntry, TicketFilesAggregate};

use crate::components::caret_tree::{TreeRow, TreeRowKind, tree_order};

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum TintState {
    InProgress,
    Planned,
    Completed,
}

#[derive(Clone, Debug)]
pub(super) struct FileNode {
    pub(super) name: String,
    pub(super) path: String,
    pub(super) entry: TicketFileEntry,
    /// Tasks per state; a file no task names weighs one under each state its evidence shows.
    pub(super) weights: [(TintState, u32); 3],
    pub(super) task_count: u32,
    pub(super) is_new: bool,
}

#[derive(Clone, Debug)]
pub(super) struct FolderNode {
    pub(super) name: String,
    pub(super) path: String,
    pub(super) files: u32,
    pub(super) tasks: u32,
    pub(super) states: Vec<TintState>,
    pub(super) weights: [(TintState, u32); 3],
    pub(super) folders: Vec<FolderNode>,
    pub(super) file_nodes: Vec<FileNode>,
}

#[derive(Clone, Debug)]
pub(super) struct FilesTree {
    pub(super) root_files: Vec<FileNode>,
    pub(super) folders: Vec<FolderNode>,
    pub(super) omitted: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum RowRef {
    Folder(String),
    File(String),
}

#[derive(Clone)]
pub(super) enum VisibleRow {
    Folder(FolderNode, usize),
    File(FileNode, usize),
}

impl VisibleRow {
    pub(super) fn key(&self) -> RowRef {
        match self {
            Self::Folder(node, _) => RowRef::Folder(node.path.clone()),
            Self::File(node, _) => RowRef::File(node.path.clone()),
        }
    }
}

pub(super) fn visible_nodes(tree: &FilesTree, collapsed: &BTreeSet<String>) -> Vec<VisibleRow> {
    fn visit(
        folders: &[FolderNode],
        files: &[FileNode],
        depth: usize,
        collapsed: &BTreeSet<String>,
        rows: &mut Vec<VisibleRow>,
    ) {
        for folder in folders {
            rows.push(VisibleRow::Folder(
                FolderNode {
                    name: folder.name.clone(),
                    path: folder.path.clone(),
                    files: folder.files,
                    tasks: folder.tasks,
                    states: folder.states.clone(),
                    weights: folder.weights,
                    folders: Vec::new(),
                    file_nodes: Vec::new(),
                },
                depth,
            ));
            if !collapsed.contains(&folder.path) {
                visit(&folder.folders, &folder.file_nodes, depth + 1, collapsed, rows);
            }
        }
        rows.extend(
            files
                .iter()
                .cloned()
                .map(|file| VisibleRow::File(file, depth)),
        );
    }
    let mut rows = Vec::new();
    visit(&tree.folders, &tree.root_files, 0, collapsed, &mut rows);
    rows
}

const STATES: [TintState; 3] = [TintState::InProgress, TintState::Planned, TintState::Completed];
const MAX_PATH_DEPTH: usize = 64;
const MAX_NODES: usize = 100_000;

#[derive(Default)]
struct PendingFolder {
    folders: BTreeMap<String, PendingFolder>,
    files: Vec<TicketFileEntry>,
}

pub(super) fn opacity_step(tasks: u32) -> u8 {
    tasks.clamp(1, 5) as u8
}

fn entry_states(entry: &TicketFileEntry) -> impl Iterator<Item = TintState> {
    [
        (TintState::InProgress, entry.in_progress),
        (TintState::Planned, entry.planned),
        (TintState::Completed, entry.completed),
    ]
    .into_iter()
    .filter_map(|(state, present)| present.then_some(state))
}

/// How many of a file's tasks sit in each state it holds.
fn file_weights(entry: &TicketFileEntry) -> [(TintState, u32); 3] {
    let distinct = |tasks: &[String]| tasks.iter().collect::<BTreeSet<_>>().len() as u32;
    STATES.map(|state| {
        let (present, tasks) = match state {
            TintState::InProgress => (entry.in_progress, &entry.in_progress_tasks),
            TintState::Planned => (entry.planned, &entry.planned_tasks),
            TintState::Completed => (entry.completed, &entry.completed_tasks),
        };
        (state, if present { distinct(tasks).max(1) } else { 0 })
    })
}

/// The per-state task weights of the files summed, in the same unit a file's own bar uses.
pub(super) fn state_weights<'a>(files: impl Iterator<Item = &'a FileNode> + Clone) -> [(TintState, u32); 3] {
    STATES.map(|state| {
        let sum = files
            .clone()
            .flat_map(|file| file.weights)
            .filter(|(weighed, _)| *weighed == state)
            .map(|(_, weight)| weight)
            .sum();
        (state, sum)
    })
}

fn file_node(entry: TicketFileEntry) -> FileNode {
    let task_count = entry.tasks.iter().collect::<BTreeSet<_>>().len() as u32;
    let weights = file_weights(&entry);
    FileNode {
        name: entry
            .path
            .rsplit('/')
            .next()
            .unwrap_or(&entry.path)
            .to_owned(),
        path: entry.path.clone(),
        weights,
        task_count,
        is_new: entry.is_new,
        entry,
    }
}

pub(super) fn build_tree(aggregate: &TicketFilesAggregate) -> FilesTree {
    let mut root = PendingFolder::default();
    let mut nodes = 0;
    let mut omitted = false;
    for entry in &aggregate.files {
        let parts: Vec<_> = entry.path.split('/').take(MAX_PATH_DEPTH + 1).collect();
        if parts.len() > MAX_PATH_DEPTH {
            omitted = true;
            continue;
        }
        let parents = &parts[..parts.len().saturating_sub(1)];
        let mut existing = &root;
        let mut missing = 0;
        for (index, part) in parents.iter().enumerate() {
            if let Some(next) = existing.folders.get(*part) {
                existing = next;
            } else {
                missing = parents.len() - index;
                break;
            }
        }
        if nodes + missing + 1 > MAX_NODES {
            omitted = true;
            continue;
        }
        nodes += missing + 1;
        let mut folder = &mut root;
        if let Some((parent, _)) = entry.path.rsplit_once('/') {
            for part in parent.split('/') {
                folder = folder.folders.entry(part.to_owned()).or_default();
            }
        }
        folder.files.push(entry.clone());
    }
    let mut folders: Vec<_> = root
        .folders
        .into_iter()
        .map(|(name, folder)| make_folder(name.clone(), name, folder))
        .collect();
    let mut root_files: Vec<_> = root.files.into_iter().map(file_node).collect();
    sort_children(&mut folders, &mut root_files);
    FilesTree {
        root_files,
        folders,
        omitted,
    }
}

fn make_folder(mut name: String, mut path: String, mut pending: PendingFolder) -> FolderNode {
    while pending.files.is_empty() && pending.folders.len() == 1 {
        let (child_name, child) = pending.folders.into_iter().next().expect("one child");
        name = [name.as_str(), child_name.as_str()].join("/");
        path = [path.as_str(), child_name.as_str()].join("/");
        pending = child;
    }
    let mut folders: Vec<_> = pending
        .folders
        .into_iter()
        .map(|(child_name, child)| {
            let child_path = [path.as_str(), child_name.as_str()].join("/");
            make_folder(child_name, child_path, child)
        })
        .collect();
    let mut file_nodes: Vec<_> = pending.files.into_iter().map(file_node).collect();
    sort_children(&mut folders, &mut file_nodes);
    let mut all = Vec::new();
    collect_files(&folders, &file_nodes, &mut all);
    let tasks: BTreeSet<_> = all
        .iter()
        .flat_map(|file| file.entry.tasks.iter())
        .collect();
    let states: Vec<_> = STATES
        .into_iter()
        .filter(|state| {
            all.iter()
                .any(|file| entry_states(&file.entry).any(|s| s == *state))
        })
        .collect();
    let weights = state_weights(all.iter().copied());
    FolderNode {
        name,
        path,
        files: all.len() as u32,
        tasks: tasks.len() as u32,
        states,
        weights,
        folders,
        file_nodes,
    }
}

fn collect_files<'a>(folders: &'a [FolderNode], files: &'a [FileNode], out: &mut Vec<&'a FileNode>) {
    out.extend(files);
    for folder in folders {
        collect_files(&folder.folders, &folder.file_nodes, out);
    }
}

fn sort_children(folders: &mut [FolderNode], files: &mut [FileNode]) {
    folders.sort_by(|a, b| {
        tree_order(
            &TreeRow::new(a.path.clone(), TreeRowKind::Directory),
            &TreeRow::new(b.path.clone(), TreeRowKind::Directory),
        )
    });
    files.sort_by(|a, b| {
        tree_order(
            &TreeRow::new(a.path.clone(), TreeRowKind::File),
            &TreeRow::new(b.path.clone(), TreeRowKind::File),
        )
    });
}

#[cfg(test)]
fn visible_rows(tree: &FilesTree, collapsed: &BTreeSet<String>) -> Vec<RowRef> {
    fn visit(folders: &[FolderNode], files: &[FileNode], collapsed: &BTreeSet<String>, rows: &mut Vec<RowRef>) {
        for folder in folders {
            rows.push(RowRef::Folder(folder.path.clone()));
            if !collapsed.contains(&folder.path) {
                visit(&folder.folders, &folder.file_nodes, collapsed, rows);
            }
        }
        rows.extend(files.iter().map(|file| RowRef::File(file.path.clone())));
    }
    let mut rows = Vec::new();
    visit(&tree.folders, &tree.root_files, collapsed, &mut rows);
    rows
}

pub(super) fn parent_row(tree: &FilesTree, row: &RowRef) -> Option<RowRef> {
    fn find(folders: &[FolderNode], files: &[FileNode], row: &RowRef, parent: Option<&str>) -> Option<RowRef> {
        if files
            .iter()
            .any(|file| row == &RowRef::File(file.path.clone()))
        {
            return parent.map(|path| RowRef::Folder(path.to_owned()));
        }
        for folder in folders {
            if row == &RowRef::Folder(folder.path.clone()) {
                return parent.map(|path| RowRef::Folder(path.to_owned()));
            }
            if let Some(found) = find(&folder.folders, &folder.file_nodes, row, Some(&folder.path)) {
                return Some(found);
            }
        }
        None
    }
    find(&tree.folders, &tree.root_files, row, None)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use hades::ticket::{TicketFileEntry, TicketFileState, TicketFilesAggregate};

    use super::{RowRef, TintState, build_tree, opacity_step, parent_row, visible_rows};

    fn entry(path: &str) -> TicketFileEntry {
        TicketFileEntry {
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
        }
    }

    fn tree(files: Vec<TicketFileEntry>) -> super::FilesTree {
        build_tree(&TicketFilesAggregate { files, notes: vec![] })
    }

    #[test]
    fn paths_beyond_depth_limit_are_omitted_without_building_folders() {
        let too_deep = [vec!["dir"; super::MAX_PATH_DEPTH], vec!["file"]]
            .concat()
            .join("/");
        let result = tree(vec![entry(&too_deep), entry("kept")]);
        assert!(result.omitted);
        assert!(result.folders.is_empty());
        assert_eq!(result.root_files.len(), 1);
        assert_eq!(result.root_files[0].path, "kept");
    }

    #[test]
    fn node_limit_leaves_later_entries_out() {
        let files = (0..=super::MAX_NODES)
            .map(|index| entry(&index.to_string()))
            .collect();
        let result = tree(files);
        assert!(result.omitted);
        assert_eq!(result.root_files.len(), super::MAX_NODES);
    }

    #[test]
    fn compressed_chains_order_and_navigation_use_real_paths() {
        let tree = tree(vec![
            entry("root.txt"),
            entry("z/a/f"),
            entry("b/file"),
            entry("z/a/sub/g"),
            entry("z/a/another"),
        ]);
        assert_eq!(
            tree.folders
                .iter()
                .map(|f| f.name.as_str())
                .collect::<Vec<_>>(),
            ["b", "z/a"]
        );
        assert_eq!(tree.folders[1].path, "z/a");
        let expected = vec![
            RowRef::Folder("b".into()),
            RowRef::File("b/file".into()),
            RowRef::Folder("z/a".into()),
            RowRef::Folder("z/a/sub".into()),
            RowRef::File("z/a/sub/g".into()),
            RowRef::File("z/a/another".into()),
            RowRef::File("z/a/f".into()),
            RowRef::File("root.txt".into()),
        ];
        assert_eq!(visible_rows(&tree, &BTreeSet::new()), expected);
        assert_eq!(
            parent_row(&tree, &RowRef::Folder("z/a/sub".into())),
            Some(RowRef::Folder("z/a".into()))
        );
        assert_eq!(
            parent_row(&tree, &RowRef::File("z/a/sub/g".into())),
            Some(RowRef::Folder("z/a/sub".into()))
        );
        assert_eq!(parent_row(&tree, &RowRef::Folder("z/a".into())), None);
        let collapsed = BTreeSet::from(["z/a".to_owned()]);
        assert_eq!(
            visible_rows(&tree, &collapsed),
            [
                expected[0].clone(),
                expected[1].clone(),
                expected[2].clone(),
                expected[7].clone()
            ]
        );
        assert_eq!(visible_rows(&tree, &BTreeSet::from(["a".to_owned()])), expected);
    }

    #[test]
    fn folder_rollups_deduplicate_tasks_and_weigh_states_by_file_tasks() {
        let mut a = entry("d/a");
        a.tasks = vec!["one".into(), "two".into()];
        a.planned_tasks = vec!["one".into()];
        a.in_progress = true;
        a.in_progress_tasks = vec!["two".into()];
        let mut b = entry("d/sub/b");
        b.tasks = vec!["one".into(), "two".into()];
        b.planned_tasks = vec!["one".into()];
        b.completed = true;
        b.completed_tasks = vec!["two".into()];
        let tree = tree(vec![a, b]);
        let folder = &tree.folders[0];
        assert_eq!((folder.files, folder.tasks), (2, 2));
        assert_eq!(
            folder.states,
            [TintState::InProgress, TintState::Planned, TintState::Completed]
        );
        assert_eq!(
            folder.weights,
            [
                (TintState::InProgress, 1),
                (TintState::Planned, 2),
                (TintState::Completed, 1)
            ]
        );
    }

    #[test]
    fn a_file_weighs_its_tasks_under_every_state_it_holds() {
        let mut a = entry("d/a");
        a.planned_tasks = vec!["one".into()];
        a.completed = true;
        a.completed_tasks = vec!["two".into(), "three".into()];
        let mut unnamed = entry("d/b");
        unnamed.planned = false;
        unnamed.in_progress = true;
        let tree = tree(vec![a, unnamed]);
        let folder = &tree.folders[0];
        assert_eq!(
            folder.file_nodes[0].weights,
            [
                (TintState::InProgress, 0),
                (TintState::Planned, 1),
                (TintState::Completed, 2)
            ]
        );
        assert_eq!(
            folder.weights,
            [
                (TintState::InProgress, 1),
                (TintState::Planned, 1),
                (TintState::Completed, 2)
            ]
        );
    }

    #[test]
    fn tint_opacity_and_evidence_are_preserved() {
        assert_eq!([0, 1, 2, 3, 4, 5, 20].map(opacity_step), [1, 1, 2, 3, 4, 5, 5]);
        let mut a = entry("a");
        a.in_progress = true;
        a.completed = true;
        a.is_new = true;
        a.earlier_state = Some(TicketFileState::Completed);
        a.tasks = vec!["same".into(), "same".into()];
        let mut b = entry("b");
        b.completed = true;
        let mut c = entry("c");
        c.planned = false;
        c.completed = true;
        let tree = tree(vec![a, b, c]);
        assert_eq!(
            tree.root_files
                .iter()
                .map(|f| f.weights)
                .collect::<Vec<_>>(),
            [
                [
                    (TintState::InProgress, 1),
                    (TintState::Planned, 1),
                    (TintState::Completed, 1)
                ],
                [
                    (TintState::InProgress, 0),
                    (TintState::Planned, 1),
                    (TintState::Completed, 1)
                ],
                [
                    (TintState::InProgress, 0),
                    (TintState::Planned, 0),
                    (TintState::Completed, 1)
                ],
            ]
        );
        let file = &tree.root_files[0];
        assert_eq!((file.task_count, file.is_new), (1, true));
        assert_eq!(file.entry.earlier_state, Some(TicketFileState::Completed));
    }
}
