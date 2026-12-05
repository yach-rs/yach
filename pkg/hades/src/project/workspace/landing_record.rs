use aves::coordination::BlobHash;
use aves::flow::{FlowExecutionId, FlowId};
use aves::machine::ContentRoot;
use aves::utils::database::connect_database;
use uuid::Uuid;

use super::WorkspaceError;
use super::hook::{YachWorkspaceHook, canonical_execution_blob_uri};
use crate::project::LandingOutcome;
use crate::project::messages::DelegatedDisposition;
use crate::ticket::TicketId;
use crate::utils::database::open_local_db;

const STAGE_EXECUTION: &str = include_str!("queries/task_capture_stage_execution.sql");

/// Resolve eligibility solely from the stage mapping, intent and frozen landing.
pub(in crate::project) async fn stage_merge_back_eligibility(
    config_dir: &std::path::Path,
    ticket_id: &TicketId,
    stage_number: u32,
) -> Result<Option<FlowExecutionId>, WorkspaceError> {
    let db = open_local_db(config_dir).await?;
    let connection = connect_database(&db).await?;
    let mut rows = connection
        .query(STAGE_EXECUTION, (ticket_id.0.as_str(), i64::from(stage_number)))
        .await
        .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
    let Some(row) = rows
        .next()
        .await
        .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?
    else {
        return Ok(None);
    };
    let flow: Option<String> = row
        .get(0)
        .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
    let execution: Option<String> = row
        .get(1)
        .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
    let (Some(flow), Some(execution)) = (flow, execution) else {
        return Ok(None);
    };
    let flow = FlowId(Uuid::parse_str(&flow).map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?);
    let execution =
        FlowExecutionId(Uuid::parse_str(&execution).map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?);
    let Some(intent) = super::WorkspaceIntent::load(config_dir, flow).await? else {
        return Ok(None);
    };
    if intent.controller.is_some() || intent.user_folder().is_some() || intent.is_gate_review() {
        return Ok(None);
    }
    let Some(row) = super::landing::read_row(config_dir, execution).await? else {
        return Ok(None);
    };
    if row.flow_id != flow.to_string() || row.phase != "done" || row.decision != Some(LandingOutcome::Accepted) {
        return Ok(None);
    }
    let Some(identity) = row.identity.as_deref() else {
        return Ok(None);
    };
    let identity = super::landing::decode_identity(identity)?;
    Ok(matches!(identity, super::jj::JjLanding::Git { .. }).then_some(execution))
}

/// Reads a Git-first identity from the frozen landing, independently of its released root.
pub(super) fn frozen_git_identity(identity: &str) -> Result<super::jj::JjLanding, WorkspaceError> {
    let identity = super::landing::decode_identity(identity)?;
    if !matches!(identity, super::jj::JjLanding::Git { .. }) {
        return Err(WorkspaceError::CommitBackIdentityMismatch);
    }
    Ok(identity)
}

impl YachWorkspaceHook {
    /// Reconstructs the immutable chain disposition from the completed local landing row.
    pub(crate) async fn frozen_delegated_disposition(
        &self,
        flow_id: FlowId,
        execution_id: FlowExecutionId,
        decision: LandingOutcome,
    ) -> Result<DelegatedDisposition, WorkspaceError> {
        let frozen = super::landing::frozen_record(self.config_dir(), flow_id, execution_id).await?;
        let descriptor = frozen
            .descriptor
            .ok_or(WorkspaceError::JobRecordDescriptorInvalid)?;
        let ContentRoot::Raw(hash) = descriptor.root else {
            return Err(WorkspaceError::JobRecordDescriptorInvalid);
        };
        match decision {
            LandingOutcome::Accepted => Ok(DelegatedDisposition::Accepted {
                blob_uri: canonical_execution_blob_uri(hash.as_bytes()),
                blob_hash: BlobHash(*hash.as_bytes()),
                schema_version: descriptor.format_version,
            }),
            LandingOutcome::Discarded => {
                let row = super::landing::read_row(self.config_dir(), execution_id)
                    .await?
                    .ok_or(WorkspaceError::LandingNotBegun)?;
                Ok(DelegatedDisposition::Cancelled {
                    retained_hash: BlobHash(*hash.as_bytes()),
                    discard_after: u64::try_from(row.discarded_at.ok_or(WorkspaceError::LandingIncomplete)?)
                        .map_err(|_| WorkspaceError::LandingIncomplete)?,
                    expires_at: u64::try_from(
                        row.discard_retention_deadline
                            .ok_or(WorkspaceError::LandingIncomplete)?,
                    )
                    .map_err(|_| WorkspaceError::LandingIncomplete)?,
                })
            }
        }
    }
}
