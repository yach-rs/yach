//! Local records and the versioned handoff for received-file feedback.

mod patch;

pub use patch::{
    ReceivedFileDiff, ReceivedFileSection, ReceivedFileSectionContent, ReceivedPathEntry, received_change_paths,
    received_file_diff,
};
use patch::{ReceivedPatchContent, ReceivedPatchSection, received_sections};

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;

use arrow::array::{ArrayRef, BinaryArray, Int64Array, StringArray};
use arrow::datatypes::{DataType, Field, Metadata, Schema};
use arrow::record_batch::RecordBatch;
use aves::bus::BusRpcContext;
use aves::coordination::{BlobHash, DomainId, MachineId, RecordHash};
use aves::machine::ContentRoot;
use aves::machine::messages::{
    ImportContentInput, ReadMachineStatusInput, dispatch_import_content, dispatch_read_machine_status,
};
use aves::utils::database::connect_database;
use parquet::arrow::ArrowWriter;
use parquet::basic::{Compression, ZstdLevel};
use parquet::file::properties::WriterProperties;
use serde::{Deserialize, Serialize};
use turso::{Connection, Row, transaction::TransactionBehavior};
use uuid::Uuid;

use super::ProjectError;
use super::delegation::client::DelegationPeer;
use super::messages::ProjectBroadcast;
use super::received_changes::open_bound;
use super::share_coverage::covered_users;
use super::shared_records::read_binding;
use super::sharing_work::coordination_error;
use super::workspace::YachWorkspaceHook;
use crate::coordination::{
    ChangeRegistered, EnvelopeRef, GetMemberAuthorityInput, ListChangesInput, ListMembersInput, ListShareGrantsInput,
    ShareScope, dispatch_get_member_authority, dispatch_list_changes, dispatch_list_members,
    dispatch_list_share_grants,
};
use crate::ticket::archive_artifact::collaborator::CollaboratorArtifact;
use crate::ticket::{FileReviewCoverage, FileReviewVerdict};
use crate::user::{GetUserPublicIdentityInput, dispatch_get_user_public_identity};
use crate::utils::database::open_local_db;

const DRAFT_ACCEPTANCES: &str = include_str!("queries/received_review_draft_get.sql");
const DRAFT_NOTES: &str = include_str!("queries/received_review_draft_notes.sql");
const ACCEPT: &str = include_str!("queries/received_review_accept_upsert.sql");
const NOTE: &str = include_str!("queries/received_review_note_insert.sql");
const SUBMIT: &str = include_str!("queries/received_review_submit.sql");
const FREEZE_NOTES: &str = include_str!("queries/received_review_freeze_notes.sql");
const FREEZE_ACCEPTANCES: &str = include_str!("queries/received_review_freeze_acceptances.sql");
const FREEZE_REASON: &str = include_str!("queries/received_review_freeze_reason.sql");
const CLEAR_NOTES: &str = include_str!("queries/received_review_clear_notes.sql");
const RESERVE: &str = include_str!("queries/received_review_registration_insert.sql");
const REGISTRATION: &str = include_str!("queries/received_review_registration_get.sql");
const REGISTRATION_FOR_REVIEW: &str = include_str!("queries/received_review_registration_for_review.sql");
const REGISTRATIONS_LIST: &str = include_str!("queries/received_review_registrations_list.sql");
const SUBMITTED_LIST: &str = include_str!("queries/received_review_submitted_list.sql");
const SUBMITTED_NOTES: &str = include_str!("queries/received_review_submitted_notes.sql");
const SUBMITTED_ACCEPTANCES: &str = include_str!("queries/received_review_submitted_acceptances.sql");
const SUBMITTED_REASONS: &str = include_str!("queries/received_review_submitted_reasons.sql");

// Serialize submission attempts through freezing and registration preparation.
static SUBMISSION_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
pub(super) static REVIEW_OPERATION_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Format identity, distinct from collaborator archives.
pub const FORMAT_VERSION: u32 = 1042;

/// A side of a recorded patch section.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReceivedReviewSide {
    New,
    Old,
}

/// A whole file or an exact location in the received patch series.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum ReceivedReviewAnchor {
    File {
        unit: String,
    },
    Line {
        unit: String,
        stage: u32,
        patch_index: usize,
        section_index: usize,
        side: ReceivedReviewSide,
        line: u32,
    },
}

/// An authored note on received work.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReceivedReviewNote {
    pub anchor: ReceivedReviewAnchor,
    pub body: String,
    pub author: String,
    pub at_ms: i64,
}

/// Acceptance of one identified unit.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReceivedReviewAcceptance {
    pub path: String,
    pub author: String,
    pub at_ms: i64,
}

/// A submitted review bound to the exact received change.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReceivedFileReview {
    pub chain: String,
    pub change_id: Uuid,
    pub committed_height: String,
    pub artifact_digest: String,
    pub reviewer: String,
    pub at_ms: i64,
    pub verdict: FileReviewVerdict,
    pub summary: String,
    pub coverage: FileReviewCoverage,
    pub notes: Vec<ReceivedReviewNote>,
    pub acceptances: Vec<ReceivedReviewAcceptance>,
}

/// Durable registration steps, independent of the latest outcome.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReceivedReviewRegistrationState {
    None,
    PendingSigning,
    PendingSubmission,
    PendingCommit,
    Committed,
}

/// The latest observed registration outcome.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReceivedReviewRegistrationOutcome {
    Rejected { reason: String, at_ms: i64 },
    SigningRefused { reason: String, at_ms: i64 },
    Pending { reason: String, at_ms: i64 },
}

/// Current status of a reserved review registration.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct ReceivedReviewRegistration {
    pub registration_id: Uuid,
    pub review_id: Uuid,
    pub state: ReceivedReviewRegistrationState,
    pub outcome: Option<ReceivedReviewRegistrationOutcome>,
    pub signed_record: Option<String>,
    pub pin: Option<String>,
}

/// The committed received revision to which a draft belongs.
pub(super) struct ReceivedReviewBinding {
    pub domain: DomainId,
    pub change_id: Uuid,
    pub committed_height: u64,
    pub artifact_digest: String,
}

/// Notes and acceptances on a single received revision.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct ReceivedReviewDraft {
    pub notes: Vec<ReceivedReviewNote>,
    pub acceptances: Vec<ReceivedReviewAcceptance>,
}

/// Revision evidence observed by the reviewer before a write.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct ReceivedReviewSeen {
    pub committed_height: u64,
    pub artifact_digest: String,
}

/// The local draft and immutable submissions for one received revision.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct ReceivedReviewRead {
    pub draft: ReceivedReviewDraft,
    pub coverage: FileReviewCoverage,
    pub submitted: Vec<(Uuid, ReceivedFileReview)>,
    pub registrations: Vec<ReceivedReviewRegistration>,
    pub committed_height: u64,
    pub artifact_digest: String,
}

/// Result of a write against a previously observed revision.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub enum ReceivedReviewWriteOutcome {
    Applied,
    Stale { current: ReceivedReviewRead },
}

struct Evidence {
    sections: Vec<ReceivedPatchSection>,
    paths: BTreeSet<String>,
    unidentified: u32,
}

impl Evidence {
    fn from_artifact(artifact: &CollaboratorArtifact) -> Result<Self, ProjectError> {
        let sections = received_sections(artifact);
        let mut paths = BTreeSet::new();
        let mut unidentified = 0u32;
        for section in &sections {
            if let Some(parsed) = &section.parsed {
                paths.insert(parsed.new_path.clone());
            } else {
                unidentified = unidentified
                    .checked_add(1)
                    .ok_or(ProjectError::ReceivedReviewInvalid)?;
            }
        }
        Ok(Self {
            sections,
            paths,
            unidentified,
        })
    }

    fn admits_note(&self, note: &ReceivedReviewNote) -> bool {
        match &note.anchor {
            ReceivedReviewAnchor::File { unit } => self.paths.contains(unit),
            ReceivedReviewAnchor::Line {
                unit,
                stage,
                patch_index,
                section_index,
                side,
                line,
            } => {
                let mut matches = self.sections.iter().filter(|item| {
                    item.stage == *stage && item.patch_index == *patch_index && item.section_index == *section_index
                });
                let Some(parsed) = matches.next().and_then(|item| item.parsed.as_ref()) else {
                    return false;
                };
                let ReceivedPatchContent::Text(hunks) = &parsed.content else {
                    return false;
                };
                matches.next().is_none()
                    && &parsed.new_path == unit
                    && hunks
                        .iter()
                        .flat_map(|hunk| &hunk.lines)
                        .any(|entry| match side {
                            ReceivedReviewSide::Old => entry.old_line == Some(*line),
                            ReceivedReviewSide::New => entry.new_line == Some(*line),
                        })
            }
        }
    }

