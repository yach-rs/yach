//! Controller-side reads of delegation-authorized execution records.

use std::future::Future;
use std::path::Path;

use aves::auth::MachineIssuerId;
use aves::bus::BusRpcContext;
use aves::flow::{FlowExecutionId, FlowId};
use aves::machine::messages::{
    FetchContentFromPeerInput, ReadMachineStatusInput, UnpinContentInput, dispatch_fetch_content_from_peer,
    dispatch_read_machine_status, dispatch_unpin_content,
};
use aves::machine::{ContentEnvelope, ContentPeer, ContentRoot};

use super::delegation::client::{DelegationClientError, DelegationPeer};
use super::delegation::{authorize_record_reader, authorized_executors};
use super::messages::{
    DelegatedExecutionRecordOpenedOutput, DelegatedExecutionRecordsListedOutput, ListDelegatedExecutionRecordsInput,
    OpenDelegatedExecutionRecordInput,
};
use super::records::{DelegatedExecutionRecord, DelegatedRecordDescriptor};
use super::types::ProjectError;
use super::workspace::{JobRecordStore, PublishedRecord, RecordColumns, WorkspaceError};

const MAX_PAGES: usize = 64;

/// Typed remote Project calls, allowing isolated controller fixtures.
pub(super) trait RemoteRecordsPeer: Sync {
    fn list(
        &self,
        target: MachineIssuerId,
        input: ListDelegatedExecutionRecordsInput,
    ) -> impl Future<Output = Result<DelegatedExecutionRecordsListedOutput, DelegationClientError>> + Send;
    fn open(
        &self,
        target: MachineIssuerId,
        input: OpenDelegatedExecutionRecordInput,
    ) -> impl Future<Output = Result<DelegatedExecutionRecordOpenedOutput, DelegationClientError>> + Send;
}

impl RemoteRecordsPeer for DelegationPeer {
    async fn list(
        &self,
        target: MachineIssuerId,
        input: ListDelegatedExecutionRecordsInput,
    ) -> Result<DelegatedExecutionRecordsListedOutput, DelegationClientError> {
        self.call(target, "listDelegatedExecutionRecords", input)
            .await
    }

    async fn open(
        &self,
        target: MachineIssuerId,
        input: OpenDelegatedExecutionRecordInput,
    ) -> Result<DelegatedExecutionRecordOpenedOutput, DelegationClientError> {
        self.call(target, "openDelegatedExecutionRecord", input)
            .await
    }
}

/// A remote record and the executor that holds its immutable ciphertext.
pub(super) struct RemoteRecordRow {
    pub(super) executor: MachineIssuerId,
    pub(super) record: DelegatedExecutionRecord,
}

/// An executor whose record list could not be read.
pub(super) struct UnavailablePeer {
    pub(super) executor: MachineIssuerId,
}

async fn requester(context: &BusRpcContext) -> Result<MachineIssuerId, ProjectError> {
    Ok(dispatch_read_machine_status(context, ReadMachineStatusInput {})
        .await
        .map_err(|_| ProjectError::TaskDataInvalid)?
        .status
        .transport_identity)
}

/// Lists only records for which the local delegation journal grants access.
pub(super) async fn list_remote<P: RemoteRecordsPeer>(
    config_dir: &Path,
    context: &BusRpcContext,
    peer: Option<&P>,
    project_id: &str,
) -> Result<(Vec<RemoteRecordRow>, Vec<UnavailablePeer>, bool), ProjectError> {
    let requester = requester(context).await?;
    list_for_requester(config_dir, peer, project_id, &requester).await
}

