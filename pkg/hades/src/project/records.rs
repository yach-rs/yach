use std::path::{Path, PathBuf};

use crate::coordination::{PublicationEnvelopeRef, PublicationRecord, StoryPublished};
use aves::auth::MachineIssuerId;
use aves::coordination::Height;
use aves::coordination::{GenesisDescriptor, SignedBody, UserId};
use aves::flow::{FlowExecutionId, FlowExecutionStatus, FlowId};
use aves::machine::messages::{ReadMachineStatusInput, dispatch_read_machine_status};
use aves::machine::{ContentEnvelope, ContentRoot};
use aves::utils::database::connect_database;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::actor::Actor;
use super::delegation::{DelegationError, authorize_record_reader};
use super::messages::ProjectResponse;
use super::types::{
    HandedOverProjectRoot, ProjectError, ProjectLandingState, ProjectRecordDependency, PublicationProjectContext,
};
use super::workspace::{JobRecord, PublishedRecord};
use super::workspace::{JobRecordStore, RootStore, WorkspaceError, WorkspaceIntent, WorkspaceOwnerKind};
use crate::enclave::certificates::CreatorDescriptorState;
use crate::enclave::{EnclaveManagementService, ReadCreatorDescriptorStateInput};
use crate::ticket::{GetTicketInput, ProjectId, TicketId, TicketSudoService, dispatch_get_ticket};
use crate::utils::database::open_local_db;
use aves::bus::BusRpcContext;

const LIST_EXECUTION_RECORDS: &str = include_str!("queries/list_execution_records.sql");
const EXECUTION_RECORD_BELONGS: &str = include_str!("queries/execution_record_belongs.sql");
const INDEXED_ARCHIVE_FOR_EXECUTION: &str = include_str!("queries/indexed_archive_for_execution.sql");
const LIST_DELEGATED_EXECUTION_RECORDS: &str = include_str!("queries/list_delegated_execution_records.sql");
pub(super) const PUBLICATION_SNAPSHOT_RECORDS: &str = include_str!("queries/publication_snapshot_records.sql");
pub(super) const PUBLICATION_SNAPSHOT_ATTESTATION: &str = include_str!("queries/publication_snapshot_attestation.sql");

/// Original evidence, or an explicit absence of evidence for this immutable record.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub enum PublicationAttestation {
    Attested {
        report_reference: Option<Vec<u8>>,
        source_proof_reference: Option<Vec<u8>>,
        signed_bytes: Option<Vec<u8>>,
    },
    Unattested,
}

/// One retained, frozen stage attempt available for publication.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct PublicationRecordEntry {
    pub stage_number: u32,
    #[schemars(with = "String")]
    pub flow_id: FlowId,
    #[schemars(with = "String")]
    pub execution_id: FlowExecutionId,
    pub outcome: FlowExecutionStatus,
    pub root: ContentRoot,
    pub format_version: u32,
    pub envelopes: Vec<ContentEnvelope>,
    pub retention_deadline: Option<i64>,
    pub attestation: PublicationAttestation,
}

/// Immutable local inputs bound to one ticket publication.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct PublicationSnapshot {
    pub project_id: ProjectId,
    pub ticket_id: TicketId,
    pub origin_owner_user: UserId,
    pub records: Vec<PublicationRecordEntry>,
}

/// A committed story row with its consensus visibility height.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct SharedStory {
    pub publication: PublicationRecord,
}

/// The committed descriptor and opaque record references for one shared story.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct SharedStoryDescriptor {
    pub publication: StoryPublished,
    pub committed_height: Height,
    pub certificate_revision: u64,
    pub envelope_additions: Vec<PublicationEnvelopeRef>,
}

pub(super) fn publication_record_root_key(root: ContentRoot) -> Result<String, ProjectError> {
    let ContentRoot::Raw(hash) = root else {
        return Err(ProjectError::TaskDataInvalid);
    };
    Ok(blake3::Hash::from_bytes(*hash.as_bytes())
        .to_hex()
        .to_string())
}