    fn coverage(&self, draft: &ReceivedReviewDraft) -> Result<FileReviewCoverage, ProjectError> {
        let accepted = u32::try_from(
            draft
                .acceptances
                .iter()
                .filter(|item| self.paths.contains(&item.path))
                .count(),
        )
        .map_err(|_| ProjectError::ReceivedReviewInvalid)?;
        let paths = u32::try_from(self.paths.len()).map_err(|_| ProjectError::ReceivedReviewInvalid)?;
        let changed = paths
            .checked_add(self.unidentified)
            .ok_or(ProjectError::ReceivedReviewInvalid)?;
        Ok(FileReviewCoverage {
            head_commit: None,
            changed,
            accepted,
            remaining: changed - accepted,
            incomplete: if self.unidentified > 0 {
                vec!["unidentified_change".into()]
            } else {
                vec![]
            },
        })
    }
}

async fn open_evidence(
    data_dir: &Path,
    context: &BusRpcContext,
    peer: Option<&DelegationPeer>,
    binding: &ReceivedReviewBinding,
) -> Result<Evidence, ProjectError> {
    let (artifact, height, digest) = open_bound(data_dir, context, peer, binding.domain, binding.change_id).await?;
    if height != binding.committed_height || digest != binding.artifact_digest {
        return Err(ProjectError::ReceivedReviewInvalid);
    }
    Evidence::from_artifact(&artifact)
}

fn note_from_row(row: &Row) -> Result<ReceivedReviewNote, ProjectError> {
    let unit: String = row.get(0)?;
    let anchor = match row.get::<String>(1)?.as_str() {
        "file" => ReceivedReviewAnchor::File { unit },
        "line" => ReceivedReviewAnchor::Line {
            unit,
            stage: u32::try_from(row.get::<i64>(2)?).map_err(|_| ProjectError::ReceivedReviewInvalid)?,
            patch_index: usize::try_from(row.get::<i64>(3)?).map_err(|_| ProjectError::ReceivedReviewInvalid)?,
            section_index: usize::try_from(row.get::<i64>(4)?).map_err(|_| ProjectError::ReceivedReviewInvalid)?,
            side: match row.get::<String>(5)?.as_str() {
                "old" => ReceivedReviewSide::Old,
                "new" => ReceivedReviewSide::New,
                _ => return Err(ProjectError::ReceivedReviewInvalid),
            },
            line: u32::try_from(row.get::<i64>(6)?).map_err(|_| ProjectError::ReceivedReviewInvalid)?,
        },
        _ => return Err(ProjectError::ReceivedReviewInvalid),
    };
    Ok(ReceivedReviewNote {
        anchor,
        body: row.get(7)?,
        author: row.get(8)?,
        at_ms: row.get(9)?,
    })
}

async fn load_draft(
    connection: &Connection,
    binding: &ReceivedReviewBinding,
) -> Result<ReceivedReviewDraft, ProjectError> {
    let domain = serde_json::to_string(&binding.domain).map_err(ProjectError::ReceivedReviewEncoding)?;
    let id = binding.change_id.to_string();
    let height = binding.committed_height.to_string();
    let mut draft = ReceivedReviewDraft::default();
    let mut rows = connection
        .query(
            DRAFT_NOTES,
            (
                domain.as_str(),
                id.as_str(),
                height.as_str(),
                binding.artifact_digest.as_str(),
            ),
        )
        .await?;
    while let Some(row) = rows.next().await? {
        draft.notes.push(note_from_row(&row)?);
    }
    drop(rows);
    let mut rows = connection
        .query(
            DRAFT_ACCEPTANCES,
            (domain.as_str(), id.as_str(), binding.artifact_digest.as_str()),
        )
        .await?;
    while let Some(row) = rows.next().await? {
        draft.acceptances.push(ReceivedReviewAcceptance {
            path: row.get(0)?,
            author: row.get(1)?,
            at_ms: row.get(2)?,
        });
    }
    Ok(draft)
}

/// Read immutable reviews and their frozen child rows for a received change.
pub(super) async fn read_submitted(
    data_dir: &Path,
    domain: DomainId,
    change_id: Uuid,
) -> Result<Vec<(Uuid, ReceivedFileReview)>, ProjectError> {
    let database = open_local_db(data_dir).await?;
    let mut connection = connect_database(&database).await?;
    let transaction = connection.transaction().await?;
    let chain = serde_json::to_string(&domain).map_err(ProjectError::ReceivedReviewEncoding)?;
    let id = change_id.to_string();
    let mut rows = transaction
        .query(SUBMITTED_LIST, (chain.as_str(), id.as_str()))
        .await?;
    let mut result = Vec::new();
    while let Some(row) = rows.next().await? {
        let review_id: String = row.get(0)?;
        let mut notes = Vec::new();
        let mut children = transaction
            .query(SUBMITTED_NOTES, (review_id.as_str(),))
            .await?;
        while let Some(child) = children.next().await? {
            notes.push(note_from_row(&child)?);
        }
        drop(children);
        let mut acceptances = Vec::new();
        let mut children = transaction
            .query(SUBMITTED_ACCEPTANCES, (review_id.as_str(),))
            .await?;
        while let Some(child) = children.next().await? {
            acceptances.push(ReceivedReviewAcceptance {
                path: child.get(0)?,
                author: child.get(1)?,
                at_ms: child.get(2)?,
            });
        }
        drop(children);
        let mut incomplete = Vec::new();
        let mut children = transaction
            .query(SUBMITTED_REASONS, (review_id.as_str(),))
            .await?;
        while let Some(child) = children.next().await? {
            incomplete.push(child.get(0)?);
        }
        drop(children);
        let verdict = match row.get::<String>(5)?.as_str() {
            "approve" => FileReviewVerdict::Approve,
            "request_changes" => FileReviewVerdict::RequestChanges,
            "comment" => FileReviewVerdict::Comment,
            _ => return Err(ProjectError::ReceivedReviewInvalid),
        };
        let number = |index| -> Result<u32, ProjectError> {
            u32::try_from(row.get::<i64>(index)?).map_err(|_| ProjectError::ReceivedReviewInvalid)
        };
        let review = ReceivedFileReview {
            chain: chain.clone(),
            change_id,
            committed_height: row.get(1)?,
            artifact_digest: row.get(2)?,
            reviewer: row.get(3)?,
            at_ms: row.get(4)?,
            verdict,
            summary: row.get(6)?,
            coverage: FileReviewCoverage {
                head_commit: row.get(7)?,
                changed: number(8)?,
                accepted: number(9)?,
                remaining: number(10)?,
                incomplete,
            },
            notes,
            acceptances,
        };
        validate(&review)?;
        result.push((
            Uuid::parse_str(&review_id).map_err(|_| ProjectError::ReceivedReviewInvalid)?,
            review,
        ));
    }
    drop(rows);
    transaction.commit().await?;
    Ok(result)
}

/// Read the locally stored draft for one exact revision.
pub(super) async fn read_draft(
    data_dir: &Path,
    binding: &ReceivedReviewBinding,
) -> Result<ReceivedReviewDraft, ProjectError> {
    let database = open_local_db(data_dir).await?;
    let connection = connect_database(&database).await?;
    load_draft(&connection, binding).await
}

fn registration_from_row(row: &Row) -> Result<ReceivedReviewRegistration, ProjectError> {
    let state = match row.get::<String>(1)?.as_str() {
        "none" => ReceivedReviewRegistrationState::None,
        "pending-signing" => ReceivedReviewRegistrationState::PendingSigning,
        "pending-submission" => ReceivedReviewRegistrationState::PendingSubmission,
        "pending-commit" => ReceivedReviewRegistrationState::PendingCommit,
        "committed" => ReceivedReviewRegistrationState::Committed,
        _ => return Err(ProjectError::ReceivedReviewInvalid),
    };
    let outcome = match row.get::<Option<String>>(2)?.as_deref() {
        None => None,
        Some(kind) => {
            let reason = row
                .get::<Option<String>>(3)?
                .ok_or(ProjectError::ReceivedReviewInvalid)?;
            let at_ms = row
                .get::<Option<i64>>(4)?
                .ok_or(ProjectError::ReceivedReviewInvalid)?;
            Some(match kind {
                "rejected" => ReceivedReviewRegistrationOutcome::Rejected { reason, at_ms },
                "signing-refused" => ReceivedReviewRegistrationOutcome::SigningRefused { reason, at_ms },
                "pending" => ReceivedReviewRegistrationOutcome::Pending { reason, at_ms },
                _ => return Err(ProjectError::ReceivedReviewInvalid),
            })
        }
    };
    Ok(ReceivedReviewRegistration {
        review_id: Uuid::parse_str(&row.get::<String>(0)?).map_err(|_| ProjectError::ReceivedReviewInvalid)?,
        registration_id: Uuid::parse_str(&row.get::<String>(15)?).map_err(|_| ProjectError::ReceivedReviewInvalid)?,
        state,
        outcome,
        signed_record: row.get(5)?,
        pin: row.get(6)?,
    })
}

