//! Stateless file-review rules and the subject-specific backend contract.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use aves::coordination::DomainId;
use hades::project::{
    AcceptReceivedReviewFilesInput, AddReceivedReviewNoteInput, FileEvidenceAttempt, ProjectError,
    ReadReviewFileDiffInput, ReceivedFileDiff, ReceivedFileSectionContent, ReceivedPathEntry, ReceivedReviewAnchor,
    ReceivedReviewNote, ReceivedReviewRead, ReceivedReviewRegistration, ReceivedReviewSeen, ReceivedReviewSide,
    ReceivedReviewWriteOutcome, RetryReceivedReviewRegistrationInput, ReviewBasis, ReviewBasisState, ReviewDiffOutcome,
    ReviewDiffSection, ReviewFileDiff, ReviewPathDelta, SubmitReceivedReviewInput, received_file_diff,
};
use hades::ticket::{
    AddFileReviewNoteInput, CollaboratorArtifact, FileReviewAcceptance, FileReviewAnchor, FileReviewBatch,
    FileReviewBatchFile, FileReviewEvidence, FileReviewNote, FileReviewNoteDraft, FileReviewNotePlacement,
    FileReviewSide, FileReviewUnit, FileReviewVerdict, FileReviewWriteOutcome, SetFileReviewAcceptanceInput,
    SubmitFileReviewInput, SubmittedFileReview, TicketError, TicketFileEntry, TicketFileReviewAggregate,
    TicketFilesAggregate, TicketId,
};
use hermes::{Scope, shared};
use uuid::Uuid;

use crate::application::shell::services::DomainServices;
use crate::components::file_viewer;
use crate::labels::files_review as labels;

/// Snapshot returned by the owning subject's held reads.
pub(super) struct FilesReviewSnapshot {
    pub(super) files: Arc<TicketFilesAggregate>,
    pub(super) review: Arc<TicketFileReviewAggregate>,
    pub(super) registrations: Option<Vec<ReceivedReviewRegistration>>,
}

/// Each subject owns its evidence, draft, writes and submitted-review strip.
pub(super) trait FilesReviewBackend {
    type Snapshot;
    type Batch;
    type ReadError;
    type WriteError;
    type WriteOutcome;

    async fn read(&self) -> Result<Self::Snapshot, Self::ReadError>;
    async fn diff(
        &self,
        _path: String,
        _base_commit: String,
        _landed_commit: String,
        _running: Option<FileEvidenceAttempt>,
    ) -> Result<ReviewDiffOutcome, ()> {
        Err(())
    }
    async fn accept(&self, batch: Self::Batch) -> Result<Self::WriteOutcome, Self::WriteError>;
    async fn note(&self, batch: Self::Batch) -> Result<Self::WriteOutcome, Self::WriteError>;
    async fn submit(
        &self,
        seen_head: String,
        summary: String,
        verdict: FileReviewVerdict,
    ) -> Result<Self::WriteOutcome, Self::WriteError>;
}

/// The ticket's desktop-authorized review backend.
#[derive(Clone)]
pub(super) struct TicketFilesBackend {
    pub(super) ticket_id: TicketId,
    pub(super) domains: DomainServices,
}

impl FilesReviewBackend for TicketFilesBackend {
    type Snapshot = FilesReviewSnapshot;
    type Batch = FileReviewBatch;
    type ReadError = Option<TicketError>;
    type WriteError = TicketError;
    type WriteOutcome = FileReviewWriteOutcome;

    async fn read(&self) -> Result<Self::Snapshot, Self::ReadError> {
        let files = shared::ticket_files(&self.ticket_id, self.domains.ticket.clone())
            .ask(&self.domains.store)
            .await?;
        let review = shared::ticket_file_review(&self.ticket_id, self.domains.ticket.clone())
            .ask(&self.domains.store)
            .await?;
        Ok(FilesReviewSnapshot {
            files,
            review,
            registrations: None,
        })
    }

    async fn diff(
        &self,
        path: String,
        base_commit: String,
        landed_commit: String,
        running: Option<FileEvidenceAttempt>,
    ) -> Result<ReviewDiffOutcome, ()> {
        let project_id = self
            .domains
            .store
            .ticket(&self.ticket_id)
            .and_then(|ticket| ticket.detail)
            .map(|detail| detail.view.ticket.project_id.0.clone())
            .ok_or(())?;
        let result = self
            .domains
            .project
            .read_review_file_diff(ReadReviewFileDiffInput {
                ticket_id: self.ticket_id.clone(),
                project_id,
                path,
                base_commit,
                landed_commit,
                running,
            })
            .await
            .map_err(|_| ())?;
        Ok(result.outcome)
    }

    async fn accept(&self, batch: FileReviewBatch) -> Result<FileReviewWriteOutcome, TicketError> {
        let output = self
            .domains
            .ticket
            .set_file_review_acceptance(SetFileReviewAcceptanceInput {
                ticket_id: self.ticket_id.clone(),
                batch,
            })
            .await?;
        self.domains
            .store
            .invalidate(Scope::Ticket, &self.ticket_id.0);
        Ok(output.outcome)
    }

    async fn note(&self, batch: FileReviewBatch) -> Result<FileReviewWriteOutcome, TicketError> {
        let output = self
            .domains
            .ticket
            .add_file_review_note(AddFileReviewNoteInput {
                ticket_id: self.ticket_id.clone(),
                batch,
            })
            .await?;
        self.domains
            .store
            .invalidate(Scope::Ticket, &self.ticket_id.0);
        Ok(output.outcome)
    }

    async fn submit(
        &self,
        seen_head: String,
        summary: String,
        verdict: FileReviewVerdict,
    ) -> Result<FileReviewWriteOutcome, TicketError> {
        let output = self
            .domains
            .ticket
            .submit_file_review(SubmitFileReviewInput {
                ticket_id: self.ticket_id.clone(),
                seen_head,
                summary,
                verdict,
            })
            .await?;
        self.domains
            .store
            .invalidate(Scope::Ticket, &self.ticket_id.0);
        Ok(output.outcome)
    }
}

/// A received backend is bound to the exact revision displayed to the reviewer.
#[derive(Clone)]
pub(super) struct ReceivedFilesBackend {
    pub(super) project_id: String,
    pub(super) domain: DomainId,
    pub(super) change_id: Uuid,
    pub(super) seen: ReceivedReviewSeen,
    pub(super) domains: DomainServices,
}

/// The two received write operations have different payloads and cannot be interchanged.
pub(super) enum ReceivedReviewBatch {
    Accept { paths: Vec<String>, note: Option<String> },
    Note(ReceivedReviewNote),
}

