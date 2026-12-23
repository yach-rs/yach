//! Durable human feedback on a ticket's landed files.

use std::path::Path;

use aves::utils::database::connect_database;
use serde::{Deserialize, Serialize};
use turso::{Connection, Row};
use uuid::Uuid;

use super::actor::{Actor, OperationCompletion};
use super::messages::{TicketRequest, TicketRequestPayload, TicketResponse};
use super::my_work::MyWorkCaller;
use crate::project::{
    FileEvidenceAttempt, LiveReviewBasis, ProjectFileNote, ProjectFileNoteReason, ProjectSudoService,
    ReadReviewBasisInput, ReadReviewFileDiffInput, ReviewBasis, ReviewBasisState, ReviewBasisUnavailable,
    ReviewDiffOutcome, ReviewEntryState, ReviewPathDelta, ReviewSectionEvidence,
};
use crate::utils::database::open_local_db;
use tokio::task::JoinSet;

use super::{TicketError, TicketId};

const DRAFT_ACCEPTANCES: &str = include_str!("queries/file_review_draft_acceptances.sql");
const DRAFT_NOTES: &str = include_str!("queries/file_review_draft_notes.sql");
const ACCEPT_UPSERT: &str = include_str!("queries/file_review_accept_upsert.sql");
const NOTE_INSERT: &str = include_str!("queries/file_review_note_insert.sql");
const SUBMIT: &str = include_str!("queries/file_review_submit.sql");
const SUBMITTED_LIST: &str = include_str!("queries/file_review_submitted_list.sql");
const SUBMITTED_NOTES: &str = include_str!("queries/file_review_submitted_notes.sql");
const SUBMITTED_ACCEPTANCES: &str = include_str!("queries/file_review_submitted_acceptances.sql");
const SUBMITTED_REASONS: &str = include_str!("queries/file_review_submitted_reasons.sql");
const SUBMITTED_NOTE_INSERT: &str = include_str!("queries/file_review_submitted_note_insert.sql");
const SUBMITTED_ACCEPTANCE_INSERT: &str = include_str!("queries/file_review_submitted_acceptance_insert.sql");
const SUBMITTED_REASON_INSERT: &str = include_str!("queries/file_review_submitted_reason_insert.sql");
const DRAFT_NOTES_DELETE: &str = include_str!("queries/file_review_draft_notes_delete.sql");

/// The reviewer's independent verdict.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FileReviewVerdict {
    Approve,
    RequestChanges,
    Comment,
}

impl FileReviewVerdict {
    fn key(self) -> &'static str {
        match self {
            Self::Approve => "approve",
            Self::RequestChanges => "request_changes",
            Self::Comment => "comment",
        }
    }
    fn from_key(key: &str) -> Result<Self, TicketError> {
        match key {
            "approve" => Ok(Self::Approve),
            "request_changes" => Ok(Self::RequestChanges),
            "comment" => Ok(Self::Comment),
            _ => Err(TicketError::FileReviewRecordInvalid),
        }
    }
}

/// The side of a diff to which a line belongs.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FileReviewSide {
    New,
    Old,
}

/// Canonical changed file, including its rename source when known.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct FileReviewUnit {
    pub path: String,
    pub source_path: Option<String>,
}

/// A file or a line on an evidenced pair of commits.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub enum FileReviewAnchor {
    File(FileReviewUnit),
    Line {
        unit: FileReviewUnit,
        section: Option<String>,
        side: FileReviewSide,
        line: u32,
        base_commit: String,
        landed_commit: String,
    },
}

/// An authored draft or submitted note.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct FileReviewNote {
    pub anchor: FileReviewAnchor,
    pub body: String,
    pub author: String,
    pub at_ms: i64,
}

/// Acceptance of a file at its last landed commit.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct FileReviewAcceptance {
    pub unit: FileReviewUnit,
    pub after_commit: String,
    pub reviewer: String,
    pub at_ms: i64,
}

/// Coverage frozen at submission.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct FileReviewCoverage {
    pub head_commit: Option<String>,
    pub changed: u32,
    pub accepted: u32,
    pub remaining: u32,
    pub incomplete: Vec<String>,
}

/// Immutable submitted review and its snapshot.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct SubmittedFileReview {
    pub id: Uuid,
    pub reviewer: String,
    pub at_ms: i64,
    pub verdict: FileReviewVerdict,
    pub summary: String,
    pub revision_commit: String,
    pub coverage: FileReviewCoverage,
    pub notes: Vec<FileReviewNote>,
    pub acceptances: Vec<FileReviewAcceptance>,
}

/// Notes pending submission and acceptance history.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct FileReviewDraft {
    pub notes: Vec<FileReviewNote>,
    pub acceptances: Vec<FileReviewAcceptance>,
}

/// All local human feedback for a ticket.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct FileReviewState {
    pub draft: FileReviewDraft,
    pub submitted: Vec<SubmittedFileReview>,
}

/// A task title resolved from its owning ticket stage.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct FileReviewTaskTitle {
    pub task_id: String,
    pub stage_number: u32,
    pub title: String,
}

