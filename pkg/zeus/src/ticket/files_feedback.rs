//! Retained selected-file feedback presentation.

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AppContext as _, Context, Entity, FocusHandle, InteractiveElement as _, IntoElement, KeyDownEvent,
    ParentElement as _, Render, ScrollHandle, StatefulInteractiveElement as _, Styled as _, Subscription, WeakEntity,
    Window, div,
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _,
    button::ButtonVariants as _,
    input::{Input, InputEvent, InputState},
    tooltip::Tooltip,
};
use hades::project::ReviewDiffOutcome;
use hades::tasks::TaskId;
use hades::ticket::{
    EntryStatus, FileReviewAnchor, FileReviewBatch, FileReviewNote, FileReviewNoteDraft, FileReviewNotePlacement,
    FileReviewSide, TicketFileReviewAggregate, TicketFilesAggregate,
};
use hades::utils::session_enqueue::{EnqueueOutcome, EnqueueRefusal, SessionEnqueue};
use hermes::{DiscussBridge, rank_mention_matches};

use super::files_diff::{
    DiffDisplay, DisplayNote, LineClick, NamedTask, OpenTask, focused_row, note_line, render_diff,
};
use super::files_review::{
    FilesBackend, FilesBasis, FilesStaleEvidence, FilesWriteOutcome, accepted, basis, notes_for_file, scoped_paths,
};
use super::files_view::FilesView;
use crate::application::shell::services::DomainServices;
use crate::application::theme::mono_text;
use crate::components::Button;
use crate::components::library::{self, Detail, LibrarySwitch, Sidebar};
use crate::labels::files_review as labels;
use crate::labels::tickets_ui::FILES_HEADING;

struct DiffSection {
    syntax: Vec<super::files_diff::LineStyles>,
    name: Option<String>,
    outcome: ReviewDiffOutcome,
    text: Option<String>,
}

enum DraftTarget {
    Planning,
    Live,
    Landed {
        batch: FileReviewBatch,
        side_line: Option<(FileReviewSide, u32)>,
    },
}

impl DraftTarget {
    fn note_batch(&self, text: String) -> Option<FileReviewBatch> {
        let Self::Landed { batch, side_line } = self else {
            return None;
        };
        let mut batch = batch.clone();
        batch.note = Some(FileReviewNoteDraft {
            side_line: *side_line,
            body: text,
        });
        Some(batch)
    }
}

fn discard_draft<T>(draft: &mut Option<T>, target: &mut Option<DraftTarget>) {
    *draft = None;
    *target = None;
}

fn discard_planning_draft<T>(planning: bool, draft: &mut Option<T>, target: &mut Option<DraftTarget>) {
    if !planning && matches!(target, Some(DraftTarget::Planning)) {
        discard_draft(draft, target);
    }
}

fn section_notes<'a>(
    notes: &[(&'a FileReviewNote, FileReviewNotePlacement)],
    section: Option<&str>,
) -> Vec<DisplayNote<'a>> {
    notes
        .iter()
        .filter_map(|(note, placement)| match &note.anchor {
            FileReviewAnchor::Line { section: anchor, .. }
                if *placement == FileReviewNotePlacement::OnLine && anchor.as_deref() == section =>
            {
                Some(DisplayNote { note, inline: true })
            }
            _ => None,
        })
        .collect()
}

/// Owns the selected file and asynchronous evidence reads for the feedback pane.
pub(super) struct FeedbackPane {
    backend: FilesBackend,
    domains: DomainServices,
    bridge: Option<DiscussBridge>,
    open_task: Option<OpenTask>,
    paths: Vec<String>,
    search: Option<(Entity<InputState>, Subscription)>,
    focused: Option<String>,
    focused_line: Option<(usize, FileReviewSide, u32)>,
    pending_anchor: Option<(Option<String>, FileReviewSide, u32)>,
    diff_focus: FocusHandle,
    diff_scroll: ScrollHandle,
    scroll_anchor: bool,
    review: Option<std::sync::Arc<TicketFileReviewAggregate>>,
    files: Option<std::sync::Arc<TicketFilesAggregate>>,
    running: bool,
    planning: bool,
    show_accepted: bool,
    diffs: BTreeMap<String, Vec<DiffSection>>,
    generation: u64,
    draft: Option<Entity<InputState>>,
    draft_target: Option<DraftTarget>,
    planning_input_requested: bool,
    failed: BTreeSet<String>,
    pending: bool,
    note_failed: bool,
    accept_failed: bool,
    refusal: Option<EnqueueRefusal>,
    stale: Option<FilesStaleEvidence>,
    owner: WeakEntity<FilesView>,
}