pub(super) enum ReceivedReviewBackendError {
    Project(ProjectError),
    WrongOperation,
    WrongRevision,
}

impl From<ProjectError> for ReceivedReviewBackendError {
    fn from(error: ProjectError) -> Self {
        Self::Project(error)
    }
}

impl std::fmt::Display for ReceivedReviewBackendError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Project(error) => write!(formatter, "{error}"),
            Self::WrongOperation | Self::WrongRevision => formatter.write_str(labels::ACCEPT_UNAVAILABLE),
        }
    }
}

impl ReceivedFilesBackend {
    pub(super) async fn retry_registration(
        &self,
        registration_id: Uuid,
    ) -> Result<ReceivedReviewRegistration, ProjectError> {
        let output = self
            .domains
            .project
            .retry_received_review_registration(RetryReceivedReviewRegistrationInput { registration_id })
            .await?;
        self.domains
            .store
            .invalidate(Scope::Project, &self.project_id);
        Ok(output.registration)
    }
}

impl FilesReviewBackend for ReceivedFilesBackend {
    type Snapshot = ReceivedReviewRead;
    type Batch = ReceivedReviewBatch;
    type ReadError = Option<ProjectError>;
    type WriteError = ReceivedReviewBackendError;
    type WriteOutcome = ReceivedReviewWriteOutcome;

    async fn read(&self) -> Result<ReceivedReviewRead, Option<ProjectError>> {
        let output = shared::received_file_review(
            &self.project_id,
            self.domain,
            self.change_id,
            self.domains.project.clone(),
        )
        .ask(&self.domains.store)
        .await?;
        Ok(ReceivedReviewRead {
            draft: output.draft.clone(),
            coverage: output.coverage.clone(),
            submitted: output.submitted.clone(),
            registrations: output.registrations.clone(),
            committed_height: output.committed_height,
            artifact_digest: output.artifact_digest.clone(),
        })
    }

    async fn accept(
        &self,
        batch: ReceivedReviewBatch,
    ) -> Result<ReceivedReviewWriteOutcome, ReceivedReviewBackendError> {
        let ReceivedReviewBatch::Accept { paths, note } = batch else {
            return Err(ReceivedReviewBackendError::WrongOperation);
        };
        let output = self
            .domains
            .project
            .accept_received_review_files(AcceptReceivedReviewFilesInput {
                domain: self.domain,
                change_id: self.change_id,
                seen: self.seen.clone(),
                paths,
                note,
            })
            .await?;
        self.domains
            .store
            .invalidate(Scope::Project, &self.project_id);
        Ok(output.outcome)
    }

    async fn note(&self, batch: ReceivedReviewBatch) -> Result<ReceivedReviewWriteOutcome, ReceivedReviewBackendError> {
        let ReceivedReviewBatch::Note(note) = batch else {
            return Err(ReceivedReviewBackendError::WrongOperation);
        };
        let output = self
            .domains
            .project
            .add_received_review_note(AddReceivedReviewNoteInput {
                domain: self.domain,
                change_id: self.change_id,
                seen: self.seen.clone(),
                note,
            })
            .await?;
        self.domains
            .store
            .invalidate(Scope::Project, &self.project_id);
        Ok(output.outcome)
    }

    async fn submit(
        &self,
        seen_head: String,
        summary: String,
        verdict: FileReviewVerdict,
    ) -> Result<ReceivedReviewWriteOutcome, ReceivedReviewBackendError> {
        if seen_head != self.seen.artifact_digest {
            return Err(ReceivedReviewBackendError::WrongRevision);
        }
        let output = self
            .domains
            .project
            .submit_received_review(SubmitReceivedReviewInput {
                domain: self.domain,
                change_id: self.change_id,
                seen: self.seen.clone(),
                verdict,
                summary,
            })
            .await?;
        self.domains
            .store
            .invalidate(Scope::Project, &self.project_id);
        Ok(output.outcome)
    }
}

/// A subject is carried all the way to its evidence and write operations.
#[derive(Clone)]
pub(super) enum FilesBackend {
    Ticket(TicketFilesBackend),
    Received(ReceivedFilesBackend),
}

#[derive(Clone)]
pub(super) enum FilesStaleEvidence {
    Ticket(ReviewBasisState),
    Received(ReceivedReviewRead),
}

pub(super) enum FilesWriteOutcome {
    Applied,
    Stale(FilesStaleEvidence),
}

impl From<FileReviewWriteOutcome> for FilesWriteOutcome {
    fn from(outcome: FileReviewWriteOutcome) -> Self {
        match outcome {
            FileReviewWriteOutcome::Applied => Self::Applied,
            FileReviewWriteOutcome::Stale { basis } => Self::Stale(FilesStaleEvidence::Ticket(basis)),
        }
    }
}

impl FilesStaleEvidence {
    pub(super) fn detail(&self) -> String {
        match self {
            Self::Ticket(ReviewBasisState::Landed(basis)) => {
                labels::current_basis(basis.head_commit.as_deref(), basis.paths.len())
            }
            Self::Ticket(ReviewBasisState::Live(_)) => labels::CURRENT_LIVE_BASIS.to_owned(),
            Self::Ticket(ReviewBasisState::Unavailable(_)) => labels::CURRENT_UNAVAILABLE_BASIS.to_owned(),
            Self::Received(current) => {
                labels::current_received_basis(current.committed_height, &current.artifact_digest, &current.coverage)
            }
        }
    }

    pub(super) fn notice(&self, submitting: bool) -> &'static str {
        match self {
            Self::Received(_) => labels::RECEIVED_STALE,
            Self::Ticket(_) if submitting => labels::SUBMIT_STALE,
            Self::Ticket(_) => labels::ACCEPT_STALE,
        }
    }
}

/// Received evidence retains the original artifact and revision rather than a fabricated ticket.
pub(super) enum FilesBackendSnapshot {
    Ticket(FilesReviewSnapshot),
    Received {
        review: ReceivedReviewRead,
        artifact: Box<CollaboratorArtifact>,
        paths: Vec<ReceivedPathEntry>,
    },
}

pub(super) struct ReceivedDiffDisplay {
    pub(super) name: Option<String>,
    pub(super) outcome: ReviewDiffOutcome,
    pub(super) text: Option<String>,
}