/// Recorded evidence joined with the user's persisted feedback.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct TicketFileReviewAggregate {
    pub basis_state: ReviewBasisState,
    pub head_commit: Option<String>,
    pub paths: Vec<ReviewPathDelta>,
    pub complete: bool,
    pub notes: Vec<ProjectFileNote>,
    pub unidentified_changes: u32,
    /// False when the evidence reader could not determine a count.
    pub unidentified_count_known: bool,
    pub live: Option<LiveReviewBasis>,
    pub verified_attempt: Option<FileEvidenceAttempt>,
    pub notes_projection: Vec<FileReviewNote>,
    /// Parallel to notes_projection; file-level line anchors refer to an earlier revision.
    pub note_placements: Vec<FileReviewNotePlacement>,
    pub acceptances: Vec<FileReviewAcceptance>,
    pub submitted: Vec<SubmittedFileReview>,
    pub remaining: Vec<String>,
    pub task_titles: Vec<FileReviewTaskTitle>,
}

pub(super) fn compose_review(
    basis_state: ReviewBasisState,
    live: Option<LiveReviewBasis>,
    verified_attempt: Option<FileEvidenceAttempt>,
    state: FileReviewState,
    task_titles: Vec<FileReviewTaskTitle>,
) -> TicketFileReviewAggregate {
    let basis = match &basis_state {
        ReviewBasisState::Landed(basis) => Some(basis),
        _ => None,
    };
    let notes_projection: Vec<_> = state
        .submitted
        .iter()
        .flat_map(|review| review.notes.iter())
        .chain(state.draft.notes.iter())
        .cloned()
        .collect();
    let note_placements = notes_projection
        .iter()
        .map(|note| {
            basis.map_or(FileReviewNotePlacement::AtFileLevel, |basis| {
                note_placement(note, basis)
            })
        })
        .collect();
    let mut remaining = basis.map_or_else(Vec::new, |basis| remaining_paths(basis, &state));
    remaining.sort();
    remaining.dedup();
    TicketFileReviewAggregate {
        head_commit: basis.and_then(|basis| basis.head_commit.clone()),
        paths: basis.map_or_else(Vec::new, |basis| basis.paths.clone()),
        complete: basis.is_some_and(|basis| basis.complete),
        notes: basis.map_or_else(Vec::new, |basis| basis.notes.clone()),
        unidentified_changes: basis
            .and_then(|basis| basis.unidentified_changes)
            .map_or(0, |count| u32::try_from(count).unwrap_or(u32::MAX)),
        unidentified_count_known: basis.is_some_and(|basis| basis.unidentified_changes.is_some()),
        basis_state,
        live,
        verified_attempt,
        notes_projection,
        note_placements,
        acceptances: state.draft.acceptances,
        submitted: state.submitted,
        remaining,
        task_titles,
    }
}

/// Commit pair shown by the client.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct FileReviewEvidence {
    pub base_commit: String,
    pub landed_commit: String,
}
/// A file and the section displayed to the user.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct FileReviewBatchFile {
    pub unit: FileReviewUnit,
    pub section: Option<String>,
    pub evidence: FileReviewEvidence,
}
/// Optional note attached to each selected file.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct FileReviewNoteDraft {
    pub side_line: Option<(FileReviewSide, u32)>,
    pub body: String,
}
/// A single atomic review action.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct FileReviewBatch {
    pub seen_head: String,
    pub files: Vec<FileReviewBatchFile>,
    pub note: Option<FileReviewNoteDraft>,
}
/// A stale action returns the newly read basis without writing.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub enum FileReviewWriteOutcome {
    Applied,
    Stale { basis: ReviewBasisState },
}

static REVIEW_WRITES: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
const TICKET_PROJECT: &str = include_str!("queries/ticket_project.sql");
/// The machine key used by GateIdentity::User for the local user.
pub const LOCAL_USER_KEY: &str = "user";

enum IncompleteReason {
    File(ProjectFileNoteReason),
    Basis(ReviewBasisUnavailable),
}

fn incomplete_reason_key(reason: IncompleteReason) -> &'static str {
    match reason {
        IncompleteReason::File(reason) => match reason {
            ProjectFileNoteReason::MissingObject => "missing_object",
            ProjectFileNoteReason::BaseUnresolved => "base_unresolved",
            ProjectFileNoteReason::RecordUnreadable => "record_unreadable",
            ProjectFileNoteReason::UnsupportedRoot => "unsupported_root",
            ProjectFileNoteReason::BrokenChain => "broken_chain",
            ProjectFileNoteReason::UnboundRecord => "unbound_record",
            ProjectFileNoteReason::AssociationAbsent => "association_absent",
            ProjectFileNoteReason::AttemptBound => "attempt_bound",
            ProjectFileNoteReason::CommitBound => "commit_bound",
            ProjectFileNoteReason::TreeBound => "tree_bound",
            ProjectFileNoteReason::PathBound => "path_bound",
            ProjectFileNoteReason::TimeBound => "time_bound",
            ProjectFileNoteReason::NoLocalRecord => "no_local_record",
        },
        IncompleteReason::Basis(reason) => match reason {
            ReviewBasisUnavailable::NoAcceptedLanding => "no_accepted_landing",
            ReviewBasisUnavailable::UnreadableLandingRecord => "unreadable_landing_record",
            ReviewBasisUnavailable::UnresolvedBase => "unresolved_base",
            ReviewBasisUnavailable::MissingObject => "missing_object",
            ReviewBasisUnavailable::UnresolvedChronology => "unresolved_chronology",
            ReviewBasisUnavailable::UnboundAttempt => "unbound_attempt",
            ReviewBasisUnavailable::TimeBound => "time_bound",
            ReviewBasisUnavailable::AttemptBound => "attempt_bound",
            ReviewBasisUnavailable::UnsupportedRoot => "unsupported_root",
        },
    }
}