/// Read a registration by its durable identity.
pub(super) async fn read_registration(data_dir: &Path, id: Uuid) -> Result<ReceivedReviewRegistration, ProjectError> {
    let database = open_local_db(data_dir).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection.query(REGISTRATION, (id.to_string(),)).await?;
    let row = rows
        .next()
        .await?
        .ok_or(ProjectError::ReceivedReviewInvalid)?;
    registration_from_row(&row)
}

/// Assemble the draft, immutable reviews and every registration for the open revision.
pub(super) async fn read_review(
    data_dir: &Path,
    context: &BusRpcContext,
    peer: Option<&DelegationPeer>,
    domain: DomainId,
    change_id: Uuid,
) -> Result<(ReceivedReviewRead, String, CollaboratorArtifact), ProjectError> {
    let (artifact, committed_height, artifact_digest) = open_bound(data_dir, context, peer, domain, change_id).await?;
    let (bound, _) = read_binding(data_dir, &artifact.project_id).await?;
    if bound != domain {
        return Err(ProjectError::SharedRecordMismatch);
    }
    let binding = ReceivedReviewBinding {
        domain,
        change_id,
        committed_height,
        artifact_digest: artifact_digest.clone(),
    };
    let draft = read_draft(data_dir, &binding).await?;
    let coverage = read_coverage(data_dir, context, peer, &binding).await?;
    let submitted = read_submitted(data_dir, domain, change_id).await?;
    let database = open_local_db(data_dir).await?;
    let connection = connect_database(&database).await?;
    let mut registrations = Vec::new();
    for (id, _) in &submitted {
        let mut rows = connection
            .query(REGISTRATIONS_LIST, (id.to_string(),))
            .await?;
        while let Some(row) = rows.next().await? {
            registrations.push(registration_from_row(&row)?);
        }
    }
    Ok((
        ReceivedReviewRead {
            draft,
            coverage,
            submitted,
            registrations,
            committed_height,
            artifact_digest,
        },
        artifact.project_id.clone(),
        artifact,
    ))
}

/// Compute coverage only from the currently openable patch evidence.
pub(super) async fn read_coverage(
    data_dir: &Path,
    context: &BusRpcContext,
    peer: Option<&DelegationPeer>,
    binding: &ReceivedReviewBinding,
) -> Result<FileReviewCoverage, ProjectError> {
    let evidence = open_evidence(data_dir, context, peer, binding).await?;
    evidence.coverage(&read_draft(data_dir, binding).await?)
}

/// Append a note only when its location is present in currently openable evidence.
pub(super) async fn add_note(
    data_dir: &Path,
    context: &BusRpcContext,
    peer: Option<&DelegationPeer>,
    binding: &ReceivedReviewBinding,
    note: &ReceivedReviewNote,
) -> Result<(), ProjectError> {
    let evidence = open_evidence(data_dir, context, peer, binding).await?;
    if note.body.is_empty() || note.author.is_empty() || !evidence.admits_note(note) {
        return Err(ProjectError::ReceivedReviewInvalid);
    }
    let (unit, kind, stage, patch, section, side, line) = match &note.anchor {
        ReceivedReviewAnchor::File { unit } => (unit, "file", None, None, None, None, None),
        ReceivedReviewAnchor::Line {
            unit,
            stage,
            patch_index,
            section_index,
            side,
            line,
        } => (
            unit,
            "line",
            Some(i64::from(*stage)),
            Some(i64::try_from(*patch_index).map_err(|_| ProjectError::ReceivedReviewInvalid)?),
            Some(i64::try_from(*section_index).map_err(|_| ProjectError::ReceivedReviewInvalid)?),
            Some(match side {
                ReceivedReviewSide::Old => "old",
                ReceivedReviewSide::New => "new",
            }),
            Some(i64::from(*line)),
        ),
    };
    let db = open_local_db(data_dir).await?;
    let connection = connect_database(&db).await?;
    let domain = serde_json::to_string(&binding.domain).map_err(ProjectError::ReceivedReviewEncoding)?;
    connection
        .execute(
            NOTE,
            turso::params![
                Uuid::new_v4().to_string(),
                domain,
                binding.change_id.to_string(),
                binding.committed_height.to_string(),
                binding.artifact_digest.clone(),
                unit.clone(),
                kind,
                stage,
                patch,
                section,
                side,
                line,
                note.body.clone(),
                note.author.clone(),
                note.at_ms
            ],
        )
        .await?;
    Ok(())
}

/// Accept identified paths and optional file notes in a single transaction.
pub(super) async fn accept(
    data_dir: &Path,
    context: &BusRpcContext,
    peer: Option<&DelegationPeer>,
    binding: &ReceivedReviewBinding,
    acceptances: &[ReceivedReviewAcceptance],
    note: Option<&str>,
) -> Result<(), ProjectError> {
    let evidence = open_evidence(data_dir, context, peer, binding).await?;
    if note.is_some_and(str::is_empty)
        || acceptances
            .iter()
            .any(|item| item.author.is_empty() || !evidence.paths.contains(&item.path))
    {
        return Err(ProjectError::ReceivedReviewInvalid);
    }
    let db = open_local_db(data_dir).await?;
    let mut connection = connect_database(&db).await?;
    let transaction = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .await?;
    let domain = serde_json::to_string(&binding.domain).map_err(ProjectError::ReceivedReviewEncoding)?;
    for acceptance in acceptances {
        transaction
            .execute(
                ACCEPT,
                turso::params![
                    domain.clone(),
                    binding.change_id.to_string(),
                    acceptance.path.clone(),
                    binding.artifact_digest.clone(),
                    acceptance.author.clone(),
                    acceptance.at_ms
                ],
            )
            .await?;
        if let Some(body) = note {
            transaction
                .execute(
                    NOTE,
                    turso::params![
                        Uuid::new_v4().to_string(),
                        domain.clone(),
                        binding.change_id.to_string(),
                        binding.committed_height.to_string(),
                        binding.artifact_digest.clone(),
                        acceptance.path.clone(),
                        "file",
                        None::<i64>,
                        None::<i64>,
                        None::<i64>,
                        None::<String>,
                        None::<i64>,
                        body.to_owned(),
                        acceptance.author.clone(),
                        acceptance.at_ms
                    ],
                )
                .await?;
        }
    }
    transaction.commit().await?;
    Ok(())
}

/// Freeze exactly the current draft and its evidence-derived coverage atomically.
async fn submit(
    transaction: &Connection,
    evidence: &Evidence,
    binding: &ReceivedReviewBinding,
    id: Uuid,
    review: &ReceivedFileReview,
) -> Result<(), ProjectError> {
    let domain = serde_json::to_string(&binding.domain).map_err(ProjectError::ReceivedReviewEncoding)?;
    let change = binding.change_id.to_string();
    let height = binding.committed_height.to_string();
    if review.chain != domain
        || review.change_id != binding.change_id
        || review.committed_height != height
        || review.artifact_digest != binding.artifact_digest
        || id.is_nil()
    {
        return Err(ProjectError::ReceivedReviewInvalid);
    }
    validate(review)?;
    let draft = load_draft(transaction, binding).await?;
    if review.notes != draft.notes
        || review.acceptances != draft.acceptances
        || draft.notes.iter().any(|note| !evidence.admits_note(note))
        || draft
            .acceptances
            .iter()
            .any(|acceptance| !evidence.paths.contains(&acceptance.path))
        || review.coverage != evidence.coverage(&draft)?
    {
        return Err(ProjectError::ReceivedReviewInvalid);
    }
    let verdict = match review.verdict {
        FileReviewVerdict::Approve => "approve",
        FileReviewVerdict::RequestChanges => "request_changes",
        FileReviewVerdict::Comment => "comment",
    };
    let review_id = id.to_string();
    transaction
        .execute(
            SUBMIT,
            turso::params![
                review_id.clone(),
                domain.clone(),
                change.clone(),
                height.clone(),
                binding.artifact_digest.clone(),
                review.reviewer.clone(),
                review.at_ms,
                verdict,
                review.summary.clone(),
                review.coverage.head_commit.clone(),
                i64::from(review.coverage.changed),
                i64::from(review.coverage.accepted),
                i64::from(review.coverage.remaining)
            ],
        )
        .await?;
    transaction
        .execute(
            FREEZE_NOTES,
            (
                review_id.as_str(),
                domain.as_str(),
                change.as_str(),
                height.as_str(),
                binding.artifact_digest.as_str(),
            ),
        )
        .await?;
    transaction
        .execute(
            FREEZE_ACCEPTANCES,
            (
                review_id.as_str(),
                domain.as_str(),
                change.as_str(),
                binding.artifact_digest.as_str(),
            ),
        )
        .await?;
    for reason in &review.coverage.incomplete {
        transaction
            .execute(FREEZE_REASON, (review_id.as_str(), reason.as_str()))
            .await?;
    }
    transaction
        .execute(
            CLEAR_NOTES,
            (
                domain.as_str(),
                change.as_str(),
                height.as_str(),
                binding.artifact_digest.as_str(),
            ),
        )
        .await?;
    Ok(())
}

