use aves::coordination::BlobHash;
use aves::flow::{FlowExecutionId, FlowId};
use aves::machine::ContentRoot;

use super::WorkspaceError;
use super::hook::{YachWorkspaceHook, canonical_execution_blob_uri};
use crate::project::LandingOutcome;
use crate::project::messages::DelegatedDisposition;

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
