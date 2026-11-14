use aves::auth::MachineIssuerId;
use aves::flow::{FlowExecutionId, FlowExecutionStatus, FlowId};
use aves::machine::messages::{ReadMachineStatusInput, dispatch_read_machine_status};
use aves::machine::{ContentEnvelope, ContentRoot};
use aves::utils::database::connect_database;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::actor::Actor;
use super::delegation::{DelegationError, authorize_record_reader};
use super::messages::ProjectResponse;
use super::types::ProjectError;
use super::workspace::JobRecordStore;
use super::workspace::{JobRecord, PublishedRecord};
use crate::utils::database::open_local_db;

const LIST_EXECUTION_RECORDS: &str = include_str!("queries/list_execution_records.sql");
const EXECUTION_RECORD_BELONGS: &str = include_str!("queries/execution_record_belongs.sql");
const LIST_DELEGATED_EXECUTION_RECORDS: &str = include_str!("queries/list_delegated_execution_records.sql");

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
        let columns = JobRecordStore::new(&self.config_dir)
            .read_columns(&self.context, flow_id, execution_id)
            .await?
            .ok_or(ProjectError::NotFound)?;
        let detail = crate::ticket::archived_detail(columns.clone(), &project.id, project.name, flow_id, execution_id);
        Ok(ProjectResponse::ExecutionRecordOpened { columns, detail })
    }
}