/// Reserve an immutable registration body and its received-revision binding.
async fn reserve_registration(
    transaction: &Connection,
    registration_id: Uuid,
    review_id: Uuid,
    binding: &ReceivedReviewBinding,
    body: &ChangeRegistered,
) -> Result<(), ProjectError> {
    if body.domain != binding.domain
        || body.format_version != FORMAT_VERSION
        || body.envelopes.len() != 1
        || body.envelopes[0].target_machine != body.publisher
        || body.change_id != *registration_id.as_bytes()
    {
        return Err(ProjectError::ReceivedReviewInvalid);
    }
    let id = review_id.to_string();
    let registration = registration_id.to_string();
    let domain = serde_json::to_string(&body.domain).map_err(ProjectError::ReceivedReviewEncoding)?;
    let owner = serde_json::to_string(&body.owner).map_err(ProjectError::ReceivedReviewEncoding)?;
    let publisher = serde_json::to_string(&body.publisher).map_err(ProjectError::ReceivedReviewEncoding)?;
    let revision =
        i64::try_from(body.envelopes[0].certificate_revision).map_err(|_| ProjectError::ReceivedReviewInvalid)?;
    let body = serde_json::to_string(body).map_err(ProjectError::ReceivedReviewEncoding)?;
    let height = binding.committed_height.to_string();
    let reviewed = binding.change_id.to_string();
    let inserted = transaction
        .execute(
            RESERVE,
            turso::params![
                id.clone(),
                domain.clone(),
                owner.clone(),
                publisher.clone(),
                revision,
                reviewed.clone(),
                height.clone(),
                binding.artifact_digest.clone(),
                body.clone(),
                registration.clone()
            ],
        )
        .await?;
    let mut rows = transaction
        .query(REGISTRATION, (registration.as_str(),))
        .await?;
    let row = rows
        .next()
        .await?
        .ok_or(ProjectError::ReceivedReviewInvalid)?;
    if row.get::<String>(0)? != id
        || row.get::<Option<String>>(7)?.as_deref() != Some(body.as_str())
        || row.get::<String>(8)? != domain
        || row.get::<String>(9)? != owner
        || row.get::<String>(10)? != publisher
        || row.get::<i64>(11)? != revision
        || row.get::<String>(12)? != reviewed
        || row.get::<String>(13)? != height
        || row.get::<String>(14)? != binding.artifact_digest
    {
        return Err(ProjectError::ReceivedReviewInvalid);
    }
    if inserted > 1 {
        return Err(ProjectError::ReceivedReviewInvalid);
    }
    drop(rows);
    Ok(())
}

/// Recheck the committed source revision and current authority before registration work.
pub(super) async fn authorize_registration(
    data_dir: &Path,
    context: &BusRpcContext,
    project_id: &str,
    change_id: Uuid,
    expected_height: &str,
    expected_digest: &str,
    body: &ChangeRegistered,
) -> Result<(), ProjectError> {
    let (domain, _) = read_binding(data_dir, project_id).await?;
    let (artifact, height, digest) = open_bound(data_dir, context, None, domain, change_id).await?;
    if domain != body.domain
        || artifact.project_id != project_id
        || height.to_string() != expected_height
        || digest != expected_digest
    {
        return Err(ProjectError::SharedRecordMismatch);
    }
    let records = dispatch_list_changes(context, ListChangesInput { domain })
        .await
        .map_err(coordination_error)?
        .records;
    let original = records
        .iter()
        .find(|record| {
            record.change.change_id == *change_id.as_bytes()
                && record.height.0 == height
                && blake3::Hash::from_bytes(record.change.blob.0)
                    .to_hex()
                    .as_str()
                    == digest
        })
        .ok_or(ProjectError::SharedRecordMismatch)?;
    let user = dispatch_get_user_public_identity(context, GetUserPublicIdentityInput {})
        .await
        .map_err(|error| ProjectError::SharingUser(Box::new(error)))?
        .identity
        .user_id
        .ok_or(ProjectError::SharedRecordNotAuthorized)?;
    let status = dispatch_read_machine_status(context, ReadMachineStatusInput {})
        .await
        .map_err(|error| ProjectError::SharingMachine(Box::new(error)))?
        .status;
    let machine = MachineId(*status.transport_identity.public_key().as_bytes());
    let project = Uuid::parse_str(project_id).map_err(|_| ProjectError::ReceivedReviewInvalid)?;
    let ticket = Uuid::parse_str(&artifact.ticket_id).map_err(|_| ProjectError::ReceivedReviewInvalid)?;
    let scopes = [
        ShareScope::Ticket(*ticket.as_bytes()),
        ShareScope::Project(*project.as_bytes()),
    ];
    let members = dispatch_list_members(context, ListMembersInput { domain })
        .await
        .map_err(coordination_error)?
        .records;
    let grants = dispatch_list_share_grants(
        context,
        ListShareGrantsInput {
            domain,
            scope: None,
            recipient: None,
        },
    )
    .await
    .map_err(coordination_error)?
    .records;
    let authority = dispatch_get_member_authority(context, GetMemberAuthorityInput { domain, member: user })
        .await
        .map_err(coordination_error)?
        .authority
        .ok_or(ProjectError::SharedRecordNotAuthorized)?;
    if body.owner != user
        || body.publisher != machine
        || !covered_users(domain, original.change.owner, &scopes, &grants, &members).contains(&user)
        || !authority.certified_machines.iter().any(|cert| {
            cert.machine == machine && cert.machine_key.0 == *status.transport_identity.public_key().as_bytes()
        })
    {
        return Err(ProjectError::SharedRecordNotAuthorized);
    }
    Ok(())
}

/// Services needed to freeze and register a received review.
pub(super) struct ReceivedReviewSubmissionEnv<'a> {
    pub(super) hook: &'a YachWorkspaceHook,
    pub(super) data_dir: &'a Path,
    pub(super) context: &'a BusRpcContext,
    pub(super) peer: Option<&'a DelegationPeer>,
    pub(super) broadcasts: &'a tokio::sync::mpsc::Sender<ProjectBroadcast>,
}

/// Advance an admitted registration without turning recovery failures into submission failures.
async fn advance_admitted_registration(
    hook: &YachWorkspaceHook,
    data_dir: &Path,
    registration_id: Uuid,
    fallback: ReceivedReviewRegistrationState,
) -> ReceivedReviewRegistrationState {
    if let Err(error) = hook.advance_received_registration(registration_id).await {
        tracing::warn!(%error, %registration_id, "received review registration deferred");
    }
    match read_registration(data_dir, registration_id).await {
        Ok(registration) => registration.state,
        Err(error) => {
            tracing::warn!(%error, %registration_id, "received review registration read deferred");
            fallback
        }
    }
}

/// Freeze and register a review after checking the recipient's current chain authority.
pub(super) async fn submit_received_review(
    env: ReceivedReviewSubmissionEnv<'_>,
    project_id: &str,
    review_id: Uuid,
    review: &ReceivedFileReview,
) -> Result<ReceivedReviewRegistrationState, ProjectError> {
    submit_received_review_with_registration(env, project_id, review_id, review, None).await
}