impl FeedbackPane {
    pub(super) fn new(
        backend: FilesBackend,
        domains: DomainServices,
        bridge: Option<DiscussBridge>,
        owner: WeakEntity<FilesView>,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            backend,
            domains,
            bridge,
            open_task: None,
            paths: Vec::new(),
            search: None,
            focused: None,
            focused_line: None,
            pending_anchor: None,
            diff_focus: cx.focus_handle().tab_stop(true),
            diff_scroll: ScrollHandle::new(),
            scroll_anchor: false,
            review: None,
            files: None,
            running: false,
            planning: false,
            show_accepted: false,
            diffs: BTreeMap::new(),
            generation: 0,
            draft: None,
            draft_target: None,
            planning_input_requested: false,
            failed: BTreeSet::new(),
            pending: false,
            note_failed: false,
            accept_failed: false,
            refusal: None,
            stale: None,
            owner,
        }
    }

    pub(super) fn set_open_task(&mut self, callback: Option<OpenTask>) {
        self.open_task = callback;
    }

    pub(super) fn focused_path(&self) -> Option<&str> {
        self.focused.as_deref()
    }

    fn move_line(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Some(path) = &self.focused else { return };
        let Some(sections) = self.diffs.get(path) else { return };
        let mut lines = Vec::new();
        for (index, section) in sections.iter().enumerate() {
            if let ReviewDiffOutcome::Diff(diff) = &section.outcome {
                for line in diff
                    .sections
                    .iter()
                    .flat_map(|part| &part.hunks)
                    .flat_map(|hunk| &hunk.lines)
                {
                    if let Some(number) = line.new_line {
                        lines.push((index, FileReviewSide::New, number));
                    } else if let Some(number) = line.old_line {
                        lines.push((index, FileReviewSide::Old, number));
                    }
                }
            }
        }
        if lines.is_empty() {
            return;
        }
        let current = self
            .focused_line
            .and_then(|line| lines.iter().position(|item| *item == line));
        let index = if forward {
            current.map_or(0, |i| (i + 1).min(lines.len() - 1))
        } else {
            current.map_or(0, |i| i.saturating_sub(1))
        };
        self.focused_line = Some(lines[index]);
        self.scroll_anchor = true;
        cx.notify();
    }

    /// Clicking a diff line selects it and opens a note on it unless a note is already being written.
    fn select_line(&mut self, line: (usize, FileReviewSide, u32), window: &mut Window, cx: &mut Context<Self>) {
        self.focused_line = Some(line);
        self.diff_focus.focus(window, cx);
        if self.draft.is_none() {
            self.open_composer(window, cx);
        }
        cx.notify();
    }
    fn move_file(&mut self, forward: bool, cx: &mut Context<Self>) {
        let paths = self.matching_paths(cx);
        if paths.is_empty() {
            return;
        }
        let current = self
            .focused
            .as_ref()
            .and_then(|path| paths.iter().position(|item| item == path));
        let index = if forward {
            current.map_or(0, |i| (i + 1).min(paths.len() - 1))
        } else {
            current.map_or(0, |i| i.saturating_sub(1))
        };
        self.focused = Some(paths[index].clone());
        self.focused_line = None;
        self.load_focused(cx);
        cx.notify();
    }

    fn visible_paths(&self) -> Vec<String> {
        self.paths
            .iter()
            .filter(|path| {
                self.review.as_ref().is_none_or(|review| {
                    basis(review, self.running) != FilesBasis::Landed
                        || !review.paths.iter().any(|item| &item.path == *path)
                        || accepted(review, path) == self.show_accepted
                })
            })
            .cloned()
            .collect()
    }

    fn matching_paths(&self, cx: &Context<Self>) -> Vec<String> {
        let paths = self.visible_paths();
        let Some((input, _)) = &self.search else {
            return paths;
        };
        let query = input.read(cx).value();
        let query = query.trim();
        if query.is_empty() {
            return paths;
        }
        rank_mention_matches(&paths, query, |path| [path.rsplit('/').next(), Some(path.as_str())])
            .into_iter()
            .map(|index| paths[index].clone())
            .collect()
    }

    fn select_filter(&mut self, accepted: bool, cx: &mut Context<Self>) {
        self.show_accepted = accepted;
        let visible = self.visible_paths();
        if !self
            .focused
            .as_ref()
            .is_some_and(|path| visible.contains(path))
        {
            self.focused = visible.first().cloned();
            self.focused_line = None;
            self.load_focused(cx);
        }
        cx.notify();
    }

    pub(super) fn open_anchor(&mut self, anchor: FileReviewAnchor, cx: &mut Context<Self>) {
        let inline = self.review.as_ref().is_some_and(|review| {
            review
                .notes_projection
                .iter()
                .zip(&review.note_placements)
                .any(|(note, placement)| note.anchor == anchor && *placement == FileReviewNotePlacement::OnLine)
        });
        let unit = match anchor {
            FileReviewAnchor::File(unit) => {
                self.pending_anchor = None;
                unit
            }
            FileReviewAnchor::Line {
                unit,
                section,
                side,
                line,
                ..
            } => {
                self.pending_anchor = inline.then_some((section, side, line));
                unit
            }
        };
        if self.paths.contains(&unit.path) {
            self.focused = Some(unit.path);
            self.load_focused(cx);
            cx.notify();
        }
    }

    fn open_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.draft.is_none() {
            let Some(review) = &self.review else { return };
            let target = match basis(review, self.running) {
                FilesBasis::Live if !self.planning => DraftTarget::Live,
                FilesBasis::Landed if !self.planning => {
                    let Some(path) = &self.focused else { return };
                    let Some(mut batch) = self
                        .backend
                        .acceptance_batch(review, &BTreeSet::from([path.clone()]), "")
                    else {
                        self.note_failed = true;
                        cx.notify();
                        return;
                    };
                    let side_line = if let Some((index, side, line)) = self.focused_line {
                        let Some(section) = self
                            .diffs
                            .get(path)
                            .and_then(|sections| sections.get(index))
                        else {
                            return;
                        };
                        let ReviewDiffOutcome::Diff(diff) = &section.outcome else {
                            return;
                        };
                        let Some(pair) = diff.sections.first() else { return };
                        batch.files[0].section = section.name.clone();
                        batch.files[0].evidence.base_commit = pair.base_commit.clone();
                        batch.files[0].evidence.landed_commit = pair.landed_commit.clone();
                        Some((side, line))
                    } else {
                        None
                    };
                    DraftTarget::Landed { batch, side_line }
                }
                _ => return,
            };
            self.draft_target = Some(target);
            self.draft = Some(cx.new(|cx| InputState::new(window, cx).placeholder(labels::NOTE)));
        }
        if let Some(input) = &self.draft {
            input.update(cx, |state, cx| state.focus(window, cx));
        }
        cx.notify();
    }

    fn send_note(&mut self, cx: &mut Context<Self>) {
        if self.pending || self.planning {
            return;
        }
        if matches!(self.draft_target.as_ref(), Some(DraftTarget::Live))
            && self
                .review
                .as_ref()
                .is_some_and(|review| basis(review, self.running) == FilesBasis::Live)
        {
            self.send_steer(cx);
            return;
        }
        if !self
            .review
            .as_ref()
            .is_some_and(|review| basis(review, self.running) == FilesBasis::Landed)
        {
            return;
        }
        let (Some(target), Some(input)) = (&self.draft_target, &self.draft) else {
            return;
        };
        let text = input.read(cx).value().to_string();
        if text.trim().is_empty() {
            return;
        }
        let Some(batch) = target.note_batch(text) else { return };
        let backend = self.backend.clone();
        self.pending = true;
        self.note_failed = false;
        let task = self
            .domains
            .runtime
            .spawn(async move { backend.note(batch).await });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |pane, cx| {
                pane.pending = false;
                match result {
                    Ok(Ok(FilesWriteOutcome::Applied)) => {
                        pane.draft = None;
                        pane.draft_target = None;
                        pane.stale = None;
                    }
                    Ok(Ok(FilesWriteOutcome::Stale(basis))) => {
                        pane.stale = Some(basis);
                        let _ = pane.owner.update(cx, |view, cx| view.changed(cx));
                    }
                    _ => pane.note_failed = true,
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn send_steer(&mut self, cx: &mut Context<Self>) {
        if self.eligibility_refusal().is_some() {
            return;
        }
        let Some(input) = &self.draft else { return };
        let text = input.read(cx).value().to_string();
        if text.trim().is_empty() {
            return;
        }
        let Some(bridge) = self.bridge.clone() else {
            self.refusal = Some(EnqueueRefusal::NotReady);
            cx.notify();
            return;
        };
        let session = self
            .backend
            .ticket_id()
            .and_then(|id| self.domains.store.ticket(id))
            .and_then(|ticket| ticket.detail)
            .and_then(|detail| {
                detail
                    .view
                    .ticket
                    .entries
                    .iter()
                    .find(|entry| matches!(entry.status, EntryStatus::Running))
                    .and_then(|entry| entry.session_id)
            });
        let Some(session) = session else {
            self.refusal = Some(EnqueueRefusal::NotReady);
            cx.notify();
            return;
        };
        self.refusal = None;
        self.pending = true;
        let task = self
            .domains
            .runtime
            .spawn(async move { bridge.enqueue(session, text).await });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |pane, cx| {
                pane.pending = false;
                match result {
                    Ok(EnqueueOutcome::Queued) => {
                        pane.draft = None;
                        pane.draft_target = None;
                        pane.refusal = None;
                    }
                    Ok(EnqueueOutcome::Refused(reason)) => pane.refusal = Some(reason),
                    Err(_) => pane.refusal = Some(EnqueueRefusal::NotReady),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn eligibility_refusal(&self) -> Option<EnqueueRefusal> {
        let bridge = self.bridge.as_ref()?;
        let session = self
            .backend
            .ticket_id()
            .and_then(|id| self.domains.store.ticket(id))
            .and_then(|ticket| ticket.detail)
            .and_then(|detail| {
                detail
                    .view
                    .ticket
                    .entries
                    .iter()
                    .find(|entry| matches!(entry.status, EntryStatus::Running))
                    .and_then(|entry| entry.session_id)
            });
        let Some(session) = session else {
            return Some(EnqueueRefusal::NotReady);
        };
        let eligibility = bridge.eligibility(session);
        if !eligibility.ready {
            Some(EnqueueRefusal::NotReady)
        } else if !eligibility.admitted {
            Some(EnqueueRefusal::NotAdmitted)
        } else {
            None
        }
    }

    fn accept_file(&mut self, all: bool, cx: &mut Context<Self>) {
        if self.pending || self.planning {
            return;
        }
        let (Some(path), Some(review)) = (&self.focused, &self.review) else {
            return;
        };
        if basis(review, self.running) != FilesBasis::Landed {
            return;
        }
        let paths = if all {
            let scope = self.paths.iter().cloned().collect();
            let remaining = review.remaining.iter().cloned().collect();
            scoped_paths(&scope, None, Some(&remaining), None)
        } else {
            BTreeSet::from([path.clone()])
        };
        let Some(batch) = self.backend.acceptance_batch(review, &paths, "") else {
            self.accept_failed = true;
            cx.notify();
            return;
        };
        let backend = self.backend.clone();
        self.pending = true;
        let task = self
            .domains
            .runtime
            .spawn(async move { backend.accept(batch).await });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |pane, cx| {
                pane.pending = false;
                match result {
                    Ok(Ok(FilesWriteOutcome::Applied)) => {
                        pane.stale = None;
                        pane.accept_failed = false;
                        pane.move_file(true, cx);
                    }
                    Ok(Ok(FilesWriteOutcome::Stale(basis))) => {
                        pane.stale = Some(basis);
                        let _ = pane.owner.update(cx, |view, cx| view.changed(cx));
                    }
                    _ => pane.accept_failed = true,
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn update_scope(
        &mut self,
        files: std::sync::Arc<TicketFilesAggregate>,
        review: std::sync::Arc<TicketFileReviewAggregate>,
        selected: &BTreeSet<String>,
        follow_live: bool,
        cx: &mut Context<Self>,
    ) {
        let ticket = self
            .backend
            .ticket_id()
            .and_then(|id| self.domains.store.ticket(id))
            .and_then(|ticket| ticket.detail);
        self.running = follow_live;
        self.planning = ticket.as_ref().is_some_and(|detail| {
            detail
                .view
                .ticket
                .entries
                .iter()
                .all(|entry| matches!(entry.status, EntryStatus::Upcoming) && entry.session_id.is_none())
        });
        discard_planning_draft(self.planning, &mut self.draft, &mut self.draft_target);
        self.paths = files
            .files
            .iter()
            .filter(|item| selected.is_empty() || selected.contains(&item.path))
            .map(|item| item.path.clone())
            .collect();
        if !self
            .focused
            .as_ref()
            .is_some_and(|path| self.paths.contains(path))
        {
            self.focused = self.paths.first().cloned();
        }
        self.review = Some(review);
        self.files = Some(files);
        if selected.len() == 1
            && let Some(path) = selected.first()
            && self.paths.contains(path)
        {
            self.focused = Some(path.clone());
            if let Some(review) = &self.review
                && basis(review, self.running) == FilesBasis::Landed
                && review.paths.iter().any(|item| item.path == *path)
            {
                self.show_accepted = accepted(review, path);
            }
        }
        let visible = self.visible_paths();
        if !self
            .focused
            .as_ref()
            .is_some_and(|path| visible.contains(path))
        {
            self.focused = visible.first().cloned();
            self.focused_line = None;
        }
        self.diffs.clear();
        self.failed.clear();
        self.focused_line = None;
        self.load_focused(cx);
        cx.notify();
    }

    fn load_focused(&mut self, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        let Some(path) = self.focused.clone() else { return };
        let Some(review) = &self.review else { return };
        let selected_basis = basis(review, self.running);
        if self.planning || selected_basis == FilesBasis::Unavailable {
            return;
        }
        let pairs: Vec<_> = if selected_basis == FilesBasis::Live {
            review
                .live
                .iter()
                .map(|live| (None, live.base_commit.clone(), live.checkpoint_commit.clone()))
                .collect()
        } else if let Some(delta) = review.paths.iter().find(|delta| delta.path == path) {
            if delta.composed {
                delta
                    .combined_pair
                    .iter()
                    .map(|pair| (None, pair.base_commit.clone(), pair.landed_commit.clone()))
                    .collect()
            } else {
                delta
                    .landings
                    .iter()
                    .map(|landing| {
                        (
                            Some(landing.execution_id.clone()),
                            landing.base_commit.clone(),
                            landing.landed_commit.clone(),
                        )
                    })
                    .collect()
            }
        } else {
            Vec::new()
        };
        let attempt = if selected_basis == FilesBasis::Live {
            review.verified_attempt.clone()
        } else {
            None
        };
        let received = self.backend.ticket_id().is_none();
        if !received && (pairs.is_empty() || (selected_basis == FilesBasis::Live && attempt.is_none())) {
            self.failed.insert(path);
            cx.notify();
            return;
        }
        let backend = self.backend.clone();
        let read_path = path.clone();
        let revision = review.head_commit.clone();
        let theme = cx.theme().highlight_theme.clone();
        let language = crate::components::file_viewer::language(&read_path);
        let task = self.domains.runtime.spawn(async move {
            if received {
                let revision = revision.ok_or(())?;
                return Ok(backend
                    .received_diff_sections(&read_path, &revision)
                    .await?
                    .into_iter()
                    .map(|item| DiffSection {
                        syntax: super::files_diff::syntax(&item.outcome, language, theme.as_ref()),
                        name: item.name,
                        outcome: item.outcome,
                        text: item.text,
                    })
                    .collect());
            }
            let mut results = Vec::new();
            for (name, base_commit, landed_commit) in pairs {
                let outcome = backend
                    .diff(read_path.clone(), base_commit, landed_commit, attempt.clone())
                    .await?;
                results.push(DiffSection {
                    syntax: super::files_diff::syntax(&outcome, language, theme.as_ref()),
                    name,
                    outcome,
                    text: None,
                });
            }
            Ok::<_, ()>(results)
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |pane, cx| {
                if pane.generation != generation { return; }
                match result {
                    Ok(Ok(sections)) => {
                        if let Some((name, side, line)) = pane.pending_anchor.take() {
                            pane.focused_line = sections.iter().position(|section| {
                                section.name == name && matches!(&section.outcome, ReviewDiffOutcome::Diff(diff) if diff.sections.iter().flat_map(|item| &item.hunks).flat_map(|hunk| &hunk.lines).any(|item| match side {
                                    FileReviewSide::Old => item.old_line == Some(line),
                                    FileReviewSide::New => item.new_line == Some(line),
                                }))
                            }).map(|index| (index, side, line));
                            pane.scroll_anchor = pane.focused_line.is_some();
                        }
                        pane.failed.remove(&path);
                        pane.diffs.insert(path, sections);
                    }
                    _ => { pane.failed.insert(path); }
                }
                cx.notify();
            });
        }).detach();
    }
}

impl FeedbackPane {
    fn prepare_planning_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.planning && self.draft.is_none() && !self.planning_input_requested {
            self.planning_input_requested = true;
            cx.on_next_frame(window, |pane, window, cx| {
                pane.planning_input_requested = false;
                if pane.planning && pane.draft.is_none() {
                    pane.draft = Some(cx.new(|cx| InputState::new(window, cx).placeholder(labels::NOTE)));
                    pane.draft_target = Some(DraftTarget::Planning);
                    cx.notify();
                }
            });
        }
    }

    fn file_list(&self, search: &Entity<InputState>, cx: &mut Context<Self>) -> Sidebar {
        let mut rows = div().flex().flex_col();
        let owner = cx.weak_entity();
        let scoped = self
            .files
            .as_ref()
            .is_some_and(|files| self.paths.len() < files.files.len());
        let view = self.owner.clone();
        let switch = LibrarySwitch {
            id: "feedback-filter",
            segments: vec![labels::REMAINING, labels::ACCEPTED],
            current: usize::from(self.show_accepted),
            on_select: Rc::new(move |index, _, cx| {
                let _ = owner.update(cx, |pane, cx| pane.select_filter(index == 1, cx));
            }),
        };
        let all_files = div().children(scoped.then(|| {
            Button::new("feedback-all-files")
                .label(labels::ALL_FILES)
                .outline()
                .small()
                .on_click(move |_, _, cx| {
                    let _ = view.update(cx, |view, cx| view.show_all_files(cx));
                })
        }));
        let paths = self.matching_paths(cx);
        if paths.is_empty() && !search.read(cx).value().trim().is_empty() {
            rows = rows.child(library::list_note(labels::NO_MATCHING_FILES, cx));
        }
        let mut previous_folder = None;
        for path in &paths {
            let (folder, name) = path.rsplit_once('/').unwrap_or((".", path.as_str()));
            if previous_folder != Some(folder) {
                let leaf = folder.rfind('/').map_or(0, |index| index + 1);
                rows = rows.child(
                    path_label(folder, leaf)
                        .flex_shrink_0()
                        .px_3()
                        .pt_3()
                        .pb_1()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground),
                );
                previous_folder = Some(folder);
            }
            let selected = self.focused.as_ref() == Some(path);
            let cues = self
                .review
                .as_ref()
                .filter(|review| {
                    basis(review, self.running) == FilesBasis::Landed
                        && review.paths.iter().any(|item| item.path == *path)
                })
                .map(|review| (accepted(review, path), notes_for_file(review, path).len()));
            let suffix = name
                .find('.')
                .filter(|index| *index > 0)
                .unwrap_or(name.len());
            let label = path_label(name, suffix).flex_1();
            let tip = path.clone();
            let path = path.clone();
            let key_path = path.clone();
            rows = rows.child(
                div()
                    .id(gpui::ElementId::Name(path.clone().into()))
                    .flex_shrink_0()
                    .cursor_pointer()
                    .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    .pl_5()
                    .pr_3()
                    .py_1()
                    .text_sm()
                    .gap_2()
                    .when(selected, |row| row.bg(cx.theme().list_active))
                    .focusable()
                    .tab_stop(true)
                    .on_click(cx.listener(move |pane, _, window, cx| {
                        pane.focused = Some(path.clone());
                        pane.focused_line = None;
                        pane.load_focused(cx);
                        pane.diff_focus.focus(window, cx);
                        cx.notify();
                    }))
                    .on_key_down(cx.listener(move |pane, event: &KeyDownEvent, window, cx| {
                        if event.keystroke.key == "enter" && !event.keystroke.modifiers.modified() {
                            pane.focused = Some(key_path.clone());
                            pane.focused_line = None;
                            pane.load_focused(cx);
                            pane.diff_focus.focus(window, cx);
                            cx.stop_propagation();
                            cx.notify();
                        }
                    }))
                    .flex()
                    .items_center()
                    .child(label)
                    .children(cues.map(|(accepted, notes)| {
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap_2()
                            .children((notes > 0).then(|| labels::note_count(notes)))
                            .child(crate::components::marks::file_review_mark(accepted, cx))
                    })),
            );
        }
        library::sidebar_with(
            "feedback-files",
            FILES_HEADING,
            all_files,
            Input::new(search),
            Some(&switch),
            rows,
            cx,
        )
    }

    fn diff_column(&mut self, window: &mut Window, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let content = div()
            .id("feedback-diff")
            .track_focus(&self.diff_focus)
            .p_3()
            .gap_2()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .when(self.diff_focus.is_focused(window), |pane| {
                pane.border_1().border_color(cx.theme().primary)
            })
            .on_key_down(cx.listener(|pane, event: &KeyDownEvent, window, cx| {
                if event.keystroke.modifiers.secondary(cx) && event.keystroke.key == "enter" {
                    pane.send_note(cx);
                    cx.stop_propagation();
                } else if event.keystroke.key == "escape" && !pane.diff_focus.is_focused(window) {
                    pane.diff_focus.focus(window, cx);
                    cx.stop_propagation();
                } else if pane.diff_focus.is_focused(window) {
                    match event.keystroke.key.as_str() {
                        "down" | "j" => pane.move_line(true, cx),
                        "up" | "k" => pane.move_line(false, cx),
                        "left" => pane.move_file(false, cx),
                        "right" => pane.move_file(true, cx),
                        "a" => pane.accept_file(event.keystroke.modifiers.shift, cx),
                        "s" => pane.move_file(true, cx),
                        "c" => {
                            pane.open_composer(window, cx);
                        }
                        "enter" => {
                            if pane.focused_line.is_some() {
                                pane.open_composer(window, cx);
                            }
                        }
                        _ => return,
                    }
                    cx.stop_propagation();
                }
            }));
        let path = self.focused.clone();
        // A file shown as one diff scrolls inside that diff, so a line can be scrolled to; otherwise the column does.
        let fill = path
            .as_ref()
            .and_then(|path| self.diffs.get(path))
            .is_some_and(|sections| sections.len() == 1 && sections[0].text.is_none());
        let mut top = self.composer(
            div()
                .id("feedback-top")
                .flex_shrink_0()
                .flex()
                .flex_col()
                .gap_2(),
            cx,
        );
        let mut body = div()
            .id("feedback-diff-body")
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_2()
            .when(!fill, |body| body.overflow_y_scroll());
        if let Some(path) = path {
            top = self.header(top, &path);
            body = self.diff_body(body, &path, window, cx);
        }
        content.child(top).child(body)
    }

    fn header(&self, mut content: gpui::Stateful<gpui::Div>, path: &str) -> gpui::Stateful<gpui::Div> {
        content = content.children(self.file_tasks(path));
        if self.planning {
            content = content.child(labels::NOTHING_WRITTEN);
        } else if let Some(review) = &self.review {
            match basis(review, self.running) {
                FilesBasis::Unavailable => content = content.child(labels::NO_EVIDENCE),
                FilesBasis::Live => {
                    let mut status = div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .text_sm()
                        .child(labels::FOLLOW_LIVE);
                    if let Some(time) = review.live.as_ref().and_then(|live| live.checkpoint_at_ms) {
                        status = status.child(crate::labels::chat::session_relative_time(time));
                    }
                    content = content.child(status);
                }
                FilesBasis::Landed => {}
            }
        }
        content
    }

    /// File-level links do not depend on a diff or on attribution to a particular hunk.
    fn file_tasks(&self, path: &str) -> Option<gpui::Div> {
        let file = self
            .files
            .as_ref()?
            .files
            .iter()
            .find(|file| file.path == path)?;
        if file.tasks.is_empty() {
            return None;
        }
        let mut row = div().flex().flex_wrap().items_center().gap_2();
        for task in &file.tasks {
            let title = self
                .review
                .as_ref()
                .and_then(|review| review.task_titles.iter().find(|item| &item.task_id == task));
            let name = title
                .map_or(task.as_str(), |item| item.title.as_str())
                .to_owned();
            if let (Some(open), Some(title), Ok(id)) = (&self.open_task, title, task.parse().map(TaskId)) {
                let open = open.clone();
                let stage = title.stage_number;
                row = row.child(
                    Button::new(gpui::ElementId::Name(["feedback-task-", task].concat().into()))
                        .label(name)
                        .ghost()
                        .small()
                        .on_click(move |_, window, cx| open(stage, id, window, cx)),
                );
            } else {
                row = row.child(name);
            }
        }
        Some(row)
    }

    fn diff_body(
        &mut self,
        mut content: gpui::Stateful<gpui::Div>,
        path: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        if self.failed.contains(path) {
            content = content.child(
                div().flex().gap_2().child(labels::DIFF_UNAVAILABLE).child(
                    crate::components::Button::new("feedback-retry")
                        .label(crate::labels::tickets_ui::RETRY)
                        .ghost()
                        .small()
                        .on_click(cx.listener(|pane, _, _, cx| pane.load_focused(cx))),
                ),
            );
        }
        if let (Some(review), Some(sections)) = (&self.review, self.diffs.get(path)) {
            let notes = if basis(review, self.running) == FilesBasis::Landed {
                notes_for_file(review, path)
            } else {
                Vec::new()
            };
            let tasks: Vec<_> = sections
                .iter()
                .filter_map(|section| match &section.outcome {
                    ReviewDiffOutcome::Diff(diff) => Some(diff),
                    _ => None,
                })
                .flat_map(|diff| &diff.sections)
                .flat_map(|section| &section.hunks)
                .flat_map(|hunk| &hunk.tasks)
                .filter_map(|link| {
                    let title = review
                        .task_titles
                        .iter()
                        .find(|item| item.task_id == link.task_id)?;
                    Some(NamedTask {
                        stage_number: link.stage_number,
                        task_id: TaskId(link.task_id.parse().ok()?),
                        title: title.title.clone(),
                    })
                })
                .collect();
            for (index, section) in sections.iter().enumerate() {
                let display = section_notes(&notes, section.name.as_deref());
                if let Some(text) = &section.text {
                    content = content.child(mono_text(text.clone()));
                    for note in &display {
                        content = content.child(note_line(note.note, section.name.as_deref(), cx));
                    }
                    continue;
                }
                let focused = self
                    .focused_line
                    .and_then(|(selected, side, line)| (selected == index).then_some((0, side, line)));
                let names = [section.name.clone()];
                if self.scroll_anchor
                    && let Some(focus) = focused
                    && let Some(row) = focused_row(&section.outcome, &names, &display, focus)
                {
                    self.scroll_anchor = false;
                    cx.on_next_frame(window, move |pane, _, _| pane.diff_scroll.scroll_to_item(row));
                }
                let fill = sections.len() == 1;
                let on_line = (!self.planning && basis(review, self.running) == FilesBasis::Landed).then(|| {
                    let owner = cx.weak_entity();
                    let click: LineClick = Rc::new(move |side, number, window, cx| {
                        let _ = owner.update(cx, |pane, cx| pane.select_line((index, side, number), window, cx));
                    });
                    click
                });
                content = content.child(render_diff(
                    &section.outcome,
                    &names,
                    &tasks,
                    DiffDisplay {
                        syntax: &section.syntax,
                        notes: &display,
                        open_task: self.open_task.clone(),
                        on_line,
                        focused_line: focused,
                        scroll: (fill || focused.is_some()).then_some(&self.diff_scroll),
                        fill,
                        id: index,
                    },
                    cx,
                ));
            }
            for (note, placement) in &notes {
                if *placement == FileReviewNotePlacement::AtFileLevel {
                    let section = match &note.anchor {
                        FileReviewAnchor::Line { section, .. } => section.as_deref(),
                        FileReviewAnchor::File(_) => None,
                    };
                    content = content.child(note_line(note, section, cx));
                }
            }
        }
        content
    }

    fn composer(&self, mut content: gpui::Stateful<gpui::Div>, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let reviewable = self.focused.as_ref().is_some_and(|path| {
            self.review
                .as_ref()
                .is_some_and(|review| review.paths.iter().any(|item| &item.path == path))
        });
        let landed = !self.planning
            && reviewable
            && self
                .review
                .as_ref()
                .is_some_and(|review| basis(review, self.running) == FilesBasis::Landed);
        let live = self
            .review
            .as_ref()
            .is_some_and(|review| basis(review, self.running) == FilesBasis::Live);
        let eligibility_refusal = if live {
            if self.bridge.is_none() {
                Some(EnqueueRefusal::NotReady)
            } else {
                self.eligibility_refusal()
            }
        } else {
            None
        };
        let can_note = !self.planning
            && (live || reviewable)
            && eligibility_refusal.is_none()
            && self
                .review
                .as_ref()
                .is_some_and(|review| basis(review, self.running) != FilesBasis::Unavailable);
        let draft_enabled = can_note
            && match &self.draft_target {
                Some(DraftTarget::Live) => live,
                Some(DraftTarget::Landed { batch, .. }) => {
                    landed
                        && batch
                            .files
                            .first()
                            .is_some_and(|file| self.focused.as_deref() == Some(file.unit.path.as_str()))
                }
                _ => false,
            };
        let mut actions = div().flex().items_center().gap_2().child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .child(mono_text(self.focused.clone().unwrap_or_default())),
        );
        if landed {
            actions = actions.child(
                crate::components::Button::new("feedback-accept")
                    .label(labels::ACCEPT)
                    .outline()
                    .small()
                    .disabled(self.pending)
                    .on_click(cx.listener(|pane, _, _, cx| pane.accept_file(false, cx))),
            );
        }
        if !self.planning && (live || reviewable) {
            actions = actions.child(
                crate::components::Button::new("feedback-note")
                    .label(labels::NOTE)
                    .outline()
                    .small()
                    .disabled(!can_note)
                    .on_click(cx.listener(|pane, _, window, cx| {
                        pane.open_composer(window, cx);
                    })),
            );
        }
        content = content.child(actions);
        if self.planning {
            content = content.child(
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child(labels::SESSION_NOT_STARTED),
            );
        }
        if let Some(input) = &self.draft {
            content = content.child(
                div()
                    .id("feedback-composer")
                    .flex()
                    .gap_2()
                    .on_key_down(cx.listener(|pane, event: &KeyDownEvent, window, cx| {
                        if event.keystroke.key == "escape" && !pane.pending {
                            discard_draft(&mut pane.draft, &mut pane.draft_target);
                            pane.note_failed = false;
                            pane.stale = None;
                            pane.refusal = None;
                            pane.diff_focus.focus(window, cx);
                            cx.stop_propagation();
                            cx.notify();
                        }
                    }))
                    .children(match &self.draft_target {
                        Some(DraftTarget::Landed {
                            side_line: Some((_, line)),
                            ..
                        }) => Some(
                            div()
                                .flex_shrink_0()
                                .text_color(cx.theme().muted_foreground)
                                .child(mono_text(labels::line_target(*line))),
                        ),
                        _ => None,
                    })
                    .child(
                        Input::new(input)
                            .aria_label(labels::NOTE)
                            .disabled(!draft_enabled || self.pending),
                    )
                    .child(
                        crate::components::Button::new("feedback-send-note")
                            .label(labels::NOTE)
                            .primary()
                            .small()
                            .disabled(self.pending || !draft_enabled)
                            .on_click(cx.listener(|pane, _, _, cx| pane.send_note(cx))),
                    )
                    .child(
                        crate::components::Button::new("feedback-discard-note")
                            .label(labels::DISCARD_NOTE)
                            .ghost()
                            .small()
                            .disabled(self.pending)
                            .on_click(cx.listener(|pane, _, window, cx| {
                                discard_draft(&mut pane.draft, &mut pane.draft_target);
                                pane.note_failed = false;
                                pane.stale = None;
                                pane.refusal = None;
                                pane.diff_focus.focus(window, cx);
                                cx.notify();
                            })),
                    ),
            );
        }
        if self.note_failed {
            content = content.child(labels::NOTE_FAILED);
        }
        if self.accept_failed {
            content = content.child(labels::ACCEPT_FAILED);
        }
        if let Some(reason) = live.then(|| eligibility_refusal.or(self.refusal)).flatten() {
            let label = match reason {
                EnqueueRefusal::NotReady => labels::STEER_NOT_READY,
                EnqueueRefusal::NotAdmitted => labels::STEER_NOT_ADMITTED,
                EnqueueRefusal::TicketInactive => labels::STEER_INACTIVE,
                EnqueueRefusal::HarnessDriven => labels::STEER_HARNESS_DRIVEN,
            };
            content = content.child(label);
        }
        if let Some(basis) = &self.stale {
            content = content.child(basis.notice(false)).child(basis.detail());
        }
        content
    }
}

/// Truncate the prefix first so the nearest folder or a suffix like `.test.tsx` stays visible.
fn path_label(text: &str, split: usize) -> gpui::Div {
    let (prefix, suffix) = text.split_at(split);
    div()
        .flex()
        .min_w_0()
        .child(div().min_w_0().truncate().child(prefix.to_owned()))
        .child(
            div()
                .flex_shrink_0()
                .max_w_full()
                .truncate()
                .child(suffix.to_owned()),
        )
}

impl Render for FeedbackPane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.prepare_planning_input(window, cx);
        let (search, _) = self.search.get_or_insert_with(|| {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder(labels::SEARCH_FILES));
            let subscription = cx.subscribe(&input, |_, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            });
            (input, subscription)
        });
        let search = search.clone();
        let list = self.file_list(&search, cx);
        let content = self.diff_column(window, cx);
        library::frame(list, Detail::self_contained(content), cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hades::ticket::{FileReviewBatchFile, FileReviewEvidence, FileReviewUnit};

    #[test]
    fn leaving_planning_discards_only_the_planning_draft() {
        let mut draft = Some("planning text");
        let mut target = Some(DraftTarget::Planning);
        discard_planning_draft(true, &mut draft, &mut target);
        assert_eq!(draft, Some("planning text"));
        discard_planning_draft(false, &mut draft, &mut target);
        assert!(draft.is_none() && target.is_none());
        draft = Some("live steer");
        target = Some(DraftTarget::Live);
        discard_planning_draft(false, &mut draft, &mut target);
        assert_eq!(draft, Some("live steer"));
        assert!(matches!(target, Some(DraftTarget::Live)));
    }

    #[test]
    fn stale_draft_can_be_discarded_and_rebound() {
        let batch = |head: &str| FileReviewBatch {
            seen_head: head.into(),
            files: vec![],
            note: None,
        };
        let mut draft = Some("keep this text");
        let mut target = Some(DraftTarget::Landed {
            batch: batch("old"),
            side_line: None,
        });
        assert_eq!(
            target
                .as_ref()
                .unwrap()
                .note_batch(draft.unwrap().into())
                .unwrap()
                .seen_head,
            "old"
        );
        discard_draft(&mut draft, &mut target);
        assert!(draft.is_none() && target.is_none());
        target = Some(DraftTarget::Landed {
            batch: batch("current"),
            side_line: None,
        });
        assert_eq!(target.unwrap().note_batch("new".into()).unwrap().seen_head, "current");
    }

    #[test]
    fn section_notes_are_only_given_to_their_own_section() {
        let unit = FileReviewUnit {
            path: "a.rs".into(),
            source_path: None,
        };
        let inline = FileReviewNote {
            anchor: FileReviewAnchor::Line {
                unit: unit.clone(),
                section: Some("first".into()),
                side: FileReviewSide::New,
                line: 1,
                base_commit: "base".into(),
                landed_commit: "head".into(),
            },
            body: "inline".into(),
            author: "user".into(),
            at_ms: 0,
        };
        let file = FileReviewNote {
            anchor: FileReviewAnchor::File(unit),
            body: "file".into(),
            author: "user".into(),
            at_ms: 0,
        };
        let notes = vec![
            (&inline, FileReviewNotePlacement::OnLine),
            (&file, FileReviewNotePlacement::AtFileLevel),
        ];
        let first = section_notes(&notes, Some("first"));
        let second = section_notes(&notes, Some("second"));
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].note.body, "inline");
        assert!(second.is_empty());
        assert_eq!(
            notes
                .iter()
                .filter(|(_, placement)| *placement == FileReviewNotePlacement::AtFileLevel)
                .count(),
            1
        );
    }

    #[test]
    fn draft_keeps_original_file_line_and_evidence() {
        let target = DraftTarget::Landed {
            batch: FileReviewBatch {
                seen_head: "head-a".into(),
                files: vec![FileReviewBatchFile {
                    unit: FileReviewUnit {
                        path: "a.rs".into(),
                        source_path: None,
                    },
                    section: Some("section-a".into()),
                    evidence: FileReviewEvidence {
                        base_commit: "base-a".into(),
                        landed_commit: "landed-a".into(),
                    },
                }],
                note: None,
            },
            side_line: Some((FileReviewSide::Old, 7)),
        };
        let batch = target.note_batch("draft".into()).unwrap();
        assert_eq!(batch.seen_head, "head-a");
        assert_eq!(batch.files[0].unit.path, "a.rs");
        assert_eq!(batch.files[0].section.as_deref(), Some("section-a"));
        assert_eq!(batch.files[0].evidence.base_commit, "base-a");
        assert_eq!(batch.files[0].evidence.landed_commit, "landed-a");
        assert_eq!(batch.note.unwrap().side_line, Some((FileReviewSide::Old, 7)));
        assert!(DraftTarget::Live.note_batch("draft".into()).is_none());
    }
}