impl Actor {
    pub(super) fn start_file_review(&self, request: TicketRequest, operations: &mut JoinSet<OperationCompletion>) {
        let config = self.config_dir.clone();
        let project = self.project.clone();
        operations.spawn(async move {
            let result = async {
                if let TicketRequestPayload::AttributedMyFileReviews { caller } = &request.payload {
                    let reviews = match caller {
                        MyWorkCaller::Phase { ticket_id, .. } => read(&config, ticket_id).await?.submitted,
                        MyWorkCaller::Unassigned(_) => Vec::new(),
                    };
                    return Ok(TicketResponse::FileReviewsFound { reviews });
                }
                let _guard = REVIEW_WRITES.lock().await;
                let (ticket, head) = match &request.payload {
                    TicketRequestPayload::SetFileReviewAcceptance { ticket_id, batch }
                    | TicketRequestPayload::AddFileReviewNote { ticket_id, batch } => (ticket_id, &batch.seen_head),
                    TicketRequestPayload::SubmitFileReview {
                        ticket_id, seen_head, ..
                    } => (ticket_id, seen_head),
                    _ => unreachable!(),
                };
                let db = open_local_db(&config).await?;
                let connection = connect_database(&db).await?;
                let mut rows = connection
                    .query(TICKET_PROJECT, (ticket.0.as_str(),))
                    .await?;
                let project_id: String = rows.next().await?.ok_or(TicketError::NotFound)?.get(0)?;
                drop(rows);
                drop(connection);
                let service = project.get().ok_or(TicketError::ProjectNotFound)?;
                let basis = service
                    .read_review_basis(ReadReviewBasisInput {
                        ticket_id: ticket.clone(),
                        project_id: project_id.clone(),
                        attempts: Vec::new(),
                    })
                    .await
                    .map_err(|e| TicketError::ProjectValidation(Box::new(e)))?
                    .basis;
                let ReviewBasisState::Landed(landed) = &basis else {
                    return Ok(TicketResponse::FileReviewWritten {
                        outcome: FileReviewWriteOutcome::Stale { basis },
                    });
                };
                if landed.head_commit.as_ref() != Some(head) {
                    return Ok(TicketResponse::FileReviewWritten {
                        outcome: FileReviewWriteOutcome::Stale { basis },
                    });
                }
                let identity = LOCAL_USER_KEY.to_owned();
                let at_ms = chrono::Utc::now().timestamp_millis();
                let outcome = match &request.payload {
                    TicketRequestPayload::SetFileReviewAcceptance { batch, .. } => {
                        write_batch(
                            BatchEnvironment {
                                data: &config,
                                project: service.as_ref(),
                                ticket,
                                project_id: &project_id,
                            },
                            &basis,
                            batch,
                            &identity,
                            at_ms,
                            true,
                        )
                        .await?
                    }
                    TicketRequestPayload::AddFileReviewNote { batch, .. } => {
                        if batch.note.is_none() || batch.files.len() != 1 {
                            return Err(TicketError::FileReviewSubmissionInvalid);
                        }
                        write_batch(
                            BatchEnvironment {
                                data: &config,
                                project: service.as_ref(),
                                ticket,
                                project_id: &project_id,
                            },
                            &basis,
                            batch,
                            &identity,
                            at_ms,
                            false,
                        )
                        .await?
                    }
                    TicketRequestPayload::SubmitFileReview { summary, verdict, .. } => {
                        let state = read(&config, ticket).await?;
                        let current = service
                            .read_review_basis(ReadReviewBasisInput {
                                ticket_id: ticket.clone(),
                                project_id: project_id.clone(),
                                attempts: Vec::new(),
                            })
                            .await
                            .map_err(|e| TicketError::ProjectValidation(Box::new(e)))?
                            .basis;
                        if current != basis {
                            return Ok(TicketResponse::FileReviewWritten {
                                outcome: FileReviewWriteOutcome::Stale { basis: current },
                            });
                        }
                        let remaining = remaining_paths(landed, &state).len();
                        let changed = landed.paths.len();
                        let mut incomplete = Vec::new();
                        for note in &landed.notes {
                            incomplete.push(incomplete_reason_key(IncompleteReason::File(note.reason)).to_owned());
                        }
                        if let Some(reason) = landed.head_unavailable {
                            incomplete.push(incomplete_reason_key(IncompleteReason::Basis(reason)).to_owned());
                        }
                        for path in &landed.paths {
                            for section in &path.landings {
                                if let ReviewSectionEvidence::Unavailable(reason) = section.evidence {
                                    incomplete.push(incomplete_reason_key(IncompleteReason::Basis(reason)).to_owned());
                                }
                            }
                        }
                        if landed.unidentified_changes.is_some_and(|count| count > 0) {
                            incomplete.push("unidentified_changes".to_owned());
                        }
                        incomplete.sort();
                        incomplete.dedup();
                        let coverage = FileReviewCoverage {
                            head_commit: Some(head.clone()),
                            changed: u32::try_from(changed).map_err(|_| TicketError::FileReviewSubmissionInvalid)?,
                            accepted: u32::try_from(changed - remaining)
                                .map_err(|_| TicketError::FileReviewSubmissionInvalid)?,
                            remaining: u32::try_from(remaining)
                                .map_err(|_| TicketError::FileReviewSubmissionInvalid)?,
                            incomplete,
                        };
                        let review = SubmittedFileReview {
                            id: Uuid::new_v4(),
                            reviewer: identity,
                            at_ms,
                            verdict: *verdict,
                            summary: summary.clone(),
                            revision_commit: head.clone(),
                            coverage,
                            notes: state.draft.notes,
                            acceptances: state.draft.acceptances,
                        };
                        submit(&config, ticket, &review).await?;
                        FileReviewWriteOutcome::Applied
                    }
                    _ => unreachable!(),
                };
                Ok(TicketResponse::FileReviewWritten { outcome })
            }
            .await;
            let _ = request.reply_to.send(result);
            OperationCompletion::Complete
        });
    }
}