pub(super) async fn list_for_requester<P: RemoteRecordsPeer>(
    config_dir: &Path,
    peer: Option<&P>,
    project_id: &str,
    requester: &MachineIssuerId,
) -> Result<(Vec<RemoteRecordRow>, Vec<UnavailablePeer>, bool), ProjectError> {
    let executors = authorized_executors(config_dir, project_id, requester)
        .await
        .map_err(|_| ProjectError::TaskDataInvalid)?;
    let mut records = Vec::new();
    let mut unavailable = Vec::new();
    let mut truncated = false;
    for executor in executors {
        let Some(peer) = peer else {
            unavailable.push(UnavailablePeer { executor });
            continue;
        };
        let mut offset = 0;
        for page in 0..MAX_PAGES {
            let result = peer
                .list(
                    executor.clone(),
                    ListDelegatedExecutionRecordsInput {
                        project_id: project_id.to_owned(),
                        requester: requester.clone(),
                        offset,
                    },
                )
                .await;
            let output = match result {
                Ok(output) => output,
                Err(_) => {
                    unavailable.push(UnavailablePeer {
                        executor: executor.clone(),
                    });
                    break;
                }
            };
            for record in output.records {
                let grant = authorize_record_reader(config_dir, project_id, record.execution_id, requester)
                    .await
                    .map_err(|_| ProjectError::TaskDataInvalid)?;
                if record.project_id != project_id || grant.executor != executor || &grant.controller != requester {
                    return Err(ProjectError::TaskDataInvalid);
                }
                if !record_available(record.disposition, record.retention_deadline)? {
                    continue;
                }
                records.push(RemoteRecordRow {
                    executor: executor.clone(),
                    record,
                });
            }
            match output.next_offset {
                None => break,
                Some(next) if next <= offset => {
                    unavailable.push(UnavailablePeer {
                        executor: executor.clone(),
                    });
                    break;
                }
                Some(_) if page + 1 == MAX_PAGES => {
                    truncated = true;
                    break;
                }
                Some(next) => offset = next,
            }
        }
    }
    Ok((records, unavailable, truncated))
}

/// Fetches an authorized remote publication and uses the local validated record reader.
pub(super) async fn open_remote<P: RemoteRecordsPeer>(
    config_dir: &Path,
    context: &BusRpcContext,
    peer: Option<&P>,
    project_id: &str,
    flow_id: FlowId,
    execution_id: FlowExecutionId,
) -> Result<RecordColumns, ProjectError> {
    let peer = peer.ok_or_else(|| {
        WorkspaceError::RecordUnavailable(Box::new(std::io::Error::other(
            crate::application_ui::labels::project::DELEGATION_REMOTE_UNAVAILABLE,
        )))
    })?;
    let requester = requester(context).await?;
    open_for_requester(config_dir, context, peer, project_id, flow_id, execution_id, &requester).await
}

pub(super) async fn open_for_requester<P: RemoteRecordsPeer>(
    config_dir: &Path,
    context: &BusRpcContext,
    peer: &P,
    project_id: &str,
    flow_id: FlowId,
    execution_id: FlowExecutionId,
    requester: &MachineIssuerId,
) -> Result<RecordColumns, ProjectError> {
    let grant = authorize_record_reader(config_dir, project_id, execution_id, requester)
        .await
        .map_err(|_| ProjectError::NotFound)?;
    let output = peer
        .open(
            grant.executor.clone(),
            OpenDelegatedExecutionRecordInput {
                project_id: project_id.to_owned(),
                flow_id,
                execution_id,
                requester: requester.clone(),
            },
        )
        .await
        .map_err(|error| WorkspaceError::RecordUnavailable(Box::new(error)))?;
    let record = output.record;
    if record.project_id != project_id
        || record.flow_id != flow_id
        || record.execution_id != execution_id
        || !record.complete
    {
        return Err(ProjectError::TaskDataInvalid);
    }
    if !record_available(record.disposition, record.retention_deadline)? {
        return Err(WorkspaceError::RecordExpired.into());
    }
    let descriptor = record.descriptor.ok_or(ProjectError::NotFound)?;
    let result = fetch_columns(
        config_dir,
        context,
        &grant.executor,
        RemoteColumns {
            descriptor,
            additional_envelopes: output.additional_envelopes,
            retention_deadline: record.retention_deadline,
            flow_id,
            execution_id,
        },
    )
    .await;
    let current = authorize_record_reader(config_dir, project_id, execution_id, requester)
        .await
        .map_err(|_| ProjectError::NotFound)?;
    if current != grant {
        return Err(ProjectError::PeerIdentityMismatch);
    }
    result
}

