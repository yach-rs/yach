//! Pure tree and navigation model for ticket files.

use std::collections::{BTreeMap, BTreeSet};

use hades::ticket::{TicketFileEntry, TicketFileState, TicketFilesAggregate};

use crate::components::caret_tree::{TreeRow, TreeRowKind, tree_order};

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum TintState {
    InProgress,
    Planned,
    Completed,
}

impl From<TicketFileState> for TintState {
    fn from(state: TicketFileState) -> Self {
        match state {
            TicketFileState::InProgress => Self::InProgress,
            TicketFileState::Planned => Self::Planned,
            TicketFileState::Completed => Self::Completed,
        }
    }
}

#[derive(Clone, Debug)]
pub(super) struct FileNode {
    pub(super) name: String,
    pub(super) path: String,
    pub(super) entry: TicketFileEntry,
    pub(super) tint: TintState,
    pub(super) step: u8,
    pub(super) task_count: u32,
    pub(super) is_new: bool,
    pub(super) earlier_state: Option<TintState>,
}

#[derive(Clone, Debug)]
pub(super) struct FolderNode {
    pub(super) name: String,
    pub(super) path: String,
    pub(super) files: u32,
    pub(super) tasks: u32,
    pub(super) states: Vec<TintState>,
    pub(super) weights: [(TintState, u32); 3],
    pub(super) dominant: TintState,
    pub(super) folders: Vec<FolderNode>,
    pub(super) file_nodes: Vec<FileNode>,
}

#[derive(Clone, Debug)]
pub(super) struct FilesTree {
    pub(super) root_files: Vec<FileNode>,
    pub(super) folders: Vec<FolderNode>,
    pub(super) omitted: bool,
}

#[derive(Clone, Debug)]
pub(super) struct MapFrame {
    pub(super) name: Option<String>,
    pub(super) path: String,
    pub(super) collapsed: bool,
    pub(super) files: u32,
    pub(super) tasks: u32,
    pub(super) states: Vec<TintState>,
    pub(super) rows: Vec<Vec<MapItem>>,
}

#[derive(Clone, Debug)]
pub(super) enum MapItem {
    Segment {
        path: String,
        name: String,
        left: f32,
        width: f32,
        collapsed: bool,
        files: u32,
        tasks: u32,
        states: Vec<TintState>,
        weights: [(TintState, u32); 3],
    },
    Cell {
        path: String,
        name: String,
        left: f32,
        width: f32,
        node: FileNode,
        band: Option<TintState>,
    },
    Blank {
        left: f32,
        width: f32,
    },
}

fn file_weight(file: &FileNode) -> u64 {
    u64::from(file.task_count.max(1))
}

fn folder_weight(folder: &FolderNode) -> u64 {
    folder.file_nodes.iter().map(file_weight).sum::<u64>() + folder.folders.iter().map(folder_weight).sum::<u64>()
}

fn push_map_item(rows: &mut Vec<Vec<MapItem>>, row: u16, item: MapItem) {
    if rows.len() <= usize::from(row) {
        rows.resize_with(usize::from(row) + 1, Vec::new);
    }
    rows[usize::from(row)].push(item);
}

fn map_children(
    folders: &[FolderNode],
    files: &[FileNode],
    collapsed: &BTreeSet<String>,
    left: f32,
    width: f32,
    row: u16,
    rows: &mut Vec<Vec<MapItem>>,
) {
    let total = folders.iter().map(folder_weight).sum::<u64>() + files.iter().map(file_weight).sum::<u64>();
    if total == 0 {
        return;
    }
    let mut offset = 0_u64;
    for folder in folders {
        let weight = folder_weight(folder);
        let start = left + width * (offset as f32 / total as f32);
        offset += weight;
        let end = left + width * (offset as f32 / total as f32);
        let segment_width = end - start;
        let is_collapsed = collapsed.contains(&folder.path);
        push_map_item(
            rows,
            row,
            MapItem::Segment {
                path: folder.path.clone(),
                name: folder.name.clone(),
                left: start,
                width: segment_width,
                collapsed: is_collapsed,
                files: folder.files,
                tasks: folder.tasks,
                states: folder.states.clone(),
                weights: folder.weights,
            },
        );
        if is_collapsed {
            push_map_item(
                rows,
                row + 1,
                MapItem::Blank {
                    left: start,
                    width: segment_width,
                },
            );
        } else {
            map_folder_contents(folder, collapsed, start, segment_width, row + 1, rows);
        }
    }
    for file in files {
        let start = left + width * (offset as f32 / total as f32);
        offset += file_weight(file);
        let end = left + width * (offset as f32 / total as f32);
        push_map_item(
            rows,
            row + 1,
            MapItem::Cell {
                path: file.path.clone(),
                name: file.name.clone(),
                left: start,
                width: end - start,
                node: file.clone(),
                band: file.earlier_state,
            },
        );
    }
}