struct BatchEnvironment<'a> {
    data: &'a Path,
    project: &'a dyn ProjectSudoService,
    ticket: &'a TicketId,
    project_id: &'a str,
}

async fn write_batch(
    BatchEnvironment {
        data,
        project,
        ticket,
        project_id,
    }: BatchEnvironment<'_>,
    basis: &ReviewBasisState,
    batch: &FileReviewBatch,
    user: &str,
    at_ms: i64,
    accept: bool,
) -> Result<FileReviewWriteOutcome, TicketError> {
    let ReviewBasisState::Landed(landed) = basis else {
        return Ok(FileReviewWriteOutcome::Stale { basis: basis.clone() });
    };
    if batch.files.is_empty() {
        return Err(TicketError::FileReviewSubmissionInvalid);
    }
    let mut acceptances = Vec::new();
    let mut notes = Vec::new();
    for file in &batch.files {
        let Some(delta) = landed
            .paths
            .iter()
            .find(|delta| delta.path == file.unit.path && delta.source_path == file.unit.source_path)
        else {
            return Ok(FileReviewWriteOutcome::Stale { basis: basis.clone() });
        };
        let pair_matches = match &file.section {
            Some(section) if !delta.composed => delta.landings.iter().any(|landing| {
                &landing.execution_id == section
                    && landing.base_commit == file.evidence.base_commit
                    && landing.landed_commit == file.evidence.landed_commit
                    && matches!(landing.evidence, ReviewSectionEvidence::Available { .. })
            }),
            None if delta.composed => delta.combined_pair.as_ref().is_some_and(|pair| {
                pair.base_commit == file.evidence.base_commit && pair.landed_commit == file.evidence.landed_commit
            }),
            _ => false,
        };
        let Some(last) = delta.landings.last() else {
            return Ok(FileReviewWriteOutcome::Stale { basis: basis.clone() });
        };
        if !pair_matches || (accept && last.landed_commit != file.evidence.landed_commit) {
            return Ok(FileReviewWriteOutcome::Stale { basis: basis.clone() });
        }
        if accept {
            acceptances.push(FileReviewAcceptance {
                unit: file.unit.clone(),
                after_commit: last.landed_commit.clone(),
                reviewer: user.to_owned(),
                at_ms,
            });
        }
        if let Some(note) = &batch.note {
            let anchor = if let Some((side, line)) = note.side_line {
                let outcome = project
                    .read_review_file_diff(ReadReviewFileDiffInput {
                        ticket_id: ticket.clone(),
                        project_id: project_id.to_owned(),
                        path: file.unit.path.clone(),
                        base_commit: file.evidence.base_commit.clone(),
                        landed_commit: file.evidence.landed_commit.clone(),
                        running: None,
                    })
                    .await
                    .map_err(|e| TicketError::ProjectValidation(Box::new(e)))?
                    .outcome;
                let exists = matches!(outcome, ReviewDiffOutcome::Diff(diff) if diff.sections.iter().flat_map(|s| &s.hunks).flat_map(|h| &h.lines).any(|l| match side { FileReviewSide::Old => l.old_line == Some(line), FileReviewSide::New => l.new_line == Some(line) }));
                if !exists {
                    let current = project
                        .read_review_basis(ReadReviewBasisInput {
                            ticket_id: ticket.clone(),
                            project_id: project_id.to_owned(),
                            attempts: Vec::new(),
                        })
                        .await
                        .map_err(|e| TicketError::ProjectValidation(Box::new(e)))?
                        .basis;
                    return Ok(FileReviewWriteOutcome::Stale { basis: current });
                }
                FileReviewAnchor::Line {
                    unit: file.unit.clone(),
                    section: file.section.clone(),
                    side,
                    line,
                    base_commit: file.evidence.base_commit.clone(),
                    landed_commit: file.evidence.landed_commit.clone(),
                }
            } else {
                FileReviewAnchor::File(file.unit.clone())
            };
            notes.push(FileReviewNote {
                anchor,
                body: note.body.clone(),
                author: user.to_owned(),
                at_ms,
            });
        }
    }
    let current = project
        .read_review_basis(ReadReviewBasisInput {
            ticket_id: ticket.clone(),
            project_id: project_id.to_owned(),
            attempts: Vec::new(),
        })
        .await
        .map_err(|e| TicketError::ProjectValidation(Box::new(e)))?
        .basis;
    if &current != basis {
        return Ok(FileReviewWriteOutcome::Stale { basis: current });
    }
    let db = open_local_db(data).await?;
    let mut connection = connect_database(&db).await?;
    let transaction = connection.transaction().await?;
    for acceptance in &acceptances {
        insert_acceptance(&transaction, ACCEPT_UPSERT, &ticket.0, acceptance).await?;
    }
    for note in &notes {
        insert_note(&transaction, &ticket.0, note, false).await?;
    }
    transaction.commit().await?;
    Ok(FileReviewWriteOutcome::Applied)
}