/// Submit a frozen review with an optional fresh registration identity.
pub(super) async fn submit_received_review_with_registration(
    env: ReceivedReviewSubmissionEnv<'_>,
    project_id: &str,
    review_id: Uuid,
    review: &ReceivedFileReview,
    fresh_registration: Option<Uuid>,
) -> Result<ReceivedReviewRegistrationState, ProjectError> {
    let ReceivedReviewSubmissionEnv {
        hook,
        data_dir,
        context,
        peer,
        broadcasts,
    } = env;
    let _submission = SUBMISSION_LOCK.lock().await;
    let (domain, _) = read_binding(data_dir, project_id).await?;
    let (artifact, height, digest) = open_bound(data_dir, context, peer, domain, review.change_id).await?;
    if artifact.project_id != project_id
        || review.chain != serde_json::to_string(&domain)?
        || review.committed_height != height.to_string()
        || review.artifact_digest != digest
        || review_id.is_nil()
        || review_id == review.change_id
    {
        return Err(ProjectError::ReceivedReviewInvalid);
    }
    let project = Uuid::parse_str(project_id).map_err(|_| ProjectError::ReceivedReviewInvalid)?;
    let ticket = Uuid::parse_str(&artifact.ticket_id).map_err(|_| ProjectError::ReceivedReviewInvalid)?;
    let records = dispatch_list_changes(context, ListChangesInput { domain })
        .await
        .map_err(coordination_error)?
        .records;
    let original = records
        .iter()
        .find(|record| {
            record.change.change_id == *review.change_id.as_bytes()
                && record.height.0 == height
                && blake3::Hash::from_bytes(record.change.blob.0)
                    .to_hex()
                    .as_str()
                    == digest.as_str()
        })
        .ok_or(ProjectError::SharedRecordMismatch)?;
    let user = dispatch_get_user_public_identity(context, GetUserPublicIdentityInput {})
        .await
        .map_err(|error| ProjectError::SharingUser(Box::new(error)))?
        .identity
        .user_id
        .ok_or(ProjectError::SharedRecordNotAuthorized)?;
    let status = dispatch_read_machine_status(context, ReadMachineStatusInput {})
        .await
        .map_err(|error| ProjectError::SharingMachine(Box::new(error)))?
        .status;
    let machine = MachineId(*status.transport_identity.public_key().as_bytes());
    let scopes = [
        ShareScope::Ticket(*ticket.as_bytes()),
        ShareScope::Project(*project.as_bytes()),
    ];
    let members = dispatch_list_members(context, ListMembersInput { domain })
        .await
        .map_err(coordination_error)?
        .records;
    let grants = dispatch_list_share_grants(
        context,
        ListShareGrantsInput {
            domain,
            scope: None,
            recipient: None,
        },
    )
    .await
    .map_err(coordination_error)?
    .records;
    if !covered_users(domain, original.change.owner, &scopes, &grants, &members).contains(&user) {
        return Err(ProjectError::SharedRecordNotAuthorized);
    }
    let authority = dispatch_get_member_authority(context, GetMemberAuthorityInput { domain, member: user })
        .await
        .map_err(coordination_error)?
        .authority
        .ok_or(ProjectError::SharedRecordNotAuthorized)?;
    if !authority
        .certified_machines
        .iter()
        .any(|cert| cert.machine == machine && cert.machine_key.0 == *status.transport_identity.public_key().as_bytes())
    {
        return Err(ProjectError::SharedRecordNotAuthorized);
    }
    let binding = ReceivedReviewBinding {
        domain,
        change_id: review.change_id,
        committed_height: height,
        artifact_digest: digest,
    };
    let existing = read_submitted(data_dir, domain, review.change_id).await?;
    let already_submitted = match existing.iter().find(|(id, _)| *id == review_id) {
        Some((_, saved)) if saved == review => true,
        Some(_) => return Err(ProjectError::ReceivedReviewInvalid),
        None => false,
    };
    let db = open_local_db(data_dir).await?;
    let connection = connect_database(&db).await?;
    let id = review_id.to_string();
    let mut rows = connection
        .query(REGISTRATION_FOR_REVIEW, (id.as_str(),))
        .await?;
    if let Some(row) = rows.next().await? {
        if fresh_registration.is_some() {
            return Err(ProjectError::ReceivedReviewRetryNotNeeded);
        }
        let descriptor: ChangeRegistered = serde_json::from_str(&row.get::<String>(7)?)?;
        if descriptor.domain != domain
            || descriptor.owner != user
            || descriptor.publisher != machine
            || row.get::<String>(12)? != review.change_id.to_string()
            || row.get::<String>(13)? != height.to_string()
            || row.get::<String>(14)? != binding.artifact_digest
        {
            return Err(ProjectError::ReceivedReviewInvalid);
        }
        let registration = registration_from_row(&row)?;
        drop(rows);
        return Ok(
            advance_admitted_registration(hook, data_dir, registration.registration_id, registration.state).await,
        );
    }
    drop(rows);
    let registration_id = fresh_registration.unwrap_or(review_id);
    let bytes = encode_received_review(review)?;
    let published = hook
        .publish_received_review(
            context,
            registration_id,
            FORMAT_VERSION,
            &bytes,
            status.transport_identity.clone(),
        )
        .await?;
    let ContentRoot::Raw(root) = published.root else {
        return Err(ProjectError::ReceivedReviewInvalid);
    };
    if published.envelopes.len() != 1 || published.envelopes[0].recipient != status.transport_identity {
        return Err(ProjectError::ReceivedReviewInvalid);
    }
    let envelope = serde_json::to_vec(&published.envelopes[0])?;
    let hash = blake3::hash(&envelope);
    let reference = hash.to_hex().to_string();
    let tag = [
        "yach-change-envelope-",
        registration_id.to_string().as_str(),
        "-",
        reference.as_str(),
    ]
    .concat();
    let imported = dispatch_import_content(context, ImportContentInput { tag, bytes: envelope })
        .await
        .map_err(|error| ProjectError::SharingMachine(Box::new(error)))?
        .root;
    if !matches!(imported, ContentRoot::Raw(value) if value.as_bytes() == hash.as_bytes()) {
        return Err(ProjectError::SharedRecordMismatch);
    }
    let body = ChangeRegistered {
        domain,
        owner: user,
        publisher: machine,
        change_id: *registration_id.as_bytes(),
        blob: BlobHash(*root.as_bytes()),
        format_version: FORMAT_VERSION,
        envelopes: vec![EnvelopeRef {
            target_machine: machine,
            certificate_revision: authority.proof_revision,
            envelope_reference: reference,
            envelope_digest: RecordHash(*hash.as_bytes()),
        }],
    };
    let evidence = Evidence::from_artifact(&artifact)?;
    let mut write_connection = connect_database(&db).await?;
    let transaction = write_connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .await?;
    if !already_submitted {
        submit(&transaction, &evidence, &binding, review_id, review).await?;
    }
    reserve_registration(&transaction, registration_id, review_id, &binding, &body).await?;
    transaction.commit().await?;
    let _ = broadcasts
        .send(ProjectBroadcast::ReceivedReviewChanged {
            project_id: project_id.to_owned(),
            change_id: review.change_id,
        })
        .await;
    Ok(advance_admitted_registration(hook, data_dir, registration_id, ReceivedReviewRegistrationState::None).await)
}

const ARTIFACT_VERSION: &str = "yach.received_review.schema_version";
const ARTIFACT_CHAIN: &str = "yach.received_review.chain";
const ARTIFACT_CHANGE: &str = "yach.received_review.change_id";
const ARTIFACT_DIGEST: &str = "yach.received_review.content_digest";

fn artifact_fields() -> Vec<Field> {
    vec![
        Field::new("section", DataType::Utf8, false),
        Field::new("ordinal", DataType::Int64, false),
        Field::new("parent", DataType::Utf8, true),
        Field::new("metadata", DataType::Utf8, false),
        Field::new("payload", DataType::Binary, true),
    ]
}

// Use the collaborator artifact's framed-row digest, including the two null fields.
fn artifact_digest(metadata: &str) -> String {
    let ordinal = 0i64.to_le_bytes();
    let mut hash = blake3::Hasher::new();
    for value in [
        Some(b"review".as_slice()),
        Some(ordinal.as_slice()),
        None,
        Some(metadata.as_bytes()),
        None,
    ] {
        if let Some(value) = value {
            hash.update(&[1]);
            hash.update(&(value.len() as u64).to_le_bytes());
            hash.update(value);
        } else {
            hash.update(&[0]);
        }
    }
    hash.finalize().to_hex().to_string()
}

fn container_error(error: impl std::error::Error + Send + Sync + 'static) -> ProjectError {
    ProjectError::ReceivedReviewContainer(Box::new(error))
}