pub(super) fn publication_attestation(
    report_reference: Option<Vec<u8>>,
    source_proof_reference: Option<Vec<u8>>,
    signed_bytes: Option<Vec<u8>>,
) -> PublicationAttestation {
    match (report_reference, source_proof_reference, signed_bytes) {
        (report_reference, source_proof_reference, signed_bytes)
            if report_reference.is_some() || source_proof_reference.is_some() || signed_bytes.is_some() =>
        {
            PublicationAttestation::Attested {
                report_reference,
                source_proof_reference,
                signed_bytes,
            }
        }
        _ => PublicationAttestation::Unattested,
    }
}

pub(super) fn require_publication_records(
    records: &[PublicationRecordEntry],
    expected_stages: &std::collections::BTreeSet<u32>,
) -> Result<(), ProjectError> {
    if records.is_empty()
        || expected_stages
            .iter()
            .any(|stage| !records.iter().any(|record| record.stage_number == *stage))
    {
        return Err(ProjectError::PublicationSnapshotNotReady);
    }
    Ok(())
}

/// Immutable, path-free metadata for a delegation-authorized execution.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct DelegatedExecutionRecord {
    pub project_id: String,
    pub ticket_id: Option<String>,
    pub stage_number: Option<u32>,
    #[schemars(with = "String")]
    pub flow_id: FlowId,
    #[schemars(with = "String")]
    pub execution_id: FlowExecutionId,
    pub outcome: Option<FlowExecutionStatus>,
    pub complete: bool,
    pub disposition: Option<ExecutionDisposition>,
    pub retention_deadline: Option<i64>,
    pub landed_at: Option<i64>,
    pub descriptor: Option<DelegatedRecordDescriptor>,
}

/// Wire representation of the frozen publication descriptor; ciphertext remains in Machine storage.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct DelegatedRecordDescriptor {
    pub root: ContentRoot,
    #[schemars(with = "String")]
    pub execution_id: FlowExecutionId,
    pub format_version: u32,
    pub envelopes: Vec<ContentEnvelope>,
}

/// A locally indexed execution, including discarded and incomplete landings.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct ProjectExecutionRecord {
    #[schemars(with = "Option<String>")]
    pub executor: Option<MachineIssuerId>,
    #[schemars(with = "String")]
    pub flow_id: FlowId,
    #[schemars(with = "String")]
    pub execution_id: FlowExecutionId,
    pub complete: bool,
    pub disposition: Option<ExecutionDisposition>,
    pub retention_deadline: Option<i64>,
    pub landed_at: Option<i64>,
    pub ticket_id: Option<String>,
    pub stage_number: Option<u32>,
}

/// Landing disposition is distinct from the Flow execution outcome.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionDisposition {
    Accepted,
    Discarded,
}