/// Only patch-named paths populate the shared tree; a snapshot is not a change set.
pub(super) fn received_files_model(paths: &[ReceivedPathEntry]) -> TicketFilesAggregate {
    let files = paths
        .iter()
        .filter_map(|entry| match entry {
            ReceivedPathEntry::File { path, is_new, .. } => Some(TicketFileEntry {
                path: path.clone(),
                tasks: Vec::new(),
                planned_tasks: Vec::new(),
                in_progress_tasks: Vec::new(),
                completed_tasks: Vec::new(),
                planned: false,
                in_progress: false,
                completed: true,
                earlier_state: None,
                is_new: *is_new,
            }),
            ReceivedPathEntry::Unidentified => None,
        })
        .collect();
    TicketFilesAggregate {
        files,
        notes: Vec::new(),
    }
}

/// The opaque revision key is a display-state identity, not a repository commit.
fn received_revision(review: &ReceivedReviewRead) -> String {
    [review.committed_height.to_string(), review.artifact_digest.clone()].join(":")
}

fn received_note(note: &ReceivedReviewNote, revision: &str) -> FileReviewNote {
    let unit = |path: &str| FileReviewUnit {
        path: path.to_owned(),
        source_path: None,
    };
    let anchor = match &note.anchor {
        ReceivedReviewAnchor::File { unit: path } => FileReviewAnchor::File(unit(path)),
        ReceivedReviewAnchor::Line {
            unit: path,
            stage,
            patch_index,
            section_index,
            side,
            line,
        } => FileReviewAnchor::Line {
            unit: unit(path),
            section: Some([stage.to_string(), patch_index.to_string(), section_index.to_string()].join(":")),
            side: match side {
                ReceivedReviewSide::Old => FileReviewSide::Old,
                ReceivedReviewSide::New => FileReviewSide::New,
            },
            line: *line,
            base_commit: revision.to_owned(),
            landed_commit: revision.to_owned(),
        },
    };
    FileReviewNote {
        anchor,
        body: note.body.clone(),
        author: note.author.clone(),
        at_ms: note.at_ms,
    }
}

fn received_acceptance(acceptance: &hades::project::ReceivedReviewAcceptance, revision: &str) -> FileReviewAcceptance {
    FileReviewAcceptance {
        unit: FileReviewUnit {
            path: acceptance.path.clone(),
            source_path: None,
        },
        after_commit: revision.to_owned(),
        reviewer: acceptance.author.clone(),
        at_ms: acceptance.at_ms,
    }
}

/// Project received state without deriving review progress from the accepted tree.
fn received_tree_model(paths: &[ReceivedPathEntry], artifact: &CollaboratorArtifact) -> TicketFilesAggregate {
    let mut files = received_files_model(paths);
    if let Some(tree) = &artifact.accepted_tree {
        let named: BTreeSet<_> = files.files.iter().map(|file| file.path.clone()).collect();
        files.files.extend(
            tree.files
                .iter()
                .filter(|file| !named.contains(&file.path))
                .map(|file| TicketFileEntry {
                    path: file.path.clone(),
                    tasks: Vec::new(),
                    planned_tasks: Vec::new(),
                    in_progress_tasks: Vec::new(),
                    completed_tasks: Vec::new(),
                    planned: false,
                    in_progress: false,
                    completed: false,
                    earlier_state: None,
                    is_new: false,
                }),
        );
    }
    files
}

fn received_snapshot(
    review: ReceivedReviewRead,
    paths: Vec<ReceivedPathEntry>,
    artifact: &CollaboratorArtifact,
) -> FilesReviewSnapshot {
    let revision = received_revision(&review);
    let files = received_tree_model(&paths, artifact);
    let changed: Vec<_> = paths
        .iter()
        .filter_map(|entry| match entry {
            ReceivedPathEntry::File {
                path, reviewable: true, ..
            } => Some(ReviewPathDelta {
                path: path.clone(),
                source_path: None,
                landings: Vec::new(),
                composed: false,
                combined_pair: None,
            }),
            _ => None,
        })
        .collect();
    let remaining = changed
        .iter()
        .filter(|path| {
            !review
                .draft
                .acceptances
                .iter()
                .any(|acceptance| acceptance.path == path.path)
        })
        .map(|path| path.path.clone())
        .collect();
    let unidentified = paths
        .iter()
        .filter(|entry| matches!(entry, ReceivedPathEntry::Unidentified))
        .count() as u32;
    let complete = review.coverage.incomplete.is_empty();
    let basis = ReviewBasis {
        landings: Vec::new(),
        paths: changed.clone(),
        head_commit: Some(revision.clone()),
        head_unavailable: None,
        complete,
        notes: Vec::new(),
        unidentified_changes: Some(u64::from(unidentified)),
    };
    let submitted: Vec<_> = review
        .submitted
        .iter()
        .map(|(id, item)| {
            let key = [item.committed_height.clone(), item.artifact_digest.clone()].join(":");
            SubmittedFileReview {
                id: *id,
                reviewer: item.reviewer.clone(),
                at_ms: item.at_ms,
                verdict: item.verdict,
                summary: item.summary.clone(),
                revision_commit: key.clone(),
                coverage: item.coverage.clone(),
                notes: item
                    .notes
                    .iter()
                    .map(|note| received_note(note, &key))
                    .collect(),
                acceptances: item
                    .acceptances
                    .iter()
                    .map(|item| received_acceptance(item, &key))
                    .collect(),
            }
        })
        .collect();
    let mut notes_projection = Vec::new();
    let mut note_placements = Vec::new();
    for item in &submitted {
        for note in &item.notes {
            note_placements.push(
                if item.revision_commit == revision && matches!(&note.anchor, FileReviewAnchor::Line { .. }) {
                    FileReviewNotePlacement::OnLine
                } else {
                    FileReviewNotePlacement::AtFileLevel
                },
            );
            notes_projection.push(note.clone());
        }
    }
    for note in &review.draft.notes {
        note_placements.push(if matches!(&note.anchor, ReceivedReviewAnchor::Line { .. }) {
            FileReviewNotePlacement::OnLine
        } else {
            FileReviewNotePlacement::AtFileLevel
        });
        notes_projection.push(received_note(note, &revision));
    }
    FilesReviewSnapshot {
        files: Arc::new(files),
        registrations: Some(review.registrations.clone()),
        review: Arc::new(TicketFileReviewAggregate {
            basis_state: ReviewBasisState::Landed(basis),
            head_commit: Some(revision.clone()),
            paths: changed,
            complete,
            notes: Vec::new(),
            unidentified_changes: unidentified,
            unidentified_count_known: true,
            live: None,
            verified_attempt: None,
            notes_projection,
            note_placements,
            acceptances: review
                .draft
                .acceptances
                .iter()
                .map(|item| received_acceptance(item, &revision))
                .collect(),
            submitted,
            remaining,
            task_titles: Vec::new(),
        }),
    }
}

