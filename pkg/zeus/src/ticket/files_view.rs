//! Ticket-wide file tree presentation and keyboard navigation.

use std::collections::BTreeSet;
use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    Anchor, AnyElement, App, AppContext as _, Context, Div, ElementId, Entity, FocusHandle, InteractiveElement as _,
    IntoElement, KeyDownEvent, ParentElement as _, Render, ScrollStrategy, StatefulInteractiveElement as _,
    Styled as _, Subscription, UniformListScrollHandle, Window, div, px,
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _,
    button::ButtonVariants as _,
    input::{Input, InputState},
    popover::Popover,
    tooltip::Tooltip,
};
use hades::project::{
    ReceivedReviewRegistration, ReceivedReviewRegistrationOutcome, ReceivedReviewRegistrationState, ReviewBasisState,
};
use hades::ticket::{EntryStatus, FileReviewVerdict, TicketId};
use hermes::DiscussBridge;

use super::files_diff::OpenTask;
use super::files_model::{
    FilesTree, MapFrame, MapKey, RowRef, TintState, VisibleRow, build_tree, layout_map, visible_nodes,
};
use super::files_review::{
    FilesBackend, FilesBasis, FilesReviewSnapshot, FilesStaleEvidence, FilesWriteOutcome, ReceivedFilesBackend,
    TicketFilesBackend, basis, controls,
};
use super::files_tree_map::{
    ReviewActions, ReviewCues, Selection, TreeKeyState, TreeReview, handle_map_key, handle_tree_key, map_frame_index,
    render_map, render_tree,
};
use crate::application::shell::services::DomainServices;
use crate::components::marks::MarkState;
use crate::components::project_store::ProjectStore;
use crate::labels::files_review as review_labels;
use crate::labels::tickets_ui as labels;
use crate::settings::store::{FilesViewMode, TicketFilesState, read_ticket_files_state, save_ticket_files_state};

// Phosphor Icons, copyright (c) 2023 Phosphor Icons, MIT License.
pub(super) const FOLDER: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256" fill="currentColor"><path d="M216,72H131.31L104,44.69A15.86,15.86,0,0,0,92.69,40H40A16,16,0,0,0,24,56V200.62A15.4,15.4,0,0,0,39.38,216H216.89A15.13,15.13,0,0,0,232,200.89V88A16,16,0,0,0,216,72ZM40,56H92.69l16,16H40ZM216,200H40V88H216Z"/></svg>"#;

enum Load {
    Loading,
    Failed,
    Ready(FilesReviewSnapshot, FilesTree),
}

fn effective_paths(selected: &BTreeSet<String>, focused: Option<&str>) -> BTreeSet<String> {
    if selected.is_empty() {
        focused.into_iter().map(str::to_owned).collect()
    } else {
        selected.clone()
    }
}

fn latest_registration(
    registrations: &[ReceivedReviewRegistration],
    review_id: uuid::Uuid,
) -> Option<&ReceivedReviewRegistration> {
    // The received-review query returns registrations in ascending insertion order.
    registrations
        .iter()
        .rev()
        .find(|registration| registration.review_id == review_id)
}

/// Retained ticket-wide file evidence and presentation state.
pub(crate) struct FilesView {
    feedback: Entity<super::files_feedback::FeedbackPane>,
    pub(super) open_task: Option<OpenTask>,
    backend: FilesBackend,
    pub(super) selected_paths: BTreeSet<String>,
    pub(super) feedback_anchor: Option<hades::ticket::FileReviewAnchor>,
    overview_open: BTreeSet<String>,
    selection_anchor: Option<String>,
    accept_input: Option<Entity<InputState>>,
    accept_pending: bool,
    accept_error: Option<&'static str>,
    stale_basis: Option<FilesStaleEvidence>,
    submit_open: bool,
    submit_input: Option<Entity<InputState>>,
    submit_verdict: FileReviewVerdict,
    submit_pending: bool,
    submit_error: Option<String>,
    submit_stale: Option<FilesStaleEvidence>,
    registration_pending: bool,
    registration_failed: bool,
    domains: DomainServices,
    load: Load,
    state: TicketFilesState,
    follow_live: bool,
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
    mode_focus: [FocusHandle; 4],
    saves: tokio::sync::mpsc::UnboundedSender<TicketFilesState>,
    _ticket_watch: Option<Subscription>,
    _files_watch: Option<Subscription>,
}