fn record_available(
    disposition: Option<super::records::ExecutionDisposition>,
    deadline: Option<i64>,
) -> Result<bool, ProjectError> {
    if matches!(disposition, Some(super::records::ExecutionDisposition::Discarded)) && deadline.is_none() {
        return Err(ProjectError::TaskDataInvalid);
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| ProjectError::TaskDataInvalid)?
        .as_secs();
    Ok(!deadline.is_some_and(|value| value < 0 || now >= value as u64))
}

pub(super) struct RemoteColumns {
    pub(super) descriptor: DelegatedRecordDescriptor,
    pub(super) additional_envelopes: Vec<ContentEnvelope>,
    pub(super) retention_deadline: Option<i64>,
    pub(super) flow_id: FlowId,
    pub(super) execution_id: FlowExecutionId,
}

/// Fetches and verifies ciphertext before decrypting it in the existing confined reader.
pub(super) async fn fetch_columns(
    config_dir: &Path,
    context: &BusRpcContext,
    executor: &MachineIssuerId,
    columns: RemoteColumns,
) -> Result<RecordColumns, ProjectError> {
    let RemoteColumns {
        descriptor,
        additional_envelopes,
        retention_deadline,
        flow_id,
        execution_id,
    } = columns;
    if let Some(deadline) = retention_deadline {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| ProjectError::TaskDataInvalid)?
            .as_secs();
        if deadline < 0 || now >= deadline as u64 {
            return Err(WorkspaceError::RecordExpired.into());
        }
    }
    let ContentRoot::Raw(hash) = descriptor.root else {
        return Err(ProjectError::TaskDataInvalid);
    };
    if descriptor.execution_id != execution_id
        || descriptor.envelopes.is_empty()
        || descriptor
            .envelopes
            .iter()
            .chain(&additional_envelopes)
            .any(|envelope| envelope.ciphertext_hash.0 != hash)
    {
        return Err(ProjectError::TaskDataInvalid);
    }
    let address = executor
        .to_string()
        .parse()
        .map_err(|_| ProjectError::PeerIdentityMismatch)?;
    let tag = ["yach-record-recv-", &uuid::Uuid::new_v4().to_string()].concat();
    let fetched = dispatch_fetch_content_from_peer(
        context,
        FetchContentFromPeerInput {
            peer: ContentPeer(address),
            tag: tag.clone(),
            root: descriptor.root,
        },
    )
    .await
    .map_err(|error| WorkspaceError::RecordUnavailable(Box::new(error)))?;
    let result = if fetched.root != descriptor.root {
        Err(WorkspaceError::JobRecordDescriptorMismatch)
    } else {
        let mut envelopes = descriptor.envelopes;
        envelopes.extend(additional_envelopes);
        let published = PublishedRecord {
            root: descriptor.root,
            execution_id,
            format_version: descriptor.format_version,
            envelopes,
        };
        JobRecordStore::new(config_dir)
            .read_remote_columns(context, published, retention_deadline, flow_id, execution_id)
            .await
    };
    dispatch_unpin_content(context, UnpinContentInput { tag })
        .await
        .map_err(|error| WorkspaceError::RecordUnavailable(Box::new(error)))?;
    Ok(result?)
}

#[cfg(test)]
mod retention_tests {
    use super::record_available;
    use crate::project::records::ExecutionDisposition;

    #[test]
    fn discarded_remote_records_require_the_original_unexpired_deadline() {
        assert!(record_available(Some(ExecutionDisposition::Discarded), None).is_err());
        assert!(!record_available(Some(ExecutionDisposition::Discarded), Some(0)).unwrap());
        assert!(record_available(Some(ExecutionDisposition::Accepted), None).unwrap());
        assert!(record_available(Some(ExecutionDisposition::Discarded), Some(i64::MAX)).unwrap());
    }
}