impl FilesBackend {
    fn received_seen(head: &str) -> Result<ReceivedReviewSeen, String> {
        let (height, digest) = head
            .split_once(':')
            .ok_or_else(|| labels::ACCEPT_UNAVAILABLE.to_owned())?;
        let committed_height = height
            .parse()
            .map_err(|_| labels::ACCEPT_UNAVAILABLE.to_owned())?;
        if digest.is_empty() {
            return Err(labels::ACCEPT_UNAVAILABLE.to_owned());
        }
        Ok(ReceivedReviewSeen {
            committed_height,
            artifact_digest: digest.to_owned(),
        })
    }

    fn received_outcome(outcome: ReceivedReviewWriteOutcome) -> FilesWriteOutcome {
        match outcome {
            ReceivedReviewWriteOutcome::Applied => FilesWriteOutcome::Applied,
            ReceivedReviewWriteOutcome::Stale { current } => {
                FilesWriteOutcome::Stale(FilesStaleEvidence::Received(current))
            }
        }
    }

    pub(super) fn acceptance_batch(
        &self,
        review: &TicketFileReviewAggregate,
        paths: &BTreeSet<String>,
        note: &str,
    ) -> Option<FileReviewBatch> {
        if matches!(self, Self::Ticket(_)) {
            return acceptance_batch(review, paths, note);
        }
        let seen_head = review.head_commit.clone()?;
        Self::received_seen(&seen_head).ok()?;
        if paths.is_empty()
            || paths
                .iter()
                .any(|path| !review.paths.iter().any(|item| &item.path == path))
        {
            return None;
        }
        Some(FileReviewBatch {
            files: paths
                .iter()
                .map(|path| FileReviewBatchFile {
                    unit: FileReviewUnit {
                        path: path.clone(),
                        source_path: None,
                    },
                    section: None,
                    evidence: FileReviewEvidence {
                        base_commit: seen_head.clone(),
                        landed_commit: seen_head.clone(),
                    },
                })
                .collect(),
            note: (!note.trim().is_empty()).then(|| FileReviewNoteDraft {
                side_line: None,
                body: note.to_owned(),
            }),
            seen_head,
        })
    }
    pub(super) async fn read_subject(&self) -> Result<FilesBackendSnapshot, ()> {
        match self {
            Self::Ticket(backend) => backend
                .read()
                .await
                .map(FilesBackendSnapshot::Ticket)
                .map_err(|_| ()),
            Self::Received(backend) => {
                let output = shared::received_file_review(
                    &backend.project_id,
                    backend.domain,
                    backend.change_id,
                    backend.domains.project.clone(),
                )
                .ask(&backend.domains.store)
                .await
                .map_err(|_| ())?;
                Ok(FilesBackendSnapshot::Received {
                    review: ReceivedReviewRead {
                        draft: output.draft.clone(),
                        coverage: output.coverage.clone(),
                        submitted: output.submitted.clone(),
                        registrations: output.registrations.clone(),
                        committed_height: output.committed_height,
                        artifact_digest: output.artifact_digest.clone(),
                    },
                    artifact: Box::new(output.artifact.clone()),
                    paths: output.paths.clone(),
                })
            }
        }
    }

    pub(super) fn ticket_id(&self) -> Option<&TicketId> {
        match self {
            Self::Ticket(backend) => Some(&backend.ticket_id),
            Self::Received(_) => None,
        }
    }

    pub(super) async fn read(&self) -> Result<FilesReviewSnapshot, ()> {
        match self.read_subject().await? {
            FilesBackendSnapshot::Ticket(snapshot) => Ok(snapshot),
            FilesBackendSnapshot::Received {
                review,
                paths,
                artifact,
            } => Ok(received_snapshot(review, paths, &artifact)),
        }
    }

    pub(super) async fn diff(
        &self,
        path: String,
        base: String,
        landed: String,
        running: Option<FileEvidenceAttempt>,
    ) -> Result<ReviewDiffOutcome, ()> {
        match self {
            Self::Ticket(backend) => backend.diff(path, base, landed, running).await,
            Self::Received(_) => Err(()),
        }
    }

    pub(super) async fn accept(&self, batch: FileReviewBatch) -> Result<FilesWriteOutcome, String> {
        match self {
            Self::Ticket(backend) => backend
                .accept(batch)
                .await
                .map(Into::into)
                .map_err(|error| error.to_string()),
            Self::Received(backend) => {
                let seen = Self::received_seen(&batch.seen_head)?;
                let note = batch.note.map(|note| note.body);
                let backend = ReceivedFilesBackend {
                    seen,
                    ..backend.clone()
                };
                let output = backend
                    .accept(ReceivedReviewBatch::Accept {
                        paths: batch.files.into_iter().map(|file| file.unit.path).collect(),
                        note,
                    })
                    .await
                    .map_err(|error| error.to_string())?;
                Ok(Self::received_outcome(output))
            }
        }
    }

    pub(super) async fn note(&self, batch: FileReviewBatch) -> Result<FilesWriteOutcome, String> {
        match self {
            Self::Ticket(backend) => backend
                .note(batch)
                .await
                .map(Into::into)
                .map_err(|error| error.to_string()),
            Self::Received(backend) => {
                let seen = Self::received_seen(&batch.seen_head)?;
                let draft = batch.note.ok_or_else(|| labels::NOTE_FAILED.to_owned())?;
                let file = batch
                    .files
                    .into_iter()
                    .next()
                    .ok_or_else(|| labels::NOTE_FAILED.to_owned())?;
                let anchor = if let Some((side, line)) = draft.side_line {
                    let section = file.section.ok_or_else(|| labels::NOTE_FAILED.to_owned())?;
                    let mut parts = section.split(':');
                    let stage = parts
                        .next()
                        .and_then(|value| value.parse().ok())
                        .ok_or_else(|| labels::NOTE_FAILED.to_owned())?;
                    let patch_index = parts
                        .next()
                        .and_then(|value| value.parse().ok())
                        .ok_or_else(|| labels::NOTE_FAILED.to_owned())?;
                    let section_index = parts
                        .next()
                        .and_then(|value| value.parse().ok())
                        .ok_or_else(|| labels::NOTE_FAILED.to_owned())?;
                    if parts.next().is_some() {
                        return Err(labels::NOTE_FAILED.to_owned());
                    }
                    ReceivedReviewAnchor::Line {
                        unit: file.unit.path,
                        stage,
                        patch_index,
                        section_index,
                        side: match side {
                            FileReviewSide::Old => ReceivedReviewSide::Old,
                            FileReviewSide::New => ReceivedReviewSide::New,
                        },
                        line,
                    }
                } else {
                    ReceivedReviewAnchor::File { unit: file.unit.path }
                };
                let note = ReceivedReviewNote {
                    anchor,
                    body: draft.body,
                    author: hades::ticket::LOCAL_USER_KEY.to_owned(),
                    at_ms: chrono::Utc::now().timestamp_millis(),
                };
                let backend = ReceivedFilesBackend {
                    seen,
                    ..backend.clone()
                };
                let output = backend
                    .note(ReceivedReviewBatch::Note(note))
                    .await
                    .map_err(|error| error.to_string())?;
                Ok(Self::received_outcome(output))
            }
        }
    }