impl FilesView {
    pub(crate) fn new(
        ticket_id: TicketId,
        domains: DomainServices,
        bridge: Option<DiscussBridge>,
        cx: &mut Context<Self>,
    ) -> Self {
        let backend = FilesBackend::Ticket(TicketFilesBackend {
            ticket_id,
            domains: domains.clone(),
        });
        Self::with_backend(backend, domains, bridge, cx)
    }

    pub(crate) fn received(
        project_id: String,
        domain: aves::coordination::DomainId,
        change_id: uuid::Uuid,
        domains: DomainServices,
        cx: &mut Context<Self>,
    ) -> Self {
        let backend = FilesBackend::Received(ReceivedFilesBackend {
            project_id,
            domain,
            change_id,
            seen: hades::project::ReceivedReviewSeen {
                committed_height: 0,
                artifact_digest: String::new(),
            },
            domains: domains.clone(),
        });
        Self::with_backend(backend, domains, None, cx)
    }

    fn with_backend(
        backend: FilesBackend,
        domains: DomainServices,
        bridge: Option<DiscussBridge>,
        cx: &mut Context<Self>,
    ) -> Self {
        let owner = cx.weak_entity();
        let feedback =
            cx.new(|cx| super::files_feedback::FeedbackPane::new(backend.clone(), domains.clone(), bridge, owner, cx));
        let ticket_watch = backend
            .ticket_id()
            .and_then(|ticket_id| ProjectStore::watch_ticket(ticket_id, cx, |view: &mut Self, cx| view.changed(cx)));
        let files_watch = backend.ticket_id().and_then(|ticket_id| {
            ProjectStore::watch_ticket_files(ticket_id, cx, |view: &mut Self, cx| view.changed(cx))
        });
        let requests = domains.requests.clone();
        let id = backend.ticket_id().map(|ticket_id| ticket_id.0.clone());
        let (saves, mut pending) = tokio::sync::mpsc::unbounded_channel();
        let save_requests = requests.clone();
        let save_id = id.clone();
        domains.runtime.spawn(async move {
            while let Some(state) = pending.recv().await {
                if let Some(id) = &save_id
                    && let Err(error) = save_ticket_files_state(&save_requests, id, state).await
                {
                    tracing::warn!(%error, "ticket files state save failed");
                }
            }
        });
        let task = domains.runtime.spawn(async move {
            match id {
                Some(id) => read_ticket_files_state(&requests, &id).await.ok(),
                None => None,
            }
        });
        cx.spawn(async move |weak, cx| {
            if let Ok(Some(state)) = task.await {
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
            feedback,
            open_task: None,
            backend,
            selected_paths: BTreeSet::new(),
            feedback_anchor: None,
            overview_open: BTreeSet::new(),
            selection_anchor: None,
            accept_input: None,
            accept_pending: false,
            accept_error: None,
            stale_basis: None,
            submit_open: false,
            submit_input: None,
            submit_verdict: FileReviewVerdict::Comment,
            submit_pending: false,
            submit_error: None,
            submit_stale: None,
            registration_pending: false,
            registration_failed: false,
            domains,
            load: Load::Loading,
            state: TicketFilesState::default(),
            follow_live: false,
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
            mode_focus: std::array::from_fn(|_| cx.focus_handle().tab_stop(true)),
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

    pub(super) fn changed(&mut self, cx: &mut Context<Self>) {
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
        let backend = self.backend.clone();
        let task = self
            .domains
            .runtime
            .spawn(async move { backend.read().await });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                if view.read_generation != generation {
                    return;
                }
                view.reading = false;
                view.load = match result {
                    Ok(Ok(snapshot)) => {
                        let tree = build_tree(&snapshot.files);
                        Load::Ready(snapshot, tree)
                    }
                    _ => Load::Failed,
                };
                if let Load::Ready(snapshot, _) = &view.load {
                    view.feedback.update(cx, |pane, cx| {
                        pane.set_open_task(view.open_task.clone());
                        pane.update_scope(
                            snapshot.files.clone(),
                            snapshot.review.clone(),
                            &view.selected_paths,
                            view.live_projection(&snapshot.review),
                            cx,
                        );
                    });
                }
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
        if self.state.mode == FilesViewMode::Feedback
            && mode != FilesViewMode::Feedback
            && let Some(path) = self.feedback.read(cx).focused_path()
        {
            self.tree_focus = Some(RowRef::File(path.to_owned()));
            self.map_focus = Some(MapKey::Cell(path.to_owned()));
        }
        if mode == FilesViewMode::Feedback
            && let Load::Ready(snapshot, _) = &self.load
        {
            self.feedback.update(cx, |pane, cx| {
                pane.set_open_task(self.open_task.clone());
                pane.update_scope(
                    snapshot.files.clone(),
                    snapshot.review.clone(),
                    &self.selected_paths,
                    self.live_projection(&snapshot.review),
                    cx,
                );
            });
            if let Some(anchor) = self.feedback_anchor.take() {
                self.feedback
                    .update(cx, |pane, cx| pane.open_anchor(anchor, cx));
            }
        }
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
            FilesViewMode::Overview | FilesViewMode::Feedback => {}
        }
    }

    fn acceptance_paths(&self) -> BTreeSet<String> {
        let path = match self.state.mode {
            FilesViewMode::Tree => match &self.tree_focus {
                Some(RowRef::File(path)) => Some(path),
                _ => None,
            },
            FilesViewMode::Map => match &self.map_focus {
                Some(MapKey::Cell(path)) => Some(path),
                _ => None,
            },
            _ => None,
        };
        effective_paths(&self.selected_paths, path.map(String::as_str))
    }

    fn running(&self) -> bool {
        if self.backend.ticket_id().is_none() {
            return false;
        }
        self.backend
            .ticket_id()
            .and_then(|ticket_id| self.domains.store.ticket(ticket_id))
            .and_then(|ticket| ticket.detail)
            .is_none_or(|detail| {
                detail
                    .view
                    .ticket
                    .entries
                    .iter()
                    .any(|entry| matches!(entry.status, EntryStatus::Running))
            })
    }

    fn live_projection(&self, review: &hades::ticket::TicketFileReviewAggregate) -> bool {
        self.running() && (self.follow_live || !matches!(&review.basis_state, ReviewBasisState::Landed(_)))
    }

    fn set_follow_live(&mut self, follow: bool, cx: &mut Context<Self>) {
        self.follow_live = follow;
        self.submit_open = false;
        if let Load::Ready(snapshot, _) = &self.load {
            let live = self.live_projection(&snapshot.review);
            self.feedback.update(cx, |pane, cx| {
                pane.update_scope(
                    snapshot.files.clone(),
                    snapshot.review.clone(),
                    &self.selected_paths,
                    live,
                    cx,
                );
            });
        }
        cx.notify();
    }

    /// The page bar owns the trigger; the retained Files view owns the draft and write.
    pub(super) fn submission_action(owner: &Entity<Self>, cx: &App) -> Option<AnyElement> {
        let view = owner.read(cx);
        let Load::Ready(snapshot, _) = &view.load else {
            return None;
        };
        if !controls(basis(&snapshot.review, view.live_projection(&snapshot.review))).verdict {
            return None;
        }
        let review = snapshot.review.clone();
        let open = view.submit_open;
        let input = view.submit_input.clone();
        let verdict = view.submit_verdict;
        let pending = view.submit_pending || view.reading;
        let error = view.submit_error.clone();
        let stale = view.submit_stale.clone();
        let changed = owner.clone();
        let content_owner = owner.clone();
        Some(
            Popover::new("files-submit-popover")
                .anchor(Anchor::TopRight)
                .open(open)
                .on_open_change(move |open, window, cx| {
                    changed.update(cx, |view, cx| {
                        view.submit_open = *open;
                        if *open && view.submit_input.is_none() {
                            view.submit_input =
                                Some(cx.new(|cx| InputState::new(window, cx).placeholder(review_labels::SUMMARY)));
                        }
                        cx.notify();
                    })
                })
                .trigger(
                    crate::components::Button::new("files-submit-open")
                        .label(review_labels::feedback_action(review.notes_projection.len()))
                        .primary()
                        .small(),
                )
                .content(move |_, _, cx| {
                    let (progress, known) = super::files_review::whole_progress(&review);
                    let mut body = div()
                        .w(px(400.0))
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(review_labels::SUBMIT_TITLE)
                        .child(review_labels::submission_evidence(
                            progress.remaining,
                            review.complete && known,
                        ));
                    let submitted_notes: usize = review.submitted.iter().map(|item| item.notes.len()).sum();
                    body = body.child(review_labels::NOTES);
                    for note in review.notes_projection.iter().skip(submitted_notes) {
                        body = body.child(
                            div()
                                .child(super::files_review::note_path(note).to_owned())
                                .child(note.body.clone()),
                        );
                    }
                    if let Some(input) = &input {
                        body = body.child(review_labels::SUMMARY).child(
                            Input::new(input)
                                .aria_label(review_labels::SUMMARY)
                                .disabled(pending),
                        );
                    }
                    let choice_owner = content_owner.clone();
                    body = body
                        .child(review_labels::VERDICT)
                        .child(crate::components::library::segmented(
                            "files-submit-verdict",
                            [
                                review_labels::APPROVE.into(),
                                review_labels::REQUEST_CHANGES.into(),
                                review_labels::COMMENT.into(),
                            ],
                            Some(match verdict {
                                FileReviewVerdict::Approve => 0,
                                FileReviewVerdict::RequestChanges => 1,
                                FileReviewVerdict::Comment => 2,
                            }),
                            pending,
                            move |index, _, cx| {
                                choice_owner.update(cx, |view, cx| {
                                    view.submit_verdict = [
                                        FileReviewVerdict::Approve,
                                        FileReviewVerdict::RequestChanges,
                                        FileReviewVerdict::Comment,
                                    ][*index];
                                    cx.notify();
                                })
                            },
                        ));
                    if let Some(error) = &error {
                        body = body.child(
                            div()
                                .text_color(cx.theme().danger)
                                .child(review_labels::SUBMIT_FAILED)
                                .child(error.clone()),
                        );
                    }
                    if let Some(stale) = &stale {
                        body = body.child(stale.notice(true)).child(stale.detail());
                    }
                    let submit_owner = content_owner.clone();
                    body.child(
                        crate::components::Button::new("files-submit-confirm")
                            .label(review_labels::SUBMIT)
                            .primary()
                            .small()
                            .disabled(pending)
                            .on_click(move |_, _, cx| submit_owner.update(cx, |view, cx| view.submit_review(cx))),
                    )
                    .into_any_element()
                })
                .into_any_element(),
        )
    }

    fn submit_review(&mut self, cx: &mut Context<Self>) {
        if self.submit_pending || self.reading {
            return;
        }
        let Load::Ready(snapshot, _) = &self.load else { return };
        if !controls(basis(&snapshot.review, self.live_projection(&snapshot.review))).verdict {
            return;
        }
        let Some(head) = snapshot.review.head_commit.clone() else {
            return;
        };
        let summary = self
            .submit_input
            .as_ref()
            .map(|input| input.read(cx).value().to_string())
            .unwrap_or_default();
        let verdict = self.submit_verdict;
        let backend = self.backend.clone();
        self.submit_pending = true;
        self.submit_error = None;
        let task = self
            .domains
            .runtime
            .spawn(async move { backend.submit(head, summary, verdict).await });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                view.submit_pending = false;
                match result {
                    Ok(Ok(FilesWriteOutcome::Applied)) => {
                        view.submit_open = false;
                        view.submit_input = None;
                        view.submit_stale = None;
                        view.submit_verdict = FileReviewVerdict::Comment;
                        view.changed(cx);
                    }
                    Ok(Ok(FilesWriteOutcome::Stale(basis))) => {
                        view.submit_stale = Some(basis);
                        view.changed(cx);
                    }
                    Ok(Err(error)) => view.submit_error = Some(error.to_string()),
                    Err(_) => view.submit_error = Some(review_labels::SUBMIT_FAILED.to_owned()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn retry_registration(&mut self, registration_id: uuid::Uuid, cx: &mut Context<Self>) {
        if self.registration_pending {
            return;
        }
        self.registration_pending = true;
        self.registration_failed = false;
        let FilesBackend::Received(backend) = self.backend.clone() else {
            self.registration_pending = false;
            return;
        };
        let task = self
            .domains
            .runtime
            .spawn(async move { backend.retry_registration(registration_id).await });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                view.registration_pending = false;
                view.registration_failed = !matches!(result, Ok(Ok(_)));
                view.changed(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn registration_line(&self, registration: &ReceivedReviewRegistration, cx: &mut Context<Self>) -> Div {
        let mut line = div().flex().items_center().gap_2();
        if registration.state == ReceivedReviewRegistrationState::Committed {
            return line.child(review_labels::RECEIVED_ADDED);
        }
        let (status, reason, retry) = match &registration.outcome {
            None => (review_labels::RECEIVED_ADDING, None, false),
            Some(ReceivedReviewRegistrationOutcome::Pending { reason, .. }) => (
                review_labels::RECEIVED_REGISTRATION_PENDING,
                Some(reason.clone()),
                false,
            ),
            Some(ReceivedReviewRegistrationOutcome::Rejected { reason, .. }) => {
                (review_labels::RECEIVED_REJECTED, Some(reason.clone()), true)
            }
            Some(ReceivedReviewRegistrationOutcome::SigningRefused { reason, .. }) => {
                (review_labels::RECEIVED_SIGNING_REFUSED, Some(reason.clone()), true)
            }
        };
        line = line.child(if registration.outcome.is_some() {
            review_labels::RECEIVED_NOT_ADDED
        } else {
            review_labels::RECEIVED_ADDING
        });
        line = line.child(match registration.state {
            ReceivedReviewRegistrationState::None => review_labels::RECEIVED_STEP_NONE,
            ReceivedReviewRegistrationState::PendingSigning => review_labels::RECEIVED_STEP_SIGNING,
            ReceivedReviewRegistrationState::PendingSubmission => review_labels::RECEIVED_STEP_SUBMISSION,
            ReceivedReviewRegistrationState::PendingCommit => review_labels::RECEIVED_STEP_COMMIT,
            ReceivedReviewRegistrationState::Committed => review_labels::RECEIVED_ADDED,
        });
        if registration.outcome.is_some() {
            line = line.child(status);
        }
        line = line.children(reason);
        if retry {
            let id = registration.registration_id;
            line = line.child(
                crate::components::Button::new(ElementId::Name(["received-retry-", &id.to_string()].concat().into()))
                    .ghost()
                    .small()
                    .disabled(self.registration_pending)
                    .label(labels::RETRY)
                    .on_click(cx.listener(move |view, _, _, cx| view.retry_registration(id, cx))),
            );
        }
        line
    }

    fn open_accept(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.accept_pending {
            return;
        }
        self.accept_input = Some(cx.new(|cx| InputState::new(window, cx).placeholder(review_labels::ACCEPT_NOTE)));
        self.accept_error = None;
        cx.notify();
    }

    fn accept_selected(&mut self, cx: &mut Context<Self>) {
        if self.accept_pending {
            return;
        }
        let Load::Ready(snapshot, _) = &self.load else { return };
        if !controls(basis(&snapshot.review, self.live_projection(&snapshot.review))).acceptance {
            return;
        }
        let note = self
            .accept_input
            .as_ref()
            .map(|input| input.read(cx).value().to_string())
            .unwrap_or_default();
        let Some(batch) = self
            .backend
            .acceptance_batch(&snapshot.review, &self.acceptance_paths(), &note)
        else {
            self.accept_error = Some(review_labels::ACCEPT_UNAVAILABLE);
            cx.notify();
            return;
        };
        self.accept_pending = true;
        self.accept_error = None;
        let backend = self.backend.clone();
        let task = self
            .domains
            .runtime
            .spawn(async move { backend.accept(batch).await });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                view.accept_pending = false;
                match result {
                    Ok(Ok(FilesWriteOutcome::Applied)) => {
                        view.selected_paths.clear();
                        view.selection_anchor = None;
                        view.accept_input = None;
                        view.stale_basis = None;
                        view.changed(cx);
                    }
                    Ok(Ok(FilesWriteOutcome::Stale(basis))) => {
                        view.stale_basis = Some(basis);
                        view.changed(cx);
                    }
                    _ => view.accept_error = Some(review_labels::ACCEPT_FAILED),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

impl FilesView {
    fn render_submissions(&self, snapshot: &FilesReviewSnapshot, mut body: Div, cx: &mut Context<Self>) -> Div {
        if snapshot.registrations.is_some() && snapshot.review.submitted.is_empty() {
            body = body.child(review_labels::RECEIVED_NOT_SUBMITTED);
        }
        if !snapshot.review.submitted.is_empty() {
            let mut strip = div()
                .flex()
                .flex_col()
                .gap_1()
                .child(review_labels::SUBMITTED_REVIEWS);
            let mut submitted: Vec<_> = snapshot.review.submitted.iter().collect();
            submitted.sort_by_key(|item| std::cmp::Reverse(item.at_ms));
            for item in submitted {
                strip = strip.child(review_labels::submitted_review(
                    review_labels::note_author(&item.reviewer),
                    &crate::labels::reviews::decided_at(item.at_ms),
                    &item.summary,
                    review_labels::verdict(item.verdict),
                ));
                if let Some(registrations) = &snapshot.registrations {
                    if let Some(registration) = latest_registration(registrations, item.id) {
                        strip = strip.child(self.registration_line(registration, cx));
                    } else {
                        strip = strip.child(review_labels::RECEIVED_NOT_ADDED);
                    }
                }
                strip = strip.child(review_labels::submission_evidence(
                    item.coverage.remaining as usize,
                    item.coverage.incomplete.is_empty(),
                ));
                for reason in &item.coverage.incomplete {
                    strip = strip.child(review_labels::incomplete_reason(reason));
                }
                for note in &item.notes {
                    strip = strip.child(
                        div()
                            .child(super::files_review::note_path(note).to_owned())
                            .child(note.body.clone()),
                    );
                }
            }
            if self.registration_failed {
                strip = strip.child(review_labels::RECEIVED_WRITE_FAILED);
            }
            body = body.child(strip);
        }
        body
    }

    fn render_header(&self, window: &mut Window, cx: &mut Context<Self>) -> (Div, Div) {
        use crate::components::{layout, library};
        let weak = cx.weak_entity();
        let group = library::segmented(
            "files-mode",
            [
                review_labels::OVERVIEW.into(),
                review_labels::TREE.into(),
                review_labels::MAP.into(),
                review_labels::FEEDBACK.into(),
            ],
            Some(match self.state.mode {
                FilesViewMode::Overview => 0,
                FilesViewMode::Tree => 1,
                FilesViewMode::Map => 2,
                FilesViewMode::Feedback => 3,
            }),
            false,
            move |index, _, cx| {
                let _ = weak.update(cx, |view, cx| {
                    if let Some(mode) = [
                        FilesViewMode::Overview,
                        FilesViewMode::Tree,
                        FilesViewMode::Map,
                        FilesViewMode::Feedback,
                    ]
                    .get(*index)
                    {
                        view.select_mode(*mode, cx);
                    }
                });
            },
        );
        let mut focus_stops = div().flex();
        for (index, (label, mode)) in [
            (review_labels::VIEW_OVERVIEW, FilesViewMode::Overview),
            (review_labels::VIEW_TREE, FilesViewMode::Tree),
            (review_labels::VIEW_MAP, FilesViewMode::Map),
            (review_labels::VIEW_FEEDBACK, FilesViewMode::Feedback),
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
        if self.running()
            && matches!(&self.load, Load::Ready(snapshot, _) if matches!(&snapshot.review.basis_state, ReviewBasisState::Landed(_)))
        {
            legend = legend.child(
                gpui_kit::component::switch::Switch::new("files-follow-live")
                    .checked(self.follow_live)
                    .label(review_labels::FOLLOW_LIVE)
                    .accessibility_label(review_labels::FOLLOW_LIVE)
                    .on_change(cx.listener(|view, value: &bool, _, cx| view.set_follow_live(*value, cx))),
            );
        }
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
        (header, legend)
    }

    fn render_body(&self, cx: &mut Context<Self>) -> AnyElement {
        use crate::components::layout;
        match &self.load {
            Load::Loading => layout::loading_line(labels::FILES_LOADING, cx).into_any_element(),
            Load::Failed => crate::components::rail::rail_failure(
                "files-retry",
                labels::FILES_LOAD_FAILED,
                cx.listener(|view, _, _, cx| view.changed(cx)),
                cx,
            )
            .into_any_element(),
            Load::Ready(snapshot, tree) => {
                let files = &snapshot.files;
                let mut body = div().flex().flex_col().gap_2();
                body = self.render_submissions(snapshot, body, cx);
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
                    let cues = (basis(&snapshot.review, self.live_projection(&snapshot.review)) == FilesBasis::Landed)
                        .then(|| ReviewCues {
                            review: snapshot.review.clone(),
                            files: snapshot.files.clone(),
                        });
                    let paths = self.acceptance_paths();
                    let actions = (controls(basis(&snapshot.review, self.live_projection(&snapshot.review)))
                        .acceptance
                        && !paths.is_empty()
                        && paths.iter().all(|path| {
                            snapshot
                                .review
                                .paths
                                .iter()
                                .any(|delta| &delta.path == path)
                        }))
                    .then(|| {
                        let owner = cx.weak_entity();
                        let accept = Rc::new(move |window: &mut Window, cx: &mut App| {
                            let _ = owner.update(cx, |view, cx| view.open_accept(window, cx));
                        });
                        let owner = cx.weak_entity();
                        let feedback = Rc::new(move |_: &mut Window, cx: &mut App| {
                            let _ = owner.update(cx, |view, cx| {
                                let paths = view.acceptance_paths();
                                view.selected_paths = paths;
                                view.select_mode(FilesViewMode::Feedback, cx);
                            });
                        });
                        ReviewActions {
                            count: paths.len(),
                            disabled: self.accept_pending || self.reading,
                            accept,
                            feedback,
                        }
                    });
                    let content = match self.state.mode {
                        FilesViewMode::Tree => render_tree(
                            self.rows.clone(),
                            &self.state.collapsed,
                            self.tree_focus.as_ref(),
                            &self.tree_scroll,
                            &TreeReview {
                                cues: cues.as_ref(),
                                selected_paths: &self.selected_paths,
                                actions: actions.as_ref(),
                            },
                            on_toggle,
                            cx,
                        )
                        .into_any_element(),
                        FilesViewMode::Map => render_map(
                            &self.frames[..self.frames.len().min(self.map_shown)],
                            self.map_focus.as_ref(),
                            cues,
                            &self.selected_paths,
                            actions,
                            on_toggle,
                            cx,
                        )
                        .into_any_element(),
                        FilesViewMode::Overview => {
                            let owner = cx.weak_entity();
                            let toggle = Rc::new(move |key: String, cx: &mut App| {
                                let _ = owner.update(cx, |view, cx| {
                                    if !view.overview_open.remove(&key) {
                                        view.overview_open.insert(key);
                                    }
                                    cx.notify();
                                });
                            });
                            let owner = cx.weak_entity();
                            let open = Rc::new(
                                move |paths: BTreeSet<String>,
                                      anchor: Option<hades::ticket::FileReviewAnchor>,
                                      cx: &mut App| {
                                    let _ = owner.update(cx, |view, cx| {
                                        view.selected_paths = paths;
                                        view.feedback_anchor = anchor;
                                        view.select_mode(FilesViewMode::Feedback, cx);
                                    });
                                },
                            );
                            let owner = cx.weak_entity();
                            let accept = Rc::new(move |paths: BTreeSet<String>, window: &mut Window, cx: &mut App| {
                                let _ = owner.update(cx, |view, cx| {
                                    view.selected_paths = paths;
                                    view.open_accept(window, cx);
                                });
                            });
                            let owner = cx.weak_entity();
                            let select = Rc::new(move |paths: BTreeSet<String>, cx: &mut App| {
                                let _ = owner.update(cx, |view, cx| {
                                    let ordered: Vec<_> = paths.into_iter().collect();
                                    super::files_review::select(
                                        &mut view.selected_paths,
                                        &ordered,
                                        None,
                                        "",
                                        super::files_review::FilesSelectionAction::ToggleAll,
                                    );
                                    cx.notify();
                                });
                            });
                            let overview_actions = super::files_overview::Actions {
                                toggle,
                                open,
                                accept,
                                select,
                            };
                            super::files_overview::render_overview(
                                &super::files_overview::OverviewInput {
                                    tree,
                                    review: &snapshot.review,
                                    running: self.live_projection(&snapshot.review),
                                    expanded: &self.overview_open,
                                    selected: &self.selected_paths,
                                    disabled: self.accept_pending || self.reading,
                                    actions: &overview_actions,
                                },
                                cx,
                            )
                            .into_any_element()
                        }
                        FilesViewMode::Feedback => self.feedback.clone().into_any_element(),
                    };
                    body = body.child(content);
                    if controls(basis(&snapshot.review, self.live_projection(&snapshot.review))).acceptance
                        && matches!(
                            self.state.mode,
                            FilesViewMode::Overview | FilesViewMode::Tree | FilesViewMode::Map
                        )
                    {
                        if let Some(input) = &self.accept_input {
                            body = body.child(
                                div()
                                    .w_full()
                                    .flex()
                                    .items_center()
                                    .justify_end()
                                    .gap_2()
                                    .child(
                                        div()
                                            .w(px(280.0))
                                            .child(Input::new(input).aria_label(review_labels::ACCEPT_NOTE)),
                                    )
                                    .child(
                                        crate::components::Button::new("files-confirm-accept")
                                            .label(review_labels::ACCEPT)
                                            .primary()
                                            .small()
                                            .disabled(self.accept_pending || self.reading)
                                            .on_click(cx.listener(|view, _, _, cx| view.accept_selected(cx))),
                                    ),
                            );
                        }
                        if self.accept_pending {
                            body = body.child(review_labels::ACCEPT_SAVING);
                        }
                        if let Some(error) = self.accept_error {
                            body = body.child(div().text_color(cx.theme().danger).child(error));
                        }
                    }
                    if let Some(stale) = &self.stale_basis {
                        body = body.child(
                            div()
                                .flex()
                                .flex_col()
                                .text_color(cx.theme().muted_foreground)
                                .child(stale.notice(false))
                                .child(stale.detail()),
                        );
                    }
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
        }
    }
}

impl Render for FilesView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (header, legend) = self.render_header(window, cx);
        let body = self.render_body(cx);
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
                    .on_key_down(cx.listener(|view, event: &KeyDownEvent, window, cx| {
                        if !view.focus.is_focused(window) {
                            return;
                        }
                        let Load::Ready(snapshot, tree) = &view.load else {
                            return;
                        };
                        let landed =
                            basis(&snapshot.review, view.live_projection(&snapshot.review)) == FilesBasis::Landed;
                        let changed_paths: BTreeSet<_> = snapshot
                            .review
                            .paths
                            .iter()
                            .map(|path| path.path.as_str())
                            .collect();
                        let ordered: Vec<_> = visible_nodes(tree, &BTreeSet::new())
                            .iter()
                            .filter_map(|row| match row {
                                VisibleRow::File(file, _) if changed_paths.contains(file.path.as_str()) => {
                                    Some(file.path.clone())
                                }
                                _ => None,
                            })
                            .collect();
                        let mut selection = Selection {
                            paths: &mut view.selected_paths,
                            anchor: &mut view.selection_anchor,
                            ordered: &ordered,
                            files: &snapshot.files,
                        };
                        let shift = event.keystroke.modifiers.shift;
                        let secondary = event.keystroke.modifiers.secondary(cx);
                        let old = view.state.collapsed.clone();
                        let changed = match view.state.mode {
                            FilesViewMode::Tree => handle_tree_key(
                                tree,
                                &view.rows,
                                &mut view.state.collapsed,
                                TreeKeyState {
                                    focused: &mut view.tree_focus,
                                    selection: landed.then_some(&mut selection),
                                },
                                &event.keystroke.key,
                                shift,
                                secondary,
                            ),
                            FilesViewMode::Map => handle_map_key(
                                &view.frames,
                                &mut view.state.collapsed,
                                &mut view.map_focus,
                                &event.keystroke.key,
                                shift,
                                secondary,
                                landed.then_some(&mut selection),
                            ),
                            FilesViewMode::Overview | FilesViewMode::Feedback => false,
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

pub(super) fn mark_state(state: TintState) -> MarkState {
    match state {
        TintState::Planned => MarkState::Upcoming,
        TintState::InProgress => MarkState::Running,
        TintState::Completed => MarkState::ApprovalDue,
    }
}

pub(super) fn state_label(state: TintState) -> &'static str {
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

#[cfg(test)]
mod registration_tests {
    use super::*;

    #[test]
    fn feedback_scope_uses_focused_file_or_explicit_selection() {
        let empty = BTreeSet::new();
        assert_eq!(effective_paths(&empty, Some("b.rs")), BTreeSet::from(["b.rs".into()]));
        let selected = BTreeSet::from(["a.rs".into(), "b.rs".into()]);
        assert_eq!(effective_paths(&selected, Some("c.rs")), selected);
        assert!(effective_paths(&empty, None).is_empty());
    }

    #[test]
    fn latest_registration_uses_the_last_row_for_the_review() {
        let review = uuid::Uuid::from_u128(1);
        let registration = |id, review_id| ReceivedReviewRegistration {
            registration_id: uuid::Uuid::from_u128(id),
            review_id,
            state: ReceivedReviewRegistrationState::None,
            outcome: None,
            signed_record: None,
            pin: None,
        };
        let rows = [
            registration(2, review),
            registration(3, uuid::Uuid::from_u128(9)),
            registration(4, review),
        ];
        assert_eq!(
            latest_registration(&rows, review).unwrap().registration_id,
            uuid::Uuid::from_u128(4)
        );
        assert!(latest_registration(&rows, uuid::Uuid::from_u128(10)).is_none());
    }
}