/// Whether the original line remains provable.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub enum FileReviewNotePlacement {
    OnLine,
    AtFileLevel,
}

/// Return identified paths whose current landed commit has not been accepted.
pub fn remaining_paths(basis: &ReviewBasis, state: &FileReviewState) -> Vec<String> {
    basis
        .paths
        .iter()
        .filter(|delta| {
            !delta.landings.last().is_some_and(|last| {
                state
                    .draft
                    .acceptances
                    .iter()
                    .any(|a| a.unit.path == delta.path && a.after_commit == last.landed_commit)
            })
        })
        .map(|delta| delta.path.clone())
        .collect()
}

fn side_state(delta: &ReviewPathDelta, commit: &str, side: FileReviewSide) -> Option<ReviewEntryState> {
    delta.landings.iter().find_map(|landing| {
        let ReviewSectionEvidence::Available { old, new } = &landing.evidence else {
            return None;
        };
        match side {
            FileReviewSide::Old if landing.base_commit == commit => Some(old.clone()),
            FileReviewSide::New if landing.landed_commit == commit => Some(new.clone()),
            _ => None,
        }
    })
}

/// Place a note only when both its original and current side identities are proven.
pub fn note_placement(note: &FileReviewNote, basis: &ReviewBasis) -> FileReviewNotePlacement {
    let FileReviewAnchor::Line {
        unit,
        section,
        side,
        base_commit,
        landed_commit,
        ..
    } = &note.anchor
    else {
        return FileReviewNotePlacement::AtFileLevel;
    };
    let Some(delta) = basis.paths.iter().find(|delta| delta.path == unit.path) else {
        return FileReviewNotePlacement::AtFileLevel;
    };
    let original = match side {
        FileReviewSide::Old => base_commit,
        FileReviewSide::New => landed_commit,
    };
    if let Some(section) = section {
        let original_section = delta.landings.iter().any(|landing| {
            &landing.execution_id == section
                && &landing.base_commit == base_commit
                && &landing.landed_commit == landed_commit
                && matches!(landing.evidence, ReviewSectionEvidence::Available { .. })
        });
        if !original_section {
            return FileReviewNotePlacement::AtFileLevel;
        }
    }
    let current = match section {
        Some(section) if !delta.composed => delta
            .landings
            .iter()
            .find(|landing| &landing.execution_id == section)
            .map(|landing| match side {
                FileReviewSide::Old => &landing.base_commit,
                FileReviewSide::New => &landing.landed_commit,
            }),
        None if delta.composed => delta.combined_pair.as_ref().map(|pair| match side {
            FileReviewSide::Old => &pair.base_commit,
            FileReviewSide::New => &pair.landed_commit,
        }),
        _ => None,
    };
    let original_state = side_state(delta, original, *side);
    if original_state.is_some() && current.and_then(|commit| side_state(delta, commit, *side)) == original_state {
        FileReviewNotePlacement::OnLine
    } else {
        FileReviewNotePlacement::AtFileLevel
    }
}

fn note_from_row(row: &Row) -> Result<FileReviewNote, TicketError> {
    let unit = FileReviewUnit {
        path: row.get(1)?,
        source_path: row.get(2)?,
    };
    let anchor = match row.get::<String>(3)?.as_str() {
        "file" => FileReviewAnchor::File(unit),
        "line" => FileReviewAnchor::Line {
            unit,
            section: row.get(4)?,
            side: match row.get::<String>(5)?.as_str() {
                "old" => FileReviewSide::Old,
                "new" => FileReviewSide::New,
                _ => return Err(TicketError::FileReviewRecordInvalid),
            },
            line: u32::try_from(row.get::<i64>(6)?).map_err(|_| TicketError::FileReviewRecordInvalid)?,
            base_commit: row.get(7)?,
            landed_commit: row.get(8)?,
        },
        _ => return Err(TicketError::FileReviewRecordInvalid),
    };
    Ok(FileReviewNote {
        anchor,
        body: row.get(9)?,
        author: row.get(10)?,
        at_ms: row.get(11)?,
    })
}