fn validate(review: &ReceivedFileReview) -> Result<(), ProjectError> {
    if review.chain.is_empty()
        || review.change_id.is_nil()
        || review.committed_height.is_empty()
        || review.artifact_digest.is_empty()
        || review.reviewer.is_empty()
        || review
            .coverage
            .accepted
            .checked_add(review.coverage.remaining)
            != Some(review.coverage.changed)
        || review.notes.iter().any(|note| match &note.anchor {
            ReceivedReviewAnchor::File { unit } => unit.is_empty(),
            ReceivedReviewAnchor::Line { unit, line, .. } => unit.is_empty() || *line == 0,
        })
        || review
            .acceptances
            .iter()
            .any(|item| item.path.is_empty() || item.author.is_empty())
    {
        return Err(ProjectError::ReceivedReviewInvalid);
    }
    Ok(())
}

/// Encode an independently versioned review, without the received artifact's content.
fn encode_received_review(review: &ReceivedFileReview) -> Result<Vec<u8>, ProjectError> {
    validate(review)?;
    let metadata = serde_json::to_string(review).map_err(ProjectError::ReceivedReviewEncoding)?;
    let schema = Arc::new(Schema::new_with_metadata(
        artifact_fields(),
        Metadata::from([
            (ARTIFACT_VERSION.to_owned(), FORMAT_VERSION.to_string()),
            (ARTIFACT_CHAIN.to_owned(), review.chain.clone()),
            (ARTIFACT_CHANGE.to_owned(), review.change_id.to_string()),
            (ARTIFACT_DIGEST.to_owned(), artifact_digest(&metadata)),
        ]),
    ));
    let columns: Vec<ArrayRef> = vec![
        Arc::new(StringArray::from(vec![Some("review")])),
        Arc::new(Int64Array::from(vec![Some(0)])),
        Arc::new(StringArray::from(vec![None::<&str>])),
        Arc::new(StringArray::from(vec![Some(metadata.as_str())])),
        Arc::new(BinaryArray::from(vec![None::<&[u8]>])),
    ];
    let batch = RecordBatch::try_new(schema.clone(), columns).map_err(container_error)?;
    let properties = WriterProperties::builder()
        .set_compression(Compression::ZSTD(ZstdLevel::default()))
        .build();
    let mut bytes = Vec::new();
    let mut writer = ArrowWriter::try_new(&mut bytes, schema, Some(properties)).map_err(container_error)?;
    writer.write(&batch).map_err(container_error)?;
    writer.close().map_err(container_error)?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use std::io::{Seek, SeekFrom, Write};

    use arrow::array::Array;
    use parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;

    use super::*;
    use crate::project::workspace::preserved::patches::{PatchFile, render};
    use crate::ticket::archive_artifact::collaborator::CollaboratorPatches;
    use jj_lib::diff_presentation::FileContent;
    use jj_lib::diff_presentation::unified::GitDiffPart;

    /// Decode and validate the exact version of a review handoff.
    fn decode_received_review(bytes: &[u8], version: u32) -> Result<ReceivedFileReview, ProjectError> {
        if version != FORMAT_VERSION {
            return Err(ProjectError::ReceivedReviewInvalid);
        }
        let mut file = tempfile::tempfile().map_err(container_error)?;
        file.write_all(bytes).map_err(container_error)?;
        file.seek(SeekFrom::Start(0)).map_err(container_error)?;
        let builder = ParquetRecordBatchReaderBuilder::try_new(file).map_err(container_error)?;
        let schema = builder.schema();
        let properties = schema.metadata();
        if properties.get(ARTIFACT_VERSION).map(String::as_str) != Some("1042")
            || properties.len() != 4
            || schema
                .fields()
                .iter()
                .map(|field| field.as_ref())
                .ne(artifact_fields().iter())
        {
            return Err(ProjectError::ReceivedReviewInvalid);
        }
        let chain = properties
            .get(ARTIFACT_CHAIN)
            .cloned()
            .ok_or(ProjectError::ReceivedReviewInvalid)?;
        let change = properties
            .get(ARTIFACT_CHANGE)
            .cloned()
            .ok_or(ProjectError::ReceivedReviewInvalid)?;
        let digest = properties
            .get(ARTIFACT_DIGEST)
            .cloned()
            .ok_or(ProjectError::ReceivedReviewInvalid)?;
        let mut result = None;
        for batch in builder.build().map_err(container_error)? {
            let batch = batch.map_err(container_error)?;
            let section = batch
                .column(0)
                .as_any()
                .downcast_ref::<StringArray>()
                .ok_or(ProjectError::ReceivedReviewInvalid)?;
            let ordinal = batch
                .column(1)
                .as_any()
                .downcast_ref::<Int64Array>()
                .ok_or(ProjectError::ReceivedReviewInvalid)?;
            let parent = batch
                .column(2)
                .as_any()
                .downcast_ref::<StringArray>()
                .ok_or(ProjectError::ReceivedReviewInvalid)?;
            let metadata = batch
                .column(3)
                .as_any()
                .downcast_ref::<StringArray>()
                .ok_or(ProjectError::ReceivedReviewInvalid)?;
            let payload = batch
                .column(4)
                .as_any()
                .downcast_ref::<BinaryArray>()
                .ok_or(ProjectError::ReceivedReviewInvalid)?;
            for index in 0..batch.num_rows() {
                if result.is_some()
                    || section.is_null(index)
                    || section.value(index) != "review"
                    || ordinal.is_null(index)
                    || ordinal.value(index) != 0
                    || !parent.is_null(index)
                    || metadata.is_null(index)
                    || !payload.is_null(index)
                {
                    return Err(ProjectError::ReceivedReviewInvalid);
                }
                let text = metadata.value(index);
                if artifact_digest(text) != digest {
                    return Err(ProjectError::ReceivedReviewInvalid);
                }
                let review: ReceivedFileReview =
                    serde_json::from_str(text).map_err(ProjectError::ReceivedReviewEncoding)?;
                if review.chain != chain || review.change_id.to_string() != change {
                    return Err(ProjectError::ReceivedReviewInvalid);
                }
                validate(&review)?;
                result = Some(review);
            }
        }
        result.ok_or(ProjectError::ReceivedReviewInvalid)
    }

    fn patch_part(mode: Option<&'static str>, bytes: &[u8]) -> GitDiffPart {
        GitDiffPart {
            mode,
            hash: "1234567890".into(),
            content: FileContent {
                is_binary: false,
                contents: bytes.to_vec().into(),
            },
        }
    }

    #[test]
    fn parses_producer_paths_additions_and_deletions() {
        let files = [
            PatchFile {
                path: "quoted \"é\".txt".into(),
                before: patch_part(Some("100644"), b"old\n"),
                after: patch_part(Some("100644"), b"new\n"),
                before_id: "1234567890".into(),
                after_id: "abcdef1234".into(),
            },
            PatchFile {
                path: "added".into(),
                before: patch_part(None, b""),
                after: patch_part(Some("100644"), b"added\n"),
                before_id: "0000000000".into(),
                after_id: "abcdef1234".into(),
            },
            PatchFile {
                path: "deleted".into(),
                before: patch_part(Some("100644"), b"deleted\n"),
                after: patch_part(None, b""),
                before_id: "1234567890".into(),
                after_id: "0000000000".into(),
            },
        ];
        let bytes = render("abc", "Alice", "date", "subject", &files).unwrap();
        let sections = test_received_sections(&bytes);
        assert_eq!(sections.len(), 3);
        let first = sections[0].parsed.as_ref().unwrap();
        assert_eq!(first.old_path, "quoted \"é\".txt");
        assert_eq!(first.new_path, first.old_path);
        let ReceivedPatchContent::Text(hunks) = &first.content else {
            panic!("expected text")
        };
        assert_eq!(
            (hunks[0].lines[0].old_line, hunks[0].lines[0].new_line),
            (Some(1), None)
        );
        assert_eq!(
            (hunks[0].lines[1].old_line, hunks[0].lines[1].new_line),
            (None, Some(1))
        );
        for (index, path, old, new) in [(1, "added", None, Some(1)), (2, "deleted", Some(1), None)] {
            let parsed = sections[index].parsed.as_ref().unwrap();
            assert_eq!(parsed.old_path, path);
            let ReceivedPatchContent::Text(hunks) = &parsed.content else {
                panic!("expected text")
            };
            assert_eq!((hunks[0].lines[0].old_line, hunks[0].lines[0].new_line), (old, new));
        }
    }

    #[test]
    fn malformed_sections_remain_unidentified() {
        let patch = b"From abc Mon Sep 17 00:00:00 2001\n\n---\ndiff --git \"a/file\" \"b/file\"\nindex a..b 100644\n--- \"a/file\"\n+++ \"b/file\"\n@@ -1,2 +1,1 @@\n-old\n+new\n";
        assert!(test_received_sections(patch)[0].parsed.is_none());
        assert!(test_received_sections(b"not a patch")[0].parsed.is_none());
    }

    fn test_received_sections(bytes: &[u8]) -> Vec<ReceivedPatchSection> {
        received_sections(&test_artifact(vec![CollaboratorPatches {
            stage: 0,
            stage_name: None,
            replay_base: "base".into(),
            patches: vec![bytes.to_vec()],
        }]))
    }

    fn test_artifact(patches: Vec<CollaboratorPatches>) -> CollaboratorArtifact {
        CollaboratorArtifact {
            project_id: "project".into(),
            ticket_id: "ticket".into(),
            title: "title".into(),
            patches,
            accepted_tree: None,
            tasks: vec![],
            documents: vec![],
        }
    }

    fn test_patch(path: &str, before: &[u8], after: &[u8]) -> Vec<u8> {
        let file = PatchFile {
            path: path.into(),
            before: patch_part(Some("100644"), before),
            after: patch_part(Some("100644"), after),
            before_id: "1234567890".into(),
            after_id: "abcdef1234".into(),
        };
        render("abc", "Alice", "date", "subject", &[file]).unwrap()
    }

    #[test]
    fn producer_binary_is_reviewable_without_line_anchors() {
        let mut after = patch_part(Some("100644"), b"\0binary");
        after.content.is_binary = true;
        let patch = render(
            "abc",
            "Alice",
            "date",
            "binary",
            &[PatchFile {
                path: "image.bin".into(),
                before: patch_part(None, b""),
                after,
                before_id: "0000000000".into(),
                after_id: "abcdef1234".into(),
            }],
        )
        .unwrap();
        let artifact = test_artifact(vec![CollaboratorPatches {
            stage: 1,
            stage_name: None,
            replay_base: "base".into(),
            patches: vec![patch],
        }]);
        assert_eq!(
            received_change_paths(&artifact),
            vec![ReceivedPathEntry::File {
                path: "image.bin".into(),
                is_new: true,
                reviewable: true,
            }]
        );
        let evidence = Evidence::from_artifact(&artifact).unwrap();
        assert_eq!(evidence.paths.len(), 1);
        assert_eq!(evidence.unidentified, 0);
        let draft = ReceivedReviewDraft {
            acceptances: vec![ReceivedReviewAcceptance {
                path: "image.bin".into(),
                author: "user".into(),
                at_ms: 1,
            }],
            notes: Vec::new(),
        };
        let coverage = evidence.coverage(&draft).unwrap();
        assert_eq!((coverage.changed, coverage.accepted, coverage.remaining), (1, 1, 0));
        let note = |anchor| ReceivedReviewNote {
            anchor,
            body: "note".into(),
            author: "user".into(),
            at_ms: 1,
        };
        assert!(evidence.admits_note(&note(ReceivedReviewAnchor::File {
            unit: "image.bin".into()
        })));
        assert!(!evidence.admits_note(&note(ReceivedReviewAnchor::Line {
            unit: "image.bin".into(),
            stage: 1,
            patch_index: 0,
            section_index: 0,
            side: ReceivedReviewSide::New,
            line: 1,
        })));
        let ReceivedFileDiff::Sections(sections) = received_file_diff(&artifact, "image.bin") else {
            panic!("expected section")
        };
        assert!(matches!(&sections[0].content, ReceivedFileSectionContent::Binary));
    }

    #[test]
    fn received_diff_keeps_stage_patch_order_and_independent_numbers() {
        let group = |stage, patches| CollaboratorPatches {
            stage,
            stage_name: None,
            replay_base: "base".into(),
            patches,
        };
        let artifact = test_artifact(vec![
            group(2, vec![test_patch("file", b"two\n", b"three\n")]),
            group(
                1,
                vec![
                    test_patch("file", b"one\n", b"two\n"),
                    test_patch("other", b"a\n", b"b\n"),
                    test_patch("file", b"a\n", b"b\n"),
                ],
            ),
        ]);
        let ReceivedFileDiff::Sections(sections) = received_file_diff(&artifact, "file") else {
            panic!("expected sections")
        };
        assert_eq!(
            sections
                .iter()
                .map(|section| (section.stage, section.patch_index, section.section_index))
                .collect::<Vec<_>>(),
            [(1, 0, 0), (1, 2, 0), (2, 0, 0)]
        );
        for section in sections {
            let ReceivedFileSectionContent::Parsed { hunks, .. } = section.content else {
                panic!("expected parsed hunk")
            };
            assert!(hunks[0].tasks.is_empty());
            assert_eq!(
                (hunks[0].lines[0].old_line, hunks[0].lines[1].new_line),
                (Some(1), Some(1))
            );
        }
        assert_eq!(
            received_change_paths(&artifact),
            vec![
                ReceivedPathEntry::File {
                    path: "file".into(),
                    is_new: false,
                    reviewable: true
                },
                ReceivedPathEntry::File {
                    path: "other".into(),
                    is_new: false,
                    reviewable: true
                }
            ]
        );
    }

    #[test]
    fn received_diff_preserves_unparsed_sections_and_tree_fallbacks() {
        use crate::ticket::archive_artifact::collaborator::{CollaboratorFile, CollaboratorTree};
        let malformed = b"From abc Mon Sep 17 00:00:00 2001\n\n---\ndiff --git a/file b/file\nindex a..b 100644\n--- a/file\n+++ b/file\n@@ -1,2 +1,1 @@\n-old\n+new\n".to_vec();
        let mut artifact = test_artifact(vec![CollaboratorPatches {
            stage: 1,
            stage_name: None,
            replay_base: "base".into(),
            patches: vec![malformed],
        }]);
        artifact.accepted_tree = Some(CollaboratorTree {
            commit_id: "tree".into(),
            files: vec![CollaboratorFile {
                path: "tree-only".into(),
                mode: 0o100644,
                bytes: b"content".to_vec(),
            }],
        });
        let ReceivedFileDiff::Sections(sections) = received_file_diff(&artifact, "file") else {
            panic!("expected unparsed section")
        };
        assert!(
            matches!(&sections[0].content, ReceivedFileSectionContent::Unparsed(text) if text.contains("@@ -1,2 +1,1 @@"))
        );
        assert_eq!(
            received_file_diff(&artifact, "tree-only"),
            ReceivedFileDiff::TreeOnly(b"content".to_vec())
        );
        assert_eq!(received_file_diff(&artifact, "missing"), ReceivedFileDiff::NotEvidenced);
        assert_eq!(
            received_change_paths(&artifact),
            vec![
                ReceivedPathEntry::File {
                    path: "file".into(),
                    is_new: false,
                    reviewable: false
                },
                ReceivedPathEntry::Unidentified
            ]
        );
    }

    #[test]
    fn unidentified_sections_are_remaining_and_cannot_be_noted_or_accepted() {
        let artifact = CollaboratorArtifact {
            project_id: "project".into(),
            ticket_id: "ticket".into(),
            title: "title".into(),
            patches: vec![CollaboratorPatches {
                stage: 1,
                stage_name: None,
                replay_base: "base".into(),
                patches: vec![b"From abc Mon Sep 17 00:00:00 2001\n\n---\ndiff --git bad\n".to_vec()],
            }],
            accepted_tree: None,
            tasks: vec![],
            documents: vec![],
        };
        let evidence = Evidence::from_artifact(&artifact).unwrap();
        let coverage = evidence.coverage(&ReceivedReviewDraft::default()).unwrap();
        assert_eq!((coverage.changed, coverage.accepted, coverage.remaining), (1, 0, 1));
        assert_eq!(coverage.incomplete, ["unidentified_change"]);
        assert!(!evidence.paths.contains("bad"));
        let note = ReceivedReviewNote {
            anchor: ReceivedReviewAnchor::File { unit: "bad".into() },
            body: "note".into(),
            author: "author".into(),
            at_ms: 0,
        };
        assert!(!evidence.admits_note(&note));
    }

    #[test]
    fn round_trip_rejects_wrong_version() {
        let review = ReceivedFileReview {
            chain: "chain".into(),
            change_id: Uuid::from_u128(1),
            committed_height: "1".into(),
            artifact_digest: "digest".into(),
            reviewer: "reviewer".into(),
            at_ms: 1,
            verdict: FileReviewVerdict::Comment,
            summary: "summary".into(),
            coverage: FileReviewCoverage {
                head_commit: None,
                changed: 1,
                accepted: 0,
                remaining: 1,
                incomplete: vec![],
            },
            notes: vec![ReceivedReviewNote {
                anchor: ReceivedReviewAnchor::File { unit: "file".into() },
                body: "note".into(),
                author: "reviewer".into(),
                at_ms: 1,
            }],
            acceptances: vec![],
        };
        let bytes = encode_received_review(&review).unwrap();
        assert_eq!(decode_received_review(&bytes, FORMAT_VERSION).unwrap(), review);
        assert!(decode_received_review(&bytes, FORMAT_VERSION - 1).is_err());
    }

    #[tokio::test]
    async fn submission_freezes_draft_without_clearing_acceptances() {
        let directory = tempfile::tempdir().unwrap();
        crate::utils::migrations::apply_all_migrations(directory.path())
            .await
            .unwrap();
        let db = open_local_db(directory.path()).await.unwrap();
        let mut connection = connect_database(&db).await.unwrap();
        let binding = ReceivedReviewBinding {
            domain: DomainId([1; 32]),
            change_id: Uuid::new_v4(),
            committed_height: 1,
            artifact_digest: "digest".into(),
        };
        let chain = serde_json::to_string(&binding.domain).unwrap();
        let evidence = Evidence::from_artifact(&test_artifact(vec![CollaboratorPatches {
            stage: 1,
            stage_name: None,
            replay_base: "base".into(),
            patches: vec![test_patch("file", b"old\n", b"new\n")],
        }]))
        .unwrap();
        let mut review = ReceivedFileReview {
            chain: chain.clone(),
            change_id: binding.change_id,
            committed_height: "1".into(),
            artifact_digest: "digest".into(),
            reviewer: "reviewer".into(),
            at_ms: 1,
            verdict: FileReviewVerdict::Comment,
            summary: "summary".into(),
            coverage: evidence.coverage(&ReceivedReviewDraft::default()).unwrap(),
            notes: vec![],
            acceptances: vec![],
        };
        assert_eq!((review.coverage.changed, review.coverage.remaining), (1, 1));
        let first = Uuid::new_v4();
        let unidentified = Evidence::from_artifact(&test_artifact(vec![CollaboratorPatches {
            stage: 1,
            stage_name: None,
            replay_base: "base".into(),
            patches: vec![b"From abc Mon Sep 17 00:00:00 2001\n\n---\ndiff --git bad\n".to_vec()],
        }]))
        .unwrap();
        let mut invalid = review.clone();
        invalid.acceptances.push(ReceivedReviewAcceptance {
            path: "bad".into(),
            author: "reviewer".into(),
            at_ms: 1,
        });
        invalid.coverage = unidentified
            .coverage(&ReceivedReviewDraft {
                notes: vec![],
                acceptances: invalid.acceptances.clone(),
            })
            .unwrap();
        connection
            .execute(
                ACCEPT,
                (
                    chain.as_str(),
                    binding.change_id.to_string(),
                    "bad",
                    "digest",
                    "reviewer",
                    1_i64,
                ),
            )
            .await
            .unwrap();
        let tx = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .await
            .unwrap();
        assert!(
            submit(&tx, &unidentified, &binding, Uuid::new_v4(), &invalid)
                .await
                .is_err()
        );
        tx.execute("DELETE FROM received_review_draft_acceptances WHERE collective_domain_id = ?1 AND change_id = ?2 AND path = ?3", (chain.as_str(), binding.change_id.to_string(), "bad")).await.unwrap();
        submit(&tx, &evidence, &binding, first, &review)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        connection
            .execute(
                ACCEPT,
                (
                    chain.as_str(),
                    binding.change_id.to_string(),
                    "file",
                    "digest",
                    "reviewer",
                    2_i64,
                ),
            )
            .await
            .unwrap();
        connection
            .execute(
                NOTE,
                turso::params![
                    Uuid::new_v4().to_string(),
                    chain.clone(),
                    binding.change_id.to_string(),
                    "1",
                    "digest",
                    "file",
                    "file",
                    None::<i64>,
                    None::<i64>,
                    None::<i64>,
                    None::<String>,
                    None::<i64>,
                    "note",
                    "reviewer",
                    2_i64
                ],
            )
            .await
            .unwrap();
        let draft = load_draft(&connection, &binding).await.unwrap();
        review.notes = draft.notes.clone();
        review.acceptances = draft.acceptances.clone();
        review.coverage = evidence.coverage(&draft).unwrap();
        let second = Uuid::new_v4();
        let tx = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .await
            .unwrap();
        submit(&tx, &evidence, &binding, second, &review)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let next = load_draft(&connection, &binding).await.unwrap();
        assert_eq!(next.acceptances, draft.acceptances);
        assert!(next.notes.is_empty());
        let saved = read_submitted(directory.path(), binding.domain, binding.change_id)
            .await
            .unwrap();
        assert_eq!(saved.len(), 2);
        assert!(
            saved
                .iter()
                .find(|(id, _)| *id == first)
                .unwrap()
                .1
                .acceptances
                .is_empty()
        );
        assert_eq!(
            saved
                .iter()
                .find(|(id, _)| *id == second)
                .unwrap()
                .1
                .acceptances,
            draft.acceptances
        );
        assert!(
            saved
                .iter()
                .find(|(id, _)| *id == first)
                .unwrap()
                .1
                .notes
                .is_empty()
        );
        assert_eq!(saved.iter().find(|(id, _)| *id == second).unwrap().1.notes, draft.notes);

        let publisher = MachineId([3; 32]);
        let registration_id = Uuid::new_v4();
        let body = ChangeRegistered {
            domain: binding.domain,
            owner: aves::coordination::UserId([2; 32]),
            publisher,
            change_id: *registration_id.as_bytes(),
            blob: BlobHash([4; 32]),
            format_version: FORMAT_VERSION,
            envelopes: vec![EnvelopeRef {
                target_machine: publisher,
                certificate_revision: 1,
                envelope_reference: "envelope".into(),
                envelope_digest: RecordHash([5; 32]),
            }],
        };
        let tx = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .await
            .unwrap();
        assert!(
            reserve_registration(&tx, registration_id, Uuid::new_v4(), &binding, &body)
                .await
                .is_err()
        );
        reserve_registration(&tx, registration_id, first, &binding, &body)
            .await
            .unwrap();
        assert!(
            reserve_registration(&tx, registration_id, second, &binding, &body)
                .await
                .is_err()
        );
        tx.commit().await.unwrap();
    }

    #[tokio::test]
    async fn registrations_are_keyed_by_review_not_reviewed_change() {
        let directory = tempfile::tempdir().unwrap();
        crate::utils::migrations::apply_all_migrations(directory.path())
            .await
            .unwrap();
        let db = open_local_db(directory.path()).await.unwrap();
        let connection = connect_database(&db).await.unwrap();
        for (review_id, registration_id) in [("review-one", "registration-one"), ("review-two", "registration-two")] {
            connection
                .execute(
                    SUBMIT,
                    turso::params![
                        review_id,
                        "chain",
                        "same-change",
                        "1",
                        "digest",
                        "reviewer",
                        1_i64,
                        "comment",
                        "",
                        None::<String>,
                        0_i64,
                        0_i64,
                        0_i64
                    ],
                )
                .await
                .unwrap();
            assert_eq!(
                connection
                    .execute(
                        RESERVE,
                        turso::params![
                            review_id,
                            "chain",
                            "owner",
                            "publisher",
                            1_i64,
                            "same-change",
                            "1",
                            "digest",
                            review_id,
                            registration_id
                        ]
                    )
                    .await
                    .unwrap(),
                1
            );
        }
        for (review_id, registration_id) in [("review-one", "registration-one"), ("review-two", "registration-two")] {
            let mut rows = connection
                .query(REGISTRATION, (registration_id,))
                .await
                .unwrap();
            let row = rows.next().await.unwrap().unwrap();
            assert_eq!(row.get::<String>(0).unwrap(), review_id);
            assert_eq!(row.get::<String>(12).unwrap(), "same-change");
            assert_eq!(row.get::<String>(7).unwrap(), review_id);
        }
        let advance = include_str!("queries/received_review_registration_signing.sql");
        assert_eq!(
            connection
                .execute(advance, ("registration-one",))
                .await
                .unwrap(),
            1
        );
        for (registration_id, expected_state) in [("registration-one", "pending-signing"), ("registration-two", "none")]
        {
            let mut rows = connection
                .query(REGISTRATION, (registration_id,))
                .await
                .unwrap();
            assert_eq!(
                rows.next()
                    .await
                    .unwrap()
                    .unwrap()
                    .get::<String>(1)
                    .unwrap(),
                expected_state
            );
        }
        assert!(
            connection
                .execute(
                    "UPDATE received_review_registrations SET registration_body = 'other' WHERE review_id = ?1",
                    ("review-one",)
                )
                .await
                .is_err()
        );
    }
}