    pub(super) async fn submit(
        &self,
        seen_head: String,
        summary: String,
        verdict: FileReviewVerdict,
    ) -> Result<FilesWriteOutcome, String> {
        match self {
            Self::Ticket(backend) => backend
                .submit(seen_head, summary, verdict)
                .await
                .map(Into::into)
                .map_err(|error| error.to_string()),
            Self::Received(backend) => {
                let seen = Self::received_seen(&seen_head)?;
                let digest = seen.artifact_digest.clone();
                let backend = ReceivedFilesBackend {
                    seen,
                    ..backend.clone()
                };
                let outcome = backend
                    .submit(digest, summary, verdict)
                    .await
                    .map_err(|error| error.to_string())?;
                Ok(Self::received_outcome(outcome))
            }
        }
    }

    /// Re-read the artifact and reject a result for a different displayed revision.
    pub(super) async fn received_diff_sections(
        &self,
        path: &str,
        revision: &str,
    ) -> Result<Vec<ReceivedDiffDisplay>, ()> {
        let FilesBackendSnapshot::Received { review, artifact, .. } = self.read_subject().await? else {
            return Err(());
        };
        if received_revision(&review) != revision {
            return Err(());
        }
        let result = match received_file_diff(&artifact, path) {
            ReceivedFileDiff::Sections(sections) => sections
                .into_iter()
                .map(|section| {
                    let name = Some(
                        [
                            section.stage.to_string(),
                            section.patch_index.to_string(),
                            section.section_index.to_string(),
                        ]
                        .join(":"),
                    );
                    match section.content {
                        ReceivedFileSectionContent::Parsed {
                            old_path,
                            new_path,
                            hunks,
                        } => ReceivedDiffDisplay {
                            name,
                            text: None,
                            outcome: ReviewDiffOutcome::Diff(ReviewFileDiff {
                                path: path.to_owned(),
                                source_path: None,
                                sections: vec![ReviewDiffSection {
                                    base_commit: revision.to_owned(),
                                    landed_commit: revision.to_owned(),
                                    old_path,
                                    new_path,
                                    hunks,
                                }],
                            }),
                        },
                        ReceivedFileSectionContent::Binary => ReceivedDiffDisplay {
                            name,
                            outcome: ReviewDiffOutcome::Binary,
                            text: None,
                        },
                        ReceivedFileSectionContent::Unparsed(text) => ReceivedDiffDisplay {
                            name,
                            outcome: ReviewDiffOutcome::Refused,
                            text: Some(text),
                        },
                    }
                })
                .collect(),
            ReceivedFileDiff::TreeOnly(bytes) => vec![match String::from_utf8(bytes) {
                Ok(text) => ReceivedDiffDisplay {
                    name: None,
                    outcome: ReviewDiffOutcome::Refused,
                    text: Some(text),
                },
                Err(_) => ReceivedDiffDisplay {
                    name: None,
                    outcome: ReviewDiffOutcome::Binary,
                    text: None,
                },
            }],
            ReceivedFileDiff::NotEvidenced => vec![ReceivedDiffDisplay {
                name: None,
                outcome: ReviewDiffOutcome::MissingObject,
                text: None,
            }],
        };
        Ok(result)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum FilesBasis {
    Unavailable,
    Live,
    Landed,
}

/// Select the requested projection without discarding the landed evidence.
pub(super) fn basis(review: &TicketFileReviewAggregate, follow_live: bool) -> FilesBasis {
    if follow_live {
        FilesBasis::Live
    } else if matches!(review.basis_state, ReviewBasisState::Landed(_)) {
        FilesBasis::Landed
    } else if matches!(review.basis_state, ReviewBasisState::Live(_)) || review.live.is_some() {
        FilesBasis::Live
    } else {
        FilesBasis::Unavailable
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct FilesControls {
    pub(super) review_cues: bool,
    pub(super) acceptance: bool,
    pub(super) verdict: bool,
    pub(super) links: bool,
    pub(super) live_diff: bool,
    pub(super) steer: bool,
}

pub(super) fn controls(basis: FilesBasis) -> FilesControls {
    FilesControls {
        review_cues: basis == FilesBasis::Landed,
        acceptance: basis == FilesBasis::Landed,
        verdict: basis == FilesBasis::Landed,
        links: basis != FilesBasis::Unavailable,
        live_diff: basis == FilesBasis::Live,
        steer: basis == FilesBasis::Live,
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum FilesSelectionAction {
    Toggle,
    Extend,
    ToggleAll,
}

/// Mutates the independent selection; the caller retains the single focused row or cell.
pub(super) fn select(
    selection: &mut BTreeSet<String>,
    ordered: &[String],
    anchor: Option<&str>,
    focused: &str,
    action: FilesSelectionAction,
) {
    match action {
        FilesSelectionAction::Toggle => {
            if !selection.remove(focused) {
                selection.insert(focused.to_owned());
            }
        }
        FilesSelectionAction::Extend => {
            let start = anchor.and_then(|path| ordered.iter().position(|item| item == path));
            let end = ordered.iter().position(|item| item == focused);
            if let (Some(start), Some(end)) = (start, end) {
                selection.extend(ordered[start.min(end)..=start.max(end)].iter().cloned());
            } else if end.is_some() {
                selection.insert(focused.to_owned());
            }
        }
        FilesSelectionAction::ToggleAll => {
            if !ordered.is_empty() && ordered.iter().all(|path| selection.contains(path)) {
                for path in ordered {
                    selection.remove(path);
                }
            } else {
                selection.extend(ordered.iter().cloned());
            }
        }
    }
}

/// Folder, map frame and segment membership is based on repository paths, even when folded.
pub(super) fn contained_files(files: &TicketFilesAggregate, folder: &str) -> Vec<String> {
    files
        .files
        .iter()
        .filter(|entry| {
            if folder.is_empty() {
                !entry.path.contains('/')
            } else {
                entry
                    .path
                    .strip_prefix(folder)
                    .is_some_and(|suffix| suffix.starts_with('/'))
            }
        })
        .map(|entry| entry.path.clone())
        .collect()
}

pub(super) fn select_container(selection: &mut BTreeSet<String>, files: &TicketFilesAggregate, folder: &str) {
    selection.extend(contained_files(files, folder));
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum FileKind {
    Rust,
    Sql,
    Markdown,
    Other,
}

pub(super) fn file_kind(path: &str) -> FileKind {
    match file_viewer::language(path) {
        "rust" => FileKind::Rust,
        "sql" => FileKind::Sql,
        "markdown" => FileKind::Markdown,
        _ => FileKind::Other,
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct FileProgress {
    pub(super) total: usize,
    pub(super) remaining: usize,
    pub(super) notes: usize,
}

pub(super) fn note_path(note: &FileReviewNote) -> &str {
    match &note.anchor {
        FileReviewAnchor::File(unit) | FileReviewAnchor::Line { unit, .. } => &unit.path,
    }
}

/// A projected note retains the evidence reader's placement decision.
pub(super) fn notes_for_file<'a>(
    review: &'a TicketFileReviewAggregate,
    path: &str,
) -> Vec<(&'a FileReviewNote, FileReviewNotePlacement)> {
    review
        .notes_projection
        .iter()
        .enumerate()
        .filter(|(_, note)| note_path(note) == path)
        .map(|(index, note)| {
            (
                note,
                review
                    .note_placements
                    .get(index)
                    .copied()
                    .unwrap_or(FileReviewNotePlacement::AtFileLevel),
            )
        })
        .collect()
}

pub(super) fn file_progress(review: &TicketFileReviewAggregate, paths: &BTreeSet<String>) -> FileProgress {
    let changed: BTreeSet<_> = review
        .paths
        .iter()
        .map(|delta| delta.path.as_str())
        .collect();
    let remaining: BTreeSet<_> = review.remaining.iter().map(String::as_str).collect();
    let included: BTreeSet<_> = paths
        .iter()
        .map(String::as_str)
        .filter(|path| changed.contains(path))
        .collect();
    FileProgress {
        total: included.len(),
        remaining: included
            .iter()
            .filter(|path| remaining.contains(**path))
            .count(),
        notes: review
            .notes_projection
            .iter()
            .filter(|note| included.contains(note_path(note)))
            .count(),
    }
}

pub(super) fn accepted(review: &TicketFileReviewAggregate, path: &str) -> bool {
    review.paths.iter().any(|delta| delta.path == path) && !review.remaining.iter().any(|item| item == path)
}

pub(super) fn kind_progress(
    review: &TicketFileReviewAggregate,
    scope: &BTreeSet<String>,
) -> BTreeMap<FileKind, FileProgress> {
    let mut groups: BTreeMap<FileKind, BTreeSet<String>> = BTreeMap::new();
    for path in scope {
        groups
            .entry(file_kind(path))
            .or_default()
            .insert(path.clone());
    }
    groups
        .into_iter()
        .map(|(kind, paths)| (kind, file_progress(review, &paths)))
        .collect()
}

pub(super) fn folder_progress(
    review: &TicketFileReviewAggregate,
    files: &TicketFilesAggregate,
    folder: &str,
) -> FileProgress {
    file_progress(review, &contained_files(files, folder).into_iter().collect())
}

/// Accepted changed files in a folder, including folded descendants.
pub(super) fn folder_accepted(review: &TicketFileReviewAggregate, files: &TicketFilesAggregate, folder: &str) -> usize {
    let progress = folder_progress(review, files, folder);
    progress.total.saturating_sub(progress.remaining)
}

/// Review cues for one path; non-landed bases never display them.
pub(super) fn file_cues(review: &TicketFileReviewAggregate, basis: FilesBasis, path: &str) -> Option<(bool, usize)> {
    (controls(basis).review_cues && review.paths.iter().any(|delta| delta.path == path))
        .then(|| (accepted(review, path), notes_for_file(review, path).len()))
}

/// Construct an all-or-nothing batch from the exact landed evidence on screen.
pub(super) fn acceptance_batch(
    review: &TicketFileReviewAggregate,
    paths: &BTreeSet<String>,
    note: &str,
) -> Option<FileReviewBatch> {
    if paths.is_empty() {
        return None;
    }
    let seen_head = review.head_commit.clone()?;
    let files = paths
        .iter()
        .map(|path| {
            let delta = review.paths.iter().find(|delta| &delta.path == path)?;
            let last = delta.landings.last()?;
            let (section, base_commit, landed_commit) = if delta.composed {
                let pair = delta.combined_pair.as_ref()?;
                (None, pair.base_commit.clone(), pair.landed_commit.clone())
            } else {
                if !matches!(last.evidence, hades::project::ReviewSectionEvidence::Available { .. }) {
                    return None;
                }
                (
                    Some(last.execution_id.clone()),
                    last.base_commit.clone(),
                    last.landed_commit.clone(),
                )
            };
            if landed_commit != last.landed_commit {
                return None;
            }
            Some(FileReviewBatchFile {
                unit: FileReviewUnit {
                    path: delta.path.clone(),
                    source_path: delta.source_path.clone(),
                },
                section,
                evidence: FileReviewEvidence {
                    base_commit,
                    landed_commit,
                },
            })
        })
        .collect::<Option<Vec<_>>>()?;
    let note = (!note.trim().is_empty()).then(|| FileReviewNoteDraft {
        side_line: None,
        body: note.to_owned(),
    });
    Some(FileReviewBatch { seen_head, files, note })
}

/// Whole-change coverage includes unidentified changes when their count is known.
pub(super) fn whole_progress(review: &TicketFileReviewAggregate) -> (FileProgress, bool) {
    let paths = review
        .paths
        .iter()
        .map(|delta| delta.path.clone())
        .collect();
    let mut progress = file_progress(review, &paths);
    let unidentified = review.unidentified_changes as usize;
    progress.total = progress.total.saturating_add(unidentified);
    progress.remaining = progress.remaining.saturating_add(unidentified);
    (progress, review.unidentified_count_known)
}

/// The caller intersects a carried group, filter and selection before asking for progress.
pub(super) fn scoped_paths(
    all: &BTreeSet<String>,
    group: Option<&BTreeSet<String>>,
    filter: Option<&BTreeSet<String>>,
    selection: Option<&BTreeSet<String>>,
) -> BTreeSet<String> {
    all.iter()
        .filter(|path| {
            [group, filter, selection]
                .into_iter()
                .flatten()
                .all(|scope| scope.contains(*path))
        })
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use hades::project::ReviewBasisUnavailable;
    use hades::ticket::{FileReviewUnit, TicketFileEntry};

    #[test]
    fn received_stale_adapter_preserves_current_revision_and_coverage() {
        let coverage = hades::ticket::FileReviewCoverage {
            head_commit: None,
            changed: 7,
            accepted: 2,
            remaining: 5,
            incomplete: vec!["unidentified_change".into()],
        };
        let current = ReceivedReviewRead {
            draft: Default::default(),
            coverage: coverage.clone(),
            submitted: vec![],
            registrations: vec![],
            committed_height: 42,
            artifact_digest: "artifact-identity".into(),
        };
        let FilesWriteOutcome::Stale(FilesStaleEvidence::Received(actual)) =
            FilesBackend::received_outcome(ReceivedReviewWriteOutcome::Stale { current })
        else {
            panic!("expected received stale evidence")
        };
        assert_eq!(actual.committed_height, 42);
        assert_eq!(actual.artifact_digest, "artifact-identity");
        assert_eq!(actual.coverage, coverage);
        let evidence = FilesStaleEvidence::Received(actual);
        assert!(evidence.detail().contains("artifact-identity"));
        assert_eq!(evidence.notice(false), labels::RECEIVED_STALE);
        assert_eq!(evidence.notice(true), labels::RECEIVED_STALE);
    }

    fn empty_review() -> TicketFileReviewAggregate {
        TicketFileReviewAggregate {
            basis_state: ReviewBasisState::Unavailable(ReviewBasisUnavailable::NoAcceptedLanding),
            head_commit: None,
            paths: vec![],
            complete: false,
            notes: vec![],
            unidentified_changes: 0,
            unidentified_count_known: false,
            live: None,
            verified_attempt: None,
            notes_projection: vec![],
            note_placements: vec![],
            acceptances: vec![],
            submitted: vec![],
            remaining: vec![],
            task_titles: vec![],
        }
    }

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

    #[test]
    fn received_tree_uses_only_patch_named_paths_without_tasks() {
        let paths = [
            ReceivedPathEntry::File {
                path: "src/new.rs".into(),
                is_new: true,
                reviewable: true,
            },
            ReceivedPathEntry::Unidentified,
            ReceivedPathEntry::File {
                path: "unparsed.txt".into(),
                is_new: false,
                reviewable: false,
            },
        ];
        let files = received_files_model(&paths);
        assert_eq!(files.files.len(), 2);
        assert_eq!(files.files[0].path, "src/new.rs");
        assert!(files.files[0].is_new && files.files[0].completed);
        assert!(
            files
                .files
                .iter()
                .all(|file| file.tasks.is_empty() && !file.planned && !file.in_progress)
        );
    }

    #[test]
    fn received_tree_includes_unchanged_files_once_without_review_marks() {
        let paths = vec![ReceivedPathEntry::File {
            path: "changed".into(),
            is_new: true,
            reviewable: true,
        }];
        let artifact = CollaboratorArtifact {
            project_id: "project".into(),
            ticket_id: "ticket".into(),
            title: "title".into(),
            patches: vec![],
            accepted_tree: Some(hades::ticket::CollaboratorTree {
                commit_id: "tree".into(),
                files: vec![
                    hades::ticket::CollaboratorFile {
                        path: "changed".into(),
                        mode: 0o100644,
                        bytes: b"new".to_vec(),
                    },
                    hades::ticket::CollaboratorFile {
                        path: "unchanged".into(),
                        mode: 0o100644,
                        bytes: b"content".to_vec(),
                    },
                ],
            }),
            tasks: vec![],
            documents: vec![],
        };
        let files = received_tree_model(&paths, &artifact);
        assert_eq!(files.files.len(), 2);
        let unchanged = files
            .files
            .iter()
            .find(|file| file.path == "unchanged")
            .unwrap();
        assert!(!unchanged.planned && !unchanged.in_progress && !unchanged.completed && !unchanged.is_new);
        let review = empty_review();
        assert!(file_cues(&review, FilesBasis::Landed, "unchanged").is_none());
        assert_eq!(
            file_progress(&review, &BTreeSet::from(["unchanged".into()])),
            FileProgress::default()
        );
    }

    #[test]
    fn received_revision_key_keeps_height_and_digest_together() {
        let seen = FilesBackend::received_seen("42:artifact-digest").unwrap();
        assert_eq!(seen.committed_height, 42);
        assert_eq!(seen.artifact_digest, "artifact-digest");
        assert!(FilesBackend::received_seen("42:").is_err());
        assert!(FilesBackend::received_seen("invalid:digest").is_err());
    }

    #[test]
    fn basis_and_controls_keep_live_distinct_from_review() {
        let mut review = empty_review();
        assert_eq!(basis(&review, false), FilesBasis::Unavailable);
        assert!(!controls(basis(&review, false)).links);
        assert_eq!(basis(&review, true), FilesBasis::Live);
        review.live = Some(hades::project::LiveReviewBasis {
            base_commit: "a".into(),
            checkpoint_commit: "b".into(),
            checkpoint_at_ms: None,
        });
        assert_eq!(basis(&review, false), FilesBasis::Live);
        assert!(controls(basis(&review, false)).steer && controls(basis(&review, false)).links);
        assert!(!controls(basis(&review, false)).acceptance && !controls(basis(&review, false)).verdict);
        assert!(controls(FilesBasis::Landed).acceptance && controls(FilesBasis::Landed).verdict);
        assert!(!controls(FilesBasis::Landed).live_diff);
    }

    #[test]
    fn landed_projection_survives_live_selection_and_missing_checkpoint() {
        let mut review = empty_review();
        review.basis_state = ReviewBasisState::Landed(ReviewBasis {
            landings: vec![],
            paths: vec![],
            head_commit: Some("landed".into()),
            head_unavailable: None,
            complete: true,
            notes: vec![],
            unidentified_changes: Some(0),
        });
        assert_eq!(basis(&review, false), FilesBasis::Landed);
        assert_eq!(basis(&review, true), FilesBasis::Live);
        assert!(!controls(basis(&review, true)).acceptance);
        assert!(!controls(basis(&review, true)).verdict);
        review.live = Some(hades::project::LiveReviewBasis {
            base_commit: "base".into(),
            checkpoint_commit: "checkpoint".into(),
            checkpoint_at_ms: None,
        });
        assert_eq!(basis(&review, false), FilesBasis::Landed);
        assert!(controls(basis(&review, false)).acceptance);
        review.live = None;
        assert_eq!(basis(&review, false), FilesBasis::Landed);
    }

    #[test]
    fn selection_ranges_and_toggle_all_preserve_other_paths() {
        let ordered = vec!["a".into(), "b".into(), "c".into()];
        let mut selected = BTreeSet::from(["outside".into()]);
        select(&mut selected, &ordered, None, "a", FilesSelectionAction::Toggle);
        select(&mut selected, &ordered, Some("a"), "c", FilesSelectionAction::Extend);
        assert_eq!(selected.len(), 4);
        select(&mut selected, &ordered, None, "c", FilesSelectionAction::ToggleAll);
        assert_eq!(selected, BTreeSet::from(["outside".into()]));
        select(&mut selected, &ordered, None, "c", FilesSelectionAction::ToggleAll);
        assert_eq!(selected.len(), 4);
    }

    #[test]
    fn containers_respect_path_boundaries_and_root_frame() {
        let files = TicketFilesAggregate {
            files: vec![entry("src/a"), entry("src/sub/b"), entry("src2/c"), entry("root")],
            notes: vec![],
        };
        let mut selected = BTreeSet::new();
        select_container(&mut selected, &files, "src");
        assert_eq!(selected, BTreeSet::from(["src/a".into(), "src/sub/b".into()]));
        assert_eq!(contained_files(&files, ""), vec!["root"]);
    }

    #[test]
    fn grouping_uses_viewer_mapping_and_scope_intersection() {
        assert_eq!(
            ["x.rs", "x.sql", "x.md", "x.txt"].map(file_kind),
            [FileKind::Rust, FileKind::Sql, FileKind::Markdown, FileKind::Other]
        );
        let all = BTreeSet::from(["a".into(), "b".into(), "c".into()]);
        let group = BTreeSet::from(["a".into(), "b".into()]);
        let filter = BTreeSet::from(["b".into(), "c".into()]);
        assert_eq!(
            scoped_paths(&all, Some(&group), Some(&filter), None),
            BTreeSet::from(["b".into()])
        );
        assert!(kind_progress(&empty_review(), &all).contains_key(&FileKind::Other));
    }

    #[test]
    fn note_placement_and_readout_are_evidence_based() {
        let mut review = empty_review();
        review.notes_projection.push(FileReviewNote {
            anchor: FileReviewAnchor::Line {
                unit: FileReviewUnit {
                    path: "a".into(),
                    source_path: None,
                },
                section: Some("landing".into()),
                side: FileReviewSide::Old,
                line: 3,
                base_commit: "a".into(),
                landed_commit: "b".into(),
            },
            body: "note".into(),
            author: "user".into(),
            at_ms: 0,
        });
        let notes = notes_for_file(&review, "a");
        assert_eq!(notes[0].1, FileReviewNotePlacement::AtFileLevel);
        assert!(!accepted(&review, "a"));
        assert_eq!(
            file_progress(&review, &BTreeSet::from(["a".into()])),
            FileProgress::default()
        );
        review.unidentified_changes = 2;
        assert_eq!(
            whole_progress(&review),
            (
                FileProgress {
                    total: 2,
                    remaining: 2,
                    notes: 0
                },
                false
            )
        );
        let files = TicketFilesAggregate {
            files: vec![entry("dir/a")],
            notes: vec![],
        };
        assert_eq!(folder_progress(&review, &files, "dir"), FileProgress::default());
    }

    #[test]
    fn landed_progress_counts_only_current_changed_paths() {
        let mut review = empty_review();
        let delta = |path: &str| hades::project::ReviewPathDelta {
            path: path.into(),
            source_path: None,
            landings: vec![],
            composed: false,
            combined_pair: None,
        };
        review.paths = vec![delta("src/a.rs"), delta("src/b.sql")];
        review.remaining = vec!["src/b.sql".into()];
        let paths = BTreeSet::from(["src/a.rs".into(), "src/b.sql".into(), "other".into()]);
        assert!(accepted(&review, "src/a.rs"));
        assert!(!accepted(&review, "src/b.sql"));
        assert_eq!(
            file_progress(&review, &paths),
            FileProgress {
                total: 2,
                remaining: 1,
                notes: 0
            }
        );
        let kinds = kind_progress(&review, &paths);
        assert_eq!(kinds[&FileKind::Rust].remaining, 0);
        assert_eq!(kinds[&FileKind::Sql].remaining, 1);
        let files = TicketFilesAggregate {
            files: vec![entry("src/a.rs"), entry("src/b.sql")],
            notes: vec![],
        };
        assert_eq!(folder_progress(&review, &files, "src").remaining, 1);
        assert_eq!(folder_accepted(&review, &files, "src"), 1);
        assert_eq!(file_cues(&review, FilesBasis::Landed, "src/a.rs"), Some((true, 0)));
        assert_eq!(file_cues(&review, FilesBasis::Live, "src/a.rs"), None);
        assert_eq!(file_cues(&review, FilesBasis::Unavailable, "src/a.rs"), None);
    }

    #[test]
    fn batch_uses_exact_last_section_and_file_level_note() {
        use hades::project::{ReviewEntryState, ReviewLandingDelta, ReviewSectionEvidence};
        let mut review = empty_review();
        review.head_commit = Some("head".into());
        review.paths.push(hades::project::ReviewPathDelta {
            path: "a".into(),
            source_path: None,
            composed: false,
            combined_pair: None,
            landings: vec![ReviewLandingDelta {
                stage_number: 1,
                execution_id: "run".into(),
                base_commit: "base".into(),
                landed_commit: "head".into(),
                old_path: "a".into(),
                new_path: "a".into(),
                evidence: ReviewSectionEvidence::Available {
                    old: ReviewEntryState::Absent,
                    new: ReviewEntryState::Absent,
                },
            }],
        });
        let paths = BTreeSet::from(["a".into()]);
        let batch = acceptance_batch(&review, &paths, "note").unwrap();
        assert_eq!(batch.files[0].section.as_deref(), Some("run"));
        assert_eq!(batch.files[0].evidence.landed_commit, "head");
        assert_eq!(batch.note.unwrap().side_line, None);
        assert!(acceptance_batch(&review, &BTreeSet::from(["a".into(), "missing".into()]), "").is_none());
    }
}