fn acceptance_from_row(row: &Row) -> Result<FileReviewAcceptance, TicketError> {
    Ok(FileReviewAcceptance {
        unit: FileReviewUnit {
            path: row.get(0)?,
            source_path: row.get(1)?,
        },
        after_commit: row.get(2)?,
        reviewer: row.get(3)?,
        at_ms: row.get(4)?,
    })
}

async fn draft(connection: &Connection, ticket: &TicketId) -> Result<FileReviewDraft, TicketError> {
    let mut notes = Vec::new();
    let mut rows = connection.query(DRAFT_NOTES, (ticket.0.as_str(),)).await?;
    while let Some(row) = rows.next().await? {
        notes.push(note_from_row(&row)?);
    }
    drop(rows);
    let mut acceptances = Vec::new();
    let mut rows = connection
        .query(DRAFT_ACCEPTANCES, (ticket.0.as_str(),))
        .await?;
    while let Some(row) = rows.next().await? {
        acceptances.push(acceptance_from_row(&row)?);
    }
    Ok(FileReviewDraft { notes, acceptances })
}

/// Load a ticket's draft and immutable submissions.
pub async fn read(data_dir: &Path, ticket: &TicketId) -> Result<FileReviewState, TicketError> {
    let db = open_local_db(data_dir).await?;
    let mut connection = connect_database(&db).await?;
    let transaction = connection.transaction().await?;
    let draft = draft(&transaction, ticket).await?;
    let mut rows = transaction
        .query(SUBMITTED_LIST, (ticket.0.as_str(),))
        .await?;
    let mut submitted = Vec::new();
    while let Some(row) = rows.next().await? {
        let id: String = row.get(0)?;
        let revision: String = row.get(5)?;
        let mut notes = Vec::new();
        let mut children = transaction
            .query(SUBMITTED_NOTES, (id.as_str(), ticket.0.as_str()))
            .await?;
        while let Some(child) = children.next().await? {
            notes.push(note_from_row(&child)?);
        }
        drop(children);
        let mut acceptances = Vec::new();
        let mut children = transaction
            .query(SUBMITTED_ACCEPTANCES, (id.as_str(), ticket.0.as_str()))
            .await?;
        while let Some(child) = children.next().await? {
            acceptances.push(acceptance_from_row(&child)?);
        }
        drop(children);
        let mut incomplete = Vec::new();
        let mut children = transaction
            .query(SUBMITTED_REASONS, (id.as_str(), ticket.0.as_str()))
            .await?;
        while let Some(child) = children.next().await? {
            incomplete.push(child.get(0)?);
        }
        submitted.push(SubmittedFileReview {
            id: Uuid::parse_str(&id).map_err(|_| TicketError::FileReviewRecordInvalid)?,
            reviewer: row.get(1)?,
            at_ms: row.get(2)?,
            verdict: FileReviewVerdict::from_key(&row.get::<String>(3)?)?,
            summary: row.get(4)?,
            revision_commit: revision.clone(),
            coverage: FileReviewCoverage {
                head_commit: Some(revision),
                changed: u32::try_from(row.get::<i64>(6)?).map_err(|_| TicketError::FileReviewRecordInvalid)?,
                accepted: u32::try_from(row.get::<i64>(7)?).map_err(|_| TicketError::FileReviewRecordInvalid)?,
                remaining: u32::try_from(row.get::<i64>(8)?).map_err(|_| TicketError::FileReviewRecordInvalid)?,
                incomplete,
            },
            notes,
            acceptances,
        });
    }
    drop(rows);
    transaction.commit().await?;
    Ok(FileReviewState { draft, submitted })
}

async fn insert_note(
    connection: &Connection,
    owner: &str,
    note: &FileReviewNote,
    submitted: bool,
) -> Result<(), TicketError> {
    let (unit, kind, section, side, line, old, new) = match &note.anchor {
        FileReviewAnchor::File(unit) => (unit, "file", None, None, None, None, None),
        FileReviewAnchor::Line {
            unit,
            section,
            side,
            line,
            base_commit,
            landed_commit,
        } => (
            unit,
            "line",
            section.as_deref(),
            Some(match side {
                FileReviewSide::New => "new",
                FileReviewSide::Old => "old",
            }),
            Some(i64::from(*line)),
            Some(base_commit.as_str()),
            Some(landed_commit.as_str()),
        ),
    };
    let id = Uuid::new_v4().to_string();
    let (query, first, second) = if submitted {
        (SUBMITTED_NOTE_INSERT, owner, id.as_str())
    } else {
        (NOTE_INSERT, id.as_str(), owner)
    };
    connection
        .execute(
            query,
            turso::params![
                first,
                second,
                unit.path.clone(),
                unit.source_path.clone(),
                kind,
                section,
                side,
                line,
                old,
                new,
                note.body.clone(),
                note.author.clone(),
                note.at_ms
            ],
        )
        .await?;
    Ok(())
}

async fn insert_acceptance(
    connection: &Connection,
    query: &str,
    owner: &str,
    acceptance: &FileReviewAcceptance,
) -> Result<(), TicketError> {
    connection
        .execute(
            query,
            turso::params![
                owner,
                acceptance.unit.path.clone(),
                acceptance.unit.source_path.clone(),
                acceptance.after_commit.clone(),
                acceptance.reviewer.clone(),
                acceptance.at_ms
            ],
        )
        .await?;
    Ok(())
}