// Direct files occupy their own share at this row; nested segments start on the next row.
fn map_folder_contents(
    folder: &FolderNode,
    collapsed: &BTreeSet<String>,
    left: f32,
    width: f32,
    row: u16,
    rows: &mut Vec<Vec<MapItem>>,
) {
    let total = folder_weight(folder);
    if total == 0 {
        return;
    }
    let mut offset = 0_u64;
    for child in &folder.folders {
        offset += folder_weight(child);
    }
    for file in &folder.file_nodes {
        let start = left + width * (offset as f32 / total as f32);
        offset += file_weight(file);
        let end = left + width * (offset as f32 / total as f32);
        push_map_item(
            rows,
            row,
            MapItem::Cell {
                path: file.path.clone(),
                name: file.name.clone(),
                left: start,
                width: end - start,
                node: file.clone(),
                band: file.earlier_state,
            },
        );
    }
    if !folder.folders.is_empty() {
        map_children(
            &folder.folders,
            &[],
            collapsed,
            left,
            width * (folder.folders.iter().map(folder_weight).sum::<u64>() as f32 / total as f32),
            row + 1,
            rows,
        );
    }
}

pub(super) fn layout_map(tree: &FilesTree, collapsed: &BTreeSet<String>) -> Vec<MapFrame> {
    let mut frames = Vec::new();
    for folder in &tree.folders {
        let is_collapsed = collapsed.contains(&folder.path);
        let mut rows = Vec::new();
        if !is_collapsed {
            map_children(&folder.folders, &folder.file_nodes, collapsed, 0.0, 1.0, 0, &mut rows);
        }
        frames.push(MapFrame {
            name: Some(folder.name.clone()),
            path: folder.path.clone(),
            collapsed: is_collapsed,
            files: folder.files,
            tasks: folder.tasks,
            states: folder.states.clone(),
            rows,
        });
    }
    if !tree.root_files.is_empty() {
        let pending = PendingFolder {
            files: tree
                .root_files
                .iter()
                .map(|file| file.entry.clone())
                .collect(),
            ..Default::default()
        };
        let root = make_folder(String::new(), String::new(), pending);
        let mut rows = Vec::new();
        map_children(&[], &tree.root_files, collapsed, 0.0, 1.0, 0, &mut rows);
        frames.push(MapFrame {
            name: None,
            path: String::new(),
            collapsed: false,
            files: root.files,
            tasks: root.tasks,
            states: root.states,
            rows,
        });
    }
    frames
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum RowRef {
    Folder(String),
    File(String),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum MapKey {
    Frame(String),
    Segment(String),
    Cell(String),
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
                    dominant: folder.dominant,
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

fn file_node(entry: TicketFileEntry) -> FileNode {
    let task_count = entry.tasks.iter().collect::<BTreeSet<_>>().len() as u32;
    let tint = entry_states(&entry).next().unwrap_or(TintState::Planned);
    FileNode {
        name: entry
            .path
            .rsplit('/')
            .next()
            .unwrap_or(&entry.path)
            .to_owned(),
        path: entry.path.clone(),
        tint,
        step: opacity_step(task_count),
        task_count,
        is_new: entry.is_new,
        earlier_state: entry.earlier_state.map(Into::into),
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
    let mut weights = STATES.map(|state| {
        let ids: BTreeSet<_> = all
            .iter()
            .flat_map(|file| match state {
                TintState::InProgress => &file.entry.in_progress_tasks,
                TintState::Planned => &file.entry.planned_tasks,
                TintState::Completed => &file.entry.completed_tasks,
            })
            .collect();
        (state, ids.len() as u32)
    });
    if weights.iter().all(|(_, weight)| *weight == 0) {
        for (state, weight) in &mut weights {
            *weight = u32::from(states.contains(state));
        }
    }
    let dominant = weights
        .iter()
        .max_by_key(|(state, weight)| (*weight, std::cmp::Reverse(*state)))
        .map(|(state, _)| *state)
        .unwrap_or(TintState::Planned);
    FolderNode {
        name,
        path,
        files: all.len() as u32,
        tasks: tasks.len() as u32,
        states,
        weights,
        dominant,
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

    use super::{MapItem, RowRef, TintState, build_tree, layout_map, opacity_step, parent_row, visible_rows};

    fn entry(path: &str) -> TicketFileEntry {
        TicketFileEntry {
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
    fn map_keys_distinguish_a_file_and_folder_with_the_same_path() {
        assert_ne!(super::MapKey::Frame("same".into()), super::MapKey::Cell("same".into()));
        assert_ne!(
            super::MapKey::Segment("same".into()),
            super::MapKey::Cell("same".into())
        );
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
    fn folder_rollups_deduplicate_tasks_per_state_and_prefer_priority_on_ties() {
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
                (TintState::Planned, 1),
                (TintState::Completed, 1)
            ]
        );
        assert_eq!(folder.dominant, TintState::InProgress);
    }

    #[test]
    fn zero_weights_are_shared_only_by_present_states() {
        let mut a = entry("d/a");
        a.completed = true;
        let tree = tree(vec![a]);
        assert_eq!(
            tree.folders[0].weights,
            [
                (TintState::InProgress, 0),
                (TintState::Planned, 1),
                (TintState::Completed, 1)
            ]
        );
        assert_eq!(tree.folders[0].dominant, TintState::Planned);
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
            tree.root_files.iter().map(|f| f.tint).collect::<Vec<_>>(),
            [TintState::InProgress, TintState::Planned, TintState::Completed]
        );
        let file = &tree.root_files[0];
        assert_eq!(
            (file.task_count, file.step, file.is_new, file.earlier_state),
            (1, 1, true, Some(TintState::Completed))
        );
        assert_eq!(file.entry.earlier_state, Some(TicketFileState::Completed));
    }

    #[test]
    fn map_partitions_nested_extents_and_preserves_minimum_file_weight() {
        let mut heavy = entry("top/a/deep/heavy");
        heavy.tasks = vec!["1".into(), "2".into(), "3".into()];
        let tree = tree(vec![
            heavy,
            entry("top/a/direct"),
            entry("top/b/file"),
            entry("top/root"),
        ]);
        let frames = layout_map(&tree, &BTreeSet::new());
        let rows = &frames[0].rows;
        let segment = |path: &str| {
            rows.iter()
                .flatten()
                .find_map(|item| match item {
                    MapItem::Segment {
                        path: p, left, width, ..
                    } if p == path => Some((*left, *width)),
                    _ => None,
                })
                .unwrap()
        };
        let (a_left, a_width) = segment("top/a");
        let (deep_left, deep_width) = segment("top/a/deep");
        let (b_left, b_width) = segment("top/b");
        assert!((a_width - 4.0 / 6.0).abs() < 0.00001);
        assert!((b_width - 1.0 / 6.0).abs() < 0.00001);
        assert!(deep_left >= a_left && deep_left + deep_width <= a_left + a_width + 0.00001);
        assert!(a_left + a_width <= b_left + 0.00001);
        for item in rows.iter().flatten() {
            if let MapItem::Cell { width, .. } = item {
                assert!(*width >= 1.0 / 6.0 - 0.00001);
            }
        }
    }

    #[test]
    fn map_collapse_keeps_segment_space_and_root_has_no_header_name() {
        let tree = tree(vec![entry("top/a/file"), entry("top/b/file"), entry("root")]);
        let frames = layout_map(&tree, &BTreeSet::from(["top/a".to_owned()]));
        assert!(
            matches!(&frames[0].rows[0][0], MapItem::Segment { collapsed: true, width, .. } if (*width - 0.5).abs() < 0.00001)
        );
        assert!(matches!(&frames[0].rows[1][0], MapItem::Blank { width, .. } if (*width - 0.5).abs() < 0.00001));
        assert!(
            !frames[0]
                .rows
                .iter()
                .flatten()
                .any(|item| matches!(item, MapItem::Cell { path, .. } if path == "top/a/file"))
        );
        assert!(frames[1].name.is_none());
        assert!(!frames[1].collapsed);
        let frames = layout_map(&tree, &BTreeSet::from(["top".to_owned()]));
        assert!(frames[0].collapsed && frames[0].rows.is_empty());
    }

    #[test]
    fn map_band_uses_only_proven_earlier_state() {
        let mut proven = entry("a");
        proven.in_progress = true;
        proven.completed = true;
        proven.earlier_state = Some(TicketFileState::Completed);
        let mut unknown = entry("b");
        unknown.in_progress = true;
        unknown.completed = true;
        let frames = layout_map(&tree(vec![proven, unknown]), &BTreeSet::new());
        let cells = &frames[0].rows[1];
        assert!(
            matches!(&cells[0], MapItem::Cell { node, band: Some(TintState::Completed), .. } if node.tint == TintState::InProgress)
        );
        assert!(matches!(&cells[1], MapItem::Cell { band: None, .. }));
    }
}