impl Actor {
    /// Assembles a local publication snapshot without holding the Project mailbox.
    pub(super) async fn publication_snapshot(
        config_dir: &Path,
        context: &BusRpcContext,
        tickets: &dyn TicketSudoService,
        enclave: &dyn EnclaveManagementService,
        correlation: (FlowId, FlowExecutionId),
        execution_root: PathBuf,
        project_id: ProjectId,
    ) -> Result<PublicationSnapshot, ProjectError> {
        let (flow_id, execution_id) = correlation;
        let publication = tickets
            .read_publication_context(crate::ticket::ReadPublicationContextInput { flow_id, execution_id })
            .await
            .map_err(|_| ProjectError::PublicationSnapshotNotReady)?
            .context;
        if publication.project_id != project_id {
            return Err(ProjectError::PublicationProjectMismatch);
        }
        Self::validate_publication_context(config_dir, flow_id, execution_id, execution_root, project_id.clone())
            .await?;
        let ticket = dispatch_get_ticket(
            context,
            GetTicketInput {
                ticket_id: publication.ticket_id.clone(),
            },
        )
        .await?
        .ticket;
        if ticket.project_id != project_id || ticket.id != publication.ticket_id {
            return Err(ProjectError::PublicationProjectMismatch);
        }
        let expected_stages: std::collections::BTreeSet<u32> = ticket
            .entries
            .iter()
            .filter(|entry| {
                entry.stage_number < ticket.current_stage
                    && matches!(&entry.definition, crate::ticket::SequenceDefinition::Stage { .. })
            })
            .map(|entry| entry.stage_number)
            .collect();
        let state = enclave
            .read_creator_descriptor_state(ReadCreatorDescriptorStateInput {})
            .await
            .map_err(|_| ProjectError::PublicationSnapshotNotReady)?
            .state;
        let descriptor = match state {
            CreatorDescriptorState::Created { descriptor } | CreatorDescriptorState::Joined { descriptor } => {
                descriptor
            }
            _ => return Err(ProjectError::PublicationSnapshotNotReady),
        };
        let signed: SignedBody<GenesisDescriptor> =
            serde_json::from_slice(&descriptor.signed_bytes).map_err(|_| ProjectError::TaskDataInvalid)?;
        let database = open_local_db(config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection
            .query(
                PUBLICATION_SNAPSHOT_RECORDS,
                (
                    project_id.0.as_str(),
                    ticket.id.0.as_str(),
                    i64::from(ticket.current_stage),
                ),
            )
            .await?;
        let mut records = Vec::new();
        let store = JobRecordStore::new(config_dir);
        while let Some(row) = rows.next().await? {
            let record_flow =
                FlowId(Uuid::parse_str(&row.get::<String>(0)?).map_err(|_| ProjectError::TaskDataInvalid)?);
            let record_execution =
                FlowExecutionId(Uuid::parse_str(&row.get::<String>(1)?).map_err(|_| ProjectError::TaskDataInvalid)?);
            let stage = u32::try_from(row.get::<i64>(2)?).map_err(|_| ProjectError::TaskDataInvalid)?;
            let (record, published, retention_deadline) = match store
                .published_snapshot(record_flow, record_execution, &project_id.0, &ticket.id.0, stage)
                .await
            {
                Ok(Some(value)) => value,
                Ok(None) => return Err(ProjectError::PublicationSnapshotNotReady),
                Err(WorkspaceError::RecordExpired) => continue,
                Err(error) => return Err(error.into()),
            };
            let columns = store
                .read_columns(context, record_flow, record_execution)
                .await?
                .ok_or(ProjectError::PublicationSnapshotNotReady)?;
            let column = |name: &str| match columns.columns.get(name).map(Vec::as_slice) {
                Some([Some(value)]) if !columns.column_errors.contains_key(name) => Some(value.as_str()),
                _ => None,
            };
            if column("project_id") != Some(project_id.0.as_str())
                || column("ticket_id") != Some(ticket.id.0.as_str())
                || column("stage_number") != Some(stage.to_string().as_str())
            {
                return Err(ProjectError::TaskDataInvalid);
            }
            let outcome = match column("outcome") {
                Some("Succeeded") => FlowExecutionStatus::Succeeded,
                Some("Failed") => FlowExecutionStatus::Failed,
                Some("Aborted") => FlowExecutionStatus::Aborted,
                _ => return Err(ProjectError::TaskDataInvalid),
            };
            if record
                .as_ref()
                .is_some_and(|record| record.outcome != outcome)
            {
                return Err(ProjectError::TaskDataInvalid);
            }
            let root_key = publication_record_root_key(published.root)?;
            let mut evidence = connection
                .query(
                    PUBLICATION_SNAPSHOT_ATTESTATION,
                    (record_execution.to_string(), root_key),
                )
                .await?;
            let attestation = if let Some(row) = evidence.next().await? {
                publication_attestation(row.get(0)?, row.get(1)?, row.get(2)?)
            } else {
                PublicationAttestation::Unattested
            };
            records.push(PublicationRecordEntry {
                stage_number: stage,
                flow_id: record_flow,
                execution_id: record_execution,
                outcome,
                root: published.root,
                format_version: published.format_version,
                envelopes: published.envelopes,
                retention_deadline,
                attestation,
            });
        }
        require_publication_records(&records, &expected_stages)?;
        Ok(PublicationSnapshot {
            project_id,
            ticket_id: ticket.id,
            origin_owner_user: signed.body.owner_user,
            records,
        })
    }

    /// Resolves a publication execution to its explicitly handed-over repository.
    pub(super) async fn read_publication_context(
        &self,
        flow_id: FlowId,
        execution_id: FlowExecutionId,
        execution_root: PathBuf,
        project_id: ProjectId,
    ) -> Result<PublicationProjectContext, ProjectError> {
        Self::validate_publication_context(&self.config_dir, flow_id, execution_id, execution_root, project_id).await
    }

    /// Checks a publication's trusted execution correlation against its local binding.
    pub(super) async fn validate_publication_context(
        config_dir: &Path,
        flow_id: FlowId,
        execution_id: FlowExecutionId,
        execution_root: PathBuf,
        project_id: ProjectId,
    ) -> Result<PublicationProjectContext, ProjectError> {
        let intent = WorkspaceIntent::load(config_dir, flow_id)
            .await?
            .ok_or(ProjectError::PublicationIntentMissing)?;
        if !intent
            .owner
            .is_some_and(|owner| owner.kind == WorkspaceOwnerKind::Publication)
        {
            return Err(ProjectError::PublicationOwnerMismatch);
        }
        if intent.project_id.as_ref() != Some(&project_id) {
            return Err(ProjectError::PublicationProjectMismatch);
        }
        let record = RootStore::new(config_dir)
            .load_execution(flow_id, execution_id)
            .await?
            .ok_or(ProjectError::PublicationRootMissing)?;
        if record.mount_point != execution_root {
            return Err(ProjectError::PublicationMountMismatch);
        }
        let database = open_local_db(config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection
            .query(super::GET_PROJECT_SQL, (project_id.0.as_str(),))
            .await?;
        let row = rows
            .next()
            .await?
            .ok_or(ProjectError::PublicationBindingMissing)?;
        let binding: Option<String> = row.get(5)?;
        let root: Option<String> = row.get(2)?;
        if binding.is_none() {
            return Err(ProjectError::PublicationBindingMissing);
        }
        let root = root.ok_or(ProjectError::PublicationBindingMissing)?;
        let (root, _) = HandedOverProjectRoot::validate(Path::new(&root))?;
        if root.path() != record.project_root {
            return Err(ProjectError::PublicationRootMismatch);
        }
        Ok(PublicationProjectContext {
            project_id,
            repository_path: root.path().to_path_buf(),
        })
    }

    pub(super) async fn read_work_location(
        &self,
        project_id: String,
        flow_id: FlowId,
        execution_id: FlowExecutionId,
    ) -> Result<ProjectResponse, ProjectError> {
        let project = self
            .load_project(&project_id)
            .await?
            .ok_or(ProjectError::NotFound)?;
        let workspace_path = match RootStore::new(&self.config_dir)
            .load_execution(flow_id, execution_id)
            .await?
        {
            Some(root) => {
                if root.project_root != project.local_root()? {
                    return Err(WorkspaceError::CommitBackProjectMismatch.into());
                }
                Some(
                    root.mount_point
                        .to_str()
                        .ok_or(ProjectError::InvalidRootEncoding)?
                        .to_owned(),
                )
            }
            None => None,
        };
        let root = project.local_root()?.to_path_buf();
        let remote_url = tokio::task::spawn_blocking(move || -> Result<Option<String>, ProjectError> {
            let (root, _) = HandedOverProjectRoot::validate(&root)?;
            let repo = gix::open(root.path()).map_err(|source| ProjectError::NotGitRepository {
                reason: "The selected directory is not a Git repository".to_owned(),
                source: Box::new(source),
            })?;
            let remote = repo
                .try_find_remote("origin")
                .transpose()
                .map_err(|error| WorkspaceError::Jj(Box::new(error)))?;
            Ok(remote.and_then(|remote| {
                remote
                    .url(gix::remote::Direction::Fetch)
                    .map(ToString::to_string)
            }))
        })
        .await
        .map_err(WorkspaceError::JobRecordWorker)??;
        Ok(ProjectResponse::WorkLocationRead {
            workspace_path,
            remote_url,
        })
    }

    pub(super) async fn check_record_dependency(
        &self,
        project_id: String,
        flow_id: FlowId,
        execution_id: FlowExecutionId,
        expected_parent: Option<String>,
        work_state: Option<String>,
    ) -> Result<ProjectResponse, ProjectError> {
        let project = self
            .load_project(&project_id)
            .await?
            .ok_or(ProjectError::NotFound)?;
        let project_root = project.local_root()?.to_path_buf();
        let root = match RootStore::new(&self.config_dir)
            .load_execution(flow_id, execution_id)
            .await
        {
            Ok(Some(root)) => Some((root.project_root, Some(root.commit_id))),
            // Release removes the root record once landing is done; the frozen landing stays authoritative.
            Ok(None) => match JobRecordStore::new(&self.config_dir)
                .read_landing(flow_id, execution_id)
                .await
            {
                Ok(ProjectLandingState::Landed { landing }) => Some((
                    landing
                        .work
                        .and_then(|work| work.restart)
                        .map_or_else(|| project_root.clone(), |restart| restart.project_root),
                    None,
                )),
                _ => None,
            },
            Err(_) => None,
        };
        let state = match root {
            Some((root_project, base_commit)) if root_project == project_root => {
                if let (Some(parent), Some(base)) = (expected_parent.as_ref(), base_commit.as_ref())
                    && parent != base
                {
                    ProjectRecordDependency::ChainUnavailable
                } else {
                    tokio::task::spawn_blocking(move || {
                        let valid = (|| {
                            let (handed, _) = HandedOverProjectRoot::validate(&project_root).ok()?;
                            let repository = gix::open(handed.path()).ok()?;
                            let valid_commit = |value: &str| {
                                let id = gix::ObjectId::from_hex(value.as_bytes()).ok()?;
                                let commit = repository.find_commit(id).ok()?;
                                commit.tree().ok()?;
                                Some(())
                            };
                            if let Some(base) = base_commit.as_deref() {
                                valid_commit(base)?;
                            }
                            if let Some(work_state) = work_state.as_deref() {
                                valid_commit(work_state)?;
                            }
                            Some(())
                        })()
                        .is_some();
                        if valid {
                            ProjectRecordDependency::Available
                        } else {
                            ProjectRecordDependency::ObjectUnavailable
                        }
                    })
                    .await
                    .map_err(WorkspaceError::JobRecordWorker)?
                }
            }
            _ => ProjectRecordDependency::RootUnavailable,
        };
        Ok(ProjectResponse::RecordDependencyChecked { state })
    }

    /// Reauthorizes the exact execution and issues only an additional recipient wrap.
    pub(super) async fn open_delegated_execution_record(
        &self,
        project_id: String,
        flow_id: FlowId,
        execution_id: FlowExecutionId,
        requester: MachineIssuerId,
    ) -> Result<ProjectResponse, ProjectError> {
        let mut offset = 0;
        let record = loop {
            let ProjectResponse::DelegatedExecutionRecordsListed { records, next_offset } = self
                .list_delegated_execution_records(project_id.clone(), requester.clone(), offset)
                .await?
            else {
                return Err(ProjectError::TaskDataInvalid);
            };
            if let Some(record) = records
                .into_iter()
                .find(|record| record.execution_id == execution_id && record.flow_id == flow_id)
            {
                break record;
            }
            offset = next_offset.ok_or(ProjectError::NotFound)?;
        };
        if !record.complete || record.descriptor.is_none() {
            return Err(ProjectError::NotFound);
        }
        let additional_envelopes = super::workspace::issue_record_recipient(
            &self.config_dir,
            &self.context,
            &project_id,
            execution_id,
            &requester,
        )
        .await
        .map_err(|_| ProjectError::TaskDataInvalid)?;
        Ok(ProjectResponse::DelegatedExecutionRecordOpened {
            record,
            additional_envelopes,
        })
    }

    /// Exposes only frozen associations for executions granted to the authenticated requester.
    pub(super) async fn list_delegated_execution_records(
        &self,
        project_id: String,
        requester: MachineIssuerId,
        offset: u32,
    ) -> Result<ProjectResponse, ProjectError> {
        let executor = dispatch_read_machine_status(&self.context, ReadMachineStatusInput {})
            .await
            .map_err(|_| ProjectError::TaskDataInvalid)?
            .status
            .transport_identity;
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection
            .query(
                LIST_DELEGATED_EXECUTION_RECORDS,
                (project_id.as_str(), i64::from(offset)),
            )
            .await?;
        let mut records = Vec::new();
        let mut scanned = 0_u32;
        let mut has_more = false;
        let mut total_bytes = 0_usize;
        while let Some(row) = rows.next().await? {
            if scanned == 16 {
                has_more = true;
                break;
            }
            scanned += 1;
            let flow_id = FlowId(Uuid::parse_str(&row.get::<String>(0)?).map_err(|_| ProjectError::TaskDataInvalid)?);
            let execution_id =
                FlowExecutionId(Uuid::parse_str(&row.get::<String>(1)?).map_err(|_| ProjectError::TaskDataInvalid)?);
            let grant = match authorize_record_reader(&self.config_dir, &project_id, execution_id, &requester).await {
                Ok(grant) => grant,
                Err(DelegationError::Unauthorized | DelegationError::NotFound) => continue,
                Err(_) => return Err(ProjectError::TaskDataInvalid),
            };
            if grant.controller != requester || grant.executor != executor {
                continue;
            }
            let complete = match row.get::<i64>(2)? {
                0 => false,
                1 => true,
                _ => return Err(ProjectError::TaskDataInvalid),
            };
            let disposition = match row.get::<Option<String>>(3)?.as_deref() {
                None => None,
                Some("accepted") => Some(ExecutionDisposition::Accepted),
                Some("discarded") => Some(ExecutionDisposition::Discarded),
                _ => return Err(ProjectError::TaskDataInvalid),
            };
            let outcome = row
                .get::<Option<String>>(8)?
                .map(|value| serde_json::from_str::<JobRecord>(&value))
                .transpose()
                .map_err(|_| ProjectError::TaskDataInvalid)?
                .map(|record| record.outcome);
            let descriptor: Option<PublishedRecord> = row
                .get::<Option<String>>(9)?
                .map(|value| serde_json::from_str(&value))
                .transpose()
                .map_err(|_| ProjectError::TaskDataInvalid)?;
            if descriptor
                .as_ref()
                .is_some_and(|value| value.execution_id != execution_id || !matches!(value.format_version, 5 | 6))
            {
                return Err(ProjectError::TaskDataInvalid);
            }
            let descriptor = descriptor.map(|value| DelegatedRecordDescriptor {
                root: value.root,
                execution_id: value.execution_id,
                format_version: value.format_version,
                envelopes: value.envelopes,
            });
            let record = DelegatedExecutionRecord {
                project_id: project_id.clone(),
                ticket_id: row.get(6)?,
                stage_number: row
                    .get::<Option<i64>>(7)?
                    .map(u32::try_from)
                    .transpose()
                    .map_err(|_| ProjectError::TaskDataInvalid)?,
                flow_id,
                execution_id,
                outcome,
                complete,
                disposition,
                retention_deadline: row.get(4)?,
                landed_at: row.get(5)?,
                descriptor,
            };
            let size = serde_json::to_vec(&record)
                .map_err(|_| ProjectError::TaskDataInvalid)?
                .len();
            if size > 128 * 1024 {
                return Err(ProjectError::TaskDataInvalid);
            }
            if total_bytes + size > 256 * 1024 {
                scanned -= 1;
                has_more = true;
                break;
            }
            total_bytes += size;
            records.push(record);
        }
        let next_offset = if has_more {
            Some(
                offset
                    .checked_add(scanned)
                    .ok_or(ProjectError::TaskDataInvalid)?,
            )
        } else {
            None
        };
        Ok(ProjectResponse::DelegatedExecutionRecordsListed { records, next_offset })
    }
    /// Lists locally indexed records by frozen association, falling back to legacy intents.
    pub(super) async fn list_execution_records(&self, project_id: String) -> Result<ProjectResponse, ProjectError> {
        self.load_project(&project_id)
            .await?
            .ok_or(ProjectError::NotFound)?;
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection
            .query(LIST_EXECUTION_RECORDS, (project_id.as_str(),))
            .await?;
        let mut records = Vec::new();
        while let Some(row) = rows.next().await? {
            let flow_id = FlowId(Uuid::parse_str(&row.get::<String>(0)?).map_err(|_| ProjectError::TaskDataInvalid)?);
            let execution_id =
                FlowExecutionId(Uuid::parse_str(&row.get::<String>(1)?).map_err(|_| ProjectError::TaskDataInvalid)?);
            let complete = match row.get::<i64>(2)? {
                0 => false,
                1 => true,
                _ => return Err(ProjectError::TaskDataInvalid),
            };
            let disposition = match row.get::<Option<String>>(3)?.as_deref() {
                None => None,
                Some("accepted") => Some(ExecutionDisposition::Accepted),
                Some("discarded") => Some(ExecutionDisposition::Discarded),
                _ => return Err(ProjectError::TaskDataInvalid),
            };
            records.push(ProjectExecutionRecord {
                executor: None,
                flow_id,
                execution_id,
                complete,
                disposition,
                retention_deadline: row.get(4)?,
                landed_at: row.get(5)?,
                ticket_id: row.get(6)?,
                stage_number: row
                    .get::<Option<i64>>(7)?
                    .map(u32::try_from)
                    .transpose()
                    .map_err(|_| ProjectError::TaskDataInvalid)?,
            });
        }
        let (remote, unavailable, truncated) = super::remote_records::list_remote(
            &self.config_dir,
            &self.context,
            self.delegation_peer.as_ref(),
            &project_id,
        )
        .await?;
        for row in remote {
            let record = row.record;
            if records
                .iter()
                .any(|local| local.execution_id == record.execution_id && local.flow_id == record.flow_id)
            {
                continue;
            }
            records.push(ProjectExecutionRecord {
                executor: Some(row.executor),
                flow_id: record.flow_id,
                execution_id: record.execution_id,
                complete: record.complete,
                disposition: record.disposition,
                retention_deadline: record.retention_deadline,
                landed_at: record.landed_at,
                ticket_id: record.ticket_id,
                stage_number: record.stage_number,
            });
        }
        Ok(ProjectResponse::ExecutionRecordsListed {
            records,
            unavailable_peers: unavailable.into_iter().map(|peer| peer.executor).collect(),
            truncated,
        })
    }

    /// Opens only an indexed execution associated with the selected project.
    pub(super) async fn open_execution_record(
        &self,
        project_id: String,
        flow_id: FlowId,
        execution_id: FlowExecutionId,
    ) -> Result<ProjectResponse, ProjectError> {
        let project = self
            .load_project(&project_id)
            .await?
            .ok_or(ProjectError::NotFound)?;
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection
            .query(
                EXECUTION_RECORD_BELONGS,
                (project_id.as_str(), flow_id.to_string(), execution_id.to_string()),
            )
            .await?;
        if rows.next().await?.is_none() {
            drop(rows);
            let columns = super::remote_records::open_remote(
                &self.config_dir,
                &self.context,
                self.delegation_peer.as_ref(),
                &project_id,
                flow_id,
                execution_id,
            )
            .await?;
            let detail =
                crate::ticket::archived_detail(columns.clone(), &project.id, project.name, flow_id, execution_id);
            return Ok(ProjectResponse::ExecutionRecordOpened { columns, detail });
        }
        drop(rows);
        let mut archive_rows = connection
            .query(
                INDEXED_ARCHIVE_FOR_EXECUTION,
                (project_id.as_str(), flow_id.to_string(), execution_id.to_string()),
            )
            .await?;
        let indexed_archive = archive_rows.next().await?.is_some();
        drop(archive_rows);
        let columns = JobRecordStore::new(&self.config_dir)
            .read_columns(&self.context, flow_id, execution_id)
            .await?
            .ok_or(ProjectError::NotFound)?;
        let detail = if indexed_archive {
            None
        } else {
            crate::ticket::archived_detail(columns.clone(), &project.id, project.name, flow_id, execution_id)
        };
        Ok(ProjectResponse::ExecutionRecordOpened { columns, detail })
    }
}