/// Append one note to the working draft.
pub async fn add_note(data_dir: &Path, ticket: &TicketId, note: &FileReviewNote) -> Result<(), TicketError> {
    let db = open_local_db(data_dir).await?;
    let mut connection = connect_database(&db).await?;
    let transaction = connection.transaction().await?;
    insert_note(&transaction, &ticket.0, note, false).await?;
    transaction.commit().await?;
    Ok(())
}

/// Atomically accept a set of evidenced paths, preserving older acceptances.
pub async fn accept(
    data_dir: &Path,
    ticket: &TicketId,
    acceptances: &[FileReviewAcceptance],
) -> Result<(), TicketError> {
    let db = open_local_db(data_dir).await?;
    let mut connection = connect_database(&db).await?;
    let transaction = connection.transaction().await?;
    for acceptance in acceptances {
        insert_acceptance(&transaction, ACCEPT_UPSERT, &ticket.0, acceptance).await?;
    }
    transaction.commit().await?;
    Ok(())
}

/// Freeze the current draft and coverage in one transaction; acceptances remain in the next draft.
pub async fn submit(data_dir: &Path, ticket: &TicketId, review: &SubmittedFileReview) -> Result<(), TicketError> {
    if review.coverage.head_commit.as_deref() != Some(review.revision_commit.as_str()) {
        return Err(TicketError::FileReviewSubmissionInvalid);
    }
    let db = open_local_db(data_dir).await?;
    let mut connection = connect_database(&db).await?;
    let transaction = connection.transaction().await?;
    let current = draft(&transaction, ticket).await?;
    let id = review.id.to_string();
    transaction
        .execute(
            SUBMIT,
            turso::params![
                id.clone(),
                ticket.0.clone(),
                review.reviewer.clone(),
                review.at_ms,
                review.verdict.key(),
                review.summary.clone(),
                review.revision_commit.clone(),
                i64::from(review.coverage.changed),
                i64::from(review.coverage.accepted),
                i64::from(review.coverage.remaining)
            ],
        )
        .await?;
    for note in &current.notes {
        insert_note(&transaction, &id, note, true).await?;
    }
    for acceptance in &current.acceptances {
        insert_acceptance(&transaction, SUBMITTED_ACCEPTANCE_INSERT, &id, acceptance).await?;
    }
    for reason in &review.coverage.incomplete {
        transaction
            .execute(SUBMITTED_REASON_INSERT, (id.as_str(), reason.as_str()))
            .await?;
    }
    transaction
        .execute(DRAFT_NOTES_DELETE, (ticket.0.as_str(),))
        .await?;
    transaction.commit().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::{ReviewCommitPair, ReviewEntryKind, ReviewLandingDelta};

    #[test]
    fn incomplete_reasons_use_stable_machine_keys() {
        assert_eq!(
            incomplete_reason_key(IncompleteReason::File(ProjectFileNoteReason::BaseUnresolved)),
            "base_unresolved"
        );
        assert_eq!(
            incomplete_reason_key(IncompleteReason::File(ProjectFileNoteReason::MissingObject)),
            "missing_object"
        );
        assert_eq!(
            incomplete_reason_key(IncompleteReason::Basis(ReviewBasisUnavailable::MissingObject)),
            "missing_object"
        );
        assert_eq!(
            incomplete_reason_key(IncompleteReason::Basis(ReviewBasisUnavailable::UnresolvedChronology)),
            "unresolved_chronology"
        );
    }

    fn blob(value: &str) -> ReviewEntryState {
        ReviewEntryState::Present {
            blob: value.into(),
            kind: ReviewEntryKind::Blob,
        }
    }

    fn basis() -> ReviewBasis {
        ReviewBasis {
            landings: vec![],
            head_commit: Some("c2".into()),
            head_unavailable: None,
            complete: false,
            notes: vec![],
            unidentified_changes: Some(1),
            paths: vec![ReviewPathDelta {
                path: "new".into(),
                source_path: Some("old".into()),
                composed: true,
                combined_pair: Some(ReviewCommitPair {
                    base_commit: "c0".into(),
                    landed_commit: "c2".into(),
                }),
                landings: vec![
                    ReviewLandingDelta {
                        stage_number: 1,
                        execution_id: "a".into(),
                        base_commit: "c0".into(),
                        landed_commit: "c1".into(),
                        old_path: "old".into(),
                        new_path: "new".into(),
                        evidence: ReviewSectionEvidence::Available {
                            old: blob("old"),
                            new: blob("same"),
                        },
                    },
                    ReviewLandingDelta {
                        stage_number: 2,
                        execution_id: "b".into(),
                        base_commit: "c1".into(),
                        landed_commit: "c2".into(),
                        old_path: "new".into(),
                        new_path: "new".into(),
                        evidence: ReviewSectionEvidence::Available {
                            old: blob("same"),
                            new: blob("same"),
                        },
                    },
                ],
            }],
        }
    }

    fn acceptance(commit: &str) -> FileReviewAcceptance {
        FileReviewAcceptance {
            unit: FileReviewUnit {
                path: "new".into(),
                source_path: Some("old".into()),
            },
            after_commit: commit.into(),
            reviewer: "reviewer".into(),
            at_ms: 1,
        }
    }

    fn note(section: Option<&str>, side: FileReviewSide) -> FileReviewNote {
        FileReviewNote {
            anchor: FileReviewAnchor::Line {
                unit: acceptance("c1").unit,
                section: section.map(str::to_owned),
                side,
                line: 3,
                base_commit: "c0".into(),
                landed_commit: "c1".into(),
            },
            body: "note".into(),
            author: "reviewer".into(),
            at_ms: 1,
        }
    }

    #[test]
    fn acceptance_tracks_last_landing_without_discarding_history() {
        let mut state = FileReviewState::default();
        state.draft.acceptances.push(acceptance("c1"));
        assert_eq!(remaining_paths(&basis(), &state), ["new"]);
        state.draft.acceptances.push(acceptance("c2"));
        assert!(remaining_paths(&basis(), &state).is_empty());
        assert_eq!(state.draft.acceptances.len(), 2);
    }

    #[test]
    fn projection_keeps_submitted_and_draft_notes_and_deduplicates_paths() {
        let mut evidence = basis();
        evidence.paths.push(evidence.paths[0].clone());
        let submitted_note = note(None, FileReviewSide::New);
        let mut draft_note = submitted_note.clone();
        draft_note.body = "draft".into();
        let state = FileReviewState {
            draft: FileReviewDraft {
                notes: vec![draft_note.clone()],
                acceptances: vec![],
            },
            submitted: vec![SubmittedFileReview {
                id: Uuid::nil(),
                reviewer: "reviewer".into(),
                at_ms: 1,
                verdict: FileReviewVerdict::Comment,
                summary: String::new(),
                revision_commit: "c1".into(),
                coverage: FileReviewCoverage {
                    head_commit: Some("c1".into()),
                    changed: 1,
                    accepted: 0,
                    remaining: 1,
                    incomplete: vec![],
                },
                notes: vec![submitted_note.clone()],
                acceptances: vec![],
            }],
        };
        let result = compose_review(ReviewBasisState::Landed(evidence), None, None, state, vec![]);
        assert_eq!(result.notes_projection, vec![submitted_note, draft_note]);
        assert_eq!(result.note_placements, vec![FileReviewNotePlacement::OnLine; 2]);
        assert_eq!(result.remaining, vec!["new"]);
    }

    #[test]
    fn composed_line_retains_only_proven_identical_side() {
        let mut evidence = basis();
        assert_eq!(
            note_placement(&note(None, FileReviewSide::New), &evidence),
            FileReviewNotePlacement::OnLine
        );
        if let ReviewSectionEvidence::Available { new, .. } = &mut evidence.paths[0].landings[1].evidence {
            *new = blob("changed");
        }
        assert_eq!(
            note_placement(&note(None, FileReviewSide::New), &evidence),
            FileReviewNotePlacement::AtFileLevel
        );
        assert_eq!(
            note_placement(&note(None, FileReviewSide::Old), &evidence),
            FileReviewNotePlacement::OnLine
        );
    }

    #[test]
    fn section_notes_never_move_to_combined_and_missing_evidence_is_not_guessed() {
        let mut evidence = basis();
        assert_eq!(
            note_placement(&note(Some("a"), FileReviewSide::New), &evidence),
            FileReviewNotePlacement::AtFileLevel
        );
        evidence.paths[0].composed = false;
        assert_eq!(
            note_placement(&note(Some("a"), FileReviewSide::New), &evidence),
            FileReviewNotePlacement::OnLine
        );
        assert_eq!(
            note_placement(&note(Some("missing"), FileReviewSide::New), &evidence),
            FileReviewNotePlacement::AtFileLevel
        );
        evidence.paths[0].landings[0].evidence =
            ReviewSectionEvidence::Unavailable(crate::project::ReviewBasisUnavailable::MissingObject);
        assert_eq!(
            note_placement(&note(Some("a"), FileReviewSide::New), &evidence),
            FileReviewNotePlacement::AtFileLevel
        );
    }

    #[test]
    fn verdicts_have_only_stable_keys() {
        assert_eq!(FileReviewVerdict::Approve.key(), "approve");
        assert_eq!(FileReviewVerdict::RequestChanges.key(), "request_changes");
        assert_eq!(FileReviewVerdict::Comment.key(), "comment");
        assert!(matches!(
            FileReviewVerdict::from_key("other"),
            Err(TicketError::FileReviewRecordInvalid)
        ));
    }

    #[tokio::test]
    async fn mismatched_submission_returns_its_own_error_before_opening_storage() {
        let review = SubmittedFileReview {
            id: Uuid::nil(),
            reviewer: "reviewer".into(),
            at_ms: 1,
            verdict: FileReviewVerdict::Comment,
            summary: String::new(),
            revision_commit: "revision".into(),
            coverage: FileReviewCoverage {
                head_commit: Some("other".into()),
                changed: 0,
                accepted: 0,
                remaining: 0,
                incomplete: vec![],
            },
            notes: vec![],
            acceptances: vec![],
        };
        assert!(matches!(
            submit(Path::new("unused"), &TicketId("ticket".into()), &review).await,
            Err(TicketError::FileReviewSubmissionInvalid)
        ));
    }
}
